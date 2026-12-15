use super::*;
use std::fmt::Write as _;

const STYLE: &str = include_str!("dashboard.css");

#[derive(Clone, Copy)]
struct Lan {
    network: u32,
    mask: u32,
}
/// Tailscale assigns addresses from the shared 100.64.0.0/10 range.
fn tailscale_ip(ip: Ipv4Addr) -> bool {
    (u32::from(Ipv4Addr::new(100, 64, 0, 0))..=u32::from(Ipv4Addr::new(100, 127, 255, 255)))
        .contains(&u32::from(ip))
}

impl Lan {
    fn parse(ip: Ipv4Addr, cidr: &str) -> Result<Self> {
        let (network, prefix) = cidr
            .split_once('/')
            .ok_or_else(|| anyhow!("expected IPv4 CIDR"))?;
        let network: Ipv4Addr = network.parse()?;
        let prefix: u32 = prefix.parse()?;
        let rfc1918 = ip.is_private() && network.is_private() && (16..=32).contains(&prefix);
        let tailscale = tailscale_ip(ip) && tailscale_ip(network) && (10..=32).contains(&prefix);
        ensure!(
            rfc1918 || tailscale,
            "LAN requires RFC1918 IPv4 and a /16–/32 allowlist, or Tailscale 100.64.0.0/10 and a /10–/32 allowlist"
        );
        let mask = u32::MAX << (32 - prefix);
        let network = u32::from(network);
        ensure!(
            network & mask == network,
            "CIDR must use its network address"
        );
        let scope = Self { network, mask };
        ensure!(
            scope.allows(IpAddr::V4(ip)),
            "LAN IP must belong to the allowed subnet"
        );
        Ok(scope)
    }
    fn allows(self, peer: IpAddr) -> bool {
        matches!(peer, IpAddr::V4(ip) if u32::from(ip) & self.mask == self.network)
    }
}

fn fmt_time(v: &Value) -> String {
    v.as_f64()
        .and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0))
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| "未記録".into())
}

fn render(s: &Value, replay: &Value, lan: bool, after: &str) -> String {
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
    let scope = if lan {
        "LAN / 集計のみ"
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
    if lan {
        out.push_str("<footer>LANビューには報告内容・根拠ID・実行ログを表示しません。</footer>");
    } else {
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

pub fn dashboard(path: &Path, port: u16, lan_config: Option<(Ipv4Addr, &str)>) -> Result<()> {
    let scope = lan_config
        .map(|(ip, cidr)| Lan::parse(ip, cidr))
        .transpose()?;
    let replay = core::demo()?;
    let (server, host) = listen(lan_config.map_or(Ipv4Addr::LOCALHOST, |x| x.0), port)?;
    let lan = scope.is_some();
    eprintln!("Factory dashboard listening on http://{host}/");
    for request in server.incoming_requests() {
        let (url, after) = request
            .url()
            .split_once("?after=")
            .unwrap_or((request.url(), ""));
        if unique_header(&request, "Host") != Some(host.as_str())
            || scope.is_some_and(|scope| {
                !request
                    .remote_addr()
                    .is_some_and(|peer| scope.allows(peer.ip()))
            })
        {
            reply(request, 403, "text/plain", "Forbidden".into());
        } else if request.method() != &Method::Get || !matches!(url, "/" | "/api/status") {
            reply(request, 404, "text/plain", "Not found".into());
        } else if !after.is_empty()
            && (lan || after.len() != 64 || !after.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            reply(request, 400, "text/plain", "Invalid cursor".into());
        } else {
            match snapshot_for(path, after, lan) {
                Ok(state) if url == "/" => {
                    let body = render(&state, &replay, lan, after);
                    reply(request, 200, "text/html", body);
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lan_scope_is_explicit_private_and_subnet_limited() -> Result<()> {
        let ip = "192.168.1.10".parse()?;
        let scope = Lan::parse(ip, "192.168.1.0/24")?;
        assert!(scope.allows("192.168.1.99".parse()?));
        for peer in ["192.168.2.10", "127.0.0.1", "8.8.8.8", "::1"] {
            assert!(!scope.allows(peer.parse()?));
        }
        for cidr in [
            "0.0.0.0/0",
            "192.168.1.7/24",
            "192.168.2.0/24",
            "192.168.1.0/33",
            "192.168.0.0/15",
        ] {
            assert!(Lan::parse(ip, cidr).is_err());
        }
        assert!(Lan::parse(Ipv4Addr::UNSPECIFIED, "192.168.1.0/24").is_err());
        Ok(())
    }

    #[test]
    fn lan_scope_accepts_tailscale_cgnat_but_not_the_public_internet() -> Result<()> {
        let ip: Ipv4Addr = "100.121.153.76".parse()?;
        let scope = Lan::parse(ip, "100.64.0.0/10")?;
        assert!(scope.allows("100.100.1.1".parse()?));
        for peer in ["192.168.1.10", "127.0.0.1", "8.8.8.8", "100.128.0.1"] {
            assert!(!scope.allows(peer.parse()?));
        }
        for cidr in [
            "0.0.0.0/0",
            "100.64.0.0/9",
            "100.64.0.0/8",
            "100.121.153.76/10",
            "100.128.0.0/10",
        ] {
            assert!(Lan::parse(ip, cidr).is_err());
        }
        assert!(Lan::parse("192.168.1.10".parse()?, "100.64.0.0/10").is_err());
        assert!(Lan::parse(ip, "192.168.1.0/24").is_err());
        Ok(())
    }

    #[test]
    fn lan_html_and_status_omit_operational_details() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        core::collect(&mut core::db(&path)?, core::EXAMPLE)?;
        let detail = snapshot_for(&path, "", false)?;
        assert!(detail["issue_items"].is_array());
        let lan = snapshot_for(&path, "", true)?;
        assert_eq!(lan["policy"], core::BASE);
        for key in ["issue_items", "feedback_ports", "events", "next"] {
            assert!(lan.get(key).is_none());
        }
        let replay = core::demo()?;
        let shown = render(&lan, &replay, true, "");
        assert!(shown.contains("固定の合成ケース"));
        assert!(shown.contains("2 件改善"));
        assert!(!shown.contains("demo-01"));
        assert!(!shown.contains("根拠イベント"));
        assert_eq!(snapshot_for(&path, "", true)?["policy"], core::BASE);
        Ok(())
    }
}
