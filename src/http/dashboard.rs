use super::*;
use std::fmt::Write as _;

const STYLE: &str = include_str!("dashboard.css");
const SCRIPT: &str = include_str!("dashboard.js");

const ICON_BRAND: &str = r##"<svg width="18" height="18" viewBox="0 0 28 28" fill="none" aria-hidden="true"><ellipse cx="14" cy="14" rx="10" ry="4.8" transform="rotate(-38 14 14)" stroke="#c4ff2e" stroke-width="2.2"/><ellipse cx="14" cy="14" rx="10" ry="4.8" transform="rotate(38 14 14)" stroke="#c4ff2e" stroke-width="2.2"/><circle cx="14" cy="14" r="2.7" fill="#ffffff"/></svg>"##;
const ICON_REFRESH: &str = r#"<svg class="refresh-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/></svg>"#;
const ICON_SEARCH: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>"#;
const ICON_BUG: &str = r#"<svg class="kind-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m8 2 1.9 1.9M14.1 3.9 16 2"/><rect x="7" y="7" width="10" height="12" rx="5"/><path d="M4 13h3m10 0h3M5 9l2.5 1.5M19 9l-2.5 1.5M5 17l2.5-1.5M19 17l-2.5-1.5"/></svg>"#;
const ICON_TAP: &str = r#"<svg class="kind-icon friction" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 11V4a1.5 1.5 0 0 1 3 0v6"/><path d="M15 9.5a1.5 1.5 0 0 1 3 0V14a6 6 0 0 1-12 0v-2a1.5 1.5 0 0 1 3 0"/><path d="M9 12V7.5a1.5 1.5 0 0 1 3 0V11"/></svg>"#;

#[derive(Clone, Copy)]
struct Lan {
    network: u32,
    mask: u32,
}
impl Lan {
    fn parse(ip: Ipv4Addr, cidr: &str) -> Result<Self> {
        let (network, prefix) = cidr
            .split_once('/')
            .ok_or_else(|| anyhow!("expected IPv4 CIDR"))?;
        let network: Ipv4Addr = network.parse()?;
        let prefix: u32 = prefix.parse()?;
        ensure!(
            ip.is_private() && network.is_private() && (16..=32).contains(&prefix),
            "LAN requires RFC1918 IPv4 and a /16–/32 allowlist"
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
  <text x="73" y="332" text-anchor="middle" fill="#687382" font-size="9" font-weight="700" class="mono">LAN ONLY</text>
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

fn render_crt_mascot(out: &mut String, say: &str) {
    let _ = write!(
        out,
        r##"<section class="mascot-pod" aria-label="ファクトリーくんモニター">
  <div class="pod-header">
    <span class="pod-title"><span class="pod-led" aria-hidden="true"></span>ファクトリーくん MONITOR</span>
    <span class="pod-hint">CLICK TO CHEER</span>
  </div>
  <div class="crt-bezel">
    <div id="crt-mascot" class="crt-screen" role="button" tabindex="0" aria-label="ファクトリーくん（クリックでジャンプ＆リアクション）">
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
      </svg>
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
    let board_total = n(&s["board_total"]);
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
    let fallback_caps = ["save-failed", "request-timeout", "repeated-press"];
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
    for fb in fallback_caps {
        if cap_labels.len() < 3 {
            cap_labels.push(fb.into());
        }
    }
    let trim_cap = |v: &str| {
        if v.len() > 15 {
            format!("{}…", &v[..14])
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
  <g class="station-hit" data-open-approval="true" role="button" tabindex="0" aria-label="手動承認バルブ（承認モーダルを開く）">
    <path d="M 594 590 L 594 446 Q 594 430 578 430 L 556 430 Q 540 430 540 414 L 540 374" stroke="#111316" stroke-width="16" fill="none"/>
    <path d="M 594 590 L 594 446 Q 594 430 578 430 L 556 430 Q 540 430 540 414 L 540 374" stroke="#ff4d1a" stroke-width="10" fill="none"/>
    <path d="M 594 590 L 594 446 Q 594 430 578 430 L 556 430 Q 540 430 540 414 L 540 374" stroke="#ffd400" stroke-width="2.6" fill="none" class="stream-orange"/>
    <rect class="hit-outline" x="576" y="523" width="174" height="34" rx="17" fill="#1e1736" stroke="#ff4d1a" stroke-width="1.8"/>
    <circle cx="594" cy="540" r="14" fill="#ff4d1a" stroke="#111316" stroke-width="2.4"/>
    <line x1="585" y1="531" x2="603" y2="549" stroke="#ffffff" stroke-width="2.6"/>
    <line x1="603" y1="531" x2="585" y2="549" stroke="#ffffff" stroke-width="2.6"/>
    <text x="616" y="544" fill="#fde68a" font-size="11.5" font-weight="800">手動承認バルブ · 復元</text>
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
    <text x="724" y="174" fill="#111316" font-size="12" font-weight="900">検査・組立 Swarm</text>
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
  <g class="station-hit" data-open-approval="true" role="button" tabindex="0" aria-label="UNIT-04 出荷ゲート リリース（承認モーダルを開く）">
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

fn render_right_rail(out: &mut String, s: &Value, replay: &Value, lan: bool, after: &str) {
    let mascot_say = if s["heartbeat"].as_f64().is_none() {
        "待機中…"
    } else if lan {
        "集計OK!"
    } else {
        "稼働OK!"
    };
    let issue_slice = s["issue_items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let event_slice = s["events"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let eval_cases = sorted_eval_cases(&replay["evaluation"]);

    out.push_str(r#"<aside class="rail-column" aria-label="コンパニオン＆詳細インスペクター">"#);
    render_crt_mascot(out, mascot_say);

    out.push_str(
        r#"<section class="inspector" aria-label="コンテキストインスペクター">
  <div class="inspector-top">
    <h2 class="inspector-heading">STATION INSPECTOR</h2>"#,
    );
    if !lan {
        let approval = &s["approval"];
        let can_promote = approval["can_promote"].as_bool().unwrap_or(false);
        let pending_rel = approval["pending_releases"].as_array().map_or(0, Vec::len);
        let total_pending = usize::from(can_promote) + pending_rel;
        let pending_cls = if total_pending > 0 {
            "approval-trigger has-pending"
        } else {
            "approval-trigger"
        };
        let _ = write!(
            out,
            r#"<button type="button" id="open-approval-btn" class="{pending_cls}" aria-haspopup="dialog" aria-controls="approval-modal"><span>🔓 承認ゲート</span><span class="approval-badge" id="approval-count">{total_pending}</span></button>"#
        );
    }
    out.push_str(
        r#"</div>
  <div class="hw-tabs" role="tablist" aria-label="インスペクター切替">"#,
    );

    if lan {
        let _ = write!(
            out,
            r#"<button type="button" class="hw-tab is-active" role="tab" aria-selected="true" data-tab="rsi"><span class="hw-tab-dot"></span><span>RSI差分</span><span class="hw-tab-count">{}</span></button>
    <button type="button" class="hw-tab" role="tab" aria-selected="false" data-tab="laninfo"><span class="hw-tab-dot"></span><span>LAN境界</span></button>"#,
            eval_cases.len()
        );
    } else {
        let _ = write!(
            out,
            r#"<button type="button" class="hw-tab is-active" role="tab" aria-selected="true" data-tab="issues" aria-label="ローカル Issue"><span class="hw-tab-dot"></span><span>ISSUE</span><span class="hw-tab-count" id="issues-count">{}</span></button>
    <button type="button" class="hw-tab" role="tab" aria-selected="false" data-tab="swarm" aria-label="最近の実行イベント"><span class="hw-tab-dot"></span><span>SWARM</span><span class="hw-tab-count" id="events-count">{}</span></button>
    <button type="button" class="hw-tab" role="tab" aria-selected="false" data-tab="rsi" aria-label="RSI差分"><span class="hw-tab-dot"></span><span>RSI差分</span><span class="hw-tab-count">{}</span></button>"#,
            issue_slice.len(),
            event_slice.len(),
            eval_cases.len()
        );
    }
    out.push_str("</div>");

    if !lan {
        // Pane 1: Local Issues Ticket Cards
        out.push_str(
            r#"<div class="inspector-pane is-active" data-pane="issues">
    <div class="issue-tools">
      <div class="chip-filters" role="tablist" aria-label="Issue種別フィルタ">
        <button type="button" class="filter-chip active" role="tab" aria-selected="true" data-filter="all">すべて</button>
        <button type="button" class="filter-chip" role="tab" aria-selected="false" data-filter="product">製品</button>
        <button type="button" class="filter-chip" role="tab" aria-selected="false" data-filter="friction">操作</button>
      </div>
      <label class="dark-search" aria-label="領域・症状で絞込">
        "#,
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
        out.push_str(r#"</div><nav class="pager" aria-label="Issueのページ">"#);
        if !after.is_empty() {
            out.push_str(r#"<a href="/">← 最初のページ</a>"#);
        }
        if let Some(next) = s["next"].as_str() {
            let _ = write!(out, r#"<a href="/?after={}">次の50件 →</a>"#, escape(next));
        }
        out.push_str("</nav></div>");

        // Pane 2: Swarm Execution Events
        out.push_str(
            r#"<div class="inspector-pane" data-pane="swarm">
    <div class="card-stack" id="events-stack">"#,
        );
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
  <div class="lan-card">LANビューには報告内容・根拠ID・実行ログを表示しません。集計値と固定の合成リプレイ結果のみを閲覧できます。</div>
</div>"#,
        );
    }

    out.push_str("</section>");

    // Bottom Strip of Right Rail
    if lan {
        out.push_str(
            r#"<footer class="rail-footer lan-strip"><span>LANビューには報告内容・根拠ID・実行ログを表示しません。</span></footer>"#,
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

fn render_approval_modal(out: &mut String, s: &Value) {
    let approval = &s["approval"];
    let active_policy = escape(approval["policy"].as_str().unwrap_or(core::BASE));
    let candidate = escape(approval["candidate"].as_str().unwrap_or(core::NEXT));
    let can_promote = approval["can_promote"].as_bool().unwrap_or(false);
    let can_rollback = approval["can_rollback"].as_bool().unwrap_or(false);
    let eval_cases = approval["eval_cases"].as_u64().unwrap_or(0);
    let eval_fixed = approval["eval_fixed"].as_u64().unwrap_or(0);
    let eval_reg = approval["eval_regressions"].as_u64().unwrap_or(0);
    let areas: Vec<&str> = approval["proposal_areas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let area_summary = if areas.is_empty() {
        format!(
            "現在未統合の別名提案はありません · 固定評価 {eval_cases} 件中 {eval_fixed} 件改善 / 回帰 {eval_reg} 件"
        )
    } else {
        format!(
            "別名観測あり（領域: {}） · 固定評価 {eval_cases} 件中 {eval_fixed} 件改善 / 回帰 {eval_reg} 件",
            escape(&areas.join(", "))
        )
    };
    let (pill_cls, pill_txt) = if can_rollback {
        ("gate-status-pill active", "昇格稼働中")
    } else if can_promote {
        ("gate-status-pill ready", "承認待ち 1 件")
    } else {
        ("gate-status-pill", "候補なし")
    };
    let promote_display = if can_promote { "flex" } else { "none" };
    let rollback_display = if can_rollback { "flex" } else { "none" };
    let empty_display = if !can_promote && !can_rollback {
        "block"
    } else {
        "none"
    };

    let _ = write!(
        out,
        r#"<div id="approval-modal" class="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="approval-modal-title" aria-hidden="true">
  <div class="approval-drawer">
    <div class="drawer-hazard" aria-hidden="true"></div>
    <header class="drawer-head">
      <div>
        <h2 id="approval-modal-title" class="drawer-title">APPROVAL GATE // 手動承認センター</h2>
        <p class="drawer-sub">ローカル管理者操作のみ · すべての切替は SQLite 監査ログへ記録されます</p>
      </div>
      <button type="button" id="close-approval-btn" class="drawer-close">✕ 閉じる</button>
    </header>
    <div class="drawer-body">
      <div id="approval-flash" class="drawer-flash" role="status" aria-live="polite"></div>

      <section class="gate-card" aria-labelledby="policy-gate-head">
        <div class="gate-card-head">
          <h3 id="policy-gate-head">01. 分類ルールの昇格 / ロールバック</h3>
          <span id="gate-policy-pill" class="{pill_cls}">{pill_txt}</span>
        </div>
        <div class="gate-flow-line">
          <span>現行</span><code id="gate-active-policy" class="gate-code">{active_policy}</code>
          <span>→</span>
          <span>候補</span><code class="gate-code next">{candidate}</code>
        </div>
        <p id="gate-proposal-areas" class="gate-meta">{area_summary}</p>
        <div id="promote-controls" style="display:{promote_display};flex-direction:column;gap:8px">
          <label class="confirm-check">
            <input type="checkbox" id="policy-confirm-check">
            <span>独立した固定評価（回帰0件）と観測根拠を確認し、実運用ルールへの昇格を承認する</span>
          </label>
          <div class="gate-actions">
            <button type="button" id="policy-promote-btn" class="approve-btn" disabled>✓ 昇格を承認して切替 ({candidate})</button>
          </div>
        </div>
        <div id="rollback-controls" class="gate-actions" style="display:{rollback_display}">
          <button type="button" id="policy-rollback-btn" class="rollback-btn">↩ exact-v1 へロールバック</button>
        </div>
        <p id="no-proposal-note" class="gate-meta" style="display:{empty_display}">昇格可能な候補が揃うとここから承認できます。</p>
      </section>

      <section class="gate-card" aria-labelledby="release-gate-head">
        <div class="gate-card-head">
          <h3 id="release-gate-head">02. 出荷ゲート リリース候補の承認</h3>
          <span class="gate-status-pill">UNIT-04</span>
        </div>
        <div id="release-approvals-list">"#
    );

    let pending_releases = approval["pending_releases"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if pending_releases.is_empty() {
        out.push_str(
            r#"<p class="gate-meta">🔒 承認待ちのリリース候補はありません（外部配布は未接続）。</p>"#,
        );
    } else {
        for cand in pending_releases {
            let id_raw = cand["id"].as_str().unwrap_or("");
            let id_short = escape(&id_raw.chars().take(12).collect::<String>());
            let prod = escape(cand["product"].as_str().unwrap_or("product"));
            let cutoff = cand["cutoff"].as_i64().unwrap_or(0);
            let _ = write!(
                out,
                r#"<div class="release-row"><div class="release-row-head"><span>{prod} · cutoff {cutoff}</span><code title="{}">{id_short}</code></div></div>"#,
                escape(id_raw)
            );
        }
    }

    out.push_str(
        r#"</div>
      </section>

      <section class="gate-card" aria-labelledby="audit-log-head">
        <div class="gate-card-head">
          <h3 id="audit-log-head">03. 承認監査ログ（decisions）</h3>
          <span class="gate-status-pill">SQLite</span>
        </div>
        <div id="audit-log-list" class="audit-terminal">"#,
    );

    let decisions = approval["decisions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if decisions.is_empty() {
        out.push_str(r#"<div class="audit-empty">まだ承認・ロールバック履歴はありません</div>"#);
    } else {
        for d in decisions {
            let action = d["action"].as_str().unwrap_or("decision");
            let prev = escape(d["previous"].as_str().unwrap_or("—"));
            let next = escape(d["next"].as_str().unwrap_or("—"));
            let at_raw = d["at"].as_str().unwrap_or("");
            let at_short = escape(&fmt_event_clock(at_raw));
            let act_cls = if action == "rollback" {
                "audit-action rollback"
            } else {
                "audit-action"
            };
            let _ = write!(
                out,
                r#"<div class="audit-row"><span><span class="{act_cls}">{}</span> {prev} → {next}</span><span title="{}">{at_short}</span></div>"#,
                escape(action),
                escape(at_raw)
            );
        }
    }

    out.push_str("</div></section></div></div></div>");
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyApprovalInput {
    action: String,
    confirm: bool,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseApprovalInput {
    id: String,
    actor: String,
}

fn handle_policy_approval(path: &Path, input: PolicyApprovalInput) -> Result<Value> {
    ensure!(path.exists(), "database not initialized");
    ensure!(input.confirm, "explicit confirmation required");
    let mut db = core::db(path)?;
    let transition = match input.action.as_str() {
        "promote" => core::transition(&mut db, true, true)?,
        "rollback" => core::transition(&mut db, false, false)?,
        _ => anyhow::bail!("unsupported approval action"),
    };
    core::sync(&mut db)?;
    let snapshot = snapshot_for(path, "", false)?;
    Ok(json!({"ok":true,"transition":transition,"snapshot":snapshot}))
}

fn handle_release_approval(path: &Path, input: ReleaseApprovalInput) -> Result<Value> {
    ensure!(path.exists(), "database not initialized");
    let actor = input.actor.trim();
    ensure!(
        !actor.is_empty() && actor.len() <= 64,
        "invalid approval actor"
    );
    let db = core::db(path)?;
    core::release_ledger::approve(&db, &input.id, actor)?;
    let snapshot = snapshot_for(path, "", false)?;
    Ok(json!({"ok":true,"id":input.id,"snapshot":snapshot}))
}

fn render(s: &Value, replay: &Value, lan: bool, after: &str) -> String {
    let esc = |v: &Value| escape(v.as_str().unwrap_or("—"));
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
    let scope_badge = if lan {
        "LAN / 集計のみ · 読み取り専用"
    } else {
        "ローカル / 詳細 · 承認操作可"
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
    out.push_str("</div>");

    render_right_rail(&mut out, s, replay, lan, after);
    out.push_str("</div>");

    if !lan {
        render_approval_modal(&mut out, s);
    }

    out.push_str(r#"<script src="/dashboard.js" defer></script></body></html>"#);
    out
}

pub fn dashboard(path: &Path, port: u16, lan_config: Option<(Ipv4Addr, &str)>) -> Result<()> {
    let scope = lan_config
        .map(|(ip, cidr)| Lan::parse(ip, cidr))
        .transpose()?;
    let replay = core::demo()?;
    let (server, host) = listen(lan_config.map_or(Ipv4Addr::LOCALHOST, |x| x.0), port)?;
    let lan = scope.is_some();
    let origin = format!("http://{host}");
    eprintln!("Factory dashboard listening on http://{host}/");
    for mut request in server.incoming_requests() {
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
        } else if !lan
            && request.method() == &Method::Post
            && matches!(url, "/api/approve/policy" | "/api/approve/release")
            && after.is_empty()
        {
            let fail = |msg: &str| json!({"ok":false,"error":msg}).to_string();
            let valid_length = unique_header(&request, "Content-Length")
                .and_then(|n| n.parse::<usize>().ok())
                .is_some_and(|n| (1..=512).contains(&n) && request.body_length() == Some(n));
            let (status, body) = if unique_header(&request, "Origin") != Some(origin.as_str()) {
                (403, fail("origin mismatch"))
            } else if !valid_length {
                (413, fail("invalid payload size"))
            } else if !unique_header(&request, "Content-Type").is_some_and(|v| {
                v.split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
            }) {
                (415, fail("expected application/json"))
            } else if !path.exists() {
                (409, fail("データベースが未初期化です"))
            } else if url == "/api/approve/policy" {
                match core::read_json::<PolicyApprovalInput>(request.as_reader(), 512)
                    .and_then(|input| handle_policy_approval(path, input))
                {
                    Ok(v) => (200, v.to_string()),
                    Err(e) => (422, fail(&e.to_string())),
                }
            } else {
                match core::read_json::<ReleaseApprovalInput>(request.as_reader(), 512)
                    .and_then(|input| handle_release_approval(path, input))
                {
                    Ok(v) => (200, v.to_string()),
                    Err(e) => (422, fail(&e.to_string())),
                }
            };
            reply(request, status, "application/json", body);
        } else if request.method() != &Method::Get
            || !matches!(url, "/" | "/api/status" | "/dashboard.js")
        {
            reply(request, 404, "text/plain", "Not found".into());
        } else if !after.is_empty()
            && (lan
                || url == "/dashboard.js"
                || after.len() != 64
                || !after.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            reply(request, 400, "text/plain", "Invalid cursor".into());
        } else if url == "/dashboard.js" {
            reply(request, 200, "text/javascript", SCRIPT.into());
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
    fn lan_html_and_status_omit_operational_details() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        core::collect(&mut core::db(&path)?, core::EXAMPLE)?;
        let detail = snapshot_for(&path, "", false)?;
        assert!(detail["issue_items"].is_array());
        let lan = snapshot_for(&path, "", true)?;
        assert_eq!(lan["policy"], core::BASE);
        for key in [
            "issue_items",
            "feedback_ports",
            "events",
            "next",
            "approval",
        ] {
            assert!(lan.get(key).is_none());
        }
        let replay = core::demo()?;
        let shown = render(&lan, &replay, true, "");
        assert!(shown.contains("固定の合成ケース"));
        assert!(shown.contains("2 件改善"));
        assert!(shown.contains("LAN / 集計のみ"));
        assert!(shown.contains("隔離境界"));
        assert!(shown.contains("手動承認バルブ"));
        assert!(shown.contains("ファクトリーくん"));
        assert!(shown.contains("duplicate-checkout"));
        assert!(!shown.contains("approval-modal"));
        assert!(!shown.contains("open-approval-btn"));
        assert!(!shown.contains("見学ガイド"));
        assert!(!shown.contains("demo-01"));
        assert!(!shown.contains("根拠イベント"));
        assert!(!shown.contains("窓口別の報告"));
        assert_eq!(snapshot_for(&path, "", true)?["policy"], core::BASE);
        Ok(())
    }

    #[test]
    fn local_html_renders_split_chassis_workbench_approval_modal_and_mascot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let mut db = core::db(&path)?;
        core::collect(&mut db, core::EXAMPLE)?;
        core::sync(&mut db)?;
        let detail = snapshot_for(&path, "", false)?;
        assert_eq!(detail["approval"]["can_promote"], true);
        let replay = core::demo()?;
        let shown = render(&detail, &replay, false, "");
        assert!(shown.contains("ローカル / 詳細"));
        assert!(shown.contains("UNIT-01"));
        assert!(shown.contains("UNIT-04"));
        assert!(shown.contains("LAB-A"));
        assert!(shown.contains("LAB-B"));
        assert!(shown.contains("ab-sim-lever"));
        assert!(shown.contains("open-approval-btn"));
        assert!(shown.contains("approval-modal"));
        assert!(shown.contains("ファクトリーくん"));
        assert!(shown.contains("手動承認バルブ"));
        assert!(!shown.contains("見学ガイド"));
        assert!(!shown.contains("工場見学ツアー"));
        assert!(shown.contains("製品ライン"));
        assert!(shown.contains("工場自身の改善"));
        assert!(shown.contains("duplicate-checkout"));
        assert!(shown.contains("duplicate-import"));
        assert!(shown.contains("ローカル Issue"));
        assert!(shown.contains("窓口別の報告"));
        assert!(shown.contains("最近の実行イベント"));
        assert!(shown.contains("demo-01"));
        assert!(shown.contains("repeated-press"));
        Ok(())
    }

    #[test]
    fn local_policy_approval_promotes_syncs_and_rolls_back_with_audit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("factory.sqlite");
        let mut db = core::db(&path)?;
        core::collect(&mut db, core::EXAMPLE)?;
        core::sync(&mut db)?;

        // Reject unconfirmed approval
        assert!(
            handle_policy_approval(
                &path,
                PolicyApprovalInput {
                    action: "promote".into(),
                    confirm: false,
                },
            )
            .is_err()
        );

        // Promote with explicit confirmation
        let promoted = handle_policy_approval(
            &path,
            PolicyApprovalInput {
                action: "promote".into(),
                confirm: true,
            },
        )?;
        assert_eq!(promoted["ok"], true);
        assert_eq!(promoted["snapshot"]["policy"], core::NEXT);
        assert_eq!(promoted["snapshot"]["approval"]["can_rollback"], true);
        assert_eq!(promoted["snapshot"]["approval"]["can_promote"], false);
        assert_eq!(
            promoted["snapshot"]["approval"]["decisions"][0]["action"],
            "promote"
        );

        // Rollback cleanly
        let rolled = handle_policy_approval(
            &path,
            PolicyApprovalInput {
                action: "rollback".into(),
                confirm: true,
            },
        )?;
        assert_eq!(rolled["ok"], true);
        assert_eq!(rolled["snapshot"]["policy"], core::BASE);
        assert_eq!(rolled["snapshot"]["approval"]["can_promote"], true);
        assert_eq!(
            rolled["snapshot"]["approval"]["decisions"][0]["action"],
            "rollback"
        );
        Ok(())
    }
}
