//! What Calendar says about the workspace's campaigns.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Campaign {
    pub id: i64,
    pub name: String,
    pub active: bool,
    /// "Every 2 days · 18:00, 21:00 · 2 accounts".
    pub plan: String,
    /// Something the owner has to do before it can go on.
    pub attention: Option<String>,
}

/// Campaigns that can be read, active first; a malformed one is left out.
pub(crate) fn parse(reply: &Value) -> Vec<Campaign> {
    let mut all: Vec<Campaign> = reply["campaigns"].as_array().into_iter().flatten().filter_map(one).collect();
    all.sort_by_key(|c| !c.active);
    all
}

fn one(v: &Value) -> Option<Campaign> {
    let active = v["state"].as_str()? == "active";
    let mut plan = vec![cadence(v)?];
    let times: Vec<&str> = v["times"].as_array()?.iter().filter_map(Value::as_str).collect();
    if v["time_mode"] == "rotate" {
        plan.push(format!("{} in turn", times.join(", ")));
    } else {
        plan.push(times.join(", "));
    }
    plan.push(counted(v["accounts"].as_array()?.len() as i64, "account"));
    if let Some(end) = v["ends_on"].as_str() {
        plan.push(format!("until {end}"));
    }
    Some(Campaign {
        id: v["id"].as_i64()?,
        name: v["name"].as_str()?.to_owned(),
        active,
        plan: plan.join(" · "),
        // A paused campaign needs nothing.
        attention: active.then(|| attention(v)).flatten(),
    })
}

fn cadence(v: &Value) -> Option<String> {
    if let Some(days) = v["weekdays"].as_array() {
        let names: Vec<String> = days
            .iter()
            .filter_map(Value::as_str)
            .map(|d| {
                let mut letters = d.chars();
                letters.next().map_or(String::new(), |c| c.to_uppercase().collect::<String>() + letters.as_str())
            })
            .collect();
        return Some(names.join(", "));
    }
    match v["every_days"].as_i64()? {
        1 => Some("Every day".into()),
        n => Some(format!("Every {n} days")),
    }
}

fn attention(v: &Value) -> Option<String> {
    if let Some(note) = v["generation"]["note"].as_str().filter(|n| !n.trim().is_empty()) {
        return Some(note.to_owned());
    }
    let short = v["needed"].as_i64()? - v["available"].as_i64()?;
    (short > 0).then(|| format!("{} still need{} an approved variant.", counted(short, "upload"), if short == 1 { "s" } else { "" }))
}

fn counted(n: i64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// "2 active · 1 paused".
pub(crate) fn summary(all: &[Campaign]) -> String {
    let active = all.iter().filter(|c| c.active).count();
    match (active, all.len() - active) {
        (a, 0) => format!("{a} active"),
        (0, p) => format!("{p} paused"),
        (a, p) => format!("{a} active · {p} paused"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Detail {
    pub name: String,
    pub settings: Vec<(&'static str, String)>,
    pub occurrences: Vec<Occurrence>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Occurrence {
    /// "2026-03-01 18:00 · @a", in the campaign's time zone.
    pub when: String,
    pub outcome: &'static str,
    /// The variant's title, or why it was skipped.
    pub what: Option<String>,
    pub slot_id: Option<i64>,
}

/// `campaign.get`; `accounts` names the ids the owner knows.
pub(crate) fn detail(reply: &Value, accounts: &[(i64, &str)]) -> Option<Detail> {
    let rows = reply["occurrences"].as_array()?;
    let handle = |id: i64| {
        let known = accounts.iter().find(|a| a.0 == id).map(|a| a.1.to_owned());
        let seen = || rows.iter().find(|r| r["account_id"] == id).and_then(|r| r["account"].as_str()).map(str::to_owned);
        known.or_else(seen).unwrap_or_else(|| format!("Account #{id}"))
    };
    let text = |v: &Value| v.as_str().filter(|t| !t.trim().is_empty()).map(str::to_owned);
    let times: Vec<&str> = reply["times"].as_array()?.iter().filter_map(Value::as_str).collect();
    let turn = if reply["time_mode"] == "rotate" { "one a day, in turn" } else { "every time, each day" };
    let names: Vec<String> = reply["accounts"].as_array()?.iter().filter_map(Value::as_i64).map(handle).collect();
    let runs = match (text(&reply["starts_on"]), text(&reply["ends_on"])) {
        (Some(from), Some(to)) => format!("from {from} until {to}"),
        (Some(from), None) => format!("from {from}, no end date"),
        (None, Some(to)) => format!("until {to}"),
        (None, None) => "no end date".into(),
    };
    let mut settings = vec![
        ("State", if reply["state"] == "active" { "Active" } else { "Paused" }.to_owned()),
        ("Template", text(&reply["template_name"]).unwrap_or_else(|| format!("#{}", reply["template_id"]))),
        ("Cadence", cadence(reply)?),
        ("Times", format!("{} ({turn})", times.join(", "))),
        ("Accounts", names.join(", ")),
        ("Time zone", text(&reply["time_zone"]).unwrap_or_default()),
        ("Runs", runs),
        ("Planned ahead", counted(reply["horizon_days"].as_i64()?, "day")),
        ("Publishing", if reply["auto_publish"].is_null() { "You publish each post yourself" } else { "Posts automatically" }.to_owned()),
        ("New variants", match (reply["auto_generate"] == true, reply["auto_approve"] == true) {
            (false, _) => "Not written automatically",
            (true, false) => "Written automatically; you approve them",
            (true, true) => "Written and approved automatically",
        }.to_owned()),
        ("Variants", format!("{} available, {} needed", reply["available"].as_i64()?, reply["needed"].as_i64()?)),
    ];
    if !reply["generation"]["job"].is_null() {
        settings.push(("Writing", "Writing variants…".into()));
    }
    if let Some(note) = text(&reply["generation"]["note"]) {
        settings.push(("Note", note));
    }
    let occurrences = rows
        .iter()
        .filter_map(|r| {
            let outcome = match r["outcome"].as_str()? {
                "scheduled" => "Scheduled",
                "skipped" => "Skipped",
                _ => "Pending",
            };
            let account = text(&r["account"]).unwrap_or_else(|| handle(r["account_id"].as_i64().unwrap_or_default()));
            Some(Occurrence {
                when: format!("{} {} · {account}", r["local_date"].as_str()?, r["local_time"].as_str()?),
                outcome,
                what: if outcome == "Skipped" { text(&r["reason"]).map(|why| plain(&why)) } else { text(&r["variant_title"]) },
                slot_id: r["slot_id"].as_i64(),
            })
        })
        .collect();
    Some(Detail { name: text(&reply["name"])?, settings, occurrences })
}

/// The daemon's skip reason as a sentence; one it did not foresee stays as is.
fn plain(reason: &str) -> String {
    match reason {
        "no variant available" => "No approved variant was available.".into(),
        "account no longer linked" => "The account is no longer linked.".into(),
        "time already past" => "The time had already passed.".into(),
        "interrupted before it finished" => "Interrupted before it finished.".into(),
        _ => match reason.strip_prefix("rule ").and_then(|r| r.split_once(": ")) {
            Some((_, why)) => format!("Rule clash: {why}"),
            None => reason.to_owned(),
        },
    }
}

/// What `campaign.remove` did.
pub(crate) fn removed(name: &str, cancel: bool, reply: &Value) -> String {
    let after = if !cancel {
        "Its planned posts stay in the calendar.".to_owned()
    } else {
        let n = reply["cancelled"].as_i64().unwrap_or_default();
        let mut text = format!("{} {} cancelled.", counted(n, "planned post"), if n == 1 { "was" } else { "were" });
        let kept = reply["disarmed"].as_i64().unwrap_or_default();
        if kept > 0 {
            text.push_str(&format!(" {} already rendered {} in the calendar and will not post by {}.", counted(kept, "post"), if kept == 1 { "stays" } else { "stay" }, if kept == 1 { "itself" } else { "themselves" }));
        }
        text
    };
    format!("“{name}” was removed. {after}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn campaign(id: i64, extra: Value) -> Value {
        let mut v = json!({"id": id, "name": "Night", "template_id": 1, "accounts": [1, 2], "times": ["18:00", "21:00"], "time_mode": "each",
            "every_days": 2, "weekdays": null, "ends_on": null, "horizon_days": 14, "state": "active", "needed": 3, "available": 3,
            "generation": {"job": null, "last_started_at": null, "note": null}});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }
    fn only(extra: Value) -> Campaign {
        parse(&json!({"campaigns": [campaign(1, extra)]})).remove(0)
    }

    #[test]
    fn a_campaign_says_when_where_and_until_when_it_posts() {
        assert_eq!(only(json!({})).plan, "Every 2 days · 18:00, 21:00 · 2 accounts");
        assert_eq!(only(json!({"every_days": 1, "accounts": [4], "time_mode": "rotate"})).plan, "Every day · 18:00, 21:00 in turn · 1 account");
        assert_eq!(only(json!({"every_days": null, "weekdays": ["mon", "fri"], "ends_on": "2027-01-31"})).plan, "Mon, Fri · 18:00, 21:00 · 2 accounts · until 2027-01-31");
    }

    #[test]
    fn an_active_campaign_says_what_it_is_missing_and_a_paused_one_does_not() {
        assert_eq!(only(json!({})).attention, None);
        assert_eq!(only(json!({"available": 2})).attention.as_deref(), Some("1 upload still needs an approved variant."));
        assert_eq!(only(json!({"available": 0})).attention.as_deref(), Some("3 uploads still need an approved variant."));
        let note = json!({"available": 0, "generation": {"note": "No model is assigned to Variant writer. Choose one in Models."}});
        assert_eq!(only(note).attention.as_deref(), Some("No model is assigned to Variant writer. Choose one in Models."));
        assert_eq!(only(json!({"available": 0, "state": "paused"})).attention, None);
    }

    #[test]
    fn active_campaigns_come_first_and_unreadable_ones_are_left_out() {
        let all = parse(&json!({"campaigns": [campaign(1, json!({"state": "paused"})), {"id": 9}, campaign(2, json!({}))]}));
        assert_eq!(all.iter().map(|c| (c.id, c.active)).collect::<Vec<_>>(), [(2, true), (1, false)]);
        assert_eq!(summary(&all), "1 active · 1 paused");
        assert_eq!((summary(&all[..1]), summary(&all[1..])), ("1 active".into(), "1 paused".into()));
        assert!(parse(&json!({})).is_empty());
    }

    fn occurrence(extra: Value) -> Value {
        let mut v = json!({"id": 1, "local_date": "2027-01-02", "local_time": "18:00", "account_id": 1, "account": "@a", "outcome": "scheduled",
            "reason": null, "slot_id": 7, "variant_id": 3, "variant_title": "Hook one"});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    #[test]
    fn a_detail_shows_every_setting() {
        let reply = campaign(1, json!({"time_zone": "UTC", "starts_on": "2027-01-01", "horizon_days": 14, "auto_publish": null,
            "auto_generate": false, "auto_approve": false, "occurrences": []}));
        let d = detail(&reply, &[(1, "@a")]).unwrap();
        assert_eq!(d.name, "Night");
        let text: Vec<String> = d.settings.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        assert_eq!(text, ["State: Active", "Template: #1", "Cadence: Every 2 days", "Times: 18:00, 21:00 (every time, each day)", "Accounts: @a, Account #2",
            "Time zone: UTC", "Runs: from 2027-01-01, no end date", "Planned ahead: 14 days", "Publishing: You publish each post yourself",
            "New variants: Not written automatically", "Variants: 3 available, 3 needed"]);
        let other = campaign(1, json!({"state": "paused", "time_mode": "rotate", "ends_on": "2027-02-01", "horizon_days": 1, "auto_publish": {"privacy_level": "SELF_ONLY"},
            "auto_generate": true, "auto_approve": true, "generation": {"job": 4, "note": "Note."}, "occurrences": []}));
        let d = detail(&other, &[]).unwrap();
        let get = |k: &str| d.settings.iter().find(|s| s.0 == k).map(|s| s.1.as_str());
        assert_eq!(get("State"), Some("Paused"));
        assert_eq!(get("Times"), Some("18:00, 21:00 (one a day, in turn)"));
        assert_eq!(get("Runs"), Some("until 2027-02-01"));
        assert_eq!(get("Planned ahead"), Some("1 day"));
        assert_eq!(get("Publishing"), Some("Posts automatically"));
        assert_eq!(get("New variants"), Some("Written and approved automatically"));
        assert_eq!(get("Writing"), Some("Writing variants…"));
        assert_eq!(get("Note"), Some("Note."));
        assert!(detail(&json!({}), &[]).is_none());
    }

    #[test]
    fn occurrences_say_their_outcome_and_why_they_were_skipped() {
        let skipped = |reason: &str| occurrence(json!({"outcome": "skipped", "reason": reason, "slot_id": null, "variant_title": null}));
        let reply = campaign(1, json!({"occurrences": [occurrence(json!({})), skipped("no variant available"), skipped("account no longer linked"),
            skipped("time already past"), skipped("interrupted before it finished"), skipped("rule never_same_hour_twice_in_row: same hour."),
            skipped("missing file x.mp4"), occurrence(json!({"outcome": "pending", "slot_id": null, "variant_title": null, "account": null, "account_id": 9}))]}));
        let all = detail(&reply, &[]).unwrap().occurrences;
        assert_eq!(all[0], Occurrence { when: "2027-01-02 18:00 · @a".into(), outcome: "Scheduled", what: Some("Hook one".into()), slot_id: Some(7) });
        assert!(all[1..7].iter().all(|o| o.outcome == "Skipped" && o.slot_id.is_none()));
        let why: Vec<&str> = all[1..7].iter().filter_map(|o| o.what.as_deref()).collect();
        assert_eq!(why, ["No approved variant was available.", "The account is no longer linked.", "The time had already passed.",
            "Interrupted before it finished.", "Rule clash: same hour.", "missing file x.mp4"]);
        assert_eq!((all[7].outcome, all[7].what.clone(), all[7].when.as_str()), ("Pending", None, "2027-01-02 18:00 · Account #9"));
    }

    #[test]
    fn removing_says_what_happened_to_the_planned_posts() {
        assert_eq!(removed("Night", false, &json!({"cancelled": 0})), "“Night” was removed. Its planned posts stay in the calendar.");
        assert_eq!(removed("Night", true, &json!({"cancelled": 1})), "“Night” was removed. 1 planned post was cancelled.");
        assert_eq!(removed("Night", true, &json!({"cancelled": 2})), "“Night” was removed. 2 planned posts were cancelled.");
    }
}
