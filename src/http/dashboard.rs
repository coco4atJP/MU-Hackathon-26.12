use super::*;
use std::fmt::Write as _;

const STYLE: &str = include_str!("dashboard.css");
const SCRIPT: &str = include_str!("dashboard.js");

const ICON_BRAND: &str = r##"<svg width="18" height="18" viewBox="0 0 28 28" fill="none" aria-hidden="true"><ellipse cx="14" cy="14" rx="10" ry="4.8" transform="rotate(-38 14 14)" stroke="#c4ff2e" stroke-width="2.2"/><ellipse cx="14" cy="14" rx="10" ry="4.8" transform="rotate(38 14 14)" stroke="#c4ff2e" stroke-width="2.2"/><circle cx="14" cy="14" r="2.7" fill="#ffffff"/></svg>"##;
const ICON_REFRESH: &str = r#"<svg class="refresh-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/></svg>"#;
const ICON_SEARCH: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>"#;
const ICON_BUG: &str = r#"<svg class="kind-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m8 2 1.9 1.9M14.1 3.9 16 2"/><rect x="7" y="7" width="10" height="12" rx="5"/><path d="M4 13h3m10 0h3M5 9l2.5 1.5M19 9l-2.5 1.5M5 17l2.5-1.5M19 17l-2.5-1.5"/></svg>"#;
const ICON_TAP: &str = r#"<svg class="kind-icon friction" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 11V4a1.5 1.5 0 0 1 3 0v6"/><path d="M15 9.5a1.5 1.5 0 0 1 3 0V14a6 6 0 0 1-12 0v-2a1.5 1.5 0 0 1 3 0"/><path d="M9 12V7.5a1.5 1.5 0 0 1 3 0V11"/></svg>"#;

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

fn render_processing_report(out: &mut String, report: Option<&board::ProcessingReport>) {
    out.push_str(
        "<section aria-labelledby=\"processing-report\" class=\"report\"><div class=\"sectionhead\"><h2 id=\"processing-report\">処理レポート</h2><span>最後に取り込んだ Run</span></div><div id=\"processing-report-body\">",
    );
    let Some(report) = report else {
        out.push_str("<p class=\"report-empty\">まだ処理記録がありません</p></div></section>");
        return;
    };
    let _ = write!(
        out,
        "<dl class=\"report-grid\"><div><dt>Run ID</dt><dd><code>{}</code></dd></div>\
         <div><dt>開始・初回記録</dt><dd><time>{}</time></dd></div>\
         <div><dt>イベント総数</dt><dd><strong>{}</strong> 件</dd></div>\
         <div><dt>最後に取り込んだイベント</dt><dd><code>{}</code> <time>{}</time></dd></div>\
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
    out.push_str("</dl></div></section>");
}

fn fmt_time_full(v: &Value) -> String {
    v.as_f64()
        .and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0))
        .map(|t| {
            t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                .replace('T', " ")
        })
        .unwrap_or_else(|| "未記録".into())
}

fn fmt_time_short(v: &Value) -> String {
    v.as_f64()
        .and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0))
        .map(|t| format!("{}Z", t.format("%H:%M:%S")))
        .unwrap_or_else(|| "未記録".into())
}

fn fmt_event_clock(raw: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.format("%H:%M:%S").to_string())
        .unwrap_or_else(|_| {
            if raw.is_empty() {
                "—".into()
            } else {
                raw.to_owned()
            }
        })
}

fn state_badge_class(state: &str) -> &'static str {
    match state {
        "needs-triage" => "state-badge triage",
        "investigate" => "state-badge investigate",
        "prioritized-backlog" | "passed" | "planned" => "state-badge backlog",
        "failed" | "missing-seats" => "state-badge failed",
        _ => "state-badge",
    }
}

fn sorted_eval_cases(eval: &Value) -> Vec<(String, bool, bool)> {
    let fixed: std::collections::BTreeSet<&str> = eval["fixed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let regressions: std::collections::BTreeSet<&str> = eval["regressions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let Some(before) = eval["before"].as_object() else {
        return Vec::new();
    };
    let mut rows: Vec<(String, bool, bool)> = before
        .keys()
        .map(|k| {
            (
                k.clone(),
                fixed.contains(k.as_str()),
                regressions.contains(k.as_str()),
            )
        })
        .collect();
    rows.sort_by_key(|(name, is_fixed, is_reg)| {
        let rank = if *is_fixed {
            0
        } else if *is_reg {
            1
        } else {
            2
        };
        (rank, name.clone())
    });
    rows
}

fn render_svg_intake(out: &mut String, s: &Value, lan: bool) {
    if lan {
        out.push_str(
            r##"<g aria-label="集計インフロー">
  <rect x="22" y="294" width="102" height="50" rx="8" fill="#ffffff" stroke="#111316" stroke-width="2.2"/>
  <text x="73" y="316" text-anchor="middle" fill="#111316" font-size="11" font-weight="900">集計インフロー</text>
  <text x="73" y="332" text-anchor="middle" fill="#687382" font-size="9" font-weight="700" class="mono">集計のみ</text>
  <path d="M 124 319 L 176 319" stroke="#111316" stroke-width="11" fill="none"/>
  <path d="M 124 319 L 176 319" stroke="#00b368" stroke-width="6" fill="none"/>
  <path d="M 124 319 L 176 319" stroke="#c4ff2e" stroke-width="2.4" fill="none" class="stream-emerald"/>
</g>"##,
        );
        return;
    }

    let mut sorted: Vec<(String, u64)> = s["feedback_ports"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    out.push_str(
        r##"<g aria-label="窓口別の報告">
  <text x="70" y="254" text-anchor="middle" fill="#111316" font-size="11.5" font-weight="900">窓口別の報告</text>"##,
    );

    let ys = [266_i32, 314, 362];
    let ends = [302_i32, 324, 346];
    let colors = ["#00b368", "#1b5cff", "#ff4d1a"];

    for idx in 0..3 {
        let y = ys[idx];
        let cy = y + 16;
        let end_y = ends[idx];
        let color = colors[idx];
        let (label, count) = match sorted.get(idx) {
            Some((k, n)) => (k.as_str(), *n),
            None if idx == 0 && sorted.is_empty() => ("報告なし", 0),
            None => ("—", 0),
        };
        let _ = write!(
            out,
            r##"  <path d="M 118 {cy} C 146 {cy}, 148 {end_y}, 178 {end_y}" stroke="#111316" stroke-width="11" fill="none"/>
  <path d="M 118 {cy} C 146 {cy}, 148 {end_y}, 178 {end_y}" stroke="#00b368" stroke-width="6" fill="none"/>
  <path d="M 118 {cy} C 146 {cy}, 148 {end_y}, 178 {end_y}" stroke="#c4ff2e" stroke-width="2.2" fill="none" class="stream-emerald"/>
  <rect x="24" y="{}" width="96" height="32" rx="7" fill="#111316"/>
  <rect x="22" y="{y}" width="96" height="32" rx="7" fill="#ffffff" stroke="#111316" stroke-width="2"/>
  <circle cx="34" cy="{cy}" r="4" fill="{color}"/>
  <text id="port-name-{idx}" x="43" y="{}" fill="#111316" font-size="11" font-weight="800" class="mono">{}</text>
  <text id="port-count-{idx}" x="109" y="{}" text-anchor="end" fill="#111316" font-size="12.5" font-weight="900" class="mono">{count}</text>"##,
            y + 2,
            y + 20,
            escape(label),
            y + 20
        );
    }
    out.push_str("</g>");
}

fn render_crt_mascot(out: &mut String, say: &str, talk: bool, pending: u64) {
    let hint = if talk {
        "対話をひらく"
    } else {
        "CLICK TO CHEER"
    };
    let pending_badge = if talk {
        let hidden = if pending > 0 { "" } else { " hidden" };
        format!(
            r#"<span class="dialogue-cta-count" id="dialogue-cta-count"{hidden}>{pending}</span>"#
        )
    } else {
        String::new()
    };
    let label = if talk {
        "ファクトリーくん（クリックでFactoryと対話を開く）"
    } else {
        "ファクトリーくん（クリックでリアクション）"
    };
    let controls = if talk {
        r#" aria-controls="dialogue-drawer" title="クリックしてFactoryと対話を開く""#
    } else {
        ""
    };
    let cue = if talk {
        r#"<span class="crt-talk-hint" aria-hidden="true"><span class="crt-talk-dot"></span>Factoryと対話<span class="crt-talk-arrow">→</span></span>"#
    } else {
        ""
    };
    let _ = write!(
        out,
        r##"<section class="mascot-pod" aria-label="ファクトリーくんモニター">
  <div class="pod-header">
    <span class="pod-title"><span class="pod-led" aria-hidden="true"></span>ファクトリーくん MONITOR</span>
    <span class="pod-status"><span class="pod-hint">{hint}</span>{pending_badge}</span>
  </div>
  <div class="crt-bezel">
    <div id="crt-mascot" class="crt-screen" role="button" tabindex="0" aria-label="{label}"{controls}>
      <svg class="mascot-svg" viewBox="0 0 320 184" preserveAspectRatio="xMidYMid meet" role="img" aria-label="ファクトリーくん">
        <!-- Corner CRT Glint -->
        <path d="M 18 28 Q 22 14 44 12" fill="none" stroke="#ffffff" stroke-width="4" stroke-linecap="round" opacity="0.65"/>

        <!-- Celebratory Pixel Sparkles (visible on click/action) -->
        <g class="mascot-sparkles" fill="#ff4d1a" stroke="#111316" stroke-width="1.2">
          <path d="M 54 44 l 4 -10 l 4 10 l 10 4 l -10 4 l -4 10 l -4 -10 l -10 -4 Z" fill="#ffd400"/>
          <path d="M 244 122 l 3 -8 l 3 8 l 8 3 l -8 3 l -3 8 l -3 -8 l -8 -3 Z" fill="#c4ff2e"/>
          <circle cx="72" cy="118" r="4.5" fill="#1b5cff"/>
          <circle cx="258" cy="84" r="4" fill="#ff4d1a"/>
        </g>

        <!-- Speech Bubble -->
        <g transform="translate(206, 22)">
          <rect x="2" y="2" width="96" height="32" rx="16" fill="#111316"/>
          <rect x="0" y="0" width="96" height="32" rx="16" fill="#ffffff" stroke="#111316" stroke-width="2.4"/>
          <path d="M 14 29 L 4 38 L 24 31 Z" fill="#ffffff" stroke="#111316" stroke-width="2.2" stroke-linejoin="round"/>
          <rect x="12" y="24" width="15" height="6" fill="#ffffff"/>
          <text id="mascot-say" x="48" y="20.5" text-anchor="middle" fill="#111316" font-size="12.5" font-weight="900">{}</text>
        </g>

        <!-- Mascot Rig -->
        <g class="mascot-body-rig">
          <ellipse cx="158" cy="170" rx="52" ry="8" fill="#111316" fill-opacity="0.14"/>

          <!-- Left Arm Holding Metallic Wrench -->
          <g class="mascot-arm-left">
            <path d="M 114 140 C 96 142, 86 130, 88 118 C 90 110, 102 114, 112 126" fill="#ffffff" stroke="#111316" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>
            <g transform="translate(68, 86) rotate(-22)">
              <rect x="5" y="14" width="8" height="30" rx="3" fill="#cfd6de" stroke="#111316" stroke-width="2.4"/>
              <path d="M 1 4 A 9 9 0 1 0 17 4 L 13 11 L 5 11 Z" fill="#e5ebf2" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
            </g>
          </g>

          <!-- Right Waving Hand -->
          <g class="mascot-arm-right">
            <path d="M 202 140 C 220 138, 232 124, 228 112 C 224 102, 212 108, 202 124" fill="#ffffff" stroke="#111316" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>
          </g>

          <!-- Plump Torso & Work Overalls -->
          <path d="M 116 136 C 112 158, 118 168, 158 168 C 198 168, 204 158, 200 136 Z" fill="#ffffff" stroke="#111316" stroke-width="3" stroke-linejoin="round"/>
          <path d="M 130 144 H 186 L 182 167 H 134 Z" fill="#2c3540" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
          <rect x="148" y="151" width="20" height="8" rx="3.5" fill="#c4ff2e" stroke="#111316" stroke-width="1.6"/>

          <!-- Round Robot Head -->
          <rect x="108" y="76" width="100" height="68" rx="30" fill="#ffffff" stroke="#111316" stroke-width="3"/>
          <rect x="98" y="100" width="12" height="22" rx="5" fill="#9ca6b2" stroke="#111316" stroke-width="2.5"/>
          <rect x="206" y="100" width="12" height="22" rx="5" fill="#9ca6b2" stroke="#111316" stroke-width="2.5"/>

          <!-- Face Screen Visor -->
          <rect x="120" y="88" width="76" height="46" rx="18" fill="#181c23" stroke="#111316" stroke-width="2.4"/>
          <rect x="125" y="92" width="66" height="38" rx="14" fill="#ffffff"/>

          <!-- Rosy Cheeks -->
          <ellipse cx="134" cy="118" rx="6.5" ry="3.8" fill="#ff7f73" fill-opacity="0.72"/>
          <ellipse cx="182" cy="118" rx="6.5" ry="3.8" fill="#ff7f73" fill-opacity="0.72"/>

          <!-- Expressive Glossy Eyes (Cursor Tracking) -->
          <g class="mascot-eyes-normal">
            <g id="mascot-pupils">
              <ellipse cx="143" cy="109" rx="6.8" ry="8.8" fill="#111316"/>
              <circle cx="140.5" cy="105.5" r="2.7" fill="#ffffff"/>
              <circle cx="145.5" cy="112" r="1.3" fill="#ffffff"/>
              <ellipse cx="173" cy="109" rx="6.8" ry="8.8" fill="#111316"/>
              <circle cx="170.5" cy="105.5" r="2.7" fill="#ffffff"/>
              <circle cx="175.5" cy="112" r="1.3" fill="#ffffff"/>
            </g>
          </g>

          <!-- Happy Eyes (^ ^) -->
          <g class="mascot-eyes-happy" stroke="#111316" stroke-width="3.2" fill="none" stroke-linecap="round">
            <path d="M 136 111 Q 143 102 150 111"/>
            <path d="M 166 111 Q 173 102 180 111"/>
          </g>

          <!-- Happy Open Smile -->
          <path d="M 151 117 Q 158 126 165 117 Z" fill="#ff6b6b" stroke="#111316" stroke-width="2.2" stroke-linejoin="round"/>

          <!-- Safety-Yellow Hard Hat + Glowing Acid-Lime Antenna -->
          <line x1="158" y1="32" x2="158" y2="44" stroke="#111316" stroke-width="3.2" stroke-linecap="round"/>
          <circle class="mascot-antenna-bulb" cx="158" cy="26" r="7.5" fill="#c4ff2e" stroke="#111316" stroke-width="2.4"/>
          <path d="M 108 82 C 110 48, 132 42, 158 42 C 184 42, 206 48, 208 82 Z" fill="#ffd400" stroke="#111316" stroke-width="3" stroke-linejoin="round"/>
          <path d="M 147 43 L 144 76 M 169 43 L 172 76" stroke="#d49600" stroke-width="2.2" stroke-linecap="round"/>
          <path d="M 121 70 C 123 58, 131 52, 139 50" fill="none" stroke="#fff5b0" stroke-width="3.6" stroke-linecap="round"/>
          <path d="M 98 82 Q 158 72 218 82 Q 216 90 206 89 Q 158 80 110 89 Q 100 90 98 82 Z" fill="#ffb800" stroke="#111316" stroke-width="2.8" stroke-linejoin="round"/>
        </g>

        <text x="296" y="172" text-anchor="end" fill="#4f6053" font-size="9" font-weight="800" class="mono">FACTORY-BUDDY // LIVE</text>
      </svg>{cue}
    </div>
  </div>
</section>"##,
        escape(say)
    );
}

fn render_kinetic_flow_svg(out: &mut String, s: &Value, replay: &Value, lan: bool) {
    let esc = |v: &Value| escape(v.as_str().unwrap_or("—"));
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let count = |v: &Value| v.as_array().map_or(0, Vec::len);

    let policy_str = esc(&s["policy"]);
    let feedback_total = n(&s["feedback_total"]);
    let needs_triage = n(&s["issues"]["needs-triage"]);
    let investigate = n(&s["issues"]["investigate"]);
    let open_issues: u64 = s["issues"]
        .as_object()
        .map(|m| m.values().filter_map(Value::as_u64).sum())
        .unwrap_or(needs_triage + investigate);
    let active = s["cycle_board"]["total"].as_u64();
    let board_total = active.unwrap_or_else(|| n(&s["board_total"]));
    let swarm_label = if active.is_some() {
        "掲示板・未完了"
    } else {
        "検査・組立 Swarm"
    };
    let wo_total = n(&s["work_orders"]["total"]);
    let wo_verified = n(&s["work_orders"]["verified"]);
    let import_errors = n(&s["import_errors"]);
    let pending_rel = n(&s["release_candidates"]["pending"]);
    let dream_findings = n(&s["dream_findings"]);
    let dream_short = fmt_time_short(&s["last_dream"]);

    let baseline = esc(&replay["evaluation"]["baseline"]);
    let candidate = esc(&replay["evaluation"]["candidate"]);
    let restored = esc(&replay["restored"]["policy"]);
    let cases = n(&replay["evaluation"]["cases"]);
    let fixed_count = count(&replay["evaluation"]["fixed"]);
    let regressions_count = count(&replay["evaluation"]["regressions"]);
    let qc_bg = if regressions_count > 0 {
        "#ff4d1a"
    } else {
        "#c4ff2e"
    };
    let qc_ink = if regressions_count > 0 {
        "#ffffff"
    } else {
        "#111316"
    };
    let err_color = if import_errors > 0 {
        "#ff4d1a"
    } else {
        "#4a515c"
    };

    // Real symptom labels for gliding conveyor capsules (generic in LAN mode)
    let mut cap_labels: Vec<String> = if lan {
        vec!["event-a".into(), "event-b".into(), "event-c".into()]
    } else {
        s["issue_items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x["code"].as_str().map(str::to_owned))
            .take(3)
            .collect()
    };
    cap_labels.resize(3, "—".into());
    let trim_cap = |v: &str| {
        if v.chars().count() > 15 {
            format!("{}…", v.chars().take(14).collect::<String>())
        } else {
            v.to_owned()
        }
    };
    let cap0 = escape(&trim_cap(&cap_labels[0]));
    let cap1 = escape(&trim_cap(&cap_labels[1]));
    let cap2 = escape(&trim_cap(&cap_labels[2]));

    out.push_str(
        r##"<section class="flow-canvas" aria-label="工場フロア稼働フロー図">
<svg class="flow-svg" viewBox="0 0 1050 810" preserveAspectRatio="xMidYMid meet" role="img" aria-labelledby="flow-svg-title">
  <title id="flow-svg-title">Software RSI Factory 2.5D 稼働フローと隔離RSI実験室</title>
  <defs>
    <pattern id="caution-stripes" width="20" height="20" patternUnits="userSpaceOnUse" patternTransform="rotate(-45)">
      <rect width="20" height="20" fill="#111316"/>
      <rect width="10" height="20" fill="#ffd400"/>
    </pattern>
    <clipPath id="clip-belt-caps"><rect x="318" y="302" width="194" height="38"/></clipPath>
  </defs>

  <!-- Drafting Floor Corner Crosshairs -->
  <g stroke="#b8b4a8" stroke-width="1.2" opacity="0.7" aria-hidden="true">
    <path d="M 330 62 h 12 m -6 -6 v 12 M 690 62 h 12 m -6 -6 v 12 M 990 62 h 12 m -6 -6 v 12 M 330 434 h 12 m -6 -6 v 12 M 690 434 h 12 m -6 -6 v 12"/>
  </g>

  <!-- Top-Left Title Plate & Color Legend -->
  <g transform="translate(22, 18)">
    <rect x="2" y="2" width="268" height="28" rx="6" fill="#111316"/>
    <rect x="0" y="0" width="268" height="28" rx="6" fill="#ffffff" stroke="#111316" stroke-width="2"/>
    <text x="134" y="18" text-anchor="middle" fill="#111316" font-size="11.5" font-weight="900" class="mono">DRAFTING FLOOR // KINETIC FLOW</text>
    <text x="2" y="47" fill="#4e5662" font-size="11.5" font-weight="800">→ 製品ライン · PRODUCT LINE</text>
    <circle cx="8" cy="66" r="4.5" fill="#00b368"/>
    <text x="17" y="70" fill="#111316" font-size="10.5" font-weight="800">製品不具合</text>
    <circle cx="84" cy="66" r="4.5" fill="#1b5cff"/>
    <text x="93" y="70" fill="#111316" font-size="10.5" font-weight="800">操作シグナル</text>
    <circle cx="170" cy="66" r="4.5" fill="#8b5cf6"/>
    <text x="179" y="70" fill="#111316" font-size="10.5" font-weight="800">合成RSI</text>
    <circle cx="234" cy="66" r="4.5" fill="#ff4d1a"/>
    <text x="243" y="70" fill="#111316" font-size="10.5" font-weight="800">出荷・承認</text>
  </g>

  <!-- Lower High-Contrast Matte-Black RSI Cleanroom Floor -->
  <rect x="0" y="492" width="1050" height="318" fill="#141122"/>
  <path d="M 22 528 H 352 L 338 554 H 22 Z" fill="#b9a4ff"/>
  <text x="34" y="545" fill="#141122" font-size="12" font-weight="900">工場自身の改善 · RSI CLEANROOM（独立検証区画）</text>
"##,
    );

    render_svg_intake(out, s, lan);

    let _ = write!(
        out,
        r##"
  <!-- ==================== CONVEYOR WITH REAL SYMPTOM CAPSULES ==================== -->
  <g>
    <rect x="318" y="302" width="194" height="38" fill="#323842" stroke="#111316" stroke-width="2.4"/>
    <line x1="318" y1="308" x2="512" y2="308" stroke="#111316" stroke-width="1.6"/>
    <line x1="318" y1="334" x2="512" y2="334" stroke="#111316" stroke-width="1.6"/>
    <g clip-path="url(#clip-belt-caps)">
      <g class="capsule-train">
        <rect x="248" y="311" width="96" height="20" rx="10" fill="#ffffff" stroke="#111316" stroke-width="1.8"/>
        <text id="capsule-label-0" x="296" y="324" text-anchor="middle" fill="#111316" font-size="9.5" font-weight="800" class="mono">{cap0}</text>
        <rect x="356" y="311" width="106" height="20" rx="10" fill="#c4ff2e" stroke="#111316" stroke-width="1.8"/>
        <text id="capsule-label-1" x="409" y="324" text-anchor="middle" fill="#111316" font-size="9.5" font-weight="800" class="mono">{cap1}</text>
        <rect x="474" y="311" width="104" height="20" rx="10" fill="#dbeafe" stroke="#1b5cff" stroke-width="1.8"/>
        <text id="capsule-label-2" x="526" y="324" text-anchor="middle" fill="#1e3a8a" font-size="9.5" font-weight="800" class="mono">{cap2}</text>
      </g>
    </g>
  </g>

  <!-- ==================== UPPER EMERALD BRANCH -> UNIT-03 ==================== -->
  <g class="station-hit" data-inspect="issues" data-filter="product" role="button" tabindex="0" aria-label="製品不具合でIssueを絞込">
    <path d="M 632 296 C 674 296, 672 222, 718 222" stroke="#111316" stroke-width="22" fill="none"/>
    <path d="M 632 296 C 674 296, 672 222, 718 222" stroke="#00b368" stroke-width="15" fill="none"/>
    <path d="M 632 296 C 674 296, 672 222, 718 222" stroke="#c4ff2e" stroke-width="3.6" fill="none" class="stream-emerald"/>
    <!-- Floating Product Bug Count Plate -->
    <rect x="577" y="143" width="128" height="46" rx="8" fill="#111316"/>
    <rect class="hit-outline" x="574" y="140" width="128" height="46" rx="8" fill="#ffffff" stroke="#111316" stroke-width="2.2"/>
    <text x="638" y="158" text-anchor="middle" fill="#111316" font-size="10.5" font-weight="900">製品不具合 · 分類待ち</text>
    <text id="sub-triage" x="638" y="179" text-anchor="middle" fill="#00b368" font-size="18" font-weight="900" class="mono">{needs_triage}</text>
  </g>

  <!-- ==================== LOWER COBALT FRICTION BYPASS ==================== -->
  <g class="station-hit" data-inspect="issues" data-filter="friction" role="button" tabindex="0" aria-label="操作シグナルでIssueを絞込">
    <path d="M 632 342 C 674 342, 674 398, 720 398" stroke="#111316" stroke-width="20" fill="none"/>
    <path d="M 632 342 C 674 342, 674 398, 720 398" stroke="#1b5cff" stroke-width="13" fill="none"/>
    <path d="M 632 342 C 674 342, 674 398, 720 398" stroke="#bae6fd" stroke-width="3.2" fill="none" class="stream-cobalt"/>
    <!-- 2.5D Cobalt Pocket -->
    <rect x="724" y="362" width="154" height="72" rx="10" fill="#111316"/>
    <rect class="hit-outline" x="720" y="358" width="154" height="72" rx="10" fill="#ffffff" stroke="#1b5cff" stroke-width="2.6"/>
    <text x="797" y="381" text-anchor="middle" fill="#111316" font-size="11.5" font-weight="900">操作シグナル · 要調査</text>
    <text id="sub-investigate" x="797" y="415" text-anchor="middle" fill="#1b5cff" font-size="28" font-weight="900" class="mono">{investigate}</text>
  </g>

  <!-- ==================== CONVEYOR 3: UNIT-03 -> UNIT-04 ==================== -->
  <g aria-hidden="true">
    <path d="M 848 222 L 896 222" stroke="#111316" stroke-width="20" fill="none"/>
    <path d="M 848 222 L 896 222" stroke="#535d69" stroke-width="13" fill="none"/>
    <path d="M 848 222 L 896 222" stroke="#c4ff2e" stroke-width="3" fill="none" class="stream-emerald"/>
  </g>

  <!-- ==================== RSI VERTICAL CONDUITS ==================== -->
  <!-- Downward Lavender Pipe -> LAB-A -->
  <g>
    <path d="M 278 360 L 278 392 Q 278 408 294 408 L 326 408 Q 342 408 342 424 L 342 588" stroke="#111316" stroke-width="16" fill="none"/>
    <path d="M 278 360 L 278 392 Q 278 408 294 408 L 326 408 Q 342 408 342 424 L 342 588" stroke="#9b7bf7" stroke-width="10" fill="none"/>
    <path d="M 278 360 L 278 392 Q 278 408 294 408 L 326 408 Q 342 408 342 424 L 342 588" stroke="#ede9fe" stroke-width="2.8" fill="none" class="stream-violet"/>
    <g transform="translate(362, 530)">
      <circle cx="8" cy="8" r="7" fill="#251d42" stroke="#b9a4ff" stroke-width="1.6"/>
      <circle cx="8" cy="8" r="2.6" fill="#c4ff2e"/>
      <text x="20" y="12" fill="#e2d9ff" font-size="11" font-weight="800">読取観測</text>
    </g>
  </g>

  <!-- Horizontal Lavender Pipe: LAB-A -> LAB-B -->
  <g aria-hidden="true">
    <path d="M 412 694 L 468 694" stroke="#111316" stroke-width="16" fill="none"/>
    <path d="M 412 694 L 468 694" stroke="#9b7bf7" stroke-width="10" fill="none"/>
    <path d="M 412 694 L 468 694" stroke="#ede9fe" stroke-width="3" fill="none" class="stream-violet"/>
  </g>

  <!-- Upward Safety-Orange Return Pipe + Physical Valve: LAB-B -> UNIT-02 -->
  <g aria-hidden="true">
    <path d="M 594 590 L 594 446 Q 594 430 578 430 L 556 430 Q 540 430 540 414 L 540 374" stroke="#111316" stroke-width="16" fill="none"/>
    <path d="M 594 590 L 594 446 Q 594 430 578 430 L 556 430 Q 540 430 540 414 L 540 374" stroke="#ff4d1a" stroke-width="10" fill="none"/>
    <path d="M 594 590 L 594 446 Q 594 430 578 430 L 556 430 Q 540 430 540 414 L 540 374" stroke="#ffd400" stroke-width="2.6" fill="none" class="stream-orange"/>
    <rect class="hit-outline" x="576" y="523" width="174" height="34" rx="17" fill="#1e1736" stroke="#ff4d1a" stroke-width="1.8"/>
    <circle cx="594" cy="540" r="14" fill="#ff4d1a" stroke="#111316" stroke-width="2.4"/>
    <line x1="585" y1="531" x2="603" y2="549" stroke="#ffffff" stroke-width="2.6"/>
    <line x1="603" y1="531" x2="585" y2="549" stroke="#ffffff" stroke-width="2.6"/>
    <text x="616" y="544" fill="#fde68a" font-size="11.5" font-weight="800">変更は人の承認へ</text>
  </g>

  <!-- ==================== YELLOW/BLACK HAZARD BULKHEAD (PAINTED ON TOP) ==================== -->
  <g role="separator" aria-label="隔離境界">
    <rect x="0" y="476" width="1050" height="22" fill="url(#caution-stripes)"/>
    <line x1="0" y1="476" x2="1050" y2="476" stroke="#111316" stroke-width="2.4"/>
    <line x1="0" y1="498" x2="1050" y2="498" stroke="#111316" stroke-width="2.4"/>
    <rect x="358" y="472" width="334" height="30" rx="6" fill="#ffd400" stroke="#111316" stroke-width="2.4"/>
    <g transform="translate(369, 480)" stroke="#111316" stroke-width="2" fill="none" aria-hidden="true">
      <path d="M6.5 1 1.5 3v4c0 3 2 5 5 6 3-1 5-3 5-6V3l-5-2Z"/>
    </g>
    <text x="389" y="491" fill="#111316" font-size="11.5" font-weight="900">隔離境界 · 合成実験は実運用ラインへ自動反映しない</text>
  </g>

  <!-- ==================== 2.5D EXTRUDED MACHINE STATIONS ==================== -->

  <!-- UNIT-01: 2.5D Funnel Hopper Machine -->
  <g class="station-hit" data-inspect="issues" data-filter="all" role="button" tabindex="0" aria-label="UNIT-01 搬入口・取り込み（全Issue表示）">
    <!-- 3D Top Steel Hopper -->
    <polygon points="186,184 294,184 276,220 204,220" fill="#d9d7ce" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
    <polygon points="186,184 202,170 308,170 294,184" fill="#eceae2" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
    <polygon points="294,184 308,170 290,206 276,220" fill="#b4b1a6" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
    <!-- 2.5D Extruded Machine Body -->
    <polygon points="178,242 200,220 318,220 318,354 296,376 178,376" fill="#d4d2c9" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
    <rect class="hit-outline hit-face" x="178" y="242" width="118" height="134" rx="8" fill="#ffffff" stroke="#111316" stroke-width="2.4"/>
    <text x="190" y="262" fill="#687382" font-size="10.5" font-weight="800" class="mono">UNIT-01</text>
    <text x="190" y="279" fill="#111316" font-size="12.5" font-weight="900">搬入口・取り込み</text>
    <rect x="190" y="294" width="94" height="44" rx="6" fill="#111316"/>
    <text x="274" y="326" text-anchor="end" fill="#232c20" font-size="28" font-weight="900" class="mono">88</text>
    <text id="kpi-intake" x="274" y="326" text-anchor="end" fill="#c4ff2e" font-size="28" font-weight="900" class="mono">{feedback_total}</text>
    <rect x="190" y="348" width="94" height="19" rx="4" fill="#f3f1ea" stroke="#c8c4b8" stroke-width="1"/>
    <text x="237" y="361" text-anchor="middle" fill="#4e5662" font-size="9" font-weight="800">重複排除 · 記号のみ</text>
  </g>

  <!-- UNIT-02: 2.5D Optical Diverter with Tilted QC Sticker -->
  <g class="station-hit" data-inspect="issues" data-filter="all" role="button" tabindex="0" aria-label="UNIT-02 仕分け機・分類・キュー">
    <polygon points="502,216 516,204 644,204 644,364 630,376 502,376" fill="#d4d2c9" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
    <rect class="hit-outline hit-face" x="502" y="216" width="128" height="160" rx="9" fill="#ffffff" stroke="#111316" stroke-width="2.4"/>
    <text x="514" y="236" fill="#687382" font-size="10.5" font-weight="800" class="mono">UNIT-02</text>
    <text x="514" y="252" fill="#111316" font-size="12" font-weight="900">仕分け機・分類</text>
    <!-- Playful Tilted Safety-Orange QC Decal -->
    <g transform="translate(514, 262) rotate(-3.5)">
      <rect x="0" y="0" width="76" height="20" rx="4" fill="#ff4d1a" stroke="#111316" stroke-width="1.6"/>
      <text id="sorter-policy" x="38" y="13.5" text-anchor="middle" fill="#ffffff" font-size="10" font-weight="900" class="mono">{policy_str}</text>
    </g>
    <!-- Sculpted Y-Diverter Graphic -->
    <path d="M 514 316 h 24 c 10 0 12 -18 28 -18 h 22 m -6 -5 6 5 -6 5" stroke="#111316" stroke-width="3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
    <path d="M 538 316 c 10 0 12 18 28 18 h 22 m -6 -5 6 5 -6 5" stroke="#111316" stroke-width="3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
    <!-- Black LCD -->
    <rect x="556" y="330" width="62" height="36" rx="5" fill="#111316"/>
    <text x="610" y="357" text-anchor="end" fill="#232c20" font-size="24" font-weight="900" class="mono">88</text>
    <text id="kpi-queue" x="610" y="357" text-anchor="end" fill="#c4ff2e" font-size="24" font-weight="900" class="mono">{open_issues}</text>
  </g>

  <!-- UNIT-03: 2.5D Swarm Workshop with Spinning Gear & Helper Mini-Bot -->
  <g class="station-hit" data-inspect="swarm" role="button" tabindex="0" aria-label="UNIT-03 検査・組立 Swarm（イベント表示）">
    <polygon points="712,138 726,126 860,126 860,290 846,302 712,302" fill="#d4d2c9" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
    <rect class="hit-outline hit-face" x="712" y="138" width="134" height="164" rx="9" fill="#ffffff" stroke="#111316" stroke-width="2.4"/>
    <text x="724" y="158" fill="#687382" font-size="10.5" font-weight="800" class="mono">UNIT-03</text>
    <text x="724" y="174" fill="#111316" font-size="12" font-weight="900" id="swarm-label">{swarm_label}</text>
    <!-- Mini-Bot + Spinning Gear inside Workshop Window -->
    <g transform="translate(722, 186)">
      <rect x="0" y="0" width="52" height="48" rx="6" fill="#eef4f0" stroke="#111316" stroke-width="1.8"/>
      <g class="svg-gear" style="transform-origin: 39px 14px" stroke="#00b368" stroke-width="2" fill="none">
        <circle cx="39" cy="14" r="6"/>
        <path d="M 39 5 v 3 M 39 20 v 3 M 30 14 h 3 M 45 14 h 3"/>
      </g>
      <!-- Tiny Cute Helper Bot -->
      <g class="mini-bot-bob">
        <rect x="10" y="20" width="22" height="18" rx="6" fill="#ffffff" stroke="#111316" stroke-width="1.8"/>
        <circle cx="17" cy="29" r="2" fill="#111316"/>
        <circle cx="25" cy="29" r="2" fill="#111316"/>
        <path d="M 10 21 Q 21 13 32 21 Z" fill="#ffd400" stroke="#111316" stroke-width="1.6"/>
      </g>
      <text class="spark-pop" x="6" y="14" fill="#ff4d1a" font-size="10">✦</text>
    </g>
    <!-- LCD -->
    <rect x="782" y="192" width="54" height="42" rx="5" fill="#111316"/>
    <text x="828" y="223" text-anchor="end" fill="#232c20" font-size="25" font-weight="900" class="mono">88</text>
    <text id="kpi-swarm" x="828" y="223" text-anchor="end" fill="#c4ff2e" font-size="25" font-weight="900" class="mono">{board_total}</text>
    <!-- 3 Compact Status Pills -->
    <rect x="722" y="246" width="54" height="20" rx="4" fill="#f3f1ea" stroke="#c8c4b8" stroke-width="1"/>
    <text id="sub-wo" x="749" y="259" text-anchor="middle" fill="#111316" font-size="9" font-weight="800" class="mono">作業票 {wo_total}</text>
    <rect x="780" y="246" width="56" height="20" rx="4" fill="#e6f9f0" stroke="#00b368" stroke-width="1"/>
    <text id="sub-verified" x="808" y="259" text-anchor="middle" fill="#007a47" font-size="9" font-weight="800" class="mono">✓ 検証済 {wo_verified}</text>
    <rect x="722" y="272" width="114" height="19" rx="4" fill="#f3f1ea" stroke="#c8c4b8" stroke-width="1"/>
    <text id="sub-err" x="779" y="285" text-anchor="middle" fill="{err_color}" font-size="9" font-weight="800" class="mono">エラー {import_errors}</text>
  </g>

  <!-- UNIT-04: 2.5D Crossing-Gate Release Station -->
  <g role="group" aria-label="UNIT-04 出荷ゲート（読み取り専用）">
    <polygon points="894,138 908,126 1034,126 1034,290 1020,302 894,302" fill="#d4d2c9" stroke="#111316" stroke-width="2.4" stroke-linejoin="round"/>
    <rect class="hit-outline hit-face" x="894" y="138" width="126" height="164" rx="9" fill="#ffffff" stroke="#111316" stroke-width="2.4"/>
    <text x="906" y="158" fill="#687382" font-size="10.5" font-weight="800" class="mono">UNIT-04</text>
    <text x="906" y="174" fill="#111316" font-size="12" font-weight="900">出荷ゲート</text>
    <!-- Striped Crossing Barrier Arm -->
    <rect x="906" y="214" width="14" height="22" rx="2.5" fill="#ff4d1a" stroke="#111316" stroke-width="2"/>
    <path d="M 914 216 L 950 194" stroke="#ff4d1a" stroke-width="6.5" stroke-linecap="round"/>
    <path d="M 917 214.5 L 947 196" stroke="#ffffff" stroke-width="4" stroke-dasharray="5 6"/>
    <!-- LCD -->
    <rect x="956" y="192" width="54" height="42" rx="5" fill="#111316"/>
    <text x="1002" y="223" text-anchor="end" fill="#2d1a14" font-size="25" font-weight="900" class="mono">88</text>
    <text id="kpi-release" x="1002" y="223" text-anchor="end" fill="#ff4d1a" font-size="25" font-weight="900" class="mono">{pending_rel}</text>
    <!-- Dangling Padlock Footer -->
    <rect x="904" y="248" width="106" height="42" rx="5" fill="#fff7ed" stroke="#ff4d1a" stroke-width="1.3"/>
    <text x="957" y="266" text-anchor="middle" fill="#c2410c" font-size="9.5" font-weight="900">🔒 承認待ち</text>
    <text x="957" y="281" text-anchor="middle" fill="#7c2d12" font-size="8.8" font-weight="700">外部配布未接続</text>
  </g>

  <!-- ==================== 2.5D RSI CLEANROOM LABS ==================== -->

  <!-- LAB-A: Dreaming Probe Chamber with Floating Zzz! -->
  <g class="station-hit" data-inspect="rsi" role="button" tabindex="0" aria-label="LAB-A Dreaming 探索槽">
    <polygon points="242,588 254,578 424,578 424,752 412,764 242,764" fill="#2b2150" stroke="#a78bfa" stroke-width="2" stroke-linejoin="round"/>
    <rect class="hit-outline" x="242" y="588" width="170" height="176" rx="10" fill="#1f1938" stroke="#b9a4ff" stroke-width="2.2"/>
    <text x="256" y="608" fill="#c4b5fd" font-size="10.5" font-weight="800" class="mono">LAB-A</text>
    <text x="256" y="625" fill="#ffffff" font-size="12.5" font-weight="900">Dreaming 探索槽</text>
    <!-- Playful Floating Zzz particles! -->
    <text class="zzz-1 mono" x="356" y="618" fill="#c4ff2e" font-size="12" font-weight="900">Z</text>
    <text class="zzz-2 mono" x="372" y="608" fill="#b9a4ff" font-size="14" font-weight="900">z</text>
    <text class="zzz-3 mono" x="388" y="598" fill="#ffd400" font-size="11" font-weight="900">z</text>
    <!-- Radar Scope -->
    <circle cx="290" cy="684" r="30" fill="#120e24" stroke="#a78bfa" stroke-width="1.8"/>
    <circle cx="290" cy="684" r="19" fill="none" stroke="#3c3064" stroke-width="1.1" stroke-dasharray="3 3"/>
    <circle cx="290" cy="684" r="9" fill="none" stroke="#3c3064" stroke-width="1.1"/>
    <g class="svg-radar" style="transform-origin: 290px 684px">
      <path d="M 290 684 L 290 655 A 29 29 0 0 1 312 667 Z" fill="rgba(196,255,46,0.32)"/>
      <line x1="290" y1="684" x2="290" y2="655" stroke="#c4ff2e" stroke-width="2"/>
    </g>
    <circle class="spark-pop" cx="303" cy="672" r="3.2" fill="#ffd400"/>
    <!-- Violet/Lime LCD -->
    <rect x="332" y="664" width="68" height="40" rx="6" fill="#0d0a1a" stroke="#4f4082" stroke-width="1.5"/>
    <text x="376" y="693" text-anchor="end" fill="#232c20" font-size="25" font-weight="900" class="mono">88</text>
    <text id="kpi-dream" x="376" y="693" text-anchor="end" fill="#c4ff2e" font-size="25" font-weight="900" class="mono">{dream_findings}</text>
    <text x="382" y="692" fill="#c4ff2e" font-size="11" font-weight="900">件</text>
    <text id="dream-time" x="327" y="746" text-anchor="middle" fill="#b8b0d6" font-size="10.5" class="mono">合成プローブ · {dream_short}</text>
  </g>

  <!-- LAB-B: Interactive A/B Arcade Switch Rig + Bouncy Hanko QC Stamp! -->
  <g class="station-hit" data-inspect="rsi" role="button" tabindex="0" aria-label="LAB-B ルール検証ベンチ">
    <polygon points="466,588 478,578 1034,578 1034,752 1022,764 466,764" fill="#2b2150" stroke="#a78bfa" stroke-width="2" stroke-linejoin="round"/>
    <rect class="hit-outline" x="466" y="588" width="556" height="176" rx="10" fill="#1f1938" stroke="#b9a4ff" stroke-width="2.2"/>
    <text x="482" y="608" fill="#c4b5fd" font-size="10.5" font-weight="800" class="mono">LAB-B</text>
    <text x="482" y="625" fill="#ffffff" font-size="12.5" font-weight="900">ルール検証ベンチ · 改善リプレイ</text>

    <!-- INTERACTIVE TACTILE A/B SIMULATOR SWITCH -->
    <g id="ab-sim-lever" class="ab-lever" role="button" tabindex="0" aria-label="合成リプレイ切替（exact-v1 と timeout-alias-v2 を比較）">
      <title>クリックして exact-v1 と timeout-alias-v2 の5ケース差分をリアルタイム比較！（実運用ルールは変更しません）</title>
      <rect class="lever-shell" x="752" y="596" width="256" height="32" rx="8" fill="#110e1f" stroke="#7c68c4" stroke-width="1.8"/>
      <rect id="sim-pill-before" x="756" y="600" width="90" height="24" rx="5" fill="#261f42"/>
      <text id="sim-txt-before" x="801" y="615.5" text-anchor="middle" fill="#b8b0d6" font-size="10" font-weight="900" class="mono">{baseline}</text>
      <text x="857" y="616" text-anchor="middle" fill="#ffd400" font-size="12" font-weight="900">⇄</text>
      <rect id="sim-pill-after" x="868" y="600" width="136" height="24" rx="5" fill="#c4ff2e"/>
      <text id="sim-txt-after" x="936" y="615.5" text-anchor="middle" fill="#111316" font-size="10" font-weight="900" class="mono">{candidate}</text>
    </g>

    <text x="482" y="652" fill="#ffffff" font-size="14" font-weight="900">評価 {cases} 件中 <tspan fill="#c4ff2e">{fixed_count} 件改善</tspan></text>
    <rect x="646" y="636" width="88" height="22" rx="11" fill="{qc_bg}"/>
    <text x="690" y="651" text-anchor="middle" fill="{qc_ink}" font-size="11" font-weight="900">✓ 回帰 {regressions_count} 件</text>

    <!-- Playful Tilted Hanko Stamp ("改善OK!" / "見逃し2") -->
    <g transform="translate(866, 698) rotate(-5)">
      <g id="lab-hanko" class="hanko-stamp">
        <rect x="0" y="0" width="96" height="26" rx="6" fill="rgba(196,255,46,0.14)" stroke="#c4ff2e" stroke-width="2.2"/>
        <text id="lab-hanko-text" x="48" y="17.5" text-anchor="middle" fill="#c4ff2e" font-size="12" font-weight="900">改善OK!</text>
      </g>
    </g>
"##
    );

    // 5 Specimen Chips (arranged in 2 clean playful rows inside LAB-B so every label has generous space!)
    let eval_cases = sorted_eval_cases(&replay["evaluation"]);
    for (idx, (name, is_fixed, is_reg)) in eval_cases.iter().take(5).enumerate() {
        let (x, y, w) = match idx {
            0 => (482, 672, 172),
            1 => (662, 672, 164),
            2 => (834, 672, 174),
            3 => (482, 700, 172),
            _ => (662, 700, 164),
        };
        let (fill, stroke, text_color, prefix, status) = if *is_fixed {
            ("rgba(196,255,46,0.18)", "#c4ff2e", "#d9ff70", "✓ ", "改善")
        } else if *is_reg {
            ("rgba(255,77,26,0.22)", "#ff4d1a", "#ff9a7a", "! ", "回帰")
        } else {
            ("rgba(255,255,255,0.06)", "#4b4172", "#c5bde3", "", "維持")
        };
        let fixed_attr = if *is_fixed {
            format!(
                r#" data-sim-fixed="true" data-case-name="{}""#,
                escape(name)
            )
        } else {
            String::new()
        };
        let _ = write!(
            out,
            r##"    <g{fixed_attr}>
      <rect x="{x}" y="{y}" width="{w}" height="22" rx="5" fill="{fill}" stroke="{stroke}" stroke-width="1.3"/>
      <text x="{}" y="{}" text-anchor="middle" fill="{text_color}" font-size="9.5" font-weight="800" class="mono">{prefix}{} {status}</text>
    </g>"##,
            x + w / 2,
            y + 14,
            escape(name)
        );
    }

    let _ = write!(
        out,
        r##"
    <text x="482" y="746" fill="#9e95c4" font-size="10.2">固定の合成ケース。実運用のデータ・分類ルールには反映しません（リプレイ後は {restored} に復元）。</text>
  </g>
</svg>
</section>"##
    );
}

fn render_dialogue_drawer(out: &mut String, s: &Value) {
    let dialogue = s
        .get("dialogue")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| {
            json!({
                "goal": {
                    "long_term_goal": "使う人が途中で作業を失わず、直した不具合がまた戻らない製品を、チームが学び続けてつくる。",
                    "why": "件数や思いつきではなく、実際の失敗と再発から学び、次の判断に使える根拠を残すため。",
                    "guardrails": "人の承認・予算・触れてよい範囲は代わりに書き換えない。実利用と合成ケースを混ぜず、根拠がないことは「まだ分からない」と伝える。",
                    "origin": "default",
                    "updated_at": null
                },
                "messages": [],
                "pending_count": 0,
                "agents": {
                    "default": "factory",
                    "items": [{"id": "factory", "label": "Factory（ローカル）", "kind": "local"}]
                }
            })
        });
    let goal = &dialogue["goal"];
    let is_human_goal = goal["origin"] == "human";
    let _ = write!(
        out,
        r#"<dialog id="dialogue-drawer" class="dialogue-drawer" aria-labelledby="dialogue-title" aria-describedby="dialogue-lead" data-initial="{}">
  <header class="dialogue-head">
    <div class="dialogue-title-wrap">
      <span class="dialogue-kicker"><span class="dialogue-live" aria-hidden="true"></span>FACTORY AGENT <span class="dialogue-local-tag">LOCAL</span></span>
      <h2 id="dialogue-title">Factoryエージェント</h2>
      <p id="dialogue-lead">調査や判断の相談を、そのままエージェントに渡す。</p>
    </div>
    <button type="button" class="dialogue-close" id="dialogue-close-btn" aria-label="対話を閉じる">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg>
    </button>
  </header>
  <div class="dialogue-body">
  <details class="agent-context" id="agent-context">
    <summary>
      <span class="agent-context-label">長期目標</span>
      <span class="agent-context-summary" id="goal-summary">読み込み中…</span>
    </summary>
    <div class="agent-context-body">
      <p class="agent-context-kicker">HUMAN MANDATE</p>
      <p class="agent-context-goal" id="goal-text">{}</p>
      <p class="agent-context-origin" id="goal-origin">{}</p>
      <dl>
        <div><dt>なぜ</dt><dd id="goal-why">{}</dd></div>
        <div><dt>境界</dt><dd id="goal-guardrails">{}</dd></div>
      </dl>
      <button type="button" class="goal-edit" id="goal-edit-btn" aria-haspopup="dialog" aria-controls="goal-dialog">目標と境界を編集</button>
    </div>
  </details>
  <div class="dialogue-thread" id="dialogue-thread" role="region" aria-label="Factoryエージェントとの会話">
    <p class="dialogue-placeholder">対話を読み込んでいます…</p>
    <noscript><p class="dialogue-placeholder">対話には JavaScript が必要です。</p></noscript>
  </div>
  <p class="sr-only" id="dialogue-announcer" aria-live="polite" aria-atomic="true"></p>
  <div class="dialogue-suggestions" id="dialogue-suggestions" aria-label="質問の候補">
    <button type="button" class="prompt-chip" data-prompt="いまの状況は？">いまの状況は？</button>
    <button type="button" class="prompt-chip" data-prompt="確認待ちはある？">確認待ちは？</button>
    <button type="button" class="prompt-chip" data-prompt="長期目標は？">長期目標は？</button>
    <button type="button" class="prompt-chip" data-prompt="根拠はどこ？">根拠は？</button>
    <button type="button" class="prompt-chip" data-prompt="守る境界は？">境界は？</button>
  </div>
  <div class="dialogue-route">
    <label for="dialogue-agent">委任先</label>
    <select id="dialogue-agent" aria-describedby="dialogue-route-hint">
      <option value="factory" selected>Factory（ローカル）</option>
    </select>
    <span class="dialogue-route-hint" id="dialogue-route-hint">会話と目標だけを渡します</span>
  </div>
  <form class="dialogue-composer" id="dialogue-form" autocomplete="off">
    <label class="sr-only" for="dialogue-input">Factoryエージェントへの依頼</label>
    <textarea id="dialogue-input" rows="1" maxlength="500" placeholder="Factoryに聞く…" enterkeyhint="send"></textarea>
    <button type="submit" class="dialogue-send" id="dialogue-send" aria-label="送信する">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12h13"/><path d="m12 5 7 7-7 7"/></svg>
    </button>
  </form>
  <p class="dialogue-footnote" id="dialogue-status" role="status">会話はローカルに保存されます。承認は右の「承認」タブで行います。</p>
  </div>
</dialog>"#,
        escape(&dialogue.to_string()),
        escape(goal["long_term_goal"].as_str().unwrap_or("—")),
        if is_human_goal {
            "あなたが設定"
        } else {
            "初期方針 — README より"
        },
        escape(goal["why"].as_str().unwrap_or("—")),
        escape(goal["guardrails"].as_str().unwrap_or("—")),
    );
}

fn render_goal_dialog(out: &mut String) {
    out.push_str(
        r#"<dialog id="goal-dialog" class="goal-dialog" aria-labelledby="goal-dialog-title">
  <form id="goal-form" novalidate>
    <div class="goal-dialog-head">
      <div>
        <span class="north-star-index">HUMAN MANDATE</span>
        <h2 id="goal-dialog-title">長期目標を書き換える</h2>
      </div>
      <button type="button" class="goal-dialog-close" id="goal-close-btn" aria-label="閉じる">×</button>
    </div>
    <p class="goal-dialog-lead">人が決めるのは、目指すもの・その理由・触れてよい範囲です。ここでの変更は承認や予算の設定、実行中のサイクルを自動では書き換えません。</p>
    <label class="goal-field" for="goal-input">
      <span>長期目標 <small>何を届けたいか</small></span>
      <textarea id="goal-input" maxlength="240" rows="3" required></textarea>
    </label>
    <label class="goal-field" for="goal-why-input">
      <span>なぜ大切か <small>判断に迷ったときの戻り先</small></span>
      <textarea id="goal-why-input" maxlength="360" rows="3" required></textarea>
    </label>
    <label class="goal-field" for="goal-guardrails-input">
      <span>守る境界 <small>やってはいけないこと・任せないこと</small></span>
      <textarea id="goal-guardrails-input" maxlength="400" rows="3" required></textarea>
    </label>
    <p class="goal-dialog-error" id="goal-form-error" role="alert" hidden></p>
    <div class="goal-dialog-actions">
      <button type="button" class="goal-cancel" id="goal-cancel-btn">やめる</button>
      <button type="submit" class="goal-save" id="goal-save-btn">この方針を保存</button>
    </div>
  </form>
</dialog>"#,
    );
}

fn render_approval_card(out: &mut String, item: &Value, enabled: bool) {
    let raw_id = item["id"].as_str().unwrap_or("");
    if !core::approval::valid_digest(raw_id) {
        return;
    }
    let id = escape(raw_id);
    let sent = item["approval_present"].as_bool().unwrap_or(false);
    let badge = if sent {
        "承認を渡しました"
    } else {
        "確認待ち"
    };
    let _ = write!(
        out,
        r#"<article class="approval-card" data-approval-id="{id}">
  <div class="approval-card-top">
    <span class="approval-target">{}</span>
    <span class="approval-badge{}">{badge}</span>
  </div>
  <h3 class="approval-title">{}</h3>
  <p class="approval-change">{}</p>
  <p class="approval-why">{}。長期目標では「{}」につながる仮説です。</p>"#,
        escape(item["target_label"].as_str().unwrap_or("変更")),
        if sent { " is-sent" } else { "" },
        escape(item["title"].as_str().unwrap_or("—")),
        escape(item["change"].as_str().unwrap_or("—")),
        escape(
            item["assessment"]
                .as_str()
                .unwrap_or("評価の要約はまだありません")
        ),
        escape(item["goal_link"].as_str().unwrap_or("長期目標")),
    );
    out.push_str(r#"<details class="approval-details"><summary>根拠と限界を見る</summary><ul>"#);
    if let Some(evidence) = item["evidence"].as_array() {
        for entry in evidence {
            let _ = write!(out, "<li>{}</li>", escape(entry.as_str().unwrap_or("—")));
        }
    }
    let _ = write!(
        out,
        r#"</ul><p>{}</p></details>"#,
        escape(
            item["limits"]
                .as_str()
                .unwrap_or("根拠の限界はまだ記録されていません。")
        )
    );
    out.push_str(r#"<div class="approval-footer">"#);
    if sent {
        out.push_str(
            r#"<p class="approval-sent"><span class="approval-sent-dot" aria-hidden="true"></span>control/approval にダイジェストを渡しました。次の巡回で反映されます。</p>"#,
        );
    } else if enabled {
        let _ = write!(
            out,
            r#"<button type="button" class="approve-button" data-approve-id="{id}">内容を確認して承認する</button>"#
        );
    } else {
        out.push_str(
            r#"<p class="approval-locked">起動時に --control を指定すると、この画面から承認を渡せます。</p>"#,
        );
    }
    out.push_str("</div></article>");
}

fn render_approval_pane(out: &mut String, s: &Value, active: bool) {
    let approval = &s["approval"];
    let enabled = approval["enabled"].as_bool().unwrap_or(false);
    let items = approval["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let total = s["dialogue"]["pending_count"].as_u64().unwrap_or(0);
    let hint = if enabled {
        "内容を確認して「承認する」を押すと、管理された control/approval にダイジェストを渡します。次の巡回で再評価・適用されます。"
    } else {
        "この画面は内容の確認用です。承認を渡すには、ダッシュボードを --control <DIR> 付きで起動します。"
    };
    let _ = write!(
        out,
        r#"<div class="{}" id="approvals" data-pane="approval" data-initial="{}">
  <div class="approval-intro">
    <div>
      <h3>確認待ちの変更</h3>
      <p id="approval-hint"{}>{hint}</p>
    </div>
    <span class="approval-total" id="approval-total">{total}件</span>
  </div>
  <div class="card-stack approval-stack" id="approval-stack">"#,
        if active {
            "inspector-pane is-active"
        } else {
            "inspector-pane"
        },
        escape(&approval.to_string()),
        if enabled {
            ""
        } else {
            " class=\"is-disabled\""
        },
    );
    if items.is_empty() {
        out.push_str(r#"<div class="empty-card">確認待ちの変更はありません</div>"#);
    } else {
        for item in items {
            render_approval_card(out, item, enabled);
        }
    }
    out.push_str(
        r#"</div><p class="sr-only" id="approval-announcer" role="status" aria-live="polite"></p></div>"#,
    );
}

fn render_approval_dialog(out: &mut String) {
    out.push_str(
        r#"<dialog id="approval-dialog" class="goal-dialog approval-dialog" aria-labelledby="approval-dialog-title">
  <form id="approval-form" novalidate>
    <div class="goal-dialog-head">
      <div>
        <span class="north-star-index">APPROVAL / HUMAN CONFIRMATION</span>
        <h2 id="approval-dialog-title">この候補を承認しますか？</h2>
      </div>
      <button type="button" class="goal-dialog-close" id="approval-close-btn" aria-label="閉じる">×</button>
    </div>
    <div class="approval-confirm-summary">
      <span class="approval-target" id="approval-confirm-target"></span>
      <strong id="approval-confirm-title"></strong>
      <span id="approval-confirm-change"></span>
      <code id="approval-confirm-digest"></code>
    </div>
    <p class="goal-dialog-lead">承認すると、管理された control/approval にこのダイジェストを書き込みます。次の巡回で監視・再評価のうえ適用されます。この画面から取り消すことはできません。</p>
    <p class="goal-dialog-error" id="approval-form-error" role="alert" hidden></p>
    <div class="goal-dialog-actions">
      <button type="button" class="goal-cancel" id="approval-cancel-btn">キャンセル</button>
      <button type="submit" class="goal-save" id="approval-confirm-btn">承認を渡す</button>
    </div>
  </form>
</dialog>"#,
    );
}

fn render_right_rail(
    out: &mut String,
    s: &Value,
    report: Option<&board::ProcessingReport>,
    replay: &Value,
    lan: bool,
    after: &str,
) {
    let mascot_say = if s["heartbeat"].as_f64().is_none() {
        "待機中…"
    } else if lan {
        "集計OK!"
    } else {
        "記録あり!"
    };
    let issue_slice = s["issue_items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let event_slice = s["events"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let eval_cases = sorted_eval_cases(&replay["evaluation"]);
    let approvals_active = s["dialogue"]["pending_count"].as_u64().unwrap_or(0) > 0;

    out.push_str(r#"<aside class="rail-column" aria-label="コンパニオン＆詳細インスペクター">"#);
    render_crt_mascot(
        out,
        mascot_say,
        !lan,
        s["dialogue"]["pending_count"].as_u64().unwrap_or(0),
    );

    let inspector_mode = if lan {
        "PROXY / READ ONLY"
    } else {
        "LOCAL / 対話可"
    };
    let _ = write!(
        out,
        r#"<section class="inspector" aria-label="コンテキストインスペクター">
  <div class="inspector-top">
    <h2 class="inspector-heading">STATION INSPECTOR</h2>
    <span class="inspector-mode">{inspector_mode}</span>"#,
    );
    out.push_str(
        r#"</div>
  <div class="hw-tabs" role="tablist" aria-label="インスペクター切替">"#,
    );

    if lan {
        let _ = write!(
            out,
            r#"<button type="button" class="hw-tab is-active" role="tab" aria-selected="true" data-tab="rsi"><span class="hw-tab-dot"></span><span>RSI差分</span><span class="hw-tab-count">{}</span></button>
    <button type="button" class="hw-tab" role="tab" aria-selected="false" data-tab="laninfo"><span class="hw-tab-dot"></span><span>公開範囲</span></button>"#,
            eval_cases.len()
        );
    } else {
        let _ = write!(
            out,
            r#"<button type="button" class="hw-tab{}" role="tab" aria-selected="{}" data-tab="approval" aria-label="人の確認待ちを承認"><span class="hw-tab-dot"></span><span>承認</span><span class="hw-tab-count" id="approval-count">{}</span></button>
    <button type="button" class="hw-tab{}" role="tab" aria-selected="{}" data-tab="issues" aria-label="ローカル Issue"><span class="hw-tab-dot"></span><span>ISSUE</span><span class="hw-tab-count" id="issues-count">{}</span></button>
    <button type="button" class="hw-tab" role="tab" aria-selected="false" data-tab="swarm" aria-label="Swarm 掲示板と実行イベント"><span class="hw-tab-dot"></span><span>SWARM</span><span class="hw-tab-count" id="events-count">{}</span></button>
    <button type="button" class="hw-tab" role="tab" aria-selected="false" data-tab="rsi" aria-label="RSI差分"><span class="hw-tab-dot"></span><span>RSI差分</span><span class="hw-tab-count">{}</span></button>"#,
            if approvals_active { " is-active" } else { "" },
            if approvals_active { "true" } else { "false" },
            s["dialogue"]["pending_count"].as_u64().unwrap_or(0),
            if approvals_active { "" } else { " is-active" },
            if approvals_active { "false" } else { "true" },
            issue_slice.len(),
            s["cycle_board"]["total"]
                .as_u64()
                .unwrap_or(event_slice.len() as u64),
            eval_cases.len()
        );
    }
    out.push_str("</div>");

    if !lan {
        render_approval_pane(out, s, approvals_active);
        // Pane 1: Local Issues Ticket Cards
        let _ = write!(
            out,
            r#"<div class="inspector-pane{}" data-pane="issues">
    <div class="issue-tools">
      <div class="chip-filters" role="tablist" aria-label="Issue種別フィルタ">
        <button type="button" class="filter-chip active" role="tab" aria-selected="true" data-filter="all">すべて</button>
        <button type="button" class="filter-chip" role="tab" aria-selected="false" data-filter="product">製品</button>
        <button type="button" class="filter-chip" role="tab" aria-selected="false" data-filter="friction">操作</button>
      </div>
      <label class="dark-search" aria-label="領域・症状で絞込">
        "#,
            if approvals_active { "" } else { " is-active" },
        );
        out.push_str(ICON_SEARCH);
        out.push_str(
            r#"<input type="search" id="issue-search" placeholder="領域・症状で絞込" autocomplete="off">
      </label>
    </div>
    <div class="card-stack" id="issues-stack">"#,
        );

        if issue_slice.is_empty() {
            out.push_str(r#"<div class="empty-card">表示できる Issue はありません</div>"#);
        } else {
            for x in issue_slice {
                let kind = x["kind"].as_str().unwrap_or("product");
                let area_raw = x["area"].as_str().unwrap_or("—");
                let code_raw = x["code"].as_str().unwrap_or("—");
                let state_raw = x["state"].as_str().unwrap_or("—");
                let ev_ids: Vec<&str> = x["evidence_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let icon = if kind == "friction" {
                    ICON_TAP
                } else {
                    ICON_BUG
                };
                let search_blob = escape(&format!(
                    "{area_raw} {code_raw} {state_raw} {}",
                    ev_ids.join(" ")
                ));
                let badge_cls = state_badge_class(state_raw);
                let _ = write!(
                    out,
                    r#"<article class="ticket-card" data-kind="{}" data-search="{search_blob}">
  <div class="ticket-top">
    <div class="ticket-id">{icon}<div><div class="ticket-area">{}</div><div class="ticket-code">{}</div></div></div>
    <span class="{badge_cls}">{}</span>
  </div>
  <div class="ticket-ev"><span class="ev-label">根拠イベント</span>"#,
                    escape(kind),
                    escape(area_raw),
                    escape(code_raw),
                    escape(state_raw)
                );
                if ev_ids.is_empty() {
                    out.push_str(r#"<span class="evidence-more">—</span>"#);
                } else {
                    for eid in ev_ids.iter().take(2) {
                        let escaped = escape(eid);
                        let _ = write!(
                            out,
                            r#"<code class="evidence-chip" title="{escaped}">{escaped}</code>"#
                        );
                    }
                    if ev_ids.len() > 2 {
                        let all_joined = escape(&ev_ids.join(", "));
                        let _ = write!(
                            out,
                            r#"<span class="evidence-more" title="{all_joined}">+{}</span>"#,
                            ev_ids.len() - 2
                        );
                    }
                }
                out.push_str("</div></article>");
            }
            out.push_str(
                r#"<div id="issues-filter-empty" class="empty-card hidden-row">条件に一致する Issue はありません</div>"#,
            );
        }
        out.push_str(r#"</div><nav class="pager" id="issues-pager" aria-label="Issueのページ">"#);
        if !after.is_empty() {
            out.push_str(r#"<a href="/">← 最初のページ</a>"#);
        }
        if let Some(next) = s["next"].as_str() {
            let _ = write!(out, r#"<a href="/?after={}">次の50件 →</a>"#, escape(next));
        }
        out.push_str("</nav></div>");

        // Pane 2: Swarm Execution Events
        out.push_str(r#"<div class="inspector-pane" id="swarm" data-pane="swarm">"#);
        // Use the same text-only renderer on load and during polling.
        let _ = write!(
            out,
            r#"<section id="cycle-board" hidden data-initial="{}" aria-labelledby="board-title">
          <div class="board-head"><h2 id="board-title">Swarm 掲示板</h2><strong id="board-total"></strong></div>
          <table aria-label="部署別の未完了作業"><thead><tr><th scope="col">部署</th><th scope="col">募集中</th><th scope="col">予約済</th><th scope="col">実行中</th><th scope="col">承認待</th></tr></thead>
            <tbody id="board-counts"></tbody></table>
          <p id="board-approvals" hidden></p>
          <h3 id="board-active-heading">未完了の作業</h3><ul id="board-active"></ul>
          <h3>直近の動き</h3><ol id="board-events"></ol>
        </section>"#,
            escape(&s["cycle_board"].to_string())
        );
        render_processing_report(out, report);
        out.push_str(r#"<div class="card-stack" id="events-stack">"#);
        if event_slice.is_empty() {
            out.push_str(r#"<div class="empty-card">ボードイベントなし</div>"#);
        } else {
            for x in event_slice {
                let at_raw = x["at"].as_str().unwrap_or("");
                let at_short = fmt_event_clock(at_raw);
                let run_str = escape(x["run"].as_str().unwrap_or("—"));
                let ev_str = escape(x["event"].as_str().unwrap_or("—"));
                let verdict_raw = x
                    .get("verdict")
                    .and_then(Value::as_str)
                    .or_else(|| x.get("status").and_then(Value::as_str))
                    .unwrap_or("");
                let badge_cls = if verdict_raw.is_empty() {
                    "state-badge"
                } else {
                    state_badge_class(verdict_raw)
                };
                let verdict_txt = if verdict_raw.is_empty() {
                    "—".to_owned()
                } else {
                    escape(verdict_raw)
                };
                let _ = write!(
                    out,
                    r#"<article class="ticket-card"><div class="ticket-top"><div><div class="ticket-area" title="{}">{} · {run_str}</div><div class="ticket-code">{ev_str}</div></div><span class="{badge_cls}">{verdict_txt}</span></div></article>"#,
                    escape(at_raw),
                    escape(&at_short)
                );
            }
        }
        out.push_str("</div></div>");
    }

    // Pane 3: RSI Before/After Diff Inspector (available in BOTH Local and LAN!)
    let rsi_active = if lan { " is-active" } else { "" };
    let _ = write!(
        out,
        r#"<div class="inspector-pane{rsi_active}" data-pane="rsi"><div class="card-stack">"#
    );
    if !lan {
        out.push_str(r#"<p class="lan-card">表示のみ。分類ルールの昇格・復元はローカルCLIの <code>promote --approve</code> / <code>rollback</code> で行います。</p>"#);
    }
    for (name, is_fixed, is_reg) in &eval_cases {
        let (cls, label, sub, fixed_attr) = if *is_fixed {
            (
                "rsi-pill fixed",
                "✓ 改善!",
                "同義タイムアウト統合（見逃し解消）",
                r#" data-sim-fixed="true""#,
            )
        } else if *is_reg {
            ("rsi-pill missed", "! 回帰", "誤統合を検出", "")
        } else {
            ("rsi-pill keep", "維持", "現行・候補ともに正常判定", "")
        };
        let _ = write!(
            out,
            r#"<div class="rsi-diff-card"><div><div class="rsi-case-name">{}</div><div class="rsi-case-sub">{sub}</div></div><span class="{cls}"{fixed_attr}>{label}</span></div>"#,
            escape(name)
        );
    }
    out.push_str("</div></div>");

    if lan {
        out.push_str(
            r#"<div class="inspector-pane" data-pane="laninfo">
  <div class="lan-card">プロキシビューには報告内容・根拠ID・実行ログを表示しません。集計値と固定の合成リプレイ結果のみを閲覧できます。</div>
</div>"#,
        );
    }

    out.push_str("</section>");

    // Bottom Strip of Right Rail
    if lan {
        out.push_str(
            r#"<footer class="rail-footer lan-strip"><span>プロキシビューには報告内容・根拠ID・実行ログを表示しません。</span></footer>"#,
        );
    } else {
        let latest_str = event_slice
            .first()
            .map(|ev| {
                let clk = fmt_event_clock(ev["at"].as_str().unwrap_or(""));
                let run = ev["run"].as_str().unwrap_or("");
                let name = ev["event"].as_str().unwrap_or("");
                let verdict = ev
                    .get("verdict")
                    .and_then(Value::as_str)
                    .or_else(|| ev.get("status").and_then(Value::as_str))
                    .unwrap_or("");
                if verdict.is_empty() {
                    format!("{clk} {run} {name}")
                } else {
                    format!("{clk} {run} {name} [{verdict}]")
                }
            })
            .unwrap_or_else(|| "ボードイベント待機中".into());
        let _ = write!(
            out,
            r#"<footer class="rail-footer"><span>最新:</span><span class="ticker-val" id="latest-ticker">{}</span></footer>"#,
            escape(&latest_str)
        );
    }

    out.push_str("</aside>");
}

fn render_cycle(out: &mut String, cycle: &Value) {
    // Keep a hidden mount point for factories started after the dashboard.
    let state = cycle["state"].as_str().unwrap_or("");
    let label = match state {
        "running" => "実行中",
        "idle" => "待機中",
        "paused" => "一時停止",
        "blocked" => "採用見送り",
        "error" => "エラー",
        _ => "",
    };
    let hidden = if label.is_empty() { " hidden" } else { "" };
    let permit = match cycle["permitted"].as_bool() {
        Some(true) => "許可",
        Some(false) => "停止",
        None => "記録なし",
    };
    let point = cycle["point"].as_str().unwrap_or("—");
    let _ = write!(
        out,
        r#"<section id="cycle-status" data-state="{}" aria-label="改善サイクルの最新記録"{hidden}>
  <div class="cycle-head"><h2>改善サイクル</h2><strong id="cycle-state" role="status">{label}</strong>
  <time id="cycle-at">最終記録 {}</time>
  <div class="cycle-check">記録時の判定 <strong id="cycle-permit">{permit}</strong> · <code id="cycle-point">{}</code></div>
  </div><dl class="cycle-versions" aria-label="自己改善の版数">"#,
        escape(state),
        fmt_time_full(&cycle["at"]),
        escape(point),
    );
    for (key, title) in [
        ("feedback_version", "フィードバック版"),
        ("swarm_version", "担当版"),
        ("topology_version", "組織版"),
        ("factory_version", "Factory版"),
        ("runtime_version", "実行基盤版"),
        ("findings", "発見"),
        ("attempts", "試行"),
        ("failures", "失敗"),
        ("merges", "マージ"),
        ("pending", "未完了"),
    ] {
        if key == "findings" {
            out.push_str(r#"</dl><dl class="cycle-outcomes" aria-label="改善実績">"#);
        }
        let value = cycle[key]
            .as_u64()
            .map_or_else(|| "—".to_owned(), |n| n.to_string());
        let _ = write!(
            out,
            r#"<div><dt>{title}</dt><dd data-cycle="{key}">{value}</dd></div>"#
        );
    }
    out.push_str("</dl></section>");
}

fn render(
    s: &Value,
    report: Option<&board::ProcessingReport>,
    replay: &Value,
    lan: bool,
    after: &str,
) -> String {
    let esc = |v: &Value| escape(v.as_str().unwrap_or("—"));
    let health = match s["heartbeat"].as_f64() {
        None => ("wait", "起動待ち"),
        Some(t)
            if (0.0..=30.0)
                .contains(&(chrono::Utc::now().timestamp_millis() as f64 / 1000.0 - t)) =>
        {
            (
                "live",
                if s["cycle"].is_object() {
                    "記録更新"
                } else {
                    "常駐中"
                },
            )
        }
        _ => ("stale", "更新停止の可能性"),
    };
    let scope_badge = if lan {
        "プロキシ / 集計のみ · 読み取り専用"
    } else {
        "ローカル / 対話と観測"
    };
    let cursor = if after.is_empty() {
        "/".into()
    } else {
        format!("/?after={}", escape(after))
    };
    let policy_str = esc(&s["policy"]);

    let mut out = format!(
        r#"<!doctype html>
<html lang="ja" data-lan="{lan}" data-after="{}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Software RSI Factory</title><style>{STYLE}</style></head>
<body>
<div class="workbench">
  <div class="floor-column">
    <header class="top-strip">
      <div class="brand">
        <div class="brand-stamp">{ICON_BRAND}</div>
        <h1 class="brand-title">Software RSI Factory</h1>
        <span class="scope-tag">{scope_badge}</span>
      </div>
      <div class="top-controls">
        <span id="health-rack" class="status-chip {}"><span class="status-dot" aria-hidden="true"></span><span id="health-label">{}</span></span>
        <span class="rule-pill">実運用ルール <code id="active-policy">{policy_str}</code></span>
        <time id="heartbeat-time" class="clock-readout" title="{}">{}</time>
        <button type="button" id="anim-toggle-btn" class="hw-toggle" aria-pressed="true"><span>アニメ</span><span class="t-state">ON</span></button>
        <button type="button" id="auto-toggle" class="hw-toggle" aria-pressed="true"><span>自動更新</span><span class="t-state">ON</span></button>
        <a id="refresh-btn" class="orange-cta" href="{cursor}">{ICON_REFRESH}<span>更新</span></a>
      </div>
    </header>"#,
        escape(after),
        health.0,
        health.1,
        fmt_time_full(&s["heartbeat"]),
        fmt_time_short(&s["heartbeat"]),
    );

    render_kinetic_flow_svg(&mut out, s, replay, lan);
    if !lan {
        render_cycle(&mut out, &s["cycle"]);
    }
    out.push_str("</div>");

    render_right_rail(&mut out, s, report, replay, lan, after);
    out.push_str("</div>");

    if !lan {
        render_dialogue_drawer(&mut out, s);
        render_goal_dialog(&mut out);
        render_approval_dialog(&mut out);
    }
    out.push_str(r#"<script src="/dashboard.js" defer></script></body></html>"#);
    out
}

fn startup_banner(host: &str) -> String {
    format!("Factory dashboard listening on http://{host}/ (ブラウザで開いてください)")
}

pub fn dashboard(
    path: &Path,
    port: u16,
    proxy_config: Option<(&str, &[String], bool)>,
    control: Option<&Path>,
    agents: Option<&core::subagents::Registry>,
) -> Result<()> {
    let proxy = proxy_config
        .map(|(host, users, oidc)| ProxyView::new(host, users, oidc))
        .transpose()?;
    ensure!(
        !(proxy.is_some() && (control.is_some() || agents.is_some())),
        "proxy dashboards are read-only; do not pass --control or --agent-config"
    );
    let control = control.map(Path::canonicalize).transpose()?;
    if let Some(control) = &control {
        ensure!(control.is_dir(), "control directory does not exist");
    }
    let replay = core::demo()?;
    let (server, host) = listen(Ipv4Addr::LOCALHOST, port)?;
    let aggregate = proxy.is_some();
    eprintln!("{}", startup_banner(&host));
    for request in server.incoming_requests() {
        let raw_url = request.url().to_owned();
        let (url, after) = raw_url
            .split_once("?after=")
            .unwrap_or((raw_url.as_str(), ""));
        let allowed = match &proxy {
            Some(proxy) => proxy.allows(&request, &host),
            None => unique_header(&request, "Host") == Some(host.as_str()),
        };
        if !allowed {
            reply(request, 403, "text/plain", "Forbidden".into());
        } else if request.method() == &Method::Post {
            if aggregate || !matches!(url, "/api/dialogue" | "/api/approval") {
                reply(request, 404, "text/plain", "Not found".into());
            } else if url == "/api/approval" {
                handle_approval(request, path, &host, control.as_deref());
            } else {
                handle_dialogue(request, path, &host, agents);
            }
        } else if request.method() != &Method::Get
            || !matches!(url, "/" | "/api/status" | "/dashboard.js")
        {
            reply(request, 404, "text/plain", "Not found".into());
        } else if !after.is_empty()
            && (aggregate || after.len() != 64 || !after.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            reply(request, 400, "text/plain", "Invalid cursor".into());
        } else if request.url() == "/dashboard.js" {
            reply(request, 200, "application/javascript", SCRIPT.to_owned());
        } else if url == "/dashboard.js" {
            reply(request, 404, "text/plain", "Not found".into());
        } else {
            match snapshot_with_context(
                path,
                after,
                aggregate,
                !aggregate,
                control.as_deref(),
                agents,
            ) {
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
    use anyhow::Context;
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
        for key in [
            "issue_items",
            "feedback_ports",
            "events",
            "next",
            "dialogue",
        ] {
            assert!(aggregate.get(key).is_none());
        }
        let replay = core::demo()?;
        let shown = render(&aggregate, None, &replay, true, "");
        assert!(shown.contains("固定の合成ケース"));
        assert!(shown.contains("2 件改善"));
        assert!(!shown.contains("demo-01"));
        assert!(!shown.contains("根拠イベント"));
        assert!(!shown.contains("処理レポート"));
        assert!(!shown.contains("承認操作可"));
        assert!(!shown.contains("open-approval-btn"));
        assert!(!shown.contains("HUMAN MANDATE"));
        assert!(!shown.contains("Factoryと対話"));
        assert_eq!(snapshot_for(&path, "", true)?["policy"], core::BASE);
        Ok(())
    }

    #[test]
    fn dialogue_html_escapes_human_text_and_aggregate_omits_dialogue() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let mut c = core::db(&path)?;
        let save: core::dialogue::DialogueAction = serde_json::from_value(json!({
            "action": "save_goal",
            "long_term_goal": "<img src=x onerror=alert(1)>",
            "why": "理由",
            "guardrails": "境界"
        }))?;
        core::dialogue::apply(&mut c, save)?;
        let ask: core::dialogue::DialogueAction = serde_json::from_value(json!({
            "action": "ask",
            "message": "<script>alert('x')</script> 長期目標は？"
        }))?;
        core::dialogue::apply(&mut c, ask)?;
        let state = snapshot_for(&path, "", false)?;
        assert_eq!(state["dialogue"]["goal"]["origin"], "human");
        let replay = core::demo()?;
        let html = render(&state, None, &replay, false, "");
        assert!(!html.contains("<script>alert"));
        assert!(!html.contains("<img src=x"));
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
        assert!(html.contains("&lt;script&gt;alert"));
        let aggregate = snapshot_for(&path, "", true)?;
        assert!(aggregate.get("dialogue").is_none());
        let shown = render(&aggregate, None, &replay, true, "");
        assert!(!shown.contains("HUMAN MANDATE"));
        assert!(!shown.contains("Factoryと対話"));
        Ok(())
    }

    #[test]
    fn cycle_summary_is_filtered_optional_and_local_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let c = core::db(&path)?;
        let snapshot = || snapshot_with_report(&path, "", false, true).map(|pair| pair.0);
        assert!(snapshot()?.get("cycle").is_none());
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS cycle_status(id INTEGER PRIMARY KEY, summary TEXT NOT NULL)",
        )?;
        let save = |v: &Value| {
            c.execute(
                "INSERT OR REPLACE INTO cycle_status VALUES(1,?)",
                [v.to_string()],
            )
        };
        let mut cycle = json!({
            "at": 1767225600, "state": "running", "feedback_version": 3, "swarm_version": 2,
            "findings": 10, "attempts": 8, "merges": 4, "pending": 1, "note": "private-mark"
        });
        save(&cycle)?;
        let state = snapshot()?;
        assert_eq!(state["cycle"]["merges"], 4);
        assert!(state["cycle"].get("note").is_none());
        let replay = core::demo()?;
        let html = render(&state, None, &replay, false, "");
        assert!(html.contains("最終記録 2026-01-01 00:00:00Z"));
        assert!(html.contains(r#"data-cycle="merges">4</dd>"#));
        assert!(!html.contains("private-mark"));
        let proxy = snapshot_for(&path, "", true)?;
        assert!(proxy.get("cycle").is_none());
        assert!(!render(&proxy, None, &replay, true, "").contains("改善サイクル"));
        cycle["state"] = json!("unrecognized");
        save(&cycle)?;
        assert!(snapshot()?.get("cycle").is_none());
        cycle["state"] = json!("blocked");
        cycle["merges"] = json!(-1);
        save(&cycle)?;
        assert!(snapshot()?.get("cycle").is_none());
        Ok(())
    }

    #[test]
    fn shared_board_expires_claims_and_omits_untrusted_contents() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("board.sqlite");
        let c = core::db(&path)?;
        assert!(snapshot(&path, "")?.get("cycle_board").is_none());
        c.execute_batch(
            "CREATE TABLE cycle_board(ticket TEXT,department TEXT,state TEXT,owner TEXT,
             expires_at INTEGER,attempt INTEGER,updated_at INTEGER,eligible TEXT,area TEXT,code TEXT);
             CREATE TABLE cycle_board_events(id INTEGER PRIMARY KEY,ticket TEXT,department TEXT,
             event TEXT,owner TEXT,at INTEGER,detail TEXT);
             CREATE TABLE cycle_changes(target TEXT, status TEXT, proposed TEXT);
             INSERT INTO cycle_changes VALUES('factory','needs-approval','private-mark');
             INSERT INTO cycle_changes VALUES('private-mark','needs-approval','private-mark');
             INSERT INTO cycle_board VALUES('private-mark','engineering','claimed','storage',1,1,999,'private-mark','private-mark','private-mark');
             INSERT INTO cycle_board_events VALUES(1,'private-mark','testing','started','private-mark',1,'private-mark');
             INSERT INTO cycle_board_events VALUES(2,'private-mark','testing','private-mark','tester',2,'private-mark');"
        )?;
        for n in 0..12 {
            c.execute("INSERT INTO cycle_board VALUES(?,'testing','running','tester',NULL,1,?,'private-mark','private-mark','private-mark')",
                      rusqlite::params![format!("{n:064x}"), n])?;
        }
        let local = snapshot(&path, "")?;
        let board = &local["cycle_board"];
        assert_eq!(board["total"], 13);
        assert_eq!(board["departments"]["engineering"]["open"], 1);
        assert_eq!(board["departments"]["testing"]["running"], 12);
        assert_eq!(board["active"].as_array().unwrap().len(), 8);
        assert_eq!(board["active"][0]["state"], "open");
        assert!(board["active"][0]["owner"].is_null());
        assert!(board["active"][0].get("expires_at").is_none());
        assert_eq!(board["recent"].as_array().unwrap().len(), 1);
        assert!(board["recent"][0]["owner"].is_null());
        assert_eq!(board["approvals"]["factory"], 1);
        let replay = core::demo()?;
        let body = render(&local, None, &replay, false, "");
        assert!(!body.contains("private-mark"));
        assert!(!local.to_string().contains("private-mark"));
        let proxy = snapshot_for(&path, "", true)?;
        assert!(proxy.get("cycle_board").is_none());
        assert!(!render(&proxy, None, &replay, true, "").contains("Swarm 掲示板"));
        Ok(())
    }

    #[test]
    fn processing_report_shows_empty_message_when_board_has_no_records() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let _ = core::db(&path)?;
        let (state, report) = snapshot_with_report(&path, "", false, true)?;
        assert!(report.is_none());
        assert!(state["processing_report"].is_null());
        let html = render(&state, report.as_ref(), &core::demo()?, false, "");
        assert!(html.contains("処理レポート"));
        assert!(html.contains("まだ処理記録がありません"));
        assert!(!html.contains("学んだルール"));
        assert!(html.contains("STATION INSPECTOR"));
        Ok(())
    }

    #[test]
    fn processing_report_selects_last_imported_run_without_details() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let feed = dir.path().join("events.jsonl");
        let mut c = core::db(&path)?;
        for (run, date, count) in [
            ("run-newer", "2026-12-12", 1),
            ("run-imported", "2026-12-10", 30),
        ] {
            let log = (0..count)
                .map(|idx| {
                    json!({
                        "ts": format!("{date}T09:00:{idx:02}Z"),
                        "event": if idx == 0 { "run_start" } else { "lane_done" },
                        "learned_rule": "synthetic-private-rule"
                    })
                    .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n");
            std::fs::write(&feed, format!("{log}\n"))?;
            assert_eq!(board::import(&mut c, &feed, Some(run))?["imported"], count);
        }
        let (state, report) = snapshot_with_report(&path, "", false, true)?;
        let report = report.expect("last imported run report");
        assert_eq!(state["board_total"], 31);
        assert_eq!(state["processing_report"]["run"], "run-imported");
        assert_eq!(state["processing_report"]["event_total"], 30);
        assert_eq!(report.run, "run-imported");
        assert_eq!(report.event_total, 30);
        assert_eq!(report.last_event, "lane_done");
        assert_eq!(report.started_at, "2026-12-10T09:00:00+00:00");
        assert_eq!(
            report.event_counts,
            vec![("run_start".into(), 1), ("lane_done".into(), 29)]
        );
        let html = render(&state, Some(&report), &core::demo()?, false, "");
        assert!(html.contains("最後に取り込んだ Run"));
        assert!(html.contains("<strong>30</strong> 件"));
        assert!(!html.contains("synthetic-private-rule"));
        assert!(snapshot_with_report(&path, "", true, true)?.1.is_none());
        assert!(snapshot_with_report(&path, "", false, false)?.1.is_none());
        Ok(())
    }

    #[test]
    fn queue_counts_exclude_inactive_issues() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let c = core::db(&path)?;
        for (id, state) in [
            ("active-issue", "needs-triage"),
            ("inactive-issue", "inactive"),
        ] {
            c.execute(
                "INSERT INTO factory_issues(id,kind,area,code,state,evidence_ids,updated_at) VALUES (?,?,?,?,?,?,?)",
                rusqlite::params![
                    id,
                    "product",
                    "editor",
                    id,
                    state,
                    r#"["evidence-id"]"#,
                    "2026-01-01T00:00:00Z"
                ],
            )?;
        }
        let (state, _) = snapshot_with_report(&path, "", false, false)?;
        assert_eq!(state["issues"], json!({"needs-triage": 1}));
        assert!(state["issues"].get("inactive").is_none());
        let html = render(&state, None, &core::demo()?, false, "");
        let marker = "id=\"kpi-queue\"";
        let at = html.find(marker).context("missing kpi-queue")?;
        let open = at + html[at..].find('>').context("missing kpi-queue tag end")?;
        let close = open
            + 1
            + html[open + 1..]
                .find("</text>")
                .context("missing kpi-queue end")?;
        assert_eq!(&html[open + 1..close], "1");
        Ok(())
    }

    #[test]
    fn dashboard_startup_banner_includes_url_and_browser_hint() {
        let banner = startup_banner("127.0.0.1:8787");
        assert!(banner.contains("http://127.0.0.1:8787/"));
        assert!(banner.contains("ブラウザで開いてください"));
    }

    #[test]
    fn dashboard_escapes_html_special_chars_in_run_id() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let c = core::db(&path)?;
        let raw_run = r#"<marker>"x"</marker>&'test'"#;
        let escaped_run = "&lt;marker&gt;&quot;x&quot;&lt;/marker&gt;&amp;&#39;test&#39;";
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                raw_run,
                "harness",
                1,
                "2026-12-12T09:00:00Z",
                "run_start",
                "{}",
            ],
        )?;
        let (state, report) = snapshot_with_report(&path, "", false, true)?;
        let report = report.expect("processing report for run with html special chars");
        assert_eq!(report.run, raw_run);
        let html = render(&state, Some(&report), &core::demo()?, false, "");
        assert!(!html.contains(raw_run));
        assert!(html.contains(&format!("<code>{escaped_run}</code>")));
        assert!(html.contains(&format!("· {escaped_run}</div>")));
        assert!(html.contains(&format!(" {escaped_run} run_start</span>")));
        Ok(())
    }

    #[test]
    fn processing_report_omits_learned_rules_for_empty_or_whitespace_values() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let c = core::db(&path)?;
        for (pos, at, event, details) in [
            (
                1,
                "2026-12-12T09:00:00Z",
                "run_start",
                r#"{"learned_rule":""}"#,
            ),
            (
                2,
                "2026-12-12T09:00:05Z",
                "lane_done",
                r#"{"learned_rule":"   \t\n  "}"#,
            ),
        ] {
            c.execute(
                "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
                rusqlite::params!["run-blank-rule", "harness", pos, at, event, details],
            )?;
        }
        let (state, report) = snapshot_with_report(&path, "", false, true)?;
        let report = report.expect("processing report for run with blank learned_rule");
        assert_eq!(report.run, "run-blank-rule");
        assert_eq!(report.event_total, 2);
        let html = render(&state, Some(&report), &core::demo()?, false, "");
        assert!(html.contains("処理レポート"));
        assert!(html.contains("run-blank-rule"));
        assert!(!html.contains("学んだルール"));
        Ok(())
    }

    #[test]
    fn processing_report_ignores_singular_rule_key_in_details() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let feed = dir.path().join("events.jsonl");
        let mut c = core::db(&path)?;
        std::fs::write(
            &feed,
            "{\"ts\":\"2026-12-12T09:00:00Z\",\"event\":\"run_start\",\"rule\":\"imported-private-rule\"}\n",
        )?;
        assert_eq!(
            board::import(&mut c, &feed, Some("run-rule-key"))?["imported"],
            1
        );
        c.execute(
            "INSERT INTO swarm_board(run,origin,position,at,event,details) VALUES (?,?,?,?,?,?)",
            rusqlite::params![
                "run-rule-key",
                "harness",
                2,
                "2026-12-12T09:00:05Z",
                "lane_done",
                r#"{"rule":"direct-private-rule"}"#,
            ],
        )?;
        let (state, report) = snapshot_with_report(&path, "", false, true)?;
        let report = report.expect("processing report for run with singular rule key");
        assert_eq!(report.run, "run-rule-key");
        assert_eq!(report.event_total, 2);
        assert!(state["processing_report"].get("learned_rules").is_none());
        let report_json = state["processing_report"].to_string();
        assert!(!report_json.contains("imported-private-rule"));
        assert!(!report_json.contains("direct-private-rule"));
        let html = render(&state, Some(&report), &core::demo()?, false, "");
        assert!(html.contains("処理レポート"));
        assert!(!html.contains("学んだルール"));
        assert!(!html.contains("imported-private-rule"));
        assert!(!html.contains("direct-private-rule"));
        Ok(())
    }
}
