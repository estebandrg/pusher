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

/// A stored `retry_at` still to wait for: one at most a back-off away. Further than that it
/// can only come from a clock that has since moved back, so the account counts as due (0).
fn pending_retry(retry_at: i64, now: i64) -> i64 {
    if retry_at > now + FAILURE_BACKOFF_SECS { 0 } else { retry_at }
}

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

/// Whether a TikTok account can report per-video numbers (it was linked with `video.list`).
#[allow(dead_code)]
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
                let _ = s.metrics_clear_error(p.account_id);
                decided += 1;
            }
            other => {
                match other {
                    Err(e) => {
                        let retry = s.metrics_state(p.account_id).ok().flatten().map_or(0, |m| pending_retry(m.retry_at, now));
                        let _ = s.metrics_failed(p.account_id, now, &e, retry);
                    }
                    Ok(_) => {
                        let _ = s.metrics_clear_error(p.account_id);
                    }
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
            (acc.as_ref().is_some_and(|a| a.auth_state == "linked"), acc.as_ref().is_some_and(crate::net::can_measure), s.metrics_state(account).ok().flatten().map_or(0, |m| pending_retry(m.retry_at, now)))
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
    let network = lock(store).get_account(account).ok().flatten().map_or_else(|| "tiktok".to_owned(), |a| a.network);
    crate::net::of(&network).measure(store, account, ids, now)
}

/// TikTok's numbers: the video query, a chunk of ids at a time.
pub(crate) fn refresh_tiktok(store: &Shared, account: i64, ids: &[i64], now: i64) -> (usize, Option<String>) {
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

fn snapshot_json(post_id: String, at: i64, views: i64, likes: i64, comments: i64, shares: i64) -> Value {
    json!({"post_id": post_id, "at": at, "views": views, "likes": likes, "comments": comments, "shares": shares})
}

/// `metrics` of a slot or variant row: the latest numbers, or `null`.
pub fn row_metrics(store: &Store, slot_id: Option<i64>) -> Value {
    let latest = slot_id.and_then(|id| store.slot_metrics(id).ok().flatten());
    latest.map_or(Value::Null, |s| json!({"at": s.at, "views": s.views, "likes": s.likes, "comments": s.comments, "shares": s.shares}))
}

/// A post id as the owner knows it: TikTok's number, or the id YouTube/Instagram gave.
fn shown(store: &Store, key: i64) -> String {
    store.post_external(key).unwrap_or_else(|| key.to_string())
}

/// `metrics.post`: ids, visibility and every snapshot of a slot's post(s).
pub fn post_report(store: &Store, slot_id: i64) -> Result<Value, String> {
    let posts = store.slot_posts(slot_id).map_err(|e| e.to_string())?;
    let snapshots = store.slot_snapshots(slot_id).map_err(|e| e.to_string())?;
    // Completed before metrics existed (or the daemon stopped before tracking began): nothing to report.
    let none = if store.slot_has_completed_publish(slot_id).map_err(|e| e.to_string())? { "untracked" } else { "none" };
    let (visibility, ids) = posts.unwrap_or_else(|| (none.into(), vec![]));
    Ok(json!({
        "slot_id": slot_id,
        "visibility": visibility,
        "post_ids": ids.iter().map(|i| shown(store, *i)).collect::<Vec<_>>(),
        "snapshots": snapshots.iter().map(|s| snapshot_json(shown(store, s.post_id), s.at, s.views, s.likes, s.comments, s.shares)).collect::<Vec<_>>(),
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
    let mut by_account: BTreeMap<i64, Totals> = BTreeMap::new();
    let mut by_template: BTreeMap<i64, (String, Totals)> = BTreeMap::new();
    let mut by_variant: BTreeMap<i64, (String, i64, Totals)> = BTreeMap::new();
    let mut by_hour: BTreeMap<i64, Totals> = BTreeMap::new();
    for p in &posts {
        by_account.entry(p.account_id).or_default().add(p);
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
        let totals = by_account.get(&a.id).copied().unwrap_or_default();
        let state = store.metrics_state(a.id).map_err(|e| e.to_string())?;
        let mut row = head(&[("account_id", a.id.into()), ("account", a.handle.clone().into()), ("network", a.network.clone().into()), ("metrics_scope", crate::net::can_measure(&a).into())]);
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

// ------------------------------------------------------------ learning --

/// Fewest measured posts (with views at 24 h) before anything is said about what worked.
pub const LEARN_MIN_POSTS: usize = 3;
const LEARN_VARIANTS: usize = 3;
const LEARN_HOURS: usize = 3;
/// The block never grows past this many characters.
const LEARN_MAX_CHARS: usize = 1200;

fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max - 1).collect::<String>()) }
}

/// Do not compare raw totals across accounts with different audience sizes.
pub(crate) fn creative_baseline(store:&Store, ws:i64)->String {
    let mut groups:BTreeMap<String,Vec<i64>>=BTreeMap::new();
    for post in store.day_posts(ws).unwrap_or_default() {
        groups.entry(post.account).or_default().push(post.views);
    }
    groups.into_iter().filter(|(_,v)|v.len()>=LEARN_MIN_POSTS).take(6).map(|(account,mut v)|{
        v.sort_unstable();
        let n=v.len();
        let median=(v[(n-1)/2] as f64+v[n/2] as f64)/2.;
        format!("{}: median {median} views across {n} posts at 24 h",one_line(&account,40))
    }).collect::<Vec<_>>().join("; ")
}

/// "What worked so far" for the Planner and the Variant writer: the best and worst variants by
/// views at 24 h and each account's best local hours, from the stored numbers of this workspace only.
/// `None` until at least 3 posts have a 24 h measure. Bounded; every number is a stored integer
/// (an hour's figure is the whole-number mean of its posts' views).
pub fn what_worked(store: &Store, workspace: i64) -> Option<String> {
    let posts = store.day_posts(workspace).ok()?;
    if posts.len() < LEARN_MIN_POSTS {
        return None;
    }
    // A variant's views are those of its post(s) at 24 h added up.
    let mut by_variant: BTreeMap<i64, (String, i64)> = BTreeMap::new();
    let mut by_hour: BTreeMap<&str, BTreeMap<i64, (i64, i64)>> = BTreeMap::new();
    for p in &posts {
        if let Some((id, title)) = &p.variant {
            by_variant.entry(*id).or_insert_with(|| (title.clone(), 0)).1 += p.views;
        }
        let h = by_hour.entry(p.account.as_str()).or_default().entry(p.local_hour).or_default();
        h.0 += p.views;
        h.1 += 1;
    }
    let mut ranked: Vec<(i64, &String, i64)> = by_variant.iter().map(|(id, (t, v))| (*id, t, *v)).collect();
    ranked.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    let best: Vec<_> = ranked.iter().take(LEARN_VARIANTS).collect();
    let rest = &ranked[best.len()..];
    let worst: Vec<_> = rest.iter().rev().take(LEARN_VARIANTS).collect();

    let mut lines = vec![format!("What worked so far (real numbers from this workspace, {} measured posts; views 24 h after posting):", posts.len())];
    let variant_line = |(_, t, v): &(i64, &String, i64)| format!("- \"{}\": {v} views", one_line(t, 60));
    if !best.is_empty() {
        lines.push("Best variants:".into());
        lines.extend(best.iter().map(|x| variant_line(x)));
    }
    if !worst.is_empty() {
        lines.push("Worst variants:".into());
        lines.extend(worst.iter().map(|x| variant_line(x)));
    }
    let experiments = crate::experiments::learned(store, workspace);
    if !experiments.is_empty() {
        lines.push("Finished experiments (verdicts from the real numbers at 24 h):".into());
        for x in &experiments {
            let what = if x.metric == "engagement" { "engagement rate" } else { "views" };
            lines.push(format!("- \"{}\": arm \"{}\" led by {:+}% in {what} ({})", one_line(&x.name, 60), one_line(&x.leader, 40), x.lift_percent, x.confidence));
        }
    }
    if !by_hour.is_empty() {
        lines.push("Best local posting hours per account (mean views per post):".into());
        for (account, hours) in &by_hour {
            let mut h: Vec<(i64, i64, i64)> = hours.iter().map(|(hour, (sum, n))| (*hour, sum / n, *n)).collect();
            h.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let list = h.iter().take(LEARN_HOURS).map(|(hour, mean, n)| format!("{hour:02}:00 {mean} views ({n} post{})", if *n == 1 { "" } else { "s" })).collect::<Vec<_>>().join(", ");
            lines.push(format!("- {}: {list}", one_line(account, 40)));
        }
    }
    // Whole lines only, so a cut never leaves half a number.
    let mut out = String::new();
    for l in lines {
        if out.chars().count() + l.chars().count() + 1 > LEARN_MAX_CHARS {
            break;
        }
        out.push_str(&l);
        out.push('\n');
    }
    Some(out.trim_end().to_owned())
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

    // ------------------------------------------------------------ S7 --

    use crate::store::DEFAULT_WORKSPACE;
    use pusher_core::slots::NewSlot;
    const T0: i64 = 1_800_000_000;

    /// A post of `title` published at `hour` by `handle` in `ws`, with its numbers `snaps` (seconds after completion, views).
    fn post(s: &mut Store, ws: i64, handle: &str, hour: u8, title: &str, post_id: i64, snaps: &[(i64, i64)]) {
        let template = s.create_template(ws, "T", "", &[], 1).unwrap();
        let acc = s.account_by_handle(handle).unwrap().map_or_else(|| s.add_account(handle, "", 0, 1).unwrap(), |a| a.id);
        let slot = s.add_slot(ws, &NewSlot { account: handle.into(), at: T0, local_hour: hour, title: title.into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        let variant = s.add_variants(template, &[(title.into(), serde_json::json!({}))], 1).unwrap()[0];
        s.link_variant_slot(variant, slot).unwrap();
        let publish = s.begin_publish(slot, acc, "PUBLIC_TO_EVERYONE", "", T0).unwrap();
        s.set_publish(publish, "complete", Some("v~1"), None, false, T0).unwrap();
        s.begin_post_tracking(publish, T0, T0 + 60, &[post_id]).unwrap();
        for (after, views) in snaps {
            s.add_video_snapshot(post_id, T0 + after, *views, 0, 0, 0).unwrap();
        }
    }

    const DAY1: i64 = 86_400;

    // S7
    #[test]
    fn nothing_is_said_until_three_posts_are_measured_at_24_hours() {
        let mut s = Store::open_in_memory().unwrap();
        assert_eq!(what_worked(&s, DEFAULT_WORKSPACE), None);
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "One", 1, &[(DAY1, 10)]);
        assert_eq!(what_worked(&s, DEFAULT_WORKSPACE), None);
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Two", 2, &[(DAY1, 20)]);
        assert_eq!(what_worked(&s, DEFAULT_WORKSPACE), None, "two posts are not enough");
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Three", 3, &[(DAY1, 30)]);
        assert!(what_worked(&s, DEFAULT_WORKSPACE).is_some_and(|b| b.starts_with("What worked so far")));
        assert!(creative_baseline(&s, DEFAULT_WORKSPACE).contains("@a: median 20 views across 3 posts"));
        assert!(creative_baseline(&s, 987).is_empty());
    }

    // S7
    #[test]
    fn the_block_carries_the_best_variants_and_best_hours_with_their_stored_numbers() {
        let mut s = Store::open_in_memory().unwrap();
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Alpha", 1, &[(3600, 1), (DAY1, 100), (3 * DAY1, 9999)]);
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Beta", 2, &[(DAY1, 301)]);
        post(&mut s, DEFAULT_WORKSPACE, "@a", 18, "Gamma", 3, &[(DAY1, 50)]);
        assert_eq!(
            what_worked(&s, DEFAULT_WORKSPACE).unwrap(),
            "What worked so far (real numbers from this workspace, 3 measured posts; views 24 h after posting):\n\
             Best variants:\n- \"Beta\": 301 views\n- \"Alpha\": 100 views\n- \"Gamma\": 50 views\n\
             Best local posting hours per account (mean views per post):\n- @a: 09:00 200 views (2 posts), 18:00 50 views (1 post)"
        );
    }

    // S7
    #[test]
    fn the_snapshot_nearest_at_or_after_24_hours_is_used_and_a_post_without_one_is_not_counted() {
        let mut s = Store::open_in_memory().unwrap();
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Exact", 1, &[(DAY1, 11)]);
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Late", 2, &[(DAY1 - 1, 5000), (DAY1 + 100, 22), (2 * DAY1, 7000)]);
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Young", 3, &[(3600, 400), (DAY1 - 1, 800)]);
        assert_eq!(what_worked(&s, DEFAULT_WORKSPACE), None, "only two posts have a 24 h snapshot");
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Four", 4, &[(DAY1, 33)]);
        let b = what_worked(&s, DEFAULT_WORKSPACE).unwrap();
        assert!(b.contains("3 measured posts") && b.contains("\"Late\": 22 views") && b.contains("\"Exact\": 11 views") && b.contains("\"Four\": 33 views"), "{b}");
        assert!(!b.contains("Young") && !b.contains("5000") && !b.contains("7000") && !b.contains("800"), "{b}");
    }

    // S7
    #[test]
    fn the_block_is_bounded_three_best_three_worst_three_hours_and_about_1200_characters() {
        let mut s = Store::open_in_memory().unwrap();
        for i in 1..=9_i64 {
            post(&mut s, DEFAULT_WORKSPACE, "@a", i as u8, &format!("V{i}"), i, &[(DAY1, i * 100)]);
        }
        let b = what_worked(&s, DEFAULT_WORKSPACE).unwrap();
        for kept in ["\"V9\": 900 views", "\"V8\": 800 views", "\"V7\": 700 views", "\"V1\": 100 views", "\"V2\": 200 views", "\"V3\": 300 views"] {
            assert!(b.contains(kept), "{kept} in {b}");
        }
        for dropped in ["\"V4\"", "\"V5\"", "\"V6\""] {
            assert!(!b.contains(dropped), "{dropped} in {b}");
        }
        assert!(b.ends_with("- @a: 09:00 900 views (1 post), 08:00 800 views (1 post), 07:00 700 views (1 post)"), "{b}");
        assert!(!b.contains("06:00"), "at most 3 hours: {b}");
        // Many accounts and very long names still fit.
        let mut big = Store::open_in_memory().unwrap();
        for i in 1..=30_i64 {
            post(&mut big, DEFAULT_WORKSPACE, &format!("@account{i}{}", "x".repeat(50)), 8, &format!("{i} {}", "t".repeat(200)), i, &[(DAY1, i)]);
        }
        let b = what_worked(&big, DEFAULT_WORKSPACE).unwrap();
        assert!(b.chars().count() <= 1200, "{} characters", b.chars().count());
        assert!(b.starts_with("What worked so far") && !b.contains('\u{fffd}'));
    }

    // S7
    #[test]
    fn only_the_posts_of_the_workspace_count() {
        let mut s = Store::open_in_memory().unwrap();
        let other = s.create_workspace("Other", None, 1).unwrap();
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Mine1", 1, &[(DAY1, 10)]);
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Mine2", 2, &[(DAY1, 20)]);
        post(&mut s, other, "@b", 5, "Theirs", 3, &[(DAY1, 99_999)]);
        assert_eq!(what_worked(&s, DEFAULT_WORKSPACE), None, "a post of another workspace is not one of mine");
        post(&mut s, DEFAULT_WORKSPACE, "@a", 9, "Mine3", 4, &[(DAY1, 30)]);
        let b = what_worked(&s, DEFAULT_WORKSPACE).unwrap();
        assert!(b.contains("3 measured posts") && !b.contains("Theirs") && !b.contains("99999") && !b.contains("@b"), "{b}");
        assert_eq!(what_worked(&s, other), None);
    }
}
