//! Accounts of three networks through the daemon's public commands
//! (`flow::command`), against local stand-in servers for YouTube and
//! Instagram. Nothing here talks to the real services.

use crate::flow::{self, Shared};
use crate::instagram::{self, Endpoints as IgEndpoints};
use crate::store::{DEFAULT_WORKSPACE, Store};
use crate::tiktok::{SERIAL, Stored, lock};
use crate::youtube::{self, Endpoints as YtEndpoints};
use pusher_core::oauth::{pkce_challenge, query_pairs};
use pusher_core::slots::{NewSlot, SlotState};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ------------------------------------------------------- a tiny server --

#[derive(Clone, Debug)]
struct Req {
    method: String,
    /// Path with its query.
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Req {
    fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn pairs(s: &str) -> HashMap<String, String> {
        query_pairs(s).unwrap_or_default().into_iter().collect()
    }
    fn query(&self) -> HashMap<String, String> {
        Self::pairs(self.target.split_once('?').map_or("", |(_, q)| q))
    }
    fn form(&self) -> HashMap<String, String> {
        Self::pairs(&String::from_utf8_lossy(&self.body))
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    fn sum(&self) -> u64 {
        self.body.iter().fold(0u64, |a, b| a.wrapping_add(*b as u64))
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn ok(v: Value) -> Reply {
    Reply { status: 200, headers: vec![], body: v.to_string() }
}
fn status(code: u16, v: Value) -> Reply {
    Reply { status: code, headers: vec![], body: v.to_string() }
}

struct Server {
    base: String,
    seen: Arc<Mutex<Vec<Req>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Server {
    fn requests(&self, prefix: &str) -> Vec<Req> {
        self.seen.lock().unwrap().iter().filter(|r| r.path().starts_with(prefix)).cloned().collect()
    }
}

fn read_request(s: &mut TcpStream) -> Option<Req> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let mut lines = head.lines();
    let first = lines.next()?;
    let (method, rest) = first.split_once(' ')?;
    let target = rest.rsplit_once(' ')?.0.to_owned();
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
    let len: usize = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let mut body = raw[head_end + 4..].to_vec();
    while body.len() < len {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Req { method: method.to_owned(), target, headers, body })
}

/// A server on a free loopback port; `handler(request, base)` answers each request.
fn serve(mut handler: impl FnMut(&Req, &str) -> Reply + Send + 'static) -> Server {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (seen, stop) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
    let (seen2, stop2, base2) = (seen.clone(), stop.clone(), base.clone());
    std::thread::spawn(move || {
        while !stop2.load(Ordering::SeqCst) {
            let Ok((mut s, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
            let Some(req) = read_request(&mut s) else { continue };
            seen2.lock().unwrap().push(req.clone());
            let r = handler(&req, &base2);
            let mut out = format!("HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", r.status, r.body.len());
            for (k, v) in &r.headers {
                out.push_str(&format!("{k}: {v}\r\n"));
            }
            out.push_str("\r\n");
            out.push_str(&r.body);
            let _ = s.write_all(out.as_bytes());
        }
    });
    Server { base, seen, stop }
}

/// The "browser": GET an address and return the status line.
fn browse(url: &str) -> String {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').map_or((rest, String::new()), |(h, p)| (h, format!("/{p}")));
    let mut s = TcpStream::connect(host).unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out.lines().next().unwrap_or("").to_owned()
}

// -------------------------------------------------------------- the env --

struct Env {
    store: Shared,
    dir: std::path::PathBuf,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Env {
    fn drop(&mut self) {
        youtube::set_endpoints(None);
        instagram::set_endpoints(None);
        crate::tiktok::set_endpoints(None);
        crate::publish::POLL_MS.store(5000, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn env() -> Env {
    let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("pusher-networks-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    flow::set_data_dir(dir.clone());
    crate::publish::POLL_MS.store(20, Ordering::Relaxed);
    Env { store: Arc::new(Mutex::new(Store::open_in_memory().unwrap())), dir, _guard: guard }
}

fn rpc(e: &Env, name: &str, body: Value) -> Result<Value, String> {
    let runner: flow::Runner = Arc::new(crate::runner::CliRunner);
    flow::command(&e.store, &runner, name, &body.to_string()).expect("a flow command")
}

fn now() -> i64 {
    crate::scheduler::unix_now()
}

fn account(e: &Env, handle: &str, network: &str) -> i64 {
    rpc(e, "account.add", json!({"handle": handle, "network": network})).unwrap()["id"].as_i64().unwrap()
}

fn listed(e: &Env, id: i64) -> Value {
    rpc(e, "account.list", json!({})).unwrap()["accounts"].as_array().unwrap().iter().find(|a| a["id"] == json!(id)).cloned().expect("listed")
}

fn missing(a: &Value) -> Vec<String> {
    a["readiness"]["missing"].as_array().unwrap().iter().map(|m| m["code"].as_str().unwrap().to_owned()).collect()
}

fn tokens_file(e: &Env, id: i64) -> std::path::PathBuf {
    e.dir.join("oauth").join(format!("{id}.tokens.json"))
}

/// A rendered video of `size` bytes, planned for `account` and made ready.
fn ready_slot(e: &Env, account: i64, handle: &str, size: usize, title: &str, auto: Option<Value>) -> (i64, std::path::PathBuf) {
    let file = e.dir.join(format!("render-{title}-{size}.mp4"));
    std::fs::write(&file, (0..size).map(|i| (i % 251) as u8).collect::<Vec<u8>>()).unwrap();
    let s = lock(&e.store);
    let slot = s.add_slot(DEFAULT_WORKSPACE, &NewSlot { account: handle.into(), at: now() + 600, local_hour: 12, title: title.into(), project_dir: e.dir.clone(), output: file.clone() }).unwrap();
    s.set_slot_account(slot, account).unwrap();
    s.transition_slot(slot, SlotState::Creating, None).unwrap();
    s.transition_slot(slot, SlotState::Ready, None).unwrap();
    if let Some(a) = auto {
        s.set_slot_auto_publish(slot, Some(&a)).unwrap();
    }
    (slot, file)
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

fn wait_link(e: &Env, id: i64, want: &str) -> Value {
    for _ in 0..400 {
        let v = rpc(e, "account.link_status", json!({"id": id})).unwrap();
        if v["state"] == want {
            return v;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("link never {want}: {:?}", rpc(e, "account.link_status", json!({"id": id})));
}

fn slot_state(e: &Env, slot: i64) -> SlotState {
    lock(&e.store).get_slot(slot).unwrap().unwrap().state
}

fn write_tokens(id: i64, access: &str, refresh: &str, open_id: &str, scope: &str, access_in: i64, refresh_in: i64) {
    let t = now();
    crate::tiktok::save_tokens(id, &Stored { access_token: access.into(), refresh_token: refresh.into(), open_id: open_id.into(), scope: scope.into(), access_expires_at: t + access_in, refresh_expires_at: t + refresh_in }).unwrap();
}

fn publish_opts(slot: i64, privacy: &str) -> Value {
    json!({"id": slot, "privacy_level": privacy, "caption": "Night cut #pusher"})
}

// ------------------------------------------------------- YouTube's fake --

#[derive(Default)]
struct Yt {
    challenge: String,
    redirect: String,
    n: u32,
    access: String,
    refresh: String,
    reject_refresh: bool,
    channel: Option<String>,
    quota: bool,
    put_status: u16,
    /// Keep the video but answer the upload with this status (the real answer is lost).
    lose_answer: u16,
    /// The session cannot be asked about.
    session_down: bool,
    landed: bool,
    evil_location: bool,
    /// An exact upload address to answer with instead (to try look-alike hosts).
    location: Option<String>,
    /// Video states in order; the last repeats: `processed`, `processing`, `rejected:duplicate`.
    states: Vec<String>,
    views: i64,
    metadata: Vec<Value>,
    revoked: Vec<String>,
    refresh_seen: Vec<String>,
    no_refresh_token: bool,
}

fn fake_youtube() -> (Server, Arc<Mutex<Yt>>) {
    let st = Arc::new(Mutex::new(Yt { channel: Some("UC123".into()), views: 321, ..Default::default() }));
    let s = st.clone();
    let server = serve(move |r, base| {
        let mut y = s.lock().unwrap();
        let bearer_ok = r.header("authorization") == Some(format!("Bearer {}", y.access).as_str()) && !y.access.is_empty();
        let denied = || status(401, json!({"error": {"code": 401, "message": "Invalid Credentials", "errors": [{"reason": "authError"}]}}));
        match (r.method.as_str(), r.path()) {
            ("POST", "/token") => {
                let f = r.form();
                let creds_ok = f.get("client_id").map(String::as_str) == Some("cid.apps") && f.get("client_secret").map(String::as_str) == Some("S3CRET");
                match f.get("grant_type").map(String::as_str) {
                    Some("authorization_code") => {
                        let pkce = f.get("code_verifier").is_some_and(|v| pkce_challenge(v) == y.challenge);
                        if !creds_ok || f.get("code").map(String::as_str) != Some("GOOD") || !pkce || f.get("redirect_uri") != Some(&y.redirect) {
                            return status(400, json!({"error": "invalid_grant", "error_description": "Bad code, verifier or redirect."}));
                        }
                        y.n += 1;
                        y.access = format!("ya29.{}", y.n);
                        y.refresh = "1//r1".into();
                        let mut v = json!({"access_token": y.access, "expires_in": 3599, "scope": "https://www.googleapis.com/auth/youtube.upload https://www.googleapis.com/auth/youtube.readonly", "token_type": "Bearer"});
                        if !y.no_refresh_token {
                            v["refresh_token"] = json!(y.refresh);
                        }
                        ok(v)
                    }
                    Some("refresh_token") => {
                        let sent = f.get("refresh_token").cloned().unwrap_or_default();
                        y.refresh_seen.push(sent.clone());
                        if y.reject_refresh || !creds_ok || sent != y.refresh {
                            return status(400, json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."}));
                        }
                        y.n += 1;
                        y.access = format!("ya29.{}", y.n);
                        ok(json!({"access_token": y.access, "expires_in": 3599, "scope": "https://www.googleapis.com/auth/youtube.upload", "token_type": "Bearer"}))
                    }
                    _ => status(400, json!({"error": "unsupported_grant_type"})),
                }
            }
            ("POST", "/revoke") => {
                y.revoked.push(r.form().get("token").cloned().unwrap_or_default());
                ok(json!({}))
            }
            ("GET", "/youtube/v3/channels") if !bearer_ok => denied(),
            ("GET", "/youtube/v3/channels") => match &y.channel {
                None => ok(json!({"items": []})),
                Some(id) => ok(json!({"items": [{"id": id, "snippet": {"title": "Mi canal", "thumbnails": {"default": {"url": "https://yt/a.jpg"}}}, "statistics": {"subscriberCount": "1500", "videoCount": "12"}}]})),
            },
            ("POST", "/upload/youtube/v3/videos") if !bearer_ok => denied(),
            ("POST", "/upload/youtube/v3/videos") => {
                if y.quota {
                    return status(403, json!({"error": {"code": 403, "message": "The request cannot be completed because you have exceeded your quota.", "errors": [{"reason": "quotaExceeded"}]}}));
                }
                let q = r.query();
                if q.get("uploadType").map(String::as_str) != Some("resumable") || q.get("part").map(String::as_str) != Some("snippet,status") || r.header("x-upload-content-length").is_none() {
                    return status(400, json!({"error": {"code": 400, "message": "bad upload request", "errors": [{"reason": "badRequest"}]}}));
                }
                y.metadata.push(r.json());
                let location = if let Some(l) = &y.location { l.clone() } else if y.evil_location { "http://evil.example/upload".to_owned() } else { format!("{base}/upload/session/1") };
                Reply { status: 200, headers: vec![("Location".into(), location)], body: String::new() }
            }
            ("PUT", "/upload/session/1") if r.header("content-range").is_some_and(|v| v.starts_with("bytes */")) => {
                if y.session_down { status(503, json!({})) } else if y.landed { ok(json!({"kind": "youtube#video", "id": "vid123"})) } else { status(308, json!({})) }
            }
            ("PUT", "/upload/session/1") => {
                if y.put_status != 0 {
                    return status(y.put_status, json!({}));
                }
                y.metadata.push(json!({"uploaded_bytes": r.body.len(), "sum": r.sum(), "content_type": r.header("content-type")}));
                y.landed = true;
                if y.lose_answer != 0 {
                    return status(y.lose_answer, json!({}));
                }
                ok(json!({"kind": "youtube#video", "id": "vid123"}))
            }
            ("GET", "/youtube/v3/videos") if !bearer_ok => denied(),
            ("GET", "/youtube/v3/videos") => {
                let q = r.query();
                if q.get("part").is_some_and(|p| p.contains("statistics")) {
                    return ok(json!({"items": [{"id": "vid123", "statistics": {"viewCount": y.views.to_string(), "likeCount": "12", "commentCount": "3"}}]}));
                }
                let next = if y.states.len() > 1 { y.states.remove(0) } else { y.states.first().cloned().unwrap_or_else(|| "processed".into()) };
                let status = match next.split_once(':') {
                    Some((s, why)) => json!({"uploadStatus": s, "rejectionReason": why}),
                    None if next == "processing" => json!({"uploadStatus": "uploaded"}),
                    None => json!({"uploadStatus": next}),
                };
                ok(json!({"items": [{"id": "vid123", "status": status, "processingDetails": {"processingStatus": if next == "processing" { "processing" } else { "succeeded" }}}]}))
            }
            _ => status(404, json!({"error": {"code": 404, "message": "not found", "errors": [{"reason": "notFound"}]}})),
        }
    });
    (server, st)
}

fn use_youtube(yt: &Server) {
    youtube::set_endpoints(Some(YtEndpoints::local(&yt.base).unwrap()));
}

/// Add, key and link a YouTube account through the commands, with the "browser" played by the test.
fn linked_youtube(e: &Env, yt: &Server, st: &Arc<Mutex<Yt>>, handle: &str) -> i64 {
    let id = account(e, handle, "youtube");
    rpc(e, "account.set_oauth", json!({"id": id, "client_key": "cid.apps", "client_secret": "S3CRET"})).unwrap();
    let start = rpc(e, "account.link_start", json!({"id": id})).unwrap();
    let url = start["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with(&format!("{}/o/oauth2/v2/auth?", yt.base)), "{url}");
    let q = Req::pairs(url.split_once('?').unwrap().1);
    {
        let mut y = st.lock().unwrap();
        y.challenge = q["code_challenge"].clone();
        y.redirect = q["redirect_uri"].clone();
    }
    assert_eq!((q["code_challenge_method"].as_str(), q["access_type"].as_str(), q["prompt"].as_str(), q["client_id"].as_str()), ("S256", "offline", "consent", "cid.apps"));
    assert!(q["scope"].contains("youtube.upload") && q["scope"].contains("youtube.readonly"));
    assert_eq!(start["mode"], "loopback");
    assert_eq!(browse(&format!("{}?code=GOOD&state={}", q["redirect_uri"], q["state"])), "HTTP/1.1 200 OK");
    wait_link(e, id, "linked");
    id
}

// -------------------------------------------------------------- YouTube --

#[test]
fn youtube_account_links_publishes_privately_and_reports_numbers() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let id = account(&e, "@canal", "youtube");
    let a = listed(&e, id);
    assert_eq!((a["network"].as_str(), a["auth_state"].as_str(), a["readiness"]["label"].as_str(), a["readiness"]["link_mode"].as_str()), (Some("youtube"), Some("not_configured"), Some("YouTube"), Some("loopback")));
    assert_eq!(missing(&a), ["keys"]);
    assert!(a["readiness"]["missing"][0]["message"].as_str().unwrap().contains("Desktop app"));
    assert!(rpc(&e, "account.link_start", json!({"id": id})).unwrap_err().contains("client ID and client secret first"));
    assert!(rpc(&e, "account.link_start", json!({"id": id, "scopes": ["x"]})).unwrap_err().contains("fixed"));
    rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "cid.apps", "client_secret": "S3CRET"})).unwrap();
    assert_eq!(missing(&listed(&e, id)), ["link"]);
    assert!(rpc(&e, "account.link_finish", json!({"id": id, "url": "x"})).unwrap_err().contains("nothing to paste"));
    assert!(rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "k", "client_secret": "s", "redirect_uri": "https://x/y"})).unwrap_err().contains("only used by Instagram"));

    let id = {
        let start = rpc(&e, "account.link_start", json!({"id": id})).unwrap();
        let q = Req::pairs(start["url"].as_str().unwrap().split_once('?').unwrap().1);
        {
            let mut y = st.lock().unwrap();
            y.challenge = q["code_challenge"].clone();
            y.redirect = q["redirect_uri"].clone();
        }
        // Another browser request that does not carry the state is refused and does not end the link.
        assert_eq!(browse(&format!("{}?code=GOOD&state=wrong", q["redirect_uri"])), "HTTP/1.1 400 Bad Request");
        assert_eq!(browse(&format!("{}?code=GOOD&state={}", q["redirect_uri"], q["state"])), "HTTP/1.1 200 OK");
        wait_link(&e, id, "linked");
        id
    };
    let a = listed(&e, id);
    assert_eq!((a["auth_state"].as_str(), a["display_name"].as_str(), a["followers"].as_i64(), a["videos"].as_i64(), a["scopes"].as_str(), a["metrics_scope"].as_bool()), (Some("linked"), Some("Mi canal"), Some(1500), Some(12), Some("youtube.upload,youtube.readonly"), Some(true)));
    assert!(missing(&a).is_empty() && a["readiness"]["can_publish"] == true && a["readiness"]["can_measure"] == true, "{}", a["readiness"]);
    let everything = rpc(&e, "account.list", json!({})).unwrap().to_string();
    for secret in ["ya29.", "1//r1", "S3CRET"] {
        assert!(!everything.contains(secret), "{secret} must never be returned");
    }
    assert_eq!(std::fs::metadata(tokens_file(&e, id)).unwrap().permissions().mode() & 0o777, 0o600, "tokens are private");
    assert_eq!(std::fs::metadata(e.dir.join("oauth").join(format!("{id}.json"))).unwrap().permissions().mode() & 0o777, 0o600);
    // Publish: the owner chose "only me", so the video is private; the file arrives whole.
    st.lock().unwrap().states = vec!["processing".into(), "processed".into()];
    let (slot, file) = ready_slot(&e, id, "@canal", 300_000, "Night cut", None);
    let publish = rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap()["publish"].as_i64().unwrap();
    let p = wait_publish(&e, slot, "complete");
    assert_eq!((p.id, p.publish_id.as_deref(), p.privacy.as_str()), (publish, Some("vid123"), "SELF_ONLY"));
    assert_eq!(slot_state(&e, slot), SlotState::Published);
    assert!(lock(&e.store).get_slot(slot).unwrap().unwrap().reason.unwrap().contains("YouTube (vid123)"));
    let status = rpc(&e, "publish.status", json!({"slot_id": slot})).unwrap();
    assert_eq!((status["status"].as_str(), status["publish_id"].as_str()), (Some("complete"), Some("vid123")));
    {
        let g = st.lock().unwrap();
        let meta = &g.metadata[0];
        assert_eq!((meta["snippet"]["title"].as_str(), meta["snippet"]["description"].as_str(), meta["status"]["privacyStatus"].as_str(), meta["status"]["selfDeclaredMadeForKids"].as_bool(), meta["status"]["containsSyntheticMedia"].as_bool()),
            (Some("Night cut"), Some("Night cut #pusher"), Some("private"), Some(false), Some(true)));
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!((g.metadata[1]["uploaded_bytes"].as_u64(), g.metadata[1]["sum"].as_u64(), g.metadata[1]["content_type"].as_str()), (Some(bytes.len() as u64), Some(bytes.iter().map(|b| *b as u64).sum()), Some("video/mp4")), "YouTube received exactly the file");
    }
    assert!(rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap_err().contains("rendered video"), "a posted video is not posted again");
    // Its numbers come into the same tables as TikTok's.
    assert_eq!(crate::metrics::refresh_metrics(&e.store, now() + 2 * 3600), 1);
    let report = rpc(&e, "metrics.post", json!({"slot_id": slot})).unwrap();
    assert_eq!((report["visibility"].as_str(), report["post_ids"].clone()), (Some("public"), json!(["vid123"])));
    assert_eq!((report["snapshots"][0]["post_id"].as_str(), report["snapshots"][0]["views"].as_i64(), report["snapshots"][0]["likes"].as_i64(), report["snapshots"][0]["comments"].as_i64()), (Some("vid123"), Some(321), Some(12), Some(3)));
    let overview = rpc(&e, "slots.overview", json!({})).unwrap();
    assert_eq!(overview["slots"][0]["metrics"]["views"], 321);
    // The same channel cannot back two accounts.
    let twin = account(&e, "@gemelo", "youtube");
    rpc(&e, "account.set_oauth", json!({"id": twin, "client_key": "cid.apps", "client_secret": "S3CRET"})).unwrap();
    let start = rpc(&e, "account.link_start", json!({"id": twin})).unwrap();
    let q = Req::pairs(start["url"].as_str().unwrap().split_once('?').unwrap().1);
    {
        let mut y = st.lock().unwrap();
        y.challenge = q["code_challenge"].clone();
        y.redirect = q["redirect_uri"].clone();
    }
    browse(&format!("{}?code=GOOD&state={}", q["redirect_uri"], q["state"]));
    let failed = wait_link(&e, twin, "failed");
    assert!(failed["error"].as_str().unwrap().contains("already linked as @canal"), "{failed}");
    assert_eq!(listed(&e, twin)["auth_state"], "configured");

    // Unlinking tells Google and forgets the tokens.
    st.lock().unwrap().revoked.clear();
    rpc(&e, "account.unlink", json!({"id": id})).unwrap();
    assert_eq!(st.lock().unwrap().revoked, vec!["1//r1".to_owned()]);
    assert!(!tokens_file(&e, id).exists());
    assert_eq!(listed(&e, id)["auth_state"], "configured");
}

#[test]
fn a_privacy_other_than_public_is_never_public_on_youtube_and_public_is_when_chosen() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let id = linked_youtube(&e, &yt, &st, "@canal");
    let (a, _) = ready_slot(&e, id, "@canal", 1000, "Uno", None);
    rpc(&e, "slot.publish", publish_opts(a, "MUTUAL_FOLLOW_FRIENDS")).unwrap();
    wait_publish(&e, a, "complete");
    let (b, _) = ready_slot(&e, id, "@canal", 1000, "Dos", None);
    st.lock().unwrap().metadata.clear();
    rpc(&e, "slot.publish", publish_opts(b, "PUBLIC_TO_EVERYONE")).unwrap();
    wait_publish(&e, b, "complete");
    assert_eq!(st.lock().unwrap().metadata[0]["status"]["privacyStatus"], "public");
    assert!(rpc(&e, "slot.publish", json!({"id": b, "privacy_level": "EVERYONE"})).is_err());
}

#[test]
fn youtube_refreshes_an_expiring_token_and_a_revoked_one_asks_to_link_again() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let id = linked_youtube(&e, &yt, &st, "@canal");
    // About to expire: the next call renews it with the refresh token, which stays the same.
    write_tokens(id, "ya29.old", "1//r1", "UC123", "youtube.upload,youtube.readonly", 30, 1_000_000_000);
    rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap();
    let t = crate::tiktok::load_tokens(id).unwrap();
    assert_eq!((t.access_token.as_str(), t.refresh_token.as_str()), ("ya29.2", "1//r1"));
    assert_eq!(st.lock().unwrap().refresh_seen, vec!["1//r1".to_owned()]);
    assert!(t.access_expires_at > now() + 3000);
    // A token with time left is not renewed.
    rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap();
    assert_eq!(st.lock().unwrap().refresh_seen.len(), 1);
    // Google refuses the refresh token: the account must be linked again, and says why.
    st.lock().unwrap().reject_refresh = true;
    write_tokens(id, "ya29.old", "1//r1", "UC123", "youtube.upload,youtube.readonly", 30, 1_000_000_000);
    let err = rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap_err();
    assert!(err.contains("7 days") && err.contains("Link it again"), "{err}");
    let a = listed(&e, id);
    assert_eq!(a["auth_state"], "needs_relink");
    assert_eq!(missing(&a), ["relink"]);
    assert!(a["link_error"].as_str().unwrap().contains("Link it again"));
    // A publish on that account fails before sending anything, and can be retried after linking.
    let (slot, _) = ready_slot(&e, id, "@canal", 1000, "Uno", None);
    assert!(rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap_err().contains("not linked to YouTube"));
    assert!(st.lock().unwrap().metadata.is_empty());
    assert_eq!(slot_state(&e, slot), SlotState::Ready);
    // Linked, but the token dies while the video is being prepared: failed, retryable, nothing posted.
    lock(&e.store).set_auth_state(id, "linked").unwrap();
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    let p = wait_publish(&e, slot, "failed");
    assert!(p.retry && p.error.unwrap().contains("Link it again"));
    assert_eq!(slot_state(&e, slot), SlotState::Ready);
}

#[test]
fn youtube_publish_failures_are_explained_leave_the_video_ready_and_can_be_retried() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let id = linked_youtube(&e, &yt, &st, "@canal");
    let (slot, _) = ready_slot(&e, id, "@canal", 5000, "Uno", None);
    // The upload server fails: retry is offered, nothing is published.
    st.lock().unwrap().put_status = 500;
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    let p = wait_publish(&e, slot, "failed");
    assert!(p.retry && p.error.as_deref().unwrap().contains("upload did not finish"), "{p:?}");
    assert_eq!(slot_state(&e, slot), SlotState::Ready);
    // Quota used up: said in words, no retry that cannot help.
    {
        let mut y = st.lock().unwrap();
        y.put_status = 0;
        y.quota = true;
    }
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    let p = wait_publish_failed_again(&e, slot, 2);
    assert!(!p.retry && p.error.as_deref().unwrap().contains("quota") && p.error.as_deref().unwrap().contains("1,600"), "{p:?}");
    // An upload address that is not Google's is not trusted with the video.
    {
        let mut y = st.lock().unwrap();
        y.quota = false;
        y.evil_location = true;
    }
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    let p = wait_publish_failed_again(&e, slot, 3);
    assert!(p.error.as_deref().unwrap().contains("does not trust"), "{p:?}");
    // Look-alike hosts are not Google's either: nothing is sent to them, and the error says so.
    for (n, lookalike) in ["https://evil.example\\.googleapis.com/upload/1", "https://user@www.googleapis.com/upload/1", "https://www.googleapis.com.evil.example/upload/1", "https://www.googleapis.com\\@evil.example/upload/1"].into_iter().enumerate() {
        st.lock().unwrap().location = Some(lookalike.into());
        rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
        let p = wait_publish_failed_again(&e, slot, 4 + n as i64);
        assert!(p.error.as_deref().unwrap().contains("does not trust"), "{lookalike}: {p:?}");
    }
    // YouTube rejects the video after the upload.
    {
        let mut y = st.lock().unwrap();
        y.location = None;
        y.evil_location = false;
        y.states = vec!["rejected:duplicate".into()];
    }
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    let p = wait_publish_failed_again(&e, slot, 8);
    assert!(!p.retry && p.error.as_deref().unwrap().contains("already uploaded"), "{p:?}");
    assert_eq!(slot_state(&e, slot), SlotState::Ready, "nothing was published by any failure");
    // And once it works, the same slot posts.
    st.lock().unwrap().states = vec!["processed".into()];
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    wait_publish(&e, slot, "complete");
    assert_eq!(slot_state(&e, slot), SlotState::Published);
}

#[test]
fn a_lost_answer_at_the_end_of_a_youtube_upload_is_settled_by_asking_the_session() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let id = linked_youtube(&e, &yt, &st, "@canal");
    let (slot, _) = ready_slot(&e, id, "@canal", 5000, "Uno", None);
    st.lock().unwrap().lose_answer = 502;
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    let p = wait_publish(&e, slot, "complete");
    assert_eq!(p.publish_id.as_deref(), Some("vid123"));
    assert_eq!(slot_state(&e, slot), SlotState::Published);
    // Nobody can say whether it arrived: the owner is told to look, and no retry is offered.
    let (slot, _) = ready_slot(&e, id, "@canal", 5000, "Dos", None);
    st.lock().unwrap().session_down = true;
    rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap();
    let p = wait_publish(&e, slot, "failed");
    assert!(!p.retry && p.error.as_deref().unwrap().contains("YouTube Studio"), "{p:?}");
    // An attempt that may have posted is never turned into "nothing was published".
    let at = lock(&e.store).get_slot(slot).unwrap().unwrap().at;
    crate::scheduler::tick(&e.store, at + 7 * 24 * 3600, 3600).unwrap();
    assert_ne!(slot_state(&e, slot), SlotState::Missed);
}

#[test]
fn a_lost_answer_to_an_instagram_publish_is_settled_by_asking_the_container() {
    let e = env();
    let (ig, st) = fake_instagram();
    use_instagram(&ig);
    let id = ig_account(&e, "@mia");
    ig_link(&e, id).unwrap();
    // Instagram published it, but the answer was lost.
    let (slot, _) = ready_slot(&e, id, "@mia", 4000, "Uno", None);
    {
        let mut g = st.lock().unwrap();
        g.publish_fails = 1;
        g.states = vec!["FINISHED".into(), "PUBLISHED".into()];
    }
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    wait_publish(&e, slot, "complete");
    assert_eq!(slot_state(&e, slot), SlotState::Published);
    assert_eq!(ig.requests("/v23.0/17841400/media_publish").len(), 1);
    // It did not: the same container is published again, never a second one.
    let (slot, _) = ready_slot(&e, id, "@mia", 4000, "Dos", None);
    {
        let mut g = st.lock().unwrap();
        g.publish_fails = 1;
        g.states = vec!["FINISHED".into()];
        g.forms.clear();
    }
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    wait_publish(&e, slot, "complete");
    assert_eq!(st.lock().unwrap().forms.iter().filter(|f| f.contains_key("video_url")).count(), 1);
    // It keeps failing while Instagram says it is not published: that ends, with a retry.
    let (slot, _) = ready_slot(&e, id, "@mia", 4000, "Tres", None);
    st.lock().unwrap().publish_fails = 99;
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    let p = wait_publish(&e, slot, "failed");
    assert!(p.retry && p.error.as_deref().unwrap().contains("publishing it failed"), "{p:?}");
}

/// The `n`th attempt on a slot has failed (attempts are rows; the newest is last).
fn wait_publish_failed_again(e: &Env, slot: i64, n: i64) -> crate::store::Publish {
    for _ in 0..600 {
        let latest = lock(&e.store).latest_publish(slot).unwrap();
        if let Some(p) = latest.filter(|p| p.status == "failed" && p.id >= n) {
            return p;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("attempt {n} never failed: {:?}", lock(&e.store).latest_publish(slot).unwrap());
}

#[test]
fn youtube_link_problems_say_what_happened_and_leave_the_account_unlinked() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let begin = |id: i64| {
        let start = rpc(&e, "account.link_start", json!({"id": id})).unwrap();
        let q = Req::pairs(start["url"].as_str().unwrap().split_once('?').unwrap().1);
        let mut y = st.lock().unwrap();
        y.challenge = q["code_challenge"].clone();
        y.redirect = q["redirect_uri"].clone();
        (q["redirect_uri"].clone(), q["state"].clone())
    };
    let id = account(&e, "@canal", "youtube");
    rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "cid.apps", "client_secret": "S3CRET"})).unwrap();
    // The owner says no in Google's page.
    let (redirect, state) = begin(id);
    browse(&format!("{redirect}?error=access_denied&state={state}"));
    assert!(wait_link(&e, id, "failed")["error"].as_str().unwrap().contains("Google did not authorize the account: access_denied"));
    // No refresh token came back: refused, and the grant is revoked.
    st.lock().unwrap().no_refresh_token = true;
    let (redirect, state) = begin(id);
    browse(&format!("{redirect}?code=GOOD&state={state}"));
    assert!(wait_link(&e, id, "failed")["error"].as_str().unwrap().contains("did not return a refresh token"));
    assert_eq!(st.lock().unwrap().revoked.len(), 1);
    // A Google account without a channel.
    {
        let mut y = st.lock().unwrap();
        y.no_refresh_token = false;
        y.channel = None;
    }
    let (redirect, state) = begin(id);
    browse(&format!("{redirect}?code=GOOD&state={state}"));
    assert!(wait_link(&e, id, "failed")["error"].as_str().unwrap().contains("no YouTube channel"));
    assert_eq!(listed(&e, id)["auth_state"], "configured");
    assert!(!tokens_file(&e, id).exists());
}

// ------------------------------------------------------- Instagram's fake --

#[derive(Default)]
struct Ig {
    n: u32,
    long: String,
    account_type: String,
    /// Container states in order; the last repeats: `IN_PROGRESS`, `FINISHED`, `ERROR:detail`.
    states: Vec<String>,
    /// Instagram cannot download the video.
    fetch_fails: bool,
    /// How many publish calls answer 502.
    publish_fails: u32,
    /// Local port the fake reaches the owner's public address at (a tunnel's args file overrides it).
    port_file: Option<std::path::PathBuf>,
    video_url: Option<String>,
    /// What the fake saw when it downloaded `video_url`.
    fetched: Option<Fetched>,
    views: i64,
    refresh_calls: u32,
    reject_refresh: bool,
    soft_refuse: bool,
    forms: Vec<HashMap<String, String>>,
}

#[derive(Clone, Debug)]
struct Fetched {
    head: String,
    ranged_head: String,
    ranged: Vec<u8>,
    whole: Vec<u8>,
}

/// The port the owner's public address forwards to (set by `ig_account`).
static PUBLIC_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

fn raw(port: u16, method: &str, path: &str, extra: &str) -> Result<(String, Vec<u8>), String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: x\r\n{extra}Connection: close\r\n\r\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    s.read_to_end(&mut out).map_err(|e| e.to_string())?;
    let i = out.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no head")?;
    Ok((String::from_utf8_lossy(&out[..i]).into_owned(), out[i + 4..].to_vec()))
}

/// What Meta does with a `video_url`: HEAD, a ranged GET, then the whole file.
fn download(video_url: &str, port: u16) -> Result<Fetched, String> {
    let path = format!("/{}", video_url.strip_prefix("https://").ok_or("not https")?.split_once('/').ok_or("no path")?.1);
    // The owner's host serves the tunnel under `/clips` (the base URL's path) and forwards without it.
    let path = path.strip_prefix("/clips").map(str::to_owned).unwrap_or(path);
    let (head, _) = raw(port, "HEAD", &path, "")?;
    let (ranged_head, ranged) = raw(port, "GET", &path, "Range: bytes=0-99\r\n")?;
    let (_, whole) = raw(port, "GET", &path, "")?;
    Ok(Fetched { head, ranged_head, ranged, whole })
}

fn fake_instagram() -> (Server, Arc<Mutex<Ig>>) {
    let st = Arc::new(Mutex::new(Ig { account_type: "BUSINESS".into(), views: 777, ..Default::default() }));
    let s = st.clone();
    let server = serve(move |r, base| {
        let mut g = s.lock().unwrap();
        let bearer_ok = !g.long.is_empty() && r.header("authorization") == Some(format!("Bearer {}", g.long).as_str());
        let denied = || status(400, json!({"error": {"message": "Error validating access token: Session has expired", "type": "OAuthException", "code": 190}}));
        let path = r.path().to_owned();
        let graph = path.strip_prefix("/v23.0").unwrap_or("").to_owned();
        match (r.method.as_str(), path.as_str()) {
            ("POST", "/oauth/access_token") => {
                let f = r.form();
                if f.get("client_id").map(String::as_str) != Some("1234") || f.get("client_secret").map(String::as_str) != Some("IGSECRET") || f.get("code").map(String::as_str) != Some("GOODCODE")
                    || f.get("redirect_uri").map(String::as_str) != Some("https://example.com/pusher") || f.get("grant_type").map(String::as_str) != Some("authorization_code") {
                    return status(400, json!({"error_type": "OAuthException", "code": 400, "error_message": "Invalid authorization code"}));
                }
                ok(json!({"data": [{"access_token": "IGshort", "user_id": 17841400, "permissions": "instagram_business_basic,instagram_business_content_publish,instagram_business_manage_insights"}]}))
            }
            ("GET", "/access_token") => {
                let q = r.query();
                if q.get("grant_type").map(String::as_str) != Some("ig_exchange_token") || q.get("client_secret").map(String::as_str) != Some("IGSECRET") || q.get("access_token").map(String::as_str) != Some("IGshort") {
                    return status(400, json!({"error": {"message": "bad exchange", "type": "OAuthException", "code": 100}}));
                }
                g.n += 1;
                g.long = format!("IGlong{}", g.n);
                ok(json!({"access_token": g.long, "token_type": "bearer", "expires_in": 5_183_944}))
            }
            ("GET", "/refresh_access_token") => {
                g.refresh_calls += 1;
                if g.soft_refuse {
                    return status(400, json!({"error": {"message": "Cannot refresh a token less than 24 hours old", "type": "OAuthException", "code": 100}}));
                }
                let q = r.query();
                if g.reject_refresh || q.get("grant_type").map(String::as_str) != Some("ig_refresh_token") || q.get("access_token") != Some(&g.long) {
                    return status(400, json!({"error": {"message": "Cannot refresh", "type": "OAuthException", "code": 190}}));
                }
                g.n += 1;
                g.long = format!("IGlong{}", g.n);
                ok(json!({"access_token": g.long, "token_type": "bearer", "expires_in": 5_183_944}))
            }
            ("GET", "/v23.0/me") if !bearer_ok => denied(),
            ("GET", "/v23.0/me") => ok(json!({"user_id": "17841400", "username": "mi.cuenta", "name": "Mi Cuenta", "account_type": g.account_type, "profile_picture_url": "https://ig/a.jpg", "followers_count": 321, "follows_count": 12, "media_count": 40})),
            ("POST", "/v23.0/17841400/media") if !bearer_ok => denied(),
            ("POST", "/v23.0/17841400/media") => {
                g.forms.push(r.form());
                g.video_url = r.form().get("video_url").cloned();
                g.fetched = None;
                ok(json!({"id": "cont1"}))
            }
            ("GET", "/v23.0/cont1") if !bearer_ok => denied(),
            ("GET", "/v23.0/cont1") => {
                if let (Some(url), None) = (g.video_url.clone(), g.fetched.clone()) {
                    let port = match &g.port_file {
                        Some(f) => std::fs::read_to_string(f).ok().and_then(|t| t.trim().rsplit(':').next().and_then(|p| p.parse().ok())).unwrap_or(0),
                        None => PUBLIC_PORT.load(Ordering::SeqCst),
                    };
                    match download(&url, port) {
                        Ok(f) if !g.fetch_fails => g.fetched = Some(f),
                        _ => return ok(json!({"id": "cont1", "status_code": "ERROR", "status": "Error: Media upload has failed with error code 2207003: the video could not be downloaded"})),
                    }
                }
                let next = if g.states.len() > 1 { g.states.remove(0) } else { g.states.first().cloned().unwrap_or_else(|| "FINISHED".into()) };
                let (code, detail) = next.split_once(':').unwrap_or((next.as_str(), ""));
                ok(json!({"id": "cont1", "status_code": code, "status": detail}))
            }
            ("POST", "/v23.0/17841400/media_publish") => {
                g.forms.push(r.form());
                if !bearer_ok { return denied(); }
                if g.publish_fails > 0 {
                    g.publish_fails -= 1;
                    return status(502, json!({}));
                }
                ok(json!({"id": "media1"}))
            }
            ("GET", _) if graph == "/media1/insights" => {
                if !bearer_ok { return denied(); }
                ok(json!({"data": [{"name": "views", "values": [{"value": g.views}]}, {"name": "likes", "values": [{"value": 40}]}, {"name": "comments", "values": [{"value": 5}]}, {"name": "shares", "values": [{"value": 2}]}]}))
            }
            _ => status(404, json!({"error": {"message": "not found", "type": "GraphMethodException", "code": 100}})),
        }
    });
    (server, st)
}

fn use_instagram(ig: &Server) {
    instagram::set_endpoints(Some(IgEndpoints::local(&ig.base).unwrap()));
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

/// An Instagram account with keys and an owner-provided public address that forwards to a free local port.
fn ig_account(e: &Env, handle: &str) -> i64 {
    let id = account(e, handle, "instagram");
    let port = free_port();
    PUBLIC_PORT.store(port, Ordering::SeqCst);
    rpc(e, "account.set_oauth", json!({"id": id, "client_key": "1234", "client_secret": "IGSECRET", "redirect_uri": "https://example.com/pusher", "public_base_url": "https://pub.example.com/clips/", "public_port": port})).unwrap();
    id
}

fn ig_link(e: &Env, id: i64) -> Result<Value, String> {
    let start = rpc(e, "account.link_start", json!({"id": id}))?;
    let state = Req::pairs(start["url"].as_str().unwrap().split_once('?').unwrap().1)["state"].clone();
    rpc(e, "account.link_finish", json!({"id": id, "url": format!("https://example.com/pusher?code=GOODCODE&state={state}#_")}))
}

// ------------------------------------------------------------ Instagram --

#[test]
fn instagram_needs_its_keys_and_redirect_then_links_by_pasting_the_final_address() {
    let e = env();
    let (ig, st) = fake_instagram();
    use_instagram(&ig);
    let id = account(&e, "@mia", "instagram");
    let a = listed(&e, id);
    assert_eq!((a["network"].as_str(), a["readiness"]["link_mode"].as_str(), a["readiness"]["can_link"].as_bool()), (Some("instagram"), Some("paste_url"), Some(false)));
    assert_eq!(missing(&a), ["keys"]);
    assert!(rpc(&e, "account.link_start", json!({"id": id})).unwrap_err().contains("app ID and app secret first"));
    // The redirect is part of the keys.
    assert!(rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "1234", "client_secret": "IGSECRET"})).unwrap_err().contains("redirect_uri"));
    for bad in ["http://example.com/x", "https://example.com/x?a=1", "https://exa mple.com", "javascript:alert(1)"] {
        assert!(rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "1234", "client_secret": "IGSECRET", "redirect_uri": bad})).unwrap_err().contains("https address"), "{bad}");
    }
    assert_eq!(listed(&e, id)["has_credentials"], false, "a refused save stores nothing");
    rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "1234", "client_secret": "IGSECRET", "redirect_uri": "https://example.com/pusher", "public_base_url": "https://pub.example.com", "public_port": free_port()})).unwrap();
    assert_eq!(missing(&listed(&e, id)), ["link"]);

    assert!(rpc(&e, "account.link_finish", json!({"id": id, "url": "https://example.com/pusher?code=X"})).unwrap_err().contains("no link waiting"));
    let start = rpc(&e, "account.link_start", json!({"id": id})).unwrap();
    let url = start["url"].as_str().unwrap();
    let q = Req::pairs(url.split_once('?').unwrap().1);
    assert!(url.starts_with(&format!("{}/oauth/authorize?", ig.base)));
    assert_eq!((q["client_id"].as_str(), q["redirect_uri"].as_str(), q["response_type"].as_str(), start["mode"].as_str()), ("1234", "https://example.com/pusher", "code", Some("paste_url")));
    assert!(q["scope"].contains("instagram_business_content_publish") && q["scope"].contains("instagram_business_manage_insights"));
    assert_eq!(rpc(&e, "account.link_status", json!({"id": id})).unwrap()["state"], "waiting");
    let state = q["state"].clone();
    // Wrong place, wrong state, no code: refused with the reason; the link keeps waiting.
    assert!(rpc(&e, "account.link_finish", json!({"id": id, "url": "https://evil.example/pusher?code=GOODCODE"})).unwrap_err().contains("not the redirect address"));
    assert!(rpc(&e, "account.link_finish", json!({"id": id, "url": "https://example.com/pusher?code=GOODCODE&state=nope"})).unwrap_err().contains("does not belong"));
    assert!(rpc(&e, "account.link_finish", json!({"id": id, "url": "https://example.com/pusher"})).unwrap_err().contains("no authorization"));
    assert!(st.lock().unwrap().long.is_empty(), "nothing was exchanged yet");
    // The owner said no: the failure is reported and a code is not reusable.
    let denied = rpc(&e, "account.link_finish", json!({"id": id, "url": format!("https://example.com/pusher?error=access_denied&error_description=The+user+denied&state={state}")})).unwrap_err();
    assert!(denied.contains("Instagram did not authorize the account: The user denied"), "{denied}");
    assert_eq!(rpc(&e, "account.link_status", json!({"id": id})).unwrap()["state"], "failed");
    assert!(rpc(&e, "account.link_finish", json!({"id": id, "url": format!("https://example.com/pusher?code=GOODCODE&state={state}")})).unwrap_err().contains("no link waiting"));
    // A code Instagram refuses says so.
    let start = rpc(&e, "account.link_start", json!({"id": id})).unwrap();
    let state = Req::pairs(start["url"].as_str().unwrap().split_once('?').unwrap().1)["state"].clone();
    let bad = rpc(&e, "account.link_finish", json!({"id": id, "url": format!("https://example.com/pusher?code=BAD&state={state}")})).unwrap_err();
    assert!(bad.contains("Invalid authorization code"), "{bad}");
    assert_eq!(listed(&e, id)["auth_state"], "configured");

    // Success.
    assert_eq!(ig_link(&e, id).unwrap()["state"], "linked");
    let a = listed(&e, id);
    assert_eq!((a["auth_state"].as_str(), a["display_name"].as_str(), a["followers"].as_i64(), a["following"].as_i64(), a["videos"].as_i64()), (Some("linked"), Some("Mi Cuenta"), Some(321), Some(12), Some(40)));
    assert!(a["scopes"].as_str().unwrap().contains("instagram_business_content_publish"));
    assert!(missing(&a).is_empty() && a["readiness"]["can_publish"] == true && a["metrics_scope"] == true, "{}", a["readiness"]);
    for secret in ["IGlong", "IGshort", "IGSECRET"] {
        assert!(!rpc(&e, "account.list", json!({})).unwrap().to_string().contains(secret), "{secret}");
    }
    assert_eq!(std::fs::metadata(tokens_file(&e, id)).unwrap().permissions().mode() & 0o777, 0o600);
    let t = crate::tiktok::load_tokens(id).unwrap();
    assert_eq!((t.access_token.as_str(), t.open_id.as_str()), ("IGlong1", "17841400"));
    assert!(t.access_expires_at > now() + 5_000_000, "the long-lived token, not the one-hour one");
    assert!(rpc(&e, "account.link_start", json!({"id": id})).unwrap_err().contains("already linked"));
    // The same Instagram account cannot back two rows.
    let twin = ig_account(&e, "@gemela");
    let err = ig_link(&e, twin).unwrap_err();
    assert!(err.contains("already linked as @mia"), "{err}");
    // Unlink forgets the token and says how to end the grant on Instagram's side.
    let un = rpc(&e, "account.unlink", json!({"id": id})).unwrap();
    assert!(un["warning"].as_str().unwrap().contains("Apps and websites"));
    assert!(!tokens_file(&e, id).exists());
}

#[test]
fn an_instagram_reel_is_uploaded_processed_published_and_measured_and_never_posted_privately() {
    let e = env();
    let (ig, st) = fake_instagram();
    use_instagram(&ig);
    let id = ig_account(&e, "@mia");
    ig_link(&e, id).unwrap();
    let (slot, file) = ready_slot(&e, id, "@mia", 200_000, "Night cut", None);
    // Instagram has no private option: refused before anything is sent.
    let err = rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap_err();
    assert!(err.contains("Instagram publishes Reels to everyone"), "{err}");
    assert!(ig.requests("/v23.0/17841400/media").is_empty() && lock(&e.store).latest_publish(slot).unwrap().is_none());
    st.lock().unwrap().states = vec!["IN_PROGRESS".into(), "FINISHED".into()];
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    let p = wait_publish(&e, slot, "complete");
    assert_eq!(p.publish_id.as_deref(), Some("media1"));
    assert_eq!(slot_state(&e, slot), SlotState::Published);
    assert!(lock(&e.store).get_slot(slot).unwrap().unwrap().reason.unwrap().contains("Instagram (media1)"));
    {
        let g = st.lock().unwrap();
        let container = &g.forms[0];
        assert_eq!((container.get("media_type").map(String::as_str), container.get("upload_type"), container.get("caption").map(String::as_str)), (Some("REELS"), None, Some("Night cut #pusher")));
        let url = container["video_url"].clone();
        assert!(url.starts_with("https://pub.example.com/clips/v/") && url.ends_with(".mp4") && !url.contains("Night"), "{url}");
        assert_eq!(g.forms[1].get("creation_id").map(String::as_str), Some("cont1"), "published from the container that finished");
        let bytes = std::fs::read(&file).unwrap();
        let f = g.fetched.clone().expect("Instagram downloaded the video");
        assert!(f.head.starts_with("HTTP/1.1 200") && f.head.contains(&format!("Content-Length: {}", bytes.len())) && f.head.contains("Content-Type: video/mp4"), "{}", f.head);
        assert!(f.ranged_head.starts_with("HTTP/1.1 206") && f.ranged_head.contains(&format!("Content-Range: bytes 0-99/{}", bytes.len())));
        assert_eq!((f.ranged, f.whole), (bytes[..100].to_vec(), bytes.clone()), "Instagram received exactly the file");
        assert!(!g.forms.iter().any(|f| f.contains_key("access_token")), "the token is not in a form");
        let port = PUBLIC_PORT.load(Ordering::SeqCst);
        drop(g);
        // The served path died with the publish.
        let path = url.strip_prefix("https://pub.example.com/clips").unwrap().to_owned();
        let mut closed = false;
        for _ in 0..100 {
            closed = raw(port, "HEAD", &path, "").is_err();
            if closed {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(closed, "nothing is served after the publish");
    }
    // Insights feed the same tables.
    assert_eq!(crate::metrics::refresh_metrics(&e.store, now() + 2 * 3600), 1);
    let report = rpc(&e, "metrics.post", json!({"slot_id": slot})).unwrap();
    assert_eq!(report["post_ids"], json!(["media1"]));
    let s = &report["snapshots"][0];
    assert_eq!((s["views"].as_i64(), s["likes"].as_i64(), s["comments"].as_i64(), s["shares"].as_i64()), (Some(777), Some(40), Some(5), Some(2)));
}

#[test]
fn an_instagram_container_that_errors_or_cannot_download_the_video_publishes_nothing() {
    let e = env();
    let (ig, st) = fake_instagram();
    use_instagram(&ig);
    let id = ig_account(&e, "@mia");
    ig_link(&e, id).unwrap();
    let (slot, _) = ready_slot(&e, id, "@mia", 4000, "Uno", None);
    st.lock().unwrap().states = vec!["IN_PROGRESS".into(), "ERROR:Error: Media upload has failed with error code 2207026".into()];
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    let p = wait_publish(&e, slot, "failed");
    assert!(!p.retry && p.error.as_deref().unwrap().contains("could not process the video") && p.error.as_deref().unwrap().contains("2207026"), "{p:?}");
    assert!(ig.requests("/v23.0/17841400/media_publish").is_empty(), "an errored container is never published");
    assert_eq!(slot_state(&e, slot), SlotState::Ready);
    // Instagram cannot download the video.
    {
        let mut g = st.lock().unwrap();
        g.fetch_fails = true;
        g.fetched = None;
        g.states = vec!["FINISHED".into()];
    }
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    let p = wait_publish_failed_again(&e, slot, 2);
    assert!(p.error.as_deref().unwrap().contains("could not be downloaded"), "{p:?}");
    assert!(ig.requests("/v23.0/17841400/media_publish").is_empty());
    // An expired container asks to publish again.
    {
        let mut g = st.lock().unwrap();
        g.fetch_fails = false;
        g.fetched = None;
        g.states = vec!["EXPIRED".into()];
    }
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    let p = wait_publish_failed_again(&e, slot, 3);
    assert!(p.retry && p.error.as_deref().unwrap().contains("24 hours"), "{p:?}");
    // It works at the end.
    st.lock().unwrap().states = vec!["FINISHED".into()];
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    wait_publish(&e, slot, "complete");
    assert_eq!(slot_state(&e, slot), SlotState::Published);
}

#[test]
fn an_instagram_token_is_renewed_a_week_before_it_ends_and_an_ended_one_asks_to_link_again() {
    let e = env();
    let (ig, st) = fake_instagram();
    use_instagram(&ig);
    let id = ig_account(&e, "@mia");
    ig_link(&e, id).unwrap();
    // Plenty of time: no renewal call.
    rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap();
    assert_eq!(st.lock().unwrap().refresh_calls, 0);
    // Three days left: renewed and stored (still linked; the profile call used the new token).
    let long = st.lock().unwrap().long.clone();
    write_tokens(id, &long, "", "17841400", "instagram_business_basic,instagram_business_content_publish,instagram_business_manage_insights", 3 * 86_400, 3 * 86_400);
    rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap();
    let t = crate::tiktok::load_tokens(id).unwrap();
    assert_eq!((st.lock().unwrap().refresh_calls, t.access_token.as_str()), (1, "IGlong2"));
    assert!(t.access_expires_at > now() + 5_000_000);
    // Instagram refuses a renewal for now (the token is too fresh) while it still works: the account keeps working.
    st.lock().unwrap().soft_refuse = true;
    let long = st.lock().unwrap().long.clone();
    write_tokens(id, &long, "", "17841400", "instagram_business_basic", 2 * 86_400, 2 * 86_400);
    rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap();
    assert_eq!((listed(&e, id)["auth_state"].as_str(), crate::tiktok::load_tokens(id).unwrap().access_token), (Some("linked"), long.clone()));
    // Instagram says the token is invalid (code 190): link again.
    {
        let mut g = st.lock().unwrap();
        g.soft_refuse = false;
        g.reject_refresh = true;
    }
    assert!(rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap_err().contains("Link it again"));
    assert_eq!(listed(&e, id)["auth_state"], "needs_relink");
    // Ended: nothing can renew it.
    lock(&e.store).set_auth_state(id, "linked").unwrap();
    write_tokens(id, "IGold", "", "17841400", "instagram_business_basic", -10, -10);
    let err = rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap_err();
    assert!(err.contains("expired") && err.contains("Link it again"), "{err}");
    assert_eq!(listed(&e, id)["auth_state"], "needs_relink");
    assert_eq!(missing(&listed(&e, id)), ["relink"]);
    let (slot, _) = ready_slot(&e, id, "@mia", 1000, "Uno", None);
    assert!(rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap_err().contains("not linked to Instagram"));
}

#[test]
fn a_personal_instagram_account_is_linked_but_cannot_publish_and_the_readiness_says_why() {
    let e = env();
    let (ig, st) = fake_instagram();
    use_instagram(&ig);
    st.lock().unwrap().account_type = "PERSONAL".into();
    let id = ig_account(&e, "@mia");
    ig_link(&e, id).unwrap();
    let a = listed(&e, id);
    assert_eq!(a["readiness"]["can_publish"], false);
    assert_eq!(missing(&a), ["professional_account"]);
    assert!(a["readiness"]["missing"][0]["message"].as_str().unwrap().contains("Business or Creator"));
    let (slot, _) = ready_slot(&e, id, "@mia", 1000, "Uno", None);
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    let p = wait_publish(&e, slot, "failed");
    assert!(p.error.unwrap().contains("Business or Creator") && ig.requests("/v23.0/17841400/media").is_empty());
    // Switching the account to professional and refreshing the profile clears it.
    st.lock().unwrap().account_type = "MEDIA_CREATOR".into();
    rpc(&e, "account.refresh_profile", json!({"id": id})).unwrap();
    assert!(missing(&listed(&e, id)).is_empty());
}

// ----------------------------------------------------------------- shared --

#[test]
fn account_add_validates_the_network_and_a_handle_is_unique_per_network() {
    let e = env();
    let none = || lock(&e.store).list_accounts().unwrap().len();
    let err = rpc(&e, "account.add", json!({"handle": "@x", "network": "myspace"})).unwrap_err();
    assert_eq!(err, "Unknown network \"myspace\". Choose one of: tiktok, youtube, instagram.");
    assert_eq!(rpc(&e, "account.add", json!({"handle": "@x", "network": 7})).unwrap_err(), "network must be a string");
    assert!(rpc(&e, "account.add", json!({"handle": "@x", "network": ""})).is_err());
    assert_eq!(none(), 0, "a refused network leaves no row");
    let tt = account(&e, "@same", "tiktok");
    let yt = account(&e, "@same", "youtube");
    let ig = account(&e, "@Same", "instagram");
    assert!(tt != yt && yt != ig);
    assert_eq!(rpc(&e, "account.add", json!({"handle": "@same"})).unwrap_err(), "@same is already registered.", "no network means TikTok");
    assert_eq!(rpc(&e, "account.add", json!({"handle": "@SAME", "network": "youtube"})).unwrap_err(), "@SAME is already registered on youtube.");
    assert_eq!(rpc(&e, "account.add", json!({"handle": "same", "network": " Instagram "})).unwrap_err(), "@same is already registered on instagram.");
    assert_eq!(none(), 3);
    let networks: Vec<(String, String)> = rpc(&e, "account.list", json!({})).unwrap()["accounts"].as_array().unwrap().iter().map(|a| (a["handle"].as_str().unwrap().into(), a["network"].as_str().unwrap().into())).collect();
    assert_eq!(networks, vec![("@same".into(), "tiktok".into()), ("@same".into(), "youtube".into()), ("@Same".into(), "instagram".into())]);
    // The network list tells the app what each needs.
    let list = rpc(&e, "network.list", json!({})).unwrap();
    let nets = list["networks"].as_array().unwrap();
    assert_eq!(nets.iter().map(|n| n["id"].as_str().unwrap()).collect::<Vec<_>>(), ["tiktok", "youtube", "instagram"]);
    assert_eq!(nets.iter().map(|n| n["needs_redirect_uri"].as_bool().unwrap()).collect::<Vec<_>>(), [false, false, true]);
    assert!(nets[1]["verified_against"].as_str().unwrap().contains("local stand-in") && nets[0]["verified_against"] == "the real service");
    assert!(nets.iter().all(|n| !n["prerequisites"].as_array().unwrap().is_empty() && !n["limits"].as_array().unwrap().is_empty()));
    assert!(rpc(&e, "network.list", json!({"x": 1})).is_err());
}

#[test]
fn a_slot_goes_to_the_account_it_was_made_for_when_two_networks_share_a_handle() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let tiktok = account(&e, "@same", "tiktok");
    let id = linked_youtube(&e, &yt, &st, "@same");
    let (made_for_youtube, _) = ready_slot(&e, id, "@same", 1000, "Uno", None);
    rpc(&e, "slot.publish", publish_opts(made_for_youtube, "SELF_ONLY")).unwrap();
    assert_eq!(wait_publish(&e, made_for_youtube, "complete").account_id, id);
    // A slot made without saying which account is refused rather than guessed.
    let (loose, _) = ready_slot(&e, id, "@same", 1000, "Dos", None);
    lock(&e.store).clear_slot_account(loose).unwrap();
    let err = rpc(&e, "slot.publish", publish_opts(loose, "SELF_ONLY")).unwrap_err();
    assert!(err.contains("more than one network"), "{err}");
    // Removing the TikTok one only counts its own planned slots (the loose one could be its, so it is cancelled first).
    assert!(rpc(&e, "account.remove", json!({"id": tiktok})).unwrap_err().contains("planned slot"));
    lock(&e.store).transition_slot(loose, SlotState::Cancelled, Some("test")).unwrap();
    let (mine, _) = ready_slot(&e, id, "@same", 1000, "Tres", None);
    rpc(&e, "account.remove", json!({"id": tiktok})).unwrap();
    assert!(rpc(&e, "account.remove", json!({"id": id})).unwrap_err().contains("planned slot"), "{mine}");
}

#[test]
fn automatic_publishing_keeps_the_owners_consent_on_every_network() {
    let e = env();
    let (yt, st) = fake_youtube();
    use_youtube(&yt);
    let (ig, _ist) = fake_instagram();
    use_instagram(&ig);
    let y = linked_youtube(&e, &yt, &st, "@canal");
    let i = ig_account(&e, "@mia");
    ig_link(&e, i).unwrap();
    let consent = |privacy: &str| flow::parse_auto_publish(&json!({"privacy_level": privacy, "caption": "c"})).unwrap();
    let (auto_yt, _) = ready_slot(&e, y, "@canal", 1000, "Auto", Some(consent("SELF_ONLY")));
    let (manual_yt, _) = ready_slot(&e, y, "@canal", 1000, "Manual", None);
    let (private_ig, _) = ready_slot(&e, i, "@mia", 1000, "Private", Some(consent("SELF_ONLY")));
    let t = now() + 600;
    let pass = crate::scheduler::tick(&e.store, t, 0).unwrap();
    assert_eq!(pass.published, 1, "only the slot with consent whose network can honour it");
    wait_publish(&e, auto_yt, "complete");
    assert_eq!(st.lock().unwrap().metadata[0]["status"]["privacyStatus"], "private", "the chosen privacy decides");
    assert!(lock(&e.store).latest_publish(manual_yt).unwrap().is_none(), "nothing posts without consent");
    assert!(lock(&e.store).latest_publish(private_ig).unwrap().is_none());
    let reason = lock(&e.store).get_slot(private_ig).unwrap().unwrap().reason.unwrap();
    assert!(reason.starts_with("Automatic publishing could not start: Instagram publishes Reels to everyone"), "{reason}");
}

#[test]
fn tiktok_accounts_keep_their_old_behaviour_behind_the_new_interface() {
    let e = env();
    let id = rpc(&e, "account.add", json!({"handle": "cuenta.uno", "note": "main", "hue": 2})).unwrap()["id"].as_i64().unwrap();
    let a = listed(&e, id);
    assert_eq!((a["network"].as_str(), a["handle"].as_str(), a["auth_state"].as_str(), a["has_credentials"].as_bool(), a["metrics_scope"].as_bool()), (Some("tiktok"), Some("@cuenta.uno"), Some("not_configured"), Some(false), Some(false)));
    assert_eq!((missing(&a), a["readiness"]["link_mode"].as_str()), (vec!["keys".to_owned()], Some("loopback")));
    assert_eq!(rpc(&e, "account.link_start", json!({"id": id})).unwrap_err(), "Save this account's client key and secret first.");
    assert!(rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "K", "client_secret": "S", "redirect_uri": "https://x/y"})).unwrap_err().contains("only used by Instagram"));
    rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "K", "client_secret": "S"})).unwrap();
    assert_eq!(missing(&listed(&e, id)), ["link"]);
    assert!(rpc(&e, "account.link_start", json!({"id": id, "scopes": ["video.delete"]})).unwrap_err().contains("unknown scope"));
    assert!(rpc(&e, "account.link_finish", json!({"id": id, "url": "x"})).unwrap_err().contains("nothing to paste"));
    assert!(rpc(&e, "account.creator_info", json!({"id": id})).is_err());
    let (slot, _) = ready_slot(&e, id, "@cuenta.uno", 1000, "Uno", None);
    assert_eq!(rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY")).unwrap_err(), "@cuenta.uno is not linked to TikTok. Link it in Accounts first.");
    // Linked with the permissions the old link asked for: ready, and the numbers scope is the video list.
    lock(&e.store).set_linked(id, &pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() }, "user.info.basic,video.list,video.publish", now()).unwrap();
    let a = listed(&e, id);
    assert!(missing(&a).is_empty() && a["metrics_scope"] == true && a["readiness"]["can_publish"] == true, "{}", a["readiness"]);
    lock(&e.store).set_linked(id, &pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() }, "user.info.basic", now()).unwrap();
    assert_eq!(missing(&listed(&e, id)), ["publish_permission", "measure_permission"]);
    rpc(&e, "account.unlink", json!({"id": id})).unwrap();
    assert_eq!(listed(&e, id)["auth_state"], "configured");
}

#[test]
fn only_loopback_test_endpoints_are_accepted_so_keys_cannot_be_sent_elsewhere() {
    for base in ["http://127.0.0.1:9", "http://localhost:9/"] {
        assert!(YtEndpoints::local(base).is_ok() && IgEndpoints::local(base).is_ok(), "{base}");
    }
    for base in ["https://127.0.0.1:9", "http://evil.example:9", "http://127.0.0.1:9@evil.example", "http://127.0.0.1", ""] {
        assert!(YtEndpoints::local(base).is_err() && IgEndpoints::local(base).is_err(), "{base}");
    }
    let real = (YtEndpoints::google(), IgEndpoints::instagram());
    assert!(!real.0.allow_http && !real.1.allow_http && real.0.token.starts_with("https://oauth2.googleapis.com/") && real.1.graph.starts_with("https://graph.instagram.com/"));
    let local = IgEndpoints::local("http://127.0.0.1:5").unwrap();
    assert_eq!((local.graph.as_str(), local.token.as_str()), ("http://127.0.0.1:5/v23.0", "http://127.0.0.1:5/oauth/access_token"));
}

/// An Instagram account with keys, linked, and no public address.
fn ig_linked_without_public_url(e: &Env) -> i64 {
    let id = account(e, "@mia", "instagram");
    rpc(e, "account.set_oauth", json!({"id": id, "client_key": "1234", "client_secret": "IGSECRET", "redirect_uri": "https://example.com/pusher"})).unwrap();
    ig_link(e, id).unwrap();
    id
}

#[test]
fn without_a_public_address_nothing_is_sent_to_instagram_and_the_readiness_says_how_to_get_one() {
    let e = env();
    let (ig, _st) = fake_instagram();
    use_instagram(&ig);
    crate::media_server::FORCE_NO_TUNNEL.store(true, Ordering::SeqCst);
    let _reset = Reset(|| crate::media_server::FORCE_NO_TUNNEL.store(false, Ordering::SeqCst));
    let id = ig_linked_without_public_url(&e);
    let a = listed(&e, id);
    assert_eq!((missing(&a), a["readiness"]["can_publish"].clone(), a["readiness"]["can_link"].clone()), (vec!["public_url".to_owned()], json!(false), json!(true)));
    let msg = a["readiness"]["missing"][0]["message"].as_str().unwrap();
    assert!(msg.contains("cloudflared") && msg.contains("public base URL") && !msg.to_lowercase().contains("facebook"), "{msg}");
    let (slot, _) = ready_slot(&e, id, "@mia", 3000, "Uno", None);
    let before = ig.seen.lock().unwrap().len();
    let err = rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap_err();
    assert!(err.contains("cloudflared") && err.contains("public_base_url"), "{err}");
    let no_attempt = lock(&e.store).latest_publish(slot).unwrap().is_none();
    assert_eq!((ig.seen.lock().unwrap().len(), no_attempt, slot_state(&e, slot)), (before, true, SlotState::Ready), "no request, no attempt, still ready");
    // Automatic publishing says the same in the slot.
    let (auto, _) = ready_slot(&e, id, "@mia", 3000, "Auto", Some(flow::parse_auto_publish(&json!({"privacy_level": "PUBLIC_TO_EVERYONE"})).unwrap()));
    assert_eq!(crate::scheduler::tick(&e.store, now() + 600, 0).unwrap().published, 0);
    assert!(lock(&e.store).get_slot(auto).unwrap().unwrap().reason.unwrap().contains("cloudflared"));
    // Bad addresses are refused and store nothing; both fields go together; it is Instagram only.
    for (body, want) in [
        (json!({"public_base_url": "http://pub.example.com", "public_port": 8080}), "https address"),
        (json!({"public_base_url": "https://pub.example.com/x?a=1", "public_port": 8080}), "https address"),
        (json!({"public_base_url": "https://u@pub.example.com", "public_port": 8080}), "https address"),
        (json!({"public_base_url": "https://pub.example.com"}), "go together"),
        (json!({"public_port": 8080}), "go together"),
        (json!({"public_base_url": "https://pub.example.com", "public_port": 70000}), "port number"),
    ] {
        let mut b = body;
        b["id"] = json!(id);
        assert!(rpc(&e, "account.set_oauth", b).unwrap_err().contains(want), "{want}");
    }
    assert_eq!(missing(&listed(&e, id)), ["public_url"], "refused saves change nothing");
    let tt = account(&e, "@t", "tiktok");
    assert!(rpc(&e, "account.set_oauth", json!({"id": tt, "client_key": "k", "client_secret": "s", "public_base_url": "https://x.example", "public_port": 1})).unwrap_err().contains("only used by Instagram"));
    // The address can be saved while the account stays linked, and then publishing is possible.
    let port = free_port();
    PUBLIC_PORT.store(port, Ordering::SeqCst);
    rpc(&e, "account.set_oauth", json!({"id": id, "public_base_url": "https://pub.example.com", "public_port": port})).unwrap();
    let a = listed(&e, id);
    assert!(missing(&a).is_empty() && a["auth_state"] == "linked" && a["readiness"]["can_publish"] == true, "{}", a["readiness"]);
    // Saving the keys again (unlinked) keeps it.
    rpc(&e, "account.unlink", json!({"id": id})).unwrap();
    rpc(&e, "account.set_oauth", json!({"id": id, "client_key": "1234", "client_secret": "IGSECRET", "redirect_uri": "https://example.com/pusher"})).unwrap();
    assert!(crate::net::oauth_config(id).unwrap()["public_base_url"] == "https://pub.example.com");
    assert!(!rpc(&e, "account.list", json!({})).unwrap().to_string().contains("IGSECRET"));
    // Clearing both goes back to nothing.
    rpc(&e, "account.set_oauth", json!({"id": id, "public_base_url": null, "public_port": null})).unwrap();
    assert!(crate::net::oauth_config(id).unwrap().get("public_base_url").is_none());
}

struct Reset<F: FnMut()>(F);
impl<F: FnMut()> Drop for Reset<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

#[test]
fn a_cloudflared_quick_tunnel_is_started_for_the_publish_and_stopped_after() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let (ig, st) = fake_instagram();
    use_instagram(&ig);
    let bin = e.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let (args, pid) = (e.dir.join("tunnel-args"), e.dir.join("tunnel-pid"));
    let script = format!("#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\nprintf '%s' \"$last\" > '{}'\necho $$ > '{}'\necho 'INF Requesting new quick Tunnel on trycloudflare.com...' >&2\necho 'INF |  https://fake-abc-123.trycloudflare.com  |' >&2\nexec sleep 300\n", args.display(), pid.display());
    let tool = bin.join("cloudflared");
    std::fs::write(&tool, script).unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old = std::env::var_os("PATH").unwrap();
    // SAFETY: tests that touch the environment hold SERIAL (taken by `env()`).
    unsafe { std::env::set_var("PATH", std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&old))).unwrap()) };
    let _reset = Reset(|| unsafe { std::env::set_var("PATH", &old) });
    st.lock().unwrap().port_file = Some(args.clone());
    let id = ig_linked_without_public_url(&e);
    let a = listed(&e, id);
    assert!(missing(&a).is_empty() && a["readiness"]["can_publish"] == true, "cloudflared on PATH is enough: {}", a["readiness"]);
    let (slot, file) = ready_slot(&e, id, "@mia", 150_000, "Tunnel", None);
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    wait_publish(&e, slot, "complete");
    assert_eq!(slot_state(&e, slot), SlotState::Published);
    let g = st.lock().unwrap();
    let url = g.forms[0]["video_url"].clone();
    assert!(url.starts_with("https://fake-abc-123.trycloudflare.com/v/") && url.ends_with(".mp4"), "{url}");
    let f = g.fetched.clone().expect("Instagram downloaded through the tunnel's port");
    assert_eq!(f.whole, std::fs::read(&file).unwrap());
    let local: u16 = std::fs::read_to_string(&args).unwrap().rsplit(':').next().unwrap().parse().unwrap();
    drop(g);
    assert!(std::fs::read_to_string(&args).unwrap().starts_with("http://127.0.0.1:"));
    let mut closed = false;
    for _ in 0..100 {
        closed = raw(local, "HEAD", "/", "").is_err();
        if closed {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(closed, "the port is closed after the publish");
    let pid: u32 = std::fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    for _ in 0..100 {
        if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "the tunnel was stopped");
}

#[test]
fn a_tunnel_that_gives_no_address_fails_the_attempt_with_the_reason_and_sends_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let e = env();
    let (ig, _st) = fake_instagram();
    use_instagram(&ig);
    let bin = e.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let tool = bin.join("cloudflared");
    std::fs::write(&tool, "#!/bin/sh\necho 'ERR could not start' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old = std::env::var_os("PATH").unwrap();
    unsafe { std::env::set_var("PATH", std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&old))).unwrap()) };
    let _reset = Reset(|| unsafe { std::env::set_var("PATH", &old) });
    let id = ig_linked_without_public_url(&e);
    let (slot, _) = ready_slot(&e, id, "@mia", 3000, "Uno", None);
    rpc(&e, "slot.publish", publish_opts(slot, "PUBLIC_TO_EVERYONE")).unwrap();
    let p = wait_publish(&e, slot, "failed");
    assert!(p.error.as_deref().unwrap().contains("cloudflared") && ig.requests("/v23.0/17841400/media").is_empty(), "{p:?}");
    assert_eq!(slot_state(&e, slot), SlotState::Ready);
}

// ------------------------------------------------- verifier advisories (T9) --

fn link_to_default(e: &Env, id: i64) {
    rpc(e, "workspace.link_account", json!({"workspace": DEFAULT_WORKSPACE, "account": id})).unwrap();
}

#[test]
fn unlinking_an_account_counts_only_its_own_planned_slots_not_a_namesake_on_another_network() {
    let e = env();
    let tiktok = account(&e, "@same", "tiktok");
    let youtube = account(&e, "@same", "youtube");
    for id in [tiktok, youtube] {
        link_to_default(&e, id);
    }
    let (slot, _) = ready_slot(&e, youtube, "@same", 1000, "Uno", None);
    let unlink = |id: i64| rpc(&e, "workspace.unlink_account", json!({"workspace": DEFAULT_WORKSPACE, "account": id}));
    // The YouTube account has a slot to come: refused, and still linked.
    assert_eq!(unlink(youtube).unwrap_err(), "@same has 1 planned slot(s) in this workspace. Cancel or move them first.");
    assert!(lock(&e.store).is_linked(DEFAULT_WORKSPACE, youtube).unwrap());
    // The TikTok namesake has none: it can leave.
    unlink(tiktok).unwrap();
    assert!(!lock(&e.store).is_linked(DEFAULT_WORKSPACE, tiktok).unwrap());
    // A slot made before accounts had ids belongs to the handle's account when only one has it.
    let solo = account(&e, "@solo", "tiktok");
    link_to_default(&e, solo);
    let (legacy, _) = ready_slot(&e, solo, "@solo", 1000, "Viejo", None);
    lock(&e.store).clear_slot_account(legacy).unwrap();
    assert!(unlink(solo).unwrap_err().contains("1 planned slot"));
    lock(&e.store).transition_slot(legacy, SlotState::Cancelled, Some("test")).unwrap();
    unlink(solo).unwrap();
    lock(&e.store).transition_slot(slot, SlotState::Cancelled, Some("test")).unwrap();
    unlink(youtube).unwrap();
}

#[test]
fn metrics_overview_keeps_same_handle_accounts_of_different_networks_apart() {
    let e = env();
    let tiktok = account(&e, "@same", "tiktok");
    let youtube = account(&e, "@same", "youtube");
    for id in [tiktok, youtube] {
        link_to_default(&e, id);
    }
    const T0: i64 = 1_800_000_000;
    for (acc, post, views) in [(tiktok, 11_i64, 100_i64), (youtube, -12, 7)] {
        let mut s = lock(&e.store);
        let slot = s.add_slot(DEFAULT_WORKSPACE, &NewSlot { account: "@same".into(), at: T0, local_hour: 9, title: "t".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        s.set_slot_account(slot, acc).unwrap();
        let publish = s.begin_publish(slot, acc, "PUBLIC_TO_EVERYONE", "", T0).unwrap();
        s.set_publish(publish, "complete", Some("v~1"), None, false, T0).unwrap();
        s.begin_post_tracking(publish, T0, T0 + 60, &[post]).unwrap();
        s.add_video_snapshot(post, T0 + 3600, views, 0, 0, 0).unwrap();
    }
    let o = rpc(&e, "metrics.overview", json!({})).unwrap();
    let row = |id: i64| o["accounts"].as_array().unwrap().iter().find(|a| a["account_id"] == json!(id)).cloned().unwrap();
    assert_eq!(row(tiktok)["network"], "tiktok");
    assert_eq!(row(youtube)["network"], "youtube");
    assert_eq!((row(tiktok)["posts"].as_i64(), row(tiktok)["views"].as_i64()), (Some(1), Some(100)), "{o}");
    assert_eq!((row(youtube)["posts"].as_i64(), row(youtube)["views"].as_i64()), (Some(1), Some(7)), "{o}");
}

#[test]
fn a_forged_instagram_state_is_refused_without_burning_the_pending_link() {
    let e = env();
    let (ig, _st) = fake_instagram();
    use_instagram(&ig);
    let id = ig_account(&e, "@mia");
    let start = rpc(&e, "account.link_start", json!({"id": id})).unwrap();
    let state = Req::pairs(start["url"].as_str().unwrap().split_once('?').unwrap().1)["state"].clone();
    for forged in ["", "forged", &format!("{state}x"), &state[..state.len() - 1]] {
        let err = rpc(&e, "account.link_finish", json!({"id": id, "url": format!("https://example.com/pusher?code=GOODCODE&state={forged}")})).unwrap_err();
        assert!(err.contains("does not belong"), "{forged}: {err}");
        assert_eq!(rpc(&e, "account.link_status", json!({"id": id})).unwrap()["state"], "waiting", "still waiting after {forged:?}");
        assert!(!tokens_file(&e, id).exists() && listed(&e, id)["auth_state"] != "linked");
    }
    let done = rpc(&e, "account.link_finish", json!({"id": id, "url": format!("https://example.com/pusher?code=GOODCODE&state={state}#_")})).unwrap();
    assert_eq!(done["state"], "linked");
    assert_eq!(listed(&e, id)["auth_state"], "linked");
}

fn mode(p: &std::path::Path) -> u32 {
    std::fs::metadata(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())).permissions().mode() & 0o777
}

#[test]
fn credentials_are_owner_only_after_link_and_after_unlink_on_every_network() {
    let e = env();
    let (yt, yst) = fake_youtube();
    let (ig, _ist) = fake_instagram();
    use_youtube(&yt);
    use_instagram(&ig);
    let y = linked_youtube(&e, &yt, &yst, "@canal");
    let i = ig_account(&e, "@mia");
    ig_link(&e, i).unwrap();
    let oauth = e.dir.join("oauth");
    let check = |when: &str| {
        assert_eq!(mode(&oauth), 0o700, "{when}: the oauth directory");
        for entry in std::fs::read_dir(&oauth).unwrap() {
            let p = entry.unwrap().path();
            assert_eq!(mode(&p), 0o600, "{when}: {}", p.display());
        }
    };
    check("linked");
    for id in [y, i] {
        assert!(oauth.join(format!("{id}.json")).exists() && tokens_file(&e, id).exists());
    }
    assert!(oauth.join(format!("{i}.account.json")).exists(), "the Instagram account file is among those checked");
    for id in [y, i] {
        rpc(&e, "account.unlink", json!({"id": id})).unwrap();
    }
    check("unlinked");
    // Keys are saved again afterwards with the same permissions.
    rpc(&e, "account.set_oauth", json!({"id": y, "client_key": "cid.apps", "client_secret": "S3CRET"})).unwrap();
    check("re-keyed");
}

#[test]
fn no_token_or_secret_appears_in_any_answer_or_stored_error() {
    let e = env();
    let (yt, yst) = fake_youtube();
    let (ig, _ist) = fake_instagram();
    use_youtube(&yt);
    use_instagram(&ig);
    let secrets = ["S3CRET", "IGSECRET", "ya29.", "1//r1", "IGlong", "IGshort", "code_verifier"];
    let mut seen = String::new();
    let mut keep = |r: Result<Value, String>| {
        seen.push_str(&format!("{r:?}\n"));
        r
    };
    let y = linked_youtube(&e, &yt, &yst, "@canal");
    let i = ig_account(&e, "@mia");
    // A refused code, then the real link.
    let start = keep(rpc(&e, "account.link_start", json!({"id": i}))).unwrap();
    let state = Req::pairs(start["url"].as_str().unwrap().split_once('?').unwrap().1)["state"].clone();
    keep(rpc(&e, "account.link_finish", json!({"id": i, "url": format!("https://example.com/pusher?code=BAD&state={state}")}))).unwrap_err();
    keep(ig_link(&e, i)).unwrap();
    let (slot, _) = ready_slot(&e, y, "@canal", 1000, "Uno", None);
    keep(rpc(&e, "slot.publish", publish_opts(slot, "SELF_ONLY"))).unwrap();
    wait_publish(&e, slot, "complete");
    for call in ["account.list", "slots.overview", "metrics.overview", "network.list"] {
        keep(rpc(&e, call, json!({}))).unwrap();
    }
    for id in [y, i] {
        keep(rpc(&e, "account.link_status", json!({"id": id}))).unwrap();
        keep(rpc(&e, "account.unlink", json!({"id": id}))).unwrap();
    }
    keep(rpc(&e, "publish.status", json!({"id": slot}))).ok();
    // One guard at a time: two lock() temporaries in one statement deadlock.
    let publish = format!("{:?}", lock(&e.store).latest_publish(slot).unwrap());
    let stored = format!("{publish} {:?}", lock(&e.store).get_slot(slot).unwrap());
    for s in secrets {
        assert!(!seen.contains(s), "{s} leaked in an answer: {seen}");
        assert!(!stored.contains(s), "{s} leaked in stored state: {stored}");
    }
    // Errors that quote a service's reply never carry the credentials either.
    assert!(!SocialErrorProbe::redacts("access_token=ya29.1&client_secret=S3CRET&refresh_token=1//r1"));
}

struct SocialErrorProbe;
impl SocialErrorProbe {
    fn redacts(text: &str) -> bool {
        let r = pusher_core::oauth::redact(text);
        ["ya29.1", "S3CRET", "1//r1"].iter().any(|s| r.contains(s))
    }
}

#[test]
fn an_old_database_with_slots_that_have_no_account_id_still_resolves_them_by_handle() {
    let path = std::env::temp_dir().join(format!("pusher-legacy-accounts-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, project_dir TEXT NOT NULL, output TEXT NOT NULL,
              quality TEXT NOT NULL, width INTEGER NOT NULL, height INTEGER NOT NULL, state TEXT NOT NULL, error TEXT,
              created_at TEXT NOT NULL DEFAULT 'x', updated_at TEXT NOT NULL DEFAULT 'x');
             CREATE TABLE slots (id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, at INTEGER NOT NULL, local_hour INTEGER NOT NULL,
              title TEXT NOT NULL, project_dir TEXT NOT NULL, output TEXT NOT NULL, state TEXT NOT NULL, reason TEXT,
              job_id INTEGER REFERENCES jobs(id), created_at TEXT NOT NULL DEFAULT 'x');
             CREATE TABLE accounts (id INTEGER PRIMARY KEY AUTOINCREMENT, handle TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', hue INTEGER NOT NULL DEFAULT 0,
              auth_state TEXT NOT NULL DEFAULT 'not_configured', created_at INTEGER NOT NULL);
             CREATE UNIQUE INDEX accounts_handle ON accounts(lower(handle));
             INSERT INTO accounts (id, handle, created_at) VALUES (7, '@old', 1);
             INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES ('@old', 77, 9, 'Old clip', '/p', '/o.mp4', 'planned');",
        )
        .unwrap();
    }
    for _ in 0..2 {
        let s = Store::open(&path).unwrap();
        let slot = s.list_slots().unwrap()[0].id;
        let a = s.account_for_slot(slot, "@old").unwrap().expect("resolved by handle");
        assert_eq!((a.id, a.network.as_str()), (7, "tiktok"), "the old row keeps its id and is a TikTok account");
        assert_eq!(s.open_slots_for_account(&a).unwrap(), 1);
        assert_eq!(s.open_slots_for_account_in(DEFAULT_WORKSPACE, &a).unwrap(), 1);
    }
    // A namesake on another network makes the old slot ambiguous: refused, not guessed.
    let s = Store::open(&path).unwrap();
    s.add_account_on("youtube", "@old", "", 0, 2).unwrap();
    let slot = s.list_slots().unwrap()[0].id;
    assert!(s.account_for_slot(slot, "@old").unwrap_err().contains("more than one network"));
    drop(s);
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
    }
}
