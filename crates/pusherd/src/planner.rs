//! The Planner: turns what the owner says in chat into concrete proposals
//! (variant + account + exact local date and time), checks each against the
//! system's rules, tells the model why any were rejected so it can correct
//! them, and schedules the ones the owner accepts through the same code path
//! as `variant.schedule`.

use crate::flow::{RULES, Shared, assignment_for, lock, run_recorded, schedule_variant};
use crate::store::{Owned, Store};
use pusher_core::models::{ModelRunner, Role, check_shape};
use pusher_core::slots::{self, NewSlot, Slot, SlotState};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Mutex;

pub const MAX_PROPOSALS: usize = 20;
pub const MAX_MESSAGE: usize = 4_000;

/// Accepting is serialised, so the same proposal can never become two slots.
static ACCEPTING: Mutex<()> = Mutex::new(());

pub fn plan_schema() -> Value {
    json!({
        "type": "object",
        "required": ["reply", "proposals"],
        "properties": {
            "reply": {"type": "string"},
            "proposals": {"type": "array", "maxItems": MAX_PROPOSALS, "items": {
                "type": "object", "required": ["variant_id", "account_id", "date", "time"],
                "properties": {
                    "variant_id": {"type": "integer"}, "account_id": {"type": "integer"},
                    "date": {"type": "string"}, "time": {"type": "string"}
                }
            }}
        }
    })
}

pub fn parse_zone(name: &str) -> Result<jiff::tz::TimeZone, String> {
    if name.is_empty() || name.len() > 64 {
        return Err("time_zone must be an IANA name such as Europe/Madrid.".into());
    }
    jiff::tz::TimeZone::get(name)
        .map_err(|_| format!("Unknown time zone {name:?}; use an IANA name such as Europe/Madrid."))
}

/// `date` `YYYY-MM-DD` and `time` `HH:MM` on the wall clock of `tz` -> (unix seconds, hour).
/// A time that does not exist (spring-forward gap) or happens twice (autumn fold) is refused.
pub fn local_to_utc(tz: &jiff::tz::TimeZone, date: &str, time: &str) -> Result<(i64, u8), String> {
    let bad_date = || format!("{date:?} is not a date written as YYYY-MM-DD.");
    let bad_time = || format!("{time:?} is not a time written as HH:MM.");
    if date.len() != 10 || time.len() != 5 {
        return Err(if date.len() != 10 {
            bad_date()
        } else {
            bad_time()
        });
    }
    let d: jiff::civil::Date = date.parse().map_err(|_| bad_date())?;
    let t: jiff::civil::Time = time.parse().map_err(|_| bad_time())?;
    let dt = d.to_datetime(t);
    let zoned = tz.to_ambiguous_zoned(dt).unambiguous().map_err(|_| {
        format!("{date} {time} does not exist exactly once in {} (a daylight-saving change); pick another time.", tz.iana_name().unwrap_or("that zone"))
    })?;
    Ok((zoned.timestamp().as_second(), dt.hour() as u8))
}

fn local_text(tz: &jiff::tz::TimeZone, at: i64, pattern: &str) -> String {
    match jiff::Timestamp::from_second(at) {
        Ok(ts) => ts.to_zoned(tz.clone()).strftime(pattern).to_string(),
        Err(_) => at.to_string(),
    }
}

fn prompt(
    store: &Mutex<Store>,
    ws: i64,
    tz: &jiff::tz::TimeZone,
    tz_name: &str,
    now: i64,
    message: &str,
) -> Result<String, String> {
    let s = lock(store);
    let linked = s.linked_accounts(ws).map_err(|e| e.to_string())?;
    let accounts: Vec<String> = linked
        .iter()
        .filter(|a| a.auth_state == "linked")
        .map(|a| format!("- id {}: {}", a.id, a.handle))
        .collect();
    let variants: Vec<String> = s
        .list_variants(ws, None)
        .map_err(|e| e.to_string())?
        .iter()
        .filter(|v| v.status == "approved")
        .map(|v| {
            let template = s
                .get_template(v.template_id)
                .ok()
                .flatten()
                .map(|t| t.name)
                .unwrap_or_default();
            format!("- id {}: \"{}\" (template \"{}\")", v.id, v.title, template)
        })
        .collect();
    let existing: Vec<String> = s
        .list_slots()
        .map_err(|e| e.to_string())?
        .iter()
        // The accounts' slots in every workspace: the rules are per account.
        .filter(|x| linked.iter().any(|a| a.handle == x.account))
        .filter(|x| {
            matches!(
                x.state,
                SlotState::Planned | SlotState::Creating | SlotState::Ready
            )
        })
        .map(|x| {
            format!(
                "- {} at {} ({})",
                x.account,
                local_text(tz, x.at, "%Y-%m-%d %H:%M"),
                x.state.as_str()
            )
        })
        .collect();
    let list = |v: Vec<String>| {
        if v.is_empty() {
            "(none)".to_owned()
        } else {
            v.join("\n")
        }
    };
    let learned = crate::metrics::what_worked(&s, ws).map(|b| format!("{b}\n\n")).unwrap_or_default();
    let rules = RULES
        .iter()
        .map(|r| format!("- {}", r.description()))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!(
        "You plan the posting calendar of a social marketing tool. Turn the owner's request into concrete proposals: \
         each is one approved variant posted on one account at an exact local date and time.\n\n\
         Current local date and time in {tz_name}: {current}\nAll dates and times you write are local to {tz_name}.\n\n\
         Linked accounts:\n{accounts}\n\nApproved variants (the only ones you may use, each at most once):\n{variants}\n\n\
         Already planned slots:\n{existing}\n\n\
         Active campaigns (standing instructions that post on their own; do not propose slots that clash with them):\n{campaigns}\n\n{learned}Rules the owner stated (the system rejects any plan that breaks them):\n{rules}\n\n\
         Owner's message:\n{message}\n\n\
         Answer with JSON: \"reply\" is a short answer to the owner in their language, written as a PROPOSAL (\"I propose…\"), never as done: nothing is scheduled until the owner accepts; \"proposals\" is a list of at most {MAX_PROPOSALS} \
         objects {{variant_id, account_id, date (YYYY-MM-DD), time (HH:MM, 24 hours)}}. Use only the ids above and only future times.",
        current = local_text(tz, now, "%Y-%m-%d %H:%M (%A)"),
        accounts = list(accounts),
        variants = list(variants),
        existing = list(existing),
        campaigns = crate::campaigns::prompt_block(&s, ws),
        learned = learned,
    ))
}

/// Check every proposal in order. Each accepted one counts as an existing slot
/// for the ones after it, so a plan cannot break the owner's rules with itself.
pub(crate) fn validate(
    store: &Mutex<Store>,
    ws: i64,
    tz: &jiff::tz::TimeZone,
    now: i64,
    raw: &[Value],
) -> Result<Vec<Value>, String> {
    let s = lock(store);
    let mut existing: Vec<Slot> = s.list_slots().map_err(|e| e.to_string())?;
    let mut used = HashSet::new();
    let mut out = Vec::new();
    for (n, p) in raw.iter().enumerate() {
        let (variant_id, account_id) = (
            p["variant_id"].as_i64().unwrap_or(0),
            p["account_id"].as_i64().unwrap_or(0),
        );
        let (date, time) = (
            p["date"].as_str().unwrap_or("").trim().to_owned(),
            p["time"].as_str().unwrap_or("").trim().to_owned(),
        );
        let mut item = json!({"variant_id": variant_id, "variant_title": "", "account_id": account_id, "account": "", "date": date, "time": time,
                              "at": null, "local_hour": null, "ok": false, "reason": null, "rule": false, "slot_id": null});
        let verdict = (|| -> Result<(), (String, bool)> {
            let plain = |e: String| (e, false);
            let variant = s
                .get_variant(variant_id)
                .map_err(|e| plain(e.to_string()))?
                .filter(|_| s.owns(ws, Owned::Variant, variant_id).unwrap_or(false))
                .ok_or_else(|| plain(format!("There is no variant {variant_id}.")))?;
            item["variant_title"] = json!(variant.title);
            let account = s
                .get_account(account_id)
                .map_err(|e| plain(e.to_string()))?
                .ok_or_else(|| plain(format!("There is no account {account_id}.")))?;
            item["account"] = json!(account.handle);
            if !s.is_linked(ws, account_id).map_err(|e| plain(e.to_string()))? {
                return Err(plain(format!("{} is not linked to this workspace.", account.handle)));
            }
            if variant.status != "approved" {
                return Err(plain(format!(
                    "Variant \"{}\" is {}; only an approved variant can be scheduled.",
                    variant.title, variant.status
                )));
            }
            if used.contains(&variant_id) {
                return Err(plain(format!(
                    "Variant \"{}\" is already used earlier in this plan.",
                    variant.title
                )));
            }
            let (at, hour) = local_to_utc(tz, &date, &time).map_err(plain)?;
            item["at"] = json!(at);
            item["local_hour"] = json!(hour);
            if at <= now {
                return Err(plain(format!("{date} {time} is in the past.")));
            }
            let candidate = NewSlot {
                account: account.handle.clone(),
                at,
                local_hour: hour,
                title: variant.title.clone(),
                project_dir: "/plan".into(),
                output: "/plan.mp4".into(),
            };
            slots::check_rules(&RULES, &existing, &candidate)
                .map_err(|v| (format!("rule {}: {}", v.rule.name(), v.message), true))?;
            existing.push(Slot {
                id: -(n as i64) - 1,
                account: candidate.account,
                at,
                local_hour: hour,
                title: candidate.title,
                project_dir: candidate.project_dir,
                output: candidate.output,
                state: SlotState::Planned,
                reason: None,
                job_id: None,
            });
            used.insert(variant_id);
            Ok(())
        })();
        match verdict {
            Ok(()) => item["ok"] = json!(true),
            Err((why, rule)) => {
                item["reason"] = json!(why);
                item["rule"] = json!(rule);
            }
        }
        out.push(item);
    }
    Ok(out)
}

fn ask(
    store: &Mutex<Store>,
    runner: &dyn ModelRunner,
    a: &pusher_core::models::Assignment,
    job: i64,
    prompt: &str,
    now: i64,
) -> Result<(String, Vec<Value>), String> {
    let schema = plan_schema();
    let value = run_recorded(
        store,
        runner,
        a,
        a.role.as_str(),
        prompt,
        &schema,
        "plan",
        Some(job),
        now,
    )
    .map_err(|e| e.to_string())?;
    check_shape(&value, &schema)
        .map_err(|e| format!("The planner's answer is not a valid plan: {e}"))?;
    let proposals = value["proposals"].as_array().cloned().unwrap_or_default();
    Ok((value["reply"].as_str().unwrap_or("").to_owned(), proposals))
}

fn correction_prompt(first: &str, reply: &str, raw: &[Value], checked: &[Value]) -> String {
    let rejected: Vec<String> = checked
        .iter()
        .filter(|p| p["ok"] != json!(true))
        .map(|p| {
            format!(
                "- variant {} on account {} at {} {}: {}",
                p["variant_id"],
                p["account_id"],
                p["date"].as_str().unwrap_or(""),
                p["time"].as_str().unwrap_or(""),
                p["reason"].as_str().unwrap_or("rejected")
            )
        })
        .collect();
    format!(
        "{first}\n\n---\nYour previous answer was:\n{}\n\nThe system rejected these proposals:\n{}\n\n\
         Answer again with the complete corrected plan in the same JSON format: fix every rejected proposal (for example pick another \
         hour or day), keep the proposals that were accepted, and say in \"reply\" what you changed.",
        json!({"reply": reply, "proposals": raw}),
        rejected.join("\n"),
    )
}

/// The worker behind `chat.plan`. At most one correction round.
pub fn run_plan(
    store: &Mutex<Store>,
    runner: &dyn ModelRunner,
    ws: i64,
    job: i64,
    message: &str,
    tz_name: &str,
    now: impl Fn() -> i64,
) {
    let outcome = (|| -> Result<(String, Vec<Value>), String> {
        let tz = parse_zone(tz_name)?;
        let a = assignment_for(store, Role::Planner)?;
        let first = prompt(store, ws, &tz, tz_name, now(), message)?;
        let (reply, raw) = ask(store, runner, &a, job, &first, now())?;
        let mut checked = validate(store, ws, &tz, now(), &raw)?;
        let mut reply = reply;
        if checked.iter().any(|p| p["rule"] == json!(true)) {
            // S3: the model is told why, and corrects.
            let again = correction_prompt(&first, &reply, &raw, &checked);
            match ask(store, runner, &a, job, &again, now()) {
                Ok((r2, p2)) => {
                    checked = validate(store, ws, &tz, now(), &p2)?;
                    reply = r2;
                }
                Err(e) => reply = format!("{reply}\n(The correction attempt failed: {e})"),
            }
        }
        Ok((reply, checked))
    })();
    let s = lock(store);
    match outcome {
        Ok((reply, proposals)) => {
            match s.save_plan(job, &reply, &Value::Array(proposals), tz_name, now()) {
                Ok(()) => {
                    let _ = s.set_ai_job(job, "done", None, now());
                }
                Err(e) => {
                    let _ = s.set_ai_job(job, "failed", Some(&e.to_string()), now());
                }
            }
        }
        Err(why) => {
            let _ = s.set_ai_job(job, "failed", Some(&why), now());
        }
    }
}

/// `plan.get`: what the planner proposed, with each item's verdict.
pub fn plan_json(store: &Mutex<Store>, job: i64) -> Result<Value, String> {
    let s = lock(store);
    let Some(plan) = s.get_plan(job).map_err(|e| e.to_string())? else {
        let j = s
            .get_ai_job(job)
            .map_err(|e| e.to_string())?
            .ok_or("There is no such plan.")?;
        return Err(match (j.kind.as_str(), j.state.as_str()) {
            ("chat_plan", "failed") => format!("The plan failed: {}", j.error.unwrap_or_default()),
            ("chat_plan", _) => "The plan is not ready yet.".into(),
            _ => "There is no such plan.".into(),
        });
    };
    let rows: Vec<Value> = plan
        .proposals
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            json!({"variant_id": p["variant_id"], "variant_title": p["variant_title"], "account_id": p["account_id"], "account": p["account"],
                   "at": p["at"], "local_hour": p["local_hour"],
                   "local": format!("{} {}", p["date"].as_str().unwrap_or(""), p["time"].as_str().unwrap_or("")),
                   "ok": p["ok"], "reason": p["reason"]})
        })
        .collect();
    Ok(json!({"reply": plan.reply, "proposals": rows}))
}

/// `plan.accept`: schedule the chosen proposals, one result per index.
pub fn accept(store: &Shared, ws: i64, job: i64, indexes: &[usize], now: i64) -> Result<Value, String> {
    let _one_at_a_time = ACCEPTING.lock().unwrap_or_else(|e| e.into_inner());
    let plan = lock(store)
        .get_plan(job)
        .map_err(|e| e.to_string())?
        .ok_or("There is no such plan.")?;
    let tz = parse_zone(&plan.time_zone)?;
    let mut proposals = plan.proposals.as_array().cloned().unwrap_or_default();
    let mut results = Vec::new();
    for &index in indexes {
        let fail = |why: String, slot: Value| json!({"index": index, "ok": false, "slot_id": slot, "reason": why});
        let Some(p) = proposals.get(index).cloned() else {
            results.push(fail(format!("There is no proposal {index}."), Value::Null));
            continue;
        };
        if p["slot_id"].is_i64() {
            results.push(fail(
                "This proposal was already scheduled.".into(),
                p["slot_id"].clone(),
            ));
            continue;
        }
        if p["ok"] != json!(true) {
            results.push(fail(
                p["reason"]
                    .as_str()
                    .unwrap_or("This proposal was rejected.")
                    .to_owned(),
                Value::Null,
            ));
            continue;
        }
        let scheduled = local_to_utc(
            &tz,
            p["date"].as_str().unwrap_or(""),
            p["time"].as_str().unwrap_or(""),
        )
        .and_then(|(at, hour)| {
            schedule_variant(
                store,
                ws,
                p["variant_id"].as_i64().unwrap_or(0),
                p["account_id"].as_i64().unwrap_or(0),
                at,
                hour,
                None,
                now,
            )
        });
        match scheduled {
            Ok(done) => {
                let slot = done["slot_id"].clone();
                proposals[index]["slot_id"] = slot.clone();
                let _ = lock(store).set_plan_proposals(job, &Value::Array(proposals.clone()));
                results.push(json!({"index": index, "ok": true, "slot_id": slot, "reason": null}));
            }
            Err(why) => results.push(fail(why, Value::Null)),
        }
    }
    Ok(json!({"results": results}))
}
