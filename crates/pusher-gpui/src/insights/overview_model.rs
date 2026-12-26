//! What the Calendar and Posts pages show, from the daemon's `slots.overview`.
//! Pure parsing and rules, so they are unit tested. Contract: odd/tasks/finish.md.

use crate::tokens;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct OvPublish {
    pub status: String,
    pub error: Option<String>,
    pub retry: bool,
    pub privacy: Option<String>,
}

/// What the owner agreed to when scheduling: the daemon posts it at the slot time.
#[derive(Debug, Clone, PartialEq)]
pub struct OvAuto {
    pub privacy_level: String,
    pub caption: String,
    pub disable_comment: bool,
    pub disable_duet: bool,
    pub disable_stitch: bool,
    pub ai_label: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OvSlot {
    pub metrics: Value,
    pub id: i64,
    pub account: String,
    pub at: i64,
    pub local_hour: Option<u8>,
    pub title: String,
    pub state: String,
    pub reason: Option<String>,
    pub output: String,
    pub output_exists: bool,
    pub variant_id: Option<i64>,
    pub variant_title: String,
    pub template_name: String,
    pub auto_publish: Option<OvAuto>,
    pub publish: Option<OvPublish>,
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn opt_text(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

/// Slots sorted by time. A slot without an id or a time cannot be shown and is skipped.
pub fn parse_overview(reply: &Value) -> Vec<OvSlot> {
    let mut out: Vec<OvSlot> = reply["slots"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some(OvSlot {
                metrics: s["metrics"].clone(),
                id: s.get("id")?.as_i64()?,
                at: s.get("at")?.as_i64()?,
                account: text(s, "account"),
                local_hour: s
                    .get("local_hour")
                    .and_then(Value::as_u64)
                    .filter(|h| *h < 24)
                    .map(|h| h as u8),
                title: text(s, "title"),
                state: text(s, "state"),
                reason: opt_text(s, "reason"),
                output: text(s, "output"),
                output_exists: flag(s, "output_exists"),
                variant_id: s.get("variant_id").and_then(Value::as_i64),
                variant_title: text(s, "variant_title"),
                template_name: text(s, "template_name"),
                auto_publish: s
                    .get("auto_publish")
                    .filter(|a| a.is_object())
                    .map(|a| OvAuto {
                        privacy_level: text(a, "privacy_level"),
                        caption: text(a, "caption"),
                        disable_comment: flag(a, "disable_comment"),
                        disable_duet: flag(a, "disable_duet"),
                        disable_stitch: flag(a, "disable_stitch"),
                        ai_label: flag(a, "ai_label"),
                    }),
                publish: s
                    .get("publish")
                    .filter(|p| p.is_object())
                    .map(|p| OvPublish {
                        status: text(p, "status"),
                        error: opt_text(p, "error"),
                        retry: flag(p, "retry"),
                        privacy: opt_text(p, "privacy"),
                    }),
            })
        })
        .collect();
    out.sort_by_key(|s| s.at);
    out
}

/// The reply of `publish.status`: the attempt itself, or wrapped as `{"publish": {...}}`.
pub fn parse_publish_status(v: &Value) -> Option<OvPublish> {
    let p = if v.get("publish").is_some_and(Value::is_object) {
        &v["publish"]
    } else {
        v
    };
    let status = text(p, "status");
    (!status.is_empty()).then(|| OvPublish {
        status,
        error: opt_text(p, "error"),
        retry: flag(p, "retry"),
        privacy: opt_text(p, "privacy"),
    })
}

/// An older daemon answers a command it does not have with this.
pub fn is_unknown_command(error: &str) -> bool {
    error.to_lowercase().contains("unknown command")
}

// ------------------------------------------------------------------ states --

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Planned,
    Creating,
    Ready,
    /// A TikTok draft is in the owner's inbox: not a post.
    SentToInbox,
    Published,
    Failed,
    Missed,
    Cancelled,
    Other,
}

pub fn kind(state: &str) -> Kind {
    match state {
        "planned" | "scheduled" => Kind::Planned,
        "creating" | "rendering" => Kind::Creating,
        "ready" => Kind::Ready,
        "sent_to_inbox" => Kind::SentToInbox,
        "published" => Kind::Published,
        "failed" => Kind::Failed,
        "missed" => Kind::Missed,
        "cancelled" | "canceled" | "discarded" => Kind::Cancelled,
        _ => Kind::Other,
    }
}

/// (label, icon, hue) of a slot state, in the owner's words.
pub fn state_label(state: &str) -> (&'static str, &'static str, u32) {
    match kind(state) {
        Kind::Planned => ("Planned", "calendar", tokens::SKY_BLUE),
        Kind::Creating => ("Creating", "loader-circle", tokens::PEACH),
        Kind::Ready => ("Ready", "circle-check", tokens::MINT),
        Kind::SentToInbox => ("In TikTok inbox", "send", tokens::SKY_BLUE),
        Kind::Published => ("Published", "send", tokens::MINT),
        Kind::Failed => ("Failed", "circle-x", tokens::ACCENT_STRONG),
        Kind::Missed => ("Missed", "triangle-alert", tokens::WARN),
        Kind::Cancelled => ("Cancelled", "x", tokens::LABEL),
        Kind::Other => ("Unknown state", "clock", tokens::LABEL),
    }
}

/// Cancelled slots are hidden unless the owner asks for them.
pub fn is_visible(s: &OvSlot, show_cancelled: bool, account: Option<&str>) -> bool {
    (show_cancelled || kind(&s.state) != Kind::Cancelled)
        && account.is_none_or(|a| s.account.eq_ignore_ascii_case(a))
}

pub fn accounts_of(slots: &[OvSlot]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in slots {
        if !s.account.is_empty() && !out.iter().any(|a| a.eq_ignore_ascii_case(&s.account)) {
            out.push(s.account.clone());
        }
    }
    out.sort_by_key(|a| a.to_lowercase());
    out
}

/// One stable colour per account handle.
pub fn account_hue(handle: &str) -> u32 {
    const HUES: [u32; 5] = [
        tokens::ACCENT,
        tokens::LILAC,
        tokens::PEACH,
        tokens::MINT,
        tokens::SKY_BLUE,
    ];
    let h = handle.to_lowercase().bytes().fold(5381u32, |h, b| {
        h.wrapping_mul(33).wrapping_add(u32::from(b))
    });
    HUES[h as usize % HUES.len()]
}

/// Slots that were not run on time and wait for the owner's decision.
pub fn missed(slots: &[OvSlot]) -> Vec<&OvSlot> {
    let mut m: Vec<&OvSlot> = slots
        .iter()
        .filter(|s| kind(&s.state) == Kind::Missed)
        .collect();
    m.sort_by_key(|s| s.at);
    m
}

/// Posts whose video could not be made or could not be published: (id, why).
pub fn failures(slots: &[OvSlot]) -> Vec<(i64, String)> {
    slots
        .iter()
        .filter_map(|s| {
            let refused = s.publish.as_ref().filter(|p| p.status == "failed" && kind(&s.state) == Kind::Ready);
            let why = match (refused, kind(&s.state)) {
                (Some(p), _) => p.error.clone(),
                (None, Kind::Failed) => s.reason.clone(),
                _ => return None,
            };
            Some((s.id, why.unwrap_or_else(|| "No reason was given.".into())))
        })
        .collect()
}

/// The ids not told yet. One that recovered is forgotten, so failing again is news.
pub fn untold(now: &[i64], told: &mut std::collections::HashSet<i64>) -> Vec<i64> {
    told.retain(|id| now.contains(id));
    now.iter().copied().filter(|id| told.insert(*id)).collect()
}

/// Rendered or published videos, plus any whose publishing failed; newest first.
pub fn posts(slots: &[OvSlot]) -> Vec<&OvSlot> {
    let mut p: Vec<&OvSlot> = slots
        .iter()
        .filter(|s| {
            matches!(kind(&s.state), Kind::Ready | Kind::SentToInbox | Kind::Published)
                || s.publish.as_ref().is_some_and(|p| p.status == "failed")
        })
        .collect();
    p.sort_by_key(|s| std::cmp::Reverse(s.at));
    p
}

/// Title and hint of the Posts page while it has no post to show.
pub fn posts_empty(slots: &[OvSlot]) -> (&'static str, String) {
    let waiting = slots
        .iter()
        .filter(|s| matches!(kind(&s.state), Kind::Planned | Kind::Creating))
        .count();
    let hint = match waiting {
        0 => return ("No posts yet", "Schedule a video to see its progress here.".into()),
        1 => "1 scheduled post will appear here when its video is ready.".into(),
        n => format!("{n} scheduled posts will appear here when their videos are ready."),
    };
    ("No finished videos yet", hint)
}

// -------------------------------------------------------------------- week --

pub(crate) fn local_date(at: i64, tz: &TimeZone) -> Option<Date> {
    Timestamp::from_second(at)
        .ok()
        .map(|t| t.to_zoned(tz.clone()).date())
}

pub fn monday_of(date: Date) -> Date {
    date.checked_sub(Span::new().days(i64::from(date.weekday().to_monday_zero_offset())))
        .unwrap_or(date)
}

/// The Monday of the week that is `offset` weeks from the one containing `now`.
pub fn week_start(now: i64, offset: i32, tz: &TimeZone) -> Date {
    let today = local_date(now, tz).unwrap_or(Date::constant(1970, 1, 1));
    let monday = monday_of(today);
    monday
        .checked_add(Span::new().days(7 * i64::from(offset)))
        .unwrap_or(monday)
}

pub fn week_days(monday: Date) -> Vec<Date> {
    (0..7)
        .map(|i| monday.checked_add(Span::new().days(i)).unwrap_or(monday))
        .collect()
}

/// Indexes into `slots` for each day of the week starting at `monday`, in local
/// time and ordered by time. Day boundaries follow the zone, so a clock change
/// never moves a slot to another day.
pub fn bucket_week(
    slots: &[OvSlot],
    monday: Date,
    tz: &TimeZone,
    show: impl Fn(&OvSlot) -> bool,
) -> Vec<Vec<usize>> {
    let mut days: Vec<Vec<usize>> = vec![Vec::new(); 7];
    for (i, s) in slots.iter().enumerate() {
        if !show(s) {
            continue;
        }
        let Some(d) = local_date(s.at, tz) else {
            continue;
        };
        let Ok(span) = monday.until(d) else { continue };
        if (0..7).contains(&span.get_days()) {
            days[span.get_days() as usize].push(i);
        }
    }
    for d in &mut days {
        d.sort_by_key(|&i| slots[i].at);
    }
    days
}

pub fn local_hm(at: i64, tz: &TimeZone) -> String {
    Timestamp::from_second(at)
        .map(|t| t.to_zoned(tz.clone()).strftime("%H:%M").to_string())
        .unwrap_or_default()
}

/// ("Mon", "14") for a column header.
pub fn day_head(d: Date) -> (String, String) {
    (d.strftime("%a").to_string(), d.strftime("%d").to_string())
}

/// "14 Dec – 20 Dec 2026"
pub fn week_range_label(monday: Date) -> String {
    let sunday = monday.checked_add(Span::new().days(6)).unwrap_or(monday);
    format!(
        "{} – {}",
        monday.strftime("%d %b"),
        sunday.strftime("%d %b %Y")
    )
}

pub fn is_today(d: Date, now: i64, tz: &TimeZone) -> bool {
    local_date(now, tz) == Some(d)
}

// ----------------------------------------------------------------- publish --

pub fn publish_words(p: &OvPublish) -> String {
    match p.status.as_str() {
        "preparing" => "Preparing to send it to TikTok.".into(),
        "uploading" => "Uploading it to TikTok.".into(),
        "processing" => "TikTok is processing it.".into(),
        "complete" => "Posted on TikTok.".into(),
        "failed" => {
            let mut s = String::from("Publishing failed");
            match &p.error {
                Some(e) => {
                    s.push_str(": ");
                    s.push_str(e.trim_end_matches('.'));
                    s.push('.');
                }
                None => s.push('.'),
            }
            if p.retry {
                s.push_str(" It can be tried again.");
            }
            s
        }
        "" => "No publishing attempt yet.".into(),
        other => format!("Publishing status: {other}."),
    }
}

pub fn auto_words(a: &OvAuto) -> String {
    let mut s = format!(
        "Pusher posts it by itself at the post time · {}",
        crate::flow_model::privacy_label(&a.privacy_level)
    );
    if a.ai_label {
        s.push_str(" · labelled as AI-generated");
    }
    let off: Vec<&str> = [
        (a.disable_comment, "comments"),
        (a.disable_duet, "duets"),
        (a.disable_stitch, "stitches"),
    ]
    .iter()
    .filter(|(d, _)| *d)
    .map(|(_, n)| *n)
    .collect();
    if !off.is_empty() {
        s.push_str(&format!(" · {} off", off.join(", ")));
    }
    s
}

/// What a slot is called on screen.
pub fn display_title(s: &OvSlot) -> String {
    [&s.title, &s.variant_title]
        .iter()
        .find(|t| !t.trim().is_empty())
        .map_or_else(|| format!("Post #{}", s.id), |t| (*t).clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow_model::parse_local_datetime;
    use serde_json::json;

    fn ny() -> TimeZone {
        TimeZone::get("America/New_York").expect("tz database")
    }

    fn slot(id: i64, account: &str, at: i64, state: &str) -> OvSlot {
        OvSlot {
            metrics: Value::Null,
            id,
            account: account.into(),
            at,
            local_hour: None,
            title: String::new(),
            state: state.into(),
            reason: None,
            output: String::new(),
            output_exists: false,
            variant_id: None,
            variant_title: String::new(),
            template_name: String::new(),
            auto_publish: None,
            publish: None,
        }
    }

    fn at(date: &str, time: &str) -> i64 {
        parse_local_datetime(date, time, &ny()).unwrap().0
    }

    #[test]
    fn the_overview_reply_is_read_with_null_publish_and_auto_publish() {
        let reply = json!({"slots": [
            {"id": 2, "account": "@b", "at": 200, "local_hour": 18, "title": "T", "state": "ready", "reason": null, "output": "/o.mp4", "output_exists": true,
             "variant_id": 9, "variant_title": "V", "template_name": "Tpl",
             "auto_publish": {"privacy_level": "SELF_ONLY", "caption": "hi", "disable_comment": true, "disable_duet": false, "disable_stitch": false, "ai_label": true},
             "publish": {"status": "failed", "error": "token expired", "retry": true, "privacy": "SELF_ONLY"}},
            {"id": 1, "account": "@a", "at": 100, "local_hour": 7, "title": "", "state": "planned", "reason": null, "output": "", "output_exists": false,
             "variant_id": null, "variant_title": "", "template_name": "", "auto_publish": null, "publish": null},
            {"state": "planned"},
            {"id": 3, "at": 300}
        ]});
        let s = parse_overview(&reply);
        assert_eq!(
            s.iter().map(|s| s.id).collect::<Vec<_>>(),
            [1, 2, 3],
            "sorted by time; the slot without id is skipped"
        );
        assert!(s[0].auto_publish.is_none() && s[0].publish.is_none() && s[0].variant_id.is_none());
        assert_eq!(s[0].local_hour, Some(7));
        let a = s[1].auto_publish.as_ref().unwrap();
        assert!(a.disable_comment && a.ai_label && !a.disable_duet);
        let p = s[1].publish.as_ref().unwrap();
        assert_eq!(
            (p.status.as_str(), p.error.as_deref(), p.retry),
            ("failed", Some("token expired"), true)
        );
        assert_eq!(s[2].state, "", "missing fields do not break parsing");
        assert!(parse_overview(&json!({})).is_empty());
        assert!(parse_overview(&json!({"slots": null})).is_empty());
    }

    #[test]
    fn a_publish_status_reply_is_read_plain_or_wrapped() {
        let plain =
            parse_publish_status(&json!({"status": "failed", "error": "boom", "retry": true}))
                .unwrap();
        assert_eq!(
            (plain.status.as_str(), plain.error.as_deref(), plain.retry),
            ("failed", Some("boom"), true)
        );
        assert_eq!(
            parse_publish_status(&json!({"publish": {"status": "complete"}}))
                .unwrap()
                .status,
            "complete"
        );
        assert!(parse_publish_status(&json!({"publish": null})).is_none());
        assert!(parse_publish_status(&json!({})).is_none());
    }

    #[test]
    fn an_old_daemon_is_recognised() {
        assert!(is_unknown_command("Unknown command: slots.overview"));
        assert!(!is_unknown_command("connect: refused"));
    }

    #[test]
    fn states_have_labels_and_cancelled_is_hidden_by_default() {
        assert_eq!(state_label("planned").0, "Planned");
        assert_eq!(state_label("creating").0, "Creating");
        assert_eq!(state_label("rendering").0, "Creating");
        assert_eq!(state_label("ready").0, "Ready");
        assert_eq!(state_label("published").0, "Published");
        assert_eq!(state_label("sent_to_inbox").0, "In TikTok inbox");
        assert_eq!(kind("sent_to_inbox"), Kind::SentToInbox);
        assert!(posts(&[slot(1, "@a", 1, "sent_to_inbox")]).len() == 1, "a draft in the inbox still lists the video to publish or resend");
        assert_eq!(state_label("failed").0, "Failed");
        assert_eq!(state_label("missed").0, "Missed");
        assert_eq!(state_label("cancelled").0, "Cancelled");
        assert_eq!(state_label("???").0, "Unknown state");
        let c = slot(1, "@a", 1, "cancelled");
        let p = slot(2, "@a", 2, "planned");
        assert!(
            !is_visible(&c, false, None)
                && is_visible(&c, true, None)
                && is_visible(&p, false, None)
        );
        assert!(
            is_visible(&p, false, Some("@A")) && !is_visible(&p, false, Some("@b")),
            "the account filter ignores case"
        );
    }

    #[test]
    fn accounts_are_unique_sorted_and_keep_one_colour() {
        let s = [
            slot(1, "@b", 1, "planned"),
            slot(2, "@A", 2, "planned"),
            slot(3, "@a", 3, "planned"),
        ];
        assert_eq!(accounts_of(&s), ["@A", "@b"]);
        assert_eq!(account_hue("@Clips"), account_hue("@clips"));
    }

    #[test]
    fn a_week_is_bucketed_by_local_day_in_order() {
        let tz = ny();
        // Monday 2026-12-14 .. Sunday 2026-12-20 (EST, no clock change).
        let monday = week_start(at("2026-12-17", "12:00"), 0, &tz);
        assert_eq!(monday.to_string(), "2026-12-14");
        let slots = vec![
            slot(1, "@a", at("2026-12-13", "23:30"), "planned"), // the Sunday before: outside
            slot(2, "@a", at("2026-12-14", "00:15"), "planned"),
            slot(3, "@a", at("2026-12-17", "18:00"), "ready"),
            slot(4, "@a", at("2026-12-17", "09:00"), "published"),
            slot(5, "@a", at("2026-12-20", "23:59"), "cancelled"),
            slot(6, "@a", at("2026-12-21", "00:00"), "planned"), // next Monday: outside
        ];
        let days = bucket_week(&slots, monday, &tz, |s| is_visible(s, false, None));
        assert_eq!(days[0], [1], "Monday has the slot just after midnight");
        assert_eq!(
            days[3],
            [3, 2],
            "Thursday ordered by time: 09:00 then 18:00"
        );
        assert!(days[6].is_empty(), "the cancelled Sunday slot is hidden");
        let all = bucket_week(&slots, monday, &tz, |s| is_visible(s, true, None));
        assert_eq!(all[6], [4]);
        assert_eq!(days.iter().map(Vec::len).sum::<usize>(), 3);
    }

    #[test]
    fn a_week_with_a_clock_change_keeps_every_slot_on_its_local_day() {
        let tz = ny();
        // 2026-03-08: clocks jump 02:00 -> 03:00 in New York (a 23 hour day).
        let monday = week_start(at("2026-03-04", "12:00"), 0, &tz);
        assert_eq!(monday.to_string(), "2026-03-02");
        assert_eq!(
            week_start(at("2026-03-04", "12:00"), 1, &tz).to_string(),
            "2026-03-09"
        );
        let slots = vec![
            slot(1, "@a", at("2026-03-08", "00:30"), "planned"),
            slot(2, "@a", at("2026-03-08", "23:30"), "planned"),
            slot(3, "@a", at("2026-03-09", "00:00"), "planned"),
            slot(4, "@a", at("2026-03-07", "23:59"), "planned"),
            slot(5, "@a", at("2026-03-08", "03:00"), "planned"),
        ];
        let days = bucket_week(&slots, monday, &tz, |_| true);
        assert_eq!(days[5], [3], "Saturday");
        assert_eq!(
            days[6],
            [0, 4, 1],
            "Sunday holds 00:30, 03:00 and 23:30 of the short day"
        );
        assert_eq!(
            days.iter().map(Vec::len).sum::<usize>(),
            4,
            "Monday's midnight slot belongs to the next week"
        );
        assert_eq!(local_hm(slots[1].at, &tz), "23:30");
        // The fall-back week (2026-11-01 has 25 hours) gives the same guarantees.
        let monday = week_start(at("2026-10-28", "12:00"), 0, &tz);
        assert_eq!(monday.to_string(), "2026-10-26");
        let slots = vec![
            slot(1, "@a", at("2026-11-01", "00:30"), "planned"),
            slot(2, "@a", at("2026-11-01", "23:30"), "planned"),
            slot(3, "@a", at("2026-11-02", "00:00"), "planned"),
        ];
        let days = bucket_week(&slots, monday, &tz, |_| true);
        assert_eq!(days[6], [0, 1]);
        assert_eq!(days.iter().map(Vec::len).sum::<usize>(), 2);
    }

    #[test]
    fn week_days_run_monday_to_sunday_and_today_is_found() {
        let tz = ny();
        let now = at("2026-12-17", "12:00");
        let d = week_days(week_start(now, 0, &tz));
        assert_eq!(
            (d[0].to_string(), d[6].to_string()),
            ("2026-12-14".into(), "2026-12-20".into())
        );
        assert_eq!(d.iter().filter(|x| is_today(**x, now, &tz)).count(), 1);
        assert!(is_today(d[3], now, &tz));
        assert_eq!(day_head(d[3]), ("Thu".to_string(), "17".to_string()));
        assert_eq!(week_range_label(d[0]), "14 Dec – 20 Dec 2026");
        assert_eq!(week_start(now, 2, &tz).to_string(), "2026-12-28");
        assert_eq!(week_start(now, -1, &tz).to_string(), "2026-12-07");
    }

    #[test]
    fn the_missed_banner_lists_only_missed_slots_oldest_first() {
        let s = [
            slot(1, "@a", 30, "missed"),
            slot(2, "@a", 10, "planned"),
            slot(3, "@b", 20, "missed"),
            slot(4, "@b", 5, "cancelled"),
        ];
        assert_eq!(missed(&s).iter().map(|s| s.id).collect::<Vec<_>>(), [3, 1]);
        assert!(missed(&s[1..2]).is_empty());
    }

    #[test]
    fn posts_are_rendered_or_published_videos_and_failed_publishes() {
        let mut failed = slot(4, "@a", 40, "ready");
        failed.publish = Some(OvPublish {
            status: "failed".into(),
            error: Some("no".into()),
            retry: false,
            privacy: None,
        });
        let mut failed_other = slot(5, "@a", 50, "failed");
        failed_other.publish = Some(OvPublish {
            status: "failed".into(),
            error: None,
            retry: false,
            privacy: None,
        });
        let s = [
            slot(1, "@a", 10, "ready"),
            slot(2, "@a", 20, "published"),
            slot(3, "@a", 30, "planned"),
            failed,
            failed_other,
            slot(6, "@a", 60, "missed"),
        ];
        assert_eq!(
            posts(&s).iter().map(|s| s.id).collect::<Vec<_>>(),
            [5, 4, 2, 1],
            "newest first; planned and missed are not posts"
        );
    }

    #[test]
    fn an_empty_posts_page_counts_what_is_already_scheduled() {
        assert_eq!(
            posts_empty(&[slot(1, "@a", 10, "cancelled"), slot(2, "@a", 20, "missed")]),
            ("No posts yet", "Schedule a video to see its progress here.".into())
        );
        assert_eq!(
            posts_empty(&[slot(1, "@a", 10, "planned")]),
            ("No finished videos yet", "1 scheduled post will appear here when its video is ready.".into())
        );
        assert_eq!(
            posts_empty(&[slot(1, "@a", 10, "planned"), slot(2, "@a", 20, "creating")]),
            ("No finished videos yet", "2 scheduled posts will appear here when their videos are ready.".into())
        );
    }

    #[test]
    fn a_failure_is_told_once_until_it_recovers_and_fails_again() {
        let refused = |id, state: &str| {
            let mut s = slot(id, "@a", 10, state);
            s.publish = Some(OvPublish { status: "failed".into(), error: Some("audit".into()), retry: false, privacy: None });
            s
        };
        let mut broken = slot(2, "@a", 20, "failed");
        broken.reason = Some("no ffmpeg".into());
        let all = [refused(1, "ready"), broken, refused(3, "published"), slot(4, "@a", 40, "missed"), slot(5, "@a", 50, "ready"), slot(6, "@a", 60, "failed")];
        assert_eq!(failures(&all), [(1, "audit".to_owned()), (2, "no ffmpeg".into()), (6, "No reason was given.".into())]);
        let mut told = Default::default();
        assert_eq!(untold(&[1, 2], &mut told), [1, 2]);
        assert!(untold(&[1, 2], &mut told).is_empty());
        assert_eq!(untold(&[2, 7], &mut told), [7]);
        assert_eq!(untold(&[1, 2, 7], &mut told), [1], "1 recovered and failed again");
    }

    #[test]
    fn publish_status_is_told_in_words() {
        let p = |status: &str, error: Option<&str>, retry: bool| OvPublish {
            status: status.into(),
            error: error.map(Into::into),
            retry,
            privacy: None,
        };
        assert_eq!(
            publish_words(&p("complete", None, false)),
            "Posted on TikTok."
        );
        assert_eq!(
            publish_words(&p("uploading", None, false)),
            "Uploading it to TikTok."
        );
        assert_eq!(
            publish_words(&p("failed", Some("token expired."), true)),
            "Publishing failed: token expired. It can be tried again."
        );
        assert_eq!(
            publish_words(&p("failed", None, false)),
            "Publishing failed."
        );
        assert_eq!(
            publish_words(&p("", None, false)),
            "No publishing attempt yet."
        );
        let a = OvAuto {
            privacy_level: "SELF_ONLY".into(),
            caption: String::new(),
            disable_comment: true,
            disable_duet: false,
            disable_stitch: true,
            ai_label: true,
        };
        let w = auto_words(&a);
        assert!(
            w.contains("posts it by itself")
                && w.contains("AI-generated")
                && w.contains("comments, stitches off"),
            "{w}"
        );
    }

    #[test]
    fn a_slot_without_a_title_still_has_a_name() {
        let mut s = slot(7, "@a", 1, "planned");
        assert_eq!(display_title(&s), "Post #7");
        s.variant_title = "Hook A".into();
        assert_eq!(display_title(&s), "Hook A");
        s.title = "Given".into();
        assert_eq!(display_title(&s), "Given");
    }
}
