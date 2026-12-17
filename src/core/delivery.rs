//! Local product delivery. Only the controller uses Git. The proposal and review
//! workers receive bounded JSON. Verification gets a fresh export with no Git
//! metadata. These process boundaries do not replace a trusted sandbox runner.
use super::{
    governance::{Audit, Change, Grade, JsonObject, Policy, product_path},
    read_json, sha, token,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

const REQUEST: usize = 1 << 20;
const REPLY: usize = 1 << 18;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    product: Option<String>,
    repo: PathBuf,
    branch: String,
    paths: Vec<String>,
    worker: PathBuf,
    check: PathBuf,
    reviewer: Option<PathBuf>,
    timeout_secs: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    patch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    approved: bool,
    reason: Option<String>,
}

fn input(bytes: &[u8]) -> Result<File> {
    let mut f = tempfile::tempfile()?;
    f.write_all(bytes)?;
    f.rewind()?;
    Ok(f)
}

/// Never interpret the request, response, or command as shell input. The
/// operator owns the executable and is responsible for its descendants.
fn invoke(exe: &Path, cwd: &Path, request: Value, limit: Duration) -> Result<(bool, Vec<u8>)> {
    let mut bytes = serde_json::to_vec(&request)?;
    bytes.push(b'\n');
    ensure!(bytes.len() <= REQUEST, "delivery request too large");
    let home = tempfile::tempdir()?;
    let mut out = tempfile::tempfile()?;
    let mut child = Command::new(exe)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", home.path())
        .stdin(input(&bytes)?)
        .stdout(out.try_clone()?)
        .stderr(Stdio::null())
        .spawn()
        .context("start delivery adapter")?;
    let status = match child.wait_timeout(limit) {
        Ok(Some(status)) => status,
        result => {
            let _ = child.kill();
            let _ = child.wait();
            result?;
            bail!("delivery adapter timed out")
        }
    };
    ensure!(
        matches!(status.code(), Some(0 | 1)),
        "delivery adapter failed"
    );
    out.rewind()?;
    let mut response = Vec::new();
    out.take(REPLY as u64 + 1).read_to_end(&mut response)?;
    ensure!(response.len() <= REPLY, "delivery response too large");
    Ok((status.success(), response))
}

struct Git<'a>(&'a Path);

impl Git<'_> {
    fn git(&self, args: &[&str]) -> Result<String> {
        self.execute(args, &[], None)
    }

    fn execute(&self, args: &[&str], bytes: &[u8], timestamp: Option<i64>) -> Result<String> {
        let mut cmd = Command::new("git");
        cmd.current_dir(self.0)
            .env_clear()
            .env(
                "PATH",
                std::env::var_os("PATH").context("git requires PATH")?,
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "protocol.allow=never",
                "-c",
                "protocol.file.allow=always",
                "-c",
                "user.name=Factory Controller",
                "-c",
                "user.email=controller@factory.invalid",
                "-c",
                "commit.gpgsign=false",
            ]);
        if let Some(time) = timestamp {
            let date = format!("@{time} +0000");
            cmd.env("GIT_AUTHOR_DATE", &date)
                .env("GIT_COMMITTER_DATE", date);
        }
        let out = cmd.args(args).stdin(input(bytes)?).output()?;
        ensure!(out.status.success(), "delivery git {} failed", args[0]);
        Ok(String::from_utf8(out.stdout)?)
    }

    fn branch(&self, name: &str) -> Result<String> {
        self.git(&["check-ref-format", name])?;
        let rows = self.git(&[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(symref)%00%(worktreepath)",
            name,
        ])?;
        let parts: Vec<_> = rows.trim_end_matches('\n').split('\0').collect();
        ensure!(
            parts.len() == 4 && parts[0] == name && parts[2].is_empty() && parts[3].is_empty(),
            "need an existing integration branch not checked out in any worktree"
        );
        Ok(parts[1].into())
    }

    fn fetch(&self, from: &Git<'_>, revision: &str) -> Result<()> {
        self.git(&[
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            from.0.to_str().context("invalid Git path")?,
            revision,
        ])?;
        Ok(())
    }

    fn files(&self, paths: &[String]) -> Result<Value> {
        let mut files = json!({});
        let mut remaining = REQUEST;
        for path in paths {
            let entry = self.git(&["ls-files", "-s", "-z", "--", path])?;
            let slot = format!(":{path}");
            ensure!(
                (entry.starts_with("100644 ") || entry.starts_with("100755 "))
                    && entry.ends_with(&format!(" 0\t{path}\0"))
                    && entry.matches('\0').count() == 1,
                "delivery requires tracked regular files"
            );
            let size: usize = self.git(&["cat-file", "-s", &slot])?.trim().parse()?;
            remaining = remaining
                .checked_sub(size)
                .context("source files too large")?;
            let data = self.git(&["cat-file", "blob", &slot])?;
            ensure!(!data.contains('\0'), "non-text source file");
            files[path] = Value::String(data);
        }
        Ok(files)
    }

    fn check(&self, exe: &Path, issue: &Value, limit: Duration) -> Result<Option<String>> {
        let tree = tempfile::tempdir()?;
        let prefix = format!(
            "--prefix={}/",
            tree.path().to_str().context("invalid directory")?
        );
        self.git(&["checkout-index", "--all", &prefix])?;
        let (passed, out) = invoke(exe, tree.path(), json!({"issue":issue}), limit)?;
        if passed {
            return Ok(None);
        }
        // A bounded machine-readable reason can guide the next attempt. Do not
        // put the product's raw test logs into the issue or a model request.
        let reason = serde_json::from_slice::<Value>(&out).unwrap_or(Value::Null);
        Ok(Some(
            reason["code"]
                .as_str()
                .filter(|v| token(v))
                .unwrap_or("candidate-failed")
                .into(),
        ))
    }
}

fn load(config: &Path) -> Result<(Config, PathBuf, PathBuf)> {
    let config = config.canonicalize()?;
    let dir = config
        .parent()
        .context("delivery configuration has no parent")?;
    let cfg: Config = read_json(File::open(&config)?, 65536)?;
    let root = dir.join(&cfg.repo).canonicalize()?;
    ensure!(
        root.is_dir()
            && !config.starts_with(&root)
            && Git(&root)
                .git(&["rev-parse", "--show-prefix"])?
                .trim()
                .is_empty(),
        "use a repository root with external operator configuration"
    );
    Ok((cfg, dir.to_path_buf(), root))
}

/// Bind the controller's product identity to the trusted delivery target.
pub fn product(config: &Path) -> Result<String> {
    let cfg: Config = read_json(File::open(config)?, 65536)?;
    let name = cfg.product.unwrap_or_else(|| "product".into());
    ensure!(token(&name), "invalid delivery product");
    Ok(name)
}

/// A review on one branch or with a particular verifier does not transfer to
/// a different configuration. Operator-managed dependencies of these programs
/// must also stay pinned in the deployment.
fn fingerprint(config: &Path, programs: &[&Path]) -> Result<String> {
    let mut records = Vec::new();
    for path in std::iter::once(&config).chain(programs) {
        let mut digest = Sha256::new();
        std::io::copy(&mut File::open(path)?, &mut digest)?;
        records.push((path.canonicalize()?, format!("{:x}", digest.finalize())));
    }
    Ok(sha(&serde_json::to_vec(&records)?))
}

/// Inspect the integration tip without running adapters or updating anything.
pub fn head(config: &Path) -> Result<String> {
    let (cfg, _, root) = load(config)?;
    Git(&root).branch(&format!("refs/heads/{}", cfg.branch))
}

fn stage(source: &Git<'_>, local: &Git<'_>, base: &str) -> Result<()> {
    let format = if base.len() == 64 { "sha256" } else { "sha1" };
    local.git(&[
        "init",
        "-q",
        "--template=",
        &format!("--object-format={format}"),
    ])?;
    local.fetch(source, base)?;
    local.git(&["read-tree", base])?;
    Ok(())
}

/// Scan only tracked blobs at a single integration tip, without a checkout.
pub(super) fn snapshot(config: &Path, product: &str) -> Result<String> {
    let (mut cfg, _, root) = load(config)?;
    cfg.paths.sort();
    cfg.paths.dedup();
    ensure!(
        cfg.product.as_deref().unwrap_or("product") == product
            && (1..=64).contains(&cfg.paths.len())
            && cfg.paths.iter().all(|p| product_path(p)),
        "invalid scan scope"
    );
    let source = Git(&root);
    let base = source.branch(&format!("refs/heads/{}", cfg.branch))?;
    let scratch = tempfile::tempdir()?;
    let local = Git(scratch.path());
    stage(&source, &local, &base)?;
    let files = local.files(&cfg.paths)?;
    Ok(cfg
        .paths
        .iter()
        .map(|p| files[p].as_str().expect("text file"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Hooks can propose or object to a diff. They cannot approve a patch.
pub(super) trait Hooks {
    fn digest(&self) -> &str;
    fn propose(&mut self, request: &Value) -> Result<Option<Vec<u8>>>;
    fn veto(&mut self, point: u8, diff: &str) -> Result<bool>;
    fn check_grant(&self) -> Result<()>;
}

/// Propose, verify and integrate a single issue on an explicitly configured
/// branch. The caller must get independent authorization for the exact Change.
pub fn run(
    config: &Path,
    issue: &Value,
    authorize: impl FnOnce(&Change) -> Result<bool>,
) -> Result<Value> {
    deliver(config, issue, None, None, |_| {}, authorize)
}

/// Persist only an independently verified proposal pending authorization.
/// Replaying the bytes never bypasses reproduction, testing, review or the gate.
pub fn run_cached(
    config: &Path,
    issue: &Value,
    cache: &Path,
    authorize: impl FnOnce(&Change) -> Result<bool>,
) -> Result<Value> {
    run_extended(config, issue, cache, None, |_| {}, authorize)
}

pub(super) fn run_extended(
    config: &Path,
    issue: &Value,
    cache: &Path,
    hooks: Option<&mut dyn Hooks>,
    observe: impl FnOnce(&Value),
    authorize: impl FnOnce(&Change) -> Result<bool>,
) -> Result<Value> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if let Err(err) = builder.create(cache)
        && err.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(err.into());
    }
    let meta = cache.symlink_metadata()?;
    ensure!(meta.is_dir(), "candidate cache must be a private directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            meta.permissions().mode() & 0o077 == 0,
            "candidate cache requires owner-only permissions"
        );
    }
    deliver(config, issue, Some(cache), hooks, observe, authorize)
}

fn pending(path: &Path) -> Result<Option<Vec<u8>>> {
    let meta = match path.symlink_metadata() {
        Ok(info) => info,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(meta.is_file(), "invalid cached proposal");
    let mut bytes = Vec::new();
    File::open(path)?
        .take(REPLY as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= REPLY, "cached proposal too large");
    Ok(Some(bytes))
}

fn deliver(
    config: &Path,
    issue: &Value,
    cache: Option<&Path>,
    mut hooks: Option<&mut dyn Hooks>,
    observe: impl FnOnce(&Value),
    authorize: impl FnOnce(&Change) -> Result<bool>,
) -> Result<Value> {
    let initial_config = fingerprint(config, &[])?;
    let (mut cfg, dir, root) = load(config)?;
    let product = cfg.product.unwrap_or_else(|| "product".into());
    cfg.paths.sort();
    cfg.paths.dedup();
    ensure!(
        token(&product)
            && issue.is_object()
            && (1..=64).contains(&cfg.paths.len())
            && cfg.paths.iter().all(|p| product_path(p)),
        "invalid delivery scope"
    );
    let secs = cfg.timeout_secs.unwrap_or(60);
    ensure!((1..=1800).contains(&secs), "invalid delivery timeout");
    let limit = Duration::from_secs(secs);
    let adapter = |path: &Path| -> Result<PathBuf> {
        let exe = dir.join(path).canonicalize()?;
        ensure!(
            exe.is_file() && !exe.starts_with(&root),
            "keep adapters outside product"
        );
        Ok(exe)
    };
    let worker = adapter(&cfg.worker)?;
    let check = adapter(&cfg.check)?;
    let reviewer = cfg.reviewer.as_deref().map(adapter).transpose()?;
    ensure!(
        worker != check && !reviewer.as_ref().is_some_and(|r| r == &worker),
        "proposal must be independent of verification"
    );
    let mut programs = vec![worker.as_path(), check.as_path()];
    if let Some(exe) = &reviewer {
        programs.push(exe);
    }
    let contract = fingerprint(config, &programs)?;
    ensure!(
        fingerprint(config, &[])? == initial_config,
        "delivery configuration changed"
    );
    let source = Git(&root);
    let branch = format!("refs/heads/{}", cfg.branch);
    let base = source.branch(&branch)?;
    let scratch = tempfile::tempdir()?;
    let local = Git(scratch.path());
    stage(&source, &local, &base)?;
    let files = local.files(&cfg.paths)?;
    if local.check(&check, issue, limit)?.is_none() {
        return Ok(
            json!({"state":"unreproduced","base":base,"feedback":{"code":"baseline-passed"}}),
        );
    }

    let scope = match &hooks {
        Some(h) => sha(&serde_json::to_vec(&(&contract, h.digest()))?),
        None => contract.clone(),
    };
    let key = sha(&serde_json::to_vec(&(issue, &base, &scope))?);
    let entry = cache.map(|dir| dir.join(&key));
    let data = if let Some(cached) = entry.as_deref().map(pending).transpose()?.flatten() {
        cached
    } else {
        let request = json!({"issue":issue,"base":base,"paths":cfg.paths,"files":files});
        if let Some(h) = hooks.as_deref_mut()
            && let Some(data) = h.propose(&request)?
        {
            data
        } else {
            let (ok, data) = invoke(&worker, tempfile::tempdir()?.path(), request, limit)?;
            ensure!(ok, "delivery proposer failed");
            data
        }
    };
    let JsonObject(proposal): JsonObject<Proposal> =
        serde_json::from_slice(&data).context("invalid delivery proposal")?;
    // Apply to the isolated index only. Derive scope from the actual Git diff
    // (including both sides of a rename), never from a worker's claims.
    local.execute(
        &["apply", "--cached", "--whitespace=error-all", "-"],
        proposal.patch.as_bytes(),
        None,
    )?;
    let changes = local.git(&[
        "diff",
        "--cached",
        "--name-only",
        "--no-renames",
        "-z",
        &base,
    ])?;
    let paths: Vec<_> = changes.split_terminator('\0').map(str::to_owned).collect();
    ensure!(
        !paths.is_empty()
            && paths.iter().all(|path| cfg.paths.contains(path))
            && local
                .git(&["diff", "--cached", "--no-renames", "--summary", &base])?
                .is_empty(),
        "out-of-scope or non-regular product change"
    );
    observe(&local.files(&paths)?);
    let tree = local.git(&["write-tree"])?;
    // Identical proposals for the same parent must produce the same ID when
    // retried after a human review.
    let time: i64 = local
        .git(&["show", "-s", "--format=%ct", &base])?
        .trim()
        .parse()?;
    let head = local
        .execute(
            &[
                "commit-tree",
                tree.trim(),
                "-p",
                &base,
                "-m",
                "Factory verified product candidate",
            ],
            &[],
            Some(time.checked_add(1).context("invalid parent time")?),
        )?
        .trim()
        .to_string();
    let outcome = |state: &str, code: &str| json!({"state":state,"base":base,"head":head,"paths":paths,"feedback":{"code":code}});
    let patch = if reviewer.is_some() || hooks.is_some() {
        local.git(&["diff", "--no-ext-diff", "--no-textconv", &base, &head])?
    } else {
        String::new()
    };
    if let Some(h) = hooks.as_deref_mut()
        && h.veto(1, &patch)?
    {
        return Ok(outcome("review-rejected", "runtime-precheck"));
    }
    if let Some(code) = local.check(&check, issue, limit)? {
        return Ok(outcome("test-failed", &code));
    }
    if let Some(exe) = &reviewer {
        let (ok, data) = invoke(
            exe,
            tempfile::tempdir()?.path(),
            json!({"issue":issue,"base":base,"head":head,"paths":paths,"patch":patch}),
            limit,
        )?;
        ensure!(ok, "delivery reviewer failed");
        let JsonObject(review): JsonObject<Review> =
            serde_json::from_slice(&data).context("invalid delivery review")?;
        if !review.approved {
            let reason = review
                .reason
                .as_deref()
                .filter(|s| token(s))
                .unwrap_or("review-rejected");
            return Ok(outcome("review-rejected", reason));
        }
    }
    ensure!(
        fingerprint(config, &programs)? == contract,
        "delivery contract changed during verification"
    );
    if let Some(h) = hooks.as_deref_mut()
        && h.veto(2, &patch)?
    {
        return Ok(outcome("review-rejected", "runtime-postcheck"));
    }
    let change = Change {
        product,
        base: base.clone(),
        head: head.clone(),
        paths: paths.clone(),
        tested_head: head.clone(),
        checks_passed: true,
        audit: Audit {
            head: head.clone(),
            grade: Grade::Medium,
            in_scope: true,
            rationale: format!(
                "Scoped product fix with independent verification, contract {scope}"
            ),
        },
    };
    let gate = Policy::default().merge_gate(&change, None);
    if !gate.allowed() {
        return Ok(outcome("blocked", &gate.reason));
    }
    if !authorize(&change)? {
        let mut result = outcome("blocked", "monitor-denied");
        if let (Some(dir), Some(file)) = (cache, &entry) {
            let mut candidate = tempfile::NamedTempFile::new_in(dir)?;
            candidate.write_all(&data)?;
            candidate.as_file().sync_all()?;
            candidate.persist(file)?;
            result["candidate"] = json!(key);
        }
        return Ok(result);
    }
    // Import only objects. No checkout, refspec, remote, production, or push.
    source.fetch(&local, &head)?;
    ensure!(source.branch(&branch)? == base, "stale integration branch");
    ensure!(
        fingerprint(config, &programs)? == contract,
        "delivery contract changed after authorization"
    );
    if let Some(h) = hooks {
        h.check_grant()?;
    }
    source.git(&["update-ref", "--no-deref", &branch, &head, &base])?;
    // The Git CAS is final even if cache cleanup fails.
    if let Some(path) = entry {
        let _ = fs::remove_file(path);
    }
    Ok(outcome("merged", "accepted"))
}
