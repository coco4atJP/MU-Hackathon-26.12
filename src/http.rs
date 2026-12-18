use crate::{board, core, feedback};
use anyhow::{Result, anyhow, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server};

const APP: &str = include_str!("product.mjs");
const TESTER_CAPTURE: &str = include_str!("../adapters/tester-capture.mjs");
const OBSERVATION: &str = include_str!("../adapters/observation.mjs");
const FRICTION: &str = include_str!("../adapters/browser-friction.mjs");
const ADAPTER: &str = include_str!("../adapters/user-feedback.mjs");
const CSP: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'";

fn reply(request: Request, status: u16, kind: &str, body: String) {
    reply_with_policy(request, status, kind, body, CSP);
}
fn reply_with_policy(request: Request, status: u16, kind: &str, body: String, policy: &str) {
    // Body is fully buffered. Send its exact byte length, including large UTF-8 pages.
    let mut response = Response::from_string(body)
        .with_status_code(status)
        .with_chunked_threshold(usize::MAX);
    for (name, value) in [
        ("Content-Type", format!("{kind}; charset=utf-8")),
        ("Cache-Control", "no-store".into()),
        ("Content-Security-Policy", policy.into()),
        ("X-Content-Type-Options", "nosniff".into()),
    ] {
        response.add_header(
            Header::from_bytes(name.as_bytes(), value.as_bytes())
                .expect("valid static HTTP header"),
        );
    }
    let _ = request.respond(response);
}
fn listen(ip: Ipv4Addr, port: u16) -> Result<(Server, String)> {
    ensure!(port > 0, "invalid port");
    let addr = SocketAddr::from((ip, port));
    let server = Server::http(addr).map_err(|e| anyhow!("{e}"))?;
    Ok((server, addr.to_string()))
}
fn unique_header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    let mut headers = request.headers().iter().filter(|h| h.field.equiv(name));
    let val = headers.next()?.value.as_str();
    headers.next().is_none().then_some(val)
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn page(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html><html lang="ja"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title><style>:root{{color-scheme:dark;background:#111719;color:#e4f5ef;font:16px system-ui}}main{{max-width:64rem;margin:6vh auto;padding:0 5vw}}small{{color:#8edbc6;letter-spacing:.12em}}section{{background:#1b2629;padding:1rem 1.3rem;margin:1rem 0;border-radius:12px;overflow:auto}}td,th{{padding:.65rem;text-align:left;border-bottom:1px solid #3d5456}}button,select{{font:inherit;padding:.4rem}}a{{color:#9ee5d0}}code{{overflow-wrap:anywhere}}</style><main>{body}</main></html>"#
    )
}
pub fn product(path: &Path, port: u16, manifest_path: Option<&Path>) -> Result<()> {
    let m = match manifest_path {
        Some(file) => feedback::load(file)?,
        None => feedback::parse(include_str!("../fixtures/feedback.toml"))?,
    };
    let manifest = json!({"product":m.product,"ports":m.ports}).to_string();
    let sections = m
        .ports
        .iter()
        .map(|(key, p)| {
            format!(
                "<section><h2>{}</h2><div id=\"factory-port-{key}\"></div></section>",
                escape(&p.label)
            )
        })
        .collect::<String>();
    let html = page(
        "Factory · サンプル製品",
        &format!(
            r#"<small>FACTORY / EXAMPLE PRODUCT</small><h1>報告窓口のデモ</h1>
        <p>報告は選んだ項目だけを送ります。氏名や入力テキストは送りません。</p>{sections}
        <section id="signal-demo"><h2>任意の操作シグナル</h2>
        <label><input type="checkbox" id="signal-consent"> デモの保存操作で、連打と操作不能の種類だけを送る</label>
        <p><button id="signal-press" type="button">保存ボタン（テスト）</button>
        <button id="signal-blocked" type="button">保存ができない状態を試す</button></p></section>
        <section><details><summary>テスター用：画面と音声の短時間収録</summary><div id="tester-capture"></div></details></section>
        <script type="module" src="/app.mjs"></script>"#
        ),
    );
    let (server, host) = listen(Ipv4Addr::LOCALHOST, port)?;
    let origin = format!("http://{host}");
    let tester_csp = format!("{CSP}; media-src blob:");
    for mut request in server.incoming_requests() {
        if unique_header(&request, "Host") != Some(host.as_str()) {
            reply(request, 403, "text/plain", "Forbidden".into());
            continue;
        }
        let policy = if request.method() == &Method::Get && request.url() == "/" {
            tester_csp.as_str()
        } else {
            CSP
        };
        let (status, kind, body) = match (request.method(), request.url()) {
            (&Method::Get, "/") => (200, "text/html", html.clone()),
            (&Method::Get, "/app.mjs") => (200, "text/javascript", APP.into()),
            (&Method::Get, "/feedback.mjs" | "/user-feedback.mjs") => {
                (200, "text/javascript", ADAPTER.into())
            }
            (&Method::Get, "/tester-capture.mjs") => {
                (200, "text/javascript", TESTER_CAPTURE.into())
            }
            (&Method::Get, "/observation.mjs") => (200, "text/javascript", OBSERVATION.into()),
            (&Method::Get, "/browser-friction.mjs") => (200, "text/javascript", FRICTION.into()),
            (&Method::Get, "/ports") => (200, "application/json", manifest.clone()),
            (&Method::Post, route @ ("/api/feedback" | "/api/observation")) => {
                let observation = route == "/api/observation";
                let failure = json!({"accepted":false}).to_string();
                let valid_length = unique_header(&request, "Content-Length")
                    .and_then(|n| n.parse::<usize>().ok())
                    .is_some_and(|n| (1..=1024).contains(&n) && request.body_length() == Some(n));
                if unique_header(&request, "Origin") != Some(origin.as_str()) {
                    (403, "application/json", failure)
                } else if !valid_length {
                    (413, "application/json", failure)
                } else if !unique_header(&request, "Content-Type").is_some_and(|v| {
                    v.split(';')
                        .next()
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
                }) {
                    (415, "application/json", failure)
                } else {
                    let val = if observation {
                        core::read_json(request.as_reader(), 1024)
                            .and_then(|f| feedback::observe(&mut core::db(path)?, &m, f))
                    } else {
                        core::read_json(request.as_reader(), 1024)
                            .and_then(|f| feedback::accept(&mut core::db(path)?, &m, f))
                    };
                    match val {
                        Ok(v) => (200, "application/json", v.to_string()),
                        Err(e) if e.downcast_ref::<rusqlite::Error>().is_some() => {
                            (503, "application/json", failure)
                        }
                        Err(_) => (422, "application/json", failure),
                    }
                }
            }
            _ => (404, "text/plain", "Not found".into()),
        };
        reply_with_policy(request, status, kind, body, policy);
    }
    Ok(())
}
type Counts = std::collections::BTreeMap<String, i64>;

// Re-serialize an allowlisted projection, never the raw controller record.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum CycleState {
    Running,
    Paused,
    Idle,
    Blocked,
    Error,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum CyclePoint {
    Boot,
    Idle,
    Probe,
    Triage,
    Board,
    Dispatch,
    Learn,
    Evolve,
    Error,
    #[serde(other)]
    Unknown,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct CycleStatus {
    at: u64,
    state: CycleState,
    feedback_version: u64,
    swarm_version: u64,
    findings: u64,
    merges: u64,
    attempts: u64,
    pending: u64,
    failures: Option<u64>,
    topology_version: Option<u64>,
    factory_version: Option<u64>,
    runtime_version: Option<u64>,
    point: Option<CyclePoint>,
    permitted: Option<bool>,
}

fn cycle_status(c: &Connection) -> Result<Option<CycleStatus>> {
    if !c.table_exists(None, "cycle_status")? {
        return Ok(None);
    }
    let raw: Option<String> = c
        .query_row(
            "SELECT summary FROM cycle_status WHERE id=1 AND typeof(summary)='text'
             AND length(CAST(summary AS BLOB)) <= 4096",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

// The local screen needs a short correlation ID and role, never job inputs,
// full tickets, issue contents, eligible sets or the event detail payload.
fn board_ref(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let id = row.get::<_, String>("ticket")?;
    let short = (id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| &id[..8]);
    let role = row
        .get::<_, Option<String>>("owner")?
        .filter(|s| core::personas::ROSTER.iter().any(|p| p.id == s));
    Ok(json!({"id":short, "owner":role, "department":row.get::<_,String>("department")?}))
}

fn cycle_board(c: &Connection, visible_issues: &[Value]) -> Result<Option<Value>> {
    if !c.table_exists(None, "cycle_board")? || !c.table_exists(None, "cycle_board_events")? {
        return Ok(None);
    }
    let mut departments = json!({});
    for dept in ["engineering", "testing", "feedback"] {
        departments[dept] = json!({"open":0,"claimed":0,"running":0,"waiting":0});
    }
    let now = chrono::Utc::now().timestamp();
    let mut active = vec![];
    let mut tickets = c.prepare(
        "SELECT ticket,department,state,owner,expires_at,attempt,area,code FROM cycle_board
         WHERE department IN ('engineering','testing','feedback')
           AND state IN ('open','claimed','running','waiting')
         ORDER BY updated_at DESC,rowid DESC",
    )?;
    let mut rows = tickets.query([])?;
    let mut total = 0;
    while let Some(row) = rows.next()? {
        let mut state = row.get::<_, String>("state")?;
        let expiry = row.get::<_, Option<i64>>("expires_at")?;
        if state == "claimed" && expiry.is_none_or(|end| end <= now) {
            state = "open".to_owned();
        }
        let count = &mut departments[row.get::<_, String>("department")?][&state];
        *count = json!(count.as_u64().unwrap_or(0) + 1);
        total += 1;
        if active.len() < 8 {
            let mut item = board_ref(row)?;
            // Link a ticket to an already visible local issue without exporting
            // arbitrary task metadata, feedback text or an authorization digest.
            let area = row.get::<_, String>("area")?;
            let code = row.get::<_, String>("code")?;
            if core::token(&area)
                && core::token(&code)
                && visible_issues
                    .iter()
                    .any(|v| v["area"] == area && v["code"] == code)
            {
                item["issue"] = json!(format!("{area}/{code}"));
            }
            item["state"] = json!(state);
            if state == "open" {
                item["owner"] = Value::Null;
            }
            if state == "claimed" {
                item["expires_at"] = json!(expiry);
            }
            item["attempt"] = json!(row.get::<_, u64>("attempt")?);
            active.push(item);
        }
    }
    let mut events = c.prepare(
        "SELECT ticket,department,at,event,owner FROM cycle_board_events
         WHERE department IN ('engineering','testing','feedback')
           AND event IN ('posted','claimed','released','expired','started','waiting',
                         'finished','ineligible','withdrawn','handoff')
         ORDER BY id DESC LIMIT 12",
    )?;
    let recent = events
        .query_map([], |row| {
            let mut item = board_ref(row)?;
            item["event"] = json!(row.get::<_, String>("event")?);
            item["at"] = json!(row.get::<_, u64>("at")?);
            Ok(item)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let approvals = if c.table_exists(None, "cycle_changes")? {
        counts(
            c,
            "SELECT target,count(*) FROM cycle_changes WHERE status='needs-approval'
          AND target IN ('feedback','swarm','topology','factory','runtime') GROUP BY target",
        )?
    } else {
        Counts::new()
    };
    Ok(Some(
        json!({"departments":departments,"total":total,"active":active,"recent":recent,
                   "approvals":approvals}),
    ))
}

fn counts(c: &Connection, sql: &str) -> Result<Counts> {
    let mut q = c.prepare(sql)?;
    Ok(
        q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<_>>()?,
    )
}
pub fn snapshot(path: &Path, after: &str) -> Result<Value> {
    snapshot_for(path, after, false)
}
fn snapshot_for(path: &Path, after: &str, lan: bool) -> Result<Value> {
    Ok(snapshot_with_report(path, after, lan, false)?.0)
}
fn snapshot_with_report(
    path: &Path,
    after: &str,
    lan: bool,
    include_report: bool,
) -> Result<(Value, Option<board::ProcessingReport>)> {
    snapshot_with_context(path, after, lan, include_report, None, None)
}

pub(crate) fn snapshot_with_context(
    path: &Path,
    after: &str,
    lan: bool,
    include_report: bool,
    control: Option<&Path>,
    agents: Option<&core::subagents::Registry>,
) -> Result<(Value, Option<board::ProcessingReport>)> {
    let mut s = json!({"heartbeat":null,"last_dream":null,"import_errors":0,"issues":{},
        "policy":null,"feedback_total":0,"dream_findings":0,"board_total":0,
        "work_orders":{},"release_candidates":{}});
    if !lan {
        s.as_object_mut().unwrap().extend(
            json!({"feedback_ports":{},"events":[],"issue_items":[],"next":null})
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    if include_report && !lan {
        s["processing_report"] = Value::Null;
    }
    if !path.exists() {
        return Ok((s, None));
    }
    let mut c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    c.busy_timeout(Duration::from_secs(2))?;
    let t = c.transaction()?;
    ensure!(core::expected_database(&t)?, "unsupported database");
    let state = t
        .query_row(
            "SELECT heartbeat,last_dream,import_errors FROM runtime_state WHERE id=1",
            [],
            |r| {
                Ok((
                    r.get::<_, Option<f64>>(0)?,
                    r.get::<_, Option<f64>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
        .unwrap_or_default();
    let issue_counts = counts(
        &t,
        "SELECT state,COUNT(*) FROM factory_issues
         WHERE state!='inactive' GROUP BY state",
    )?;
    s["heartbeat"] = json!(state.0);
    s["last_dream"] = json!(state.1);
    s["import_errors"] = json!(state.2);
    s["issues"] = json!(issue_counts);
    s["policy"] = json!(
        t.query_row("SELECT policy FROM config WHERE slot=1", [], |r| r
            .get::<_, String>(0))?
    );
    for (key, sql) in [
        ("feedback_total", "SELECT COUNT(*) FROM feedback_receipts"),
        ("dream_findings", "SELECT COUNT(*) FROM dream_findings"),
        ("board_total", "SELECT COUNT(*) FROM swarm_board"),
    ] {
        s[key] = json!(t.query_row(sql, [], |r| r.get::<_, i64>(0))?);
    }
    for (table, sql) in [
        (
            "work_orders",
            "SELECT 'total',COUNT(*) FROM work_orders UNION ALL
           SELECT 'verified',COUNT(DISTINCT order_id) FROM work_log
           WHERE json_extract(entry,'$.event')='tested'
             AND json_extract(entry,'$.outcome')='passed'",
        ),
        (
            "release_candidates",
            "SELECT state,COUNT(*) FROM release_candidates GROUP BY state",
        ),
    ] {
        let exists: bool = t.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
            [table],
            |r| r.get(0),
        )?;
        if exists {
            s[table] = json!(counts(&t, sql)?);
        }
    }
    if lan {
        return Ok((s, None));
    }
    if let Some(cycle) = cycle_status(&t)? {
        s["cycle"] = json!(cycle);
    }
    let port_counts = counts(
        &t,
        "SELECT port,COUNT(*) AS n FROM feedback_receipts GROUP BY port ORDER BY n DESC,port LIMIT 24",
    )?;
    let mut items = core::issues(&t, after, 51)?;
    let next = if items.len() > 50 {
        items.pop();
        items
            .last()
            .and_then(|x| x["id"].as_str())
            .map(str::to_owned)
    } else {
        None
    };
    if let Some(board) = cycle_board(&t, &items)? {
        s["cycle_board"] = board;
    }
    let events = board::read(&t, None, 0, 25, true)?;
    let report = if include_report {
        board::last_imported_run_report(&t)?
    } else {
        None
    };
    if include_report && !lan {
        s["processing_report"] = json!(report.as_ref());
    }
    s["feedback_ports"] = json!(port_counts);
    s["events"] = json!(events);
    s["issue_items"] = json!(items);
    s["next"] = json!(next);
    s["dialogue"] = core::dialogue::snapshot(&t)?;
    s["dialogue"]["agents"] = match agents {
        Some(registry) => registry.listing(),
        None => core::subagents::Registry::default().listing(),
    };
    s["approval"] = core::approval::snapshot(&t, control)?;
    Ok((s, report))
}

fn local_json_request(
    request: &Request,
    host: &str,
) -> std::result::Result<(), (u16, &'static str)> {
    let origin_ok =
        unique_header(request, "Origin").is_some_and(|origin| origin == format!("http://{host}"));
    let valid_length = unique_header(request, "Content-Length")
        .and_then(|n| n.parse::<usize>().ok())
        .is_some_and(|n| (1..=8192).contains(&n) && request.body_length() == Some(n));
    let content_type_ok = unique_header(request, "Content-Type").is_some_and(|value| {
        value
            .split(';')
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    });
    if !origin_ok {
        return Err((403, "Forbidden"));
    }
    if !valid_length {
        return Err((413, "Invalid request size"));
    }
    if !content_type_ok {
        return Err((415, "Expected application/json"));
    }
    Ok(())
}

fn reply_dialogue_result(
    request: Request,
    result: Result<Value>,
    agents: Option<&core::subagents::Registry>,
) {
    let failure = |message: &str| json!({"ok": false, "error": message}).to_string();
    match result {
        Ok(mut dialogue) => {
            if let Some(object) = dialogue.as_object_mut() {
                object.insert(
                    "agents".into(),
                    agents.cloned().unwrap_or_default().listing(),
                );
            }
            reply(
                request,
                200,
                "application/json",
                json!({"ok": true, "dialogue": dialogue}).to_string(),
            );
        }
        Err(error) if error.downcast_ref::<rusqlite::Error>().is_some() => {
            eprintln!("dialogue unavailable: {error:#}");
            reply(
                request,
                503,
                "application/json",
                failure("dialogue_unavailable"),
            );
        }
        Err(_) => reply(request, 422, "application/json", failure("invalid_request")),
    }
}

fn handle_dialogue(
    mut request: Request,
    path: &Path,
    host: &str,
    agents: Option<&core::subagents::Registry>,
) {
    let failure = |message: &str| json!({"ok": false, "error": message}).to_string();
    if let Err((status, message)) = local_json_request(&request, host) {
        reply(request, status, "application/json", failure(message));
        return;
    }
    let action: core::dialogue::DialogueAction = match core::read_json(request.as_reader(), 8192) {
        Ok(action) => action,
        Err(_) => {
            reply(
                request,
                400,
                "application/json",
                failure("Invalid dialogue request"),
            );
            return;
        }
    };
    match action {
        core::dialogue::DialogueAction::Ask { message, agent } => {
            let registry = agents.cloned().unwrap_or_default();
            let chosen = agent
                .as_deref()
                .unwrap_or_else(|| registry.default_id())
                .to_owned();
            if chosen == "factory" {
                let local = core::dialogue::DialogueAction::Ask {
                    message,
                    agent: None,
                };
                reply_dialogue_result(
                    request,
                    core::db(path).and_then(|mut c| core::dialogue::apply(&mut c, local)),
                    agents,
                );
                return;
            }
            if !registry.contains(&chosen) {
                reply(
                    request,
                    422,
                    "application/json",
                    failure("unknown_subagent"),
                );
                return;
            }
            let request_value =
                match core::db(path).and_then(|c| core::dialogue::agent_request(&c, &message)) {
                    Ok(value) => value,
                    Err(error) => {
                        reply_dialogue_result(request, Err(error), Some(&registry));
                        return;
                    }
                };
            let answer = match registry.run(&chosen, &request_value) {
                Ok(answer) => answer,
                Err(error) => {
                    eprintln!("sub-agent unavailable: {error:#}");
                    reply(
                        request,
                        502,
                        "application/json",
                        failure("subagent_unavailable"),
                    );
                    return;
                }
            };
            reply_dialogue_result(
                request,
                core::db(path).and_then(|mut c| {
                    core::dialogue::record_exchange(&mut c, &message, &answer, &chosen)
                }),
                Some(&registry),
            );
        }
        action => {
            reply_dialogue_result(
                request,
                core::db(path).and_then(|mut c| core::dialogue::apply(&mut c, action)),
                agents,
            );
        }
    }
}

fn handle_approval(mut request: Request, path: &Path, host: &str, control: Option<&Path>) {
    let failure = |message: &str| json!({"ok": false, "error": message}).to_string();
    if let Err((status, message)) = local_json_request(&request, host) {
        reply(request, status, "application/json", failure(message));
        return;
    }
    let action: core::approval::ApprovalAction = match core::read_json(request.as_reader(), 8192) {
        Ok(action) => action,
        Err(_) => {
            reply(
                request,
                400,
                "application/json",
                failure("Invalid approval request"),
            );
            return;
        }
    };
    let core::approval::ApprovalAction::Approve { digest } = action;
    if !core::approval::valid_digest(&digest) {
        reply(request, 422, "application/json", failure("invalid_digest"));
        return;
    }
    let Some(control) = control else {
        reply(
            request,
            409,
            "application/json",
            failure("approval_disabled"),
        );
        return;
    };
    match core::approval::approve(path, control, &digest) {
        Ok(approval) => reply(
            request,
            200,
            "application/json",
            json!({"ok": true, "approval": approval}).to_string(),
        ),
        Err(error) if error.downcast_ref::<rusqlite::Error>().is_some() => {
            eprintln!("approval unavailable: {error:#}");
            reply(
                request,
                503,
                "application/json",
                failure("approval_unavailable"),
            );
        }
        Err(error) => {
            eprintln!("approval rejected: {error:#}");
            reply(
                request,
                409,
                "application/json",
                failure("approval_rejected"),
            );
        }
    }
}
mod dashboard;
pub use dashboard::dashboard;
