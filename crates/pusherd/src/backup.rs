//! Copies of the database, so a bad migration or a damaged file does not cost
//! the owner their calendar. Tokens and keys live elsewhere and are not copied.

use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const KEEP: usize = 7;
const EVERY_SECS: i64 = 24 * 3600;
const STAMP: &str = "%Y%m%dT%H%M%SZ";

/// Complete copies, oldest first, with the time in their name.
fn copies(dir: &Path) -> Vec<(i64, PathBuf)> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let stamp = name.strip_prefix("pusher-")?.strip_suffix(".db")?;
            let at = jiff::civil::DateTime::strptime(STAMP, stamp).ok()?;
            Some((at.to_zoned(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_second(), e.path()))
        })
        .collect();
    found.sort();
    found
}

/// Copy `data/pusher.db` into `data/backups` when the newest copy is a day old,
/// or older than `build` (when this program was built): a new build may migrate
/// the database. Keeps the newest seven. Safe while the service is writing.
pub fn copy_if_due(data: &Path, now: i64, build: Option<i64>) -> Result<Option<PathBuf>, String> {
    let source = data.join("pusher.db");
    if !source.is_file() {
        return Ok(None);
    }
    let dir = data.join("backups");
    // A copy from the future (the clock was wrong) does not count as recent.
    let newest = copies(&dir).into_iter().map(|(at, _)| at).filter(|at| *at <= now).max();
    if newest.is_some_and(|at| now - at < EVERY_SECS && build.is_none_or(|b| b <= at)) {
        return Ok(None);
    }
    let failed = |e: &dyn std::fmt::Display| format!("could not copy the database: {e}");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| failed(&e))?;
    let stamp = jiff::Timestamp::from_second(now).map_err(|e| failed(&e))?.strftime(STAMP).to_string();
    let target = dir.join(format!("pusher-{stamp}.db"));
    let partial = dir.join("partial.db");
    let _ = fs::remove_file(&partial);
    let copied = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .and_then(|c| c.execute("VACUUM INTO ?1", [partial.to_string_lossy()]))
        .map_err(|e| failed(&e))
        .and_then(|_| fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).map_err(|e| failed(&e)))
        .and_then(|()| fs::File::open(&partial).and_then(|f| f.sync_all()).map_err(|e| failed(&e)))
        .and_then(|()| fs::rename(&partial, &target).map_err(|e| failed(&e)));
    if let Err(e) = copied {
        let _ = fs::remove_file(&partial);
        return Err(e);
    }
    // Only after a new copy is complete.
    let all = copies(&dir);
    for (_, old) in all.iter().take(all.len().saturating_sub(KEEP)).filter(|(_, p)| *p != target) {
        let _ = fs::remove_file(old);
    }
    Ok(Some(target))
}

/// When the running program was built, as far as its file says.
pub fn build_time() -> Option<i64> {
    let changed = fs::metadata(std::env::current_exe().ok()?).ok()?.modified().ok()?;
    Some(changed.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    const DAY: i64 = 24 * 3600;
    const NOW: i64 = 1_800_000_000;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scratch(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("pusher-backup-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        Scratch(dir)
    }

    #[test]
    fn a_copy_taken_while_the_store_is_open_can_be_opened_and_has_the_latest_data() {
        let s = scratch("live");
        assert_eq!(copy_if_due(&s.0, NOW, None).unwrap(), None, "nothing to copy yet");
        assert!(!s.0.join("backups").exists());
        let store = Store::open(&s.0.join("pusher.db")).unwrap();
        store.add_account("@a", "", 0, 1).unwrap();
        let copy = copy_if_due(&s.0, NOW, None).unwrap().unwrap();
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(copy.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(Store::open(&copy).unwrap().list_accounts().unwrap()[0].handle, "@a");
        assert_eq!(store.list_accounts().unwrap().len(), 1, "the live store goes on");
        assert!(!s.0.join("backups/partial.db").exists());
    }

    #[test]
    fn one_copy_a_day_or_per_new_build_and_only_the_last_seven_are_kept() {
        let s = scratch("rotate");
        drop(Store::open(&s.0.join("pusher.db")).unwrap());
        let copy = |now, build| copy_if_due(&s.0, now, build).unwrap().is_some();
        assert!(copy(NOW, Some(NOW - 5)));
        assert!(!copy(NOW + DAY - 1, Some(NOW)), "the same build, within a day");
        assert!(copy(NOW + 60, Some(NOW + 30)), "a newer build copies before it migrates");
        fs::write(s.0.join("backups/notes.txt"), "mine").unwrap();
        for day in 1..=8 {
            assert!(copy(NOW + 60 + day * DAY, None), "day {day}");
        }
        let kept: Vec<i64> = copies(&s.0.join("backups")).into_iter().map(|(at, _)| at).collect();
        assert_eq!(kept, (2..=8).map(|d| NOW + 60 + d * DAY).collect::<Vec<_>>());
        assert!(s.0.join("backups/notes.txt").exists(), "other files are not touched");
        // The clock went back: a copy dated later does not stop a new one, and the new one stays.
        assert!(copy(NOW, None));
        assert!(copies(&s.0.join("backups")).iter().any(|(at, _)| *at == NOW));
    }

    #[test]
    fn a_failed_copy_says_so_and_removes_nothing() {
        let s = scratch("fail");
        fs::write(s.0.join("pusher.db"), "this is not a database, only text that is long enough to be read").unwrap();
        fs::create_dir(s.0.join("backups")).unwrap();
        for n in 0..7 {
            fs::write(s.0.join(format!("backups/pusher-2020010{}T000000Z.db", n + 1)), "old").unwrap();
        }
        assert!(copy_if_due(&s.0, NOW, None).unwrap_err().starts_with("could not copy the database"));
        assert_eq!(copies(&s.0.join("backups")).len(), 7);
        assert!(!s.0.join("backups/partial.db").exists());
    }
}
