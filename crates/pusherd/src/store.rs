//! Durable job store (SQLite). The daemon's source of truth for render jobs.

use pusher_core::{
    JobState,
    render::{Quality, RenderJob},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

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
";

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
