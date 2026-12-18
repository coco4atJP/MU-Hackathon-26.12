use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Service(Child, u16);
impl Service {
    fn start(db: &Path, args: &[&str], on_http: bool) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_factory"));
        cmd.arg("--db")
            .arg(db)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let port = if on_http {
            let socket = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = socket.local_addr().unwrap().port();
            drop(socket);
            cmd.arg("--port").arg(port.to_string());
            port
        } else {
            0
        };
        Self(cmd.spawn().unwrap(), port)
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn eventually<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let stop = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(
            Instant::now() < stop,
            "service did not reach the expected state"
        );
        thread::sleep(Duration::from_millis(50));
    }
}
fn request(
    port: u16,
    method: &str,
    path: &str,
    origin: Option<&str>,
    body: &str,
) -> Option<(u16, String)> {
    send_request(
        port,
        method,
        path,
        &format!("127.0.0.1:{port}"),
        &[],
        origin,
        body,
    )
}

fn send_request(
    port: u16,
    method: &str,
    path: &str,
    host: &str,
    headers: &[(&str, &str)],
    origin: Option<&str>,
    body: &str,
) -> Option<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (key, value) in headers {
        req += &format!("{key}: {value}\r\n");
    }
    if let Some(origin) = origin {
        req += &format!("Origin: {origin}\r\n");
    }
    if method == "POST" {
        req += &format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    req += "\r\n";
    req += body;
    s.write_all(req.as_bytes()).ok()?;
    let mut response = String::new();
    s.read_to_string(&mut response).ok()?;
    let (head, body) = response.split_once("\r\n\r\n")?;
    let status = head.split_ascii_whitespace().nth(1)?.parse().ok()?;
    Some((status, body.into()))
}
#[test]
fn browser_contract_through_daemon_and_read_only_dashboard() {
    let base = tempfile::tempdir().unwrap();
    let db = base.path().join("factory.sqlite3");
    let runs = base.path().join("runs");
    let run = runs.join("run-demo");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(
        run.join("board.jsonl"),
        "{\"ts\":\"2026-12-12T09:00:00Z\",\"event\":\"run_start\",\"learned_rule\":\"synthetic-private-rule\"}\n",
    )
    .unwrap();
    let daemon = Service::start(
        &db,
        &[
            "serve",
            "--poll-seconds",
            "1",
            "--dream-interval",
            "60",
            "--runs",
            runs.to_str().unwrap(),
        ],
        false,
    );
    let demo = Service::start(&db, &["feedback-demo"], true);
    let dash = Service::start(&db, &["dashboard"], true);
    assert_eq!(
        eventually(|| request(demo.1, "GET", "/ports", None, "")).0,
        200
    );
    assert!(
        request(demo.1, "GET", "/", None, "")
            .unwrap()
            .1
            .contains("報告窓口のデモ")
    );
    let input =
        json!({"id":"12345678-1234-1234-1234-123456789abc","port":"save","reason":"save-failed"})
            .to_string();
    assert_eq!(
        request(
            demo.1,
            "POST",
            "/api/feedback",
            Some("https://other.invalid"),
            &input
        )
        .unwrap()
        .0,
        403
    );
    let own = format!("http://127.0.0.1:{}", demo.1);
    let accepted = request(demo.1, "POST", "/api/feedback", Some(&own), &input).unwrap();
    assert_eq!(accepted.0, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&accepted.1).unwrap()["duplicate"],
        false
    );
    let replay = request(demo.1, "POST", "/api/feedback", Some(&own), &input).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&replay.1).unwrap()["duplicate"],
        true
    );
    for module in [
        "/observation.mjs",
        "/browser-friction.mjs",
        "/user-feedback.mjs",
        "/tester-capture.mjs",
    ] {
        assert_eq!(request(demo.1, "GET", module, None, "").unwrap().0, 200);
    }
    assert_eq!(
        request(dash.1, "GET", "/tester-capture.mjs", None, "")
            .unwrap()
            .0,
        404
    );
    let runtime = json!({"kind":"runtime","id":"12345678-1234-1234-1234-123456789abc","port":"save","code":"save-timeout"})
        .to_string();
    assert_eq!(
        request(demo.1, "POST", "/api/observation", Some(&own), &runtime)
            .unwrap()
            .0,
        422
    );
    let (_, manifest_json) = request(demo.1, "GET", "/ports", None, "").unwrap();
    let manifest: Value = serde_json::from_str(&manifest_json).unwrap();
    assert!(manifest.get("runtime").is_none());
    assert!(manifest["ports"]["general"]["reasons"]["feature-request"].is_string());
    let signal = json!({"kind":"interaction","id":"12345678-1234-1234-1234-123456789abc","port":"save","code":"blocked-action"})
        .to_string();
    for (server, origin, code) in [
        (demo.1, Some("https://outside.invalid"), 403),
        (dash.1, Some(own.as_str()), 404),
        (demo.1, Some(own.as_str()), 200),
    ] {
        assert_eq!(
            request(server, "POST", "/api/observation", origin, &signal)
                .unwrap()
                .0,
            code
        );
    }
    let status = |port| {
        let (code, data) = request(port, "GET", "/api/status", None, "")?;
        if code == 200 {
            serde_json::from_str::<Value>(&data).ok()
        } else {
            None
        }
    };
    let visible = eventually(|| {
        status(dash.1).filter(|s| {
            s["issues"]["needs-triage"] == 1 && s["events"].as_array().is_some_and(|x| x.len() == 1)
        })
    });
    assert_eq!(visible["feedback_ports"]["save"], 1);
    assert_eq!(visible["issue_items"][0]["code"], "save-failed");
    assert!(visible["last_dream"].is_number());
    assert!(
        request(dash.1, "GET", "/", None, "")
            .unwrap()
            .1
            .contains("save-failed")
    );
    let html = request(dash.1, "GET", "/", None, "").unwrap().1;
    assert!(html.contains("常駐中"));
    assert!(html.contains("固定の合成ケース"));
    assert!(html.contains("2 件改善"));
    assert!(html.contains("処理レポート"));
    assert!(html.contains("run-demo"));
    assert!(!html.contains("学んだルール"));
    assert!(!html.contains("synthetic-private-rule"));
    assert_eq!(visible["processing_report"]["run"], "run-demo");
    assert_eq!(visible["processing_report"]["event_total"], 1);
    assert!(!visible.to_string().contains("synthetic-private-rule"));
    assert_eq!(visible["policy"], "exact-v1");
    assert_eq!(visible["feedback_total"], 1);
    assert_eq!(visible["dialogue"]["goal"]["origin"], "default");
    assert!(
        visible["dialogue"]["goal"]["long_term_goal"]
            .as_str()
            .unwrap()
            .contains("直した不具合")
    );
    assert_eq!(
        request(dash.1, "POST", "/api/status", None, "").unwrap().0,
        404
    );
    assert!(html.contains("STATION INSPECTOR"));
    assert!(html.contains("ローカル / 対話と観測"));
    assert!(html.contains("Factoryと対話"));
    assert!(html.contains("HUMAN MANDATE"));
    assert!(html.contains("id=\"dialogue-drawer\""));
    assert!(html.contains("aria-controls=\"dialogue-drawer\""));
    assert!(html.contains("class=\"crt-talk-hint\""));
    assert!(html.contains("対話をひらく"));
    assert!(!html.contains("id=\"dialogue-open-btn\""));
    assert!(html.contains(r#"<script src="/dashboard.js" defer>"#));
    assert!(!html.contains("open-approval-btn"));
    let (code, script) = request(dash.1, "GET", "/dashboard.js", None, "").unwrap();
    assert_eq!(code, 200);
    assert!(script.contains("applySnapshot"));
    assert!(!script.contains("/api/approve/"));
    for path in [
        "/api/approve/policy",
        "/api/approve/release",
        "/dashboard.js",
    ] {
        assert_eq!(request(dash.1, "POST", path, None, "{}").unwrap().0, 404);
    }
    assert_proxy_dashboard(&db, false);
    assert_proxy_dashboard(&db, true);
    drop(daemon);
    let _restart = Service::start(
        &db,
        &[
            "serve",
            "--poll-seconds",
            "1",
            "--runs",
            runs.to_str().unwrap(),
        ],
        false,
    );
    let newer = eventually(|| {
        status(dash.1).filter(|s| s["heartbeat"].as_f64() > visible["heartbeat"].as_f64())
    });
    assert_eq!(newer["events"].as_array().unwrap().len(), 1);
    assert_eq!(newer["feedback_ports"]["save"], 1);
}

#[test]
fn dialogue_is_local_grounded_and_approval_uses_an_explicit_control_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("dialogue.sqlite3");
    let control = dir.path().join("control");
    std::fs::create_dir(&control).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_factory"))
        .args(["--db", db.to_str().unwrap(), "report"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    let digest = "a".repeat(64);
    let applied = "b".repeat(64);
    let evidence = "2434baa1923f3b6934246d05d50dab629d4400ebddfd6a14f621ff93b62cf6229";
    let c = Connection::open(&db).unwrap();
    c.execute_batch(
        "CREATE TABLE cycle_changes (
            digest TEXT PRIMARY KEY, at INTEGER NOT NULL, target TEXT NOT NULL,
            slot TEXT NOT NULL, previous TEXT NOT NULL, proposed TEXT NOT NULL,
            evidence TEXT NOT NULL, assessment TEXT NOT NULL,
            status TEXT NOT NULL, reason TEXT NOT NULL
        );",
    )
    .unwrap();
    for (id, status) in [(&digest, "needs-approval"), (&applied, "allow")] {
        c.execute(
            "INSERT INTO cycle_changes VALUES (?1,1,'swarm','editor/draft-lost','frontend',
               'storage',?2,'{\"attempts\":1,\"fixed\":1,\"regressions\":0}',?3,'operator-review')",
            rusqlite::params![id, evidence, status],
        )
        .unwrap();
    }

    let read_only = Service::start(&db, &["dashboard"], true);
    let read_only_state = eventually(|| {
        let (code, raw) = request(read_only.1, "GET", "/api/status", None, "")?;
        (code == 200)
            .then(|| serde_json::from_str::<Value>(&raw).ok())
            .flatten()
            .filter(|s| s["approval"]["items"][0]["id"] == digest)
    });
    assert_eq!(read_only_state["approval"]["enabled"], false);
    assert_eq!(
        read_only_state["approval"]["items"][0]["approval_present"],
        false
    );
    assert!(read_only_state["dialogue"].get("agenda").is_none());
    assert!(read_only_state["dialogue"].get("alignments").is_none());
    let read_only_base = format!("http://127.0.0.1:{}", read_only.1);
    let approve = json!({"action":"approve","digest":digest}).to_string();
    assert_eq!(
        request(
            read_only.1,
            "POST",
            "/api/approval",
            Some(&read_only_base),
            &approve
        )
        .unwrap()
        .0,
        409
    );
    assert!(!control.join("approval").exists());

    let dash = Service::start(
        &db,
        &["dashboard", "--control", control.to_str().unwrap()],
        true,
    );
    let base = format!("http://127.0.0.1:{}", dash.1);
    let state = eventually(|| {
        let (code, raw) = request(dash.1, "GET", "/api/status", None, "")?;
        (code == 200)
            .then(|| serde_json::from_str::<Value>(&raw).ok())
            .flatten()
            .filter(|s| {
                s["approval"]["enabled"] == true && s["approval"]["items"][0]["id"] == digest
            })
    });
    assert_eq!(state["dialogue"]["pending_count"], 1);
    assert_eq!(state["dialogue"]["goal"]["origin"], "default");
    assert_eq!(state["approval"]["items"][0]["category"], "pending");
    assert_eq!(state["dialogue"]["agents"]["default"], "factory");
    assert_eq!(state["dialogue"]["agents"]["items"][0]["id"], "factory");
    let html = request(dash.1, "GET", "/", None, "").unwrap().1;
    assert!(html.contains("id=\"approval-dialog\""));
    assert!(html.contains("id=\"dialogue-agent\""));
    assert!(html.contains("確認待ちの変更"));
    assert!(html.contains("長期目標を書き換える"));
    assert!(html.contains("HUMAN MANDATE"));
    assert!(!html.contains("open-approval-btn"));
    assert!(!html.contains("class=\"decision-card\""));

    let ask = json!({"action":"ask","message":"なぜ、この判断？"}).to_string();
    assert_eq!(
        request(dash.1, "POST", "/api/dialogue", None, &ask)
            .unwrap()
            .0,
        403
    );
    assert_eq!(
        request(
            dash.1,
            "POST",
            "/api/dialogue",
            Some("https://outside.invalid"),
            &ask
        )
        .unwrap()
        .0,
        403
    );
    let (code, raw) = request(dash.1, "POST", "/api/dialogue", Some(&base), &ask).unwrap();
    assert_eq!(code, 200);
    let reply: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["dialogue"]["agents"]["default"], "factory");
    let messages = reply["dialogue"]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["agent"], "factory");
    let answer = messages[1]["body"].as_str().unwrap();
    assert!(answer.contains("固定評価で改善 1 件"));
    assert!(answer.contains("人の確認待ち"));
    assert!(answer.contains("「承認」タブ"));

    let save = json!({
        "action":"save_goal",
        "long_term_goal":"使う人が作業を失わない",
        "why":"再発を止めるため",
        "guardrails":"人の承認は変えない"
    })
    .to_string();
    let (code, raw) = request(dash.1, "POST", "/api/dialogue", Some(&base), &save).unwrap();
    assert_eq!(code, 200);
    let saved: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(saved["dialogue"]["goal"]["origin"], "human");
    assert_eq!(
        saved["dialogue"]["goal"]["long_term_goal"],
        "使う人が作業を失わない"
    );

    // Approval is a separate, explicit same-origin action. It writes only
    // the one marker understood by the configured cycle, never a Git or
    // monitor permission of its own.
    assert_eq!(
        request(dash.1, "POST", "/api/approval", None, &approve)
            .unwrap()
            .0,
        403
    );
    assert_eq!(
        request(
            dash.1,
            "POST",
            "/api/approval",
            Some("https://outside.invalid"),
            &approve
        )
        .unwrap()
        .0,
        403
    );
    let invalid = json!({"action":"approve","digest":"not-a-digest"}).to_string();
    assert_eq!(
        request(dash.1, "POST", "/api/approval", Some(&base), &invalid)
            .unwrap()
            .0,
        422
    );
    let not_pending = json!({"action":"approve","digest":applied}).to_string();
    assert_eq!(
        request(dash.1, "POST", "/api/approval", Some(&base), &not_pending)
            .unwrap()
            .0,
        409
    );
    assert!(!control.join("approval").exists());
    let host = format!("127.0.0.1:{}", dash.1);
    assert_eq!(
        send_request(
            dash.1,
            "POST",
            "/api/approval",
            &host,
            &[("Content-Type", "text/plain")],
            Some(&base),
            &approve
        )
        .unwrap()
        .0,
        415
    );
    let (code, raw) = request(dash.1, "POST", "/api/approval", Some(&base), &approve).unwrap();
    assert_eq!(code, 200);
    let approved: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(approved["ok"], true);
    assert_eq!(approved["approval"]["items"][0]["approval_present"], true);
    assert_eq!(
        std::fs::read_to_string(control.join("approval")).unwrap(),
        format!("{digest}\n")
    );
    let row: String = c
        .query_row(
            "SELECT status FROM cycle_changes WHERE digest=?1",
            [&digest],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(row, "needs-approval");
    let recorded: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM dashboard_approvals WHERE digest=?1",
            [&digest],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(recorded, 1);
    let after = request(dash.1, "GET", "/api/status", None, "").unwrap().1;
    let after: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(after["approval"]["items"][0]["approval_present"], true);
    assert_eq!(after["dialogue"]["goal"]["origin"], "human");
    assert_eq!(after["dialogue"]["messages"].as_array().unwrap().len(), 2);

    let old_action = json!({"action":"align","subject":digest,"choice":"agree"}).to_string();
    assert_eq!(
        request(dash.1, "POST", "/api/dialogue", Some(&base), &old_action)
            .unwrap()
            .0,
        400
    );
    let empty_goal =
        json!({"action":"save_goal","long_term_goal":"","why":"x","guardrails":"y"}).to_string();
    assert_eq!(
        request(dash.1, "POST", "/api/dialogue", Some(&base), &empty_goal)
            .unwrap()
            .0,
        422
    );
    assert_eq!(
        request(dash.1, "POST", "/api/dialogue", Some(&base), "{")
            .unwrap()
            .0,
        400
    );
    let oversized = json!({"action":"ask","message":"a".repeat(8192)}).to_string();
    assert_eq!(
        request(dash.1, "POST", "/api/dialogue", Some(&base), &oversized)
            .unwrap()
            .0,
        413
    );
    assert_eq!(
        send_request(
            dash.1,
            "POST",
            "/api/dialogue",
            &host,
            &[("Content-Type", "text/plain")],
            Some(&base),
            &ask
        )
        .unwrap()
        .0,
        415
    );
}

fn assert_proxy_dashboard(db: &Path, oidc: bool) {
    let host = "factory.example.test";
    let user = "alice@example.test";
    let mut args = vec!["dashboard", "--proxy-host", host, "--proxy-user", user];
    let expected = if oidc {
        args.push("--proxy-oidc");
        "Factory-Verified-User"
    } else {
        "Tailscale-User-Login"
    };
    let wrong_header = if oidc {
        "Tailscale-User-Login"
    } else {
        "Factory-Verified-User"
    };
    let proxy = Service::start(db, &args, true);
    let get = |path, host, headers: &[(&str, &str)]| {
        send_request(proxy.1, "GET", path, host, headers, None, "")
    };
    assert_eq!(eventually(|| get("/", host, &[])).0, 403);
    for path in ["/", "/api/status", "/dashboard.js"] {
        for denied in [
            vec![],
            vec![(expected, "bob@example.test")],
            vec![(wrong_header, user)],
            vec![(expected, user), (expected, user)],
        ] {
            assert_eq!(get(path, host, &denied).unwrap().0, 403);
        }
        assert_eq!(
            get(path, "other.example.test", &[(expected, user)])
                .unwrap()
                .0,
            403
        );
    }
    let authorized = [(expected, user)];
    let (code, status) = get("/api/status", host, &authorized).unwrap();
    assert_eq!(code, 200);
    let status: Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["feedback_total"], 1);
    for name in [
        "issue_items",
        "events",
        "feedback_ports",
        "next",
        "processing_report",
        "cycle",
        "dialogue",
        "approval",
    ] {
        assert!(status.get(name).is_none());
    }
    let (code, html) = get("/", host, &authorized).unwrap();
    assert_eq!(code, 200);
    assert!(html.contains("プロキシ / 集計のみ"));
    assert!(!html.contains("save-failed"));
    assert!(!html.contains("処理レポート"));
    assert!(!html.contains("run-demo"));
    assert!(!html.contains("Factoryと対話"));
    assert!(!html.contains("HUMAN MANDATE"));
    assert_eq!(get("/dashboard.js", host, &authorized).unwrap().0, 200);
    for path in [
        "/api/approve/policy",
        "/api/approve/release",
        "/api/dialogue",
        "/api/approval",
    ] {
        assert_eq!(
            send_request(proxy.1, "POST", path, host, &authorized, None, "{}")
                .unwrap()
                .0,
            404
        );
    }
    assert_eq!(get("/?after=01", host, &authorized).unwrap().0, 400);
    assert_eq!(
        get("/tester-capture.mjs", host, &authorized).unwrap().0,
        404
    );
    assert_eq!(
        send_request(proxy.1, "POST", "/api/status", host, &authorized, None, "")
            .unwrap()
            .0,
        404
    );
}
