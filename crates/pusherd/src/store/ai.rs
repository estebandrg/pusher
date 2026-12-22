//! Tables for the content flow: model assignments and usage, templates,
//! variants and AI jobs. Added next to the existing `jobs` and `slots` tables;
//! nothing existing is changed.

use super::Store;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS model_assignments (
    role     TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    model    TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS model_usage (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    at          INTEGER NOT NULL,
    role        TEXT NOT NULL,
    provider    TEXT NOT NULL,
    model       TEXT NOT NULL,
    ref_kind    TEXT,
    ref_id      INTEGER,
    input       INTEGER NOT NULL DEFAULT 0,
    output      INTEGER NOT NULL DEFAULT 0,
    cache_read  INTEGER NOT NULL DEFAULT 0,
    cache_write INTEGER NOT NULL DEFAULT 0,
    cost_usd    REAL,
    duration_ms INTEGER,
    ok          INTEGER NOT NULL,
    error       TEXT
);
CREATE INDEX IF NOT EXISTS model_usage_at ON model_usage(at);
CREATE TABLE IF NOT EXISTS templates (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    notes      TEXT NOT NULL DEFAULT '',
    media      TEXT NOT NULL DEFAULT '[]',
    status     TEXT NOT NULL,
    analysis   TEXT,
    error      TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS variants (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    template_id INTEGER NOT NULL REFERENCES templates(id),
    title       TEXT NOT NULL,
    brief       TEXT NOT NULL,
    status      TEXT NOT NULL,
    slot_id     INTEGER REFERENCES slots(id),
    created_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS variants_template ON variants(template_id, id);
CREATE TABLE IF NOT EXISTS ai_jobs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    kind       TEXT NOT NULL,
    ref_id     INTEGER,
    state      TEXT NOT NULL,
    error      TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
";

/// Columns added after the first release. Existing databases gain them in place.
pub(super) fn migrate(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    let have: Vec<String> = conn.prepare("PRAGMA table_info(ai_jobs)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
    for (name, ty) in [("role", "TEXT"), ("provider", "TEXT"), ("model", "TEXT"), ("label", "TEXT")] {
        if !have.iter().any(|c| c == name) {
            conn.execute(&format!("ALTER TABLE ai_jobs ADD COLUMN {name} {ty}"), [])?;
        }
    }
    // The AI job that wrote a variant (NULL: written by hand or before this was recorded).
    let variant_cols: Vec<String> = conn.prepare("PRAGMA table_info(variants)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
    if !variant_cols.iter().any(|c| c == "job_id") {
        conn.execute("ALTER TABLE variants ADD COLUMN job_id INTEGER", [])?;
    }
    // The variant's audio settings (JSON; NULL: no audio, the video renders as it always did).
    if !variant_cols.iter().any(|c| c == "audio") {
        conn.execute("ALTER TABLE variants ADD COLUMN audio TEXT", [])?;
    }
    // `video` (the original templates) or `photo`; a photo template keeps its HTML layout as JSON.
    let template_cols: Vec<String> = conn.prepare("PRAGMA table_info(templates)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
    if !template_cols.iter().any(|c| c == "kind") {
        conn.execute("ALTER TABLE templates ADD COLUMN kind TEXT NOT NULL DEFAULT 'video'", [])?;
    }
    if !template_cols.iter().any(|c| c == "layout") {
        conn.execute("ALTER TABLE templates ADD COLUMN layout TEXT", [])?;
    }
    Ok(())
}

pub const TEMPLATE_STATUSES: [&str; 4] = ["draft", "analyzing", "analyzed", "failed"];
/// `scheduling` is transient: a caller of `schedule_variant` holds the variant while it composes the video.
pub const VARIANT_STATUSES: [&str; 9] = ["draft", "approved", "discarded", "scheduling", "rendering", "ready", "scheduled", "sent_to_inbox", "published"];

#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub id: i64,
    pub name: String,
    pub notes: String,
    pub media: Vec<String>,
    pub status: String,
    pub analysis: Option<Value>,
    pub error: Option<String>,
    pub created_at: i64,
    /// `video` or `photo`.
    pub kind: String,
    /// Photo templates: `{html, count, folder, width, height}`; `None` for video templates.
    pub layout: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub id: i64,
    pub template_id: i64,
    pub title: String,
    pub brief: Value,
    pub status: String,
    pub slot_id: Option<i64>,
    pub created_at: i64,
    /// Voice, music, effects and captions chosen for the video; `None` renders without audio settings.
    pub audio: Option<Value>,
}

/// An AI job with what the board shows: who runs it, on what, since when.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardJob {
    pub id: i64,
    pub kind: String,
    pub state: String,
    pub error: Option<String>,
    pub role: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub label: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiJob {
    pub id: i64,
    pub kind: String,
    pub ref_id: Option<i64>,
    pub state: String,
    pub error: Option<String>,
}

/// One row of the usage report: a model on a role over a period.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageRow {
    pub role: String,
    pub provider: String,
    pub model: String,
    pub calls: i64,
    pub failures: i64,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    /// `None` when no call in the period reported a cost.
    pub cost_usd: Option<f64>,
    pub duration_ms: i64,
}

pub struct UsageEntry<'a> {
    pub at: i64,
    pub role: &'a str,
    pub provider: &'a str,
    pub model: &'a str,
    pub ref_kind: Option<&'a str>,
    pub ref_id: Option<i64>,
    pub usage: &'a pusher_core::models::Usage,
    pub error: Option<&'a str>,
}

impl Store {
    // ---------------------------------------------------------- assignments --

    pub fn set_assignment(&self, a: &pusher_core::models::Assignment) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO model_assignments (role, provider, model) VALUES (?1, ?2, ?3)
             ON CONFLICT(role) DO UPDATE SET provider = excluded.provider, model = excluded.model",
            params![a.role.as_str(), a.provider.as_str(), a.model],
        )?;
        Ok(())
    }

    /// A row as an older version wrote it, whatever the provider (tests only).
    #[cfg(test)]
    pub(crate) fn put_raw_assignment(&self, role: &str, provider: &str, model: &str) {
        self.conn.execute("INSERT OR REPLACE INTO model_assignments (role, provider, model) VALUES (?1, ?2, ?3)", params![role, provider, model]).unwrap();
    }

    pub fn assignments(&self) -> rusqlite::Result<Vec<pusher_core::models::Assignment>> {
        use pusher_core::models::{Assignment, Provider, Role};
        let mut stmt = self.conn.prepare("SELECT role, provider, model FROM model_assignments ORDER BY role")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (role, provider, model) = row?;
            // A row this version cannot read is left alone, not guessed at.
            if let (Some(role), Some(provider)) = (Role::parse(&role), Provider::parse(&provider)) {
                out.push(Assignment { role, provider, model });
            }
        }
        Ok(out)
    }

    // ---------------------------------------------------------------- usage --

    pub fn record_usage(&self, e: &UsageEntry<'_>) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO model_usage (at, role, provider, model, ref_kind, ref_id, input, output, cache_read, cache_write, cost_usd, duration_ms, ok, error)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                e.at, e.role, e.provider, e.model, e.ref_kind, e.ref_id,
                e.usage.input_tokens as i64, e.usage.output_tokens as i64,
                e.usage.cache_read_tokens as i64, e.usage.cache_write_tokens as i64,
                e.usage.cost_usd, e.usage.duration_ms.map(|d| d as i64),
                e.error.is_none() as i64, e.error,
            ],
        )?;
        Ok(())
    }

    /// Totals per role, provider and model for calls at or after `since`.
    pub fn usage_summary(&self, since: i64) -> rusqlite::Result<Vec<UsageRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT role, provider, model, COUNT(*), SUM(1 - ok), SUM(input), SUM(output), SUM(cache_read), SUM(cache_write),
                    SUM(cost_usd), COALESCE(SUM(duration_ms), 0)
             FROM model_usage WHERE at >= ?1 GROUP BY role, provider, model ORDER BY SUM(COALESCE(cost_usd, 0)) DESC, COUNT(*) DESC",
        )?;
        stmt.query_map([since], |r| {
            Ok(UsageRow {
                role: r.get(0)?, provider: r.get(1)?, model: r.get(2)?, calls: r.get(3)?, failures: r.get(4)?,
                input: r.get(5)?, output: r.get(6)?, cache_read: r.get(7)?, cache_write: r.get(8)?,
                cost_usd: r.get(9)?, duration_ms: r.get(10)?,
            })
        })?
        .collect()
    }

    /// Tokens and cost per local day and provider. `offset` is the owner's
    /// UTC offset in seconds, so a day ends at their midnight, not at UTC's.
    pub fn usage_daily(&self, since: i64, offset: i64) -> rusqlite::Result<Vec<(i64, String, i64, Option<f64>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT (at + ?2) / 86400, provider, SUM(input + output + cache_read + cache_write), SUM(cost_usd)
             FROM model_usage WHERE at >= ?1 GROUP BY (at + ?2) / 86400, provider ORDER BY 1, 2",
        )?;
        stmt.query_map(params![since, offset], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect()
    }

    // ------------------------------------------------------------ templates --

    pub fn create_template(&self, workspace: i64, name: &str, notes: &str, media: &[String], now: i64) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO templates (name, notes, media, status, created_at, updated_at, workspace_id) VALUES (?1, ?2, ?3, 'draft', ?4, ?4, ?5)",
            params![name, notes, serde_json::to_string(media).unwrap_or_else(|_| "[]".into()), now, workspace],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// A template of photos: `media` are library-relative photo paths, `layout` the HTML and its slots.
    pub fn create_photo_template(&self, workspace: i64, name: &str, notes: &str, media: &[String], layout: &Value, now: i64) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO templates (name, notes, media, status, created_at, updated_at, workspace_id, kind, layout) VALUES (?1, ?2, ?3, 'draft', ?4, ?4, ?5, 'photo', ?6)",
            params![name, notes, serde_json::to_string(media).unwrap_or_else(|_| "[]".into()), now, workspace, layout.to_string()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn template_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Template> {
        let media: String = r.get(3)?;
        let analysis: Option<String> = r.get(5)?;
        Ok(Template {
            id: r.get(0)?, name: r.get(1)?, notes: r.get(2)?,
            media: serde_json::from_str(&media).unwrap_or_default(),
            status: r.get(4)?,
            analysis: analysis.and_then(|a| serde_json::from_str(&a).ok()),
            error: r.get(6)?, created_at: r.get(7)?,
            kind: r.get(8)?,
            layout: r.get::<_, Option<String>>(9)?.and_then(|l| serde_json::from_str(&l).ok()),
        })
    }

    const TEMPLATE_COLUMNS: &'static str = "id, name, notes, media, status, analysis, error, created_at, kind, layout";

    /// The workspace a template belongs to.
    pub fn template_workspace(&self, id: i64) -> rusqlite::Result<Option<i64>> {
        self.conn.query_row("SELECT workspace_id FROM templates WHERE id = ?1", [id], |r| r.get(0)).optional()
    }

    pub fn get_template(&self, id: i64) -> rusqlite::Result<Option<Template>> {
        let sql = format!("SELECT {} FROM templates WHERE id = ?1", Self::TEMPLATE_COLUMNS);
        self.conn.query_row(&sql, [id], Self::template_from).optional()
    }

    pub fn list_templates(&self, workspace: i64) -> rusqlite::Result<Vec<Template>> {
        let sql = format!("SELECT {} FROM templates WHERE workspace_id = ?1 ORDER BY id DESC", Self::TEMPLATE_COLUMNS);
        let mut stmt = self.conn.prepare(&sql)?;
        stmt.query_map([workspace], Self::template_from)?.collect()
    }

    pub fn set_template_state(&self, id: i64, status: &str, analysis: Option<&Value>, error: Option<&str>, now: i64) -> Result<(), String> {
        if !TEMPLATE_STATUSES.contains(&status) {
            return Err(format!("unknown template status {status:?}"));
        }
        // Keep an earlier analysis when a later attempt fails.
        let n = self
            .conn
            .execute(
                "UPDATE templates SET status = ?2, analysis = COALESCE(?3, analysis), error = ?4, updated_at = ?5 WHERE id = ?1",
                params![id, status, analysis.map(Value::to_string), error, now],
            )
            .map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such template.".into()) }
    }

    // ------------------------------------------------------------- variants --

    /// Add several variants in one transaction, so a template never ends up
    /// with half of a generated batch.
    #[cfg(test)]
    pub fn add_variants(&mut self, template_id: i64, items: &[(String, Value)], now: i64) -> rusqlite::Result<Vec<i64>> {
        self.add_variants_from_job(template_id, items, now, None)
    }

    /// Like `add_variants`, recording the AI job that wrote them.
    pub fn add_variants_from_job(&mut self, template_id: i64, items: &[(String, Value)], now: i64, job: Option<i64>) -> rusqlite::Result<Vec<i64>> {
        let tx = self.conn.transaction()?;
        let mut ids = Vec::new();
        for (title, brief) in items {
            tx.execute(
                "INSERT INTO variants (template_id, title, brief, status, created_at, job_id) VALUES (?1, ?2, ?3, 'draft', ?4, ?5)",
                params![template_id, title, brief.to_string(), now, job],
            )?;
            ids.push(tx.last_insert_rowid());
        }
        tx.commit()?;
        Ok(ids)
    }

    fn variant_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Variant> {
        let brief: String = r.get(3)?;
        Ok(Variant {
            id: r.get(0)?, template_id: r.get(1)?, title: r.get(2)?,
            brief: serde_json::from_str(&brief).unwrap_or(Value::Null),
            status: r.get(4)?, slot_id: r.get(5)?, created_at: r.get(6)?,
            audio: r.get::<_, Option<String>>(7)?.and_then(|a| serde_json::from_str(&a).ok()),
        })
    }

    pub fn list_variants(&self, workspace: i64, template_id: Option<i64>) -> rusqlite::Result<Vec<Variant>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, template_id, title, brief, status, slot_id, created_at, audio FROM variants
             WHERE (?1 IS NULL OR template_id = ?1)
               AND template_id IN (SELECT id FROM templates WHERE workspace_id = ?2) ORDER BY id",
        )?;
        stmt.query_map(params![template_id, workspace], Self::variant_from)?.collect()
    }

    pub fn get_variant(&self, id: i64) -> rusqlite::Result<Option<Variant>> {
        self.conn
            .query_row("SELECT id, template_id, title, brief, status, slot_id, created_at, audio FROM variants WHERE id = ?1", [id], Self::variant_from)
            .optional()
    }

    /// Keep (or with `None` forget) the audio settings of a variant.
    pub fn set_variant_audio(&self, id: i64, audio: Option<&Value>) -> Result<(), String> {
        let n = self.conn.execute("UPDATE variants SET audio = ?2 WHERE id = ?1", params![id, audio.map(Value::to_string)]).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such variant.".into()) }
    }

    pub fn variant_for_slot(&self, slot_id: i64) -> rusqlite::Result<Option<Variant>> {
        self.conn
            .query_row("SELECT id, template_id, title, brief, status, slot_id, created_at, audio FROM variants WHERE slot_id = ?1", [slot_id], Self::variant_from)
            .optional()
    }

    /// Tie a variant to the slot that will render and post it.
    pub fn link_variant_slot(&self, id: i64, slot_id: i64) -> Result<(), String> {
        let n = self.conn.execute("UPDATE variants SET slot_id = ?2, status = 'scheduled' WHERE id = ?1", params![id, slot_id]).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such variant.".into()) }
    }

    /// Take an approved, unscheduled variant for scheduling, atomically: only one caller can hold it.
    /// Refused with the reason when it is not free.
    pub fn reserve_variant(&self, id: i64) -> Result<(), String> {
        let n = self.conn.execute("UPDATE variants SET status = 'scheduling' WHERE id = ?1 AND status = 'approved' AND slot_id IS NULL", [id]).map_err(|e| e.to_string())?;
        if n == 1 {
            return Ok(());
        }
        Err(match self.get_variant(id).map_err(|e| e.to_string())?.map(|v| v.status) {
            None => "There is no such variant.".to_owned(),
            Some(s) if s == "draft" => "Approve the variant first.".to_owned(),
            Some(s) if s == "scheduling" => "This variant is already being scheduled.".to_owned(),
            Some(s) => format!("This variant is {s}; only an approved one can be scheduled."),
        })
    }

    /// Give back a reservation that did not end in a slot.
    pub fn release_variant(&self, id: i64) -> Result<(), String> {
        self.conn.execute("UPDATE variants SET status = 'approved' WHERE id = ?1 AND status = 'scheduling' AND slot_id IS NULL", [id]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// A variant follows its slot: planned -> scheduled, creating -> rendering,
    /// ready, sent_to_inbox (a TikTok draft), published. A slot that will not happen (missed, failed, cancelled)
    /// frees the variant: it goes back to approved and can be scheduled again.
    pub fn sync_variants_from_slots(&self) -> rusqlite::Result<usize> {
        let followed = self.conn.execute(
            "UPDATE variants SET status = CASE (SELECT state FROM slots WHERE slots.id = variants.slot_id)
                 WHEN 'planned' THEN 'scheduled' WHEN 'creating' THEN 'rendering' WHEN 'ready' THEN 'ready' WHEN 'sent_to_inbox' THEN 'sent_to_inbox' WHEN 'published' THEN 'published' END
             WHERE slot_id IS NOT NULL AND status != 'discarded'
               AND (SELECT state FROM slots WHERE slots.id = variants.slot_id) IN ('planned','creating','ready','sent_to_inbox','published')
               AND status != CASE (SELECT state FROM slots WHERE slots.id = variants.slot_id)
                 WHEN 'planned' THEN 'scheduled' WHEN 'creating' THEN 'rendering' WHEN 'ready' THEN 'ready' WHEN 'sent_to_inbox' THEN 'sent_to_inbox' WHEN 'published' THEN 'published' END",
            [],
        )?;
        let freed = self.conn.execute(
            "UPDATE variants SET status = 'approved', slot_id = NULL WHERE slot_id IS NOT NULL AND status != 'discarded'
               AND (SELECT state FROM slots WHERE slots.id = variants.slot_id) IN ('missed','failed','cancelled')",
            [],
        )?;
        Ok(followed + freed)
    }

    pub fn set_variant_status(&self, id: i64, status: &str) -> Result<(), String> {
        if !VARIANT_STATUSES.contains(&status) {
            return Err(format!("unknown variant status {status:?}"));
        }
        let n = self.conn.execute("UPDATE variants SET status = ?2 WHERE id = ?1", params![id, status]).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such variant.".into()) }
    }

    // ------------------------------------------------------------- ai jobs --

    pub fn create_ai_job(&self, workspace: i64, kind: &str, ref_id: Option<i64>, now: i64) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT INTO ai_jobs (kind, ref_id, state, created_at, updated_at, workspace_id) VALUES (?1, ?2, 'queued', ?3, ?3, ?4)",
            params![kind, ref_id, now, workspace],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_ai_job(&self, id: i64, state: &str, error: Option<&str>, now: i64) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE ai_jobs SET state = ?2, error = ?3, updated_at = ?4 WHERE id = ?1", params![id, state, error, now])?;
        Ok(())
    }

    /// Say which role and model run a job and what it works on.
    pub fn describe_ai_job(&self, id: i64, role: &str, provider: &str, model: &str, label: &str) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE ai_jobs SET role = ?2, provider = ?3, model = ?4, label = ?5 WHERE id = ?1", params![id, role, provider, model, label])?;
        Ok(())
    }

    /// The newest jobs, for the board.
    pub fn board_jobs(&self, workspace: i64, limit: i64) -> rusqlite::Result<Vec<BoardJob>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, state, error, role, provider, model, label, created_at, updated_at FROM ai_jobs WHERE workspace_id = ?2 ORDER BY id DESC LIMIT ?1",
        )?;
        stmt.query_map(params![limit, workspace], |r| {
            Ok(BoardJob { id: r.get(0)?, kind: r.get(1)?, state: r.get(2)?, error: r.get(3)?, role: r.get(4)?, provider: r.get(5)?, model: r.get(6)?, label: r.get(7)?, created_at: r.get(8)?, updated_at: r.get(9)? })
        })?
        .collect()
    }

    pub fn get_ai_job(&self, id: i64) -> rusqlite::Result<Option<AiJob>> {
        self.conn
            .query_row("SELECT id, kind, ref_id, state, error FROM ai_jobs WHERE id = ?1", [id], |r| {
                Ok(AiJob { id: r.get(0)?, kind: r.get(1)?, ref_id: r.get(2)?, state: r.get(3)?, error: r.get(4)? })
            })
            .optional()
    }

    /// A job still marked running or queued when the daemon starts was cut
    /// off; it fails with that reason and its template can be retried.
    pub fn recover_ai(&self, now: i64) -> rusqlite::Result<usize> {
        // A variant held by a scheduling that died with the daemon is free again.
        self.conn.execute("UPDATE variants SET status = 'approved' WHERE status = 'scheduling' AND slot_id IS NULL", [])?;
        self.conn.execute("UPDATE templates SET status = 'failed', error = 'Interrupted: pusherd stopped during the analysis.', updated_at = ?1 WHERE status = 'analyzing'", [now])?;
        self.conn.execute(
            "UPDATE ai_jobs SET state = 'failed', error = 'Interrupted: pusherd stopped before it finished.', updated_at = ?1 WHERE state IN ('queued', 'running')",
            [now],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DEFAULT_WORKSPACE;
    use pusher_core::models::{Assignment, Provider, Role, Usage};
    use serde_json::json;

    fn entry<'a>(role: &'a str, model: &'a str, usage: &'a Usage, error: Option<&'a str>, at: i64) -> UsageEntry<'a> {
        UsageEntry { at, role, provider: "claude", model, ref_kind: Some("template"), ref_id: Some(1), usage, error }
    }

    #[test]
    fn assignments_are_one_per_role_and_replaceable() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.assignments().unwrap().is_empty());
        let a = |p, m: &str| Assignment { role: Role::TemplateAnalyst, provider: p, model: m.into() };
        s.set_assignment(&a(Provider::Claude, "haiku")).unwrap();
        s.set_assignment(&Assignment { role: Role::Planner, provider: Provider::Opencode, model: "opencode/x".into() }).unwrap();
        s.set_assignment(&a(Provider::Opencode, "opencode/y")).unwrap();
        let got = s.assignments().unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.contains(&a(Provider::Opencode, "opencode/y")));
        // A row from a newer version this one cannot read is skipped, not fatal.
        s.conn.execute("INSERT INTO model_assignments VALUES ('future_role','claude','m')", []).unwrap();
        assert_eq!(s.assignments().unwrap().len(), 2);
        // The API-key era wrote `photos-creator|openai|...`: it reads as unassigned, and a Codex choice replaces it.
        s.put_raw_assignment("photos-creator", "openai", "gpt-image-2.6-flare");
        assert_eq!(s.assignments().unwrap().len(), 2);
        assert!(s.assignments().unwrap().iter().all(|a| a.role != Role::PhotosCreator));
        s.set_assignment(&Assignment { role: Role::PhotosCreator, provider: Provider::Codex, model: "gpt-6.1-sol".into() }).unwrap();
        assert_eq!(s.assignments().unwrap().iter().filter(|a| a.role == Role::PhotosCreator).count(), 1);
    }

    #[test]
    fn usage_is_summed_per_model_with_failures_and_unknown_cost_kept_honest() {
        let s = Store::open_in_memory().unwrap();
        let u = |i, o, c: Option<f64>| Usage { input_tokens: i, output_tokens: o, cache_read_tokens: 5, cache_write_tokens: 7, cost_usd: c, duration_ms: Some(1000) };
        s.record_usage(&entry("template_analyst", "haiku", &u(100, 10, Some(0.01)), None, 1000)).unwrap();
        s.record_usage(&entry("template_analyst", "haiku", &u(200, 20, Some(0.02)), None, 2000)).unwrap();
        s.record_usage(&entry("template_analyst", "haiku", &u(0, 0, None), Some("timeout"), 3000)).unwrap();
        s.record_usage(&entry("variant_writer", "opus", &u(1, 1, None), None, 4000)).unwrap();
        let all = s.usage_summary(0).unwrap();
        assert_eq!(all.len(), 2);
        let haiku = all.iter().find(|r| r.model == "haiku").unwrap();
        assert_eq!((haiku.calls, haiku.failures, haiku.input, haiku.output, haiku.duration_ms), (3, 1, 300, 30, 3000));
        assert!((haiku.cost_usd.unwrap() - 0.03).abs() < 1e-9);
        assert_eq!(all.iter().find(|r| r.model == "opus").unwrap().cost_usd, None, "no reported cost is not zero");
        assert_eq!(s.usage_summary(2500).unwrap().iter().map(|r| r.calls).sum::<i64>(), 2, "period filter");
        assert!(s.usage_summary(9999).unwrap().is_empty());
    }

    #[test]
    fn templates_keep_their_last_analysis_when_a_later_attempt_fails() {
        let s = Store::open_in_memory().unwrap();
        let id = s.create_template(DEFAULT_WORKSPACE, "Night montage", "fast cuts", &["/m/a.mp4".into(), "/m/b b.png".into()], 10).unwrap();
        let t = s.get_template(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.media.len(), t.analysis.is_none()), ("draft", 2, true));
        assert_eq!(t.media[1], "/m/b b.png");
        let analysis = json!({"summary": "fast", "rules": ["no text"]});
        s.set_template_state(id, "analyzed", Some(&analysis), None, 20).unwrap();
        s.set_template_state(id, "failed", None, Some("timeout"), 30).unwrap();
        let t = s.get_template(id).unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.error.as_deref(), t.analysis), ("failed", Some("timeout"), Some(analysis)));
        assert!(s.set_template_state(id, "bogus", None, None, 1).is_err());
        assert!(s.set_template_state(99, "draft", None, None, 1).is_err());
        assert_eq!(s.list_templates(DEFAULT_WORKSPACE).unwrap().len(), 1);
    }

    #[test]
    fn a_batch_of_variants_is_all_or_nothing_and_listed_per_template() {
        let mut s = Store::open_in_memory().unwrap();
        let a = s.create_template(DEFAULT_WORKSPACE, "A", "", &[], 1).unwrap();
        let b = s.create_template(DEFAULT_WORKSPACE, "B", "", &[], 1).unwrap();
        let ids = s.add_variants(a, &[("v1".into(), json!({"hook": "x"})), ("v2".into(), json!({}))], 5).unwrap();
        s.add_variants(b, &[("w1".into(), json!({}))], 5).unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(s.list_variants(DEFAULT_WORKSPACE, Some(a)).unwrap().len(), 2);
        assert_eq!(s.list_variants(DEFAULT_WORKSPACE, None).unwrap().len(), 3);
        assert_eq!(s.list_variants(DEFAULT_WORKSPACE, Some(a)).unwrap()[0].brief, json!({"hook": "x"}));
        // A batch that cannot be stored leaves nothing behind (unknown template).
        let before = s.list_variants(DEFAULT_WORKSPACE, None).unwrap().len();
        assert!(s.add_variants(999, &[("ok".into(), json!({}))], 5).is_err());
        assert_eq!(s.list_variants(DEFAULT_WORKSPACE, None).unwrap().len(), before);
        s.set_variant_status(ids[0], "approved").unwrap();
        assert!(s.set_variant_status(ids[0], "weird").is_err());
        assert!(s.set_variant_status(12345, "approved").is_err());
    }

    #[test]
    fn interrupted_ai_work_fails_loudly_on_restart_and_can_be_retried() {
        let s = Store::open_in_memory().unwrap();
        let t = s.create_template(DEFAULT_WORKSPACE, "T", "", &[], 1).unwrap();
        s.set_template_state(t, "analyzing", None, None, 2).unwrap();
        let job = s.create_ai_job(DEFAULT_WORKSPACE, "analyze_template", Some(t), 2).unwrap();
        s.set_ai_job(job, "running", None, 3).unwrap();
        let done = s.create_ai_job(DEFAULT_WORKSPACE, "generate_variants", Some(t), 2).unwrap();
        s.set_ai_job(done, "done", None, 3).unwrap();
        assert_eq!(s.recover_ai(10).unwrap(), 1);
        assert_eq!(s.get_ai_job(job).unwrap().unwrap().state, "failed");
        assert!(s.get_ai_job(job).unwrap().unwrap().error.unwrap().contains("Interrupted"));
        assert_eq!(s.get_ai_job(done).unwrap().unwrap().state, "done");
        assert_eq!(s.get_template(t).unwrap().unwrap().status, "failed");
    }

    #[test]
    fn daily_usage_splits_at_the_owners_midnight_and_groups_by_provider() {
        let s = Store::open_in_memory().unwrap();
        let u = |tokens: u64, cost: Option<f64>| Usage { input_tokens: tokens, cost_usd: cost, ..Usage::default() };
        let day = 86_400;
        // 23:30 and 00:30 UTC are the same local day at UTC-3 only for the first.
        s.record_usage(&entry("r", "m", &u(10, Some(0.5)), None, day * 10 + 23 * 3600 + 1800)).unwrap();
        s.record_usage(&entry("r", "m", &u(20, None), None, day * 11 + 1800)).unwrap();
        let utc = s.usage_daily(0, 0).unwrap();
        assert_eq!(utc.iter().map(|r| (r.0, r.2)).collect::<Vec<_>>(), [(10, 10), (11, 20)]);
        let local = s.usage_daily(0, -3 * 3600).unwrap();
        assert_eq!(local.iter().map(|r| (r.0, r.2)).collect::<Vec<_>>(), [(10, 30)], "both calls are the same day at UTC-3");
        assert_eq!(local[0].3, Some(0.5), "a missing cost does not zero the known one");
    }

    #[test]
    fn a_variant_follows_its_slot_and_is_freed_when_the_slot_will_not_happen() {
        let mut s = Store::open_in_memory().unwrap();
        let t = s.create_template(DEFAULT_WORKSPACE, "T", "", &[], 1).unwrap();
        let ids = s.add_variants(t, &[("v".into(), json!({"hook": "h"})), ("w".into(), json!({}))], 1).unwrap();
        s.conn.execute("INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES ('@a', 1, 1, 't', '/p', '/o', 'planned')", []).unwrap();
        let slot = s.conn.last_insert_rowid();
        s.link_variant_slot(ids[0], slot).unwrap();
        assert_eq!(s.get_variant(ids[0]).unwrap().unwrap().status, "scheduled");
        assert_eq!(s.variant_for_slot(slot).unwrap().unwrap().id, ids[0]);
        for (state, want) in [("creating", "rendering"), ("ready", "ready"), ("sent_to_inbox", "sent_to_inbox"), ("published", "published")] {
            s.conn.execute("UPDATE slots SET state = ?1", [state]).unwrap();
            s.sync_variants_from_slots().unwrap();
            assert_eq!(s.get_variant(ids[0]).unwrap().unwrap().status, want, "{state}");
        }
        assert_eq!(s.sync_variants_from_slots().unwrap(), 0, "nothing to do when already in step");
        s.conn.execute("UPDATE slots SET state = 'missed'", []).unwrap();
        s.sync_variants_from_slots().unwrap();
        let v = s.get_variant(ids[0]).unwrap().unwrap();
        assert_eq!((v.status.as_str(), v.slot_id), ("approved", None), "a missed slot frees the variant to be scheduled again");
        assert_eq!(s.get_variant(ids[1]).unwrap().unwrap().status, "draft", "an unrelated variant is untouched");
        s.set_variant_status(ids[1], "discarded").unwrap();
        s.link_variant_slot(ids[1], slot).unwrap();
        s.conn.execute("UPDATE variants SET status = 'discarded' WHERE id = ?1", [ids[1]]).unwrap();
        s.sync_variants_from_slots().unwrap();
        assert_eq!(s.get_variant(ids[1]).unwrap().unwrap().status, "discarded", "a discarded variant stays discarded");
    }

    #[test]
    fn photo_templates_keep_their_kind_and_layout_and_old_databases_gain_the_columns_once() {
        let s = Store::open_in_memory().unwrap();
        let v = s.create_template(DEFAULT_WORKSPACE, "Video", "", &[], 1).unwrap();
        assert_eq!(s.get_template(v).unwrap().map(|t| (t.kind, t.layout)), Some(("video".into(), None)));
        let layout = json!({"html": "<img src='{{photo1}}'>", "count": 1, "folder": "fit", "width": 1080, "height": 1920});
        let p = s.create_photo_template(DEFAULT_WORKSPACE, "Grid", "n", &["fit/a.png".into()], &layout, 2).unwrap();
        let t = s.get_template(p).unwrap().unwrap();
        assert_eq!((t.kind.as_str(), t.layout, t.media), ("photo", Some(layout), vec!["fit/a.png".to_owned()]));
        assert_eq!(s.list_templates(DEFAULT_WORKSPACE).unwrap().len(), 2);
        // An older database (no kind/layout) keeps its rows and gains the columns; migrating again changes nothing.
        s.conn.execute_batch("ALTER TABLE templates DROP COLUMN kind; ALTER TABLE templates DROP COLUMN layout;").unwrap();
        migrate(&s.conn).unwrap();
        migrate(&s.conn).unwrap();
        assert_eq!(s.get_template(v).unwrap().unwrap().kind, "video");
        assert_eq!(s.get_template(p).unwrap().unwrap().kind, "video", "a row from before the column reads as video");
        assert_eq!(s.list_templates(DEFAULT_WORKSPACE).unwrap().len(), 2);
    }

    #[test]
    fn a_variant_keeps_its_audio_settings_and_rows_from_before_read_as_no_audio() {
        let mut s = Store::open_in_memory().unwrap();
        let t = s.create_template(DEFAULT_WORKSPACE, "T", "", &[], 1).unwrap();
        let ids = s.add_variants(t, &[("a".into(), json!({"hook": "h"})), ("b".into(), json!({}))], 1).unwrap();
        assert_eq!(s.get_variant(ids[0]).unwrap().unwrap().audio, None);
        let audio = json!({"voice": {"file": "voiceovers/a.mp3", "words_file": "voiceovers/a.words.json"}, "captions": true});
        s.set_variant_audio(ids[0], Some(&audio)).unwrap();
        assert_eq!(s.get_variant(ids[0]).unwrap().unwrap().audio, Some(audio.clone()));
        assert_eq!(s.list_variants(DEFAULT_WORKSPACE, Some(t)).unwrap()[0].audio, Some(audio));
        assert_eq!(s.get_variant(ids[1]).unwrap().unwrap().audio, None, "another variant is untouched");
        s.set_variant_audio(ids[0], None).unwrap();
        assert_eq!(s.get_variant(ids[0]).unwrap().unwrap().audio, None);
        assert_eq!(s.set_variant_audio(99, None).unwrap_err(), "There is no such variant.");
        // A database from before the column keeps its rows (no audio) and gains the column once.
        s.conn.execute_batch("ALTER TABLE variants DROP COLUMN audio;").unwrap();
        migrate(&s.conn).unwrap();
        migrate(&s.conn).unwrap();
        let old = s.get_variant(ids[0]).unwrap().unwrap();
        assert_eq!((old.title.as_str(), old.audio), ("a", None));
        assert_eq!(s.list_variants(DEFAULT_WORKSPACE, None).unwrap().len(), 2);
    }
}
