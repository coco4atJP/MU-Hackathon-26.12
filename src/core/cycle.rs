//! Persistent control loop. Observations, learning and delivery share evidence,
//! but never an authority to change the evaluator or write to a deployed product.
mod authority;
mod jobs;
mod learn;

use super::{
    Baseline, DecisionModel, Event, RemoteTriage, db, model_worker::Worker, personas, put,
    read_json, sha, sync_with_model, token,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    worker: PathBuf,
    config: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Triage {
    worker: PathBuf,
    config: PathBuf,
    signal_map: PathBuf,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    id: String,
    area: String,
    code: String,
    worker: PathBuf,
    #[serde(default)]
    allowed: Vec<String>,
    #[serde(default)]
    steps: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Route {
    area: String,
    code: String,
    delivery: PathBuf,
    personas: Vec<String>,
}
impl Route {
    fn key(&self) -> String {
        format!("{}/{}", self.area, self.code)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    product: String,
    control: PathBuf,
    #[serde(default)]
    monitor: PathBuf,
    watch: Option<authority::Watch>,
    monitor_model: Option<Model>,
    strategy_model: Option<Model>,
    #[serde(skip)]
    cache: PathBuf,
    triage: Option<Triage>,
    #[serde(default)]
    probes: Vec<Probe>,
    #[serde(default)]
    routes: Vec<Route>,
}

impl Config {
    fn load(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let base = path.parent().context("cycle config directory")?;
        let mut cfg: Self = read_json(fs::File::open(&path)?, 65536)?;
        ensure!(
            token(&cfg.product)
                && cfg.routes.len() <= 64
                && cfg.probes.len() <= 32
                && !(cfg.probes.is_empty() && cfg.routes.is_empty()),
            "invalid product or cycle size"
        );
        cfg.control = base.join(cfg.control);
        cfg.monitor = if cfg.monitor.as_os_str().is_empty() {
            std::env::current_exe()?.with_file_name("factory-monitor")
        } else {
            base.join(cfg.monitor)
        };
        ensure!(
            cfg.monitor.is_file(),
            "build and install factory-monitor next to factory"
        );
        if let Some(w) = &mut cfg.watch {
            w.permit = base.join(&w.permit);
            w.heartbeat = base.join(&w.heartbeat);
            ensure!(
                w.permit != w.heartbeat && !w.heartbeat.starts_with(&cfg.control),
                "heartbeat must be separate from control and permit"
            );
        }
        for m in [&mut cfg.monitor_model, &mut cfg.strategy_model]
            .into_iter()
            .flatten()
        {
            m.worker = base.join(&m.worker);
            m.config = base.join(&m.config);
        }
        if let Some(m) = &mut cfg.triage {
            m.worker = base.join(&m.worker);
            m.config = base.join(&m.config);
            m.signal_map = base.join(&m.signal_map);
        }
        let mut ids = BTreeSet::new();
        for p in &mut cfg.probes {
            ensure!(
                token(&p.id) && token(&p.area) && token(&p.code) && ids.insert(p.id.clone()),
                "invalid or duplicate probe"
            );
            p.worker = base.join(&p.worker);
            ensure!(
                (p.allowed.is_empty() && p.steps.is_empty())
                    || ((1..=32).contains(&p.allowed.len())
                        && p.allowed.iter().all(|a| token(a))
                        && p.allowed.iter().collect::<BTreeSet<_>>().len() == p.allowed.len()
                        && p.valid(&p.steps)),
                "invalid probe actions"
            );
        }
        let mut keys = BTreeSet::new();
        for r in &mut cfg.routes {
            ensure!(
                token(&r.area)
                    && token(&r.code)
                    && keys.insert(r.key())
                    && (1..=3).contains(&r.personas.len())
                    && r.personas.iter().collect::<BTreeSet<_>>().len() == r.personas.len()
                    && r.personas
                        .iter()
                        .all(|id| personas::ROSTER.iter().any(|p| p.id == id)),
                "invalid or duplicate route/persona"
            );
            r.delivery = base.join(&r.delivery);
        }
        Ok(cfg)
    }
}

fn record(
    c: &Connection,
    source: &str,
    area: &str,
    code: &str,
    evidence: &str,
    detail: &Value,
) -> Result<()> {
    c.execute("INSERT OR IGNORE INTO cycle_evidence(at,source,area,code,evidence,detail) VALUES (?,?,?,?,?,?)",
        params![now(),source,area,code,evidence,detail.to_string()])?;
    Ok(())
}

fn summary(c: &Connection, state: &str) -> Result<Value> {
    let mut summary = json!({"state":state,"at":now()});
    for (key, sql) in [
        (
            "feedback_version",
            "SELECT COUNT(*) FROM cycle_revisions WHERE target='feedback'",
        ),
        (
            "swarm_version",
            "SELECT COUNT(*) FROM cycle_revisions WHERE target='swarm'",
        ),
        (
            "findings",
            "SELECT COUNT(*) FROM cycle_evidence WHERE source IN ('probe','test','review')",
        ),
        ("attempts", "SELECT COUNT(*) FROM cycle_attempts"),
        (
            "merges",
            "SELECT COUNT(*) FROM cycle_jobs WHERE state='merged'",
        ),
        (
            "pending",
            "SELECT (SELECT COUNT(*) FROM cycle_jobs WHERE state IN ('queued','running','waiting','committing')) + (SELECT COUNT(*) FROM cycle_changes WHERE status='needs-approval')",
        ),
    ] {
        summary[key] = json!(c.query_row(sql, [], |r| r.get::<_, i64>(0))?);
    }
    c.execute(
        "INSERT OR REPLACE INTO cycle_status VALUES(1,?)",
        [summary.to_string()],
    )?;
    c.execute("INSERT INTO runtime_state VALUES(1,?,NULL,0) ON CONFLICT(id) DO UPDATE SET heartbeat=excluded.heartbeat",[now()])?;
    Ok(summary)
}

pub fn status(path: &Path) -> Result<Value> {
    let mut c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = c.transaction()?;
    let raw: String = tx
        .query_row("SELECT summary FROM cycle_status WHERE id=1", [], |r| {
            r.get(0)
        })
        .context("no cycle recorded")?;
    let mut result = json!({"summary":serde_json::from_str::<Value>(&raw)?});
    for (k, query) in [
        (
            "changes",
            "SELECT json_object('target',target,'slot',slot,'digest',digest,'status',status,'reason',reason,'previous',previous,'proposed',proposed,'assessment',json(assessment),'evidence',evidence) FROM cycle_changes ORDER BY status='needs-approval' DESC, rowid DESC LIMIT 64",
        ),
        (
            "jobs",
            "SELECT json_object('job',job,'area',area,'code',code,'state',state,'attempts',attempts,'previous',json(previous),'receipt',json(receipt)) FROM cycle_jobs ORDER BY state='waiting' DESC, rowid DESC LIMIT 64",
        ),
        (
            "evidence",
            "SELECT json_object('at',at,'source',source,'area',area,'code',code,'evidence',evidence,'detail',json(detail)) FROM cycle_evidence ORDER BY id DESC LIMIT 32",
        ),
    ] {
        let mut stmt = tx.prepare(query)?;
        let mut rows = stmt.query([])?;
        let mut items = Vec::new();
        while let Some(r) = rows.next()? {
            items.push(serde_json::from_str::<Value>(&r.get::<_, String>(0)?)?);
        }
        result[k] = Value::Array(items);
    }
    Ok(result)
}

fn tick(c: &mut Connection, cfg: &Config, model: &dyn DecisionModel, tick: u64) -> Result<Value> {
    let progress = tick * 5;
    cfg.heartbeat(progress, false)?;
    if !cfg.permitted()? {
        return Ok(json!({"summary":summary(c,"paused")?}));
    }
    summary(c, "running")?;
    cfg.heartbeat(progress + 1, true)?;
    let reverted = learn::revert(c, cfg)?;
    let probes = learn::explore(c, cfg)?;
    cfg.heartbeat(progress + 2, true)?;
    sync_with_model(c, model)?;
    cfg.heartbeat(progress + 3, true)?;
    let delivery = jobs::dispatch(c, cfg, model.classifier_id())?;
    cfg.heartbeat(progress + 4, true)?;
    let changes = learn::improve(c, cfg)?;
    let blocked =
        delivery["state"] == "blocked" || changes.iter().any(|v| v["status"] == "blocked");
    let state = if blocked {
        "blocked"
    } else if delivery.is_null() && changes.is_empty() && probes.is_empty() {
        "idle"
    } else {
        "running"
    };
    Ok(
        json!({"summary":summary(c,state)?,"probes":probes,"delivery":delivery,"changes":changes,"reverted":reverted}),
    )
}

pub fn run(
    path: &Path,
    config: &Path,
    once: bool,
    poll: u64,
    require_watch: bool,
) -> Result<Option<Value>> {
    let mut cfg = Config::load(config)?;
    ensure!(
        !require_watch || cfg.watch.is_some(),
        "this service requires a live independent monitor"
    );
    let model = cfg
        .triage
        .as_ref()
        .map(|t| RemoteTriage::new(&t.worker, &t.config, &t.signal_map))
        .transpose()?;
    let model: &dyn DecisionModel = model
        .as_ref()
        .map_or(&Baseline as &dyn DecisionModel, |m| m);
    let mut c = db(path)?;
    let mut name = path.canonicalize()?.into_os_string();
    let mut cache = name.clone();
    cache.push(".candidates");
    cfg.cache = cache.into();
    name.push(".cycle-lock");
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(name)?;
    lock.try_lock()
        .context("a controller is already running for this DB")?;
    c.execute_batch(include_str!("cycle/schema.sql"))?;
    crate::feedback::bind_product(&c, &cfg.product)?;
    let mut n = 0;
    loop {
        n += 1;
        let outcome = tick(&mut c, &cfg, model, n);
        cfg.heartbeat(n * 5 + 5, false)?;
        match outcome {
            Ok(value) if once => return Ok(Some(value)),
            Ok(value) => println!("{value}"),
            Err(error) => {
                summary(&c, "error")?;
                if once {
                    return Err(error);
                }
                eprintln!("cycle failed: {error:#}");
            }
        }
        std::thread::sleep(Duration::from_secs(poll));
    }
}
