use crate::{board, core, feedback};
use anyhow::{Result, anyhow, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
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
    let mut s = json!({"heartbeat":null,"last_dream":null,"import_errors":0,"issues":{},
        "policy":null,"feedback_total":0,"dream_findings":0,"board_total":0,
        "work_orders":{},"release_candidates":{}});
    if !lan {
        s.as_object_mut().unwrap().extend(
            json!({
                "feedback_ports": {},
                "events": [],
                "issue_items": [],
                "next": null,
                "approval": {
                    "policy": null,
                    "candidate": core::NEXT,
                    "can_promote": false,
                    "can_rollback": false,
                    "proposal_areas": [],
                    "eval_cases": 0,
                    "eval_fixed": 0,
                    "eval_regressions": 0,
                    "decisions": [],
                    "pending_releases": []
                }
            })
            .as_object()
            .unwrap()
            .clone(),
        );
    }
    if !path.exists() {
        return Ok(s);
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
        "SELECT state,COUNT(*) FROM factory_issues GROUP BY state",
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
        return Ok(s);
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
    let events = board::read(&t, None, 0, 25, true)?;
    let report = core::report(&t)?;
    let eval = core::evaluate(&t)?;
    let active_policy = s["policy"].as_str().unwrap_or(core::BASE).to_owned();
    let proposal_areas: Vec<String> = report["factory_proposals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["area"].as_str().map(str::to_owned))
        .collect();
    let eval_cases = eval["cases"].as_u64().unwrap_or(0);
    let eval_fixed = eval["fixed"].as_array().map_or(0, Vec::len);
    let eval_regressions = eval["regressions"].as_array().map_or(0, Vec::len);
    let eligible = eval["eligible"].as_bool().unwrap_or(false);
    let can_promote = active_policy == core::BASE && !proposal_areas.is_empty() && eligible;
    let can_rollback = active_policy != core::BASE;
    let decisions: Vec<Value> = {
        let mut q =
            t.prepare("SELECT at,action,previous,next FROM decisions ORDER BY id DESC LIMIT 6")?;
        q.query_map([], |r| {
            Ok(json!({
                "at": r.get::<_, String>(0)?,
                "action": r.get::<_, String>(1)?,
                "previous": r.get::<_, String>(2)?,
                "next": r.get::<_, String>(3)?
            }))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    let has_releases: bool = t.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='release_candidates')",
        [],
        |r| r.get(0),
    )?;
    let pending_releases: Vec<Value> = if has_releases {
        let mut q = t.prepare(
            "SELECT id,product,cutoff,state FROM release_candidates \
             WHERE state='pending' ORDER BY cutoff DESC LIMIT 12",
        )?;
        q.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "product": r.get::<_, String>(1)?,
                "cutoff": r.get::<_, i64>(2)?,
                "state": r.get::<_, String>(3)?
            }))
        })?
        .collect::<rusqlite::Result<_>>()?
    } else {
        Vec::new()
    };
    s["feedback_ports"] = json!(port_counts);
    s["events"] = json!(events);
    s["issue_items"] = json!(items);
    s["next"] = json!(next);
    s["approval"] = json!({
        "policy": active_policy,
        "candidate": core::NEXT,
        "can_promote": can_promote,
        "can_rollback": can_rollback,
        "proposal_areas": proposal_areas,
        "eval_cases": eval_cases,
        "eval_fixed": eval_fixed,
        "eval_regressions": eval_regressions,
        "decisions": decisions,
        "pending_releases": pending_releases
    });
    Ok(s)
}
mod dashboard;
pub use dashboard::dashboard;
