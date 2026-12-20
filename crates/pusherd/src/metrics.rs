//! How the posts perform: find each post's ids after TikTok publishes it,
//! measure the videos on a decaying cadence, and report the numbers.
//! Everything that depends on time takes `now`; the maintenance pass calls
//! the two steps (no loop of its own).

use crate::store::{MeasuredPost, Store};
use crate::tiktok::{self, CallError, curl, endpoints, lock};
use pusher_core::tiktok::{self as tt, Body};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

type Shared = Arc<Mutex<Store>>;

/// After this long without ids a post is recorded as private.
pub const POST_ID_DEADLINE_SECS: i64 = 72 * 3600;
/// Wait before asking the status again, by how many questions came back without ids.
/// Past the table the wait stays at the last value, so the total is bounded by the deadline.
const POST_CHECK_LADDER: [i64; 5] = [60, 300, 900, 1800, 3600];
const POST_CHECK_MAX_SECS: i64 = 7200;
/// A failing account waits this long before its metrics are asked for again.
pub const FAILURE_BACKOFF_SECS: i64 = 900;
const DAY: i64 = 86_400;

/// Seconds to wait after `checks` questions that returned no ids.
pub fn post_check_delay(checks: i64) -> i64 {
    usize::try_from(checks).ok().and_then(|n| POST_CHECK_LADDER.get(n).copied()).unwrap_or(POST_CHECK_MAX_SECS)
}

/// The ages at which a post is measured: 1 h, 6 h, 24 h, 48 h, 7 d, then daily until 30 d.
pub fn milestones() -> Vec<i64> {
    let mut m = vec![3600, 6 * 3600, DAY, 2 * DAY, 7 * DAY];
    m.extend((8..=30).map(|d| d * DAY));
    m
}

/// Whether a post published at `started_at`, last measured at `last`, is due a snapshot.
/// It is when a milestone has passed since its last snapshot; after 30 days the last
/// milestone is the final one.
pub fn measure_due(started_at: i64, last: Option<i64>, now: i64) -> bool {
    let age = now - started_at;
    match milestones().into_iter().filter(|m| *m <= age).last() {
        None => false,
        Some(m) => last.is_none_or(|l| l < started_at + m),
    }
}

fn has_video_list(scopes: Option<&str>) -> bool {
    scopes.is_some_and(|s| s.split(',').any(|x| x == "video.list"))
}

/// Whether an account can report per-video numbers (it was linked with `video.list`).
pub fn metrics_scope(scopes: Option<&str>) -> bool {
    has_video_list(scopes)
}

fn api(url: &str, access: &str, json: &str, allow_http: bool) -> Result<String, CallError> {
    let config = tt::curl_request(url, "POST", Some(access), Body::Json(json), allow_http).map_err(CallError::Transport)?;
    let (code, body) = curl(&config).map_err(CallError::Transport)?;
    if code >= 500 {
        return Err(CallError::Transport(format!("TikTok answered HTTP {code}")));
    }
    Ok(body)
}

fn describe(e: &tt::ApiError) -> String {
    match e {
        tt::ApiError::Api { code, .. } => tt::explain_api_error(code).map_or_else(|| e.to_string(), str::to_owned),
        other => other.to_string(),
    }
}

// ------------------------------------------------------------- post ids --

/// Ask TikTok again for the ids of posts it had not made public yet. A post
/// that has none after 72 h is recorded as private. Returns how many publishes
/// were decided (public or private) in this pass.
pub fn follow_posts(store: &Shared, now: i64) -> usize {
    let due = lock(store).pending_posts_due(now).unwrap_or_default();
    let mut decided = 0;
    for p in due {
        let asked = tiktok::ensure_access(store, p.account_id, now).and_then(|stored| {
            let ep = endpoints();
            let body = serde_json::json!({"publish_id": p.tiktok_publish_id}).to_string();
            api(&ep.publish_status, &stored.access_token, &body, ep.allow_http).map_err(|e| e.to_string()).and_then(|b| tt::parse_post_ids(&b).map_err(|e| describe(&e)))
        });
        let s = lock(store);
        match asked {
            Ok(ids) if !ids.is_empty() => {
                let _ = s.record_post_ids(p.publish_id, &ids, now);
                decided += 1;
            }
            other => {
                if let Err(e) = other {
                    let retry = s.metrics_state(p.account_id).ok().flatten().map_or(0, |m| m.retry_at);
                    let _ = s.metrics_failed(p.account_id, now, &e, retry);
                }
                if now - p.started_at >= POST_ID_DEADLINE_SECS {
                    let _ = s.mark_post_private(p.publish_id);
                    decided += 1;
                } else {
                    // Never past the deadline: the last question is asked exactly then.
                    let next = (now + post_check_delay(p.checks + 1)).min(p.started_at + POST_ID_DEADLINE_SECS);
                    let _ = s.post_check_done(p.publish_id, next);
                }
            }
        }
    }
    decided
}

// ------------------------------------------------------- video numbers --

/// Measure every post that is due, account by account. One account failing
/// (token, TikTok, network) is recorded and skipped for a while; the others
/// go on. Returns the snapshots stored.
pub fn refresh_metrics(store: &Shared, now: i64) -> usize {
    let posts = lock(store).public_posts().unwrap_or_default();
    let mut by_account: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for p in posts.iter().filter(|p| measure_due(p.started_at, p.last_snapshot_at, now)) {
        by_account.entry(p.account_id).or_default().push(p.post_id);
    }
    let mut stored = 0;
    for (account, ids) in by_account {
        let (linked, scoped, retry_at) = {
            let s = lock(store);
            let acc = s.get_account(account).ok().flatten();
            (acc.as_ref().is_some_and(|a| a.auth_state == "linked"), acc.as_ref().is_some_and(|a| has_video_list(a.scopes.as_deref())), s.metrics_state(account).ok().flatten().map_or(0, |m| m.retry_at))
        };
        // Without the permission there is nothing to ask: the account reports `metrics_scope: false`.
        if !linked || !scoped || retry_at > now {
            continue;
        }
        let (n, error) = refresh_account(store, account, &ids, now);
        stored += n;
        let s = lock(store);
        let _ = match error {
            None => s.metrics_ok(account, now),
            Some(e) => s.metrics_failed(account, now, &e, now + FAILURE_BACKOFF_SECS),
        };
    }
    stored
}

fn refresh_account(store: &Shared, account: i64, ids: &[i64], now: i64) -> (usize, Option<String>) {
    let stored = match tiktok::ensure_access(store, account, now) {
        Ok(s) => s,
        Err(e) => return (0, Some(e)),
    };
    let ep = endpoints();
    let mut count = 0;
    for chunk in ids.chunks(tt::MAX_VIDEO_IDS) {
        let result = tt::video_query_body(chunk)
            .and_then(|body| api(&tt::video_query_url(&ep.video_query), &stored.access_token, &body, ep.allow_http).map_err(|e| e.to_string()))
            .and_then(|b| tt::parse_video_query(&b).map_err(|e| describe(&e)));
        match result {
            Ok(videos) => {
                let s = lock(store);
                // Only what was asked for, only once per video.
                for v in videos.iter().filter(|v| chunk.contains(&v.id)) {
                    if s.add_video_snapshot(v.id, now, v.views, v.likes, v.comments, v.shares).is_ok() {
                        count += 1;
                    }
                }
            }
            Err(e) => return (count, Some(e)),
        }
    }
    (count, None)
}

// -------------------------------------------------------------- reports --

fn snapshot_json(post_id: i64, at: i64, views: i64, likes: i64, comments: i64, shares: i64) -> Value {
    json!({"post_id": post_id.to_string(), "at": at, "views": views, "likes": likes, "comments": comments, "shares": shares})
}

/// `metrics` of a slot or variant row: the latest numbers, or `null`.
pub fn row_metrics(store: &Store, slot_id: Option<i64>) -> Value {
    let latest = slot_id.and_then(|id| store.slot_metrics(id).ok().flatten());
    latest.map_or(Value::Null, |s| json!({"at": s.at, "views": s.views, "likes": s.likes, "comments": s.comments, "shares": s.shares}))
}

/// `metrics.post`: ids, visibility and every snapshot of a slot's post(s).
pub fn post_report(store: &Store, slot_id: i64) -> Result<Value, String> {
    let posts = store.slot_posts(slot_id).map_err(|e| e.to_string())?;
    let snapshots = store.slot_snapshots(slot_id).map_err(|e| e.to_string())?;
    let (visibility, ids) = posts.unwrap_or_else(|| ("none".into(), vec![]));
    Ok(json!({
        "slot_id": slot_id,
        "visibility": visibility,
        "post_ids": ids.iter().map(i64::to_string).collect::<Vec<_>>(),
        "snapshots": snapshots.iter().map(|s| snapshot_json(s.post_id, s.at, s.views, s.likes, s.comments, s.shares)).collect::<Vec<_>>(),
    }))
}

#[derive(Default, Clone, Copy)]
struct Totals {
    posts: i64,
    views: i64,
    likes: i64,
    comments: i64,
    shares: i64,
}

impl Totals {
    fn add(&mut self, p: &MeasuredPost) {
        self.posts += 1;
        self.views += p.latest.views;
        self.likes += p.latest.likes;
        self.comments += p.latest.comments;
        self.shares += p.latest.shares;
    }

    fn json(&self, mut head: serde_json::Map<String, Value>) -> Value {
        head.insert("posts".into(), self.posts.into());
        head.insert("views".into(), self.views.into());
        head.insert("likes".into(), self.likes.into());
        head.insert("comments".into(), self.comments.into());
        head.insert("shares".into(), self.shares.into());
        Value::Object(head)
    }
}

fn head(pairs: &[(&str, Value)]) -> serde_json::Map<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

fn growth(store: &Store, account: i64, since: i64) -> Result<Value, String> {
    let snaps = store.account_snapshots(account, since).map_err(|e| e.to_string())?;
    let (Some(first), Some(last)) = (snaps.first(), snaps.last()) else { return Ok(Value::Null) };
    let delta = |a: Option<i64>, b: Option<i64>| json!({"start": a, "end": b, "delta": a.zip(b).map(|(a, b)| b - a)});
    Ok(json!({"from": first.at, "to": last.at, "samples": snaps.len(),
              "followers": delta(first.followers, last.followers), "likes": delta(first.likes, last.likes), "videos": delta(first.videos, last.videos)}))
}

/// `metrics.overview`: the latest numbers of every measured post of the workspace
/// (published at or after `since`), added up per account, template, variant and
/// local posting hour, with each linked account's growth over the same period.
pub fn overview(store: &Store, workspace: i64, since: Option<i64>) -> Result<Value, String> {
    let from = since.unwrap_or(i64::MIN);
    let posts = store.measured_posts(workspace, from).map_err(|e| e.to_string())?;
    let mut by_account: BTreeMap<String, Totals> = BTreeMap::new();
    let mut by_template: BTreeMap<i64, (String, Totals)> = BTreeMap::new();
    let mut by_variant: BTreeMap<i64, (String, i64, Totals)> = BTreeMap::new();
    let mut by_hour: BTreeMap<i64, Totals> = BTreeMap::new();
    for p in &posts {
        by_account.entry(p.account.to_lowercase()).or_default().add(p);
        by_hour.entry(p.local_hour).or_default().add(p);
        if let Some((id, name)) = &p.template {
            by_template.entry(*id).or_insert_with(|| (name.clone(), Totals::default())).1.add(p);
        }
        if let (Some((id, title)), Some((template, _))) = (&p.variant, &p.template) {
            by_variant.entry(*id).or_insert_with(|| (title.clone(), *template, Totals::default())).2.add(p);
        }
    }
    let mut accounts = Vec::new();
    for a in store.linked_accounts(workspace).map_err(|e| e.to_string())? {
        let totals = by_account.get(&a.handle.to_lowercase()).copied().unwrap_or_default();
        let state = store.metrics_state(a.id).map_err(|e| e.to_string())?;
        let mut row = head(&[("account_id", a.id.into()), ("account", a.handle.clone().into()), ("metrics_scope", has_video_list(a.scopes.as_deref()).into())]);
        row.insert("growth".into(), growth(store, a.id, from)?);
        row.insert("last_refresh".into(), state.as_ref().and_then(|m| m.last_ok_at).into());
        row.insert("error".into(), state.and_then(|m| m.error).into());
        accounts.push(totals.json(row));
    }
    Ok(json!({
        "since": since,
        "accounts": accounts,
        "templates": by_template.iter().map(|(id, (name, t))| t.json(head(&[("template_id", (*id).into()), ("template", name.clone().into())]))).collect::<Vec<_>>(),
        "variants": by_variant.iter().map(|(id, (title, template, t))| t.json(head(&[("variant_id", (*id).into()), ("variant", title.clone().into()), ("template_id", (*template).into())]))).collect::<Vec<_>>(),
        "hours": by_hour.iter().map(|(h, t)| t.json(head(&[("local_hour", (*h).into())]))).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // S2
    #[test]
    fn the_wait_between_post_id_questions_grows_and_stops_growing() {
        let waits: Vec<i64> = (0..8).map(post_check_delay).collect();
        assert_eq!(waits, [60, 300, 900, 1800, 3600, 7200, 7200, 7200]);
        assert_eq!(post_check_delay(-1), POST_CHECK_MAX_SECS, "a bad count is still bounded");
        assert_eq!(POST_ID_DEADLINE_SECS, 72 * 3600);
    }

    // S3
    #[test]
    fn a_post_is_due_when_a_milestone_passed_since_its_last_snapshot_and_a_gap_costs_one_snapshot_not_many() {
        let t0 = 1_000_000;
        let h = 3600;
        assert!(!measure_due(t0, None, t0 + h - 1) && measure_due(t0, None, t0 + h), "first at one hour");
        assert!(!measure_due(t0, Some(t0 + h), t0 + 6 * h - 1) && measure_due(t0, Some(t0 + h), t0 + 6 * h), "then six hours");
        assert!(!measure_due(t0, Some(t0 + 6 * h), t0 + 24 * h - 1) && measure_due(t0, Some(t0 + 6 * h), t0 + 24 * h));
        assert!(measure_due(t0, Some(t0 + 48 * h), t0 + 7 * 24 * h) && !measure_due(t0, Some(t0 + 7 * 24 * h), t0 + 8 * 24 * h - 1));
        assert!(measure_due(t0, Some(t0 + 7 * 24 * h), t0 + 8 * 24 * h), "daily after the first week");
        // The daemon was off for ten days: one snapshot now, then nothing until the next milestone.
        assert!(measure_due(t0, None, t0 + 10 * 24 * h));
        assert!(!measure_due(t0, Some(t0 + 10 * 24 * h), t0 + 10 * 24 * h + 23 * h));
        assert!(measure_due(t0, Some(t0 + 10 * 24 * h), t0 + 11 * 24 * h));
        // Day 30 is the last measurement, even when it is taken late.
        assert!(measure_due(t0, Some(t0 + 29 * 24 * h), t0 + 90 * 24 * h));
        assert!(!measure_due(t0, Some(t0 + 31 * 24 * h), t0 + 90 * 24 * h));
        assert!(!measure_due(t0, None, t0 - 5), "not before it was posted");
    }

    #[test]
    fn only_a_link_that_included_video_list_has_the_metrics_scope() {
        assert!(metrics_scope(Some("user.info.basic,video.list,video.publish")));
        assert!(!metrics_scope(Some("user.info.basic,video.publish")));
        assert!(!metrics_scope(Some("user.info.basic,video.list.extra")), "whole scope names only");
        assert!(!metrics_scope(None));
    }
}
