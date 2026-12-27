//! Durable job store (SQLite). The daemon's source of truth for render jobs.

use pusher_core::{
    JobState,
    render::{Quality, RenderJob},
    slots::{NewSlot, Slot, SlotState},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

mod accounts;
mod ai;
mod automation;
mod campaigns;
mod experiments;
mod metrics;
mod notices;
mod plans;
mod publish;
mod workspaces;
pub use workspaces::{DEFAULT as DEFAULT_WORKSPACE, Owned, Workspace};
pub use accounts::Account;
pub use campaigns::{Campaign, Occurrence};
pub use experiments::{Arm, ExpPost, Experiment, NO_DRAFT as NO_DRAFT_FOR_EXPERIMENT};
pub use metrics::{ExportRow, MeasuredPost, Snapshot};
pub use publish::Publish;
pub use ai::{AiJob, BoardJob, Template, UsageEntry, Variant};

/// What `withdraw_slot` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withdrawn {
    Cancelled,
    Disarmed,
    Left,
}

pub struct Store {
    conn: Connection,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS jobs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    project_dir TEXT NOT NULL,
    output      TEXT NOT NULL,
    quality     TEXT NOT NULL,
    width       INTEGER NOT NULL,
    height      INTEGER NOT NULL,
    state       TEXT NOT NULL,
    error       TEXT,
    created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS jobs_state ON jobs(state, id);
-- Slots are added to an existing database; the jobs table above is untouched.
CREATE TABLE IF NOT EXISTS slots (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    account     TEXT NOT NULL,
    at          INTEGER NOT NULL,
    local_hour  INTEGER NOT NULL,
    title       TEXT NOT NULL,
    project_dir TEXT NOT NULL,
    output      TEXT NOT NULL,
    state       TEXT NOT NULL,
    reason      TEXT,
    job_id      INTEGER REFERENCES jobs(id),
    created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS slots_at ON slots(at, id);
";

/// Columns added to `slots` after the first release; existing databases gain
/// them in place. `auto_publish` is the owner's consent to post at the slot's
/// time (JSON, NULL = manual); `auto_tried_at` records that the automatic
/// attempt was made, so it happens once.
fn migrate_slots(conn: &Connection) -> rusqlite::Result<()> {
    let have: Vec<String> = conn.prepare("PRAGMA table_info(slots)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
    for (name, ty) in [("auto_publish", "TEXT"), ("auto_tried_at", "INTEGER"), ("auto_retries", "INTEGER NOT NULL DEFAULT 0")] {
        if !have.iter().any(|c| c == name) {
            conn.execute(&format!("ALTER TABLE slots ADD COLUMN {name} {ty}"), [])?;
        }
    }
    Ok(())
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        // WAL keeps committed state across a kill; FULL sync is cheap at this volume.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.execute_batch(SCHEMA)?;
        migrate_slots(&conn)?;
        conn.execute_batch(ai::SCHEMA)?;
        conn.execute_batch(plans::SCHEMA)?;
        conn.execute_batch(accounts::SCHEMA)?;
        accounts::migrate(&conn)?;
        conn.execute_batch(publish::SCHEMA)?;
        publish::migrate(&conn)?;
        conn.execute_batch(metrics::SCHEMA)?;
        ai::migrate(&conn)?;
        workspaces::migrate(&conn)?;
        conn.execute_batch(campaigns::SCHEMA)?;
        campaigns::migrate(&conn)?;
        conn.execute_batch(experiments::SCHEMA)?;
        conn.execute_batch(notices::SCHEMA)?;
        conn.execute_batch(automation::SCHEMA)?;
        Ok(Self { conn })
    }

    pub fn enqueue(&self, job: &RenderJob) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO jobs (project_dir, output, quality, width, height, state)
             VALUES (?1, ?2, ?3, ?4, ?5, 'queued')",
            params![
                job.project_dir.to_string_lossy(),
                job.output.to_string_lossy(),
                job.quality.as_cli_arg(),
                job.width,
                job.height
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Atomically takes the oldest queued job and marks it rendering.
    pub fn claim_next(&mut self) -> rusqlite::Result<Option<(i64, RenderJob)>> {
        let tx = self.conn.transaction()?;
        let row = tx
            .query_row(
                "SELECT id, project_dir, output, quality, width, height
                 FROM jobs WHERE state = 'queued' ORDER BY id LIMIT 1",
                [],
                |r| {
                    let quality: String = r.get(3)?;
                    Ok((
                        r.get::<_, i64>(0)?,
                        RenderJob {
                            project_dir: r.get::<_, String>(1)?.into(),
                            output: r.get::<_, String>(2)?.into(),
                            quality: Quality::parse(&quality).unwrap_or(Quality::Looks),
                            width: r.get(4)?,
                            height: r.get(5)?,
                        },
                    ))
                },
            )
            .optional()?;
        if let Some((id, _)) = &row {
            tx.execute(
                "UPDATE jobs SET state = 'rendering', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(row)
    }

    fn finish(&self, id: i64, state: JobState, error: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE jobs SET state = ?2, error = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = ?1",
            params![id, state.as_str(), error],
        )?;
        Ok(())
    }

    pub fn mark_ready(&self, id: i64) -> rusqlite::Result<()> {
        self.finish(id, JobState::Ready, None)
    }

    pub fn mark_failed(&self, id: i64, error: &str) -> rusqlite::Result<()> {
        self.finish(id, JobState::Failed, Some(error))
    }

    /// Jobs left `rendering` by a crash or kill go back to `queued`.
    pub fn recover_interrupted(&self) -> rusqlite::Result<usize> {
        self.conn.execute(
            "UPDATE jobs SET state = 'queued', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE state = 'rendering'",
            [],
        )
    }

    pub fn state(&self, id: i64) -> rusqlite::Result<Option<(JobState, Option<String>)>> {
        self.conn
            .query_row("SELECT state, error FROM jobs WHERE id = ?1", [id], |r| {
                let s: String = r.get(0)?;
                Ok((JobState::parse(&s).unwrap_or(JobState::Failed), r.get(1)?))
            })
            .optional()
    }

    // ---------------------------------------------------------------- slots --

    pub fn add_slot(&self, workspace: i64, slot: &NewSlot) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO slots (account, at, local_hour, title, project_dir, output, state, workspace_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'planned', ?7)",
            params![
                slot.account.trim(),
                slot.at,
                slot.local_hour,
                slot.title.trim(),
                slot.project_dir.to_string_lossy(),
                slot.output.to_string_lossy(),
                workspace
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn slot_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Slot> {
        let state: String = r.get(7)?;
        Ok(Slot {
            id: r.get(0)?,
            account: r.get(1)?,
            at: r.get(2)?,
            local_hour: r.get(3)?,
            title: r.get(4)?,
            project_dir: r.get::<_, String>(5)?.into(),
            output: r.get::<_, String>(6)?.into(),
            // An unreadable state must never look healthy.
            state: SlotState::parse(&state).unwrap_or(SlotState::Failed),
            reason: r.get(8)?,
            job_id: r.get(9)?,
        })
    }

    const SLOT_COLUMNS: &'static str = "id, account, at, local_hour, title, project_dir, output, state, reason, job_id";

    pub fn list_slots(&self) -> rusqlite::Result<Vec<Slot>> {
        let sql = format!("SELECT {} FROM slots ORDER BY at, id", Self::SLOT_COLUMNS);
        let mut stmt = self.conn.prepare(&sql)?;
        stmt.query_map([], Self::slot_from)?.collect()
    }

    /// The slots of one workspace. Rules and the scheduler use `list_slots`.
    pub fn list_slots_in(&self, workspace: i64) -> rusqlite::Result<Vec<Slot>> {
        let sql = format!("SELECT {} FROM slots WHERE workspace_id = ?1 ORDER BY at, id", Self::SLOT_COLUMNS);
        let mut stmt = self.conn.prepare(&sql)?;
        stmt.query_map([workspace], Self::slot_from)?.collect()
    }

    pub fn get_slot(&self, id: i64) -> rusqlite::Result<Option<Slot>> {
        let sql = format!("SELECT {} FROM slots WHERE id = ?1", Self::SLOT_COLUMNS);
        self.conn.query_row(&sql, [id], Self::slot_from).optional()
    }

    /// Move a slot along a legal edge only. Returns the reason it cannot, so the
    /// caller can show it; a stale request never corrupts the calendar.
    pub fn transition_slot(&self, id: i64, to: SlotState, reason: Option<&str>) -> Result<(), String> {
        let slot = self.get_slot(id).map_err(|e| e.to_string())?.ok_or("There is no such slot.")?;
        if !slot.state.can_move_to(to) {
            return Err(format!("A {} slot cannot become {}.", slot.state.as_str(), to.as_str()));
        }
        self.conn
            .execute("UPDATE slots SET state = ?2, reason = ?3 WHERE id = ?1 AND state = ?4", params![id, to.as_str(), reason, slot.state.as_str()])
            .map_err(|e| e.to_string())
            .and_then(|n| if n == 1 { Ok(()) } else { Err("The slot changed meanwhile; try again.".into()) })?;
        if matches!(to, SlotState::Missed | SlotState::Cancelled) {
            self.drop_queued_render(id).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Stop a post its campaign or experiment no longer wants. One not rendered yet is cancelled; a
    /// rendered one stays in the calendar but no longer goes out by itself. Anything further stays.
    pub fn withdraw_slot(&self, id: i64, reason: &str) -> Withdrawn {
        match self.get_slot(id).ok().flatten().map(|s| s.state) {
            Some(SlotState::Planned | SlotState::Creating) if self.transition_slot(id, SlotState::Cancelled, Some(reason)).is_ok() => Withdrawn::Cancelled,
            Some(SlotState::Ready) if self.slot_auto_publish(id).ok().flatten().is_some() && self.set_slot_auto_publish(id, None).is_ok() => Withdrawn::Disarmed,
            _ => Withdrawn::Left,
        }
    }

    /// A render still waiting for a slot that no longer wants it must not take the worker.
    fn drop_queued_render(&self, slot_id: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE jobs SET state = 'failed', error = 'Its post was cancelled, missed or moved before it rendered.', updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE state = 'queued' AND id = (SELECT job_id FROM slots WHERE id = ?1)",
            [slot_id],
        )?;
        Ok(())
    }

    /// Change when a slot goes out. Only a slot that has not been rendered or sent.
    pub fn reschedule_slot(&self, id: i64, at: i64, local_hour: u8) -> Result<(), String> {
        let slot = self.get_slot(id).map_err(|e| e.to_string())?.ok_or("There is no such slot.")?;
        if !matches!(slot.state, SlotState::Planned | SlotState::Missed | SlotState::Failed) {
            return Err(format!("A {} slot cannot be rescheduled.", slot.state.as_str()));
        }
        self.drop_queued_render(id).map_err(|e| e.to_string())?;
        // A missed or failed slot goes back to planned so the scheduler can pick it up.
        self.conn
            .execute(
                "UPDATE slots SET at = ?2, local_hour = ?3, state = 'planned', reason = NULL, job_id = NULL, auto_tried_at = NULL, auto_retries = 0 WHERE id = ?1",
                params![id, at, local_hour],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The consent to post this slot automatically, if the owner gave one.
    pub fn slot_auto_publish(&self, id: i64) -> rusqlite::Result<Option<serde_json::Value>> {
        let raw: Option<String> = self.conn.query_row("SELECT auto_publish FROM slots WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
        Ok(raw.and_then(|t| serde_json::from_str(&t).ok()))
    }

    /// Set or clear automatic publishing. Only while the slot has not gone out
    /// (planned or ready). Setting it again re-arms the single attempt.
    pub fn set_slot_auto_publish(&self, id: i64, auto: Option<&serde_json::Value>) -> Result<(), String> {
        let slot = self.get_slot(id).map_err(|e| e.to_string())?.ok_or("There is no such slot.")?;
        if !matches!(slot.state, SlotState::Planned | SlotState::Ready) {
            return Err(format!("Automatic publishing can only change while the slot is planned or ready; this one is {}.", slot.state.as_str()));
        }
        if auto.is_some_and(|a| crate::flow::post_mode(a) == crate::publish::PostMode::Draft) && self.slot_in_experiment(id).map_err(|e| e.to_string())? {
            return Err(experiments::NO_DRAFT.into());
        }
        let text = auto.map(|v| v.to_string());
        self.conn
            .execute("UPDATE slots SET auto_publish = ?2, auto_tried_at = NULL, auto_retries = 0 WHERE id = ?1", params![id, text])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Ready slots that carry consent and have not had their automatic attempt yet.
    pub fn auto_publish_due(&self) -> rusqlite::Result<Vec<(Slot, serde_json::Value)>> {
        let sql = format!("SELECT {}, auto_publish FROM slots WHERE state = 'ready' AND auto_publish IS NOT NULL AND auto_tried_at IS NULL ORDER BY at, id", Self::SLOT_COLUMNS);
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| Ok((Self::slot_from(r)?, r.get::<_, String>(10)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().filter_map(|(s, t)| serde_json::from_str(&t).ok().map(|v| (s, v))).collect())
    }

    /// Record that the automatic attempt was made (and why it could not start, if so).
    pub fn mark_auto_tried(&self, id: i64, now: i64, failure: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE slots SET auto_tried_at = ?2, reason = COALESCE(?3, reason) WHERE id = ?1", params![id, now, failure])?;
        Ok(())
    }

    /// Files that templates, variants and unfinished renders name.
    pub fn files_in_use(&self) -> rusqlite::Result<Vec<std::path::PathBuf>> {
        let mut out = Vec::new();
        for sql in ["SELECT media FROM templates", "SELECT json_extract(brief, '$.media') FROM variants"] {
            let mut stmt = self.conn.prepare(sql)?;
            for row in stmt.query_map([], |r| r.get::<_, Option<String>>(0))? {
                out.extend(row?.and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok()).unwrap_or_default().into_iter().map(Into::into));
            }
        }
        let mut stmt = self.conn.prepare("SELECT output FROM jobs WHERE state IN ('queued','rendering')")?;
        for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
            out.push(row?.into());
        }
        Ok(out)
    }

    /// `(retries already made, when the last automatic attempt was started)`; `None` before the first.
    pub fn auto_retry_state(&self, id: i64) -> rusqlite::Result<Option<(i64, i64)>> {
        self.conn
            .query_row("SELECT auto_retries, auto_tried_at FROM slots WHERE id = ?1 AND auto_tried_at IS NOT NULL", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
    }

    /// Counted before the retry starts, so a crash or a refused start can never repeat it for free.
    pub fn count_auto_retry(&self, id: i64, now: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE slots SET auto_retries = auto_retries + 1, auto_tried_at = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    /// Enqueue the slot's render and mark it `creating` in ONE transaction, so a
    /// crash in between can neither lose the job nor render the slot twice.
    pub fn start_slot_render(&mut self, id: i64) -> Result<i64, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let slot: Slot = {
            let sql = format!("SELECT {} FROM slots WHERE id = ?1", Self::SLOT_COLUMNS);
            tx.query_row(&sql, [id], Self::slot_from).optional().map_err(|e| e.to_string())?.ok_or("There is no such slot.")?
        };
        if !slot.state.can_move_to(SlotState::Creating) {
            return Err(format!("A {} slot cannot start rendering.", slot.state.as_str()));
        }
        tx.execute(
            "INSERT INTO jobs (project_dir, output, quality, width, height, state) VALUES (?1, ?2, 'looks', 1080, 1920, 'queued')",
            params![slot.project_dir.to_string_lossy(), slot.output.to_string_lossy()],
        )
        .map_err(|e| e.to_string())?;
        let job = tx.last_insert_rowid();
        tx.execute("UPDATE slots SET state = 'creating', reason = NULL, job_id = ?2 WHERE id = ?1", params![id, job])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pusher_core::render::Quality;

    fn job(name: &str) -> RenderJob {
        RenderJob {
            project_dir: format!("/p/{name}").into(),
            output: format!("/o/{name}.mp4").into(),
            quality: Quality::Looks,
            width: 1080,
            height: 1920,
        }
    }

    #[test]
    fn claim_returns_the_job_and_marks_it_rendering() {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.enqueue(&job("a")).unwrap();
        assert_eq!(s.state(id).unwrap().unwrap().0, JobState::Queued);
        let (cid, j) = s.claim_next().unwrap().unwrap();
        assert_eq!((cid, j), (id, job("a")));
        assert_eq!(s.state(id).unwrap().unwrap().0, JobState::Rendering);
        assert!(s.claim_next().unwrap().is_none());
    }

    #[test]
    fn jobs_are_claimed_oldest_first() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.enqueue(&job("a")).unwrap();
        let b = s.enqueue(&job("b")).unwrap();
        assert_eq!(s.claim_next().unwrap().unwrap().0, a);
        assert_eq!(s.claim_next().unwrap().unwrap().0, b);
    }

    #[test]
    fn ready_and_failed_are_terminal_and_never_reclaimed() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.enqueue(&job("a")).unwrap();
        let b = s.enqueue(&job("b")).unwrap();
        s.claim_next().unwrap();
        s.claim_next().unwrap();
        s.mark_ready(a).unwrap();
        s.mark_failed(b, "boom").unwrap();
        assert_eq!(s.state(a).unwrap().unwrap(), (JobState::Ready, None));
        assert_eq!(s.state(b).unwrap().unwrap(), (JobState::Failed, Some("boom".into())));
        assert_eq!(s.recover_interrupted().unwrap(), 0);
        assert!(s.claim_next().unwrap().is_none());
    }

    #[test]
    fn interrupted_rendering_job_survives_restart_and_is_requeued() {
        let path = std::env::temp_dir().join(format!("pusher-store-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let id = {
            let mut s = Store::open(&path).unwrap();
            let id = s.enqueue(&job("a")).unwrap();
            s.claim_next().unwrap(); // daemon "dies" while rendering
            id
        };
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.state(id).unwrap().unwrap().0, JobState::Rendering);
        assert_eq!(s.recover_interrupted().unwrap(), 1);
        assert_eq!(s.state(id).unwrap().unwrap().0, JobState::Queued);
        assert_eq!(s.claim_next().unwrap().unwrap().1, job("a"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unknown_job_has_no_state() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.state(42).unwrap().is_none());
    }
}
