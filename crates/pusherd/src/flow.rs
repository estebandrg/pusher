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

/// The owner's consent to post a slot automatically, validated and normalised
/// (all six keys present). Same limits as `slot.publish`.
pub(crate) fn parse_auto_publish(v: &Value) -> Result<Value, String> {
    let o = only(v.as_object().ok_or("auto_publish must be an object")?, &["privacy_level", "caption", "disable_comment", "disable_duet", "disable_stitch", "ai_label"])?;
    let privacy = text(o, "privacy_level")?;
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
    Ok(json!({"privacy_level": privacy, "caption": caption, "disable_comment": flag("disable_comment", false)?, "disable_duet": flag("disable_duet", false)?,
              "disable_stitch": flag("disable_stitch", false)?, "ai_label": flag("ai_label", true)?}))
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
pub(crate) fn schedule_variant(store: &Shared, id: i64, account_id: i64, at: i64, local_hour: u8, auto: Option<Value>, now: i64) -> Result<Value, String> {
    if at < now - 60 {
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
        pusher_core::slots::check_rules(&RULES, &existing, &new).map_err(|v| format!("rule {}: {}", v.rule.name(), v.message))?;
        let slot = st.add_slot(&new).map_err(|e| e.to_string())?;
        if let Some(a) = &auto {
            st.set_slot_auto_publish(slot, Some(a))?;
        }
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
    const OURS: [&str; 36] = [
        "models.get", "models.set", "models.test", "models.suggest", "template.create", "template.list", "template.get",
        "template.analyze", "variants.generate", "variants.list", "variant.set_status", "usage.summary", "ai.job",
        "account.add", "account.list", "account.update", "account.remove", "account.set_oauth", "account.clear_oauth", "board.get", "usage.daily",
        "account.link_start", "account.link_status", "account.link_cancel", "account.unlink", "account.refresh_profile",
        "account.creator_info", "variant.schedule", "variant.unschedule", "slot.publish", "publish.status",
        "slots.overview", "slot.set_auto_publish", "chat.plan", "plan.get", "plan.accept",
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
                only(o, &["id", "account_id", "at", "local_hour", "auto_publish"])?;
                let local_hour = u8::try_from(int(o, "local_hour")?).ok().filter(|h| *h <= 23).ok_or("local_hour must be 0-23")?;
                let auto = match o.get("auto_publish") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(parse_auto_publish(v)?),
                };
                schedule_variant(store, int(o, "id")?, int(o, "account_id")?, int(o, "at")?, local_hour, auto, clock())
            }
            "slot.set_auto_publish" => {
                only(o, &["id", "auto_publish"])?;
                let auto = match o.get("auto_publish").ok_or("auto_publish must be an object or null")? {
                    Value::Null => None,
                    v => Some(parse_auto_publish(v)?),
                };
                lock(store).set_slot_auto_publish(int(o, "id")?, auto.as_ref()).map(|()| json!({}))
            }
            "slots.overview" => {
                only(o, &["from", "to"])?;
                let (from, to) = (o.get("from").and_then(Value::as_i64), o.get("to").and_then(Value::as_i64));
                let st = lock(store);
                let rows = st.list_slots().map_err(|e| e.to_string())?.iter().filter(|s| from.is_none_or(|f| s.at >= f) && to.is_none_or(|t| s.at < t)).map(|s| {
                    let variant = st.variant_for_slot(s.id).ok().flatten();
                    let template = variant.as_ref().and_then(|v| st.get_template(v.template_id).ok().flatten());
                    let publish = st.latest_publish(s.id).ok().flatten();
                    json!({"id": s.id, "account": s.account, "at": s.at, "local_hour": s.local_hour, "title": s.title, "state": s.state.as_str(),
                           "reason": s.reason, "output": s.output, "output_exists": s.output.is_file(),
                           "variant_id": variant.as_ref().map(|v| v.id), "variant_title": variant.as_ref().map(|v| v.title.clone()),
                           "template_name": template.map(|t| t.name), "auto_publish": st.slot_auto_publish(s.id).ok().flatten(),
                           "publish": publish.map(|p| json!({"status": p.status, "error": p.error, "retry": p.retry, "privacy": p.privacy}))})
                }).collect::<Vec<_>>();
                Ok(json!({"slots": rows}))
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
                    let job = s.create_ai_job("chat_plan", None, clock()).map_err(|e| e.to_string())?;
                    let _ = s.describe_ai_job(job, a.role.as_str(), a.provider.as_str(), &a.model, "Planning the calendar");
                    s.set_ai_job(job, "running", None, clock()).map_err(|e| e.to_string())?;
                    job
                };
                let (store, runner) = (store.clone(), runner.clone());
                spawn(move || crate::planner::run_plan(&store, runner.as_ref(), job, &message, &zone, crate::scheduler::unix_now));
                Ok(json!({"job": job}))
            }
            "plan.get" => {
                only(o, &["job"])?;
                crate::planner::plan_json(store, int(o, "job")?)
            }
            "plan.accept" => {
                only(o, &["job", "indexes"])?;
                let indexes: Vec<usize> = o.get("indexes").and_then(Value::as_array).ok_or("indexes must be a list")?
                    .iter().map(|v| v.as_u64().map(|n| n as usize).ok_or("indexes must be non-negative integers")).collect::<Result<_, _>>()?;
                if indexes.len() > crate::planner::MAX_PROPOSALS {
                    return Err(format!("At most {} indexes.", crate::planner::MAX_PROPOSALS));
                }
                crate::planner::accept(store, int(o, "job")?, &indexes, clock())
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
        lock(&s).add_slot(&pusher_core::slots::NewSlot { account: "@cuenta".into(), at, local_hour: 9, title: "By hand".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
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
        assert_eq!(again["slots"][0]["publish"], json!({"status": "failed", "error": "boom", "retry": true, "privacy": "SELF_ONLY"}));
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
        let other = lock(&s).create_ai_job("analyze_template", Some(1), 1).unwrap();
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
        lock(&s).add_slot(&pusher_core::slots::NewSlot { account: "@cuenta".into(), at: at + 86_400 + 3600, local_hour: 20, title: "Manual".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        let late = call(&s, &fake, "plan.accept", json!({"job": job, "indexes": [2]})).unwrap();
        assert_eq!(late["results"][0]["ok"], json!(false));
        assert!(late["results"][0]["reason"].as_str().unwrap().starts_with("rule never_same_hour_twice_in_row"), "{late}");
        assert_eq!(lock(&s).list_slots().unwrap().len(), 2, "nothing was added by the refused one");
        assert!(call(&s, &fake, "plan.accept", json!({"job": 999, "indexes": [0]})).unwrap_err().contains("no such plan"));
        assert!(call(&s, &fake, "plan.accept", json!({"job": job, "indexes": [-1]})).is_err());
        assert!(call(&s, &fake, "plan.accept", json!({"job": job})).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
