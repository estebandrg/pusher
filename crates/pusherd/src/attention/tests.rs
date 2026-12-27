use super::*;
use crate::store::DEFAULT_WORKSPACE as WS;
use pusher_core::slots::{NewSlot, SlotState};
use std::sync::{Arc, Mutex};

const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

fn madrid() -> TimeZone {
    TimeZone::get("Europe/Madrid").unwrap()
}

/// Unix seconds of a wall-clock time in `tz`.
fn at(tz: &TimeZone, date: &str, time: &str) -> i64 {
    crate::planner::local_to_utc(tz, date, time).unwrap().0
}

struct World {
    store: Shared,
}

impl World {
    fn new() -> Self {
        Self { store: Arc::new(Mutex::new(Store::open_in_memory().unwrap())) }
    }

    fn st(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap()
    }

    fn account(&self, ws: i64, handle: &str) -> i64 {
        let st = self.st();
        let a = st.add_account(handle, "", 0, 1).unwrap();
        st.link_account(ws, a).unwrap();
        st.set_auth_state(a, "linked").unwrap();
        a
    }

    fn slot(&self, ws: i64, account: i64, tz: &TimeZone, when: i64, title: &str, output: &str) -> i64 {
        let st = self.st();
        let handle = st.get_account(account).unwrap().unwrap().handle;
        let hour = jiff::Timestamp::from_second(when).unwrap().to_zoned(tz.clone()).hour() as u8;
        let new = NewSlot { account: handle, at: when, local_hour: hour, title: title.into(), project_dir: format!("/p/{title}").into(), output: output.into() };
        let id = st.add_slot(ws, &new).unwrap();
        st.set_slot_account(id, account).unwrap();
        id
    }

    fn missed(&self, ws: i64, account: i64, tz: &TimeZone, when: i64, title: &str) -> i64 {
        let id = self.slot(ws, account, tz, when, title, &format!("/nowhere/{title}.mp4"));
        self.st().transition_slot(id, SlotState::Missed, Some("late")).unwrap();
        id
    }

    fn ready(&self, id: i64) {
        let st = self.st();
        st.transition_slot(id, SlotState::Creating, None).unwrap();
        st.transition_slot(id, SlotState::Ready, None).unwrap();
    }

    fn get(&self, id: i64) -> pusher_core::slots::Slot {
        self.st().get_slot(id).unwrap().unwrap()
    }

    fn consent(&self, id: i64) -> bool {
        self.st().slot_auto_publish(id).unwrap().is_some()
    }

    fn call(&self, ws: i64, name: &str, body: Value, now: i64) -> Result<Value, String> {
        command(&self.store, ws, name, body.as_object().unwrap(), now)
    }
}

fn kinds(v: &Value) -> Vec<(String, String)> {
    v["items"].as_array().unwrap().iter().map(|i| (i["kind"].as_str().unwrap().into(), i["severity"].as_str().unwrap().into())).collect()
}

fn item<'a>(v: &'a Value, kind: &str) -> &'a Value {
    v["items"].as_array().unwrap().iter().find(|i| i["kind"] == kind).unwrap_or_else(|| panic!("no {kind} in {v}"))
}

#[test]
fn s16_an_empty_workspace_needs_nothing() {
    let w = World::new();
    assert_eq!(list(&w.st(), WS, Some(u64::MAX), &madrid(), 1_800_000_000).unwrap(), json!({"items": []}));
}

#[test]
fn s16_everything_that_needs_the_owner_is_listed_for_its_workspace() {
    let tz = madrid();
    let now = at(&tz, "2027-05-20", "12:00");
    let w = World::new();
    let other = w.st().create_workspace("Otro", None, 1).unwrap();
    let a = w.account(WS, "@a");
    let lost = w.account(WS, "@lost");
    w.st().set_auth_state(lost, "needs_relink").unwrap();
    let theirs = w.account(other, "@theirs");
    w.st().set_auth_state(theirs, "needs_relink").unwrap();

    let recent = w.missed(WS, a, &tz, now - 2 * DAY, "recent");
    w.missed(WS, a, &tz, now - 8 * DAY, "old");
    w.missed(other, theirs, &tz, now - DAY, "foreign");

    let render = w.slot(WS, a, &tz, now + DAY, "render", "/o/render.mp4");
    w.st().transition_slot(render, SlotState::Creating, None).unwrap();
    w.st().transition_slot(render, SlotState::Failed, Some("Chrome crashed.")).unwrap();

    let unsure = w.slot(WS, a, &tz, now - 60, "unsure", "/o/unsure.mp4");
    w.ready(unsure);
    {
        let mut st = w.st();
        let p = st.begin_publish(unsure, a, "SELF_ONLY", "", now - 60).unwrap();
        st.set_publish(p, "failed", None, Some("Check the account before publishing it again."), false, now).unwrap();
    }
    let fine = w.slot(WS, a, &tz, now + 2 * DAY, "fine", "/o/fine.mp4");
    w.ready(fine);

    let template = w.st().create_template(WS, "t", "", &[], 1).unwrap();
    let campaign = {
        let c = crate::store::Campaign {
            id: 0,
            workspace: WS,
            name: "Daily".into(),
            template_id: template,
            accounts: vec![a],
            times: vec!["09:00".into(), "18:00".into()],
            time_mode: "all".into(),
            every_days: Some(1),
            time_zone: "Europe/Madrid".into(),
            starts_on: "2027-05-21".into(),
            horizon_days: 7,
            state: "active".into(),
            weekdays: vec![],
            ends_on: None,
            auto_publish: None,
            auto_generate: false,
            auto_approve: false,
            created_at: 1,
            last_extended_at: None,
            gen_job: None,
            gen_started_at: None,
            gen_note: None,
        };
        w.st().insert_campaign(&c, 1).unwrap()
    };
    w.st().pause_automation(now - HOUR).unwrap();

    let got = list(&w.st(), WS, Some(1_590_000_000), &tz, now).unwrap();
    let mut seen = kinds(&got);
    seen.sort();
    let want = [("disk_low", "high"), ("failed", "high"), ("failed", "high"), ("missed", "low"), ("no_variants", "low"), ("paused", "high"), ("relink", "high")];
    assert_eq!(seen, want.map(|(k, s)| (k.to_owned(), s.to_owned())).to_vec(), "{got}");
    let severities: Vec<String> = kinds(&got).into_iter().map(|k| k.1).collect();
    assert!(severities.windows(2).all(|p| !(p[0] == "low" && p[1] == "high")), "high first: {got}");

    assert_eq!(item(&got, "relink")["account_id"], lost);
    assert!(item(&got, "relink")["text"].as_str().unwrap().contains("@lost"));
    let missed = item(&got, "missed");
    assert_eq!((missed["slot_id"].as_i64(), missed["account_id"].as_i64()), (Some(recent), Some(a)));
    assert!(missed["text"].as_str().unwrap().contains("recent") && missed["text"].as_str().unwrap().contains("2027-05-18 12:00"), "{missed}");
    let failed: Vec<&Value> = got["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "failed").collect();
    let text_of = |slot: i64| failed.iter().find(|i| i["slot_id"] == slot).unwrap()["text"].as_str().unwrap().to_owned();
    assert!(text_of(render).contains("Chrome crashed."));
    assert!(text_of(unsure).contains("Check the account before publishing it again."));
    assert_eq!(item(&got, "no_variants")["campaign_id"], campaign);
    assert!(item(&got, "no_variants")["text"].as_str().unwrap().contains("Daily"));
    assert!(item(&got, "disk_low")["text"].as_str().unwrap().contains("1.5 GB"));
    for global in ["paused", "disk_low"] {
        let keys: Vec<&String> = item(&got, global).as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 3, "{global} carries no id: {keys:?}");
    }

    let theirs_list = list(&w.st(), other, Some(1_590_000_000), &tz, now).unwrap();
    let mut seen: Vec<String> = kinds(&theirs_list).into_iter().map(|k| k.0).collect();
    seen.sort();
    assert_eq!(seen, ["disk_low", "missed", "paused", "relink"], "global items are always there: {theirs_list}");
}

#[test]
fn s17_the_plan_keeps_the_hour_when_the_rules_allow_and_moves_nothing() {
    let tz = madrid();
    let now = at(&tz, "2027-05-20", "12:00");
    let w = World::new();
    let (a, b) = (w.account(WS, "@a"), w.account(WS, "@b"));
    let first = w.missed(WS, a, &tz, at(&tz, "2027-05-18", "18:30"), "first");
    let second = w.missed(WS, a, &tz, at(&tz, "2027-05-19", "18:30"), "second");
    let third = w.missed(WS, b, &tz, at(&tz, "2027-05-19", "09:15"), "third");
    let got = plan(&w.st(), WS, &tz, now).unwrap();
    // In the order of the posts' old times.
    assert_eq!(got, json!({"moves": [
        {"slot_id": first, "title": "first", "account": "@a", "at": at(&tz, "2027-05-20", "18:30")},
        {"slot_id": third, "title": "third", "account": "@b", "at": at(&tz, "2027-05-21", "09:15")},
        // 18:00 twice in a row on @a is forbidden, so the nearest other hour.
        {"slot_id": second, "title": "second", "account": "@a", "at": at(&tz, "2027-05-20", "19:30")},
    ]}), "{got}");
    for id in [first, second, third] {
        assert_eq!(w.get(id).state, SlotState::Missed, "a plan moves nothing");
    }
}

#[test]
fn s17_the_plan_avoids_taken_times_and_leaves_out_what_cannot_move() {
    let tz = madrid();
    let now = at(&tz, "2027-05-20", "12:00");
    let w = World::new();
    let other = w.st().create_workspace("Otro", None, 1).unwrap();
    let (a, theirs) = (w.account(WS, "@a"), w.account(other, "@theirs"));
    let gone = w.account(WS, "@gone");
    w.slot(WS, a, &tz, at(&tz, "2027-05-20", "18:00"), "taken", "/o/taken.mp4");
    let late = w.missed(WS, a, &tz, at(&tz, "2027-05-19", "18:00"), "late");
    w.missed(other, theirs, &tz, now - DAY, "foreign");
    w.missed(WS, gone, &tz, now - DAY, "unlinked");
    w.st().unlink_account(WS, gone).unwrap();
    // The same video is already scheduled again.
    let dup = w.missed(WS, a, &tz, now - DAY, "dup");
    w.slot(WS, a, &tz, at(&tz, "2027-05-25", "10:00"), "again", "/nowhere/dup.mp4");
    let got = plan(&w.st(), WS, &tz, now).unwrap();
    assert_eq!(got["moves"].as_array().unwrap().len(), 1, "{got} (not {dup})");
    assert_eq!(got["moves"][0]["slot_id"], late);
    let proposed = got["moves"][0]["at"].as_i64().unwrap();
    assert_eq!(proposed, at(&tz, "2027-05-20", "19:00"), "18:00 is taken and repeats the hour");
}

#[test]
fn s17_times_keep_the_wall_clock_across_daylight_saving() {
    let tz = madrid();
    let w = World::new();
    let a = w.account(WS, "@a");
    w.missed(WS, a, &tz, at(&tz, "2027-03-26", "18:00"), "spring");
    let got = plan(&w.st(), WS, &tz, at(&tz, "2027-03-28", "12:00")).unwrap();
    let want = at(&tz, "2027-03-28", "18:00");
    assert_eq!(got["moves"][0]["at"], want);
    assert_eq!(want, "2027-03-28T16:00:00Z".parse::<jiff::Timestamp>().unwrap().as_second(), "summer time");

    // 02:30 does not exist on the night the clocks go forward: the next day has it.
    let w = World::new();
    let a = w.account(WS, "@a");
    w.missed(WS, a, &tz, at(&tz, "2027-03-26", "02:30"), "gap");
    let got = plan(&w.st(), WS, &tz, at(&tz, "2027-03-28", "00:10")).unwrap();
    assert_eq!(got["moves"][0]["at"], at(&tz, "2027-03-29", "02:30"), "{got}");
}

#[test]
fn s17_apply_moves_exactly_those_and_clears_consent_unless_asked() {
    let tz = TimeZone::system();
    let now = 1_900_000_000;
    let w = World::new();
    let a = w.account(WS, "@a");
    let auto = |title: &str, days: i64| {
        let id = w.slot(WS, a, &tz, now - days * DAY - days * HOUR, title, &format!("/nowhere/{title}.mp4"));
        w.st().set_slot_auto_publish(id, Some(&json!({"privacy_level": "SELF_ONLY"}))).unwrap();
        w.st().transition_slot(id, SlotState::Missed, Some("late")).unwrap();
        id
    };
    let (one, two, left) = (auto("one", 1), auto("two", 2), auto("left", 3));
    let (t1, t2) = (now + DAY + 7, now + 2 * DAY + 2 * HOUR);
    let got = w.call(WS, "missed.apply", json!({"moves": [{"slot_id": one, "at": t1}]}), now).unwrap();
    assert_eq!(got, json!({"moved": 1}));
    let slot = w.get(one);
    let hour = jiff::Timestamp::from_second(t1).unwrap().to_zoned(tz.clone()).hour() as u8;
    assert_eq!((slot.state, slot.at, slot.local_hour, slot.reason), (SlotState::Planned, t1, hour, None));
    assert!(!w.consent(one), "consent is cleared by default");
    assert_eq!(w.get(two).state, SlotState::Missed);
    assert!(w.consent(two) && w.consent(left), "untouched posts keep what they had");

    w.call(WS, "missed.apply", json!({"moves": [{"slot_id": two, "at": t2}], "keep_auto_publish": true}), now).unwrap();
    assert!(w.consent(two));
    assert_eq!(w.get(two).at, t2);
}

#[test]
fn s17_apply_checks_every_move_again_and_applies_all_or_none() {
    let tz = TimeZone::system();
    let now = 1_900_000_000;
    let w = World::new();
    let other = w.st().create_workspace("Otro", None, 1).unwrap();
    let (a, theirs) = (w.account(WS, "@a"), w.account(other, "@theirs"));
    let good = w.missed(WS, a, &tz, now - DAY, "good");
    w.st().set_slot_auto_publish(w.slot(WS, a, &tz, now + 9 * DAY + 7 * HOUR, "later", "/o/later.mp4"), Some(&json!({"privacy_level": "SELF_ONLY"}))).unwrap();
    let second = w.missed(WS, a, &tz, now - 2 * DAY, "second");
    let foreign = w.missed(other, theirs, &tz, now - DAY, "foreign");
    let planned = w.slot(WS, a, &tz, now + 5 * DAY + 5 * HOUR, "planned", "/o/planned.mp4");
    let video = std::env::temp_dir().join(format!("pusher-missed-{}.mp4", std::process::id()));
    std::fs::write(&video, b"same").unwrap();
    let path = video.to_str().unwrap();
    let twin = |title: &str| {
        let id = w.slot(WS, a, &tz, now - 3 * DAY, title, path);
        w.st().transition_slot(id, SlotState::Missed, None).unwrap();
        id
    };
    let (x, y) = (twin("x"), twin("y"));
    let ok = now + DAY;
    for (bad, why) in [
        (vec![(good, ok), (foreign, ok + 2 * HOUR)], "no such slot"),
        (vec![(good, ok), (999, ok + 2 * HOUR)], "no such slot"),
        (vec![(good, ok), (planned, ok + 2 * HOUR)], "not missed"),
        (vec![(good, ok), (second, now - HOUR)], "future"),
        // The same hour twice in a row, between the two moves themselves.
        (vec![(good, ok), (second, ok + DAY)], "rule never_same_hour_twice_in_row"),
        (vec![(x, ok), (y, ok + 2 * HOUR)], "already scheduled"),
        (vec![(good, ok), (good, ok + 2 * HOUR)], "twice"),
    ] {
        let moves: Vec<Value> = bad.iter().map(|(id, at)| json!({"slot_id": id, "at": at})).collect();
        let err = w.call(WS, "missed.apply", json!({"moves": moves}), now).unwrap_err();
        assert!(err.contains(why), "{why}: {err}");
        for id in [good, second, foreign, x, y] {
            assert_eq!(w.get(id).state, SlotState::Missed, "{why}: nothing moved");
        }
        assert_eq!(w.get(planned).at, now + 5 * DAY + 5 * HOUR);
    }
    for (body, why) in [
        (json!({}), "moves"),
        (json!({"moves": [{"slot_id": good}]}), "at"),
        (json!({"moves": [{"slot_id": good, "at": ok, "extra": 1}]}), "unknown field"),
        (json!({"moves": [], "keep_auto_publish": "yes"}), "keep_auto_publish"),
        (json!({"moves": [], "extra": 1}), "unknown field"),
    ] {
        let err = w.call(WS, "missed.apply", body.clone(), now).unwrap_err();
        assert!(err.contains(why), "{body}: {err}");
    }
    assert!(w.call(WS, "attention.list", json!({"extra": 1}), now).unwrap_err().contains("unknown field"));
    assert!(w.call(WS, "missed.plan", json!({"extra": 1}), now).unwrap_err().contains("unknown field"));
    assert!(w.call(WS, "missed.plan", json!({}), now).unwrap()["moves"].is_array());
    let _ = std::fs::remove_file(video);
}

#[test]
fn s16_status_prints_every_workspace_and_the_next_five_posts_through_the_socket() {
    let tz = TimeZone::system();
    let now = crate::scheduler::unix_now();
    let w = World::new();
    let other = w.st().create_workspace("Otro", None, 1).unwrap();
    let (a, b) = (w.account(WS, "@a"), w.account(other, "@b"));
    w.st().set_auth_state(b, "needs_relink").unwrap();
    w.missed(WS, a, &tz, now - DAY, "lostpost");
    for n in 1..=4 {
        w.slot(WS, a, &tz, now + n * DAY + n * HOUR, &format!("mine{n}"), &format!("/o/mine{n}.mp4"));
    }
    w.slot(other, b, &tz, now + HOUR, "soonest", "/o/soonest.mp4");
    w.slot(other, b, &tz, now + 9 * DAY, "sixth", "/o/sixth.mp4");
    w.st().pause_automation(now).unwrap();

    let socket = std::env::temp_dir().join(format!("pusher-status-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = crate::control::bind(&socket).unwrap();
    let store = w.store.clone();
    std::thread::spawn(move || crate::control::serve(listener, store));
    let text = status_text(&socket, now).unwrap();
    let _ = std::fs::remove_file(&socket);

    assert_eq!(text.matches("Automatic publishing is paused").count(), 1, "global items once: {text}");
    assert!(text.contains("lostpost") && text.contains("@b") && text.contains("Otro"), "{text}");
    let next = text.split("Next posts:").nth(1).unwrap_or_else(|| panic!("{text}"));
    let order: Vec<usize> = ["soonest", "mine1", "mine2", "mine3", "mine4"].iter().map(|t| next.find(t).unwrap_or_else(|| panic!("{t}: {text}"))).collect();
    assert!(order.is_sorted(), "{text}");
    assert!(!next.contains("sixth") && !next.contains("lostpost"), "{text}");
    let gone = status_text(&socket, now).unwrap_err();
    assert!(gone.contains("not running") && gone.contains("start pusherd"), "{gone}");
}
