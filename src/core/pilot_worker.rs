//! Tool-free worker protocol for the basket pilot only. The operator, never a
//! report, chooses the executable. Only typed JSON crosses the boundary.
use super::read_json;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    ShowOriginal,
    SubtractOne,
    SubtractTwo,
    SubtractRemoved,
}

impl Rule {
    pub(crate) const fn source(self) -> &'static str {
        match self {
            Self::ShowOriginal => "show-original\n",
            Self::SubtractOne => "subtract-one\n",
            Self::SubtractTwo => "subtract-two\n",
            Self::SubtractRemoved => "subtract-removed\n",
        }
    }

    pub(crate) fn apply(self, total: u32, removed: u32) -> u32 {
        match self {
            Self::ShowOriginal => total,
            Self::SubtractOne => total.saturating_sub(1),
            Self::SubtractTwo => total.saturating_sub(2),
            Self::SubtractRemoved => total.saturating_sub(removed),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Witness {
    pub total: u32,
    pub removed: u32,
    pub expected: u32,
}

impl Witness {
    pub(crate) fn passes(self, r: Rule) -> bool {
        r.apply(self.total, self.removed) == self.expected
    }
}

#[derive(Serialize)]
#[serde(tag = "role", rename_all = "kebab-case")]
pub(crate) enum Request<'a> {
    Prompt {
        prompt: &'a str,
    },
    Reproducer {
        report: Witness,
    },
    Proposer {
        reproduction: Witness,
        failed: &'a [Witness],
        attempted: &'a [Rule],
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reproduction {
    pub confirmed: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Candidate {
    pub rule: Rule,
    source: Option<String>,
}

pub(crate) struct Worker {
    path: PathBuf,
    model_config: Option<PathBuf>,
}

impl Worker {
    pub(crate) fn new(path: &Path) -> Result<Self> {
        let path = path
            .canonicalize()
            .context("resolve operator worker executable")?;
        ensure!(path.is_file(), "worker is not an executable file");
        Ok(Self {
            path,
            model_config: None,
        })
    }

    pub(crate) fn with_model_config(mut self, path: Option<&Path>) -> Result<Self> {
        if let Some(path) = path {
            let path = path.canonicalize().context("locate model configuration")?;
            ensure!(path.is_file(), "model configuration must be a regular file");
            self.model_config = Some(path);
        }
        Ok(self)
    }

    pub(crate) fn propose(&self, request: &Request<'_>) -> Result<Rule> {
        let reply: Candidate = self.call(request)?;
        let expected = self.model_config.as_ref().map(|_| "model");
        ensure!(
            reply.source.as_deref() == expected,
            "worker did not confirm model inference"
        );
        Ok(reply.rule)
    }

    pub(crate) fn call<T: serde::de::DeserializeOwned>(&self, request: &Request<'_>) -> Result<T> {
        let cwd = tempfile::tempdir()?;
        let mut out = tempfile::tempfile()?;
        let mut cmd = Command::new(&self.path);
        cmd.current_dir(cwd.path())
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("HOME", cwd.path())
            .stdin(Stdio::piped())
            .stdout(out.try_clone()?)
            .stderr(Stdio::null());
        if let Some(path) = &self.model_config {
            cmd.env("FACTORY_MODEL_CONFIG", path);
        }
        let mut child = cmd.spawn().context("start operator worker")?;
        let result = (|| -> Result<()> {
            let mut stdin = child.stdin.take().context("worker stdin")?;
            serde_json::to_writer(&mut stdin, request)?;
            stdin.write_all(b"\n")?;
            drop(stdin);
            let deadline = Duration::from_secs(if self.model_config.is_some() { 165 } else { 45 });
            let Some(status) = child.wait_timeout(deadline)? else {
                anyhow::bail!("worker timed out");
            };
            if !status.success() && self.model_config.is_some() {
                anyhow::bail!(
                    "{}",
                    match status.code() {
                        Some(20) => "invalid model configuration or credential file",
                        Some(21) =>
                            "model request failed (endpoint, credentials, quota, or timeout)",
                        Some(22) => "model returned an invalid proposal",
                        _ => "configured model worker exited unsuccessfully",
                    }
                );
            }
            ensure!(status.success(), "worker exited unsuccessfully");
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result?;
        out.rewind()?;
        read_json(out.take(4097), 4096).context("invalid worker reply")
    }
}
