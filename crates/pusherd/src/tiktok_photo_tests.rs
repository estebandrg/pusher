//! Photo posts against a fake TikTok that also downloads every photo address
//! it is given, through the "public" prefix the account saved, which here
//! forwards to the daemon's media port.

use super::*;
use crate::publish::POLL_MS;
use crate::store::Store;
use crate::tiktok::{Endpoints, SERIAL, Stored, lock, set_endpoints};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PREFIX: &str = "https://photos.example.com/pusher";

#[derive(Default)]
struct Fake {
    access: String,
    privacy: Vec<String>,
    init_error: Option<String>,
    script: Vec<String>,
    base: String,
    local_port: u16,
    /// The first line of every request, in order.
    requests: Vec<String>,
    init_bodies: Vec<Value>,
    /// (url, HTTP status, content type, body) of every photo TikTok pulled.
    downloads: Vec<(String, u16, String, Vec<u8>)>,
    downloaded: bool,
    statuses_asked: u32,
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
    let state = Arc::new(Mutex::new(Fake { access: access.into(), privacy: vec!["SELF_ONLY".into(), "PUBLIC_TO_EVERYONE".into()], base, ..Default::default() }));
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

/// What TikTok's puller does: GET the address (no redirects followed), here through the owner's forwarding.
fn pull(url: &str, port: u16) -> (u16, String, Vec<u8>) {
    let Some(path) = url.strip_prefix(PREFIX) else { return (0, String::new(), vec![]) };
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return (0, String::new(), vec![]) };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: photos.example.com\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let Some(i) = out.windows(4).position(|w| w == b"\r\n\r\n") else { return (0, String::new(), vec![]) };
    let head = String::from_utf8_lossy(&out[..i]).into_owned();
    let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let ctype = head.lines().find_map(|l| l.strip_prefix("Content-Type: ")).unwrap_or("").to_owned();
    (status, ctype, out[i + 4..].to_vec())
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
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).unwrap_or(());
    let mut g = st.lock().unwrap();
    g.requests.push(first.clone());
    let authed = header("authorization").as_deref() == Some(&format!("Bearer {}", g.access));
    let reply_json = |v: Value| v.to_string();
    let ok = json!({"code": "ok", "message": ""});
    let reply = if !authed {
        reply_json(json!({"data": {}, "error": {"code": "access_token_invalid", "message": "x"}}))
    } else if first.starts_with("POST /v2/post/publish/creator_info/query/") {
        reply_json(json!({"data": {"creator_username": "cuenta", "creator_nickname": "Cuenta", "privacy_level_options": g.privacy, "comment_disabled": false, "duet_disabled": false, "stitch_disabled": false, "max_video_post_duration_sec": 300}, "error": ok}))
    } else if first.starts_with("POST /v2/post/publish/content/init/") {
        g.init_bodies.push(serde_json::from_slice(&body).unwrap_or(Value::Null));
        match g.init_error.clone() {
            Some(code) => reply_json(json!({"data": {}, "error": {"code": code, "message": "refused"}})),
            None => reply_json(json!({"data": {"publish_id": "p_pub_url~v2-1.77"}, "error": ok})),
        }
    } else if first.starts_with("POST /v2/post/publish/status/fetch/") {
        g.statuses_asked += 1;
        if !g.downloaded {
            g.downloaded = true;
            let urls: Vec<String> = g.init_bodies.last().and_then(|b| b["source_info"]["photo_images"].as_array().cloned()).unwrap_or_default().iter().filter_map(|u| u.as_str().map(str::to_owned)).collect();
            let port = g.local_port;
            for u in urls {
                let (code, ctype, bytes) = pull(&u, port);
                g.downloads.push((u, code, ctype, bytes));
            }
        }
        let next = if g.script.is_empty() { "PROCESSING_DOWNLOAD".to_owned() } else if g.script.len() > 1 { g.script.remove(0) } else { g.script[0].clone() };
        let (state, reason) = next.split_once(':').map_or((next.as_str(), None), |(a, b)| (a, Some(b)));
        let ids = if state == "PUBLISH_COMPLETE" { vec![7_300_000_000_000_000_001i64] } else { vec![] };
        reply_json(json!({"data": {"status": state, "fail_reason": reason, "publicaly_available_post_id": ids}, "error": ok}))
    } else {
        "{}".into()
    };
    drop(g);
    let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes());
}

struct Env {
    store: Arc<Mutex<Store>>,
    tt: Server,
    dir: std::path::PathBuf,
    account: i64,
    port: u16,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Env {
    fn drop(&mut self) {
        set_endpoints(None);
        POLL_MS.store(5000, Ordering::Relaxed);
        MAX_WAIT_MS.store(DEFAULT_MAX_WAIT_MS, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

/// A linked TikTok account whose app keys carry `address`.
fn env_with(scope: &str, address: Option<Value>) -> Env {
    let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("pusher-photo-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::flow::set_data_dir(dir.clone());
    POLL_MS.store(20, Ordering::Relaxed);
    let tt = spawn_tiktok("act.photo");
    let port = free_port();
    tt.state.lock().unwrap().local_port = port;
    set_endpoints(Some(Endpoints::local(&tt.state.lock().unwrap().base.clone()).unwrap()));
    let store: Arc<Mutex<Store>> = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let account = lock(&store).add_account("@cuenta", "", 0, 1).unwrap();
    let mut keys = json!({"client_key": "K", "client_secret": "S"});
    if let Some(a) = address {
        for (k, v) in a.as_object().unwrap() {
            keys[k] = v.clone();
        }
    }
    crate::flow::write_private(&crate::flow::oauth_file(account).unwrap(), &keys.to_string()).unwrap();
    let now = crate::scheduler::unix_now();
    lock(&store).set_linked(account, &pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() }, scope, now).unwrap();
    crate::tiktok::save_tokens(account, &Stored { access_token: "act.photo".into(), refresh_token: "rft".into(), open_id: "o".into(), scope: scope.into(), access_expires_at: now + 7200, refresh_expires_at: now + 10_000_000 }).unwrap();
    Env { store, tt, dir, account, port, _guard: guard }
}

fn env() -> Env {
    // The port has to be known before the keys are written, so the address is saved in a second step.
    let e = env_with("user.info.basic,video.publish", None);
    save_address(&e, PREFIX, e.port);
    e
}

fn save_address(e: &Env, base: &str, port: u16) {
    let mut keys = crate::net::oauth_config(e.account).unwrap();
    set_photo_address(&mut keys, json!({"photo_base_url": base, "photo_port": port}).as_object().unwrap()).unwrap();
    crate::flow::write_private(&crate::flow::oauth_file(e.account).unwrap(), &keys.to_string()).unwrap();
}

fn jpeg(w: u16, h: u16, tag: u8) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0];
    v.extend([0xFF, 0xDB, 0, 4, 0, 1]); // a table segment to skip
    v.extend([0xFF, 0xC0, 0, 17, 8]);
    v.extend(h.to_be_bytes());
    v.extend(w.to_be_bytes());
    v.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    v.extend([0xFF, 0xD9, tag, tag, tag]);
    v
}

fn webp_lossy(w: u16, h: u16) -> Vec<u8> {
    let mut payload = vec![0x10, 0, 0, 0x9d, 0x01, 0x2a];
    payload.extend(w.to_le_bytes());
    payload.extend(h.to_le_bytes());
    payload.extend([0; 4]);
    riff(b"VP8 ", &payload)
}

fn webp_lossless(w: u32, h: u32) -> Vec<u8> {
    let bits = (w - 1) | ((h - 1) << 14);
    let mut payload = vec![0x2f];
    payload.extend(bits.to_le_bytes());
    payload.extend([0; 4]);
    riff(b"VP8L", &payload)
}

fn webp_extended(w: u32, h: u32) -> Vec<u8> {
    let mut payload = vec![0, 0, 0, 0];
    payload.extend(&(w - 1).to_le_bytes()[..3]);
    payload.extend(&(h - 1).to_le_bytes()[..3]);
    riff(b"VP8X", &payload)
}

fn riff(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = b"RIFF".to_vec();
    v.extend(((payload.len() + 12) as u32).to_le_bytes());
    v.extend(b"WEBP");
    v.extend(kind);
    v.extend((payload.len() as u32).to_le_bytes());
    v.extend(payload);
    v
}

fn put(e: &Env, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = e.dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn put_dir(e: &Env, name: &str) -> std::path::PathBuf {
    let p = e.dir.join(name);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn consent() -> Consent {
    Consent { disable_comment: true, auto_add_music: true, brand_content_toggle: false, brand_organic_toggle: true, ai_label: true }
}

fn publish(e: &Env, photos: &[std::path::PathBuf], title: &str, description: &str, privacy: &str, cover: usize) -> Result<Published, String> {
    publish_photos(&e.store, e.account, photos, title, description, privacy, cover, &consent())
}

fn requests(e: &Env) -> Vec<String> {
    e.tt.state.lock().unwrap().requests.clone()
}

fn closed(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_err()
}

#[test]
fn a_carousel_is_pulled_by_tiktok_through_the_served_paths_and_followed_to_completion() {
    let e = env();
    let (a, b, c) = (jpeg(1080, 1920, 1), webp_lossy(800, 600), jpeg(500, 500, 3));
    let photos = [put(&e, "uno.jpg", &a), put(&e, "dos.webp", &b), put(&e, "tres.JPEG", &c)];
    e.tt.state.lock().unwrap().script = vec!["PROCESSING_DOWNLOAD".into(), "PROCESSING_DOWNLOAD".into(), "PUBLISH_COMPLETE".into()];
    let done = publish(&e, &photos, "Mi carrusel", "Tres fotos", "SELF_ONLY", 1).unwrap();
    assert_eq!((done.publish_id.as_str(), done.post_ids.clone()), ("p_pub_url~v2-1.77", vec![7_300_000_000_000_000_001]));

    let g = e.tt.state.lock().unwrap();
    // creator info, then init, then status polls, in that order.
    assert_eq!(g.requests[0], "POST /v2/post/publish/creator_info/query/ HTTP/1.1");
    assert_eq!(g.requests[1], "POST /v2/post/publish/content/init/ HTTP/1.1");
    assert!(g.requests[2..].iter().all(|r| r.starts_with("POST /v2/post/publish/status/fetch/")) && g.statuses_asked == 3);
    let urls: Vec<String> = g.init_bodies[0]["source_info"]["photo_images"].as_array().unwrap().iter().map(|u| u.as_str().unwrap().to_owned()).collect();
    assert_eq!(urls.len(), 3);
    assert!(urls[0].starts_with("https://photos.example.com/pusher/p/") && urls[0].ends_with(".jpg") && urls[1].ends_with(".webp") && urls[2].ends_with(".jpg"), "{urls:?}");
    assert!(!urls.iter().any(|u| u.contains("uno") || u.contains("dos") || u.contains("tres")), "paths are tokens, not file names");
    assert_eq!(g.init_bodies[0], json!({
        "post_info": {"title": "Mi carrusel", "description": "Tres fotos", "privacy_level": "SELF_ONLY", "disable_comment": true, "auto_add_music": true,
                      "brand_content_toggle": false, "brand_organic_toggle": true, "is_aigc": true},
        "source_info": {"source": "PULL_FROM_URL", "photo_cover_index": 1, "photo_images": urls},
        "post_mode": "DIRECT_POST",
        "media_type": "PHOTO",
    }));
    // TikTok pulled every photo, exact bytes and type, with no redirect.
    let pulled: Vec<(u16, String, Vec<u8>)> = g.downloads.iter().map(|d| (d.1, d.2.clone(), d.3.clone())).collect();
    assert_eq!(pulled, vec![(200, "image/jpeg".to_owned(), a), (200, "image/webp".to_owned(), b), (200, "image/jpeg".to_owned(), c)]);
    drop(g);
    // The served paths are closed with the post.
    assert!(closed(e.port));
}

#[test]
fn nothing_is_sent_without_a_photo_address_and_the_message_says_what_to_verify() {
    for address in [None, Some(json!({"photo_base_url": PREFIX})), Some(json!({"photo_port": 9}))] {
        let e = env_with("user.info.basic,video.publish", address);
        let photos = [put(&e, "a.jpg", &jpeg(100, 100, 1))];
        let err = publish(&e, &photos, "t", "d", "SELF_ONLY", 0).unwrap_err();
        assert!(err.contains("URL properties") && err.contains("TikTok for Developers"), "{err}");
        assert!(requests(&e).is_empty(), "no request reached TikTok: {:?}", requests(&e));
    }
}

#[test]
fn an_account_without_the_publish_permission_or_link_is_refused_before_anything_is_sent() {
    let e = env_with("user.info.basic", None);
    save_address(&e, PREFIX, e.port);
    let photos = [put(&e, "a.jpg", &jpeg(100, 100, 1))];
    assert!(publish(&e, &photos, "t", "d", "SELF_ONLY", 0).unwrap_err().contains("Publish videos"));
    assert!(requests(&e).is_empty() && closed(e.port));
    drop(e);
    let e = env();
    lock(&e.store).set_auth_state(e.account, "needs_relink").unwrap();
    let photos = [put(&e, "a.jpg", &jpeg(100, 100, 1))];
    assert!(publish(&e, &photos, "t", "d", "SELF_ONLY", 0).unwrap_err().contains("not linked"));
    assert!(requests(&e).is_empty());
}

#[test]
fn photos_that_break_a_limit_are_refused_with_a_clear_message_and_nothing_is_served_or_sent() {
    let e = env();
    let good = put(&e, "good.jpg", &jpeg(1080, 1920, 1));
    let big = e.dir.join("big.jpg");
    let mut bytes = jpeg(100, 100, 1);
    std::fs::write(&big, &bytes).unwrap();
    std::fs::OpenOptions::new().write(true).open(&big).unwrap().set_len(20 * 1024 * 1024 + 1).unwrap();
    let exactly = e.dir.join("exactly.jpg");
    bytes.resize(20 * 1024 * 1024, 0);
    std::fs::write(&exactly, &bytes).unwrap();
    let (long_title, long_description) = ("a".repeat(91), "d".repeat(4001));
    let cases: Vec<(Vec<std::path::PathBuf>, &str, &str, &str, usize, &str)> = vec![
        (vec![], "t", "d", "SELF_ONLY", 0, "at least one photo"),
        ((0..36).map(|_| good.clone()).collect(), "t", "d", "SELF_ONLY", 0, "at most 35 photos"),
        (vec![good.clone()], "t", "d", "SELF_ONLY", 1, "cover must be one of the 1 photos"),
        (vec![good.clone()], &long_title, "d", "SELF_ONLY", 0, "title is longer than 90"),
        (vec![good.clone()], "t", &long_description, "SELF_ONLY", 0, "description is longer than 4000"),
        (vec![put(&e, "p.png", b"\x89PNG\r\n\x1a\n")], "t", "d", "SELF_ONLY", 0, "JPEG or WebP"),
        (vec![put(&e, "noimage.jpg", b"not an image at all")], "t", "d", "SELF_ONLY", 0, "not a JPEG"),
        (vec![put(&e, "wide.jpg", &jpeg(2000, 1000, 1))], "t", "d", "SELF_ONLY", 0, "2000x1000"),
        (vec![put(&e, "tall.webp", &webp_lossless(1080, 2000))], "t", "d", "SELF_ONLY", 0, "1080x2000"),
        (vec![big.clone()], "t", "d", "SELF_ONLY", 0, "20 MB"),
        (vec![e.dir.join("gone.jpg")], "t", "d", "SELF_ONLY", 0, "Cannot read"),
        (vec![put_dir(&e, "folder.jpg")], "t", "d", "SELF_ONLY", 0, "not a file"),
    ];
    for (photos, title, desc, privacy, cover, want) in cases {
        let err = publish(&e, &photos, title, desc, privacy, cover).unwrap_err();
        assert!(err.contains(want), "wanted {want:?}: {err}");
        assert!(closed(e.port), "{want}");
    }
    assert!(requests(&e).iter().all(|r| r.contains("creator_info")), "only the permission check may have reached TikTok: {:?}", requests(&e));
    // The edges are accepted: 20 MB exactly, 35 photos.
    let photos: Vec<_> = std::iter::repeat_n(exactly, 35).collect();
    e.tt.state.lock().unwrap().script = vec!["PUBLISH_COMPLETE".into()];
    publish(&e, &photos, "", "", "SELF_ONLY", 34).unwrap();
    assert_eq!(e.tt.state.lock().unwrap().downloads.len(), 35);
    let init = e.tt.state.lock().unwrap().init_bodies[0].clone();
    assert!(init["post_info"].get("title").is_none() && init["source_info"]["photo_cover_index"] == 34);
}

#[test]
fn a_privacy_level_the_creator_does_not_offer_is_refused_before_the_post_is_initialised() {
    let e = env();
    let photos = [put(&e, "a.jpg", &jpeg(100, 100, 1))];
    let err = publish(&e, &photos, "t", "d", "MUTUAL_FOLLOW_FRIENDS", 0).unwrap_err();
    assert!(err.contains("does not allow") && err.contains("SELF_ONLY, PUBLIC_TO_EVERYONE"), "{err}");
    assert!(!requests(&e).iter().any(|r| r.contains("content/init")) && closed(e.port));
}

#[test]
fn every_refusal_and_failure_is_explained_and_the_paths_are_closed() {
    let cases: [(&str, &str, &str); 9] = [
        ("init", "url_ownership_unverified", "URL properties"),
        ("init", "unaudited_client_can_only_post_to_private_accounts", "private"),
        ("init", "privacy_level_option_mismatch", "privacy level"),
        ("init", "spam_risk_too_many_posts", "daily limit"),
        ("init", "rate_limit_exceeded", "limiting requests"),
        ("status", "url_ownership_unverified", "URL properties"),
        ("status", "photo_pull_failed", "could not download"),
        ("status", "picture_size_check_failed", "size"),
        ("status", "spam_risk_too_many_posts", "daily limit"),
    ];
    for (stage, code, want) in cases {
        let e = env();
        let photos = [put(&e, "a.jpg", &jpeg(100, 100, 1))];
        if stage == "init" {
            e.tt.state.lock().unwrap().init_error = Some(code.into());
        } else {
            e.tt.state.lock().unwrap().script = vec!["PROCESSING_DOWNLOAD".into(), format!("FAILED:{code}")];
        }
        let err = publish(&e, &photos, "t", "d", "SELF_ONLY", 0).unwrap_err();
        assert!(err.contains(want), "{stage} {code}: {err}");
        assert!(closed(e.port), "{stage} {code}: the served paths are closed");
    }
}

#[test]
fn a_post_that_never_finishes_stops_waiting_and_closes_the_paths() {
    let e = env();
    MAX_WAIT_MS.store(150, Ordering::Relaxed);
    let photos = [put(&e, "a.jpg", &jpeg(100, 100, 1))];
    let err = publish(&e, &photos, "t", "d", "SELF_ONLY", 0).unwrap_err();
    assert!(err.contains("still") && err.contains("publish_id") == false, "{err}");
    assert!(e.tt.state.lock().unwrap().statuses_asked >= 2 && closed(e.port));
}

#[test]
fn a_photo_stays_downloadable_for_as_long_as_the_post_is_in_progress() {
    let e = env();
    let photos = [put(&e, "a.jpg", &jpeg(100, 100, 1))];
    // The first answers are "still downloading": the fake pulls on the first one and the path must still answer on a later pull.
    e.tt.state.lock().unwrap().script = vec!["PROCESSING_DOWNLOAD".into(), "PROCESSING_DOWNLOAD".into(), "PUBLISH_COMPLETE".into()];
    let watcher_port = e.port;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (flag, out) = (Arc::new(AtomicBool::new(false)), seen.clone());
    let f2 = flag.clone();
    let t = std::thread::spawn(move || {
        while !f2.load(Ordering::SeqCst) {
            out.lock().unwrap().push(!closed(watcher_port));
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    publish(&e, &photos, "t", "d", "SELF_ONLY", 0).unwrap();
    flag.store(true, Ordering::SeqCst);
    t.join().unwrap();
    assert!(seen.lock().unwrap().iter().any(|open| *open), "the port was open while the post was in progress");
    assert!(closed(e.port));
}

#[test]
fn image_sizes_are_read_from_the_file_without_decoding_it() {
    let e = env();
    let p = |name: &str, bytes: &[u8]| inspect_photo(&put(&e, name, bytes));
    assert_eq!(p("a.jpg", &jpeg(321, 123, 1)), Ok((321, 123)));
    assert_eq!(p("b.jpeg", &jpeg(1080, 1920, 1)), Ok((1080, 1920)));
    assert_eq!(p("c.webp", &webp_lossy(640, 480)), Ok((640, 480)));
    assert_eq!(p("d.webp", &webp_lossless(1000, 1700)), Ok((1000, 1700)));
    assert_eq!(p("e.webp", &webp_extended(1080, 1350)), Ok((1080, 1350)));
    assert!(p("f.jpg", &webp_lossy(10, 10)).unwrap_err().contains("not a JPEG"), "the content decides, not the name");
    assert!(p("g.webp", &jpeg(10, 10, 1)).unwrap_err().contains("not a WebP"));
    assert!(p("h.jpg", &[0xFF, 0xD8, 0xFF, 0xD9]).unwrap_err().contains("size"));
    assert!(p("i.gif", b"GIF89a").unwrap_err().contains("JPEG or WebP"));
}

#[test]
fn the_photo_address_is_saved_with_its_port_or_not_at_all() {
    let set = |keys: &mut Value, body: Value| set_photo_address(keys, body.as_object().unwrap());
    let mut keys = json!({"client_key": "K", "client_secret": "S"});
    set(&mut keys, json!({"photo_base_url": "https://photos.example.com/pusher/", "photo_port": 8123})).unwrap();
    assert_eq!((keys["photo_base_url"].as_str(), keys["photo_port"].as_u64(), keys["client_key"].as_str()), (Some("https://photos.example.com/pusher"), Some(8123), Some("K")));
    for (body, want) in [
        (json!({"photo_base_url": "http://photos.example.com", "photo_port": 80}), "https address"),
        (json!({"photo_base_url": "https://u@photos.example.com", "photo_port": 80}), "https address"),
        (json!({"photo_base_url": "https://photos.example.com/x?a=1", "photo_port": 80}), "https address"),
        (json!({"photo_base_url": "https://photos.example.com/x y", "photo_port": 80}), "https address"),
        (json!({"photo_base_url": 5, "photo_port": 80}), "must be a string"),
        (json!({"photo_port": 0}), "port number"),
        (json!({"photo_port": 70000}), "port number"),
        (json!({"photo_base_url": null}), "go together"),
        (json!({"photo_port": null}), "go together"),
    ] {
        let before = keys.clone();
        let err = set(&mut keys, body).unwrap_err();
        assert!(err.contains(want), "{want}: {err}");
        assert_eq!(keys, before, "a refused save changes nothing");
    }
    set(&mut keys, json!({"photo_base_url": null, "photo_port": null})).unwrap();
    assert!(keys.get("photo_base_url").is_none() && keys.get("photo_port").is_none() && keys["client_key"] == "K");
}

#[test]
fn readiness_asks_for_the_photo_domain_without_blocking_videos() {
    let e = env_with("user.info.basic,video.list,video.publish", None);
    let a = lock(&e.store).get_account(e.account).unwrap().unwrap();
    let r = crate::net::readiness(&a);
    assert_eq!((r["can_publish"].clone(), r["missing"].as_array().unwrap().len()), (json!(true), 0), "videos stay publishable: {r}");
    assert_eq!(r["photo"]["can_publish"], false);
    let missing = r["photo"]["missing"].as_array().unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0]["code"], "photo_domain");
    let m = missing[0]["message"].as_str().unwrap();
    assert!(m.contains("URL properties") && m.contains("TikTok for Developers") && m.contains("photo"), "{m}");
    save_address(&e, PREFIX, 8123);
    let r = crate::net::readiness(&a);
    assert_eq!((r["photo"]["can_publish"].clone(), r["photo"]["missing"].as_array().unwrap().len(), r["can_publish"].clone()), (json!(true), 0, json!(true)));
    // Other networks have no photo section, and an account that is not linked cannot post photos.
    let yt = lock(&e.store).add_account_on("youtube", "@y", "", 0, 2).unwrap();
    assert!(crate::net::readiness(&lock(&e.store).get_account(yt).unwrap().unwrap()).get("photo").is_none());
    lock(&e.store).set_auth_state(e.account, "needs_relink").unwrap();
    let a = lock(&e.store).get_account(e.account).unwrap().unwrap();
    assert_eq!(crate::net::readiness(&a)["photo"]["can_publish"], false);
}
