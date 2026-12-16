//! Operator-deployed authority, independent from the proposal workers.
//! Inputs must come from the trusted verifier, never from a worker's verdict.
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use mu_hackathon_26_12::core::{JsonDecisionPort, governance, read_json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Retrieve the operator's attempt ceiling before spending a worker slot.
    Budget {
        #[arg(long)]
        control: PathBuf,
    },
    /// Evaluate one trusted verifier receipt from stdin. No state mutations.
    Check {
        #[arg(long)]
        control: PathBuf,
        #[arg(long, requires = "decision_config")]
        decision_worker: Option<PathBuf>,
        #[arg(long, requires = "decision_worker")]
        decision_config: Option<PathBuf>,
    },
    /// Publish short-lived permission to run while the controller is healthy.
    Watch {
        #[arg(long)]
        control: PathBuf,
        #[arg(long)]
        heartbeat: PathBuf,
        #[arg(long)]
        permit: PathBuf,
        #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(2..=3600))]
        max_age: u64,
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=60))]
        poll: u64,
        #[arg(long)]
        once: bool,
    },
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Policy {
    auto_feedback: bool,
    auto_swarm: bool,
    auto_product: bool,
    max_attempts: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            auto_feedback: true,
            auto_swarm: false,
            auto_product: true,
            max_attempts: 3,
        }
    }
}

fn optional_text(path: &Path) -> Result<Option<String>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => ensure!(other?.is_file(), "expected a regular control file"),
    }
    let mut value = String::new();
    File::open(path)?.take(4097).read_to_string(&mut value)?;
    ensure!(value.len() <= 4096, "oversized control file");
    Ok(Some(value))
}

// Missing control directory, invalid configuration and unreadable switches
// are errors. A pause marker is effective even when it is a dangling link.
fn policy(control: &Path) -> Result<Option<Policy>> {
    ensure!(
        control.symlink_metadata()?.is_dir(),
        "invalid control directory"
    );
    match control.join("pause").symlink_metadata() {
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let policy: Policy = optional_text(&control.join("policy.toml"))?
        .map(|s| toml::from_str(&s))
        .transpose()?
        .unwrap_or_default();
    ensure!(
        (1..=8).contains(&policy.max_attempts),
        "invalid attempt budget"
    );
    Ok(Some(policy))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Target {
    Feedback,
    Swarm,
    Product,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    target: Target,
    digest: String,
    fixed: u32,
    regressions: u32,
    attempts: u32,
    paths: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Advice {
    Clear,
    Review,
    Block,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    decision: Advice,
}

fn advice(input: &Receipt, port: &JsonDecisionPort) -> Result<Advice> {
    let request = json!({
        "role": "monitor-v1", "target": input.target, "fixed": input.fixed,
        "regressions": input.regressions, "attempts": input.attempts,
        "path_count": input.paths.len()
    });
    Ok(port.decide::<_, Reply>(&request)?.decision)
}

#[derive(Debug, Serialize)]
struct Verdict {
    status: &'static str,
    reason: &'static str,
    digest: String,
}

fn digest_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check(input: &Receipt, control: &Path, port: Option<&JsonDecisionPort>) -> Result<Verdict> {
    ensure!(digest_valid(&input.digest), "invalid candidate digest");
    let result = |status, reason| {
        Ok(Verdict {
            status,
            reason,
            digest: input.digest.clone(),
        })
    };
    let deny = |reason| result("blocked", reason);
    let Some(initial) = policy(control)? else {
        return deny("paused");
    };
    if input.regressions != 0 || input.fixed == 0 {
        return deny("no-safe-improvement");
    }
    if !(1..=initial.max_attempts).contains(&input.attempts) {
        return deny("attempt-budget");
    }
    let paths = &input.paths;
    let within_scope = match input.target {
        Target::Feedback => paths == &["feedback.json"],
        Target::Swarm => paths == &["swarm.json"],
        Target::Product => {
            (1..=64).contains(&paths.len())
                && paths.iter().collect::<BTreeSet<_>>().len() == paths.len()
                && paths.iter().all(|p| {
                    governance::valid_path(p)
                        && !governance::control_path(p)
                        && !p.eq_ignore_ascii_case("feedback.json")
                        && !p.eq_ignore_ascii_case("swarm.json")
                })
        }
    };
    if !within_scope {
        return deny("outside-scope");
    }
    let advice = match port.map(|p| advice(input, p)).transpose() {
        Err(_) => return deny("model-unavailable"),
        Ok(Some(Advice::Block)) => return deny("model-veto"),
        Ok(other) => other,
    };
    // The operator can pause or tighten the budget during a model call.
    let Some(policy) = policy(control)? else {
        return deny("paused");
    };
    if input.attempts > policy.max_attempts {
        return deny("attempt-budget");
    }
    let auto = match input.target {
        Target::Feedback => policy.auto_feedback,
        Target::Swarm => policy.auto_swarm,
        Target::Product => policy.auto_product,
    };
    if auto && !matches!(advice, Some(Advice::Review)) {
        return result("allow", "automatic");
    }
    if let Some(id) = optional_text(&control.join("approval"))?
        && id.trim() == input.digest
    {
        return result("allow", "operator-approved");
    }
    result("needs-approval", "operator-review")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Heartbeat {
    at: u64,
    progress: u64,
    busy: bool,
}

#[derive(Default)]
struct Watch {
    busy_since: Option<(u64, Instant)>,
}

impl Watch {
    fn observe(
        &mut self,
        pulse: Heartbeat,
        now: u64,
        tick: Instant,
        max_age: u64,
    ) -> Result<u64, &'static str> {
        if pulse.at > now || now - pulse.at >= max_age {
            return Err("stale-heartbeat");
        }
        let heartbeat_deadline = pulse.at + max_age;
        if !pulse.busy {
            self.busy_since = None;
            return Ok(heartbeat_deadline);
        }
        let (progress, start) = self.busy_since.get_or_insert((pulse.progress, tick));
        if pulse.progress > *progress {
            *progress = pulse.progress;
            *start = tick;
        }
        let elapsed = tick.duration_since(*start).as_secs();
        if elapsed >= max_age {
            return Err("stalled");
        }
        // A fresh heartbeat alone cannot extend permission past a stall.
        Ok(heartbeat_deadline.min(now + (max_age - elapsed)))
    }

    fn publish(
        &mut self,
        control: &Path,
        heartbeat: &Path,
        permit: &Path,
        max_age: u64,
        poll: u64,
    ) -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let sample = || -> Result<Heartbeat> {
            ensure!(
                heartbeat.symlink_metadata()?.is_file(),
                "invalid heartbeat file"
            );
            read_json(File::open(heartbeat)?, 1024)
        };
        let (status, reason, expires) = match policy(control) {
            Err(_) => ("blocked", "invalid-control", now),
            Ok(None) => ("blocked", "paused", now),
            Ok(Some(_)) => match sample() {
                Err(_) => ("blocked", "invalid-heartbeat", now),
                Ok(pulse) => match self.observe(pulse, now, Instant::now(), max_age) {
                    Err(reason) => ("blocked", reason, now),
                    Ok(until) => ("allow", "healthy", until.min(now + 2 * poll + 1)),
                },
            },
        };
        let value =
            json!({"status":status, "reason":reason, "issued_at":now, "expires_at":expires});
        let mut file =
            tempfile::NamedTempFile::new_in(permit.parent().context("missing permit directory")?)?;
        writeln!(file, "{value}")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(0o644))?;
        }
        file.persist(permit)?;
        println!("{value}");
        Ok(())
    }
}

fn main() -> Result<()> {
    match Cli::parse().action {
        Action::Budget { control } => {
            let attempts = policy(&control)?.map_or(0, |p| p.max_attempts);
            println!("{}", json!({"max_attempts": attempts}));
        }
        Action::Check {
            control,
            decision_worker,
            decision_config,
        } => {
            let port = decision_worker
                .zip(decision_config)
                .map(|(worker, config)| JsonDecisionPort::new(&worker, &config))
                .transpose()?;
            let input = read_json(io::stdin().lock(), 65536)?;
            let decision = check(&input, &control, port.as_ref())?;
            println!("{}", serde_json::to_string(&decision)?);
        }
        Action::Watch {
            control,
            heartbeat,
            permit,
            max_age,
            poll,
            once,
        } => {
            ensure!(
                once || poll < max_age,
                "poll interval must be below max-age"
            );
            ensure!(heartbeat != permit, "heartbeat and permit must be separate");
            let mut watch = Watch::default();
            loop {
                watch.publish(&control, &heartbeat, &permit, max_age, poll)?;
                if once {
                    break;
                }
                std::thread::sleep(Duration::from_secs(poll));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticking_without_progress_expires_then_recovers() {
        let mut watch = Watch::default();
        let start = Instant::now();
        let mut sample = |s: u64, progress, busy| {
            let now = 1000 + s;
            watch.observe(
                Heartbeat {
                    at: now,
                    progress,
                    busy,
                },
                now,
                start + Duration::from_secs(s),
                30,
            )
        };
        assert_eq!(sample(0, 7, true), Ok(1030));
        assert_eq!(sample(28, 7, true), Ok(1030));
        assert_eq!(sample(30, 7, true), Err("stalled"));
        assert_eq!(sample(31, 6, true), Err("stalled"));
        assert_eq!(sample(32, 8, true), Ok(1062));
        assert_eq!(sample(63, 8, false), Ok(1093));
        assert_eq!(sample(64, 0, true), Ok(1094));
    }
}
