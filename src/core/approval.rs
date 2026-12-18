//! Explicit human approval through the existing control-directory boundary.
//!
//! The browser never gains generic filesystem or monitor authority. It can
//! only place one validated, still-pending candidate digest into
//! `<control>/approval` when the operator configured that directory at
//! dashboard startup.
use super::{db, dialogue};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::Path,
};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS dashboard_approvals (
    digest TEXT PRIMARY KEY,
    at TEXT NOT NULL
);";

pub fn ensure(c: &Connection) -> Result<()> {
    c.execute_batch(TABLE)?;
    Ok(())
}

pub fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ApprovalAction {
    Approve { digest: String },
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn marker_digest(control: &Path) -> Result<Option<String>> {
    let path = control.join("approval");
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            ensure!(
                meta.file_type().is_file() && !meta.file_type().is_symlink(),
                "approval marker is not a regular file"
            );
            ensure!(meta.len() <= 256, "approval marker is too large");
            let value = fs::read_to_string(path)?.trim().to_owned();
            Ok((!value.is_empty()).then_some(value))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Local view of candidates that still need a human decision. It remains
/// readable when approval is disabled from this screen.
pub fn snapshot(c: &Connection, control: Option<&Path>) -> Result<Value> {
    let mut items = dialogue::pending_approval_items(c)?;
    let mut recorded = HashMap::new();
    if c.table_exists(None, "dashboard_approvals")? {
        let mut stmt = c.prepare("SELECT digest,at FROM dashboard_approvals")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (digest, at) = row?;
            recorded.insert(digest, at);
        }
    }
    let marker = control.map(marker_digest).transpose()?.flatten();
    for item in &mut items {
        let digest = item["id"].as_str().unwrap_or("").to_owned();
        let present = marker.as_deref() == Some(digest.as_str());
        let requested = recorded.get(&digest).cloned();
        item["approval_present"] = json!(present);
        item["requested_at"] = json!(requested);
    }
    Ok(json!({
        "enabled": control.is_some(),
        "items": items,
    }))
}

fn write_marker(control: &Path, digest: &str) -> Result<()> {
    let path = control.join("approval");
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            ensure!(
                meta.file_type().is_file() && !meta.file_type().is_symlink(),
                "approval marker is not a regular file"
            );
            ensure!(meta.len() <= 256, "approval marker is too large");
            let current = fs::read_to_string(&path)?;
            let current = current.trim();
            if current == digest {
                return Ok(());
            }
            ensure!(
                current.is_empty(),
                "another candidate is already present in control/approval"
            );
            let mut file = OpenOptions::new().write(true).truncate(true).open(&path)?;
            file.write_all(digest.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(mut file) => {
                    file.write_all(digest.as_bytes())?;
                    file.write_all(b"\n")?;
                    file.sync_all()?;
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    ensure!(
                        fs::read_to_string(&path)?.trim() == digest,
                        "another candidate is already present in control/approval"
                    );
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Write the one approval marker that the existing cycle already understands.
///
/// The SQLite write lock is held from the pending check through the marker
/// write and audit record. A concurrent cycle can therefore not retire the
/// candidate between the check and the hand-off.
pub fn approve(db_path: &Path, control: &Path, digest: &str) -> Result<Value> {
    ensure!(valid_digest(digest), "invalid approval digest");
    ensure!(control.is_dir(), "control directory is not available");
    let mut c = db(db_path)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let state: Option<String> = tx
        .query_row(
            "SELECT status FROM cycle_changes WHERE digest=?1",
            [digest],
            |r| r.get(0),
        )
        .optional()
        .context("read approval candidate")?;
    ensure!(
        state.as_deref() == Some("needs-approval"),
        "candidate is no longer waiting for approval"
    );
    write_marker(control, digest)?;
    tx.execute(
        "INSERT INTO dashboard_approvals(digest,at) VALUES(?1,?2)
         ON CONFLICT(digest) DO NOTHING",
        params![digest, now()],
    )?;
    let approval = snapshot(&tx, Some(control))?;
    tx.commit()?;
    Ok(approval)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core;
    use std::path::PathBuf;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("factory.sqlite3");
        let control = root.path().join("control");
        fs::create_dir(&control).unwrap();
        let c = core::db(&db_path).unwrap();
        c.execute_batch(include_str!("cycle/schema.sql")).unwrap();
        let digest = "a".repeat(64);
        c.execute(
            "INSERT INTO cycle_changes VALUES (?1,1,'swarm','editor/draft-lost',
             'frontend','storage','evidence','{\"attempts\":1,\"fixed\":1,\"regressions\":0}',
             'needs-approval','operator-review')",
            [&digest],
        )
        .unwrap();
        (root, db_path, control, digest)
    }

    #[test]
    fn approval_writes_only_a_still_pending_digest_and_is_recorded() {
        let (root, db_path, control, digest) = setup();
        let before = snapshot(&core::db(&db_path).unwrap(), Some(&control)).unwrap();
        assert_eq!(before["enabled"], true);
        assert_eq!(before["items"][0]["id"], digest);
        assert_eq!(before["items"][0]["approval_present"], false);
        assert_eq!(
            fs::read_to_string(control.join("approval"))
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
        let after = approve(&db_path, &control, &digest).unwrap();
        assert_eq!(after["items"][0]["approval_present"], true);
        assert!(after["items"][0]["requested_at"].is_string());
        assert_eq!(
            fs::read_to_string(control.join("approval")).unwrap(),
            format!("{digest}\n")
        );
        let again = approve(&db_path, &control, &digest).unwrap();
        assert_eq!(again["items"][0]["approval_present"], true);
        drop(root);
    }

    #[test]
    fn refuses_to_overwrite_another_marker_or_approve_a_retired_candidate() {
        let (_root, db_path, control, digest) = setup();
        fs::write(control.join("approval"), "b".repeat(64)).unwrap();
        assert!(approve(&db_path, &control, &digest).is_err());
        assert_eq!(
            fs::read_to_string(control.join("approval")).unwrap(),
            "b".repeat(64)
        );
        fs::remove_file(control.join("approval")).unwrap();
        core::db(&db_path)
            .unwrap()
            .execute(
                "UPDATE cycle_changes SET status='allow' WHERE digest=?1",
                [&digest],
            )
            .unwrap();
        assert!(approve(&db_path, &control, &digest).is_err());
        assert!(!control.join("approval").exists());
    }

    #[test]
    fn disabled_snapshot_is_read_only_and_does_not_create_a_marker() {
        let (_root, db_path, control, digest) = setup();
        let view = snapshot(&core::db(&db_path).unwrap(), None).unwrap();
        assert_eq!(view["enabled"], false);
        assert_eq!(view["items"][0]["id"], digest);
        assert_eq!(view["items"][0]["approval_present"], false);
        assert!(!control.join("approval").exists());
    }
}
