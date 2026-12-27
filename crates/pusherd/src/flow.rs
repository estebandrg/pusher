//! The content flow: analyse a template, write variants from it. Each step is
//! one model request. Commands return a job id at once; the work runs on a
//! thread and the GUI polls `ai.job`, so no request waits minutes on a socket.

use crate::store::{DEFAULT_WORKSPACE, Owned, Store, Template, UsageEntry, Variant, Workspace};
use pusher_core::models::{self, Assignment, ModelError, ModelRunner, Provider, Request, Role, Usage};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub const MAX_VARIANTS: u64 = 10;
const MAX_NAME: usize = 120;
const MAX_NOTES: usize = 4_000;
const MAX_MEDIA: usize = 50;

pub(crate) type Shared = Arc<Mutex<Store>>;

/// The owner's stated rules. One list, used by every way of taking a slot.
pub(crate) const RULES: [pusher_core::slots::Rule; 1] = [pusher_core::slots::Rule::NeverSameHourTwiceInRow];

static DATA_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

pub(crate) fn data_dir() -> Result<std::path::PathBuf, String> {
    DATA_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| "The data directory is not set.".into())
}

/// Where `oauth/<id>.json` lives. Set once by the daemon at start.
pub fn set_data_dir(dir: std::path::PathBuf) {
    *DATA_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

static HF_CLI: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// The pinned HyperFrames CLI the agent checks compositions with. Set once by the daemon at start.
pub fn set_hyperframes_cli(cli: std::path::PathBuf) {
    *HF_CLI.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::path::absolute(&cli).unwrap_or(cli));
}

pub(crate) fn hyperframes_cli() -> Result<std::path::PathBuf, String> {
    HF_CLI.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| "The HyperFrames CLI path is not set.".into())
}

pub(crate) fn oauth_file(id: i64) -> Result<std::path::PathBuf, String> {
    let dir = DATA_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("The data directory is not set.")?;
    Ok(dir.join("oauth").join(format!("{id}.json")))
}

/// The folder of a private file: created owner-only, and tightened to owner-only when it already existed wider.
fn private_dir(dir: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| e.to_string())?;
    let mode = std::fs::metadata(dir).map_err(|e| e.to_string())?.permissions().mode();
    if mode & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("Could not make {} owner-only: {e}", dir.display()))?;
    }
    Ok(())
}

/// Write credentials with owner-only permissions, never world-readable even briefly.
pub(crate) fn write_private(path: &std::path::Path, body: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().ok_or("bad path")?;
    private_dir(dir)?;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(body.as_bytes()).and_then(|()| f.sync_all()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Where a workspace keeps its files: its own root, or the data directory
/// for the default workspace (the paths it had before workspaces).
pub(crate) fn workspace_root(w: &Workspace) -> Result<std::path::PathBuf, String> {
    match &w.root {
        Some(r) => Ok(r.into()),
        None => data_dir(),
    }
}

fn workspace_json(st: &Store, w: &Workspace) -> Result<Value, String> {
    let root = workspace_root(w)?;
    let accounts: Vec<i64> = st.linked_accounts(w.id).map_err(|e| e.to_string())?.iter().map(|a| a.id).collect();
    Ok(json!({"id": w.id, "name": w.name, "root": root, "media_dir": root.join("media"), "default": w.id == DEFAULT_WORKSPACE,
              "accounts": accounts, "created_at": w.created_at}))
}

/// Make the folders a workspace keeps its files in.
fn make_workspace_dirs(root: &std::path::Path) -> Result<(), String> {
    for sub in ["media", "projects", "renders"] {
        std::fs::create_dir_all(root.join(sub)).map_err(|e| format!("Could not create {}: {e}", root.join(sub).display()))?;
    }
    Ok(())
}

/// Commands whose rows belong to a workspace. They take an optional
/// `workspace`; without it they mean the default workspace.
const SCOPED: [&str; 61] = [
    "sound.create", "music.create", "music.generate",
    "youtube.search", "youtube.import", "footage.analyze", "catalog.search", "catalog.fetch", "openverse.search", "openverse.import",
    "models.test", "template.create", "template.list", "template.get", "template.analyze", "variants.generate", "variants.list",
    "variant.set_status", "variant.schedule", "variant.unschedule", "ai.job", "account.add", "account.list", "board.get",
    "slots.overview", "slot.set_auto_publish", "slot.publish", "publish.status", "chat.plan", "chat.agent", "metrics.post", "metrics.overview",
    "campaign.create", "campaign.list", "campaign.get", "campaign.update", "campaign.pause", "campaign.resume", "campaign.remove", "campaign.preview",
    "experiment.create", "experiment.preview", "experiment.list", "experiment.get", "experiment.cancel", "experiment.promote",
    "library.list", "library.create_folder", "library.rename", "library.move", "library.delete", "library.trash_list", "library.restore", "library.empty_trash",
    "photos.create", "publish.photos", "publish.photos_status", "variant.get", "variant.set_audio", "variant.voiceover", "metrics.export",
];
const SCOPED_PLANS: [&str; 6] = ["agent.stop", "plan.get", "plan.accept", "agent.get", "agent.confirm", "agent.cancel"];

/// Take `workspace` out of a request, checking it exists.
pub(crate) fn take_workspace(store: &Mutex<Store>, o: &mut serde_json::Map<String, Value>) -> Result<Option<i64>, String> {
    match o.remove("workspace") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let id = v.as_i64().ok_or("workspace must be an integer")?;
            lock(store).get_workspace(id).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
            Ok(Some(id))
        }
    }
}

/// `missing` unless `id` is a row of this workspace: another workspace's row
/// answers exactly like one that does not exist.
pub(crate) fn mine(store: &Mutex<Store>, ws: i64, kind: Owned, id: i64, missing: &str) -> Result<(), String> {
    if lock(store).owns(ws, kind, id).map_err(|e| e.to_string())? { Ok(()) } else { Err(missing.to_owned()) }
}

fn account_json(a: &crate::store::Account) -> Value {
    // Whether credentials exist, never what they are.
    let has = oauth_file(a.id).map(|p| p.is_file()).unwrap_or(false);
    let now = crate::scheduler::unix_now();
    json!({"id": a.id, "handle": a.handle, "network": a.network, "note": a.note, "hue": a.hue, "auth_state": a.auth_state, "has_credentials": has,
           "display_name": a.display_name, "avatar_url": a.avatar_url, "followers": a.followers, "following": a.following, "likes": a.likes, "videos": a.videos,
           "scopes": a.scopes, "metrics_scope": crate::net::can_measure(a), "linked_at": a.linked_at, "stats_at": a.stats_at,
           "relink_soon": a.auth_state == "linked" && crate::tiktok::relink_soon(a.id, now),
           "link_error": crate::tiktok::last_error(a.id),
           "readiness": crate::net::readiness(a)})
}

/// Like `write_private`, for raw bytes (a video chunk on its way out).
pub(crate) fn write_private_bytes(path: &std::path::Path, body: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().ok_or("bad path")?;
    private_dir(dir)?;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map_err(|e| e.to_string())?;
    f.write_all(body).and_then(|()| f.sync_all()).map_err(|e| e.to_string())
}

/// Apply `public_base_url` / `public_port` of a request to the saved keys (`null` clears one). The base is an https
/// origin (with an optional path), and it needs the local port the owner's tunnel or host forwards to.
fn set_public(keys: &mut Value, o: &serde_json::Map<String, Value>) -> Result<(), String> {
    let mut next = keys.clone();
    if let Some(v) = o.get("public_base_url") {
        if v.is_null() {
            next.as_object_mut().map(|m| m.remove("public_base_url"));
        } else {
            let r = v.as_str().ok_or("public_base_url must be a string")?.trim().trim_end_matches('/');
            let host = r.strip_prefix("https://").unwrap_or("").split('/').next().unwrap_or("");
            if host.is_empty() || host.contains('@') || r.len() > 300 || r.chars().any(|c| c.is_control() || c.is_whitespace()) || r.contains('#') || r.contains('?') {
                return Err("public_base_url must be an https address (for example https://clips.example.com), without a query or fragment.".into());
            }
            next["public_base_url"] = json!(r);
        }
    }
    if let Some(v) = o.get("public_port") {
        if v.is_null() {
            next.as_object_mut().map(|m| m.remove("public_port"));
        } else {
            let p = v.as_u64().filter(|p| (1..=65535).contains(p)).ok_or("public_port must be a port number (1-65535).")?;
            next["public_port"] = json!(p);
        }
    }
    if next.get("public_base_url").is_some() != next.get("public_port").is_some() {
        return Err("public_base_url and public_port go together: the https address and the local port your tunnel or host forwards to.".into());
    }
    *keys = next;
    Ok(())
}

/// The redirect registered in the Meta app: an https address, one line.
fn redirect_uri(v: &Value) -> Result<String, String> {
    let r = v.as_str().ok_or("redirect_uri must be a string")?.trim();
    if !r.starts_with("https://") || r.len() > 300 || r.chars().any(|c| c.is_control() || c.is_whitespace()) || r.contains('#') || r.contains('?') {
        return Err("redirect_uri must be the https address registered in your Meta app, without a query or fragment.".into());
    }
    Ok(r.to_owned())
}

fn short_secret(o: &serde_json::Map<String, Value>, k: &str) -> Result<String, String> {
    let v = o.get(k).and_then(Value::as_str).ok_or_else(|| format!("{k} must be a string"))?.trim();
    if v.is_empty() || v.chars().count() > 200 || v.chars().any(char::is_control) {
        return Err(format!("{k} must be 1-200 characters on one line."));
    }
    Ok(v.to_owned())
}
pub(crate) type Runner = Arc<dyn ModelRunner>;

pub(crate) fn lock(s: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- schemas --

pub fn analysis_schema() -> Value {
    json!({
        "type": "object",
        "required": ["summary", "structure", "style", "rules", "assumptions"],
        "properties": {
            "summary": {"type": "string", "minLength": 1, "maxLength": 600},
            "style": {"type": "string", "minLength": 1},
            "pacing": {"type": "string"},
            "audio": {"type": "string"},
            "structure": {"type": "array", "minItems": 1, "maxItems": 12, "items": {
                "type": "object", "required": ["beat", "description"],
                "properties": {"beat": {"type": "string"}, "seconds": {"type": "number"}, "description": {"type": "string"}}
            }},
            "rules": {"type": "array", "items": {"type": "string"}},
            "assumptions": {"type": "array", "items": {"type": "string"}}
        }
    })
}

pub fn variants_schema() -> Value {
    json!({
        "type": "object",
        "required": ["variants"],
        "properties": {"variants": {"type": "array", "minItems": 1, "maxItems": MAX_VARIANTS, "items": {
            "type": "object", "required": ["title", "hook", "beats"],
            "properties": {
                "title": {"type": "string", "minLength": 1, "maxLength": 120},
                "hook": {"type": "string", "minLength": 1},
                "beats": {"type": "array", "minItems": 1, "items": {"type": "string"}},
                "caption": {"type": "string"},
                "media": {"type": "array", "items": {"type": "string"}}
            }
        }}}
    })
}

// ---------------------------------------------------------------- prompts --

fn file_kind(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mov" | "webm" | "m4v" => "video",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" => "image",
        "mp3" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "flac" => "audio",
        _ => "file",
    }
}

fn media_lines(media: &[String]) -> String {
    if media.is_empty() {
        return "(none)".into();
    }
    media.iter().map(|m| format!("- {} ({})", m.rsplit('/').next().unwrap_or(m), file_kind(m))).collect::<Vec<_>>().join("\n")
}

pub fn analyze_prompt(t: &Template) -> String {
    format!(
        "You analyse a template for short vertical videos (9:16) used by a social marketing tool.\n\
         A template defines the guidelines and style that new videos should follow.\n\n\
         Template name: {name}\nOwner's notes:\n{notes}\n\nReference files (you cannot open them; judge only by name and kind):\n{media}\n\n\
         Describe the template so another model can write similar videos. Be concrete about the structure \
         (beats with approximate seconds), the style, the pacing and the audio. List the rules a new video must respect. \
         Because you cannot see the files, put everything you are inferring rather than knowing in \"assumptions\".",
        name = t.name,
        notes = if t.notes.trim().is_empty() { "(none)" } else { t.notes.trim() },
        media = media_lines(&t.media),
    )
}

pub fn variants_prompt(t: &Template, analysis: &Value, count: u64, learned: Option<&str>) -> String {
    let learned = learned.map(|b| format!("{b}\n\n")).unwrap_or_default();
    format!(
        "You write variants of short vertical videos for a social marketing tool.\n\n\
         Template: {name}\nAnalysis (follow its structure, style and rules):\n{analysis}\n\n\
         Media you may use (use ONLY these exact file names in \"media\"):\n{media}\n\n{learned}\
         Write exactly {count} variants. Each must differ from the others in hook and structure, so the same content is not \
         posted twice on one account. For each: a short title, the opening hook, the beats in order, an optional caption, \
         and the media it uses.",
        name = t.name,
        analysis = analysis,
        media = media_lines(&t.media),
        learned = learned,
    )
}

// -------------------------------------------------------------- execution --

pub(crate) fn assignment_for(store: &Mutex<Store>, role: Role) -> Result<Assignment, String> {
    lock(store)
        .assignments()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|a| a.role == role)
        .ok_or_else(|| format!("No model is assigned to {}. Choose one in Models.", role.label()))
}

/// Run one request for `role`, record what it used (also when it fails).
pub(crate) fn run_recorded(
    store: &Mutex<Store>,
    runner: &dyn ModelRunner,
    a: &Assignment,
    role_name: &str,
    prompt: &str,
    schema: &Value,
    ref_kind: &str,
    ref_id: Option<i64>,
    now: i64,
) -> Result<Value, ModelError> {
    let request = Request::new(a.provider, &a.model, prompt, Some(schema.clone())).map_err(ModelError::Failed)?;
    let result = runner.run(&request);
    let (usage, error) = match &result {
        Ok(reply) => (reply.usage.clone(), None),
        Err(e) => (Usage::default(), Some(e.to_string())),
    };
    let _ = lock(store).record_usage(&UsageEntry {
        at: now,
        role: role_name,
        provider: a.provider.as_str(),
        model: &a.model,
        ref_kind: Some(ref_kind),
        ref_id,
        usage: &usage,
        error: error.as_deref(),
    });
    result.map(|r| r.value)
}

pub fn run_analysis(store: &Mutex<Store>, runner: &dyn ModelRunner, template_id: i64, job: i64, now: impl Fn() -> i64) {
    let outcome = (|| -> Result<Value, String> {
        let t = lock(store).get_template(template_id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
        let a = assignment_for(store, Role::TemplateAnalyst)?;
        run_recorded(store, runner, &a, a.role.as_str(), &analyze_prompt(&t), &analysis_schema(), "template", Some(template_id), now()).map_err(|e| e.to_string())
    })();
    let s = lock(store);
    match outcome {
        Ok(analysis) => {
            let _ = s.set_template_state(template_id, "analyzed", Some(&analysis), None, now());
            let _ = s.set_ai_job(job, "done", None, now());
        }
        Err(why) => {
            let _ = s.set_template_state(template_id, "failed", None, Some(&why), now());
            let _ = s.set_ai_job(job, "failed", Some(&why), now());
        }
    }
}

/// `winners` is an optional reference block (from `experiment.promote`) added to what the writer is told.
pub fn run_variants(store: &Mutex<Store>, runner: &dyn ModelRunner, template_id: i64, count: u64, winners: Option<&str>, job: i64, now: impl Fn() -> i64) {
    let outcome = (|| -> Result<usize, String> {
        let t = lock(store).get_template(template_id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
        let analysis = t.analysis.clone().ok_or("Analyse the template first.")?;
        let a = assignment_for(store, Role::VariantWriter)?;
        let learned = {
            let s = lock(store);
            s.template_workspace(template_id).ok().flatten().and_then(|ws| crate::metrics::what_worked(&s, ws))
        };
        let learned = match (learned, winners) {
            (Some(l), Some(w)) => Some(format!("{l}\n\n{w}")),
            (l, w) => l.or_else(|| w.map(str::to_owned)),
        };
        let value = run_recorded(store, runner, &a, a.role.as_str(), &variants_prompt(&t, &analysis, count, learned.as_deref()), &variants_schema(), "template", Some(template_id), now())
            .map_err(|e| e.to_string())?;
        let items: Vec<(String, Value)> = value["variants"]
            .as_array()
            .into_iter()
            .flatten()
            .take(count as usize)
            .map(|v| {
                let mut brief = v.clone();
                // Only the template's own media may be used; invented paths are dropped.
                let allowed: Vec<Value> = v["media"].as_array().into_iter().flatten()
                    .filter_map(Value::as_str)
                    .filter_map(|name| t.media.iter().find(|m| m.rsplit('/').next() == Some(name) || m.as_str() == name))
                    .map(|m| json!(m)).collect();
                brief["media"] = Value::Array(allowed);
                (v["title"].as_str().unwrap_or("Untitled").trim().to_owned(), brief)
            })
            .collect();
        let n = items.len();
        lock(store).add_variants_from_job(template_id, &items, now(), Some(job)).map_err(|e| e.to_string())?;
        Ok(n)
    })();
    let s = lock(store);
    match outcome {
        Ok(_) => {
            let _ = s.set_ai_job(job, "done", None, now());
        }
        Err(why) => {
            let _ = s.set_ai_job(job, "failed", Some(&why), now());
        }
    }
}

pub fn run_model_test(store: &Mutex<Store>, runner: &dyn ModelRunner, a: &Assignment, job: i64, now: impl Fn() -> i64) {
    let schema = json!({"type": "object", "required": ["ok"], "properties": {"ok": {"type": "boolean"}}});
    let result = run_recorded(store, runner, a, "connection_test", "Reply with ok set to true.", &schema, "test", None, now());
    let s = lock(store);
    let _ = match result {
        Ok(v) if v["ok"] == json!(true) => s.set_ai_job(job, "done", None, now()),
        Ok(_) => s.set_ai_job(job, "failed", Some("The model answered, but not as asked."), now()),
        Err(e) => s.set_ai_job(job, "failed", Some(&e.to_string()), now()),
    };
}

// --------------------------------------------------------------- commands --

pub(crate) fn text<'a>(o: &'a serde_json::Map<String, Value>, k: &str) -> Result<&'a str, String> {
    o.get(k).and_then(Value::as_str).ok_or_else(|| format!("{k} must be a string"))
}
/// An optional true/false: absent or null is `default`, any other type is an error naming the field.
pub(crate) fn opt_flag(o: &serde_json::Map<String, Value>, k: &str, default: bool) -> Result<bool, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| format!("{k} must be true or false")),
    }
}
/// An optional text: absent or null is empty, any other type is an error naming the field.
pub(crate) fn opt_text<'a>(o: &'a serde_json::Map<String, Value>, k: &str) -> Result<&'a str, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(""),
        Some(v) => v.as_str().ok_or_else(|| format!("{k} must be a string")),
    }
}
/// A list of absolute media paths, each a string (none dropped silently).
fn media_paths(o: &serde_json::Map<String, Value>) -> Result<Vec<String>, String> {
    let list: Vec<String> = match o.get("media") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.iter().map(|v| v.as_str().map(str::to_owned).ok_or("media must be a list of absolute paths (text).")).collect::<Result<_, _>>()?,
        Some(_) => return Err("media must be a list of absolute paths.".into()),
    };
    if list.len() > MAX_MEDIA || list.iter().any(|m| !m.starts_with('/') || m.len() > 1024 || m.chars().any(char::is_control)) {
        return Err(format!("Media must be at most {MAX_MEDIA} absolute paths."));
    }
    Ok(list)
}
pub(crate) fn int(o: &serde_json::Map<String, Value>, k: &str) -> Result<i64, String> {
    o.get(k).and_then(Value::as_i64).ok_or_else(|| format!("{k} must be an integer"))
}
pub(crate) fn slot_bounds(o: &serde_json::Map<String, Value>) -> Result<(Option<i64>, Option<i64>), String> {
    only(o, &["from", "to"])?;
    let bound = |key| o.get(key).map(|_| int(o, key)).transpose();
    Ok((bound("from")?, bound("to")?))
}

pub(crate) fn only<'a>(o: &'a serde_json::Map<String, Value>, allowed: &[&str]) -> Result<&'a serde_json::Map<String, Value>, String> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("unknown field {k:?}")),
        None => Ok(o),
    }
}

/// The owner's consent to post a slot automatically, validated and normalised
/// (all six keys present). Same limits as `slot.publish`.
pub(crate) fn parse_auto_publish(v: &Value) -> Result<Value, String> {
    let o = only(v.as_object().ok_or("auto_publish must be an object")?, &["privacy_level", "caption", "disable_comment", "disable_duet", "disable_stitch", "ai_label", "mode"])?;
    let mode = crate::publish::PostMode::from_args(o)?;
    let privacy = privacy_of(o, mode)?;
    if !pusher_core::tiktok::PRIVACY_LEVELS.contains(&privacy) {
        return Err("Choose who can see the post.".into());
    }
    let caption = match o.get("caption") {
        None | Some(Value::Null) => "",
        Some(c) => c.as_str().ok_or("caption must be a string")?,
    };
    if caption.encode_utf16().count() > pusher_core::tiktok::MAX_CAPTION_UTF16 {
        return Err(format!("The caption is longer than {} characters.", pusher_core::tiktok::MAX_CAPTION_UTF16));
    }
    let flag = |k: &str, d: bool| match o.get(k) {
        None | Some(Value::Null) => Ok(d),
        Some(x) => x.as_bool().ok_or_else(|| format!("{k} must be true or false")),
    };
    let mut out = json!({"privacy_level": privacy, "caption": caption, "disable_comment": flag("disable_comment", false)?, "disable_duet": flag("disable_duet", false)?,
              "disable_stitch": flag("disable_stitch", false)?, "ai_label": flag("ai_label", true)?});
    if mode == crate::publish::PostMode::Draft {
        out["mode"] = json!("draft"); // a direct post stays exactly as it was stored before drafts existed
    }
    Ok(out)
}

/// `privacy_level` of a publish request. A draft carries none (the owner chooses in the app), so it is optional there.
pub(crate) fn privacy_of<'a>(o: &'a serde_json::Map<String, Value>, mode: crate::publish::PostMode) -> Result<&'a str, String> {
    if mode == crate::publish::PostMode::Draft && !o.contains_key("privacy_level") {
        return Ok("SELF_ONLY");
    }
    text(o, "privacy_level")
}

/// The mode stored with an auto-published slot.
pub(crate) fn post_mode(auto: &Value) -> crate::publish::PostMode {
    crate::publish::PostMode::parse(auto["mode"].as_str()).unwrap_or(crate::publish::PostMode::Direct)
}

/// The post options stored with an auto-published slot (validated when stored).
pub(crate) fn post_options(auto: &Value) -> pusher_core::tiktok::PostOptions {
    let flag = |k: &str, d: bool| auto[k].as_bool().unwrap_or(d);
    pusher_core::tiktok::PostOptions {
        privacy_level: auto["privacy_level"].as_str().unwrap_or("SELF_ONLY").to_owned(),
        caption: auto["caption"].as_str().unwrap_or("").to_owned(),
        disable_comment: flag("disable_comment", false),
        disable_duet: flag("disable_duet", false),
        disable_stitch: flag("disable_stitch", false),
        ai_label: flag("ai_label", true),
    }
}

/// Compose a variant's video project and take a slot for it, under the owner's
/// rules. The one path for `variant.schedule` and for accepting a plan.
pub(crate) fn schedule_variant(store: &Shared, ws: i64, id: i64, account_id: i64, at: i64, local_hour: u8, auto: Option<Value>, now: i64) -> Result<Value, String> {
    if at < now - 60 {
        return Err("Pick a time in the future.".into());
    }
    let (variant, template, account, root) = {
        let st = lock(store);
        let v = st.get_variant(id).map_err(|e| e.to_string())?.filter(|_| st.owns(ws, Owned::Variant, id).unwrap_or(false)).ok_or("There is no such variant.")?;
        let t = st.get_template(v.template_id).map_err(|e| e.to_string())?.ok_or("The variant's template is gone.")?;
        if t.kind == "photo" {
            return Err("A photo variant is an image, not a video: render it with still.render and publish the photos.".into());
        }
        let a = st.get_account(account_id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
        if !st.is_linked(ws, a.id).map_err(|e| e.to_string())? {
            return Err(format!("{} is not linked to this workspace.", a.handle));
        }
        let w = st.get_workspace(ws).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
        let root = workspace_root(&w)?;
        // Before anything is composed: the live slot's project must not be rebuilt under it.
        crate::repeat::refuse(&st, a.id, &root.join("projects").join(format!("variant-{id}")), None, None)?;
        // The one caller that takes the variant composes it; anyone else is refused here.
        st.reserve_variant(id)?;
        (v, t, a, root)
    };
    // Whatever happens next, the reservation is given back unless a slot took the variant.
    struct Reservation<'a>(&'a Shared, i64, bool);
    impl Drop for Reservation<'_> {
        fn drop(&mut self) {
            if !self.2 {
                let _ = lock(self.0).release_variant(self.1);
            }
        }
    }
    let mut reservation = Reservation(store, id, false);
    let pick = |key: &str| variant.brief[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
    let mut media: Vec<std::path::PathBuf> = pick("media").into_iter().map(Into::into).collect();
    if media.is_empty() {
        media = template.media.iter().map(std::path::PathBuf::from).collect(); // the model picked none: use the template's own
    }
    let dir = root;
    // A variant with audio settings gets voice, music, effects and captions; one without renders as it always did.
    let audio_plan = match &variant.audio {
        Some(settings) => Some(crate::variant_audio::plan_for(&crate::still::workspace_dirs(store, ws)?.0, settings)?),
        None => None,
    };
    let (project, plan) = crate::compose::build_project_with_audio(&dir.join("projects"), id, variant.brief["hook"].as_str().unwrap_or(""), &pick("beats"), &media, audio_plan.as_ref(), &crate::compose::probe)?;
    if let Err(e) = std::fs::create_dir_all(dir.join("renders")) {
        let _ = std::fs::remove_dir_all(&project);
        return Err(e.to_string());
    }
    let new = pusher_core::slots::NewSlot { account: account.handle.clone(), at, local_hour, title: variant.title.clone(), project_dir: project.clone(), output: dir.join("renders").join(format!("variant-{id}-{at}.mp4")) };
    let outcome = (|| -> Result<i64, String> {
        new.validate()?;
        let st = lock(store);
        let existing = st.list_slots().map_err(|e| e.to_string())?;
        pusher_core::slots::check_rules(&RULES, &existing, &new).map_err(|v| format!("rule {}: {}", v.rule.name(), v.message))?;
        let slot = st.add_slot(ws, &new).map_err(|e| e.to_string())?;
        let linked = (|| {
            st.set_slot_account(slot, account.id)?;
            if let Some(a) = &auto {
                st.set_slot_auto_publish(slot, Some(a))?;
            }
            st.link_variant_slot(id, slot)
        })();
        if let Err(e) = linked {
            let _ = st.transition_slot(slot, pusher_core::slots::SlotState::Cancelled, Some("The variant could not be linked."));
            return Err(e);
        }
        Ok(slot)
    })();
    match outcome {
        Ok(slot) => {
            reservation.2 = true;
            Ok(json!({"slot_id": slot, "seconds": plan.total, "account": account.handle}))
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&project);
            Err(e)
        }
    }
}

/// Start the job that writes `count` variants of a template; returns the job id. Refused, with the
/// reason and nothing created, when there is no Variant writer or the template has no analysis.
pub(crate) fn start_variants(store: &Shared, runner: &Runner, ws: i64, id: i64, count: u64, now: i64) -> Result<i64, String> {
    start_variants_with(store, runner, ws, id, count, None, now)
}

/// `start_variants` with a reference block of winners the writer is shown (see `experiment.promote`).
pub(crate) fn start_variants_with(store: &Shared, runner: &Runner, ws: i64, id: i64, count: u64, winners: Option<String>, now: i64) -> Result<i64, String> {
    if lock(store).get_template(id).map_err(|e| e.to_string())?.is_some_and(|t| t.kind == "photo") {
        return Err("This is a photo template; write its variants with photo_variants.generate.".into());
    }
    let a = assignment_for(store, Role::VariantWriter)?;
    let job = {
        let s = lock(store);
        let t = s.get_template(id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
        if t.analysis.is_none() {
            return Err("Analyse the template first.".into());
        }
        let job = s.create_ai_job(ws, "generate_variants", Some(id), now).map_err(|e| e.to_string())?;
        let _ = s.describe_ai_job(job, a.role.as_str(), a.provider.as_str(), &a.model, &format!("Writing {count} variant(s) of “{}”", t.name));
        s.set_ai_job(job, "running", None, now).map_err(|e| e.to_string())?;
        job
    };
    let (store, runner) = (store.clone(), runner.clone());
    spawn(move || run_variants(&store, runner.as_ref(), id, count, winners.as_deref(), job, crate::scheduler::unix_now));
    Ok(job)
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// The latest publish attempt as rows show it. `mode` is `direct` or `draft` (sent to the TikTok inbox).
fn publish_json(p: &crate::store::Publish) -> Value {
    json!({"status": p.status, "error": p.error, "retry": p.retry, "privacy": p.privacy, "mode": p.mode})
}

/// A variant as the app and the agent see it: where it is in its slot and in TikTok, its metrics and its audio settings.
pub(crate) fn variant_row(st: &Store, v: &Variant) -> Value {
    let slot = v.slot_id.and_then(|id| st.get_slot(id).ok().flatten());
    let publish = v.slot_id.and_then(|id| st.latest_publish(id).ok().flatten());
    json!({"id": v.id, "template_id": v.template_id, "title": v.title, "brief": v.brief, "status": v.status, "slot_id": v.slot_id,
           "slot": slot.map(|s| json!({"state": s.state.as_str(), "at": s.at, "account": s.account, "reason": s.reason, "output_exists": s.output.is_file()})),
           "publish": publish.map(|p| publish_json(&p)),
           "metrics": crate::metrics::row_metrics(st, v.slot_id),
           "audio": v.audio})
}

fn template_json(t: &Template) -> Value {
    json!({"id": t.id, "name": t.name, "notes": t.notes, "media": t.media, "status": t.status,
           "analysis": t.analysis, "error": t.error, "created_at": t.created_at, "kind": t.kind,
           "photo": t.layout.as_ref().map(|l| json!({"count": l["count"], "folder": l["folder"], "width": l["width"], "height": l["height"]}))})
}

fn spawn<F: FnOnce() + Send + 'static>(f: F) {
    crate::stop::spawn(f);
}

/// Every command this module answers (the still and network modules list their own).
pub(crate) const OURS: [&str; 93] = [
    "sound.create", "music.create", "music.generate",
    "youtube.search", "youtube.import", "footage.analyze", "catalog.search", "catalog.fetch", "openverse.search", "openverse.import",
    "agent.stop",
    "workspace.list", "workspace.create", "workspace.get", "workspace.rename", "workspace.remove", "workspace.link_account", "workspace.unlink_account",
    "models.get", "models.set", "models.test", "models.suggest", "template.create", "template.list", "template.get",
    "template.analyze", "variants.generate", "variants.list", "variant.set_status", "usage.summary", "ai.job",
    "account.add", "account.list", "account.update", "account.remove", "account.set_oauth", "account.clear_oauth", "board.get", "usage.daily",
    "account.link_start", "account.link_status", "account.link_cancel", "account.unlink", "account.refresh_profile",
    "account.creator_info", "variant.schedule", "variant.unschedule", "slot.publish", "publish.status",
    "slots.overview", "slot.set_auto_publish", "chat.plan", "plan.get", "plan.accept", "chat.agent", "agent.get", "metrics.post", "metrics.overview",
    "campaign.create", "campaign.list", "campaign.get", "campaign.update", "campaign.pause", "campaign.resume", "campaign.remove", "campaign.preview",
    "experiment.create", "experiment.preview", "experiment.list", "experiment.get", "experiment.cancel", "experiment.promote",
"library.list", "library.create_folder", "library.rename", "library.move", "library.delete", "library.trash_list", "library.restore", "library.empty_trash",
"photos.create", "publish.photos", "publish.photos_status", "agent.confirm", "agent.cancel",
"variant.get", "variant.set_audio", "variant.voiceover", "metrics.export", "storage.summary", "storage.cleanup", "automation.get", "automation.set",
];

/// A `publish.photos` request, every field read with its type checked (a wrong one is an error naming it).
pub(crate) struct PhotoRequest {
    pub account: i64,
    pub paths: Vec<std::path::PathBuf>,
    pub title: String,
    pub description: String,
    pub privacy: String,
    pub cover: usize,
    pub consent: crate::tiktok_photo::Consent,
}

pub(crate) fn photo_request(store: &Shared, ws: i64, o: &serde_json::Map<String, Value>) -> Result<PhotoRequest, String> {
    only(o, &["account_id", "photos", "title", "description", "privacy_level", "cover_index", "disable_comment", "auto_add_music", "brand_content_toggle", "brand_organic_toggle", "ai_label"])?;
    let account = int(o, "account_id")?;
    if !lock(store).is_linked(ws, account).map_err(|e| e.to_string())? {
        return Err("There is no such account.".into());
    }
    let rels: Vec<&str> = o.get("photos").and_then(Value::as_array).ok_or("photos must be a list of library photo paths")?
        .iter().map(|v| v.as_str().ok_or("photos must be a list of library photo paths")).collect::<Result<_, _>>()?;
    let (library, _) = crate::still::workspace_dirs(store, ws)?;
    let paths = rels.iter().map(|r| crate::still::library_photo(&library, r)).collect::<Result<Vec<_>, _>>()?;
    let consent = crate::tiktok_photo::Consent {
        disable_comment: opt_flag(o, "disable_comment", false)?,
        auto_add_music: opt_flag(o, "auto_add_music", false)?,
        brand_content_toggle: opt_flag(o, "brand_content_toggle", false)?,
        brand_organic_toggle: opt_flag(o, "brand_organic_toggle", false)?,
        // Like videos: AI-generated content is labelled unless the owner turns it off.
        ai_label: opt_flag(o, "ai_label", true)?,
    };
    let cover = o.get("cover_index").map_or(Ok(0), |v| v.as_u64().map(|n| n as usize).ok_or("cover_index must be a non-negative integer"))?;
    Ok(PhotoRequest {
        account,
        paths,
        title: opt_text(o, "title")?.to_owned(),
        description: opt_text(o, "description")?.to_owned(),
        privacy: text(o, "privacy_level")?.to_owned(),
        cover,
        consent,
    })
}

/// Everything `publish.photos` refuses before it sends anything, without sending: `(account id, photos, privacy)`.
pub(crate) fn check_publish_photos(store: &Shared, ws: i64, o: &serde_json::Map<String, Value>) -> Result<(i64, usize, String), String> {
    let mut o = o.clone();
    o.remove("workspace"); // the chat's workspace is `ws`
    let r = photo_request(store, ws, &o)?;
    crate::tiktok_photo::check(store, r.account, &r.paths, &r.title, &r.description, &r.privacy, r.cover, &r.consent)?;
    Ok((r.account, r.paths.len(), r.privacy))
}

/// `None` when `name` is not a flow command.
pub fn command(store: &Shared, runner: &Runner, name: &str, body: &str) -> Option<Result<Value, String>> {
    if let Some(done) = crate::net::command(store, name, body) {
        return Some(done); // account.link_finish, network.list
    }
    if let Some(done) = crate::still::command(store, runner, name, body) {
        return Some(done); // still.render, still.render_variants, photo_template.create, photo_variant.add, photo_variants.generate
    }
    if let Some(done) = crate::fish::command(store, name, body) {
        return Some(done); // fish.*, voice.*
    }
    if !OURS.contains(&name) {
        return None;
    }
    Some((|| {
        let value: Value = if body.trim().is_empty() { json!({}) } else { serde_json::from_str(body).map_err(|e| format!("invalid JSON: {e}"))? };
        let mut map = value.as_object().ok_or("expected a JSON object")?.clone();
        // Scoped commands take `workspace`; the rest refuse it as an unknown field.
        let picked = if SCOPED.contains(&name) || SCOPED_PLANS.contains(&name) { take_workspace(store, &mut map)? } else { None };
        let ws = picked.unwrap_or(DEFAULT_WORKSPACE);
        let o = &map;
        let clock = crate::scheduler::unix_now;
        match name {
            "metrics.export" => {
                only(o, &[])?;
                crate::export::metrics(store, ws, clock())
            }
            "storage.summary" => {
                only(o, &[])?;
                // The lock is released before the disk is walked.
                let all = lock(store).list_workspaces().map_err(|e| e.to_string())?;
                let roots = all.iter().map(workspace_root).collect::<Result<Vec<_>, _>>()?;
                Ok(crate::storage::summary(&data_dir()?, &roots))
            }
            "automation.get" => {
                only(o, &[])?;
                let since = lock(store).paused_since().map_err(|e| e.to_string())?;
                Ok(json!({"paused": since.is_some()}))
            }
            "automation.set" => {
                only(o, &["paused"])?;
                let paused = o.get("paused").and_then(Value::as_bool).ok_or("paused must be true or false")?;
                crate::scheduler::set_paused(store, paused, clock()).map_err(|e| e.to_string())?;
                Ok(json!({"paused": paused}))
            }
            "storage.cleanup" => {
                only(o, &["older_than_days", "dry_run"])?;
                let days = int(o, "older_than_days")?;
                let dry_run = o.get("dry_run").and_then(Value::as_bool).ok_or("dry_run must be true or false")?;
                // Held throughout, so nothing is scheduled onto a file while it is deleted.
                let st = lock(store);
                let all = st.list_workspaces().map_err(|e| e.to_string())?;
                let roots = all.iter().map(workspace_root).collect::<Result<Vec<_>, _>>()?;
                crate::storage::cleanup(&st, &roots, days, dry_run, clock())
            }
            "workspace.list" => {
                only(o, &[])?;
                let st = lock(store);
                let all = st.list_workspaces().map_err(|e| e.to_string())?;
                Ok(json!({"workspaces": all.iter().map(|w| workspace_json(&st, w)).collect::<Result<Vec<_>, _>>()?}))
            }
            "workspace.get" => {
                only(o, &["id"])?;
                let st = lock(store);
                let w = st.get_workspace(int(o, "id")?).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
                workspace_json(&st, &w)
            }
            "workspace.create" => {
                only(o, &["name", "root"])?;
                let root = match o.get("root") {
                    None | Some(Value::Null) => None,
                    Some(v) => {
                        let r = v.as_str().ok_or("root must be a string")?.trim();
                        if !r.starts_with('/') || r.len() > 1024 || r.chars().any(char::is_control) {
                            return Err("root must be an absolute path.".into());
                        }
                        Some(r.to_owned())
                    }
                };
                let st = lock(store);
                let id = st.create_workspace(text(o, "name")?, root.as_deref(), clock())?;
                let made = (|| -> Result<(), String> {
                    let path = match &root {
                        Some(r) => std::path::PathBuf::from(r),
                        None => {
                            let p = data_dir()?.join("workspaces").join(id.to_string());
                            st.set_workspace_root(id, &p.to_string_lossy())?;
                            p
                        }
                    };
                    make_workspace_dirs(&path)
                })();
                if let Err(e) = made {
                    // Nothing half-made: the new, empty workspace goes again.
                    let _ = st.remove_workspace(id);
                    return Err(e);
                }
                let w = st.get_workspace(id).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
                workspace_json(&st, &w)
            }
            "workspace.rename" => {
                only(o, &["id", "name"])?;
                lock(store).rename_workspace(int(o, "id")?, text(o, "name")?).map(|()| json!({}))
            }
            "workspace.remove" => {
                only(o, &["id"])?;
                lock(store).remove_workspace(int(o, "id")?).map(|()| json!({}))
            }
            "workspace.link_account" => {
                only(o, &["workspace", "account"])?;
                lock(store).link_account(int(o, "workspace")?, int(o, "account")?).map(|()| json!({}))
            }
            "workspace.unlink_account" => {
                only(o, &["workspace", "account"])?;
                let st = lock(store);
                st.get_workspace(int(o, "workspace")?).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
                st.unlink_account(int(o, "workspace")?, int(o, "account")?).map(|()| json!({}))
            }
            "models.get" => {
                only(o, &[])?;
                let assigned = lock(store).assignments().map_err(|e| e.to_string())?;
                Ok(json!({
                    "roles": Role::ALL.iter().map(|r| json!({"role": r.as_str(), "label": r.label()})).collect::<Vec<_>>(),
                    "providers": Provider::ALL.iter().map(|p| json!({"provider": p.as_str(), "installed": on_path(p.program())})).collect::<Vec<_>>(),
                    "assignments": assigned.iter().map(|a| json!({"role": a.role.as_str(), "provider": a.provider.as_str(), "model": a.model})).collect::<Vec<_>>(),
                    "fish": crate::fish::command(store, "fish.status", "{}").and_then(Result::ok).unwrap_or_else(|| json!({"has_key": false, "model": crate::fish::DEFAULT_MODEL})),
                }))
            }
            "models.set" => {
                only(o, &["role", "provider", "model"])?;
                let role = Role::parse(text(o, "role")?).ok_or("unknown role")?;
                let provider = Provider::parse(text(o, "provider")?).ok_or("unknown provider")?;
                let model = text(o, "model")?.trim().to_owned();
                models::valid_assignment(role, provider, &model)?;
                lock(store).set_assignment(&Assignment { role, provider, model }).map_err(|e| e.to_string())?;
                Ok(json!({}))
            }
            "models.suggest" => {
                only(o, &["provider"])?;
                match Provider::parse(text(o, "provider")?).ok_or("unknown provider")? {
                    // Family aliases follow the CLI default; pinned IDs are passed through unchanged.
                    Provider::Claude => Ok(json!({"models": [
                        "haiku", "sonnet", "opus",
                        "claude-haiku-5-5", "claude-sonnet-5-5", "claude-sonnet-5-6",
                        "claude-opus-5-5", "claude-opus-5-6"
                    ]})),
                    Provider::Codex => Ok(json!({"models": crate::codex_images::suggest_models(&crate::codex_images::codex_home())})),
                    Provider::Opencode => {
                        let raw = crate::runner::run_argv(&["opencode".into(), "models".into()], std::time::Duration::from_secs(20)).map_err(|e| e.to_string())?;
                        let list: Vec<&str> = raw.stdout.lines().map(str::trim).filter(|l| models::valid_model(l).is_ok()).take(300).collect();
                        Ok(json!({"models": list}))
                    }
                }
            }
            "models.test" => {
                only(o, &["provider", "model"])?;
                let provider = Provider::parse(text(o, "provider")?).ok_or("unknown provider")?;
                let model = text(o, "model")?.trim().to_owned();
                models::valid_model(&model)?;
                let a = Assignment { role: Role::Planner, provider, model };
                let job = lock(store).create_ai_job(ws, "test_model", None, clock()).map_err(|e| e.to_string())?;
                let _ = lock(store).describe_ai_job(job, "connection_test", a.provider.as_str(), &a.model, "Connection test");
                let (store, runner) = (store.clone(), runner.clone());
                let _ = lock(&store).set_ai_job(job, "running", None, clock());
                spawn(move || run_model_test(&store, runner.as_ref(), &a, job, crate::scheduler::unix_now));
                Ok(json!({"job": job}))
            }
            "template.create" => {
                only(o, &["name", "notes", "media"])?;
                let name = text(o, "name")?.trim();
                let notes = o.get("notes").and_then(Value::as_str).unwrap_or("").trim();
                if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
                    return Err(format!("The name must be 1-{MAX_NAME} characters on one line."));
                }
                if notes.chars().count() > MAX_NOTES {
                    return Err(format!("The notes must be at most {MAX_NOTES} characters."));
                }
                let media = media_paths(o)?;
                let id = lock(store).create_template(ws, name, notes, &media, clock()).map_err(|e| e.to_string())?;
                Ok(json!({"id": id}))
            }
            "template.list" => {
                only(o, &[])?;
                Ok(json!({"templates": lock(store).list_templates(ws).map_err(|e| e.to_string())?.iter().map(template_json).collect::<Vec<_>>()}))
            }
            "template.get" => {
                only(o, &["id"])?;
                mine(store, ws, Owned::Template, int(o, "id")?, "There is no such template.")?;
                lock(store).get_template(int(o, "id")?).map_err(|e| e.to_string())?.map(|t| template_json(&t)).ok_or_else(|| "There is no such template.".into())
            }
            "template.analyze" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                mine(store, ws, Owned::Template, id, "There is no such template.")?;
                if lock(store).get_template(id).map_err(|e| e.to_string())?.is_some_and(|t| t.kind == "photo") {
                    return Err("This is a photo template; it has no video to analyse. Write its variants with photo_variants.generate.".into());
                }
                let a = assignment_for(store, Role::TemplateAnalyst)?;
                let job = {
                    let s = lock(store);
                    let t = s.get_template(id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
                    if t.status == "analyzing" {
                        return Err("This template is already being analysed.".into());
                    }
                    s.set_template_state(id, "analyzing", None, None, clock())?;
                    let job = s.create_ai_job(ws, "analyze_template", Some(id), clock()).map_err(|e| e.to_string())?;
                    let _ = s.describe_ai_job(job, a.role.as_str(), a.provider.as_str(), &a.model, &format!("Analysing “{}”", t.name));
                    s.set_ai_job(job, "running", None, clock()).map_err(|e| e.to_string())?;
                    job
                };
                let (store, runner) = (store.clone(), runner.clone());
                spawn(move || run_analysis(&store, runner.as_ref(), id, job, crate::scheduler::unix_now));
                Ok(json!({"job": job}))
            }
            "variants.generate" => {
                only(o, &["template_id", "count"])?;
                let id = int(o, "template_id")?;
                let count = match o.get("count") {
                    None | Some(Value::Null) => 3,
                    Some(v) => v.as_u64().ok_or("count must be an integer")?,
                };
                if !(1..=MAX_VARIANTS).contains(&count) {
                    return Err(format!("count must be 1-{MAX_VARIANTS}."));
                }
                mine(store, ws, Owned::Template, id, "There is no such template.")?;
                Ok(json!({"job": start_variants(store, runner, ws, id, count, clock())?}))
            }
            "variants.list" => {
                only(o, &["template_id"])?;
                let st = lock(store);
                let list = st.list_variants(ws, o.get("template_id").and_then(Value::as_i64)).map_err(|e| e.to_string())?;
                let rows = list.iter().map(|v| variant_row(&st, v)).collect::<Vec<_>>();
                Ok(json!({"variants": rows}))
            }
            "variant.get" | "variant.set_audio" | "variant.voiceover" => crate::variant_audio::command(store, ws, name, o),
            "variant.set_status" => {
                only(o, &["id", "status"])?;
                let status = text(o, "status")?;
                // The pipeline owns rendering/ready/scheduled/published; the owner curates the rest.
                if !["draft", "approved", "discarded"].contains(&status) {
                    return Err("The owner can set draft, approved or discarded.".into());
                }
                mine(store, ws, Owned::Variant, int(o, "id")?, "There is no such variant.")?;
                if lock(store).get_variant(int(o, "id")?).map_err(|e| e.to_string())?.is_some_and(|v| v.status == "scheduling") {
                    return Err("This variant is being scheduled; try again in a moment.".into());
                }
                lock(store).set_variant_status(int(o, "id")?, status).map(|()| json!({}))
            }
            "usage.summary" => {
                only(o, &["since"])?;
                let since = o.get("since").and_then(Value::as_i64).unwrap_or_else(|| clock() - 30 * 86_400);
                let rows = lock(store).usage_summary(since).map_err(|e| e.to_string())?;
                Ok(json!({"since": since, "rows": rows.iter().map(|r| json!({
                    "role": r.role, "provider": r.provider, "model": r.model, "calls": r.calls, "failures": r.failures,
                    "input_tokens": r.input, "output_tokens": r.output, "cache_read_tokens": r.cache_read, "cache_write_tokens": r.cache_write,
                    "cost_usd": r.cost_usd, "duration_ms": r.duration_ms})).collect::<Vec<_>>()}))
            }
            "usage.daily" => {
                only(o, &["since", "offset"])?;
                let since = o.get("since").and_then(Value::as_i64).unwrap_or_else(|| clock() - 14 * 86_400);
                let offset = o.get("offset").and_then(Value::as_i64).unwrap_or(0).clamp(-14 * 3600, 14 * 3600);
                let rows = lock(store).usage_daily(since, offset).map_err(|e| e.to_string())?;
                Ok(json!({"offset": offset, "rows": rows.iter().map(|(d, p, tokens, cost)| json!({"day": d, "provider": p, "tokens": tokens, "cost_usd": cost})).collect::<Vec<_>>()}))
            }
            "ai.job" => {
                only(o, &["id"])?;
                mine(store, ws, Owned::AiJob, int(o, "id")?, "There is no such job.")?;
                lock(store).get_ai_job(int(o, "id")?).map_err(|e| e.to_string())?
                    .map(|j| json!({"id": j.id, "kind": j.kind, "ref_id": j.ref_id, "state": j.state, "error": j.error}))
                    .ok_or_else(|| "There is no such job.".into())
            }
            "account.add" => {
                only(o, &["handle", "note", "hue", "network"])?;
                // Validated before anything is written: an unknown network leaves no row.
                let network = match o.get("network") {
                    None | Some(Value::Null) => "tiktok",
                    Some(v) => crate::net::parse_network(v.as_str().ok_or("network must be a string")?)?,
                };
                let st = lock(store);
                let id = st.add_account_on(network, text(o, "handle")?, o.get("note").and_then(Value::as_str).unwrap_or(""), o.get("hue").and_then(Value::as_i64).unwrap_or(0), clock())?;
                // A new account is linked where it was added (the default workspace without `workspace`).
                st.link_account(ws, id)?;
                Ok(json!({"id": id}))
            }
            "account.list" => {
                only(o, &[])?;
                // With `workspace`: the accounts linked to it. Without: every account.
                let st = lock(store);
                let list = match picked {
                    Some(w) => st.linked_accounts(w),
                    None => st.list_accounts(),
                }
                .map_err(|e| e.to_string())?;
                let rows = list.iter().map(|a| {
                    let mut row = account_json(a);
                    row["workspaces"] = json!(st.account_workspaces(a.id).unwrap_or_default());
                    row
                }).collect::<Vec<_>>();
                Ok(json!({"accounts": rows}))
            }
            "account.update" => {
                only(o, &["id", "note", "hue"])?;
                lock(store).update_account(int(o, "id")?, o.get("note").and_then(Value::as_str).unwrap_or(""), o.get("hue").and_then(Value::as_i64).unwrap_or(0)).map(|()| json!({}))
            }
            "account.remove" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                let found = lock(store).get_account(id).map_err(|e| e.to_string())?;
                let linked = found.as_ref().is_some_and(|a| a.auth_state == "linked" || a.auth_state == "needs_relink");
                let net = crate::net::of(found.as_ref().map_or("tiktok", |a| a.network.as_str()));
                // Refuse before touching the network if the account still has planned slots.
                {
                    let s = lock(store);
                    if let Some(a) = s.get_account(id).map_err(|e| e.to_string())? {
                        let open = s.open_slots_for_account(&a).map_err(|e| e.to_string())?;
                        if open > 0 {
                            return Err(format!("{} has {open} planned slot(s). Cancel or move them first.", a.handle));
                        }
                        if let Some(campaign) = s.campaign_using_account(id).map_err(|e| e.to_string())? {
                            return Err(format!("{} is used by the campaign “{campaign}”. Remove the campaign or change its accounts first.", a.handle));
                        }
                    }
                }
                let warning = if linked { net.unlink(store, id)? } else { crate::tiktok::link_cancel(id); None };
                lock(store).remove_account(id)?;
                if let Ok(p) = oauth_file(id) {
                    let _ = std::fs::remove_file(p);
                }
                Ok(json!({"warning": warning}))
            }
            "account.set_oauth" => {
                only(o, &["id", "client_key", "client_secret", "redirect_uri", "public_base_url", "public_port", "photo_base_url", "photo_port"])?;
                let id = int(o, "id")?;
                let acc = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
                let has_public = o.contains_key("public_base_url") || o.contains_key("public_port");
                if has_public && acc.network != "instagram" {
                    return Err(format!("public_base_url and public_port are only used by Instagram, which needs a public address to download videos from; {} uploads the file itself.", crate::net::of(&acc.network).label()));
                }
                let has_photo = o.contains_key("photo_base_url") || o.contains_key("photo_port");
                if has_photo && acc.network != "tiktok" {
                    return Err(format!("photo_base_url and photo_port are only used by TikTok photo posts; {} does not post photos by address.", crate::net::of(&acc.network).label()));
                }
                // The photo address is not a key either: it can change while linked, and alone.
                if has_photo && !o.contains_key("client_key") && !o.contains_key("client_secret") {
                    let mut saved = crate::net::oauth_config(id).filter(|v| v.get("client_key").is_some()).ok_or("Save this account's keys first.")?;
                    crate::tiktok_photo::set_photo_address(&mut saved, o)?;
                    write_private(&oauth_file(id)?, &saved.to_string())?;
                    return Ok(json!({}));
                }
                // The public address can be changed while linked: it is not a key. Without keys in the request only it changes.
                if has_public && !o.contains_key("client_key") && !o.contains_key("client_secret") {
                    let mut saved = crate::net::oauth_config(id).filter(|v| v.get("client_key").is_some()).ok_or("Save this account's keys first.")?;
                    set_public(&mut saved, o)?;
                    write_private(&oauth_file(id)?, &saved.to_string())?;
                    return Ok(json!({}));
                }
                let (key, secret) = (short_secret(o, "client_key")?, short_secret(o, "client_secret")?);
                if acc.auth_state == "linked" {
                    return Err("This account is linked with its current keys. Unlink it before changing them.".into());
                }
                let mut keys = json!({"client_key": key, "client_secret": secret});
                match (acc.network.as_str(), o.get("redirect_uri")) {
                    ("instagram", Some(v)) => keys["redirect_uri"] = json!(redirect_uri(v)?),
                    ("instagram", None) => return Err("Instagram needs the redirect_uri registered in your Meta app (an https address).".into()),
                    (_, Some(_)) => return Err(format!("redirect_uri is only used by Instagram; {} links through a loopback address.", crate::net::of(&acc.network).label())),
                    _ => {}
                }
                if acc.network == "instagram" {
                    // Saving the keys again keeps the public address unless the request gives a new one.
                    if let Some(old) = crate::net::oauth_config(id) {
                        for k in ["public_base_url", "public_port"] {
                            if let Some(v) = old.get(k) {
                                keys[k] = v.clone();
                            }
                        }
                    }
                    set_public(&mut keys, o)?;
                }
                if acc.network == "tiktok" {
                    // Saving the keys again keeps the photo address unless the request gives a new one.
                    if let Some(old) = crate::net::oauth_config(id) {
                        for k in ["photo_base_url", "photo_port"] {
                            if let Some(v) = old.get(k) {
                                keys[k] = v.clone();
                            }
                        }
                    }
                    crate::tiktok_photo::set_photo_address(&mut keys, o)?;
                }
                write_private(&oauth_file(id)?, &keys.to_string())?;
                lock(store).set_auth_state(id, "configured").map(|()| json!({}))
            }
            "account.clear_oauth" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                if lock(store).get_account(id).map_err(|e| e.to_string())?.is_some_and(|a| a.auth_state == "linked") {
                    return Err("This account is linked. Unlink it before removing its keys.".into());
                }
                let _ = std::fs::remove_file(oauth_file(id)?);
                lock(store).set_auth_state(id, "not_configured").map(|()| json!({}))
            }
            "account.link_start" => {
                only(o, &["id", "scopes"])?;
                let scopes: Option<Vec<String>> = match o.get("scopes") {
                    Some(v) => Some(v.as_array().ok_or("scopes must be a list")?.iter().map(|x| x.as_str().map(str::to_owned).ok_or("scopes must be strings")).collect::<Result<_, _>>()?),
                    None => None,
                };
                let id = int(o, "id")?;
                let acc = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
                crate::net::of(&acc.network).link_start(store, id, scopes, clock())
            }
            "account.link_status" => {
                only(o, &["id"])?;
                Ok(crate::tiktok::link_status(int(o, "id")?, clock()))
            }
            "account.link_cancel" => {
                only(o, &["id"])?;
                crate::tiktok::link_cancel(int(o, "id")?);
                Ok(json!({}))
            }
            "account.unlink" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                let network = lock(store).get_account(id).map_err(|e| e.to_string())?.map_or_else(|| "tiktok".to_owned(), |a| a.network);
                let warning = crate::net::of(&network).unlink(store, id)?;
                Ok(json!({"warning": warning}))
            }
            "account.refresh_profile" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                let acc = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
                if acc.auth_state != "linked" {
                    return Err("Only a linked account has a profile to refresh.".into());
                }
                crate::net::of(&acc.network).refresh_profile(store, id, clock())?;
                Ok(json!({}))
            }
            "account.creator_info" => {
                only(o, &["id"])?;
                if let Some(a) = lock(store).get_account(int(o, "id")?).map_err(|e| e.to_string())?.filter(|a| a.network != "tiktok") {
                    return Err(format!("Creator info is a TikTok feature. {} accounts have no per-account posting options to query.", crate::net::of(&a.network).label()));
                }
                let i = crate::publish::creator_info(store, int(o, "id")?, clock())?;
                Ok(json!({"username": i.username, "nickname": i.nickname, "privacy_options": i.privacy_options, "comment_disabled": i.comment_disabled,
                          "duet_disabled": i.duet_disabled, "stitch_disabled": i.stitch_disabled, "max_duration_sec": i.max_duration_sec}))
            }
            "variant.schedule" => {
                only(o, &["id", "account_id", "at", "local_hour", "auto_publish"])?;
                let local_hour = u8::try_from(int(o, "local_hour")?).ok().filter(|h| *h <= 23).ok_or("local_hour must be 0-23")?;
                let auto = match o.get("auto_publish") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(parse_auto_publish(v)?),
                };
                schedule_variant(store, ws, int(o, "id")?, int(o, "account_id")?, int(o, "at")?, local_hour, auto, clock())
            }
            "slot.set_auto_publish" => {
                only(o, &["id", "auto_publish"])?;
                let auto = match o.get("auto_publish").ok_or("auto_publish must be an object or null")? {
                    Value::Null => None,
                    v => Some(parse_auto_publish(v)?),
                };
                mine(store, ws, Owned::Slot, int(o, "id")?, "There is no such slot.")?;
                lock(store).set_slot_auto_publish(int(o, "id")?, auto.as_ref()).map(|()| json!({}))
            }
            "slots.overview" => {
                let (from, to) = slot_bounds(o)?;
                let st = lock(store);
                let rows = st.list_slots_in(ws).map_err(|e| e.to_string())?.iter().filter(|s| from.is_none_or(|f| s.at >= f) && to.is_none_or(|t| s.at < t)).map(|s| {
                    let variant = st.variant_for_slot(s.id).ok().flatten();
                    let template = variant.as_ref().and_then(|v| st.get_template(v.template_id).ok().flatten());
                    let publish = st.latest_publish(s.id).ok().flatten();
                    json!({"id": s.id, "account": s.account, "at": s.at, "local_hour": s.local_hour, "title": s.title, "state": s.state.as_str(),
                           "reason": s.reason, "output": s.output, "output_exists": s.output.is_file(),
                           "variant_id": variant.as_ref().map(|v| v.id), "variant_title": variant.as_ref().map(|v| v.title.clone()),
                           "template_name": template.map(|t| t.name), "auto_publish": st.slot_auto_publish(s.id).ok().flatten(),
                           "publish": publish.map(|p| publish_json(&p)),
                           "metrics": crate::metrics::row_metrics(&st, Some(s.id))})
                }).collect::<Vec<_>>();
                Ok(json!({"slots": rows}))
            }
            "metrics.post" => {
                only(o, &["slot_id"])?;
                mine(store, ws, Owned::Slot, int(o, "slot_id")?, "There is no such slot.")?;
                crate::metrics::post_report(&lock(store), int(o, "slot_id")?)
            }
            "metrics.overview" => {
                only(o, &["since"])?;
                let since = match o.get("since") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(v.as_i64().ok_or("since must be an integer (unix seconds)")?),
                };
                crate::metrics::overview(&lock(store), ws, since)
            }
            "chat.plan" => {
                only(o, &["message", "time_zone"])?;
                let message = text(o, "message")?.trim().to_owned();
                if message.is_empty() || message.chars().count() > crate::planner::MAX_MESSAGE {
                    return Err(format!("The message must be 1-{} characters.", crate::planner::MAX_MESSAGE));
                }
                let zone = text(o, "time_zone")?.trim().to_owned();
                crate::planner::parse_zone(&zone)?;
                let a = assignment_for(store, Role::Planner)?;
                let job = {
                    let s = lock(store);
                    let job = s.create_ai_job(ws, "chat_plan", None, clock()).map_err(|e| e.to_string())?;
                    let _ = s.describe_ai_job(job, a.role.as_str(), a.provider.as_str(), &a.model, "Planning the calendar");
                    s.set_ai_job(job, "running", None, clock()).map_err(|e| e.to_string())?;
                    job
                };
                let (store, runner) = (store.clone(), runner.clone());
                spawn(move || crate::planner::run_plan(&store, runner.as_ref(), ws, job, &message, &zone, crate::scheduler::unix_now));
                Ok(json!({"job": job}))
            }
            "chat.agent" => {
                only(o, &["message", "time_zone", "history", "renders_dir", "media", "accounts", "quick_model", "visual_mode"])?;
                let input = crate::agent::parse_input(o)?;
                crate::agent::start(store, runner, ws, input)
            }
            "agent.stop" => {
                only(o, &["job"])?;
                crate::agent::stop(store, ws, int(o, "job")?)
            }
            "agent.get" => {
                only(o, &["job"])?;
                mine(store, ws, Owned::AiJob, int(o, "job")?, "There is no such agent run.")?;
                crate::agent::get(store, int(o, "job")?)
            }
            "plan.get" => {
                only(o, &["job"])?;
                mine(store, ws, Owned::AiJob, int(o, "job")?, "There is no such plan.")?;
                crate::planner::plan_json(store, int(o, "job")?)
            }
            "plan.accept" => {
                only(o, &["job", "indexes"])?;
                let indexes: Vec<usize> = o.get("indexes").and_then(Value::as_array).ok_or("indexes must be a list")?
                    .iter().map(|v| v.as_u64().map(|n| n as usize).ok_or("indexes must be non-negative integers")).collect::<Result<_, _>>()?;
                if indexes.len() > crate::planner::MAX_PROPOSALS {
                    return Err(format!("At most {} indexes.", crate::planner::MAX_PROPOSALS));
                }
                mine(store, ws, Owned::AiJob, int(o, "job")?, "There is no such plan.")?;
                crate::planner::accept(store, ws, int(o, "job")?, &indexes, clock())
            }
            "variant.unschedule" => {
                only(o, &["id"])?;
                mine(store, ws, Owned::Variant, int(o, "id")?, "There is no such variant.")?;
                let st = lock(store);
                let v = st.get_variant(int(o, "id")?).map_err(|e| e.to_string())?.ok_or("There is no such variant.")?;
                let slot = v.slot_id.ok_or("This variant is not scheduled.")?;
                st.transition_slot(slot, pusher_core::slots::SlotState::Cancelled, Some("Unscheduled by the owner."))?;
                st.sync_variants_from_slots().map_err(|e| e.to_string())?;
                Ok(json!({}))
            }
            "slot.publish" => {
                only(o, &["id", "privacy_level", "caption", "disable_comment", "disable_duet", "disable_stitch", "ai_label", "mode"])?;
                let mode = crate::publish::PostMode::from_args(o)?;
                let opts = pusher_core::tiktok::PostOptions {
                    privacy_level: privacy_of(o, mode)?.to_owned(),
                    caption: opt_text(o, "caption")?.to_owned(),
                    disable_comment: opt_flag(o, "disable_comment", false)?,
                    disable_duet: opt_flag(o, "disable_duet", false)?,
                    disable_stitch: opt_flag(o, "disable_stitch", false)?,
                    // The definition requires AI-generated content to be labelled; the owner may turn it off.
                    ai_label: opt_flag(o, "ai_label", true)?,
                };
                mine(store, ws, Owned::Slot, int(o, "id")?, "There is no such slot.")?;
                Ok(json!({"publish": crate::publish::start_mode(store, int(o, "id")?, opts, mode, clock())?}))
            }
            "publish.status" => {
                only(o, &["slot_id"])?;
                // A slot that does not exist keeps answering "none" (as before workspaces);
                // one that belongs to another workspace answers as missing.
                if lock(store).owner(Owned::Slot, int(o, "slot_id")?).map_err(|e| e.to_string())?.is_some_and(|w| w != ws) {
                    return Err("There is no such slot.".into());
                }
                match lock(store).latest_publish(int(o, "slot_id")?).map_err(|e| e.to_string())? {
                    None => Ok(json!({"status": "none"})),
                    Some(p) => {
                        let mut v = json!({"id": p.id, "status": p.status, "publish_id": p.publish_id, "privacy": p.privacy, "error": p.error, "retry": p.retry, "updated_at": p.updated_at, "mode": p.mode});
                        if p.mode == "draft" && p.status == "complete" {
                            v["message"] = json!(crate::publish::draft_message());
                        }
                        Ok(v)
                    }
                }
            }
            "board.get" => {
                only(o, &[])?;
                let jobs = lock(store).board_jobs(ws, 80).map_err(|e| e.to_string())?;
                let one = |j: &crate::store::BoardJob| json!({"id": j.id, "kind": j.kind, "state": j.state, "error": j.error, "provider": j.provider, "model": j.model, "label": j.label, "created_at": j.created_at, "updated_at": j.updated_at});
                let mut columns: Vec<Value> = Role::ALL.iter().filter(|r| **r != Role::PhotosCreator).map(|r| r.as_str()).chain(["connection_test"]).map(|role| {
                    let mine: Vec<&crate::store::BoardJob> = jobs.iter().filter(|j| j.role.as_deref() == Some(role)).collect();
                    let (active, rest): (Vec<_>, Vec<_>) = mine.into_iter().partition(|j| j.state == "queued" || j.state == "running");
                    json!({"role": role, "active": active.into_iter().map(one).collect::<Vec<_>>(), "recent": rest.into_iter().take(4).map(one).collect::<Vec<_>>()})
                }).collect();
                // Jobs from before roles were recorded belong to no column; do not invent one.
                columns.retain(|c| c["role"] != "connection_test" || !c["active"].as_array().unwrap().is_empty() || !c["recent"].as_array().unwrap().is_empty());
                Ok(json!({"now": clock(), "columns": columns}))
            }
            n if n.starts_with("library.") => {
                let cmd = &n["library.".len()..];
                let allowed: &[&str] = match cmd {
                    "create_folder" => &["parent", "name"],
                    "rename" => &["path", "name"],
                    "move" => &["path", "to"],
                    "delete" => &["path"],
                    "restore" => &["id"],
                    _ => &[],
                };
                only(o, allowed)?;
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                crate::library::handle(&library, cmd, &Value::Object(o.clone()))
            }
            "youtube.search" => crate::youtube_media::search(ws, o),
            "youtube.import" => {
                crate::youtube_media::summary(ws, o)?;
                Err("Request the clip in chat and confirm the specific video and range on its card.".into())
            }
            "footage.analyze" => {
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                crate::agent::footage::analyze(&library, o)
            }
            cmd @ ("catalog.search" | "catalog.fetch" | "openverse.search" | "openverse.import") => {
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                crate::catalog::run(cmd, ws, &library, o)
            }
            "music.generate" => {
                only(o, &["provider", "prompt", "duration"])?;
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                crate::music::generate(&data_dir()?, ws, &library, o)
            }
            "music.create" => {
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                crate::music::create(&library, o)
            }
            "sound.create" => {
                only(o, &["description", "duration"])?;
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                crate::earshot::create(&library, text(o, "description")?, o.get("duration"))
            }
            "photos.create" => {
                // `quality` is still accepted so older callers keep working; Codex has no such knob, so it is ignored.
                only(o, &["description", "count", "folder", "size", "quality", "format"])?;
                let a = assignment_for(store, Role::PhotosCreator).map_err(|_| "No model is assigned to Photos creator. Choose a Codex model in Models.".to_owned())?;
                let count = match o.get("count") {
                    None | Some(Value::Null) => 1,
                    Some(v) => v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("count must be an integer")?,
                };
                let opt = |k: &str, d: &str| -> Result<String, String> {
                    match o.get(k) {
                        None | Some(Value::Null) => Ok(d.to_owned()),
                        Some(v) => v.as_str().map(str::to_owned).ok_or_else(|| format!("{k} must be a string")),
                    }
                };
                opt("quality", "auto")?;
                let (size, format, folder) = (opt("size", crate::codex_images::DEFAULT_SIZE)?, opt("format", "png")?, opt("folder", "")?);
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                let files = crate::codex_images::generate_photos(runner.as_ref(), &crate::codex_images::codex_home(), &a.model, text(o, "description")?, count, &size, &format, &library, &folder)?;
                let rel: Vec<String> = files.iter().map(|f| f.strip_prefix(&library).unwrap_or(f).to_string_lossy().into_owned()).collect();
                let mut out = json!({"photos": rel, "paths": files, "folder": folder, "model": a.model, "size": size, "format": format, "requested": count});
                if (rel.len() as u64) < u64::from(count) {
                    out["note"] = json!(format!("Codex made {} of the {count} photos asked for.", rel.len()));
                }
                Ok(out)
            }
            "publish.photos" => {
                let req = photo_request(store, ws, o)?;
                crate::tiktok_photo::start(store, ws, req.account, req.paths, &req.title, &req.description, &req.privacy, req.cover, req.consent)
            }
            "agent.confirm" => {
                only(o, &["id"])?;
                crate::agent_commands::confirm(store, runner, ws, text(o, "id")?)
            }
            "agent.cancel" => {
                only(o, &["id"])?;
                crate::agent_commands::cancel(store, ws, text(o, "id")?)
            }
            "publish.photos_status" => {
                only(o, &["job"])?;
                mine(store, ws, Owned::AiJob, int(o, "job")?, "There is no such photo post.")?;
                crate::tiktok_photo::status(store, int(o, "job")?)
            }
            n if n.starts_with("campaign.") => crate::campaigns::command(store, ws, n, o, clock()),
            n if n.starts_with("experiment.") => crate::experiments::command(store, runner, ws, n, o, clock()),
            _ => Err("unknown command".into()),
        }
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pusher_core::models::Reply;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Answers each request from a script and remembers what it was asked.
    struct Fake {
        replies: Mutex<Vec<Result<Value, ModelError>>>,
        seen: Mutex<Vec<(Provider, String, String, bool)>>,
        calls: AtomicUsize,
    }

    impl Fake {
        fn new(replies: Vec<Result<Value, ModelError>>) -> Arc<Self> {
            Arc::new(Self { replies: Mutex::new(replies), seen: Mutex::default(), calls: AtomicUsize::new(0) })
        }
    }

    impl ModelRunner for Fake {
        fn run(&self, r: &Request) -> Result<Reply, ModelError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.seen.lock().unwrap().push((r.provider, r.model.clone(), r.prompt.clone(), r.schema.is_some()));
            let next = self.replies.lock().unwrap().remove(0);
            next.map(|value| Reply { value, usage: Usage { input_tokens: 100, output_tokens: 20, cost_usd: Some(0.01), duration_ms: Some(500), ..Usage::default() } })
        }
    }

    fn analysis() -> Value {
        json!({"summary": "Fast montage", "style": "punchy", "structure": [{"beat": "hook", "seconds": 2, "description": "bold claim"}],
               "rules": ["no text over faces"], "assumptions": ["Pace guessed from the file names."]})
    }

    fn store() -> Shared {
        Arc::new(Mutex::new(Store::open_in_memory().unwrap()))
    }

    fn assign(s: &Shared, role: Role, provider: Provider, model: &str) {
        lock(s).set_assignment(&Assignment { role, provider, model: model.into() }).unwrap();
    }

    fn template(s: &Shared) -> i64 {
        lock(s).create_template(DEFAULT_WORKSPACE, "Night montage", "fast cuts, no voice", &["/m/clip a.mp4".into(), "/m/beat.mp3".into()], 1).unwrap()
    }

    fn call(s: &Shared, r: &Arc<Fake>, name: &str, body: Value) -> Result<Value, String> {
        let runner: Runner = r.clone();
        command(s, &runner, name, &body.to_string()).expect("a flow command")
    }

    fn call_opt(s: &Shared, r: &Arc<Fake>, name: &str, body: Value) -> Option<Result<Value, String>> {
        let runner: Runner = r.clone();
        command(s, &runner, name, &body.to_string())
    }

    fn wait_job(s: &Shared, id: i64) -> crate::store::AiJob {
        for _ in 0..200 {
            let j = lock(s).get_ai_job(id).unwrap().unwrap();
            if j.state != "running" && j.state != "queued" {
                return j;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job {id} never finished");
    }

    #[test]
    fn prompts_carry_the_notes_the_file_kinds_and_the_honesty_clause() {
        let s = store();
        let id = template(&s);
        let t = lock(&s).get_template(id).unwrap().unwrap();
        let p = analyze_prompt(&t);
        assert!(p.contains("fast cuts, no voice") && p.contains("clip a.mp4 (video)") && p.contains("beat.mp3 (audio)"));
        assert!(p.contains("cannot open them") && p.contains("assumptions"));
        assert!(!p.contains("/m/"), "full paths are not sent");
        let v = variants_prompt(&t, &analysis(), 4, None);
        assert!(v.contains("exactly 4 variants") && v.contains("Fast montage") && v.contains("ONLY these exact file names"));
        assert!(models::check_shape(&analysis(), &analysis_schema()).is_ok());
    }

    #[test]
    fn an_analysis_runs_with_the_assigned_model_stores_the_result_and_records_usage() {
        let s = store();
        assign(&s, Role::TemplateAnalyst, Provider::Opencode, "opencode/deepseek-v4.1-flash-free");
        let id = template(&s);
        let fake = Fake::new(vec![Ok(analysis())]);
        let job = lock(&s).create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(id), 1).unwrap();
        run_analysis(&s, fake.as_ref(), id, job, || 50);
        let t = lock(&s).get_template(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.analysis), ("analyzed", Some(analysis())));
        assert_eq!(lock(&s).get_ai_job(job).unwrap().unwrap().state, "done");
        let seen = fake.seen.lock().unwrap();
        assert_eq!((seen[0].0, seen[0].1.as_str(), seen[0].3), (Provider::Opencode, "opencode/deepseek-v4.1-flash-free", true));
        let usage = lock(&s).usage_summary(0).unwrap();
        assert_eq!((usage[0].role.as_str(), usage[0].calls, usage[0].input, usage[0].cost_usd), ("template_analyst", 1, 100, Some(0.01)));
    }

    #[test]
    fn a_failed_analysis_keeps_the_error_the_old_analysis_and_still_counts_the_call() {
        let s = store();
        assign(&s, Role::TemplateAnalyst, Provider::Claude, "haiku");
        let id = template(&s);
        lock(&s).set_template_state(id, "analyzed", Some(&analysis()), None, 2).unwrap();
        let fake = Fake::new(vec![Err(ModelError::Timeout)]);
        let job = lock(&s).create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(id), 1).unwrap();
        run_analysis(&s, fake.as_ref(), id, job, || 60);
        let t = lock(&s).get_template(id).unwrap().unwrap();
        assert_eq!(t.status, "failed");
        assert!(t.error.unwrap().contains("did not answer in time"));
        assert_eq!(t.analysis, Some(analysis()), "the previous analysis survives");
        let j = lock(&s).get_ai_job(job).unwrap().unwrap();
        assert_eq!(j.state, "failed");
        let u = lock(&s).usage_summary(0).unwrap();
        assert_eq!((u[0].calls, u[0].failures), (1, 1));
    }

    #[test]
    fn without_an_assigned_model_the_command_says_where_to_choose_one() {
        let s = store();
        let id = template(&s);
        let fake = Fake::new(vec![]);
        let err = call(&s, &fake, "template.analyze", json!({"id": id})).unwrap_err();
        assert_eq!(err, "No model is assigned to Template analyst. Choose one in Models.");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
        assert_eq!(lock(&s).get_template(id).unwrap().unwrap().status, "draft", "nothing changed");
    }

    #[test]
    fn variants_need_an_analysis_drop_media_the_model_invented_and_cap_the_count() {
        let s = store();
        assign(&s, Role::VariantWriter, Provider::Claude, "sonnet");
        let id = template(&s);
        let fake = Fake::new(vec![]);
        assert_eq!(call(&s, &fake, "variants.generate", json!({"template_id": id})).unwrap_err(), "Analyse the template first.");
        lock(&s).set_template_state(id, "analyzed", Some(&analysis()), None, 2).unwrap();
        assert!(call(&s, &fake, "variants.generate", json!({"template_id": id, "count": 11})).unwrap_err().contains("1-10"));
        let reply = json!({"variants": [
            {"title": "One", "hook": "h", "beats": ["a"], "media": ["clip a.mp4", "/etc/passwd", "ghost.mp4", "/m/beat.mp3"]},
            {"title": "Two", "hook": "h2", "beats": ["b"]},
            {"title": "Three", "hook": "h3", "beats": ["c"]}]});
        let fake = Fake::new(vec![Ok(reply)]);
        let job = call(&s, &fake, "variants.generate", json!({"template_id": id, "count": 2})).unwrap()["job"].as_i64().unwrap();
        assert_eq!(wait_job(&s, job).state, "done");
        let list = lock(&s).list_variants(DEFAULT_WORKSPACE, Some(id)).unwrap();
        assert_eq!(list.len(), 2, "asked for 2, the extra one is not stored");
        assert_eq!(list[0].brief["media"], json!(["/m/clip a.mp4", "/m/beat.mp3"]), "only the template's own media, as full paths");
        assert_eq!(list[1].brief["media"], json!([]));
    }

    #[test]
    fn analyze_is_asynchronous_refuses_a_second_start_and_reports_through_ai_job() {
        let s = store();
        assign(&s, Role::TemplateAnalyst, Provider::Claude, "haiku");
        let id = template(&s);
        lock(&s).set_template_state(id, "analyzing", None, None, 2).unwrap();
        let fake = Fake::new(vec![]);
        assert_eq!(call(&s, &fake, "template.analyze", json!({"id": id})).unwrap_err(), "This template is already being analysed.");
        lock(&s).set_template_state(id, "draft", None, None, 3).unwrap();
        let fake = Fake::new(vec![Ok(analysis())]);
        let job = call(&s, &fake, "template.analyze", json!({"id": id})).unwrap()["job"].as_i64().unwrap();
        assert_eq!(wait_job(&s, job).state, "done");
        assert_eq!(call(&s, &fake, "ai.job", json!({"id": job})).unwrap()["state"], "done");
        let got = call(&s, &fake, "template.get", json!({"id": id})).unwrap();
        assert_eq!((got["status"].as_str(), got["analysis"]["summary"].as_str()), (Some("analyzed"), Some("Fast montage")));
    }

    #[test]
    fn model_settings_are_validated_and_listed_with_the_installed_state() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let s = store();
        let fake = Fake::new(vec![]);
        assert!(call(&s, &fake, "models.set", json!({"role": "planner", "provider": "gpt", "model": "x"})).is_err());
        assert!(call(&s, &fake, "models.set", json!({"role": "planner", "provider": "claude", "model": "-rf"})).is_err());
        assert!(call(&s, &fake, "models.set", json!({"role": "nope", "provider": "claude", "model": "x"})).is_err());
        assert!(call(&s, &fake, "models.set", json!({"role": "planner", "provider": "claude", "model": "haiku", "extra": 1})).unwrap_err().contains("unknown field"));
        call(&s, &fake, "models.set", json!({"role": "planner", "provider": "claude", "model": "haiku"})).unwrap();
        call(&s, &fake, "models.set", json!({"role": "planner", "provider": "opencode", "model": "opencode/x"})).unwrap();
        let got = call(&s, &fake, "models.get", json!({})).unwrap();
        assert_eq!(got["assignments"], json!([{"role": "planner", "provider": "opencode", "model": "opencode/x"}]));
        assert_eq!(got["roles"].as_array().unwrap().len(), 4);
        assert!(got["providers"][0]["installed"].is_boolean());
        assert!(got["fish"]["has_key"].is_boolean() && got["fish"]["model"].is_string(), "models.get reports only has_key and the default Fish model: {got}");
        let catalog = call(&s, &fake, "models.suggest", json!({"provider": "claude"})).unwrap();
        for model in ["haiku", "sonnet", "opus", "claude-sonnet-5-5", "claude-opus-5-6", "claude-haiku-5-5"] {
            assert!(catalog["models"].as_array().unwrap().contains(&json!(model)), "{model}");
            call(&s, &fake, "models.set", json!({"role":"planner","provider":"claude","model":model})).unwrap();
            let choice = assignment_for(&s, Role::Planner).unwrap();
            assert_eq!(choice.model, model);
            let args = Request::new(choice.provider, &choice.model, "Reply", None).unwrap().argv();
            assert!(args.windows(2).any(|pair| pair == ["--model", model]));
        }
    }

    #[test]
    fn only_photos_require_codex_but_every_role_can_use_it() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("pusher-photos-role-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        crate::codex_images::set_home_override(Some(home.clone()));
        let s = store();
        let fake = Fake::new(vec![]);
        let set = |role: &str, provider: &str, model: &str| call(&s, &fake, "models.set", json!({"role": role, "provider": provider, "model": model}));
        assert!(set("photos-creator", "claude", "sonnet").unwrap_err().contains("codex provider"));
        assert!(set("photos-creator", "openai", "gpt-image-2.6-flare").unwrap_err().contains("unknown provider"), "the API provider is gone");
        assert!(call(&s, &fake, "models.get", json!({})).unwrap()["assignments"].as_array().unwrap().is_empty(), "refused choices store nothing");
        for role in [Role::Planner, Role::VariantWriter, Role::TemplateAnalyst] {
            set(role.as_str(), "codex", "gpt-6.1-sol").unwrap();
            let saved = assignment_for(&s, role).unwrap();
            assert_eq!((saved.provider, saved.model.as_str()), (Provider::Codex, "gpt-6.1-sol"));
        }
        let id = template(&s);
        let job = lock(&s).create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(id), 1).unwrap();
        let runner = Fake::new(vec![Ok(analysis())]);
        run_analysis(&s, runner.as_ref(), id, job, || 50);
        assert_eq!(runner.seen.lock().unwrap()[0].0, Provider::Codex);
        assert_eq!(lock(&s).get_template(id).unwrap().unwrap().analysis, Some(analysis()));
        set("photos-creator", "codex", "gpt-6.1-sol").unwrap();
        set("planner", "claude", "haiku").unwrap();
        let got = call(&s, &fake, "models.get", json!({})).unwrap();
        assert!(got["roles"].as_array().unwrap().iter().any(|r| r["role"] == "photos-creator" && r["label"] == "Photos creator"));
        assert!(got["assignments"].as_array().unwrap().contains(&json!({"role": "photos-creator", "provider": "codex", "model": "gpt-6.1-sol"})));
        assert!(got["providers"].as_array().unwrap().iter().any(|p| p["provider"] == "codex" && p["installed"].is_boolean()));
        assert!(got.get("has_key").is_none() && got.get("image_models").is_none(), "no key or image-model list any more");
        for gone in ["models.set_key", "models.clear_key"] {
            assert!(call_opt(&s, &fake, gone, json!({"provider": "openai", "key": "k"})).is_none(), "{gone} is not a command");
        }

        // Models come from Codex's own cache; no cache is an empty list.
        assert_eq!(call(&s, &fake, "models.suggest", json!({"provider": "codex"})).unwrap()["models"], json!([]));
        std::fs::write(home.join("models_cache.json"), r#"{"models":[{"slug":"gpt-6.3-astra"},{"slug":"gpt-6.1-sol"}]}"#).unwrap();
        assert_eq!(call(&s, &fake, "models.suggest", json!({"provider": "codex"})).unwrap()["models"], json!(["gpt-6.3-astra", "gpt-6.1-sol"]));
        assert!(call(&s, &fake, "models.suggest", json!({"provider": "openai"})).is_err());

        // A row from the API-key era reads as unassigned, never as an error.
        lock(&s).put_raw_assignment("photos-creator", "openai", "gpt-image-2.6-flare");
        let got = call(&s, &fake, "models.get", json!({})).unwrap();
        let assignments = got["assignments"].as_array().unwrap();
        assert_eq!(assignments.len(), 3);
        assert!(assignments.iter().all(|a| a["role"] != "photos-creator"));
        assert!(assignments.contains(&json!({"role": "planner", "provider": "claude", "model": "haiku"})));
        assert!(call(&s, &fake, "photos.create", json!({"description": "x"})).unwrap_err().contains("Choose a Codex model in Models"));
        crate::codex_images::set_home_override(None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_connection_test_reports_success_and_failure_and_counts_its_usage() {
        let s = store();
        let ok = Fake::new(vec![Ok(json!({"ok": true}))]);
        let job = call(&s, &ok, "models.test", json!({"provider": "claude", "model": "haiku"})).unwrap()["job"].as_i64().unwrap();
        assert_eq!(wait_job(&s, job).state, "done");
        let bad = Fake::new(vec![Err(ModelError::Missing("opencode: not found".into()))]);
        let job = call(&s, &bad, "models.test", json!({"provider": "opencode", "model": "m"})).unwrap()["job"].as_i64().unwrap();
        let j = wait_job(&s, job);
        assert_eq!(j.state, "failed");
        assert!(j.error.unwrap().contains("not available"));
        // Codex is tested like the other CLIs.
        let codex = Fake::new(vec![Ok(json!({"ok": true}))]);
        let job = call(&s, &codex, "models.test", json!({"provider": "codex", "model": "gpt-6.1-sol"})).unwrap()["job"].as_i64().unwrap();
        assert_eq!(wait_job(&s, job).state, "done");
        let usage = call(&s, &ok, "usage.summary", json!({"since": 0})).unwrap();
        let rows = usage["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r["role"] == "connection_test"), "tests are not attributed to a real role");
    }

    #[test]
    fn templates_and_variants_are_validated_at_the_door() {
        let s = store();
        let fake = Fake::new(vec![]);
        for (body, why) in [
            (json!({"name": "  "}), "name"),
            (json!({"name": "a\nb"}), "name"),
            (json!({"name": "ok", "media": ["relative.mp4"]}), "absolute"),
            (json!({"name": "ok", "notes": "n".repeat(4001)}), "notes"),
            (json!({"name": "ok", "bogus": 1}), "unknown field"),
        ] {
            let e = call(&s, &fake, "template.create", body).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        let id = call(&s, &fake, "template.create", json!({"name": "T", "media": ["/m/a b.mp4"]})).unwrap()["id"].as_i64().unwrap();
        assert_eq!(call(&s, &fake, "template.list", json!({})).unwrap()["templates"].as_array().unwrap().len(), 1);
        call(&s, &fake, "variants.list", json!({})).unwrap();
        assert!(call(&s, &fake, "variant.set_status", json!({"id": 1, "status": "published"})).unwrap_err().contains("owner can set"));
        assert!(call(&s, &fake, "template.get", json!({"id": 999})).unwrap_err().contains("no such template"));
        let _ = id;
        let runner: Runner = fake;
        assert!(command(&s, &runner, "ping", "").is_none(), "other commands are not ours");
    }

    #[test]
    fn accounts_are_registered_listed_and_their_credentials_are_never_returned() {
        use std::os::unix::fs::PermissionsExt;
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("pusher-accounts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        set_data_dir(dir.clone());
        let s = store();
        let fake = Fake::new(vec![]);
        let id = call(&s, &fake, "account.add", json!({"handle": "Cuenta.Uno", "note": "main", "hue": 2})).unwrap()["id"].as_i64().unwrap();
        assert!(call(&s, &fake, "account.add", json!({"handle": "@cuenta.uno"})).unwrap_err().contains("already registered"));
        assert!(call(&s, &fake, "account.add", json!({"handle": "a b"})).is_err());
        let listed = call(&s, &fake, "account.list", json!({})).unwrap();
        assert_eq!((listed["accounts"][0]["handle"].as_str(), listed["accounts"][0]["has_credentials"].as_bool(), listed["accounts"][0]["auth_state"].as_str()), (Some("@Cuenta.Uno"), Some(false), Some("not_configured")));
        assert!(call(&s, &fake, "account.set_oauth", json!({"id": id, "client_key": "", "client_secret": "x"})).is_err());
        call(&s, &fake, "account.set_oauth", json!({"id": id, "client_key": "KEY-123", "client_secret": "SECRET-456"})).unwrap();
        let file = dir.join("oauth").join(format!("{id}.json"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "credentials are owner-only");
        assert_eq!(std::fs::metadata(dir.join("oauth")).unwrap().permissions().mode() & 0o777, 0o700);
        let after = call(&s, &fake, "account.list", json!({})).unwrap();
        assert_eq!((after["accounts"][0]["has_credentials"].as_bool(), after["accounts"][0]["auth_state"].as_str()), (Some(true), Some("configured")));
        let everything = after.to_string() + &call(&s, &fake, "account.update", json!({"id": id, "note": "n", "hue": 1})).unwrap().to_string();
        assert!(!everything.contains("KEY-123") && !everything.contains("SECRET-456"), "no read ever returns a credential");
        call(&s, &fake, "account.clear_oauth", json!({"id": id})).unwrap();
        assert!(!file.exists());
        assert_eq!(call(&s, &fake, "account.list", json!({})).unwrap()["accounts"][0]["auth_state"], "not_configured");
        call(&s, &fake, "account.remove", json!({"id": id})).unwrap();
        assert!(call(&s, &fake, "account.list", json!({})).unwrap()["accounts"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_board_groups_jobs_by_role_with_what_they_work_on() {
        let s = store();
        assign(&s, Role::TemplateAnalyst, Provider::Claude, "haiku");
        let id = template(&s);
        let fake = Fake::new(vec![]);
        let board = call(&s, &fake, "board.get", json!({})).unwrap();
        let cols = board["columns"].as_array().unwrap();
        assert_eq!(cols.iter().map(|c| c["role"].as_str().unwrap()).collect::<Vec<_>>(), ["template_analyst", "variant_writer", "planner"], "no empty test column");
        // A job in flight appears under its role with its target and model.
        {
            let st = lock(&s);
            let job = st.create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(id), 100).unwrap();
            st.describe_ai_job(job, "template_analyst", "claude", "haiku", "Analysing “Night montage”").unwrap();
            st.set_ai_job(job, "running", None, 101).unwrap();
            let old = st.create_ai_job(DEFAULT_WORKSPACE, "generate_variants", Some(id), 50).unwrap();
            st.describe_ai_job(old, "variant_writer", "opencode", "x", "Writing 2 variant(s)").unwrap();
            st.set_ai_job(old, "failed", Some("timeout"), 60).unwrap();
            st.create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(id), 10).unwrap(); // from before roles were recorded
        }
        let board = call(&s, &fake, "board.get", json!({})).unwrap();
        let analyst = &board["columns"][0];
        assert_eq!((analyst["active"][0]["label"].as_str(), analyst["active"][0]["model"].as_str(), analyst["active"][0]["state"].as_str()), (Some("Analysing “Night montage”"), Some("haiku"), Some("running")));
        let writer = &board["columns"][1];
        assert_eq!((writer["active"].as_array().unwrap().len(), writer["recent"][0]["error"].as_str()), (0, Some("timeout")));
        assert_eq!(board["columns"].as_array().unwrap().len(), 3);
    }

    fn variant_env(tag: &str) -> (Shared, i64, i64, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pusher-variant-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        set_data_dir(dir.clone());
        let img = dir.join("media").join("neon street.png");
        std::fs::write(&img, b"png").unwrap();
        let s = store();
        let t = lock(&s).create_template(DEFAULT_WORKSPACE, "Night montage", "", &[img.to_string_lossy().into_owned()], 1).unwrap();
        let account = lock(&s).add_account("@cuenta", "", 0, 1).unwrap();
        lock(&s).link_account(DEFAULT_WORKSPACE, account).unwrap();
        (s, t, account, dir)
    }

    fn approved_variant(s: &Shared, template: i64, title: &str, hook: &str, media: Value) -> i64 {
        let ids = lock(s).add_variants(template, &[(title.into(), json!({"hook": hook, "beats": ["Step one", "Step two"], "media": media}))], 1).unwrap();
        lock(s).set_variant_status(ids[0], "approved").unwrap();
        ids[0]
    }

    #[test]
    fn scheduling_a_variant_builds_its_video_takes_a_slot_and_follows_the_owner_rule() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, account, dir) = variant_env("a");
        let fake = Fake::new(vec![]);
        let now = crate::scheduler::unix_now();
        let at = now + 86_400;
        let draft = lock(&s).add_variants(t, &[("Draft".into(), json!({"hook": "h"}))], 1).unwrap()[0];
        assert_eq!(call(&s, &fake, "variant.schedule", json!({"id": draft, "account_id": account, "at": at, "local_hour": 18})).unwrap_err(), "Approve the variant first.");
        let v = approved_variant(&s, t, "Neon Cold Open", "Stop <scrolling>", json!([]));
        assert!(call(&s, &fake, "variant.schedule", json!({"id": v, "account_id": account, "at": now - 3600, "local_hour": 18})).unwrap_err().contains("future"));
        assert!(call(&s, &fake, "variant.schedule", json!({"id": v, "account_id": 99, "at": at, "local_hour": 18})).unwrap_err().contains("no such account"));
        let ok = call(&s, &fake, "variant.schedule", json!({"id": v, "account_id": account, "at": at, "local_hour": 18})).unwrap();
        assert_eq!(ok["account"], "@cuenta");
        assert_eq!(ok["seconds"].as_f64(), Some(3.0), "the template's own image, since the model picked none");
        let slot = ok["slot_id"].as_i64().unwrap();
        let variant = lock(&s).get_variant(v).unwrap().unwrap();
        assert_eq!((variant.status.as_str(), variant.slot_id), ("scheduled", Some(slot)));
        let sl = lock(&s).get_slot(slot).unwrap().unwrap();
        assert!(sl.output.starts_with(dir.join("renders")) && sl.project_dir.join("index.html").is_file() && sl.title == "Neon Cold Open");
        let page = std::fs::read_to_string(sl.project_dir.join("index.html")).unwrap();
        assert!(page.contains("Stop &lt;scrolling&gt;") && page.contains("Step two"), "hook and beats are in the video, escaped");
        assert!(call(&s, &fake, "variant.schedule", json!({"id": v, "account_id": account, "at": at, "local_hour": 18})).unwrap_err().contains("scheduled"), "it cannot be scheduled twice");
        let listed = call(&s, &fake, "variants.list", json!({"template_id": t})).unwrap();
        let row = listed["variants"].as_array().unwrap().iter().find(|r| r["id"] == v).unwrap();
        assert_eq!((row["slot"]["state"].as_str(), row["slot"]["at"].as_i64(), row["slot"]["account"].as_str(), row["slot"]["output_exists"].as_bool()), (Some("planned"), Some(at), Some("@cuenta"), Some(false)));
        assert!(row["publish"].is_null(), "nothing published yet");

        // The same account at the same hour twice in a row is refused, and nothing is left behind.
        let w = approved_variant(&s, t, "Second", "h2", json!([]));
        let err = call(&s, &fake, "variant.schedule", json!({"id": w, "account_id": account, "at": at + 90_000, "local_hour": 18})).unwrap_err();
        assert!(err.starts_with("rule never_same_hour_twice_in_row") && err.contains("18:00"), "{err}");
        let w_state = lock(&s).get_variant(w).unwrap().unwrap();
        assert_eq!((w_state.status.as_str(), w_state.slot_id), ("approved", None));
        assert!(!dir.join("projects").join(format!("variant-{w}")).exists(), "the rejected variant's project was removed");
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1);
        assert!(call(&s, &fake, "variant.schedule", json!({"id": w, "account_id": account, "at": at + 90_000, "local_hour": 19})).is_ok());

        // Unscheduling frees the variant to be scheduled again.
        call(&s, &fake, "variant.unschedule", json!({"id": v})).unwrap();
        let back = lock(&s).get_variant(v).unwrap().unwrap();
        assert_eq!((back.status.as_str(), back.slot_id), ("approved", None));
        assert_eq!(lock(&s).get_slot(slot).unwrap().unwrap().state, pusher_core::slots::SlotState::Cancelled);
        assert!(call(&s, &fake, "variant.unschedule", json!({"id": v})).unwrap_err().contains("not scheduled"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn s10_a_variant_that_is_scheduled_or_went_out_is_refused_with_its_date() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, account, dir) = variant_env("s10");
        let fake = Fake::new(vec![]);
        let at = crate::scheduler::unix_now() + 86_400;
        let v = approved_variant(&s, t, "Once", "h", json!([]));
        let body = json!({"id": v, "account_id": account, "at": at, "local_hour": 18});
        let slot = call(&s, &fake, "variant.schedule", body.clone()).unwrap()["slot_id"].as_i64().unwrap();
        let when = jiff::Timestamp::from_second(at).unwrap().to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string();
        assert_eq!(call(&s, &fake, "variant.schedule", body.clone()).unwrap_err(), format!("This video is already scheduled on @cuenta for {when}."));
        for to in [pusher_core::slots::SlotState::Creating, pusher_core::slots::SlotState::Ready, pusher_core::slots::SlotState::Published] {
            lock(&s).transition_slot(slot, to, None).unwrap();
        }
        lock(&s).sync_variants_from_slots().unwrap();
        assert_eq!(call(&s, &fake, "variant.schedule", body).unwrap_err(), format!("This video already went out on @cuenta on {when}."));
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1);
        assert!(lock(&s).get_slot(slot).unwrap().unwrap().project_dir.join("index.html").is_file(), "its project was not rebuilt or removed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publishing_through_the_socket_validates_its_arguments() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, _account, dir) = variant_env("b");
        let fake = Fake::new(vec![]);
        assert!(call(&s, &fake, "slot.publish", json!({"id": 1})).unwrap_err().contains("privacy_level must be a string"));
        assert!(call(&s, &fake, "slot.publish", json!({"id": 1, "privacy_level": "SELF_ONLY", "extra": 1})).unwrap_err().contains("unknown field"));
        assert!(call(&s, &fake, "slot.publish", json!({"id": 1, "privacy_level": "SELF_ONLY"})).unwrap_err().contains("no such slot"));
        assert_eq!(call(&s, &fake, "publish.status", json!({"slot_id": 1})).unwrap()["status"], "none");
        assert!(call(&s, &fake, "account.creator_info", json!({"id": 1})).is_err(), "an account that is not linked has no creator info");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------------------------------------------- auto-publish & overview --

    const AUTO: fn() -> Value = || json!({"privacy_level": "SELF_ONLY", "caption": "hola", "ai_label": false});

    #[test]
    fn auto_publish_is_validated_stored_with_the_slot_and_only_changes_while_planned_or_ready() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, account, dir) = variant_env("auto");
        let fake = Fake::new(vec![]);
        let at = crate::scheduler::unix_now() + 86_400;
        let v = approved_variant(&s, t, "Auto", "hook", json!([]));
        let schedule = |auto: Value| call(&s, &fake, "variant.schedule", json!({"id": v, "account_id": account, "at": at, "local_hour": 18, "auto_publish": auto}));
        assert_eq!(schedule(json!({"privacy_level": "EVERYONE"})).unwrap_err(), "Choose who can see the post.");
        assert!(schedule(json!({"caption": "x"})).unwrap_err().contains("privacy_level must be a string"));
        assert!(schedule(json!({"privacy_level": "SELF_ONLY", "caption": "a".repeat(2201)})).unwrap_err().contains("2200"));
        assert!(schedule(json!({"privacy_level": "SELF_ONLY", "bogus": 1})).unwrap_err().contains("unknown field"));
        assert!(schedule(json!({"privacy_level": "SELF_ONLY", "ai_label": "yes"})).unwrap_err().contains("ai_label must be true or false"));
        // 2200 UTF-16 units is the limit: an emoji counts as two.
        assert!(schedule(json!({"privacy_level": "SELF_ONLY", "caption": "😀".repeat(1101)})).is_err());
        assert!(lock(&s).list_slots().unwrap().is_empty(), "a rejected consent leaves nothing behind");
        let slot = schedule(AUTO()).unwrap()["slot_id"].as_i64().unwrap();
        let stored = lock(&s).slot_auto_publish(slot).unwrap().unwrap();
        assert_eq!(stored, json!({"privacy_level": "SELF_ONLY", "caption": "hola", "disable_comment": false, "disable_duet": false, "disable_stitch": false, "ai_label": false}));
        // Absent = manual, as before.
        let w = approved_variant(&s, t, "Manual", "h", json!([]));
        let manual = call(&s, &fake, "variant.schedule", json!({"id": w, "account_id": account, "at": at + 90_000, "local_hour": 19})).unwrap()["slot_id"].as_i64().unwrap();
        assert!(lock(&s).slot_auto_publish(manual).unwrap().is_none());

        // Setting and clearing.
        assert_eq!(call(&s, &fake, "slot.set_auto_publish", json!({"id": manual, "auto_publish": {"privacy_level": "PUBLIC_TO_EVERYONE"}})).unwrap(), json!({}));
        assert_eq!(lock(&s).slot_auto_publish(manual).unwrap().unwrap()["ai_label"], json!(true), "the AI label defaults on");
        assert!(call(&s, &fake, "slot.set_auto_publish", json!({"id": manual, "auto_publish": {"privacy_level": "nope"}})).is_err());
        assert!(lock(&s).slot_auto_publish(manual).unwrap().is_some(), "a rejected change keeps the old consent");
        assert!(call(&s, &fake, "slot.set_auto_publish", json!({"id": manual})).is_err(), "null must be explicit");
        call(&s, &fake, "slot.set_auto_publish", json!({"id": manual, "auto_publish": null})).unwrap();
        assert!(lock(&s).slot_auto_publish(manual).unwrap().is_none());
        assert!(call(&s, &fake, "slot.set_auto_publish", json!({"id": 999, "auto_publish": null})).unwrap_err().contains("no such slot"));
        lock(&s).transition_slot(manual, pusher_core::slots::SlotState::Cancelled, None).unwrap();
        assert!(call(&s, &fake, "slot.set_auto_publish", json!({"id": manual, "auto_publish": AUTO()})).unwrap_err().contains("planned or ready"));
        assert!(lock(&s).slot_auto_publish(manual).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_overview_joins_slots_with_their_variant_template_and_latest_publish() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, account, dir) = variant_env("overview");
        let fake = Fake::new(vec![]);
        let at = crate::scheduler::unix_now() + 86_400;
        let v = approved_variant(&s, t, "Neon", "hook", json!([]));
        let slot = call(&s, &fake, "variant.schedule", json!({"id": v, "account_id": account, "at": at + 3600, "local_hour": 18, "auto_publish": AUTO()})).unwrap()["slot_id"].as_i64().unwrap();
        // A slot made by hand has no variant, and sorts before the other by time.
        lock(&s).add_slot(DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@cuenta".into(), at, local_hour: 9, title: "By hand".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        let all = call(&s, &fake, "slots.overview", json!({})).unwrap();
        let rows = all["slots"].as_array().unwrap();
        assert_eq!(rows.iter().map(|r| r["title"].as_str().unwrap()).collect::<Vec<_>>(), ["By hand", "Neon"]);
        let hand = &rows[0];
        assert_eq!((hand["variant_id"].is_null(), hand["variant_title"].is_null(), hand["template_name"].is_null(), hand["auto_publish"].is_null(), hand["publish"].is_null()), (true, true, true, true, true));
        assert_eq!((hand["account"].as_str(), hand["at"].as_i64(), hand["local_hour"].as_i64(), hand["state"].as_str(), hand["output"].as_str(), hand["output_exists"].as_bool()), (Some("@cuenta"), Some(at), Some(9), Some("planned"), Some("/o.mp4"), Some(false)));
        let neon = &rows[1];
        assert_eq!((neon["id"].as_i64(), neon["variant_id"].as_i64(), neon["variant_title"].as_str(), neon["template_name"].as_str()), (Some(slot), Some(v), Some("Neon"), Some("Night montage")));
        assert_eq!(neon["auto_publish"]["privacy_level"], "SELF_ONLY");
        assert!(neon["publish"].is_null() && neon["reason"].is_null());
        // The latest attempt is joined in.
        let acc = lock(&s).get_account(account).unwrap().unwrap().id;
        let attempt = lock(&s).begin_publish(slot, acc, "SELF_ONLY", "c", 5).unwrap();
        lock(&s).set_publish(attempt, "failed", None, Some("boom"), true, 6).unwrap();
        let again = call(&s, &fake, "slots.overview", json!({"from": at + 1800})).unwrap();
        assert_eq!(again["slots"].as_array().unwrap().len(), 1, "from filters by time");
        assert_eq!(again["slots"][0]["publish"], json!({"status": "failed", "error": "boom", "retry": true, "privacy": "SELF_ONLY", "mode": "direct"}));
        // A draft says so everywhere the attempt is shown: the overview, the variants and one variant.
        let draft = lock(&s).begin_publish_mode(slot, acc, "SELF_ONLY", "", "draft", 7).unwrap();
        lock(&s).set_publish(draft, "complete", None, None, false, 8).unwrap();
        let shown = call(&s, &fake, "slots.overview", json!({"from": at + 1800})).unwrap();
        assert_eq!(shown["slots"][0]["publish"], json!({"status": "complete", "error": null, "retry": false, "privacy": "SELF_ONLY", "mode": "draft"}));
        let listed = call(&s, &fake, "variants.list", json!({"template_id": t})).unwrap();
        let row = listed["variants"].as_array().unwrap().iter().find(|r| r["id"] == v).unwrap();
        assert_eq!(row["publish"]["mode"], "draft");
        assert_eq!(call(&s, &fake, "variant.get", json!({"id": v})).unwrap()["publish"]["mode"], "draft");
        assert_eq!(call(&s, &fake, "slots.overview", json!({"to": at + 3600})).unwrap()["slots"].as_array().unwrap().len(), 1, "to is exclusive");
        assert!(call(&s, &fake, "slots.overview", json!({"x": 1})).unwrap_err().contains("unknown field"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------------------------------------------------------- planner --

    /// `YYYY-MM-DD` for `days` from today in UTC.
    fn day(days: i64) -> String {
        let ts = jiff::Timestamp::from_second(crate::scheduler::unix_now() + days * 86_400).unwrap();
        ts.to_zoned(jiff::tz::TimeZone::UTC).strftime("%Y-%m-%d").to_string()
    }

    fn plan_env(tag: &str, replies: Vec<Result<Value, ModelError>>) -> (Shared, Arc<Fake>, i64, Vec<i64>, std::path::PathBuf) {
        let (s, t, account, dir) = variant_env(tag);
        lock(&s).set_auth_state(account, "linked").unwrap();
        assign(&s, Role::Planner, Provider::Claude, "sonnet");
        let variants = ["One", "Two", "Three"].map(|n| approved_variant(&s, t, n, "hook", json!([]))).to_vec();
        (s, Fake::new(replies), account, variants, dir)
    }

    fn plan_reply(reply: &str, items: &[(i64, i64, String, &str)]) -> Result<Value, ModelError> {
        Ok(json!({"reply": reply, "proposals": items.iter().map(|(v, a, d, t)| json!({"variant_id": v, "account_id": a, "date": d, "time": t})).collect::<Vec<_>>()}))
    }

    fn run_plan_job(s: &Shared, fake: &Arc<Fake>, zone: &str) -> i64 {
        let job = call(s, fake, "chat.plan", json!({"message": "post two videos next week", "time_zone": zone})).unwrap()["job"].as_i64().unwrap();
        let done = wait_job(s, job);
        assert_eq!(done.state, "done", "{:?}", done.error);
        job
    }

    #[test]
    fn chat_plan_needs_a_planner_model_and_a_real_time_zone_before_it_creates_a_job() {
        let s = store();
        let fake = Fake::new(vec![]);
        assert!(call(&s, &fake, "chat.plan", json!({"message": "hi", "time_zone": "Europe/Madrid"})).unwrap_err().contains("No model is assigned to Planner"));
        assign(&s, Role::Planner, Provider::Claude, "sonnet");
        assert!(call(&s, &fake, "chat.plan", json!({"message": "hi", "time_zone": "Mars/Olympus"})).unwrap_err().contains("Unknown time zone"));
        assert!(call(&s, &fake, "chat.plan", json!({"message": "hi", "time_zone": ""})).is_err());
        assert!(call(&s, &fake, "chat.plan", json!({"message": "  ", "time_zone": "UTC"})).is_err());
        assert!(call(&s, &fake, "chat.plan", json!({"message": "hi", "time_zone": "UTC", "x": 1})).unwrap_err().contains("unknown field"));
        assert!(lock(&s).get_ai_job(1).unwrap().is_none(), "no job was created by any refused request");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn local_times_become_instants_and_gaps_folds_and_malformed_input_are_refused() {
        let madrid = crate::planner::parse_zone("Europe/Madrid").unwrap();
        assert_eq!(crate::planner::local_to_utc(&madrid, "2099-01-15", "10:00").unwrap(), (4_072_150_800, 10), "CET is UTC+1");
        let summer = crate::planner::local_to_utc(&madrid, "2099-07-15", "10:00").unwrap().0;
        assert_eq!(summer, 4_072_150_800 + (181 * 86_400) - 3600, "CEST is UTC+2");
        assert!(crate::planner::local_to_utc(&madrid, "2099-03-29", "02:30").unwrap_err().contains("daylight-saving"), "02:30 does not exist when the clocks jump");
        assert!(crate::planner::local_to_utc(&madrid, "2099-10-25", "02:30").unwrap_err().contains("daylight-saving"), "02:30 happens twice when they go back");
        assert!(crate::planner::local_to_utc(&madrid, "2099-02-30", "10:00").is_err());
        assert!(crate::planner::local_to_utc(&madrid, "2099-1-5", "10:00").unwrap_err().contains("YYYY-MM-DD"));
        assert!(crate::planner::local_to_utc(&madrid, "2099-01-15", "25:00").unwrap_err().contains("HH:MM"));
        assert!(crate::planner::local_to_utc(&madrid, "2099-01-15", "9:00").unwrap_err().contains("HH:MM"));
    }

    #[test]
    fn a_plan_is_validated_per_proposal_and_a_rule_clash_makes_the_model_correct_it() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t0, account, dir) = {
            let (s, _f, account, v, dir) = plan_env("plan-a", vec![]);
            (s, v, account, dir)
        };
        let (d1, d2, d3) = (day(10), day(11), day(12));
        // First answer: the second video repeats 18:00 on the same account right after the first.
        let first = plan_reply("Two evening posts.", &[(t0[0], account, d1.clone(), "18:00"), (t0[1], account, d2.clone(), "18:00"), (t0[2], account, d3.clone(), "09:15")]);
        let second = plan_reply("Moved the second to 19:30.", &[(t0[0], account, d1.clone(), "18:00"), (t0[1], account, d2.clone(), "19:30"), (t0[2], account, d3.clone(), "09:15")]);
        let fake = Fake::new(vec![first, second]);
        let job = run_plan_job(&s, &fake, "UTC");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2, "one correction round");
        let seen = fake.seen.lock().unwrap().clone();
        assert!(seen[0].2.contains("Current local date and time in UTC") && seen[0].2.contains("@cuenta") && seen[0].2.contains("post two videos next week"), "{}", seen[0].2);
        assert!(seen[0].2.contains("\"One\"") && seen[0].2.contains("Night montage") && seen[0].2.contains("same hour"), "approved variants and the owner's rule are in the prompt");
        assert!(seen[1].2.contains("rejected") && seen[1].2.contains("18:00") && seen[1].2.contains(&format!("variant {} on account {account} at {d2} 18:00", t0[1])), "the model is told why: {}", seen[1].2);
        assert!(seen[0].3 && seen[1].3, "both calls carry the schema");
        let rows = lock(&s).usage_summary(0).unwrap();
        assert_eq!(rows.iter().map(|r| r.calls).sum::<i64>(), 2, "usage is recorded for both calls");
        assert_eq!(rows[0].role, "planner");

        let got = call(&s, &fake, "plan.get", json!({"job": job})).unwrap();
        assert_eq!(got["reply"], "Moved the second to 19:30.");
        let items = got["proposals"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|p| p["ok"] == json!(true) && p["reason"].is_null()));
        assert_eq!(items[1]["local"], format!("{d2} 19:30"));
        assert_eq!((items[1]["variant_title"].as_str(), items[1]["account"].as_str(), items[1]["local_hour"].as_i64(), items[1]["variant_id"].as_i64(), items[1]["account_id"].as_i64()), (Some("Two"), Some("@cuenta"), Some(19), Some(t0[1]), Some(account)));
        let at = items[1]["at"].as_i64().unwrap();
        assert_eq!(crate::planner::local_to_utc(&jiff::tz::TimeZone::UTC, &d2, "19:30").unwrap().0, at);
        assert!(items[1].get("rule").is_none() && items[1].get("slot_id").is_none(), "internal fields do not leak");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_proposal_the_model_does_not_fix_stays_rejected_with_its_reason_after_one_round_only() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _f, account, v, dir) = plan_env("plan-b", vec![]);
        let (d1, d2) = (day(10), day(11));
        let bad = || plan_reply("r", &[(v[0], account, d1.clone(), "18:00"), (v[1], account, d2.clone(), "18:00")]);
        let fake = Fake::new(vec![bad(), bad(), plan_reply("never asked", &[])]);
        let job = run_plan_job(&s, &fake, "UTC");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2, "never a second correction");
        let got = call(&s, &fake, "plan.get", json!({"job": job})).unwrap();
        assert_eq!(got["proposals"][0]["ok"], json!(true));
        assert_eq!(got["proposals"][1]["ok"], json!(false));
        assert!(got["proposals"][1]["reason"].as_str().unwrap().starts_with("rule never_same_hour_twice_in_row"), "{got}");
        // A failing correction call keeps the first verdicts and says so.
        let fake = Fake::new(vec![bad(), Err(ModelError::Failed("timeout".into()))]);
        let job = run_plan_job(&s, &fake, "UTC");
        let got = call(&s, &fake, "plan.get", json!({"job": job})).unwrap();
        assert!(got["reply"].as_str().unwrap().contains("correction attempt failed"), "{got}");
        assert_eq!(got["proposals"][1]["ok"], json!(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn past_times_gaps_unknown_ids_and_unapproved_variants_are_rejected_without_a_correction_round() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, account, v, dir) = plan_env("plan-c", vec![]);
        let tpl = t_of(&s, v[0]);
        let draft = lock(&s).add_variants(tpl, &[("Draft".into(), json!({"hook": "h"}))], 1).unwrap()[0];
        let items = [
            (v[0], account, day(-2), "10:00"),                       // 0 past
            (v[1], account, "2099-03-29".to_owned(), "02:30"),       // 1 DST gap (Madrid)
            (999, account, day(10), "10:00"),                        // 2 unknown variant
            (v[2], 999, day(10), "10:00"),                           // 3 unknown account
            (draft, account, day(10), "10:00"),                      // 4 not approved
            (v[0], account, "2099-10-25".to_owned(), "02:30"),       // 5 fold
            (v[0], account, "next friday".to_owned(), "noon"),       // 6 nonsense
            (v[1], account, "2099-01-15".to_owned(), "10:00"),       // 7 fine
            (v[1], account, "2099-01-16".to_owned(), "11:00"),       // 8 same variant twice
        ];
        let fake = Fake::new(vec![plan_reply("r", &items), plan_reply("must not be asked", &[])]);
        let job = run_plan_job(&s, &fake, "Europe/Madrid");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1, "none of these is an owner-rule rejection");
        let got = call(&s, &fake, "plan.get", json!({"job": job})).unwrap();
        let p = got["proposals"].as_array().unwrap();
        let why = |i: usize| p[i]["reason"].as_str().unwrap_or("").to_owned();
        assert!(why(0).contains("in the past"), "{}", why(0));
        assert!(why(1).contains("daylight-saving"), "{}", why(1));
        assert_eq!(why(2), "There is no variant 999.");
        assert_eq!(why(3), "There is no account 999.");
        assert!(why(4).contains("only an approved variant"), "{}", why(4));
        assert!(why(5).contains("daylight-saving"));
        assert!(why(6).contains("YYYY-MM-DD"));
        assert!(why(8).contains("already used earlier in this plan"), "{}", why(8));
        assert_eq!(p.iter().map(|x| x["ok"].as_bool().unwrap()).collect::<Vec<_>>(), [false, false, false, false, false, false, false, true, false]);
        assert_eq!(p[7]["at"].as_i64(), Some(4_072_150_800));
        assert!(p[1]["at"].is_null() && p[2]["variant_title"] == "", "unresolved items carry no instant or title");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn t_of(s: &Shared, variant: i64) -> i64 {
        lock(s).get_variant(variant).unwrap().unwrap().template_id
    }

    #[test]
    fn a_bad_answer_or_a_failing_model_fails_the_job_with_the_reason_and_stores_no_plan() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _f, account, v, dir) = plan_env("plan-d", vec![]);
        let many: Vec<(i64, i64, String, &str)> = (0..21).map(|i| (v[0], account, day(10 + i), "10:00")).collect();
        for reply in [Ok(json!({"reply": "x"})), plan_reply("x", &many), Err(ModelError::Failed("offline".into()))] {
            let fake = Fake::new(vec![reply]);
            let job = call(&s, &fake, "chat.plan", json!({"message": "go", "time_zone": "UTC"})).unwrap()["job"].as_i64().unwrap();
            let done = wait_job(&s, job);
            assert_eq!(done.state, "failed");
            assert!(call(&s, &fake, "plan.get", json!({"job": job})).unwrap_err().starts_with("The plan failed:"));
            assert!(lock(&s).get_plan(job).unwrap().is_none());
        }
        assert!(call(&s, &Fake::new(vec![]), "plan.get", json!({"job": 999})).unwrap_err().contains("no such plan"));
        let other = lock(&s).create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(1), 1).unwrap();
        assert!(call(&s, &Fake::new(vec![]), "plan.get", json!({"job": other})).unwrap_err().contains("no such plan"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn accepting_schedules_through_variant_schedule_once_per_proposal_and_rechecks_the_rules() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _f, account, v, dir) = plan_env("plan-e", vec![]);
        let (d1, d2) = (day(10), day(11));
        let fake = Fake::new(vec![plan_reply("r", &[(v[0], account, d1.clone(), "18:00"), (999, account, d1.clone(), "10:00"), (v[1], account, d2.clone(), "20:00")])]);
        let job = run_plan_job(&s, &fake, "UTC");
        let none = call(&s, &fake, "plan.accept", json!({"job": job, "indexes": []})).unwrap();
        assert_eq!(none["results"], json!([]));
        assert!(lock(&s).list_slots().unwrap().is_empty());
        let r = call(&s, &fake, "plan.accept", json!({"job": job, "indexes": [0, 1, 7, 0]})).unwrap();
        let res = r["results"].as_array().unwrap();
        assert_eq!((res[0]["index"].as_i64(), res[0]["ok"].as_bool(), res[0]["reason"].is_null()), (Some(0), Some(true), true));
        let slot = res[0]["slot_id"].as_i64().unwrap();
        assert_eq!((res[1]["ok"].as_bool(), res[1]["slot_id"].is_null(), res[1]["reason"].as_str()), (Some(false), true, Some("There is no variant 999.")));
        assert_eq!((res[2]["ok"].as_bool(), res[2]["reason"].as_str()), (Some(false), Some("There is no proposal 7.")));
        assert_eq!((res[3]["ok"].as_bool(), res[3]["slot_id"].as_i64()), (Some(false), Some(slot)), "the same proposal is not scheduled twice");
        assert!(res[3]["reason"].as_str().unwrap().contains("already scheduled"));
        // The slot is the one variant.schedule would have made.
        let sl = lock(&s).get_slot(slot).unwrap().unwrap();
        let at = crate::planner::local_to_utc(&jiff::tz::TimeZone::UTC, &d1, "18:00").unwrap().0;
        assert_eq!((sl.at, sl.local_hour, sl.account.as_str(), sl.title.as_str(), sl.state), (at, 18, "@cuenta", "One", pusher_core::slots::SlotState::Planned));
        assert!(sl.project_dir.join("index.html").is_file());
        let variant = lock(&s).get_variant(v[0]).unwrap().unwrap();
        assert_eq!((variant.status.as_str(), variant.slot_id), ("scheduled", Some(slot)));
        assert!(lock(&s).slot_auto_publish(slot).unwrap().is_none(), "a plan never opts into automatic publishing");
        // Asking again, even across calls, creates nothing new.
        let again = call(&s, &fake, "plan.accept", json!({"job": job, "indexes": [0]})).unwrap();
        assert_eq!(again["results"][0]["ok"], json!(false));
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1);

        // Between the plan and the accept the owner scheduled the same hour next to proposal 2: the rule is checked again.
        lock(&s).add_slot(DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@cuenta".into(), at: at + 86_400 + 3600, local_hour: 20, title: "Manual".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        let late = call(&s, &fake, "plan.accept", json!({"job": job, "indexes": [2]})).unwrap();
        assert_eq!(late["results"][0]["ok"], json!(false));
        assert!(late["results"][0]["reason"].as_str().unwrap().starts_with("rule never_same_hour_twice_in_row"), "{late}");
        assert_eq!(lock(&s).list_slots().unwrap().len(), 2, "nothing was added by the refused one");
        assert!(call(&s, &fake, "plan.accept", json!({"job": 999, "indexes": [0]})).unwrap_err().contains("no such plan"));
        assert!(call(&s, &fake, "plan.accept", json!({"job": job, "indexes": [-1]})).is_err());
        assert!(call(&s, &fake, "plan.accept", json!({"job": job})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ------------------------------------------------------------ workspaces --

    fn ctl(s: &Shared, name: &str, body: Value) -> String {
        crate::control::handle(s, &format!("{name} {body}"))
    }

    fn new_ws(s: &Shared, f: &Arc<Fake>, name: &str) -> i64 {
        call(s, f, "workspace.create", json!({"name": name})).unwrap()["id"].as_i64().unwrap()
    }

    fn slot_body(account: &str, at: i64, hour: u8, ws: Option<i64>) -> Value {
        let mut b = json!({"account": account, "at": at, "local_hour": hour, "title": "Night cut", "project_dir": "/p", "output": "/o.mp4"});
        if let Some(w) = ws {
            b["workspace"] = json!(w);
        }
        b
    }

    // S1
    #[test]
    fn a_workspace_gets_its_folders_a_root_must_be_absolute_and_the_default_lives_in_the_data_dir() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, _account, dir) = variant_env("ws-create");
        let f = Fake::new(vec![]);
        let made = call(&s, &f, "workspace.create", json!({"name": "  Cocina  "})).unwrap();
        let id = made["id"].as_i64().unwrap();
        let root = dir.join("workspaces").join(id.to_string());
        assert_eq!((made["name"].as_str(), made["root"].as_str(), made["media_dir"].as_str(), made["default"].as_bool()),
                   (Some("Cocina"), root.to_str(), root.join("media").to_str(), Some(false)));
        for sub in ["media", "projects", "renders"] {
            assert!(root.join(sub).is_dir(), "{sub}");
        }
        assert_eq!(call(&s, &f, "workspace.get", json!({"id": id})).unwrap(), made);
        // A chosen root is used as given and gets the same folders.
        let chosen = dir.join("elsewhere");
        let other = call(&s, &f, "workspace.create", json!({"name": "Otro", "root": chosen.to_str()})).unwrap();
        assert_eq!((other["root"].as_str(), other["media_dir"].as_str()), (chosen.to_str(), chosen.join("media").to_str()));
        assert!(chosen.join("projects").is_dir() && chosen.join("renders").is_dir());
        // A relative root is refused and nothing is created.
        let before = call(&s, &f, "workspace.list", json!({})).unwrap();
        assert_eq!(call(&s, &f, "workspace.create", json!({"name": "Mal", "root": "relative/dir"})).unwrap_err(), "root must be an absolute path.");
        assert_eq!(call(&s, &f, "workspace.list", json!({})).unwrap(), before);
        // The default workspace keeps the data dir as its root.
        let def = call(&s, &f, "workspace.get", json!({"id": 1})).unwrap();
        assert_eq!((def["name"].as_str(), def["root"].as_str(), def["media_dir"].as_str(), def["default"].as_bool()), (Some("Default"), dir.to_str(), dir.join("media").to_str(), Some(true)));
        assert_eq!(call(&s, &f, "workspace.get", json!({"id": 99})).unwrap_err(), "There is no such workspace.");
        call(&s, &f, "workspace.rename", json!({"id": id, "name": "Cocina 2"})).unwrap();
        assert_eq!(call(&s, &f, "workspace.get", json!({"id": id})).unwrap()["name"], "Cocina 2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S1, S4
    #[test]
    fn removing_never_touches_a_default_or_a_workspace_with_work_and_global_commands_refuse_workspace() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, _account, dir) = variant_env("ws-remove");
        let f = Fake::new(vec![]);
        assert!(call(&s, &f, "workspace.remove", json!({"id": 1})).unwrap_err().contains("default"));
        assert!(call(&s, &f, "workspace.get", json!({"id": 1})).is_ok());
        let b = new_ws(&s, &f, "B");
        call(&s, &f, "template.create", json!({"name": "T", "workspace": b})).unwrap();
        let err = call(&s, &f, "workspace.remove", json!({"id": b})).unwrap_err();
        assert!(err.contains("1 template(s)") && err.contains("only be removed when empty"), "{err}");
        assert!(call(&s, &f, "workspace.get", json!({"id": b})).is_ok(), "a refused removal leaves it");
        // Folders stay on disk after a removal, which is only for an empty workspace.
        let empty = new_ws(&s, &f, "Vacío");
        let root = dir.join("workspaces").join(empty.to_string());
        call(&s, &f, "workspace.remove", json!({"id": empty})).unwrap();
        assert_eq!(call(&s, &f, "workspace.get", json!({"id": empty})).unwrap_err(), "There is no such workspace.");
        assert!(root.join("media").is_dir(), "files on disk are never deleted");
        assert_eq!(call(&s, &f, "workspace.remove", json!({"id": 99})).unwrap_err(), "There is no such workspace.");
        // Models and usage are global: `workspace` is an unknown field there.
        for (name, body) in [("models.get", json!({"workspace": 1})), ("models.set", json!({"workspace": 1, "role": "planner", "provider": "claude", "model": "x"})),
                             ("usage.summary", json!({"workspace": 1})), ("usage.daily", json!({"workspace": 1}))] {
            let e = call(&s, &f, name, body).unwrap_err();
            assert!(e.contains("unknown field") && e.contains("workspace"), "{name}: {e}");
        }
        assert!(call(&s, &f, "models.get", json!({})).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S2, S5
    #[test]
    fn a_template_variant_job_and_slot_of_one_workspace_are_missing_from_another_and_stay_unchanged() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, account, dir) = variant_env("ws-iso");
        let f = Fake::new(vec![]);
        let b = new_ws(&s, &f, "B");
        lock(&s).link_account(b, account).unwrap();
        let v = approved_variant(&s, t, "One", "hook", json!([]));
        let at = crate::scheduler::unix_now() + 86_400;
        let slot = call(&s, &f, "variant.schedule", json!({"id": v, "account_id": account, "at": at, "local_hour": 18})).unwrap()["slot_id"].as_i64().unwrap();
        let job = lock(&s).create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(t), 1).unwrap();
        let in_b = |name: &str, mut body: Value| {
            body["workspace"] = json!(b);
            call(&s, &f, name, body)
        };
        // Missing from B...
        assert_eq!(in_b("template.get", json!({"id": t})).unwrap_err(), "There is no such template.");
        assert_eq!(in_b("template.analyze", json!({"id": t})).unwrap_err(), "There is no such template.");
        assert_eq!(in_b("variants.generate", json!({"template_id": t, "count": 1})).unwrap_err(), "There is no such template.");
        assert_eq!(in_b("variant.set_status", json!({"id": v, "status": "discarded"})).unwrap_err(), "There is no such variant.");
        assert_eq!(in_b("variant.unschedule", json!({"id": v})).unwrap_err(), "There is no such variant.");
        assert_eq!(in_b("ai.job", json!({"id": job})).unwrap_err(), "There is no such job.");
        assert_eq!(in_b("slot.set_auto_publish", json!({"id": slot, "auto_publish": null})).unwrap_err(), "There is no such slot.");
        assert_eq!(in_b("slot.publish", json!({"id": slot, "privacy_level": "SELF_ONLY"})).unwrap_err(), "There is no such slot.");
        assert_eq!(in_b("publish.status", json!({"slot_id": slot})).unwrap_err(), "There is no such slot.");
        // ...and so are the slot commands of the control channel.
        for (name, body) in [("slot.get", json!({"id": slot})), ("slot.cancel", json!({"id": slot})), ("slot.discard", json!({"id": slot})),
                             ("slot.mark_published", json!({"id": slot})), ("slot.reschedule", json!({"id": slot, "at": at + 7200, "local_hour": 19})),
                             ("slot.run_now", json!({"id": slot, "at": at + 7200, "local_hour": 19}))] {
            let mut body = body;
            body["workspace"] = json!(b);
            assert_eq!(ctl(&s, name, body), "error: There is no such slot.", "{name}");
        }
        // B's lists show none of A's rows.
        assert_eq!(in_b("template.list", json!({})).unwrap()["templates"], json!([]));
        assert_eq!(in_b("variants.list", json!({})).unwrap()["variants"], json!([]));
        assert_eq!(in_b("slots.overview", json!({})).unwrap()["slots"], json!([]));
        let id = {
            let l = lock(&s);
            let j = l.create_ai_job(DEFAULT_WORKSPACE, "generate_variants", Some(t), 5).unwrap();
            l.describe_ai_job(j, "variant_writer", "claude", "haiku", "Writing").unwrap();
            l.set_ai_job(j, "running", None, 6).unwrap();
            j
        };
        let board_ids = |v: &Value| v["columns"].as_array().unwrap().iter().flat_map(|c| c["active"].as_array().unwrap().iter().chain(c["recent"].as_array().unwrap())).map(|j| j["id"].as_i64().unwrap()).collect::<Vec<_>>();
        assert_eq!(board_ids(&call(&s, &f, "board.get", json!({})).unwrap()), [id], "the default workspace's board shows its job");
        assert!(board_ids(&in_b("board.get", json!({})).unwrap()).is_empty(), "B's board shows none of A's jobs");
        assert_eq!(ctl(&s, "slot.list", json!({"workspace": b})), "ok {\"slots\":[]}");
        // A scheduling request for A's variant from B refuses and leaves it as it was.
        assert_eq!(in_b("variant.schedule", json!({"id": v, "account_id": account, "at": at + 9 * 86_400, "local_hour": 9})).unwrap_err(), "There is no such variant.");
        // Every refused request left A's rows unchanged.
        let sl = lock(&s).get_slot(slot).unwrap().unwrap();
        assert_eq!((sl.state, sl.at, sl.local_hour), (pusher_core::slots::SlotState::Planned, at, 18));
        assert_eq!(lock(&s).get_variant(v).unwrap().unwrap().status, "scheduled");
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1);
        assert_eq!(lock(&s).get_ai_job(job).unwrap().unwrap().state, "queued");
        // A itself still sees all of it (S5: no `workspace` means the default one).
        assert_eq!(call(&s, &f, "template.get", json!({"id": t})).unwrap()["id"], t);
        assert_eq!(call(&s, &f, "template.list", json!({"workspace": 1})).unwrap()["templates"].as_array().unwrap().len(), 1);
        assert_eq!(call(&s, &f, "variants.list", json!({})).unwrap()["variants"].as_array().unwrap().len(), 1);
        assert_eq!(call(&s, &f, "ai.job", json!({"id": job})).unwrap()["id"], job);
        assert_eq!(call(&s, &f, "slots.overview", json!({})).unwrap()["slots"].as_array().unwrap().len(), 1);
        assert!(ctl(&s, "slot.get", json!({"id": slot})).starts_with("ok {"));
        assert!(ctl(&s, "slot.list", json!({})).contains("\"title\":\"One\""));
        // An unknown workspace is refused by every scoped command and creates nothing.
        for name in ["template.list", "slots.overview", "board.get", "account.list"] {
            assert_eq!(call(&s, &f, name, json!({"workspace": 99})).unwrap_err(), "There is no such workspace.", "{name}");
        }
        assert_eq!(call(&s, &f, "template.create", json!({"name": "X", "workspace": 99})).unwrap_err(), "There is no such workspace.");
        assert_eq!(ctl(&s, "slot.list", json!({"workspace": 99})), "error: There is no such workspace.");
        assert_eq!(ctl(&s, "slot.add", slot_body("@cuenta", at + 5 * 86_400, 9, Some(99))), "error: There is no such workspace.");
        assert_eq!(call(&s, &f, "template.list", json!({})).unwrap()["templates"].as_array().unwrap().len(), 1);
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S2
    #[test]
    fn a_plan_of_one_workspace_is_missing_from_another() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _fake, account, v, dir) = plan_env("ws-plan", vec![]);
        let fake = Fake::new(vec![plan_reply("One post.", &[(v[0], account, day(10), "18:00")])]);
        let job = run_plan_job(&s, &fake, "UTC");
        let b = new_ws(&s, &fake, "B");
        lock(&s).link_account(b, account).unwrap();
        assert_eq!(call(&s, &fake, "plan.get", json!({"job": job, "workspace": b})).unwrap_err(), "There is no such plan.");
        assert_eq!(call(&s, &fake, "plan.accept", json!({"job": job, "indexes": [0], "workspace": b})).unwrap_err(), "There is no such plan.");
        assert!(lock(&s).list_slots().unwrap().is_empty(), "the refused accept scheduled nothing");
        assert_eq!(lock(&s).get_variant(v[0]).unwrap().unwrap().status, "approved");
        assert!(call(&s, &fake, "plan.get", json!({"job": job})).is_ok());
        assert_eq!(call(&s, &fake, "ai.job", json!({"id": job, "workspace": b})).unwrap_err(), "There is no such job.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S3
    #[test]
    fn scheduling_and_adding_slots_need_an_account_linked_to_the_workspace_but_the_posting_rule_spans_all() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, account, dir) = variant_env("ws-link");
        let f = Fake::new(vec![]);
        let b = new_ws(&s, &f, "B");
        let tb = call(&s, &f, "template.create", json!({"name": "TB", "workspace": b, "media": [dir.join("media").join("neon street.png").to_str().unwrap()]})).unwrap()["id"].as_i64().unwrap();
        let vb = approved_variant(&s, tb, "Bee", "hook", json!([]));
        let at = crate::scheduler::unix_now() + 86_400;
        // @cuenta is linked to the default workspace only.
        let e = call(&s, &f, "variant.schedule", json!({"id": vb, "account_id": account, "at": at, "local_hour": 18, "workspace": b})).unwrap_err();
        assert_eq!(e, "@cuenta is not linked to this workspace.");
        assert!(lock(&s).list_slots().unwrap().is_empty());
        assert_eq!(lock(&s).get_variant(vb).unwrap().unwrap().status, "approved");
        assert_eq!(ctl(&s, "slot.add", slot_body("@cuenta", at, 18, Some(b))), "error: @cuenta is not linked to this workspace.");
        assert_eq!(ctl(&s, "rules.check", slot_body("@cuenta", at, 18, Some(b))), "error: @cuenta is not linked to this workspace.");
        assert!(lock(&s).list_slots().unwrap().is_empty());
        assert!(ctl(&s, "slot.add", slot_body("@ghost", at, 18, None)).starts_with("error: @ghost is not a registered account."));
        // Linked in B: it works, and the slot belongs to B.
        call(&s, &f, "workspace.link_account", json!({"workspace": b, "account": account})).unwrap();
        assert_eq!(ctl(&s, "rules.check", slot_body("@cuenta", at, 18, Some(b))), "ok {\"accepted\":true}");
        let ok = call(&s, &f, "variant.schedule", json!({"id": vb, "account_id": account, "at": at, "local_hour": 18, "workspace": b})).unwrap();
        let slot = ok["slot_id"].as_i64().unwrap();
        let root_b = dir.join("workspaces").join(b.to_string());
        assert!(lock(&s).get_slot(slot).unwrap().unwrap().output.starts_with(root_b.join("renders")), "a workspace renders into its own folder");
        assert_eq!(ctl(&s, "slot.list", json!({})), "ok {\"slots\":[]}");
        assert!(ctl(&s, "slot.list", json!({"workspace": b})).contains("\"title\":\"Bee\""));
        // The posting rule sees the same account's slots in every workspace.
        let clash = ctl(&s, "slot.add", slot_body("@cuenta", at + 90_000, 18, None));
        assert!(clash.starts_with("error: rule never_same_hour_twice_in_row:"), "{clash}");
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1, "the clash created nothing");
        assert_eq!(ctl(&s, "slot.add", slot_body("@cuenta", at + 90_000, 19, None)), "ok {\"id\":2}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S3, S5
    #[test]
    fn accounts_are_linked_where_they_are_added_and_listed_per_workspace_or_all_with_their_workspaces() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, account, dir) = variant_env("ws-acc");
        let f = Fake::new(vec![]);
        let b = new_ws(&s, &f, "B");
        let handles = |v: &Value| v["accounts"].as_array().unwrap().iter().map(|a| a["handle"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let x = call(&s, &f, "account.add", json!({"handle": "@x", "workspace": b})).unwrap()["id"].as_i64().unwrap();
        let y = call(&s, &f, "account.add", json!({"handle": "@y"})).unwrap()["id"].as_i64().unwrap();
        assert_eq!(handles(&call(&s, &f, "account.list", json!({"workspace": b})).unwrap()), ["@x"]);
        assert_eq!(handles(&call(&s, &f, "account.list", json!({"workspace": 1})).unwrap()), ["@cuenta", "@y"]);
        assert_eq!(handles(&call(&s, &f, "account.list", json!({})).unwrap()), ["@cuenta", "@x", "@y"]);
        let all = call(&s, &f, "account.list", json!({})).unwrap();
        let ws_of = |id: i64| all["accounts"].as_array().unwrap().iter().find(|a| a["id"] == id).unwrap()["workspaces"].clone();
        assert_eq!((ws_of(account), ws_of(x), ws_of(y)), (json!([1]), json!([b]), json!([1])));
        // One more link, then the account is in both.
        call(&s, &f, "workspace.link_account", json!({"workspace": b, "account": y})).unwrap();
        assert_eq!(handles(&call(&s, &f, "account.list", json!({"workspace": b})).unwrap()), ["@x", "@y"]);
        let all = call(&s, &f, "account.list", json!({})).unwrap();
        assert_eq!(all["accounts"].as_array().unwrap().iter().find(|a| a["id"] == y).unwrap()["workspaces"], json!([1, b]));
        assert_eq!(call(&s, &f, "workspace.get", json!({"id": b})).unwrap()["accounts"], json!([x, y]));
        assert_eq!(call(&s, &f, "workspace.link_account", json!({"workspace": 99, "account": y})).unwrap_err(), "There is no such workspace.");
        assert_eq!(call(&s, &f, "workspace.link_account", json!({"workspace": b, "account": 999})).unwrap_err(), "There is no such account.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S3
    #[test]
    fn unlinking_an_account_is_refused_while_the_workspace_has_planned_slots_for_it() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, account, dir) = variant_env("ws-unlink");
        let f = Fake::new(vec![]);
        let b = new_ws(&s, &f, "B");
        call(&s, &f, "workspace.link_account", json!({"workspace": b, "account": account})).unwrap();
        let at = crate::scheduler::unix_now() + 86_400;
        assert_eq!(ctl(&s, "slot.add", slot_body("@cuenta", at, 10, Some(b))), "ok {\"id\":1}");
        let e = call(&s, &f, "workspace.unlink_account", json!({"workspace": b, "account": account})).unwrap_err();
        assert!(e.contains("@cuenta has 1 planned slot(s)"), "{e}");
        assert_eq!(call(&s, &f, "account.list", json!({"workspace": b})).unwrap()["accounts"].as_array().unwrap().len(), 1, "still linked");
        // Another workspace's slots do not hold it: the default one can unlink.
        call(&s, &f, "workspace.unlink_account", json!({"workspace": 1, "account": account})).unwrap();
        assert_eq!(call(&s, &f, "account.list", json!({"workspace": 1})).unwrap()["accounts"], json!([]));
        // Once the slot is cancelled, B can unlink too.
        assert_eq!(ctl(&s, "slot.cancel", json!({"id": 1, "workspace": b})), "ok {}");
        call(&s, &f, "workspace.unlink_account", json!({"workspace": b, "account": account})).unwrap();
        assert_eq!(call(&s, &f, "account.list", json!({"workspace": b})).unwrap()["accounts"], json!([]));
        assert_eq!(call(&s, &f, "workspace.unlink_account", json!({"workspace": 99, "account": account})).unwrap_err(), "There is no such workspace.");
        let _ = std::fs::remove_dir_all(&dir);
    }
    // ---------------------------------------------------------------- metrics --

    /// A variant of `template`, scheduled by hand into a slot at `hour`, whose publish completed
    /// at `t0` with post `post` measured by `snaps` (at, views, likes, comments, shares).
    fn measured(s: &Shared, ws: i64, template: i64, title: &str, account: (i64, &str), hour: u8, t0: i64, post: i64, snaps: &[(i64, i64, i64, i64, i64)]) -> (i64, i64) {
        let variant = approved_variant(s, template, title, "hook", json!([]));
        let mut st = lock(s);
        let slot = st.add_slot(ws, &pusher_core::slots::NewSlot { account: account.1.into(), at: t0, local_hour: hour, title: title.into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        st.link_variant_slot(variant, slot).unwrap();
        let publish = st.begin_publish(slot, account.0, "PUBLIC_TO_EVERYONE", "", t0).unwrap();
        st.set_publish(publish, "complete", Some("v_pub~1"), None, false, t0).unwrap();
        st.begin_post_tracking(publish, t0, t0 + 60, &[post]).unwrap();
        for (at, views, likes, comments, shares) in snaps {
            st.add_video_snapshot(post, *at, *views, *likes, *comments, *shares).unwrap();
        }
        (variant, slot)
    }

    // S7
    #[test]
    fn the_planner_prompt_carries_what_worked_once_three_posts_are_measured_and_not_before() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, fake, account, variants, dir) = plan_env("learn-plan", vec![plan_reply("a", &[]), plan_reply("b", &[])]);
        let t = lock(&s).get_variant(variants[0]).unwrap().unwrap().template_id;
        let t0 = 1_800_000_000;
        for (i, views) in [(1, 120), (2, 80)] {
            measured(&s, DEFAULT_WORKSPACE, t, &format!("Hit{i}"), (account, "@cuenta"), 18, t0, i, &[(t0 + 86_400, views, 0, 0, 0)]);
        }
        run_plan_job(&s, &fake, "UTC");
        assert!(!fake.seen.lock().unwrap()[0].2.contains("What worked so far"), "two measured posts: nothing added");
        measured(&s, DEFAULT_WORKSPACE, t, "Hit3", (account, "@cuenta"), 9, t0, 3, &[(t0 + 86_400, 300, 0, 0, 0)]);
        run_plan_job(&s, &fake, "UTC");
        let prompt = fake.seen.lock().unwrap()[1].2.clone();
        assert!(prompt.contains("What worked so far") && prompt.contains("\"Hit3\": 300 views") && prompt.contains("- @cuenta: 09:00 300 views (1 post), 18:00 100 views (2 posts)"), "{prompt}");
        assert!(prompt.find("What worked so far") < prompt.find("Rules the owner stated"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S7
    #[test]
    fn the_variant_writer_prompt_carries_what_worked_of_the_templates_own_workspace() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, account, dir) = variant_env("learn-variants");
        assign(&s, Role::VariantWriter, Provider::Claude, "sonnet");
        let reply = || Ok(json!({"variants": [{"title": "New", "hook": "h", "beats": ["a"]}]}));
        let fake = Fake::new(vec![reply(), reply(), reply()]);
        let b = new_ws(&s, &fake, "B");
        let tb = lock(&s).create_template(b, "Other template", "", &[], 1).unwrap();
        lock(&s).set_template_state(t, "analyzed", Some(&analysis()), None, 2).unwrap();
        lock(&s).set_template_state(tb, "analyzed", Some(&analysis()), None, 2).unwrap();
        let generate = |template: i64, ws: i64| {
            let job = call(&s, &fake, "variants.generate", json!({"template_id": template, "count": 1, "workspace": ws})).unwrap()["job"].as_i64().unwrap();
            assert_eq!(wait_job(&s, job).state, "done");
        };
        let t0 = 1_800_000_000;
        for (i, views) in [(1, 40), (2, 70)] {
            measured(&s, DEFAULT_WORKSPACE, t, &format!("Old{i}"), (account, "@cuenta"), 20, t0, i, &[(t0 + 86_400, views, 0, 0, 0)]);
        }
        generate(t, DEFAULT_WORKSPACE);
        assert!(!fake.seen.lock().unwrap()[0].2.contains("What worked so far"), "two measured posts: nothing added");
        measured(&s, DEFAULT_WORKSPACE, t, "Old3", (account, "@cuenta"), 20, t0, 3, &[(t0 + 86_400, 190, 0, 0, 0)]);
        generate(t, DEFAULT_WORKSPACE);
        let prompt = fake.seen.lock().unwrap()[1].2.clone();
        assert!(prompt.contains("What worked so far") && prompt.contains("\"Old3\": 190 views") && prompt.contains("- @cuenta: 20:00 100 views (3 posts)"), "{prompt}");
        assert!(prompt.find("What worked so far") < prompt.find("Write exactly 1 variants"));
        generate(tb, b);
        assert!(!fake.seen.lock().unwrap()[2].2.contains("What worked so far"), "another workspace's template does not get these numbers");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S6
    #[test]
    fn metrics_post_reports_ids_visibility_and_snapshots_and_a_slot_of_another_workspace_is_missing() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, account, dir) = variant_env("metrics-post");
        let f = Fake::new(vec![]);
        let b = new_ws(&s, &f, "B");
        let t0 = 1_800_000_000;
        let (_, slot) = measured(&s, DEFAULT_WORKSPACE, t, "Neon", (account, "@cuenta"), 18, t0, 7123456789012345678, &[(t0 + 3600, 100, 10, 1, 0), (t0 + 86_400, 500, 50, 5, 2)]);
        let expect = json!({"slot_id": slot, "visibility": "public", "post_ids": ["7123456789012345678"], "snapshots": [
            {"post_id": "7123456789012345678", "at": t0 + 3600, "views": 100, "likes": 10, "comments": 1, "shares": 0},
            {"post_id": "7123456789012345678", "at": t0 + 86_400, "views": 500, "likes": 50, "comments": 5, "shares": 2}]});
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": slot})).unwrap(), expect);
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": slot, "workspace": 1})).unwrap(), expect);
        // A slot that was never published, and one that is still looking for its ids.
        let plain = lock(&s).add_slot(DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@cuenta".into(), at: t0, local_hour: 9, title: "x".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": plain})).unwrap(), json!({"slot_id": plain, "visibility": "none", "post_ids": [], "snapshots": []}));
        {
            let mut st = lock(&s);
            let p = st.begin_publish(plain, account, "SELF_ONLY", "", t0).unwrap();
            st.set_publish(p, "complete", Some("v_pub~2"), None, false, t0).unwrap();
            st.begin_post_tracking(p, t0, t0 + 60, &[]).unwrap();
        }
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": plain})).unwrap()["visibility"], "pending");
        // Another workspace, an unknown slot and bad requests.
        let missing = "There is no such slot.";
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": slot, "workspace": b})).unwrap_err(), missing, "answers like a slot that does not exist");
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": 9999})).unwrap_err(), missing);
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": slot, "workspace": 99})).unwrap_err(), "There is no such workspace.");
        assert!(call(&s, &f, "metrics.post", json!({"slot_id": slot, "x": 1})).unwrap_err().contains("unknown field"));
        assert!(call(&s, &f, "metrics.post", json!({})).is_err());
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": slot})).unwrap(), expect, "refused requests changed nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S6 (L7)
    #[test]
    fn metrics_post_says_untracked_for_a_completed_publish_without_tracking_and_none_without_a_completed_one() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, _t, account, dir) = variant_env("metrics-untracked");
        let f = Fake::new(vec![]);
        let t0 = 1_800_000_000;
        let (old, failed) = {
            let mut st = lock(&s);
            let mk = |st: &mut Store| st.add_slot(DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@cuenta".into(), at: t0, local_hour: 9, title: "x".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
            let old = mk(&mut st);
            let p = st.begin_publish(old, account, "PUBLIC_TO_EVERYONE", "", t0).unwrap();
            st.set_publish(p, "complete", Some("v~1"), None, false, t0).unwrap();
            let failed = mk(&mut st);
            let p = st.begin_publish(failed, account, "PUBLIC_TO_EVERYONE", "", t0).unwrap();
            st.set_publish(p, "failed", None, Some("boom"), false, t0).unwrap();
            (old, failed)
        };
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": old})).unwrap(), json!({"slot_id": old, "visibility": "untracked", "post_ids": [], "snapshots": []}));
        assert_eq!(call(&s, &f, "metrics.post", json!({"slot_id": failed})).unwrap()["visibility"], "none");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S6, S5
    #[test]
    fn metrics_overview_adds_the_latest_numbers_per_account_template_variant_and_hour_with_account_growth() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t1, a, dir) = variant_env("metrics-overview");
        let f = Fake::new(vec![]);
        let t2 = lock(&s).create_template(DEFAULT_WORKSPACE, "Day montage", "", &[], 1).unwrap();
        let o = lock(&s).add_account("@otra", "", 1, 1).unwrap();
        lock(&s).link_account(DEFAULT_WORKSPACE, o).unwrap();
        lock(&s).set_linked(a, &pusher_core::tiktok::Profile { open_id: "oa".into(), ..Default::default() }, "user.info.basic,user.info.stats,video.list", 1).unwrap();
        let b = new_ws(&s, &f, "B");
        lock(&s).link_account(b, a).unwrap();
        let t0 = 1_800_000_000;
        let (v1, _) = measured(&s, DEFAULT_WORKSPACE, t1, "One", (a, "@cuenta"), 18, t0, 101, &[(t0 + 3600, 100, 10, 1, 0), (t0 + 86_400, 500, 50, 5, 2)]);
        let (v2, _) = measured(&s, DEFAULT_WORKSPACE, t1, "Two", (a, "@cuenta"), 9, t0 + 100, 102, &[(t0 + 3700, 200, 20, 2, 1)]);
        let (v3, _) = measured(&s, DEFAULT_WORKSPACE, t2, "Three", (o, "@otra"), 18, t0 + 200, 103, &[(t0 + 3800, 1000, 100, 10, 3)]);
        // A post without any snapshot yet is not counted.
        measured(&s, DEFAULT_WORKSPACE, t2, "Unmeasured", (o, "@otra"), 3, t0 + 300, 104, &[]);
        for (at, followers, likes, videos) in [(t0 + 10, 100, 5, 3), (t0 + 20, 130, 9, 4)] {
            lock(&s).add_account_snapshot(a, at, &pusher_core::tiktok::Profile { followers: Some(followers), likes: Some(likes), videos: Some(videos), ..Default::default() }).unwrap();
        }
        let all = call(&s, &f, "metrics.overview", json!({})).unwrap();
        let totals = |posts: i64, views: i64, likes: i64, comments: i64, shares: i64| json!({"posts": posts, "views": views, "likes": likes, "comments": comments, "shares": shares});
        let with = |mut base: Value, extra: Value| {
            base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            base
        };
        assert_eq!(all["since"], Value::Null);
        assert_eq!(all["accounts"], json!([
            with(totals(2, 700, 70, 7, 3), json!({"account_id": a, "account": "@cuenta", "network": "tiktok", "metrics_scope": true, "last_refresh": null, "error": null,
                "growth": {"from": t0 + 10, "to": t0 + 20, "samples": 2, "followers": {"start": 100, "end": 130, "delta": 30}, "likes": {"start": 5, "end": 9, "delta": 4}, "videos": {"start": 3, "end": 4, "delta": 1}}})),
            with(totals(1, 1000, 100, 10, 3), json!({"account_id": o, "account": "@otra", "network": "tiktok", "metrics_scope": false, "last_refresh": null, "error": null, "growth": null})),
        ]));
        assert_eq!(all["templates"], json!([
            with(totals(2, 700, 70, 7, 3), json!({"template_id": t1, "template": "Night montage"})),
            with(totals(1, 1000, 100, 10, 3), json!({"template_id": t2, "template": "Day montage"})),
        ]));
        assert_eq!(all["variants"], json!([
            with(totals(1, 500, 50, 5, 2), json!({"variant_id": v1, "variant": "One", "template_id": t1})),
            with(totals(1, 200, 20, 2, 1), json!({"variant_id": v2, "variant": "Two", "template_id": t1})),
            with(totals(1, 1000, 100, 10, 3), json!({"variant_id": v3, "variant": "Three", "template_id": t2})),
        ]));
        assert_eq!(all["hours"], json!([with(totals(1, 200, 20, 2, 1), json!({"local_hour": 9})), with(totals(2, 1500, 150, 15, 5), json!({"local_hour": 18}))]));
        // `since` keeps the posts made from then on and the growth measured from then on.
        let late = call(&s, &f, "metrics.overview", json!({"since": t0 + 150})).unwrap();
        assert_eq!(late["since"], t0 + 150);
        assert_eq!(late["variants"].as_array().unwrap().len(), 1);
        assert_eq!((late["accounts"][0]["posts"].as_i64(), late["accounts"][1]["views"].as_i64()), (Some(0), Some(1000)));
        let g = call(&s, &f, "metrics.overview", json!({"since": t0 + 15})).unwrap()["accounts"][0]["growth"].clone();
        assert_eq!((g["samples"].as_i64(), g["followers"].clone()), (Some(1), json!({"start": 130, "end": 130, "delta": 0})));
        // Another workspace has none of these posts (its account's growth is the account's own).
        let other = call(&s, &f, "metrics.overview", json!({"workspace": b})).unwrap();
        assert_eq!((other["accounts"].as_array().unwrap().len(), other["accounts"][0]["posts"].as_i64(), other["templates"].clone(), other["variants"].clone(), other["hours"].clone()), (1, Some(0), json!([]), json!([]), json!([])));
        assert_eq!(other["accounts"][0]["growth"]["followers"]["end"], 130);
        assert_eq!(call(&s, &f, "metrics.overview", json!({"workspace": 99})).unwrap_err(), "There is no such workspace.");
        assert!(call(&s, &f, "metrics.overview", json!({"since": "x"})).unwrap_err().contains("since"));
        assert!(call(&s, &f, "metrics.overview", json!({"y": 1})).unwrap_err().contains("unknown field"));
        // Nothing yet: empty lists, not an error.
        let empty = call(&s, &f, "metrics.overview", json!({"since": t0 + 999_999})).unwrap();
        assert_eq!((empty["templates"].clone(), empty["variants"].clone(), empty["hours"].clone()), (json!([]), json!([]), json!([])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S6
    #[test]
    fn slot_and_variant_rows_carry_their_latest_numbers_or_null() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let (s, t, a, dir) = variant_env("metrics-rows");
        let f = Fake::new(vec![]);
        let t0 = 1_800_000_000;
        let (v, slot) = measured(&s, DEFAULT_WORKSPACE, t, "One", (a, "@cuenta"), 18, t0, 101, &[]);
        let row = |name: &str, key: &str, id: i64| call(&s, &f, name, json!({})).unwrap()[key].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
        assert!(row("slots.overview", "slots", slot)["metrics"].is_null() && row("variants.list", "variants", v)["metrics"].is_null(), "published but not measured yet");
        lock(&s).add_video_snapshot(101, t0 + 3600, 100, 10, 1, 0).unwrap();
        lock(&s).add_video_snapshot(101, t0 + 7200, 150, 12, 1, 1).unwrap();
        let want = json!({"at": t0 + 7200, "views": 150, "likes": 12, "comments": 1, "shares": 1});
        assert_eq!(row("slots.overview", "slots", slot)["metrics"], want);
        assert_eq!(row("variants.list", "variants", v)["metrics"], want);
        // The rest of the row is as before.
        assert_eq!(row("slots.overview", "slots", slot)["variant_title"], "One");
        let plain = lock(&s).add_slot(DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@cuenta".into(), at: t0, local_hour: 9, title: "plain".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        assert!(row("slots.overview", "slots", plain)["metrics"].is_null(), "a slot never published has none");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S4
    #[test]
    fn an_account_row_says_whether_it_was_linked_with_video_list_and_new_links_ask_for_it_by_default() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("pusher-metrics-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        set_data_dir(dir.clone());
        let s = store();
        let f = Fake::new(vec![]);
        let add = |h: &str| call(&s, &f, "account.add", json!({"handle": h})).unwrap();
        let (with, without, never) = (add("@with")["id"].as_i64().unwrap(), add("@without")["id"].as_i64().unwrap(), add("@never")["id"].as_i64().unwrap());
        let p = pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() };
        lock(&s).set_linked(with, &p, "user.info.basic,user.info.stats,video.list,video.publish", 1).unwrap();
        lock(&s).set_linked(without, &pusher_core::tiktok::Profile { open_id: "p".into(), ..p.clone() }, "user.info.basic,user.info.stats,video.publish", 1).unwrap();
        let listed = call(&s, &f, "account.list", json!({})).unwrap();
        let flags: Vec<(String, bool, String)> = listed["accounts"].as_array().unwrap().iter().map(|a| (a["handle"].as_str().unwrap().into(), a["metrics_scope"].as_bool().unwrap(), a["auth_state"].as_str().unwrap().into())).collect();
        assert_eq!(flags, [("@with".into(), true, "linked".into()), ("@without".into(), false, "linked".into()), ("@never".into(), false, "not_configured".into())], "nothing is forced into needs_relink");
        // Linking without naming scopes now includes video.list; naming them is respected.
        call(&s, &f, "account.set_oauth", json!({"id": never, "client_key": "K", "client_secret": "S"})).unwrap();
        let started = call(&s, &f, "account.link_start", json!({"id": never})).unwrap();
        assert_eq!(started["scope"], "user.info.basic,user.info.stats,video.list,video.publish");
        call(&s, &f, "account.link_cancel", json!({"id": never})).unwrap();
        let named = call(&s, &f, "account.link_start", json!({"id": never, "scopes": ["video.publish"]})).unwrap();
        assert_eq!(named["scope"], "user.info.basic,video.publish");
        call(&s, &f, "account.link_cancel", json!({"id": never})).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
