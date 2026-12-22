//! OpenAI Images client and the photos-creator role (key storage, generation).
//!
//! The API key lives in one owner-only file in the data directory (file 0600,
//! directory 0700). It is never returned, logged or put in an error: curl gets
//! it on stdin (like TikTok's calls), never in argv.

use crate::http::{self, Body, Request};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const DEFAULT_SIZE: &str = "1024x1536";
pub const MAX_PHOTOS: u32 = 10;
const API_BASE: &str = "https://api.openai.com";
const MAX_PROMPT_CHARS: usize = 4000;
const MAX_KEY_CHARS: usize = 400;
const MAX_SIDE: u32 = 3840;

// -------------------------------------------------------------------- key --

fn key_file(data_dir: &Path) -> PathBuf {
    data_dir.join("openai").join("key")
}

/// Save the owner's API key (replacing any earlier one).
pub fn set_key(data_dir: &Path, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARS || key.chars().any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii()) {
        return Err("That does not look like an API key: paste it as one line, without spaces.".into());
    }
    crate::flow::write_private(&key_file(data_dir), key).map_err(|_| "Could not save the API key in the data directory.".to_owned())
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

/// `text` without the saved key, wherever it appears: a message that may reach the chat goes through here.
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
        .ok_or_else(|| "No OpenAI API key is saved. Add it in Models, on the Photos creator row.".into())
}

// --------------------------------------------------------------- endpoint --

/// Tests that drive the daemon's commands point the client at their fake here (same loopback rule),
/// without touching the process environment the Images tests share.
#[cfg(test)]
pub(crate) static TEST_BASE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// OpenAI's address, unless `PUSHER_OPENAI_TEST_BASE` points at a loopback
/// stand-in (`http://127.0.0.1:<port>` or `http://localhost:<port>`).
fn base() -> (String, bool) {
    #[cfg(test)]
    let from_env = TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or(()).or_else(|()| std::env::var("PUSHER_OPENAI_TEST_BASE").map_err(|_| ()));
    #[cfg(not(test))]
    let from_env = std::env::var("PUSHER_OPENAI_TEST_BASE");
    match from_env {
        Ok(b) => {
            let ok = ["http://127.0.0.1:", "http://localhost:"].iter().any(|p| b.starts_with(p)) && !b.contains('@');
            if ok {
                (b.trim_end_matches('/').to_owned(), true)
            } else {
                eprintln!("pusherd: ignoring PUSHER_OPENAI_TEST_BASE: it must be http://127.0.0.1:<port> or http://localhost:<port>");
                (API_BASE.into(), false)
            }
        }
        Err(_) => (API_BASE.into(), false),
    }
}

// ------------------------------------------------------------- validation --

fn valid_size(size: &str) -> Result<(), String> {
    let bad = || format!("The size must be WIDTHxHEIGHT with both multiples of 16 and at most {MAX_SIDE}, like {DEFAULT_SIZE}.");
    let (w, h) = size.split_once('x').ok_or_else(bad)?;
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| s.chars().all(|c| c.is_ascii_digit()) && *n >= 16 && *n <= MAX_SIDE && n % 16 == 0);
    match (side(w), side(h)) {
        (Some(_), Some(_)) => Ok(()),
        _ => Err(bad()),
    }
}

fn extension(format: &str) -> Result<&'static str, String> {
    match format {
        "png" => Ok("png"),
        "jpeg" => Ok("jpeg"),
        "webp" => Ok("webp"),
        _ => Err("The file type must be png, jpeg or webp.".into()),
    }
}

/// The library folder as a safe relative path: real names only, no dot
/// folders, no `..`.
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

/// A file name from the description: lowercase words joined by dashes.
fn slug(prompt: &str) -> String {
    let words: Vec<String> = prompt
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| w.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect();
    let s: String = words.join("-").chars().take(48).collect();
    if s.is_empty() { "photo".into() } else { s.trim_matches('-').to_owned() }
}

/// Write `bytes` as `slug.ext`, or `slug-2.ext`, `slug-3.ext`… when taken.
fn write_new(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    for n in 1.. {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
        let path = dir.join(&name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(bytes).map_err(|e| format!("Could not save {name}: {e}"))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not save {name}: {e}")),
        }
    }
    unreachable!()
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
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

// ------------------------------------------------------------------ errors --

/// What went wrong, in plain English; never contains `key`.
fn explain(status: u16, body: &str, key: &str) -> String {
    // The key goes before anything is cut or quoted: a half-cut key would no longer match.
    let body = if key.is_empty() { body.to_owned() } else { body.replace(key, "[key]") };
    let detail = serde_json::from_str::<Value>(&body).ok().and_then(|v| {
        let e = v.get("error")?;
        Some((e.get("code").and_then(Value::as_str).unwrap_or("").to_owned(), e.get("message").and_then(Value::as_str).unwrap_or("").to_owned()))
    });
    let (code, message) = detail.unwrap_or_default();
    let policy = code.contains("moderation") || code.contains("content_policy") || message.contains("safety system") || message.contains("content policy");
    let text = if status == 401 {
        "OpenAI rejected the API key. Check it in Models (Photos creator) and save it again.".to_owned()
    } else if policy {
        "OpenAI refused this request because of its content policy. Describe the photo differently and try again.".to_owned()
    } else if status == 429 {
        if code.contains("quota") || message.contains("quota") || message.contains("billing") {
            "The OpenAI account has no credit or quota left. Check its billing, then try again.".to_owned()
        } else {
            "OpenAI is limiting requests right now (rate limit). Wait a minute and try again.".to_owned()
        }
    } else if status == 403 {
        "OpenAI says this key may not use that image model. The organization may need to be verified for it.".to_owned()
    } else if status == 404 || code == "model_not_found" {
        "OpenAI does not know that model. Choose another image model in Models (Photos creator).".to_owned()
    } else if status == 400 {
        let m: String = message.chars().take(200).collect();
        format!("OpenAI did not accept the request{}", if m.is_empty() { ".".to_owned() } else { format!(": {m}") })
    } else if status >= 500 {
        format!("OpenAI had a problem on its side (status {status}). Try again in a moment.")
    } else {
        format!("OpenAI answered with status {status}.")
    };
    if key.is_empty() { text } else { text.replace(key, "[key]") }
}

// --------------------------------------------------------------- generate --

/// Ask OpenAI for `n` photos and save them into `folder` of `library_dir`.
/// Returns the saved files, in order.
#[allow(clippy::too_many_arguments)]
pub fn generate_photos(
    data_dir: &Path,
    model: &str,
    prompt: &str,
    n: u32,
    size: &str,
    quality: &str,
    format: &str,
    library_dir: &Path,
    folder: &str,
) -> Result<Vec<PathBuf>, String> {
    pusher_core::models::valid_assignment(pusher_core::models::Role::PhotosCreator, pusher_core::models::Provider::Openai, model)?;
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!("Describe the photo in 1-{MAX_PROMPT_CHARS} characters."));
    }
    if !(1..=MAX_PHOTOS).contains(&n) {
        return Err(format!("Ask for 1-{MAX_PHOTOS} photos at a time."));
    }
    valid_size(size)?;
    let ext = extension(format)?;
    if !["low", "medium", "high", "auto"].contains(&quality) {
        return Err("The quality must be low, medium, high or auto.".into());
    }
    let dir = ensure_folder(library_dir, folder)?;
    let key = read_key(data_dir)?;

    let body = json!({"model": model, "prompt": prompt, "n": n, "size": size, "quality": quality, "output_format": format}).to_string();
    let (base, allow_http) = base();
    let url = format!("{base}/v1/images/generations");
    let req = Request::new("POST", &url, allow_http).bearer(&key).body(Body::Json(&body)).max_time(280);
    let config = http::config(&req).map_err(|_| "The request could not be built.".to_owned())?;
    let resp = run_curl(&config).map_err(|e| format!("Could not reach OpenAI: {}", e.replace(&key, "[key]")))?;
    if !(200..300).contains(&resp.status) {
        return Err(explain(resp.status, &resp.body, &key));
    }
    let parsed: Value = serde_json::from_str(&resp.body).map_err(|_| "OpenAI answered with something that is not JSON.".to_owned())?;
    let items = parsed.get("data").and_then(Value::as_array).filter(|d| !d.is_empty()).ok_or("OpenAI returned no photos.")?;
    let mut decoded = Vec::new();
    for item in items {
        let bytes = item.get("b64_json").and_then(Value::as_str).and_then(b64_decode).filter(|b| !b.is_empty());
        decoded.push(bytes.ok_or("OpenAI returned a photo that could not be read.")?);
    }
    let stem = slug(prompt);
    decoded.iter().map(|bytes| write_new(&dir, &stem, ext, bytes)).collect()
}

/// curl with the configuration on stdin and a response limit big enough for
/// ten base64 photos (the shared client caps at 4 MiB).
fn run_curl(config: &str) -> Result<http::Response, String> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let config = config.replace("max-filesize = 4194304", "max-filesize = 268435456");
    let mut child = Command::new("curl")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl is required and could not start ({e})"))?;
    child.stdin.take().expect("piped").write_all(config.as_bytes()).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut err = String::new();
    child.stdout.take().expect("piped").read_to_end(&mut out).map_err(|e| e.to_string())?;
    child.stderr.take().expect("piped").read_to_string(&mut err).ok();
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        let why: String = pusher_core::oauth::redact(err.trim()).chars().take(200).collect();
        return Err(if why.is_empty() { format!("curl exited with {status}") } else { why });
    }
    http::parse_output(&String::from_utf8_lossy(&out))
}

#[cfg(test)]
#[path = "openai_tests.rs"]
mod tests;
