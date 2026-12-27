//! Things the owner should hear about once while the window is closed. What was
//! already said is kept in the store, so a restart does not repeat it.

use crate::flow::{Shared, lock};
use crate::store::Store;
use std::path::Path;
use std::process::{Command, Stdio};

const LOW_DISK: u64 = 2_000_000_000;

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
    fn free_space_is_read_from_df() {
        assert_eq!(df_bytes("Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 40 60 40% /a b\n"), Some(60 * 1024));
        assert_eq!(df_bytes("df: nope\n"), None);
        assert!(free_bytes(&std::env::temp_dir()).is_some());
    }
}
