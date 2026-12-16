//! Rebuild the local issue projection atomically from append-only events.
use super::{
    Baseline, DecisionModel, Policy, clock, sha,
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

pub(super) fn ensure_cursor_classifier(c: &Connection) -> Result<()> {
    let (table_exists, has_classifier) = {
        let mut q = c.prepare("PRAGMA table_info(inbox_cursor)")?;
        let mut rows = q.query([])?;
        let mut table_exists = false;
        let mut has_classifier = false;
        while let Some(row) = rows.next()? {
            table_exists = true;
            if row.get::<_, String>(1)? == "classifier" {
                has_classifier = true;
            }
        }
        (table_exists, has_classifier)
    };
    if table_exists && !has_classifier {
        c.execute(
            "ALTER TABLE inbox_cursor ADD COLUMN classifier TEXT NOT NULL DEFAULT 'abstaining-baseline-v1'",
            [],
        )?;
    }
    Ok(())
}

pub fn sync(c: &mut Connection) -> Result<usize> {
    sync_with_model(c, &Baseline)
}

pub fn sync_with_model(c: &mut Connection, model: &dyn DecisionModel) -> Result<usize> {
    ensure_cursor_classifier(c)?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let policy = Policy::load(&t)?;
    let count: i64 = t.query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
    let cursor = t
        .query_row(
            "SELECT event_count,policy,classifier FROM inbox_cursor WHERE id=1",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    if cursor.is_some_and(|(seen, id, classifier)| {
        seen == count && id == policy.id() && classifier == model.classifier_id()
    }) {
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
            .decision(model, evidence.ids.len())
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
        "INSERT OR REPLACE INTO inbox_cursor (id,event_count,policy,classifier) VALUES (1,?,?,?)",
        params![count, policy.id(), model.classifier_id()],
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

    #[test]
    fn existing_cursor_without_classifier_is_migrated() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("old.sqlite3");
        {
            let db = core::db(&path)?;
            db.execute_batch(
                "DROP TABLE inbox_cursor;
                 CREATE TABLE inbox_cursor (id INTEGER PRIMARY KEY CHECK(id=1),event_count INTEGER NOT NULL,policy TEXT NOT NULL);
                 INSERT INTO inbox_cursor VALUES (1,0,'exact-v1');",
            )?;
        }
        let db = core::db(&path)?;
        let has_classifier: i64 = db.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('inbox_cursor') WHERE name='classifier'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(has_classifier, 1);
        let classifier: String =
            db.query_row("SELECT classifier FROM inbox_cursor WHERE id=1", [], |r| {
                r.get(0)
            })?;
        assert_eq!(classifier, "abstaining-baseline-v1");
        Ok(())
    }

    #[cfg(unix)]
    struct FakeModel {
        _dir: tempfile::TempDir,
        config: std::path::PathBuf,
        worker: std::path::PathBuf,
        signals: std::path::PathBuf,
        calls: std::path::PathBuf,
    }

    #[cfg(unix)]
    impl FakeModel {
        fn new(reply: &str) -> Result<Self> {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir()?;
            let calls = dir.path().join("calls.log");
            let worker = dir.path().join("worker.py");
            let reply = serde_json::to_string(reply)?;
            let calls_path = serde_json::to_string(&calls.to_string_lossy())?;
            let script = format!(
                "#!/usr/bin/python3\nimport sys\nsys.stdin.read()\nwith open({calls_path}, 'a', encoding='utf-8') as f:\n    f.write('call\\n')\nprint({reply})\n"
            );
            std::fs::write(&worker, script)?;
            std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700))?;
            let config = dir.path().join("model.json");
            std::fs::write(
                &config,
                r#"{"url":"http://127.0.0.1:1/systemone","model":"fake"}"#,
            )?;
            let signals = dir.path().join("signals.toml");
            std::fs::write(
                &signals,
                r#"[[signal]]
area = "checkout"
code = "request-timeout"
symptom = "request-timeout"
detail = "Checkout request times out before payment confirmation."
"#,
            )?;
            Ok(Self {
                _dir: dir,
                config,
                worker,
                signals,
                calls,
            })
        }

        fn remote(&self) -> Result<core::RemoteTriage> {
            core::RemoteTriage::new(&self.worker, &self.config, &self.signals)
        }

        fn calls(&self) -> usize {
            std::fs::read_to_string(&self.calls)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        }
    }

    #[cfg(unix)]
    const HUMAN_CHECKOUT: &str =
        r#"{"event_id":"one","source":"human","area":"checkout","code":"request-timeout"}"#;

    #[cfg(unix)]
    #[test]
    fn remote_triage_moves_issue_queue_to_prioritized_backlog() -> Result<()> {
        let fake = FakeModel::new(
            r#"{"source":"model","difficulty":"small","threat":"low","importance":"high"}"#,
        )?;
        let model = fake.remote()?;
        let mut db = core::db(Path::new(":memory:"))?;
        core::collect(&mut db, HUMAN_CHECKOUT.as_bytes())?;
        assert_eq!(sync_with_model(&mut db, &model)?, 1);
        assert_eq!(issues(&db, "", 1)?[0]["state"], "prioritized-backlog");
        assert_eq!(fake.calls(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn classifier_switch_resyncs_without_new_events() -> Result<()> {
        let fake = FakeModel::new(
            r#"{"source":"model","difficulty":"small","threat":"low","importance":"high"}"#,
        )?;
        let model = fake.remote()?;
        let mut db = core::db(Path::new(":memory:"))?;
        core::collect(&mut db, HUMAN_CHECKOUT.as_bytes())?;
        assert_eq!(sync(&mut db)?, 1);
        assert_eq!(issues(&db, "", 1)?[0]["state"], "needs-triage");
        assert_eq!(sync_with_model(&mut db, &model)?, 1);
        assert_eq!(issues(&db, "", 1)?[0]["state"], "prioritized-backlog");
        assert_eq!(sync_with_model(&mut db, &model)?, 0);
        let classifier: String =
            db.query_row("SELECT classifier FROM inbox_cursor WHERE id=1", [], |r| {
                r.get(0)
            })?;
        assert_eq!(classifier, "issue-triage-systemone-v1");
        assert_eq!(fake.calls(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn unknown_model_reply_keeps_issue_in_triage() -> Result<()> {
        let fake = FakeModel::new(
            r#"{"source":"model","difficulty":"unknown","threat":"unknown","importance":"unknown"}"#,
        )?;
        let model = fake.remote()?;
        let mut db = core::db(Path::new(":memory:"))?;
        core::collect(&mut db, HUMAN_CHECKOUT.as_bytes())?;
        assert_eq!(sync_with_model(&mut db, &model)?, 1);
        assert_eq!(issues(&db, "", 1)?[0]["state"], "needs-triage");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn successful_remote_decisions_are_cached_within_a_recurrence_bucket() -> Result<()> {
        let fake = FakeModel::new(
            r#"{"source":"model","difficulty":"small","threat":"low","importance":"high"}"#,
        )?;
        let model = fake.remote()?;
        let mut db = core::db(Path::new(":memory:"))?;
        let two = concat!(
            r#"{"event_id":"a","source":"human","area":"checkout","code":"request-timeout"}"#,
            "\n",
            r#"{"event_id":"b","source":"human","area":"checkout","code":"request-timeout"}"#
        );
        core::collect(&mut db, two.as_bytes())?;
        assert_eq!(sync_with_model(&mut db, &model)?, 1);
        assert_eq!(issues(&db, "", 1)?[0]["state"], "prioritized-backlog");
        assert_eq!(fake.calls(), 1);
        // A third event stays in the `several` bucket and reuses the cached decision.
        core::collect(
            &mut db,
            br#"{"event_id":"c","source":"human","area":"checkout","code":"request-timeout"}"#
                .as_slice(),
        )?;
        assert_eq!(sync_with_model(&mut db, &model)?, 1);
        assert_eq!(issues(&db, "", 1)?[0]["state"], "prioritized-backlog");
        assert_eq!(issues(&db, "", 1)?[0]["evidence"], 3);
        assert_eq!(fake.calls(), 1);
        Ok(())
    }
}
