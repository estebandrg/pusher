//! The content flow: analyse a template, write variants from it. Each step is
//! one model request. Commands return a job id at once; the work runs on a
//! thread and the GUI polls `ai.job`, so no request waits minutes on a socket.

use crate::store::{Store, Template, UsageEntry};
use pusher_core::models::{self, Assignment, ModelError, ModelRunner, Provider, Request, Role, Usage};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub const MAX_VARIANTS: u64 = 10;
const MAX_NAME: usize = 120;
const MAX_NOTES: usize = 4_000;
const MAX_MEDIA: usize = 50;

type Shared = Arc<Mutex<Store>>;

static DATA_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

pub(crate) fn data_dir() -> Result<std::path::PathBuf, String> {
    DATA_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| "The data directory is not set.".into())
}

/// Where `oauth/<id>.json` lives. Set once by the daemon at start.
pub fn set_data_dir(dir: std::path::PathBuf) {
    *DATA_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

pub(crate) fn oauth_file(id: i64) -> Result<std::path::PathBuf, String> {
    let dir = DATA_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("The data directory is not set.")?;
    Ok(dir.join("oauth").join(format!("{id}.json")))
}

/// Write credentials with owner-only permissions, never world-readable even briefly.
pub(crate) fn write_private(path: &std::path::Path, body: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().ok_or("bad path")?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(body.as_bytes()).and_then(|()| f.sync_all()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn account_json(a: &crate::store::Account) -> Value {
    // Whether credentials exist, never what they are.
    let has = oauth_file(a.id).map(|p| p.is_file()).unwrap_or(false);
    let now = crate::scheduler::unix_now();
    json!({"id": a.id, "handle": a.handle, "network": a.network, "note": a.note, "hue": a.hue, "auth_state": a.auth_state, "has_credentials": has,
           "display_name": a.display_name, "avatar_url": a.avatar_url, "followers": a.followers, "following": a.following, "likes": a.likes, "videos": a.videos,
           "scopes": a.scopes, "linked_at": a.linked_at, "stats_at": a.stats_at,
           "relink_soon": a.auth_state == "linked" && crate::tiktok::relink_soon(a.id, now),
           "link_error": crate::tiktok::last_error(a.id)})
}

/// Like `write_private`, for raw bytes (a video chunk on its way out).
pub(crate) fn write_private_bytes(path: &std::path::Path, body: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().ok_or("bad path")?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| e.to_string())?;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).map_err(|e| e.to_string())?;
    f.write_all(body).and_then(|()| f.sync_all()).map_err(|e| e.to_string())
}

fn short_secret(o: &serde_json::Map<String, Value>, k: &str) -> Result<String, String> {
    let v = o.get(k).and_then(Value::as_str).ok_or_else(|| format!("{k} must be a string"))?.trim();
    if v.is_empty() || v.chars().count() > 200 || v.chars().any(char::is_control) {
        return Err(format!("{k} must be 1-200 characters on one line."));
    }
    Ok(v.to_owned())
}
type Runner = Arc<dyn ModelRunner>;

fn lock(s: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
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

pub fn variants_prompt(t: &Template, analysis: &Value, count: u64) -> String {
    format!(
        "You write variants of short vertical videos for a social marketing tool.\n\n\
         Template: {name}\nAnalysis (follow its structure, style and rules):\n{analysis}\n\n\
         Media you may use (use ONLY these exact file names in \"media\"):\n{media}\n\n\
         Write exactly {count} variants. Each must differ from the others in hook and structure, so the same content is not \
         posted twice on one account. For each: a short title, the opening hook, the beats in order, an optional caption, \
         and the media it uses.",
        name = t.name,
        analysis = analysis,
        media = media_lines(&t.media),
    )
}

// -------------------------------------------------------------- execution --

fn assignment_for(store: &Mutex<Store>, role: Role) -> Result<Assignment, String> {
    lock(store)
        .assignments()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|a| a.role == role)
        .ok_or_else(|| format!("No model is assigned to {}. Choose one in Models.", role.label()))
}

/// Run one request for `role`, record what it used (also when it fails).
fn run_recorded(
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

pub fn run_variants(store: &Mutex<Store>, runner: &dyn ModelRunner, template_id: i64, count: u64, job: i64, now: impl Fn() -> i64) {
    let outcome = (|| -> Result<usize, String> {
        let t = lock(store).get_template(template_id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
        let analysis = t.analysis.clone().ok_or("Analyse the template first.")?;
        let a = assignment_for(store, Role::VariantWriter)?;
        let value = run_recorded(store, runner, &a, a.role.as_str(), &variants_prompt(&t, &analysis, count), &variants_schema(), "template", Some(template_id), now())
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
        lock(store).add_variants(template_id, &items, now()).map_err(|e| e.to_string())?;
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

fn text<'a>(o: &'a serde_json::Map<String, Value>, k: &str) -> Result<&'a str, String> {
    o.get(k).and_then(Value::as_str).ok_or_else(|| format!("{k} must be a string"))
}
fn int(o: &serde_json::Map<String, Value>, k: &str) -> Result<i64, String> {
    o.get(k).and_then(Value::as_i64).ok_or_else(|| format!("{k} must be an integer"))
}
fn only<'a>(o: &'a serde_json::Map<String, Value>, allowed: &[&str]) -> Result<&'a serde_json::Map<String, Value>, String> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("unknown field {k:?}")),
        None => Ok(o),
    }
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

fn template_json(t: &Template) -> Value {
    json!({"id": t.id, "name": t.name, "notes": t.notes, "media": t.media, "status": t.status,
           "analysis": t.analysis, "error": t.error, "created_at": t.created_at})
}

fn spawn<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::spawn(f);
}

/// `None` when `name` is not a flow command.
pub fn command(store: &Shared, runner: &Runner, name: &str, body: &str) -> Option<Result<Value, String>> {
    const OURS: [&str; 31] = [
        "models.get", "models.set", "models.test", "models.suggest", "template.create", "template.list", "template.get",
        "template.analyze", "variants.generate", "variants.list", "variant.set_status", "usage.summary", "ai.job",
        "account.add", "account.list", "account.update", "account.remove", "account.set_oauth", "account.clear_oauth", "board.get", "usage.daily",
        "account.link_start", "account.link_status", "account.link_cancel", "account.unlink", "account.refresh_profile",
        "account.creator_info", "variant.schedule", "variant.unschedule", "slot.publish", "publish.status",
    ];
    if !OURS.contains(&name) {
        return None;
    }
    Some((|| {
        let value: Value = if body.trim().is_empty() { json!({}) } else { serde_json::from_str(body).map_err(|e| format!("invalid JSON: {e}"))? };
        let o = value.as_object().ok_or("expected a JSON object")?;
        let clock = crate::scheduler::unix_now;
        match name {
            "models.get" => {
                only(o, &[])?;
                let assigned = lock(store).assignments().map_err(|e| e.to_string())?;
                Ok(json!({
                    "roles": Role::ALL.iter().map(|r| json!({"role": r.as_str(), "label": r.label()})).collect::<Vec<_>>(),
                    "providers": Provider::ALL.iter().map(|p| json!({"provider": p.as_str(), "installed": on_path(p.program())})).collect::<Vec<_>>(),
                    "assignments": assigned.iter().map(|a| json!({"role": a.role.as_str(), "provider": a.provider.as_str(), "model": a.model})).collect::<Vec<_>>(),
                }))
            }
            "models.set" => {
                only(o, &["role", "provider", "model"])?;
                let role = Role::parse(text(o, "role")?).ok_or("unknown role")?;
                let provider = Provider::parse(text(o, "provider")?).ok_or("unknown provider")?;
                let model = text(o, "model")?.trim().to_owned();
                models::valid_model(&model)?;
                lock(store).set_assignment(&Assignment { role, provider, model }).map_err(|e| e.to_string())?;
                Ok(json!({}))
            }
            "models.suggest" => {
                only(o, &["provider"])?;
                match Provider::parse(text(o, "provider")?).ok_or("unknown provider")? {
                    Provider::Claude => Ok(json!({"models": ["haiku", "sonnet", "opus"]})),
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
                let job = lock(store).create_ai_job("test_model", None, clock()).map_err(|e| e.to_string())?;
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
                let media: Vec<String> = o.get("media").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
                if media.len() > MAX_MEDIA || media.iter().any(|m| !m.starts_with('/') || m.len() > 1024 || m.chars().any(char::is_control)) {
                    return Err(format!("Media must be at most {MAX_MEDIA} absolute paths."));
                }
                let id = lock(store).create_template(name, notes, &media, clock()).map_err(|e| e.to_string())?;
                Ok(json!({"id": id}))
            }
            "template.list" => {
                only(o, &[])?;
                Ok(json!({"templates": lock(store).list_templates().map_err(|e| e.to_string())?.iter().map(template_json).collect::<Vec<_>>()}))
            }
            "template.get" => {
                only(o, &["id"])?;
                lock(store).get_template(int(o, "id")?).map_err(|e| e.to_string())?.map(|t| template_json(&t)).ok_or_else(|| "There is no such template.".into())
            }
            "template.analyze" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                let a = assignment_for(store, Role::TemplateAnalyst)?;
                let job = {
                    let s = lock(store);
                    let t = s.get_template(id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
                    if t.status == "analyzing" {
                        return Err("This template is already being analysed.".into());
                    }
                    s.set_template_state(id, "analyzing", None, None, clock())?;
                    let job = s.create_ai_job("analyze_template", Some(id), clock()).map_err(|e| e.to_string())?;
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
                let count = o.get("count").and_then(Value::as_u64).unwrap_or(3);
                if !(1..=MAX_VARIANTS).contains(&count) {
                    return Err(format!("count must be 1-{MAX_VARIANTS}."));
                }
                let a = assignment_for(store, Role::VariantWriter)?;
                let job = {
                    let s = lock(store);
                    let t = s.get_template(id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
                    if t.analysis.is_none() {
                        return Err("Analyse the template first.".into());
                    }
                    let job = s.create_ai_job("generate_variants", Some(id), clock()).map_err(|e| e.to_string())?;
                    let _ = s.describe_ai_job(job, a.role.as_str(), a.provider.as_str(), &a.model, &format!("Writing {count} variant(s) of “{}”", t.name));
                    s.set_ai_job(job, "running", None, clock()).map_err(|e| e.to_string())?;
                    job
                };
                let (store, runner) = (store.clone(), runner.clone());
                spawn(move || run_variants(&store, runner.as_ref(), id, count, job, crate::scheduler::unix_now));
                Ok(json!({"job": job}))
            }
            "variants.list" => {
                only(o, &["template_id"])?;
                let st = lock(store);
                let list = st.list_variants(o.get("template_id").and_then(Value::as_i64)).map_err(|e| e.to_string())?;
                let rows = list.iter().map(|v| {
                    // Where the variant is in its slot and in TikTok, so a card can show it.
                    let slot = v.slot_id.and_then(|id| st.get_slot(id).ok().flatten());
                    let publish = v.slot_id.and_then(|id| st.latest_publish(id).ok().flatten());
                    json!({"id": v.id, "template_id": v.template_id, "title": v.title, "brief": v.brief, "status": v.status, "slot_id": v.slot_id,
                           "slot": slot.map(|s| json!({"state": s.state.as_str(), "at": s.at, "account": s.account, "reason": s.reason, "output_exists": s.output.is_file()})),
                           "publish": publish.map(|p| json!({"status": p.status, "error": p.error, "retry": p.retry, "privacy": p.privacy}))})
                }).collect::<Vec<_>>();
                Ok(json!({"variants": rows}))
            }
            "variant.set_status" => {
                only(o, &["id", "status"])?;
                let status = text(o, "status")?;
                // The pipeline owns rendering/ready/scheduled/published; the owner curates the rest.
                if !["draft", "approved", "discarded"].contains(&status) {
                    return Err("The owner can set draft, approved or discarded.".into());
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
                lock(store).get_ai_job(int(o, "id")?).map_err(|e| e.to_string())?
                    .map(|j| json!({"id": j.id, "kind": j.kind, "ref_id": j.ref_id, "state": j.state, "error": j.error}))
                    .ok_or_else(|| "There is no such job.".into())
            }
            "account.add" => {
                only(o, &["handle", "note", "hue"])?;
                let id = lock(store).add_account(text(o, "handle")?, o.get("note").and_then(Value::as_str).unwrap_or(""), o.get("hue").and_then(Value::as_i64).unwrap_or(0), clock())?;
                Ok(json!({"id": id}))
            }
            "account.list" => {
                only(o, &[])?;
                let list = lock(store).list_accounts().map_err(|e| e.to_string())?;
                Ok(json!({"accounts": list.iter().map(account_json).collect::<Vec<_>>()}))
            }
            "account.update" => {
                only(o, &["id", "note", "hue"])?;
                lock(store).update_account(int(o, "id")?, o.get("note").and_then(Value::as_str).unwrap_or(""), o.get("hue").and_then(Value::as_i64).unwrap_or(0)).map(|()| json!({}))
            }
            "account.remove" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                let linked = lock(store).get_account(id).map_err(|e| e.to_string())?.is_some_and(|a| a.auth_state == "linked" || a.auth_state == "needs_relink");
                // Refuse before touching TikTok if the account still has planned slots.
                {
                    let s = lock(store);
                    if let Some(a) = s.get_account(id).map_err(|e| e.to_string())? {
                        let open = s.open_slots_for(&a.handle).map_err(|e| e.to_string())?;
                        if open > 0 {
                            return Err(format!("{} has {open} planned slot(s). Cancel or move them first.", a.handle));
                        }
                    }
                }
                let warning = if linked { crate::tiktok::unlink(store, id)? } else { crate::tiktok::link_cancel(id); None };
                lock(store).remove_account(id)?;
                if let Ok(p) = oauth_file(id) {
                    let _ = std::fs::remove_file(p);
                }
                Ok(json!({"warning": warning}))
            }
            "account.set_oauth" => {
                only(o, &["id", "client_key", "client_secret"])?;
                let id = int(o, "id")?;
                let (key, secret) = (short_secret(o, "client_key")?, short_secret(o, "client_secret")?);
                let acc = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
                if acc.auth_state == "linked" {
                    return Err("This account is linked with its current keys. Unlink it before changing them.".into());
                }
                write_private(&oauth_file(id)?, &json!({"client_key": key, "client_secret": secret}).to_string())?;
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
                let scopes: Vec<&str> = match o.get("scopes") {
                    Some(v) => v.as_array().ok_or("scopes must be a list")?.iter().map(|x| x.as_str().ok_or("scopes must be strings")).collect::<Result<_, _>>()?,
                    None => vec!["user.info.stats", "video.publish"],
                };
                crate::tiktok::start_link(store, int(o, "id")?, &scopes, clock())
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
                let warning = crate::tiktok::unlink(store, int(o, "id")?)?;
                Ok(json!({"warning": warning}))
            }
            "account.refresh_profile" => {
                only(o, &["id"])?;
                let id = int(o, "id")?;
                let state = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?.auth_state;
                if state != "linked" {
                    return Err("Only a linked account has a profile to refresh.".into());
                }
                crate::tiktok::refresh_profile(store, id, clock())?;
                Ok(json!({}))
            }
            "account.creator_info" => {
                only(o, &["id"])?;
                let i = crate::publish::creator_info(store, int(o, "id")?, clock())?;
                Ok(json!({"username": i.username, "nickname": i.nickname, "privacy_options": i.privacy_options, "comment_disabled": i.comment_disabled,
                          "duet_disabled": i.duet_disabled, "stitch_disabled": i.stitch_disabled, "max_duration_sec": i.max_duration_sec}))
            }
            "variant.schedule" => {
                only(o, &["id", "account_id", "at", "local_hour"])?;
                let (id, account_id, at) = (int(o, "id")?, int(o, "account_id")?, int(o, "at")?);
                let local_hour = u8::try_from(int(o, "local_hour")?).ok().filter(|h| *h <= 23).ok_or("local_hour must be 0-23")?;
                if at < clock() - 60 {
                    return Err("Pick a time in the future.".into());
                }
                let (variant, template, account) = {
                    let st = lock(store);
                    let v = st.get_variant(id).map_err(|e| e.to_string())?.ok_or("There is no such variant.")?;
                    if v.status != "approved" {
                        return Err(match v.status.as_str() {
                            "draft" => "Approve the variant first.".to_owned(),
                            other => format!("This variant is {other}; only an approved one can be scheduled."),
                        });
                    }
                    let t = st.get_template(v.template_id).map_err(|e| e.to_string())?.ok_or("The variant's template is gone.")?;
                    let a = st.get_account(account_id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
                    (v, t, a)
                };
                let pick = |key: &str| variant.brief[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
                let mut media: Vec<std::path::PathBuf> = pick("media").into_iter().map(Into::into).collect();
                if media.is_empty() {
                    media = template.media.iter().map(std::path::PathBuf::from).collect(); // the model picked none: use the template's own
                }
                let dir = data_dir()?;
                let (project, plan) = crate::compose::build_project(&dir.join("projects"), id, variant.brief["hook"].as_str().unwrap_or(""), &pick("beats"), &media, &crate::compose::probe)?;
                std::fs::create_dir_all(dir.join("renders")).map_err(|e| e.to_string())?;
                let new = pusher_core::slots::NewSlot { account: account.handle.clone(), at, local_hour, title: variant.title.clone(), project_dir: project.clone(), output: dir.join("renders").join(format!("variant-{id}-{at}.mp4")) };
                let outcome = (|| -> Result<i64, String> {
                    new.validate()?;
                    let st = lock(store);
                    let existing = st.list_slots().map_err(|e| e.to_string())?;
                    pusher_core::slots::check_rules(&[pusher_core::slots::Rule::NeverSameHourTwiceInRow], &existing, &new).map_err(|v| format!("rule {}: {}", v.rule.name(), v.message))?;
                    let slot = st.add_slot(&new).map_err(|e| e.to_string())?;
                    st.link_variant_slot(id, slot)?;
                    Ok(slot)
                })();
                match outcome {
                    Ok(slot) => Ok(json!({"slot_id": slot, "seconds": plan.total, "account": account.handle})),
                    Err(e) => {
                        let _ = std::fs::remove_dir_all(&project);
                        Err(e)
                    }
                }
            }
            "variant.unschedule" => {
                only(o, &["id"])?;
                let st = lock(store);
                let v = st.get_variant(int(o, "id")?).map_err(|e| e.to_string())?.ok_or("There is no such variant.")?;
                let slot = v.slot_id.ok_or("This variant is not scheduled.")?;
                st.transition_slot(slot, pusher_core::slots::SlotState::Cancelled, Some("Unscheduled by the owner."))?;
                st.sync_variants_from_slots().map_err(|e| e.to_string())?;
                Ok(json!({}))
            }
            "slot.publish" => {
                only(o, &["id", "privacy_level", "caption", "disable_comment", "disable_duet", "disable_stitch", "ai_label"])?;
                let flag = |k: &str, d: bool| o.get(k).and_then(Value::as_bool).unwrap_or(d);
                let opts = pusher_core::tiktok::PostOptions {
                    privacy_level: text(o, "privacy_level")?.to_owned(),
                    caption: o.get("caption").and_then(Value::as_str).unwrap_or("").to_owned(),
                    disable_comment: flag("disable_comment", false),
                    disable_duet: flag("disable_duet", false),
                    disable_stitch: flag("disable_stitch", false),
                    // The definition requires AI-generated content to be labelled; the owner may turn it off.
                    ai_label: flag("ai_label", true),
                };
                Ok(json!({"publish": crate::publish::start(store, int(o, "id")?, opts, clock())?}))
            }
            "publish.status" => {
                only(o, &["slot_id"])?;
                match lock(store).latest_publish(int(o, "slot_id")?).map_err(|e| e.to_string())? {
                    None => Ok(json!({"status": "none"})),
                    Some(p) => Ok(json!({"id": p.id, "status": p.status, "publish_id": p.publish_id, "privacy": p.privacy, "error": p.error, "retry": p.retry, "updated_at": p.updated_at})),
                }
            }
            "board.get" => {
                only(o, &[])?;
                let jobs = lock(store).board_jobs(80).map_err(|e| e.to_string())?;
                let one = |j: &crate::store::BoardJob| json!({"id": j.id, "kind": j.kind, "state": j.state, "error": j.error, "provider": j.provider, "model": j.model, "label": j.label, "created_at": j.created_at, "updated_at": j.updated_at});
                let mut columns: Vec<Value> = Role::ALL.iter().map(|r| r.as_str()).chain(["connection_test"]).map(|role| {
                    let mine: Vec<&crate::store::BoardJob> = jobs.iter().filter(|j| j.role.as_deref() == Some(role)).collect();
                    let (active, rest): (Vec<_>, Vec<_>) = mine.into_iter().partition(|j| j.state == "queued" || j.state == "running");
                    json!({"role": role, "active": active.into_iter().map(one).collect::<Vec<_>>(), "recent": rest.into_iter().take(4).map(one).collect::<Vec<_>>()})
                }).collect();
                // Jobs from before roles were recorded belong to no column; do not invent one.
                columns.retain(|c| c["role"] != "connection_test" || !c["active"].as_array().unwrap().is_empty() || !c["recent"].as_array().unwrap().is_empty());
                Ok(json!({"now": clock(), "columns": columns}))
            }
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
        lock(s).create_template("Night montage", "fast cuts, no voice", &["/m/clip a.mp4".into(), "/m/beat.mp3".into()], 1).unwrap()
    }

    fn call(s: &Shared, r: &Arc<Fake>, name: &str, body: Value) -> Result<Value, String> {
        let runner: Runner = r.clone();
        command(s, &runner, name, &body.to_string()).expect("a flow command")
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
        let v = variants_prompt(&t, &analysis(), 4);
        assert!(v.contains("exactly 4 variants") && v.contains("Fast montage") && v.contains("ONLY these exact file names"));
        assert!(models::check_shape(&analysis(), &analysis_schema()).is_ok());
    }

    #[test]
    fn an_analysis_runs_with_the_assigned_model_stores_the_result_and_records_usage() {
        let s = store();
        assign(&s, Role::TemplateAnalyst, Provider::Opencode, "opencode/deepseek-v4.1-flash-free");
        let id = template(&s);
        let fake = Fake::new(vec![Ok(analysis())]);
        let job = lock(&s).create_ai_job("analyze_template", Some(id), 1).unwrap();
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
        let job = lock(&s).create_ai_job("analyze_template", Some(id), 1).unwrap();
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
        let list = lock(&s).list_variants(Some(id)).unwrap();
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
        assert_eq!(got["roles"].as_array().unwrap().len(), 3);
        assert!(got["providers"][0]["installed"].is_boolean());
        assert_eq!(call(&s, &fake, "models.suggest", json!({"provider": "claude"})).unwrap()["models"], json!(["haiku", "sonnet", "opus"]));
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
        let usage = call(&s, &ok, "usage.summary", json!({"since": 0})).unwrap();
        let rows = usage["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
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
            let job = st.create_ai_job("analyze_template", Some(id), 100).unwrap();
            st.describe_ai_job(job, "template_analyst", "claude", "haiku", "Analysing “Night montage”").unwrap();
            st.set_ai_job(job, "running", None, 101).unwrap();
            let old = st.create_ai_job("generate_variants", Some(id), 50).unwrap();
            st.describe_ai_job(old, "variant_writer", "opencode", "x", "Writing 2 variant(s)").unwrap();
            st.set_ai_job(old, "failed", Some("timeout"), 60).unwrap();
            st.create_ai_job("analyze_template", Some(id), 10).unwrap(); // from before roles were recorded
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
        let t = lock(&s).create_template("Night montage", "", &[img.to_string_lossy().into_owned()], 1).unwrap();
        let account = lock(&s).add_account("@cuenta", "", 0, 1).unwrap();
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
}
