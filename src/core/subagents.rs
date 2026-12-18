//! Operator-configured sub-agent bridges used by the local dialogue.
//!
//! A bridge receives one bounded JSON request on stdin and returns
//! `{"reply":"..."}` on stdout. It runs without the Factory environment or
//! database access. The conversation is never given approval authority: a
//! reply can only become a message in the thread.
use super::read_json;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

const MAX_AGENTS: usize = 16;
// Twenty max-length messages and the human mandate can exceed 32 KiB when
// written in UTF-8, so the request envelope allows a full history.
const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_REPLY_BYTES: u64 = 32 * 1024;
const MAX_REPLY_CHARS: usize = 4000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    default: Option<String>,
    agents: Vec<RawAgent>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgent {
    id: String,
    label: String,
    command: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default = "default_timeout")]
    timeout_secs: u64,
}

fn default_timeout() -> u64 {
    120
}

#[derive(Clone)]
struct Agent {
    id: String,
    label: String,
    command: PathBuf,
    args: Vec<String>,
    timeout: Duration,
}

#[derive(Clone)]
pub struct Registry {
    default: String,
    agents: Vec<Agent>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            default: "factory".into(),
            agents: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    reply: String,
}

impl Registry {
    pub fn load(path: &Path) -> Result<Self> {
        let path = path.canonicalize().context("resolve agent configuration")?;
        ensure!(path.is_file(), "agent configuration must be a regular file");
        let config: Config = read_json(File::open(&path)?, 65_536)?;
        ensure!(
            !config.agents.is_empty() && config.agents.len() <= MAX_AGENTS,
            "configure one or more sub-agents (at most 16)"
        );
        let mut agents = Vec::with_capacity(config.agents.len());
        for raw in config.agents {
            ensure!(
                valid_id(&raw.id) && raw.id != "factory",
                "invalid or reserved sub-agent id"
            );
            ensure!(
                !raw.label.trim().is_empty()
                    && raw.label.chars().count() <= 40
                    && !raw
                        .label
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '<' | '>' | '`')),
                "invalid sub-agent label"
            );
            ensure!(
                raw.args.len() <= 16
                    && raw.args.iter().all(|arg| {
                        arg.len() <= 512 && !arg.chars().any(|c| c == '\0' || c.is_control())
                    }),
                "invalid sub-agent arguments"
            );
            ensure!(
                (5..=300).contains(&raw.timeout_secs),
                "sub-agent timeout must be 5-300 seconds"
            );
            let command = raw
                .command
                .canonicalize()
                .context("resolve sub-agent command")?;
            ensure!(
                command.is_file() && command.is_absolute(),
                "sub-agent command must be an absolute executable file"
            );
            ensure!(
                !agents.iter().any(|a: &Agent| a.id == raw.id),
                "duplicate sub-agent id"
            );
            agents.push(Agent {
                id: raw.id,
                label: raw.label.trim().to_owned(),
                command,
                args: raw.args,
                timeout: Duration::from_secs(raw.timeout_secs),
            });
        }
        let default = config.default.unwrap_or_else(|| "factory".into());
        ensure!(
            default == "factory" || agents.iter().any(|a| a.id == default),
            "default agent is not configured"
        );
        Ok(Self { default, agents })
    }

    pub fn default_id(&self) -> &str {
        &self.default
    }

    pub fn contains(&self, id: &str) -> bool {
        id == "factory" || self.agents.iter().any(|agent| agent.id == id)
    }

    pub fn label(&self, id: &str) -> Option<&str> {
        if id == "factory" {
            Some("Factory（ローカル）")
        } else {
            self.agents
                .iter()
                .find(|agent| agent.id == id)
                .map(|agent| agent.label.as_str())
        }
    }

    pub fn listing(&self) -> Value {
        let mut items = vec![json!({
            "id": "factory",
            "label": "Factory（ローカル）",
            "kind": "local"
        })];
        for agent in &self.agents {
            items.push(json!({
                "id": agent.id,
                "label": agent.label,
                "kind": "subagent"
            }));
        }
        json!({"default": self.default, "items": items})
    }

    /// Run the configured bridge and return only its text reply.
    pub fn run(&self, id: &str, request: &Value) -> Result<String> {
        let agent = self
            .agents
            .iter()
            .find(|agent| agent.id == id)
            .with_context(|| format!("unknown sub-agent: {id}"))?;
        let mut payload = serde_json::to_vec(request)?;
        payload.push(b'\n');
        ensure!(
            payload.len() <= MAX_REQUEST_BYTES,
            "sub-agent request exceeds size limit"
        );

        let mut input = tempfile::tempfile()?;
        input.write_all(&payload)?;
        input.rewind()?;
        let mut output = tempfile::tempfile()?;
        let cwd = tempfile::tempdir()?;
        let mut command = Command::new(&agent.command);
        command
            .args(&agent.args)
            .current_dir(cwd.path())
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("HOME", cwd.path())
            .env("TMPDIR", cwd.path())
            .stdin(Stdio::from(input))
            .stdout(output.try_clone()?)
            .stderr(Stdio::null());
        let mut child = command.spawn().context("start sub-agent")?;
        let Some(status) = child.wait_timeout(agent.timeout)? else {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("sub-agent timed out: {}", agent.id);
        };
        if !status.success() {
            anyhow::bail!("sub-agent exited unsuccessfully: {}", agent.id);
        }
        output.rewind()?;
        let reply: Reply = read_json(output.take(MAX_REPLY_BYTES + 1), MAX_REPLY_BYTES)?;
        let reply = reply.reply.trim().to_owned();
        ensure!(
            !reply.is_empty()
                && reply.chars().count() <= MAX_REPLY_CHARS
                && !reply
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
            "invalid sub-agent reply"
        );
        Ok(reply)
    }
}

fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(root: &Path, body: &str) -> PathBuf {
        let path = root.join("bridge.py");
        std::fs::write(&path, body).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o700);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    fn config(root: &Path, command: &Path, default: &str) -> PathBuf {
        let path = root.join("agents.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&json!({
                "default": default,
                "agents": [{
                    "id": "grokbot",
                    "label": "GrokBot",
                    "command": command,
                    "timeout_secs": 5
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        path
    }

    #[test]
    fn loads_listing_and_reserves_the_local_agent() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("x");
        std::fs::create_dir(&dir).unwrap();
        let bridge = script(&dir, "#!/usr/bin/python3\n");
        let path = config(root.path(), &bridge, "grokbot");
        let registry = Registry::load(&path).unwrap();
        assert_eq!(registry.default_id(), "grokbot");
        assert_eq!(registry.label("grokbot"), Some("GrokBot"));
        assert_eq!(registry.label("factory"), Some("Factory（ローカル）"));
        let listing = registry.listing();
        assert_eq!(listing["items"].as_array().unwrap().len(), 2);
        assert_eq!(listing["items"][1]["kind"], "subagent");
    }

    #[test]
    fn rejects_unknown_default_and_relative_command() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("x");
        std::fs::create_dir(&dir).unwrap();
        let bridge = script(&dir, "#!/usr/bin/python3\n");
        assert!(Registry::load(&config(root.path(), &bridge, "muse")).is_err());
        let path = root.path().join("relative.json");
        std::fs::write(
            &path,
            r#"{"agents":[{"id":"grokbot","label":"GrokBot","command":"bridge.py"}]}"#,
        )
        .unwrap();
        assert!(Registry::load(&path).is_err());
    }

    #[test]
    fn runs_a_bounded_bridge_and_returns_only_the_reply() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("x");
        std::fs::create_dir(&dir).unwrap();
        let bridge = script(
            &dir,
            "#!/usr/bin/python3\nimport json,sys\nr=json.load(sys.stdin)\nprint(json.dumps({'reply':'委任: '+r['messages'][-1]['content']+' / pending='+str(r['context']['pending_count'])}))\n",
        );
        let registry = Registry::load(&config(root.path(), &bridge, "grokbot")).unwrap();
        let request = json!({
            "protocol": "factory-subagent-v1",
            "messages": [{"role": "assistant", "content": "前回"}, {"role": "user", "content": "下書きを調査して"}],
            "context": {"pending_count": 2, "goal": {"long_term_goal": "消さない"}}
        });
        let reply = registry.run("grokbot", &request).unwrap();
        assert_eq!(reply, "委任: 下書きを調査して / pending=2");
    }

    #[test]
    fn rejects_malformed_bridge_output() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("x");
        std::fs::create_dir(&dir).unwrap();
        let bridge = script(&dir, "#!/usr/bin/python3\nprint('not json')\n");
        let registry = Registry::load(&config(root.path(), &bridge, "grokbot")).unwrap();
        assert!(
            registry
                .run("grokbot", &json!({"messages": [], "context": {}}))
                .is_err()
        );
    }
}
