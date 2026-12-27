//! One interface for the networks an account can live on (TikTok, YouTube,
//! Instagram): link, finish a link, renew, profile, publish, follow a
//! publish, measure a post. TikTok's code stays where it was (`tiktok`,
//! `publish`, `metrics`) and is reached through this interface unchanged.
//!
//! Also here: the commands that exist only for the other networks
//! (`account.link_finish`, `network.list`), what an account is still missing
//! (`readiness`), and the helpers YouTube and Instagram share.

use crate::store::{Account, Store};
use crate::tiktok::{self, Stored, lock};
use pusher_core::oauth::SocialError;
use pusher_core::tiktok::PostOptions;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Shared = Arc<Mutex<Store>>;

pub const NETWORKS: [&str; 3] = ["tiktok", "youtube", "instagram"];

/// A publish attempt, handed to the network that runs it on its own thread.
pub struct PublishJob {
    pub store: Shared,
    /// The `publishes` row.
    pub id: i64,
    pub slot_id: i64,
    pub account_id: i64,
    pub file: PathBuf,
    pub title: String,
    pub opts: PostOptions,
    pub mode: crate::publish::PostMode,
}

/// What a network call can come back with.
#[derive(Debug)]
pub enum CallErr {
    /// Could not reach the service, or it answered 5xx: worth trying again.
    Transport(String),
    Api(SocialError),
}

impl CallErr {
    pub fn relink(&self) -> bool {
        matches!(self, CallErr::Api(e) if e.relink)
    }

    /// Whether another try can help.
    pub fn transient(&self) -> bool {
        matches!(self, CallErr::Transport(_))
    }

    pub fn text(&self, explain: fn(&SocialError) -> String) -> String {
        match self {
            CallErr::Transport(t) => t.clone(),
            CallErr::Api(e) => explain(e),
        }
    }
}

pub trait Network: Sync {
    fn id(&self) -> &'static str;
    fn label(&self) -> &'static str;
    /// `loopback` (Pusher listens for the browser) or `paste_url` (the owner pastes the final address).
    fn link_mode(&self) -> &'static str;
    /// Short scope names (as stored in `scopes`) that allow publishing and measuring.
    fn publish_scope(&self) -> &'static str;
    fn measure_scope(&self) -> &'static str;
    fn prerequisites(&self) -> Vec<&'static str>;
    fn limits(&self) -> Vec<&'static str>;
    /// What the owner must enter as keys.
    fn keys_hint(&self) -> &'static str;
    /// Something other than the two keys that must be saved before linking (Instagram's redirect).
    fn config_missing(&self, _config: &Value) -> Vec<(&'static str, String)> {
        Vec::new()
    }
    /// Why a linked account still cannot publish, beyond permissions.
    fn linked_missing(&self, _a: &Account) -> Vec<(&'static str, String)> {
        Vec::new()
    }
    /// Whether the stored access token should be renewed by the maintenance pass.
    fn access_due(&self, t: &Stored, now: i64) -> bool;
    fn link_start(&self, store: &Shared, id: i64, scopes: Option<Vec<String>>, now: i64) -> Result<Value, String>;
    fn link_finish(&self, store: &Shared, id: i64, url: &str, now: i64) -> Result<Value, String>;
    fn unlink(&self, store: &Shared, id: i64) -> Result<Option<String>, String>;
    fn refresh_profile(&self, store: &Shared, id: i64, now: i64) -> Result<(), String>;
    /// Refuse, before anything is sent, a publish this account cannot make (a missing public address, say).
    fn check_publish(&self, _a: &Account) -> Result<(), String> {
        Ok(())
    }
    /// Refuse, before anything is sent, a choice this network cannot honour.
    fn validate_publish(&self, _opts: &PostOptions) -> Result<(), String> {
        Ok(())
    }
    /// Run a publish to the end (blocking; called on its own thread).
    fn run_publish(&self, job: PublishJob);
    /// Follow a publish already on the network's side (blocking), e.g. after a restart.
    fn follow(&self, store: &Shared, publish: &crate::store::Publish);
    /// Measure posts (their store keys); returns the snapshots stored and the first error.
    fn measure(&self, store: &Shared, account: i64, posts: &[i64], now: i64) -> (usize, Option<String>);
}

// -------------------------------------------------------------- TikTok --

struct TikTok;

impl Network for TikTok {
    fn id(&self) -> &'static str {
        "tiktok"
    }
    fn label(&self) -> &'static str {
        "TikTok"
    }
    fn link_mode(&self) -> &'static str {
        "loopback"
    }
    fn publish_scope(&self) -> &'static str {
        "video.publish"
    }
    fn measure_scope(&self) -> &'static str {
        "video.list"
    }
    fn prerequisites(&self) -> Vec<&'static str> {
        vec![
            "A TikTok developer app (developers.tiktok.com) with Login Kit and the Content Posting API products added.",
            "Register http://127.0.0.1:*/callback/ as a redirect URI of that app.",
            "Enter the app's client key and client secret for this account.",
        ]
    }
    fn limits(&self) -> Vec<&'static str> {
        vec!["Until TikTok audits the app, posts can only be made private (“Only me”)."]
    }
    fn keys_hint(&self) -> &'static str {
        "Save the client key and client secret of your TikTok developer app."
    }
    fn access_due(&self, t: &Stored, now: i64) -> bool {
        t.access_expires_at - now <= 900
    }
    fn link_start(&self, store: &Shared, id: i64, scopes: Option<Vec<String>>, now: i64) -> Result<Value, String> {
        let scopes = scopes.unwrap_or_else(|| vec!["user.info.stats".into(), "video.list".into(), "video.publish".into()]);
        let refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
        tiktok::start_link(store, id, &refs, now)
    }
    fn link_finish(&self, _store: &Shared, _id: i64, _url: &str, _now: i64) -> Result<Value, String> {
        Err("TikTok finishes linking by itself once you approve in the browser; there is nothing to paste. Follow it with account.link_status.".into())
    }
    fn unlink(&self, store: &Shared, id: i64) -> Result<Option<String>, String> {
        tiktok::unlink(store, id)
    }
    fn refresh_profile(&self, store: &Shared, id: i64, now: i64) -> Result<(), String> {
        tiktok::refresh_profile(store, id, now)
    }
    fn run_publish(&self, job: PublishJob) {
        crate::publish::run(job.store, job.id, job.slot_id, job.account_id, job.file, job.opts, job.mode);
    }
    fn follow(&self, store: &Shared, p: &crate::store::Publish) {
        if let Some(publish_id) = &p.publish_id {
            crate::publish::follow(store, p.id, p.slot_id, p.account_id, publish_id);
        }
    }
    fn measure(&self, store: &Shared, account: i64, posts: &[i64], now: i64) -> (usize, Option<String>) {
        crate::metrics::refresh_tiktok(store, account, posts, now)
    }
}

static TIKTOK: TikTok = TikTok;

/// The implementation for a network name (an account's `network`; unknown names are TikTok, the default they came with).
pub fn of(network: &str) -> &'static dyn Network {
    match network {
        "youtube" => &crate::youtube::YOUTUBE,
        "instagram" => &crate::instagram::INSTAGRAM,
        _ => &TIKTOK,
    }
}

/// A network the owner may create accounts on, or the error that says which exist.
pub fn parse_network(raw: &str) -> Result<&'static str, String> {
    let name = raw.trim().to_ascii_lowercase();
    NETWORKS.iter().find(|n| **n == name).copied().ok_or_else(|| format!("Unknown network {raw:?}. Choose one of: {}.", NETWORKS.join(", ")))
}

// ------------------------------------------------------------ readiness --

/// The saved app keys of an account (never returned to a client).
pub(crate) fn oauth_config(id: i64) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(crate::flow::oauth_file(id).ok()?).ok()?).ok()
}

fn has_text(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}

fn has_scope(scopes: Option<&str>, want: &str) -> bool {
    scopes.is_some_and(|s| s.split(',').any(|x| x == want))
}

fn has_keys(config: &Value) -> bool {
    has_text(config, "client_key") && has_text(config, "client_secret")
}

/// Whether the account's app keys are saved.
pub(crate) fn keys_saved(id: i64) -> bool {
    oauth_config(id).is_some_and(|c| has_keys(&c))
}

/// Whether the account can report per-post numbers.
pub fn can_measure(a: &Account) -> bool {
    has_scope(a.scopes.as_deref(), of(&a.network).measure_scope())
}

/// What an account still needs before it works, in words the owner can act on.
/// `missing` is empty exactly when it can be linked, published to and measured.
pub fn readiness(a: &Account) -> Value {
    let n = of(&a.network);
    let config = oauth_config(a.id).unwrap_or(Value::Null);
    let keys = has_keys(&config);
    let mut missing: Vec<(&str, String)> = Vec::new();
    if !keys {
        missing.push(("keys", n.keys_hint().to_owned()));
    } else {
        missing.extend(n.config_missing(&config));
    }
    let can_link = missing.is_empty();
    let linked = a.auth_state == "linked";
    let mut can_publish = false;
    if can_link {
        match a.auth_state.as_str() {
            "linked" => {
                let permission = has_scope(a.scopes.as_deref(), n.publish_scope());
                if !permission {
                    missing.push(("publish_permission", format!("This account was linked without the {} permission. Unlink it and link it again, allowing every permission.", n.publish_scope())));
                }
                let extra = n.linked_missing(a);
                can_publish = permission && extra.is_empty();
                missing.extend(extra);
                if !can_measure(a) {
                    missing.push(("measure_permission", format!("Without the {} permission Pusher cannot read this account's post numbers. Link it again to allow it.", n.measure_scope())));
                }
            }
            "needs_relink" => missing.push(("relink", format!("{} no longer honours the saved authorization. Link the account again.", n.label()))),
            _ => missing.push(("link", format!("Link this account to {}.", n.label()))),
        }
    }
    let mut r = json!({"network": n.id(), "label": n.label(), "link_mode": n.link_mode(), "linked": linked, "can_link": can_link, "can_publish": can_publish, "can_measure": linked && can_measure(a),
           "missing": missing.iter().map(|(c, m)| json!({"code": c, "message": m})).collect::<Vec<_>>(), "limits": n.limits()});
    if n.id() == "tiktok" {
        r["photo"] = photo_readiness(a, has_scope(a.scopes.as_deref(), n.publish_scope()));
        r["draft"] = draft_readiness(a);
    }
    r
}

/// What a TikTok account still needs to send a video as a draft (the `video.upload` permission), apart from `missing`.
fn draft_readiness(a: &Account) -> Value {
    let permission = has_scope(a.scopes.as_deref(), "video.upload");
    let missing = if permission { vec![] } else { vec![json!({"code": "upload_permission", "message": crate::publish::DRAFT_SCOPE_ERROR})] };
    json!({"can_publish": a.auth_state == "linked" && permission, "missing": missing})
}

/// What a TikTok account still needs for photo posts (carousels), apart from `missing`: videos do not depend on it.
fn photo_readiness(a: &Account, permission: bool) -> Value {
    let mut missing = Vec::new();
    if let Err(message) = crate::tiktok_photo::photo_source(a.id) {
        missing.push(json!({"code": "photo_domain", "message": message}));
    }
    json!({"can_publish": a.auth_state == "linked" && permission && missing.is_empty(), "missing": missing})
}

// ------------------------------------------------------------- commands --

const COMMANDS: [&str; 2] = ["account.link_finish", "network.list"];

/// The commands that only the non-TikTok networks need. `None` when `name` is not one.
pub fn command(store: &Shared, name: &str, body: &str) -> Option<Result<Value, String>> {
    if !COMMANDS.contains(&name) {
        return None;
    }
    Some((|| {
        let value: Value = if body.trim().is_empty() { json!({}) } else { serde_json::from_str(body).map_err(|e| format!("invalid JSON: {e}"))? };
        let o = value.as_object().ok_or("expected a JSON object")?;
        match name {
            "network.list" => {
                crate::flow::only(o, &[])?;
                Ok(json!({"networks": NETWORKS.iter().map(|id| {
                    let n = of(id);
                    json!({"id": n.id(), "label": n.label(), "link_mode": n.link_mode(), "publish_scope": n.publish_scope(), "measure_scope": n.measure_scope(),
                           "keys_hint": n.keys_hint(), "needs_redirect_uri": n.id() == "instagram", "prerequisites": n.prerequisites(), "limits": n.limits(),
                           "verified_against": if n.id() == "tiktok" { "the real service" } else { "local stand-in servers only" }})
                }).collect::<Vec<_>>()}))
            }
            _ => {
                crate::flow::only(o, &["id", "url"])?;
                let id = o.get("id").and_then(Value::as_i64).ok_or("id must be an integer")?;
                let url = o.get("url").and_then(Value::as_str).ok_or("url must be a string")?;
                let a = lock(store).get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
                of(&a.network).link_finish(store, id, url, crate::scheduler::unix_now())
            }
        }
    })())
}

// -------------------------------------------------------------- helpers --

/// Run `f` for a publish unless another thread already follows it; the claim is released after.
pub(crate) fn follow_once(id: i64, f: impl FnOnce()) {
    static FOLLOWING: Mutex<Option<HashSet<i64>>> = Mutex::new(None);
    if !FOLLOWING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(id) {
        return;
    }
    f();
    FOLLOWING.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).remove(&id);
}

/// A publish that reached its end: the attempt is complete, the post(s) are
/// tracked for numbers, and the slot is published.
pub(crate) fn complete(store: &Shared, publish: i64, slot_id: i64, label: &str, reference: &str, posts: &[i64], now: i64) {
    let s = lock(store);
    let _ = s.set_publish(publish, "complete", Some(reference), None, false, now);
    if !posts.is_empty() {
        let _ = s.begin_post_tracking(publish, now, now + crate::metrics::post_check_delay(0), posts);
    }
    let _ = s.transition_slot(slot_id, pusher_core::slots::SlotState::Published, Some(&format!("Published on {label} ({reference}).")));
    let _ = s.sync_variants_from_slots();
    crate::publish::notify_slot(&s, slot_id, crate::notify::published);
}

/// Space-separated or comma-separated scope text contains `want`.
pub(crate) fn scope_has(scope: &str, want: &str) -> bool {
    scope.split([',', ' ']).any(|s| s == want)
}

pub(crate) fn expected_file_size(path: &std::path::Path) -> Result<u64, String> {
    match std::fs::metadata(path) {
        Ok(m) if m.len() > 0 => Ok(m.len()),
        Ok(_) => Err("The rendered video file is empty. Render it again.".into()),
        Err(e) => Err(format!("Cannot read the video: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_names_are_validated_with_an_error_that_lists_the_choices() {
        assert_eq!(parse_network(" YouTube ").unwrap(), "youtube");
        assert_eq!(parse_network("tiktok").unwrap(), "tiktok");
        let e = parse_network("myspace").unwrap_err();
        assert_eq!(e, "Unknown network \"myspace\". Choose one of: tiktok, youtube, instagram.");
        assert!(parse_network("").is_err());
    }

    #[test]
    fn every_network_has_its_own_scopes_and_a_link_mode() {
        let modes: Vec<(&str, &str, &str)> = NETWORKS.iter().map(|n| (of(n).id(), of(n).link_mode(), of(n).publish_scope())).collect();
        assert_eq!(modes, vec![("tiktok", "loopback", "video.publish"), ("youtube", "loopback", "youtube.upload"), ("instagram", "paste_url", "instagram_business_content_publish")]);
        assert_eq!(of("unknown").id(), "tiktok");
    }
}
