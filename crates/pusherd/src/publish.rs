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
pub static POLL_MS: AtomicU64 = AtomicU64::new(5000);
const MAX_POLLS: u32 = 120;

static POLLING: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

fn describe(e: &ApiError) -> String {
    match e {
        ApiError::Api { code, .. } => tt::explain_api_error(code).map_or_else(|| e.to_string(), str::to_owned),
        other => other.to_string(),
    }
}

fn api_json(url: &str, access: &str, json: &str, allow_http: bool) -> Result<String, CallError> {
    let config = tt::curl_request(url, "POST", Some(access), Body::Json(json), allow_http).map_err(CallError::Transport)?;
    let (code, body) = curl(&config).map_err(CallError::Transport)?;
    if code >= 500 {
        return Err(CallError::Transport(format!("TikTok answered HTTP {code}")));
    }
    Ok(body)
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
    let (slot, account) = {
        let s = lock(store);
        let slot = s.get_slot(slot_id).map_err(|e| e.to_string())?.ok_or("There is no such slot.")?;
        let account = s.account_by_handle(&slot.account).map_err(|e| e.to_string())?.ok_or_else(|| format!("{} is not a registered account.", slot.account))?;
        (slot, account)
    };
    if slot.state != SlotState::Ready {
        return Err(format!("Only a rendered video can be published. This one is {}.", slot.state.as_str()));
    }
    if !slot.output.is_file() {
        return Err("The rendered video file is missing. Render it again.".into());
    }
    if account.auth_state != "linked" {
        return Err(format!("{} is not linked to TikTok. Link it in Accounts first.", account.handle));
    }
    if !tt::PRIVACY_LEVELS.contains(&opts.privacy_level.as_str()) {
        return Err("Choose who can see the post.".into());
    }
    if opts.caption.encode_utf16().count() > tt::MAX_CAPTION_UTF16 {
        return Err(format!("The caption is longer than {} characters.", tt::MAX_CAPTION_UTF16));
    }
    let id = lock(store).begin_publish(slot_id, account.id, &opts.privacy_level, &opts.caption, now)?;
    let store = store.clone();
    std::thread::spawn(move || run(store, id, slot_id, account.id, slot.output.clone(), opts));
    Ok(id)
}

fn fail(store: &Shared, id: i64, message: &str, retry: bool) {
    let _ = lock(store).set_publish(id, "failed", None, Some(message), retry, crate::scheduler::unix_now());
}

fn run(store: Shared, id: i64, slot_id: i64, account_id: i64, file: std::path::PathBuf, opts: PostOptions) {
    let set = |status: &str, publish_id: Option<&str>| {
        let _ = lock(&store).set_publish(id, status, publish_id, None, false, crate::scheduler::unix_now());
    };
    let now = crate::scheduler::unix_now();
    // 1. What this creator may do, checked against the owner's choices.
    let info = match creator_info(&store, account_id, now) {
        Ok(i) => i,
        Err(e) => return fail(&store, id, &e, false),
    };
    if let Err(e) = tt::validate_post(&opts, &info) {
        return fail(&store, id, &e, false);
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
    let body = tt::init_body(&opts, size, chunk_size, ranges.len() as u64);
    let init = match api_json(&ep.publish_init, &stored.access_token, &body, ep.allow_http).map_err(|e| e.to_string()).and_then(|b| tt::parse_init(&b).map_err(|e| describe(&e))) {
        Ok(i) => i,
        Err(e) => return fail(&store, id, &e, false),
    };
    if !tt::upload_url_ok(&init.upload_url, ep.allow_http) {
        return fail(&store, id, "TikTok returned an upload address Pusher does not trust, so the video was not sent.", false);
    }
    set("uploading", Some(&init.publish_id));
    // 3. Send the file.
    if let Err((e, retry)) = upload(&store, &file, &init.upload_url, size, &ranges, id, ep.allow_http) {
        return fail(&store, id, &e, retry);
    }
    set("processing", None);
    // 4. Follow it until TikTok says what happened.
    follow(&store, id, slot_id, account_id, &init.publish_id);
}

fn upload(store: &Shared, file: &Path, url: &str, size: u64, ranges: &[(u64, u64)], id: i64, allow_http: bool) -> Result<(), (String, bool)> {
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
            if outcome.is_ok() || !transient || attempt == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
        let _ = std::fs::remove_file(&part);
        outcome?;
        let _ = lock(store).set_publish(id, "uploading", None, None, false, crate::scheduler::unix_now());
    }
    Ok(())
}

fn follow(store: &Shared, id: i64, slot_id: i64, account_id: i64, publish_id: &str) {
    {
        let mut g = POLLING.lock().unwrap_or_else(|e| e.into_inner());
        if !g.get_or_insert_with(HashSet::new).insert(id) {
            return; // another thread already follows this attempt
        }
    }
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
        let state = api_json(&ep.publish_status, &stored.access_token, &body, ep.allow_http).map_err(|e| e.to_string()).and_then(|b| tt::parse_post_status(&b).map_err(|e| describe(&e)));
        match state {
            Ok(PostState::Complete) => {
                let s = lock(store);
                let _ = s.set_publish(id, "complete", None, None, false, now);
                let _ = s.transition_slot(slot_id, SlotState::Published, Some(&format!("Published on TikTok ({publish_id}).")));
                let _ = s.sync_variants_from_slots();
                return done();
            }
            Ok(PostState::Failed(reason)) => {
                let (text, retry) = tt::explain_failure(&reason);
                fail(store, id, &text, retry);
                return done();
            }
            Ok(PostState::Draft) | Ok(PostState::Processing(_)) => {}
            // A refusal from TikTok ends it; a network hiccup is retried.
            Err(e) if e.contains("Could not reach") || e.contains("HTTP 5") => {}
            Err(e) => {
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
        let Some(publish_id) = p.publish_id.clone() else { continue };
        let store = store.clone();
        std::thread::spawn(move || follow(&store, p.id, p.slot_id, p.account_id, &publish_id));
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
        evil_upload_url: bool,
        script: Vec<String>,
        init_bodies: Vec<Value>,
        uploads: Vec<(u64, u64, u64, u64, String)>,
        upload_sum: u64,
        statuses_asked: u32,
        base: String,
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
        } else if first.starts_with("PUT /upload/") {
            let range = header("content-range").unwrap_or_default();
            let ct = header("content-type").unwrap_or_default();
            let nums: Vec<u64> = range.trim_start_matches("bytes ").split(|c| c == '-' || c == '/').filter_map(|p| p.parse().ok()).collect();
            let ok = nums.len() == 3 && nums[1] - nums[0] + 1 == len as u64;
            if !ok {
                (400, String::new())
            } else {
                g.uploads.push((nums[0], nums[1], nums[2], len as u64, ct));
                g.upload_sum = g.upload_sum.wrapping_add(sum);
                (if nums[1] + 1 == nums[2] { 201 } else { 206 }, String::new())
            }
        } else if first.starts_with("POST /v2/post/publish/status/fetch/") {
            g.statuses_asked += 1;
            let next = if g.script.is_empty() { "PROCESSING_UPLOAD".to_owned() } else if g.script.len() > 1 { g.script.remove(0) } else { g.script[0].clone() };
            let (state, reason) = next.split_once(':').map_or((next.as_str(), None), |(a, b)| (a, Some(b)));
            json_reply(json!({"data": {"status": state, "fail_reason": reason}, "error": {"code": "ok", "message": ""}}))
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
        lock(&e.store).set_publish(id, "processing", Some("v_pub_file~v2-1.42"), None, false, 2).unwrap();
        e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
        resume_processing(&e.store);
        resume_processing(&e.store); // a second call does not start a second follower
        wait_publish(&e, slot, "complete");
        assert_eq!(lock(&e.store).get_slot(slot).unwrap().unwrap().state, SlotState::Published);
    }
}
