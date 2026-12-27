//! What TikTok says about the posts: the ids of each publish (and whether the
//! post is public), a video's numbers over time, and an account's growth.
//! Snapshots are only ever appended.

use super::Store;
use rusqlite::{OptionalExtension, params};

/// The longest error text kept per account.
const ERROR_MAX_CHARS: usize = 300;

pub(super) const SCHEMA: &str = "
-- One row per completed publish whose post ids are being looked for.
-- visibility: pending (not public yet), public (ids known), private (never became public).
CREATE TABLE IF NOT EXISTS post_tracking (
    publish_id    INTEGER PRIMARY KEY REFERENCES publishes(id),
    visibility    TEXT NOT NULL,
    started_at    INTEGER NOT NULL,
    checks        INTEGER NOT NULL DEFAULT 0,
    next_check_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS post_tracking_due ON post_tracking(visibility, next_check_at);
CREATE TABLE IF NOT EXISTS post_ids (
    post_id    INTEGER PRIMARY KEY,
    publish_id INTEGER NOT NULL REFERENCES publishes(id),
    found_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS post_ids_publish ON post_ids(publish_id);
CREATE TABLE IF NOT EXISTS video_snapshots (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    post_id  INTEGER NOT NULL,
    at       INTEGER NOT NULL,
    views    INTEGER NOT NULL,
    likes    INTEGER NOT NULL,
    comments INTEGER NOT NULL,
    shares   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS video_snapshots_post ON video_snapshots(post_id, at);
CREATE TABLE IF NOT EXISTS account_snapshots (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL,
    at         INTEGER NOT NULL,
    followers  INTEGER,
    likes      INTEGER,
    videos     INTEGER
);
CREATE INDEX IF NOT EXISTS account_snapshots_account ON account_snapshots(account_id, at);
-- The last metrics refresh per account: when it worked, why it did not, when to try again.
CREATE TABLE IF NOT EXISTS metrics_accounts (
    account_id INTEGER PRIMARY KEY,
    last_ok_at INTEGER,
    error      TEXT,
    error_at   INTEGER,
    retry_at   INTEGER NOT NULL DEFAULT 0
);
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub post_id: i64,
    pub at: i64,
    pub views: i64,
    pub likes: i64,
    pub comments: i64,
    pub shares: i64,
}

/// A completed publish still waiting for TikTok to give its post ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPost {
    pub publish_id: i64,
    pub account_id: i64,
    /// TikTok's own id of the publish, for the status question.
    pub tiktok_publish_id: String,
    pub started_at: i64,
    pub checks: i64,
}

/// A public post and when it was last measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedPost {
    pub post_id: i64,
    pub account_id: i64,
    pub started_at: i64,
    pub last_snapshot_at: Option<i64>,
}

/// A measured post with where it came from (for the overview).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasuredPost {
    pub account: String,
    /// The account the post was published by (a handle may exist on several networks).
    pub account_id: i64,
    pub local_hour: i64,
    pub variant: Option<(i64, String)>,
    pub template: Option<(i64, String)>,
    pub latest: Snapshot,
}

/// A public post with its views at 24 h (for learning what worked).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayPost {
    pub account: String,
    pub local_hour: i64,
    pub variant: Option<(i64, String)>,
    pub views: i64,
}

/// One line of the metrics export: a post (or a slot published by hand) with its latest numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRow {
    pub slot_id: i64,
    pub account: String,
    pub network: Option<String>,
    pub title: String,
    pub template: Option<String>,
    pub variant: Option<String>,
    pub scheduled_at: i64,
    pub published_at: Option<i64>,
    pub privacy: Option<String>,
    pub visibility: Option<String>,
    pub post_id: Option<String>,
    pub measured_at: Option<i64>,
    pub views: Option<i64>,
    pub likes: Option<i64>,
    pub comments: Option<i64>,
    pub shares: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSnapshot {
    pub at: i64,
    pub followers: Option<i64>,
    pub likes: Option<i64>,
    pub videos: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsState {
    pub last_ok_at: Option<i64>,
    pub error: Option<String>,
    pub error_at: Option<i64>,
    pub retry_at: i64,
}

fn snapshot_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Snapshot> {
    Ok(Snapshot { post_id: r.get(0)?, at: r.get(1)?, views: r.get(2)?, likes: r.get(3)?, comments: r.get(4)?, shares: r.get(5)? })
}

impl Store {
    /// A publish just completed: start looking for its post ids. Ids that came
    /// with the completion are stored at once. Starting twice changes nothing.
    pub fn begin_post_tracking(&self, publish_id: i64, now: i64, first_check_at: i64, ids: &[i64]) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO post_tracking (publish_id, visibility, started_at, checks, next_check_at) VALUES (?1, 'pending', ?2, 0, ?3)",
            params![publish_id, now, first_check_at],
        )?;
        self.record_post_ids(publish_id, ids, now)
    }

    /// Store post ids (never twice); a publish with ids is public.
    pub fn record_post_ids(&self, publish_id: i64, ids: &[i64], now: i64) -> rusqlite::Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        for id in ids {
            self.conn.execute("INSERT OR IGNORE INTO post_ids (post_id, publish_id, found_at) VALUES (?1, ?2, ?3)", params![id, publish_id, now])?;
        }
        self.conn.execute("UPDATE post_tracking SET visibility = 'public' WHERE publish_id = ?1", [publish_id])?;
        Ok(())
    }

    /// Tracked publishes still without ids whose next question is due.
    pub fn pending_posts_due(&self, now: i64) -> rusqlite::Result<Vec<PendingPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.publish_id, p.account_id, COALESCE(p.publish_id, ''), t.started_at, t.checks FROM post_tracking t JOIN publishes p ON p.id = t.publish_id
             WHERE t.visibility = 'pending' AND t.next_check_at <= ?1 ORDER BY t.next_check_at, t.publish_id",
        )?;
        stmt.query_map([now], |r| Ok(PendingPost { publish_id: r.get(0)?, account_id: r.get(1)?, tiktok_publish_id: r.get(2)?, started_at: r.get(3)?, checks: r.get(4)? }))?.collect()
    }

    /// One more question asked without ids: it counts and the next one is scheduled.
    pub fn post_check_done(&self, publish_id: i64, next_check_at: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE post_tracking SET checks = checks + 1, next_check_at = ?2 WHERE publish_id = ?1 AND visibility = 'pending'", params![publish_id, next_check_at])?;
        Ok(())
    }

    /// The post never became public: no per-video numbers, and not an error.
    pub fn mark_post_private(&self, publish_id: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE post_tracking SET visibility = 'private' WHERE publish_id = ?1 AND visibility = 'pending'", [publish_id])?;
        Ok(())
    }

    /// `(visibility, post ids)` of a slot's completed publish, or `None` when it has none.
    pub fn slot_posts(&self, slot_id: i64) -> rusqlite::Result<Option<(String, Vec<i64>)>> {
        let row: Option<(i64, String)> = self
            .conn
            .query_row("SELECT t.publish_id, t.visibility FROM post_tracking t JOIN publishes p ON p.id = t.publish_id WHERE p.slot_id = ?1 ORDER BY t.publish_id DESC LIMIT 1", [slot_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((publish, visibility)) = row else { return Ok(None) };
        let mut stmt = self.conn.prepare("SELECT post_id FROM post_ids WHERE publish_id = ?1 ORDER BY post_id")?;
        let ids = stmt.query_map([publish], |r| r.get(0))?.collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(Some((visibility, ids)))
    }

    /// Public posts of linked accounts with when each was last measured.
    pub fn public_posts(&self) -> rusqlite::Result<Vec<TrackedPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT i.post_id, p.account_id, t.started_at, (SELECT MAX(at) FROM video_snapshots v WHERE v.post_id = i.post_id)
             FROM post_ids i JOIN publishes p ON p.id = i.publish_id JOIN post_tracking t ON t.publish_id = i.publish_id
             WHERE t.visibility = 'public' ORDER BY p.account_id, i.post_id",
        )?;
        stmt.query_map([], |r| Ok(TrackedPost { post_id: r.get(0)?, account_id: r.get(1)?, started_at: r.get(2)?, last_snapshot_at: r.get(3)? }))?.collect()
    }

    /// Append a snapshot; an earlier one is never changed.
    pub fn add_video_snapshot(&self, post_id: i64, at: i64, views: i64, likes: i64, comments: i64, shares: i64) -> rusqlite::Result<()> {
        self.conn.execute("INSERT INTO video_snapshots (post_id, at, views, likes, comments, shares) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![post_id, at, views, likes, comments, shares])?;
        Ok(())
    }

    /// Every snapshot of the posts of a slot, oldest first.
    pub fn slot_snapshots(&self, slot_id: i64) -> rusqlite::Result<Vec<Snapshot>> {
        let mut stmt = self.conn.prepare(
            "SELECT v.post_id, v.at, v.views, v.likes, v.comments, v.shares FROM video_snapshots v JOIN post_ids i ON i.post_id = v.post_id JOIN publishes p ON p.id = i.publish_id
             WHERE p.slot_id = ?1 ORDER BY v.at, v.id",
        )?;
        stmt.query_map([slot_id], snapshot_from)?.collect()
    }

    /// The latest numbers of a slot's post(s); several posts of one publish are summed.
    pub fn slot_metrics(&self, slot_id: i64) -> rusqlite::Result<Option<Snapshot>> {
        let mut latest: std::collections::BTreeMap<i64, Snapshot> = Default::default();
        for s in self.slot_snapshots(slot_id)? {
            latest.insert(s.post_id, s); // oldest first, so the last one wins
        }
        let Some(first) = latest.values().next().cloned() else { return Ok(None) };
        Ok(Some(latest.values().skip(1).fold(first, |a, s| Snapshot { post_id: a.post_id, at: a.at.max(s.at), views: a.views + s.views, likes: a.likes + s.likes, comments: a.comments + s.comments, shares: a.shares + s.shares })))
    }

    /// Every post of a workspace: one row per post id of a completed publish (one with none yet
    /// still has its row), and one per slot the owner marked as published.
    pub fn export_rows(&self, workspace: i64) -> rusqlite::Result<Vec<ExportRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.account,
                    COALESCE(a.network, (SELECT MIN(network) FROM accounts WHERE handle = s.account GROUP BY handle HAVING COUNT(*) = 1)),
                    s.title, t.name, v.title, s.at, COALESCE(pt.started_at, p.updated_at), p.privacy,
                    CASE WHEN p.id IS NOT NULL THEN COALESCE(pt.visibility, 'untracked') END,
                    i.post_id, m.at, m.views, m.likes, m.comments, m.shares
             FROM slots s
             LEFT JOIN publishes p ON p.slot_id = s.id AND p.status = 'complete' AND (p.mode = 'direct' OR EXISTS (SELECT 1 FROM post_tracking x WHERE x.publish_id = p.id))
             LEFT JOIN post_tracking pt ON pt.publish_id = p.id
             LEFT JOIN post_ids i ON i.publish_id = p.id
             LEFT JOIN accounts a ON a.id = COALESCE(p.account_id, s.account_id)
             LEFT JOIN variants v ON v.slot_id = s.id
             LEFT JOIN templates t ON t.id = v.template_id
             LEFT JOIN video_snapshots m ON m.id = (SELECT id FROM video_snapshots WHERE post_id = i.post_id ORDER BY at DESC, id DESC LIMIT 1)
             WHERE s.workspace_id = ?1 AND (p.id IS NOT NULL OR s.state = 'published')
             ORDER BY s.at, s.id, p.id, i.post_id",
        )?;
        stmt.query_map([workspace], |r| {
            // A negative key stands for another network's own id.
            let post_id = r.get::<_, Option<i64>>(10)?.map(|key| if key < 0 { self.post_external(key).unwrap_or_default() } else { key.to_string() });
            Ok(ExportRow {
                slot_id: r.get(0)?, account: r.get(1)?, network: r.get(2)?, title: r.get(3)?, template: r.get(4)?, variant: r.get(5)?,
                scheduled_at: r.get(6)?, published_at: r.get(7)?, privacy: r.get(8)?, visibility: r.get(9)?, post_id,
                measured_at: r.get(11)?, views: r.get(12)?, likes: r.get(13)?, comments: r.get(14)?, shares: r.get(15)?,
            })
        })?
        .collect()
    }

    /// The measured public posts of one workspace published at or after `since`.
    pub fn measured_posts(&self, workspace: i64, since: i64) -> rusqlite::Result<Vec<MeasuredPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.account, p.account_id, s.local_hour, v.id, v.title, t.id, t.name, i.post_id, m.at, m.views, m.likes, m.comments, m.shares
             FROM post_ids i
             JOIN publishes p ON p.id = i.publish_id
             JOIN post_tracking pt ON pt.publish_id = p.id
             JOIN slots s ON s.id = p.slot_id
             LEFT JOIN variants v ON v.slot_id = s.id
             LEFT JOIN templates t ON t.id = v.template_id
             JOIN video_snapshots m ON m.id = (SELECT id FROM video_snapshots WHERE post_id = i.post_id ORDER BY at DESC, id DESC LIMIT 1)
             WHERE s.workspace_id = ?1 AND pt.started_at >= ?2 ORDER BY i.post_id",
        )?;
        stmt.query_map(params![workspace, since], |r| {
            let pair = |a: Option<i64>, b: Option<String>| a.zip(b);
            Ok(MeasuredPost {
                account: r.get(0)?,
                account_id: r.get(1)?,
                local_hour: r.get(2)?,
                variant: pair(r.get(3)?, r.get(4)?),
                template: pair(r.get(5)?, r.get(6)?),
                latest: Snapshot { post_id: r.get(7)?, at: r.get(8)?, views: r.get(9)?, likes: r.get(10)?, comments: r.get(11)?, shares: r.get(12)? },
            })
        })?
        .collect()
    }

    /// The public posts of one workspace with their views at 24 h: the snapshot nearest to and at or
    /// after 24 h past the publish completing. A post without one yet is left out.
    pub fn day_posts(&self, workspace: i64) -> rusqlite::Result<Vec<DayPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.account, s.local_hour, v.id, v.title, m.views
             FROM post_ids i
             JOIN publishes p ON p.id = i.publish_id
             JOIN post_tracking pt ON pt.publish_id = p.id
             JOIN slots s ON s.id = p.slot_id
             LEFT JOIN variants v ON v.slot_id = s.id
             JOIN video_snapshots m ON m.id = (SELECT id FROM video_snapshots WHERE post_id = i.post_id AND at >= pt.started_at + 86400 ORDER BY at, id LIMIT 1)
             WHERE s.workspace_id = ?1 AND pt.visibility = 'public' ORDER BY i.post_id",
        )?;
        stmt.query_map([workspace], |r| Ok(DayPost { account: r.get(0)?, local_hour: r.get(1)?, variant: r.get::<_, Option<i64>>(2)?.zip(r.get::<_, Option<String>>(3)?), views: r.get(4)? }))?.collect()
    }

    /// The numbers of a slot's public post(s) at 24 h, by the rule of `day_posts` (the snapshot nearest to and
    /// at or after 24 h past the publish completing), added up when one publish has several posts. `None`
    /// when the post is not public or any of its posts has no such snapshot yet.
    pub fn slot_day_numbers(&self, slot_id: i64) -> rusqlite::Result<Option<Snapshot>> {
        let mut stmt = self.conn.prepare(
            "SELECT i.post_id, m.at, m.views, m.likes, m.comments, m.shares
             FROM post_ids i
             JOIN publishes p ON p.id = i.publish_id
             JOIN post_tracking pt ON pt.publish_id = p.id AND pt.visibility = 'public'
             LEFT JOIN video_snapshots m ON m.id = (SELECT id FROM video_snapshots WHERE post_id = i.post_id AND at >= pt.started_at + 86400 ORDER BY at, id LIMIT 1)
             WHERE p.slot_id = ?1 AND p.id = (SELECT MAX(id) FROM publishes WHERE slot_id = ?1 AND id IN (SELECT publish_id FROM post_tracking))
             ORDER BY i.post_id",
        )?;
        let rows: Vec<Option<Snapshot>> = stmt
            .query_map([slot_id], |r| {
                Ok(r.get::<_, Option<i64>>(1)?.map(|at| Snapshot { post_id: r.get(0).unwrap_or(0), at, views: r.get(2).unwrap_or(0), likes: r.get(3).unwrap_or(0), comments: r.get(4).unwrap_or(0), shares: r.get(5).unwrap_or(0) }))
            })?
            .collect::<rusqlite::Result<_>>()?;
        if rows.is_empty() || rows.iter().any(Option::is_none) {
            return Ok(None);
        }
        let mut all = rows.into_iter().flatten();
        let first = all.next().expect("not empty");
        Ok(Some(all.fold(first, |a, s| Snapshot { post_id: a.post_id, at: a.at.max(s.at), views: a.views + s.views, likes: a.likes + s.likes, comments: a.comments + s.comments, shares: a.shares + s.shares })))
    }

    /// Append the account's numbers. A profile with none of them (no stats permission) adds nothing.
    pub fn add_account_snapshot(&self, account_id: i64, at: i64, p: &pusher_core::tiktok::Profile) -> rusqlite::Result<bool> {
        if p.followers.is_none() && p.likes.is_none() && p.videos.is_none() {
            return Ok(false);
        }
        self.conn.execute("INSERT INTO account_snapshots (account_id, at, followers, likes, videos) VALUES (?1, ?2, ?3, ?4, ?5)", params![account_id, at, p.followers, p.likes, p.videos])?;
        Ok(true)
    }

    /// An account's snapshots at or after `since`, oldest first.
    pub fn account_snapshots(&self, account_id: i64, since: i64) -> rusqlite::Result<Vec<AccountSnapshot>> {
        let mut stmt = self.conn.prepare("SELECT at, followers, likes, videos FROM account_snapshots WHERE account_id = ?1 AND at >= ?2 ORDER BY at, id")?;
        stmt.query_map(params![account_id, since], |r| Ok(AccountSnapshot { at: r.get(0)?, followers: r.get(1)?, likes: r.get(2)?, videos: r.get(3)? }))?.collect()
    }

    pub fn metrics_state(&self, account_id: i64) -> rusqlite::Result<Option<MetricsState>> {
        self.conn
            .query_row("SELECT last_ok_at, error, error_at, retry_at FROM metrics_accounts WHERE account_id = ?1", [account_id], |r| {
                Ok(MetricsState { last_ok_at: r.get(0)?, error: r.get(1)?, error_at: r.get(2)?, retry_at: r.get(3)? })
            })
            .optional()
    }

    /// A refresh worked: forget the error.
    pub fn metrics_ok(&self, account_id: i64, now: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO metrics_accounts (account_id, last_ok_at, error, error_at, retry_at) VALUES (?1, ?2, NULL, NULL, 0)
             ON CONFLICT(account_id) DO UPDATE SET last_ok_at = ?2, error = NULL, error_at = NULL, retry_at = 0",
            params![account_id, now],
        )?;
        Ok(())
    }

    /// Something asked of TikTok for this account worked: forget the error, keep the rest.
    pub fn metrics_clear_error(&self, account_id: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE metrics_accounts SET error = NULL, error_at = NULL WHERE account_id = ?1", [account_id])?;
        Ok(())
    }

    /// Whether the slot has a completed post (tracked for post ids or not). A draft that only reached
    /// the owner's inbox is not a post; one TikTok completed is tracked like any other.
    pub fn slot_has_completed_publish(&self, slot_id: i64) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM publishes p WHERE p.slot_id = ?1 AND p.status = 'complete' AND (p.mode = 'direct' OR EXISTS (SELECT 1 FROM post_tracking t WHERE t.publish_id = p.id)))",
            [slot_id],
            |r| r.get(0),
        )
    }

    /// A refresh failed: keep why (at most 300 characters), and when it may be tried again.
    pub fn metrics_failed(&self, account_id: i64, now: i64, error: &str, retry_at: i64) -> rusqlite::Result<()> {
        let error: String = error.chars().take(ERROR_MAX_CHARS).collect();
        self.conn.execute(
            "INSERT INTO metrics_accounts (account_id, error, error_at, retry_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account_id) DO UPDATE SET error = ?2, error_at = ?3, retry_at = ?4",
            params![account_id, error, now, retry_at],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DEFAULT_WORKSPACE;
    use pusher_core::slots::NewSlot;
    use pusher_core::tiktok::Profile;

    fn posted(s: &mut Store, handle: &str, hour: u8, t0: i64) -> (i64, i64) {
        let acc = s.account_by_handle(handle).unwrap().map_or_else(|| s.add_account(handle, "", 0, 1).unwrap(), |a| a.id);
        let slot = s.add_slot(DEFAULT_WORKSPACE, &NewSlot { account: handle.into(), at: t0, local_hour: hour, title: "t".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap();
        let publish = s.begin_publish(slot, acc, "SELF_ONLY", "", t0).unwrap();
        s.set_publish(publish, "complete", Some("v_pub~1"), None, false, t0).unwrap();
        (slot, publish)
    }

    // S2
    #[test]
    fn post_ids_are_stored_once_per_post_and_the_visibility_follows() {
        let mut s = Store::open_in_memory().unwrap();
        let (slot, publish) = posted(&mut s, "@a", 9, 100);
        assert_eq!(s.slot_posts(slot).unwrap(), None, "no tracking before the publish completes");
        s.begin_post_tracking(publish, 100, 160, &[]).unwrap();
        assert_eq!(s.slot_posts(slot).unwrap(), Some(("pending".into(), vec![])));
        s.begin_post_tracking(publish, 999, 999, &[]).unwrap();
        assert_eq!(s.pending_posts_due(160).unwrap().iter().map(|p| (p.started_at, p.checks)).collect::<Vec<_>>(), [(100, 0)], "starting twice changes nothing");
        assert!(s.pending_posts_due(159).unwrap().is_empty());
        s.post_check_done(publish, 460).unwrap();
        assert_eq!(s.pending_posts_due(460).unwrap()[0].checks, 1);
        s.record_post_ids(publish, &[7, 8], 500).unwrap();
        s.record_post_ids(publish, &[8, 9], 600).unwrap();
        assert_eq!(s.slot_posts(slot).unwrap(), Some(("public".into(), vec![7, 8, 9])), "a post id is never stored twice");
        assert!(s.pending_posts_due(i64::MAX).unwrap().is_empty());
        s.mark_post_private(publish).unwrap();
        assert_eq!(s.slot_posts(slot).unwrap().unwrap().0, "public", "a public post is never marked private");
    }

    // S3
    #[test]
    fn video_snapshots_are_appended_never_overwritten_and_a_slot_with_several_posts_adds_their_latest() {
        let mut s = Store::open_in_memory().unwrap();
        let (slot, publish) = posted(&mut s, "@a", 9, 100);
        s.begin_post_tracking(publish, 100, 160, &[1, 2]).unwrap();
        assert_eq!(s.slot_metrics(slot).unwrap(), None, "nothing measured yet");
        s.add_video_snapshot(1, 200, 10, 1, 0, 0).unwrap();
        s.add_video_snapshot(2, 200, 5, 1, 1, 0).unwrap();
        s.add_video_snapshot(1, 300, 40, 4, 2, 1).unwrap();
        let all = s.slot_snapshots(slot).unwrap();
        assert_eq!(all.iter().map(|x| (x.post_id, x.at, x.views)).collect::<Vec<_>>(), [(1, 200, 10), (2, 200, 5), (1, 300, 40)]);
        assert_eq!(s.slot_metrics(slot).unwrap(), Some(Snapshot { post_id: 1, at: 300, views: 45, likes: 5, comments: 3, shares: 1 }));
        let tracked = s.public_posts().unwrap();
        assert_eq!(tracked.iter().map(|p| (p.post_id, p.last_snapshot_at)).collect::<Vec<_>>(), [(1, Some(300)), (2, Some(200))]);
    }

    // S5
    #[test]
    fn account_snapshots_are_appended_and_a_profile_without_numbers_adds_none() {
        let s = Store::open_in_memory().unwrap();
        let p = |f, l, v| Profile { followers: f, likes: l, videos: v, ..Default::default() };
        assert!(s.add_account_snapshot(1, 100, &p(Some(10), None, Some(2))).unwrap());
        assert!(s.add_account_snapshot(1, 200, &p(Some(15), Some(3), Some(2))).unwrap());
        assert!(!s.add_account_snapshot(1, 300, &p(None, None, None)).unwrap(), "no stats permission: nothing to record");
        assert!(s.add_account_snapshot(2, 150, &p(Some(1), None, None)).unwrap());
        let rows = s.account_snapshots(1, 0).unwrap();
        assert_eq!(rows, [AccountSnapshot { at: 100, followers: Some(10), likes: None, videos: Some(2) }, AccountSnapshot { at: 200, followers: Some(15), likes: Some(3), videos: Some(2) }]);
        assert_eq!(s.account_snapshots(1, 101).unwrap().len(), 1, "since filters");
    }

    #[test]
    fn the_tables_are_created_in_place_and_opening_again_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("pusher-metrics-store-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pusher.db");
        {
            let mut s = Store::open(&path).unwrap();
            let (slot, publish) = posted(&mut s, "@a", 9, 100);
            s.begin_post_tracking(publish, 100, 160, &[5]).unwrap();
            s.add_video_snapshot(5, 200, 1, 2, 3, 4).unwrap();
            s.add_account_snapshot(1, 200, &Profile { followers: Some(9), ..Default::default() }).unwrap();
            s.metrics_failed(1, 300, "boom", 400).unwrap();
            assert_eq!(slot, 1);
        }
        let s = Store::open(&path).unwrap();
        let again = Store::open(&path).unwrap();
        assert_eq!(s.slot_snapshots(1).unwrap(), again.slot_snapshots(1).unwrap());
        assert_eq!(again.slot_snapshots(1).unwrap(), [Snapshot { post_id: 5, at: 200, views: 1, likes: 2, comments: 3, shares: 4 }]);
        assert_eq!(again.slot_posts(1).unwrap(), Some(("public".into(), vec![5])));
        assert_eq!(again.account_snapshots(1, 0).unwrap().len(), 1);
        assert_eq!(again.metrics_state(1).unwrap(), Some(MetricsState { last_ok_at: None, error: Some("boom".into()), error_at: Some(300), retry_at: 400 }));
        drop((s, again));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // S3
    #[test]
    fn the_refresh_state_of_an_account_keeps_the_last_error_until_a_refresh_works() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.metrics_state(1).unwrap(), None);
        s.metrics_failed(1, 10, "no", 20).unwrap();
        s.metrics_failed(1, 30, "still no", 40).unwrap();
        assert_eq!(s.metrics_state(1).unwrap(), Some(MetricsState { last_ok_at: None, error: Some("still no".into()), error_at: Some(30), retry_at: 40 }));
        s.metrics_ok(1, 50).unwrap();
        assert_eq!(s.metrics_state(1).unwrap(), Some(MetricsState { last_ok_at: Some(50), error: None, error_at: None, retry_at: 0 }));
    }

    // S3 (L7)
    #[test]
    fn the_stored_error_is_cut_to_300_characters_on_a_char_boundary() {
        let s = Store::open_in_memory().unwrap();
        s.metrics_failed(1, 10, &"é".repeat(1000), 20).unwrap();
        assert_eq!(s.metrics_state(1).unwrap().unwrap().error, Some("é".repeat(300)));
        s.metrics_failed(1, 11, "short", 21).unwrap();
        assert_eq!(s.metrics_state(1).unwrap().unwrap().error.as_deref(), Some("short"));
    }
}
