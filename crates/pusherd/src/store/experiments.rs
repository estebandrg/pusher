//! Experiments: a controlled comparison of two to four groups (arms) of
//! variants, and the posts the daemon scheduled for it. The numbers themselves
//! stay where metrics keep them; this only remembers which slot belongs to
//! which arm.

use super::Store;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS experiments (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id INTEGER NOT NULL,
    name         TEXT NOT NULL,
    arms         TEXT NOT NULL,
    accounts     TEXT NOT NULL,
    times        TEXT NOT NULL,
    starts_on    TEXT NOT NULL,
    time_zone    TEXT NOT NULL,
    metric       TEXT NOT NULL,
    auto_publish TEXT,
    created_at   INTEGER NOT NULL,
    cancelled_at INTEGER,
    promote_jobs TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS experiments_workspace ON experiments(workspace_id, id);
CREATE TABLE IF NOT EXISTS experiment_posts (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    experiment_id INTEGER NOT NULL REFERENCES experiments(id),
    arm           INTEGER NOT NULL,
    variant_id    INTEGER NOT NULL,
    account_id    INTEGER NOT NULL,
    local_date    TEXT NOT NULL,
    local_time    TEXT NOT NULL,
    slot_id       INTEGER NOT NULL,
    UNIQUE(experiment_id, account_id, local_date, local_time)
);
CREATE INDEX IF NOT EXISTS experiment_posts_experiment ON experiment_posts(experiment_id, local_date, local_time);
";

#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub label: String,
    pub variant_ids: Vec<i64>,
}

/// Why an experiment's post is never sent as a draft.
pub const NO_DRAFT: &str = "Experiment posts must be published directly so they can be measured.";

/// An experiment as stored. Lists are kept as JSON text in the table.
#[derive(Debug, Clone, PartialEq)]
pub struct Experiment {
    pub id: i64,
    pub workspace: i64,
    pub name: String,
    pub arms: Vec<Arm>,
    pub accounts: Vec<i64>,
    /// Local `HH:MM`, ascending.
    pub times: Vec<String>,
    pub starts_on: String,
    pub time_zone: String,
    /// `views` or `engagement`.
    pub metric: String,
    pub auto_publish: Option<Value>,
    pub created_at: i64,
    pub cancelled_at: Option<i64>,
    pub promote_jobs: Vec<i64>,
}

/// One scheduled post of an experiment.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpPost {
    pub id: i64,
    pub experiment_id: i64,
    pub arm: i64,
    pub variant_id: i64,
    pub account_id: i64,
    pub local_date: String,
    pub local_time: String,
    pub slot_id: i64,
}

const COLUMNS: &str = "id, workspace_id, name, arms, accounts, times, starts_on, time_zone, metric, auto_publish, created_at, cancelled_at, promote_jobs";

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Experiment> {
    let arms: Vec<Value> = r.get::<_, String>(3).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let ints = |t: String| serde_json::from_str::<Vec<i64>>(&t).unwrap_or_default();
    Ok(Experiment {
        id: r.get(0)?,
        workspace: r.get(1)?,
        name: r.get(2)?,
        arms: arms
            .iter()
            .map(|a| Arm {
                label: a["label"].as_str().unwrap_or("").to_owned(),
                variant_ids: a["variant_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect(),
            })
            .collect(),
        accounts: ints(r.get(4)?),
        times: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
        starts_on: r.get(6)?,
        time_zone: r.get(7)?,
        metric: r.get(8)?,
        auto_publish: r.get::<_, Option<String>>(9)?.and_then(|t| serde_json::from_str(&t).ok()),
        created_at: r.get(10)?,
        cancelled_at: r.get(11)?,
        promote_jobs: ints(r.get(12)?),
    })
}

impl Store {
    /// Store an experiment and all its posts, or nothing.
    pub fn insert_experiment(&self, e: &Experiment, posts: &[ExpPost]) -> Result<i64, String> {
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let arms: Vec<Value> = e.arms.iter().map(|a| json!({"label": a.label, "variant_ids": a.variant_ids})).collect();
        tx.execute(
            "INSERT INTO experiments (workspace_id, name, arms, accounts, times, starts_on, time_zone, metric, auto_publish, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                e.workspace, e.name, Value::Array(arms).to_string(), json!(e.accounts).to_string(), json!(e.times).to_string(), e.starts_on, e.time_zone, e.metric,
                e.auto_publish.as_ref().map(Value::to_string), e.created_at
            ],
        )
        .map_err(|e| e.to_string())?;
        let id = tx.last_insert_rowid();
        for p in posts {
            tx.execute(
                "INSERT INTO experiment_posts (experiment_id, arm, variant_id, account_id, local_date, local_time, slot_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, p.arm, p.variant_id, p.account_id, p.local_date, p.local_time, p.slot_id],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn get_experiment(&self, id: i64) -> rusqlite::Result<Option<Experiment>> {
        self.conn.query_row(&format!("SELECT {COLUMNS} FROM experiments WHERE id = ?1"), [id], from_row).optional()
    }

    pub fn list_experiments(&self, workspace: i64) -> rusqlite::Result<Vec<Experiment>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {COLUMNS} FROM experiments WHERE workspace_id = ?1 ORDER BY id"))?;
        stmt.query_map([workspace], from_row)?.collect()
    }

    /// The posts of an experiment by local date and time.
    pub fn experiment_posts(&self, experiment: i64) -> rusqlite::Result<Vec<ExpPost>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, experiment_id, arm, variant_id, account_id, local_date, local_time, slot_id FROM experiment_posts WHERE experiment_id = ?1 ORDER BY local_date, local_time, id",
        )?;
        stmt.query_map([experiment], |r| {
            Ok(ExpPost { id: r.get(0)?, experiment_id: r.get(1)?, arm: r.get(2)?, variant_id: r.get(3)?, account_id: r.get(4)?, local_date: r.get(5)?, local_time: r.get(6)?, slot_id: r.get(7)? })
        })?
        .collect()
    }

    pub fn set_experiment_cancelled(&self, id: i64, now: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE experiments SET cancelled_at = COALESCE(cancelled_at, ?2) WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    /// Whether the slot is one of an experiment's posts (those are measured, so they cannot be drafts).
    pub fn slot_in_experiment(&self, slot: i64) -> rusqlite::Result<bool> {
        self.conn.query_row("SELECT EXISTS(SELECT 1 FROM experiment_posts WHERE slot_id = ?1)", [slot], |r| r.get(0))
    }

    /// Remember a variants job started by `experiment.promote`.
    pub fn add_promote_job(&self, id: i64, job: i64) -> Result<(), String> {
        let e = self.get_experiment(id).map_err(|e| e.to_string())?.ok_or("There is no such experiment.")?;
        let mut jobs = e.promote_jobs;
        jobs.push(job);
        self.conn.execute("UPDATE experiments SET promote_jobs = ?2 WHERE id = ?1", params![id, json!(jobs).to_string()]).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn experiment() -> Experiment {
        Experiment {
            id: 0, workspace: 1, name: "n".into(), arms: vec![Arm { label: "A".into(), variant_ids: vec![1] }, Arm { label: "B".into(), variant_ids: vec![2] }],
            accounts: vec![3], times: vec!["18:00".into(), "21:00".into()], starts_on: "2026-03-02".into(), time_zone: "UTC".into(), metric: "views".into(), auto_publish: None,
            created_at: 5, cancelled_at: None, promote_jobs: vec![],
        }
    }

    fn post(arm: i64, variant: i64, slot: i64) -> ExpPost {
        ExpPost { id: 0, experiment_id: 0, arm, variant_id: variant, account_id: 3, local_date: "2026-03-02".into(), local_time: if arm == 0 { "18:00" } else { "21:00" }.into(), slot_id: slot }
    }

    // S2 (T1): the tables are created in place, once, and an experiment is stored with all its posts or not at all.
    #[test]
    fn the_tables_are_created_once_and_an_experiment_is_stored_whole_or_not_at_all() {
        let path = std::env::temp_dir().join(format!("pusher-experiments-{}.db", std::process::id()));
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
        let id = {
            let s = Store::open(&path).unwrap();
            let id = s.insert_experiment(&experiment(), &[post(0, 1, 10), post(1, 2, 11)]).unwrap();
            // The same account, date and time twice: the second row is refused and the whole experiment is not kept.
            let clash = s.insert_experiment(&experiment(), &[post(0, 1, 12), post(0, 2, 13)]);
            assert!(clash.is_err());
            assert_eq!(s.list_experiments(1).unwrap().len(), 1, "a refused experiment leaves nothing behind");
            id
        };
        let s = Store::open(&path).unwrap();
        let got = s.get_experiment(id).unwrap().unwrap();
        assert_eq!(Experiment { id: 0, ..got }, experiment());
        assert_eq!(s.experiment_posts(id).unwrap().iter().map(|p| (p.arm, p.slot_id)).collect::<Vec<_>>(), [(0, 10), (1, 11)]);
        s.add_promote_job(id, 7).unwrap();
        assert_eq!(s.get_experiment(id).unwrap().unwrap().promote_jobs, [7]);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }
}
