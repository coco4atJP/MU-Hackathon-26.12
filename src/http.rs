use crate::{board, core, feedback};
use anyhow::{Result, anyhow, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tiny_http::{Header, Method, Request, Response, Server};

const APP: &str = include_str!("product.mjs");
const ADAPTER: &str = include_str!("../adapters/user-feedback.mjs");
const CSP: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'";

fn reply(request: Request, status: u16, kind: &str, body: String) {
    let mut response = Response::from_string(body).with_status_code(status);
    for (name, value) in [
        ("Content-Type", format!("{kind}; charset=utf-8")),
        ("Cache-Control", "no-store".into()),
        ("Content-Security-Policy", CSP.into()),
        ("X-Content-Type-Options", "nosniff".into()),
    ] {
        response.add_header(
            Header::from_bytes(name.as_bytes(), value.as_bytes())
                .expect("valid static HTTP header"),
        );
    }
    let _ = request.respond(response);
}
fn listen(port: u16) -> Result<(Server, String)> {
    ensure!(port > 0, "invalid port");
    let host = format!("127.0.0.1:{port}");
    let server = Server::http(&host).map_err(|e| anyhow!("{e}"))?;
    Ok((server, host))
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
pub fn product(path: &Path, port: u16) -> Result<()> {
    let m = feedback::parse(include_str!("../fixtures/feedback.toml"))?;
    let manifest = serde_json::to_string(&m)?;
    let sections = m
        .ports
        .iter()
        .map(|(key, p)| {
            format!(
                "<section><h2>{}</h2><div id=\"{key}\"></div></section>",
                escape(&p.label)
            )
        })
        .collect::<String>();
    let html = page(
        "Factory · サンプル製品",
        &format!(
            r#"<small>FACTORY / EXAMPLE PRODUCT</small><h1>報告窓口のデモ</h1>
        <p>選んだ項目だけを送ります。氏名・入力テキスト・操作履歴は送信しません。</p>{sections}<script type="module" src="/app.mjs"></script>"#
        ),
    );
    let (server, host) = listen(port)?;
    let origin = format!("http://{host}");
    for mut request in server.incoming_requests() {
        if unique_header(&request, "Host") != Some(host.as_str()) {
            reply(request, 403, "text/plain", "Forbidden".into());
            continue;
        }
        let (status, kind, body) = match (request.method(), request.url()) {
            (&Method::Get, "/") => (200, "text/html", html.clone()),
            (&Method::Get, "/app.mjs") => (200, "text/javascript", APP.into()),
            (&Method::Get, "/feedback.mjs") => (200, "text/javascript", ADAPTER.into()),
            (&Method::Get, "/ports") => (200, "application/json", manifest.clone()),
            (&Method::Post, "/api/feedback") => {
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
                    let val = core::read_json(request.as_reader(), 1024)
                        .and_then(|f| feedback::accept(&mut core::db(path)?, &m, f));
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
        reply(request, status, kind, body);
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
    if !path.exists() {
        return Ok(
            json!({"heartbeat":null,"last_dream":null,"import_errors":0,"issues":{},"feedback_ports":{},"events":[],"issue_items":[],"next":null}),
        );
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
    Ok(
        json!({"heartbeat":state.0,"last_dream":state.1,"import_errors":state.2,
        "issues":issue_counts,"feedback_ports":port_counts,"events":events,"issue_items":items,"next":next}),
    )
}
fn render(s: &Value) -> String {
    let escaped = |v: &Value| escape(v.as_str().unwrap_or_default());
    let mut body =
        String::from("<small>FACTORY / OBSERVATORY</small><h1>Software RSI Factory</h1>");
    let live = s["heartbeat"]
        .as_f64()
        .map(|t| {
            format!(
                "最終更新から {} 秒",
                ((chrono::Utc::now().timestamp() as f64 - t).max(0.0) as u64)
            )
        })
        .unwrap_or("未起動".into());
    let dream = s["last_dream"]
        .as_f64()
        .and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0))
        .map(|t| t.format("%m/%d %H:%M:%S UTC").to_string())
        .unwrap_or("未記録".into());
    body += &format!(
        "<section><b>常駐プロセス：</b>{live} · Dreaming：{dream} · 読めなかったボード：{}<br>分類待ち {} · 要調査 {}</section>",
        s["import_errors"].as_u64().unwrap_or(0),
        s["issues"]["needs-triage"].as_u64().unwrap_or(0),
        s["issues"]["investigate"].as_u64().unwrap_or(0)
    );
    body += "<h2>窓口別の報告</h2><ul>";
    if let Some(ports) = s["feedback_ports"].as_object() {
        for (port, count) in ports {
            body += &format!("<li>{} · {count}</li>", escape(port));
        }
    }
    body += "</ul><h2>ローカル Issue</h2><section><table><tr><th>領域</th><th>症状</th><th>状態</th><th>根拠イベント</th></tr>";
    for x in s["issue_items"].as_array().into_iter().flatten() {
        let evidence = x["evidence_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .map(&escaped)
            .collect::<Vec<_>>()
            .join(" · ");
        body += &format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td><code>{evidence}</code></td></tr>",
            escaped(&x["area"]),
            escaped(&x["code"]),
            escaped(&x["state"])
        );
    }
    body += "</table></section>";
    if let Some(next) = s["next"].as_str() {
        body += &format!("<a href=\"/?after={}\">次の50件</a> ", escape(next));
    }
    body += "<a href=\"/\">最初のページを更新</a><h2>最近の実行イベント</h2><section><table><tr><th>時刻</th><th>Run</th><th>イベント</th><th>判定</th></tr>";
    for x in s["events"].as_array().into_iter().flatten() {
        body += &format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escaped(&x["at"]),
            escaped(&x["run"]),
            escaped(&x["event"]),
            escaped(x.get("verdict").unwrap_or(&x["status"]))
        );
    }
    body += "</table></section>";
    page("Software RSI Factory", &body)
}
pub fn dashboard(path: &Path, port: u16) -> Result<()> {
    let (server, host) = listen(port)?;
    for request in server.incoming_requests() {
        let (url, after) = request
            .url()
            .split_once("?after=")
            .unwrap_or((request.url(), ""));
        if unique_header(&request, "Host") != Some(host.as_str()) {
            reply(request, 403, "text/plain", "Forbidden".into());
        } else if request.method() != &Method::Get || !matches!(url, "/" | "/api/status") {
            reply(request, 404, "text/plain", "Not found".into());
        } else if !after.is_empty()
            && (after.len() != 64 || !after.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            reply(request, 400, "text/plain", "Invalid cursor".into());
        } else {
            match snapshot(path, after) {
                Ok(state) if url == "/" => reply(request, 200, "text/html", render(&state)),
                Ok(state) => reply(request, 200, "application/json", state.to_string()),
                Err(_) => reply(
                    request,
                    503,
                    "text/plain",
                    "Status temporarily unavailable".into(),
                ),
            }
        }
    }
    Ok(())
}
