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
    Step {
        id: v["id"].as_i64().unwrap_or(0),
        tool: v["tool"].as_str().unwrap_or("").to_owned(),
        title: v["title"].as_str().unwrap_or("").to_owned(),
        status: parse_status(&v["status"]),
        detail: text(&v["detail"]),
        data: if v["data"].is_object() { v["data"].clone() } else { json!({}) },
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
    Checking,
    Queued,
    Rendering,
    Ready,
    Failed,
}

impl RenderStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking composition",
            Self::Queued => "Queued",
            Self::Rendering => "Rendering",
            Self::Ready => "Ready",
            Self::Failed => "Render failed",
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Self::Ready | Self::Failed)
    }
}

/// Stage of a `create_video` step. A failed step (the composition did not
/// pass the check) is a failed render whatever `render_state` says.
pub fn render_stage(step: &Step) -> RenderStage {
    if step.status == StepStatus::Failed {
        return RenderStage::Failed;
    }
    match step.data["render_state"].as_str() {
        Some("queued") => RenderStage::Queued,
        Some("rendering") => RenderStage::Rendering,
        Some("ready") => RenderStage::Ready,
        Some("failed") => RenderStage::Failed,
        _ => RenderStage::Checking,
    }
}

/// Progress fraction 0..=1. The daemon reports no percentage, so while
/// rendering the bar eases towards 95 % with the time spent in the stage
/// (`in_stage` seconds) scaled by the clip length (`duration` seconds).
pub fn stage_progress(stage: RenderStage, in_stage: f32, duration: f32) -> f32 {
    let t = in_stage.max(0.0);
    match stage {
        RenderStage::Checking => 0.04 + 0.08 * (1.0 - (-t / 2.0).exp()),
        RenderStage::Queued => 0.16,
        RenderStage::Rendering => 0.2 + 0.75 * (1.0 - (-t / (duration.max(0.5) * 4.0 + 4.0)).exp()),
        RenderStage::Ready | RenderStage::Failed => 1.0,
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
fn phrase(tool: &str, n: usize) -> Option<String> {
    Some(match tool {
        "create_video" => format!("Rendered {}", plural(n, "video", "videos")),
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
    if s.tool != "pusher" {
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

/// "Rendered 1 video · Scheduled 2 posts · Generated 3 variants": steps grouped
/// by tool in order of first use, failures counted last. Thinking is not an action.
pub fn summary(steps: &[Step]) -> String {
    let mut groups: Vec<(&str, usize)> = Vec::new();
    let (mut other, mut failed) = (0usize, 0usize);
    for s in steps.iter().filter(|s| s.tool != "think") {
        if s.status == StepStatus::Failed {
            failed += 1;
            continue;
        }
        if phrase(&s.tool, 1).is_none() {
            other += 1;
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == s.tool) {
            Some(g) => g.1 += units(s),
            None => groups.push((&s.tool, units(s))),
        }
    }
    let mut parts: Vec<String> = groups.iter().filter_map(|(t, n)| phrase(t, *n)).collect();
    if other > 0 {
        parts.push(format!("Used {}", plural(other, "tool", "tools")));
    }
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    parts.join(" · ")
}

/// Whether the run did anything besides thinking.
pub fn has_actions(steps: &[Step]) -> bool {
    steps.iter().any(|s| s.tool != "think")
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
    steps.iter().rev().find(|s| s.status == StepStatus::Running).map(|s| s.title.as_str()).filter(|t| !t.is_empty())
}

// -------------------------------------------------------------- snapshot --

/// What is stored with the assistant message so reopening the chat shows the cards.
pub fn snapshot(job: i64, elapsed_secs: f32, steps: &[Step]) -> Value {
    json!({
        "job": job,
        "elapsed": elapsed_secs,
        "steps": steps.iter().filter(|s| s.tool != "think").map(step_json).collect::<Vec<_>>(),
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

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(String),
    Bullet(String),
    Heading(String),
}

/// Paragraphs (blank-line separated), `- ` / `* ` bullets and `#` headings.
pub fn parse_blocks(src: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    fn flush(para: &mut Vec<&str>, out: &mut Vec<Block>) {
        if !para.is_empty() {
            out.push(Block::Para(para.join(" ")));
            para.clear();
        }
    }
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() {
            flush(&mut para, &mut out);
        } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            flush(&mut para, &mut out);
            out.push(Block::Bullet(rest.trim().to_owned()));
        } else if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
            flush(&mut para, &mut out);
            out.push(Block::Heading(t.trim_start_matches('#').trim().to_owned()));
        } else {
            para.push(t);
        }
    }
    flush(&mut para, &mut out);
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Code,
    Bold,
}

/// Plain text with `` `code` `` and `**bold**` markers removed, plus the byte
/// ranges they covered. An unclosed marker stays literal.
pub fn parse_inline(src: &str) -> (String, Vec<(std::ops::Range<usize>, Mark)>) {
    let mut out = String::new();
    let mut marks = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        let (open, mark) = match (rest.find('`'), rest.find("**")) {
            (Some(c), Some(b)) if c < b => (c, Mark::Code),
            (Some(c), None) => (c, Mark::Code),
            (_, Some(b)) => (b, Mark::Bold),
            (None, None) => break,
        };
        let skip = if mark == Mark::Code { 1 } else { 2 };
        let after = &rest[open + skip..];
        let close = if mark == Mark::Code { after.find('`') } else { after.find("**") };
        match close.filter(|c| *c > 0) {
            Some(c) => {
                out.push_str(&rest[..open]);
                let start = out.len();
                out.push_str(&after[..c]);
                marks.push((start..out.len(), mark));
                rest = &after[c + skip..];
            }
            None => {
                out.push_str(&rest[..open + skip]);
                rest = after;
            }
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
    fn a_generic_command_step_names_its_command_and_its_result_media() {
        let s = step("pusher", "done", json!({"command": "photos.create", "paths": ["/m/a.png", "rel.png", "/m/b.mp4"], "result": {}}));
        assert_eq!((command(&s).as_str(), result_media(&s)), ("photos.create", vec!["/m/a.png".to_owned(), "/m/b.mp4".to_owned()]));
        assert!(is_image("/m/a.PNG") && is_image("/m/a.jpeg") && !is_image("/m/b.mp4"));
        let other = step("schedule", "done", json!({"command": "x", "paths": ["/m/a.png"]}));
        assert_eq!((command(&other).as_str(), result_media(&other).len()), ("", 0));
        assert_eq!(summary(&[s.clone(), s, step("create_video", "done", json!({}))]), "Ran 2 commands · Rendered 1 video");
    }

    #[test]
    fn the_summary_groups_by_tool_and_pluralizes() {
        let steps = vec![
            step("think", "done", json!({})),
            step("create_video", "done", json!({})),
            step("schedule", "done", json!({})),
            step("schedule", "done", json!({})),
            step("generate_variants", "done", json!({"variants": [{"id": 1}, {"id": 2}, {"id": 3}]})),
        ];
        assert_eq!(summary(&steps), "Rendered 1 video · Scheduled 2 posts · Generated 3 variants");
        assert_eq!(summary(&steps[..1]), "", "thinking alone is not an action");
        let mixed = vec![
            step("create_video", "done", json!({})),
            step("create_video", "done", json!({})),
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
    fn progress_only_moves_forward_through_the_stages() {
        let p = |s, t| stage_progress(s, t, 2.0);
        assert!(p(RenderStage::Checking, 0.0) < p(RenderStage::Queued, 0.0));
        assert!(p(RenderStage::Queued, 0.0) < p(RenderStage::Rendering, 0.0));
        assert!(p(RenderStage::Rendering, 1.0) < p(RenderStage::Rendering, 10.0));
        assert!(p(RenderStage::Rendering, 10_000.0) < 0.96, "never claims to be done before it is");
        assert_eq!(p(RenderStage::Ready, 0.0), 1.0);
        assert_eq!(p(RenderStage::Failed, 0.0), 1.0);
        assert!(p(RenderStage::Rendering, -5.0) >= 0.2);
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
    fn a_card_snapshot_round_trips_without_the_thinking_steps() {
        let steps = vec![step("think", "done", json!({})), step("create_video", "done", json!({"title": "Circle", "render_state": "ready"}))];
        let card = parse_card(&snapshot(7, 12.5, &steps)).unwrap();
        assert_eq!((card.job, card.elapsed), (7, 12.5));
        assert_eq!(card.steps, steps[1..].to_vec());
        assert!(parse_card(&json!({"steps": []})).is_none());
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
