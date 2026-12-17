//! Plans the Planner proposed in chat: one row per `chat.plan` job.

use super::Store;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS plans (
    job_id     INTEGER PRIMARY KEY REFERENCES ai_jobs(id),
    reply      TEXT NOT NULL,
    proposals  TEXT NOT NULL,
    time_zone  TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    pub job_id: i64,
    pub reply: String,
    /// A JSON array; see `flow::plan` for the shape of each item.
    pub proposals: Value,
    pub time_zone: String,
    pub created_at: i64,
}

impl Store {
    pub fn save_plan(
        &self,
        job_id: i64,
        reply: &str,
        proposals: &Value,
        time_zone: &str,
        now: i64,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO plans (job_id, reply, proposals, time_zone, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![job_id, reply, proposals.to_string(), time_zone, now],
        )?;
        Ok(())
    }

    pub fn get_plan(&self, job_id: i64) -> rusqlite::Result<Option<Plan>> {
        self.conn
            .query_row("SELECT job_id, reply, proposals, time_zone, created_at FROM plans WHERE job_id = ?1", [job_id], |r| {
                let text: String = r.get(2)?;
                Ok(Plan { job_id: r.get(0)?, reply: r.get(1)?, proposals: serde_json::from_str(&text).unwrap_or(Value::Array(vec![])), time_zone: r.get(3)?, created_at: r.get(4)? })
            })
            .optional()
    }

    pub fn set_plan_proposals(&self, job_id: i64, proposals: &Value) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE plans SET proposals = ?2 WHERE job_id = ?1",
            params![job_id, proposals.to_string()],
        )?;
        Ok(())
    }
}
