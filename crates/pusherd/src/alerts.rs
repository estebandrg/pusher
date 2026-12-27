//! Things the owner should hear about once while the window is closed. What was
//! already said is kept in the store, so a restart does not repeat it.

use crate::flow::{Shared, lock};
use crate::store::Store;
use std::path::Path;
use std::process::{Command, Stdio};

const LOW_DISK: u64 = 2_000_000_000;
const WEEK: i64 = 7 * 86_400;

/// One look from the maintenance loop. `df` runs before the store is locked.
pub fn run(store: &Shared, now: i64) {
    let free = crate::flow::data_dir().ok().and_then(|dir| free_bytes(&dir));
    check(store, free, now);
}

fn free_bytes(dir: &Path) -> Option<u64> {
    let out = Command::new("df").arg("-Pk").arg("--").arg(dir).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| df_bytes(&String::from_utf8_lossy(&out.stdout)))?
}

/// The "Available" column of `df -Pk`.
fn df_bytes(out: &str) -> Option<u64> {
    out.lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok()?.checked_mul(1024)
}

/// `free` is what is left where the data lives, when it could be read.
pub fn check(store: &Shared, free: Option<u64>, now: i64) {
    let st = lock(store);
    for a in st.list_accounts().unwrap_or_default() {
        if once(&st, &format!("relink:{}", a.id), Some(a.auth_state == "needs_relink"), now) {
            crate::notify::relink(&a.handle, &a.network);
        }
    }
    for ws in st.list_workspaces().unwrap_or_default() {
        for c in st.list_campaigns(ws.id).unwrap_or_default().iter().filter(|c| c.state == "active") {
            if once(&st, &format!("variants:{}", c.id), crate::campaigns::out_of_variants(&st, c, now), now) {
                crate::notify::campaign_empty(&c.name);
            }
        }
        for e in st.list_experiments(ws.id).unwrap_or_default() {
            let key = format!("experiment:{}", e.id);
            if st.has_notice(&key).unwrap_or(true) {
                continue;
            }
            if let Some(verdict) = crate::experiments::finished_notice(&st, &e)
                && st.record_notice(&key, now).unwrap_or(false)
            {
                crate::notify::experiment_finished(&verdict);
            }
        }
    }
    if let Some(free) = free
        && once(&st, "disk", Some(free < LOW_DISK), now)
    {
        crate::notify::disk_low(free);
    }
    weekly(&st, now);
}

/// Every seven days, what went out in them. The first look only starts the week.
fn weekly(st: &Store, now: i64) {
    let Ok(last) = st.notice_time("week") else { return };
    if last.is_some_and(|t| t <= now && now - t < WEEK) {
        return;
    }
    let Ok((posts, views)) = st.posted_between(now - WEEK, now) else { return };
    if st.forget_notice("week").is_ok() && st.record_notice("week", now).unwrap_or(false) && last.is_some() && posts > 0 {
        crate::notify::week(posts, views);
    }
}

/// Keeps the record of a condition and says whether to tell it now. `None` changes nothing.
fn once(st: &Store, key: &str, holds: Option<bool>, now: i64) -> bool {
    match holds {
        Some(true) => st.record_notice(key, now).unwrap_or(false),
        Some(false) => {
            let _ = st.forget_notice(key);
            false
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn told(title: &str, part: &str) -> usize {
        crate::notify::sent().iter().filter(|(t, b)| *t == title && b.contains(part)).count()
    }

    fn lock(s: &Shared) -> std::sync::MutexGuard<'_, Store> {
        s.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn s3_a_lost_link_is_told_once_even_across_a_restart_and_again_after_a_new_loss() {
        let path = std::env::temp_dir().join(format!("pusher-notices-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let open = || -> Shared { Arc::new(Mutex::new(Store::open(&path).unwrap())) };
        let s = open();
        let a = lock(&s).add_account("@relinkme", "", 0, 1).unwrap();
        lock(&s).set_auth_state(a, "linked").unwrap();
        let count = || told("Account needs relinking", "@relinkme");
        check(&s, None, 10);
        assert_eq!(count(), 0);
        lock(&s).set_auth_state(a, "needs_relink").unwrap();
        check(&s, None, 20);
        check(&s, None, 30);
        assert_eq!(count(), 1);
        drop(s);
        let s = open();
        check(&s, None, 40);
        assert_eq!(count(), 1, "not repeated after a restart");
        lock(&s).set_auth_state(a, "linked").unwrap();
        check(&s, None, 50);
        lock(&s).set_auth_state(a, "needs_relink").unwrap();
        check(&s, None, 60);
        assert_eq!(count(), 2);
        drop(s);
        for suffix in ["db", "db-wal", "db-shm"] {
            let _ = std::fs::remove_file(path.with_extension(suffix));
        }
    }

    #[test]
    fn s3_a_nearly_full_disk_is_told_once_until_it_recovers() {
        let s: Shared = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let count = || told("Disk almost full", "GB free");
        check(&s, Some(2_000_000_000), 1);
        assert_eq!(count(), 0, "2 GB is not below 2 GB");
        check(&s, Some(1_590_000_000), 2);
        check(&s, Some(100_000_000), 3);
        check(&s, None, 4);
        check(&s, Some(100_000_000), 5);
        assert_eq!(count(), 1);
        assert_eq!(told("Disk almost full", "Only 1.5 GB free"), 1);
        check(&s, Some(5_000_000_000), 6);
        check(&s, Some(1_000_000_000), 7);
        assert_eq!(count(), 2);
    }

    #[test]
    fn s9_the_week_is_summed_up_once_every_seven_days_across_restarts() {
        use pusher_core::slots::{NewSlot, SlotState};
        const DAY: i64 = 86_400;
        let path = std::env::temp_dir().join(format!("pusher-digest-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let open = || -> Shared { Arc::new(Mutex::new(Store::open(&path).unwrap())) };
        let count = |part: &str| told("Your week in Pusher", part);
        let start = 1_000 * DAY;
        let s = open();
        let account = lock(&s).add_account("@week", "", 0, 1).unwrap();
        lock(&s).set_auth_state(account, "linked").unwrap();
        let post = |s: &Shared, at: i64, views: i64| {
            let st = &mut *lock(s);
            let id = st.add_slot(crate::store::DEFAULT_WORKSPACE, &NewSlot { account: "@week".into(), at, local_hour: 1, title: "t".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
            st.transition_slot(id, SlotState::Creating, None).unwrap();
            st.transition_slot(id, SlotState::Ready, None).unwrap();
            let p = st.begin_publish(id, account, "PUBLIC_TO_EVERYONE", "", at).unwrap();
            st.set_publish(p, "complete", None, None, false, at).unwrap();
            st.transition_slot(id, SlotState::Published, None).unwrap();
            st.begin_post_tracking(p, at, at, &[900_000 + p]).unwrap();
            st.add_video_snapshot(900_000 + p, at + 10, views - 1, 0, 0, 0).unwrap();
            st.add_video_snapshot(900_000 + p, at + 20, views, 0, 0, 0).unwrap();
        };
        check(&s, None, start); // the week starts counting
        check(&s, None, start + 7 * DAY);
        assert_eq!(count(""), 0, "nothing was posted");
        post(&s, start + 8 * DAY, 120);
        post(&s, start + 13 * DAY, 30);
        check(&s, None, start + 13 * DAY);
        assert_eq!(count(""), 0, "not a week yet");
        drop(s);
        let s = open();
        check(&s, None, start + 14 * DAY);
        check(&s, None, start + 14 * DAY + 60);
        assert_eq!(count("2 posts published in the last 7 days, 150 views."), 1);
        drop(s);
        let s = open();
        check(&s, None, start + 15 * DAY);
        assert_eq!(count(""), 1, "not repeated after a restart");
        check(&s, None, start + 21 * DAY);
        assert_eq!(count(""), 1, "a week with nothing published says nothing");
        drop(s);
        for suffix in ["db", "db-wal", "db-shm"] {
            let _ = std::fs::remove_file(path.with_extension(suffix));
        }
    }

    #[test]
    fn free_space_is_read_from_df() {
        assert_eq!(df_bytes("Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 40 60 40% /a b\n"), Some(60 * 1024));
        assert_eq!(df_bytes("df: nope\n"), None);
        assert!(free_bytes(&std::env::temp_dir()).is_some());
    }
}
