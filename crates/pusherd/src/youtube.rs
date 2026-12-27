//! YouTube through the Data API v3: Google's installed-app OAuth (loopback
//! address + PKCE), the channel as the profile, a resumable upload of the
//! rendered video, its processing status, and its statistics.
//!
//! Verified only against local stand-in servers until the owner creates a
//! Google Cloud OAuth client. Tokens are stored like TikTok's (private file,
//! never returned to a client); every request travels on curl's stdin.

use crate::http::{self, Body, Request};
use crate::net::{CallErr, Network, PublishJob};
use crate::store::Store;
use crate::tiktok::{self, LinkStatus, Stored, credentials, lock, note_error};
use pusher_core::oauth::{SocialError, pkce_challenge, trusted_url, with_query};
use pusher_core::tiktok::{self as tt, Profile};
use pusher_core::youtube as yt;
use serde_json::{Value, json};
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Shared = Arc<Mutex<Store>>;

const RENEW_BEFORE_SECS: i64 = 900;
/// Google refresh tokens do not expire on a clock; ten years stands for "until revoked".
const REFRESH_FOREVER_SECS: i64 = 10 * 365 * 86_400;
const MAX_POLLS: u32 = 120;

// ------------------------------------------------------------ endpoints --

#[derive(Debug, Clone)]
pub struct Endpoints {
    pub auth: String,
    pub token: String,
    pub revoke: String,
    pub channels: String,
    pub videos: String,
    pub upload: String,
    pub allow_http: bool,
}

impl Endpoints {
    pub fn google() -> Self {
        Self { auth: yt::AUTH_URL.into(), token: yt::TOKEN_URL.into(), revoke: yt::REVOKE_URL.into(), channels: yt::CHANNELS_URL.into(), videos: yt::VIDEOS_URL.into(), upload: yt::UPLOAD_URL.into(), allow_http: false }
    }

    /// A stand-in server for tests, which must be on this machine.
    pub fn local(base: &str) -> Result<Self, String> {
        let ok = ["http://127.0.0.1:", "http://localhost:"].iter().any(|p| base.starts_with(p)) && !base.contains('@');
        if !ok {
            return Err("a test endpoint must be http://127.0.0.1:<port> or http://localhost:<port>".into());
        }
        let b = base.trim_end_matches('/');
        Ok(Self {
            auth: format!("{b}/o/oauth2/v2/auth"), token: format!("{b}/token"), revoke: format!("{b}/revoke"), channels: format!("{b}/youtube/v3/channels"),
            videos: format!("{b}/youtube/v3/videos"), upload: format!("{b}/upload/youtube/v3/videos"), allow_http: true,
        })
    }
}

static ENDPOINTS: Mutex<Option<Endpoints>> = Mutex::new(None);

#[cfg(test)]
pub fn set_endpoints(e: Option<Endpoints>) {
    *ENDPOINTS.lock().unwrap_or_else(|x| x.into_inner()) = e;
}

/// Google's real endpoints, unless the daemon was started with
/// `PUSHER_YOUTUBE_TEST_BASE` pointing at a loopback stand-in.
pub fn endpoints() -> Endpoints {
    if let Some(e) = ENDPOINTS.lock().unwrap_or_else(|x| x.into_inner()).clone() {
        return e;
    }
    match std::env::var("PUSHER_YOUTUBE_TEST_BASE") {
        Ok(base) => Endpoints::local(&base).unwrap_or_else(|e| {
            eprintln!("pusherd: ignoring PUSHER_YOUTUBE_TEST_BASE: {e}");
            Endpoints::google()
        }),
        Err(_) => Endpoints::google(),
    }
}

// ----------------------------------------------------------------- http --

fn transport(e: String) -> CallErr {
    CallErr::Transport(format!("Could not reach YouTube: {e}"))
}

fn send(req: &Request<'_>) -> Result<http::Response, CallErr> {
    let r = http::send(req).map_err(transport)?;
    if r.status >= 500 {
        return Err(CallErr::Transport(format!("YouTube answered HTTP {}", r.status)));
    }
    Ok(r)
}

fn text(e: &CallErr) -> String {
    e.text(yt::explain_error)
}

fn api<T>(r: Result<T, SocialError>) -> Result<T, CallErr> {
    r.map_err(CallErr::Api)
}

fn exchange_code(ep: &Endpoints, key: &str, secret: &str, code: &str, redirect: &str, verifier: &str) -> Result<yt::Tokens, CallErr> {
    let form = [("client_id", key), ("client_secret", secret), ("code", code), ("code_verifier", verifier), ("redirect_uri", redirect), ("grant_type", "authorization_code")];
    let r = send(&Request::new("POST", &ep.token, ep.allow_http).body(Body::Form(&form)))?;
    api(yt::parse_tokens(&r.body))
}

fn refresh_tokens(ep: &Endpoints, key: &str, secret: &str, refresh: &str) -> Result<yt::Tokens, CallErr> {
    let form = [("client_id", key), ("client_secret", secret), ("refresh_token", refresh), ("grant_type", "refresh_token")];
    let r = send(&Request::new("POST", &ep.token, ep.allow_http).body(Body::Form(&form)))?;
    api(yt::parse_tokens(&r.body))
}

fn fetch_channel(ep: &Endpoints, access: &str) -> Result<Profile, CallErr> {
    let url = with_query(&ep.channels, &[("part", "snippet,statistics"), ("mine", "true")]);
    let r = send(&Request::new("GET", &url, ep.allow_http).bearer(access))?;
    api(yt::parse_channel(&r.body))
}

fn revoke(ep: &Endpoints, token: &str) -> Result<(), CallErr> {
    let r = send(&Request::new("POST", &ep.revoke, ep.allow_http).body(Body::Form(&[("token", token)])))?;
    // An empty body or `{}` is success; an error body is not.
    match serde_json::from_str::<Value>(r.body.trim()) {
        Ok(v) if v.get("error").is_some() => Err(CallErr::Transport(v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("error").to_owned())),
        _ => Ok(()),
    }
}

fn stored_from(t: &yt::Tokens, refresh: &str, open_id: &str, now: i64) -> Stored {
    Stored { access_token: t.access_token.clone(), refresh_token: refresh.to_owned(), open_id: open_id.to_owned(), scope: t.scope.clone(), access_expires_at: now + t.expires_in, refresh_expires_at: now + REFRESH_FOREVER_SECS }
}

// ---------------------------------------------------------------- linking --

fn link_thread(store: Shared, id: i64, listener: TcpListener, redirect: String, state: String, verifier: String, key: String, secret: String, ep: Endpoints, cancel: Arc<AtomicBool>) {
    let deadline = Instant::now() + tiktok::LINK_WINDOW;
    let mut strays = 0;
    let callback = loop {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        if Instant::now() >= deadline {
            tiktok::set_status(id, &cancel, LinkStatus::Failed("Timed out waiting for Google. Start the link again.".into()));
            return;
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let Some(head) = tiktok::read_head(&mut stream) else { continue };
                match tt::parse_callback(&head) {
                    Err(_) => {
                        let _ = stream.write_all(&tiktok::page("404 Not Found", "Not found", "This address only receives Google's reply."));
                    }
                    Ok(cb) if !cb.state.as_deref().is_some_and(|s| tiktok::same(s, &state)) => {
                        strays += 1;
                        let _ = stream.write_all(&tiktok::page("400 Bad Request", "Not accepted", "This request does not match the link Pusher started."));
                        if strays >= 5 {
                            tiktok::set_status(id, &cancel, LinkStatus::Failed("Too many requests that did not match; the link was stopped for safety.".into()));
                            return;
                        }
                    }
                    Ok(cb) => {
                        let _ = stream.write_all(&tiktok::page("200 OK", "Back to Pusher", "Pusher is finishing the link. You can close this tab."));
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
        tiktok::set_status(id, &cancel, LinkStatus::Failed(format!("Google did not authorize the account: {why}")));
        return;
    }
    let Some(code) = callback.code else {
        tiktok::set_status(id, &cancel, LinkStatus::Failed("Google's reply had no authorization code.".into()));
        return;
    };
    tiktok::set_status(id, &cancel, LinkStatus::Exchanging);
    match finish(&store, id, &ep, &key, &secret, &code, &redirect, &verifier) {
        Ok(()) => tiktok::set_status(id, &cancel, LinkStatus::Linked),
        Err(why) => tiktok::set_status(id, &cancel, LinkStatus::Failed(why)),
    }
}

#[allow(clippy::too_many_arguments)]
fn finish(store: &Shared, id: i64, ep: &Endpoints, key: &str, secret: &str, code: &str, redirect: &str, verifier: &str) -> Result<(), String> {
    let now = crate::scheduler::unix_now();
    let tokens = exchange_code(ep, key, secret, code, redirect, verifier).map_err(|e| text(&e))?;
    let Some(refresh) = tokens.refresh_token.clone() else {
        let _ = revoke(ep, &tokens.access_token);
        return Err("Google did not return a refresh token, so Pusher could not keep the account linked. Remove Pusher at myaccount.google.com/permissions and link again.".into());
    };
    let profile = match fetch_channel(ep, &tokens.access_token) {
        Ok(p) => p,
        Err(e) => {
            let _ = revoke(ep, &refresh);
            return Err(format!("Linked with Google, but the YouTube channel could not be read: {}", text(&e)));
        }
    };
    // One channel, one account here: otherwise two rows would fight over one grant.
    if let Some(other) = lock(store).account_with_open_id_on("youtube", &profile.open_id).map_err(|e| e.to_string())?.filter(|a| a.id != id) {
        let _ = revoke(ep, &refresh);
        return Err(format!("That YouTube channel is already linked as {}. Unlink it there first.", other.handle));
    }
    tiktok::save_tokens(id, &stored_from(&tokens, &refresh, &profile.open_id, now))?;
    note_error(id, None);
    lock(store).set_linked(id, &profile, &tokens.scope, now)
}

// --------------------------------------------------------------- publish --

fn upload_failure(r: &http::Response, what: &str) -> (String, bool) {
    match yt::parse_uploaded(&r.body) {
        Err(e) if e.code != "malformed" => (text(&CallErr::Api(e.clone())), false),
        _ => (format!("YouTube's {what} answered HTTP {}.", r.status), r.status >= 500 || r.status == 429),
    }
}

enum Landed {
    Yes(String),
    No,
    Unknown,
}

/// Ask an upload session whether it has the whole file (an empty PUT with
/// `Content-Range: bytes */SIZE`): it repeats its final answer, or says 308.
fn landed(session: &str, size: u64, allow_http: bool) -> Landed {
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(crate::publish::POLL_MS.load(Ordering::Relaxed)));
        match send(&Request::new("PUT", session, allow_http).header("Content-Length", "0").header("Content-Range", format!("bytes */{size}"))) {
            Ok(r) if r.status == 200 || r.status == 201 => return yt::parse_uploaded(&r.body).map_or(Landed::Unknown, Landed::Yes),
            Ok(r) if r.status == 308 => return Landed::No,
            // A refused question says nothing about the file.
            Ok(_) | Err(_) => {}
        }
    }
    Landed::Unknown
}

fn run(job: PublishJob) {
    let PublishJob { store, id, account_id, file, title, opts, .. } = job;
    let fail = |m: &str, retry: bool| crate::publish::fail(&store, id, m, retry);
    let set = |status: &str, reference: Option<&str>| {
        let _ = lock(&store).set_publish(id, status, reference, None, false, crate::scheduler::unix_now());
    };
    let stored = match ensure_access(&store, account_id, crate::scheduler::unix_now()) {
        Ok(s) => s,
        Err(e) => return fail(&e, true),
    };
    if !crate::net::scope_has(&stored.scope, yt::UPLOAD) {
        return fail("This account was linked without permission to upload videos. Unlink it and link it again, allowing every permission.", false);
    }
    let size = match crate::net::expected_file_size(&file) {
        Ok(s) => s,
        Err(e) => return fail(&e, false),
    };
    let ep = endpoints();
    // 1. Open the resumable upload session with the video's metadata.
    let url = with_query(&ep.upload, &[("uploadType", "resumable"), ("part", "snippet,status")]);
    let meta = yt::upload_metadata(&title, &opts.caption, &opts.privacy_level, opts.ai_label);
    let open = send(&Request::new("POST", &url, ep.allow_http).bearer(&stored.access_token).header("X-Upload-Content-Length", size.to_string()).header("X-Upload-Content-Type", "video/mp4").body(Body::Json(&meta)));
    let session = match open {
        Ok(r) if r.status == 200 => match r.header("location") {
            Some(l) if trusted_url(l, &[".googleapis.com"], ep.allow_http) => l.to_owned(),
            Some(_) => return fail("YouTube returned an upload address Pusher does not trust, so the video was not sent.", false),
            None => return fail("YouTube did not open an upload session.", true),
        },
        Ok(r) => {
            let (m, retry) = upload_failure(&r, "upload service");
            if r.status == 401 {
                let _ = lock(&store).set_auth_state(account_id, "needs_relink");
            }
            return fail(&m, retry);
        }
        Err(e) => return fail(&text(&e), e.transient()),
    };
    set("uploading", None);
    // 2. Send the whole file to the session.
    let sent = send(&Request::new("PUT", &session, ep.allow_http).header("Content-Type", "video/mp4").body(Body::File(&file)).max_time(3600));
    let video = match sent {
        Ok(r) if r.status == 200 || r.status == 201 => match yt::parse_uploaded(&r.body) {
            Ok(v) => v,
            Err(e) => return fail(&text(&CallErr::Api(e)), false),
        },
        Ok(r) => {
            let (m, retry) = upload_failure(&r, "upload server");
            return fail(&m, retry);
        }
        // The answer was lost, not necessarily the video: the session knows.
        Err(e) => match landed(&session, size, ep.allow_http) {
            Landed::Yes(v) => v,
            Landed::No => return fail(&format!("The upload did not finish. {}", text(&e)), true),
            Landed::Unknown => return fail(&format!("The connection to YouTube was lost at the end of the upload, so the video may have arrived. Check YouTube Studio before publishing it again. {}", text(&e)), false),
        },
    };
    set("processing", Some(&video));
    // 3. Follow YouTube's processing until it is decided.
    let attempt = lock(&store).get_publish(id);
    if let Ok(Some(p)) = attempt {
        follow(&store, &p);
    }
}

pub(crate) fn follow(store: &Shared, p: &crate::store::Publish) {
    let Some(video) = p.publish_id.clone() else { return };
    let (id, slot_id, account_id) = (p.id, p.slot_id, p.account_id);
    crate::net::follow_once(id, || {
        for _ in 0..MAX_POLLS {
            std::thread::sleep(Duration::from_millis(crate::publish::POLL_MS.load(Ordering::Relaxed)));
            let now = crate::scheduler::unix_now();
            let Ok(stored) = ensure_access(store, account_id, now) else { continue };
            let ep = endpoints();
            let url = with_query(&ep.videos, &[("part", "status,processingDetails"), ("id", &video)]);
            let state = send(&Request::new("GET", &url, ep.allow_http).bearer(&stored.access_token)).and_then(|r| api(yt::parse_video_state(&r.body)));
            match state {
                Ok(yt::VideoState::Processed) => {
                    let key = lock(store).post_key("youtube", &video);
                    crate::net::complete(store, id, slot_id, "YouTube", &video, key.as_ref().map(std::slice::from_ref).unwrap_or(&[]), now);
                    return;
                }
                Ok(yt::VideoState::Failed(why)) => return crate::publish::fail(store, id, &why, false),
                Ok(yt::VideoState::Gone) => return crate::publish::fail(store, id, "YouTube no longer has this video. It was deleted or rejected.", false),
                Ok(yt::VideoState::Processing) => {}
                Err(e) if e.transient() || e.relink() => {}
                Err(e) => return crate::publish::fail(store, id, &text(&e), false),
            }
        }
        let _ = lock(store).set_publish(id, "processing", None, Some("YouTube is still processing the video. Pusher keeps checking."), false, crate::scheduler::unix_now());
    });
}

// --------------------------------------------------------------- tokens --

/// A usable access token for `id`, renewed first when it is about to expire.
pub fn ensure_access(store: &Shared, id: i64, now: i64) -> Result<Stored, String> {
    let creds = credentials(id)?;
    let stored = tiktok::load_tokens(id).ok_or("This account has no saved tokens. Link it again.")?;
    if stored.access_expires_at - now > RENEW_BEFORE_SECS {
        return Ok(stored);
    }
    let ep = endpoints();
    match refresh_tokens(&ep, &creds.key, &creds.secret, &stored.refresh_token) {
        Ok(t) => {
            let refresh = t.refresh_token.clone().unwrap_or_else(|| stored.refresh_token.clone());
            let scope = if t.scope.is_empty() { stored.scope.clone() } else { t.scope.clone() };
            let fresh = stored_from(&yt::Tokens { scope, ..t }, &refresh, &stored.open_id, now);
            tiktok::save_tokens(id, &fresh).map_err(|e| format!("Renewed, but could not save the new tokens: {e}"))?;
            note_error(id, None);
            Ok(fresh)
        }
        Err(e) => {
            if e.relink() {
                let _ = lock(store).set_auth_state(id, "needs_relink");
            }
            let why = text(&e);
            note_error(id, Some(why.clone()));
            Err(why)
        }
    }
}

// --------------------------------------------------------------- Network --

pub struct YouTube;
pub static YOUTUBE: YouTube = YouTube;

impl Network for YouTube {
    fn id(&self) -> &'static str {
        "youtube"
    }
    fn label(&self) -> &'static str {
        "YouTube"
    }
    fn link_mode(&self) -> &'static str {
        "loopback"
    }
    fn publish_scope(&self) -> &'static str {
        yt::UPLOAD
    }
    fn measure_scope(&self) -> &'static str {
        yt::READONLY
    }
    fn prerequisites(&self) -> Vec<&'static str> {
        vec![
            "A Google account with a YouTube channel.",
            "A Google Cloud project with the YouTube Data API v3 enabled.",
            "An OAuth client ID of type “Desktop app” in that project (APIs & Services → Credentials), and the OAuth consent screen filled in with your Google account as a test user.",
            "Enter the client ID as the client key and the client secret for this account. Pusher uses a loopback address; Desktop clients need no redirect URI registered.",
        ]
    }
    fn limits(&self) -> Vec<&'static str> {
        vec![
            "Videos uploaded through an API project that Google has not audited are locked private until the project passes YouTube's API compliance audit.",
            "The default quota is 10,000 units a day and one upload costs 1,600 (about six uploads a day).",
            "While the consent screen is in “Testing”, Google ends the authorization after 7 days and the account must be linked again.",
        ]
    }
    fn keys_hint(&self) -> &'static str {
        "Save the client ID and client secret of a Google Cloud “Desktop app” OAuth client with the YouTube Data API v3 enabled."
    }
    fn access_due(&self, t: &Stored, now: i64) -> bool {
        t.access_expires_at - now <= RENEW_BEFORE_SECS
    }

    fn link_start(&self, store: &Shared, id: i64, scopes: Option<Vec<String>>, now: i64) -> Result<Value, String> {
        if scopes.is_some() {
            return Err("YouTube's permissions are fixed (upload and read-only); do not send scopes.".into());
        }
        let account = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
        if account.auth_state == "linked" {
            return Err(format!("{} is already linked. Unlink it first to link a different YouTube channel.", account.handle));
        }
        let creds = credentials(id).map_err(|_| "Save this account's Google OAuth client ID and client secret first.".to_string())?;
        let ep = endpoints();
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("cannot listen on the loopback address: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let redirect = format!("http://127.0.0.1:{port}/callback/");
        let state = tt::hex(&tiktok::random_bytes(32)?);
        let verifier = tiktok::new_verifier()?;
        let url = yt::authorize_url(&ep.auth, &creds.key, &redirect, &state, &pkce_challenge(&verifier));
        let cancel = tiktok::open_session(id, &url, now);
        let store = store.clone();
        let (key, secret, cancel2, redirect2) = (creds.key, creds.secret, cancel, redirect.clone());
        std::thread::spawn(move || link_thread(store, id, listener, redirect2, state, verifier, key, secret, ep, cancel2));
        Ok(json!({"url": url, "mode": "loopback", "redirect_uri": redirect, "register_redirect": null, "scope": format!("{},{}", yt::UPLOAD, yt::READONLY), "seconds": tiktok::LINK_WINDOW.as_secs()}))
    }

    fn link_finish(&self, _store: &Shared, _id: i64, _url: &str, _now: i64) -> Result<Value, String> {
        Err("YouTube finishes linking by itself once you approve in the browser; there is nothing to paste. Follow it with account.link_status.".into())
    }

    fn unlink(&self, store: &Shared, id: i64) -> Result<Option<String>, String> {
        tiktok::link_cancel(id);
        let mut warning = None;
        if let Some(t) = tiktok::load_tokens(id) {
            if let Err(e) = revoke(&endpoints(), &t.refresh_token) {
                warning = Some(format!("Unlinked here, but Google could not be told ({}). You can remove Pusher at myaccount.google.com/permissions.", text(&e)));
            }
        }
        tiktok::delete_tokens(id);
        note_error(id, None);
        lock(store).set_unlinked(id)?;
        Ok(warning)
    }

    fn refresh_profile(&self, store: &Shared, id: i64, now: i64) -> Result<(), String> {
        let stored = ensure_access(store, id, now)?;
        match fetch_channel(&endpoints(), &stored.access_token) {
            Ok(p) => {
                {
                    let s = lock(store);
                    s.set_profile(id, &p, now)?;
                    s.add_account_snapshot(id, now, &p).map_err(|e| e.to_string())?;
                }
                note_error(id, None);
                Ok(())
            }
            Err(e) => {
                if e.relink() {
                    let _ = lock(store).set_auth_state(id, "needs_relink");
                }
                let why = text(&e);
                note_error(id, Some(why.clone()));
                Err(why)
            }
        }
    }

    fn run_publish(&self, job: PublishJob) {
        run(job);
    }

    fn follow(&self, store: &Shared, p: &crate::store::Publish) {
        follow(store, p);
    }

    fn measure(&self, store: &Shared, account: i64, posts: &[i64], now: i64) -> (usize, Option<String>) {
        let stored = match ensure_access(store, account, now) {
            Ok(s) => s,
            Err(e) => return (0, Some(e)),
        };
        let ep = endpoints();
        let mut count = 0;
        let keyed: Vec<(i64, String)> = {
            let s = lock(store);
            posts.iter().filter_map(|k| s.post_external(*k).map(|e| (*k, e))).collect()
        };
        for chunk in keyed.chunks(yt::MAX_VIDEO_IDS) {
            let ids = chunk.iter().map(|(_, e)| e.as_str()).collect::<Vec<_>>().join(",");
            let url = with_query(&ep.videos, &[("part", "statistics"), ("id", &ids)]);
            let stats = send(&Request::new("GET", &url, ep.allow_http).bearer(&stored.access_token)).and_then(|r| api(yt::parse_video_stats(&r.body)));
            match stats {
                Ok(videos) => {
                    let s = lock(store);
                    for v in videos {
                        // Only what was asked for, only once per video.
                        if let Some((key, _)) = chunk.iter().find(|(_, e)| *e == v.id) {
                            if s.add_video_snapshot(*key, now, v.views, v.likes, v.comments, 0).is_ok() {
                                count += 1;
                            }
                        }
                    }
                }
                Err(e) => {
                    if e.relink() {
                        let _ = lock(store).set_auth_state(account, "needs_relink");
                    }
                    return (count, Some(text(&e)));
                }
            }
        }
        (count, None)
    }
}
