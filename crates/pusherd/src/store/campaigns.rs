//! Campaigns: a standing instruction ("post a new variant of this template
//! every 2 days at 18:00 on these accounts") and the occurrences the daemon
//! has handled for it. One occurrence is handled once: its row is claimed
//! before any work and the unique key keeps it from ever being taken twice.

use super::Store;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

/// Columns added after the first version of the table; an existing table gains them in place.
pub(super) fn migrate(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    let have: Vec<String> = conn.prepare("PRAGMA table_info(campaigns)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
    if !have.iter().any(|c| c == "time_mode") {
        conn.execute("ALTER TABLE campaigns ADD COLUMN time_mode TEXT NOT NULL DEFAULT 'each'", [])?;
    }
    Ok(())
}

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS campaigns (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id     INTEGER NOT NULL,
    name             TEXT NOT NULL,
    template_id      INTEGER NOT NULL,
    accounts         TEXT NOT NULL,
    times            TEXT NOT NULL,
    time_mode        TEXT NOT NULL DEFAULT 'each',
    every_days       INTEGER,
    weekdays         TEXT,
    time_zone        TEXT NOT NULL,
    starts_on        TEXT NOT NULL,
    ends_on          TEXT,
    horizon_days     INTEGER NOT NULL,
    auto_publish     TEXT,
    auto_generate    INTEGER NOT NULL DEFAULT 0,
    auto_approve     INTEGER NOT NULL DEFAULT 0,
    state            TEXT NOT NULL DEFAULT 'active',
    created_at       INTEGER NOT NULL,
    last_extended_at INTEGER,
    gen_job          INTEGER,
    gen_started_at   INTEGER,
    gen_note         TEXT
);
CREATE INDEX IF NOT EXISTS campaigns_workspace ON campaigns(workspace_id, id);
CREATE TABLE IF NOT EXISTS campaign_occurrences (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    campaign_id INTEGER NOT NULL REFERENCES campaigns(id),
    local_date  TEXT NOT NULL,
    local_time  TEXT NOT NULL,
    account_id  INTEGER NOT NULL,
    at          INTEGER NOT NULL,
    local_hour  INTEGER NOT NULL,
    outcome     TEXT NOT NULL,
    reason      TEXT,
    slot_id     INTEGER,
    variant_id  INTEGER,
    handled_at  INTEGER NOT NULL,
    UNIQUE(campaign_id, local_date, local_time, account_id)
);
CREATE INDEX IF NOT EXISTS campaign_occurrences_at ON campaign_occurrences(campaign_id, at);
";

/// A campaign as stored. Lists are kept as JSON text in the table.
#[derive(Debug, Clone, PartialEq)]
pub struct Campaign {
    pub id: i64,
    pub workspace: i64,
    pub name: String,
    pub template_id: i64,
    pub accounts: Vec<i64>,
    /// Local `HH:MM`, ascending.
    pub times: Vec<String>,
    /// `each` (every time on every matching date) or `rotate` (one time per date, cycling).
    pub time_mode: String,
    pub every_days: Option<i64>,
    /// `mon`..`sun`, in week order. Empty when `every_days` is set.
    pub weekdays: Vec<String>,
    pub time_zone: String,
    pub starts_on: String,
    pub ends_on: Option<String>,
    pub horizon_days: i64,
    pub auto_publish: Option<Value>,
    pub auto_generate: bool,
    pub auto_approve: bool,
    /// `active` or `paused`.
    pub state: String,
    pub created_at: i64,
    pub last_extended_at: Option<i64>,
    pub gen_job: Option<i64>,
    pub gen_started_at: Option<i64>,
    pub gen_note: Option<String>,
}

/// One handled occurrence. `outcome` is `scheduled`, `skipped`, or `claimed`
/// (taken, not finished: only seen while the daemon is working on it).
#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    pub id: i64,
    pub campaign_id: i64,
    pub local_date: String,
    pub local_time: String,
    pub account_id: i64,
    pub at: i64,
    pub local_hour: i64,
    pub outcome: String,
    pub reason: Option<String>,
    pub slot_id: Option<i64>,
    pub variant_id: Option<i64>,
    pub handled_at: i64,
}

const COLUMNS: &str = "id, workspace_id, name, template_id, accounts, times, time_mode, every_days, weekdays, time_zone, starts_on, ends_on, horizon_days, \
                       auto_publish, auto_generate, auto_approve, state, created_at, last_extended_at, gen_job, gen_started_at, gen_note";

fn ints_of(text: Option<String>) -> Vec<i64> {
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn strings_of(text: Option<String>) -> Vec<String> {
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Campaign> {
    Ok(Campaign {
        id: r.get(0)?,
        workspace: r.get(1)?,
        name: r.get(2)?,
        template_id: r.get(3)?,
        accounts: ints_of(r.get(4)?),
        times: strings_of(r.get(5)?),
        time_mode: r.get(6)?,
        every_days: r.get(7)?,
        weekdays: strings_of(r.get(8)?),
        time_zone: r.get(9)?,
        starts_on: r.get(10)?,
        ends_on: r.get(11)?,
        horizon_days: r.get(12)?,
        auto_publish: r.get::<_, Option<String>>(13)?.and_then(|t| serde_json::from_str(&t).ok()),
        auto_generate: r.get::<_, i64>(14)? != 0,
        auto_approve: r.get::<_, i64>(15)? != 0,
        state: r.get(16)?,
        created_at: r.get(17)?,
        last_extended_at: r.get(18)?,
        gen_job: r.get(19)?,
        gen_started_at: r.get(20)?,
        gen_note: r.get(21)?,
    })
}

const OCC_COLUMNS: &str = "id, campaign_id, local_date, local_time, account_id, at, local_hour, outcome, reason, slot_id, variant_id, handled_at";

fn occurrence_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Occurrence> {
    Ok(Occurrence {
        id: r.get(0)?,
        campaign_id: r.get(1)?,
        local_date: r.get(2)?,
        local_time: r.get(3)?,
        account_id: r.get(4)?,
        at: r.get(5)?,
        local_hour: r.get(6)?,
        outcome: r.get(7)?,
        reason: r.get(8)?,
        slot_id: r.get(9)?,
        variant_id: r.get(10)?,
        handled_at: r.get(11)?,
    })
}

fn json_text(v: &[impl Clone + Into<Value>]) -> String {
    Value::Array(v.iter().cloned().map(Into::into).collect()).to_string()
}

impl Store {
    /// Store a validated campaign (its `id` and bookkeeping fields are ignored).
    pub fn insert_campaign(&self, c: &Campaign, now: i64) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO campaigns (workspace_id, name, template_id, accounts, times, time_mode, every_days, weekdays, time_zone, starts_on, ends_on, horizon_days,
                                        auto_publish, auto_generate, auto_approve, state, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 'active', ?16)",
                params![
                    c.workspace, c.name, c.template_id, json_text(&c.accounts), json_text(&c.times), c.time_mode, c.every_days, json_text(&c.weekdays), c.time_zone,
                    c.starts_on, c.ends_on, c.horizon_days, c.auto_publish.as_ref().map(Value::to_string), c.auto_generate, c.auto_approve, now
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Replace the settings the owner can change; handled occurrences stay as they are.
    pub fn update_campaign(&self, c: &Campaign) -> Result<(), String> {
        let n = self
            .conn
            .execute(
                "UPDATE campaigns SET name = ?2, accounts = ?3, times = ?4, time_mode = ?12, every_days = ?5, weekdays = ?6, ends_on = ?7, horizon_days = ?8,
                        auto_publish = ?9, auto_generate = ?10, auto_approve = ?11, last_extended_at = NULL WHERE id = ?1",
                params![
                    c.id, c.name, json_text(&c.accounts), json_text(&c.times), c.every_days, json_text(&c.weekdays), c.ends_on, c.horizon_days,
                    c.auto_publish.as_ref().map(Value::to_string), c.auto_generate, c.auto_approve, c.time_mode
                ],
            )
            .map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such campaign.".into()) }
    }

    pub fn get_campaign(&self, id: i64) -> rusqlite::Result<Option<Campaign>> {
        self.conn.query_row(&format!("SELECT {COLUMNS} FROM campaigns WHERE id = ?1"), [id], from_row).optional()
    }

    pub fn list_campaigns(&self, workspace: i64) -> rusqlite::Result<Vec<Campaign>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {COLUMNS} FROM campaigns WHERE workspace_id = ?1 ORDER BY id"))?;
        stmt.query_map([workspace], from_row)?.collect()
    }

    /// A campaign, of any workspace, that still posts to this account or could again once resumed.
    pub fn campaign_using_account(&self, account: i64) -> rusqlite::Result<Option<String>> {
        let mut stmt = self.conn.prepare("SELECT name, accounts FROM campaigns WHERE state IN ('active','paused') ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().find(|(_, ids)| serde_json::from_str::<Vec<i64>>(ids).is_ok_and(|ids| ids.contains(&account))).map(|(name, _)| name))
    }

    /// Active campaigns of every workspace that were last extended at least `every` seconds ago.
    /// A stored time in the future can only come from a clock that moved back: it counts as due.
    pub fn campaigns_due(&self, now: i64, every: i64) -> rusqlite::Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM campaigns WHERE state = 'active' AND (last_extended_at IS NULL OR last_extended_at > ?1 OR ?1 - last_extended_at >= ?2) ORDER BY id",
        )?;
        stmt.query_map(params![now, every], |r| r.get(0))?.collect()
    }

    pub fn set_campaign_state(&self, id: i64, state: &str) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE campaigns SET state = ?2, last_extended_at = NULL WHERE id = ?1", params![id, state])?;
        Ok(())
    }

    pub fn touch_campaign(&self, id: i64, now: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE campaigns SET last_extended_at = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    /// Remember the variants job started for a campaign.
    pub fn set_campaign_generation(&self, id: i64, job: i64, now: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE campaigns SET gen_job = ?2, gen_started_at = ?3, gen_note = NULL WHERE id = ?1", params![id, job, now])?;
        Ok(())
    }

    /// The job is settled: forget it (the time it started stays, for the daily limit).
    pub fn clear_campaign_job(&self, id: i64, note: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE campaigns SET gen_job = NULL, gen_note = ?2 WHERE id = ?1", params![id, note])?;
        Ok(())
    }

    pub fn set_campaign_note(&self, id: i64, note: Option<&str>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE campaigns SET gen_note = ?2 WHERE id = ?1", params![id, note])?;
        Ok(())
    }

    /// Remove a campaign and its occurrence rows. Slots it made are not touched here.
    pub fn delete_campaign(&self, id: i64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM campaign_occurrences WHERE campaign_id = ?1", [id])?;
        tx.execute("DELETE FROM campaigns WHERE id = ?1", [id])?;
        tx.commit()
    }

    // ---------------------------------------------------------- occurrences --

    /// Take an occurrence for handling. `false` when it was already taken (or handled).
    pub fn claim_occurrence(&self, campaign: i64, date: &str, time: &str, account: i64, at: i64, local_hour: u8, now: i64) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO campaign_occurrences (campaign_id, local_date, local_time, account_id, at, local_hour, outcome, handled_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'claimed', ?7)",
            params![campaign, date, time, account, at, local_hour, now],
        )?;
        Ok(n == 1)
    }

    /// Note which variant a claimed occurrence is about to use.
    pub fn set_occurrence_variant(&self, id: i64, variant: Option<i64>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE campaign_occurrences SET variant_id = ?2 WHERE id = ?1", params![id, variant])?;
        Ok(())
    }

    pub fn finish_occurrence(&self, id: i64, outcome: &str, reason: Option<&str>, slot: Option<i64>, variant: Option<i64>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE campaign_occurrences SET outcome = ?2, reason = ?3, slot_id = ?4, variant_id = ?5 WHERE id = ?1",
            params![id, outcome, reason, slot, variant],
        )?;
        Ok(())
    }

    /// The row of an occurrence, if it was ever taken.
    pub fn occurrence_by_key(&self, campaign: i64, date: &str, time: &str, account: i64) -> rusqlite::Result<Option<Occurrence>> {
        self.conn
            .query_row(
                &format!("SELECT {OCC_COLUMNS} FROM campaign_occurrences WHERE campaign_id = ?1 AND local_date = ?2 AND local_time = ?3 AND account_id = ?4"),
                params![campaign, date, time, account],
                occurrence_from,
            )
            .optional()
    }

    /// The drafts a variants job wrote.
    pub fn draft_variants_of_job(&self, job: i64) -> rusqlite::Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT id FROM variants WHERE job_id = ?1 AND status = 'draft' ORDER BY id")?;
        stmt.query_map([job], |r| r.get(0))?.collect()
    }

    /// Every handled occurrence of a campaign, by time.
    pub fn campaign_occurrences(&self, campaign: i64) -> rusqlite::Result<Vec<Occurrence>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {OCC_COLUMNS} FROM campaign_occurrences WHERE campaign_id = ?1 ORDER BY local_date, local_time, id"))?;
        stmt.query_map([campaign], occurrence_from)?.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn campaign() -> Campaign {
        Campaign {
            id: 0, workspace: 1, name: "n".into(), template_id: 1, accounts: vec![3, 4], times: vec!["18:00".into()], time_mode: "each".into(), every_days: Some(2), weekdays: vec![],
            time_zone: "UTC".into(), starts_on: "2026-03-01".into(), ends_on: None, horizon_days: 14, auto_publish: None, auto_generate: false, auto_approve: false,
            state: "active".into(), created_at: 0, last_extended_at: None, gen_job: None, gen_started_at: None, gen_note: None,
        }
    }

    // S3 (T1): the migration is idempotent and an occurrence can be taken once.
    #[test]
    fn a_database_from_before_campaigns_gains_the_tables_once_and_keeps_its_data() {
        let path = std::env::temp_dir().join(format!("pusher-campaigns-migrate-{}.db", std::process::id()));
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
        {
            // The schema as it was before campaigns, with a slot in it.
            let c = Connection::open(&path).unwrap();
            c.execute_batch(super::super::SCHEMA).unwrap();
            c.execute_batch(super::super::ai::SCHEMA).unwrap();
            c.execute_batch(super::super::plans::SCHEMA).unwrap();
            c.execute_batch(super::super::accounts::SCHEMA).unwrap();
            c.execute_batch("INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES ('@uno', 9, 1, 's', '/p', '/o', 'planned');").unwrap();
        }
        let id = {
            let s = Store::open(&path).unwrap();
            assert!(s.list_campaigns(1).unwrap().is_empty());
            let id = s.insert_campaign(&campaign(), 5).unwrap();
            assert!(s.claim_occurrence(id, "2026-03-01", "18:00", 3, 100, 18, 6).unwrap());
            id
        };
        for _ in 0..2 {
            let s = Store::open(&path).unwrap();
            assert_eq!(s.list_slots().unwrap().len(), 1, "existing data is untouched");
            let c = s.get_campaign(id).unwrap().unwrap();
            assert_eq!((c.name.as_str(), c.accounts.clone(), c.times.clone(), c.every_days, c.state.as_str(), c.created_at), ("n", vec![3, 4], vec!["18:00".to_owned()], Some(2), "active", 5));
            assert_eq!(s.campaign_occurrences(id).unwrap().len(), 1, "reopening adds and removes nothing");
            assert!(!s.claim_occurrence(id, "2026-03-01", "18:00", 3, 100, 18, 7).unwrap(), "the same date, time and account is taken once");
            assert!(s.owns(1, super::super::Owned::Campaign, id).unwrap() && !s.owns(2, super::super::Owned::Campaign, id).unwrap());
        }
        let s = Store::open(&path).unwrap();
        assert!(s.claim_occurrence(id, "2026-03-01", "18:00", 4, 100, 18, 7).unwrap(), "another account is another occurrence");
        drop(s);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    // S2/S5 (T1): columns added later reach an older database in place.
    #[test]
    fn a_database_made_before_time_mode_and_variant_jobs_gains_those_columns_in_place() {
        let path = std::env::temp_dir().join(format!("pusher-campaigns-columns-{}.db", std::process::id()));
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
        let id = {
            let mut s = Store::open(&path).unwrap();
            let t = s.create_template(1, "t", "", &[], 1).unwrap();
            s.add_variants_from_job(t, &[("v".into(), serde_json::json!({}))], 1, Some(9)).unwrap();
            s.insert_campaign(&campaign(), 5).unwrap()
        };
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("ALTER TABLE campaigns DROP COLUMN time_mode; ALTER TABLE variants DROP COLUMN job_id;").unwrap();
        }
        for _ in 0..2 {
            let s = Store::open(&path).unwrap();
            assert_eq!(s.get_campaign(id).unwrap().unwrap().time_mode, "each", "an older campaign keeps meaning what it meant");
            assert!(s.draft_variants_of_job(9).unwrap().is_empty(), "the column exists again, empty for old rows");
        }
        let mut s = Store::open(&path).unwrap();
        let t = s.create_template(1, "u", "", &[], 1).unwrap();
        let v = s.add_variants_from_job(t, &[("w".into(), serde_json::json!({}))], 1, Some(4)).unwrap()[0];
        assert_eq!(s.draft_variants_of_job(4).unwrap(), vec![v]);
        drop(s);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }
}
