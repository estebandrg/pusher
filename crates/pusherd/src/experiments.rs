//! Experiments: a controlled comparison of two to four groups (arms) of
//! variants. The daemon plans the posts so every arm gets, as evenly as it
//! can, the same accounts and the same hours, schedules them through the same
//! code as `variant.schedule`, measures them with the stored numbers at 24 h,
//! names a leader only when the numbers allow it, and can turn the winners into
//! more content. Everything that depends on time takes `now`.

use crate::campaigns::{clean_time, local_date, parse_date};
use crate::flow::{Runner, Shared, lock, mine, only, parse_auto_publish, schedule_variant, start_variants_with};
use crate::planner::{local_to_utc, parse_zone};
use crate::store::Withdrawn;
use crate::store::{Arm, ExpPost, Experiment, Owned, Store};
use pusher_core::slots::{NewSlot, Slot, SlotState, check_rules};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

const MAX_NAME: usize = 120;
const MAX_LABEL: usize = 60;
const MAX_ARMS: usize = 4;
const MAX_VARIANTS: usize = 6;
const MAX_ACCOUNTS: usize = 6;
const MAX_TIMES: usize = 6;
const MAX_PROMOTE: u64 = 10;
/// Winners shown to the Variant writer, and the most characters their block may take.
const WINNERS_MAX: usize = 6;
const WINNERS_LINE_CHARS: usize = 300;
const WINNERS_BLOCK_CHARS: usize = 1500;
/// Finished experiments mentioned in the learning block.
const LEARNED_MAX: usize = 3;
/// A lift needs this much (a fraction) for `likely`, and for `clear`.
const LIFT_LIKELY: f64 = 0.20;
const LIFT_CLEAR: f64 = 0.50;
const EPS: f64 = 1e-9;
const FIELDS: [&str; 8] = ["name", "arms", "accounts", "times", "starts_on", "time_zone", "metric", "auto_publish"];

pub const ONE_HOUR: &str = "An experiment needs at least two posting hours: with one, consecutive posts of an account would break the rule \"never post at the same hour twice in a row on the same account\".";

// ------------------------------------------------------------------ spec --

/// What the owner asked for, validated.
#[derive(Debug, Clone)]
struct Spec {
    name: String,
    arms: Vec<Arm>,
    accounts: Vec<i64>,
    times: Vec<String>,
    starts_on: String,
    time_zone: String,
    metric: String,
    auto_publish: Option<Value>,
}

/// Check every field of a request as a whole. Nothing is stored.
fn parse_spec(store: &Shared, ws: i64, o: &Map<String, Value>, now: i64) -> Result<Spec, String> {
    only(o, &FIELDS)?;
    for k in ["name", "arms", "accounts", "times", "time_zone"] {
        if o.get(k).is_none_or(Value::is_null) {
            return Err(format!("{k} is required."));
        }
    }
    let name = o["name"].as_str().ok_or("name must be a string")?.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("The name must be 1-{MAX_NAME} characters on one line."));
    }
    let raw_arms = o["arms"].as_array().ok_or("arms must be a list")?;
    if !(2..=MAX_ARMS).contains(&raw_arms.len()) {
        return Err(format!("arms must list 2-{MAX_ARMS} arms."));
    }
    let mut arms: Vec<Arm> = Vec::new();
    for raw in raw_arms {
        let a = only(raw.as_object().ok_or("each arm must be an object {label, variant_ids}")?, &["label", "variant_ids"])?;
        let label = a.get("label").and_then(Value::as_str).ok_or("each arm needs a label")?.trim().to_owned();
        if label.is_empty() || label.chars().count() > MAX_LABEL || label.chars().any(char::is_control) {
            return Err(format!("An arm label must be 1-{MAX_LABEL} characters on one line."));
        }
        if arms.iter().any(|x| x.label.to_lowercase() == label.to_lowercase()) {
            return Err("arm labels must not repeat.".into());
        }
        let ids = a.get("variant_ids").and_then(Value::as_array).ok_or("each arm needs variant_ids")?;
        if ids.is_empty() || ids.len() > MAX_VARIANTS {
            return Err(format!("Each arm needs 1-{MAX_VARIANTS} variant_ids."));
        }
        let variant_ids: Vec<i64> = ids.iter().map(|x| x.as_i64().ok_or("variant_ids must be integers")).collect::<Result<_, _>>()?;
        arms.push(Arm { label, variant_ids });
    }
    let mut seen = HashSet::new();
    for id in arms.iter().flat_map(|a| a.variant_ids.iter()) {
        if !seen.insert(*id) {
            return Err(format!("Variant {id} is listed twice; a variant can be in only one arm, once."));
        }
    }
    let list = o["accounts"].as_array().ok_or("accounts must be a list")?;
    if list.is_empty() || list.len() > MAX_ACCOUNTS {
        return Err(format!("accounts must list 1-{MAX_ACCOUNTS} accounts."));
    }
    let accounts: Vec<i64> = list.iter().map(|x| x.as_i64().ok_or("accounts must be integers")).collect::<Result<_, _>>()?;
    if accounts.iter().collect::<HashSet<_>>().len() != accounts.len() {
        return Err("accounts must not repeat.".into());
    }
    let list = o["times"].as_array().ok_or("times must be a list")?;
    if list.is_empty() || list.len() > MAX_TIMES {
        return Err(format!("times must list 2-{MAX_TIMES} local times (HH:MM) in different hours."));
    }
    let mut times: Vec<String> = list.iter().map(|x| clean_time(x.as_str().ok_or("times must be strings")?)).collect::<Result<_, _>>()?;
    times.sort();
    if times.windows(2).any(|w| w[0] == w[1]) {
        return Err("times must not repeat.".into());
    }
    if let Some(w) = times.windows(2).find(|w| w[0][..2] == w[1][..2]) {
        // Every account posts at every time of a day, so two times in one hour would be back to back.
        return Err(if times.iter().map(|t| &t[..2]).collect::<HashSet<_>>().len() < 2 {
            ONE_HOUR.to_owned()
        } else {
            format!("times must be in different hours: {} and {} share the hour {}, which the posting rule does not allow back to back.", w[0], w[1], &w[0][..2])
        });
    }
    if times.len() < 2 {
        return Err(ONE_HOUR.into());
    }
    let time_zone = o["time_zone"].as_str().ok_or("time_zone must be a string")?.trim().to_owned();
    let tz = parse_zone(&time_zone)?;
    let today = local_date(&tz, now)?;
    let starts_on = match o.get("starts_on").filter(|v| !v.is_null()) {
        Some(v) => {
            let d = parse_date(v.as_str().ok_or("starts_on must be a string")?.trim(), "starts_on")?;
            if d < today {
                return Err("starts_on must not be in the past.".into());
            }
            d
        }
        None => today.tomorrow().map_err(|e| e.to_string())?,
    };
    let metric = match o.get("metric").filter(|v| !v.is_null()) {
        None => "views".to_owned(),
        Some(v) => match v.as_str() {
            Some(m @ ("views" | "engagement")) => m.to_owned(),
            _ => return Err("metric must be \"views\" or \"engagement\".".into()),
        },
    };
    let auto_publish = match o.get("auto_publish") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let auto = parse_auto_publish(v)?;
            if crate::flow::post_mode(&auto) == crate::publish::PostMode::Draft {
                return Err(crate::store::NO_DRAFT_FOR_EXPERIMENT.into());
            }
            Some(auto)
        }
    };
    // Accounts and variants of this workspace only (another workspace's row answers like a missing one).
    {
        let st = lock(store);
        for id in &accounts {
            let a = st.get_account(*id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
            if !st.is_linked(ws, a.id).map_err(|e| e.to_string())? {
                return Err(format!("{} is not linked to this workspace.", a.handle));
            }
        }
    }
    for id in arms.iter().flat_map(|a| a.variant_ids.iter()) {
        mine(store, ws, Owned::Variant, *id, "There is no such variant.")?;
        let v = lock(store).get_variant(*id).map_err(|e| e.to_string())?.ok_or("There is no such variant.")?;
        if v.status != "approved" || v.slot_id.is_some() {
            return Err(format!("Variant \"{}\" is {}; only an approved variant that is not scheduled can be in an experiment.", v.title, v.status));
        }
    }
    Ok(Spec { name: name.to_owned(), arms, accounts, times, starts_on: starts_on.to_string(), time_zone, metric, auto_publish })
}

// --------------------------------------------------------------- planner --

/// One post of the plan: which arm's which variant, on which account, at which local date and time.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub arm: usize,
    pub variant: i64,
    pub account: i64,
    pub date: String,
    pub time: String,
}

/// The balanced plan, deterministic and pure. Every date offers each account every time (the times are in
/// different hours, so each account's consecutive posts always differ in hour); cells are filled date by
/// date and the account of a time slot rotates with the time, Latin-square style. Each cell is first given to
/// the arm that has had that account and that time the least (rotating the arm order by date and account),
/// then pairs of cells are swapped between arms, while that makes the arms' shares of accounts and of hours
/// more even (sum of squares), so each arm gets, as evenly as the numbers allow, the same accounts and hours.
/// An arm's variants take its posts in order.
pub fn plan(arms: &[Vec<i64>], accounts: &[i64], times: &[String], start: jiff::civil::Date) -> Result<Vec<Planned>, String> {
    let (k, a, t) = (arms.len(), accounts.len(), times.len());
    if k == 0 || a == 0 || t == 0 {
        return Err("Nothing to plan.".into());
    }
    let total: usize = arms.iter().map(Vec::len).sum();
    // (day, time index, account index) of each post, in order.
    let cells: Vec<(usize, usize, usize)> = (0..total)
        .map(|pos| {
            let (day, cell) = (pos / (a * t), pos % (a * t));
            let ti = cell / a;
            (day, ti, (cell % a + ti) % a)
        })
        .collect();
    let mut by_account = vec![vec![0usize; a]; k];
    let mut by_time = vec![vec![0usize; t]; k];
    let mut taken = vec![0usize; k];
    let mut owner = Vec::with_capacity(total);
    for &(day, ti, ai) in &cells {
        let arm = (0..k)
            .filter(|&arm| taken[arm] < arms[arm].len())
            .min_by_key(|&arm| (by_account[arm][ai], by_time[arm][ti], taken[arm], (arm + day + ai) % k))
            .ok_or("Nothing to plan.")?;
        by_account[arm][ai] += 1;
        by_time[arm][ti] += 1;
        taken[arm] += 1;
        owner.push(arm);
    }
    let cost = |owner: &[usize]| -> usize {
        let mut acc = vec![vec![0usize; a]; k];
        let mut tim = vec![vec![0usize; t]; k];
        for (&arm, &(_, ti, ai)) in owner.iter().zip(&cells) {
            acc[arm][ai] += 1;
            tim[arm][ti] += 1;
        }
        acc.iter().chain(&tim).flatten().map(|n| n * n).sum()
    };
    let mut best = cost(&owner);
    for _ in 0..64 {
        let mut improved = false;
        for i in 0..total {
            for j in i + 1..total {
                if owner[i] == owner[j] {
                    continue;
                }
                owner.swap(i, j);
                let c = cost(&owner);
                if c < best {
                    best = c;
                    improved = true;
                } else {
                    owner.swap(i, j);
                }
            }
        }
        if !improved {
            break;
        }
    }
    let mut next = vec![0usize; k];
    let mut out = Vec::with_capacity(total);
    for (&arm, &(day, ti, ai)) in owner.iter().zip(&cells) {
        let date = start.checked_add(jiff::Span::new().days(day as i64)).map_err(|e| e.to_string())?;
        out.push(Planned { arm, variant: arms[arm][next[arm]], account: accounts[ai], date: date.to_string(), time: times[ti].clone() });
        next[arm] += 1;
    }
    Ok(out)
}

/// A planned post with its verdict.
struct Checked {
    planned: Planned,
    at: Option<(i64, u8)>,
    reason: Option<String>,
}

/// Each planned post against the clock and the owner's rules, in order: the calendar as it is now plus the
/// posts of this plan before it. Reads only; nothing is stored.
fn check_posts(st: &Store, spec: &Spec, planned: Vec<Planned>, now: i64) -> Result<Vec<Checked>, String> {
    let tz = parse_zone(&spec.time_zone)?;
    let mut existing: Vec<Slot> = st.list_slots().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for p in planned {
        let mut checked = Checked { planned: p, at: None, reason: None };
        let verdict: Result<(), String> = (|| {
            let (at, hour) = local_to_utc(&tz, &checked.planned.date, &checked.planned.time)?;
            checked.at = Some((at, hour));
            if at < now - 60 {
                return Err("Pick a time in the future.".into());
            }
            let account = st.get_account(checked.planned.account).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
            let variant = st.get_variant(checked.planned.variant).map_err(|e| e.to_string())?.ok_or("There is no such variant.")?;
            let new = NewSlot { account: account.handle.clone(), at, local_hour: hour, title: variant.title.clone(), project_dir: "/preview".into(), output: "/preview.mp4".into() };
            check_rules(&crate::flow::RULES, &existing, &new).map_err(|v| format!("rule {}: {}", v.rule.name(), v.message))?;
            existing.push(Slot { id: 0, account: new.account, at, local_hour: hour, title: new.title, project_dir: new.project_dir, output: new.output, state: SlotState::Planned, reason: None, job_id: None });
            Ok(())
        })();
        checked.reason = verdict.err();
        out.push(checked);
    }
    Ok(out)
}

fn plan_of(spec: &Spec) -> Result<Vec<Planned>, String> {
    let arms: Vec<Vec<i64>> = spec.arms.iter().map(|a| a.variant_ids.clone()).collect();
    plan(&arms, &spec.accounts, &spec.times, parse_date(&spec.starts_on, "starts_on")?)
}

/// What `experiment.preview` returns: each post with its verdict and how each arm is spread over accounts and times.
fn preview(st: &Store, spec: &Spec, now: i64) -> Result<Value, String> {
    let checked = check_posts(st, spec, plan_of(spec)?, now)?;
    let rows: Vec<Value> = checked
        .iter()
        .map(|c| {
            let account = st.get_account(c.planned.account).ok().flatten().map(|a| a.handle);
            let title = st.get_variant(c.planned.variant).ok().flatten().map(|v| v.title);
            json!({"arm": c.planned.arm, "label": spec.arms[c.planned.arm].label, "variant_id": c.planned.variant, "variant_title": title,
                   "account_id": c.planned.account, "account": account, "local_date": c.planned.date, "local_time": c.planned.time,
                   "at": c.at.map(|a| a.0), "local_hour": c.at.map(|a| a.1), "verdict": if c.reason.is_none() { "ok" } else { "refused" }, "reason": c.reason})
        })
        .collect();
    let arms: Vec<Value> = spec
        .arms
        .iter()
        .enumerate()
        .map(|(i, arm)| {
            let mine: Vec<&Checked> = checked.iter().filter(|c| c.planned.arm == i).collect();
            let accounts: Vec<Value> = spec
                .accounts
                .iter()
                .map(|id| json!({"account_id": id, "account": st.get_account(*id).ok().flatten().map(|a| a.handle), "posts": mine.iter().filter(|c| c.planned.account == *id).count()}))
                .collect();
            let times: Vec<Value> = spec.times.iter().map(|t| json!({"local_time": t, "posts": mine.iter().filter(|c| &c.planned.time == t).count()})).collect();
            json!({"label": arm.label, "posts": mine.len(), "accounts": accounts, "times": times})
        })
        .collect();
    Ok(json!({"posts": rows, "total": checked.len(), "ok": checked.iter().all(|c| c.reason.is_none()), "arms": arms}))
}

// ---------------------------------------------------------------- create --

/// Withdraw `slots` and let the variants of the cancelled ones go back to approved. Returns how many
/// were cancelled and how many rendered ones stay but no longer post by themselves.
fn release_slots(st: &Store, slots: &[i64], reason: &str) -> (usize, usize) {
    let (mut cancelled, mut disarmed) = (0, 0);
    for slot in slots {
        match st.withdraw_slot(*slot, reason) {
            Withdrawn::Cancelled => cancelled += 1,
            Withdrawn::Disarmed => disarmed += 1,
            Withdrawn::Left => {}
        }
    }
    let _ = st.sync_variants_from_slots();
    (cancelled, disarmed)
}

/// The slots made so far by a `create`; given back (cancelled, variants freed) unless kept, also when a panic unwinds.
struct Made<'a> {
    store: &'a Shared,
    slots: Vec<i64>,
    keep: bool,
}

impl Drop for Made<'_> {
    fn drop(&mut self) {
        if !self.keep {
            release_slots(&lock(self.store), &self.slots, "Cancelled: the experiment could not be scheduled in full.");
        }
    }
}

fn create(store: &Shared, ws: i64, spec: &Spec, now: i64) -> Result<Value, String> {
    let checked = {
        let st = lock(store);
        check_posts(&st, spec, plan_of(spec)?, now)?
    };
    for c in &checked {
        if let Some(why) = &c.reason {
            let account = lock(store).get_account(c.planned.account).ok().flatten().map(|a| a.handle).unwrap_or_default();
            return Err(format!("{account} on {} {}: {why}", c.planned.date, c.planned.time));
        }
    }
    // Every post goes through the one scheduling code; any failure takes back what was made.
    let mut made = Made { store, slots: Vec::new(), keep: false };
    let mut posts = Vec::new();
    for c in &checked {
        let (at, hour) = c.at.ok_or("The time could not be resolved.")?;
        let slot = schedule_variant(store, ws, c.planned.variant, c.planned.account, at, hour, spec.auto_publish.clone(), now).map_err(|why| {
            let account = lock(store).get_account(c.planned.account).ok().flatten().map(|a| a.handle).unwrap_or_default();
            format!("{account} on {} {}: {why}", c.planned.date, c.planned.time)
        })?;
        let slot_id = slot["slot_id"].as_i64().ok_or("The slot was not created.")?;
        made.slots.push(slot_id);
        posts.push(ExpPost { id: 0, experiment_id: 0, arm: c.planned.arm as i64, variant_id: c.planned.variant, account_id: c.planned.account, local_date: c.planned.date.clone(), local_time: c.planned.time.clone(), slot_id });
    }
    let e = Experiment {
        id: 0, workspace: ws, name: spec.name.clone(), arms: spec.arms.clone(), accounts: spec.accounts.clone(), times: spec.times.clone(), starts_on: spec.starts_on.clone(),
        time_zone: spec.time_zone.clone(), metric: spec.metric.clone(), auto_publish: spec.auto_publish.clone(), created_at: now, cancelled_at: None, promote_jobs: vec![],
    };
    let id = lock(store).insert_experiment(&e, &posts)?;
    made.keep = true;
    Ok(json!({"id": id, "posts": posts.len()}))
}

// --------------------------------------------------------------- results --

struct PostResult {
    post: ExpPost,
    state: String,
    at: Option<i64>,
    local_hour: Option<u8>,
    visibility: &'static str,
    numbers: Option<crate::store::Snapshot>,
    title: String,
    account: String,
}

impl PostResult {
    fn cancelled(&self) -> bool {
        self.state == "cancelled" || self.state == "gone"
    }

    /// Nothing more will come of this post: measured, private, never tracked, failed or missed.
    fn resolved(&self) -> bool {
        self.numbers.is_some() || matches!(self.visibility, "private" | "untracked") || matches!(self.state.as_str(), "failed" | "missed")
    }

    /// (likes + comments + shares) / views; none while the post has no views.
    fn engagement(&self) -> Option<f64> {
        self.numbers.as_ref().filter(|n| n.views > 0).map(|n| (n.likes + n.comments + n.shares) as f64 / n.views as f64)
    }
}

struct ArmResult {
    label: String,
    variant_ids: Vec<i64>,
    posts: Vec<usize>,
    measured: usize,
    mean_views: Option<f64>,
    mean_engagement: Option<f64>,
}

struct Verdict {
    metric: String,
    leader: Option<usize>,
    lift: Option<f64>,
    confidence: &'static str,
    reason: Option<String>,
}

struct Report {
    posts: Vec<PostResult>,
    arms: Vec<ArmResult>,
    finished: bool,
    verdict: Verdict,
}

fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() { None } else { Some(values.iter().sum::<f64>() / values.len() as f64) }
}

fn report(st: &Store, e: &Experiment) -> Report {
    let posts: Vec<PostResult> = st
        .experiment_posts(e.id)
        .unwrap_or_default()
        .into_iter()
        .map(|post| {
            let slot = st.get_slot(post.slot_id).ok().flatten();
            let visibility = match st.slot_posts(post.slot_id).ok().flatten() {
                Some((v, _)) => match v.as_str() {
                    "public" => "public",
                    "private" => "private",
                    _ => "pending",
                },
                None if st.slot_has_completed_publish(post.slot_id).unwrap_or(false) => "untracked",
                None => "none",
            };
            // A rendered post whose publish failed for good stays `ready`: nothing more will come of it.
            let dead = slot.as_ref().is_some_and(|s| s.state == SlotState::Ready)
                && st.latest_publish(post.slot_id).ok().flatten().is_some_and(|p| p.status == "failed" && !p.retry);
            PostResult {
                state: if dead { "failed".into() } else { slot.as_ref().map_or("gone".into(), |s| s.state.as_str().to_owned()) },
                at: slot.as_ref().map(|s| s.at),
                local_hour: slot.as_ref().map(|s| s.local_hour),
                visibility,
                numbers: st.slot_day_numbers(post.slot_id).ok().flatten(),
                title: st.get_variant(post.variant_id).ok().flatten().map_or_else(String::new, |v| v.title),
                account: st.get_account(post.account_id).ok().flatten().map_or_else(String::new, |a| a.handle),
                post,
            }
        })
        .collect();
    let arms: Vec<ArmResult> = e
        .arms
        .iter()
        .enumerate()
        .map(|(i, arm)| {
            let own: Vec<usize> = (0..posts.len()).filter(|&p| posts[p].post.arm == i as i64 && !posts[p].cancelled()).collect();
            let measured: Vec<&PostResult> = own.iter().map(|&p| &posts[p]).filter(|p| p.numbers.is_some()).collect();
            let views: Vec<f64> = measured.iter().filter_map(|p| p.numbers.as_ref()).map(|n| n.views as f64).collect();
            let rates: Vec<f64> = measured.iter().filter_map(|p| p.engagement()).collect();
            ArmResult { label: arm.label.clone(), variant_ids: arm.variant_ids.clone(), posts: own, measured: measured.len(), mean_views: mean(&views), mean_engagement: mean(&rates) }
        })
        .collect();
    let finished = posts.iter().filter(|p| !p.cancelled()).all(PostResult::resolved);
    let verdict = verdict(&e.metric, &arms);
    Report { posts, arms, finished, verdict }
}

/// The leader and how sure we are, from the arms' means on the chosen metric. Never a number that is not there.
fn verdict(metric: &str, arms: &[ArmResult]) -> Verdict {
    let none = |reason: String| Verdict { metric: metric.to_owned(), leader: None, lift: None, confidence: "inconclusive", reason: Some(reason) };
    let fewest = arms.iter().map(|a| a.measured).min().unwrap_or(0);
    if fewest < 2 {
        return none(format!("Every arm needs at least 2 measured posts (the smallest has {fewest})."));
    }
    let value = |a: &ArmResult| if metric == "engagement" { a.mean_engagement } else { a.mean_views };
    let Some(mut ranked) = arms.iter().enumerate().map(|(i, a)| value(a).map(|v| (i, v))).collect::<Option<Vec<(usize, f64)>>>() else {
        return none("An arm has no engagement rate yet (its posts have no views).".into());
    };
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    let ((leader, top), (_, second)) = (ranked[0], ranked[1]);
    if (top - second).abs() <= f64::EPSILON * top.abs().max(1.0) {
        return none("The two best arms are tied.".into());
    }
    if second <= 0.0 {
        return Verdict { metric: metric.to_owned(), leader: Some(leader), lift: None, confidence: "inconclusive", reason: Some("The runner-up's mean is 0, so no lift can be computed.".into()) };
    }
    let lift = top / second - 1.0;
    let confidence = if lift >= LIFT_CLEAR - EPS && fewest >= 3 {
        "clear"
    } else if lift >= LIFT_LIKELY - EPS {
        "likely"
    } else {
        "inconclusive"
    };
    Verdict { metric: metric.to_owned(), leader: Some(leader), lift: Some(lift), confidence, reason: None }
}

fn round(x: f64, places: i32) -> f64 {
    let m = 10f64.powi(places);
    (x * m).round() / m
}

fn verdict_json(v: &Verdict, arms: &[ArmResult]) -> Value {
    json!({"metric": v.metric, "leader": v.leader.map(|i| arms[i].label.clone()), "lift": v.lift.map(|l| round(l, 4)), "confidence": v.confidence, "reason": v.reason})
}

fn post_json(p: &PostResult) -> Value {
    let n = p.numbers.as_ref();
    json!({"id": p.post.id, "slot_id": p.post.slot_id, "variant_id": p.post.variant_id, "variant_title": p.title, "account_id": p.post.account_id, "account": p.account,
           "local_date": p.post.local_date, "local_time": p.post.local_time, "at": p.at, "local_hour": p.local_hour, "state": p.state, "visibility": p.visibility,
           "measured": n.is_some(), "views": n.map(|n| n.views), "likes": n.map(|n| n.likes), "comments": n.map(|n| n.comments), "shares": n.map(|n| n.shares),
           "engagement": p.engagement().map(|r| round(r, 6))})
}

fn status(e: &Experiment, r: &Report) -> &'static str {
    if e.cancelled_at.is_some() { "cancelled" } else if r.finished { "finished" } else { "running" }
}

fn experiment_json(e: &Experiment, r: &Report) -> Value {
    let arms: Vec<Value> = r
        .arms
        .iter()
        .map(|a| {
            json!({"label": a.label, "variant_ids": a.variant_ids, "posts": a.posts.len(), "measured": a.measured,
                   "mean_views": a.mean_views.map(|v| round(v, 2)), "mean_engagement": a.mean_engagement.map(|v| round(v, 6)),
                   "results": r.posts.iter().filter(|p| p.post.arm >= 0 && r.arms[p.post.arm as usize].label == a.label).map(post_json).collect::<Vec<_>>()})
        })
        .collect();
    json!({"id": e.id, "name": e.name, "accounts": e.accounts, "times": e.times, "starts_on": e.starts_on, "time_zone": e.time_zone, "metric": e.metric,
           "auto_publish": e.auto_publish, "created_at": e.created_at, "cancelled": e.cancelled_at.is_some(), "status": status(e, r),
           "arms": arms, "verdict": verdict_json(&r.verdict, &r.arms), "promote_jobs": e.promote_jobs})
}

fn summary_json(e: &Experiment, r: &Report) -> Value {
    let v = verdict_json(&r.verdict, &r.arms);
    json!({"id": e.id, "name": e.name, "metric": e.metric, "created_at": e.created_at, "cancelled": e.cancelled_at.is_some(), "status": status(e, r),
           "arms": e.arms.len(), "posts": r.arms.iter().map(|a| a.posts.len()).sum::<usize>(), "measured": r.arms.iter().map(|a| a.measured).sum::<usize>(),
           "verdict": {"leader": v["leader"], "lift": v["lift"], "confidence": v["confidence"]}})
}

/// What to tell the owner once the experiment has finished; `None` until then.
pub fn finished_notice(st: &Store, e: &Experiment) -> Option<String> {
    let r = report(st, e);
    if status(e, &r) != "finished" {
        return None;
    }
    let v = &r.verdict;
    let said = match (v.leader, v.lift) {
        (Some(leader), Some(lift)) => format!("{} leads by {:+.0}% in {} at 24 h ({}).", r.arms[leader].label, lift * 100.0, v.metric, v.confidence),
        _ => format!("{}. {}", v.confidence, v.reason.as_deref().unwrap_or_default()),
    };
    Some(format!("{}: {said}", e.name))
}

// -------------------------------------------------------------- learning --

/// A finished experiment whose verdict is likely or clear, for the learning block.
pub struct Learned {
    pub name: String,
    pub leader: String,
    pub lift_percent: i64,
    pub metric: String,
    pub confidence: &'static str,
}

/// The workspace's most recent finished experiments with a `likely` or `clear` verdict (at most three).
pub fn learned(st: &Store, ws: i64) -> Vec<Learned> {
    let mut out = Vec::new();
    for e in st.list_experiments(ws).unwrap_or_default().iter().rev() {
        if e.cancelled_at.is_some() {
            continue;
        }
        let r = report(st, e);
        if let (true, Some(leader), Some(lift), "likely" | "clear") = (r.finished, r.verdict.leader, r.verdict.lift, r.verdict.confidence) {
            out.push(Learned { name: e.name.clone(), leader: r.arms[leader].label.clone(), lift_percent: (lift * 100.0).round() as i64, metric: e.metric.clone(), confidence: r.verdict.confidence });
            if out.len() == LEARNED_MAX {
                break;
            }
        }
    }
    out
}

// --------------------------------------------------------------- promote --

fn clip(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max - 1).collect::<String>()) }
}

/// The reference the Variant writer is given: the briefs of the leader's variants. Bounded.
fn winners_block(st: &Store, e: &Experiment, r: &Report, leader: usize) -> String {
    let lift = r.verdict.lift.map_or_else(String::new, |l| format!(" led by {:+.0}% in {} at 24 h", l * 100.0, e.metric));
    let mut out = format!("Winners of the experiment \"{}\" (arm \"{}\"{lift}). Write new variants in the spirit of these winners; do not copy them:\n", clip(&e.name, 60), clip(&e.arms[leader].label, 40));
    for id in e.arms[leader].variant_ids.iter().take(WINNERS_MAX) {
        let Some(v) = st.get_variant(*id).ok().flatten() else { continue };
        let beats: Vec<&str> = v.brief["beats"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let line = clip(&format!("- \"{}\": hook: {}; beats: {}", v.title, v.brief["hook"].as_str().unwrap_or(""), beats.join(" / ")), WINNERS_LINE_CHARS);
        if out.chars().count() + line.chars().count() + 1 > WINNERS_BLOCK_CHARS {
            break;
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.trim_end().to_owned()
}

// -------------------------------------------------------------- commands --

/// The `experiment.*` commands. `o` has no `workspace` (the caller took it).
pub fn command(store: &Shared, runner: &Runner, ws: i64, name: &str, o: &Map<String, Value>, now: i64) -> Result<Value, String> {
    let id_of = |o: &Map<String, Value>| -> Result<i64, String> {
        let id = o.get("id").and_then(Value::as_i64).ok_or("id must be an integer")?;
        mine(store, ws, Owned::Experiment, id, "There is no such experiment.")?;
        Ok(id)
    };
    let get = |id: i64| lock(store).get_experiment(id).map_err(|e| e.to_string())?.ok_or_else(|| "There is no such experiment.".to_owned());
    match name {
        "experiment.preview" => {
            let spec = parse_spec(store, ws, o, now)?;
            preview(&lock(store), &spec, now)
        }
        "experiment.create" => {
            let spec = parse_spec(store, ws, o, now)?;
            create(store, ws, &spec, now)
        }
        "experiment.list" => {
            only(o, &[])?;
            let st = lock(store);
            let all = st.list_experiments(ws).map_err(|e| e.to_string())?;
            Ok(json!({"experiments": all.iter().map(|e| summary_json(e, &report(&st, e))).collect::<Vec<_>>()}))
        }
        "experiment.get" => {
            only(o, &["id"])?;
            let e = get(id_of(o)?)?;
            Ok(experiment_json(&e, &report(&lock(store), &e)))
        }
        "experiment.cancel" => {
            only(o, &["id"])?;
            let e = get(id_of(o)?)?;
            let st = lock(store);
            let slots: Vec<i64> = st.experiment_posts(e.id).map_err(|e| e.to_string())?.iter().map(|p| p.slot_id).collect();
            let (cancelled, disarmed) = release_slots(&st, &slots, "Cancelled with its experiment.");
            st.set_experiment_cancelled(e.id, now).map_err(|e| e.to_string())?;
            Ok(json!({"cancelled": cancelled, "disarmed": disarmed}))
        }
        "experiment.promote" => {
            only(o, &["id", "count"])?;
            let id = id_of(o)?;
            let count = o.get("count").and_then(Value::as_u64).filter(|n| (1..=MAX_PROMOTE).contains(n)).ok_or(format!("count must be 1-{MAX_PROMOTE}."))?;
            let e = get(id)?;
            let (r, block, template) = {
                let st = lock(store);
                if e.cancelled_at.is_some() {
                    return Err("The experiment was cancelled; there is nothing to promote.".into());
                }
                let r = report(&st, &e);
                if !r.finished {
                    return Err("The experiment is still running: every post must be measured at 24 h (or be private, failed or missed) before it can be promoted.".into());
                }
                let Some(leader) = r.verdict.leader else {
                    return Err(format!("There is no leader to promote: {}", r.verdict.reason.as_deref().unwrap_or("the numbers do not name one.")));
                };
                let first = e.arms[leader].variant_ids.first().copied().ok_or("The leader has no variants.")?;
                let template = st.get_variant(first).map_err(|e| e.to_string())?.ok_or("The leader's variant is gone.")?.template_id;
                let block = winners_block(&st, &e, &r, leader);
                (r, block, template)
            };
            drop(r);
            let job = start_variants_with(store, runner, ws, template, count, Some(block), now)?;
            let _ = lock(store).add_promote_job(id, job);
            Ok(json!({"job": job}))
        }
        _ => Err("unknown command".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{command as rpc_command, set_data_dir};
    use crate::store::DEFAULT_WORKSPACE as WS;
    use pusher_core::models::{Assignment, ModelError, ModelRunner, Provider, Reply, Request, Role, Usage};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const DAY: i64 = 86_400;
    /// Far enough ahead that every post is in the future whatever today is.
    const START: &str = "2040-03-02";

    /// Writes ten variants per request and remembers the prompts.
    struct Writer {
        calls: AtomicUsize,
        prompts: Mutex<Vec<String>>,
    }

    impl ModelRunner for Writer {
        fn run(&self, r: &Request) -> Result<Reply, ModelError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            self.prompts.lock().unwrap().push(r.prompt.clone());
            let value = json!({"variants": (0..10).map(|i| json!({"title": format!("Gen {n}-{i}"), "hook": "h", "beats": ["b"]})).collect::<Vec<_>>()});
            Ok(Reply { value, usage: Usage { input_tokens: 10, output_tokens: 5, ..Usage::default() } })
        }
    }

    struct Env {
        s: Shared,
        runner: Runner,
        writer: Arc<Writer>,
        template: i64,
        accounts: Vec<i64>,
        dir: std::path::PathBuf,
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn env(tag: &str, n_accounts: usize) -> Env {
        let serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("pusher-experiment-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        set_data_dir(dir.clone());
        let img = dir.join("media").join("neon.png");
        std::fs::write(&img, b"png").unwrap();
        let s: Shared = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let template = lock(&s).create_template(WS, "Night montage", "", &[img.to_string_lossy().into_owned()], 1).unwrap();
        let accounts = (0..n_accounts)
            .map(|i| {
                let a = lock(&s).add_account(&format!("@acct{i}"), "", 0, 1).unwrap();
                lock(&s).link_account(WS, a).unwrap();
                a
            })
            .collect();
        let writer = Arc::new(Writer { calls: AtomicUsize::new(0), prompts: Mutex::default() });
        let runner: Runner = writer.clone();
        Env { s, runner, writer, template, accounts, dir, _serial: serial }
    }

    /// `n` approved variants of the template, titled `<prefix>1..n`.
    fn variants(e: &Env, prefix: &str, n: usize) -> Vec<i64> {
        let items: Vec<(String, Value)> = (1..=n).map(|i| (format!("{prefix}{i}"), json!({"hook": format!("hook of {prefix}{i}"), "beats": ["b"], "media": []}))).collect();
        let ids = lock(&e.s).add_variants(e.template, &items, 1).unwrap();
        for id in &ids {
            lock(&e.s).set_variant_status(*id, "approved").unwrap();
        }
        ids
    }

    /// The public interface: a command name and a JSON body, exactly as the socket carries them.
    fn rpc(e: &Env, name: &str, body: Value) -> Result<Value, String> {
        rpc_command(&e.s, &e.runner, name, &body.to_string()).expect("a flow command")
    }

    /// Two arms (A, B) of `n` variants each over the first `accounts` accounts and two hours.
    fn spec(e: &Env, a: &[i64], b: &[i64], accounts: usize, extra: Value) -> Value {
        let mut body = json!({"name": "Hook test", "arms": [{"label": "A", "variant_ids": a}, {"label": "B", "variant_ids": b}],
                              "accounts": &e.accounts[..accounts], "times": ["18:00", "21:00"], "time_zone": "UTC", "starts_on": START});
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    }

    /// Everything a refused request must leave alone: experiments, slots, and the variants' statuses.
    fn untouched(e: &Env, ids: &[i64]) {
        assert!(lock(&e.s).list_experiments(WS).unwrap().is_empty(), "no experiment");
        assert!(lock(&e.s).list_slots().unwrap().is_empty(), "no slot");
        for id in ids {
            let v = lock(&e.s).get_variant(*id).unwrap().unwrap();
            assert_eq!((v.status.as_str(), v.slot_id), ("approved", None), "variant {id} is still free");
        }
    }

    /// Give the slot a completed, public publish and a snapshot at 24 h with these numbers.
    fn measure(e: &Env, slot: i64, views: i64, likes: i64) {
        let post_id = 10_000 + slot;
        let s = lock(&e.s).get_slot(slot).unwrap().unwrap();
        let account = lock(&e.s).account_by_handle(&s.account).unwrap().unwrap().id;
        let publish = lock(&e.s).begin_publish(slot, account, "PUBLIC_TO_EVERYONE", "", s.at).unwrap();
        lock(&e.s).set_publish(publish, "complete", Some("v~1"), None, false, s.at).unwrap();
        lock(&e.s).begin_post_tracking(publish, s.at, s.at + 60, &[post_id]).unwrap();
        lock(&e.s).add_video_snapshot(post_id, s.at + DAY, views, likes, 0, 0).unwrap();
    }

    /// The slot ids of an experiment's posts per arm index.
    fn slots_of(e: &Env, id: i64) -> Vec<(i64, i64, i64)> {
        lock(&e.s).experiment_posts(id).unwrap().iter().map(|p| (p.arm, p.variant_id, p.slot_id)).collect()
    }

    /// Create and measure a 2x3 experiment: arm A's posts got `a` views, arm B's `b`.
    fn measured(e: &Env, a: [i64; 3], b: [i64; 3], extra: Value) -> i64 {
        let va = variants(e, "A", 3);
        let vb = variants(e, "B", 3);
        let id = rpc(e, "experiment.create", spec(e, &va, &vb, 1, extra)).unwrap()["id"].as_i64().unwrap();
        let (mut ia, mut ib) = (0, 0);
        for (arm, _, slot) in slots_of(e, id) {
            let views = if arm == 0 { ia += 1; a[ia - 1] } else { ib += 1; b[ib - 1] };
            measure(e, slot, views, views / 10);
        }
        id
    }

    #[test]
    fn s3_a_finished_experiment_is_told_once_with_its_verdict() {
        let e = env("alert-finished", 1);
        let told = || crate::notify::sent().into_iter().filter(|(t, b)| *t == "Experiment finished" && b.contains("Alert test")).map(|(_, b)| b).collect::<Vec<_>>();
        let va = variants(&e, "A", 3);
        let vb = variants(&e, "B", 3);
        let id = rpc(&e, "experiment.create", spec(&e, &va, &vb, 1, json!({"name": "Alert test"}))).unwrap()["id"].as_i64().unwrap();
        crate::alerts::check(&e.s, None, 1);
        assert!(told().is_empty(), "still running");
        for (arm, _, slot) in slots_of(&e, id) {
            measure(&e, slot, if arm == 0 { 100 } else { 200 }, 1);
        }
        crate::alerts::check(&e.s, None, 2);
        crate::alerts::check(&e.s, None, 3);
        assert_eq!(told(), ["Alert test: B leads by +100% in views at 24 h (clear)."]);
    }

    fn arm<'a>(v: &'a Value, label: &str) -> &'a Value {
        v["arms"].as_array().unwrap().iter().find(|a| a["label"] == label).unwrap()
    }

    fn wait_job(e: &Env, id: i64) -> crate::store::AiJob {
        for _ in 0..300 {
            let j = lock(&e.s).get_ai_job(id).unwrap().unwrap();
            if j.state != "running" && j.state != "queued" {
                return j;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job {id} never finished");
    }

    fn assign_writer(e: &Env) {
        lock(&e.s).set_assignment(&Assignment { role: Role::VariantWriter, provider: Provider::Claude, model: "sonnet".into() }).unwrap();
        lock(&e.s).set_template_state(e.template, "analyzed", Some(&json!({"summary": "s"})), None, 2).unwrap();
    }

    // ------------------------------------------------------- S2 --

    // S2: every invalid request is refused with its reason and creates nothing, by preview and by create alike.
    #[test]
    fn s2_invalid_experiments_are_refused_with_a_reason_and_create_nothing() {
        let e = env("validation", 2);
        let a = variants(&e, "A", 2);
        let b = variants(&e, "B", 2);
        let all: Vec<i64> = a.iter().chain(&b).copied().collect();
        let other = lock(&e.s).create_workspace("Other", None, 1).unwrap();
        let foreign_template = lock(&e.s).create_template(other, "T", "", &[], 1).unwrap();
        let foreign = lock(&e.s).add_variants(foreign_template, &[("F".into(), json!({}))], 1).unwrap()[0];
        lock(&e.s).set_variant_status(foreign, "approved").unwrap();
        let draft = variants(&e, "D", 1)[0];
        lock(&e.s).set_variant_status(draft, "draft").unwrap();
        let unlinked = lock(&e.s).add_account("@loose", "", 0, 1).unwrap();
        let arm = |label: &str, ids: &[i64]| json!({"label": label, "variant_ids": ids});
        let acc = e.accounts.clone();
        let cases: Vec<(Value, String)> = vec![
            (json!({"name": null}), "name is required.".into()),
            (json!({"name": "n".repeat(121)}), "The name must be 1-120 characters on one line.".into()),
            (json!({"name": "a\nb"}), "The name must be 1-120 characters on one line.".into()),
            (json!({"arms": [arm("A", &a)]}), "arms must list 2-4 arms.".into()),
            (json!({"arms": [arm("A", &a), arm("B", &b), arm("C", &[]), arm("D", &[]), arm("E", &[])]}), "arms must list 2-4 arms.".into()),
            (json!({"arms": [arm("A", &a), arm("a", &b)]}), "arm labels must not repeat.".into()),
            (json!({"arms": [arm(" ", &a), arm("B", &b)]}), "An arm label must be 1-60 characters on one line.".into()),
            (json!({"arms": [arm("A", &[]), arm("B", &b)]}), "Each arm needs 1-6 variant_ids.".into()),
            (json!({"arms": [arm("A", &[1, 2, 3, 4, 5, 6, 7]), arm("B", &b)]}), "Each arm needs 1-6 variant_ids.".into()),
            (json!({"arms": [arm("A", &a), arm("B", &[a[0]])]}), format!("Variant {} is listed twice; a variant can be in only one arm, once.", a[0])),
            (json!({"arms": [arm("A", &a), arm("B", &[foreign])]}), "There is no such variant.".into()),
            (json!({"arms": [arm("A", &a), arm("B", &[draft])]}), "Variant \"D1\" is draft; only an approved variant that is not scheduled can be in an experiment.".into()),
            (json!({"accounts": []}), "accounts must list 1-6 accounts.".into()),
            (json!({"accounts": [1, 2, 3, 4, 5, 6, 7]}), "accounts must list 1-6 accounts.".into()),
            (json!({"accounts": [acc[0], acc[0]]}), "accounts must not repeat.".into()),
            (json!({"accounts": [unlinked]}), "@loose is not linked to this workspace.".into()),
            (json!({"accounts": [999]}), "There is no such account.".into()),
            (json!({"times": []}), "times must list 2-6 local times (HH:MM) in different hours.".into()),
            (json!({"times": ["18:00"]}), ONE_HOUR.into()),
            (json!({"times": ["18:00", "18:30"]}), ONE_HOUR.into()),
            (json!({"times": ["18:00", "18:30", "21:00"]}), "times must be in different hours: 18:00 and 18:30 share the hour 18, which the posting rule does not allow back to back.".into()),
            (json!({"times": ["18:00", "18:00"]}), "times must not repeat.".into()),
            (json!({"times": ["18:00", "25:00"]}), "\"25:00\" is not a time written as HH:MM.".into()),
            (json!({"time_zone": "Nowhere/City"}), "Unknown time zone \"Nowhere/City\"; use an IANA name such as Europe/Madrid.".into()),
            (json!({"time_zone": null}), "time_zone is required.".into()),
            (json!({"starts_on": "03/02/2040"}), "starts_on must be a date written as YYYY-MM-DD.".into()),
            (json!({"starts_on": "2001-01-01"}), "starts_on must not be in the past.".into()),
            (json!({"metric": "likes"}), "metric must be \"views\" or \"engagement\".".into()),
            (json!({"auto_publish": {"privacy_level": "EVERYONE"}}), "Choose who can see the post.".into()),
            (json!({"surprise": 1}), "unknown field \"surprise\"".into()),
        ];
        for (extra, want) in cases {
            for name in ["experiment.create", "experiment.preview"] {
                assert_eq!(rpc(&e, name, spec(&e, &a, &b, 2, extra.clone())), Err(want.clone()), "{name} {extra}");
                untouched(&e, &all);
            }
        }
        // A variant that is already scheduled cannot be used either.
        let at = rpc(&e, "variant.schedule", json!({"id": a[0], "account_id": e.accounts[0], "at": 2_300_000_000_i64, "local_hour": 10})).unwrap();
        assert!(at["slot_id"].is_i64());
        let err = rpc(&e, "experiment.create", spec(&e, &a, &b, 2, json!({}))).unwrap_err();
        assert!(err.starts_with("Variant \"A1\" is scheduled;"), "{err}");
        assert!(lock(&e.s).list_experiments(WS).unwrap().is_empty());
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 1, "only the slot of variant.schedule");
        // starts_on defaults to tomorrow and the defaults are views.
        let mut body = spec(&e, &a[1..], &b, 2, json!({}));
        body.as_object_mut().unwrap().remove("starts_on");
        let pre = rpc(&e, "experiment.preview", body).unwrap();
        assert!(pre["total"] == 3 && pre["posts"][0]["local_date"].is_string());
    }

    // ------------------------------------------------------- S3 --

    fn counts(posts: &[Planned], arm: usize, key: impl Fn(&Planned) -> String) -> std::collections::BTreeMap<String, usize> {
        let mut m = std::collections::BTreeMap::new();
        for p in posts.iter().filter(|p| p.arm == arm) {
            *m.entry(key(p)).or_default() += 1;
        }
        m
    }

    // S3: deterministic, every variant once, no account+date+time twice, and each arm gets the same accounts and hours (within one post).
    #[test]
    fn s3_the_plan_is_deterministic_and_balanced_across_arms() {
        let start: jiff::civil::Date = "2040-03-02".parse().unwrap();
        for arms in 2..=4usize {
            for size in 1..=6usize {
                for accounts in 1..=4usize {
                    for times in 2..=3usize {
                        let ids: Vec<Vec<i64>> = (0..arms).map(|a| (0..size).map(|i| (a * 10 + i) as i64).collect()).collect();
                        let acc: Vec<i64> = (100..100 + accounts as i64).collect();
                        let t: Vec<String> = ["09:00", "13:00", "18:00"][..times].iter().map(|s| s.to_string()).collect();
                        let p = plan(&ids, &acc, &t, start).unwrap();
                        let ctx = format!("{arms} arms x {size}, {accounts} accounts, {times} times");
                        assert_eq!(p, plan(&ids, &acc, &t, start).unwrap(), "deterministic: {ctx}");
                        assert_eq!(p.len(), arms * size, "{ctx}");
                        let mut cells = HashSet::new();
                        for x in &p {
                            assert!(cells.insert((x.account, x.date.clone(), x.time.clone())), "no duplicate account+date+time: {ctx}");
                        }
                        let mut used: Vec<i64> = p.iter().map(|x| x.variant).collect();
                        used.sort();
                        let mut want: Vec<i64> = ids.concat();
                        want.sort();
                        assert_eq!(used, want, "every variant exactly once: {ctx}");
                        for key in [|x: &Planned| x.account.to_string(), |x: &Planned| x.time.clone()] {
                            let all: Vec<_> = (0..arms).map(|a| counts(&p, a, key)).collect();
                            let keys: HashSet<&String> = all.iter().flat_map(|m| m.keys()).collect();
                            for k in keys {
                                let n: Vec<usize> = all.iter().map(|m| m.get(k).copied().unwrap_or(0)).collect();
                                assert!(n.iter().max().unwrap() - n.iter().min().unwrap() <= 1, "{k} unevenly shared {n:?}: {ctx}");
                            }
                        }
                        // Consecutive posts of one account never share an hour.
                        for a in &acc {
                            let mine: Vec<&Planned> = p.iter().filter(|x| x.account == *a).collect();
                            assert!(mine.windows(2).all(|w| w[0].time[..2] != w[1].time[..2]), "same hour back to back: {ctx}");
                        }
                    }
                }
            }
        }
        // Posts fill dates one after another from the start.
        let p = plan(&[vec![1, 2, 3], vec![4, 5, 6]], &[7], &["09:00".into(), "13:00".into()], start).unwrap();
        assert_eq!(p.iter().map(|x| x.date.as_str()).collect::<Vec<_>>(), ["2040-03-02", "2040-03-02", "2040-03-03", "2040-03-03", "2040-03-04", "2040-03-04"]);
        assert_eq!(plan(&[vec![], vec![]], &[7], &["09:00".into()], start).unwrap(), vec![]);
        assert!(plan(&[vec![1]], &[], &["09:00".into()], start).is_err());
    }

    // S3: a preview returns the plan with the verdict of each post and stores nothing.
    #[test]
    fn s3_preview_returns_the_plan_with_verdicts_and_stores_nothing() {
        let e = env("preview", 2);
        let a = variants(&e, "A", 2);
        let b = variants(&e, "B", 2);
        let all: Vec<i64> = a.iter().chain(&b).copied().collect();
        let p = rpc(&e, "experiment.preview", spec(&e, &a, &b, 2, json!({}))).unwrap();
        untouched(&e, &all);
        assert_eq!((p["total"].as_i64(), p["ok"].as_bool()), (Some(4), Some(true)));
        let posts = p["posts"].as_array().unwrap();
        assert!(posts.iter().all(|x| x["verdict"] == "ok" && x["local_date"] == START && x["at"].is_i64()));
        for label in ["A", "B"] {
            let arm = arm(&p, label);
            assert_eq!(arm["posts"], 2);
            assert!(arm["accounts"].as_array().unwrap().iter().all(|a| a["posts"] == 1) && arm["times"].as_array().unwrap().iter().all(|t| t["posts"] == 1));
        }
        // The owner's rule: a post at the same hour right after an existing one on that account is refused, and says why.
        let (tz, at) = (parse_zone("UTC").unwrap(), local_to_utc(&parse_zone("UTC").unwrap(), "2040-03-01", "18:00").unwrap());
        let _ = tz;
        lock(&e.s).add_slot(WS, &NewSlot { account: "@acct0".into(), at: at.0, local_hour: at.1, title: "Old".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        let p = rpc(&e, "experiment.preview", spec(&e, &a, &b, 1, json!({}))).unwrap();
        assert_eq!(p["ok"], false);
        let refused: Vec<&Value> = p["posts"].as_array().unwrap().iter().filter(|x| x["verdict"] == "refused").collect();
        assert_eq!(refused.len(), 1);
        assert!(refused[0]["reason"].as_str().unwrap().starts_with("rule "), "{refused:?}");
        let err = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({}))).unwrap_err();
        assert!(err.starts_with("@acct0 on 2040-03-02 18:00: rule "), "{err}");
        assert!(lock(&e.s).list_experiments(WS).unwrap().is_empty());
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 1, "only the old slot");
    }

    // S3: create schedules each post through the code of variant.schedule.
    #[test]
    fn s3_create_schedules_every_post_like_variant_schedule() {
        let e = env("create", 2);
        let a = variants(&e, "A", 2);
        let b = variants(&e, "B", 2);
        let single = variants(&e, "S", 1)[0];
        let auto = json!({"privacy_level": "SELF_ONLY", "disable_comment": false, "disable_duet": false, "disable_stitch": false, "ai_label": true});
        let made = rpc(&e, "experiment.create", spec(&e, &a, &b, 2, json!({"auto_publish": auto}))).unwrap();
        assert_eq!(made["posts"], 4);
        let id = made["id"].as_i64().unwrap();
        let posts = lock(&e.s).experiment_posts(id).unwrap();
        assert_eq!(posts.len(), 4);
        // The same account, date and time never twice; both arms get both accounts.
        let cells: HashSet<_> = posts.iter().map(|p| (p.account_id, p.local_date.clone(), p.local_time.clone())).collect();
        assert_eq!(cells.len(), 4);
        for p in &posts {
            let slot = lock(&e.s).get_slot(p.slot_id).unwrap().unwrap();
            let v = lock(&e.s).get_variant(p.variant_id).unwrap().unwrap();
            let handle = lock(&e.s).get_account(p.account_id).unwrap().unwrap().handle;
            assert_eq!((slot.state, slot.account.as_str(), slot.title.as_str()), (SlotState::Planned, handle.as_str(), v.title.as_str()));
            assert_eq!((v.status.as_str(), v.slot_id), ("scheduled", Some(p.slot_id)));
            assert!(slot.output.to_string_lossy().ends_with(&format!("variant-{}-{}.mp4", p.variant_id, slot.at)));
            assert!(lock(&e.s).slot_auto_publish(p.slot_id).unwrap().is_some_and(|a| a["privacy_level"] == "SELF_ONLY"));
        }
        // Scheduling the same variant again is refused by the shared reservation, as before.
        let again = rpc(&e, "variant.schedule", json!({"id": a[0], "account_id": e.accounts[0], "at": 2_300_000_000_i64, "local_hour": 10}));
        assert!(again.is_err());
        // The experiment is listed, with its arms.
        let got = rpc(&e, "experiment.get", json!({"id": id})).unwrap();
        assert_eq!((got["status"].as_str(), got["metric"].as_str(), got["name"].as_str()), (Some("running"), Some("views"), Some("Hook test")));
        assert_eq!(arm(&got, "A")["posts"], 2);
        assert_eq!(rpc(&e, "experiment.list", json!({})).unwrap()["experiments"][0]["id"], id);
        let _ = single;
    }

    const NOT_A_DRAFT: &str = "Experiment posts must be published directly so they can be measured.";

    // S5 (T8): a draft cannot be measured, so no way of storing or sending one exists for a slot of an experiment.
    #[test]
    fn t8_an_experiment_slot_refuses_draft_mode_everywhere_and_stores_or_sends_nothing() {
        let e = env("nodraft", 1);
        let a = variants(&e, "A", 1);
        let b = variants(&e, "B", 1);
        let all: Vec<i64> = a.iter().chain(&b).copied().collect();
        // Creating with a draft consent is refused whole.
        let draft = json!({"mode": "draft"});
        assert_eq!(rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({"auto_publish": draft}))).unwrap_err(), NOT_A_DRAFT);
        untouched(&e, &all);
        // A direct consent still creates it.
        let direct = json!({"privacy_level": "SELF_ONLY"});
        let id = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({"auto_publish": direct}))).unwrap()["id"].as_i64().unwrap();
        let slot = slots_of(&e, id)[0].2;
        let before = lock(&e.s).slot_auto_publish(slot).unwrap();
        // slot.set_auto_publish with a draft is refused and the old consent stays.
        assert_eq!(rpc(&e, "slot.set_auto_publish", json!({"id": slot, "auto_publish": {"mode": "draft"}})).unwrap_err(), NOT_A_DRAFT);
        assert_eq!(lock(&e.s).slot_auto_publish(slot).unwrap(), before);
        // slot.publish as a draft is refused before anything is sent.
        assert_eq!(rpc(&e, "slot.publish", json!({"id": slot, "mode": "draft"})).unwrap_err(), NOT_A_DRAFT);
        assert_eq!(rpc(&e, "publish.status", json!({"slot_id": slot})).unwrap()["status"], "none");
        // A direct consent can still be changed on the slot.
        rpc(&e, "slot.set_auto_publish", json!({"id": slot, "auto_publish": {"privacy_level": "PUBLIC_TO_EVERYONE"}})).unwrap();
        assert_eq!(lock(&e.s).slot_auto_publish(slot).unwrap().unwrap()["privacy_level"], "PUBLIC_TO_EVERYONE");
        // A slot outside an experiment keeps drafts.
        let single = variants(&e, "S", 1)[0];
        let loose = rpc(&e, "variant.schedule", json!({"id": single, "account_id": e.accounts[0], "at": 2_300_000_000_i64, "local_hour": 10, "auto_publish": {"mode": "draft"}})).unwrap()["slot_id"].as_i64().unwrap();
        assert_eq!(lock(&e.s).slot_auto_publish(loose).unwrap().unwrap()["mode"], "draft");
        rpc(&e, "slot.set_auto_publish", json!({"id": loose, "auto_publish": null})).unwrap();
        rpc(&e, "slot.set_auto_publish", json!({"id": loose, "auto_publish": {"mode": "draft"}})).unwrap();
    }

    // S3: if any post cannot be scheduled, nothing of the experiment is kept.
    #[test]
    fn s3_a_failure_midway_keeps_nothing_and_frees_the_variants() {
        let e = env("rollback", 2);
        let a = variants(&e, "A", 2);
        let mut b = variants(&e, "B", 1);
        // A variant whose template has no media cannot be composed: the failure comes after earlier posts were made.
        let bare = lock(&e.s).create_template(WS, "Bare", "", &[], 1).unwrap();
        let broken = lock(&e.s).add_variants(bare, &[("Broken".into(), json!({"hook": "h", "beats": ["b"], "media": []}))], 1).unwrap()[0];
        lock(&e.s).set_variant_status(broken, "approved").unwrap();
        b.push(broken);
        let all: Vec<i64> = a.iter().chain(&b).copied().collect();
        let posts = plan(&[a.clone(), b.clone()], &e.accounts[..2], &["18:00".into(), "21:00".into()], START.parse().unwrap()).unwrap();
        assert!(posts.iter().position(|p| p.variant == broken).unwrap() > 0, "the broken one is not first, so something was made before it fails");
        let err = rpc(&e, "experiment.create", spec(&e, &a, &b, 2, json!({}))).unwrap_err();
        assert!(err.contains(" on 2040-03-0") && err.contains(": "), "{err}");
        assert!(lock(&e.s).list_experiments(WS).unwrap().is_empty(), "no experiment row");
        assert!(lock(&e.s).list_slots().unwrap().iter().all(|s| s.state == SlotState::Cancelled), "every slot made was cancelled");
        for id in &all {
            let v = lock(&e.s).get_variant(*id).unwrap().unwrap();
            assert_eq!((v.status.as_str(), v.slot_id), ("approved", None), "variant {id} released");
        }
        // And the variants can be used again once the problem is gone.
        let ok = rpc(&e, "experiment.create", spec(&e, &a, &b[..1], 2, json!({}))).unwrap();
        assert_eq!(ok["posts"], 3);
    }

    // ------------------------------------------------------- S4 --

    fn arm_of(label: &str, measured: usize, views: Option<f64>, engagement: Option<f64>) -> ArmResult {
        ArmResult { label: label.into(), variant_ids: vec![], posts: vec![], measured, mean_views: views, mean_engagement: engagement }
    }

    // S4: leader and lift only with 2+ measured posts in every arm; likely at 20%, clear at 50% with 3 per arm.
    #[test]
    fn s4_the_verdict_follows_the_thresholds_exactly() {
        let v = |arms: &[ArmResult]| verdict("views", arms);
        let check = |arms: &[ArmResult], leader: Option<usize>, confidence: &str| {
            let r = v(arms);
            assert_eq!((r.leader, r.confidence), (leader, confidence), "{:?}", r.reason);
            r
        };
        // An arm below 2 measured posts: no leader, no lift, whatever the means.
        let r = check(&[arm_of("A", 5, Some(1000.0), None), arm_of("B", 1, Some(1.0), None)], None, "inconclusive");
        assert!(r.lift.is_none() && r.reason.unwrap().contains("at least 2 measured posts"));
        check(&[arm_of("A", 0, None, None), arm_of("B", 0, None, None)], None, "inconclusive");
        // Under 20%: a leader and the lift, but inconclusive.
        let r = check(&[arm_of("A", 2, Some(119.0), None), arm_of("B", 2, Some(100.0), None)], Some(0), "inconclusive");
        assert!((r.lift.unwrap() - 0.19).abs() < 1e-9);
        // Exactly 20% is likely, with 2 per arm.
        check(&[arm_of("A", 2, Some(100.0), None), arm_of("B", 2, Some(120.0), None)], Some(1), "likely");
        // 50% with 2 per arm is only likely; with 3 per arm it is clear; 49.9% with 3 is likely.
        check(&[arm_of("A", 2, Some(150.0), None), arm_of("B", 2, Some(100.0), None)], Some(0), "likely");
        check(&[arm_of("A", 3, Some(150.0), None), arm_of("B", 3, Some(100.0), None)], Some(0), "clear");
        check(&[arm_of("A", 3, Some(149.9), None), arm_of("B", 3, Some(100.0), None)], Some(0), "likely");
        // One arm at 3 and another at 2 cannot be clear.
        check(&[arm_of("A", 3, Some(300.0), None), arm_of("B", 2, Some(100.0), None)], Some(0), "likely");
        // The lift is against the runner-up, across three arms.
        let r = check(&[arm_of("A", 3, Some(200.0), None), arm_of("B", 3, Some(100.0), None), arm_of("C", 3, Some(190.0), None)], Some(0), "inconclusive");
        assert!((r.lift.unwrap() - (200.0 / 190.0 - 1.0)).abs() < 1e-9);
        // A tie names no leader; a runner-up at 0 gives a leader but no lift.
        let r = check(&[arm_of("A", 2, Some(100.0), None), arm_of("B", 2, Some(100.0), None)], None, "inconclusive");
        assert!(r.lift.is_none());
        let r = check(&[arm_of("A", 2, Some(10.0), None), arm_of("B", 2, Some(0.0), None)], Some(0), "inconclusive");
        assert!(r.lift.is_none() && r.reason.is_some());
        // The engagement metric reads the engagement means.
        let r = verdict("engagement", &[arm_of("A", 3, Some(1.0), Some(0.30)), arm_of("B", 3, Some(999.0), Some(0.10))]);
        assert_eq!((r.leader, r.confidence), (Some(0), "clear"));
        let r = verdict("engagement", &[arm_of("A", 3, Some(1.0), None), arm_of("B", 3, Some(999.0), Some(0.10))]);
        assert_eq!((r.leader, r.confidence), (None, "inconclusive"));
    }

    // S4: status is running until every post is measured or resolved; the per-arm numbers are the stored ones.
    #[test]
    fn s4_results_status_and_verdict_through_the_commands() {
        let e = env("results", 1);
        let a = variants(&e, "A", 3);
        let b = variants(&e, "B", 3);
        let id = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({}))).unwrap()["id"].as_i64().unwrap();
        let before = rpc(&e, "experiment.get", json!({"id": id})).unwrap();
        assert_eq!(before["status"], "running");
        assert_eq!((before["verdict"]["leader"].clone(), before["verdict"]["lift"].clone(), before["verdict"]["confidence"].clone()), (Value::Null, Value::Null, json!("inconclusive")));
        assert_eq!(arm(&before, "A")["measured"], 0);
        assert_eq!(arm(&before, "A")["mean_views"], Value::Null);
        // Measure everything but one post: still running.
        let slots = slots_of(&e, id);
        let (last, rest) = slots.split_last().unwrap();
        let views = |arm: i64, n: usize| if arm == 0 { [100, 200, 300][n % 3] } else { [50, 100, 150][n % 3] };
        let (mut na, mut nb) = (0, 0);
        for (arm_i, _, slot) in rest.iter() {
            let k = if *arm_i == 0 { na += 1; na - 1 } else { nb += 1; nb - 1 };
            measure(&e, *slot, views(*arm_i, k), views(*arm_i, k) / 10);
        }
        let mid = rpc(&e, "experiment.get", json!({"id": id})).unwrap();
        assert_eq!(mid["status"], "running");
        // The last one is private: nothing more will come of it, so the experiment is finished, but it is not counted.
        let s = lock(&e.s).get_slot(last.2).unwrap().unwrap();
        let account = lock(&e.s).account_by_handle(&s.account).unwrap().unwrap().id;
        let publish = lock(&e.s).begin_publish(last.2, account, "SELF_ONLY", "", s.at).unwrap();
        lock(&e.s).set_publish(publish, "complete", Some("v~9"), None, false, s.at).unwrap();
        lock(&e.s).begin_post_tracking(publish, s.at, s.at + 60, &[]).unwrap();
        lock(&e.s).mark_post_private(publish).unwrap();
        let done = rpc(&e, "experiment.get", json!({"id": id})).unwrap();
        assert_eq!(done["status"], "finished");
        let measured_arms: Vec<i64> = ["A", "B"].iter().map(|l| arm(&done, l)["measured"].as_i64().unwrap()).collect();
        assert_eq!(measured_arms.iter().sum::<i64>(), 5, "the private post is not measured");
        let private = done["arms"].as_array().unwrap().iter().flat_map(|a| a["results"].as_array().unwrap()).find(|p| p["slot_id"] == last.2).unwrap();
        assert_eq!((private["visibility"].as_str(), private["measured"].as_bool(), private["views"].clone()), (Some("private"), Some(false), Value::Null));
        // Arm A (100/200/300 -> mean 200 over the posts measured) leads B (50/100/150): lift 100%, but one arm has only 2 measured.
        let (a_arm, b_arm) = (arm(&done, "A"), arm(&done, "B"));
        for x in [a_arm, b_arm] {
            let m = x["measured"].as_i64().unwrap();
            assert!(m >= 2 && x["results"].as_array().unwrap().len() == 3);
        }
        assert_eq!(done["verdict"]["leader"], "A");
        assert_eq!(done["verdict"]["confidence"], if measured_arms.iter().all(|m| *m >= 3) { "clear" } else { "likely" });
        assert_eq!(a_arm["mean_views"].as_f64().unwrap() / b_arm["mean_views"].as_f64().unwrap() - 1.0 > 0.99, true);
        // Engagement is (likes+comments+shares)/views: 10% on every post here.
        assert!((a_arm["mean_engagement"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        // The list carries the same status and verdict in short.
        let list = rpc(&e, "experiment.list", json!({})).unwrap();
        assert_eq!((list["experiments"][0]["status"].as_str(), list["experiments"][0]["verdict"]["leader"].as_str()), (Some("finished"), Some("A")));
    }

    // S4: a failed or missed post also ends the wait; engagement can pick another leader than views.
    #[test]
    fn s4_missed_posts_resolve_and_the_engagement_metric_picks_by_rate() {
        let e = env("engagement", 1);
        // Equal views, but arm B gets more engagement.
        let a = variants(&e, "A", 3);
        let b = variants(&e, "B", 3);
        let id = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({"metric": "engagement"}))).unwrap()["id"].as_i64().unwrap();
        for (arm_i, _, slot) in slots_of(&e, id) {
            measure(&e, slot, 1000, if arm_i == 0 { 10 } else { 100 });
        }
        let got = rpc(&e, "experiment.get", json!({"id": id})).unwrap();
        assert_eq!((got["status"].as_str(), got["verdict"]["leader"].as_str(), got["verdict"]["confidence"].as_str(), got["metric"].as_str()), (Some("finished"), Some("B"), Some("clear"), Some("engagement")));
        assert_eq!(got["verdict"]["lift"], 9.0);
        // A missed post ends the wait.
        let a = variants(&e, "X", 1);
        let b = variants(&e, "Y", 1);
        let id = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({"starts_on": "2040-04-02"}))).unwrap()["id"].as_i64().unwrap();
        let slots = slots_of(&e, id);
        assert_eq!(rpc(&e, "experiment.get", json!({"id": id})).unwrap()["status"], "running");
        for (_, _, slot) in slots {
            lock(&e.s).transition_slot(slot, SlotState::Missed, Some("missed")).unwrap();
        }
        let got = rpc(&e, "experiment.get", json!({"id": id})).unwrap();
        assert_eq!((got["status"].as_str(), got["verdict"]["leader"].clone()), (Some("finished"), Value::Null));
        assert_eq!(arm(&got, "A")["measured"], 0);
    }

    #[test]
    fn a_rendered_post_stops_posting_by_itself_on_cancel_and_a_dead_publish_finishes_the_experiment() {
        let e = env("disarm", 1);
        let a = variants(&e, "A", 1);
        let b = variants(&e, "B", 1);
        let id = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({"auto_publish": {"privacy_level": "SELF_ONLY"}}))).unwrap()["id"].as_i64().unwrap();
        let slots = slots_of(&e, id);
        let account = lock(&e.s).list_accounts().unwrap()[0].id;
        for (_, _, slot) in &slots {
            lock(&e.s).transition_slot(*slot, SlotState::Creating, None).unwrap();
            lock(&e.s).transition_slot(*slot, SlotState::Ready, None).unwrap();
            let mut st = lock(&e.s);
            let publish = st.begin_publish(*slot, account, "SELF_ONLY", "", 1).unwrap();
            st.set_publish(publish, "failed", None, Some("refused"), false, 2).unwrap();
        }
        assert_eq!(rpc(&e, "experiment.get", json!({"id": id})).unwrap()["status"], "finished");
        assert_eq!(rpc(&e, "experiment.cancel", json!({"id": id})).unwrap(), json!({"cancelled": 0, "disarmed": 2}));
        assert!(slots.iter().all(|(_, _, slot)| lock(&e.s).slot_auto_publish(*slot).unwrap().is_none()));
    }

    // ------------------------------------------------------- S6 --

    // S6: cancel frees what has not rendered and their variants, and keeps what already has numbers.
    #[test]
    fn s6_cancel_releases_planned_slots_and_keeps_measured_posts() {
        let e = env("cancel", 1);
        let a = variants(&e, "A", 2);
        let b = variants(&e, "B", 2);
        let id = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({}))).unwrap()["id"].as_i64().unwrap();
        let slots = slots_of(&e, id);
        // One post is already measured, one is rendering.
        lock(&e.s).transition_slot(slots[0].2, SlotState::Creating, None).unwrap();
        lock(&e.s).transition_slot(slots[0].2, SlotState::Ready, None).unwrap();
        lock(&e.s).transition_slot(slots[0].2, SlotState::Published, None).unwrap();
        measure(&e, slots[0].2, 123, 5);
        lock(&e.s).transition_slot(slots[1].2, SlotState::Creating, None).unwrap();
        lock(&e.s).sync_variants_from_slots().unwrap();
        let out = rpc(&e, "experiment.cancel", json!({"id": id})).unwrap();
        assert_eq!(out["cancelled"], 3);
        for (i, (_, variant, slot)) in slots.iter().enumerate() {
            let s = lock(&e.s).get_slot(*slot).unwrap().unwrap();
            let v = lock(&e.s).get_variant(*variant).unwrap().unwrap();
            match i {
                0 => assert_eq!((s.state, v.status.as_str()), (SlotState::Published, "published")),
                _ => assert_eq!((s.state, v.status.as_str(), v.slot_id), (SlotState::Cancelled, "approved", None)),
            }
        }
        let got = rpc(&e, "experiment.get", json!({"id": id})).unwrap();
        assert_eq!(got["cancelled"], true);
        assert_eq!(got["status"], "cancelled", "a cancelled experiment is never reported as finished");
        let listed = rpc(&e, "experiment.list", json!({})).unwrap();
        assert!(listed.to_string().contains("\"status\":\"cancelled\""), "{listed}");
        let err = rpc(&e, "experiment.promote", json!({"id": id, "count": 1})).unwrap_err();
        assert_eq!(err, "The experiment was cancelled; there is nothing to promote.");
        let kept = got["arms"].as_array().unwrap().iter().flat_map(|a| a["results"].as_array().unwrap()).find(|p| p["slot_id"] == slots[0].2).unwrap().clone();
        assert_eq!((kept["views"].as_i64(), kept["measured"].as_bool()), (Some(123), Some(true)), "its numbers are kept");
        // The freed variants can go into a new experiment; cancelling again changes nothing.
        assert_eq!(rpc(&e, "experiment.cancel", json!({"id": id})).unwrap()["cancelled"], 0);
        let freed: Vec<i64> = slots.iter().skip(1).map(|s| s.1).collect();
        assert_eq!(freed.len(), 3);
        let ok = rpc(&e, "experiment.create", spec(&e, &freed[1..2], &freed[2..], 1, json!({"starts_on": "2040-06-02", "times": ["19:00", "21:00"]}))).unwrap();
        assert_eq!(ok["posts"], 2);
    }

    // S6: an experiment of another workspace is "There is no such experiment.", for every command.
    #[test]
    fn s6_another_workspaces_experiment_does_not_exist() {
        let e = env("isolation", 1);
        let a = variants(&e, "A", 2);
        let b = variants(&e, "B", 2);
        let id = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({}))).unwrap()["id"].as_i64().unwrap();
        let other = lock(&e.s).create_workspace("Other", None, 1).unwrap();
        for (name, body) in [("experiment.get", json!({"id": id})), ("experiment.cancel", json!({"id": id})), ("experiment.promote", json!({"id": id, "count": 2}))] {
            let mut body = body;
            body["workspace"] = json!(other);
            assert_eq!(rpc(&e, name, body), Err("There is no such experiment.".into()), "{name}");
        }
        assert_eq!(rpc(&e, "experiment.get", json!({"id": 9999})), Err("There is no such experiment.".into()));
        assert_eq!(rpc(&e, "experiment.list", json!({"workspace": other})).unwrap()["experiments"], json!([]));
        assert_eq!(rpc(&e, "experiment.list", json!({})).unwrap()["experiments"].as_array().unwrap().len(), 1);
        // The cancel attempt of the other workspace did nothing.
        assert!(slots_of(&e, id).iter().all(|(_, _, s)| lock(&e.s).get_slot(*s).unwrap().unwrap().state == SlotState::Planned));
        // Variants and accounts of this workspace are not usable from the other one.
        let err = rpc(&e, "experiment.preview", {
            let mut body = spec(&e, &a, &b, 1, json!({}));
            body["workspace"] = json!(other);
            body
        });
        assert!(err.is_err());
    }

    // S6: the learning block mentions finished experiments with a likely or clear verdict, and only those.
    #[test]
    fn s6_the_learning_block_mentions_likely_and_clear_experiments_only() {
        {
            let e = env("learning", 1);
            measured(&e, [100, 100, 100], [50, 50, 50], json!({"name": "Hooks"}));
            let block = crate::metrics::what_worked(&lock(&e.s), WS).unwrap();
            assert!(block.contains("Finished experiments") && block.contains("- \"Hooks\": arm \"A\" led by +100% in views (clear)"), "{block}");
            assert!(block.chars().count() <= 1200);
            // Another workspace sees nothing of it.
            let other = lock(&e.s).create_workspace("Other", None, 1).unwrap();
            assert!(crate::metrics::what_worked(&lock(&e.s), other).is_none());
            let mine = learned(&lock(&e.s), WS).len();
            let theirs = learned(&lock(&e.s), other).len();
            assert_eq!((mine, theirs), (1, 0));
        }
        // An inconclusive one adds nothing.
        let e = env("learning2", 1);
        measured(&e, [100, 100, 100], [105, 105, 105], json!({"name": "Flat"}));
        let block = crate::metrics::what_worked(&lock(&e.s), WS).unwrap();
        assert!(!block.contains("Finished experiments") && !block.contains("Flat"), "{block}");
    }

    // S6: at most three experiments are mentioned, the latest first.
    #[test]
    fn s6_at_most_three_experiments_are_mentioned() {
        let e = env("learning-bound", 1);
        for (i, start) in ["2040-03-02", "2040-04-02", "2040-05-02", "2040-06-02"].iter().enumerate() {
            measured(&e, [100, 100, 100], [50, 50, 50], json!({"name": format!("Exp{i}"), "starts_on": start}));
        }
        let names: Vec<String> = learned(&lock(&e.s), WS).into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["Exp3", "Exp2", "Exp1"]);
    }

    // ------------------------------------------------------- S5 --

    // S5: promote needs a finished experiment with a leader, count 1-10; the job is recorded and the writer sees the winners.
    #[test]
    fn s5_promote_starts_a_variants_job_with_the_winners_block() {
        let e = env("promote", 1);
        let id = measured(&e, [300, 300, 300], [100, 100, 100], json!({"name": "Hooks"}));
        // Without a Variant writer the request is refused and nothing is recorded.
        assert!(rpc(&e, "experiment.promote", json!({"id": id, "count": 3})).is_err());
        assert!(lock(&e.s).get_experiment(id).unwrap().unwrap().promote_jobs.is_empty());
        assign_writer(&e);
        for bad in [json!({"id": id, "count": 0}), json!({"id": id, "count": 11}), json!({"id": id}), json!({"id": id, "count": "x"})] {
            assert_eq!(rpc(&e, "experiment.promote", bad), Err("count must be 1-10.".into()));
        }
        assert_eq!(rpc(&e, "experiment.promote", json!({"id": id, "count": 2, "x": 1})), Err("unknown field \"x\"".into()));
        assert_eq!(e.writer.calls.load(Ordering::SeqCst), 0, "nothing was asked of the model for refused requests");
        let job = rpc(&e, "experiment.promote", json!({"id": id, "count": 2})).unwrap()["job"].as_i64().unwrap();
        assert_eq!(wait_job(&e, job).state, "done");
        assert_eq!(rpc(&e, "experiment.get", json!({"id": id})).unwrap()["promote_jobs"], json!([job]));
        let prompts = e.writer.prompts.lock().unwrap().clone();
        assert_eq!(prompts.len(), 1);
        let p = &prompts[0];
        assert!(p.contains("Winners of the experiment \"Hooks\" (arm \"A\" led by +200% in views at 24 h). Write new variants in the spirit of these winners"), "{p}");
        for title in ["A1", "A2", "A3"] {
            assert!(p.contains(&format!("- \"{title}\": hook: hook of {title}; beats: b")), "{title} in {p}");
        }
        assert!(!p.contains("hook of B1"), "the losers are not shown");
        assert!(p.contains("exactly 2 variants"));
        // The new variants belong to the leader's template and usage was recorded.
        assert_eq!(lock(&e.s).list_variants(WS, Some(e.template)).unwrap().len(), 6 + 2);
        assert!(lock(&e.s).usage_summary(0).map(|u| !u.is_empty()).unwrap_or(false));
    }

    // S5: only finished experiments with a leader can be promoted; the block of winners is bounded.
    #[test]
    fn s5_promote_refuses_running_and_leaderless_experiments_and_bounds_the_block() {
        let e = env("promote-refused", 1);
        assign_writer(&e);
        let a = variants(&e, "A", 3);
        let b = variants(&e, "B", 3);
        let running = rpc(&e, "experiment.create", spec(&e, &a, &b, 1, json!({}))).unwrap()["id"].as_i64().unwrap();
        let err = rpc(&e, "experiment.promote", json!({"id": running, "count": 1})).unwrap_err();
        assert!(err.starts_with("The experiment is still running"), "{err}");
        let tied = measured(&e, [100, 100, 100], [100, 100, 100], json!({"starts_on": "2040-04-02"}));
        let err = rpc(&e, "experiment.promote", json!({"id": tied, "count": 1})).unwrap_err();
        assert!(err.starts_with("There is no leader to promote: "), "{err}");
        assert_eq!(e.writer.calls.load(Ordering::SeqCst), 0);
        // Long briefs and titles: each line and the block stay bounded.
        let long = "w ".repeat(400);
        let items: Vec<(String, Value)> = (0..6).map(|i| (format!("Long {i}"), json!({"hook": long, "beats": [long, long], "media": []}))).collect();
        let w = lock(&e.s).add_variants(e.template, &items, 1).unwrap();
        for id in &w {
            lock(&e.s).set_variant_status(*id, "approved").unwrap();
        }
        let l = variants(&e, "L", 6);
        let big = rpc(&e, "experiment.create", {
            let mut body = spec(&e, &w, &l, 1, json!({"starts_on": "2040-05-02", "name": "Big"}));
            body["accounts"] = json!([e.accounts[0]]);
            body
        })
        .unwrap()["id"]
            .as_i64()
            .unwrap();
        for (arm_i, _, slot) in slots_of(&e, big).into_iter().map(|(a, b, c)| (a, b, c)) {
            measure(&e, slot, if arm_i == 0 { 500 } else { 100 }, 0);
        }
        let job = rpc(&e, "experiment.promote", json!({"id": big, "count": 1})).unwrap()["job"].as_i64().unwrap();
        wait_job(&e, job);
        let p = e.writer.prompts.lock().unwrap()[0].clone();
        let start = p.find("Winners of the experiment").unwrap();
        let block: Vec<&str> = p[start..].lines().take_while(|l| !l.is_empty()).collect();
        assert!(block.len() >= 2 && block[1..].iter().all(|l| l.chars().count() <= WINNERS_LINE_CHARS), "{block:?}");
        assert!(block.join("\n").chars().count() <= WINNERS_BLOCK_CHARS);
        assert!(block.len() - 1 <= WINNERS_MAX);
    }

    // ------------------------------------------------------- shared code --

    // The code the experiments share with variant.schedule, campaigns and variants.generate behaves as before.
    #[test]
    fn variant_schedule_variants_generate_and_campaigns_are_unchanged() {
        let e = env("preserve", 1);
        assign_writer(&e);
        let v = variants(&e, "P", 2);
        let at = 2_300_000_000_i64;
        let scheduled = rpc(&e, "variant.schedule", json!({"id": v[0], "account_id": e.accounts[0], "at": at, "local_hour": 10})).unwrap();
        let slot = scheduled["slot_id"].as_i64().unwrap();
        assert_eq!((scheduled["account"].as_str(), scheduled["seconds"].is_number()), (Some("@acct0"), true));
        assert_eq!(lock(&e.s).get_variant(v[0]).unwrap().unwrap().status, "scheduled");
        // The posting rule still refuses the same hour right after.
        let err = rpc(&e, "variant.schedule", json!({"id": v[1], "account_id": e.accounts[0], "at": at + DAY, "local_hour": 10})).unwrap_err();
        assert!(err.starts_with("rule "), "{err}");
        assert_eq!(rpc(&e, "variant.unschedule", json!({"id": v[0]})).map(|_| ()), Ok(()));
        assert_eq!(lock(&e.s).get_slot(slot).unwrap().unwrap().state, SlotState::Cancelled);
        // variants.generate shows the writer no winners block.
        let job = rpc(&e, "variants.generate", json!({"template_id": e.template, "count": 3})).unwrap()["job"].as_i64().unwrap();
        assert_eq!(wait_job(&e, job).state, "done");
        let p = e.writer.prompts.lock().unwrap()[0].clone();
        assert!(p.contains("exactly 3 variants") && !p.contains("Winners of the experiment"), "{p}");
        // A campaign still previews, with its own fields.
        let tomorrow = local_date(&parse_zone("UTC").unwrap(), crate::scheduler::unix_now()).unwrap().tomorrow().unwrap().to_string();
        let pre = rpc(&e, "campaign.preview", json!({"name": "C", "template_id": e.template, "accounts": [e.accounts[0]], "times": ["18:00", "19:00"], "every_days": 1,
                                                  "time_zone": "UTC", "starts_on": tomorrow, "horizon_days": 3})).unwrap();
        let rows = pre["occurrences"].as_array().unwrap();
        assert!(pre["total"].as_i64().unwrap() >= 2 && rows.len() as i64 == pre["total"].as_i64().unwrap());
        assert!(rows.iter().all(|o| ["18:00", "19:00"].contains(&o["local_time"].as_str().unwrap()) && o["verdict"].is_string()), "{rows:?}");
        assert!(lock(&e.s).list_experiments(WS).unwrap().is_empty());
    }
}
