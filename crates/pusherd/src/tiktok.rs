//! Linking and keeping TikTok accounts, for real: the loopback callback, the
//! code exchange, private token storage, renewal (refresh tokens rotate), the
//! profile numbers, and unlinking.
//!
//! HTTPS goes through the owner's `curl`, with the configuration on stdin so
//! no secret ever appears in a process list. Nothing here is returned to a
//! client except non-secret facts.

use crate::store::Store;
use pusher_core::tiktok::{self as tt, ApiError, Profile, Tokens};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Shared = Arc<Mutex<Store>>;

/// How long the owner has to finish authorizing in the browser.
pub const LINK_WINDOW: Duration = Duration::from_secs(300);
const RENEW_BEFORE_SECS: i64 = 900;
const STATS_EVERY_SECS: i64 = 1800;
const RELINK_WARNING_SECS: i64 = 14 * 86_400;

pub(crate) fn lock(s: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

// -------------------------------------------------------------- endpoints --

/// `POST /v2/post/publish/inbox/video/init/` (scope `video.upload`): sends a video to the owner's TikTok inbox as a draft.
pub const INBOX_INIT_URL: &str = "https://open.tiktokapis.com/v2/post/publish/inbox/video/init/";

#[derive(Debug, Clone)]
pub struct Endpoints {
    pub auth: String,
    pub token: String,
    pub revoke: String,
    pub userinfo: String,
    pub creator_info: String,
    pub publish_init: String,
    pub publish_photo_init: String,
    /// Upload content (draft): the video lands in the owner's TikTok inbox.
    pub publish_inbox_init: String,
    pub publish_status: String,
    pub video_query: String,
    /// Plain http is allowed only for a loopback test server.
    pub allow_http: bool,
}

impl Endpoints {
    pub fn tiktok() -> Self {
        Self { auth: tt::AUTH_URL.into(), token: tt::TOKEN_URL.into(), revoke: tt::REVOKE_URL.into(), userinfo: tt::USERINFO_URL.into(),
            creator_info: tt::CREATOR_INFO_URL.into(), publish_init: tt::PUBLISH_INIT_URL.into(), publish_photo_init: tt::PHOTO_INIT_URL.into(), publish_inbox_init: INBOX_INIT_URL.into(), publish_status: tt::PUBLISH_STATUS_URL.into(), video_query: tt::VIDEO_QUERY_URL.into(), allow_http: false }
    }

    /// A stand-in server for tests, which must be on this machine.
    pub fn local(base: &str) -> Result<Self, String> {
        let ok = ["http://127.0.0.1:", "http://localhost:"].iter().any(|p| base.starts_with(p)) && !base.contains('@');
        if !ok {
            return Err("a test endpoint must be http://127.0.0.1:<port> or http://localhost:<port>".into());
        }
        let base = base.trim_end_matches('/');
        Ok(Self {
            auth: format!("{base}/v2/auth/authorize/"),
            token: format!("{base}/v2/oauth/token/"),
            revoke: format!("{base}/v2/oauth/revoke/"),
            userinfo: format!("{base}/v2/user/info/"),
            creator_info: format!("{base}/v2/post/publish/creator_info/query/"),
            publish_init: format!("{base}/v2/post/publish/video/init/"),
            publish_photo_init: format!("{base}/v2/post/publish/content/init/"),
            publish_inbox_init: format!("{base}/v2/post/publish/inbox/video/init/"),
            publish_status: format!("{base}/v2/post/publish/status/fetch/"),
            video_query: format!("{base}/v2/video/query/"),
            allow_http: true,
        })
    }
}

static ENDPOINTS: Mutex<Option<Endpoints>> = Mutex::new(None);

pub fn set_endpoints(e: Option<Endpoints>) {
    *ENDPOINTS.lock().unwrap_or_else(|x| x.into_inner()) = e;
}

/// TikTok's real endpoints, unless the daemon was started with
/// `PUSHER_TIKTOK_TEST_BASE` pointing at a loopback stand-in.
pub fn endpoints() -> Endpoints {
    if let Some(e) = ENDPOINTS.lock().unwrap_or_else(|x| x.into_inner()).clone() {
        return e;
    }
    match std::env::var("PUSHER_TIKTOK_TEST_BASE") {
        Ok(base) => Endpoints::local(&base).unwrap_or_else(|e| {
            eprintln!("pusherd: ignoring PUSHER_TIKTOK_TEST_BASE: {e}");
            Endpoints::tiktok()
        }),
        Err(_) => Endpoints::tiktok(),
    }
}

// ------------------------------------------------------------------- http --

#[derive(Debug)]
pub enum CallError {
    Transport(String),
    Api(ApiError),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Transport(e) => write!(f, "Could not reach TikTok: {e}"),
            CallError::Api(e) => write!(f, "{e}"),
        }
    }
}

impl CallError {
    fn needs_relink(&self) -> bool {
        matches!(self, CallError::Api(e) if e.needs_relink())
    }
}

/// Run curl with `config` on stdin; return the status and the body.
pub(crate) fn curl(config: &str) -> Result<(u16, String), String> {
    let mut child = Command::new("curl")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl is required and could not start ({e})"))?;
    child.stdin.take().expect("piped").write_all(config.as_bytes()).map_err(|e| e.to_string())?;
    let mut out = String::new();
    let mut err = String::new();
    child.stdout.take().expect("piped").read_to_string(&mut out).map_err(|e| e.to_string())?;
    child.stderr.take().expect("piped").read_to_string(&mut err).ok();
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        let why: String = err.trim().chars().take(200).collect();
        return Err(if why.is_empty() { format!("curl exited with {status}") } else { why });
    }
    let (code, body) = tt::split_status(&out)?;
    Ok((code, body.to_owned()))
}

fn post_form(url: &str, form: &[(&str, &str)], allow_http: bool) -> Result<String, CallError> {
    let config = tt::curl_config(url, form, None, allow_http).map_err(CallError::Transport)?;
    curl(&config).map(|(_, body)| body).map_err(CallError::Transport)
}

fn get_bearer(url: &str, token: &str, allow_http: bool) -> Result<String, CallError> {
    let config = tt::curl_config(url, &[], Some(token), allow_http).map_err(CallError::Transport)?;
    curl(&config).map(|(_, body)| body).map_err(CallError::Transport)
}

fn exchange_code(ep: &Endpoints, key: &str, secret: &str, code: &str, redirect: &str, verifier: &str) -> Result<Tokens, CallError> {
    let body = post_form(
        &ep.token,
        &[("client_key", key), ("client_secret", secret), ("code", code), ("grant_type", "authorization_code"), ("redirect_uri", redirect), ("code_verifier", verifier)],
        ep.allow_http,
    )?;
    tt::parse_tokens(&body).map_err(CallError::Api)
}

fn refresh_tokens(ep: &Endpoints, key: &str, secret: &str, refresh: &str) -> Result<Tokens, CallError> {
    let body = post_form(&ep.token, &[("client_key", key), ("client_secret", secret), ("grant_type", "refresh_token"), ("refresh_token", refresh)], ep.allow_http)?;
    tt::parse_tokens(&body).map_err(CallError::Api)
}

fn fetch_profile(ep: &Endpoints, access: &str, scope: &str) -> Result<Profile, CallError> {
    let url = format!("{}?fields={}", ep.userinfo, tt::urlencode(&tt::user_fields(scope)));
    tt::parse_profile(&get_bearer(&url, access, ep.allow_http)?).map_err(CallError::Api)
}

fn revoke(ep: &Endpoints, key: &str, secret: &str, token: &str) -> Result<(), CallError> {
    let body = post_form(&ep.revoke, &[("client_key", key), ("client_secret", secret), ("token", token)], ep.allow_http)?;
    // An empty `{}` is success; an error body is not.
    match serde_json::from_str::<Value>(body.trim()) {
        Ok(v) if v.get("error").is_some() => Err(CallError::Api(ApiError::Api { code: v["error"].as_str().unwrap_or("error").into(), message: v["error_description"].as_str().unwrap_or("").into() })),
        _ => Ok(()),
    }
}

// ----------------------------------------------------------- credentials --

#[derive(Debug, Clone)]
pub(crate) struct Credentials {
    pub(crate) key: String,
    pub(crate) secret: String,
}

pub(crate) fn credentials(id: i64) -> Result<Credentials, String> {
    let path = crate::flow::oauth_file(id)?;
    let text = std::fs::read_to_string(&path).map_err(|_| "Save this account's client key and secret first.".to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|_| "The saved client keys are unreadable; save them again.".to_string())?;
    let get = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| "The saved client keys are incomplete; save them again.".to_string());
    Ok(Credentials { key: get("client_key")?, secret: get("client_secret")? })
}

// ---------------------------------------------------------------- tokens --

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub access_token: String,
    pub refresh_token: String,
    pub open_id: String,
    pub scope: String,
    pub access_expires_at: i64,
    pub refresh_expires_at: i64,
}

impl Stored {
    pub fn from_tokens(t: &Tokens, now: i64) -> Self {
        Self {
            access_token: t.access_token.clone(),
            refresh_token: t.refresh_token.clone(),
            open_id: t.open_id.clone(),
            scope: t.scope.clone(),
            access_expires_at: now + t.expires_in,
            refresh_expires_at: now + t.refresh_expires_in,
        }
    }
}

fn tokens_file(id: i64) -> Result<std::path::PathBuf, String> {
    Ok(crate::flow::oauth_file(id)?.with_file_name(format!("{id}.tokens.json")))
}

pub fn save_tokens(id: i64, t: &Stored) -> Result<(), String> {
    let body = json!({"access_token": t.access_token, "refresh_token": t.refresh_token, "open_id": t.open_id, "scope": t.scope,
        "access_expires_at": t.access_expires_at, "refresh_expires_at": t.refresh_expires_at});
    crate::flow::write_private(&tokens_file(id)?, &body.to_string())
}

pub fn load_tokens(id: i64) -> Option<Stored> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(tokens_file(id).ok()?).ok()?).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    Some(Stored {
        access_token: s("access_token")?,
        refresh_token: s("refresh_token")?,
        open_id: s("open_id")?,
        scope: s("scope").unwrap_or_default(),
        access_expires_at: v.get("access_expires_at")?.as_i64()?,
        refresh_expires_at: v.get("refresh_expires_at")?.as_i64()?,
    })
}

pub(crate) fn delete_tokens(id: i64) {
    if let Ok(p) = tokens_file(id) {
        let _ = std::fs::remove_file(p);
    }
}

// ------------------------------------------------------------- link state --

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkStatus {
    Waiting,
    Exchanging,
    Linked,
    Failed(String),
}

struct Session {
    status: LinkStatus,
    url: String,
    started: i64,
    cancel: Arc<AtomicBool>,
}

static SESSIONS: Mutex<Option<HashMap<i64, Session>>> = Mutex::new(None);
/// The last reason a background renewal or refresh failed, per account.
static LAST_ERROR: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);

fn with_sessions<R>(f: impl FnOnce(&mut HashMap<i64, Session>) -> R) -> R {
    f(SESSIONS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

pub(crate) fn set_status(id: i64, cancel: &Arc<AtomicBool>, status: LinkStatus) {
    with_sessions(|m| {
        // A newer session for the same account owns the slot; an old thread must not overwrite it.
        if let Some(s) = m.get_mut(&id).filter(|s| Arc::ptr_eq(&s.cancel, cancel)) {
            s.status = status;
        }
    });
}

pub(crate) fn note_error(id: i64, error: Option<String>) {
    let mut g = LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    match error {
        Some(e) => m.insert(id, e),
        None => m.remove(&id),
    };
}

pub fn last_error(id: i64) -> Option<String> {
    LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&id).cloned())
}

pub fn link_status(id: i64, now: i64) -> Value {
    with_sessions(|m| match m.get(&id) {
        None => json!({"state": "idle"}),
        Some(s) => {
            let (state, error) = match &s.status {
                LinkStatus::Waiting => ("waiting", None),
                LinkStatus::Exchanging => ("exchanging", None),
                LinkStatus::Linked => ("linked", None),
                LinkStatus::Failed(e) => ("failed", Some(e.clone())),
            };
            json!({"state": state, "error": error, "url": (state == "waiting").then(|| s.url.clone()), "seconds_left": (LINK_WINDOW.as_secs() as i64 - (now - s.started)).max(0)})
        }
    })
}

/// Open a link session for a network that does not use `start_link`'s TikTok
/// listener (YouTube runs its own; Instagram waits for a pasted address). A
/// second one for the same account replaces and cancels the first.
pub(crate) fn open_session(id: i64, url: &str, now: i64) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    with_sessions(|m| {
        if let Some(old) = m.insert(id, Session { status: LinkStatus::Waiting, url: url.to_owned(), started: now, cancel: cancel.clone() }) {
            old.cancel.store(true, Ordering::SeqCst);
        }
    });
    cancel
}

/// The cancel flag that identifies the account's open link session.
pub(crate) fn session_cancel(id: i64) -> Option<Arc<AtomicBool>> {
    with_sessions(|m| m.get(&id).map(|s| s.cancel.clone()))
}

/// When the account's link session started, if one is open.
pub(crate) fn session_started(id: i64) -> Option<i64> {
    with_sessions(|m| m.get(&id).map(|s| s.started))
}

pub fn link_cancel(id: i64) {
    with_sessions(|m| {
        if let Some(s) = m.remove(&id) {
            s.cancel.store(true, Ordering::SeqCst);
        }
    });
}

pub(crate) fn random_bytes(n: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).map_err(|e| format!("no secure randomness available: {e}"))?;
    Ok(buf)
}

pub(crate) fn new_verifier() -> Result<String, String> {
    // Keep only unbiased bytes and draw more until there are 64 (about 3 in 4 survive).
    let mut kept: Vec<u8> = Vec::with_capacity(64);
    for _ in 0..16 {
        kept.extend(tt::unbiased(&random_bytes(128)?));
        if kept.len() >= 64 {
            return tt::verifier_from(&kept[..64]);
        }
    }
    Err("could not draw a code verifier".into())
}

pub(crate) fn page(status: &str, title: &str, body: &str) -> Vec<u8> {
    let html = format!("<!doctype html><meta charset=utf-8><title>Pusher</title><body style=\"font:16px system-ui;background:#100b12;color:#f7eaf0;display:grid;place-items:center;height:100vh;margin:0\"><div style=\"max-width:30em;padding:2em\"><h2 style=\"color:#f65e9f\">{title}</h2><p>{body}</p></div>");
    format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\r\n{html}", html.len()).into_bytes()
}

const HEAD_DEADLINE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

pub(crate) fn read_head(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    // A client feeding one byte at a time cannot hold the reader: the whole head has a deadline.
    let deadline = std::time::Instant::now() + HEAD_DEADLINE;
    while std::time::Instant::now() < deadline && buf.len() < 8192 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    String::from_utf8(buf).ok()
}

/// Same length and same bytes, without stopping at the first difference.
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Begin linking `id`. Returns the page to open and the loopback address that
/// must be registered in the TikTok app (as `http://127.0.0.1:*/callback/`).
pub fn start_link(store: &Shared, id: i64, scopes: &[&str], now: i64) -> Result<Value, String> {
    let account = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
    if account.auth_state == "linked" {
        return Err(format!("{} is already linked. Unlink it first to link a different TikTok account.", account.handle));
    }
    let creds = credentials(id)?;
    let scope = tt::normalize_scopes(scopes)?;
    let ep = endpoints();

    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("cannot listen on the loopback address: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback/");
    let state = tt::hex(&random_bytes(32)?);
    let verifier = new_verifier()?;
    let url = tt::authorize_url(&ep.auth, &creds.key, &scope, &redirect, &state, &tt::code_challenge(&verifier));

    let cancel = Arc::new(AtomicBool::new(false));
    with_sessions(|m| {
        if let Some(old) = m.insert(id, Session { status: LinkStatus::Waiting, url: url.clone(), started: now, cancel: cancel.clone() }) {
            old.cancel.store(true, Ordering::SeqCst); // a second "link" replaces the first
        }
    });
    let store = store.clone();
    std::thread::spawn(move || link_thread(store, id, listener, redirect, state, verifier, creds, ep, cancel));
    Ok(json!({"url": url, "redirect_uri": format!("http://127.0.0.1:{port}/callback/"), "register_redirect": "http://127.0.0.1:*/callback/", "scope": scope, "seconds": LINK_WINDOW.as_secs()}))
}

#[allow(clippy::too_many_arguments)]
fn link_thread(store: Shared, id: i64, listener: TcpListener, redirect: String, state: String, verifier: String, creds: Credentials, ep: Endpoints, cancel: Arc<AtomicBool>) {
    let deadline = Instant::now() + LINK_WINDOW;
    let mut strays = 0;
    let callback = loop {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        if Instant::now() >= deadline {
            set_status(id, &cancel, LinkStatus::Failed("Timed out waiting for TikTok. Start the link again.".into()));
            return;
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let Some(head) = read_head(&mut stream) else { continue };
                match tt::parse_callback(&head) {
                    // Anything that is not the callback (a favicon, a scanner) is ignored.
                    Err(_) => {
                        let _ = stream.write_all(&page("404 Not Found", "Not found", "This address only receives TikTok's reply."));
                    }
                    Ok(cb) if !cb.state.as_deref().is_some_and(|s| same(s, &state)) => {
                        strays += 1;
                        let _ = stream.write_all(&page("400 Bad Request", "Not accepted", "This request does not match the link Pusher started."));
                        if strays >= 5 {
                            set_status(id, &cancel, LinkStatus::Failed("Too many requests that did not match; the link was stopped for safety.".into()));
                            return;
                        }
                    }
                    Ok(cb) => {
                        let _ = stream.write_all(&page("200 OK", "Back to Pusher", "Pusher is finishing the link. You can close this tab."));
                        break cb;
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    };
    drop(listener);

    if let Some(err) = callback.error {
        let why = callback.error_description.filter(|d| !d.is_empty()).unwrap_or(err);
        set_status(id, &cancel, LinkStatus::Failed(format!("TikTok did not authorize the account: {why}")));
        return;
    }
    let Some(code) = callback.code else {
        set_status(id, &cancel, LinkStatus::Failed("TikTok's reply had no authorization code.".into()));
        return;
    };
    set_status(id, &cancel, LinkStatus::Exchanging);
    match finish_link(&store, id, &ep, &creds, &code, &redirect, &verifier) {
        Ok(()) => set_status(id, &cancel, LinkStatus::Linked),
        Err(why) => set_status(id, &cancel, LinkStatus::Failed(why)),
    }
}

fn finish_link(store: &Shared, id: i64, ep: &Endpoints, creds: &Credentials, code: &str, redirect: &str, verifier: &str) -> Result<(), String> {
    let now = crate::scheduler::unix_now();
    let tokens = exchange_code(ep, &creds.key, &creds.secret, code, redirect, verifier).map_err(|e| e.to_string())?;
    // One TikTok user, one account here: otherwise two rows would fight over one grant.
    if let Some(other) = lock(store).account_with_open_id(&tokens.open_id).map_err(|e| e.to_string())?.filter(|a| a.id != id) {
        let _ = revoke(ep, &creds.key, &creds.secret, &tokens.access_token);
        return Err(format!("That TikTok user is already linked as {}. Unlink it there first.", other.handle));
    }
    // Tokens first: if the database write fails the grant is still recoverable.
    save_tokens(id, &Stored::from_tokens(&tokens, now))?;
    // A profile that cannot be read right now does not undo the link.
    let profile = fetch_profile(ep, &tokens.access_token, &tokens.scope).unwrap_or_else(|e| {
        note_error(id, Some(format!("Linked, but the profile could not be read: {e}")));
        Profile { open_id: tokens.open_id.clone(), ..Profile::default() }
    });
    let profile = Profile { open_id: tokens.open_id.clone(), ..profile };
    lock(store).set_linked(id, &profile, &tokens.scope, now)
}

// ------------------------------------------------------------ maintenance --

/// A usable access token for `id`, renewed first when it is about to expire.
/// The only place an access token is read; it never leaves the daemon.
pub fn ensure_access(store: &Shared, id: i64, now: i64) -> Result<Stored, String> {
    let creds = credentials(id)?;
    let stored = load_tokens(id).ok_or("This account has no saved tokens. Link it again.")?;
    if stored.refresh_expires_at <= now {
        let _ = lock(store).set_auth_state(id, "needs_relink");
        return Err("TikTok's authorization for this account expired. Link it again.".into());
    }
    if stored.access_expires_at - now > RENEW_BEFORE_SECS {
        return Ok(stored);
    }
    let ep = endpoints();
    match refresh_tokens(&ep, &creds.key, &creds.secret, &stored.refresh_token) {
        Ok(t) => {
            // The old refresh token is dead the moment this succeeds, so the new one is written at once.
            let fresh = Stored::from_tokens(&Tokens { open_id: if t.open_id.is_empty() { stored.open_id.clone() } else { t.open_id.clone() }, ..t }, now);
            save_tokens(id, &fresh).map_err(|e| format!("Renewed, but could not save the new tokens: {e}"))?;
            note_error(id, None);
            Ok(fresh)
        }
        Err(e) => {
            if e.needs_relink() {
                let _ = lock(store).set_auth_state(id, "needs_relink");
            }
            note_error(id, Some(e.to_string()));
            Err(e.to_string())
        }
    }
}

/// Fetch the profile and numbers of a linked account.
pub fn refresh_profile(store: &Shared, id: i64, now: i64) -> Result<(), String> {
    let stored = ensure_access(store, id, now)?;
    let ep = endpoints();
    match fetch_profile(&ep, &stored.access_token, &stored.scope) {
        Ok(p) => {
            {
                let s = lock(store);
                s.set_profile(id, &p, now)?;
                // Growth over time: every refresh adds a snapshot, none is overwritten.
                s.add_account_snapshot(id, now, &p).map_err(|e| e.to_string())?;
            }
            note_error(id, None);
            Ok(())
        }
        Err(e) => {
            if e.needs_relink() {
                let _ = lock(store).set_auth_state(id, "needs_relink");
            }
            note_error(id, Some(e.to_string()));
            Err(e.to_string())
        }
    }
}

/// Run one maintenance step so that a panic in it cannot end the maintenance thread: the panic is
/// reported and the pass goes on. Returns whether the step finished.
pub(crate) fn guarded(what: &str, step: impl FnOnce()) -> bool {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)) {
        Ok(()) => true,
        Err(p) => {
            let why = p.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            eprintln!("pusherd: {what} panicked: {why}");
            false
        }
    }
}

/// One pass: renew tokens that are about to expire, refresh stale numbers.
pub fn maintain(store: &Shared, now: i64) {
    // Campaigns first: local work that should not wait behind network calls.
    let runner: crate::flow::Runner = std::sync::Arc::new(crate::runner::CliRunner);
    guarded("campaign extension", || {
        crate::campaigns::extend(store, &runner, now);
    });
    let accounts = lock(store).list_accounts().unwrap_or_default();
    for a in accounts.iter().filter(|a| a.auth_state == "linked") {
        let net = crate::net::of(&a.network);
        let stale = a.stats_at.is_none_or(|t| now - t >= STATS_EVERY_SECS);
        let expiring = load_tokens(a.id).is_none_or(|t| net.access_due(&t, now));
        if stale || expiring {
            // Errors are kept in LAST_ERROR for the UI; the next pass tries again.
            let _ = net.refresh_profile(store, a.id, now);
        }
    }
    // Post ids TikTok has not given yet, then the numbers of the posts that are due.
    crate::metrics::follow_posts(store, now);
    crate::metrics::refresh_metrics(store, now);
}

pub fn run_maintenance(store: Shared) {
    loop {
        std::thread::sleep(Duration::from_secs(60));
        maintain(&store, crate::scheduler::unix_now());
        crate::alerts::run(&store, crate::scheduler::unix_now());
    }
}

/// Whether the stored authorization is close to its 180-day end.
pub fn relink_soon(id: i64, now: i64) -> bool {
    load_tokens(id).is_some_and(|t| t.refresh_expires_at - now < RELINK_WARNING_SECS)
}

/// Disconnect the app from the TikTok account, then forget it here. If
/// TikTok cannot be reached the account is still unlinked locally, and the
/// caller is told the grant may remain on TikTok's side.
pub fn unlink(store: &Shared, id: i64) -> Result<Option<String>, String> {
    link_cancel(id);
    let creds = credentials(id).ok();
    let mut warning = None;
    if let (Some(c), Some(t)) = (creds, load_tokens(id)) {
        if let Err(e) = revoke(&endpoints(), &c.key, &c.secret, &t.access_token) {
            warning = Some(format!("Unlinked here, but TikTok could not be told ({e}). You can remove Pusher in TikTok's connected apps."));
        }
    }
    delete_tokens(id);
    note_error(id, None);
    lock(store).set_unlinked(id)?;
    Ok(warning)
}

/// The tests share process-wide state (endpoints, sessions, data dir).
#[cfg(test)]
pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use super::SERIAL;
    use std::os::unix::fs::PermissionsExt;

    #[derive(Default)]
    struct FakeState {
        challenge: String,
        redirect: String,
        app_id: String,
        app_pass: String,
        open_id: String,
        access: String,
        refresh: String,
        n: u32,
        followers: i64,
        reject_refresh: bool,
        pkce_ok: bool,
        exchanges: u32,
        revoked: Vec<String>,
        refresh_tokens_seen: Vec<String>,
    }

    struct Fake {
        base: String,
        state: Arc<Mutex<FakeState>>,
        stop: Arc<AtomicBool>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
        }
    }

    fn form(body: &str) -> HashMap<String, String> {
        body.split('&').filter_map(|p| p.split_once('=')).filter_map(|(k, v)| Some((k.to_owned(), tt::urldecode(v)?))).collect()
    }

    fn token_json(st: &mut FakeState) -> String {
        st.n += 1;
        st.access = format!("act.{}", st.n);
        st.refresh = format!("rft.{}", st.n);
        json!({"access_token": st.access, "expires_in": 7200, "open_id": st.open_id, "refresh_expires_in": 15_552_000,
               "refresh_token": st.refresh, "scope": "user.info.basic,user.info.stats,video.publish", "token_type": "Bearer"}).to_string()
    }

    /// A stand-in for TikTok that checks what TikTok would check.
    fn fake_tiktok(open_id: &str) -> Fake {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(FakeState { open_id: open_id.into(), followers: 1000, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                let Ok((mut s, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = s.set_nonblocking(false);
                let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
                let mut raw = Vec::new();
                let mut chunk = [0u8; 2048];
                let mut need = None;
                loop {
                    let Ok(n) = s.read(&mut chunk) else { break };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    if let Some(i) = text.find("\r\n\r\n") {
                        let len = text[..i].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        need = Some(i + 4 + len);
                    }
                    if need.is_some_and(|n| raw.len() >= n) {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
                let first = head.lines().next().unwrap_or("");
                let mut fk = st.lock().unwrap();
                let reply = if first.starts_with("POST /v2/oauth/token/") {
                    let f = form(body);
                    let creds_ok = f.get("client_key") == Some(&fk.app_id) && f.get("client_secret") == Some(&fk.app_pass);
                    match f.get("grant_type").map(String::as_str) {
                        Some("authorization_code") => {
                            fk.exchanges += 1;
                            fk.pkce_ok = f.get("code_verifier").is_some_and(|v| tt::code_challenge(v) == fk.challenge);
                            let redirect_ok = f.get("redirect_uri") == Some(&fk.redirect);
                            if !creds_ok || f.get("code").map(String::as_str) != Some("GOOD-CODE") || !fk.pkce_ok {
                                json!({"error": "invalid_grant", "error_description": "Authorization code or verifier is invalid."}).to_string()
                            } else if !redirect_ok {
                                json!({"error": "invalid_request", "error_description": "Redirect_uri is not matched with the uri when requesting code."}).to_string()
                            } else {
                                token_json(&mut fk)
                            }
                        }
                        Some("refresh_token") => {
                            let sent = f.get("refresh_token").cloned().unwrap_or_default();
                            fk.refresh_tokens_seen.push(sent.clone());
                            if fk.reject_refresh || !creds_ok || sent != fk.refresh {
                                json!({"error": "invalid_grant", "error_description": "Refresh token is invalid or has been replaced."}).to_string()
                            } else {
                                token_json(&mut fk)
                            }
                        }
                        _ => json!({"error": "invalid_request", "error_description": "bad grant_type"}).to_string(),
                    }
                } else if first.starts_with("GET /v2/user/info/") {
                    let bearer = head.lines().find_map(|l| l.strip_prefix("Authorization: Bearer ").or_else(|| l.strip_prefix("authorization: Bearer "))).unwrap_or("");
                    if bearer != fk.access || fk.access.is_empty() {
                        json!({"data": {}, "error": {"code": "access_token_invalid", "message": "The access token is invalid or not found in the request."}}).to_string()
                    } else {
                        json!({"data": {"user": {"open_id": fk.open_id, "display_name": "Cuenta Uno", "avatar_url": "https://example.invalid/a.jpg", "follower_count": fk.followers, "video_count": 7}}, "error": {"code": "ok", "message": ""}}).to_string()
                    }
                } else if first.starts_with("POST /v2/oauth/revoke/") {
                    let f = form(body);
                    fk.revoked.push(f.get("token").cloned().unwrap_or_default());
                    "{}".to_string()
                } else {
                    json!({"error": "not_found"}).to_string()
                };
                drop(fk);
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).as_bytes());
            }
        });
        Fake { base, state, stop }
    }

    struct Env {
        store: Shared,
        dir: std::path::PathBuf,
        fake: Fake,
        _guard: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Env {
        fn drop(&mut self) {
            set_endpoints(None);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn env(open_id: &str) -> Env {
        let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pusher-tiktok-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::flow::set_data_dir(dir.clone());
        let fake = fake_tiktok(open_id);
        set_endpoints(Some(Endpoints::local(&fake.base).unwrap()));
        for id in 1..=3 {
            link_cancel(id);
            note_error(id, None);
        }
        Env { store: Arc::new(Mutex::new(Store::open_in_memory().unwrap())), dir, fake, _guard: guard }
    }

    fn add_account(e: &Env, handle: &str, app_id: &str, app_pass: &str) -> i64 {
        let id = lock(&e.store).add_account(handle, "", 0, 1).unwrap();
        crate::flow::write_private(&crate::flow::oauth_file(id).unwrap(), &json!({"client_key": app_id, "client_secret": app_pass}).to_string()).unwrap();
        lock(&e.store).set_auth_state(id, "configured").unwrap();
        let mut fk = e.fake.state.lock().unwrap();
        fk.app_id = app_id.into();
        fk.app_pass = app_pass.into();
        id
    }

    fn query(url: &str) -> HashMap<String, String> {
        form(url.split_once('?').unwrap().1)
    }

    fn port_of(redirect: &str) -> u16 {
        redirect.split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap()
    }

    /// What the browser does after the owner approves: call the loopback address.
    fn browser(redirect: &str, query: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port_of(redirect))).unwrap();
        s.write_all(format!("GET /callback/?{query} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn wait_for(id: i64, want: &str) -> Value {
        for _ in 0..300 {
            let st = link_status(id, crate::scheduler::unix_now());
            if st["state"] == want {
                return st;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("link never reached {want}: {}", link_status(id, 0));
    }

    fn begin(e: &Env, id: i64) -> (Value, HashMap<String, String>) {
        let started = start_link(&e.store, id, &["user.info.stats", "video.publish"], crate::scheduler::unix_now()).unwrap();
        let q = query(started["url"].as_str().unwrap());
        let mut fk = e.fake.state.lock().unwrap();
        fk.challenge = q["code_challenge"].clone();
        fk.redirect = q["redirect_uri"].clone();
        drop(fk);
        (started, q)
    }

    #[test]
    fn a_full_link_proves_pkce_state_and_the_redirect_and_keeps_the_tokens_private() {
        let e = env("open-1");
        let id = add_account(&e, "@cuenta.uno", "APP-1", "PASS-1");
        let (started, q) = begin(&e, id);
        // What TikTok's page would receive.
        assert_eq!((q["client_key"].as_str(), q["response_type"].as_str(), q["code_challenge_method"].as_str()), ("APP-1", "code", "S256"));
        assert_eq!(q["scope"], "user.info.basic,user.info.stats,video.publish");
        assert_eq!(q["code_challenge"].len(), 64, "hex SHA-256");
        assert!(q["redirect_uri"].starts_with("http://127.0.0.1:") && q["redirect_uri"].ends_with("/callback/"));
        assert_eq!(started["register_redirect"], "http://127.0.0.1:*/callback/");
        assert_eq!(link_status(id, crate::scheduler::unix_now())["state"], "waiting");
        assert!(!started.to_string().contains("PASS-1"), "the secret never leaves the daemon");

        // A scanner, a favicon and a forged callback do not complete or break the link.
        let redirect = q["redirect_uri"].clone();
        assert!(browser(&redirect, "code=GOOD-CODE&state=forged").contains("400 Bad Request"));
        assert_eq!(link_status(id, 0)["state"], "waiting");
        let mut s = TcpStream::connect(("127.0.0.1", port_of(&redirect))).unwrap();
        s.write_all(b"GET /favicon.ico HTTP/1.1\r\n\r\n").unwrap();
        let mut o = String::new();
        let _ = s.read_to_string(&mut o);
        assert!(o.contains("404 Not Found"));
        assert_eq!(e.fake.state.lock().unwrap().exchanges, 0, "nothing was exchanged for a stray request");

        // The owner approves.
        let page = browser(&redirect, &format!("code=GOOD-CODE&scopes=user.info.basic&state={}", q["state"]));
        assert!(page.contains("200 OK") && page.contains("Back to Pusher"));
        wait_for(id, "linked");
        assert!(e.fake.state.lock().unwrap().pkce_ok, "the verifier hashes to the challenge from the authorization URL");
        let acc = lock(&e.store).get_account(id).unwrap().unwrap();
        assert_eq!((acc.auth_state.as_str(), acc.display_name.as_deref(), acc.followers, acc.videos, acc.open_id.as_deref()), ("linked", Some("Cuenta Uno"), Some(1000), Some(7), Some("open-1")));
        assert_eq!(acc.scopes.as_deref(), Some("user.info.basic,user.info.stats,video.publish"));

        let file = tokens_file(id).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let stored = load_tokens(id).unwrap();
        assert_eq!((stored.access_token.as_str(), stored.refresh_token.as_str()), ("act.1", "rft.1"));
        let db_dump = format!("{:?}", lock(&e.store).list_accounts().unwrap());
        assert!(!db_dump.contains("act.1") && !db_dump.contains("rft.1") && !db_dump.contains("PASS-1"), "tokens and secrets are not in the database");
        // The callback listener is closed once used.
        assert!(TcpStream::connect(("127.0.0.1", port_of(&redirect))).is_err());
    }

    #[test]
    fn renewal_rotates_the_refresh_token_and_a_lost_link_asks_to_be_redone() {
        let e = env("open-2");
        let id = add_account(&e, "@a", "APP", "PASS");
        let (_, q) = begin(&e, id);
        browser(&q["redirect_uri"], &format!("code=GOOD-CODE&state={}", q["state"]));
        wait_for(id, "linked");
        let now = crate::scheduler::unix_now();

        // Fresh token: no network call.
        let before = e.fake.state.lock().unwrap().refresh_tokens_seen.len();
        assert_eq!(ensure_access(&e.store, id, now).unwrap().access_token, "act.1");
        assert_eq!(e.fake.state.lock().unwrap().refresh_tokens_seen.len(), before);

        // Close to expiry: renewed, and the NEW refresh token replaces the old one at once.
        let mut s = load_tokens(id).unwrap();
        s.access_expires_at = now + 60;
        save_tokens(id, &s).unwrap();
        let renewed = ensure_access(&e.store, id, now).unwrap();
        assert_eq!((renewed.access_token.as_str(), renewed.refresh_token.as_str()), ("act.2", "rft.2"));
        assert_eq!(load_tokens(id).unwrap().refresh_token, "rft.2", "the rotated token is on disk");
        assert_eq!(e.fake.state.lock().unwrap().refresh_tokens_seen.last().map(String::as_str), Some("rft.1"));
        assert!(renewed.access_expires_at > now + 7000);

        // Profile numbers follow the account.
        e.fake.state.lock().unwrap().followers = 2500;
        refresh_profile(&e.store, id, now).unwrap();
        assert_eq!(lock(&e.store).get_account(id).unwrap().unwrap().followers, Some(2500));

        // TikTok stops honouring the refresh token: the account must be linked again, with a reason.
        let mut s = load_tokens(id).unwrap();
        s.access_expires_at = now + 60;
        save_tokens(id, &s).unwrap();
        e.fake.state.lock().unwrap().reject_refresh = true;
        let err = ensure_access(&e.store, id, now).unwrap_err();
        assert!(err.contains("invalid_grant"), "{err}");
        assert_eq!(lock(&e.store).get_account(id).unwrap().unwrap().auth_state, "needs_relink");
        assert!(last_error(id).unwrap().contains("invalid_grant"));
        // An expired authorization (180 days) is caught without calling TikTok.
        let mut s = load_tokens(id).unwrap();
        s.refresh_expires_at = now - 1;
        save_tokens(id, &s).unwrap();
        assert!(ensure_access(&e.store, id, now).unwrap_err().contains("expired"));
        assert!(relink_soon(id, now));
    }

    // S5
    #[test]
    fn every_profile_refresh_appends_an_account_snapshot_and_none_is_overwritten() {
        let e = env("open-5");
        let id = add_account(&e, "@a", "APP", "PASS");
        let (_, q) = begin(&e, id);
        browser(&q["redirect_uri"], &format!("code=GOOD-CODE&state={}", q["state"]));
        wait_for(id, "linked");
        assert!(lock(&e.store).account_snapshots(id, 0).unwrap().is_empty(), "linking is not a refresh");
        let now = crate::scheduler::unix_now();
        refresh_profile(&e.store, id, now).unwrap();
        e.fake.state.lock().unwrap().followers = 2500;
        refresh_profile(&e.store, id, now + 1800).unwrap();
        let rows = lock(&e.store).account_snapshots(id, 0).unwrap();
        assert_eq!(rows.iter().map(|r| (r.at, r.followers, r.likes, r.videos)).collect::<Vec<_>>(), [(now, Some(1000), None, Some(7)), (now + 1800, Some(2500), None, Some(7))], "TikTok sent no likes, so none are invented");
        assert_eq!(lock(&e.store).get_account(id).unwrap().unwrap().followers, Some(2500), "the account row still holds the latest");
        // A failed refresh records nothing.
        let mut s = load_tokens(id).unwrap();
        s.access_expires_at = now + 60;
        save_tokens(id, &s).unwrap();
        e.fake.state.lock().unwrap().reject_refresh = true;
        assert!(refresh_profile(&e.store, id, now + 3600).is_err());
        assert_eq!(lock(&e.store).account_snapshots(id, 0).unwrap().len(), 2);
    }

    #[test]
    fn denial_a_second_link_and_the_same_tiktok_user_twice_are_handled() {
        let e = env("open-3");
        let a = add_account(&e, "@a", "APP", "PASS");
        let b = add_account(&e, "@b", "APP", "PASS");

        // The owner denies on TikTok's page.
        let (_, q) = begin(&e, a);
        browser(&q["redirect_uri"], &format!("error=access_denied&error_description=The+user+denied+the+request&state={}", q["state"]));
        let st = wait_for(a, "failed");
        assert!(st["error"].as_str().unwrap().contains("The user denied the request"));
        assert_eq!(lock(&e.store).get_account(a).unwrap().unwrap().auth_state, "configured", "a denial links nothing");

        // Starting again replaces a pending link, and cancelling clears it.
        let (first, _) = begin(&e, a);
        let (second, _) = begin(&e, a);
        assert_ne!(first["redirect_uri"], second["redirect_uri"]);
        assert_eq!(link_status(a, 0)["state"], "waiting");
        link_cancel(a);
        assert_eq!(link_status(a, 0)["state"], "idle");

        // Link @a for real, then try to link the same TikTok user as @b.
        let (_, q) = begin(&e, a);
        browser(&q["redirect_uri"], &format!("code=GOOD-CODE&state={}", q["state"]));
        wait_for(a, "linked");
        let (_, q) = begin(&e, b);
        browser(&q["redirect_uri"], &format!("code=GOOD-CODE&state={}", q["state"]));
        let st = wait_for(b, "failed");
        assert!(st["error"].as_str().unwrap().contains("already linked as @a"), "{st}");
        assert_eq!(lock(&e.store).get_account(b).unwrap().unwrap().auth_state, "configured");
        assert!(load_tokens(b).is_none(), "nothing stored for the refused account");
        assert!(!e.fake.state.lock().unwrap().revoked.is_empty(), "the grant that was refused is revoked on TikTok's side");
        // A linked account cannot be linked again without unlinking.
        assert!(start_link(&e.store, a, &[], 0).unwrap_err().contains("already linked"));
    }

    #[test]
    fn missing_keys_and_wrong_scopes_are_refused_before_anything_starts_and_unlinking_revokes() {
        let e = env("open-4");
        let id = lock(&e.store).add_account("@nokeys", "", 0, 1).unwrap();
        assert!(start_link(&e.store, id, &[], 0).unwrap_err().contains("Save this account's client key"));
        let id = add_account(&e, "@a", "APP", "PASS");
        assert!(start_link(&e.store, id, &["video.delete"], 0).unwrap_err().contains("unknown scope"));
        assert!(start_link(&e.store, 99, &[], 0).unwrap_err().contains("no such account"));
        assert_eq!(link_status(id, 0)["state"], "idle", "a refused start leaves no session");

        let (_, q) = begin(&e, id);
        browser(&q["redirect_uri"], &format!("code=GOOD-CODE&state={}", q["state"]));
        wait_for(id, "linked");
        let warning = unlink(&e.store, id).unwrap();
        assert_eq!(warning, None);
        assert_eq!(e.fake.state.lock().unwrap().revoked, ["act.1"], "TikTok is told to drop the grant");
        assert!(load_tokens(id).is_none());
        let acc = lock(&e.store).get_account(id).unwrap().unwrap();
        assert_eq!((acc.auth_state.as_str(), acc.followers, acc.open_id), ("configured", None, None));
        assert!(credentials(id).is_ok(), "the keys stay so the account can be linked again");

        // TikTok unreachable: still unlinked here, with an honest warning.
        let (_, q) = begin(&e, id);
        browser(&q["redirect_uri"], &format!("code=GOOD-CODE&state={}", q["state"]));
        wait_for(id, "linked");
        set_endpoints(Some(Endpoints::local("http://127.0.0.1:1").unwrap()));
        let warning = unlink(&e.store, id).unwrap().expect("a warning when TikTok could not be told");
        assert!(warning.contains("could not be told") && warning.contains("connected apps"));
        assert_eq!(lock(&e.store).get_account(id).unwrap().unwrap().auth_state, "configured");
    }

    #[test]
    fn only_loopback_test_endpoints_are_accepted_so_credentials_cannot_be_redirected_elsewhere() {
        assert!(Endpoints::local("http://127.0.0.1:9").is_ok() && Endpoints::local("http://localhost:9/").is_ok());
        for bad in ["https://example.com", "http://example.com:80", "http://127.0.0.1.evil.com:80", "http://user@127.0.0.1:9", "http://10.0.0.1:9"] {
            assert!(Endpoints::local(bad).is_err(), "{bad}");
        }
        let real = Endpoints::tiktok();
        assert!(!real.allow_http && real.token == "https://open.tiktokapis.com/v2/oauth/token/" && real.auth == "https://www.tiktok.com/v2/auth/authorize/");
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }

    #[test]
    fn a_panic_in_the_campaign_step_does_not_stop_maintenance() {
        let mut after = false;
        let ran = guarded("campaign extension", || panic!("boom"));
        assert!(!ran, "the panic was caught and reported");
        assert!(guarded("fine", || after = true) && after, "the next step still runs");
    }
}
