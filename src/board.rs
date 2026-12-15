use crate::core::{bounded_line, clock};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Map, Value, json};
use std::{
    fs::{File, Metadata},
    io::{BufReader, Read},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};
use wait_timeout::ChildExt;

pub fn atom(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub fn run_id(path: &Path) -> Result<&str> {
    path.parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .context("provide --run or a named parent directory")
}
fn publish(c: &Connection, run: &str, origin: &str, pos: usize, raw: &Value) -> Result<bool> {
    let event = raw["event"].as_str().context("invalid board event")?;
    if !matches!(
        event,
        "run_start"
            | "plan"
            | "preflight"
            | "lane_start"
            | "lane_retry"
            | "lane_handoff"
            | "lane_done"
            | "verify_start"
            | "verdict"
            | "fix_round"
            | "merged"
            | "run_end"
    ) {
        return Ok(false);
    }
    let ts = raw["ts"]
        .as_str()
        .filter(|s| s.len() <= 40)
        .context("invalid board timestamp")?;
    let at = chrono::DateTime::parse_from_rfc3339(ts)
        .context("invalid board timestamp")?
        .with_timezone(&chrono::Utc)
        .to_rfc3339();
    let mut data = Map::new();
    for k in [
        "lane", "harness", "model", "from", "to", "source", "status", "seat", "verdict", "role",
    ] {
        if raw[k].as_str().is_some_and(atom) {
            data.insert(k.into(), raw[k].clone());
        }
    }
    for k in ["chars", "elapsed_s", "files", "round"] {
        if raw[k].as_f64().is_some_and(|v| (0.0..=1e12).contains(&v)) {
            data.insert(k.into(), raw[k].clone());
        }
    }
    for k in ["ok", "merged"] {
        if raw[k].is_boolean() {
            data.insert(k.into(), raw[k].clone());
        }
    }
    if let Some(lanes) = raw["lanes"].as_array() {
        data.insert(
            "lanes".into(),
            json!(
                lanes
                    .iter()
                    .take(30)
                    .filter(|x| x.as_str().is_some_and(atom))
                    .collect::<Vec<_>>()
            ),
        );
    }
    let detail = Value::Object(data).to_string();
    let prior = c
        .query_row(
            "SELECT at,event,details FROM swarm_board WHERE run=? AND origin=? AND position=?",
            params![run, origin, pos],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some(old) = prior {
        ensure!(
            (old.0.as_str(), old.1.as_str(), old.2.as_str())
                == (at.as_str(), event, detail.as_str()),
            "board source changed at a previously imported position"
        );
        return Ok(false);
    }
    c.execute(
        "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
        params![run, origin, pos, at, event, detail],
    )?;
    Ok(true)
}
pub fn import(c: &mut Connection, path: &Path, run: Option<&str>) -> Result<Value> {
    let run = match run {
        Some(s) => s,
        None => run_id(path)?,
    };
    ensure!(atom(run), "invalid run id");
    let mut feed = BufReader::new(File::open(path)?);
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut added = 0;
    for pos in 1..=20_001 {
        let raw = bounded_line(&mut feed, 65_535)?;
        if raw.is_empty() {
            break;
        }
        ensure!(pos <= 20_000, "board import exceeds size limit");
        if !raw.ends_with(b"\n") {
            break;
        }
        let event: Value = serde_json::from_slice(&raw)
            .map_err(|_| anyhow::anyhow!("invalid board event at line {pos}"))?;
        if publish(&t, run, "harness", pos, &event).with_context(|| format!("board line {pos}"))? {
            added += 1;
        }
    }
    t.commit()?;
    Ok(json!({"run":run,"imported":added}))
}
pub fn read(
    c: &Connection,
    run: Option<&str>,
    after: u64,
    limit: usize,
    recent: bool,
) -> Result<Vec<Value>> {
    ensure!(
        run.is_none_or(atom) && (1..=1000).contains(&limit),
        "invalid board query"
    );
    let order = if recent { "DESC" } else { "ASC" };
    let mut q=c.prepare(&format!("SELECT seq,run,origin,at,event,details FROM swarm_board WHERE seq > ? AND (? IS NULL OR run=?) ORDER BY seq {order} LIMIT ?"))?;
    let mut rows = q.query(params![after, run, run, limit])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let raw: String = r.get(5)?;
        let details: Map<String, Value> = serde_json::from_str(&raw).unwrap_or_default();
        let mut item = json!({"seq":r.get::<_,u64>(0)?,"run":r.get::<_,String>(1)?,"origin":r.get::<_,String>(2)?,
            "at":r.get::<_,String>(3)?,"event":r.get::<_,String>(4)?});
        item.as_object_mut().unwrap().extend(details);
        out.push(item);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessingReport {
    pub run: String,
    pub started_at: String,
    pub event_total: usize,
    pub event_counts: Vec<(String, usize)>,
    pub last_event: String,
    pub last_at: String,
    pub learned_rules: Vec<String>,
}

fn push_rule(rules: &mut Vec<String>, raw: &str) {
    let trimmed = raw.trim();
    if !trimmed.is_empty() && !rules.iter().any(|existing| existing == trimmed) {
        rules.push(trimmed.to_owned());
    }
}

pub fn latest_run_report(c: &Connection) -> Result<Option<ProcessingReport>> {
    let Some(run) = c
        .query_row(
            "SELECT run FROM swarm_board ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let mut q =
        c.prepare("SELECT at,event,details FROM swarm_board WHERE run=? ORDER BY seq ASC")?;
    let mut rows = q.query([&run])?;
    let mut started_at: Option<String> = None;
    let mut first_at: Option<String> = None;
    let mut event_total = 0usize;
    let mut event_counts: Vec<(String, usize)> = Vec::new();
    let mut last_event = String::new();
    let mut last_at = String::new();
    let mut learned_rules: Vec<String> = Vec::new();
    while let Some(r) = rows.next()? {
        let at: String = r.get(0)?;
        let event: String = r.get(1)?;
        let raw_details: String = r.get(2)?;
        if first_at.is_none() {
            first_at = Some(at.clone());
        }
        if event == "run_start" && started_at.is_none() {
            started_at = Some(at.clone());
        }
        event_total += 1;
        if let Some((_, count)) = event_counts.iter_mut().find(|(name, _)| name == &event) {
            *count += 1;
        } else {
            event_counts.push((event.clone(), 1));
        }
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_details) {
            for key in ["learned_rule", "learned_rules", "rule", "rules"] {
                match map.get(key) {
                    Some(Value::String(s)) => push_rule(&mut learned_rules, s),
                    Some(Value::Array(items)) => {
                        for item in items {
                            if let Value::String(s) = item {
                                push_rule(&mut learned_rules, s);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        last_event = event;
        last_at = at;
    }
    if event_total == 0 {
        return Ok(None);
    }
    Ok(Some(ProcessingReport {
        run,
        started_at: started_at.or(first_at).unwrap_or_default(),
        event_total,
        event_counts,
        last_event,
        last_at,
        learned_rules,
    }))
}

pub fn plan(c: &mut Connection, harness: &Path, workspace: &Path, task: &str) -> Result<Value> {
    ensure!(
        harness.is_file() && harness.file_name().is_some_and(|n| n == "swarm-run.mjs"),
        "pass a trusted local swarm-run.mjs"
    );
    ensure!(
        workspace.is_dir() && !task.trim().is_empty() && task.chars().count() <= 2000,
        "invalid workspace or task"
    );
    let run = format!("plan-{}", uuid::Uuid::new_v4().simple());
    let mut pos = 0;
    let mut record = |mut data: Value| -> Result<()> {
        pos += 1;
        data["ts"] = json!(clock());
        let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        publish(&t, &run, "factory", pos, &data)?;
        t.commit()?;
        Ok(())
    };
    record(json!({"event":"run_start"}))?;
    let result = (|| -> Result<Value> {
        let tmp = tempfile::tempdir()?;
        let mut cmd = Command::new("node");
        cmd.arg(harness.canonicalize()?)
            .arg("--dir")
            .arg(workspace.canonicalize()?)
            .args([
                "--task",
                task,
                "--permissions",
                "readonly",
                "--dry-run",
                "--json",
            ])
            .env_clear()
            .env("SWARM_RUNS_DIR", tmp.path())
            .current_dir(tmp.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null());
        for key in ["HOME", "PATH", "SYSTEMROOT"] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        let mut child = cmd.spawn()?;
        let pipe = child.stdout.take().context("no stdout")?;
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.take(1_048_577).read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        });
        let Some(status) = child.wait_timeout(Duration::from_secs(30))? else {
            let _ = child.kill();
            let _ = child.wait();
            bail!("dry run timed out");
        };
        ensure!(status.success(), "planning failed");
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !reader.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        ensure!(reader.is_finished(), "planning output did not close");
        let bytes = reader
            .join()
            .map_err(|_| anyhow::anyhow!("planning output unavailable"))??;
        ensure!(bytes.len() <= 1_048_576, "planning output too large");
        let data: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            data["dry_run"] == true && data["permissions"] == "readonly",
            "not a confirmed read-only dry run"
        );
        Ok(data)
    })();
    let validated = result.and_then(|data| {
        let seats = data["preflight"]
            .as_array()
            .context("invalid preflight result")?;
        ensure!(
            (1..=16).contains(&seats.len())
                && seats
                    .iter()
                    .all(|x| x["role"].as_str().is_some_and(atom) && x["ok"].is_boolean()),
            "invalid preflight result"
        );
        Ok(seats.clone())
    });
    match validated {
        Ok(seats) => {
            record(json!({"event":"plan","source":"harness-dry-run"}))?;
            for s in &seats {
                record(
                    json!({"event":"preflight","role":s["role"],"harness":s["harness"],"model":s["model"],"ok":s["ok"]}),
                )?;
            }
            let ready = seats.iter().all(|s| s["ok"] == true);
            record(json!({"event":"run_end","status":if ready{"planned"}else{"missing-seats"}}))?;
            Ok(json!({"run":run,"dry_run":true,"seats_ready":ready}))
        }
        Err(_) => {
            record(json!({"event":"run_end","status":"failed"}))?;
            bail!("swarm-harness dry run failed (board run: {run})");
        }
    }
}
pub fn stamp(meta: &Metadata) -> (u64, Option<SystemTime>, u64) {
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let identity = 0;
    (meta.len(), meta.modified().ok(), identity)
}
