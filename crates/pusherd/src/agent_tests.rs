//! The chat agent's campaign and experiment tools, run through the fake model.

use super::tests::*;
use super::*;
use crate::store::DEFAULT_WORKSPACE;

/// A template with `n` approved variants, and `accounts` linked accounts.
fn world(s: &Shared, base: &Path, n: usize, accounts: usize) -> (i64, Vec<i64>, Vec<i64>) {
    std::fs::create_dir_all(base.join("media")).unwrap();
    let img = base.join("media").join("neon street.png");
    std::fs::write(&img, b"png").unwrap();
    let t = lock(s).create_template(DEFAULT_WORKSPACE, "Night", "", &[img.to_string_lossy().into_owned()], 1).unwrap();
    let items: Vec<(String, Value)> = (1..=n).map(|i| (format!("V{i}"), json!({"hook": "h", "beats": ["a"], "media": []}))).collect();
    let ids = lock(s).add_variants(t, &items, 1).unwrap();
    for id in &ids {
        lock(s).set_variant_status(*id, "approved").unwrap();
    }
    let accs: Vec<i64> = (0..accounts)
        .map(|i| {
            let a = lock(s).add_account(&format!("@acc{i}"), "", 0, 1).unwrap();
            lock(s).link_account(DEFAULT_WORKSPACE, a).unwrap();
            a
        })
        .collect();
    (t, ids, accs)
}

fn run_one(s: &Shared, base: &Path, actions: Vec<(&str, Value)>) -> (Ctx, Vec<Value>, Arc<Script>) {
    let r = Script::new(vec![act("Working", actions), act("Done", vec![])]);
    let c = ctx(s, r.clone(), base, ok_check());
    run(&c);
    let st = steps(&c).into_iter().filter(|x| x["tool"] != "think").collect();
    (c, st, r)
}

#[test]
fn create_campaign_makes_a_real_campaign_in_the_owners_zone_and_the_next_round_sees_it() {
    let s = store();
    let base = scratch("camp");
    let (t, _, accs) = world(&s, &base, 2, 1);
    let args = json!({"name": "Night run", "template_id": t, "accounts": accs, "times": ["09:00", "18:00"], "every_days": 2, "auto_generate": true});
    let (c, st, r) = run_one(&s, &base, vec![("create_campaign", args)]);
    assert_eq!(st.len(), 1);
    assert_eq!((st[0]["status"].as_str(), st[0]["data"]["state"].as_str(), st[0]["data"]["badge"].as_str()), (Some("done"), Some("active"), Some("Created")));
    let facts = st[0]["data"]["facts"].as_array().unwrap();
    assert_eq!(facts[0], "every 2 days at 09:00, 18:00");
    assert_eq!(facts[1], "@acc0");
    let list = crate::campaigns::command(&s, DEFAULT_WORKSPACE, "campaign.list", &Default::default(), (c.now)()).unwrap();
    let made = &list["campaigns"][0];
    assert_eq!((made["name"].as_str(), made["time_zone"].as_str(), made["auto_generate"].as_bool()), (Some("Night run"), Some("UTC"), Some(true)));
    assert_eq!(st[0]["data"]["campaign_id"], made["id"]);
    let second = r.prompts.lock().unwrap()[1].clone();
    assert!(second.contains("Campaigns:\n- id 1: \"Night run\" [active] every 2 days at 09:00, 18:00"), "{second}");
    assert!(r.prompts.lock().unwrap()[0].contains("create_campaign {name, template_id") && r.prompts.lock().unwrap()[0].contains("experiment_status"));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_refused_campaign_is_a_failed_step_with_the_daemons_words_and_stores_nothing() {
    let s = store();
    let base = scratch("campbad");
    let (t, _, accs) = world(&s, &base, 1, 1);
    let bad = json!({"name": "One hour", "template_id": t, "accounts": accs, "times": ["18:00"], "every_days": 1});
    let weekdays_and_days = json!({"name": "Both", "template_id": t, "accounts": accs, "times": ["09:00", "18:00"], "every_days": 1, "weekdays": ["mon"]});
    let (_, st, r) = run_one(&s, &base, vec![("create_campaign", bad), ("create_campaign", weekdays_and_days), ("pause_campaign", json!({"campaign_id": 99})), ("pause_campaign", json!({}))]);
    assert!(st.iter().all(|x| x["status"] == "failed"), "{st:?}");
    assert!(st[0]["detail"].as_str().unwrap().starts_with("With one posting hour"), "{}", st[0]["detail"]);
    assert_eq!(st[2]["detail"], "There is no such campaign.");
    assert_eq!(st[3]["detail"], "campaign_id must be an integer");
    let list = crate::campaigns::command(&s, DEFAULT_WORKSPACE, "campaign.list", &Default::default(), 1).unwrap();
    assert_eq!(list["campaigns"], json!([]));
    assert!(r.prompts.lock().unwrap()[1].contains("FAILED: With one posting hour"), "the model sees why");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn pause_and_resume_change_the_campaigns_state() {
    let s = store();
    let base = scratch("pause");
    let (t, _, accs) = world(&s, &base, 1, 1);
    let args = json!({"name": "Daily", "template_id": t, "accounts": accs, "times": ["09:00", "18:00"], "weekdays": ["mon", "wed"]});
    let (c, st, _) = run_one(&s, &base, vec![("create_campaign", args.clone()), ("pause_campaign", json!({"campaign_id": 1}))]);
    assert_eq!(st[0]["data"]["facts"][0], "Mon, Wed at 09:00, 18:00");
    assert!(!st[0]["data"]["facts"].as_array().unwrap().iter().any(|f| f == "Posts automatically"), "a campaign made by the agent does not post by itself");
    assert_eq!((st[1]["status"].as_str(), st[1]["data"]["state"].as_str(), st[1]["data"]["badge"].as_str()), (Some("done"), Some("paused"), Some("Paused")));
    let get = |s: &Shared| crate::campaigns::command(s, DEFAULT_WORKSPACE, "campaign.get", json!({"id": 1}).as_object().unwrap(), (c.now)()).unwrap();
    assert_eq!((get(&s)["state"].as_str(), get(&s)["auto_publish"].is_null()), (Some("paused"), true));
    // auto_publish is a way of posting: the dedicated tool sends it to the pusher tool, where the owner confirms it.
    let mut auto = args;
    auto["auto_publish"] = json!(true);
    let (_, st, _) = run_one(&s, &base, vec![("create_campaign", auto)]);
    assert!(st[0]["status"] == "failed" && st[0]["detail"].as_str().unwrap().contains("pusher tool"), "{}", st[0]);
    let (_, st, _) = run_one(&s, &base, vec![("resume_campaign", json!({"campaign_id": 1})), ("resume_campaign", json!({"campaign_id": 1}))]);
    assert_eq!((st[0]["data"]["state"].as_str(), st[1]["status"].as_str()), (Some("active"), Some("done")), "idempotent");
    assert_eq!(get(&s)["state"], "active");
    let _ = std::fs::remove_dir_all(&base);
}

fn experiment_args(ids: &[i64], accs: &[i64], start: &str) -> Value {
    json!({"name": "Hooks", "arms": [{"label": "A", "variant_ids": [ids[0], ids[1]]}, {"label": "B", "variant_ids": [ids[2], ids[3]]}],
           "accounts": accs, "times": ["09:00", "18:00"], "starts_on": start})
}

#[test]
fn create_experiment_plans_first_and_then_schedules_every_post() {
    let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = scratch("exp");
    flow::set_data_dir(base.clone());
    std::fs::create_dir_all(base.join("media")).unwrap();
    let s = store();
    let (_, ids, accs) = world(&s, &base, 4, 1);
    let (_, st, r) = run_one(&s, &base, vec![("create_experiment", experiment_args(&ids, &accs, &day(3)))]);
    assert_eq!(st[0]["status"], "done", "{:?}", st[0]);
    assert_eq!((st[0]["data"]["posts"].as_i64(), st[0]["data"]["badge"].as_str()), (Some(4), Some("Created")));
    assert_eq!(st[0]["data"]["facts"][1], "Arms: A vs B");
    assert_eq!(lock(&s).list_slots().unwrap().len(), 4, "every post is a real slot");
    let list = crate::experiments::command(&s, &(Script::new(vec![]) as Arc<dyn ModelRunner>), DEFAULT_WORKSPACE, "experiment.list", &Default::default(), 1).unwrap();
    assert_eq!((list["experiments"][0]["name"].as_str(), list["experiments"][0]["posts"].as_i64()), (Some("Hooks"), Some(4)));
    assert!(r.prompts.lock().unwrap()[1].contains("Experiments:\n- id 1: \"Hooks\" [running] 0 of 4 posts measured"));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn an_experiment_that_breaks_a_rule_creates_nothing() {
    let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = scratch("expbad");
    flow::set_data_dir(base.clone());
    std::fs::create_dir_all(base.join("media")).unwrap();
    let s = store();
    let (t, ids, accs) = world(&s, &base, 4, 1);
    let draft = lock(&s).add_variants(t, &[("Draft".into(), json!({"hook": "h", "beats": ["a"], "media": []}))], 1).unwrap()[0];
    let mut with_draft = experiment_args(&ids, &accs, &day(3));
    with_draft["arms"][1]["variant_ids"] = json!([ids[2], draft]);
    // A post already planned at 09:00 on the first day blocks that cell: the preview is not ok.
    let at = format!("{}T09:00:00", day(3)).parse::<jiff::civil::DateTime>().unwrap().to_zoned(jiff::tz::TimeZone::UTC).unwrap().timestamp().as_second();
    flow::schedule_variant(&s, DEFAULT_WORKSPACE, ids[3], accs[0], at, 9, None, crate::scheduler::unix_now()).unwrap();
    let mut clash = experiment_args(&ids, &accs, &day(3));
    clash["arms"][1]["variant_ids"] = json!([ids[2]]);
    clash["arms"][0]["variant_ids"] = json!([ids[0], ids[1]]);
    let (_, st, _) = run_one(&s, &base, vec![("create_experiment", with_draft), ("create_experiment", json!({"name": "x"})), ("create_experiment", clash)]);
    assert!(st.iter().all(|x| x["status"] == "failed"), "{st:?}");
    assert!(st[0]["detail"].as_str().unwrap().contains("is draft; only an approved variant"), "{}", st[0]["detail"]);
    assert_eq!(st[1]["detail"], "arms is required.");
    assert!(st[2]["detail"].as_str().unwrap().starts_with("The experiment was not created; the plan breaks the rules:"), "{}", st[2]["detail"]);
    let slots_before = lock(&s).list_slots().unwrap().len();
    let list = crate::experiments::command(&s, &(Script::new(vec![]) as Arc<dyn ModelRunner>), DEFAULT_WORKSPACE, "experiment.list", &Default::default(), 1).unwrap();
    assert_eq!(list["experiments"], json!([]));
    assert!(slots_before == 1, "the refused experiments made no slot (only the pre-existing one): {slots_before}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn experiment_status_reports_unmeasured_posts_as_not_measured_never_zero() {
    let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = scratch("expstat");
    flow::set_data_dir(base.clone());
    std::fs::create_dir_all(base.join("media")).unwrap();
    let s = store();
    let (_, ids, accs) = world(&s, &base, 4, 1);
    let (_, _, _) = run_one(&s, &base, vec![("create_experiment", experiment_args(&ids, &accs, &day(3)))]);
    let (_, st, _) = run_one(&s, &base, vec![("experiment_status", json!({"experiment_id": 1})), ("experiment_status", json!({})), ("experiment_status", json!({"experiment_id": 9}))]);
    assert_eq!(st[0]["status"], "done");
    assert_eq!((st[0]["data"]["status"].as_str(), st[0]["data"]["arms"][0]["label"].as_str(), st[0]["data"]["arms"][0]["mean_views"].is_null()), (Some("running"), Some("A"), true));
    let facts: Vec<&str> = st[0]["data"]["facts"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(facts[0].contains("not measured yet") && !facts[0].contains(" 0 views"), "{facts:?}");
    assert!(facts.last().unwrap().len() > 3, "the verdict reason is shown");
    assert_eq!(st[1]["data"]["experiments"][0]["name"], "Hooks");
    assert_eq!(st[2]["status"], "failed");
    assert_eq!(st[2]["detail"], "There is no such experiment.");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn chat_agent_accounts_are_validated_and_listed_in_the_prompt() {
    let s = store();
    let base = scratch("mention-accounts");
    let mine = lock(&s).add_account_on("tiktok", "@mine", "", 0, 1).unwrap();
    lock(&s).link_account(DEFAULT_WORKSPACE, mine).unwrap();
    let loose = lock(&s).add_account_on("youtube", "@loose", "", 0, 1).unwrap();
    let script = Script::new(vec![act("ok", vec![])]);
    let runner: Arc<dyn ModelRunner> = script.clone();
    let call = |accounts: Value| {
        let body = json!({"message": "publica en @mine", "time_zone": "UTC", "renders_dir": base.join("renders"), "accounts": accounts});
        flow::command(&s, &runner, "chat.agent", &body.to_string()).expect("ours")
    };
    let many: Vec<Value> = (0..21).map(|_| json!({"id": mine, "handle": "@mine", "network": "tiktok"})).collect();
    let cases = [
        (json!("x"), "accounts must be a list".to_owned()),
        (json!([{"handle": "@mine"}]), "accounts must be a list".to_owned()),
        (json!([{"id": 999, "handle": "@ghost", "network": "tiktok"}]), "There is no such account: 999.".to_owned()),
        (json!([{"id": loose, "handle": "@loose", "network": "youtube"}]), "@loose is not linked to this workspace.".to_owned()),
        (json!(many), "accounts has at most 20 entries.".to_owned()),
    ];
    for (accounts, why) in cases {
        let e = call(accounts).unwrap_err();
        assert!(e.contains(&why), "{e}");
    }
    assert!(lock(&s).board_jobs(DEFAULT_WORKSPACE, 10).unwrap().is_empty(), "a refused account creates no job");
    assert!(script.prompts.lock().unwrap().is_empty(), "the model is never asked");

    let job = call(json!([{"id": mine, "handle": "@mine", "network": "tiktok"}, {"id": mine, "handle": "@mine", "network": "tiktok"}])).unwrap()["job"].as_i64().unwrap();
    for _ in 0..300 {
        if flow::command(&s, &runner, "agent.get", &json!({"job": job}).to_string()).unwrap().unwrap()["state"] != "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let p = script.prompts.lock().unwrap()[0].clone();
    assert!(p.contains("Accounts the owner mentioned"), "{p}");
    assert_eq!(p.matches(&format!("id {mine}: @mine (tiktok)")).count(), 1, "a repeated account is listed once: {p}");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn chat_agent_without_accounts_has_no_accounts_section() {
    let s = store();
    let base = scratch("mention-none");
    let script = Script::new(vec![act("ok", vec![])]);
    let runner: Arc<dyn ModelRunner> = script.clone();
    let body = json!({"message": "hola", "time_zone": "UTC", "renders_dir": base.join("renders")});
    let job = flow::command(&s, &runner, "chat.agent", &body.to_string()).unwrap().unwrap()["job"].as_i64().unwrap();
    for _ in 0..300 {
        if flow::command(&s, &runner, "agent.get", &json!({"job": job}).to_string()).unwrap().unwrap()["state"] != "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!script.prompts.lock().unwrap()[0].contains("Accounts the owner mentioned"));
    let _ = std::fs::remove_dir_all(&base);
}
