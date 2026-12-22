//! TikTok photo posts (carousels) through the Content Posting API.
//!
//! TikTok does not take photo files: it downloads them (`PULL_FROM_URL`) from
//! addresses under a domain or URL prefix the owner verified in TikTok for
//! Developers (URL properties). So for the length of one post the daemon serves
//! exactly the chosen photos, read-only, on the account's local `photo_port`
//! under one unguessable path each (`media_server::Served`); the owner's
//! verified address (`photo_base_url`) forwards to that port. The addresses
//! stay open while TikTok works (it may take up to an hour) and close when the
//! post is decided or Pusher stops waiting. Nothing is sent to TikTok when the
//! account has no photo address.
//!
//! `publish_photos` blocks until TikTok decides: callers run it on a thread.

use crate::publish::{POLL_MS, api_json};
use crate::store::Store;
use crate::tiktok::{self, CallError, endpoints, lock};
use pusher_core::tiktok::{self as tt, ApiError, CreatorInfo, PhotoPost, PostState};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Shared = Arc<Mutex<Store>>;

/// How long Pusher keeps the photo addresses open waiting for TikTok: it may take an hour to download.
pub const DEFAULT_MAX_WAIT_MS: u64 = 75 * 60 * 1000;
pub static MAX_WAIT_MS: AtomicU64 = AtomicU64::new(DEFAULT_MAX_WAIT_MS);

/// What readiness shows (code `photo_domain`) and what a post without the address answers.
pub const PHOTO_DOMAIN_MESSAGE: &str = "Photo posts need a domain or URL prefix verified in TikTok for Developers (your app → URL properties) that reaches Pusher's photo port. Verify one, then save it as this account's photo base URL (photo_base_url) together with the local port it forwards to (photo_port).";

/// The owner's switches for one post, all explicit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Consent {
    pub disable_comment: bool,
    pub auto_add_music: bool,
    pub brand_content_toggle: bool,
    pub brand_organic_toggle: bool,
    /// Label the post "AI-generated" on TikTok.
    pub ai_label: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub publish_id: String,
    /// Empty until the post is public (and for a private post, always).
    pub post_ids: Vec<i64>,
}

// ------------------------------------------------------------ the address --

/// Apply `photo_base_url` / `photo_port` of a request to the saved keys (`null` clears one); they go together.
/// Meant for `account.set_oauth` of a TikTok account (T7 wires it, like Instagram's `public_base_url`).
pub fn set_photo_address(keys: &mut Value, o: &Map<String, Value>) -> Result<(), String> {
    let mut next = keys.clone();
    if let Some(v) = o.get("photo_base_url") {
        if v.is_null() {
            next.as_object_mut().map(|m| m.remove("photo_base_url"));
        } else {
            let r = v.as_str().ok_or("photo_base_url must be a string")?.trim().trim_end_matches('/');
            let host = r.strip_prefix("https://").unwrap_or("").split('/').next().unwrap_or("");
            if host.is_empty() || host.contains('@') || r.len() > 300 || r.chars().any(|c| c.is_control() || c.is_whitespace()) || r.contains('#') || r.contains('?') {
                return Err("photo_base_url must be an https address (for example https://photos.example.com or https://example.com/pusher), without a query or fragment.".into());
            }
            next["photo_base_url"] = json!(r);
        }
    }
    if let Some(v) = o.get("photo_port") {
        if v.is_null() {
            next.as_object_mut().map(|m| m.remove("photo_port"));
        } else {
            let p = v.as_u64().filter(|p| (1..=65535).contains(p)).ok_or("photo_port must be a port number (1-65535).")?;
            next["photo_port"] = json!(p);
        }
    }
    if next.get("photo_base_url").is_some() != next.get("photo_port").is_some() {
        return Err("photo_base_url and photo_port go together: the https address verified in TikTok and the local port it forwards to.".into());
    }
    *keys = next;
    Ok(())
}

/// The account's verified address and the local port it forwards to.
pub fn photo_source(id: i64) -> Result<(String, u16), String> {
    let c = crate::net::oauth_config(id).unwrap_or(Value::Null);
    let base = c.get("photo_base_url").and_then(Value::as_str).filter(|s| !s.is_empty());
    let port = c.get("photo_port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    match (base, port) {
        (Some(base), Some(port)) => Ok((base.trim_end_matches('/').to_owned(), port)),
        (Some(_), None) => Err(format!("{PHOTO_DOMAIN_MESSAGE} The address is saved but not its photo_port.")),
        _ => Err(PHOTO_DOMAIN_MESSAGE.to_owned()),
    }
}

// ----------------------------------------------------------------- photos --

fn name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Width and height read from the file's own header (JPEG or WebP, decided by its name and checked against its content).
pub fn inspect_photo(path: &Path) -> Result<(u32, u32), String> {
    let n = name(path);
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "webp") {
        return Err(format!("{n} is not a JPEG or WebP photo. TikTok photo posts accept only JPEG or WebP: save the photo as JPEG."));
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot read {n}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{n} is not a file."));
    }
    if meta.len() > tt::MAX_PHOTO_BYTES {
        return Err(format!("{n} is {:.1} MB; TikTok accepts photos up to 20 MB.", meta.len() as f64 / (1024.0 * 1024.0)));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read {n}: {e}"))?;
    let size = if ext == "webp" { webp_size(&bytes).ok_or_else(|| if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") { None } else { Some(()) }) } else { jpeg_size(&bytes).ok_or_else(|| if bytes.starts_with(&[0xFF, 0xD8]) { None } else { Some(()) }) };
    match size {
        Ok(s) => Ok(s),
        Err(Some(())) => Err(format!("{n} is not a {} file, whatever its name says.", if ext == "webp" { "WebP" } else { "JPEG" })),
        Err(None) => Err(format!("The size of {n} could not be read. Save the photo again as a plain JPEG or WebP.")),
    }
}

fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    while i + 1 < b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        i += 2;
        match marker {
            0xFF => i -= 1, // fill byte
            0x01 | 0xD0..=0xD8 => {}
            0xD9 | 0xDA => return None, // no frame header before the image data
            _ => {
                let len = u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize;
                if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                    let h = u16::from_be_bytes([*b.get(i + 3)?, *b.get(i + 4)?]) as u32;
                    let w = u16::from_be_bytes([*b.get(i + 5)?, *b.get(i + 6)?]) as u32;
                    return (w > 0 && h > 0).then_some((w, h));
                }
                i += len;
            }
        }
    }
    None
}

fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    if !b.starts_with(b"RIFF") || b.get(8..12)? != b"WEBP" {
        return None;
    }
    let p = b.get(20..)?;
    match b.get(12..16)? {
        b"VP8 " => (p.get(3..6)? == [0x9d, 0x01, 0x2a]).then(|| (u16::from_le_bytes([p[6], p[7]]) as u32 & 0x3fff, u16::from_le_bytes([p[8], p[9]]) as u32 & 0x3fff)),
        b"VP8L" => {
            let bits = u32::from_le_bytes(p.get(1..5)?.try_into().ok()?);
            (p[0] == 0x2f).then_some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => {
            let u24 = |s: &[u8]| s[0] as u32 | (s[1] as u32) << 8 | (s[2] as u32) << 16;
            Some((u24(p.get(4..7)?) + 1, u24(p.get(7..10)?) + 1))
        }
        _ => None,
    }
    .filter(|(w, h)| *w > 0 && *h > 0)
}

/// A photo TikTok will accept: JPEG or WebP, up to 20 MB and 1080p.
pub fn check_photo(path: &Path) -> Result<(), String> {
    let (w, h) = inspect_photo(path)?;
    tt::photo_size_ok(w, h).map_err(|e| format!("{}: {e}", name(path)))
}

// ------------------------------------------------------------- publishing --

fn describe(e: &ApiError) -> String {
    match e {
        ApiError::Api { code, .. } => tt::explain_photo_reason(code),
        other => other.to_string(),
    }
}

/// Everything that can be refused without TikTok: the account, its permission, the post's own rules,
/// every photo and the verified photo address. Returns the post and where TikTok will pull from.
#[allow(clippy::too_many_arguments)]
fn prepare(store: &Shared, account_id: i64, photos: &[PathBuf], title: &str, description: &str, privacy: &str, cover: usize, consent: &Consent) -> Result<(PhotoPost, String, u16), String> {
    let account = lock(store).get_account(account_id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
    if account.network != "tiktok" {
        return Err(format!("Photo posts are only made on TikTok; {} is on {}.", account.handle, crate::net::of(&account.network).label()));
    }
    if account.auth_state != "linked" {
        return Err(format!("{} is not linked to TikTok. Link it in Accounts first.", account.handle));
    }
    let stored = tiktok::load_tokens(account_id).ok_or("This account has no saved tokens. Link it again.")?;
    if !stored.scope.split(',').any(|s| s == "video.publish") {
        return Err(tt::explain_api_error("scope_not_authorized").unwrap_or("Link the account again with the Publish videos permission.").to_owned());
    }
    let post = PhotoPost {
        title: title.to_owned(),
        description: description.to_owned(),
        privacy_level: privacy.to_owned(),
        disable_comment: consent.disable_comment,
        auto_add_music: consent.auto_add_music,
        brand_content_toggle: consent.brand_content_toggle,
        brand_organic_toggle: consent.brand_organic_toggle,
        ai_label: consent.ai_label,
        cover_index: cover,
    };
    // The same rules as the final check, with this creator assumed to offer the chosen level and placeholder addresses.
    let placeholders: Vec<String> = (0..photos.len()).map(|i| format!("https://photos.invalid/{i}.jpg")).collect();
    let assumed = CreatorInfo { username: String::new(), nickname: String::new(), privacy_options: vec![privacy.to_owned()], comment_disabled: false, duet_disabled: false, stitch_disabled: false, max_duration_sec: 0 };
    tt::validate_photo_post(&post, &placeholders, &assumed)?;
    for photo in photos {
        check_photo(photo)?;
    }
    let (base, port) = photo_source(account_id)?;
    Ok((post, base, port))
}

/// What `start` refuses at once, without starting: for a confirmation card that must not offer what cannot work.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check(store: &Shared, account_id: i64, photos: &[PathBuf], title: &str, description: &str, privacy: &str, cover: usize, consent: &Consent) -> Result<(), String> {
    prepare(store, account_id, photos, title, description, privacy, cover, consent).map(|_| ())
}

/// Post `photos` (in order) as one carousel on `account_id`: serve them, initialise, follow the status.
/// `cover` is the 0-based index of the cover photo.
#[allow(clippy::too_many_arguments)]
pub fn publish_photos(store: &Shared, account_id: i64, photos: &[PathBuf], title: &str, description: &str, privacy: &str, cover: usize, consent: &Consent) -> Result<Published, String> {
    // 1. The account, and everything that can be refused without TikTok.
    let (post, base, port) = prepare(store, account_id, photos, title, description, privacy, cover, consent)?;
    // 2. What this creator may do.
    let info = crate::publish::creator_info(store, account_id, crate::scheduler::unix_now())?;
    // 3. Serve the photos, then ask TikTok to pull them.
    let served = crate::media_server::Served::start_many(photos, port).map_err(|e| format!("Pusher could not serve the photos: {e}"))?;
    let urls: Vec<String> = served.paths().iter().map(|p| format!("{base}{p}")).collect();
    let body = tt::photo_init_body(&post, &urls, &info)?;
    let stored = tiktok::ensure_access(store, account_id, crate::scheduler::unix_now())?;
    let ep = endpoints();
    let publish_id = api_json(&ep.publish_photo_init, &stored.access_token, &body, ep.allow_http)
        .map_err(|e| e.to_string())
        .and_then(|b| tt::parse_photo_init(&b).map_err(|e| describe(&e)))?;
    // 4. Follow it; the photos stay served until it is decided (or we give up).
    let result = follow(store, account_id, &publish_id);
    drop(served);
    result
}

fn follow(store: &Shared, account_id: i64, publish_id: &str) -> Result<Published, String> {
    let deadline = Instant::now() + Duration::from_millis(MAX_WAIT_MS.load(Ordering::Relaxed));
    loop {
        std::thread::sleep(Duration::from_millis(POLL_MS.load(Ordering::Relaxed)));
        if Instant::now() >= deadline {
            let minutes = MAX_WAIT_MS.load(Ordering::Relaxed) / 60_000;
            return Err(format!("TikTok is still processing the photos after {minutes} minutes. Pusher closed the photo addresses; look in TikTok before posting again."));
        }
        let Ok(stored) = tiktok::ensure_access(store, account_id, crate::scheduler::unix_now()) else { continue }; // a renewal hiccup: ask again
        let ep = endpoints();
        let body = json!({"publish_id": publish_id}).to_string();
        let state = api_json(&ep.publish_status, &stored.access_token, &body, ep.allow_http).map_err(|e| match e {
            CallError::Transport(t) => format!("Could not reach TikTok: {t}"),
            other => other.to_string(),
        });
        let state = state.and_then(|b| {
            let state = tt::parse_post_status(&b).map_err(|e| describe(&e))?;
            Ok((state, tt::parse_post_ids(&b).unwrap_or_default()))
        });
        match state {
            Ok((PostState::Complete, post_ids)) => return Ok(Published { publish_id: publish_id.to_owned(), post_ids }),
            Ok((PostState::Failed(reason), _)) => return Err(tt::explain_photo_reason(&reason)),
            Ok((PostState::Draft | PostState::Processing(_), _)) => {}
            // A network hiccup is retried; a refusal from TikTok ends it.
            Err(e) if e.contains("Could not reach") || e.contains("HTTP 5") => {}
            Err(e) => return Err(e),
        }
    }
}

// ------------------------------------------------------- in the background --

/// What a background post ended with, by (store, job).
static POSTS: Mutex<Option<std::collections::HashMap<(usize, i64), Result<Published, String>>>> = Mutex::new(None);

fn post_key(store: &Shared, job: i64) -> (usize, i64) {
    (Arc::as_ptr(store) as *const () as usize, job)
}

/// `publish.photos`: refuse at once what can be refused (no photo address, a bad photo, an account that
/// is not ready), then post on a thread. Returns `{job}`; `status` follows it.
#[allow(clippy::too_many_arguments)]
pub fn start(store: &Shared, ws: i64, account_id: i64, photos: Vec<PathBuf>, title: &str, description: &str, privacy: &str, cover: usize, consent: Consent) -> Result<Value, String> {
    prepare(store, account_id, &photos, title, description, privacy, cover, &consent)?;
    let now = crate::scheduler::unix_now();
    let job = {
        let s = lock(store);
        let job = s.create_ai_job(ws, "publish_photos", Some(account_id), now).map_err(|e| e.to_string())?;
        let _ = s.describe_ai_job(job, "publish_photos", "tiktok", "", &format!("Posting {} photo(s) as a carousel", photos.len()));
        s.set_ai_job(job, "running", None, now).map_err(|e| e.to_string())?;
        job
    };
    let (store2, title, description, privacy) = (store.clone(), title.to_owned(), description.to_owned(), privacy.to_owned());
    std::thread::spawn(move || {
        let result = publish_photos(&store2, account_id, &photos, &title, &description, &privacy, cover, &consent);
        let now = crate::scheduler::unix_now();
        let _ = match &result {
            Ok(_) => lock(&store2).set_ai_job(job, "done", None, now),
            Err(e) => lock(&store2).set_ai_job(job, "failed", Some(e), now),
        };
        POSTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(post_key(&store2, job), result);
    });
    Ok(json!({"job": job}))
}

/// `publish.photos_status`: running, or how the post ended.
pub fn status(store: &Shared, job: i64) -> Result<Value, String> {
    let j = lock(store).get_ai_job(job).map_err(|e| e.to_string())?.filter(|j| j.kind == "publish_photos").ok_or("There is no such photo post.")?;
    let done = POSTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&post_key(store, job)).cloned());
    let (publish_id, post_ids) = match done {
        Some(Ok(p)) => (json!(p.publish_id), json!(p.post_ids)),
        _ => (Value::Null, json!([])),
    };
    Ok(json!({"job": job, "state": j.state, "error": j.error, "publish_id": publish_id, "post_ids": post_ids}))
}

#[cfg(test)]
#[path = "tiktok_photo_tests.rs"]
mod tests;
