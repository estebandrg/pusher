//! Publishing attempts: one row per try to post a ready slot to TikTok.

use super::Store;
use rusqlite::{OptionalExtension, params};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS publishes (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    slot_id     INTEGER NOT NULL REFERENCES slots(id),
    account_id  INTEGER NOT NULL REFERENCES accounts(id),
    status      TEXT NOT NULL,
    publish_id  TEXT,
    privacy     TEXT NOT NULL,
    caption     TEXT NOT NULL DEFAULT '',
    error       TEXT,
    retry       INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS publishes_slot ON publishes(slot_id, id);
";

/// `mode` (`direct` or `draft`) was added after the first release; existing rows are direct posts.
pub(super) fn migrate(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    let have: Vec<String> = conn.prepare("PRAGMA table_info(publishes)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
    if !have.iter().any(|c| c == "mode") {
        conn.execute("ALTER TABLE publishes ADD COLUMN mode TEXT NOT NULL DEFAULT 'direct'", [])?;
    }
    // `auto`: the scheduler started it. `sent`: the file began to travel (YouTube has no publish id then).
    for name in ["auto", "sent"] {
        if !have.iter().any(|c| c == name) {
            conn.execute(&format!("ALTER TABLE publishes ADD COLUMN {name} INTEGER NOT NULL DEFAULT 0"), [])?;
        }
    }
    Ok(())
}

/// When a slot's post completed, over `slots s`: a draft left in the inbox is not one.
pub(super) const COMPLETED_AT: &str = "(SELECT MAX(p.updated_at) FROM publishes p WHERE p.slot_id = s.id AND p.status = 'complete' AND (p.mode = 'direct' OR EXISTS (SELECT 1 FROM post_tracking t WHERE t.publish_id = p.id)))";

/// `preparing` (checking with TikTok), `uploading`, `processing` (TikTok has the
/// file), `complete`, `failed`.
pub const ACTIVE: [&str; 3] = ["preparing", "uploading", "processing"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publish {
    pub id: i64,
    pub slot_id: i64,
    pub account_id: i64,
    pub status: String,
    pub publish_id: Option<String>,
    pub privacy: String,
    pub caption: String,
    pub error: Option<String>,
    pub retry: bool,
    pub created_at: i64,
    pub updated_at: i64,
    /// `direct` (posted) or `draft` (sent to the TikTok inbox).
    pub mode: String,
}

const COLUMNS: &str = "id, slot_id, account_id, status, publish_id, privacy, caption, error, retry, created_at, updated_at, mode";

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Publish> {
    Ok(Publish {
        id: r.get(0)?, slot_id: r.get(1)?, account_id: r.get(2)?, status: r.get(3)?, publish_id: r.get(4)?, privacy: r.get(5)?, caption: r.get(6)?,
        error: r.get(7)?, retry: r.get::<_, i64>(8)? != 0, created_at: r.get(9)?, updated_at: r.get(10)?, mode: r.get(11)?,
    })
}

impl Store {
    /// Start an attempt. Refuses while another is running for the same slot,
    /// so one click or one retry can never post a video twice.
    pub fn begin_publish(&mut self, slot_id: i64, account_id: i64, privacy: &str, caption: &str, now: i64) -> Result<i64, String> {
        self.begin_publish_mode(slot_id, account_id, privacy, caption, "direct", now)
    }

    pub fn begin_publish_mode(&mut self, slot_id: i64, account_id: i64, privacy: &str, caption: &str, mode: &str, now: i64) -> Result<i64, String> {
        self.begin_publish_by(slot_id, account_id, privacy, caption, mode, false, now)
    }

    /// `auto` marks an attempt the scheduler made with the owner's consent; only those are ever retried.
    pub fn begin_publish_by(&mut self, slot_id: i64, account_id: i64, privacy: &str, caption: &str, mode: &str, auto: bool, now: i64) -> Result<i64, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        // The caller read the slot earlier: it may have been cancelled or missed since.
        let state: Option<String> = tx.query_row("SELECT state FROM slots WHERE id = ?1", [slot_id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
        if matches!(state.as_deref(), None | Some("cancelled" | "missed")) {
            return Err("This post changed meanwhile; look at it again.".into());
        }
        let busy: i64 = tx.query_row("SELECT COUNT(*) FROM publishes WHERE slot_id = ?1 AND status IN ('preparing','uploading','processing')", [slot_id], |r| r.get(0)).map_err(|e| e.to_string())?;
        if busy > 0 {
            return Err("This video is already being published.".into());
        }
        // A draft in the owner's inbox is not a post: it can be sent again or posted directly.
        let done: i64 = tx.query_row("SELECT COUNT(*) FROM publishes WHERE slot_id = ?1 AND status = 'complete' AND mode = 'direct'", [slot_id], |r| r.get(0)).map_err(|e| e.to_string())?;
        if done > 0 {
            return Err("This video was already published.".into());
        }
        tx.execute(
            "INSERT INTO publishes (slot_id, account_id, status, privacy, caption, created_at, updated_at, mode, auto) VALUES (?1, ?2, 'preparing', ?3, ?4, ?5, ?5, ?6, ?7)",
            params![slot_id, account_id, privacy, caption, now, mode, auto],
        ).map_err(|e| e.to_string())?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn set_publish(&self, id: i64, status: &str, publish_id: Option<&str>, error: Option<&str>, retry: bool, now: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE publishes SET status = ?2, publish_id = COALESCE(?3, publish_id), error = ?4, retry = ?5, updated_at = ?6, sent = sent OR ?2 = 'uploading' WHERE id = ?1",
            params![id, status, publish_id, error, retry as i64, now],
        )?;
        Ok(())
    }

    /// An attempt is running or already posted: the slot is not "missed" and must not be posted again.
    pub fn has_live_publish(&self, slot_id: i64) -> rusqlite::Result<bool> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM publishes WHERE slot_id = ?1 AND status IN ('preparing','uploading','processing','complete')", [slot_id], |r| r.get(0))?;
        Ok(n > 0)
    }

    /// When the slot's latest attempt failed, if it may be repeated without any risk of posting twice:
    /// the scheduler made it, it offers a retry, and no attempt of the slot ever sent anything.
    pub fn unsent_auto_failure(&self, slot_id: i64) -> rusqlite::Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT updated_at FROM publishes p WHERE p.id = (SELECT MAX(id) FROM publishes WHERE slot_id = ?1)
                   AND p.status = 'failed' AND p.auto = 1 AND p.retry = 1
                   AND NOT EXISTS (SELECT 1 FROM publishes x WHERE x.slot_id = ?1 AND (x.publish_id IS NOT NULL OR x.sent = 1))",
                [slot_id],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn get_publish(&self, id: i64) -> rusqlite::Result<Option<Publish>> {
        self.conn.query_row(&format!("SELECT {COLUMNS} FROM publishes WHERE id = ?1"), [id], from_row).optional()
    }

    pub fn latest_publish(&self, slot_id: i64) -> rusqlite::Result<Option<Publish>> {
        self.conn.query_row(&format!("SELECT {COLUMNS} FROM publishes WHERE slot_id = ?1 ORDER BY id DESC LIMIT 1"), [slot_id], from_row).optional()
    }

    /// Attempts TikTok already has the file for: they can be followed up on a restart.
    pub fn processing_publishes(&self) -> rusqlite::Result<Vec<Publish>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {COLUMNS} FROM publishes WHERE status = 'processing'"))?;
        stmt.query_map([], from_row)?.collect()
    }

    /// Attempts cut off by a restart. One the network can be asked about is followed up
    /// like any other; one cut before sending fails with a retry; one cut while sending
    /// with nothing to ask about fails without one, because the video may have arrived.
    /// Returns how many failed.
    pub fn fail_interrupted_publishes(&self, now: i64) -> rusqlite::Result<usize> {
        self.conn.execute(
            "UPDATE publishes SET status = 'processing', error = 'Pusher restarted during the upload and is checking whether the video arrived.', updated_at = ?1 WHERE status = 'uploading' AND publish_id IS NOT NULL",
            [now],
        )?;
        let unsure = self.conn.execute(
            "UPDATE publishes SET status = 'failed', error = 'Interrupted: pusherd stopped while the video was being sent, so it may have arrived. Check the account before publishing it again.', retry = 0, updated_at = ?1 WHERE status = 'uploading'",
            [now],
        )?;
        let unsent = self.conn.execute(
            "UPDATE publishes SET status = 'failed', error = 'Interrupted: pusherd stopped before the video was sent. Nothing was posted.', retry = 1, updated_at = ?1 WHERE status = 'preparing'",
            [now],
        )?;
        Ok(unsure + unsent)
    }

    /// Posts that went out in `(since, now]` and the views last measured for them. A post
    /// the owner confirmed by hand counts at its slot's time.
    pub fn posted_between(&self, since: i64, now: i64) -> rusqlite::Result<(i64, i64)> {
        let sql = format!(
            "WITH posted AS (SELECT s.id FROM slots s WHERE s.state = 'published' AND COALESCE({COMPLETED_AT}, s.at) > ?1 AND COALESCE({COMPLETED_AT}, s.at) <= ?2)
             SELECT (SELECT COUNT(*) FROM posted),
                    (SELECT COALESCE(SUM((SELECT views FROM video_snapshots v WHERE v.post_id = i.post_id ORDER BY v.at DESC, v.id DESC LIMIT 1)), 0)
                       FROM post_ids i JOIN publishes p ON p.id = i.publish_id WHERE p.slot_id IN (SELECT id FROM posted))"
        );
        self.conn.query_row(&sql, [since, now], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    /// Published slots whose post completed before `before`.
    pub fn published_before(&self, before: i64) -> rusqlite::Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(&format!("SELECT s.id FROM slots s WHERE s.state = 'published' AND {COMPLETED_AT} < ?1"))?;
        stmt.query_map([before], |r| r.get(0))?.collect()
    }

    pub fn account_by_handle(&self, handle: &str) -> rusqlite::Result<Option<super::Account>> {
        Ok(self.list_accounts()?.into_iter().find(|a| a.handle.eq_ignore_ascii_case(handle)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with_slot() -> (Store, i64, i64) {
        let s = Store::open_in_memory().unwrap();
        let acc = s.add_account("@a", "", 0, 1).unwrap();
        s.conn.execute("INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES ('@a', 1, 1, 't', '/p', '/o.mp4', 'ready')", []).unwrap();
        let slot = s.conn.last_insert_rowid();
        (s, acc, slot)
    }

    #[test]
    fn only_one_attempt_runs_per_slot_and_a_posted_video_cannot_be_posted_again() {
        let (mut s, acc, slot) = store_with_slot();
        let first = s.begin_publish(slot, acc, "SELF_ONLY", "cap", 10).unwrap();
        assert!(s.begin_publish(slot, acc, "SELF_ONLY", "cap", 11).unwrap_err().contains("already being published"), "a second click while one runs is refused");
        s.set_publish(first, "failed", None, Some("timeout"), true, 12).unwrap();
        let second = s.begin_publish(slot, acc, "SELF_ONLY", "cap", 13).unwrap();
        assert_ne!(first, second, "a failed attempt can be retried");
        s.set_publish(second, "complete", Some("v_pub~1"), None, false, 14).unwrap();
        assert!(s.begin_publish(slot, acc, "SELF_ONLY", "cap", 15).unwrap_err().contains("already published"));
        assert!(s.begin_publish_mode(slot, acc, "SELF_ONLY", "", "draft", 16).unwrap_err().contains("already published"), "a posted video is not sent as a draft either");
        let last = s.latest_publish(slot).unwrap().unwrap();
        assert_eq!((last.status.as_str(), last.publish_id.as_deref(), last.retry), ("complete", Some("v_pub~1"), false));
    }

    #[test]
    fn a_slot_cancelled_meanwhile_is_not_published() {
        let (mut s, acc, slot) = store_with_slot();
        s.transition_slot(slot, pusher_core::slots::SlotState::Cancelled, None).unwrap();
        assert!(s.begin_publish(slot, acc, "SELF_ONLY", "", 1).is_err());
        assert!(s.latest_publish(slot).unwrap().is_none());
    }

    #[test]
    fn a_draft_in_the_inbox_does_not_block_another_draft_or_a_direct_post() {
        let (mut s, acc, slot) = store_with_slot();
        let draft = s.begin_publish_mode(slot, acc, "SELF_ONLY", "", "draft", 10).unwrap();
        s.set_publish(draft, "complete", None, None, false, 11).unwrap();
        let again = s.begin_publish_mode(slot, acc, "SELF_ONLY", "", "draft", 12).unwrap();
        s.set_publish(again, "complete", None, None, false, 13).unwrap();
        let direct = s.begin_publish(slot, acc, "SELF_ONLY", "cap", 14).unwrap();
        s.set_publish(direct, "complete", Some("v_pub~2"), None, false, 15).unwrap();
        assert!(s.begin_publish(slot, acc, "SELF_ONLY", "cap", 16).unwrap_err().contains("already published"), "a direct post is never repeated");
    }

    #[test]
    fn a_publish_id_survives_later_updates_and_interrupted_attempts_fail_but_processing_ones_resume() {
        let (mut s, acc, slot) = store_with_slot();
        let id = s.begin_publish(slot, acc, "SELF_ONLY", "", 1).unwrap();
        s.set_publish(id, "uploading", Some("v_pub~9"), None, false, 2).unwrap();
        s.set_publish(id, "processing", None, None, false, 3).unwrap();
        assert_eq!(s.get_publish(id).unwrap().unwrap().publish_id.as_deref(), Some("v_pub~9"), "a later update without an id keeps it");
        assert_eq!(s.processing_publishes().unwrap().len(), 1);
        assert_eq!(s.fail_interrupted_publishes(9).unwrap(), 0, "TikTok already has this file");
        // Cut while sending, with an id to ask about: the network decides, not a guess.
        s.set_publish(id, "uploading", None, None, false, 4).unwrap();
        assert_eq!(s.fail_interrupted_publishes(9).unwrap(), 0);
        assert_eq!(s.get_publish(id).unwrap().unwrap().status, "processing");
        s.set_publish(id, "failed", None, None, true, 10).unwrap();
        // Cut before anything was sent.
        let id = s.begin_publish(slot, acc, "SELF_ONLY", "", 11).unwrap();
        assert_eq!(s.fail_interrupted_publishes(12).unwrap(), 1);
        let p = s.get_publish(id).unwrap().unwrap();
        assert!(p.error.unwrap().contains("Nothing was posted") && p.retry && p.status == "failed");
        // Cut while sending, with nothing to ask about: said plainly, no retry offered.
        let id = s.begin_publish(slot, acc, "SELF_ONLY", "", 13).unwrap();
        s.set_publish(id, "uploading", None, None, false, 14).unwrap();
        assert_eq!(s.fail_interrupted_publishes(15).unwrap(), 1);
        let p = s.get_publish(id).unwrap().unwrap();
        assert!(p.error.unwrap().contains("Check the account before publishing it again") && !p.retry && p.status == "failed");
        assert_eq!(s.account_by_handle("@A").unwrap().unwrap().id, acc, "handles match ignoring case");
        assert!(s.account_by_handle("@zz").unwrap().is_none());
    }
}
