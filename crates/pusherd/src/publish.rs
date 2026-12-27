//! Posting a ready video to TikTok with the Content Posting API (Direct Post):
//! check the account's permissions, initialise, upload the file, follow the
//! status. Only ever started by an explicit command; nothing posts on its own.

use crate::store::Store;
use crate::tiktok::{self, CallError, Stored, curl, endpoints, lock};
use pusher_core::slots::SlotState;
use pusher_core::tiktok::{self as tt, ApiError, Body, CreatorInfo, PostOptions, PostState};
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Shared = Arc<Mutex<Store>>;

/// How often the status is asked for. Tests shorten it.
pub(crate) const PARTIAL_ERROR: &str = "TikTok did not receive the whole video, so nothing was posted. Publish it again.";
const UNSURE_ERROR: &str = "TikTok did not say whether the video arrived. Check the account before publishing it again.";
pub static POLL_MS: AtomicU64 = AtomicU64::new(5000);
const MAX_POLLS: u32 = 120;
/// Status answers in a row that show the same part of the file before giving the upload up.
const STALLED_POLLS: u32 = 12;
/// An upload address lasts an hour, so a file still incomplete after two never arrives.
const UPLOAD_DEADLINE_SECS: i64 = 2 * 3600;
const CHECKING: &str = "The connection ended before TikTok confirmed the upload. Pusher is asking TikTok whether it arrived.";

static POLLING: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

fn describe(e: &ApiError) -> String {
    match e {
        ApiError::Api { code, .. } => tt::explain_api_error(code).map_or_else(|| e.to_string(), str::to_owned),
        other => other.to_string(),
    }
}

pub(crate) fn api_json(url: &str, access: &str, json: &str, allow_http: bool) -> Result<String, CallError> {
    let config = tt::curl_request(url, "POST", Some(access), Body::Json(json), allow_http).map_err(CallError::Transport)?;
    let (code, body) = curl(&config).map_err(CallError::Transport)?;
    if code >= 500 {
        return Err(CallError::Transport(format!("TikTok answered HTTP {code}")));
    }
    Ok(body)
}

/// How a ready video goes to TikTok. TikTok's API cannot add a trending sound,
/// so a draft lets the owner add one in the app before posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostMode {
    Direct,
    Draft,
}

pub const DRAFT_SCOPE_ERROR: &str = "This account was linked without the “Upload videos” permission (video.upload), which sending a video as a draft needs. Unlink it and link it again with that permission on.";

/// What the owner is told once TikTok has a draft.
pub fn draft_message() -> &'static str {
    "Sent to your TikTok inbox as a draft. Open TikTok, add a trending sound and post it."
}

impl PostMode {
    /// `None` is the default, `direct`.
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw {
            None | Some("direct") => Ok(Self::Direct),
            Some("draft") => Ok(Self::Draft),
            Some(_) => Err("mode must be \"direct\" or \"draft\".".into()),
        }
    }

    /// The optional `mode` of a request: absent or null is `direct`; anything but a known string is refused.
    pub fn from_args(o: &serde_json::Map<String, serde_json::Value>) -> Result<Self, String> {
        match o.get("mode") {
            None | Some(serde_json::Value::Null) => Ok(Self::Direct),
            Some(serde_json::Value::String(s)) => Self::parse(Some(s)),
            Some(_) => Self::parse(Some("?")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Draft => "draft",
        }
    }
}

fn require_publish_scope(stored: &Stored) -> Result<(), String> {
    if stored.scope.split(',').any(|s| s == "video.publish") {
        Ok(())
    } else {
        Err(tt::explain_api_error("scope_not_authorized").unwrap_or("Link the account again with the Publish videos permission.").to_owned())
    }
}

/// What this creator may post (privacy options, interaction limits, longest video).
pub fn creator_info(store: &Shared, account_id: i64, now: i64) -> Result<CreatorInfo, String> {
    let stored = tiktok::ensure_access(store, account_id, now)?;
    require_publish_scope(&stored)?;
    let ep = endpoints();
    let body = api_json(&ep.creator_info, &stored.access_token, "", ep.allow_http).map_err(|e| e.to_string())?;
    tt::parse_creator_info(&body).map_err(|e| describe(&e))
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        _ => "video/mp4",
    }
}

/// Begin posting a ready slot. Returns the attempt's id at once; the work
/// continues on a thread and is followed through `publish.status`.
pub fn start(store: &Shared, slot_id: i64, opts: PostOptions, now: i64) -> Result<i64, String> {
    start_mode(store, slot_id, opts, PostMode::Direct, now)
}

/// `start`, as a direct post or as a draft in the owner's TikTok inbox.
pub fn start_mode(store: &Shared, slot_id: i64, opts: PostOptions, mode: PostMode, now: i64) -> Result<i64, String> {
    start_by(store, slot_id, opts, mode, false, now)
}

/// `start_mode` for the scheduler, acting on the owner's consent.
pub(crate) fn start_auto(store: &Shared, slot_id: i64, opts: PostOptions, mode: PostMode, now: i64) -> Result<i64, String> {
    start_by(store, slot_id, opts, mode, true, now)
}

fn start_by(store: &Shared, slot_id: i64, opts: PostOptions, mode: PostMode, auto: bool, now: i64) -> Result<i64, String> {
    let (slot, account) = {
        let s = lock(store);
        let slot = s.get_slot(slot_id).map_err(|e| e.to_string())?.ok_or("There is no such slot.")?;
        let account = s.account_for_slot(slot_id, &slot.account)?.ok_or_else(|| format!("{} is not a registered account.", slot.account))?;
        (slot, account)
    };
    if mode == PostMode::Draft && lock(store).slot_in_experiment(slot_id).map_err(|e| e.to_string())? {
        return Err(crate::store::NO_DRAFT_FOR_EXPERIMENT.into());
    }
    // A video already in the owner's inbox may be sent again or posted directly; a posted one is done.
    if !matches!(slot.state, SlotState::Ready | SlotState::SentToInbox) {
        return Err(format!("Only a rendered video can be published. This one is {}.", slot.state.as_str()));
    }
    if !slot.output.is_file() {
        return Err("The rendered video file is missing. Render it again.".into());
    }
    if account.auth_state != "linked" {
        return Err(format!("{} is not linked to {}. Link it in Accounts first.", account.handle, crate::net::of(&account.network).label()));
    }
    if !tt::PRIVACY_LEVELS.contains(&opts.privacy_level.as_str()) {
        return Err("Choose who can see the post.".into());
    }
    if mode == PostMode::Direct && opts.caption.encode_utf16().count() > tt::MAX_CAPTION_UTF16 {
        return Err(format!("The caption is longer than {} characters.", tt::MAX_CAPTION_UTF16));
    }
    let net = crate::net::of(&account.network);
    if mode == PostMode::Draft && net.id() != "tiktok" {
        return Err("Sending as a draft exists only for TikTok.".into());
    }
    net.validate_publish(&opts)?;
    net.check_publish(&account)?;
    let id = {
        let mut s = lock(store);
        // Checked under the same lock that records the attempt: a pause holds at once.
        if auto && s.paused_since().map_err(|e| e.to_string())?.is_some() {
            return Err("Automatic publishing is paused.".into());
        }
        s.begin_publish_by(slot_id, account.id, &opts.privacy_level, &opts.caption, mode.as_str(), auto, now)?
    };
    let job = crate::net::PublishJob { store: store.clone(), id, slot_id, account_id: account.id, file: slot.output.clone(), title: slot.title.clone(), opts, mode };
    std::thread::spawn(move || net.run_publish(job));
    Ok(id)
}

/// Tell the owner about a slot's post, by its title and account.
pub(crate) fn notify_slot(s: &Store, slot_id: i64, tell: fn(&str, &str)) {
    if let Ok(Some(slot)) = s.get_slot(slot_id) {
        tell(&slot.title, &slot.account);
    }
}

pub(crate) fn fail(store: &Shared, id: i64, message: &str, retry: bool) {
    let slot = {
        let s = lock(store);
        let _ = s.set_publish(id, "failed", None, Some(message), retry, crate::scheduler::unix_now());
        s.get_publish(id).ok().flatten().and_then(|p| s.get_slot(p.slot_id).ok().flatten())
    };
    if let Some(slot) = slot {
        crate::notify::failed(&slot.title, &slot.account, message);
    }
}

pub(crate) fn run(store: Shared, id: i64, slot_id: i64, account_id: i64, file: std::path::PathBuf, opts: PostOptions, mode: PostMode) {
    let set = |status: &str, publish_id: Option<&str>| {
        let _ = lock(&store).set_publish(id, status, publish_id, None, false, crate::scheduler::unix_now());
    };
    let now = crate::scheduler::unix_now();
    // 1. What this creator may do, checked against the owner's choices (a draft carries none).
    if mode == PostMode::Direct {
        let info = match creator_info(&store, account_id, now) {
            Ok(i) => i,
            Err(e) => return fail(&store, id, &e, false),
        };
        if let Err(e) = tt::validate_post(&opts, &info) {
            return fail(&store, id, &e, false);
        }
    }
    let size = match std::fs::metadata(&file) {
        Ok(m) => m.len(),
        Err(e) => return fail(&store, id, &format!("Cannot read the video: {e}"), false),
    };
    let (chunk_size, ranges) = match tt::plan_chunks(size) {
        Ok(p) => p,
        Err(e) => return fail(&store, id, &e, false),
    };
    // 2. Initialise the post.
    let stored = match tiktok::ensure_access(&store, account_id, crate::scheduler::unix_now()) {
        Ok(s) => s,
        Err(e) => return fail(&store, id, &e, true),
    };
    let ep = endpoints();
    let (url, body) = match mode {
        PostMode::Direct => (&ep.publish_init, tt::init_body(&opts, size, chunk_size, ranges.len() as u64)),
        PostMode::Draft => {
            if !stored.scope.split(',').any(|s| s == "video.upload") {
                return fail(&store, id, DRAFT_SCOPE_ERROR, false);
            }
            (&ep.publish_inbox_init, draft_init_body(size, chunk_size, ranges.len() as u64))
        }
    };
    let init = match api_json(url, &stored.access_token, &body, ep.allow_http).map_err(|e| e.to_string()).and_then(|b| tt::parse_init(&b).map_err(|e| describe(&e))) {
        Ok(i) => i,
        Err(e) => return fail(&store, id, &e, false),
    };
    if !tt::upload_url_ok(&init.upload_url, ep.allow_http) {
        return fail(&store, id, "TikTok returned an upload address Pusher does not trust, so the video was not sent.", false);
    }
    set("uploading", Some(&init.publish_id));
    // 3. Send the file.
    match upload(&store, &file, &init.upload_url, size, &ranges, id, ep.allow_http) {
        Ok(()) => set("processing", None),
        // The end of the file may have arrived although no answer came back. TikTok says which below.
        Err(e) if e.maybe_sent => {
            let _ = lock(&store).set_publish(id, "processing", None, Some(CHECKING), false, crate::scheduler::unix_now());
        }
        Err(e) => return fail(&store, id, &e.text, e.retry),
    }
    // 4. Follow it until TikTok says what happened.
    follow(&store, id, slot_id, account_id, &init.publish_id);
}

/// The inbox init takes no `post_info`: the owner chooses everything in the app.
fn draft_init_body(size: u64, chunk_size: u64, chunk_count: u64) -> String {
    serde_json::json!({"source_info": {"source": "FILE_UPLOAD", "video_size": size, "chunk_size": chunk_size, "total_chunk_count": chunk_count}}).to_string()
}

struct UploadError {
    text: String,
    retry: bool,
    /// The last chunk was sent and its answer lost: TikTok may have the whole video.
    maybe_sent: bool,
}

impl From<(String, bool)> for UploadError {
    fn from((text, retry): (String, bool)) -> Self {
        Self { text, retry, maybe_sent: false }
    }
}

fn upload(store: &Shared, file: &Path, url: &str, size: u64, ranges: &[(u64, u64)], id: i64, allow_http: bool) -> Result<(), UploadError> {
    let mut input = std::fs::File::open(file).map_err(|e| (format!("Cannot read the video: {e}"), false))?;
    let dir = crate::flow::data_dir().map_err(|e| (e, false))?.join("uploads");
    let part = dir.join(format!("{id}.chunk"));
    for (n, (start, end)) in ranges.iter().enumerate() {
        let len = (end - start + 1) as usize;
        let mut buf = vec![0u8; len];
        input.seek(SeekFrom::Start(*start)).and_then(|_| input.read_exact(&mut buf)).map_err(|e| (format!("Cannot read the video: {e}"), false))?;
        // The chunk waits in a private file only while it is sent.
        crate::flow::write_private_bytes(&part, &buf).map_err(|e| (e, false))?;
        let range = format!("bytes {start}-{end}/{size}");
        let config = tt::curl_request(url, "PUT", None, Body::File { path: &part.to_string_lossy(), content_type: content_type(file), content_range: &range }, allow_http).map_err(|e| (e, false))?;
        let last = n + 1 == ranges.len();
        let mut outcome = Err(("The upload did not finish.".to_string(), true));
        let mut unanswered = false;
        for attempt in 0..3 {
            outcome = match curl(&config) {
                Ok((201, _)) if last => Ok(()),
                Ok((206, _)) if !last => Ok(()),
                Ok((201, _)) | Ok((206, _)) => Err(("TikTok's upload answered out of step with the chunks sent.".to_string(), true)),
                Ok((403, _)) => Err(("TikTok's upload address expired. Publish again.".to_string(), true)),
                Ok((code, _)) if code >= 500 => Err((format!("TikTok's upload server answered HTTP {code}."), true)),
                Ok((code, _)) => Err((format!("TikTok refused a chunk (HTTP {code})."), code == 416)),
                Err(e) => Err((format!("Could not reach TikTok's upload server: {e}"), true)),
            };
            let transient = matches!(&outcome, Err((m, _)) if m.contains("HTTP 5") || m.contains("Could not reach"));
            unanswered |= transient;
            if outcome.is_ok() || !transient || attempt == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
        let _ = std::fs::remove_file(&part);
        outcome.map_err(|(text, retry)| UploadError { text, retry, maybe_sent: last && unanswered })?;
        let _ = lock(store).set_publish(id, "uploading", None, None, false, crate::scheduler::unix_now());
    }
    Ok(())
}

pub(crate) fn follow(store: &Shared, id: i64, slot_id: i64, account_id: i64, publish_id: &str) {
    {
        let mut g = POLLING.lock().unwrap_or_else(|e| e.into_inner());
        if !g.get_or_insert_with(HashSet::new).insert(id) {
            return; // another thread already follows this attempt
        }
    }
    let attempt = lock(store).get_publish(id).ok().flatten();
    let draft = attempt.as_ref().is_some_and(|p| p.mode == "draft");
    // An error on a followed attempt means the upload's answer was lost or cut: only then can the file be partial.
    let lost = attempt.as_ref().is_some_and(|p| p.error.is_some());
    let started = attempt.map_or(i64::MAX, |p| p.created_at);
    let size = lock(store).get_slot(slot_id).ok().flatten().and_then(|s| std::fs::metadata(&s.output).ok()).map(|m| m.len());
    let (mut received, mut stalled) = (None, 0);
    let done = || {
        POLLING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).remove(&id);
    };
    for _ in 0..MAX_POLLS {
        std::thread::sleep(Duration::from_millis(POLL_MS.load(Ordering::Relaxed)));
        let now = crate::scheduler::unix_now();
        let stored = match tiktok::ensure_access(store, account_id, now) {
            Ok(s) => s,
            Err(_) => continue, // a renewal hiccup: ask again on the next round
        };
        let ep = endpoints();
        let body = serde_json::json!({"publish_id": publish_id}).to_string();
        // The second part of an error: whether asking again can help.
        let state = api_json(&ep.publish_status, &stored.access_token, &body, ep.allow_http).map_err(|e| (e.to_string(), true)).and_then(|b| {
            let state = tt::parse_post_status(&b).map_err(|e| {
                let later = matches!(&e, ApiError::Api { code, .. } if code == "rate_limit_exceeded" || code == "internal_error");
                (describe(&e), later)
            })?;
            // The post ids may come with the completion, or later (see `metrics::follow_posts`).
            Ok((state, tt::parse_post_ids(&b).unwrap_or_default(), tt::parse_uploaded_bytes(&b)))
        });
        match state {
            Ok((PostState::Complete, ids, _)) => {
                let s = lock(store);
                let _ = s.set_publish(id, "complete", None, None, false, now);
                let _ = s.begin_post_tracking(id, now, now + crate::metrics::post_check_delay(0), &ids);
                // A SELF_ONLY post never becomes public: no ids will come, so it is private at once.
                if ids.is_empty() && s.get_publish(id).ok().flatten().is_some_and(|p| p.privacy == "SELF_ONLY") {
                    let _ = s.mark_post_private(id);
                }
                let _ = s.transition_slot(slot_id, SlotState::Published, Some(&format!("Published on TikTok ({publish_id}).")));
                let _ = s.sync_variants_from_slots();
                notify_slot(&s, slot_id, crate::notify::published);
                return done();
            }
            Ok((PostState::Failed(reason), ..)) => {
                let (text, retry) = tt::explain_failure(&reason);
                fail(store, id, &text, retry);
                return done();
            }
            // A draft is done once it is in the owner's inbox. Nothing is posted yet, so nothing is measured:
            // the owner posts it in TikTok, which Pusher is not told about (unless TikTok completes it while we still ask).
            Ok((PostState::Draft, ..)) if draft => {
                let s = lock(store);
                let _ = s.set_publish(id, "complete", None, None, false, now);
                let _ = s.transition_slot(slot_id, SlotState::SentToInbox, Some(draft_message()));
                let _ = s.sync_variants_from_slots();
                notify_slot(&s, slot_id, crate::notify::draft);
                return done();
            }
            // Only part of the file is there, and no more is coming.
            Ok((PostState::Processing(stage), _, bytes)) if stage == "PROCESSING_UPLOAD" => {
                let partial = lost && matches!((bytes, size), (Some(b), Some(s)) if b < s);
                stalled = if partial && bytes == received { stalled + 1 } else { 0 };
                received = bytes;
                let overdue = now.saturating_sub(started) > UPLOAD_DEADLINE_SECS;
                if stalled >= STALLED_POLLS || partial && overdue {
                    fail(store, id, PARTIAL_ERROR, true);
                    return done();
                }
                if bytes.is_none() && overdue {
                    fail(store, id, UNSURE_ERROR, false);
                    return done();
                }
            }
            Ok((PostState::Draft | PostState::Processing(_), ..)) => {}
            // A refusal from TikTok ends it; a network hiccup or a busy service is asked again.
            Err((_, true)) => {}
            Err((e, false)) => {
                fail(store, id, &e, false);
                return done();
            }
        }
    }
    // Not decided yet: it stays "processing" and the maintenance pass keeps checking.
    let _ = lock(store).set_publish(id, "processing", None, Some("TikTok is still processing the video. Pusher keeps checking."), false, crate::scheduler::unix_now());
    done();
}

/// Resume following attempts TikTok already has the file for (after a restart
/// or a very slow processing).
pub fn resume_processing(store: &Shared) {
    let pending = lock(store).processing_publishes().unwrap_or_default();
    for p in pending {
        if p.publish_id.is_none() {
            continue;
        }
        let network = lock(store).get_account(p.account_id).ok().flatten().map_or_else(|| "tiktok".to_owned(), |a| a.network);
        let store = store.clone();
        std::thread::spawn(move || crate::net::of(&network).follow(&store, &p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DEFAULT_WORKSPACE;
    use crate::tiktok::{Endpoints, SERIAL, set_endpoints};
    use pusher_core::slots::NewSlot;
    use serde_json::{Value, json};
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicBool;

    #[derive(Default)]
    struct Fake {
        access: String,
        privacy: Vec<String>,
        init_error: Option<String>,
        /// An error code the inbox (draft) init answers with.
        inbox_error: Option<String>,
        evil_upload_url: bool,
        script: Vec<String>,
        init_bodies: Vec<Value>,
        /// Bodies sent to the inbox (draft) init endpoint.
        inbox_bodies: Vec<Value>,
        uploads: Vec<(u64, u64, u64, u64, String)>,
        upload_sum: u64,
        statuses_asked: u32,
        base: String,
        /// Take the last chunk, then hang up without answering (the answer is lost).
        lose_last_answer: bool,
        /// Take nothing of the last chunk and hang up.
        lose_last_chunk: bool,
        /// Leave `uploaded_bytes` out of the status.
        hide_bytes: bool,
        /// Error codes the next status questions answer with.
        status_errors: Vec<String>,
        /// `publicaly_available_post_id` in every PUBLISH_COMPLETE answer.
        post_ids: Vec<i64>,
        /// Bearer tokens `/v2/video/query/` refuses.
        bad_tokens: Vec<String>,
        /// Video ids `/v2/video/query/` does not return (private, deleted).
        hidden: Vec<i64>,
        /// One entry per `/v2/video/query/` request: (query string, ids asked, bearer token).
        video_queries: Vec<(String, Vec<String>, String)>,
    }

    struct Server {
        state: Arc<Mutex<Fake>>,
        stop: Arc<AtomicBool>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    fn spawn_tiktok(access: &str) -> Server {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(Fake { access: access.into(), privacy: vec!["SELF_ONLY".into(), "MUTUAL_FOLLOW_FRIENDS".into()], base, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                let Ok((mut s, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let _ = s.set_nonblocking(false);
                let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                handle(&st, &mut s);
            }
        });
        Server { state, stop }
    }

    fn handle(st: &Arc<Mutex<Fake>>, s: &mut TcpStream) {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if s.read(&mut byte).unwrap_or(0) == 0 {
                return;
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let first = head.lines().next().unwrap_or("").to_owned();
        let header = |name: &str| head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix(&format!("{name}:")).map(|_| l.split_once(':').unwrap().1.trim().to_owned()));
        let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut sum = 0u64;
        let mut body = Vec::new();
        let mut left = len;
        let mut chunk = vec![0u8; 1 << 16];
        while left > 0 {
            let want = left.min(chunk.len());
            let n = s.read(&mut chunk[..want]).unwrap_or(0);
            if n == 0 {
                break;
            }
            left -= n;
            if first.starts_with("PUT") {
                sum = chunk[..n].iter().fold(sum, |a, b| a.wrapping_add(*b as u64));
            } else {
                body.extend_from_slice(&chunk[..n]);
            }
        }
        let mut g = st.lock().unwrap();
        let authed = header("authorization").as_deref() == Some(&format!("Bearer {}", g.access));
        let json_reply = |v: Value| (200u16, v.to_string());
        let (status, reply) = if first.starts_with("POST /v2/post/publish/creator_info/query/") {
            if !authed { json_reply(json!({"data": {}, "error": {"code": "access_token_invalid", "message": "x"}})) } else {
                json_reply(json!({"data": {"creator_username": "cuenta", "creator_nickname": "Cuenta", "privacy_level_options": g.privacy, "comment_disabled": false, "duet_disabled": false, "stitch_disabled": false, "max_video_post_duration_sec": 300}, "error": {"code": "ok", "message": ""}}))
            }
        } else if first.starts_with("POST /v2/post/publish/video/init/") {
            let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            g.init_bodies.push(v);
            match g.init_error.clone() {
                Some(code) => json_reply(json!({"data": {}, "error": {"code": code, "message": "refused"}})),
                None => {
                    let url = if g.evil_upload_url { "http://evil.example/upload".to_owned() } else { format!("{}/upload/?upload_id=1&upload_token=t", g.base) };
                    json_reply(json!({"data": {"publish_id": "v_pub_file~v2-1.42", "upload_url": url}, "error": {"code": "ok", "message": ""}}))
                }
            }
        } else if first.starts_with("POST /v2/post/publish/inbox/video/init/") {
            let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            g.inbox_bodies.push(v);
            let url = format!("{}/upload/?upload_id=2&upload_token=t", g.base);
            match g.inbox_error.clone() {
                Some(code) => (403, json!({"data": {}, "error": {"code": code, "message": "refused"}}).to_string()),
                None => json_reply(json!({"data": {"publish_id": "v_inbox_file~v2-1.77", "upload_url": url}, "error": {"code": "ok", "message": ""}})),
            }
        } else if first.starts_with("PUT /upload/") {
            let range = header("content-range").unwrap_or_default();
            let ct = header("content-type").unwrap_or_default();
            let nums: Vec<u64> = range.trim_start_matches("bytes ").split(|c| c == '-' || c == '/').filter_map(|p| p.parse().ok()).collect();
            let ok = nums.len() == 3 && nums[1] - nums[0] + 1 == len as u64;
            if !ok {
                (400, String::new())
            } else if g.lose_last_chunk && nums[1] + 1 == nums[2] {
                return;
            } else {
                g.uploads.push((nums[0], nums[1], nums[2], len as u64, ct));
                g.upload_sum = g.upload_sum.wrapping_add(sum);
                if g.lose_last_answer && nums[1] + 1 == nums[2] {
                    return;
                }
                (if nums[1] + 1 == nums[2] { 201 } else { 206 }, String::new())
            }
        } else if first.starts_with("POST /v2/post/publish/status/fetch/") {
            g.statuses_asked += 1;
            let bearer = header("authorization").unwrap_or_default().trim_start_matches("Bearer ").to_owned();
            let next = if g.script.is_empty() { "PROCESSING_UPLOAD".to_owned() } else if g.script.len() > 1 { g.script.remove(0) } else { g.script[0].clone() };
            let (state, reason) = next.split_once(':').map_or((next.as_str(), None), |(a, b)| (a, Some(b)));
            let ids = if state == "PUBLISH_COMPLETE" { g.post_ids.clone() } else { vec![] };
            let received: u64 = g.uploads.iter().map(|u| u.1 + 1).max().unwrap_or(0);
            if !g.status_errors.is_empty() {
                let code = g.status_errors.remove(0);
                (429, json!({"data": {}, "error": {"code": code, "message": "later"}}).to_string())
            } else if g.bad_tokens.contains(&bearer) {
                json_reply(json!({"data": {}, "error": {"code": "access_token_invalid", "message": "The access token is invalid or not found in the request."}}))
            } else {
                json_reply(json!({"data": {"uploaded_bytes": (!g.hide_bytes).then_some(received), "status": state, "fail_reason": reason, "publicaly_available_post_id": ids}, "error": {"code": "ok", "message": ""}}))
            }
        } else if first.starts_with("POST /v2/video/query/") {
            let bearer = header("authorization").unwrap_or_default().trim_start_matches("Bearer ").to_owned();
            let asked: Vec<String> = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["filters"]["video_ids"].as_array().map(|l| l.iter().map(|x| x.as_str().unwrap_or("?").to_owned()).collect())).unwrap_or_default();
            g.video_queries.push((first.clone(), asked.clone(), bearer.clone()));
            let tick = g.video_queries.len() as i64;
            if g.bad_tokens.contains(&bearer) {
                json_reply(json!({"data": {}, "error": {"code": "access_token_invalid", "message": "The access token is invalid or not found in the request."}}))
            } else if asked.len() > 20 {
                json_reply(json!({"data": {}, "error": {"code": "invalid_params", "message": "too many video ids"}}))
            } else {
                // Numbers grow with every request, so a second snapshot differs from the first.
                let videos: Vec<Value> = asked.iter().filter_map(|id| id.parse::<i64>().ok()).filter(|id| !g.hidden.contains(id)).map(|id| {
                    json!({"id": id.to_string(), "create_time": 1_700_000_000, "view_count": 1000 * tick + id % 1000, "like_count": 10 * tick, "comment_count": 2 * tick, "share_count": tick})
                }).collect();
                json_reply(json!({"data": {"videos": videos, "cursor": 0, "has_more": false}, "error": {"code": "ok", "message": ""}}))
            }
        } else {
            (404, "{}".into())
        };
        drop(g);
        let _ = s.write_all(format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes());
    }

    struct Env {
        store: Shared,
        tt: Server,
        dir: std::path::PathBuf,
        account: i64,
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Env {
        fn drop(&mut self) {
            set_endpoints(None);
            POLL_MS.store(5000, Ordering::Relaxed);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn env(scope: &str) -> Env {
        let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pusher-publish-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::flow::set_data_dir(dir.clone());
        POLL_MS.store(20, Ordering::Relaxed);
        let tt = spawn_tiktok("act.pub");
        set_endpoints(Some(Endpoints::local(&tt.state.lock().unwrap().base.clone()).unwrap()));
        let store: Shared = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let account = lock(&store).add_account("@cuenta", "", 0, 1).unwrap();
        crate::flow::write_private(&crate::flow::oauth_file(account).unwrap(), &json!({"client_key": "K", "client_secret": "S"}).to_string()).unwrap();
        let now = crate::scheduler::unix_now();
        lock(&store).set_linked(account, &pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() }, scope, now).unwrap();
        tiktok::save_tokens(account, &Stored { access_token: "act.pub".into(), refresh_token: "rft".into(), open_id: "o".into(), scope: scope.into(), access_expires_at: now + 7200, refresh_expires_at: now + 10_000_000 }).unwrap();
        Env { store, tt, dir, account, _guard: guard }
    }

    /// A rendered video of `size` bytes: real content when small, sparse when big.
    fn ready_slot(e: &Env, size: u64) -> (i64, std::path::PathBuf) {
        let file = e.dir.join(format!("render-{size}.mp4"));
        if size <= 8 << 20 {
            let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            std::fs::write(&file, bytes).unwrap();
        } else {
            std::fs::File::create(&file).unwrap().set_len(size).unwrap();
        }
        let s = lock(&e.store);
        let slot = s.add_slot(DEFAULT_WORKSPACE, &NewSlot { account: "@cuenta".into(), at: crate::scheduler::unix_now() + 600, local_hour: 12, title: "Night cut".into(), project_dir: e.dir.clone(), output: file.clone() }).unwrap();
        s.transition_slot(slot, SlotState::Creating, None).unwrap();
        s.transition_slot(slot, SlotState::Ready, None).unwrap();
        (slot, file)
    }

    fn opts(privacy: &str) -> PostOptions {
        PostOptions { privacy_level: privacy.into(), caption: "Night cut #pusher".into(), disable_comment: false, disable_duet: true, disable_stitch: false, ai_label: true }
    }

    fn wait_publish(e: &Env, slot: i64, want: &str) -> crate::store::Publish {
        for _ in 0..600 {
            if let Some(p) = lock(&e.store).latest_publish(slot).unwrap() {
                if p.status == want {
                    return p;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("never {want}: {:?}", lock(&e.store).latest_publish(slot).unwrap());
    }

    #[test]
    fn a_ready_video_is_uploaded_whole_and_the_slot_becomes_published_when_tiktok_confirms() {
        let e = env("user.info.basic,video.publish");
        let (slot, file) = ready_slot(&e, 3 << 20);
        e.tt.state.lock().unwrap().script = vec!["PROCESSING_UPLOAD".into(), "PUBLISH_COMPLETE".into()];
        let id = start(&e.store, slot, opts("SELF_ONLY"), crate::scheduler::unix_now()).unwrap();
        let p = wait_publish(&e, slot, "complete");
        assert_eq!((p.id, p.publish_id.as_deref(), p.privacy.as_str()), (id, Some("v_pub_file~v2-1.42"), "SELF_ONLY"));
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Published);
        assert!(lock(&e.store).get_slot(slot).unwrap().unwrap().reason.unwrap().contains("v_pub_file~v2-1.42"));

        let g = e.tt.state.lock().unwrap();
        let init = &g.init_bodies[0];
        assert_eq!((init["post_info"]["privacy_level"].as_str(), init["post_info"]["title"].as_str(), init["post_info"]["disable_duet"].as_bool(), init["post_info"]["is_aigc"].as_bool()), (Some("SELF_ONLY"), Some("Night cut #pusher"), Some(true), Some(true)));
        let size = std::fs::metadata(&file).unwrap().len();
        assert_eq!((init["source_info"]["video_size"].as_u64(), init["source_info"]["chunk_size"].as_u64(), init["source_info"]["total_chunk_count"].as_u64()), (Some(size), Some(size), Some(1)));
        assert_eq!(g.uploads, vec![(0, size - 1, size, size, "video/mp4".to_string())], "one request, the whole file, correct range");
        let expect: u64 = std::fs::read(&file).unwrap().iter().fold(0u64, |a, b| a.wrapping_add(*b as u64));
        assert_eq!(g.upload_sum, expect, "TikTok received exactly the bytes of the file");
        assert!(g.statuses_asked >= 2, "the status is followed until it is decided");
        drop(g);
        assert!(!e.dir.join("uploads").join(format!("{id}.chunk")).exists(), "no chunk is left on disk");
        // A video that was posted cannot be posted again.
        assert!(start(&e.store, slot, opts("SELF_ONLY"), 0).unwrap_err().contains("rendered video"), "its slot is no longer ready");
    }

    #[test]
    fn a_big_video_is_sent_in_ordered_contiguous_chunks_that_add_up() {
        let e = env("user.info.basic,video.publish");
        let size: u64 = 70 << 20;
        let (slot, _) = ready_slot(&e, size);
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        start(&e.store, slot, opts("SELF_ONLY"), crate::scheduler::unix_now()).unwrap();
        wait_publish(&e, slot, "complete");
        let g = e.tt.state.lock().unwrap();
        assert_eq!(g.uploads.len(), 2);
        assert_eq!((g.uploads[0].0, g.uploads[0].1), (0, (32 << 20) - 1));
        assert_eq!((g.uploads[1].0, g.uploads[1].1, g.uploads[1].2), (32 << 20, size - 1, size), "the last chunk takes the remainder");
        assert_eq!(g.uploads.iter().map(|u| u.3).sum::<u64>(), size);
        let init = &g.init_bodies[0];
        assert_eq!((init["source_info"]["chunk_size"].as_u64(), init["source_info"]["total_chunk_count"].as_u64()), (Some(32 << 20), Some(2)));
    }

    #[test]
    fn every_refusal_is_explained_posts_nothing_and_leaves_the_video_ready_to_retry() {
        let e = env("user.info.basic,video.publish");
        let (slot, _) = ready_slot(&e, 1 << 20);
        let now = crate::scheduler::unix_now();

        // Public is not offered to this account: refused before any upload.
        start(&e.store, slot, opts("PUBLIC_TO_EVERYONE"), now).unwrap();
        let p = wait_publish(&e, slot, "failed");
        assert!(p.error.as_deref().unwrap().contains("does not allow") && !p.retry);
        assert!(e.tt.state.lock().unwrap().init_bodies.is_empty() && e.tt.state.lock().unwrap().uploads.is_empty());
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Ready, "the video stays ready");

        // An app that has not passed TikTok's audit: the owner is told what to do.
        e.tt.state.lock().unwrap().init_error = Some("unaudited_client_can_only_post_to_private_accounts".into());
        start(&e.store, slot, opts("SELF_ONLY"), now).unwrap();
        for _ in 0..200 {
            if lock(&e.store).latest_publish(slot).unwrap().unwrap().error.as_deref().is_some_and(|m| m.contains("audit")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let p = lock(&e.store).latest_publish(slot).unwrap().unwrap();
        assert!(p.status == "failed" && p.error.unwrap().contains("not passed the Content Posting audit"), "the audit message, not a raw error code");
        assert!(e.tt.state.lock().unwrap().uploads.is_empty());

        // An upload address that is not TikTok's is never sent the video.
        {
            let mut g = e.tt.state.lock().unwrap();
            g.init_error = None;
            g.evil_upload_url = true;
        }
        start(&e.store, slot, opts("SELF_ONLY"), now).unwrap();
        for _ in 0..200 {
            if lock(&e.store).latest_publish(slot).unwrap().unwrap().error.as_deref().is_some_and(|m| m.contains("does not trust")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(lock(&e.store).latest_publish(slot).unwrap().unwrap().error.unwrap().contains("does not trust"));
        assert!(e.tt.state.lock().unwrap().uploads.is_empty());

        // TikTok rejects the file after receiving it: a reason in words, and no retry for a duration problem.
        {
            let mut g = e.tt.state.lock().unwrap();
            g.evil_upload_url = false;
            g.script = vec!["FAILED:duration_check_failed".into()];
        }
        start(&e.store, slot, opts("SELF_ONLY"), now).unwrap();
        for _ in 0..200 {
            if lock(&e.store).latest_publish(slot).unwrap().unwrap().error.as_deref().is_some_and(|m| m.contains("length")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let p = lock(&e.store).latest_publish(slot).unwrap().unwrap();
        assert!(p.status == "failed" && p.error.unwrap().contains("length") && !p.retry);
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Ready, "still not published");

        // Then it works once the cause is gone.
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        start(&e.store, slot, opts("SELF_ONLY"), now).unwrap();
        wait_publish(&e, slot, "complete");
    }

    #[test]
    fn a_draft_goes_to_the_inbox_endpoint_without_post_info_uploads_the_chunks_and_ends_as_sent_to_the_inbox() {
        // Only the upload permission: a draft does not need the publish one.
        let e = env("user.info.basic,video.upload");
        let size: u64 = 70 << 20;
        let (slot, _) = ready_slot(&e, size);
        e.tt.state.lock().unwrap().script = vec!["PROCESSING_UPLOAD".into(), "SEND_TO_USER_INBOX".into()];
        let id = start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, crate::scheduler::unix_now()).unwrap();
        let p = wait_publish(&e, slot, "complete");
        assert_eq!((p.id, p.publish_id.as_deref(), p.mode.as_str()), (id, Some("v_inbox_file~v2-1.77"), "draft"));
        assert_eq!(p.error, None);
        let g = e.tt.state.lock().unwrap();
        assert!(g.init_bodies.is_empty(), "the direct post endpoint is not used");
        assert_eq!(g.inbox_bodies.len(), 1);
        let init = &g.inbox_bodies[0];
        assert!(init.get("post_info").is_none(), "the inbox init has no post_info: {init}");
        assert_eq!((init["source_info"]["source"].as_str(), init["source_info"]["chunk_size"].as_u64(), init["source_info"]["total_chunk_count"].as_u64()), (Some("FILE_UPLOAD"), Some(32 << 20), Some(2)));
        assert_eq!(g.uploads.len(), 2);
        assert_eq!((g.uploads[1].0, g.uploads[1].1, g.uploads[1].2), (32 << 20, size - 1, size));
        assert!(g.statuses_asked >= 2);
        drop(g);
        let slot_row = lock(&e.store).get_slot(slot).unwrap().unwrap();
        assert_eq!(slot_row.state, SlotState::SentToInbox, "a draft in the inbox is not a post");
        assert_eq!(slot_row.reason.as_deref(), Some("Sent to your TikTok inbox as a draft. Open TikTok, add a trending sound and post it."));
        assert!(lock(&e.store).pending_posts_due(i64::MAX).unwrap().is_empty(), "a draft has no post to measure");
        let report = crate::metrics::post_report(&lock(&e.store), slot).unwrap();
        assert_eq!((report["visibility"].as_str(), report["post_ids"].as_array().map(Vec::len)), (Some("none"), Some(0)), "a draft in the inbox is not a post: {report}");
        assert_eq!(draft_message(), "Sent to your TikTok inbox as a draft. Open TikTok, add a trending sound and post it.");
    }

    #[test]
    fn a_draft_can_be_sent_again_or_published_directly_but_a_real_post_is_never_repeated() {
        let e = env("user.info.basic,video.publish,video.upload");
        let (slot, _) = ready_slot(&e, 1 << 20);
        let now = crate::scheduler::unix_now();
        e.tt.state.lock().unwrap().script = vec!["SEND_TO_USER_INBOX".into()];
        let first = start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, now).unwrap();
        wait_publish(&e, slot, "complete");
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::SentToInbox);
        // Again as a draft: a second attempt, the slot stays in the inbox state.
        let second = start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, now).unwrap();
        assert_ne!(first, second);
        for _ in 0..600 {
            if e.tt.state.lock().unwrap().inbox_bodies.len() == 2 && lock(&e.store).latest_publish(slot).unwrap().is_some_and(|p| p.id == second && p.status == "complete") {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(e.tt.state.lock().unwrap().inbox_bodies.len(), 2, "the video went to the inbox twice");
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::SentToInbox);
        // Directly after a draft: it is posted for real.
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        let third = start(&e.store, slot, opts("SELF_ONLY"), now).unwrap();
        for _ in 0..600 {
            if lock(&e.store).latest_publish(slot).unwrap().is_some_and(|p| p.id == third && p.status == "complete") {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Published);
        // A real post is not repeated, as a post or as a draft.
        assert!(start(&e.store, slot, opts("SELF_ONLY"), now).unwrap_err().contains("Only a rendered video"), "{:?}", lock(&e.store).get_slot(slot).unwrap().unwrap().state);
        assert!(start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, now).unwrap_err().contains("Only a rendered video"));
    }

    #[test]
    fn a_draft_the_owner_posts_while_tiktok_is_still_asked_becomes_published_and_measured() {
        let e = env("user.info.basic,video.upload");
        let (slot, _) = ready_slot(&e, 1 << 20);
        e.tt.state.lock().unwrap().post_ids = vec![7_300_000_000_000_000_002];
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, crate::scheduler::unix_now()).unwrap();
        wait_publish(&e, slot, "complete");
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Published);
        let report = crate::metrics::post_report(&lock(&e.store), slot).unwrap();
        assert_eq!(report["post_ids"], json!(["7300000000000000002"]), "a post TikTok completed is measured: {report}");
    }

    #[test]
    fn too_many_pending_drafts_is_explained_and_nothing_is_marked() {
        let e = env("user.info.basic,video.upload");
        let (slot, _) = ready_slot(&e, 1 << 20);
        e.tt.state.lock().unwrap().inbox_error = Some("spam_risk_too_many_pending_share".into());
        start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, crate::scheduler::unix_now()).unwrap();
        let p = wait_publish(&e, slot, "failed");
        assert_eq!(p.error.as_deref(), Some("TikTok allows at most 5 unposted drafts in 24 hours. Post or delete some drafts in the TikTok app, then try again."));
        assert!(!p.retry);
        assert!(e.tt.state.lock().unwrap().uploads.is_empty(), "no video was sent");
        let row = lock(&e.store).get_slot(slot).unwrap().unwrap();
        assert_eq!((row.state, row.reason), (SlotState::Ready, None), "the slot is untouched");
        assert!(lock(&e.store).pending_posts_due(i64::MAX).unwrap().is_empty());
    }

    #[test]
    fn a_draft_needs_the_upload_permission_and_says_so_without_sending_anything() {
        let e = env("user.info.basic,video.publish");
        let (slot, _) = ready_slot(&e, 1 << 20);
        start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, crate::scheduler::unix_now()).unwrap();
        let p = wait_publish(&e, slot, "failed");
        assert_eq!(p.error.as_deref(), Some(DRAFT_SCOPE_ERROR));
        assert!(DRAFT_SCOPE_ERROR.contains("video.upload") && DRAFT_SCOPE_ERROR.contains("link it again"));
        let g = e.tt.state.lock().unwrap();
        assert!(g.inbox_bodies.is_empty() && g.init_bodies.is_empty() && g.uploads.is_empty());
        drop(g);
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Ready);
    }

    #[test]
    fn an_unknown_mode_is_refused_and_a_direct_post_is_unchanged() {
        assert_eq!(PostMode::parse(None).unwrap(), PostMode::Direct);
        assert_eq!(PostMode::parse(Some("direct")).unwrap(), PostMode::Direct);
        assert_eq!(PostMode::parse(Some("draft")).unwrap(), PostMode::Draft);
        for bad in ["", "Draft", "inbox", "publish"] {
            assert_eq!(PostMode::parse(Some(bad)).unwrap_err(), "mode must be \"direct\" or \"draft\".");
        }
        // A direct post still uses the post endpoint with post_info and treats the inbox state as unfinished.
        let e = env("user.info.basic,video.publish,video.upload");
        let (slot, _) = ready_slot(&e, 1 << 20);
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Direct, crate::scheduler::unix_now()).unwrap();
        let p = wait_publish(&e, slot, "complete");
        assert_eq!(p.mode, "direct");
        let g = e.tt.state.lock().unwrap();
        assert!(g.inbox_bodies.is_empty());
        assert_eq!(g.init_bodies[0]["post_info"]["privacy_level"], "SELF_ONLY");
    }

    #[test]
    fn a_draft_on_another_network_is_refused_before_anything_starts() {
        let e = env("user.info.basic,video.upload");
        let (_, file) = ready_slot(&e, 1 << 20);
        let slot = {
            let s = lock(&e.store);
            s.add_account_on("youtube", "@canal", "", 0, 1).unwrap();
            let slot = s.add_slot(DEFAULT_WORKSPACE, &NewSlot { account: "@canal".into(), at: 5, local_hour: 1, title: "t".into(), project_dir: e.dir.clone(), output: file }).unwrap();
            s.transition_slot(slot, SlotState::Creating, None).unwrap();
            s.transition_slot(slot, SlotState::Ready, None).unwrap();
            let acc = s.account_for_slot(slot, "@canal").unwrap().unwrap().id;
            s.set_linked(acc, &pusher_core::tiktok::Profile { open_id: "y".into(), ..Default::default() }, "youtube.upload", 1).unwrap();
            slot
        };
        assert_eq!(start_mode(&e.store, slot, opts("SELF_ONLY"), PostMode::Draft, 0).unwrap_err(), "Sending as a draft exists only for TikTok.");
        assert!(lock(&e.store).latest_publish(slot).unwrap().is_none());
    }

    #[test]
    fn preconditions_are_checked_up_front_with_the_reason() {
        let e = env("user.info.basic,user.info.stats");
        let (slot, file) = ready_slot(&e, 1 << 20);
        let now = crate::scheduler::unix_now();
        // The account was linked without the publish permission.
        start(&e.store, slot, opts("SELF_ONLY"), now).unwrap();
        let p = wait_publish(&e, slot, "failed");
        assert!(p.error.unwrap().contains("Publish videos"), "tell the owner which permission to grant");
        assert!(e.tt.state.lock().unwrap().init_bodies.is_empty());

        assert!(start(&e.store, 999, opts("SELF_ONLY"), now).unwrap_err().contains("no such slot"));
        assert!(start(&e.store, slot, opts("EVERYONE"), now).unwrap_err().contains("Choose who"));
        let mut long = opts("SELF_ONLY");
        long.caption = "x".repeat(2201);
        assert!(start(&e.store, slot, long, now).unwrap_err().contains("caption"));
        std::fs::remove_file(&file).unwrap();
        assert!(start(&e.store, slot, opts("SELF_ONLY"), now).unwrap_err().contains("missing"));
        lock(&e.store).set_unlinked(e.account).unwrap();
        std::fs::write(&file, b"x").unwrap();
        assert!(start(&e.store, slot, opts("SELF_ONLY"), now).unwrap_err().contains("not linked"));
        // A slot that is only planned has no video to post.
        let planned = lock(&e.store).add_slot(DEFAULT_WORKSPACE, &NewSlot { account: "@cuenta".into(), at: now + 9000, local_hour: 3, title: "later".into(), project_dir: e.dir.clone(), output: file.clone() }).unwrap();
        assert!(start(&e.store, planned, opts("SELF_ONLY"), now).unwrap_err().contains("rendered video"));
    }

    #[test]
    fn creator_info_reports_what_the_account_may_post_and_an_attempt_cut_off_mid_processing_resumes() {
        let e = env("user.info.basic,video.publish");
        let info = creator_info(&e.store, e.account, crate::scheduler::unix_now()).unwrap();
        assert_eq!((info.username.as_str(), info.privacy_options.clone(), info.max_duration_sec), ("cuenta", vec!["SELF_ONLY".to_string(), "MUTUAL_FOLLOW_FRIENDS".to_string()], 300));
        // Simulate a restart while TikTok was processing: the attempt is followed up, not lost.
        let (slot, _) = ready_slot(&e, 1 << 20);
        let id = lock(&e.store).begin_publish(slot, e.account, "SELF_ONLY", "c", 1).unwrap();
        lock(&e.store).set_publish(id, "processing", Some("v_pub_file~v2-1.42"), Some(CHECKING), false, 2).unwrap();
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        resume_processing(&e.store);
        resume_processing(&e.store); // a second call does not start a second follower
        wait_publish(&e, slot, "complete");
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Published);
    }

    #[test]
    fn a_lost_answer_to_the_last_chunk_is_settled_by_asking_tiktok_and_is_not_offered_again() {
        let e = env("user.info.basic,video.publish");
        let (slot, _) = ready_slot(&e, 1 << 20);
        {
            let mut g = e.tt.state.lock().unwrap();
            g.lose_last_answer = true;
            g.status_errors = vec!["rate_limit_exceeded".into(), "internal_error".into()];
            g.script = vec!["PROCESSING_UPLOAD".into(), "PUBLISH_COMPLETE".into()];
        }
        start(&e.store, slot, opts("SELF_ONLY"), crate::scheduler::unix_now()).unwrap();
        let p = wait_publish(&e, slot, "complete");
        assert_eq!((p.error, p.retry), (None, false));
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Published);
        assert_eq!(e.tt.state.lock().unwrap().init_bodies.len(), 1, "one post was opened");
        assert!(crate::notify::sent().contains(&("Published", "Night cut · @cuenta".into())));
    }

    #[test]
    fn a_last_chunk_that_never_arrived_fails_and_can_be_published_again() {
        let e = env("user.info.basic,video.publish");
        let (slot, _) = ready_slot(&e, 1 << 20);
        e.tt.state.lock().unwrap().lose_last_chunk = true;
        start(&e.store, slot, opts("SELF_ONLY"), crate::scheduler::unix_now()).unwrap();
        let p = wait_publish(&e, slot, "failed");
        assert_eq!((p.error.as_deref(), p.retry), (Some(PARTIAL_ERROR), true));
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Ready);
        // `fail` tells the owner right after storing the failure.
        std::thread::sleep(Duration::from_millis(100));
        assert!(crate::notify::sent().contains(&("Post not published", format!("Night cut · @cuenta: {PARTIAL_ERROR}"))));
    }

    #[test]
    fn an_upload_cut_by_a_restart_is_settled_by_asking_tiktok() {
        let e = env("user.info.basic,video.publish");
        let cut = |slot: i64| {
            let now = crate::scheduler::unix_now();
            let id = lock(&e.store).begin_publish(slot, e.account, "SELF_ONLY", "c", now).unwrap();
            lock(&e.store).set_publish(id, "uploading", Some("v_pub_file~v2-1.42"), None, false, now).unwrap();
            assert_eq!(lock(&e.store).fail_interrupted_publishes(now).unwrap(), 0, "TikTok is asked first");
            assert!(lock(&e.store).begin_publish(slot, e.account, "SELF_ONLY", "c", now).unwrap_err().contains("already being published"));
            resume_processing(&e.store);
        };
        // TikTok had the whole file: it is posted, and never offered again.
        let (arrived, _) = ready_slot(&e, 1 << 20);
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        cut(arrived);
        wait_publish(&e, arrived, "complete");
        // TikTok had only part of it: nothing was posted and it can be sent again.
        let (partial, _) = ready_slot(&e, 2 << 20);
        e.tt.state.lock().unwrap().script = vec!["PROCESSING_UPLOAD".into()];
        cut(partial);
        let p = wait_publish(&e, partial, "failed");
        assert_eq!((p.error.as_deref(), p.retry), (Some(PARTIAL_ERROR), true));
        // TikTok never says how much it has: after the deadline the owner is told to look, not to retry.
        let (unknown, _) = ready_slot(&e, 3 << 20);
        e.tt.state.lock().unwrap().hide_bytes = true;
        let old = crate::scheduler::unix_now() - UPLOAD_DEADLINE_SECS - 1;
        let id = lock(&e.store).begin_publish(unknown, e.account, "SELF_ONLY", "c", old).unwrap();
        lock(&e.store).set_publish(id, "processing", Some("v_pub_file~v2-1.42"), None, false, old).unwrap();
        resume_processing(&e.store);
        let p = wait_publish(&e, unknown, "failed");
        assert_eq!((p.error.as_deref(), p.retry), (Some(UNSURE_ERROR), false));
    }
    // ------------------------------------------------------------- metrics --

    const METRICS_SCOPE: &str = "user.info.basic,user.info.stats,video.list,video.publish";

    /// Tokens good for months, so a test can move `now` far ahead without renewals.
    fn long_tokens(account: i64, token: &str, scope: &str, base: i64) {
        tiktok::save_tokens(account, &Stored { access_token: token.into(), refresh_token: "rft".into(), open_id: "o".into(), scope: scope.into(), access_expires_at: base + 100 * 86_400, refresh_expires_at: base + 200 * 86_400 }).unwrap();
    }

    /// Another linked account with its own token.
    fn other_account(e: &Env, handle: &str, token: &str, scope: &str, base: i64) -> i64 {
        let id = lock(&e.store).add_account(handle, "", 0, 1).unwrap();
        crate::flow::write_private(&crate::flow::oauth_file(id).unwrap(), &json!({"client_key": "K", "client_secret": "S"}).to_string()).unwrap();
        lock(&e.store).set_linked(id, &pusher_core::tiktok::Profile { open_id: format!("o-{id}"), ..Default::default() }, scope, base).unwrap();
        long_tokens(id, token, scope, base);
        id
    }

    /// A publish of `handle` that completed at `t0`; `ids` are the post ids TikTok gave with it.
    fn seed_post(e: &Env, account: i64, handle: &str, t0: i64, ids: &[i64]) -> (i64, i64) {
        let mut s = lock(&e.store);
        let slot = s.add_slot(DEFAULT_WORKSPACE, &NewSlot { account: handle.into(), at: t0, local_hour: 12, title: "t".into(), project_dir: e.dir.clone(), output: e.dir.join("x.mp4") }).unwrap();
        let publish = s.begin_publish(slot, account, "PUBLIC_TO_EVERYONE", "", t0).unwrap();
        s.set_publish(publish, "complete", Some(&format!("v_pub~{publish}")), None, false, t0).unwrap();
        s.begin_post_tracking(publish, t0, t0 + 60, ids).unwrap();
        (slot, publish)
    }

    fn asked(e: &Env) -> u32 {
        e.tt.state.lock().unwrap().statuses_asked
    }

    fn queries(e: &Env) -> usize {
        e.tt.state.lock().unwrap().video_queries.len()
    }

    // S2
    #[test]
    fn a_completed_publish_stores_every_post_id_it_came_with_and_the_post_is_public() {
        let e = env(METRICS_SCOPE);
        let (slot, _) = ready_slot(&e, 1 << 20);
        {
            let mut g = e.tt.state.lock().unwrap();
            g.script = vec!["PUBLISH_COMPLETE".into()];
            g.post_ids = vec![7123456789012345678, 7123456789012345679];
        }
        start(&e.store, slot, opts("SELF_ONLY"), crate::scheduler::unix_now()).unwrap();
        wait_publish(&e, slot, "complete");
        let s = lock(&e.store);
        assert_eq!(s.slot_posts(slot).unwrap(), Some(("public".to_string(), vec![7123456789012345678, 7123456789012345679])));
        assert!(s.pending_posts_due(i64::MAX).unwrap().is_empty(), "nothing left to look for");
        let report = crate::metrics::post_report(&s, slot).unwrap();
        assert_eq!(report, json!({"slot_id": slot, "visibility": "public", "post_ids": ["7123456789012345678", "7123456789012345679"], "snapshots": []}));
    }

    // S2
    #[test]
    fn ids_that_come_after_completion_are_asked_for_with_a_growing_wait_and_found() {
        let e = env(METRICS_SCOPE);
        let (slot, _) = ready_slot(&e, 1 << 20);
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        start(&e.store, slot, opts("MUTUAL_FOLLOW_FRIENDS"), crate::scheduler::unix_now()).unwrap();
        let t0 = wait_publish(&e, slot, "complete").updated_at;
        assert_eq!(lock(&e.store).slot_posts(slot).unwrap(), Some(("pending".to_string(), vec![])), "complete, but not public yet: not an error");
        let base = asked(&e);

        assert_eq!(crate::metrics::follow_posts(&e.store, t0 + 59), 0);
        assert_eq!(asked(&e), base, "the first question waits a minute");
        assert_eq!(crate::metrics::follow_posts(&e.store, t0 + 60), 0);
        assert_eq!(asked(&e), base + 1);
        crate::metrics::follow_posts(&e.store, t0 + 60 + 299);
        assert_eq!(asked(&e), base + 1, "then five minutes");
        crate::metrics::follow_posts(&e.store, t0 + 60 + 300);
        assert_eq!(asked(&e), base + 2);
        crate::metrics::follow_posts(&e.store, t0 + 360 + 899);
        assert_eq!(asked(&e), base + 2, "then fifteen");
        assert_eq!(lock(&e.store).slot_posts(slot).unwrap().unwrap().0, "pending");

        e.tt.state.lock().unwrap().post_ids = vec![705];
        assert_eq!(crate::metrics::follow_posts(&e.store, t0 + 360 + 900), 1);
        assert_eq!(lock(&e.store).slot_posts(slot).unwrap(), Some(("public".to_string(), vec![705])));
        crate::metrics::follow_posts(&e.store, t0 + 100_000);
        assert_eq!(asked(&e), base + 3, "once public it is not asked again");
    }

    // S2 (L6)
    #[test]
    fn a_self_only_publish_without_ids_is_private_at_once_and_never_measured_while_others_still_follow_up() {
        let e = env(METRICS_SCOPE);
        long_tokens(e.account, "act.pub", METRICS_SCOPE, crate::scheduler::unix_now());
        let (slot, _) = ready_slot(&e, 1 << 20);
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        start(&e.store, slot, opts("SELF_ONLY"), crate::scheduler::unix_now()).unwrap();
        let t0 = wait_publish(&e, slot, "complete").updated_at;
        assert_eq!(lock(&e.store).slot_posts(slot).unwrap(), Some(("private".to_string(), vec![])), "private at once, not after 72 h");
        assert!(lock(&e.store).pending_posts_due(i64::MAX).unwrap().is_empty(), "nothing to follow up");
        let base = asked(&e);
        assert_eq!(crate::metrics::follow_posts(&e.store, t0 + 3600), 0);
        assert_eq!(asked(&e), base, "TikTok is not asked about it again");
        assert_eq!(crate::metrics::refresh_metrics(&e.store, t0 + 2 * 86_400), 0);
        assert_eq!(queries(&e), 0, "never measured");
        let s = lock(&e.store);
        assert!(s.metrics_state(e.account).unwrap().is_none_or(|m| m.error.is_none()), "never an error");
        assert_eq!(s.get_account(e.account).unwrap().unwrap().auth_state, "linked");
        drop(s);
        // Another privacy still waits for its ids, up to 72 h.
        let (public, publish) = seed_post(&e, e.account, "@cuenta", t0, &[]);
        lock(&e.store).set_publish(publish, "complete", None, None, false, t0).unwrap();
        assert_eq!(lock(&e.store).slot_posts(public).unwrap().unwrap().0, "pending", "PUBLIC_TO_EVERYONE keeps the 72 h follow-up");
    }

    // S2
    #[test]
    fn a_post_that_never_becomes_public_is_private_after_72_hours_without_an_error_and_is_not_measured() {
        let e = env(METRICS_SCOPE);
        let t0 = crate::scheduler::unix_now();
        long_tokens(e.account, "act.pub", METRICS_SCOPE, t0);
        let (slot, _) = seed_post(&e, e.account, "@cuenta", t0, &[]);
        let deadline = t0 + 72 * 3600;
        let mut now = t0;
        while now < deadline - 60 {
            now += 60;
            assert_eq!(crate::metrics::follow_posts(&e.store, now), 0);
        }
        assert_eq!(lock(&e.store).slot_posts(slot).unwrap().unwrap().0, "pending", "still looking just before 72 h");
        let questions = asked(&e);
        assert!((10..=50).contains(&questions), "a bounded back-off, not a tight loop: {questions} questions in 72 h");
        assert_eq!(crate::metrics::follow_posts(&e.store, deadline), 1, "decided exactly at 72 h");
        assert_eq!(lock(&e.store).slot_posts(slot).unwrap(), Some(("private".to_string(), vec![])));
        assert_eq!(asked(&e), questions + 1, "one last question at the deadline");
        assert_eq!(crate::metrics::follow_posts(&e.store, deadline + 7200), 0);
        assert_eq!(asked(&e), questions + 1, "private posts are not asked about again");
        assert_eq!(crate::metrics::refresh_metrics(&e.store, deadline + 86_400), 0);
        assert_eq!(queries(&e), 0, "no per-video numbers for a private post");
        let s = lock(&e.store);
        assert_eq!(crate::metrics::post_report(&s, slot).unwrap()["visibility"], "private");
        assert!(s.metrics_state(e.account).unwrap().is_none_or(|m| m.error.is_none()), "never an error");
        assert_eq!(s.get_account(e.account).unwrap().unwrap().auth_state, "linked");
    }

    // S2
    #[test]
    fn the_search_for_post_ids_survives_a_restart() {
        let e = env(METRICS_SCOPE);
        let t0 = crate::scheduler::unix_now();
        let path = e.dir.join("restart.db");
        let (slot, publish) = {
            let mut s = Store::open(&path).unwrap();
            assert_eq!(s.add_account("@cuenta", "", 0, 1).unwrap(), e.account);
            s.set_linked(e.account, &pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() }, METRICS_SCOPE, t0).unwrap();
            let slot = s.add_slot(DEFAULT_WORKSPACE, &NewSlot { account: "@cuenta".into(), at: t0, local_hour: 12, title: "t".into(), project_dir: e.dir.clone(), output: e.dir.join("x.mp4") }).unwrap();
            let publish = s.begin_publish(slot, e.account, "PUBLIC_TO_EVERYONE", "", t0).unwrap();
            s.set_publish(publish, "complete", Some("v_pub~1"), None, false, t0).unwrap();
            s.begin_post_tracking(publish, t0, t0 + 60, &[]).unwrap();
            (slot, publish)
        };
        let reopened: Shared = Arc::new(Mutex::new(Store::open(&path).unwrap()));
        let due = lock(&reopened).pending_posts_due(t0 + 60).unwrap();
        assert_eq!((due.len(), due[0].publish_id, due[0].started_at, due[0].tiktok_publish_id.as_str()), (1, publish, t0, "v_pub~1"));
        {
            let mut g = e.tt.state.lock().unwrap();
            g.script = vec!["PUBLISH_COMPLETE".into()];
            g.post_ids = vec![9001];
        }
        assert_eq!(crate::metrics::follow_posts(&reopened, t0 + 61), 1);
        assert_eq!(lock(&reopened).slot_posts(slot).unwrap(), Some(("public".to_string(), vec![9001])));
    }

    // S3
    #[test]
    fn a_public_post_is_measured_at_one_hour_six_hours_a_day_two_days_a_week_then_daily_until_30_days_and_never_again() {
        let e = env(METRICS_SCOPE);
        let t0 = crate::scheduler::unix_now();
        long_tokens(e.account, "act.pub", METRICS_SCOPE, t0);
        let (slot, _) = seed_post(&e, e.account, "@cuenta", t0, &[501]);
        let mut measured_at = Vec::new();
        let mut now = t0;
        while now <= t0 + 40 * 86_400 {
            if crate::metrics::refresh_metrics(&e.store, now) > 0 {
                measured_at.push(now - t0);
            }
            now += 3600;
        }
        let expected = crate::metrics::milestones();
        assert_eq!(&expected[..5], &[3600, 6 * 3600, 86_400, 2 * 86_400, 7 * 86_400]);
        assert_eq!((expected.len(), *expected.last().unwrap()), (28, 30 * 86_400), "then every day until day 30");
        assert_eq!(measured_at, expected, "measured exactly once at each step and never after day 30");
        let snaps = lock(&e.store).slot_snapshots(slot).unwrap();
        assert_eq!(snaps.len(), 28, "every measurement is kept");
        assert_eq!((snaps[0].at, snaps[0].views, snaps[0].likes, snaps[0].comments, snaps[0].shares), (t0 + 3600, 1501, 10, 2, 1), "the first snapshot is not overwritten by later ones");
        assert_eq!((snaps[1].views, snaps[27].views), (2501, 28_501));
        assert!(snaps.windows(2).all(|w| w[0].at < w[1].at));
        let g = e.tt.state.lock().unwrap();
        assert_eq!(g.video_queries.len(), 28);
        let (query, ids, bearer) = &g.video_queries[0];
        assert!(query.contains("fields=id%2Cview_count%2Clike_count%2Ccomment_count%2Cshare_count%2Ccreate_time"), "{query}");
        assert_eq!((ids.as_slice(), bearer.as_str()), (&["501".to_string()][..], "act.pub"), "the account's own token asks for the post");
    }

    // S3
    #[test]
    fn more_than_twenty_posts_are_asked_in_requests_of_at_most_twenty_and_a_missing_video_is_not_an_error() {
        let e = env(METRICS_SCOPE);
        let t0 = crate::scheduler::unix_now();
        long_tokens(e.account, "act.pub", METRICS_SCOPE, t0);
        let ids: Vec<i64> = (1001..=1045).collect();
        let (slot, _) = seed_post(&e, e.account, "@cuenta", t0, &ids);
        e.tt.state.lock().unwrap().hidden = vec![1003];
        assert_eq!(crate::metrics::refresh_metrics(&e.store, t0 + 3600), 44, "TikTok did not return video 1003");
        let g = e.tt.state.lock().unwrap();
        assert_eq!(g.video_queries.iter().map(|q| q.1.len()).collect::<Vec<_>>(), [20, 20, 5]);
        let mut all: Vec<i64> = g.video_queries.iter().flat_map(|q| q.1.iter().map(|i| i.parse().unwrap())).collect();
        all.sort();
        assert_eq!(all, ids, "each post exactly once");
        drop(g);
        let s = lock(&e.store);
        assert_eq!(s.slot_snapshots(slot).unwrap().len(), 44);
        assert!(s.metrics_state(e.account).unwrap().unwrap().error.is_none());
    }

    // S3
    #[test]
    fn one_account_failing_never_blocks_the_others_is_recorded_and_is_not_retried_in_a_tight_loop() {
        let e = env(METRICS_SCOPE);
        let t0 = crate::scheduler::unix_now();
        // The first account (lower id) is the one TikTok refuses.
        long_tokens(e.account, "act.bad", METRICS_SCOPE, t0);
        let good = other_account(&e, "@otra", "act.good", METRICS_SCOPE, t0);
        e.tt.state.lock().unwrap().bad_tokens = vec!["act.bad".into()];
        let (bad_slot, _) = seed_post(&e, e.account, "@cuenta", t0, &[11]);
        let (good_slot, _) = seed_post(&e, good, "@otra", t0, &[22]);
        let now = t0 + 3600;
        assert_eq!(crate::metrics::refresh_metrics(&e.store, now), 1);
        {
            let g = e.tt.state.lock().unwrap();
            assert_eq!(g.video_queries.iter().map(|q| q.2.as_str()).collect::<Vec<_>>(), ["act.bad", "act.good"], "the failing account was tried first and the other still went on");
        }
        {
            let s = lock(&e.store);
            assert_eq!((s.slot_snapshots(bad_slot).unwrap().len(), s.slot_snapshots(good_slot).unwrap().len()), (0, 1));
            let failed = s.metrics_state(e.account).unwrap().unwrap();
            assert!(failed.error.as_deref().is_some_and(|m| !m.is_empty()), "the reason is recorded: {failed:?}");
            assert_eq!((failed.error_at, failed.retry_at), (Some(now), now + crate::metrics::FAILURE_BACKOFF_SECS));
            let ok = s.metrics_state(good).unwrap().unwrap();
            assert_eq!((ok.error, ok.last_ok_at), (None, Some(now)));
            assert_eq!(s.get_account(e.account).unwrap().unwrap().auth_state, "linked", "a refused query never forces a relink");
        }
        // Not again until the back-off is over.
        assert_eq!(crate::metrics::refresh_metrics(&e.store, now + 10), 0);
        assert_eq!(queries(&e), 2);
        assert_eq!(crate::metrics::refresh_metrics(&e.store, now + crate::metrics::FAILURE_BACKOFF_SECS - 1), 0);
        assert_eq!(queries(&e), 2);
        // Once TikTok accepts it again it is measured and the error is gone.
        e.tt.state.lock().unwrap().bad_tokens.clear();
        let later = now + crate::metrics::FAILURE_BACKOFF_SECS;
        assert_eq!(crate::metrics::refresh_metrics(&e.store, later), 1);
        let s = lock(&e.store);
        assert_eq!(s.slot_snapshots(bad_slot).unwrap().len(), 1);
        let healed = s.metrics_state(e.account).unwrap().unwrap();
        assert_eq!((healed.error, healed.retry_at, healed.last_ok_at), (None, 0, Some(later)));
    }

    // S2 (L7)
    #[test]
    fn an_error_from_following_posts_is_cleared_by_a_later_follow_that_worked() {
        let e = env(METRICS_SCOPE);
        let t0 = crate::scheduler::unix_now();
        long_tokens(e.account, "act.bad", METRICS_SCOPE, t0);
        e.tt.state.lock().unwrap().bad_tokens = vec!["act.bad".into()];
        seed_post(&e, e.account, "@cuenta", t0, &[]);
        lock(&e.store).link_account(DEFAULT_WORKSPACE, e.account).unwrap();
        crate::metrics::follow_posts(&e.store, t0 + 60);
        let error_of = |e: &Env| crate::metrics::overview(&lock(&e.store), DEFAULT_WORKSPACE, None).unwrap()["accounts"][0]["error"].clone();
        assert!(error_of(&e).is_string(), "the failure is reported: {}", error_of(&e));
        e.tt.state.lock().unwrap().bad_tokens.clear();
        crate::metrics::follow_posts(&e.store, t0 + 60 + 300);
        assert_eq!(error_of(&e), serde_json::Value::Null);
    }

    // S3 (L7)
    #[test]
    fn a_retry_time_further_away_than_the_back_off_after_a_clock_rewind_is_not_waited_for() {
        let e = env(METRICS_SCOPE);
        let t0 = crate::scheduler::unix_now();
        long_tokens(e.account, "act.pub", METRICS_SCOPE, t0);
        seed_post(&e, e.account, "@cuenta", t0, &[51]);
        let back = crate::metrics::FAILURE_BACKOFF_SECS;
        // Each case is on a later milestone (1 h, 6 h, 24 h), so a measure taken is due again.
        let now = t0 + 3600;
        lock(&e.store).metrics_failed(e.account, now + 10 * 86_400, "boom", now + 10 * 86_400 + back).unwrap();
        assert_eq!(crate::metrics::refresh_metrics(&e.store, now), 1, "ten days ahead is not a real back-off");
        let now = t0 + 6 * 3600;
        lock(&e.store).metrics_failed(e.account, now, "boom", now + back + 1).unwrap();
        assert_eq!(crate::metrics::refresh_metrics(&e.store, now), 1, "one second beyond the back-off is still too far");
        let now = t0 + 24 * 3600;
        lock(&e.store).metrics_failed(e.account, now, "boom", now + back).unwrap();
        assert_eq!(crate::metrics::refresh_metrics(&e.store, now), 0, "a real back-off is kept");
    }

    // S4
    #[test]
    fn an_account_linked_without_video_list_is_never_asked_and_is_not_forced_to_relink() {
        let e = env("user.info.basic,user.info.stats,video.publish");
        let t0 = crate::scheduler::unix_now();
        long_tokens(e.account, "act.pub", "user.info.basic,video.publish", t0);
        let (slot, _) = seed_post(&e, e.account, "@cuenta", t0, &[31]);
        assert_eq!(crate::metrics::refresh_metrics(&e.store, t0 + 2 * 3600), 0);
        assert_eq!(queries(&e), 0);
        let s = lock(&e.store);
        assert!(s.slot_snapshots(slot).unwrap().is_empty() && s.metrics_state(e.account).unwrap().is_none(), "nothing recorded, no error");
        assert_eq!(s.get_account(e.account).unwrap().unwrap().auth_state, "linked");
    }
}
