//! Instagram through the Instagram API with Instagram Login: OAuth where the
//! owner pastes the final redirected address back (Meta only accepts a
//! registered HTTPS redirect, so Pusher cannot listen for it), a long-lived
//! token renewed before it ends, the professional account's profile,
//! publishing a Reel from a public `video_url` (Instagram Login has no local
//! upload: the daemon serves the file for the length of the publish, see
//! `media_server`), and its insights.
//!
//! Verified only against local stand-in servers until the owner creates a
//! Meta app. Tokens are stored like TikTok's (private file, never returned to
//! a client); every request travels on curl's stdin.

use crate::http::{self, Body, Request};
use crate::net::{CallErr, Network, PublishJob};
use crate::store::Store;
use crate::tiktok::{self, LinkStatus, Stored, credentials, lock, note_error};
use pusher_core::instagram as ig;
use pusher_core::oauth::{SocialError, with_query};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Shared = Arc<Mutex<Store>>;

const MAX_POLLS: u32 = 120;

// ------------------------------------------------------------ endpoints --

#[derive(Debug, Clone)]
pub struct Endpoints {
    pub auth: String,
    pub token: String,
    pub exchange: String,
    pub refresh: String,
    pub graph: String,
    pub allow_http: bool,
}

impl Endpoints {
    pub fn instagram() -> Self {
        Self { auth: ig::AUTH_URL.into(), token: ig::TOKEN_URL.into(), exchange: ig::EXCHANGE_URL.into(), refresh: ig::REFRESH_URL.into(), graph: ig::GRAPH_URL.into(), allow_http: false }
    }

    /// A stand-in server for tests, which must be on this machine.
    pub fn local(base: &str) -> Result<Self, String> {
        let ok = ["http://127.0.0.1:", "http://localhost:"].iter().any(|p| base.starts_with(p)) && !base.contains('@');
        if !ok {
            return Err("a test endpoint must be http://127.0.0.1:<port> or http://localhost:<port>".into());
        }
        let b = base.trim_end_matches('/');
        Ok(Self {
            auth: format!("{b}/oauth/authorize"), token: format!("{b}/oauth/access_token"), exchange: format!("{b}/access_token"), refresh: format!("{b}/refresh_access_token"),
            graph: format!("{b}/{}", ig::GRAPH_VERSION), allow_http: true,
        })
    }
}

static ENDPOINTS: Mutex<Option<Endpoints>> = Mutex::new(None);

#[cfg(test)]
pub fn set_endpoints(e: Option<Endpoints>) {
    *ENDPOINTS.lock().unwrap_or_else(|x| x.into_inner()) = e;
}

/// Instagram's real endpoints, unless the daemon was started with
/// `PUSHER_INSTAGRAM_TEST_BASE` pointing at a loopback stand-in.
pub fn endpoints() -> Endpoints {
    if let Some(e) = ENDPOINTS.lock().unwrap_or_else(|x| x.into_inner()).clone() {
        return e;
    }
    match std::env::var("PUSHER_INSTAGRAM_TEST_BASE") {
        Ok(base) => Endpoints::local(&base).unwrap_or_else(|e| {
            eprintln!("pusherd: ignoring PUSHER_INSTAGRAM_TEST_BASE: {e}");
            Endpoints::instagram()
        }),
        Err(_) => Endpoints::instagram(),
    }
}

// ----------------------------------------------------------------- http --

fn send(req: &Request<'_>) -> Result<http::Response, CallErr> {
    let r = http::send(req).map_err(|e| CallErr::Transport(format!("Could not reach Instagram: {e}")))?;
    if r.status >= 500 {
        return Err(CallErr::Transport(format!("Instagram answered HTTP {}", r.status)));
    }
    Ok(r)
}

fn text(e: &CallErr) -> String {
    e.text(ig::explain_error)
}

fn api<T>(r: Result<T, SocialError>) -> Result<T, CallErr> {
    r.map_err(CallErr::Api)
}

fn fetch_profile(ep: &Endpoints, access: &str, fallback_id: &str) -> Result<ig::IgProfile, CallErr> {
    let url = with_query(&format!("{}/me", ep.graph), &[("fields", ig::profile_fields())]);
    let r = send(&Request::new("GET", &url, ep.allow_http).bearer(access))?;
    api(ig::parse_profile(&r.body, fallback_id))
}

// ------------------------------------------------------ config & pending --

struct Config {
    key: String,
    secret: String,
    redirect: String,
}

fn config(id: i64) -> Result<Config, String> {
    let c = credentials(id).map_err(|_| "Save this account's Instagram app ID and app secret first.".to_string())?;
    let redirect = crate::net::oauth_config(id).and_then(|v| v.get("redirect_uri").and_then(Value::as_str).map(str::to_owned)).filter(|s| !s.is_empty());
    let redirect = redirect.ok_or("Save the redirect URI you registered in your Meta app (account.set_oauth with redirect_uri) first.")?;
    Ok(Config { key: c.key, secret: c.secret, redirect })
}

/// The `state` of each link waiting for its pasted address.
static PENDING: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);

fn pending<R>(f: impl FnOnce(&mut HashMap<i64, String>) -> R) -> R {
    f(PENDING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

fn extra_file(id: i64) -> Result<std::path::PathBuf, String> {
    Ok(crate::flow::oauth_file(id)?.with_file_name(format!("{id}.account.json")))
}

fn account_type(id: i64) -> Option<String> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(extra_file(id).ok()?).ok()?).ok()?;
    v.get("account_type").and_then(Value::as_str).map(str::to_owned)
}

fn stored_from(access: &str, expires_in: i64, user_id: &str, scope: &str, now: i64) -> Stored {
    // No refresh token exists: the long-lived token itself is renewed, until it ends.
    Stored { access_token: access.to_owned(), refresh_token: String::new(), open_id: user_id.to_owned(), scope: scope.to_owned(), access_expires_at: now + expires_in, refresh_expires_at: now + expires_in }
}

// --------------------------------------------------------------- linking --

fn finish(store: &Shared, id: i64, cfg: &Config, code: &str, now: i64) -> Result<(), String> {
    let ep = endpoints();
    let form = [("client_id", cfg.key.as_str()), ("client_secret", cfg.secret.as_str()), ("grant_type", "authorization_code"), ("redirect_uri", cfg.redirect.as_str()), ("code", code)];
    let short = send(&Request::new("POST", &ep.token, ep.allow_http).body(Body::Form(&form))).and_then(|r| api(ig::parse_short_token(&r.body))).map_err(|e| text(&e))?;
    let url = with_query(&ep.exchange, &[("grant_type", "ig_exchange_token"), ("client_secret", &cfg.secret), ("access_token", &short.access_token)]);
    let (long, expires_in) = send(&Request::new("GET", &url, ep.allow_http)).and_then(|r| api(ig::parse_long_token(&r.body))).map_err(|e| text(&e))?;
    let profile = fetch_profile(&ep, &long, &short.user_id).map_err(|e| format!("Linked with Instagram, but the account could not be read: {}", text(&e)))?;
    // One Instagram account, one account here: otherwise two rows would fight over one grant.
    if let Some(other) = lock(store).account_with_open_id_on("instagram", &profile.profile.open_id).map_err(|e| e.to_string())?.filter(|a| a.id != id) {
        return Err(format!("That Instagram account is already linked as {}. Unlink it there first.", other.handle));
    }
    let scopes = if short.permissions.is_empty() { ig::SCOPES.join(",") } else { short.permissions.join(",") };
    crate::flow::write_private(&extra_file(id)?, &json!({"account_type": profile.account_type}).to_string())?;
    tiktok::save_tokens(id, &stored_from(&long, expires_in, &profile.profile.open_id, &scopes, now))?;
    note_error(id, None);
    lock(store).set_linked(id, &profile.profile, &scopes, now)
}

// --------------------------------------------------------------- tokens --

/// A usable access token for `id`. A long-lived token is renewed when it has
/// a week left; one that already ended cannot be, and the owner links again.
pub fn ensure_access(store: &Shared, id: i64, now: i64) -> Result<Stored, String> {
    let stored = tiktok::load_tokens(id).ok_or("This account has no saved tokens. Link it again.")?;
    if stored.access_expires_at <= now {
        let _ = lock(store).set_auth_state(id, "needs_relink");
        return Err("Instagram's authorization for this account expired. Link it again.".into());
    }
    if stored.access_expires_at - now > ig::RENEW_BEFORE_SECS {
        return Ok(stored);
    }
    let ep = endpoints();
    let url = with_query(&ep.refresh, &[("grant_type", "ig_refresh_token"), ("access_token", &stored.access_token)]);
    match send(&Request::new("GET", &url, ep.allow_http)).and_then(|r| api(ig::parse_long_token(&r.body))) {
        Ok((token, expires_in)) => {
            let fresh = stored_from(&token, expires_in, &stored.open_id, &stored.scope, now);
            tiktok::save_tokens(id, &fresh).map_err(|e| format!("Renewed, but could not save the new token: {e}"))?;
            note_error(id, None);
            Ok(fresh)
        }
        Err(e) => {
            // A renewal Instagram refuses today (the token is under 24 hours old, say) is not fatal while the token still works.
            if e.relink() {
                let _ = lock(store).set_auth_state(id, "needs_relink");
                let why = text(&e);
                note_error(id, Some(why.clone()));
                return Err(why);
            }
            note_error(id, Some(format!("The token could not be renewed yet: {}", text(&e))));
            Ok(stored)
        }
    }
}

// -------------------------------------------------------------- publish --

/// Where Instagram will download the video from.
enum Source {
    /// The owner's own https address (tunnel or host) forwarding to this local port.
    Own { base: String, port: u16 },
    /// A `cloudflared` quick tunnel started for the publish.
    Tunnel(std::path::PathBuf),
}

const NO_PUBLIC_URL: &str = "Instagram has to download the video from a public https address, and Pusher has none for this account. Install cloudflared (Pusher then opens a free temporary tunnel for each publish), or save a public base URL for this account (account.set_oauth with public_base_url and public_port) that your own tunnel or host forwards to this computer.";

fn public_source(id: i64) -> Result<Source, String> {
    let c = crate::net::oauth_config(id).unwrap_or(Value::Null);
    let base = c.get("public_base_url").and_then(Value::as_str).filter(|s| !s.is_empty());
    let port = c.get("public_port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    match (base, port) {
        (Some(base), Some(port)) => Ok(Source::Own { base: base.trim_end_matches('/').to_owned(), port }),
        (Some(_), None) => Err("The public base URL needs its public_port: the local port your tunnel or host forwards to. Save both.".into()),
        _ => crate::media_server::find_cloudflared().map(Source::Tunnel).ok_or_else(|| NO_PUBLIC_URL.to_owned()),
    }
}

fn run(job: PublishJob) {
    let PublishJob { store, id, account_id, file, opts, .. } = job;
    let fail = |m: &str, retry: bool| crate::publish::fail(&store, id, m, retry);
    let stored = match ensure_access(&store, account_id, crate::scheduler::unix_now()) {
        Ok(s) => s,
        Err(e) => return fail(&e, true),
    };
    if !crate::net::scope_has(&stored.scope, ig::PUBLISH) {
        return fail("This account was linked without permission to publish. Unlink it and link it again, allowing every permission.", false);
    }
    if account_type(account_id).is_some_and(|t| !ig::professional(&t)) {
        return fail("Only Instagram Business or Creator accounts can publish through the API. Switch the account to a professional one in the Instagram app, then link it again.", false);
    }
    if let Err(e) = crate::net::expected_file_size(&file) {
        return fail(&e, false);
    }
    // 1. Serve the file, and find the public address Instagram will fetch it from. Both live until this function ends,
    //    that is, until Instagram is done with the video (or the wait ran out).
    let source = match public_source(account_id) {
        Ok(s) => s,
        Err(e) => return fail(&e, false),
    };
    let local_port = match &source {
        Source::Own { port, .. } => *port,
        Source::Tunnel(_) => 0,
    };
    let served = match crate::media_server::Served::start(&file, local_port) {
        Ok(s) => s,
        Err(e) => return fail(&e, false),
    };
    let _tunnel;
    let public = match source {
        Source::Own { base, .. } => base,
        Source::Tunnel(bin) => match crate::media_server::Tunnel::start(&bin, served.port(), Duration::from_secs(30)) {
            Ok(t) => {
                let url = t.url.clone();
                _tunnel = t;
                url
            }
            Err(e) => return fail(&format!("{e} Check that cloudflared works, or save a public base URL for this account."), true),
        },
    };
    let video_url = format!("{public}{}", served.path());
    // 2. A Reel container that points at it.
    let ep = endpoints();
    let url = format!("{}/{}/media", ep.graph, stored.open_id);
    let form = [("media_type", "REELS"), ("video_url", video_url.as_str()), ("caption", opts.caption.as_str()), ("share_to_feed", "true")];
    let container = match send(&Request::new("POST", &url, ep.allow_http).bearer(&stored.access_token).body(Body::Form(&form))).and_then(|r| api(ig::parse_container_id(&r.body))) {
        Ok(c) => c,
        Err(e) => {
            if e.relink() {
                let _ = lock(&store).set_auth_state(account_id, "needs_relink");
            }
            return fail(&text(&e), e.transient());
        }
    };
    let _ = lock(&store).set_publish(id, "processing", Some(&container), None, false, crate::scheduler::unix_now());
    // 3. Instagram downloads and processes it; wait for that, then publish. Only then is the file no longer served.
    let attempt = lock(&store).get_publish(id);
    if let Ok(Some(p)) = attempt {
        follow(&store, &p);
    }
    drop(served);
}

const PUBLISH_TRIES: u32 = 3;

pub(crate) fn follow(store: &Shared, p: &crate::store::Publish) {
    let Some(container) = p.publish_id.clone() else { return };
    let (id, slot_id, account_id) = (p.id, p.slot_id, p.account_id);
    // A publish whose answer was lost may have worked: the container says so on the next round.
    let mut unsure: Option<(String, u32)> = None;
    crate::net::follow_once(id, || {
        for _ in 0..MAX_POLLS {
            std::thread::sleep(Duration::from_millis(crate::publish::POLL_MS.load(Ordering::Relaxed)));
            let now = crate::scheduler::unix_now();
            let Ok(stored) = ensure_access(store, account_id, now) else { continue };
            let ep = endpoints();
            let url = with_query(&format!("{}/{container}", ep.graph), &[("fields", "status_code,status")]);
            let state = send(&Request::new("GET", &url, ep.allow_http).bearer(&stored.access_token)).and_then(|r| api(ig::parse_container_state(&r.body)));
            match state {
                Ok(ig::ContainerState::Finished) => {
                    if let Some((why, PUBLISH_TRIES)) = &unsure {
                        return crate::publish::fail(store, id, &format!("The video was processed, but publishing it failed: {why}"), true);
                    }
                    let form = [("creation_id", container.as_str())];
                    let publish_url = format!("{}/{}/media_publish", ep.graph, stored.open_id);
                    let published = send(&Request::new("POST", &publish_url, ep.allow_http).bearer(&stored.access_token).body(Body::Form(&form))).and_then(|r| api(ig::parse_published(&r.body)));
                    match published {
                        Ok(media) => {
                            let key = lock(store).post_key("instagram", &media);
                            crate::net::complete(store, id, slot_id, "Instagram", &media, key.as_ref().map(std::slice::from_ref).unwrap_or(&[]), now);
                        }
                        // Codes 1 and 2 are Meta's own temporary failures.
                        Err(e) if e.transient() || matches!(&e, CallErr::Api(a) if a.code == "1" || a.code == "2") => {
                            unsure = Some((text(&e), unsure.map_or(1, |(_, n)| n + 1)));
                            continue;
                        }
                        Err(e) => crate::publish::fail(store, id, &format!("The video was processed, but publishing it failed: {}", text(&e)), e.transient()),
                    }
                    return;
                }
                // Published already (before a restart cut the follow short): done, without a media id to measure.
                Ok(ig::ContainerState::Published) => return crate::net::complete(store, id, slot_id, "Instagram", &container, &[], now),
                Ok(ig::ContainerState::Failed(why, retry)) => return crate::publish::fail(store, id, &why, retry),
                Ok(ig::ContainerState::InProgress) => {}
                Err(e) if e.transient() || e.relink() => {}
                Err(e) => return crate::publish::fail(store, id, &text(&e), false),
            }
        }
        let _ = lock(store).set_publish(id, "processing", None, Some("Instagram is still processing the video. Pusher keeps checking."), false, crate::scheduler::unix_now());
    });
}

// -------------------------------------------------------------- Network --

pub struct Instagram;
pub static INSTAGRAM: Instagram = Instagram;

impl Network for Instagram {
    fn id(&self) -> &'static str {
        "instagram"
    }
    fn label(&self) -> &'static str {
        "Instagram"
    }
    fn link_mode(&self) -> &'static str {
        "paste_url"
    }
    fn publish_scope(&self) -> &'static str {
        ig::PUBLISH
    }
    fn measure_scope(&self) -> &'static str {
        ig::INSIGHTS
    }
    fn prerequisites(&self) -> Vec<&'static str> {
        vec![
            "An Instagram Business or Creator account (a personal account cannot publish through the API).",
            "A Meta developer app (developers.facebook.com) with the “Instagram API with Instagram Login” product added.",
            "Your Instagram account added to that app as an Instagram tester (or the app live), with the instagram_business_basic, instagram_business_content_publish and instagram_business_manage_insights permissions.",
            "A way for Instagram to download each video: install cloudflared (Pusher opens a free temporary tunnel per publish), or give the account a public https base URL and port that your own tunnel or host forwards to this computer. Nothing is uploaded to Facebook.",
            "A valid HTTPS redirect URI registered in the app's Instagram login settings. Any page you control works; Pusher only needs you to paste the address the browser ends on.",
            "Enter the Instagram app ID as the client key, the Instagram app secret, and that redirect URI for this account.",
        ]
    }
    fn limits(&self) -> Vec<&'static str> {
        vec![
            "Until Meta approves the app (App Review), only accounts with a role on the app can be linked.",
            "Instagram allows 100 API-published posts per account per 24 hours. Published Reels are always public.",
            "The access token lasts 60 days; Pusher renews it when a week is left. If it ends first, link the account again.",
        ]
    }
    fn keys_hint(&self) -> &'static str {
        "Save the Instagram app ID and app secret of your Meta app (Instagram API with Instagram Login), and the HTTPS redirect URI registered in it."
    }

    fn config_missing(&self, config: &Value) -> Vec<(&'static str, String)> {
        match config.get("redirect_uri").and_then(Value::as_str) {
            Some(r) if !r.is_empty() => Vec::new(),
            _ => vec![("redirect_uri", "Save the HTTPS redirect URI you registered in your Meta app (account.set_oauth with redirect_uri).".into())],
        }
    }

    fn linked_missing(&self, a: &crate::store::Account) -> Vec<(&'static str, String)> {
        let mut missing = Vec::new();
        if let Some(t) = account_type(a.id).filter(|t| !ig::professional(t)) {
            missing.push(("professional_account", format!("This Instagram account is a {} account. Only Business or Creator accounts can publish through the API: switch it in the Instagram app, then link again.", t.to_ascii_lowercase())));
        }
        if let Err(e) = public_source(a.id) {
            missing.push(("public_url", e));
        }
        missing
    }

    fn access_due(&self, t: &Stored, now: i64) -> bool {
        t.access_expires_at - now <= ig::RENEW_BEFORE_SECS
    }

    fn check_publish(&self, a: &crate::store::Account) -> Result<(), String> {
        public_source(a.id).map(|_| ())
    }

    fn validate_publish(&self, opts: &pusher_core::tiktok::PostOptions) -> Result<(), String> {
        if opts.privacy_level != "PUBLIC_TO_EVERYONE" {
            return Err("Instagram publishes Reels to everyone; it has no private option. Choose PUBLIC_TO_EVERYONE to confirm, or publish somewhere else.".into());
        }
        if opts.caption.chars().count() > ig::MAX_CAPTION_CHARS {
            return Err(format!("The caption is longer than {} characters.", ig::MAX_CAPTION_CHARS));
        }
        Ok(())
    }

    fn link_start(&self, store: &Shared, id: i64, scopes: Option<Vec<String>>, now: i64) -> Result<Value, String> {
        if scopes.is_some() {
            return Err("Instagram's permissions are fixed; do not send scopes.".into());
        }
        let account = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
        if account.auth_state == "linked" {
            return Err(format!("{} is already linked. Unlink it first to link a different Instagram account.", account.handle));
        }
        let cfg = config(id)?;
        let ep = endpoints();
        let state = pusher_core::tiktok::hex(&tiktok::random_bytes(24)?);
        let url = ig::authorize_url(&ep.auth, &cfg.key, &cfg.redirect, &state);
        tiktok::open_session(id, &url, now);
        pending(|m| m.insert(id, state));
        Ok(json!({"url": url, "mode": "paste_url", "redirect_uri": cfg.redirect, "scope": ig::SCOPES.join(","), "seconds": tiktok::LINK_WINDOW.as_secs(),
                  "instructions": "Open the link and approve. The browser then lands on your redirect address (the page itself may not load). Copy that full address from the address bar and send it with account.link_finish."}))
    }

    fn link_finish(&self, store: &Shared, id: i64, url: &str, now: i64) -> Result<Value, String> {
        let cfg = config(id)?;
        let (Some(state), Some(started)) = (pending(|m| m.get(&id).cloned()), tiktok::session_started(id)) else {
            return Err("There is no link waiting for an address. Start the link again.".into());
        };
        if now - started > tiktok::LINK_WINDOW.as_secs() as i64 {
            pending(|m| m.remove(&id));
            tiktok::link_cancel(id);
            return Err("The link timed out. Start it again.".into());
        }
        let redirect = ig::parse_redirect(url, &cfg.redirect)?;
        if !redirect.state.as_deref().is_some_and(|s| tiktok::same(s, &state)) {
            return Err("That address does not belong to the link Pusher started. Copy the address from the browser tab that opened from Pusher's link, or start the link again.".into());
        }
        let session = |status: LinkStatus| {
            if let Some(cancel) = tiktok::session_cancel(id) {
                tiktok::set_status(id, &cancel, status);
            }
        };
        pending(|m| m.remove(&id)); // a code is used once, whatever happens next
        if let Some(why) = redirect.error {
            let msg = format!("Instagram did not authorize the account: {why}");
            session(LinkStatus::Failed(msg.clone()));
            return Err(msg);
        }
        let Some(code) = redirect.code else {
            let msg = "That address has no authorization code. Copy the address the browser ended on after you approved.".to_owned();
            session(LinkStatus::Failed(msg.clone()));
            return Err(msg);
        };
        session(LinkStatus::Exchanging);
        match finish(store, id, &cfg, &code, now) {
            Ok(()) => {
                session(LinkStatus::Linked);
                Ok(json!({"state": "linked"}))
            }
            Err(why) => {
                session(LinkStatus::Failed(why.clone()));
                Err(why)
            }
        }
    }

    fn unlink(&self, store: &Shared, id: i64) -> Result<Option<String>, String> {
        tiktok::link_cancel(id);
        pending(|m| m.remove(&id));
        // Instagram has no revoke call for a token; the owner removes the app in Instagram's settings.
        let warning = tiktok::load_tokens(id).map(|_| "Unlinked here. To end the grant on Instagram's side, remove Pusher's app at Instagram → Settings → Apps and websites.".to_owned());
        tiktok::delete_tokens(id);
        if let Ok(p) = extra_file(id) {
            let _ = std::fs::remove_file(p);
        }
        note_error(id, None);
        lock(store).set_unlinked(id)?;
        Ok(warning)
    }

    fn refresh_profile(&self, store: &Shared, id: i64, now: i64) -> Result<(), String> {
        let stored = ensure_access(store, id, now)?;
        match fetch_profile(&endpoints(), &stored.access_token, &stored.open_id) {
            Ok(p) => {
                {
                    let s = lock(store);
                    s.set_profile(id, &p.profile, now)?;
                    s.add_account_snapshot(id, now, &p.profile).map_err(|e| e.to_string())?;
                }
                crate::flow::write_private(&extra_file(id)?, &json!({"account_type": p.account_type}).to_string())?;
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
        let (mut count, mut first_error) = (0, None);
        for key in posts {
            let Some(media) = lock(store).post_external(*key) else { continue };
            let url = with_query(&format!("{}/{media}/insights", ep.graph), &[("metric", ig::INSIGHT_METRICS)]);
            match send(&Request::new("GET", &url, ep.allow_http).bearer(&stored.access_token)).and_then(|r| api(ig::parse_insights(&r.body))) {
                Ok(s) => {
                    if lock(store).add_video_snapshot(*key, now, s.views, s.likes, s.comments, s.shares).is_ok() {
                        count += 1;
                    }
                }
                Err(e) => {
                    if e.relink() {
                        let _ = lock(store).set_auth_state(account, "needs_relink");
                        return (count, Some(text(&e)));
                    }
                    first_error.get_or_insert_with(|| text(&e));
                }
            }
        }
        (count, first_error)
    }
}
