//! The photos-creator role: images made by the owner's Codex CLI (ChatGPT plan).
//!
//! `codex exec` runs through the shared [`ModelRunner`] with a prompt asking for
//! N separate images and a JSON reply listing their paths. Codex saves them
//! under `$CODEX_HOME/generated_images/<thread>/` (default `~/.codex`); this
//! module only *reads* that folder: it takes the files made during the run,
//! converts each with ffmpeg (cover-crop) to the requested size and file type
//! and saves the result in the media library. Nothing in Codex's home is ever
//! changed or deleted. No API key exists anywhere in this path.

use pusher_core::models::{self, ModelError, ModelRunner, Provider, Request};
use pusher_core::still::{StillFormat, StillOptions};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const DEFAULT_SIZE: &str = "1024x1536";
pub const MAX_PHOTOS: u32 = 10;
const MAX_PROMPT_CHARS: usize = 4000;
/// Time Codex gets per image, and on top of that for starting and answering.
const SECONDS_PER_IMAGE: u64 = 120;
const IMAGE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

static HOME_OVERRIDE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Tests point the daemon's commands at a fake Codex home here (no environment variables).
#[cfg(test)]
pub(crate) fn set_home_override(dir: Option<PathBuf>) {
    *HOME_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = dir;
}

/// Codex's home: `$CODEX_HOME`, else `~/.codex`.
pub fn codex_home() -> PathBuf {
    if let Some(dir) = HOME_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return dir;
    }
    match std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex"),
    }
}

/// The model slugs Codex lists in `models_cache.json`; empty when it is missing or unreadable.
pub fn suggest_models(home: &Path) -> Vec<String> {
    let doc: Option<Value> = std::fs::read_to_string(home.join("models_cache.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    doc.and_then(|d| d.get("models").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| m.get("slug").and_then(Value::as_str))
        .filter(|s| models::valid_model(s).is_ok())
        .map(str::to_owned)
        .take(300)
        .collect()
}

// ------------------------------------------------------------- validation --

/// ffmpeg makes the final size, so any side in the still range works (TikTok's 1080x1920 included).
fn valid_size(size: &str) -> Result<(), String> {
    let (min, max) = (pusher_core::still::MIN_SIDE, pusher_core::still::MAX_SIDE);
    let bad = || format!("The size must be WIDTHxHEIGHT with each side {min}-{max}, like 1080x1920.");
    let (w, h) = size.split_once('x').ok_or_else(bad)?;
    let side = |s: &str| s.parse::<u32>().ok().filter(|n| s.chars().all(|c| c.is_ascii_digit()) && (min..=max).contains(n));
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

/// The same checks as [`ensure_folder`], creating nothing.
fn check_folder(library: &Path, folder: &str) -> Result<(), String> {
    let mut at = library.to_path_buf();
    for part in folder_parts(folder)? {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(format!("“{part}” is not a plain folder in the library.")),
            _ => {}
        }
    }
    Ok(())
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

// --------------------------------------------------------------- generate --

/// How long Codex gets for `n` images: two minutes each and two more to start and answer.
pub fn timeout_for(n: u32) -> Duration {
    Duration::from_secs(SECONDS_PER_IMAGE * (u64::from(n) + 1))
}

/// "2:3 portrait", "1:1 square" or "3:2 landscape" for a size.
fn aspect_words(w: u32, h: u32) -> String {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(w, h).max(1);
    let shape = match w.cmp(&h) {
        std::cmp::Ordering::Less => "portrait",
        std::cmp::Ordering::Equal => "square",
        std::cmp::Ordering::Greater => "landscape",
    };
    format!("{}:{} {shape}", w / g, h / g)
}

fn photo_prompt(description: &str, n: u32, w: u32, h: u32) -> String {
    let (one, plural) = if n == 1 { ("1 image", "the image") } else { (&*format!("{n} separate images"), "each image") };
    format!(
        "Use your image generation tool to create {one}, one tool call per image, not a collage or a grid. \
What the image shows: {description}\n\
Aspect ratio: {aspect} (it is cropped to {w}x{h} afterwards, so keep the subject away from the edges). \
Do not read, edit or search any files and do not run commands other than the image tool. \
When {plural} {is} created, reply with ONLY a JSON object {{\"paths\": [...]}} listing the absolute file path where each image was saved, with no other text.",
        aspect = aspect_words(w, h),
        is = if n == 1 { "is" } else { "are all" },
    )
}

fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Whether a plain file was written since `since` (a second of slack: file times are coarse).
fn fresh_image(path: &Path, since: SystemTime) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    meta.is_file() && is_image(path) && meta.modified().is_ok_and(|m| m >= since)
}

/// New image files under `root` (a few folders deep), oldest first. Links are never followed.
fn new_images_under(root: &Path, since: SystemTime) -> Vec<PathBuf> {
    fn go(dir: &Path, depth: u32, since: SystemTime, out: &mut Vec<(SystemTime, PathBuf)>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() && depth < 3 => go(&path, depth + 1, since, out),
                Ok(t) if t.is_file() && fresh_image(&path, since) => {
                    if let Ok(m) = entry.metadata().and_then(|m| m.modified()) {
                        out.push((m, path));
                    }
                }
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    go(root, 0, since, &mut found);
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

/// The files Codex made: the paths its reply lists that really are new images under `root`, else every new image there.
fn collect(root: &Path, listed: &[String], since: SystemTime, n: usize) -> Vec<PathBuf> {
    let Ok(root) = root.canonicalize() else { return Vec::new() };
    let mut files: Vec<PathBuf> = Vec::new();
    for p in listed {
        let path = Path::new(p);
        if !path.is_absolute() {
            continue;
        }
        // A link is never followed out of the folder: only plain files that sit inside it count.
        let Ok(real) = path.canonicalize() else { continue };
        if real == path && real.starts_with(&root) && fresh_image(&real, since) && !files.contains(&real) {
            files.push(real);
        }
    }
    if files.is_empty() {
        files = new_images_under(&root, since);
    }
    files.truncate(n);
    files
}

/// Convert `source` into `out` (cover-crop to the size, then encode as the file type).
fn convert(source: &Path, out: &Path, options: StillOptions) -> Result<(), String> {
    let filter = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}", w = options.width, h = options.height);
    let result = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(source)
        .args(["-vf", &filter, "-frames:v", "1"])
        .args(options.format.ffmpeg_args())
        .arg(out)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("ffmpeg is required to save the photos and could not start ({e})."))?;
    if !result.status.success() || !out.is_file() {
        let err = String::from_utf8_lossy(&result.stderr);
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        return Err(format!("ffmpeg could not convert an image: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | ")));
    }
    Ok(())
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ask Codex for `n` photos and save them into `folder` of `library_dir`, waiting at most `timeout`.
/// Returns the saved files, in order.
#[allow(clippy::too_many_arguments)]
pub fn generate_with_timeout(
    runner: &dyn ModelRunner,
    codex_home: &Path,
    model: &str,
    prompt: &str,
    n: u32,
    size: &str,
    format: &str,
    library_dir: &Path,
    folder: &str,
    timeout: Duration,
) -> Result<Vec<PathBuf>, String> {
    models::valid_assignment(models::Role::PhotosCreator, Provider::Codex, model)?;
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!("Describe the photo in 1-{MAX_PROMPT_CHARS} characters."));
    }
    if !(1..=MAX_PHOTOS).contains(&n) {
        return Err(format!("Ask for 1-{MAX_PHOTOS} photos at a time."));
    }
    valid_size(size)?;
    let ext = extension(format)?;
    let (width, height) = pusher_core::still::parse_size(size)?;
    let options = StillOptions { width, height, format: StillFormat::parse(format)? };
    folder_parts(folder)?;
    if !library_dir.is_dir() {
        return Err("The media library does not exist.".into());
    }
    // A folder that is a link or a file is refused before a run is spent.
    check_folder(library_dir, folder)?;

    let mut request = Request::new(Provider::Codex, model, &photo_prompt(prompt, n, width, height), Some(reply_schema()))?;
    request.timeout = timeout;
    // File times are coarse: start a little early rather than miss the first image.
    let since = SystemTime::now() - Duration::from_secs(1);
    let listed = match runner.run(&request) {
        Ok(reply) => reply.value.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
        // The images may exist even when the reply is not the JSON we asked for.
        Err(ModelError::NotJson(_) | ModelError::WrongShape(_)) => Vec::new(),
        Err(ModelError::Missing(_)) => return Err("The Codex CLI is not available. Install it and sign in with your ChatGPT account (run `codex` once), then try again.".into()),
        Err(ModelError::Timeout) => return Err(format!("Codex did not finish in time ({} s) and was stopped. Try fewer images at once.", timeout.as_secs())),
        Err(ModelError::Failed(why)) => return Err(format!("Codex reported an error: {why}")),
    };
    let sources = collect(&codex_home.join("generated_images"), &listed, since, n as usize);
    if sources.is_empty() {
        return Err("Codex finished but made no new images (none appeared under its generated_images folder). Nothing was saved. Try again, or choose another model in Models.".into());
    }

    let dir = ensure_folder(library_dir, folder)?;
    let scratch = Scratch(std::env::temp_dir().join(format!("pusher-photos-{}-{}", std::process::id(), SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0))));
    std::fs::create_dir_all(&scratch.0).map_err(|e| format!("Could not make a scratch folder: {e}"))?;
    // Convert everything first so a failing image leaves the library untouched.
    let mut converted = Vec::new();
    for (i, source) in sources.iter().enumerate() {
        let out = scratch.0.join(format!("{i}.{}", options.format.ext()));
        convert(source, &out, options)?;
        converted.push(std::fs::read(&out).map_err(|e| format!("Could not read a converted image: {e}"))?);
    }
    let stem = slug(prompt);
    converted.iter().map(|bytes| write_new(&dir, &stem, ext, bytes)).collect()
}

fn reply_schema() -> Value {
    json!({"type": "object", "required": ["paths"], "properties": {"paths": {"type": "array", "items": {"type": "string"}}}})
}

#[allow(clippy::too_many_arguments)]
pub fn generate_photos(
    runner: &dyn ModelRunner,
    codex_home: &Path,
    model: &str,
    prompt: &str,
    n: u32,
    size: &str,
    format: &str,
    library_dir: &Path,
    folder: &str,
) -> Result<Vec<PathBuf>, String> {
    generate_with_timeout(runner, codex_home, model, prompt, n, size, format, library_dir, folder, timeout_for(n))
}

#[cfg(test)]
#[path = "codex_images_tests.rs"]
mod tests;
