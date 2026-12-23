//! The audio of a variant: which voice, music, sound effects and captions its video gets.
//!
//! The settings live with the variant (`variants.audio`, JSON; none = the video renders as it
//! always did): `{voice: {file, words_file} | null, music: {file, volume} | null,
//! sfx: [{file, at, volume}], captions: bool}`. Every file is a path relative to the workspace's
//! media library. `variant.set_audio` changes them (only the fields named), `variant.voiceover`
//! makes the voice with Fish Audio from the variant's script and attaches it, and
//! `flow::schedule_variant` turns the settings into a `pusher_core::audio::AudioPlan` with [`plan_for`].
//!
//! A voice file always comes with its word timings, `<same stem>.words.json` (see `fish.rs`).

use crate::compose::{self, Kind};
use crate::flow::{self, Shared, int, lock, only, opt_text, text};
use crate::store::{Owned, Store, Variant};
use pusher_core::audio::{self, AudioPlan, Music, Sfx, Voice};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

const MAX_SFX: usize = 20;
const MAX_SIDECAR_BYTES: u64 = 4_000_000;
/// The library folder voiceovers are saved in.
pub(crate) const VOICE_FOLDER: &str = "voiceovers";

/// What a variant says out loud when no text is given: the hook, then each beat, as sentences.
pub(crate) fn script_text(brief: &Value) -> String {
    let hook = brief["hook"].as_str().into_iter();
    let beats = brief["beats"].as_array().into_iter().flatten().filter_map(Value::as_str);
    hook.chain(beats)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| if t.ends_with(['.', '!', '?', '…', ':', ';']) { t.to_owned() } else { format!("{t}.") })
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------ library files --

/// `rel` as a plain file of the library (never through a link) that `accept` likes:
/// its normalised relative path and its real path.
pub(crate) fn library_file(library: &Path, rel: &str, accept: &dyn Fn(&Path) -> bool, what: &str) -> Result<(String, PathBuf), String> {
    let parts = crate::still::parts(rel)?;
    let (name, dirs) = parts.split_last().ok_or_else(|| format!("“{rel}” is not {what}."))?;
    let dir = crate::still::library_folder(library, &dirs.join("/"), false).map_err(|e| if e.contains("was not found") { format!("“{rel}” was not found in the media library.") } else { e })?;
    let path = dir.join(name);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_file() => {}
        Ok(_) => return Err(format!("“{rel}” is not a plain file of the library.")),
        Err(_) => return Err(format!("“{rel}” was not found in the media library.")),
    }
    if !accept(&path) {
        return Err(format!("“{rel}” is not {what}."));
    }
    Ok((parts.join("/"), path))
}

fn is_sound(p: &Path) -> bool {
    compose::kind_of(p).is_some_and(|(k, _)| k == Kind::Audio)
}

fn sound(library: &Path, rel: &str) -> Result<(String, PathBuf), String> {
    library_file(library, rel, &is_sound, "a sound file (mp3, wav, m4a, aac, ogg, opus or flac)")
}

fn words_json(library: &Path, rel: &str) -> Result<(String, PathBuf), String> {
    library_file(library, rel, &|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json")), "a .json file")
}

fn read_sidecar(path: &Path, rel: &str) -> Result<(f64, Vec<audio::Word>), String> {
    let big = std::fs::metadata(path).map(|m| m.len() > MAX_SIDECAR_BYTES).unwrap_or(false);
    if big {
        return Err(format!("{rel}: the word timings file is too big."));
    }
    let json = std::fs::read_to_string(path).map_err(|e| format!("{rel}: {e}"))?;
    audio::parse_sidecar(&json).map_err(|e| format!("{rel}: {e}"))
}

// -------------------------------------------------------------------- plan --

fn volume(v: &Value, default: f64) -> f64 {
    v.as_f64().unwrap_or(default)
}

/// The audio plan of stored settings: files resolved inside `library`, word timings read.
/// Refuses what is gone or unusable, naming the file. Not yet checked against the video length.
pub(crate) fn plan_for(library: &Path, settings: &Value) -> Result<AudioPlan, String> {
    let mut plan = AudioPlan { captions: settings["captions"].as_bool().unwrap_or(false), ..Default::default() };
    if let Some(v) = settings.get("voice").filter(|v| !v.is_null()) {
        let (_, file) = sound(library, v["file"].as_str().unwrap_or(""))?;
        let words_rel = v["words_file"].as_str().unwrap_or("");
        let (rel, words) = words_json(library, words_rel)?;
        let (duration, words) = read_sidecar(&words, &rel)?;
        plan.voice = Some(Voice { file, words, duration });
    }
    if let Some(m) = settings.get("music").filter(|m| !m.is_null()) {
        let (_, file) = sound(library, m["file"].as_str().unwrap_or(""))?;
        let mut music = Music::new(file);
        music.volume = volume(&m["volume"], audio::DEFAULT_MUSIC_VOLUME);
        plan.music = Some(music);
    }
    for s in settings["sfx"].as_array().into_iter().flatten() {
        let (_, file) = sound(library, s["file"].as_str().unwrap_or(""))?;
        plan.sfx.push(Sfx { file, at: volume(&s["at"], f64::NAN), volume: volume(&s["volume"], 1.0) });
    }
    Ok(plan)
}

/// What can be said about a plan before the video exists: the numbers are in range, the voice fits a post.
fn check_plan(plan: &AudioPlan) -> Result<(), String> {
    if let Some(v) = &plan.voice {
        if v.duration + audio::VOICE_TAIL_SECS > compose::MAX_TOTAL {
            return Err(format!("The voiceover is too long for a {} s post ({:.1} s).", compose::MAX_TOTAL, v.duration));
        }
    }
    audio::validate(plan, compose::MAX_TOTAL)
}

// ---------------------------------------------------------------- settings --

fn empty() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("voice".into(), Value::Null);
    m.insert("music".into(), Value::Null);
    m.insert("sfx".into(), json!([]));
    m.insert("captions".into(), json!(false));
    m
}

fn is_blank(m: &Map<String, Value>) -> bool {
    m["voice"].is_null() && m["music"].is_null() && m["sfx"].as_array().is_some_and(Vec::is_empty) && m["captions"] == json!(false)
}

fn number(o: &Map<String, Value>, k: &str, required: bool) -> Result<Option<f64>, String> {
    match o.get(k) {
        None | Some(Value::Null) if !required => Ok(None),
        Some(v) => v.as_f64().map(Some).ok_or_else(|| format!("{k} must be a number")),
        None => Err(format!("{k} must be a number")),
    }
}

fn object<'a>(v: &'a Value, k: &str) -> Result<&'a Map<String, Value>, String> {
    v.as_object().ok_or_else(|| format!("{k} must be an object"))
}

pub(crate) fn parse_voice(library: &Path, v: &Value) -> Result<Value, String> {
    let o = only(object(v, "voice")?, &["file", "words_file"])?;
    let (file, path) = sound(library, text(o, "file")?)?;
    let words = match opt_text(o, "words_file")? {
        "" => {
            let default = Path::new(&file).with_extension("words.json").to_string_lossy().into_owned();
            words_json(library, &default).map_err(|_| format!("The voiceover {file} has no word timings ({default} was not found): make the voice with variant.voiceover or voice.create, or give words_file."))?.0
        }
        given => {
            if !given.to_ascii_lowercase().ends_with(".json") {
                return Err("words_file must be a .json file of word timings.".into());
            }
            words_json(library, given)?.0
        }
    };
    let _ = path;
    Ok(json!({"file": file, "words_file": words}))
}

pub(crate) fn parse_music(library: &Path, v: &Value) -> Result<Value, String> {
    let o = only(object(v, "music")?, &["file", "volume"])?;
    let (file, _) = sound(library, text(o, "file")?)?;
    Ok(json!({"file": file, "volume": number(o, "volume", false)?.unwrap_or(audio::DEFAULT_MUSIC_VOLUME)}))
}

pub(crate) fn parse_sfx(library: &Path, v: &Value) -> Result<Value, String> {
    let list = v.as_array().ok_or("sfx must be a list of {file, at, volume?}")?;
    if list.len() > MAX_SFX {
        return Err(format!("At most {MAX_SFX} sound effects."));
    }
    let mut out = Vec::new();
    for item in list {
        let o = only(object(item, "each sound effect")?, &["file", "at", "volume"])?;
        let (file, _) = sound(library, text(o, "file")?)?;
        out.push(json!({"file": file, "at": number(o, "at", true)?, "volume": number(o, "volume", false)?.unwrap_or(1.0)}));
    }
    Ok(Value::Array(out))
}

/// The settings after `req` changed the fields it names, checked as a whole. `None`: nothing is left to keep.
pub(crate) fn merged(library: &Path, current: Option<&Value>, req: &Map<String, Value>) -> Result<Option<Value>, String> {
    let mut m = current.and_then(Value::as_object).cloned().map(|mut c| {
        for (k, v) in empty() {
            c.entry(k).or_insert(v);
        }
        c
    }).unwrap_or_else(empty);
    if let Some(v) = req.get("voice") {
        m.insert("voice".into(), if v.is_null() { Value::Null } else { parse_voice(library, v)? });
    }
    if let Some(v) = req.get("music") {
        m.insert("music".into(), if v.is_null() { Value::Null } else { parse_music(library, v)? });
    }
    if let Some(v) = req.get("sfx") {
        m.insert("sfx".into(), if v.is_null() { json!([]) } else { parse_sfx(library, v)? });
    }
    if let Some(v) = req.get("captions") {
        m.insert("captions".into(), json!(v.as_bool().ok_or("captions must be true or false")?));
    }
    let all = Value::Object(m.clone());
    check_plan(&plan_for(library, &all)?).map_err(|e| if e.starts_with("Captions need") { format!("{e} Give a voice too, or set captions to false.") } else { e })?;
    Ok(if is_blank(&m) { None } else { Some(all) })
}

/// The variant, if it is this workspace's and its video is not built yet.
fn editable(st: &Store, ws: i64, id: i64) -> Result<Variant, String> {
    const NO: &str = "There is no such variant.";
    if !st.owns(ws, Owned::Variant, id).map_err(|e| e.to_string())? {
        return Err(NO.into());
    }
    let v = st.get_variant(id).map_err(|e| e.to_string())?.ok_or(NO)?;
    if st.get_template(v.template_id).map_err(|e| e.to_string())?.is_some_and(|t| t.kind == "photo") {
        return Err("A photo variant is an image: it has no audio.".into());
    }
    if v.slot_id.is_some() || ["scheduling", "rendering", "ready", "scheduled", "sent_to_inbox", "published"].contains(&v.status.as_str()) {
        return Err("This variant is already scheduled and its video is built: unschedule it (variant.unschedule) to change its audio.".into());
    }
    Ok(v)
}

fn library_of(store: &Shared, ws: i64) -> Result<PathBuf, String> {
    Ok(crate::still::workspace_dirs(store, ws)?.0)
}

// ---------------------------------------------------------------- commands --

fn set_audio(store: &Shared, ws: i64, o: &Map<String, Value>) -> Result<Value, String> {
    only(o, &["variant", "voice", "music", "sfx", "captions"])?;
    let id = int(o, "variant")?;
    let library = library_of(store, ws)?;
    let st = lock(store);
    let v = editable(&st, ws, id)?;
    if !["voice", "music", "sfx", "captions"].iter().any(|k| o.contains_key(*k)) {
        return Err("Give at least one of voice, music, sfx or captions.".into());
    }
    let audio = merged(&library, v.audio.as_ref(), o)?;
    st.set_variant_audio(id, audio.as_ref())?;
    Ok(json!({"variant": id, "audio": audio}))
}

fn opt_speed(o: &Map<String, Value>) -> Result<Option<f64>, String> {
    number(o, "speed", false)
}

/// `variant.voiceover`: speak the variant's script (or `text`) with the workspace voice provider into `voiceovers/` and attach it.
pub(crate) fn voiceover(store: &Shared, data: &Path, ws: i64, o: &Map<String, Value>) -> Result<Value, String> {
    only(o, &["variant", "voice", "text", "model", "speed", "language"])?;
    let id = int(o, "variant")?;
    let voice = text(o, "voice")?.to_owned();
    let variant = editable(&lock(store), ws, id)?;
    let given = opt_text(o, "text")?.trim();
    let spoken = if given.is_empty() { script_text(&variant.brief) } else { given.to_owned() };
    if spoken.is_empty() {
        return Err("This variant has nothing to speak (no hook or beats): pass text.".into());
    }
    let model = match opt_text(o, "model")? {
        "" => None,
        m => Some(m.to_owned()),
    };
    let req = crate::fish::CreateRequest { text: spoken.clone(), voice, model, format: "mp3".into(), speed: opt_speed(o)?, language: opt_text(o, "language")?.to_owned(), folder: VOICE_FOLDER.into(), name: String::new() };
    let library = library_of(store, ws)?;
    let made = crate::fish::produce(data, &library, &req, &pusher_core::creative::Profile::load(data, ws)?).map_err(|e| crate::fish::redact(data, &e))?;
    let (audio_file, words_file) = (made["audio"].as_str().unwrap_or(""), made["words_file"].as_str().unwrap_or(""));
    let attach = || -> Result<Option<Value>, String> {
        let st = lock(store);
        let v = editable(&st, ws, id)?;
        let audio = merged(&library, v.audio.as_ref(), json!({"voice": {"file": audio_file, "words_file": words_file}}).as_object().unwrap())?;
        st.set_variant_audio(id, audio.as_ref())?;
        Ok(audio)
    };
    let audio = attach().map_err(|e| format!("{e} The voice was saved as {audio_file} in the library but not attached."))?;
    Ok(json!({"variant": id, "audio": audio, "voice": made["voice"], "model": made["model"], "duration": made["duration"], "spoken": spoken}))
}

/// The `variant.*` audio commands. `o` has no `workspace`.
pub(crate) fn command(store: &Shared, ws: i64, name: &str, o: &Map<String, Value>) -> Result<Value, String> {
    match name {
        "variant.get" => {
            only(o, &["id"])?;
            let id = int(o, "id")?;
            flow::mine(store, ws, Owned::Variant, id, "There is no such variant.")?;
            let st = lock(store);
            let v = st.get_variant(id).map_err(|e| e.to_string())?.ok_or("There is no such variant.")?;
            Ok(flow::variant_row(&st, &v))
        }
        "variant.set_audio" => set_audio(store, ws, o),
        "variant.voiceover" => voiceover(store, &flow::data_dir()?, ws, o),
        _ => Err("unknown command".into()),
    }
}

#[cfg(test)]
#[path = "variant_audio_tests.rs"]
mod tests;
