//! Executes what `pusher_core::slots::plan_step` decides. The clock is an
//! argument, so this is tested without sleeping.

use crate::store::Store;
use pusher_core::{
    JobState,
    slots::{Action, MISSED_GRACE_SECS, SlotState, plan_step},
};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

fn lock(store: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// What one pass did, for the log.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pass {
    pub started: usize,
    pub missed: usize,
    pub synced: usize,
    /// Automatic publish attempts started (opt-in slots whose time came).
    pub published: usize,
}

/// One scheduler pass. First, slots that are being rendered follow their job;
/// then the planner decides. Renders still go through the single worker, one
/// at a time. A slot is posted here only when the owner opted in for that slot
/// and its time has come; a missed slot is never rendered or posted, and one
/// that is being posted (or already was) is not marked missed.
pub fn tick(shared: &Arc<Mutex<Store>>, now: i64, lead: i64) -> rusqlite::Result<Pass> {
    let mut pass = Pass::default();
    let mut to_publish = Vec::new();
    let mut missed = Vec::new();
    {
    let mut store = lock(shared);
    for slot in store.list_slots()? {
        let (SlotState::Creating, Some(job)) = (slot.state, slot.job_id) else { continue };
        match store.state(job)? {
            Some((JobState::Ready, _)) => {
                pass.synced += store.transition_slot(slot.id, SlotState::Ready, None).is_ok() as usize;
            }
            Some((JobState::Failed, reason)) => {
                let why = reason.unwrap_or_else(|| "The render failed.".into());
                if store.transition_slot(slot.id, SlotState::Failed, Some(&why)).is_ok() {
                    pass.synced += 1;
                    crate::notify::failed(&slot.title, &slot.account, &why);
                }
            }
            _ => {}
        }
    }
    for action in plan_step(&store.list_slots()?, now, lead) {
        match action {
            Action::MarkMissed(id) => {
                // On its way or already there, or failed in a way that may have posted it: never say otherwise.
                if store.has_live_publish(id)? || store.latest_publish(id)?.is_some_and(|p| p.status == "failed" && !p.retry) {
                    continue;
                }
                let why = "Its time passed before it went out; nothing was published out of schedule.";
                if store.transition_slot(id, SlotState::Missed, Some(why)).is_ok() {
                    pass.missed += 1;
                    if let Some(slot) = store.get_slot(id)? {
                        missed.push((slot.title, slot.account));
                    }
                }
            }
            Action::StartRender(id) => match store.start_slot_render(id) {
                Ok(_) => pass.started += 1,
                Err(e) => eprintln!("pusherd: slot {id} not started: {e}"),
            },
        }
    }
    for (slot, auto) in store.auto_publish_due()? {
        // Not before its time; and a slot past the grace is missed, never posted.
        if now < slot.at || now > slot.at + MISSED_GRACE_SECS || store.has_live_publish(slot.id)? {
            continue;
        }
        store.mark_auto_tried(slot.id, now, None)?; // once, whatever happens next
        to_publish.push((slot.id, crate::flow::post_options(&auto), crate::flow::post_mode(&auto)));
    }
    let _ = store.sync_variants_from_slots();
    }
    crate::notify::missed(&missed);
    // Outside the store lock: starting a publish takes it again.
    for (id, opts, mode) in to_publish {
        match crate::publish::start_mode(shared, id, opts, mode, now) {
            Ok(_) => pass.published += 1,
            Err(e) => {
                eprintln!("pusherd: slot {id} not published automatically: {e}");
                let why = format!("Automatic publishing could not start: {e}");
                let s = lock(shared);
                let _ = s.mark_auto_tried(id, now, Some(&why));
                if let Ok(Some(slot)) = s.get_slot(id) {
                    crate::notify::failed(&slot.title, &slot.account, &why);
                }
            }
        }
    }
    Ok(pass)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DEFAULT_WORKSPACE;
    use pusher_core::slots::{DEFAULT_LEAD_SECS, NewSlot};

    const LEAD: i64 = DEFAULT_LEAD_SECS;

    fn new(at: i64, hour: u8) -> NewSlot {
        NewSlot { account: "@a".into(), at, local_hour: hour, title: format!("clip {at}"), project_dir: "/p".into(), output: "/o.mp4".into() }
    }

    fn state(s: &Arc<Mutex<Store>>, id: i64) -> SlotState {
        lock(s).get_slot(id).unwrap().unwrap().state
    }

    #[test]
    fn a_slot_inside_its_lead_time_is_rendered_once_and_follows_its_job() {
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let now = 1_000_000;
        let soon = lock(&s).add_slot(DEFAULT_WORKSPACE, &new(now + 600, 10)).unwrap();
        let later = lock(&s).add_slot(DEFAULT_WORKSPACE, &new(now + 7200, 12)).unwrap();
        assert_eq!(tick(&s, now, LEAD).unwrap(), Pass { started: 1, ..Pass::default() });
        assert_eq!((state(&s, soon), state(&s, later)), (SlotState::Creating, SlotState::Planned));
        // A second pass does not render it again.
        assert_eq!(tick(&s, now + 5, LEAD).unwrap().started, 0);
        let job = lock(&s).get_slot(soon).unwrap().unwrap().job_id.unwrap();
        assert_eq!(lock(&s).state(job).unwrap().unwrap().0, JobState::Queued);
        // The single worker finishes it; the slot becomes ready.
        let (claimed, _) = lock(&s).claim_next().unwrap().unwrap();
        assert_eq!(claimed, job);
        lock(&s).mark_ready(job).unwrap();
        assert_eq!(tick(&s, now + 10, LEAD).unwrap().synced, 1);
        assert_eq!(state(&s, soon), SlotState::Ready);
    }

    #[test]
    fn a_failed_render_fails_the_slot_with_the_reason() {
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let now = 5_000;
        let id = lock(&s).add_slot(DEFAULT_WORKSPACE, &new(now + 60, 9)).unwrap();
        tick(&s, now, LEAD).unwrap();
        let (job, _) = lock(&s).claim_next().unwrap().unwrap();
        lock(&s).mark_failed(job, "no ffmpeg").unwrap();
        tick(&s, now + 1, LEAD).unwrap();
        let slot = lock(&s).get_slot(id).unwrap().unwrap();
        assert_eq!(slot.state, SlotState::Failed);
        assert_eq!(slot.reason.as_deref(), Some("no ffmpeg"));
        tick(&s, now + 2, LEAD).unwrap();
        assert_eq!(crate::notify::sent().iter().filter(|(t, b)| *t == "Post not published" && b == "clip 5060 · @a: no ffmpeg").count(), 1, "told once");
    }

    #[test]
    fn slots_that_passed_while_the_daemon_was_off_become_missed_and_are_never_rendered() {
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let now = 9_000_000;
        let old = lock(&s).add_slot(DEFAULT_WORKSPACE, &new(now - 3 * 3600, 8)).unwrap();
        assert_eq!(tick(&s, now, LEAD).unwrap(), Pass { missed: 1, ..Pass::default() });
        assert_eq!(state(&s, old), SlotState::Missed);
        let told = |s: &str| crate::notify::sent().iter().filter(|(_, body)| body.contains(s)).count();
        assert_eq!(told("clip 8989200 · @a did not go out"), 1);
        assert!(lock(&s).claim_next().unwrap().is_none(), "no job was created for it");
        // Missed stays missed on later passes: the owner decides.
        assert_eq!(tick(&s, now + 60, LEAD).unwrap(), Pass::default());
        // Rescheduling is the owner's decision, and puts it back in the plan.
        lock(&s).reschedule_slot(old, now + 600, 9).unwrap();
        assert_eq!(tick(&s, now + 61, LEAD).unwrap().started, 1);
    }

    #[test]
    fn illegal_moves_and_stale_requests_are_refused() {
        let s = Store::open_in_memory().unwrap();
        let id = s.add_slot(DEFAULT_WORKSPACE, &new(100, 1)).unwrap();
        assert!(s.transition_slot(id, SlotState::Published, None).unwrap_err().contains("planned slot cannot become published"));
        assert!(s.transition_slot(999, SlotState::Cancelled, None).is_err());
        s.transition_slot(id, SlotState::Cancelled, None).unwrap();
        assert!(s.reschedule_slot(id, 200, 2).is_err(), "a cancelled slot stays cancelled");
        assert!(s.transition_slot(id, SlotState::Planned, None).is_err());
    }

    #[test]
    fn a_database_from_before_slots_opens_and_keeps_its_jobs() {
        let path = std::env::temp_dir().join(format!("pusher-legacy-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, project_dir TEXT NOT NULL, output TEXT NOT NULL,
                  quality TEXT NOT NULL, width INTEGER NOT NULL, height INTEGER NOT NULL, state TEXT NOT NULL, error TEXT,
                  created_at TEXT NOT NULL DEFAULT 'x', updated_at TEXT NOT NULL DEFAULT 'x');
                 INSERT INTO jobs (project_dir, output, quality, width, height, state) VALUES ('/p','/o.mp4','looks',1080,1920,'ready');",
            )
            .unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.state(1).unwrap().unwrap().0, JobState::Ready);
        assert!(s.list_slots().unwrap().is_empty());
        s.add_slot(DEFAULT_WORKSPACE, &new(1, 1)).unwrap();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    // ---------------------------------------------- automatic publishing --

    use serde_json::json;

    const GRACE: i64 = MISSED_GRACE_SECS;

    /// A ready slot for `@a` whose video exists, optionally with consent to post.
    fn ready_slot(s: &Arc<Mutex<Store>>, at: i64, hour: u8, auto: bool, file: &std::path::Path) -> i64 {
        let st = lock(s);
        let mut slot = new(at, hour);
        slot.output = file.to_path_buf();
        let id = st.add_slot(DEFAULT_WORKSPACE, &slot).unwrap();
        st.transition_slot(id, SlotState::Creating, None).unwrap();
        st.transition_slot(id, SlotState::Ready, None).unwrap();
        if auto {
            st.set_slot_auto_publish(id, Some(&json!({"privacy_level": "SELF_ONLY", "caption": "c", "disable_comment": false, "disable_duet": false, "disable_stitch": false, "ai_label": true}))).unwrap();
        }
        id
    }

    fn with_linked_account(s: &Arc<Mutex<Store>>) -> i64 {
        let st = lock(s);
        let a = st.add_account("@a", "", 0, 1).unwrap();
        st.set_auth_state(a, "linked").unwrap();
        a
    }

    fn video(tag: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("pusher-auto-{tag}-{}.mp4", std::process::id()));
        std::fs::write(&path, b"video").unwrap();
        path
    }

    #[test]
    fn a_ready_slot_with_consent_is_posted_once_when_its_time_comes_and_a_failure_is_not_retried() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let account = with_linked_account(&s);
        let file = video("once");
        let now = 2_000_000_000;
        let slot = ready_slot(&s, now + 600, 10, true, &file);
        let manual = ready_slot(&s, now + 600, 11, false, &file);
        // Not yet: ready and consenting, but its time has not come.
        assert_eq!(tick(&s, now, LEAD).unwrap(), Pass::default());
        assert!(lock(&s).latest_publish(slot).unwrap().is_none());
        // Its time: one attempt, with the options the owner chose; the slot without consent is left alone.
        assert_eq!(tick(&s, now + 600, LEAD).unwrap(), Pass { published: 1, ..Pass::default() });
        let attempt = lock(&s).latest_publish(slot).unwrap().unwrap();
        assert_eq!((attempt.account_id, attempt.privacy.as_str(), attempt.caption.as_str()), (account, "SELF_ONLY", "c"));
        assert!(lock(&s).latest_publish(manual).unwrap().is_none(), "nothing posts without the owner's consent");
        // The attempt (it fails fast here: no TikTok keys) is never repeated automatically.
        for extra in 1..=3 {
            assert_eq!(tick(&s, now + 600 + extra, LEAD).unwrap().published, 0);
        }
        assert_eq!(lock(&s).latest_publish(slot).unwrap().unwrap().id, attempt.id, "no second attempt");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn an_automatic_publish_that_cannot_start_says_why_and_is_not_tried_again() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let account = lock(&s).add_account("@a", "", 0, 1).unwrap(); // registered but not linked
        let file = video("unlinked");
        let now = 2_000_000_000;
        let slot = ready_slot(&s, now, 10, true, &file);
        assert_eq!(tick(&s, now, LEAD).unwrap().published, 0);
        let got = lock(&s).get_slot(slot).unwrap().unwrap();
        assert_eq!(got.state, SlotState::Ready);
        assert!(got.reason.unwrap().starts_with("Automatic publishing could not start: @a is not linked"));
        // Even once linked, the owner decides what happens next.
        lock(&s).set_auth_state(account, "linked").unwrap();
        assert_eq!(tick(&s, now + 1, LEAD).unwrap().published, 0);
        assert!(lock(&s).latest_publish(slot).unwrap().is_none());
        // Setting the consent again re-arms the single attempt.
        let again = json!({"privacy_level": "SELF_ONLY"});
        lock(&s).set_slot_auto_publish(slot, Some(&crate::flow::parse_auto_publish(&again).unwrap())).unwrap();
        assert_eq!(tick(&s, now + 2, LEAD).unwrap().published, 1);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_missed_or_cancelled_slot_drops_its_queued_render() {
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let now = 2_000_000_000;
        let file = video("dropped");
        let add = |hour: u8| lock(&s).add_slot(crate::store::DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@a".into(), at: now + 60, local_hour: hour, title: String::new(), project_dir: "/p".into(), output: file.clone() }).unwrap();
        let (late, cancelled) = (add(1), add(2));
        let jobs: Vec<i64> = [late, cancelled].iter().map(|&id| lock(&s).start_slot_render(id).unwrap()).collect();
        lock(&s).transition_slot(cancelled, SlotState::Cancelled, None).unwrap();
        tick(&s, now + 60 + GRACE + 1, LEAD).unwrap();
        assert_eq!(state(&s, late), SlotState::Missed);
        for job in jobs {
            assert_eq!(lock(&s).state(job).unwrap().unwrap().0, JobState::Failed);
        }
        assert!(lock(&s).claim_next().unwrap().is_none());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_missed_slot_never_publishes_even_with_consent() {
        let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        with_linked_account(&s);
        let file = video("missed");
        let now = 2_000_000_000;
        let slot = ready_slot(&s, now - GRACE - 1, 10, true, &file);
        assert_eq!(tick(&s, now, LEAD).unwrap(), Pass { missed: 1, ..Pass::default() });
        assert_eq!(state(&s, slot), SlotState::Missed);
        assert!(lock(&s).latest_publish(slot).unwrap().is_none());
        assert_eq!(tick(&s, now + 60, LEAD).unwrap(), Pass::default());
        // Right at the end of the grace it still goes out: the process was only a little late.
        let late = ready_slot(&s, now - GRACE, 11, true, &file);
        assert_eq!(tick(&s, now, LEAD).unwrap().published, 1);
        assert!(lock(&s).latest_publish(late).unwrap().is_some());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_slot_being_published_or_already_posted_is_not_marked_missed_but_one_with_no_live_attempt_still_is() {
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let account = lock(&s).add_account("@a", "", 0, 1).unwrap();
        let file = video("interplay");
        let now = 3_000_000_000;
        let late = now - 3 * 3600;
        let ids: Vec<i64> = (0..4).map(|i| ready_slot(&s, late, 1 + i, false, &file)).collect();
        let (none, failed, active, posted) = (ids[0], ids[1], ids[2], ids[3]);
        {
            let st = &mut *lock(&s);
            let f = st.begin_publish(failed, account, "SELF_ONLY", "", 1).unwrap();
            st.set_publish(f, "failed", None, Some("boom"), true, 2).unwrap();
            for (slot, status) in [(active, "uploading"), (posted, "complete")] {
                let a = st.begin_publish(slot, account, "SELF_ONLY", "", 1).unwrap();
                st.set_publish(a, status, None, None, false, 2).unwrap();
            }
        }
        assert_eq!(tick(&s, now, LEAD).unwrap(), Pass { missed: 2, ..Pass::default() });
        assert_eq!((state(&s, none), state(&s, failed), state(&s, active), state(&s, posted)), (SlotState::Missed, SlotState::Missed, SlotState::Ready, SlotState::Ready));
        // The attempt then finishes and decides the slot's fate; the scheduler keeps its hands off meanwhile.
        assert_eq!(tick(&s, now + 5, LEAD).unwrap(), Pass::default());
        lock(&s).transition_slot(posted, SlotState::Published, None).unwrap();
        assert_eq!(state(&s, posted), SlotState::Published);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn rescheduling_a_missed_slot_clears_its_spent_automatic_attempt() {
        let s = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let file = video("resched");
        let id = ready_slot(&s, 100, 10, true, &file);
        lock(&s).mark_auto_tried(id, 100, None).unwrap();
        assert!(lock(&s).auto_publish_due().unwrap().is_empty());
        lock(&s).transition_slot(id, SlotState::Missed, None).unwrap();
        lock(&s).reschedule_slot(id, 5_000, 11).unwrap();
        lock(&s).transition_slot(id, SlotState::Creating, None).unwrap();
        lock(&s).transition_slot(id, SlotState::Ready, None).unwrap();
        assert_eq!(lock(&s).auto_publish_due().unwrap().len(), 1, "the consent stays, the attempt is available again");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_database_from_before_auto_publish_gains_its_columns_and_keeps_its_slots() {
        let path = std::env::temp_dir().join(format!("pusher-legacy-auto-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, project_dir TEXT NOT NULL, output TEXT NOT NULL,
                  quality TEXT NOT NULL, width INTEGER NOT NULL, height INTEGER NOT NULL, state TEXT NOT NULL, error TEXT,
                  created_at TEXT NOT NULL DEFAULT 'x', updated_at TEXT NOT NULL DEFAULT 'x');
                 CREATE TABLE slots (id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, at INTEGER NOT NULL, local_hour INTEGER NOT NULL,
                  title TEXT NOT NULL, project_dir TEXT NOT NULL, output TEXT NOT NULL, state TEXT NOT NULL, reason TEXT,
                  job_id INTEGER REFERENCES jobs(id), created_at TEXT NOT NULL DEFAULT 'x');
                 INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES ('@old', 77, 9, 'Old clip', '/p', '/o.mp4', 'planned');",
            )
            .unwrap();
        }
        for _ in 0..2 {
            // Opening twice is harmless: the migration only adds what is missing.
            let s = Store::open(&path).unwrap();
            let slots = s.list_slots().unwrap();
            assert_eq!((slots.len(), slots[0].title.as_str(), slots[0].state), (1, "Old clip", SlotState::Planned));
            assert!(s.slot_auto_publish(slots[0].id).unwrap().is_none(), "an old slot is manual");
            s.set_slot_auto_publish(slots[0].id, Some(&json!({"privacy_level": "SELF_ONLY"}))).unwrap();
            assert!(s.slot_auto_publish(slots[0].id).unwrap().is_some());
            assert!(s.get_plan(1).unwrap().is_none(), "the plans table exists");
            s.set_slot_auto_publish(slots[0].id, None).unwrap();
        }
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }
}
