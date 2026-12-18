//! A local, human-facing alignment surface for the Factory.
//!
//! The dialogue is deliberately not an authority. It explains recorded
//! decisions against a human-authored mandate and records the human's stance
//! beside the existing approval, merge and release boundaries.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const MESSAGE_LIMIT: usize = 500;
const GOAL_LIMIT: usize = 240;
const WHY_LIMIT: usize = 360;
const GUARDRAIL_LIMIT: usize = 400;
const SNAPSHOT_MESSAGES: i64 = 50;

const DEFAULT_GOAL: &str =
    "使う人が途中で作業を失わず、直した不具合がまた戻らない製品を、チームが学び続けてつくる。";
const DEFAULT_WHY: &str =
    "件数や思いつきではなく、実際の失敗と再発から学び、次の判断に使える根拠を残すため。";
const DEFAULT_GUARDRAILS: &str = "人の承認・予算・触れてよい範囲は代わりに書き換えない。実利用と合成ケースを混ぜず、根拠がないことは「まだ分からない」と伝える。";

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS dialogue_profile (
    id INTEGER PRIMARY KEY CHECK(id=1),
    long_term_goal TEXT NOT NULL,
    why TEXT NOT NULL,
    guardrails TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dialogue_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    role TEXT NOT NULL CHECK(role IN ('human','factory')),
    body TEXT NOT NULL,
    at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS dialogue_messages_order ON dialogue_messages(id);
CREATE TABLE IF NOT EXISTS dialogue_alignments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    subject TEXT NOT NULL,
    choice TEXT NOT NULL CHECK(choice IN ('agree','hold','review')),
    at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS dialogue_alignments_subject ON dialogue_alignments(subject,id);
";

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum DialogueAction {
    Ask {
        message: String,
    },
    SaveGoal {
        long_term_goal: String,
        why: String,
        guardrails: String,
    },
    Align {
        subject: String,
        choice: String,
    },
}

#[derive(Clone)]
struct Goal {
    long_term_goal: String,
    why: String,
    guardrails: String,
    updated_at: Option<String>,
}

impl Goal {
    fn initial() -> Self {
        Self {
            long_term_goal: DEFAULT_GOAL.into(),
            why: DEFAULT_WHY.into(),
            guardrails: DEFAULT_GUARDRAILS.into(),
            updated_at: None,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "long_term_goal": self.long_term_goal,
            "why": self.why,
            "guardrails": self.guardrails,
            "origin": if self.updated_at.is_some() { "human" } else { "default" },
            "updated_at": self.updated_at,
        })
    }
}

#[derive(Clone)]
struct Brief {
    id: String,
    title: String,
    target: String,
    target_label: String,
    slot: String,
    category: &'static str,
    status_label: String,
    change: String,
    assessment: String,
    goal_link: String,
    evidence: Vec<String>,
    limits: String,
}

impl Brief {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "target": self.target,
            "target_label": self.target_label,
            "slot": self.slot,
            "category": self.category,
            "status_label": self.status_label,
            "change": self.change,
            "assessment": self.assessment,
            "goal_link": self.goal_link,
            "evidence": self.evidence,
            "limits": self.limits,
        })
    }
}

#[derive(Default)]
struct Live {
    cycle_state: Option<String>,
    cycle_permitted: Option<bool>,
    board_total: u64,
    departments: BTreeMap<&'static str, u64>,
    active_jobs: Vec<(&'static str, String)>,
    issues: u64,
}

pub fn ensure(c: &Connection) -> Result<()> {
    c.execute_batch(TABLES)?;
    Ok(())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn clean_text(raw: &str, max: usize) -> Result<String> {
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.trim();
    ensure!(!text.is_empty(), "input must not be empty");
    ensure!(text.chars().count() <= max, "input exceeds size limit");
    ensure!(
        !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
        "input contains unsupported control characters"
    );
    Ok(text.to_owned())
}

fn safe_label(raw: &str, max: usize) -> Option<String> {
    let text = raw.trim();
    if text.is_empty()
        || text.chars().count() > max
        || text.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '<' | '>' | '"' | '\'' | '\\' | '`' | '\u{2028}' | '\u{2029}'
                )
        })
    {
        return None;
    }
    Some(text.to_owned())
}

fn short(raw: &str, max: usize) -> String {
    let mut chars = raw.chars();
    let value: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{value}…")
    } else {
        value
    }
}

fn feedback_value(raw: &str) -> String {
    match raw {
        "continuous" => "毎巡回".into(),
        "shadow" => "シャドー".into(),
        other => safe_label(other, 24).unwrap_or_else(|| "別の設定".into()),
    }
}

fn target_copy(target: &str) -> (&'static str, &'static str) {
    match target {
        "feedback" => ("探索の頻度", "見逃し・再発を減らす"),
        "swarm" => ("担当の順番", "試行錯誤の質を上げる"),
        "topology" => ("部署の構成", "仕事に合う体制をつくる"),
        "factory" => ("採点関数", "工場自身の判断を改善する"),
        "runtime" => ("実行基盤の検査", "安全に検査・実行できるようにする"),
        "product" => ("製品の修正", "ユーザーの困りごとを減らす"),
        _ => ("工場の変更", "長期目標に照らして確認する"),
    }
}

fn brief_title(target: &str, slot: &str) -> String {
    let slot = safe_label(slot, 44).unwrap_or_else(|| "対象".into());
    match target {
        "feedback" => format!("「{slot}」の探索頻度を変える"),
        "swarm" => format!("「{slot}」の担当順を変える"),
        "topology" => "部署の構成を変える".into(),
        "factory" => "Factoryの採点関数を変える".into(),
        "runtime" => "実行基盤の検査を変える".into(),
        "product" => format!("「{slot}」の製品修正を入れる"),
        _ => "工場の判断を確認する".into(),
    }
}

fn brief_change(target: &str, previous: &str, proposed: &str) -> String {
    match target {
        "feedback" => format!(
            "探索頻度を「{}」から「{}」へ",
            feedback_value(previous),
            feedback_value(proposed)
        ),
        "swarm" => format!(
            "最初に試す担当を「{}」から「{}」へ",
            short(
                &safe_label(previous, 32).unwrap_or_else(|| "別の担当".into()),
                22
            ),
            short(
                &safe_label(proposed, 32).unwrap_or_else(|| "別の担当".into()),
                22
            )
        ),
        "topology" => "部署ごとの担当と仕事の配分を組み替える".into(),
        "factory" => "仕事の選び方を決める採点関数を、新しい版へ差し替える".into(),
        "runtime" => "実行時に使う検査モジュールを、新しい版へ差し替える".into(),
        "product" => "許可された経路の製品コードを修正する".into(),
        _ => "変更内容はまだ要約できません".into(),
    }
}

fn brief_assessment(raw: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return "評価の要約はまだ記録されていません".into();
    };
    let mut parts = Vec::new();
    if let Some(n) = value["fixed"].as_u64() {
        parts.push(format!("固定評価で改善 {n} 件"));
    }
    if let Some(n) = value["regressions"].as_u64() {
        parts.push(format!("回帰 {n} 件"));
    }
    if let Some(n) = value["attempts"].as_u64() {
        parts.push(format!("試行 {n} 回"));
    }
    if parts.is_empty() {
        "評価の要約はまだ記録されていません".into()
    } else {
        parts.join("・")
    }
}

fn evidence_ref(raw: &str) -> Option<String> {
    let text = raw.trim();
    if !(1..=64).contains(&text.len()) || !text.is_ascii() {
        return None;
    }
    if !text
        .bytes()
        .all(|b| b.is_ascii_graphic() && !b"<>\"'`\\".contains(&b))
    {
        return None;
    }
    Some(format!("根拠ID {}", short(text, 14)))
}

fn load_goal(c: &Connection) -> Result<Goal> {
    if !c.table_exists(None, "dialogue_profile")? {
        return Ok(Goal::initial());
    }
    let row = c
        .query_row(
            "SELECT long_term_goal,why,guardrails,updated_at FROM dialogue_profile WHERE id=1",
            [],
            |r| {
                Ok(Goal {
                    long_term_goal: r.get(0)?,
                    why: r.get(1)?,
                    guardrails: r.get(2)?,
                    updated_at: Some(r.get(3)?),
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_else(Goal::initial))
}

fn load_briefs(c: &Connection) -> Result<(Vec<Brief>, usize)> {
    if !c.table_exists(None, "cycle_changes")? {
        return Ok((Vec::new(), 0));
    }
    let mut columns = Vec::new();
    {
        let mut stmt = c.prepare("PRAGMA table_info(cycle_changes)")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
        for name in rows {
            columns.push(name?);
        }
    }
    let complete = [
        "digest",
        "target",
        "slot",
        "previous",
        "proposed",
        "assessment",
        "evidence",
        "status",
        "at",
    ]
    .iter()
    .all(|name| columns.iter().any(|column| column == name));
    if !complete {
        // Older or partial databases may predate the columns needed for a
        // readable decision brief. They still contribute the pending count.
        let pending_count = if columns.iter().any(|name| name == "status") {
            c.query_row(
                "SELECT COUNT(*) FROM cycle_changes WHERE status='needs-approval'",
                [],
                |r| r.get::<_, i64>(0),
            )?
            .max(0) as usize
        } else {
            0
        };
        return Ok((Vec::new(), pending_count));
    }
    let pending_count: i64 = c.query_row(
        "SELECT COUNT(*) FROM cycle_changes WHERE status='needs-approval'",
        [],
        |r| r.get(0),
    )?;
    let mut stmt = c.prepare(
        "SELECT digest,target,slot,previous,proposed,assessment,evidence,status
         FROM cycle_changes
         ORDER BY CASE status WHEN 'needs-approval' THEN 0 WHEN 'allow' THEN 1 ELSE 2 END,
                  at DESC, rowid DESC
         LIMIT 4",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
        ))
    })?;
    let mut briefs = Vec::new();
    for row in rows {
        let (digest, target, slot, previous, proposed, assessment, evidence, status) = row?;
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let (target_label, goal_link) = target_copy(&target);
        let (category, status_label) = match status.as_str() {
            "needs-approval" => ("pending", "確認待ち"),
            "allow" => ("applied", "適用済み"),
            "superseded" => ("superseded", "差し替え済み"),
            "reverted" => ("reverted", "撤回済み"),
            "blocked" | "rejected" | "quarantined" => ("stopped", "停止"),
            _ => ("recorded", "記録あり"),
        };
        let mut evidence_list = Vec::new();
        if let Some(value) = evidence_ref(&evidence) {
            evidence_list.push(value);
        }
        let mut limits = String::from(
            "固定された評価ケースでの比較です。実利用での改善や、未知の入力での正しさまでは証明しません。",
        );
        if matches!(target.as_str(), "factory" | "runtime") {
            limits.push_str(" 変更内容の全文と承認は、運用者の制御ディレクトリ側にあります。");
        }
        briefs.push(Brief {
            id: digest,
            title: brief_title(&target, &slot),
            target_label: target_label.into(),
            slot,
            category,
            status_label: status_label.into(),
            change: brief_change(&target, &previous, &proposed),
            assessment: brief_assessment(&assessment),
            goal_link: goal_link.into(),
            evidence: evidence_list,
            limits,
            target,
        });
    }
    Ok((briefs, pending_count.max(0) as usize))
}

fn load_messages(c: &Connection) -> Result<Vec<Value>> {
    if !c.table_exists(None, "dialogue_messages")? {
        return Ok(Vec::new());
    }
    let mut stmt =
        c.prepare("SELECT role,body,at FROM dialogue_messages ORDER BY id DESC LIMIT ?1")?;
    let rows = stmt.query_map([SNAPSHOT_MESSAGES], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut messages = Vec::new();
    for row in rows {
        let (role, body, at) = row?;
        if role == "human" || role == "factory" {
            messages.push(json!({"role": role, "body": body, "at": at}));
        }
    }
    messages.reverse();
    Ok(messages)
}

fn load_alignments(c: &Connection) -> Result<Vec<Value>> {
    if !c.table_exists(None, "dialogue_alignments")? {
        return Ok(Vec::new());
    }
    let mut stmt = c.prepare(
        "SELECT a.subject,a.choice,a.at
         FROM dialogue_alignments a
         JOIN (SELECT subject,MAX(id) AS id FROM dialogue_alignments GROUP BY subject) latest
           ON a.id=latest.id
         ORDER BY a.id DESC LIMIT 64",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut alignments = Vec::new();
    for row in rows {
        let (subject, choice, at) = row?;
        if matches!(choice.as_str(), "agree" | "hold" | "review") {
            alignments.push(json!({"subject": subject, "choice": choice, "at": at}));
        }
    }
    Ok(alignments)
}

fn load_live(c: &Connection) -> Result<Live> {
    let mut live = Live::default();
    if c.table_exists(None, "cycle_status")? {
        let raw: Option<String> = c
            .query_row(
                "SELECT summary FROM cycle_status WHERE id=1 AND typeof(summary)='text'
                 AND length(CAST(summary AS BLOB)) <= 4096",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = raw
            && let Ok(value) = serde_json::from_str::<Value>(&raw)
        {
            let state = value["state"].as_str().unwrap_or("");
            if matches!(state, "running" | "paused" | "idle" | "blocked" | "error") {
                live.cycle_state = Some(state.to_owned());
                live.cycle_permitted = value["permitted"].as_bool();
            }
        }
    }
    if c.table_exists(None, "cycle_board")? {
        live.board_total = c
            .query_row(
                "SELECT COUNT(*) FROM cycle_board
                 WHERE department IN ('engineering','testing','feedback')
                   AND state IN ('open','claimed','running','waiting')",
                [],
                |r| r.get::<_, i64>(0),
            )?
            .max(0) as u64;
        {
            let mut stmt = c.prepare(
                "SELECT department,COUNT(*) FROM cycle_board
                 WHERE department IN ('engineering','testing','feedback')
                   AND state IN ('open','claimed','running','waiting')
                 GROUP BY department",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (department, count) = row?;
                if let Some(key) = department_key(&department) {
                    live.departments.insert(key, count.max(0) as u64);
                }
            }
        }
        {
            let mut stmt = c.prepare(
                "SELECT department,state,area,code FROM cycle_board
                 WHERE department IN ('engineering','testing','feedback')
                   AND state IN ('claimed','running')
                 ORDER BY rowid DESC LIMIT 2",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (department, state, area, code) = row?;
                let Some(label) = state_label(&state) else {
                    continue;
                };
                if department_key(&department).is_none() {
                    continue;
                }
                if let (Some(area), Some(code)) = (safe_label(&area, 24), safe_label(&code, 32)) {
                    live.active_jobs.push((label, format!("{area}/{code}")));
                }
            }
        }
    }
    if c.table_exists(None, "factory_issues")? {
        live.issues = c
            .query_row(
                "SELECT COUNT(*) FROM factory_issues WHERE state!='inactive'",
                [],
                |r| r.get::<_, i64>(0),
            )?
            .max(0) as u64;
    }
    Ok(live)
}

fn department_label(value: &str) -> Option<&'static str> {
    match value {
        "engineering" => Some("開発"),
        "testing" => Some("テスト"),
        "feedback" => Some("フィードバック"),
        _ => None,
    }
}

fn department_key(value: &str) -> Option<&'static str> {
    match value {
        "engineering" => Some("engineering"),
        "testing" => Some("testing"),
        "feedback" => Some("feedback"),
        _ => None,
    }
}

fn state_label(value: &str) -> Option<&'static str> {
    match value {
        "open" => Some("募集中"),
        "claimed" => Some("予約済"),
        "running" => Some("実行中"),
        "waiting" => Some("承認待ち"),
        _ => None,
    }
}

pub fn snapshot(c: &Connection) -> Result<Value> {
    let goal = load_goal(c)?;
    let (briefs, pending_count) = load_briefs(c)?;
    let messages = load_messages(c)?;
    let alignments = load_alignments(c)?;
    Ok(json!({
        "goal": goal.to_json(),
        "messages": messages,
        "alignments": alignments,
        "agenda": briefs.iter().map(Brief::to_json).collect::<Vec<_>>(),
        "pending_count": pending_count,
    }))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Intent {
    Goal,
    Why,
    Pending,
    Evidence,
    Guardrails,
    Stance,
    Status,
    Unknown,
}

fn detect_intent(question: &str) -> Intent {
    let q = question.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| q.contains(word));
    if has(&[
        "合意",
        "納得",
        "保留",
        "見直したい",
        "見直して",
        "やらないで",
        "やめたい",
    ]) {
        Intent::Stance
    } else if has(&[
        "やらないこと",
        "しないこと",
        "守る境界",
        "境界",
        "制約",
        "どこまで",
        "guardrail",
        "scope",
    ]) {
        Intent::Guardrails
    } else if has(&[
        "長期目標",
        "目標",
        "目指",
        "何のため",
        "なんのため",
        "なぜやる",
        "ミッション",
        "mission",
        "goal",
    ]) {
        Intent::Goal
    } else if has(&["根拠", "証拠", "評価", "データ", "evidence"]) {
        Intent::Evidence
    } else if has(&[
        "確認待ち",
        "承認待ち",
        "承認待",
        "決めて",
        "判断待",
        "pending",
        "approve",
    ]) {
        Intent::Pending
    } else if has(&["なぜ", "どうして", "理由", "why"]) {
        Intent::Why
    } else if has(&["調子", "進捗", "状態", "status", "何件", "動いて", "全体"]) {
        Intent::Status
    } else {
        Intent::Unknown
    }
}

fn cycle_phrase(live: &Live) -> String {
    match live.cycle_state.as_deref() {
        Some("running") => "いまの工場は実行中です。".into(),
        Some("paused") => "いまの工場は一時停止しています。".into(),
        Some("idle") => "いまの工場は待機中です。".into(),
        Some("blocked") => "いまの工場は採用を見送って停止しています。".into(),
        Some("error") => "いまの工場はエラーで停止しています。".into(),
        _ => "いまの工場はまだ稼働記録がありません。".into(),
    }
}

fn board_sentence(live: &Live) -> String {
    if live.board_total == 0 {
        return "掲示板に未完了の仕事はありません。".into();
    }
    let departments = ["engineering", "testing", "feedback"]
        .iter()
        .filter_map(|dept| {
            let label = department_label(dept)?;
            let count = live.departments.get(dept).copied().unwrap_or(0);
            (count > 0).then(|| format!("{label} {count}"))
        })
        .collect::<Vec<_>>()
        .join("・");
    format!(
        "掲示板の未完了は {} 件（{departments}）。",
        live.board_total
    )
}

fn status_lines(live: &Live, pending_count: usize, focus: Option<&Brief>) -> Vec<String> {
    let mut lines = vec![cycle_phrase(live)];
    if live.cycle_permitted == Some(false) {
        lines.push("監視の許可は停止中です。".into());
    }
    lines.push(format!("・人の確認待ち: {pending_count} 件"));
    lines.push(format!("・{}", board_sentence(live)));
    lines.push(format!("・Issue候補: {} 件", live.issues));
    if let Some(job) = live.active_jobs.first() {
        lines.push(format!("・直近の掲示板: {}（{}）", job.1, job.0));
    }
    if let Some(focus) = focus {
        lines.push(format!(
            "・直近の判断: {}（{}）",
            focus.title, focus.status_label
        ));
    }
    lines
}

fn explain(
    goal: &Goal,
    briefs: &[Brief],
    pending_count: usize,
    intent: Intent,
    live: &Live,
) -> String {
    let focus = briefs.first();
    match intent {
        Intent::Goal => {
            let mut answer = format!(
                "長期目標は「{}」です。\n\nなぜ大切か: {}\n守る境界: {}",
                goal.long_term_goal, goal.why, goal.guardrails
            );
            if goal.updated_at.is_none() {
                answer.push_str(
                    "\n\n※ いまは README 由来の初期方針です。「編集」からあなたの言葉に変えられます。",
                );
            }
            if let Some(focus) = focus {
                answer.push_str(&format!(
                    "\n\nいまの焦点: {}。長期目標のうち「{}」につながる仮説として扱っています。",
                    focus.title, focus.goal_link
                ));
            }
            answer
        }
        Intent::Why => {
            let Some(focus) = focus else {
                let mut answer = String::from("いま判断を待っている変更はありません。");
                answer.push_str(&format!("\n{}", cycle_phrase(live)));
                answer.push_str(&format!("\n{}", board_sentence(live)));
                return answer;
            };
            let mut answer = format!(
                "いまの焦点: {}（{}）。\n{}\n{}",
                focus.title, focus.status_label, focus.change, focus.assessment
            );
            answer.push_str(&format!(
                "\n\n長期目標との関係: 「{}」につながる仮説です。",
                focus.goal_link
            ));
            if focus.category == "pending" {
                answer.push_str(
                    "\n\nこの変更は人の確認待ちです。承認は既存の制御ディレクトリで行い、この画面の「合意」は判断メモとして残ります。",
                );
            } else {
                answer.push_str(
                    "\n\n根拠は記録された評価結果です。実利用での効果を保証するものではありません。",
                );
            }
            answer
        }
        Intent::Pending => {
            let pending: Vec<&Brief> = briefs.iter().filter(|b| b.category == "pending").collect();
            if pending.is_empty() {
                let mut answer = String::from("いま確認待ちの変更はありません。");
                if let Some(focus) = focus {
                    answer.push_str(&format!(
                        "\n直近の判断: {}（{}）。",
                        focus.title, focus.status_label
                    ));
                }
                answer
            } else {
                let mut lines = vec![format!(
                    "人の確認を待っている変更は {pending_count} 件です。"
                )];
                for brief in pending.iter().take(3) {
                    lines.push(format!("・{} — {}", brief.title, brief.assessment));
                }
                if pending_count > pending.len() {
                    lines.push(format!(
                        "ほかに {} 件あります。",
                        pending_count - pending.len()
                    ));
                }
                lines.push(
                    "承認は既存の制御ディレクトリで行います。ここでの合意は、その判断への受け止めを残すものです。"
                        .into(),
                );
                lines.join("\n")
            }
        }
        Intent::Evidence => {
            let Some(focus) = focus else {
                return "参照できる判断記録がまだありません。根拠を推測で作ることはしません。"
                    .into();
            };
            let mut answer = format!("判断: {}。\n評価: {}。", focus.title, focus.assessment);
            if !focus.evidence.is_empty() {
                answer.push_str(&format!("\n参照: {}", focus.evidence.join(" / ")));
            }
            answer.push_str(&format!(
                "\n\n限界: {}\n長期目標のうち「{}」を確かめるための材料です。",
                focus.limits, focus.goal_link
            ));
            answer
        }
        Intent::Guardrails => format!(
            "守る境界は「{}」です。\n\nこの対話口ができるのは、長期目標・理由・境界の更新と、判断への受け止めの記録だけです。承認・マージ・リリース・自動採用の権限は持ちません。",
            goal.guardrails
        ),
        Intent::Stance => {
            let Some(focus) = focus else {
                return "いまは受け止めを記録する対象の判断がありません。".into();
            };
            format!(
                "対象の判断: {}。\n受け止めは、判断カードの「合意」「保留」「見直したい」から記録できます。\n\nこの記録は、承認・停止・マージを実行する権限ではありません。既存の制御ファイルも変更しません。",
                focus.title
            )
        }
        Intent::Status => status_lines(live, pending_count, focus).join("\n"),
        Intent::Unknown => {
            let mut answer = String::from(
                "この対話口は、工場に記録された事実だけを根拠に答えます。外部モデルには接続していないので、記録にない理由は推測で補いません。\n\n「長期目標は？」「なぜ、この判断？」「何を確認待ち？」「根拠はどこ？」「守る境界は？」に答えられます。",
            );
            if let Some(focus) = focus {
                answer.push_str(&format!(
                    "\n\nいまの焦点: {}（{}）。",
                    focus.title, focus.status_label
                ));
            }
            answer
        }
    }
}

fn insert_message(c: &Connection, role: &str, body: &str) -> Result<()> {
    c.execute(
        "INSERT INTO dialogue_messages(role,body,at) VALUES(?1,?2,?3)",
        params![role, body, now()],
    )?;
    Ok(())
}

pub fn apply(c: &mut Connection, action: DialogueAction) -> Result<Value> {
    ensure(c)?;
    match action {
        DialogueAction::Ask { message } => {
            let message = clean_text(&message, MESSAGE_LIMIT)?;
            let goal = load_goal(c)?;
            let (briefs, pending_count) = load_briefs(c)?;
            let live = load_live(c)?;
            let intent = detect_intent(&message);
            let reply = explain(&goal, &briefs, pending_count, intent, &live);
            let tx = c.transaction()?;
            insert_message(&tx, "human", &message)?;
            insert_message(&tx, "factory", &reply)?;
            tx.commit()?;
        }
        DialogueAction::SaveGoal {
            long_term_goal,
            why,
            guardrails,
        } => {
            let long_term_goal = clean_text(&long_term_goal, GOAL_LIMIT)?;
            let why = clean_text(&why, WHY_LIMIT)?;
            let guardrails = clean_text(&guardrails, GUARDRAIL_LIMIT)?;
            c.execute(
                "INSERT INTO dialogue_profile(id,long_term_goal,why,guardrails,updated_at)
                 VALUES(1,?1,?2,?3,?4)
                 ON CONFLICT(id) DO UPDATE SET
                   long_term_goal=excluded.long_term_goal,
                   why=excluded.why,
                   guardrails=excluded.guardrails,
                   updated_at=excluded.updated_at",
                params![long_term_goal, why, guardrails, now()],
            )?;
        }
        DialogueAction::Align { subject, choice } => {
            ensure!(
                subject.len() == 64 && subject.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid subject"
            );
            ensure!(
                matches!(choice.as_str(), "agree" | "hold" | "review"),
                "invalid choice"
            );
            ensure!(
                c.table_exists(None, "cycle_changes")?,
                "unknown decision subject"
            );
            let exists = c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM cycle_changes WHERE digest=?1)",
                    [&subject],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(false);
            ensure!(exists, "unknown decision subject");
            c.execute(
                "INSERT INTO dialogue_alignments(subject,choice,at) VALUES(?1,?2,?3)",
                params![subject, choice, now()],
            )?;
        }
    }
    snapshot(c).context("read dialogue snapshot")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core;
    use std::time::Duration;

    fn test_db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.busy_timeout(Duration::from_secs(1)).unwrap();
        c.execute_batch(include_str!("../schema.sql")).unwrap();
        c.execute_batch(include_str!("cycle/schema.sql")).unwrap();
        ensure(&c).unwrap();
        c
    }

    fn insert_change(c: &Connection, digest: &str, target: &str, status: &str, proposed: &str) {
        c.execute(
            "INSERT INTO cycle_changes(
                digest,at,target,slot,previous,proposed,evidence,assessment,status,reason
             ) VALUES(?1,1,?2,'editor/draft-lost','frontend',?3,'2434baa1923f3b6934246d05d50dab629d4400ebddfd6a14f621ff93b62cf6229',
               '{\"attempts\":1,\"fixed\":1,\"regressions\":0}',?4,'automatic')",
            params![digest, target, proposed, status],
        )
        .unwrap();
    }

    #[test]
    fn initial_goal_is_default_and_editable_by_a_human() {
        let mut c = test_db();
        let initial = snapshot(&c).unwrap();
        assert_eq!(initial["goal"]["origin"], "default");
        assert!(initial["goal"]["updated_at"].is_null());
        let saved = apply(
            &mut c,
            DialogueAction::SaveGoal {
                long_term_goal: "  下書きを消さない  ".into(),
                why: "再発を止めるため".into(),
                guardrails: "人の承認は変えない".into(),
            },
        )
        .unwrap();
        assert_eq!(saved["goal"]["origin"], "human");
        assert_eq!(saved["goal"]["long_term_goal"], "下書きを消さない");
        assert!(saved["goal"]["updated_at"].is_string());
    }

    #[test]
    fn grounded_answer_explains_a_pending_change_without_creating_authority() {
        let mut c = test_db();
        let digest = "a".repeat(64);
        insert_change(&c, &digest, "swarm", "needs-approval", "storage");
        let state = apply(
            &mut c,
            DialogueAction::Ask {
                message: "なぜ、この判断？".into(),
            },
        )
        .unwrap();
        assert_eq!(state["agenda"][0]["category"], "pending");
        assert_eq!(state["pending_count"], 1);
        assert_eq!(state["messages"].as_array().unwrap().len(), 2);
        let answer = state["messages"][1]["body"].as_str().unwrap();
        assert!(answer.contains("担当順"));
        assert!(answer.contains("固定評価で改善 1 件"));
        assert!(answer.contains("人の確認待ち"));
        assert!(answer.contains("承認は既存の制御ディレクトリ"));
    }

    #[test]
    fn alignment_is_append_only_and_latest_stance_wins() {
        let mut c = test_db();
        let digest = "b".repeat(64);
        insert_change(&c, &digest, "swarm", "needs-approval", "storage");
        let first = apply(
            &mut c,
            DialogueAction::Align {
                subject: digest.clone(),
                choice: "hold".into(),
            },
        )
        .unwrap();
        assert_eq!(first["alignments"][0]["choice"], "hold");
        let second = apply(
            &mut c,
            DialogueAction::Align {
                subject: digest.clone(),
                choice: "agree".into(),
            },
        )
        .unwrap();
        assert_eq!(second["alignments"].as_array().unwrap().len(), 1);
        assert_eq!(second["alignments"][0]["choice"], "agree");
        let history: i64 = c
            .query_row("SELECT COUNT(*) FROM dialogue_alignments", [], |r| r.get(0))
            .unwrap();
        assert_eq!(history, 2);
        assert!(
            apply(
                &mut c,
                DialogueAction::Align {
                    subject: "not-a-digest".into(),
                    choice: "agree".into(),
                }
            )
            .is_err()
        );
    }

    #[test]
    fn unknown_question_is_honest_about_missing_grounding() {
        let mut c = test_db();
        let state = apply(
            &mut c,
            DialogueAction::Ask {
                message: "今日の気分は？".into(),
            },
        )
        .unwrap();
        let answer = state["messages"][1]["body"].as_str().unwrap();
        assert!(answer.contains("記録にない理由は推測で補いません"));
        assert!(answer.contains("外部モデルには接続していない"));
    }

    #[test]
    fn oversized_or_empty_goal_is_rejected() {
        let mut c = test_db();
        assert!(
            apply(
                &mut c,
                DialogueAction::SaveGoal {
                    long_term_goal: " ".into(),
                    why: "x".into(),
                    guardrails: "y".into(),
                }
            )
            .is_err()
        );
        assert!(
            apply(
                &mut c,
                DialogueAction::SaveGoal {
                    long_term_goal: "あ".repeat(GOAL_LIMIT + 1),
                    why: "x".into(),
                    guardrails: "y".into(),
                }
            )
            .is_err()
        );
    }

    #[test]
    fn existing_database_without_dialogue_tables_can_still_snapshot() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE runtime_state(id INTEGER PRIMARY KEY,heartbeat REAL,last_dream REAL,import_errors INTEGER);")
            .unwrap();
        let value = snapshot(&c).unwrap();
        assert_eq!(value["goal"]["origin"], "default");
        assert_eq!(value["messages"].as_array().unwrap().len(), 0);
        core::expected_database(&c).unwrap();
    }

    #[test]
    fn existing_database_receives_tables_when_opened_for_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.sqlite3");
        {
            let c = core::db(&path).unwrap();
            c.execute_batch(
                "DROP TABLE dialogue_profile;
                 DROP TABLE dialogue_messages;
                 DROP TABLE dialogue_alignments;",
            )
            .unwrap();
            assert!(snapshot(&c).unwrap()["goal"]["origin"] == "default");
        }
        let c = core::db(&path).unwrap();
        assert!(c.table_exists(None, "dialogue_profile").unwrap());
        assert!(c.table_exists(None, "dialogue_messages").unwrap());
        assert!(c.table_exists(None, "dialogue_alignments").unwrap());
        let version: i64 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, crate::core::DATABASE_VERSION);
    }

    #[test]
    fn status_counts_all_board_jobs_and_keeps_departments_separate() {
        let mut c = test_db();
        c.execute_batch(
            "CREATE TABLE cycle_board (
                department TEXT NOT NULL, state TEXT NOT NULL,
                area TEXT NOT NULL, code TEXT NOT NULL
            );",
        )
        .unwrap();
        for _ in 0..20 {
            c.execute(
                "INSERT INTO cycle_board(department,state,area,code)
                 VALUES('testing','running','editor','draft-lost')",
                [],
            )
            .unwrap();
        }
        c.execute(
            "INSERT INTO cycle_board(department,state,area,code)
             VALUES('engineering','waiting','editor','draft-hidden')",
            [],
        )
        .unwrap();
        let state = apply(
            &mut c,
            DialogueAction::Ask {
                message: "いまの調子は？".into(),
            },
        )
        .unwrap();
        let answer = state["messages"][1]["body"].as_str().unwrap();
        assert!(answer.contains("掲示板の未完了は 21 件（開発 1・テスト 20）"));
        assert!(answer.contains("直近の掲示板: editor/draft-lost（実行中）"));
    }

    #[test]
    fn superseded_and_reverted_are_not_projected_as_applied() {
        let c = test_db();
        let superseded = "c".repeat(64);
        let reverted = "d".repeat(64);
        insert_change(&c, &superseded, "swarm", "superseded", "storage");
        insert_change(&c, &reverted, "feedback", "reverted", "shadow");
        let state = snapshot(&c).unwrap();
        let agenda = state["agenda"].as_array().unwrap();
        let by_id = |needle: &str| {
            agenda
                .iter()
                .find(|item| item["id"] == needle)
                .unwrap()
                .clone()
        };
        assert_eq!(by_id(&superseded)["category"], "superseded");
        assert_eq!(by_id(&superseded)["status_label"], "差し替え済み");
        assert_eq!(by_id(&reverted)["category"], "reverted");
        assert_eq!(by_id(&reverted)["status_label"], "撤回済み");
    }

    #[test]
    fn align_without_cycle_table_is_a_validation_error() {
        let mut c = test_db();
        c.execute_batch("DROP TABLE cycle_changes").unwrap();
        let error = apply(
            &mut c,
            DialogueAction::Align {
                subject: "a".repeat(64),
                choice: "agree".into(),
            },
        )
        .unwrap_err();
        assert!(!error.downcast_ref::<rusqlite::Error>().is_some());
        assert!(error.to_string().contains("unknown decision subject"));
    }
}
