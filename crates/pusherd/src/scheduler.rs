//! Executes what `pusher_core::slots::plan_step` decides. The clock is an
//! argument, so this is tested without sleeping.

use crate::store::Store;
use pusher_core::{
    JobState,
    slots::{Action, SlotState, plan_step},
};
use std::sync::Mutex;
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
}

/// One scheduler pass. First, slots that are being rendered follow their job;
/// then the planner decides. Renders still go through the single worker, one
/// at a time. Nothing is published here, and a missed slot is never rendered.
pub fn tick(store: &Mutex<Store>, now: i64, lead: i64) -> rusqlite::Result<Pass> {
    let mut store = lock(store);
    let mut pass = Pass::default();
    for slot in store.list_slots()? {
        let (SlotState::Creating, Some(job)) = (slot.state, slot.job_id) else { continue };
        match store.state(job)? {
            Some((JobState::Ready, _)) => {
                pass.synced += store.transition_slot(slot.id, SlotState::Ready, None).is_ok() as usize;
            }
            Some((JobState::Failed, reason)) => {
                let why = reason.unwrap_or_else(|| "The render failed.".into());
                pass.synced += store.transition_slot(slot.id, SlotState::Failed, Some(&why)).is_ok() as usize;
            }
            _ => {}
        }
    }
    for action in plan_step(&store.list_slots()?, now, lead) {
        match action {
            Action::MarkMissed(id) => {
                let why = "Its time passed before it went out; nothing was published out of schedule.";
                pass.missed += store.transition_slot(id, SlotState::Missed, Some(why)).is_ok() as usize;
            }
            Action::StartRender(id) => match store.start_slot_render(id) {
                Ok(_) => pass.started += 1,
                Err(e) => eprintln!("pusherd: slot {id} not started: {e}"),
            },
        }
    }
    let _ = store.sync_variants_from_slots();
    Ok(pass)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pusher_core::slots::{DEFAULT_LEAD_SECS, NewSlot};

    const LEAD: i64 = DEFAULT_LEAD_SECS;

    fn new(at: i64, hour: u8) -> NewSlot {
        NewSlot { account: "@a".into(), at, local_hour: hour, title: format!("clip {at}"), project_dir: "/p".into(), output: "/o.mp4".into() }
    }

    fn state(s: &Mutex<Store>, id: i64) -> SlotState {
        lock(s).get_slot(id).unwrap().unwrap().state
    }

    #[test]
    fn a_slot_inside_its_lead_time_is_rendered_once_and_follows_its_job() {
        let s = Mutex::new(Store::open_in_memory().unwrap());
        let now = 1_000_000;
        let soon = lock(&s).add_slot(&new(now + 600, 10)).unwrap();
        let later = lock(&s).add_slot(&new(now + 7200, 12)).unwrap();
        assert_eq!(tick(&s, now, LEAD).unwrap(), Pass { started: 1, missed: 0, synced: 0 });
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
        let s = Mutex::new(Store::open_in_memory().unwrap());
        let now = 5_000;
        let id = lock(&s).add_slot(&new(now + 60, 9)).unwrap();
        tick(&s, now, LEAD).unwrap();
        let (job, _) = lock(&s).claim_next().unwrap().unwrap();
        lock(&s).mark_failed(job, "no ffmpeg").unwrap();
        tick(&s, now + 1, LEAD).unwrap();
        let slot = lock(&s).get_slot(id).unwrap().unwrap();
        assert_eq!(slot.state, SlotState::Failed);
        assert_eq!(slot.reason.as_deref(), Some("no ffmpeg"));
    }

    #[test]
    fn slots_that_passed_while_the_daemon_was_off_become_missed_and_are_never_rendered() {
        let s = Mutex::new(Store::open_in_memory().unwrap());
        let now = 9_000_000;
        let old = lock(&s).add_slot(&new(now - 3 * 3600, 8)).unwrap();
        assert_eq!(tick(&s, now, LEAD).unwrap(), Pass { started: 0, missed: 1, synced: 0 });
        assert_eq!(state(&s, old), SlotState::Missed);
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
        let id = s.add_slot(&new(100, 1)).unwrap();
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
        s.add_slot(&new(1, 1)).unwrap();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }
}
