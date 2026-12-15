//! Rebuild the local issue projection atomically from append-only events.
use super::{
    Baseline, Policy, clock, sha,
    triage::{Kind, analyze},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn issue_id(kind: &str, area: &str, code: &str) -> String {
    // Existing IDs include Python's default JSON separators. Tokens are validated at intake.
    sha(format!(r#"["{kind}", "{area}", "{code}"]"#).as_bytes())
}

pub fn sync(c: &mut Connection) -> Result<usize> {
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let policy = Policy::load(&t)?;
    let count: i64 = t.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
    let cursor = t
        .query_row(
            "SELECT event_count,policy FROM inbox_cursor WHERE id=1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if cursor.is_some_and(|(seen, id)| seen == count && id == policy.id()) {
        return Ok(0);
    }

    let mut active = BTreeSet::new();
    let mut changed = 0;
    for (key, evidence) in analyze(&t, policy)?.groups {
        // Unlike the recurrence report, an explicit report warrants immediate triage.
        if !evidence.human && !evidence.recurring() && key.kind != Kind::AgentTester {
            continue;
        }
        let kind = match key.kind {
            Kind::Friction => "friction",
            Kind::Product => "product",
            Kind::AgentTester => "agent-tester",
        };
        let state = key
            .decision(&Baseline, evidence.ids.len())
            .map_or("investigate", |decision| decision.queue());
        let id = issue_id(kind, &key.area, &key.code);
        changed += t.execute(
            "INSERT INTO factory_issues(id,kind,area,code,state,evidence_ids,updated_at)
             VALUES (?,?,?,?,?,?,?)
             ON CONFLICT(id) DO UPDATE SET state=excluded.state,
                 evidence_ids=excluded.evidence_ids,updated_at=excluded.updated_at
             WHERE factory_issues.state!=excluded.state
                OR factory_issues.evidence_ids!=excluded.evidence_ids",
            params![
                id,
                kind,
                key.area,
                key.code,
                state,
                serde_json::to_string(&evidence.ids)?,
                clock()
            ],
        )?;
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
        params![count, policy.id()],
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core;
    use std::path::Path;

    #[test]
    fn single_human_report_reaches_inbox_but_is_not_a_recurrence() -> Result<()> {
        let mut db = core::db(Path::new(":memory:"))?;
        let event =
            br#"{"event_id":"one","source":"human","area":"checkout","code":"request-timeout"}"#;
        core::collect(&mut db, &event[..])?;
        assert_eq!(core::report(&db)?["product_candidates"], json!([]));
        assert_eq!(sync(&mut db)?, 1);
        let page = issues(&db, "", 1)?;
        assert_eq!(
            page[0]["id"],
            "d102ac530430f65cb1676b1042f541a61f3528389b3d5bf4e974843e8eca8048"
        );
        assert_eq!(page[0]["state"], "needs-triage");
        Ok(())
    }

    #[test]
    fn policy_changes_refresh_issues_without_new_events_and_restore_original_ids() -> Result<()> {
        let mut db = core::db(Path::new(":memory:"))?;
        core::collect(&mut db, core::EXAMPLE)?;
        assert_eq!(sync(&mut db)?, 2);
        let original = issues(&db, "", 100)?;
        core::transition(&mut db, true, true)?;
        assert_eq!(sync(&mut db)?, 2);
        let merged = issues(&db, "", 100)?;
        assert_eq!(merged.len(), 2);
        let timeout = merged.iter().find(|x| x["kind"] == "product").unwrap();
        assert_eq!(timeout["code"], "network-timeout");
        assert_eq!(
            timeout["evidence_ids"],
            json!(["demo-01", "demo-02", "demo-03"])
        );
        assert_eq!(sync(&mut db)?, 0);
        core::transition(&mut db, false, false)?;
        assert_eq!(sync(&mut db)?, 2);
        assert_eq!(issues(&db, "", 100)?, original);
        Ok(())
    }
}
