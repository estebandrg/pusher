//! Pure model of the chat agent: `agent.get` replies, the activity summary,
//! the video render stages, the history sent with a message and the small
//! markdown the assistant writes. No UI here, so it is all unit tested.

use serde_json::{Value, json};

/// Items of earlier conversation sent with each message (the daemon accepts 20).
pub const HISTORY_MAX: usize = 20;
const HISTORY_TEXT_MAX: usize = 2000;
/// The daemon accepts 1..4000 characters of message.
pub const MESSAGE_MAX: usize = 4000;
pub const MEDIA_MAX: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RunState {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StepStatus {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub id: i64,
    pub tool: String,
    pub title: String,
    pub status: StepStatus,
    pub detail: Option<String>,
    pub data: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub state: RunState,
    pub reply: Option<String>,
    pub error: Option<String>,
    pub steps: Vec<Step>,
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn parse_status(v: &Value) -> StepStatus {
    match v.as_str() {
        Some("done") => StepStatus::Done,
        Some("failed") => StepStatus::Failed,
        _ => StepStatus::Running,
    }
}

pub fn parse_step(v: &Value) -> Step {
    let mut data = if v["data"].is_object() { v["data"].clone() } else { json!({}) };
    if v["meter"].is_object() { data["meter"] = v["meter"].clone(); }
    Step {
        id: v["id"].as_i64().unwrap_or(0),
        tool: v["tool"].as_str().unwrap_or("").to_owned(),
        title: v["title"].as_str().unwrap_or("").to_owned(),
        status: parse_status(&v["status"]),
        detail: text(&v["detail"]),
        data,
    }
}

pub fn step_json(s: &Step) -> Value {
    json!({
        "id": s.id, "tool": s.tool, "title": s.title,
        "status": match s.status { StepStatus::Running => "running", StepStatus::Done => "done", StepStatus::Failed => "failed" },
        "detail": s.detail, "data": s.data,
    })
}

/// `agent.get` → a run. Unknown states count as running so polling continues.
pub fn parse_run(v: &Value) -> Run {
    Run {
        state: match v["state"].as_str() {
            Some("done") => RunState::Done,
            Some("failed") => RunState::Failed,
            _ => RunState::Running,
        },
        reply: text(&v["reply"]),
        error: text(&v["error"]),
        steps: v["steps"].as_array().map(|a| a.iter().map(parse_step).collect()).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------- render --

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderStage {
    Storyboard,
    Checking,
    Queued,
    Rendering,
    Ready,
    Failed,
    Unavailable,
}

impl RenderStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Storyboard => "Storyboard ready",
            Self::Checking => "Checking composition",
            Self::Queued => "Queued",
            Self::Rendering => "Rendering",
            Self::Ready => "Ready",
            Self::Failed => "Render failed",
            Self::Unavailable => "Status unavailable",
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Self::Storyboard | Self::Ready | Self::Failed | Self::Unavailable)
    }
}

/// Stage of a `create_video` step. A failed step (the composition did not
/// pass the check) is a failed render whatever `render_state` says.
pub fn render_stage(step: &Step) -> RenderStage {
    if step.status == StepStatus::Failed {
        return RenderStage::Failed;
    }
    match step.data["render_state"].as_str() {
        Some("storyboard") => RenderStage::Storyboard,
        Some("queued") => RenderStage::Queued,
        Some("rendering") => RenderStage::Rendering,
        Some("ready") => RenderStage::Ready,
        Some("failed") => RenderStage::Failed,
        Some("unavailable") => RenderStage::Unavailable,
        _ => RenderStage::Checking,
    }
}

/// A run keeps being polled while it runs or while any video is still rendering.
pub fn needs_polling(run: &Run) -> bool {
    run.state == RunState::Running
        || run.steps.iter().any(|s| s.tool == "create_video" && !render_stage(s).finished())
}

/// Same rule for a persisted card snapshot's steps.
pub fn steps_pending(steps: &[Step]) -> bool {
    steps.iter().any(|s| s.tool == "create_video" && s.status != StepStatus::Failed && !render_stage(s).finished())
}

// ----------------------------------------------------------- confirmations --

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PendingState {
    Waiting,
    Confirmed,
    Cancelled,
    Expired,
}

impl PendingState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Confirmed => "confirmed",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }
}

/// An action the agent prepared and the owner decides on with Confirmar / Cancelar.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub id: String,
    pub summary: String,
    pub state: PendingState,
    /// Unix seconds.
    pub expires_at: i64,
    /// Why it failed, when it was confirmed and then failed.
    pub error: Option<String>,
}

/// The pending action of a step, if it carries one with an id (without an id there is nothing to click).
pub fn pending(s: &Step) -> Option<Pending> {
    let p = s.data.get("pending")?;
    Some(Pending {
        id: text(&p["id"])?,
        summary: text(&p["summary"]).unwrap_or_default(),
        state: match p["state"].as_str() {
            Some("waiting") => PendingState::Waiting,
            Some("confirmed") => PendingState::Confirmed,
            Some("cancelled") => PendingState::Cancelled,
            _ => PendingState::Expired,
        },
        expires_at: p["expires_at"].as_i64().unwrap_or(0),
        error: text(&p["error"]),
    })
}

/// The state to draw at `now` (unix seconds): a waiting action past its time is expired.
pub fn shown(p: &Pending, now: i64) -> PendingState {
    if p.state == PendingState::Waiting && now > p.expires_at { PendingState::Expired } else { p.state }
}

/// What the daemon's answer to `agent.confirm` / `agent.cancel` means for the card, and a note for the owner when there is one.
pub fn outcome(confirm: bool, reply: &Result<Value, String>) -> (PendingState, Option<String>) {
    match reply {
        Ok(_) => (if confirm { PendingState::Confirmed } else { PendingState::Cancelled }, None),
        Err(e) if e.contains("expired") || e.contains("unknown") => (PendingState::Expired, None),
        Err(e) if e.contains("already cancelled") => (PendingState::Cancelled, None),
        Err(e) if e.contains("already confirmed") => (PendingState::Confirmed, None),
        Err(e) if e.starts_with("connect") || e.starts_with("write") || e.starts_with("read") || e.starts_with("flush") || e.starts_with("empty reply") => {
            (PendingState::Waiting, Some(format!("Pusher could not be reached ({e}). Try again.")))
        }
        // The daemon took the decision; the command itself failed.
        Err(e) if confirm => (PendingState::Confirmed, Some(format!("It was confirmed but failed: {e}"))),
        Err(e) => (PendingState::Waiting, Some(e.clone())),
    }
}

/// Record the owner's decision in a step: its state, and the line the card shows.
pub fn decide(s: &mut Step, state: PendingState, note: Option<String>) {
    let summary = pending(s).map(|p| p.summary).unwrap_or_default();
    if let Some(p) = s.data.get_mut("pending").and_then(Value::as_object_mut) {
        p.insert("state".into(), json!(state.as_str()));
        if matches!(state, PendingState::Confirmed | PendingState::Waiting) {
            match &note {
                Some(n) => p.insert("error".into(), json!(n)),
                None => p.remove("error"),
            };
        }
    }
    if state == PendingState::Confirmed && note.is_some() {
        s.status = StepStatus::Failed;
    }
    s.detail = Some(note.unwrap_or_else(|| match state {
        PendingState::Waiting => String::new(),
        PendingState::Confirmed => format!("Confirmed: {summary}"),
        PendingState::Cancelled => format!("Cancelled: {summary}"),
        PendingState::Expired => format!("Expired: {summary}"),
    }))
    .filter(|d| !d.is_empty());
}

/// The same decision in a stored card snapshot (what reopening the chat shows).
pub fn decide_card(card: &Value, step_id: i64, state: PendingState, note: Option<String>) -> Value {
    let Some(mut c) = parse_card(card) else { return card.clone() };
    let Some(step) = c.steps.iter_mut().find(|s| s.id == step_id) else { return card.clone() };
    decide(step, state, note);
    snapshot(c.job, c.elapsed, &c.steps)
}

// --------------------------------------------------------------- summary --

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Verb phrase of one tool for the activity row; `None` means "a generic tool".
fn phrase(tool: &str, stage: Option<RenderStage>, n: usize) -> Option<String> {
    if let Some(stage) = stage {
        let videos = plural(n, "video", "videos");
        return Some(match stage {
            RenderStage::Storyboard => format!("Prepared {}", plural(n, "storyboard", "storyboards")),
            RenderStage::Checking => format!("Checking {videos}"),
            RenderStage::Queued => format!("{videos} queued"),
            RenderStage::Rendering => format!("Rendering {videos}"),
            RenderStage::Ready => format!("Rendered {videos}"),
            RenderStage::Failed => format!("{} failed", plural(n, "render", "renders")),
            RenderStage::Unavailable => format!("{videos} · Status unavailable"),
        });
    }
    Some(match tool {
        "schedule" => format!("Scheduled {}", plural(n, "post", "posts")),
        "unschedule" => format!("Unscheduled {}", plural(n, "post", "posts")),
        "generate_variants" => format!("Generated {}", plural(n, "variant", "variants")),
        "create_template" => format!("Created {}", plural(n, "template", "templates")),
        "analyze_template" => format!("Analyzed {}", plural(n, "template", "templates")),
        "set_variant_status" => format!("Updated {}", plural(n, "variant", "variants")),
        "add_account" => format!("Added {}", plural(n, "account", "accounts")),
        "pusher" => format!("Ran {}", plural(n, "command", "commands")),
        _ => return None,
    })
}

/// The daemon command of a generic `pusher` step ("photos.create"); empty for any other step.
pub fn command(s: &Step) -> String {
    if s.tool == "pusher" { s.data["command"].as_str().unwrap_or("").to_owned() } else { String::new() }
}

/// The media files a generic step produced (absolute paths, at most 50), in the order the daemon listed them.
pub fn result_media(s: &Step) -> Vec<String> {
    let name = command_name(s);
    if s.tool != "pusher" || matches!(name.rsplit('.').next(), Some("list" | "get" | "search" | "status" | "overview" | "preview" | "trash_list"))
        || name.ends_with("_status") || name.starts_with("metrics.") || name.starts_with("usage.") || name == "ai.job" {
        return Vec::new();
    }
    s.data["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).filter(|p| p.starts_with('/')).take(50).map(str::to_owned).collect()
}

/// Whether a result file is a picture the card can show as a thumbnail (a video gets a play tile).
pub fn is_image(path: &str) -> bool {
    path.rsplit('.').next().is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"))
}

fn units(s: &Step) -> usize {
    match s.tool.as_str() {
        "generate_variants" => s.data["variants"].as_array().map_or(1, |v| v.len().max(1)),
        _ => 1,
    }
}

/// Keep the original attempts in the snapshot and expanded activity. Only the
/// compact cards and summary coalesce retries of the same failed operation.
pub fn activity_steps(steps: &[Step]) -> impl Iterator<Item = &Step> {
    let mut seen = std::collections::HashSet::new();
    steps.iter().enumerate().filter(move |(index, s)| {
        if s.tool == "think" { return false; }
        if s.tool == "create_video" && render_stage(s) == RenderStage::Failed
            && let Some(title) = s.data["title"].as_str().filter(|t| !t.trim().is_empty())
            && steps[index + 1..].iter().any(|later| later.tool == "create_video"
                && later.data["title"] == title && render_stage(later) == RenderStage::Ready) {
            return false;
        }
        // Each render has its own output and each confirmation its own decision.
        if s.status != StepStatus::Failed || s.tool == "create_video" || s.data["pending"].is_object() {
            return true;
        }
        let Some(reason) = failure_reason(s) else { return true };
        seen.insert((s.tool.as_str(), command_name(s), reason))
    }).map(|(_, step)| step)
}

pub fn command_name(s: &Step) -> &str {
    s.data["command"].as_str().or_else(|| s.title.strip_prefix("Running ")).unwrap_or(&s.tool)
}

pub fn failure_reason(s: &Step) -> Option<&str> {
    // A completed enqueue retains its "Render started" detail even if the job later failed.
    if s.tool == "create_video" && s.status != StepStatus::Failed {
        return s.data["render_error"].as_str().filter(|e| !e.trim().is_empty());
    }
    let reason = [&s.data["render_error"], &s.data["error"], &s.data["pending"]["error"]]
        .into_iter().filter_map(Value::as_str).find(|s| !s.trim().is_empty())
        .or(s.detail.as_deref())?.trim();
    Some(reason.strip_prefix(command_name(s)).and_then(|s| s.strip_prefix(':')).unwrap_or(reason).trim())
}

/// The daemon reports these separately: a saved model doesn't imply a saved key.
pub fn photo_fix(s: &Step) -> Option<&'static str> {
    if command_name(s) != "photos.create" { return None; }
    let reason = failure_reason(s)?;
    if reason.starts_with("No model is assigned to Photos creator") {
        Some("Choose an image model in Models → Photos creator.")
    } else if reason.starts_with("No OpenAI API key is saved") {
        Some("Add your OpenAI API key in Models → Photos creator.")
    } else if reason.starts_with("OpenAI rejected the API key") {
        Some("Update your OpenAI API key in Models → Photos creator.")
    } else if reason.starts_with("OpenAI does not know that model") {
        Some("Choose a different image model in Models → Photos creator.")
    } else {
        None
    }
}

/// Group by tool and actual render stage, in order of first use. A successful
/// create_video step only means the daemon accepted the render.
pub fn summary(steps: &[Step]) -> String {
    let mut groups: Vec<(&str, Option<RenderStage>, usize)> = Vec::new();
    let (mut other, mut failed) = (0usize, 0usize);
    for s in activity_steps(steps) {
        let stage = (s.tool == "create_video").then(|| render_stage(s));
        if stage.is_none() && s.status == StepStatus::Running { continue; }
        if stage.is_none() && s.status == StepStatus::Failed {
            failed += 1;
            continue;
        }
        if phrase(&s.tool, stage, 1).is_none() {
            other += 1;
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == s.tool && g.1 == stage) {
            Some(g) => g.2 += units(s),
            None => groups.push((&s.tool, stage, units(s))),
        }
    }
    let mut parts: Vec<String> = groups.iter().filter_map(|(t, stage, n)| phrase(t, *stage, *n)).collect();
    if other > 0 {
        parts.push(format!("Used {}", plural(other, "tool", "tools")));
    }
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    parts.join(" · ")
}

fn calls(s: &Step) -> impl Iterator<Item = &Value> {
    s.data["meter"]["calls"].as_array().into_iter().flatten()
}

/// Count actual receipts, never the links from tools back to planning rounds.
pub fn usage_summary(steps: &[Step]) -> Option<String> {
    let mut count = 0;
    let (mut tokens, mut cached, mut written) = (0u64, 0u64, 0u64);
    let mut usd = 0.0;
    let mut priced = 0;
    for call in steps.iter().flat_map(calls) {
        count += 1;
        let n = |key: &str| call[key].as_u64().unwrap_or(0);
        tokens += n("input") + n("output");
        cached += n("cache_read");
        written += n("cache_write");
        if let Some(cost) = call["usd"].as_f64() { usd += cost; priced += 1; }
    }
    if count == 0 { return None; }
    let mut parts = vec![plural(count,"call","calls")];
    if tokens > 0 { parts.push(format!("{tokens} tokens")); }
    if cached > 0 { parts.push(format!("{cached} cached")); }
    if written > 0 { parts.push(format!("{written} cache writes")); }
    parts.push(if priced == 0 { "Cost unavailable".to_owned() } else {
        let amount = if usd > 0.0 && usd < 0.0001 { "<$0.0001".into() } else { format!("${usd:.4}") };
        if priced == count { amount } else { format!("{amount} partial") }
    });
    Some(parts.join(" · "))
}

pub fn step_usage(s: &Step, steps: &[Step]) -> Option<String> {
    let meter = &s.data["meter"];
    if !meter.is_object() { return None; }
    let mut parts = Vec::new();
    if let Some(id) = meter["repair_of"].as_i64() {
        parts.push(format!("Repair of step {id}"));
    } else if let Some(n) = meter["attempt"].as_u64() {
        parts.push(format!("Video #{n}"));
    }
    if let Some(ms) = meter["elapsed_ms"].as_u64() { parts.push(format!("{ms} ms")); }
    if s.data["cached"] == true { parts.push("Result reused".into()); }
    let voice = &s.data["voice"];
    if voice["reused"] == true { parts.push("Voice reused".into()); }
    if voice["made"] == true {
        let chars = voice["spoken"].as_str().unwrap_or("").chars().count();
        parts.push(format!("Fish · {chars} characters · price unavailable"));
    }
    for call in calls(s) {
        let name = call["model"].as_str().unwrap_or("Model");
        let status = if call["failed"] == true { "failed".into() }
            else if call["input"].as_u64().unwrap_or(0) + call["output"].as_u64().unwrap_or(0) == 0 {
                "tokens unavailable".into()
            } else { format!("{} in / {} out",call["input"],call["output"]) };
        parts.push(format!("{name} · {status}"));
    }
    if let Some(own) = usage_summary(std::slice::from_ref(s)) { parts.push(own); }
    if let Some(id) = meter["planner"].as_i64() {
        if meter["shared"] == true {
            parts.push(format!("Shared planning · round {}",meter["round"]));
        } else if let Some(plan) = steps.iter().find(|p| p.id == id && p.tool == "think")
            .and_then(|p| usage_summary(std::slice::from_ref(p))) {
            parts.push(format!("Planning: {plan}"));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn keep_step(s: &Step) -> bool {
    s.tool != "think" || calls(s).next().is_some()
}

/// Keep metered text-only replies expandable as well.
pub fn has_actions(steps: &[Step]) -> bool {
    steps.iter().any(keep_step)
}

/// Distinct tools used, in order, for the icons of the activity row.
pub fn tools_used(steps: &[Step]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in steps.iter().filter(|s| s.tool != "think") {
        if !out.contains(&s.tool) {
            out.push(s.tool.clone());
        }
    }
    out
}

/// "12.4s", "1m 05s".
pub fn format_duration(secs: f32) -> String {
    let secs = secs.max(0.0);
    if secs < 60.0 {
        format!("{secs:.1}s")
    } else {
        let whole = secs as u64;
        format!("{}m {:02}s", whole / 60, whole % 60)
    }
}

/// Title of the step the agent is working on right now.
pub fn current_title(steps: &[Step]) -> Option<&str> {
    let step = steps.iter().rev().find(|s| s.status == StepStatus::Running)?;
    if step.tool == "pusher" || step.title.starts_with("Running ") {
        return Some(if command_name(step) == "photos.create" { "Creating photos" } else { "Working" });
    }
    (!step.title.is_empty()).then_some(step.title.as_str())
}

// -------------------------------------------------------------- snapshot --

/// What is stored with the assistant message so reopening the chat shows the cards.
pub fn snapshot(job: i64, elapsed_secs: f32, steps: &[Step]) -> Value {
    json!({
        "job": job,
        "elapsed": elapsed_secs,
        "steps": steps.iter().filter(|s| keep_step(s)).map(step_json).collect::<Vec<_>>(),
    })
}

pub struct Card {
    pub job: i64,
    pub elapsed: f32,
    pub steps: Vec<Step>,
}

pub fn parse_card(v: &Value) -> Option<Card> {
    Some(Card {
        job: v["job"].as_i64()?,
        elapsed: v["elapsed"].as_f64().unwrap_or(0.0) as f32,
        steps: v["steps"].as_array()?.iter().map(parse_step).collect(),
    })
}

// --------------------------------------------------------------- history --

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// The last 20 non-empty messages as `{role, text}`, oldest first.
pub fn history(messages: &[(bool, String)]) -> Vec<Value> {
    let kept: Vec<&(bool, String)> = messages.iter().filter(|(_, t)| !t.trim().is_empty()).collect();
    let skip = kept.len().saturating_sub(HISTORY_MAX);
    kept.into_iter()
        .skip(skip)
        .map(|(user, t)| json!({ "role": if *user { "user" } else { "assistant" }, "text": clip(t.trim(), HISTORY_TEXT_MAX) }))
        .collect()
}

pub fn clip_message(text: &str) -> String {
    clip(text, MESSAGE_MAX)
}

/// Files the owner attached: absolute paths of existing files, each once, at most 20
/// (what `chat.agent` accepts as `media`).
pub fn media_paths(selected: &[std::path::PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in selected {
        let text = p.to_string_lossy().into_owned();
        if p.is_absolute() && p.is_file() && !out.contains(&text) {
            out.push(text);
        }
    }
    out.truncate(MEDIA_MAX);
    out
}

// -------------------------------------------------------------- markdown --

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(String),
    Bullet(String),
    Heading(String),
    Numbered(String, String),
    Quote(String),
    Code { language: String, text: String },
    Table { align: Vec<Alignment>, rows: Vec<Vec<String>> },
    Literal(String),
}

/// Split only on structural pipes. Keep inline markup for the cell renderer.
fn cells(line: &str) -> Option<Vec<String>> {
    let mut chars = line.trim().chars().peekable();
    let leading = chars.next_if_eq(&'|').is_some();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut code = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.next_if_eq(&'|').is_some() => cell.push('|'),
            '`' => {
                code = !code;
                cell.push(ch);
            }
            '|' if !code => {
                cells.push(cell.trim().to_owned());
                cell.clear();
            }
            _ => cell.push(ch),
        }
    }
    if code || (cells.is_empty() && !leading) {
        return None;
    }
    if !cell.is_empty() {
        cells.push(cell.trim().to_owned());
    }
    (!cells.is_empty()).then_some(cells)
}

fn alignment(cell: &str) -> Option<Alignment> {
    let dashes = cell.strip_prefix(':').unwrap_or(cell);
    let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
    if dashes.is_empty() || !dashes.bytes().all(|b| b == b'-') {
        return None;
    }
    Some(match (cell.starts_with(':'), cell.ends_with(':')) {
        (true, true) => Alignment::Center,
        (_, true) => Alignment::Right,
        _ => Alignment::Left,
    })
}

fn table(lines: &[&str]) -> Option<(Block, usize)> {
    let divider = *lines.get(1)?;
    if !lines[0].contains('|') || !divider.contains('|')
        || !divider.chars().all(|ch| matches!(ch, ':' | '-' | '|') || ch.is_whitespace())
    {
        return None;
    }
    let header = cells(lines[0])?;
    let align = cells(divider)?.iter().map(|cell| alignment(cell)).collect::<Option<Vec<_>>>();
    let mut rows = vec![header];
    let mut consumed = 2;
    while let Some(row) = lines.get(consumed).and_then(|line| cells(line)) {
        rows.push(row);
        consumed += 1;
    }
    // Never truncate extra cells or manufacture missing ones in an incomplete response.
    let block = match align {
        Some(align) if rows.iter().all(|row| row.len() == align.len()) => Block::Table { align, rows },
        _ => Block::Literal(lines[..consumed].join("\n")),
    };
    Some((block, consumed))
}

fn numbered(line: &str) -> Option<Block> {
    let (digits, text) = line.split_once(['.', ')'])?;
    let text = text.strip_prefix(' ')?;
    if !(1..=9).contains(&digits.len()) || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(Block::Numbered(digits.to_owned(), text.trim_start().to_owned()))
}

/// Only a matching fence can end a code block. Don't interpret partial code as markup.
fn fenced(lines: &[&str]) -> Option<(Block, usize)> {
    let line = lines[0].trim();
    let marker = line.chars().next().filter(|ch| matches!(ch, '`' | '~'))?;
    let info = line.trim_start_matches(marker);
    let size = line.len() - info.len();
    if size < 3 || (marker == '`' && info.contains('`')) {
        return None;
    }
    let end = lines.iter().enumerate().skip(1).find(|(_, line)| {
        let line = line.trim();
        line.len() >= size && line.trim_start_matches(marker).is_empty()
    });
    match end {
        Some((index, _)) => Some((Block::Code {
            language: info.trim().to_owned(),
            text: lines[1..index].join("\n"),
        }, index + 1)),
        None => Some((Block::Literal(lines.join("\n")), lines.len())),
    }
}

/// Parse only display markup; the transcript and agent history keep the original source.
pub fn parse_blocks(src: &str) -> Vec<Block> {
    let lines: Vec<_> = src.lines().collect();
    let mut out = Vec::new();
    let mut para = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let t = lines[at].trim();
        let mut count = 1;
        let block = if let Some((block, len)) = fenced(&lines[at..]).or_else(|| table(&lines[at..])) {
            count = len;
            Some(block)
        } else if let Some(rest) = ["- ", "* ", "+ "].iter().find_map(|prefix| t.strip_prefix(prefix)) {
            Some(Block::Bullet(rest.trim().to_owned()))
        } else if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
            Some(Block::Heading(t.trim_start_matches('#').trim().to_owned()))
        } else if t.starts_with('>') {
            let quote: Vec<_> = lines[at..].iter()
                .map_while(|line| line.trim().strip_prefix('>').map(str::trim_start))
                .collect();
            count = quote.len();
            Some(Block::Quote(quote.join("\n")))
        } else {
            numbered(t)
        };
        if block.is_some() || t.is_empty() {
            if !para.is_empty() {
                out.push(Block::Para(para.join(" ")));
                para.clear();
            }
            out.extend(block);
        } else {
            para.push(t);
        }
        at += count;
    }
    if !para.is_empty() {
        out.push(Block::Para(para.join(" ")));
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Code,
    Bold,
    Emphasis,
}

/// Return non-overlapping UTF-8 byte ranges in the displayed text. Unclosed markers,
/// identifiers with underscores, and literal code contents are never reinterpreted.
pub fn parse_inline(src: &str) -> (String, Vec<(std::ops::Range<usize>, Mark)>) {
    let mut out = String::with_capacity(src.len());
    let mut marks = Vec::new();
    let mut rest = src;
    while let Some(open) = rest.find(['`', '*', '_']) {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let (delimiter, mark) = match rest.as_bytes()[0] {
            b'`' => ("`", Mark::Code),
            b'*' if rest.starts_with("**") => ("**", Mark::Bold),
            b'_' if rest.starts_with("__") => ("__", Mark::Bold),
            _ => (&rest[..1], Mark::Emphasis),
        };
        let after = &rest[delimiter.len()..];
        let intraword = delimiter.starts_with('_') && out.ends_with(char::is_alphanumeric);
        if !intraword && let Some((body, tail)) = after.split_once(delimiter)
            && !body.is_empty()
            && (mark == Mark::Code || body.trim() == body)
            && !(delimiter.starts_with('_') && tail.starts_with(char::is_alphanumeric))
        {
            let start = out.len();
            out.push_str(body);
            marks.push((start..out.len(), mark));
            rest = tail;
        } else {
            out.push_str(delimiter);
            rest = after;
        }
    }
    out.push_str(rest);
    (out, marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_goes_to_the_agent_as_existing_absolute_files_at_most_twenty() {
        let dir = std::env::temp_dir().join(format!("pusher-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.png");
        std::fs::write(&a, b"x").unwrap();
        let paths = vec![a.clone(), dir.join("gone.png"), dir.clone(), std::path::PathBuf::from("rel.png"), a.clone()];
        assert_eq!(media_paths(&paths), vec![a.to_string_lossy().into_owned()], "missing, folder, relative and repeated paths are dropped");
        assert!(media_paths(&[]).is_empty());
        let many: Vec<std::path::PathBuf> = (0..25).map(|i| { let p = dir.join(format!("f{i}.png")); std::fs::write(&p, b"x").unwrap(); p }).collect();
        assert_eq!(media_paths(&many).len(), 20);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn step(tool: &str, status: &str, data: Value) -> Step {
        parse_step(&json!({"id": 1, "tool": tool, "title": tool, "status": status, "detail": null, "data": data}))
    }

    fn waiting() -> Step {
        step("pusher", "done", json!({"command": "publish.photos", "pending": {"id": "abc", "summary": "Post 2 photo(s) on @cuenta", "state": "waiting", "expires_at": 2000}}))
    }

    #[test]
    fn a_pending_action_is_read_from_its_step_and_expires_on_its_own_clock() {
        let p = pending(&waiting()).unwrap();
        assert_eq!((p.id.as_str(), p.summary.as_str(), p.state, p.expires_at, p.error.clone()), ("abc", "Post 2 photo(s) on @cuenta", PendingState::Waiting, 2000, None));
        assert!(pending(&step("pusher", "done", json!({"command": "library.list"}))).is_none());
        assert!(pending(&step("pusher", "done", json!({"pending": {"summary": "x", "state": "waiting"}}))).is_none(), "no id, no buttons");
        assert_eq!(shown(&p, 1999), PendingState::Waiting);
        assert_eq!(shown(&p, 2001), PendingState::Expired, "a card left open past its time stops offering the buttons");
        let decided = Pending { state: PendingState::Cancelled, ..p };
        assert_eq!(shown(&decided, 9999), PendingState::Cancelled);
        let odd = pending(&step("pusher", "done", json!({"pending": {"id": "a", "summary": "s", "state": "weird"}}))).unwrap();
        assert_eq!(odd.state, PendingState::Expired, "an unknown state never offers the buttons");
    }

    #[test]
    fn the_daemons_answer_to_a_click_becomes_the_state_the_card_shows() {
        let ok = Ok(json!({"state": "confirmed", "result": {}}));
        assert_eq!(outcome(true, &ok), (PendingState::Confirmed, None));
        assert_eq!(outcome(false, &Ok(json!({"state": "cancelled"}))), (PendingState::Cancelled, None));
        let gone = Err("That confirmation is unknown or has expired. Ask the agent to prepare it again.".to_string());
        assert_eq!(outcome(true, &gone).0, PendingState::Expired);
        assert_eq!(outcome(false, &Err("That confirmation expired. Ask the agent to prepare it again.".into())).0, PendingState::Expired);
        assert_eq!(outcome(true, &Err("That action was already cancelled.".into())).0, PendingState::Cancelled);
        assert_eq!(outcome(false, &Err("That action was already confirmed.".into())).0, PendingState::Confirmed);
        // The action ran and failed: it is decided, and the owner reads why.
        let (state, why) = outcome(true, &Err("No photo address.".into()));
        assert_eq!((state, why.as_deref()), (PendingState::Confirmed, Some("It was confirmed but failed: No photo address.")));
        // The daemon did not answer: nothing was decided, the buttons stay.
        let (state, why) = outcome(true, &Err("connect: refused".into()));
        assert_eq!((state, why.as_deref()), (PendingState::Waiting, Some("Pusher could not be reached (connect: refused). Try again.")));
    }

    #[test]
    fn a_decision_is_written_into_the_step_and_into_the_stored_card() {
        let mut s = waiting();
        decide(&mut s, PendingState::Confirmed, None);
        assert_eq!(pending(&s).unwrap().state, PendingState::Confirmed);
        assert_eq!(s.detail.as_deref(), Some("Confirmed: Post 2 photo(s) on @cuenta"));
        let mut failed = waiting();
        decide(&mut failed, PendingState::Confirmed, Some("It was confirmed but failed: x".into()));
        assert_eq!((failed.status, failed.detail.as_deref()), (StepStatus::Failed, Some("It was confirmed but failed: x")));
        let snap = snapshot(7, 1.0, &[waiting()]);
        let after = decide_card(&snap, 1, PendingState::Cancelled, None);
        let card = parse_card(&after).unwrap();
        assert_eq!(card.job, 7);
        assert_eq!(pending(&card.steps[0]).unwrap().state, PendingState::Cancelled);
        assert_eq!(card.steps[0].detail.as_deref(), Some("Cancelled: Post 2 photo(s) on @cuenta"));
        assert_eq!(decide_card(&snap, 99, PendingState::Cancelled, None), snap, "another step is not touched");
        assert!(!needs_polling(&Run { state: RunState::Done, reply: None, error: None, steps: vec![waiting()] }), "waiting for the owner is not polling");
    }

    #[test]
    fn agent_get_is_parsed_with_defaults_for_missing_parts() {
        let run = parse_run(&json!({
            "state": "done", "reply": " Listo ", "error": null,
            "steps": [{"id": 3, "tool": "create_video", "title": "Circle", "status": "running", "detail": "2/6", "data": {"render_state": "queued"}}]
        }));
        assert_eq!(run.state, RunState::Done);
        assert_eq!(run.reply.as_deref(), Some("Listo"));
        assert_eq!(run.error, None);
        assert_eq!(run.steps.len(), 1);
        assert_eq!((run.steps[0].id, run.steps[0].status, run.steps[0].detail.as_deref()), (3, StepStatus::Running, Some("2/6")));
        let bare = parse_run(&json!({}));
        assert_eq!((bare.state, bare.steps.len(), bare.reply), (RunState::Running, 0, None));
        assert_eq!(parse_run(&json!({"state": "failed", "error": "boom"})).error.as_deref(), Some("boom"));
        assert_eq!(parse_step(&json!({"data": 5})).data, json!({}));
    }

    #[test]
    fn chat_activity_reports_the_render_not_the_completed_enqueue() {
        let video = |state: &str| step("create_video", "done", json!({"render_state": state}));
        assert_eq!(summary(&[video("queued")]), "1 video queued");
        assert_eq!(summary(&[video("checking")]), "Checking 1 video");
        assert_eq!(summary(&[video("rendering")]), "Rendering 1 video");
        assert_eq!(summary(&[video("failed")]), "1 render failed");
        let mut failed = video("failed");
        failed.detail = Some("Render started".to_owned());
        assert_eq!(failure_reason(&failed), None);
        failed.data["render_error"] = json!("Encoder stopped");
        assert_eq!(failure_reason(&failed), Some("Encoder stopped"));
        assert_eq!(summary(&[video("ready"), video("rendering"), video("ready")]),
            "Rendered 2 videos · Rendering 1 video");
        let lost = video("unavailable");
        assert_eq!(render_stage(&lost).label(), "Status unavailable");
        assert!(!steps_pending(&[lost]));
    }

    #[test]
    fn chat_activity_groups_only_identical_failures_and_keeps_confirmations() {
        let model = "No model is assigned to Photos creator. Choose one in Models.";
        let key = "No OpenAI API key is saved. Add it in Models, on the Photos creator row.";
        let error = |command: &str, cause: &str| parse_step(&json!({
            "tool": "pusher", "title": format!("Running {command}"), "status": "failed",
            "detail": format!("{command}: {cause}"), "data": {"command": command, "error": cause}
        }));
        let failure = error("photos.create", model);
        let mut legacy = failure.clone();
        legacy.data = json!({});
        let attempts = [failure.clone(), legacy];
        assert_eq!(summary(&attempts), "1 failed");
        assert_eq!(activity_steps(&attempts).count(), 1);
        assert_eq!(photo_fix(&failure), Some("Choose an image model in Models → Photos creator."));
        assert_eq!(photo_fix(&error("photos.create", key)), Some("Add your OpenAI API key in Models → Photos creator."));
        assert_eq!(photo_fix(&error("photos.create", "unexpected error")), None);
        let running = parse_step(&json!({"tool": "pusher", "title": "Running photos.create", "status": "running"}));
        assert_eq!(current_title(std::slice::from_ref(&running)), Some("Creating photos"));
        assert_eq!(summary(&[running]), "");
        assert_eq!(summary(&[failure, error("photos.create", key), error("still.render", model)]), "3 failed");
        assert_eq!(summary(&[waiting(), waiting()]), "Ran 2 commands");
    }

    #[test]
    fn chat_ux_lookups_stay_in_activity_even_with_paths() {
        for command in ["library.list", "voice.search", "variants.list", "slot.get", "publish.photos_status", "experiment.status"] {
            let lookup = step("pusher", "done", json!({"command":command,"paths":["/m/private.png"]}));
            assert!(result_media(&lookup).is_empty(), "{command}");
        }
    }

    #[test]
    fn chat_ux_folds_only_a_recovered_video_in_the_same_turn() {
        let video = |title, state| step("create_video", "done", json!({"title":title,"render_state":state}));
        let steps = [video("Sky", "failed"), video("Sea","failed"), video("Sky","ready")];
        assert_eq!(activity_steps(&steps).map(|s| &s.data["title"]).collect::<Vec<_>>(), [ "Sea", "Sky" ]);
        assert_eq!(activity_steps(&steps[..2]).count(), 2);
    }

    #[test]
    fn a_generic_command_step_names_its_command_and_its_result_media() {
        let s = step("pusher", "done", json!({"command": "photos.create", "paths": ["/m/a.png", "rel.png", "/m/b.mp4"], "result": {}}));
        assert_eq!((command(&s).as_str(), result_media(&s)), ("photos.create", vec!["/m/a.png".to_owned(), "/m/b.mp4".to_owned()]));
        assert!(is_image("/m/a.PNG") && is_image("/m/a.jpeg") && !is_image("/m/b.mp4"));
        let other = step("schedule", "done", json!({"command": "x", "paths": ["/m/a.png"]}));
        assert_eq!((command(&other).as_str(), result_media(&other).len()), ("", 0));
        assert_eq!(summary(&[s.clone(), s, step("create_video", "done", json!({"render_state": "ready"}))]), "Ran 2 commands · Rendered 1 video");
    }

    #[test]
    fn the_summary_groups_by_tool_and_pluralizes() {
        let steps = vec![
            step("think", "done", json!({})),
            step("create_video", "done", json!({"render_state": "ready"})),
            step("schedule", "done", json!({})),
            step("schedule", "done", json!({})),
            step("generate_variants", "done", json!({"variants": [{"id": 1}, {"id": 2}, {"id": 3}]})),
        ];
        assert_eq!(summary(&steps), "Rendered 1 video · Scheduled 2 posts · Generated 3 variants");
        assert_eq!(summary(&steps[..1]), "", "thinking alone is not an action");
        let mixed = vec![
            step("create_video", "done", json!({"render_state": "ready"})),
            step("create_video", "done", json!({"render_state": "ready"})),
            step("analyze_template", "done", json!({})),
            step("mystery", "done", json!({})),
            step("schedule", "failed", json!({})),
        ];
        assert_eq!(summary(&mixed), "Rendered 2 videos · Analyzed 1 template · Used 1 tool · 1 failed");
        assert_eq!(summary(&[step("create_template", "done", json!({}))]), "Created 1 template");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(format_duration(12.44), "12.4s");
        assert_eq!(format_duration(65.0), "1m 05s");
        assert_eq!(format_duration(-3.0), "0.0s");
    }

    #[test]
    fn render_stage_follows_the_daemon_and_a_failed_step_is_a_failed_render() {
        let stage = |s: &str| render_stage(&step("create_video", "done", json!({"render_state": s})));
        assert_eq!(stage("checking"), RenderStage::Checking);
        assert_eq!(stage("storyboard"), RenderStage::Storyboard);
        assert!(stage("storyboard").finished());
        assert_eq!(stage("queued"), RenderStage::Queued);
        assert_eq!(stage("rendering"), RenderStage::Rendering);
        assert_eq!(stage("ready"), RenderStage::Ready);
        assert_eq!(stage("failed"), RenderStage::Failed);
        assert_eq!(render_stage(&step("create_video", "done", json!({}))), RenderStage::Checking);
        assert_eq!(render_stage(&step("create_video", "failed", json!({"render_state": "queued"}))), RenderStage::Failed);
        assert_eq!(RenderStage::Checking.label(), "Checking composition");
        assert_eq!(RenderStage::Rendering.label(), "Rendering");
    }

    #[test]
    fn polling_continues_while_the_loop_runs_or_a_render_is_pending() {
        let run = |state, stage: &str| Run { state, reply: None, error: None, steps: vec![step("create_video", "done", json!({"render_state": stage}))] };
        assert!(needs_polling(&run(RunState::Running, "ready")));
        assert!(needs_polling(&run(RunState::Done, "rendering")));
        assert!(needs_polling(&run(RunState::Done, "checking")));
        assert!(!needs_polling(&run(RunState::Done, "ready")));
        assert!(!needs_polling(&run(RunState::Failed, "failed")));
        assert!(!needs_polling(&parse_run(&json!({"state": "done"}))));
        assert!(steps_pending(&run(RunState::Done, "queued").steps));
        assert!(!steps_pending(&run(RunState::Done, "ready").steps));
    }

    #[test]
    fn history_keeps_the_last_twenty_oldest_first() {
        let all: Vec<(bool, String)> = (0..30).map(|i| (i % 2 == 0, format!("m{i}"))).collect();
        let h = history(&all);
        assert_eq!(h.len(), 20);
        assert_eq!(h[0], json!({"role": "user", "text": "m10"}));
        assert_eq!(h[19], json!({"role": "assistant", "text": "m29"}));
        assert_eq!(history(&[(true, "  ".into()), (false, " hi ".into())]), vec![json!({"role": "assistant", "text": "hi"})]);
        assert!(history(&[]).is_empty());
        let long = history(&[(true, "x".repeat(5000))]);
        assert_eq!(long[0]["text"].as_str().unwrap().chars().count(), 2000);
        assert_eq!(clip_message(&"é".repeat(5000)).chars().count(), 4000);
    }

    #[test]
    fn metering_survives_snapshots_and_distinguishes_missing_prices_from_zero() {
        let plan = parse_step(&json!({"id":1,"tool":"think","status":"done","meter":{"calls":[
            {"model":"quick","input":12,"output":2,"cache_read":8,"usd":null},
            {"model":"main","input":31,"output":5,"usd":0.014}
        ]}}));
        assert!(has_actions(std::slice::from_ref(&plan)));
        let video = parse_step(&json!({"id":2,"tool":"create_video","status":"done",
            "data":{"voice":{"reused":true}},"meter":{"planner":1,"elapsed_ms":1900,"repair_of":4}}));
        let card = parse_card(&snapshot(7,3.1,&[plan,video])).unwrap();
        let summary = usage_summary(&card.steps).unwrap();
        assert!(summary.contains("50 tokens") && summary.contains("8 cached") && summary.contains("$0.014") && summary.contains("partial"),"{summary}");
        let line = step_usage(&card.steps[1],&card.steps).unwrap();
        assert!(line.contains("Voice reused") && line.contains("Repair") && line.contains("50 tokens"),"{line}");
        let unknown = step("think","done",json!({"meter":{"calls":[{"input":4,"output":2}]}}));
        let text = usage_summary(&[unknown]).unwrap();
        assert!(text.contains("unavailable") && !text.contains('$'));
    }

    #[test]
    fn a_card_snapshot_round_trips_without_the_thinking_steps() {
        let steps = vec![step("think", "done", json!({})), step("create_video", "done", json!({"title": "Circle", "render_state": "ready"}))];
        let card = parse_card(&snapshot(7, 12.5, &steps)).unwrap();
        assert_eq!((card.job, card.elapsed), (7, 12.5));
        assert_eq!(card.steps, steps[1..].to_vec());
        assert!(parse_card(&json!({"steps": []})).is_none());
    }

    #[test]
    fn markdown_separates_tables_from_prose_and_keeps_escaped_pipes() {
        let blocks = parse_blocks("Intro\n| Qué | `A|B` | % |\n|:---|:---:|---:|\n| **Vídeo** | a\\|b | 92 |\nEnd");
        assert_eq!(blocks, vec![
            Block::Para("Intro".into()),
            Block::Table {
                align: vec![Alignment::Left, Alignment::Center, Alignment::Right],
                rows: vec![
                    vec!["Qué".into(), "`A|B`".into(), "%".into()],
                    vec!["**Vídeo**".into(), "a|b".into(), "92".into()],
                ],
            },
            Block::Para("End".into()),
        ]);
        assert!(matches!(parse_blocks("Task | Due\n--- | ---\nPost | Fri").as_slice(),
            [Block::Table { rows, .. }] if rows.len() == 2));
    }

    #[test]
    fn markdown_recognizes_numbered_items_quotes_and_verbatim_code() {
        let blocks = parse_blocks("3. First\n4) Next\n> A note\n> Second line\n```rust\n  **literal**\n- code\n```");
        assert_eq!(blocks, vec![
            Block::Numbered("3".into(), "First".into()),
            Block::Numbered("4".into(), "Next".into()),
            Block::Quote("A note\nSecond line".into()),
            Block::Code { language: "rust".into(), text: "  **literal**\n- code".into() },
        ]);
    }

    #[test]
    fn markdown_emphasis_preserves_byte_ranges_and_identifiers() {
        let (text, marks) = parse_inline("café *mañana* _hoy_ a_b_c `*literal*`");
        assert_eq!(text, "café mañana hoy a_b_c *literal*");
        let runs: Vec<_> = marks.into_iter().map(|(range, mark)| (&text[range], mark)).collect();
        assert_eq!(runs, [("mañana", Mark::Emphasis), ("hoy", Mark::Emphasis), ("*literal*", Mark::Code)]);
    }

    #[test]
    fn markdown_malformed_input_stays_visible_without_interpreting_html() {
        for src in ["a|b\n---|---\nx|y|z", "a|b\n---|:\nx|y", "```rust\n  **still code**\n# Not a title"] {
            assert_eq!(parse_blocks(src), [Block::Literal(src.into())]);
        }
        let plain = "<b>plain</b> [link](file:///etc) *open";
        assert_eq!(parse_inline(plain), (plain.to_owned(), vec![]));
    }

    #[test]
    fn markdown_blocks_and_inline_marks() {
        assert_eq!(
            parse_blocks("Done:\nline two\n\n- one\n* two\n## Next\ntext"),
            vec![
                Block::Para("Done: line two".into()),
                Block::Bullet("one".into()),
                Block::Bullet("two".into()),
                Block::Heading("Next".into()),
                Block::Para("text".into()),
            ]
        );
        let (plain, marks) = parse_inline("Use `render` and **bold** now");
        assert_eq!(plain, "Use render and bold now");
        assert_eq!(marks.len(), 2);
        assert_eq!((&plain[marks[0].0.clone()], marks[0].1), ("render", Mark::Code));
        assert_eq!((&plain[marks[1].0.clone()], marks[1].1), ("bold", Mark::Bold));
        let (open, none) = parse_inline("a ` b ** c");
        assert_eq!(open, "a ` b ** c");
        assert!(none.is_empty());
        assert_eq!(parse_inline("").0, "");
        assert_eq!(parse_inline("`a`**b**").1.len(), 2);
    }

    #[test]
    fn the_current_step_is_the_last_running_one() {
        let steps = vec![step("think", "done", json!({})), parse_step(&json!({"tool": "create_video", "title": "Writing the composition", "status": "running"}))];
        assert_eq!(current_title(&steps), Some("Writing the composition"));
        assert_eq!(current_title(&steps[..1]), None);
    }
}
