//! What the owner has already been told, so it is said once.

use super::Store;
use rusqlite::params;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS notices (
    key     TEXT PRIMARY KEY,
    told_at INTEGER NOT NULL
);
";

impl Store {
    /// Record a notice; true only when it was not recorded yet.
    pub fn record_notice(&self, key: &str, now: i64) -> rusqlite::Result<bool> {
        Ok(self.conn.execute("INSERT OR IGNORE INTO notices (key, told_at) VALUES (?1, ?2)", params![key, now])? == 1)
    }

    pub fn has_notice(&self, key: &str) -> rusqlite::Result<bool> {
        self.conn.query_row("SELECT EXISTS(SELECT 1 FROM notices WHERE key = ?1)", [key], |r| r.get(0))
    }

    /// The condition is over: the next time it happens it is told again.
    pub fn forget_notice(&self, key: &str) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM notices WHERE key = ?1", [key]).map(|_| ())
    }
}
