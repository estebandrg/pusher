//! What Calendar says about the workspace's campaigns (`campaign.list`).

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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn campaign(id: i64, extra: Value) -> Value {
        let mut v = json!({"id": id, "name": "Night", "template_id": 1, "accounts": [1, 2], "times": ["18:00", "21:00"], "time_mode": "each",
            "every_days": 2, "weekdays": null, "ends_on": null, "state": "active", "needed": 3, "available": 3,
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
}
