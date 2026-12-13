use crate::core::{Event, put, token};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Read, path::Path};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub product: String,
    pub ports: BTreeMap<String, Port>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub area: String,
    pub label: String,
    pub reasons: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    pub id: String,
    pub port: String,
    pub reason: String,
}
fn label(s: &str) -> bool {
    (1..=64).contains(&s.chars().count())
        && !s.trim().is_empty()
        && !s.chars().any(char::is_control)
}
pub fn parse(raw: &str) -> Result<Manifest> {
    let m: Manifest = toml::from_str(raw).map_err(|_| anyhow::anyhow!("invalid manifest TOML"))?;
    ensure!(
        token(&m.product) && (1..=24).contains(&m.ports.len()),
        "invalid product manifest"
    );
    for (name, p) in &m.ports {
        ensure!(
            token(name)
                && token(&p.area)
                && label(&p.label)
                && (1..=12).contains(&p.reasons.len())
                && p.reasons.iter().all(|(k, v)| token(k) && label(v)),
            "invalid feedback port"
        );
    }
    Ok(m)
}
pub fn load(path: &Path) -> Result<Manifest> {
    let mut raw = String::new();
    std::fs::File::open(path)?
        .take(65_537)
        .read_to_string(&mut raw)?;
    ensure!(raw.len() <= 65_536, "feedback manifest exceeds size limit");
    parse(&raw)
}
pub fn accept(c: &mut Connection, m: &Manifest, f: Feedback) -> Result<Value> {
    ensure!(
        uuid::Uuid::parse_str(&f.id).is_ok_and(|u| u.hyphenated().to_string() == f.id),
        "invalid feedback id"
    );
    let p = m
        .ports
        .get(&f.port)
        .filter(|p| p.reasons.contains_key(&f.reason))
        .context("feedback port or reason is not allowed")?;
    let id = format!("feedback-{}", f.id);
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    t.execute(
        "INSERT OR IGNORE INTO feedback_product VALUES(1,?)",
        [&m.product],
    )?;
    let product: String = t.query_row("SELECT name FROM feedback_product WHERE id=1", [], |r| {
        r.get(0)
    })?;
    ensure!(product == m.product, "database belongs to another product");
    let added = put(
        &t,
        &Event {
            event_id: id.clone(),
            source: "human".into(),
            area: p.area.clone(),
            code: f.reason,
        },
    )?;
    if added {
        t.execute(
            "INSERT INTO feedback_receipts(event_id,port) VALUES (?,?)",
            params![id, f.port],
        )?;
    } else {
        let old: Option<String> = t
            .query_row(
                "SELECT port FROM feedback_receipts WHERE event_id=?",
                [&id],
                |r| r.get(0),
            )
            .optional()?;
        ensure!(
            old.as_deref() == Some(f.port.as_str()),
            "feedback ID is already in use"
        );
    }
    t.commit()?;
    Ok(json!({"accepted":true,"duplicate":!added}))
}
