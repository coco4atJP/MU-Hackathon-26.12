use super::*;
use std::fmt::Write as _;

const STYLE: &str = include_str!("dashboard.css");

struct ProxyView<'a> {
    host: &'a str,
    users: &'a [String],
    identity_header: &'static str,
}

impl<'a> ProxyView<'a> {
    fn new(host: &'a str, users: &'a [String], oidc: bool) -> Result<Self> {
        ensure!(
            host.len() <= 253
                && host.contains('.')
                && host.parse::<std::net::IpAddr>().is_err()
                && host.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }),
            "proxy host must be a DNS name without a scheme, port or path"
        );
        ensure!(
            !users.is_empty()
                && users.iter().all(|u| {
                    !u.is_empty()
                        && u.len() <= 254
                        && u.bytes()
                            .all(|b| b.is_ascii_graphic() && !b",*".contains(&b))
                }),
            "configure one or more exact proxy user identities"
        );
        Ok(Self {
            host,
            users,
            identity_header: if oidc {
                "Factory-Verified-User"
            } else {
                "Tailscale-User-Login"
            },
        })
    }

    fn allows(&self, request: &Request, backend_host: &str) -> bool {
        request
            .remote_addr()
            .is_some_and(|peer| peer.ip().is_loopback())
            && unique_header(request, "Host").is_some_and(|h| {
                h == backend_host
                    || h.eq_ignore_ascii_case(self.host)
                    || h.strip_suffix(":443")
                        .is_some_and(|h| h.eq_ignore_ascii_case(self.host))
            })
            && unique_header(request, self.identity_header)
                .is_some_and(|identity| self.users.iter().any(|u| u == identity))
    }
}

fn fmt_time(v: &Value) -> String {
    v.as_f64()
        .and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0))
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| "未記録".into())
}

fn render_processing_report(out: &mut String, report: Option<&board::ProcessingReport>) {
    out.push_str(
        "<section aria-labelledby=\"processing-report\" class=\"report\"><div class=\"sectionhead\"><h2 id=\"processing-report\">処理レポート</h2><span>直近 Run</span></div>",
    );
    let Some(report) = report else {
        out.push_str("<p class=\"report-empty\">まだ処理記録がありません</p></section>");
        return;
    };
    let _ = write!(
        out,
        "<dl class=\"report-grid\"><div><dt>Run ID</dt><dd><code>{}</code></dd></div>\
         <div><dt>開始時刻</dt><dd><time>{}</time></dd></div>\
         <div><dt>イベント総数</dt><dd><strong>{}</strong> 件</dd></div>\
         <div><dt>最後のイベント</dt><dd><code>{}</code> <time>{}</time></dd></div>\
         <div class=\"report-wide\"><dt>イベント別件数</dt><dd><ul class=\"report-counts\">",
        escape(&report.run),
        escape(&report.started_at),
        report.event_total,
        escape(&report.last_event),
        escape(&report.last_at),
    );
    for (event, count) in &report.event_counts {
        let _ = write!(out, "<li><code>{}</code> {count}</li>", escape(event));
    }
    out.push_str("</ul></dd></div>");
    if !report.learned_rules.is_empty() {
        out.push_str(
            "<div class=\"report-wide\"><dt>学んだルール</dt><dd><ul class=\"report-rules\">",
        );
        for rule in &report.learned_rules {
            let _ = write!(out, "<li><code>{}</code></li>", escape(rule));
        }
        out.push_str("</ul></dd></div>");
    }
    out.push_str("</dl></section>");
}

fn render(
    s: &Value,
    report: Option<&board::ProcessingReport>,
    replay: &Value,
    aggregate: bool,
    after: &str,
) -> String {
    let esc = |v: &Value| escape(v.as_str().unwrap_or("—"));
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let count = |v: &Value| v.as_array().map_or(0, Vec::len);
    let health = match s["heartbeat"].as_f64() {
        None => ("wait", "起動待ち"),
        Some(t)
            if (0.0..=30.0)
                .contains(&(chrono::Utc::now().timestamp_millis() as f64 / 1000.0 - t)) =>
        {
            ("live", "常駐中")
        }
        _ => ("stale", "更新停止の可能性"),
    };
    let scope = if aggregate {
        "プロキシ / 集計のみ"
    } else {
        "ローカル / 詳細"
    };
    let cursor = if after.is_empty() {
        "/".into()
    } else {
        format!("/?after={after}")
    };
    let mut out = format!(
        r#"<!doctype html>
<html lang="ja"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Software RSI Factory</title><style>{STYLE}</style></head>
<body><main><header><div><p class="serial">{scope} <span>· 読み取り専用</span></p>
<h1>Software RSI <em>Factory</em></h1></div><span class="status {}">{}</span></header>
<div class="deck"><span>最終稼働 <time>{}</time></span><span>実運用の分類ルール <code>{}</code></span>
<a class="reload" href="{cursor}">↻ 更新</a></div>
<section aria-labelledby="line"><div class="sectionhead"><h2 id="line">製品ライン</h2><span>実際の運用データ</span></div>
<ol class="line"><li><small>01　取り込み</small><strong>{}</strong><p>窓口からの報告</p></li>
<li><small>02　分類・キュー</small><strong>{}</strong><p>分類待ち / 要調査 {}</p></li>
<li><small>03　Swarm</small><strong>{}</strong><p>作業票 {}/ 検証済み {} · 読込エラー {}</p></li>
<li><small>04　リリース</small><strong>{}</strong><p>承認待ち · 外部配布は未接続</p></li></ol></section>
<section aria-labelledby="rsi" class="rsi"><div class="sectionhead"><h2 id="rsi">工場自身の改善</h2><span>RSI</span></div>
<div class="rsi-body"><div><h3>Dreaming</h3><p>合成プローブの指摘 <strong>{}</strong> 件</p>
<p>最終実行 <time>{}</time></p></div>
<div><h3>分類ルールの改善リプレイ</h3><p class="note">固定の合成ケース。実運用のデータ・分類ルールには反映しません。</p>
<p class="rules"><code>{}</code><span>→</span><code>{}</code></p>
<p>評価 {} 件中 <strong>{} 件改善</strong> · 回帰 {} 件</p>
<p class="note">承認を模擬 → 切替 → <code>{}</code> に復元</p></div></div></section>"#,
        health.0,
        health.1,
        fmt_time(&s["heartbeat"]),
        esc(&s["policy"]),
        n(&s["feedback_total"]),
        n(&s["issues"]["needs-triage"]),
        n(&s["issues"]["investigate"]),
        n(&s["board_total"]),
        n(&s["work_orders"]["total"]),
        n(&s["work_orders"]["verified"]),
        n(&s["import_errors"]),
        n(&s["release_candidates"]["pending"]),
        n(&s["dream_findings"]),
        fmt_time(&s["last_dream"]),
        esc(&replay["evaluation"]["baseline"]),
        esc(&replay["evaluation"]["candidate"]),
        n(&replay["evaluation"]["cases"]),
        count(&replay["evaluation"]["fixed"]),
        count(&replay["evaluation"]["regressions"]),
        esc(&replay["restored"]["policy"])
    );
    if aggregate {
        out.push_str("<footer>集計ビューには報告内容・根拠ID・実行ログを表示しません。</footer>");
    } else {
        render_processing_report(&mut out, report);
        out.push_str(
            "<section><div class=\"sectionhead\"><h2>窓口別の報告</h2></div><ul class=\"ports\">",
        );
        if let Some(ports) = s["feedback_ports"].as_object() {
            for (port, count) in ports {
                let _ = write!(out, "<li><code>{}</code> {count}</li>", escape(port));
            }
            if ports.is_empty() {
                out.push_str("<li>報告なし</li>");
            }
        }
        out.push_str("</ul></section><section><div class=\"sectionhead\"><h2>ローカル Issue</h2></div><div class=\"scroll\"><table><thead><tr><th>領域</th><th>症状</th><th>状態</th><th>根拠イベント</th></tr></thead><tbody>");
        let items = s["issue_items"].as_array().into_iter().flatten();
        if items.clone().next().is_none() {
            out.push_str("<tr><td colspan=\"4\">表示できる Issue はありません</td></tr>");
        }
        for x in items {
            let evidence = x["evidence_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .map(&esc)
                .collect::<Vec<_>>()
                .join(" · ");
            let _ = write!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td><code>{evidence}</code></td></tr>",
                esc(&x["area"]),
                esc(&x["code"]),
                esc(&x["state"])
            );
        }
        out.push_str("</tbody></table></div><nav aria-label=\"Issueのページ\">");
        if !after.is_empty() {
            out.push_str("<a href=\"/\">最初のページ</a> ");
        }
        if let Some(next) = s["next"].as_str() {
            let _ = write!(out, "<a href=\"/?after={}\">次の50件 →</a>", escape(next));
        }
        out.push_str("</nav></section><section><div class=\"sectionhead\"><h2>最近の実行イベント</h2></div><div class=\"scroll\"><table><thead><tr><th>時刻</th><th>Run</th><th>イベント</th><th>判定</th></tr></thead><tbody>");
        let items = s["events"].as_array().into_iter().flatten();
        if items.clone().next().is_none() {
            out.push_str("<tr><td colspan=\"4\">ボードイベントなし</td></tr>");
        }
        for x in items {
            let _ = write!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&x["at"]),
                esc(&x["run"]),
                esc(&x["event"]),
                esc(x.get("verdict").unwrap_or(&x["status"]))
            );
        }
        out.push_str("</tbody></table></div></section>");
    }
    out.push_str("</main></body></html>");
    out
}

pub fn dashboard(
    path: &Path,
    port: u16,
    proxy_config: Option<(&str, &[String], bool)>,
) -> Result<()> {
    let proxy = proxy_config
        .map(|(host, users, oidc)| ProxyView::new(host, users, oidc))
        .transpose()?;
    let replay = core::demo()?;
    let (server, host) = listen(Ipv4Addr::LOCALHOST, port)?;
    let aggregate = proxy.is_some();
    eprintln!("Factory dashboard listening on http://{host}/");
    for request in server.incoming_requests() {
        let (url, after) = request
            .url()
            .split_once("?after=")
            .unwrap_or((request.url(), ""));
        let allowed = match &proxy {
            Some(proxy) => proxy.allows(&request, &host),
            None => unique_header(&request, "Host") == Some(host.as_str()),
        };
        if !allowed {
            reply(request, 403, "text/plain", "Forbidden".into());
        } else if request.method() != &Method::Get || !matches!(url, "/" | "/api/status") {
            reply(request, 404, "text/plain", "Not found".into());
        } else if !after.is_empty()
            && (aggregate || after.len() != 64 || !after.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            reply(request, 400, "text/plain", "Invalid cursor".into());
        } else {
            match snapshot_with_report(path, after, aggregate) {
                Ok((state, report)) if url == "/" => {
                    let body = render(&state, report.as_ref(), &replay, aggregate, after);
                    reply(request, 200, "text/html", body);
                }
                Ok((state, _)) => reply(request, 200, "application/json", state.to_string()),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proxy_configuration_rejects_wildcards_and_empty_access() {
        let valid = ["viewer@example.test".to_string()];
        assert!(ProxyView::new("factory.example.test", &valid, false).is_ok());
        for host in [
            "*",
            "https://factory.example.test",
            "factory.example.test:443",
            "100.64.0.1",
            "factory..test",
        ] {
            assert!(ProxyView::new(host, &valid, false).is_err());
        }
        assert!(ProxyView::new("factory.example.test", &[], false).is_err());
        assert!(ProxyView::new("factory.example.test", &["*".into()], false).is_err());
    }

    #[test]
    fn aggregate_html_and_status_omit_operational_details() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        core::collect(&mut core::db(&path)?, core::EXAMPLE)?;
        let detail = snapshot_for(&path, "", false)?;
        assert!(detail["issue_items"].is_array());
        let aggregate = snapshot_for(&path, "", true)?;
        assert_eq!(aggregate["policy"], core::BASE);
        for key in ["issue_items", "feedback_ports", "events", "next"] {
            assert!(aggregate.get(key).is_none());
        }
        let replay = core::demo()?;
        let shown = render(&aggregate, None, &replay, true, "");
        assert!(shown.contains("固定の合成ケース"));
        assert!(shown.contains("2 件改善"));
        assert!(!shown.contains("demo-01"));
        assert!(!shown.contains("根拠イベント"));
        assert!(!shown.contains("処理レポート"));
        assert_eq!(snapshot_for(&path, "", true)?["policy"], core::BASE);
        Ok(())
    }

    #[test]
    fn processing_report_shows_empty_message_when_board_has_no_records() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let _ = core::db(&path)?;
        let (state, report) = snapshot_with_report(&path, "", false)?;
        assert!(report.is_none());
        let html = render(&state, report.as_ref(), &core::demo()?, false, "");
        assert!(html.contains("処理レポート"));
        assert!(html.contains("まだ処理記録がありません"));
        assert!(!html.contains("学んだルール"));
        assert!(html.contains("03　Swarm"));
        Ok(())
    }

    #[test]
    fn processing_report_aggregates_only_latest_run_and_handles_invalid_details() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let c = core::db(&path)?;
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-old",
                "harness",
                1,
                "2026-12-10T00:00:00Z",
                "run_start",
                r#"{"learned_rule":"old-rule-must-not-leak"}"#
            ],
        )?;
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-old",
                "harness",
                2,
                "2026-12-10T00:01:00Z",
                "verdict",
                r#"{"verdict":"passed"}"#
            ],
        )?;
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-new",
                "harness",
                1,
                "2026-12-11T09:00:00Z",
                "run_start",
                ""
            ],
        )?;
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-new",
                "harness",
                2,
                "2026-12-11T09:01:00Z",
                "lane_done",
                "not-json"
            ],
        )?;
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-new",
                "harness",
                3,
                "2026-12-11T09:02:00Z",
                "lane_done",
                "[]"
            ],
        )?;
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-new",
                "harness",
                4,
                "2026-12-11T09:03:00Z",
                "run_end",
                r#"{"status":"planned"}"#
            ],
        )?;

        let (state, report) = snapshot_with_report(&path, "", false)?;
        assert_eq!(state["board_total"], 6);
        let report = report.expect("latest run report");
        assert_eq!(report.run, "run-new");
        assert_eq!(report.started_at, "2026-12-11T09:00:00Z");
        assert_eq!(report.event_total, 4);
        assert_eq!(
            report.event_counts,
            vec![
                ("run_start".into(), 1),
                ("lane_done".into(), 2),
                ("run_end".into(), 1),
            ]
        );
        assert_eq!(report.last_event, "run_end");
        assert_eq!(report.last_at, "2026-12-11T09:03:00Z");
        assert!(report.learned_rules.is_empty());

        let replay = core::demo()?;
        let html = render(&state, Some(&report), &replay, false, "");
        assert!(html.contains("run-new"));
        assert!(html.contains("2026-12-11T09:00:00Z"));
        assert!(html.contains("<strong>4</strong> 件"));
        assert!(html.contains("<li><code>lane_done</code> 2</li>"));
        assert!(html.contains("<code>run_end</code> <time>2026-12-11T09:03:00Z</time>"));
        assert!(!html.contains("学んだルール"));
        assert!(!html.contains("old-rule-must-not-leak"));
        assert!(html.contains("03　Swarm</small><strong>6</strong>"));

        let (_, agg_report) = snapshot_with_report(&path, "", true)?;
        assert!(agg_report.is_none());
        Ok(())
    }

    #[test]
    fn processing_report_renders_escaped_learned_rules_and_counts_over_25_events() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let c = core::db(&path)?;
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-many",
                "harness",
                1,
                "2026-12-12T00:00:00Z",
                "run_start",
                r#"{"learned_rule":"check <edge> & verify"}"#
            ],
        )?;
        for pos in 2..=30 {
            let details = if pos == 30 {
                r#"{"rules":["check <edge> & verify","keep-minimal"]}"#
            } else {
                "{}"
            };
            c.execute(
                "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
                rusqlite::params![
                    "run-many",
                    "harness",
                    pos,
                    format!("2026-12-12T00:00:{pos:02}Z"),
                    if pos == 30 { "run_end" } else { "lane_done" },
                    details
                ],
            )?;
        }
        let (state, report) = snapshot_with_report(&path, "", false)?;
        let report = report.expect("latest run report");
        assert_eq!(report.event_total, 30);
        assert_eq!(report.started_at, "2026-12-12T00:00:00Z");
        assert_eq!(report.last_event, "run_end");
        assert_eq!(report.last_at, "2026-12-12T00:00:30Z");
        assert_eq!(
            report.learned_rules,
            vec!["check <edge> & verify", "keep-minimal"]
        );

        let html = render(&state, Some(&report), &core::demo()?, false, "");
        assert!(html.contains("学んだルール"));
        assert!(html.contains("check &lt;edge&gt; &amp; verify"));
        assert!(html.contains("keep-minimal"));
        assert!(html.contains("<strong>30</strong> 件"));
        Ok(())
    }
}
