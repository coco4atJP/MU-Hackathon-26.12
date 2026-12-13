use serde_json::Value;
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn factory(dir: &Path, args: &[&str], input: Option<&[u8]>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_factory"))
        .current_dir(dir)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(input) = input {
        child.stdin.take().unwrap().write_all(input).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn success(result: Output) -> Value {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn first_clone_demo_is_offline_and_leaves_no_database() {
    let dir = tempfile::tempdir().unwrap();
    let result = success(factory(dir.path(), &["demo"], None));
    assert_eq!(result["collection"]["added"], 6);
    assert_eq!(result["before"]["policy"], "exact-v1");
    assert_eq!(result["evaluation"]["eligible"], true);
    assert_eq!(result["evaluation"]["regressions"], serde_json::json!([]));
    assert_eq!(result["after"]["policy"], "timeout-alias-v2");
    assert_eq!(result["restored"]["policy"], "exact-v1");
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn approval_and_rollback_work_across_cli_invocations() {
    let dir = tempfile::tempdir().unwrap();
    let again = |args: &[&str]| factory(dir.path(), args, None);
    let receipt = success(factory(
        dir.path(),
        &["collect"],
        Some(include_bytes!("../fixtures/example.jsonl")),
    ));
    assert_eq!(receipt["added"], 6);
    let denied = again(&["promote"]);
    assert_eq!(denied.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("--approve"));
    assert_eq!(success(again(&["report"]))["policy"], "exact-v1");
    assert_eq!(
        success(again(&["promote", "--approve"]))["to"],
        "timeout-alias-v2"
    );
    assert_eq!(success(again(&["report"]))["policy"], "timeout-alias-v2");
    assert_eq!(success(again(&["rollback"]))["to"], "exact-v1");
    assert_eq!(
        success(again(&["report"]))["decisions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
