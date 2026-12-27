//! The switch that pauses automatic publishing, for every workspace.

use super::Store;
use rusqlite::OptionalExtension;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS automation_pause (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    since INTEGER NOT NULL
);
";

impl Store {
    /// Leave a database that is not open yet paused, as a restored copy must be.
    pub fn pause_copy(conn: &rusqlite::Connection, now: i64) -> rusqlite::Result<()> {
        conn.execute_batch(SCHEMA)?;
        conn.execute("INSERT OR IGNORE INTO automation_pause (id, since) VALUES (1, ?1)", [now]).map(|_| ())
    }

    /// When automatic publishing was paused, if it is.
    pub fn paused_since(&self) -> rusqlite::Result<Option<i64>> {
        self.conn.query_row("SELECT since FROM automation_pause", [], |r| r.get(0)).optional()
    }

    /// Pausing again keeps the first time.
    pub fn pause_automation(&self, now: i64) -> rusqlite::Result<()> {
        self.conn.execute("INSERT OR IGNORE INTO automation_pause (id, since) VALUES (1, ?1)", [now]).map(|_| ())
    }

    pub fn resume_automation(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM automation_pause", []).map(|_| ())
    }
}
