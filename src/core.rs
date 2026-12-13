use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, Read},
    path::Path,
    time::Duration,
};

pub const DATABASE_VERSION: i64 = 1;
pub const BASE: &str = "exact-v1";
pub const NEXT: &str = "timeout-alias-v2";
pub const EVAL: &[u8] = include_bytes!("../fixtures/eval.json");
pub const EXAMPLE: &[u8] = include_bytes!("../fixtures/example.jsonl");

pub fn db(path: &Path) -> Result<Connection> {
    let mut c = Connection::open(path)?;
    c.busy_timeout(Duration::from_secs(5))?;
    if !expected_database(&c)? {
        let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !expected_database(&t)? {
            let has_tables: bool = t.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
                [],
                |r| r.get(0),
            )?;
            ensure!(
                !has_tables,
                "existing database is not the Rust Factory schema; use a new --db"
            );
            t.execute_batch(include_str!("schema.sql"))?;
            t.pragma_update(None, "user_version", DATABASE_VERSION)?;
        }
        t.commit()?;
    }
    Ok(c)
}

pub fn expected_database(c: &Connection) -> Result<bool> {
    let version: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(
        matches!(version, 0 | DATABASE_VERSION),
        "unsupported database schema version"
    );
    Ok(version == DATABASE_VERSION)
}
pub fn token(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && (s.as_bytes()[0].is_ascii_lowercase() || s.as_bytes()[0].is_ascii_digit())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}
pub fn clock() -> String {
    chrono::Utc::now().to_rfc3339()
}
pub fn sha(input: &[u8]) -> String {
    format!("{:x}", Sha256::digest(input))
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub event_id: String,
    pub source: String,
    pub area: String,
    pub code: String,
}
impl Event {
    fn validate(&self) -> Result<()> {
        ensure!(
            [&self.event_id, &self.source, &self.area, &self.code]
                .into_iter()
                .all(|s| token(s))
                && matches!(
                    self.source.as_str(),
                    "runtime" | "human" | "interaction" | "review"
                )
                && (self.source != "interaction"
                    || matches!(self.code.as_str(), "repeated-press" | "blocked-action")),
            "invalid event schema"
        );
        Ok(())
    }
}
pub fn put(c: &Connection, e: &Event) -> Result<bool> {
    e.validate()?;
    let n = c.execute(
        "INSERT OR IGNORE INTO events VALUES (?,?,?,?)",
        params![e.event_id, e.source, e.area, e.code],
    )?;
    if n == 0 {
        let old = c.query_row(
            "SELECT source,area,code FROM events WHERE event_id=?",
            [&e.event_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )?;
        ensure!(
            (&old.0, &old.1, &old.2) == (&e.source, &e.area, &e.code),
            "event ID reused with different data"
        );
    }
    Ok(n != 0)
}

pub fn bounded_line<R: BufRead>(input: &mut R, max: u64) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    input.take(max + 2).read_until(b'\n', &mut line)?;
    ensure!(
        line.len() <= max as usize + usize::from(line.ends_with(b"\n")),
        "line exceeds size limit"
    );
    Ok(line)
}

pub fn collect(c: &mut Connection, mut input: impl BufRead) -> Result<Value> {
    let mut added = 0;
    let mut duplicates = 0;
    for i in 1.. {
        let raw = bounded_line(&mut input, 1024).with_context(|| format!("line {i}"))?;
        if raw.is_empty() {
            break;
        }
        if raw.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let e: Event = serde_json::from_slice(&raw)
            .map_err(|_| anyhow::anyhow!("line {i}: invalid event schema"))?;
        let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if put(&t, &e).with_context(|| format!("line {i}"))? {
            added += 1;
        } else {
            duplicates += 1;
        }
        t.commit()?;
    }
    Ok(json!({"added":added,"duplicates":duplicates}))
}
pub fn policy(c: &Connection) -> Result<String> {
    let p: String = c.query_row("SELECT policy FROM config WHERE slot=1", [], |r| r.get(0))?;
    ensure!(matches!(p.as_str(), BASE | NEXT), "unknown policy");
    Ok(p)
}
fn normalized<'a>(p: &str, code: &'a str) -> &'a str {
    if p == NEXT && code == "request-timeout" {
        "network-timeout"
    } else {
        code
    }
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Difficulty {
    Small,
    Medium,
    Large,
    Unknown,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    Low,
    Medium,
    High,
    Unknown,
}
#[derive(Serialize)]
pub struct Decision {
    pub difficulty: Difficulty,
    pub threat: Level,
    pub importance: Level,
    pub rationale: String,
    pub classifier: String,
}
pub trait DecisionModel {
    fn classify(&self, area: &str, code: &str, count: usize) -> Decision;
}
pub struct Baseline;
impl DecisionModel for Baseline {
    fn classify(&self, _: &str, _: &str, _: usize) -> Decision {
        Decision {
            difficulty: Difficulty::Unknown,
            threat: Level::Unknown,
            importance: Level::Unknown,
            rationale: "Recurrence observed; impact and implementation evidence missing.".into(),
            classifier: "abstaining-baseline-v1".into(),
        }
    }
}
impl Decision {
    pub fn queue(&self) -> &'static str {
        if matches!(self.threat, Level::High | Level::Unknown)
            || matches!(self.importance, Level::Unknown)
        {
            "needs-triage"
        } else if matches!(self.difficulty, Difficulty::Unknown) {
            "needs-scoping"
        } else if matches!(self.importance, Level::High) {
            "prioritized-backlog"
        } else {
            "backlog"
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCheck {
    queue: String,
    reviewed_head: String,
    checked_head: String,
    required_checks_green: bool,
    authorized: bool,
}
impl MergeCheck {
    pub fn ready(&self) -> bool {
        matches!(self.queue.as_str(), "backlog" | "prioritized-backlog")
            && !self.reviewed_head.is_empty()
            && self.reviewed_head == self.checked_head
            && self.required_checks_green
            && self.authorized
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseCheck {
    source_revision: String,
    artifact_revision: String,
    merged: bool,
    smoke_passed: bool,
    rollback_ref: String,
    authorized: bool,
}
impl ReleaseCheck {
    pub fn ready(&self) -> bool {
        self.merged
            && !self.source_revision.is_empty()
            && self.source_revision == self.artifact_revision
            && self.smoke_passed
            && !self.rollback_ref.is_empty()
            && self.authorized
    }
}

struct Group {
    area: String,
    code: String,
    friction: bool,
    human: bool,
    evidence: Vec<String>,
}
fn groups(c: &Connection, p: &str) -> Result<(Vec<Group>, Vec<Value>)> {
    let mut groups = BTreeMap::new();
    let mut aliases = BTreeMap::<String, BTreeMap<String, String>>::new();
    let mut q = c.prepare("SELECT event_id,source,area,code FROM events ORDER BY event_id")?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let (id, source, area, code): (String, String, String, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        let friction = source == "interaction";
        if !friction && matches!(code.as_str(), "request-timeout" | "network-timeout") {
            aliases
                .entry(area.clone())
                .or_default()
                .entry(code.clone())
                .or_insert_with(|| id.clone());
        }
        let code = normalized(p, &code).to_owned();
        let group = groups
            .entry((friction, area.clone(), code.clone()))
            .or_insert(Group {
                area,
                code,
                friction,
                human: false,
                evidence: Vec::new(),
            });
        group.human |= source == "human";
        group.evidence.push(id);
    }
    let proposals = aliases
        .into_iter()
        .filter(|(_, m)| p == BASE && m.len() > 1)
        .map(|(area, m)| {
            let mut ids: Vec<_> = m.into_values().collect();
            ids.sort();
            json!({"area":area,"policy":NEXT,"evidence_ids":ids})
        })
        .collect();
    Ok((groups.into_values().collect(), proposals))
}

pub fn report(c: &Connection) -> Result<Value> {
    report_with_model(c, &Baseline)
}

pub fn report_with_model(c: &Connection, model: &dyn DecisionModel) -> Result<Value> {
    let p = policy(c)?;
    let (groups, proposals) = groups(c, &p)?;
    let mut products = Vec::new();
    let mut signals = Vec::new();
    for g in groups.into_iter().filter(|g| g.evidence.len() >= 2) {
        let mut record =
            json!({"area":g.area,"code":g.code,"count":g.evidence.len(),"evidence_ids":g.evidence});
        if g.friction {
            signals.push(record);
        } else {
            let decision = model.classify(&g.area, &g.code, g.evidence.len());
            record["queue"] = json!(decision.queue());
            record["decision"] = json!(decision);
            products.push(record);
        }
    }
    let mut q = c.prepare("SELECT at,action,previous,next,evidence FROM decisions ORDER BY id")?;
    let mut rows = q.query([])?;
    let mut decisions = Vec::new();
    while let Some(row) = rows.next()? {
        let ev: String = row.get(4)?;
        decisions.push(json!({"at":row.get::<_,String>(0)?,"action":row.get::<_,String>(1)?,
            "from":row.get::<_,String>(2)?,"to":row.get::<_,String>(3)?,"evidence":serde_json::from_str::<Value>(&ev)?}));
    }
    Ok(
        json!({"policy":p,"product_candidates":products,"interaction_signals":signals,
        "factory_proposals":proposals,"decisions":decisions}),
    )
}
#[derive(Deserialize)]
struct Case {
    name: String,
    left: (String, String),
    right: (String, String),
    same: bool,
}
fn same(p: &str, l: (&str, &str), r: (&str, &str)) -> bool {
    l.0 == r.0 && normalized(p, l.1) == normalized(p, r.1)
}
fn errors(p: &str, cases: &[Case]) -> BTreeMap<String, Option<&'static str>> {
    cases
        .iter()
        .map(|x| {
            let equal = same(p, (&x.left.0, &x.left.1), (&x.right.0, &x.right.1));
            (
                x.name.clone(),
                if equal == x.same {
                    None
                } else if equal {
                    Some("false_merge")
                } else {
                    Some("missed_merge")
                },
            )
        })
        .collect()
}
pub fn evaluate(c: &Connection) -> Result<Value> {
    let p = policy(c)?;
    let cases: Vec<Case> = serde_json::from_slice(EVAL)?;
    let before = errors(&p, &cases);
    let after = errors(NEXT, &cases);
    let fixed: Vec<_> = before
        .keys()
        .filter(|k| before[*k].is_some() && after[*k].is_none())
        .collect();
    let regressions: Vec<_> = before
        .keys()
        .filter(|k| before[*k].is_none() && after[*k].is_some())
        .collect();
    Ok(
        json!({"baseline":p,"candidate":NEXT,"dataset_sha256":sha(EVAL),"cases":cases.len(),"fixed":fixed,
        "regressions":regressions,"before":before,"after":after,"eligible":!fixed.is_empty() && regressions.is_empty()}),
    )
}
pub fn transition(c: &mut Connection, promote: bool, approved: bool) -> Result<Value> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = policy(&t)?;
    let (action, next, evidence) = if promote {
        ensure!(approved, "promotion requires --approve");
        let proposals = groups(&t, &previous)?.1;
        let evaluation = evaluate(&t)?;
        ensure!(
            !proposals.is_empty() && evaluation["eligible"] == true,
            "no observed proposal with a passing evaluation"
        );
        (
            "promote",
            NEXT,
            json!({"evaluation":evaluation,"proposals":proposals}),
        )
    } else {
        ensure!(previous != BASE, "already on baseline");
        (
            "rollback",
            BASE,
            json!({"reason":"operator requested rollback"}),
        )
    };
    t.execute("UPDATE config SET policy=? WHERE slot=1", [next])?;
    t.execute(
        "INSERT INTO decisions(at,action,previous,next,evidence) VALUES (?,?,?,?,?)",
        params![clock(), action, previous, next, evidence.to_string()],
    )?;
    t.commit()?;
    Ok(json!({"action":action,"from":previous,"to":next}))
}

pub fn dream(c: &mut Connection, limit: usize) -> Result<Value> {
    const SUITE: &str = "triage-probes-v1";
    let probes = [
        (
            "aliases",
            ("sandbox-import", "request-timeout"),
            ("sandbox-import", "network-timeout"),
            true,
        ),
        (
            "different-area",
            ("sandbox-import", "request-timeout"),
            ("sandbox-export", "network-timeout"),
            false,
        ),
        (
            "different-symptom",
            ("sandbox-import", "request-timeout"),
            ("sandbox-import", "decode-failed"),
            false,
        ),
    ];
    ensure!(
        (1..=probes.len()).contains(&limit),
        "dream probe limit must be between 1 and 3"
    );
    let started = std::time::Instant::now();
    let stamp = clock();
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let p = policy(&t)?;
    let mut results = Vec::new();
    let mut added = 0;
    for (probe, left, right, expected) in probes.into_iter().take(limit) {
        let observed = same(&p, left, right);
        let item = json!({"probe":probe,"source":"synthetic","left":left,"right":right,"expected_same":expected,
            "observed_same":observed,"passed":expected == observed});
        if expected != observed {
            added += t.execute(
                "INSERT OR IGNORE INTO dream_findings VALUES (?,?,?,?,?)",
                params![SUITE, p, probe, stamp, item.to_string()],
            )?;
        }
        results.push(item);
    }
    t.commit()?;
    Ok(
        json!({"mode":"shadow","suite":SUITE,"policy":p,"started_at":stamp,
        "duration_ms":started.elapsed().as_secs_f64()*1000.0,"results":results,"new_local_candidates":added}),
    )
}
pub fn sync(c: &mut Connection) -> Result<usize> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let p = policy(&t)?;
    let count: i64 = t.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
    if t.query_row(
        "SELECT event_count,policy FROM inbox_cursor WHERE id=1",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
    )
    .optional()?
        == Some((count, p.clone()))
    {
        return Ok(0);
    }
    let mut active = BTreeSet::new();
    let mut changed = 0;
    for g in groups(&t, &p)?.0 {
        if g.evidence.len() < 2 && !g.human {
            continue;
        }
        let kind = if g.friction { "friction" } else { "product" };
        let state = if g.friction {
            "investigate"
        } else {
            Baseline
                .classify(&g.area, &g.code, g.evidence.len())
                .queue()
        };
        let py_key = format!("[\"{kind}\", \"{}\", \"{}\"]", g.area, g.code);
        let id = sha(py_key.as_bytes());
        changed += t.execute("INSERT INTO factory_issues VALUES (?,?,?,?,?,?,?) \
            ON CONFLICT(id) DO UPDATE SET state=excluded.state,evidence_ids=excluded.evidence_ids,updated_at=excluded.updated_at \
            WHERE factory_issues.state!=excluded.state OR factory_issues.evidence_ids!=excluded.evidence_ids",
            params![id,kind,g.area,g.code,state,json!(g.evidence).to_string(),clock()])?;
        active.insert(id);
    }
    let current = {
        let mut q = t.prepare("SELECT id FROM factory_issues WHERE state!='inactive'")?;
        q.query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in current {
        if !active.contains(&id) {
            changed += t.execute(
                "UPDATE factory_issues SET state='inactive',updated_at=? WHERE id=?",
                params![clock(), id],
            )?;
        }
    }
    t.execute(
        "INSERT OR REPLACE INTO inbox_cursor VALUES (1,?,?)",
        params![count, p],
    )?;
    t.commit()?;
    Ok(changed)
}
pub fn issues(c: &Connection, after: &str, limit: usize) -> Result<Vec<Value>> {
    ensure!((1..=200).contains(&limit), "invalid issue page size");
    let mut q = c.prepare(
        "SELECT id,kind,area,code,state,evidence_ids FROM factory_issues \
        WHERE state!='inactive' AND id > ? ORDER BY id LIMIT ?",
    )?;
    let mut rows = q.query(params![after, limit])?;
    let mut items = Vec::new();
    while let Some(r) = rows.next()? {
        let raw: String = r.get(5)?;
        let evidence: Vec<String> = serde_json::from_str(&raw)?;
        items.push(json!({"id":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"area":r.get::<_,String>(2)?,
            "code":r.get::<_,String>(3)?,"state":r.get::<_,String>(4)?,"evidence":evidence.len(),"evidence_ids":evidence}));
    }
    Ok(items)
}
pub fn read_json<T: serde::de::DeserializeOwned>(
    mut r: impl std::io::Read,
    limit: u64,
) -> Result<T> {
    let mut bytes = Vec::new();
    std::io::Read::by_ref(&mut r)
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!((bytes.len() as u64) <= limit, "input exceeds size limit");
    match serde_json::from_slice(&bytes) {
        Ok(data) => Ok(data),
        Err(_) => bail!("invalid JSON input"),
    }
}
