//! What the chat shows from the Planner: its reply and the slots it proposes.
//! Pure parsing and rules, so they are unit tested. Contract: odd/tasks/finish.md.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    pub index: usize,
    pub variant_id: i64,
    pub variant_title: String,
    pub account_id: i64,
    pub account: String,
    pub at: i64,
    pub local: String,
    /// Passed every check (the variant, the account, the time, the owner's rules).
    pub ok: bool,
    /// Why it cannot be scheduled, in words, when `ok` is false.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub reply: String,
    pub proposals: Vec<Proposal>,
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

pub fn parse_plan(reply: &Value) -> Plan {
    let proposals = reply["proposals"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, p)| {
            Some(Proposal {
                index,
                variant_id: p.get("variant_id")?.as_i64()?,
                variant_title: text(p, "variant_title"),
                account_id: p.get("account_id")?.as_i64()?,
                account: text(p, "account"),
                at: p.get("at").and_then(Value::as_i64).unwrap_or(0),
                local: text(p, "local"),
                ok: p.get("ok").and_then(Value::as_bool).unwrap_or(false),
                reason: p.get("reason").and_then(Value::as_str).filter(|r| !r.is_empty()).map(str::to_owned),
            })
        })
        .collect();
    Plan { reply: text(reply, "reply"), proposals }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcceptResult {
    pub index: usize,
    pub ok: bool,
    pub slot_id: Option<i64>,
    pub reason: Option<String>,
}

pub fn parse_accept(reply: &Value) -> Vec<AcceptResult> {
    reply["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(AcceptResult {
                index: usize::try_from(r.get("index")?.as_u64()?).ok()?,
                ok: r.get("ok").and_then(Value::as_bool).unwrap_or(false),
                slot_id: r.get("slot_id").and_then(Value::as_i64),
                reason: r.get("reason").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect()
}

/// The proposals the owner may accept: only those that passed every check.
pub fn acceptable(plan: &Plan, chosen: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = chosen.iter().copied().filter(|i| plan.proposals.iter().any(|p| p.index == *i && p.ok)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// "2 of 3 can be scheduled" — or why none can.
pub fn summary(plan: &Plan) -> String {
    let ok = plan.proposals.iter().filter(|p| p.ok).count();
    match (plan.proposals.len(), ok) {
        (0, _) => "No slots proposed.".into(),
        (n, 0) => format!("None of the {n} proposed slots can be scheduled; see the reasons below."),
        (n, k) if n == k => format!("{n} slot(s) ready to schedule."),
        (n, k) => format!("{k} of {n} proposed slots can be scheduled."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan() -> Plan {
        parse_plan(&json!({"reply": "Two posts for tomorrow.", "proposals": [
            {"variant_id": 4, "variant_title": "Neon Cold Open", "account_id": 1, "account": "@a", "at": 1000, "local_hour": 18, "local": "2026-12-18 18:00", "ok": true, "reason": null},
            {"variant_id": 5, "variant_title": "Second", "account_id": 1, "account": "@a", "at": 2000, "local_hour": 18, "local": "2026-12-19 18:00", "ok": false, "reason": "rule never_same_hour_twice_in_row: …"},
            {"variant_title": "no ids"}
        ]}))
    }

    #[test]
    fn a_plan_parses_with_reasons_and_skips_rows_without_ids() {
        let p = plan();
        assert_eq!(p.reply, "Two posts for tomorrow.");
        assert_eq!(p.proposals.len(), 2);
        assert_eq!((p.proposals[0].ok, p.proposals[0].local.as_str(), p.proposals[0].reason.clone()), (true, "2026-12-18 18:00", None));
        assert!(!p.proposals[1].ok && p.proposals[1].reason.as_deref().unwrap().starts_with("rule "));
        assert!(parse_plan(&json!({})).proposals.is_empty());
    }

    #[test]
    fn only_proposals_that_passed_every_check_can_be_accepted_once() {
        let p = plan();
        assert_eq!(acceptable(&p, &[1, 0, 0, 7]), [0], "a rejected, a repeated and an unknown index are dropped");
        assert!(acceptable(&p, &[]).is_empty());
        assert_eq!(summary(&p), "1 of 2 proposed slots can be scheduled.");
        assert_eq!(summary(&parse_plan(&json!({"proposals": []}))), "No slots proposed.");
    }

    #[test]
    fn accept_results_parse() {
        let r = parse_accept(&json!({"results": [{"index": 0, "ok": true, "slot_id": 9, "reason": null}, {"index": 1, "ok": false, "slot_id": null, "reason": "taken"}, {"ok": true}]}));
        assert_eq!(r, [AcceptResult { index: 0, ok: true, slot_id: Some(9), reason: None }, AcceptResult { index: 1, ok: false, slot_id: None, reason: Some("taken".into()) }]);
    }
}
