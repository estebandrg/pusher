//! What the chat agent's `create_video` takes besides its own HTML: library `assets` (images, clips
//! and sounds copied into the project) and an `audio` plan (a voice made with Fish Audio or taken from
//! the library, music, sound effects, captions). The plan is the one variants use
//! (`variant_audio::plan_for`, `compose::audio_tracks`), so both paths read library files, check
//! them and write the audio tags alike.

use crate::agent::Ctx;
use crate::{compose, fish, flow, still, variant_audio};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const MAX_ASSETS: usize = 30;
/// How long `create_video` waits for its render before it answers "still rendering".
pub(crate) const RENDER_WAIT: Duration = Duration::from_secs(300);

/// The audio tags and their CSS, ready to put in the composition.
pub(crate) struct Extra {
    pub body: String,
    pub css: String,
    pub marker: String,
}

pub(crate) struct Prepared {
    /// The final length: the requested one, or the voice plus its tail when longer.
    pub duration: f64,
    pub extra: Option<Extra>,
    /// Files to copy into `assets/`: the name there and the source.
    pub copy: Vec<(String, PathBuf)>,
    /// `{library, name}` of every listed asset.
    pub assets: Vec<Value>,
    /// What the audio plan holds, as reported to the model and the card.
    pub audio: Option<Value>,
}

fn strings(v: Option<&Value>, what: &str) -> Result<Vec<String>, String> {
    match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(|i| i.as_str().map(str::to_owned).ok_or_else(|| format!("{what} must be a list of media library paths."))).collect(),
        Some(_) => Err(format!("{what} must be a list of media library paths.")),
    }
}

/// `stem` as a file name that is safe in HTML and URLs.
fn safe_name(rel: &str) -> String {
    let p = Path::new(rel);
    let clean = |s: &str| {
        let mut out = String::new();
        for c in s.chars() {
            let c = if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' };
            if c != '-' || !out.ends_with('-') {
                out.push(c);
            }
        }
        out.trim_matches('-').chars().take(40).collect::<String>()
    };
    let stem = clean(p.file_stem().and_then(|s| s.to_str()).unwrap_or(""));
    let ext = clean(p.extension().and_then(|s| s.to_str()).unwrap_or(""));
    format!("{}.{}", if stem.is_empty() { "asset" } else { &stem }, ext)
}

/// Lives only for one chat turn. No cross-workspace cache or on-disk prompt history.
#[derive(Default)]
pub(crate) struct VideoTurn {
    pub attempts: usize,
    pub repairs: usize,
    pub failed: Option<(i64, Value)>,
    voices: std::collections::HashMap<String, Value>,
}

impl VideoTurn {
    /// Patch the model's source, not the emitted page, then run the normal
    /// asset, path, timing and HyperFrames checks again in a fresh project.
    pub fn resolve(&self, args: &Value) -> Result<Value, String> {
        let Some(step) = args.get("repair_step") else { return Ok(args.clone()) };
        let (_, source) = self.failed.as_ref().filter(|(id, _)| Some(*id) == step.as_i64())
            .ok_or("Only the latest failed video in this request can be repaired.")?;
        let fields = flow::only(args.as_object().unwrap(), &["repair_step", "edits", "append_css"])?;
        let mut video = source.clone();
        if let Some(changes) = fields.get("edits") {
            let edits = changes.as_array().filter(|a| a.len() <= 20).ok_or("edits must contain at most 20 changes")?;
            for edit in edits {
                let field = edit["field"].as_str().filter(|s| matches!(*s, "html" | "css" | "script"))
                    .ok_or("Edit only html, css or script.")?;
                let from = edit["find"].as_str().filter(|s| !s.is_empty()).ok_or("find must be non-empty")?;
                let to = edit["replace"].as_str().ok_or("replace must be text")?;
                let target = if let Some(id) = edit.get("scene") {
                    video["scenes"].as_array_mut().and_then(|ss|ss.iter_mut().find(|s|s["id"] == *id)).ok_or("Unknown scene id.")?
                } else { &mut video };
                let original = target[field].as_str().unwrap_or("");
                if original.matches(from).count() != 1 { return Err("Each edit must match exactly once.".into()); }
                target[field] = json!(original.replacen(from, to, 1));
            }
        }
        if let Some(css) = fields.get("append_css") {
            let extra = css.as_str().ok_or("append_css must be text")?;
            video["css"] = json!(format!("{}\n{}", video["css"].as_str().unwrap_or(""), extra));
        }
        if video == *source { return Err("A repair must change the source.".into()); }
        Ok(video)
    }
}

fn voice_key(r: &fish::CreateRequest) -> String {
    json!([r.text.trim(),r.voice.trim(),r.model,r.speed,r.language.trim(),r.format]).to_string()
}

#[test]
fn voice_cache_distinguishes_performance_and_script_changes() {
    let mut r = fish::CreateRequest { text:"One".into(), voice:"Ana".into(), model:Some("s3".into()),
        format:"mp3".into(), speed:None, language:"es".into(), folder:String::new(), name:String::new() };
    let first = voice_key(&r);
    r.speed = Some(1.2);
    assert_ne!(voice_key(&r), first);
    r.speed = None;
    r.text = "Two".into();
    assert_ne!(voice_key(&r), first);
}

/// Resolve `assets` and `audio` of a `create_video` call. Nothing is written; the only side effect
/// is the Fish call for a voice made from text, done after every library path was checked.
pub(crate) fn prepare(ctx: &Ctx, a: &Value, requested: f64, turn: &mut VideoTurn) -> Result<Prepared, String> {
    let listed = strings(a.get("assets"), "assets")?;
    let audio_map = match a.get("audio") {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(_) => return Err("audio must be an object: {voice?, music?, sfx?, captions?}.".into()),
    };
    let mut prepared = Prepared { duration: requested, extra: None, copy: Vec::new(), assets: Vec::new(), audio: None };
    if listed.is_empty() && audio_map.is_none() {
        return Ok(prepared);
    }
    if listed.len() > MAX_ASSETS {
        return Err(format!("assets lists at most {MAX_ASSETS} files."));
    }
    let library = still::workspace_dirs(&ctx.store, ctx.ws)?.0;
    let is_media = |p: &Path| compose::kind_of(p).is_some();
    let mut sources: Vec<(String, PathBuf)> = Vec::new();
    for rel in &listed {
        let (norm, path) = variant_audio::library_file(&library, rel, &is_media, "an image, video or sound file of the library")?;
        if !sources.iter().any(|(n, _)| *n == norm) {
            sources.push((norm, path));
        }
    }

    let mut sounds: Vec<compose::SoundFile> = Vec::new();
    if let Some(m) = audio_map {
        let (tracks, files, total, report) = audio_part(ctx, &library, m, requested, turn)?;
        let mut body = String::new();
        let mut css = compose::write_tracks(&tracks, None, &mut body, compose::CaptionLayer::Agent);
        let (_, height) = pusher_core::creative::Profile::load(&ctx.videos_base, ctx.ws)?.dimensions();
        if height != 1920 {
            css = css.replace("bottom: 520px", &format!("bottom: {}px",height / 7)).replace("font-size: 68px", "font-size: 54px");
        }
        prepared.extra = Some(Extra { body, css, marker: compose::marker_attr(&tracks) });
        prepared.duration = total;
        prepared.audio = Some(report);
        sounds = files;
    }
    let mut used: Vec<String> = sounds.iter().map(|(n, ..)| n.clone()).collect();
    for (name, src, _) in sounds {
        prepared.copy.push((name, src));
    }
    for (rel, path) in sources {
        let base = safe_name(&rel);
        let (stem, ext) = base.rsplit_once('.').map(|(s, e)| (s.to_owned(), e.to_owned())).unwrap_or((base.clone(), String::new()));
        let mut name = base.clone();
        let mut n = 2;
        while used.contains(&name) {
            name = format!("{stem}-{n}.{ext}");
            n += 1;
        }
        used.push(name.clone());
        prepared.assets.push(json!({"library": rel, "name": format!("assets/{name}")}));
        prepared.copy.push((name, path));
    }
    Ok(prepared)
}

type AudioPart = (compose::Tracks, Vec<compose::SoundFile>, f64, Value);

fn audio_part(ctx: &Ctx, library: &Path, m: &Map<String, Value>, requested: f64, turn: &mut VideoTurn) -> Result<AudioPart, String> {
    let o = flow::only(m, &["voice", "music", "sfx", "captions"])?;
    let mut req = Map::new();
    let make = match o.get("voice").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => {
            let vo = v.as_object().ok_or("voice must be an object: {text, voice, speed?, language?, model?} or {file, words_file?}")?;
            if vo.contains_key("text") {
                let vo = flow::only(vo, &["text", "voice", "speed", "language", "model"])?;
                Some(vo)
            } else {
                req.insert("voice".into(), variant_audio::parse_voice(library, v)?);
                None
            }
        }
    };
    if let Some(v) = o.get("music").filter(|v| !v.is_null()) {
        req.insert("music".into(), variant_audio::parse_music(library, v)?);
    }
    if let Some(v) = o.get("sfx").filter(|v| !v.is_null()) {
        req.insert("sfx".into(), variant_audio::parse_sfx(library, v)?);
    }
    let captions = match o.get("captions") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or("captions must be true or false")?,
    };
    req.insert("captions".into(), json!(captions));
    if captions && make.is_none() && !req.contains_key("voice") {
        return Err("Captions need a voice: give audio.voice (text and voice, or a library file with its words) or turn captions off.".into());
    }
    let mut voice_report = Value::Null;
    let mut saved = String::new();
    if let Some(vo) = make {
        let text = flow::text(vo, "text")?.to_owned();
        let voice = flow::text(vo, "voice").map_err(|_| "audio.voice.voice must name a voice from voice.search, or default for Kokoro.".to_owned())?.to_owned();
        let speed = match vo.get("speed") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_f64().ok_or("speed must be a number")?),
        };
        let opt = |k: &str| -> Result<String, String> { flow::opt_text(vo, k).map(str::to_owned) };
        let model = match opt("model")?.as_str() {
            "" => None,
            m => Some(m.to_owned()),
        };
        let data = flow::data_dir()?;
        let profile = pusher_core::creative::Profile::load(&data, ctx.ws)?;
        let model = if profile.provider() == "fish" { Some(model.unwrap_or_else(|| fish::default_model(&data))) } else { model };
        let r = fish::CreateRequest { text: text.clone(), voice, model, format: "mp3".into(), speed, language: opt("language")?, folder: variant_audio::VOICE_FOLDER.into(), name: String::new() };
        let key = json!([profile.provider(),profile.get("speaker"),profile.get("alignment"),voice_key(&r)]).to_string();
        let cached = turn.voices.get(&key).filter(|v| variant_audio::parse_voice(library,
            &json!({"file":v["audio"], "words_file":v["words_file"]})).is_ok());
        let (made, reused) = if let Some(made) = cached {
            (made.clone(), true)
        } else {
            crate::stop::check()?;
            let made = fish::produce(&data, library, &r, &profile)
                .map_err(|e| format!("The voice could not be made, so no video was created: {}", fish::redact(&data, &e)))?;
            turn.voices.insert(key, made.clone());
            (made, false)
        };
        let (file, words) = (made["audio"].as_str().unwrap_or("").to_owned(), made["words_file"].as_str().unwrap_or("").to_owned());
        req.insert("voice".into(), json!({"file": file, "words_file": words}));
        voice_report = json!({"made": !reused, "reused": reused, "title": made["voice"]["title"], "id": made["voice"]["id"], "file": file, "words_file": words, "model": made["model"], "spoken": text, "provider": profile.provider(), "timing": made["timing"].as_str().unwrap_or("provider")});
        saved = format!(" The voice was saved as {file} in the library.");
    } else if let Some(v) = req.get("voice") {
        voice_report = json!({"made": false, "title": null, "id": null, "file": v["file"], "words_file": v["words_file"]});
    }
    let after = |e: String| format!("{e}{saved}");
    let settings = variant_audio::merged(library, None, &req).map_err(after)?.ok_or("The audio plan is empty.")?;
    let plan = variant_audio::plan_for(library, &settings).map_err(after)?;
    let (tracks, sounds, total) = compose::audio_tracks(&plan, &|| Ok(requested), &ctx.probe).map_err(after)?;
    if let (Some(t), Value::Object(r)) = (&tracks.voice, &mut voice_report) {
        r.insert("duration".into(), json!((t.duration * 1000.0).round() / 1000.0));
    }
    let report = json!({
        "voice": voice_report,
        "music": settings["music"],
        "sfx": settings["sfx"],
        "captions": captions,
        "requested_duration": requested,
        "final_duration": total,
    });
    Ok((tracks, sounds, total, report))
}

/// Every `assets/<name>` the page names must be a file that was copied.
pub(crate) fn check_asset_names(parts: &[&str], known: &[String]) -> Result<(), String> {
    for text in parts {
        let mut rest = *text;
        while let Some(at) = rest.find("assets/") {
            let tail = &rest[at + 7..];
            let end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')).unwrap_or(tail.len());
            let name = &tail[..end];
            if !name.is_empty() && !known.iter().any(|k| k == name) {
                let list = if known.is_empty() { "none (list library files in `assets`)".to_owned() } else { known.join(", ") };
                return Err(format!("The page uses assets/{name}, which is not one of the video's files. Available: {list}."));
            }
            rest = &tail[end..];
        }
    }
    Ok(())
}

fn levels(path: &Path) -> Option<Value> {
    let out = crate::stop::output(std::process::Command::new("ffmpeg")
        .args(["-nostdin","-hide_banner","-i"]).arg(path)
        .args(["-vn","-af","volumedetect","-f","null","-"])).ok()?;
    if !out.status.success() { return None; }
    let log = String::from_utf8_lossy(&out.stderr);
    let db = |label: &str| log.rsplit_once(label)?.1.split_whitespace().next()?.parse::<f64>().ok();
    let peak = db("max_volume:")?;
    Some(json!({"peak_db":peak, "mean_db":db("mean_volume:")?, "near_silent":peak <= -60., "low_headroom":peak >= -0.1}))
}

/// Facts about a rendered mp4, read with ffprobe.
pub(crate) fn measure_output(path: &Path) -> Result<Value, String> {
    let out = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type,width,height:format=duration,size", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("ffprobe could not run: {e}"))?;
    if !out.status.success() {
        return Err("ffprobe could not read the rendered video.".into());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe answered something unreadable: {e}"))?;
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let video = streams.iter().find(|s| s["codec_type"] == "video");
    let duration = v["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).map(|d| (d * 1000.0).round() / 1000.0);
    Ok(json!({
        "duration": duration,
        "width": video.and_then(|s| s["width"].as_i64()),
        "height": video.and_then(|s| s["height"].as_i64()),
        "has_audio": streams.iter().any(|s| s["codec_type"] == "audio"),
        "levels": if streams.iter().any(|s|s["codec_type"]=="audio") { levels(path) } else { None },
        "size_bytes": v["format"]["size"].as_str().and_then(|s| s.parse::<u64>().ok()),
    }))
}

/// Wait until the job leaves the queue or `wait` passes. `Ok(Some(..))` = ready, `Ok(None)` = still running.
pub(crate) fn wait_for_render(ctx: &Ctx, id: i64, wait: Duration) -> Result<Option<()>, String> {
    let start = std::time::Instant::now();
    loop {
        crate::stop::check()?;
        let state = flow::lock(&ctx.store).state(id).map_err(|e| e.to_string())?;
        match state {
            Some((s, error)) => match s.as_str() {
                "ready" => return Ok(Some(())),
                "failed" => return Err(error.unwrap_or_else(|| "the render failed".into())),
                _ => {}
            },
            None => return Err("The render job is gone.".into()),
        }
        if start.elapsed() >= wait {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100).min(wait));
    }
}
