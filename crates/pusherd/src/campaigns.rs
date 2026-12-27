//! Campaigns: a standing instruction ("post a new variant of this template
//! every 2 days at 18:00 on these accounts") that the daemon keeps turning
//! into slots over a rolling horizon.
//!
//! The pieces: `occurrences` (pure: what a campaign wants, given `now`),
//! `extend` (the maintenance step: handle each occurrence once, through
//! `schedule_variant`), the generation of new variants when they run short,
//! and the `campaign.*` commands. Everything that depends on time takes `now`.

use crate::flow::{Runner, Shared, lock, mine, only, parse_auto_publish, schedule_variant, start_variants};
use crate::planner::{local_to_utc, parse_zone};
use crate::store::{Campaign, Occurrence, Owned, Store, Variant};
use pusher_core::slots::{NewSlot, Slot, SlotState, check_rules};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::Mutex;

pub const NO_VARIANT: &str = "no variant available";
pub const PAST: &str = "time already past";
pub const UNLINKED: &str = "account no longer linked";
/// Why a campaign with a single posting hour is refused.
pub const ONE_HOUR: &str = "With one posting hour, every occurrence after the first breaks the rule \"never post at the same hour twice in a row on the same account\". Add a second time at another hour, or use time_mode \"rotate\" with two or more hours.";

/// A campaign is extended at most this often.
const EXTEND_EVERY_SECS: i64 = 60;
/// Occurrences older than this many days are never recorded (a long pause does not backfill).
const LOOKBACK_DAYS: i64 = 7;
/// One variants job per campaign per this many seconds.
const GENERATE_EVERY_SECS: i64 = 86_400;
const MAX_NAME: usize = 120;
const MAX_ACCOUNTS: usize = 10;
const MAX_TIMES: usize = 6;
const MAX_GENERATE: i64 = 10;
const PREVIEW_MAX: usize = 100;
const GET_DEFAULT: usize = 50;
const GET_MAX: usize = 500;
const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const FIELDS: [&str; 14] = [
    "name", "template_id", "accounts", "times", "time_mode", "every_days", "weekdays", "time_zone", "starts_on", "ends_on", "horizon_days", "auto_publish", "auto_generate",
    "auto_approve",
];
const UPDATABLE: [&str; 12] = [
    "id", "name", "accounts", "times", "time_mode", "every_days", "weekdays", "ends_on", "horizon_days", "auto_publish", "auto_generate", "auto_approve",
];

/// Extension, update, pause and remove never run at the same time, so a
/// campaign that was just removed or paused is not extended by a pass that had already started.
static EXTENDING: Mutex<()> = Mutex::new(());

// ------------------------------------------------------------ occurrences --

/// One thing a campaign wants: a local date and time on one account.
#[derive(Debug, Clone, PartialEq)]
pub struct Occ {
    pub date: String,
    pub time: String,
    pub account_id: i64,
    /// (unix seconds, local hour), or why the local time cannot be resolved.
    pub at: Result<(i64, u8), String>,
}

pub(crate) fn local_date(tz: &jiff::tz::TimeZone, ts: i64) -> Result<jiff::civil::Date, String> {
    Ok(jiff::Timestamp::from_second(ts).map_err(|e| e.to_string())?.to_zoned(tz.clone()).date())
}

pub(crate) fn parse_date(text: &str, what: &str) -> Result<jiff::civil::Date, String> {
    if text.len() != 10 {
        return Err(format!("{what} must be a date written as YYYY-MM-DD."));
    }
    text.parse().map_err(|_| format!("{what} must be a date written as YYYY-MM-DD."))
}

/// Whether a campaign wants something on `date` (cadence only).
fn on_cadence(c: &Campaign, starts: jiff::civil::Date, date: jiff::civil::Date) -> Result<bool, String> {
    if let Some(n) = c.every_days {
        let days = date.since(starts).map_err(|e| e.to_string())?.get_days();
        return Ok(n > 0 && i64::from(days) % n == 0);
    }
    let name = WEEKDAYS[date.weekday().to_monday_zero_offset() as usize];
    Ok(c.weekdays.iter().any(|d| d == name))
}

/// Every occurrence of a campaign that is inside its window at `now`: from
/// the start date (but not more than a week back) to the end date or the
/// horizon, in order. Times are local to the campaign's zone, so a daylight
/// saving change moves the UTC instant and not the wall clock; a local time
/// that does not exist exactly once carries its reason in `at`.
pub fn occurrences(c: &Campaign, now: i64) -> Result<Vec<Occ>, String> {
    let tz = parse_zone(&c.time_zone)?;
    let starts = parse_date(&c.starts_on, "starts_on")?;
    let limit = now + c.horizon_days * 86_400;
    let mut upper = local_date(&tz, limit)?;
    if let Some(e) = &c.ends_on {
        upper = upper.min(parse_date(e, "ends_on")?);
    }
    let back = local_date(&tz, now)?.checked_sub(jiff::Span::new().days(LOOKBACK_DAYS)).map_err(|e| e.to_string())?;
    let first = starts.max(back);
    // In `rotate` the n-th matching date since the start takes the n-th time (cyclically).
    let mut ordinal = 0usize;
    if c.time_mode == "rotate" {
        let mut d = starts;
        while d < first {
            ordinal += usize::from(on_cadence(c, starts, d)?);
            d = d.tomorrow().map_err(|e| e.to_string())?;
        }
    }
    let mut day = first;
    let mut out = Vec::new();
    while day <= upper {
        if on_cadence(c, starts, day)? {
            let date = day.to_string();
            let todays: Vec<&String> = if c.time_mode == "rotate" { c.times.get(ordinal % c.times.len().max(1)).into_iter().collect() } else { c.times.iter().collect() };
            ordinal += 1;
            for time in todays {
                for &account_id in &c.accounts {
                    let at = local_to_utc(&tz, &date, time);
                    if at.as_ref().is_ok_and(|(ts, _)| *ts > limit) {
                        continue;
                    }
                    out.push(Occ { date: date.clone(), time: time.clone(), account_id, at });
                }
            }
        }
        day = day.tomorrow().map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// The first candidate whose title is not already taken (compared without case).
fn choose<'a>(candidates: &'a [Variant], taken: &[String]) -> Option<&'a Variant> {
    candidates.iter().find(|v| !taken.contains(&norm(&v.title)))
}

fn norm(title: &str) -> String {
    title.trim().to_lowercase()
}

/// Approved variants of the template that no slot uses, oldest first.
fn available_variants(st: &Store, c: &Campaign) -> Vec<Variant> {
    st.list_variants(c.workspace, Some(c.template_id)).unwrap_or_default().into_iter().filter(|v| v.status == "approved" && v.slot_id.is_none()).collect()
}

/// Titles that other accounts of the campaign already got on this local date.
fn taken_titles(st: &Store, c: &Campaign, date: &str, account: i64) -> Vec<String> {
    st.campaign_occurrences(c.id)
        .unwrap_or_default()
        .iter()
        .filter(|o| o.local_date == date && o.account_id != account && o.outcome == "scheduled")
        .filter_map(|o| o.variant_id)
        .filter_map(|id| st.get_variant(id).ok().flatten())
        .map(|v| norm(&v.title))
        .collect()
}

// ------------------------------------------------------------- extension --

/// The maintenance step: extend every active campaign that was not extended
/// in the last minute. Returns how many were extended.
pub fn extend(store: &Shared, runner: &Runner, now: i64) -> usize {
    let _one_at_a_time = EXTENDING.lock().unwrap_or_else(|e| e.into_inner());
    let due = lock(store).campaigns_due(now, EXTEND_EVERY_SECS).unwrap_or_default();
    for id in &due {
        extend_one(store, runner, *id, now);
        let _ = lock(store).touch_campaign(*id, now);
    }
    due.len()
}

fn extend_one(store: &Shared, runner: &Runner, id: i64, now: i64) {
    let Some(c) = lock(store).get_campaign(id).ok().flatten().filter(|c| c.state == "active") else { return };
    recover_claims(store, &c);
    settle_generation(store, &c);
    if let Ok(wanted) = occurrences(&c, now) {
        for occ in &wanted {
            handle(store, &c, occ, now);
        }
    }
    let reloaded = lock(store).get_campaign(id).ok().flatten();
    if let Some(c) = reloaded {
        maybe_generate(store, runner, &c, now);
    }
}

/// An occurrence left `claimed` by a crash: done if its variant got a slot, else skipped.
fn recover_claims(store: &Shared, c: &Campaign) {
    let st = lock(store);
    for o in st.campaign_occurrences(c.id).unwrap_or_default().iter().filter(|o| o.outcome == "claimed") {
        let slot = o.variant_id.and_then(|v| st.get_variant(v).ok().flatten()).and_then(|v| v.slot_id);
        let _ = match slot {
            Some(s) => st.finish_occurrence(o.id, "scheduled", None, Some(s), o.variant_id),
            None => st.finish_occurrence(o.id, "skipped", Some("interrupted before it finished"), None, None),
        };
    }
}

/// The wall-clock date and time read as UTC: where an unresolvable local time sits on the calendar.
fn nominal(date: &str, time: &str) -> i64 {
    format!("{date}T{time}:00Z").parse::<jiff::Timestamp>().map(|t| t.as_second()).unwrap_or(0)
}

/// Handle one occurrence once: claim its row, then schedule or skip with a reason.
fn handle(store: &Shared, c: &Campaign, occ: &Occ, now: i64) {
    // A local time that does not exist keeps its nominal instant (the wall clock read as UTC), not 0.
    let (at, hour) = occ.at.clone().unwrap_or_else(|_| (nominal(&occ.date, &occ.time), 0));
    let row: Occurrence = {
        let st = lock(store);
        // Handled before (also by an earlier run of the daemon): nothing to do, and nothing written.
        if st.occurrence_by_key(c.id, &occ.date, &occ.time, occ.account_id).ok().flatten().is_some() {
            return;
        }
        // A campaign that writes its own variants does not give up an occurrence for want of one:
        // it waits (unhandled) for the variants being written, until its time passes.
        if c.auto_generate && occ.at.is_ok() && at >= now - 60 && st.is_linked(c.workspace, occ.account_id).unwrap_or(false) {
            if choose(&available_variants(&st, c), &taken_titles(&st, c, &occ.date, occ.account_id)).is_none() {
                return;
            }
        }
        // Taken between the check and now: nothing to do.
        if !st.claim_occurrence(c.id, &occ.date, &occ.time, occ.account_id, at, hour, now).unwrap_or(false) {
            return;
        }
        match st.occurrence_by_key(c.id, &occ.date, &occ.time, occ.account_id) {
            Ok(Some(row)) => row,
            _ => return,
        }
    };
    let finish = |outcome: &str, reason: Option<&str>, slot: Option<i64>, variant: Option<i64>| {
        let _ = lock(store).finish_occurrence(row.id, outcome, reason, slot, variant);
    };
    if let Err(why) = &occ.at {
        return finish("skipped", Some(why), None, None);
    }
    if at < now - 60 {
        return finish("skipped", Some(PAST), None, None);
    }
    let account = {
        let st = lock(store);
        st.get_account(occ.account_id).ok().flatten().filter(|a| st.is_linked(c.workspace, a.id).unwrap_or(false))
    };
    let Some(account) = account else { return finish("skipped", Some(UNLINKED), None, None) };
    for _ in 0..3 {
        let picked = {
            let st = lock(store);
            choose(&available_variants(&st, c), &taken_titles(&st, c, &occ.date, account.id)).map(|v| v.id)
        };
        let Some(variant) = picked else { break };
        let _ = lock(store).set_occurrence_variant(row.id, Some(variant));
        match schedule_variant(store, c.workspace, variant, account.id, at, hour, c.auto_publish.clone(), now) {
            Ok(done) => return finish("scheduled", None, done["slot_id"].as_i64(), Some(variant)),
            Err(why) => {
                // The variant was taken by someone else meanwhile: pick another. Any other failure is the answer.
                let free = lock(store).get_variant(variant).ok().flatten().is_some_and(|v| v.status == "approved" && v.slot_id.is_none());
                if free {
                    return finish("skipped", Some(&why), None, None);
                }
            }
        }
    }
    finish("skipped", Some(NO_VARIANT), None, None)
}

// ------------------------------------------------------------ generation --

/// Occurrences inside the horizon that still lack a variant: not handled yet,
/// or skipped for want of one, and still to come.
fn needed(st: &Store, c: &Campaign, now: i64) -> usize {
    let Ok(wanted) = occurrences(c, now) else { return 0 };
    wanted
        .iter()
        .filter(|o| o.at.as_ref().is_ok_and(|(at, _)| *at >= now))
        .filter(|o| st.is_linked(c.workspace, o.account_id).unwrap_or(false))
        .filter(|o| match st.occurrence_by_key(c.id, &o.date, &o.time, o.account_id).ok().flatten() {
            None => true,
            Some(r) => r.outcome == "skipped" && r.reason.as_deref() == Some(NO_VARIANT),
        })
        .count()
}

/// Whether an active campaign has run out of approved variants (`Some(true)`),
/// has them again (`Some(false)`), or nothing new can be said.
pub fn out_of_variants(st: &Store, c: &Campaign, now: i64) -> Option<bool> {
    if !available_variants(st, c).is_empty() {
        return Some(false);
    }
    if needed(st, c, now) > 0 {
        // Variants being written for it are not a shortage yet.
        return c.gen_job.is_none().then_some(true);
    }
    // A shortage can be over between two looks: the new variant already has its slot.
    let last = st.campaign_occurrences(c.id).ok()?.into_iter().max_by_key(|o| o.id)?;
    (last.outcome == "scheduled").then_some(false)
}

/// A finished variants job: approve its drafts when the campaign says so, or note why it failed.
fn settle_generation(store: &Shared, c: &Campaign) {
    let Some(job) = c.gen_job else { return };
    let st = lock(store);
    match st.get_ai_job(job).ok().flatten() {
        Some(j) if j.state == "queued" || j.state == "running" => {}
        Some(j) if j.state == "done" => {
            if c.auto_approve {
                // Exactly the drafts this job wrote, no others.
                for id in st.draft_variants_of_job(job).unwrap_or_default() {
                    let _ = st.set_variant_status(id, "approved");
                }
            }
            let _ = st.clear_campaign_job(c.id, None);
        }
        other => {
            let why = other.and_then(|j| j.error).unwrap_or_else(|| "the job is gone".into());
            let _ = st.clear_campaign_job(c.id, Some(&format!("The last generation failed: {why}")));
        }
    }
}

/// With `auto_generate`, when approved variants are fewer than the occurrences that need one,
/// start one variants job (at most one running, at most one per 24 h). Without a Variant writer
/// the reason is recorded once and nothing starts.
fn maybe_generate(store: &Shared, runner: &Runner, c: &Campaign, now: i64) {
    if !c.auto_generate || c.gen_job.is_some() {
        return;
    }
    if c.gen_started_at.is_some_and(|t| t <= now && now - t < GENERATE_EVERY_SECS) {
        return;
    }
    let (need, have) = {
        let st = lock(store);
        (needed(&st, c, now), available_variants(&st, c).len())
    };
    if have >= need {
        return;
    }
    let count = ((need - have) as i64).min(MAX_GENERATE) as u64;
    match start_variants(store, runner, c.workspace, c.template_id, count, now) {
        Ok(job) => {
            let _ = lock(store).set_campaign_generation(c.id, job, now);
        }
        Err(why) => {
            let st = lock(store);
            if c.gen_note.as_deref() != Some(&why) {
                let _ = st.set_campaign_note(c.id, Some(&why));
            }
        }
    }
}

// --------------------------------------------------------------- reading --

fn campaign_json(st: &Store, c: &Campaign, now: i64) -> Value {
    json!({"id": c.id, "name": c.name, "template_id": c.template_id, "accounts": c.accounts, "times": c.times, "time_mode": c.time_mode, "every_days": c.every_days,
           "weekdays": if c.every_days.is_some() { Value::Null } else { json!(c.weekdays) }, "time_zone": c.time_zone, "starts_on": c.starts_on,
           "ends_on": c.ends_on, "horizon_days": c.horizon_days, "auto_publish": c.auto_publish, "auto_generate": c.auto_generate,
           "auto_approve": c.auto_approve, "state": c.state, "created_at": c.created_at,
           "needed": needed(st, c, now), "available": available_variants(st, c).len(),
           "generation": {"job": c.gen_job, "last_started_at": c.gen_started_at, "note": c.gen_note}})
}

fn occurrence_json(st: &Store, o: &Occurrence) -> Value {
    let account = st.get_account(o.account_id).ok().flatten().map(|a| a.handle);
    let title = o.variant_id.and_then(|v| st.get_variant(v).ok().flatten()).map(|v| v.title);
    json!({"id": o.id, "local_date": o.local_date, "local_time": o.local_time, "account_id": o.account_id, "account": account, "at": o.at,
           "local_hour": o.local_hour, "outcome": if o.outcome == "claimed" { "pending" } else { o.outcome.as_str() }, "reason": o.reason,
           "slot_id": o.slot_id, "variant_id": o.variant_id, "variant_title": title, "handled_at": o.handled_at})
}

/// What the next occurrences would get, and each rule verdict, storing nothing. Variants and
/// slots are simulated in the order `extend` would take them.
fn preview(st: &Store, c: &Campaign, now: i64) -> Result<Value, String> {
    let tz = parse_zone(&c.time_zone)?;
    let today = local_date(&tz, now)?.to_string();
    let mut candidates = available_variants(st, c);
    let mut existing: Vec<Slot> = st.list_slots().map_err(|e| e.to_string())?;
    // Titles already given on a date: (date, account, title), from the campaign's own scheduled occurrences.
    let mut given: Vec<(String, i64, String)> = Vec::new();
    let mut handled: HashSet<(String, String, i64)> = HashSet::new();
    if c.id != 0 {
        for o in st.campaign_occurrences(c.id).map_err(|e| e.to_string())? {
            handled.insert((o.local_date.clone(), o.local_time.clone(), o.account_id));
            if let (true, Some(v)) = (o.outcome == "scheduled", o.variant_id.and_then(|v| st.get_variant(v).ok().flatten())) {
                given.push((o.local_date, o.account_id, norm(&v.title)));
            }
        }
    }
    let mut rows = Vec::new();
    for occ in occurrences(c, now)? {
        if handled.contains(&(occ.date.clone(), occ.time.clone(), occ.account_id)) {
            continue;
        }
        let upcoming = match &occ.at {
            Ok((at, _)) => *at >= now - 60,
            Err(_) => occ.date >= today,
        };
        if !upcoming {
            continue;
        }
        let account = st.get_account(occ.account_id).map_err(|e| e.to_string())?.filter(|a| st.is_linked(c.workspace, a.id).unwrap_or(false));
        let mut row = json!({"local_date": occ.date, "local_time": occ.time, "account_id": occ.account_id, "account": account.as_ref().map(|a| a.handle.clone()),
                             "at": null, "local_hour": null, "variant_id": null, "variant_title": null, "verdict": "skipped", "reason": null});
        let verdict: Result<(), String> = (|| {
            let (at, hour) = occ.at.clone()?;
            row["at"] = json!(at);
            row["local_hour"] = json!(hour);
            let account = account.as_ref().ok_or(UNLINKED)?;
            let taken: Vec<String> = given.iter().filter(|(d, a, _)| *d == occ.date && *a != account.id).map(|(_, _, t)| t.clone()).collect();
            let variant = choose(&candidates, &taken).ok_or(NO_VARIANT)?.clone();
            row["variant_id"] = json!(variant.id);
            row["variant_title"] = json!(variant.title);
            let new = NewSlot { account: account.handle.clone(), at, local_hour: hour, title: variant.title.clone(), project_dir: "/preview".into(), output: "/preview.mp4".into() };
            check_rules(&crate::flow::RULES, &existing, &new).map_err(|v| format!("rule {}: {}", v.rule.name(), v.message))?;
            existing.push(Slot { id: 0, account: new.account, at, local_hour: hour, title: new.title, project_dir: new.project_dir, output: new.output, state: SlotState::Planned, reason: None, job_id: None });
            candidates.retain(|v| v.id != variant.id);
            given.push((occ.date.clone(), account.id, norm(&variant.title)));
            Ok(())
        })();
        match verdict {
            Ok(()) => row["verdict"] = json!("ok"),
            // A rule clash is a verdict about the slot, not the variant: the variant stays free.
            Err(why) => row["reason"] = json!(why),
        }
        rows.push(row);
    }
    let total = rows.len();
    rows.truncate(PREVIEW_MAX);
    Ok(json!({"occurrences": rows, "total": total}))
}

/// Text for the Planner prompt: the workspace's active campaigns.
pub fn prompt_block(st: &Store, ws: i64) -> String {
    let lines: Vec<String> = st
        .list_campaigns(ws)
        .unwrap_or_default()
        .iter()
        .filter(|c| c.state == "active")
        .map(|c| {
            let cadence = match c.every_days {
                Some(1) => "every day".to_owned(),
                Some(n) => format!("every {n} days"),
                None => format!("on {}", c.weekdays.join(", ")),
            };
            let handles: Vec<String> = c.accounts.iter().filter_map(|a| st.get_account(*a).ok().flatten()).map(|a| a.handle).collect();
            let times = if c.time_mode == "rotate" { format!("rotating through {}", c.times.join(", ")) } else { format!("at {}", c.times.join(", ")) };
            format!("- \"{}\": {cadence} {times} ({}) on {}", c.name, c.time_zone, handles.join(", "))
        })
        .collect();
    if lines.is_empty() { "(none)".into() } else { lines.join("\n") }
}

// ------------------------------------------------------------ validation --

pub(crate) fn clean_time(t: &str) -> Result<String, String> {
    let bad = || format!("{t:?} is not a time written as HH:MM.");
    let b = t.as_bytes();
    if b.len() != 5 || b[2] != b':' || !b.iter().enumerate().all(|(i, c)| i == 2 || c.is_ascii_digit()) {
        return Err(bad());
    }
    let (h, m): (u8, u8) = (t[..2].parse().map_err(|_| bad())?, t[3..].parse().map_err(|_| bad())?);
    if h > 23 || m > 59 { Err(bad()) } else { Ok(t.to_owned()) }
}

fn flag(v: &Value, k: &str) -> Result<bool, String> {
    v.as_bool().ok_or_else(|| format!("{k} must be true or false"))
}

/// Apply the request on top of `base` (a new campaign when `None`) and check the result as a
/// whole. Nothing is stored: the caller stores only what comes back `Ok`.
fn parse_spec(store: &Shared, ws: i64, o: &Map<String, Value>, base: Option<&Campaign>, now: i64) -> Result<Campaign, String> {
    if base.is_none() {
        for k in ["name", "template_id", "accounts", "times", "time_zone"] {
            if o.get(k).is_none_or(Value::is_null) {
                return Err(format!("{k} is required."));
            }
        }
    }
    let mut c = base.cloned().unwrap_or(Campaign {
        id: 0, workspace: ws, name: String::new(), template_id: 0, accounts: vec![], times: vec![], time_mode: "each".into(), every_days: None, weekdays: vec![], time_zone: String::new(),
        starts_on: String::new(), ends_on: None, horizon_days: 14, auto_publish: None, auto_generate: false, auto_approve: false, state: "active".into(),
        created_at: now, last_extended_at: None, gen_job: None, gen_started_at: None, gen_note: None,
    });
    let given = |k: &str| o.get(k).filter(|v| !v.is_null());
    if let Some(v) = o.get("name") {
        let name = v.as_str().ok_or("name must be a string")?.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
            return Err(format!("The name must be 1-{MAX_NAME} characters on one line."));
        }
        c.name = name.to_owned();
    }
    if let Some(v) = given("template_id") {
        let id = v.as_i64().ok_or("template_id must be an integer")?;
        mine(store, ws, Owned::Template, id, "There is no such template.")?;
        c.template_id = id;
    }
    if let Some(v) = given("accounts") {
        let list = v.as_array().ok_or("accounts must be a list")?;
        if list.is_empty() || list.len() > MAX_ACCOUNTS {
            return Err(format!("accounts must list 1-{MAX_ACCOUNTS} accounts."));
        }
        let ids: Vec<i64> = list.iter().map(|x| x.as_i64().ok_or("accounts must be integers")).collect::<Result<_, _>>()?;
        if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err("accounts must not repeat.".into());
        }
        let st = lock(store);
        for id in &ids {
            let a = st.get_account(*id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
            if !st.is_linked(ws, a.id).map_err(|e| e.to_string())? {
                return Err(format!("{} is not linked to this workspace.", a.handle));
            }
        }
        c.accounts = ids;
    }
    if let Some(v) = given("times") {
        let list = v.as_array().ok_or("times must be a list")?;
        if list.is_empty() || list.len() > MAX_TIMES {
            return Err(format!("times must list 1-{MAX_TIMES} local times (HH:MM)."));
        }
        let mut times: Vec<String> = list.iter().map(|x| clean_time(x.as_str().ok_or("times must be strings")?)).collect::<Result<_, _>>()?;
        times.sort();
        if times.windows(2).any(|w| w[0] == w[1]) {
            return Err("times must not repeat.".into());
        }
        c.times = times;
    }
    if let Some(v) = given("time_mode") {
        match v.as_str() {
            Some(m @ ("each" | "rotate")) => c.time_mode = m.to_owned(),
            _ => return Err("time_mode must be \"each\" or \"rotate\".".into()),
        }
    }
    if given("every_days").is_some() && given("weekdays").is_some() {
        return Err("Choose either every_days or weekdays, not both.".into());
    }
    if let Some(v) = given("every_days") {
        let n = v.as_i64().filter(|n| (1..=30).contains(n)).ok_or("every_days must be 1-30.")?;
        (c.every_days, c.weekdays) = (Some(n), vec![]);
    }
    if let Some(v) = given("weekdays") {
        let list = v.as_array().ok_or("weekdays must be a list")?;
        let bad = || format!("weekdays must be a non-empty list of {}.", WEEKDAYS.join(", "));
        let names: Vec<String> = list.iter().map(|x| x.as_str().map(|s| s.trim().to_lowercase()).filter(|s| WEEKDAYS.contains(&s.as_str())).ok_or_else(bad)).collect::<Result<_, _>>()?;
        if names.is_empty() {
            return Err(bad());
        }
        c.weekdays = WEEKDAYS.iter().filter(|d| names.iter().any(|n| n == *d)).map(|d| (*d).to_owned()).collect();
        c.every_days = None;
    }
    if c.every_days.is_none() && c.weekdays.is_empty() {
        return Err("Choose every_days or weekdays.".into());
    }
    if let Some(v) = given("time_zone") {
        c.time_zone = v.as_str().ok_or("time_zone must be a string")?.trim().to_owned();
    }
    let tz = parse_zone(&c.time_zone)?;
    if let Some(v) = given("starts_on") {
        c.starts_on = parse_date(v.as_str().ok_or("starts_on must be a string")?.trim(), "starts_on")?.to_string();
    } else if c.starts_on.is_empty() {
        c.starts_on = local_date(&tz, now)?.to_string();
    }
    if let Some(v) = o.get("ends_on") {
        c.ends_on = match v {
            Value::Null => None,
            v => Some(parse_date(v.as_str().ok_or("ends_on must be a string")?.trim(), "ends_on")?.to_string()),
        };
    }
    if c.ends_on.as_deref().is_some_and(|e| e < c.starts_on.as_str()) {
        return Err("ends_on must not be before starts_on.".into());
    }
    if let Some(v) = given("horizon_days") {
        c.horizon_days = v.as_i64().filter(|n| (1..=30).contains(n)).ok_or("horizon_days must be 1-30.")?;
    }
    if let Some(v) = o.get("auto_publish") {
        c.auto_publish = if v.is_null() { None } else { Some(parse_auto_publish(v)?) };
    }
    if let Some(v) = given("auto_generate") {
        c.auto_generate = flag(v, "auto_generate")?;
    }
    if let Some(v) = given("auto_approve") {
        c.auto_approve = flag(v, "auto_approve")?;
    }
    if c.auto_approve && !c.auto_generate {
        return Err("auto_approve needs auto_generate.".into());
    }
    // Consecutive occurrences of one account would always share the hour: the owner's rule could never hold.
    if c.times.iter().map(|t| &t[..2]).collect::<HashSet<_>>().len() < 2 {
        return Err(ONE_HOUR.into());
    }
    Ok(c)
}

// -------------------------------------------------------------- commands --

fn get_campaign(store: &Shared, id: i64) -> Result<Campaign, String> {
    lock(store).get_campaign(id).map_err(|e| e.to_string())?.ok_or_else(|| "There is no such campaign.".into())
}

/// The `campaign.*` commands. `o` has no `workspace` (the caller took it).
pub fn command(store: &Shared, ws: i64, name: &str, o: &Map<String, Value>, now: i64) -> Result<Value, String> {
    let id_of = |o: &Map<String, Value>| -> Result<i64, String> {
        let id = o.get("id").and_then(Value::as_i64).ok_or("id must be an integer")?;
        mine(store, ws, Owned::Campaign, id, "There is no such campaign.")?;
        Ok(id)
    };
    match name {
        "campaign.create" => {
            only(o, &FIELDS)?;
            let c = parse_spec(store, ws, o, None, now)?;
            lock(store).insert_campaign(&c, now).map(|id| json!({"id": id}))
        }
        "campaign.list" => {
            only(o, &[])?;
            let st = lock(store);
            let all = st.list_campaigns(ws).map_err(|e| e.to_string())?;
            Ok(json!({"campaigns": all.iter().map(|c| campaign_json(&st, c, now)).collect::<Vec<_>>()}))
        }
        "campaign.get" => {
            only(o, &["id", "limit"])?;
            let id = id_of(o)?;
            let limit = match o.get("limit") {
                None | Some(Value::Null) => GET_DEFAULT,
                Some(v) => v.as_u64().filter(|n| (1..=GET_MAX as u64).contains(n)).ok_or(format!("limit must be 1-{GET_MAX}."))? as usize,
            };
            let c = get_campaign(store, id)?;
            let st = lock(store);
            let all = st.campaign_occurrences(id).map_err(|e| e.to_string())?;
            let recent = &all[all.len().saturating_sub(limit)..];
            let mut out = campaign_json(&st, &c, now);
            out["occurrences"] = json!(recent.iter().map(|r| occurrence_json(&st, r)).collect::<Vec<_>>());
            Ok(out)
        }
        "campaign.update" => {
            only(o, &UPDATABLE)?;
            let id = id_of(o)?;
            let _one_at_a_time = EXTENDING.lock().unwrap_or_else(|e| e.into_inner());
            let c = parse_spec(store, ws, o, Some(&get_campaign(store, id)?), now)?;
            lock(store).update_campaign(&c).map(|()| json!({}))
        }
        "campaign.pause" | "campaign.resume" => {
            only(o, &["id"])?;
            let id = id_of(o)?;
            let _one_at_a_time = EXTENDING.lock().unwrap_or_else(|e| e.into_inner());
            lock(store).set_campaign_state(id, if name == "campaign.pause" { "paused" } else { "active" }).map(|()| json!({})).map_err(|e| e.to_string())
        }
        "campaign.remove" => {
            only(o, &["id", "cancel_future"])?;
            let id = id_of(o)?;
            let cancel = match o.get("cancel_future") {
                None | Some(Value::Null) => false,
                Some(v) => flag(v, "cancel_future")?,
            };
            let _one_at_a_time = EXTENDING.lock().unwrap_or_else(|e| e.into_inner());
            let st = lock(store);
            let (mut cancelled, mut disarmed) = (0, 0);
            if cancel {
                for slot in st.campaign_occurrences(id).map_err(|e| e.to_string())?.iter().filter(|o| o.outcome == "scheduled").filter_map(|o| o.slot_id) {
                    match st.withdraw_slot(slot, "Cancelled with its campaign.") {
                        crate::store::Withdrawn::Cancelled => cancelled += 1,
                        crate::store::Withdrawn::Disarmed => disarmed += 1,
                        crate::store::Withdrawn::Left => {}
                    }
                }
                st.sync_variants_from_slots().map_err(|e| e.to_string())?;
            }
            st.delete_campaign(id).map_err(|e| e.to_string())?;
            Ok(json!({"cancelled": cancelled, "disarmed": disarmed}))
        }
        "campaign.preview" => {
            let st_c = if o.contains_key("id") {
                only(o, &["id"])?;
                get_campaign(store, id_of(o)?)?
            } else {
                only(o, &FIELDS)?;
                parse_spec(store, ws, o, None, now)?
            };
            preview(&lock(store), &st_c, now)
        }
        _ => Err("unknown command".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::set_data_dir;
    use std::sync::Arc;
    use crate::store::DEFAULT_WORKSPACE as WS;
    use pusher_core::models::{Assignment, ModelError, ModelRunner, Provider, Reply, Request, Role, Usage};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 2026-03-01 00:00:00 UTC.
    const T0: i64 = 1_772_323_200;
    const DAY: i64 = 86_400;
    const HOUR: i64 = 3_600;

    /// Writes ten variants per request (the daemon keeps what it asked for) and remembers the prompts.
    struct Writer {
        calls: AtomicUsize,
        prompts: Mutex<Vec<String>>,
    }

    impl Writer {
        fn new() -> Arc<Self> {
            Arc::new(Self { calls: AtomicUsize::new(0), prompts: Mutex::default() })
        }
    }

    impl ModelRunner for Writer {
        fn run(&self, r: &Request) -> Result<Reply, ModelError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            self.prompts.lock().unwrap().push(r.prompt.clone());
            let value = if r.prompt.contains("plan the posting calendar") {
                json!({"reply": "I propose nothing.", "proposals": []})
            } else {
                json!({"variants": (0..10).map(|i| json!({"title": format!("Gen {n}-{i}"), "hook": "h", "beats": ["b"]})).collect::<Vec<_>>()})
            };
            Ok(Reply { value, usage: Usage::default() })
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
        let dir = std::env::temp_dir().join(format!("pusher-campaign-{tag}-{}-{nanos}", std::process::id()));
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
        let writer = Writer::new();
        let runner: Runner = writer.clone();
        Env { s, runner, writer, template, accounts, dir, _serial: serial }
    }

    fn reopen(e: &mut Env, path: &std::path::Path) {
        e.s = Arc::new(Mutex::new(Store::open(path).unwrap()));
    }

    /// `n` approved variants of the template, titled `<prefix>1..n`.
    fn variants(e: &Env, prefix: &str, n: usize) -> Vec<i64> {
        let items: Vec<(String, Value)> = (1..=n).map(|i| (format!("{prefix}{i}"), json!({"hook": "h", "beats": ["b"], "media": []}))).collect();
        let ids = lock(&e.s).add_variants(e.template, &items, 1).unwrap();
        for id in &ids {
            lock(&e.s).set_variant_status(*id, "approved").unwrap();
        }
        ids
    }

    fn body(e: &Env, extra: Value) -> Value {
        let mut b = json!({"name": "Nightly", "template_id": e.template, "accounts": [e.accounts[0]], "times": ["18:00", "19:00"], "every_days": 1,
                           "time_zone": "UTC", "starts_on": "2026-03-01", "horizon_days": 1});
        for (k, v) in extra.as_object().unwrap() {
            b[k] = v.clone();
        }
        b
    }

    fn cmd(e: &Env, name: &str, b: Value, now: i64) -> Result<Value, String> {
        command(&e.s, WS, name, b.as_object().unwrap(), now)
    }

    fn create(e: &Env, extra: Value) -> i64 {
        cmd(e, "campaign.create", body(e, extra), T0).unwrap()["id"].as_i64().unwrap()
    }

    fn run(e: &Env, now: i64) -> usize {
        extend(&e.s, &e.runner, now)
    }

    fn rows(e: &Env, id: i64) -> Vec<Occurrence> {
        lock(&e.s).campaign_occurrences(id).unwrap()
    }

    /// (local date, time, outcome, reason) of every handled occurrence.
    fn summary(e: &Env, id: i64) -> Vec<(String, String, String, Option<String>)> {
        rows(e, id).into_iter().map(|o| (o.local_date, o.local_time, o.outcome, o.reason)).collect()
    }

    fn outcomes(e: &Env, id: i64) -> Vec<String> {
        rows(e, id).into_iter().map(|o| o.outcome).collect()
    }

    fn spec_of(extra: Value) -> Campaign {
        let mut b = json!({"name": "x", "template_id": 1, "accounts": [7, 8], "times": ["18:00", "19:00"], "every_days": 2, "time_zone": "UTC", "starts_on": "2026-03-01", "horizon_days": 6});
        for (k, v) in extra.as_object().unwrap() {
            b[k] = v.clone();
        }
        let c = Campaign {
            id: 1, workspace: WS, name: "x".into(), template_id: 1, accounts: b["accounts"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect(),
            times: b["times"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect(), time_mode: b["time_mode"].as_str().unwrap_or("each").into(),
            every_days: b["every_days"].as_i64(), weekdays: b["weekdays"].as_array().map(|a| a.iter().map(|v| v.as_str().unwrap().to_owned()).collect()).unwrap_or_default(),
            time_zone: b["time_zone"].as_str().unwrap().into(), starts_on: b["starts_on"].as_str().unwrap().into(), ends_on: b["ends_on"].as_str().map(str::to_owned),
            horizon_days: b["horizon_days"].as_i64().unwrap(), auto_publish: None, auto_generate: false, auto_approve: false, state: "active".into(),
            created_at: 0, last_extended_at: None, gen_job: None, gen_started_at: None, gen_note: None,
        };
        if b["every_days"].is_null() { Campaign { every_days: None, ..c } } else { c }
    }

    fn keys(occ: &[Occ]) -> Vec<String> {
        occ.iter().map(|o| format!("{} {} #{}", o.date, o.time, o.account_id)).collect()
    }

    fn wait_job(e: &Env, id: i64) {
        for _ in 0..300 {
            let state = lock(&e.s).get_ai_job(id).unwrap().unwrap().state;
            if state != "running" && state != "queued" {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job {id} never finished");
    }

    fn assign_writer(e: &Env) {
        lock(&e.s).set_assignment(&Assignment { role: Role::VariantWriter, provider: Provider::Claude, model: "sonnet".into() }).unwrap();
        lock(&e.s).set_template_state(e.template, "analyzed", Some(&json!({"summary": "s"})), None, 2).unwrap();
    }

    #[test]
    fn s3_a_campaign_out_of_approved_variants_is_told_once() {
        let e = env("alert-empty", 1);
        let vs = variants(&e, "V", 1);
        let id = create(&e, json!({"name": "Starving nightly"}));
        let told = || crate::notify::sent().iter().filter(|(t, b)| *t == "Campaign out of variants" && b.contains("Starving nightly")).count();
        crate::alerts::check(&e.s, None, T0);
        assert_eq!(told(), 0, "a variant is still free");
        run(&e, T0);
        assert_eq!(rows(&e, id).iter().filter(|o| o.variant_id == Some(vs[0])).count(), 1);
        crate::alerts::check(&e.s, None, T0);
        crate::alerts::check(&e.s, None, T0 + 60);
        assert_eq!(told(), 1);
        // A new approved variant ends the shortage; running out again is told again.
        let more = variants(&e, "W", 1);
        crate::alerts::check(&e.s, None, T0 + 120);
        lock(&e.s).set_variant_status(more[0], "draft").unwrap();
        crate::alerts::check(&e.s, None, T0 + 180);
        assert_eq!(told(), 2);
        cmd(&e, "campaign.pause", json!({"id": id}), T0).unwrap();
        crate::alerts::check(&e.s, None, T0 + 240);
        assert_eq!(told(), 2);
    }

    // S2: every invalid request is refused with its reason and creates nothing.
    #[test]
    fn s2_invalid_campaigns_are_refused_with_a_reason_and_create_nothing() {
        let e = env("validation", 1);
        let other = lock(&e.s).create_workspace("Other", None, 1).unwrap();
        let foreign_template = lock(&e.s).create_template(other, "T", "", &[], 1).unwrap();
        let unlinked = lock(&e.s).add_account("@loose", "", 0, 1).unwrap();
        let long_name = "n".repeat(121);
        let many: Vec<i64> = vec![e.accounts[0]; 2];
        let cases: Vec<(Value, &str)> = vec![
            (json!({"name": null}), "name is required."),
            (json!({"name": long_name}), "The name must be 1-120 characters on one line."),
            (json!({"name": "a\nb"}), "The name must be 1-120 characters on one line."),
            (json!({"template_id": foreign_template}), "There is no such template."),
            (json!({"accounts": []}), "accounts must list 1-10 accounts."),
            (json!({"accounts": (1..=11).collect::<Vec<i64>>()}), "accounts must list 1-10 accounts."),
            (json!({"accounts": many}), "accounts must not repeat."),
            (json!({"accounts": [unlinked]}), "@loose is not linked to this workspace."),
            (json!({"accounts": [999]}), "There is no such account."),
            (json!({"times": []}), "times must list 1-6 local times (HH:MM)."),
            (json!({"times": ["1","2","3","4","5","6","7"]}), "times must list 1-6 local times (HH:MM)."),
            (json!({"times": ["25:00"]}), "\"25:00\" is not a time written as HH:MM."),
            (json!({"times": ["18:00", "18:00"]}), "times must not repeat."),
            (json!({"every_days": 0}), "every_days must be 1-30."),
            (json!({"every_days": 31}), "every_days must be 1-30."),
            (json!({"weekdays": ["mon"]}), "Choose either every_days or weekdays, not both."),
            (json!({"every_days": null}), "Choose every_days or weekdays."),
            (json!({"every_days": null, "weekdays": ["funday"]}), "weekdays must be a non-empty list of mon, tue, wed, thu, fri, sat, sun."),
            (json!({"every_days": null, "weekdays": []}), "weekdays must be a non-empty list of mon, tue, wed, thu, fri, sat, sun."),
            (json!({"time_zone": "Nowhere/City"}), "Unknown time zone \"Nowhere/City\"; use an IANA name such as Europe/Madrid."),
            (json!({"starts_on": "03/01/2026"}), "starts_on must be a date written as YYYY-MM-DD."),
            (json!({"ends_on": "2026-02-28"}), "ends_on must not be before starts_on."),
            (json!({"horizon_days": 0}), "horizon_days must be 1-30."),
            (json!({"horizon_days": 31}), "horizon_days must be 1-30."),
            (json!({"auto_approve": true}), "auto_approve needs auto_generate."),
            (json!({"auto_publish": {"privacy_level": "EVERYONE"}}), "Choose who can see the post."),
            (json!({"auto_publish": {"privacy_level": "SELF_ONLY", "x": 1}}), "unknown field \"x\""),
            (json!({"surprise": 1}), "unknown field \"surprise\""),
        ];
        for (extra, want) in cases {
            assert_eq!(cmd(&e, "campaign.create", body(&e, extra.clone()), T0).unwrap_err(), want, "{extra}");
        }
        assert!(lock(&e.s).list_campaigns(WS).unwrap().is_empty(), "nothing was created");
        // The defaults: today as the start, a 14-day horizon, consent absent, nothing automatic.
        let mut minimal = body(&e, json!({}));
        for k in ["starts_on", "horizon_days"] {
            minimal.as_object_mut().unwrap().remove(k);
        }
        let id = cmd(&e, "campaign.create", minimal, T0 + 5 * HOUR).unwrap()["id"].as_i64().unwrap();
        let c = lock(&e.s).get_campaign(id).unwrap().unwrap();
        assert_eq!((c.starts_on.as_str(), c.horizon_days, c.auto_generate, c.auto_approve, c.auto_publish, c.state.as_str()), ("2026-03-01", 14, false, false, None, "active"));
        assert_eq!(c.times, ["18:00", "19:00"]);
    }

    // S3: cadence every_days, weekdays, DST.
    #[test]
    fn s3_every_days_and_weekdays_choose_the_dates_and_times_and_accounts_in_order() {
        let c = spec_of(json!({}));
        let got = occurrences(&c, T0).unwrap();
        assert_eq!(
            keys(&got),
            ["2026-03-01 18:00 #7", "2026-03-01 18:00 #8", "2026-03-01 19:00 #7", "2026-03-01 19:00 #8", "2026-03-03 18:00 #7", "2026-03-03 18:00 #8",
             "2026-03-03 19:00 #7", "2026-03-03 19:00 #8", "2026-03-05 18:00 #7", "2026-03-05 18:00 #8", "2026-03-05 19:00 #7", "2026-03-05 19:00 #8"],
            "every 2 days from the start, within 6 days"
        );
        assert_eq!(got[0].at, Ok((T0 + 18 * HOUR, 18)));
        // 2026-03-01 is a Sunday.
        let w = spec_of(json!({"every_days": null, "weekdays": ["mon", "wed"], "accounts": [7], "times": ["09:30"], "horizon_days": 10}));
        assert_eq!(keys(&occurrences(&w, T0).unwrap()), ["2026-03-02 09:30 #7", "2026-03-04 09:30 #7", "2026-03-09 09:30 #7"]);
        let sunday = spec_of(json!({"every_days": null, "weekdays": ["sun"], "accounts": [7], "times": ["09:30"], "horizon_days": 8}));
        assert_eq!(keys(&occurrences(&sunday, T0).unwrap()), ["2026-03-01 09:30 #7", "2026-03-08 09:30 #7"], "the start date itself counts");
    }

    #[test]
    fn s3_a_daylight_saving_change_moves_the_utc_instant_not_the_wall_clock() {
        // Spain springs forward on 2026-03-29 at 02:00.
        let c = spec_of(json!({"time_zone": "Europe/Madrid", "every_days": 1, "accounts": [7], "times": ["02:30", "18:00"], "starts_on": "2026-03-27", "horizon_days": 4}));
        let now = T0 + 26 * DAY; // 2026-03-27 00:00 UTC
        let got = occurrences(&c, now).unwrap();
        let at = |date: &str, time: &str| got.iter().find(|o| o.date == date && o.time == time).unwrap().at.clone();
        assert_eq!(at("2026-03-27", "18:00"), Ok((now + 17 * HOUR, 18)), "CET: 18:00 is 17:00 UTC");
        assert_eq!(at("2026-03-28", "18:00"), Ok((now + DAY + 17 * HOUR, 18)));
        assert_eq!(at("2026-03-29", "18:00"), Ok((now + 2 * DAY + 16 * HOUR, 18)), "CEST: still 18:00 on the wall, 16:00 UTC");
        assert_eq!(at("2026-03-30", "18:00"), Ok((now + 3 * DAY + 16 * HOUR, 18)));
        assert!(at("2026-03-29", "02:30").unwrap_err().contains("does not exist exactly once"), "02:30 never happens that night");
        assert!(at("2026-03-28", "02:30").is_ok());
        // And back in autumn: 2026-10-25 02:30 happens twice.
        let fall = spec_of(json!({"time_zone": "Europe/Madrid", "every_days": 1, "accounts": [7], "times": ["02:30"], "starts_on": "2026-10-25", "horizon_days": 1}));
        let o = occurrences(&fall, 1_792_886_400).unwrap(); // 2026-10-25 00:00 UTC
        assert!(o[0].at.clone().unwrap_err().contains("exactly once"));
    }

    #[test]
    fn s3_the_horizon_the_end_date_and_the_start_bound_the_occurrences() {
        let base = json!({"accounts": [7], "times": ["00:00", "12:00"], "every_days": 1});
        let key = |c: &Campaign, now| keys(&occurrences(c, now).unwrap());
        // The horizon is inclusive: now + 2 days is in, a second more is out.
        let h2 = spec_of(merge(&base, json!({"horizon_days": 2, "starts_on": "2026-03-01"})));
        assert_eq!(key(&h2, T0), ["2026-03-01 00:00 #7", "2026-03-01 12:00 #7", "2026-03-02 00:00 #7", "2026-03-02 12:00 #7", "2026-03-03 00:00 #7"]);
        assert_eq!(key(&h2, T0 - 1), ["2026-03-01 00:00 #7", "2026-03-01 12:00 #7", "2026-03-02 00:00 #7", "2026-03-02 12:00 #7"], "one second earlier the horizon ends one second earlier");
        // ends_on cuts the list.
        let ended = spec_of(merge(&base, json!({"horizon_days": 5, "starts_on": "2026-03-01", "ends_on": "2026-03-02"})));
        assert_eq!(key(&ended, T0).last().map(String::as_str), Some("2026-03-02 12:00 #7"));
        assert!(key(&ended, T0 + 9 * DAY).is_empty(), "nothing after the end date (and a past one is not looked back at)");
        // starts_on in the future: nothing before it.
        let later = spec_of(merge(&base, json!({"horizon_days": 5, "starts_on": "2026-03-04"})));
        assert_eq!(key(&later, T0)[0], "2026-03-04 00:00 #7");
        // A start far in the past is not backfilled: only the last week is looked at.
        let old = spec_of(merge(&base, json!({"horizon_days": 1, "starts_on": "2026-01-01"})));
        assert_eq!(key(&old, T0)[0], "2026-02-22 00:00 #7");
    }

    fn merge(a: &Value, b: Value) -> Value {
        let mut out = a.clone();
        for (k, v) in b.as_object().unwrap() {
            out[k] = v.clone();
        }
        out
    }

    // S3: handled once; S4: oldest approved variant; auto_publish consent attached.
    #[test]
    fn s3_s4_each_occurrence_is_scheduled_once_with_the_oldest_variant_and_the_consent() {
        let e = env("once", 1);
        let vs = variants(&e, "V", 3);
        let consent = json!({"privacy_level": "SELF_ONLY", "caption": "hi", "ai_label": true});
        let id = create(&e, json!({"auto_publish": consent}));
        assert_eq!(run(&e, T0), 1);
        let got = rows(&e, id);
        assert_eq!(got.iter().map(|o| (o.local_time.as_str(), o.outcome.as_str(), o.variant_id)).collect::<Vec<_>>(), [("18:00", "scheduled", Some(vs[0])), ("19:00", "scheduled", Some(vs[1]))]);
        let slot = got[0].slot_id.unwrap();
        let st = lock(&e.s);
        let sl = st.get_slot(slot).unwrap().unwrap();
        assert_eq!((sl.account.as_str(), sl.at, sl.local_hour, sl.title.as_str(), sl.state), ("@acct0", T0 + 18 * HOUR, 18, "V1", SlotState::Planned));
        assert_eq!(st.get_variant(vs[0]).unwrap().unwrap().status, "scheduled");
        assert_eq!(st.get_variant(vs[2]).unwrap().unwrap().status, "approved", "the third was not needed");
        assert_eq!(st.slot_auto_publish(slot).unwrap(), Some(json!({"privacy_level": "SELF_ONLY", "caption": "hi", "disable_comment": false, "disable_duet": false, "disable_stitch": false, "ai_label": true})), "the consent is on the slot");
        assert_eq!(st.list_slots().unwrap().len(), 2);
        drop(st);
        // Twice at the same time, and a minute later: nothing is handled again.
        assert_eq!(run(&e, T0), 0, "at most once per minute per campaign");
        assert_eq!(run(&e, T0 + 60), 1);
        assert_eq!(rows(&e, id).len(), 2);
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 2);
        // A campaign without consent makes manual slots.
        let plain = create(&e, json!({"name": "Plain", "time_mode": "rotate", "times": ["20:00", "23:00"], "accounts": [e.accounts[0]]}));
        run(&e, T0 + 120);
        let s = rows(&e, plain)[0].slot_id.unwrap();
        assert_eq!(lock(&e.s).slot_auto_publish(s).unwrap(), None);
    }

    #[test]
    fn s3_an_occurrence_is_never_handled_twice_even_after_the_daemon_restarts() {
        let mut e = env("reopen", 1);
        let path = e.dir.join("pusher.db");
        // A file-backed store: copy the in-memory setup into it.
        reopen(&mut e, &path);
        let t = lock(&e.s).create_template(WS, "T", "", &[e.dir.join("media").join("neon.png").to_string_lossy().into_owned()], 1).unwrap();
        let a = lock(&e.s).add_account("@file", "", 0, 1).unwrap();
        lock(&e.s).link_account(WS, a).unwrap();
        e.template = t;
        e.accounts = vec![a];
        variants(&e, "V", 6);
        let id = create(&e, json!({}));
        run(&e, T0);
        let before = summary(&e, id);
        assert_eq!(before.len(), 2);
        reopen(&mut e, &path);
        assert_eq!(run(&e, T0 + 1000), 1);
        assert_eq!(summary(&e, id), before, "the same rows, untouched");
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 2);
        assert!(!lock(&e.s).claim_occurrence(id, "2026-03-01", "18:00", a, 0, 18, 5).unwrap(), "the unique key refuses a second claim");
    }

    #[test]
    fn s3_a_claim_left_by_a_crash_is_finished_not_repeated() {
        let e = env("claim", 1);
        let vs = variants(&e, "V", 2);
        let id = create(&e, json!({"time_mode": "rotate", "times": ["18:00", "23:00"]}));
        {
            let st = lock(&e.s);
            // The daemon died after scheduling the first variant but before recording it.
            assert!(st.claim_occurrence(id, "2026-03-01", "18:00", e.accounts[0], T0 + 18 * HOUR, 18, T0).unwrap());
            let row = st.occurrence_by_key(id, "2026-03-01", "18:00", e.accounts[0]).unwrap().unwrap();
            st.set_occurrence_variant(row.id, Some(vs[0])).unwrap();
        }
        let slot = schedule_variant(&e.s, WS, vs[0], e.accounts[0], T0 + 18 * HOUR, 18, None, T0).unwrap()["slot_id"].as_i64().unwrap();
        run(&e, T0);
        let r = rows(&e, id);
        assert_eq!((r[0].outcome.as_str(), r[0].slot_id, r[0].variant_id), ("scheduled", Some(slot), Some(vs[0])));
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 1, "no second slot");
        assert_eq!(lock(&e.s).get_variant(vs[1]).unwrap().unwrap().status, "approved");
    }

    #[test]
    fn s3_a_rule_clash_skips_that_occurrence_with_its_reason_and_the_others_go_on() {
        let e = env("clash", 1);
        variants(&e, "V", 3);
        let foreign = pusher_core::slots::NewSlot { account: "@acct0".into(), at: T0 + 19 * HOUR + 1800, local_hour: 19, title: "Other".into(), project_dir: "/p".into(), output: "/o.mp4".into() };
        lock(&e.s).add_slot(WS, &foreign).unwrap();
        let id = create(&e, json!({"times": ["18:00", "19:00", "20:00"], "every_days": 2, "horizon_days": 2}));
        run(&e, T0);
        let r = rows(&e, id);
        assert_eq!(r.iter().map(|o| o.outcome.as_str()).collect::<Vec<_>>(), ["scheduled", "skipped", "scheduled"]);
        assert!(r[1].reason.as_deref().unwrap().starts_with("rule never_same_hour_twice_in_row: @acct0 already posts at 19:00"), "{:?}", r[1].reason);
        assert_eq!((r[1].slot_id, r[1].variant_id), (None, None));
        let st = lock(&e.s);
        assert_eq!(st.get_variant(r[0].variant_id.unwrap()).unwrap().unwrap().title, "V1");
        assert_eq!(st.get_variant(r[2].variant_id.unwrap()).unwrap().unwrap().title, "V2", "the clash did not use up a variant");
    }

    // S3/S5: no variant.
    #[test]
    fn s3_s5_without_a_variant_the_occurrence_is_skipped_counted_as_needed_and_never_retried() {
        let e = env("novariant", 1);
        variants(&e, "V", 1);
        let id = create(&e, json!({"times": ["18:00", "19:00", "20:00"], "horizon_days": 1}));
        run(&e, T0);
        assert_eq!(summary(&e, id).iter().map(|r| (r.2.as_str(), r.3.as_deref())).collect::<Vec<_>>(), [("scheduled", None), ("skipped", Some("no variant available")), ("skipped", Some("no variant available"))]);
        let got = cmd(&e, "campaign.get", json!({"id": id}), T0).unwrap();
        assert_eq!((got["needed"].as_i64(), got["available"].as_i64()), (Some(2), Some(0)));
        // More variants later do not reopen what was already handled.
        variants(&e, "W", 3);
        run(&e, T0 + 600);
        assert_eq!(outcomes(&e, id), ["scheduled", "skipped", "skipped"]);
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 1);
    }

    // S4: anti-duplicate across accounts.
    #[test]
    fn s4_two_accounts_on_one_date_never_get_variants_with_the_same_title() {
        let e = env("dup", 2);
        let items = [("Dup", 0), ("dup ", 0), ("Other", 0)].map(|(t, _)| (t.to_owned(), json!({"hook": "h", "beats": [], "media": []})));
        let ids = lock(&e.s).add_variants(e.template, &items, 1).unwrap();
        for id in &ids {
            lock(&e.s).set_variant_status(*id, "approved").unwrap();
        }
        let id = create(&e, json!({"accounts": [e.accounts[0], e.accounts[1]], "time_mode": "rotate", "times": ["18:00", "23:00"]}));
        run(&e, T0);
        let r = rows(&e, id);
        assert_eq!(r.iter().map(|o| (o.account_id, o.variant_id)).collect::<Vec<_>>(), [(e.accounts[0], Some(ids[0])), (e.accounts[1], Some(ids[2]))], "the second account skips the same title written differently");
        assert_eq!(lock(&e.s).get_variant(ids[1]).unwrap().unwrap().status, "approved", "it is kept for another day");
        // On another date the same title is fine for the other account.
        let next = create(&e, json!({"name": "Next", "accounts": [e.accounts[1]], "time_mode": "rotate", "times": ["20:00", "23:00"], "starts_on": "2026-03-01"}));
        run(&e, T0 + 60);
        assert_eq!(rows(&e, next)[0].variant_id, Some(ids[1]));
    }

    #[test]
    fn s3_an_account_that_is_no_longer_linked_skips_its_occurrences() {
        let e = env("unlinked", 2);
        variants(&e, "V", 4);
        let id = create(&e, json!({"accounts": [e.accounts[0], e.accounts[1]], "time_mode": "rotate", "times": ["18:00", "23:00"]}));
        lock(&e.s).unlink_account(WS, e.accounts[1]).unwrap();
        run(&e, T0);
        assert_eq!(summary(&e, id).iter().map(|r| (r.2.as_str(), r.3.as_deref())).collect::<Vec<_>>(), [("scheduled", None), ("skipped", Some("account no longer linked"))]);
        assert_eq!(lock(&e.s).list_slots().unwrap().iter().filter(|s| s.account == "@acct1").count(), 0);
    }

    #[test]
    fn s3_a_time_already_past_is_skipped_as_such() {
        let e = env("past", 1);
        variants(&e, "V", 3);
        let id = create(&e, json!({"times": ["01:00", "18:00"]}));
        run(&e, T0 + 2 * HOUR);
        assert_eq!(
            summary(&e, id).iter().map(|r| (r.0.as_str(), r.1.as_str(), r.2.as_str(), r.3.as_deref())).collect::<Vec<_>>(),
            [("2026-03-01", "01:00", "skipped", Some("time already past")), ("2026-03-01", "18:00", "scheduled", None), ("2026-03-02", "01:00", "scheduled", None)],
            "the horizon runs to the next morning"
        );
    }

    // S6: pause and resume.
    #[test]
    fn s6_pause_stops_extension_and_resume_continues_without_backfilling() {
        let e = env("pause", 1);
        variants(&e, "V", 6);
        let id = create(&e, json!({}));
        run(&e, T0);
        assert_eq!(rows(&e, id).len(), 2);
        cmd(&e, "campaign.pause", json!({"id": id}), T0).unwrap();
        assert_eq!(cmd(&e, "campaign.get", json!({"id": id}), T0).unwrap()["state"], "paused");
        assert_eq!(run(&e, T0 + 3 * DAY), 0, "a paused campaign is not extended");
        assert_eq!(rows(&e, id).len(), 2);
        cmd(&e, "campaign.resume", json!({"id": id}), T0 + 3 * DAY).unwrap();
        assert_eq!(run(&e, T0 + 3 * DAY), 1);
        let s = summary(&e, id);
        let day = |d: &str| s.iter().filter(|r| r.0 == d).map(|r| (r.2.as_str(), r.3.as_deref())).collect::<Vec<_>>();
        assert_eq!(day("2026-03-02"), [("skipped", Some("time already past")); 2], "the days it was paused are not made up");
        assert_eq!(day("2026-03-03"), [("skipped", Some("time already past")); 2]);
        assert_eq!(day("2026-03-04"), [("scheduled", None); 2], "it carries on from now");
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 4);
    }

    // S6: update.
    #[test]
    fn s6_update_applies_to_what_is_not_handled_yet_and_a_refused_update_changes_nothing() {
        let e = env("update", 1);
        variants(&e, "V", 8);
        let id = create(&e, json!({}));
        run(&e, T0);
        let before = summary(&e, id);
        let spec_before = cmd(&e, "campaign.get", json!({"id": id}), T0).unwrap();
        for (bad, want) in [
            (json!({"times": ["99:00"]}), "\"99:00\" is not a time written as HH:MM."),
            (json!({"auto_approve": true}), "auto_approve needs auto_generate."),
            (json!({"time_zone": "UTC"}), "unknown field \"time_zone\""),
            (json!({"template_id": 1}), "unknown field \"template_id\""),
            (json!({"starts_on": "2026-04-01"}), "unknown field \"starts_on\""),
            (json!({"weekdays": ["mon"], "every_days": 3}), "Choose either every_days or weekdays, not both."),
        ] {
            let mut b = bad.clone();
            b["id"] = json!(id);
            assert_eq!(cmd(&e, "campaign.update", b, T0).unwrap_err(), want);
        }
        assert_eq!(cmd(&e, "campaign.get", json!({"id": id}), T0).unwrap(), spec_before, "a refused update changed nothing");
        cmd(&e, "campaign.update", json!({"id": id, "name": "Renamed", "times": ["10:00", "11:00"], "horizon_days": 2, "weekdays": ["mon", "tue"]}), T0).unwrap();
        let got = cmd(&e, "campaign.get", json!({"id": id}), T0).unwrap();
        assert_eq!((got["name"].as_str(), got["times"].clone(), got["horizon_days"].as_i64(), got["every_days"].clone(), got["weekdays"].clone()), (Some("Renamed"), json!(["10:00", "11:00"]), Some(2), Value::Null, json!(["mon", "tue"])));
        run(&e, T0);
        let after = summary(&e, id);
        assert_eq!(&after[..before.len()], &before[..], "what was handled stays as it was");
        // Sunday 03-01 is not a weekday of the new cadence; Monday 03-02 at 10:00 and 11:00 are new.
        assert_eq!(after[before.len()..].iter().map(|r| (r.0.as_str(), r.1.as_str(), r.2.as_str())).collect::<Vec<_>>(), [("2026-03-02", "10:00", "scheduled"), ("2026-03-02", "11:00", "scheduled")]);
        // Consent can be cleared with null, and set again.
        cmd(&e, "campaign.update", json!({"id": id, "auto_publish": {"privacy_level": "SELF_ONLY"}}), T0).unwrap();
        assert_eq!(lock(&e.s).get_campaign(id).unwrap().unwrap().auto_publish.unwrap()["privacy_level"], "SELF_ONLY");
        cmd(&e, "campaign.update", json!({"id": id, "auto_publish": null}), T0).unwrap();
        assert_eq!(lock(&e.s).get_campaign(id).unwrap().unwrap().auto_publish, None);
    }

    // S6: remove.
    #[test]
    fn s6_remove_keeps_the_slots_unless_cancel_future_and_frees_their_variants_then() {
        let e = env("remove", 1);
        let vs = variants(&e, "V", 4);
        let keep = create(&e, json!({"time_mode": "rotate", "times": ["18:00", "23:00"]}));
        let drop_it = create(&e, json!({"name": "Other", "time_mode": "rotate", "times": ["20:00", "23:00"]}));
        run(&e, T0);
        let slot_of = |id| rows(&e, id)[0].slot_id.unwrap();
        let (kept_slot, dropped_slot) = (slot_of(keep), slot_of(drop_it));
        // A slot still rendering has posted nothing, so it is cancelled with the rest.
        let started = create(&e, json!({"name": "Third", "time_mode": "rotate", "times": ["22:00", "23:00"]}));
        run(&e, T0 + 60);
        let started_slot = slot_of(started);
        lock(&e.s).transition_slot(started_slot, SlotState::Creating, None).unwrap();
        assert_eq!(cmd(&e, "campaign.remove", json!({"id": keep}), T0).unwrap(), json!({"cancelled": 0, "disarmed": 0}));
        assert_eq!(lock(&e.s).get_slot(kept_slot).unwrap().unwrap().state, SlotState::Planned, "without cancel_future the slot stays");
        assert_eq!(cmd(&e, "campaign.get", json!({"id": keep}), T0).unwrap_err(), "There is no such campaign.");
        assert_eq!(cmd(&e, "campaign.remove", json!({"id": drop_it, "cancel_future": true}), T0).unwrap(), json!({"cancelled": 1, "disarmed": 0}));
        let st = lock(&e.s);
        assert_eq!(st.get_slot(dropped_slot).unwrap().unwrap().state, SlotState::Cancelled);
        let freed = st.get_variant(vs[1]).unwrap().unwrap();
        assert_eq!((freed.status.as_str(), freed.slot_id), ("approved", None), "the variant is free again");
        drop(st);
        assert_eq!(cmd(&e, "campaign.remove", json!({"id": started, "cancel_future": true}), T0).unwrap(), json!({"cancelled": 1, "disarmed": 0}));
        assert_eq!(lock(&e.s).get_slot(started_slot).unwrap().unwrap().state, SlotState::Cancelled, "a slot still rendering is cancelled too");
        assert_eq!(cmd(&e, "campaign.remove", json!({"id": drop_it}), T0).unwrap_err(), "There is no such campaign.");
        let last = create(&e, json!({"name": "Last"}));
        assert_eq!(cmd(&e, "campaign.remove", json!({"id": last, "cancel_future": "yes"}), T0).unwrap_err(), "cancel_future must be true or false");
        assert_eq!(lock(&e.s).list_campaigns(WS).unwrap().len(), 1, "a refused remove removes nothing");
    }

    // S6: preview.
    #[test]
    fn s6_preview_shows_the_variant_and_the_verdict_of_each_occurrence_and_stores_nothing() {
        let e = env("preview", 1);
        let vs = variants(&e, "V", 2);
        let foreign = pusher_core::slots::NewSlot { account: "@acct0".into(), at: T0 + 19 * HOUR + 1800, local_hour: 19, title: "Other".into(), project_dir: "/p".into(), output: "/o.mp4".into() };
        lock(&e.s).add_slot(WS, &foreign).unwrap();
        let b = body(&e, json!({"times": ["18:00", "19:00", "20:00", "21:00"], "every_days": 2, "horizon_days": 2}));
        let slots_before = lock(&e.s).list_slots().unwrap().len();
        let p = cmd(&e, "campaign.preview", b, T0).unwrap();
        let verdicts: Vec<(String, Option<i64>, String)> = p["occurrences"].as_array().unwrap().iter().map(|o| (o["local_time"].as_str().unwrap().to_owned(), o["variant_id"].as_i64(), o["verdict"].as_str().unwrap().to_owned())).collect();
        assert_eq!(verdicts, [("18:00".into(), Some(vs[0]), "ok".into()), ("19:00".into(), Some(vs[1]), "skipped".into()), ("20:00".into(), Some(vs[1]), "ok".into()), ("21:00".into(), None, "skipped".into())]);
        let rows_ = p["occurrences"].as_array().unwrap();
        assert!(rows_[1]["reason"].as_str().unwrap().starts_with("rule never_same_hour_twice_in_row"), "{}", rows_[1]["reason"]);
        assert_eq!((rows_[3]["reason"].as_str(), rows_[0]["variant_title"].as_str(), rows_[0]["account"].as_str(), rows_[0]["at"].as_i64()), (Some("no variant available"), Some("V1"), Some("@acct0"), Some(T0 + 18 * HOUR)));
        assert_eq!(p["total"], 4);
        // Nothing stored: no campaign, no slot, no claim, and the variant is still free.
        assert!(lock(&e.s).list_campaigns(WS).unwrap().is_empty());
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), slots_before);
        assert_eq!(lock(&e.s).get_variant(vs[0]).unwrap().unwrap().status, "approved");
        // By id: only what is not handled yet, and still nothing stored.
        let id = create(&e, json!({"times": ["18:00", "19:00", "20:00", "21:00"], "every_days": 2, "horizon_days": 2}));
        let by_id = cmd(&e, "campaign.preview", json!({"id": id}), T0).unwrap();
        assert_eq!(by_id["total"], 4);
        assert!(rows(&e, id).is_empty());
        run(&e, T0);
        assert_eq!(cmd(&e, "campaign.preview", json!({"id": id}), T0).unwrap()["total"], 0, "everything is handled");
        assert_eq!(rows(&e, id).len(), 4);
        // An invalid request is refused like create, and a mix of id and fields is not accepted.
        assert_eq!(cmd(&e, "campaign.preview", body(&e, json!({"times": []})), T0).unwrap_err(), "times must list 1-6 local times (HH:MM).");
        assert_eq!(cmd(&e, "campaign.preview", json!({"id": id, "name": "x"}), T0).unwrap_err(), "unknown field \"name\"");
    }

    // S6: isolation.
    #[test]
    fn s6_a_campaign_of_another_workspace_does_not_exist() {
        let e = env("isolation", 1);
        variants(&e, "V", 2);
        let other = lock(&e.s).create_workspace("Other", Some(&e.dir.join("other").to_string_lossy()), 1).unwrap();
        let t = lock(&e.s).create_template(other, "T", "", &[], 1).unwrap();
        let a = lock(&e.s).add_account("@theirs", "", 0, 1).unwrap();
        lock(&e.s).link_account(other, a).unwrap();
        let body = body(&e, json!({"template_id": t, "accounts": [a]}));
        let id = command(&e.s, other, "campaign.create", body.as_object().unwrap(), T0).unwrap()["id"].as_i64().unwrap();
        for name in ["campaign.get", "campaign.update", "campaign.pause", "campaign.resume", "campaign.remove", "campaign.preview"] {
            assert_eq!(cmd(&e, name, json!({"id": id}), T0).unwrap_err(), "There is no such campaign.", "{name}");
        }
        assert_eq!(cmd(&e, "campaign.list", json!({}), T0).unwrap()["campaigns"], json!([]));
        assert_eq!(command(&e.s, other, "campaign.list", json!({}).as_object().unwrap(), T0).unwrap()["campaigns"].as_array().unwrap().len(), 1);
        assert_eq!(lock(&e.s).get_campaign(id).unwrap().unwrap().state, "active", "refused requests changed nothing");
        // The template and accounts of another workspace are refused in create and update too.
        assert_eq!(cmd(&e, "campaign.create", self::body(&e, json!({"template_id": t})), T0).unwrap_err(), "There is no such template.");
        assert_eq!(cmd(&e, "campaign.create", self::body(&e, json!({"accounts": [a]})), T0).unwrap_err(), "@theirs is not linked to this workspace.");
        // Through the flow commands: `workspace` selects it.
        let runner: Runner = e.writer.clone();
        let via = |name: &str, ws: Option<i64>, b: Value| {
            let mut b = b;
            if let Some(w) = ws {
                b["workspace"] = json!(w);
            }
            crate::flow::command(&e.s, &runner, name, &b.to_string()).unwrap()
        };
        assert_eq!(via("campaign.get", Some(other), json!({"id": id})).unwrap()["name"], "Nightly");
        assert_eq!(via("campaign.get", None, json!({"id": id})).unwrap_err(), "There is no such campaign.");
        assert_eq!(via("campaign.list", Some(99), json!({})).unwrap_err(), "There is no such workspace.");
        assert_eq!(via("campaign.list", None, json!({})).unwrap()["campaigns"], json!([]));
    }

    // S5: auto_generate, auto_approve.
    #[test]
    fn s5_auto_generate_starts_one_job_for_what_is_missing_and_not_again_within_a_day() {
        let e = env("generate", 1);
        assign_writer(&e);
        variants(&e, "V", 1);
        let id = create(&e, json!({"auto_generate": true, "times": ["18:00", "19:00", "20:00"], "horizon_days": 2, "every_days": 2}));
        assert_eq!(cmd(&e, "campaign.get", json!({"id": id}), T0).unwrap()["needed"], 3);
        run(&e, T0);
        let c = lock(&e.s).get_campaign(id).unwrap().unwrap();
        let job = c.gen_job.expect("a job started");
        // Occurrences that wait for those variants are not given up: only one was served.
        assert_eq!(outcomes(&e, id), ["scheduled"], "the others wait for the variants being written");
        wait_job(&e, job);
        assert_eq!(e.writer.calls.load(Ordering::SeqCst), 1, "one request");
        assert_eq!(lock(&e.s).get_ai_job(job).unwrap().unwrap().kind, "generate_variants");
        let drafts = lock(&e.s).list_variants(WS, Some(e.template)).unwrap().into_iter().filter(|v| v.status == "draft").count();
        assert_eq!(drafts, 2, "needed 2 more than were available");
        // Not approved: the owner does that, so nothing can use them, and no second job starts within 24 h.
        run(&e, T0 + 60);
        run(&e, T0 + DAY - 1);
        assert_eq!(lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job, None);
        assert_eq!(e.writer.calls.load(Ordering::SeqCst), 1, "still the one request");
        assert_eq!(lock(&e.s).list_variants(WS, Some(e.template)).unwrap().iter().filter(|v| v.status == "approved").count(), 0);
        // A day later, still short: one more job.
        run(&e, T0 + DAY + 61);
        assert!(lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job.is_some(), "a new job after 24 h");
        assert_eq!(cmd(&e, "campaign.get", json!({"id": id}), T0 + DAY + 61).unwrap()["generation"]["last_started_at"], T0 + DAY + 61);
    }

    #[test]
    fn s5_the_count_is_capped_at_ten_and_a_running_job_blocks_another() {
        let e = env("cap", 1);
        assign_writer(&e);
        let id = create(&e, json!({"auto_generate": true, "horizon_days": 7}));
        assert_eq!(cmd(&e, "campaign.get", json!({"id": id}), T0).unwrap()["needed"], 14);
        run(&e, T0);
        let job = lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job.unwrap();
        assert_eq!(lock(&e.s).get_ai_job(job).unwrap().unwrap().ref_id, Some(e.template));
        wait_job(&e, job);
        assert_eq!(lock(&e.s).list_variants(WS, Some(e.template)).unwrap().len(), 10, "min(needed - available, 10)");
        // Mark the job as still running: even a day later no other job starts beside it.
        lock(&e.s).set_ai_job(job, "running", None, T0).unwrap();
        run(&e, T0 + 2 * DAY);
        assert_eq!(e.writer.calls.load(Ordering::SeqCst), 1);
        assert_eq!(lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job, Some(job));
    }

    #[test]
    fn s5_auto_approve_approves_the_drafts_of_the_finished_job_and_they_serve_the_waiting_occurrences() {
        let e = env("approve", 1);
        assign_writer(&e);
        let old_draft = lock(&e.s).add_variants(e.template, &[("Mine".into(), json!({"hook": "h"}))], 1).unwrap()[0];
        let id = create(&e, json!({"auto_generate": true, "auto_approve": true, "times": ["18:00", "19:00"], "horizon_days": 1}));
        run(&e, T0);
        assert!(rows(&e, id).is_empty(), "nothing to post yet: the occurrences wait");
        let job = lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job.unwrap();
        wait_job(&e, job);
        run(&e, T0 + 60);
        let st = lock(&e.s);
        assert_eq!(st.get_variant(old_draft).unwrap().unwrap().status, "draft", "the owner's own drafts are left alone");
        drop(st);
        assert_eq!(outcomes(&e, id), ["scheduled", "scheduled"], "the approved variants were used");
        assert_eq!(lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job, None);
    }

    #[test]
    fn s5_without_a_variant_writer_the_reason_is_recorded_and_nothing_loops() {
        let e = env("nowriter", 1);
        lock(&e.s).set_template_state(e.template, "analyzed", Some(&json!({"summary": "s"})), None, 2).unwrap();
        let id = create(&e, json!({"auto_generate": true}));
        for n in 0..4 {
            run(&e, T0 + n * 60);
        }
        let c = lock(&e.s).get_campaign(id).unwrap().unwrap();
        assert_eq!(c.gen_note.as_deref(), Some("No model is assigned to Variant writer. Choose one in Models."));
        assert_eq!((c.gen_job, c.gen_started_at), (None, None), "no job, and the daily allowance is not used up");
        assert_eq!(e.writer.calls.load(Ordering::SeqCst), 0);
        assert!(lock(&e.s).board_jobs(WS, 10).unwrap().is_empty(), "no AI job was created");
        let got = cmd(&e, "campaign.get", json!({"id": id}), T0 + 300).unwrap();
        assert_eq!(got["generation"]["note"], "No model is assigned to Variant writer. Choose one in Models.");
        // Once a writer is assigned the next pass starts the job.
        assign_writer(&e);
        run(&e, T0 + 600);
        assert!(lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job.is_some());
        let job = lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job.unwrap();
        wait_job(&e, job);
        // Without auto_generate nothing is ever started.
        let quiet = create(&e, json!({"name": "Quiet"}));
        run(&e, T0 + 700);
        assert_eq!(lock(&e.s).get_campaign(quiet).unwrap().unwrap().gen_job, None);
        assert_eq!(e.writer.calls.load(Ordering::SeqCst), 1);
    }


    // S2: time_mode and the hour rule.
    #[test]
    fn s2_a_campaign_that_always_breaks_the_hour_rule_is_refused_and_nothing_is_stored() {
        let e = env("hour-rule", 1);
        let why = ONE_HOUR;
        assert_eq!(
            why,
            "With one posting hour, every occurrence after the first breaks the rule \"never post at the same hour twice in a row on the same account\". Add a second time at another hour, or use time_mode \"rotate\" with two or more hours."
        );
        for extra in [
            json!({"times": ["18:00"]}),
            json!({"times": ["18:00", "18:30"]}),
            json!({"time_mode": "each", "times": ["18:05"]}),
            json!({"time_mode": "rotate", "times": ["18:00"]}),
            json!({"time_mode": "rotate", "times": ["18:00", "18:45"]}),
        ] {
            assert_eq!(cmd(&e, "campaign.create", body(&e, extra.clone()), T0).unwrap_err(), why, "{extra}");
            assert_eq!(cmd(&e, "campaign.preview", body(&e, extra.clone()), T0).unwrap_err(), why, "preview refuses it too: {extra}");
        }
        assert_eq!(cmd(&e, "campaign.create", body(&e, json!({"time_mode": "sometimes"})), T0).unwrap_err(), "time_mode must be \"each\" or \"rotate\".");
        assert!(lock(&e.s).list_campaigns(WS).unwrap().is_empty(), "nothing was created");
        // Two hours are enough in both modes; the default mode is each.
        let each = create(&e, json!({}));
        let rot = create(&e, json!({"name": "Rot", "time_mode": "rotate", "times": ["18:00", "21:00"]}));
        assert_eq!(cmd(&e, "campaign.get", json!({"id": each}), T0).unwrap()["time_mode"], "each");
        assert_eq!(cmd(&e, "campaign.get", json!({"id": rot}), T0).unwrap()["time_mode"], "rotate");
        // The same check on update, as a whole: the result is refused and nothing changes.
        let before = cmd(&e, "campaign.get", json!({"id": each}), T0).unwrap();
        for patch in [json!({"times": ["18:00"]}), json!({"times": ["18:00", "18:30"]}), json!({"time_mode": "rotate", "times": ["07:00", "07:30"]})] {
            let mut p = patch.clone();
            p["id"] = json!(each);
            assert_eq!(cmd(&e, "campaign.update", p, T0).unwrap_err(), why, "{patch}");
        }
        assert_eq!(cmd(&e, "campaign.get", json!({"id": each}), T0).unwrap(), before);
        cmd(&e, "campaign.update", json!({"id": each, "time_mode": "rotate"}), T0).unwrap();
        assert_eq!(lock(&e.s).get_campaign(each).unwrap().unwrap().time_mode, "rotate");
    }

    #[test]
    fn s3_rotate_takes_one_time_per_date_cycling_and_keeps_its_place_after_the_look_back() {
        let c = spec_of(json!({"time_mode": "rotate", "every_days": 1, "times": ["09:00", "12:00", "15:00"], "horizon_days": 4}));
        assert_eq!(
            keys(&occurrences(&c, T0).unwrap()),
            ["2026-03-01 09:00 #7", "2026-03-01 09:00 #8", "2026-03-02 12:00 #7", "2026-03-02 12:00 #8", "2026-03-03 15:00 #7", "2026-03-03 15:00 #8",
             "2026-03-04 09:00 #7", "2026-03-04 09:00 #8"],
            "one occurrence per account per date, the next time each date, then round again"
        );
        // Starting long before: the place in the cycle counts from the start date, not from the look-back.
        let old = spec_of(json!({"time_mode": "rotate", "every_days": 1, "accounts": [7], "times": ["09:00", "12:00", "15:00"], "starts_on": "2026-02-02", "horizon_days": 1}));
        let got = keys(&occurrences(&old, T0).unwrap());
        assert_eq!(&got[..2], ["2026-02-22 15:00 #7", "2026-02-23 09:00 #7"], "Feb 22 is the 21st date since Feb 2: 20 % 3 = 2");
        // Only matching dates count: every 2 days, then weekdays.
        let alt = spec_of(json!({"time_mode": "rotate", "every_days": 2, "accounts": [7], "times": ["09:00", "12:00"], "horizon_days": 6}));
        assert_eq!(keys(&occurrences(&alt, T0).unwrap()), ["2026-03-01 09:00 #7", "2026-03-03 12:00 #7", "2026-03-05 09:00 #7"]);
        let wk = spec_of(json!({"time_mode": "rotate", "every_days": null, "weekdays": ["mon", "wed"], "accounts": [7], "times": ["09:00", "12:00"], "horizon_days": 10}));
        assert_eq!(keys(&occurrences(&wk, T0).unwrap()), ["2026-03-02 09:00 #7", "2026-03-04 12:00 #7", "2026-03-09 09:00 #7"]);
    }

    #[test]
    fn s3_a_daily_rotating_campaign_with_two_hours_is_scheduled_whole_without_rule_skips() {
        let e = env("daily-rotate", 1);
        variants(&e, "V", 8);
        let id = create(&e, json!({"time_mode": "rotate", "times": ["18:00", "21:00"], "every_days": 1, "horizon_days": 5}));
        run(&e, T0);
        assert_eq!(
            summary(&e, id).iter().map(|r| (r.0.as_str(), r.1.as_str(), r.2.as_str(), r.3.clone())).collect::<Vec<_>>(),
            [("2026-03-01", "18:00", "scheduled", None), ("2026-03-02", "21:00", "scheduled", None), ("2026-03-03", "18:00", "scheduled", None),
             ("2026-03-04", "21:00", "scheduled", None), ("2026-03-05", "18:00", "scheduled", None)],
            "every day of the horizon, none skipped by the rule"
        );
        let hours: Vec<u8> = lock(&e.s).list_slots().unwrap().iter().map(|s| s.local_hour).collect();
        assert_eq!(hours, [18, 21, 18, 21, 18]);
    }

    // S5: only the drafts of the campaign's own job are approved.
    #[test]
    fn s5_auto_approve_approves_exactly_the_drafts_of_the_campaigns_job() {
        let e = env("own-job", 1);
        assign_writer(&e);
        let id = create(&e, json!({"auto_generate": true, "auto_approve": true}));
        run(&e, T0);
        let job = lock(&e.s).get_campaign(id).unwrap().unwrap().gen_job.unwrap();
        // The owner generates by hand on the same template while the campaign's job is in flight.
        let manual = crate::flow::command(&e.s, &e.runner, "variants.generate", &json!({"template_id": e.template, "count": 3}).to_string()).unwrap().unwrap()["job"].as_i64().unwrap();
        wait_job(&e, job);
        wait_job(&e, manual);
        run(&e, T0 + 60);
        let st = lock(&e.s);
        assert_eq!(st.draft_variants_of_job(job).unwrap(), Vec::<i64>::new(), "the campaign's drafts were approved");
        assert_eq!(st.draft_variants_of_job(manual).unwrap().len(), 3, "the manual job's drafts are left for the owner");
        let all = st.list_variants(WS, Some(e.template)).unwrap();
        assert_eq!(all.iter().filter(|v| v.status != "draft").count(), 2, "needed 2: both from the campaign's job, now approved (or already scheduled)");
        assert_eq!(all.iter().filter(|v| v.status == "draft").count(), 3);
    }

    // S7: planner prompt.
    #[test]
    fn s7_the_planner_prompt_lists_the_active_campaigns_of_the_workspace() {
        let e = env("prompt", 2);
        lock(&e.s).set_assignment(&Assignment { role: Role::Planner, provider: Provider::Claude, model: "sonnet".into() }).unwrap();
        create(&e, json!({"name": "Night montage rotation", "every_days": 2, "accounts": [e.accounts[0], e.accounts[1]], "time_mode": "rotate", "times": ["18:00", "23:00"]}));
        let paused = create(&e, json!({"name": "Old routine", "every_days": null, "weekdays": ["mon", "fri"]}));
        cmd(&e, "campaign.pause", json!({"id": paused}), T0).unwrap();
        let ask = |e: &Env| {
            let calls = e.writer.prompts.lock().unwrap().len();
            let r = crate::flow::command(&e.s, &e.runner, "chat.plan", &json!({"message": "hello", "time_zone": "UTC"}).to_string()).unwrap().unwrap();
            let job = r["job"].as_i64().unwrap();
            wait_job(e, job);
            e.writer.prompts.lock().unwrap()[calls].clone()
        };
        let prompt = ask(&e);
        assert!(prompt.contains("- \"Night montage rotation\": every 2 days rotating through 18:00, 23:00 (UTC) on @acct0, @acct1"), "{prompt}");
        assert!(!prompt.contains("Old routine"), "a paused campaign is not listed");
        cmd(&e, "campaign.resume", json!({"id": paused}), T0).unwrap();
        assert!(ask(&e).contains("- \"Old routine\": on mon, fri at 18:00, 19:00 (UTC) on @acct0"));
        // A workspace without campaigns says so.
        let other = lock(&e.s).create_workspace("Other", Some(&e.dir.join("o").to_string_lossy()), 1).unwrap();
        assert!(prompt_block(&lock(&e.s), other) == "(none)");
    }

    // Blocker B1: a variant is never scheduled twice, whoever races for it.
    const ROUNDS: usize = 150;

    /// Run `a` and `b` at the same moment on a fresh environment with one approved variant and
    /// check that exactly one slot exists, linked to it, with its project on disk.
    fn race(tag: &str, a: impl Fn(&Env, i64) + Sync, b: impl Fn(&Env, i64) + Sync) {
        for round in 0..ROUNDS {
            let e = env(tag, 1);
            let v = variants(&e, "V", 1)[0];
            let go = std::sync::Barrier::new(2);
            std::thread::scope(|sc| {
                sc.spawn(|| {
                    go.wait();
                    a(&e, v)
                });
                sc.spawn(|| {
                    go.wait();
                    b(&e, v)
                });
            });
            let st = lock(&e.s);
            let slots = st.list_slots().unwrap();
            assert_eq!(slots.len(), 1, "round {round}: one variant, one slot");
            assert!(slots[0].project_dir.is_dir(), "round {round}: the slot's project exists");
            let var = st.get_variant(v).unwrap().unwrap();
            assert_eq!((var.status.as_str(), var.slot_id), ("scheduled", Some(slots[0].id)), "round {round}");
        }
    }

    fn schedule(e: &Env, v: i64, days: i64, hour: u8) -> Result<Value, String> {
        schedule_variant(&e.s, WS, v, e.accounts[0], T0 + days * 86_400 + i64::from(hour) * 3600, hour, None, T0)
    }

    #[test]
    fn b1_the_campaign_and_variant_schedule_never_give_one_variant_two_slots() {
        race("race-camp", |e, _| {
            let id = create(e, json!({}));
            run(e, T0);
            let _ = id;
        }, |e, v| {
            let _ = schedule(e, v, 3, 10);
        });
    }

    #[test]
    fn b1_two_variant_schedule_calls_never_give_one_variant_two_slots() {
        race("race-two", |e, v| drop(schedule(e, v, 3, 10)), |e, v| drop(schedule(e, v, 4, 11)));
    }

    #[test]
    fn b1_plan_accept_and_variant_schedule_never_give_one_variant_two_slots() {
        race("race-plan", |e, v| {
            let job = lock(&e.s).create_ai_job(WS, "plan", None, 1).unwrap();
            let p = json!([{"ok": true, "variant_id": v, "account_id": e.accounts[0], "date": "2026-03-05", "time": "12:00"}]);
            lock(&e.s).save_plan(job, "r", &p, "UTC", 1).unwrap();
            let _ = crate::planner::accept(&e.s, WS, job, &[0], T0);
        }, |e, v| drop(schedule(e, v, 3, 10)));
    }

    #[test]
    fn b1_a_reserved_variant_is_refused_and_released_when_the_scheduling_fails() {
        let e = env("reserve", 1);
        let v = variants(&e, "V", 1)[0];
        lock(&e.s).reserve_variant(v).unwrap();
        assert_eq!(schedule(&e, v, 3, 10).unwrap_err(), "This variant is already being scheduled.");
        assert_eq!(lock(&e.s).get_variant(v).unwrap().unwrap().status, "scheduling", "a refused caller leaves the reserver's state alone");
        assert_eq!(lock(&e.s).list_slots().unwrap().len(), 0);
        lock(&e.s).release_variant(v).unwrap();
        // A failure after the reservation (here: a rule clash) frees the variant and keeps only what it built.
        schedule(&e, v, 3, 10).unwrap();
        let w = variants(&e, "W", 1)[0];
        let err = schedule(&e, w, 4, 10).unwrap_err();
        assert!(err.starts_with("rule never_same_hour_twice_in_row"), "{err}");
        let after = lock(&e.s).get_variant(w).unwrap().unwrap();
        assert_eq!((after.status.as_str(), after.slot_id), ("approved", None));
        assert!(!e.dir.join("projects").join(format!("variant-{w}")).exists());
        assert!(e.dir.join("projects").join(format!("variant-{v}")).exists(), "the winner's project is untouched");
    }

    #[test]
    fn b1_a_variant_reserved_when_the_daemon_died_is_approved_again_after_recovery() {
        let e = env("recover", 1);
        let vs = variants(&e, "V", 2);
        lock(&e.s).reserve_variant(vs[0]).unwrap();
        lock(&e.s).recover_ai(10).unwrap();
        for v in vs {
            let v = lock(&e.s).get_variant(v).unwrap().unwrap();
            assert_eq!((v.status.as_str(), v.slot_id), ("approved", None));
        }
    }

    #[test]
    fn b1_the_owner_cannot_set_or_change_the_transient_state() {
        let e = env("owner", 1);
        let v = variants(&e, "V", 1)[0];
        let set = |status: &str| crate::flow::command(&e.s, &e.runner, "variant.set_status", &json!({"id": v, "status": status}).to_string()).unwrap();
        assert_eq!(set("scheduling").unwrap_err(), "The owner can set draft, approved or discarded.");
        assert_eq!(lock(&e.s).get_variant(v).unwrap().unwrap().status, "approved");
        lock(&e.s).reserve_variant(v).unwrap();
        assert_eq!(set("discarded").unwrap_err(), "This variant is being scheduled; try again in a moment.");
        let listed = crate::flow::command(&e.s, &e.runner, "variants.list", &json!({}).to_string()).unwrap().unwrap();
        assert_eq!(listed["variants"][0]["status"], "scheduling", "variants.list shows it");
        lock(&e.s).sync_variants_from_slots().unwrap();
        assert_eq!(lock(&e.s).get_variant(v).unwrap().unwrap().status, "scheduling", "syncing does not break it");
    }

    // Advisory: a DST-gap occurrence sorts by its local time, not first.
    #[test]
    fn dst_gap_occurrences_sort_by_their_local_time_in_campaign_get() {
        let e = env("gap", 1);
        variants(&e, "V", 6);
        // Madrid, 2026-03-29: 02:30 does not exist. now = 2026-03-28 00:00 UTC.
        let now = 1_774_656_000;
        let id = cmd(&e, "campaign.create", body(&e, json!({"time_zone": "Europe/Madrid", "times": ["02:30", "18:00"], "starts_on": "2026-03-28", "horizon_days": 2})), now).unwrap()["id"].as_i64().unwrap();
        run(&e, now);
        let got = cmd(&e, "campaign.get", json!({"id": id}), now).unwrap();
        let occ = got["occurrences"].as_array().unwrap();
        let order: Vec<(&str, &str)> = occ.iter().map(|o| (o["local_date"].as_str().unwrap(), o["local_time"].as_str().unwrap())).collect();
        assert_eq!(order, [("2026-03-28", "02:30"), ("2026-03-28", "18:00"), ("2026-03-29", "02:30"), ("2026-03-29", "18:00")]);
        let gap = &occ[2];
        assert_eq!(gap["outcome"], "skipped");
        assert_ne!(gap["at"], 0, "the nominal instant, not 0");
    }
}
