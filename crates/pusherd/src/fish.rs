//! Fish Audio client: the owner's API key, voice search and voiceover (TTS with word timings).
//!
//! The API key lives in one owner-only file in the data directory (file 0600,
//! directory 0700). It is never returned, logged or put in an error: curl gets
//! it on stdin (like TikTok's calls), never in argv.
//!
//! A voiceover is a library audio file plus a sidecar `<same stem>.words.json`
//! = `{"duration": seconds, "words": [{"text", "start", "end"}]}` (global times):
//! the contract the video composition reads.
//!
//! Audio comes from `POST /v1/tts/stream/with-timestamp` (server-sent events).
//! Per `chunk_seq` the latest event wins; the chunks are joined in sequence order
//! and each chunk's segment times are shifted by its `chunk_audio_offset_sec`.
//! Joining: mp3 and opus chunks are appended as they are (mp3 frames and Ogg
//! pages concatenate); wav chunks that each carry a RIFF header are merged into
//! one file (later headers dropped, the first one's sizes patched).

mod kokoro;
use pusher_core::creative::Profile;
use crate::flow::{self, Shared};
use crate::http::{self, Body, Request};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_MODEL: &str = "s3-pro";
/// Models offered in the app; any well-formed name is accepted.
pub const KNOWN_MODELS: [&str; 4] = ["s3-pro", "s3-pro-free", "s2.1-pro", "drama-3"];
const API_BASE: &str = "https://api.fish.audio";
const MAX_TEXT_CHARS: usize = 20_000;
const MAX_KEY_CHARS: usize = 400;
const PAGE_SIZE: u32 = 20;

// -------------------------------------------------------------------- key --

fn key_file(data_dir: &Path) -> PathBuf {
    data_dir.join("fish").join("key")
}

fn model_file(data_dir: &Path) -> PathBuf {
    data_dir.join("fish").join("model")
}

/// Save the owner's API key (replacing any earlier one).
pub fn set_key(data_dir: &Path, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARS || key.chars().any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii()) {
        return Err("That does not look like an API key: paste it as one line, without spaces.".into());
    }
    flow::write_private(&key_file(data_dir), key).map_err(|_| "Could not save the API key in the data directory.".to_owned())
}

/// Forget the key. Clearing when there is none is fine.
pub fn clear_key(data_dir: &Path) -> Result<(), String> {
    match std::fs::remove_file(key_file(data_dir)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("Could not remove the saved API key.".into()),
    }
}

/// Whether a key is saved. Never what it is.
pub fn has_key(data_dir: &Path) -> bool {
    std::fs::read_to_string(key_file(data_dir)).is_ok_and(|k| !k.trim().is_empty())
}

/// `text` without the saved key, wherever it appears.
pub fn redact(data_dir: &Path, text: &str) -> String {
    match read_key(data_dir) {
        Ok(key) => text.replace(&key, "[key]"),
        Err(_) => text.to_owned(),
    }
}

fn read_key(data_dir: &Path) -> Result<String, String> {
    std::fs::read_to_string(key_file(data_dir))
        .ok()
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .ok_or_else(|| "No Fish Audio API key is saved. Add it in Models, on the Voice (Fish Audio) panel.".into())
}

// ------------------------------------------------------------ model names --

fn valid_model(model: &str) -> Result<(), String> {
    let ok = !model.is_empty()
        && model.chars().count() <= 40
        && model.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
        && model.starts_with(|c: char| c.is_ascii_alphanumeric());
    if ok { Ok(()) } else { Err("The Fish model name must be lowercase letters, digits, dashes and dots, like s3-pro.".into()) }
}

/// The Fish model used when a request names none: the saved choice, else `s3-pro`.
pub fn default_model(data_dir: &Path) -> String {
    std::fs::read_to_string(model_file(data_dir)).ok().map(|m| m.trim().to_owned()).filter(|m| valid_model(m).is_ok()).unwrap_or_else(|| DEFAULT_MODEL.to_owned())
}

pub fn set_model(data_dir: &Path, model: &str) -> Result<(), String> {
    let model = model.trim();
    valid_model(model)?;
    flow::write_private(&model_file(data_dir), model).map_err(|_| "Could not save the Fish model in the data directory.".to_owned())
}

// --------------------------------------------------------------- endpoint --

/// Tests that drive the client point it at their fake here (same loopback rule).
#[cfg(test)]
pub(crate) static TEST_BASE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Fish's address, unless `candidate` is a loopback stand-in
/// (`http://127.0.0.1:<port>` or `http://localhost:<port>`). The flag says plain http is allowed.
pub(crate) fn base_from(candidate: Option<String>) -> (String, bool) {
    let Some(b) = candidate else { return (API_BASE.into(), false) };
    let rest = ["http://127.0.0.1:", "http://localhost:"].iter().find_map(|p| b.strip_prefix(p));
    let ok = rest.is_some_and(|r| {
        let port = r.strip_suffix('/').unwrap_or(r);
        !port.is_empty() && port.len() <= 5 && port.chars().all(|c| c.is_ascii_digit())
    });
    if ok {
        (b.trim_end_matches('/').to_owned(), true)
    } else {
        eprintln!("pusherd: ignoring PUSHER_FISH_TEST_BASE: it must be http://127.0.0.1:<port> or http://localhost:<port>");
        (API_BASE.into(), false)
    }
}

fn base() -> (String, bool) {
    #[cfg(test)]
    let forced = TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    #[cfg(not(test))]
    let forced: Option<String> = None;
    base_from(forced.or_else(|| std::env::var("PUSHER_FISH_TEST_BASE").ok()))
}

// ------------------------------------------------------------------ errors --

/// What went wrong, in plain English; never contains `key`.
fn explain(status: u16, body: &str, key: &str) -> String {
    let body = if key.is_empty() { body.to_owned() } else { body.replace(key, "[key]") };
    let message = serde_json::from_str::<Value>(&body).ok().and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned)).unwrap_or_default();
    let lower = message.to_lowercase();
    let text = match status {
        401 => "Fish Audio rejected the API key. Check it in Models (Voice) and save it again.".to_owned(),
        402 => "The Fish Audio account has no API credit left. Add credit for the API on fish.audio (app plan credits do not pay for the API), then try again.".to_owned(),
        400 if lower.contains("reference not found") => "The voice was not found in Fish Audio. Search for it again and use its exact title or id.".to_owned(),
        400 => {
            let m: String = message.chars().take(200).collect();
            format!("Fish Audio did not accept the request{}", if m.is_empty() { ".".to_owned() } else { format!(": {m}") })
        }
        404 => "Fish Audio has no voice with that id.".to_owned(),
        429 => "Fish Audio is busy (too many requests at once). Wait a moment and try again.".to_owned(),
        503 => "Fish Audio is under high load right now. Try again in a moment.".to_owned(),
        s if s >= 500 => format!("Fish Audio had a problem on its side (status {s}). Try again in a moment."),
        s => format!("Fish Audio answered with status {s}."),
    };
    if key.is_empty() { text } else { text.replace(key, "[key]") }
}

/// curl with the configuration on stdin and a response limit big enough for a long voiceover
/// (the shared client caps at 4 MiB).
fn run_curl(req: &Request<'_>) -> Result<http::Response, String> {
    use std::process::Command;
    let config = http::config(req).map_err(|_| "The request could not be built.".to_owned())?.replace("max-filesize = 4194304", "max-filesize = 268435456");
    let result = crate::stop::run(Command::new("curl").args(["--config", "-"]), Some(config.as_bytes()))
        .map_err(|e| format!("curl request failed ({e})"))?;
    let (status, out, err) = (result.status, result.stdout, String::from_utf8_lossy(&result.stderr));
    if !status.success() {
        let why: String = pusher_core::oauth::redact(err.trim()).chars().take(200).collect();
        return Err(if why.is_empty() { format!("curl exited with {status}") } else { why });
    }
    http::parse_output(&String::from_utf8_lossy(&out))
}

/// One call: `Ok(body)` for 2xx, else the explained failure.
fn call(data_dir: &Path, method: &str, path: &str, model: Option<&str>, body: Option<&str>, secs: u32) -> Result<String, String> {
    let key = read_key(data_dir)?;
    let (base, allow_http) = base();
    let url = format!("{base}{path}");
    let mut req = Request::new(method, &url, allow_http).bearer(&key).max_time(secs);
    if let Some(m) = model {
        req = req.header("model", m);
    }
    if let Some(b) = body {
        req = req.body(Body::Json(b));
    }
    let resp = run_curl(&req).map_err(|e| format!("Could not reach Fish Audio: {}", e.replace(&key, "[key]")))?;
    if !(200..300).contains(&resp.status) {
        return Err(explain(resp.status, &resp.body, &key));
    }
    Ok(resp.body)
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

// ----------------------------------------------------------------- voices --

fn valid_language(l: &str) -> Result<(), String> {
    let mut parts = l.split('-');
    let first = parts.next().unwrap_or("");
    let ok = (2..=3).contains(&first.len()) && first.chars().all(|c| c.is_ascii_alphabetic()) && parts.all(|p| (1..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()));
    if ok { Ok(()) } else { Err("The language must be a BCP-47 code like es or es-MX.".into()) }
}

fn is_voice_id(s: &str) -> bool {
    s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn voice_json(item: &Value) -> Value {
    json!({
        "id": item.get("_id").and_then(Value::as_str).unwrap_or(""),
        "title": item.get("title").and_then(Value::as_str).unwrap_or(""),
        "description": item.get("description").and_then(Value::as_str).unwrap_or(""),
        "languages": item.get("languages").cloned().filter(Value::is_array).unwrap_or(json!([])),
        "tags": item.get("tags").cloned().filter(Value::is_array).unwrap_or(json!([])),
        "author": item.pointer("/author/nickname").and_then(Value::as_str).unwrap_or(""),
    })
}

/// Voices by title and language, the public ones or only the owner's own.
pub fn search(data_dir: &Path, query: &str, language: &str, mine: bool, page: u32) -> Result<Value, String> {
    let (query, language) = (query.trim(), language.trim());
    if !language.is_empty() {
        valid_language(language)?;
    }
    if !(1..=10_000).contains(&page) {
        return Err("The page must be a number from 1.".into());
    }
    if query.chars().count() > 200 || query.chars().any(char::is_control) {
        return Err("The search text must be one line of at most 200 characters.".into());
    }
    let mut path = String::from("/model?");
    if !query.is_empty() {
        path += &format!("title={}&", encode(query));
    }
    if !language.is_empty() {
        path += &format!("language={}&", encode(language));
    }
    if mine {
        path += "self=true&";
    }
    path += &format!("page_size={PAGE_SIZE}&page_number={page}");
    let body = call(data_dir, "GET", &path, None, None, 30)?;
    let parsed: Value = serde_json::from_str(&body).map_err(|_| "Fish Audio answered with something that is not JSON.".to_owned())?;
    let items = parsed.get("items").and_then(Value::as_array).ok_or("Fish Audio returned no voice list.")?;
    let voices: Vec<Value> = items.iter().map(voice_json).collect();
    Ok(json!({"voices": voices, "page": page, "has_more": parsed.get("has_more").and_then(Value::as_bool).unwrap_or(false), "total": parsed.get("total").and_then(Value::as_u64).unwrap_or(voices.len() as u64)}))
}

/// One voice by its id.
pub fn get(data_dir: &Path, id: &str) -> Result<Value, String> {
    if !is_voice_id(id) {
        return Err("A voice id is 32 letters and digits (0-9, a-f).".into());
    }
    let body = call(data_dir, "GET", &format!("/model/{id}"), None, None, 30)?;
    let item: Value = serde_json::from_str(&body).map_err(|_| "Fish Audio answered with something that is not JSON.".to_owned())?;
    let mut v = voice_json(&item);
    v["description"] = json!(item.get("description").and_then(Value::as_str).unwrap_or(""));
    Ok(v)
}

/// A title or id to `(id, title)`. An id passes (its title is then empty: it is not looked up); a title must match one
/// voice exactly, ignoring case, among the owner's own voices first, then the public ones.
fn resolve_voice(data_dir: &Path, voice: &str) -> Result<(String, String), String> {
    if is_voice_id(voice) {
        return Ok((voice.to_ascii_lowercase(), String::new()));
    }
    let mut close: Vec<String> = Vec::new();
    for mine in [true, false] {
        let found = search(data_dir, voice, "", mine, 1)?;
        for v in found["voices"].as_array().into_iter().flatten() {
            let title = v["title"].as_str().unwrap_or("");
            if title.to_lowercase() == voice.to_lowercase() {
                return Ok((v["id"].as_str().unwrap_or("").to_owned(), title.to_owned()));
            }
            if !close.iter().any(|c| c == title) {
                close.push(title.to_owned());
            }
        }
    }
    close.truncate(5);
    Err(if close.is_empty() {
        format!("No voice is titled “{voice}” in Fish Audio. Search with voice.search or use a voice id.")
    } else {
        format!("No voice is titled “{voice}” in Fish Audio. Close titles: {}. Use one of them exactly, or a voice id.", close.iter().map(|t| format!("“{t}”")).collect::<Vec<_>>().join(", "))
    })
}

// ------------------------------------------------------------- the library --

fn folder_parts(folder: &str) -> Result<Vec<&str>, String> {
    let parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    let bad = |p: &str| p.starts_with('.') || p.chars().any(|c| c.is_control() || c == '\\') || p.chars().count() > 100;
    if parts.iter().any(|p| bad(p)) || folder.starts_with('/') {
        return Err("The folder must be a name inside the media library (no dots, no leading slash).".into());
    }
    Ok(parts)
}

/// Make `folder` inside `library`, never through a symlink.
fn ensure_folder(library: &Path, folder: &str) -> Result<PathBuf, String> {
    let mut at = library.to_path_buf();
    if !at.is_dir() {
        return Err("The media library does not exist.".into());
    }
    for part in folder_parts(folder)? {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(format!("“{part}” is not a plain folder in the library.")),
            Ok(_) => {}
            Err(_) => std::fs::create_dir(&at).map_err(|e| format!("Could not create the folder “{part}”: {e}"))?,
        }
    }
    Ok(at)
}

fn fold(c: char) -> Option<char> {
    Some(match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c if c.is_ascii_alphanumeric() => c,
        _ => return None,
    })
}

/// A file name from the words: lowercase words joined by dashes.
fn slug(text: &str) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| w.to_lowercase().chars().filter_map(fold).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect();
    let s: String = words.join("-").chars().take(48).collect();
    if s.is_empty() { "voice".into() } else { s.trim_matches('-').to_owned() }
}

/// Write `bytes` as `stem.ext`, or `stem-2.ext`, `stem-3.ext`… when taken. Returns the stem used.
fn write_new(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> Result<String, String> {
    use std::io::Write;
    for n in 1.. {
        let used = if n == 1 { stem.to_owned() } else { format!("{stem}-{n}") };
        let name = format!("{used}.{ext}");
        if dir.join(format!("{used}.words.json")).symlink_metadata().is_ok() { continue; }
        match std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(&name)) {
            Ok(mut f) => {
                f.write_all(bytes).map_err(|e| format!("Could not save {name}: {e}"))?;
                return Ok(used);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not save {name}: {e}")),
        }
    }
    unreachable!()
}

// ------------------------------------------------------------------ stream --

pub(crate) fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[derive(Default)]
struct Chunk {
    /// The audio pieces of this chunk in arrival order: the API sends a chunk's audio over several events.
    audio: Vec<Vec<u8>>,
    offset: f64,
    duration: f64,
    segments: Vec<(String, f64, f64)>,
}

/// The chunks of an event stream in sequence order: every audio piece is kept, the latest alignment of each `chunk_seq` wins.
fn parse_stream(body: &str) -> Result<Vec<Chunk>, String> {
    let mut by_seq: BTreeMap<u64, Chunk> = BTreeMap::new();
    for (index, line) in body.lines().filter_map(|l| l.strip_prefix("data:")).enumerate() {
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else { continue };
        if !event.is_object() {
            continue;
        }
        let seq = event.get("chunk_seq").and_then(Value::as_u64).unwrap_or(index as u64);
        let chunk = by_seq.entry(seq).or_default();
        if let Some(a) = event.get("audio_base64").and_then(Value::as_str) {
            let piece = b64_decode(a).ok_or("Fish Audio returned audio that could not be read.")?;
            if !piece.is_empty() {
                chunk.audio.push(piece);
            }
        }
        if let Some(o) = event.get("chunk_audio_offset_sec").and_then(Value::as_f64) {
            chunk.offset = o;
        }
        if let Some(al) = event.get("alignment").filter(|a| a.is_object()) {
            chunk.duration = al.get("audio_duration").and_then(Value::as_f64).unwrap_or(0.0);
            chunk.segments = al.get("segments").and_then(Value::as_array).into_iter().flatten().filter_map(|s| {
                Some((s.get("text")?.as_str()?.to_owned(), s.get("start")?.as_f64()?, s.get("end")?.as_f64()?))
            }).collect();
        }
    }
    Ok(by_seq.into_values().collect())
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

/// The start of the sample data of a wav file (after its `data` header), if it is one.
fn wav_data_start(b: &[u8]) -> Option<usize> {
    if b.len() < 12 || &b[..4] != b"RIFF" {
        return None;
    }
    find(b, b"data", 12).map(|p| p + 8).filter(|s| *s <= b.len())
}

fn join_audio(chunks: &[Chunk], format: &str) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    if format == "wav" {
        for (i, piece) in chunks.iter().flat_map(|c| c.audio.iter()).enumerate() {
            match (i, wav_data_start(piece)) {
                (0, _) => out.extend_from_slice(piece),
                (_, Some(start)) => out.extend_from_slice(&piece[start..]),
                (_, None) => out.extend_from_slice(piece),
            }
        }
        if let Some(start) = wav_data_start(&out) {
            let total = out.len() as u32;
            out[4..8].copy_from_slice(&(total - 8).to_le_bytes());
            out[start - 4..start].copy_from_slice(&(total - start as u32).to_le_bytes());
        }
    } else {
        for piece in chunks.iter().flat_map(|c| c.audio.iter()) {
            out.extend_from_slice(piece);
        }
    }
    out
}

// ------------------------------------------------------------------ create --

pub struct CreateRequest {
    pub text: String,
    pub voice: String,
    pub model: Option<String>,
    pub format: String,
    pub speed: Option<f64>,
    pub language: String,
    pub folder: String,
    pub name: String,
}

/// Speak `text` with a voice and save `<folder>/<slug>.<ext>` plus its `<stem>.words.json` in `library`.
#[cfg(test)]
pub fn create(data_dir: &Path, library: &Path, r: &CreateRequest) -> Result<Value, String> {
    produce(data_dir, library, r, &Profile::load(data_dir, 1)?)
}

pub fn produce(data_dir: &Path, library: &Path, r: &CreateRequest, profile: &Profile) -> Result<Value, String> {
    let text = r.text.trim();
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!("The text to speak must be 1-{MAX_TEXT_CHARS} characters."));
    }
    let voice = r.voice.trim();
    if voice.is_empty() || voice.chars().count() > 200 || voice.chars().any(char::is_control) {
        return Err("Say which voice to use: its title or its 32-character id (voice.search lists them).".into());
    }
    let ext = match r.format.as_str() {
        "mp3" => "mp3",
        "wav" => "wav",
        "opus" => "opus",
        _ => return Err("The format must be mp3, wav or opus.".into()),
    };
    if let Some(s) = r.speed.filter(|s| !(0.5..=2.0).contains(s)) {
        return Err(format!("The speed must be 0.5-2.0 (got {s})."));
    }
    let language = r.language.trim();
    if !language.is_empty() {
        valid_language(language)?;
    }
    folder_parts(&r.folder)?;
    if profile.provider() == "kokoro" {
        return kokoro::create(profile, library, r);
    }
    let model = match &r.model {
        Some(m) => m.trim().to_owned(),
        None => default_model(data_dir),
    };
    valid_model(&model)?;
    read_key(data_dir)?;

    let (id, title) = resolve_voice(data_dir, voice)?;
    let mut body = json!({"text": text, "reference_id": id, "format": ext});
    if let Some(s) = r.speed {
        body["prosody"] = json!({"speed": s});
    }
    if !language.is_empty() {
        body["language"] = json!(language);
    }
    let stream = call(data_dir, "POST", "/v1/tts/stream/with-timestamp", Some(&model), Some(&body.to_string()), 600)?;
    let chunks = parse_stream(&stream)?;
    let audio = join_audio(&chunks, ext);
    if audio.is_empty() {
        return Err("Fish Audio returned no audio.".into());
    }
    let mut words = Vec::new();
    let mut duration = 0f64;
    for c in &chunks {
        duration = duration.max(c.offset + c.duration);
        for (t, s, e) in &c.segments {
            if t.trim().is_empty() {
                continue;
            }
            let (start, end) = (c.offset + s, c.offset + e);
            duration = duration.max(end);
            words.push(json!({"text": t, "start": start, "end": end}));
        }
    }
    if words.is_empty() {
        return Err("Fish Audio returned no word timings for this audio, so nothing was saved.".into());
    }
    save(library, r, &audio, json!({"duration":duration, "words":words}), json!({"id":id,"title":title}), &model)
}

fn save(library:&Path, r:&CreateRequest, audio:&[u8], side:Value, voice:Value, model:&str) -> Result<Value,String> {
    use std::io::Write;
    let dir = ensure_folder(library, &r.folder)?;
    let ext = &r.format;
    let stem = write_new(&dir, &slug(if r.name.trim().is_empty() { r.text.trim() } else { &r.name }), ext, audio)?;
    let output = dir.join(format!("{stem}.{ext}"));
    let sidecar = dir.join(format!("{stem}.words.json"));
    let result = std::fs::File::create_new(&sidecar).and_then(|mut file| {
        file.write_all(side.to_string().as_bytes()).inspect_err(|_| { let _ = std::fs::remove_file(&sidecar); })
    });
    if let Err(e) = result {
        let _ = std::fs::remove_file(&output);
        return Err(format!("Could not save the word timings: {e}"));
    }
    let rel = |p: &Path| p.strip_prefix(library).unwrap_or(p).to_string_lossy().into_owned();
    let mut report = json!({"audio":rel(&output),"words_file":rel(&sidecar),"duration":side["duration"],"voice":voice,"model":model});
    if let Some(timing) = side.get("timing") { report["timing"] = timing.clone(); }
    Ok(report)
}

// ---------------------------------------------------------------- commands --

/// The commands of this module (not in `flow::OURS`: the key commands are for the app, never the chat).
pub(crate) const OURS: [&str; 7] = ["fish.set_key", "fish.clear_key", "fish.set_model", "fish.status", "voice.search", "voice.get", "voice.create"];

fn opt_num(o: &serde_json::Map<String, Value>, k: &str) -> Result<Option<f64>, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().map(Some).ok_or_else(|| format!("{k} must be a number")),
    }
}

/// `None` when `name` is not one of this module's commands.
pub fn command(store: &Shared, name: &str, body: &str) -> Option<Result<Value, String>> {
    if !OURS.contains(&name) {
        return None;
    }
    Some(flow::data_dir().and_then(|data| command_in(store, &data, name, body)))
}

/// `command` with the data directory given (the tests use their own).
fn command_in(store: &Shared, data: &Path, name: &str, body: &str) -> Result<Value, String> {
    let data = data.to_path_buf();
    (|| {
        let value: Value = if body.trim().is_empty() { json!({}) } else { serde_json::from_str(body).map_err(|e| format!("invalid JSON: {e}"))? };
        let mut map = value.as_object().ok_or("expected a JSON object")?.clone();
        let ws = if name.starts_with("voice.") { flow::take_workspace(store, &mut map)?.unwrap_or(crate::store::DEFAULT_WORKSPACE) } else { crate::store::DEFAULT_WORKSPACE };
        let o = &map;
        let status = |data: &Path| json!({"has_key": has_key(data), "model": default_model(data), "models": KNOWN_MODELS});
        match name {
            "fish.set_key" => {
                flow::only(o, &["key"])?;
                set_key(&data, flow::text(o, "key")?)?;
                Ok(json!({"has_key": true}))
            }
            "fish.clear_key" => {
                flow::only(o, &[])?;
                clear_key(&data)?;
                Ok(json!({"has_key": false}))
            }
            "fish.set_model" => {
                flow::only(o, &["model"])?;
                set_model(&data, flow::text(o, "model")?)?;
                Ok(json!({"model": default_model(&data)}))
            }
            "fish.status" => {
                flow::only(o, &[])?;
                Ok(status(&data))
            }
            "voice.search" => {
                flow::only(o, &["query", "language", "mine", "page"])?;
                let page = match o.get("page") {
                    None | Some(Value::Null) => 1,
                    Some(v) => v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("page must be a whole number")?,
                };
                if Profile::load(&data, ws)?.provider() == "kokoro" {
                    return kokoro::search(flow::opt_text(o,"query")?, flow::opt_text(o,"language")?, flow::opt_flag(o,"mine",false)?, page);
                }
                search(&data, flow::opt_text(o, "query")?, flow::opt_text(o, "language")?, flow::opt_flag(o, "mine", false)?, page).map_err(|e| redact(&data, &e))
            }
            "voice.get" => {
                flow::only(o, &["id"])?;
                if Profile::load(&data, ws)?.provider() == "kokoro" {
                    return kokoro::get(flow::text(o,"id")?);
                }
                get(&data, flow::text(o, "id")?).map_err(|e| redact(&data, &e))
            }
            "voice.create" => {
                flow::only(o, &["text", "voice", "model", "format", "speed", "language", "folder", "name"])?;
                let model = match flow::opt_text(o, "model")? {
                    "" => None,
                    m => Some(m.to_owned()),
                };
                let format = match flow::opt_text(o, "format")? {
                    "" => "mp3",
                    f => f,
                };
                let req = CreateRequest {
                    text: flow::text(o, "text")?.to_owned(),
                    voice: flow::text(o, "voice")?.to_owned(),
                    model,
                    format: format.to_owned(),
                    speed: opt_num(o, "speed")?,
                    language: flow::opt_text(o, "language")?.to_owned(),
                    folder: flow::opt_text(o, "folder")?.to_owned(),
                    name: flow::opt_text(o, "name")?.to_owned(),
                };
                let (library, _) = crate::still::workspace_dirs(store, ws)?;
                produce(&data, &library, &req, &Profile::load(&data, ws)?).map_err(|e| redact(&data, &e))
            }
            _ => unreachable!("listed in OURS"),
        }
    })()
}

#[cfg(test)]
#[path = "fish_tests.rs"]
pub(crate) mod tests;
