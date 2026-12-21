//! Workspaces: several projects at once, each with its own templates,
//! variants, plans and calendar. Accounts are global and linked to the
//! workspaces that use them; posting rules per account still see every
//! workspace, so two projects can never post to one account at a clash.
//!
//! Rows carry `workspace_id` on `templates`, `ai_jobs` and `slots`. Variants
//! follow their template, plans their AI job, publishes their slot.

use super::{Account, Store};
use rusqlite::{Connection, OptionalExtension, params};

/// The workspace every database starts with. Rows from before workspaces
/// belong to it, and a request without `workspace` means it.
pub const DEFAULT: i64 = 1;
pub const MAX_NAME: usize = 80;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspaces (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    root       TEXT,
    created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS workspaces_name ON workspaces(lower(name));
CREATE TABLE IF NOT EXISTS workspace_accounts (
    workspace_id INTEGER NOT NULL REFERENCES workspaces(id),
    account_id   INTEGER NOT NULL REFERENCES accounts(id),
    PRIMARY KEY (workspace_id, account_id)
);
";

const SCOPED: [&str; 3] = ["templates", "ai_jobs", "slots"];

/// Bring any earlier database into workspaces, in one transaction: the
/// default workspace, `workspace_id` on scoped tables (existing rows land in
/// the default one), and every existing account linked to it. Opening again
/// changes nothing.
pub(super) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let existed: bool = tx.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'workspaces'", [], |r| r.get::<_, i64>(0))? > 0;
    tx.execute_batch(SCHEMA)?;
    for table in SCOPED {
        let have: Vec<String> = tx.prepare(&format!("PRAGMA table_info({table})"))?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
        if !have.iter().any(|c| c == "workspace_id") {
            tx.execute(&format!("ALTER TABLE {table} ADD COLUMN workspace_id INTEGER NOT NULL DEFAULT {DEFAULT}"), [])?;
        }
        tx.execute(&format!("CREATE INDEX IF NOT EXISTS {table}_workspace ON {table}(workspace_id)"), [])?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO workspaces (id, name, root, created_at) VALUES (?1, 'Default', NULL, CAST(strftime('%s','now') AS INTEGER))",
        [DEFAULT],
    )?;
    if !existed {
        tx.execute("INSERT OR IGNORE INTO workspace_accounts (workspace_id, account_id) SELECT ?1, id FROM accounts", [DEFAULT])?;
    }
    tx.commit()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    /// `None`: the data directory itself (the default workspace keeps the
    /// paths it had before workspaces existed).
    pub root: Option<String>,
    pub created_at: i64,
}

/// What a row id can name, for ownership checks.
#[derive(Debug, Clone, Copy)]
pub enum Owned {
    Template,
    Variant,
    AiJob,
    Slot,
    Campaign,
    Experiment,
}

fn clean_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("The workspace name must be 1-{MAX_NAME} characters on one line."));
    }
    Ok(name.to_owned())
}

fn name_taken(e: rusqlite::Error, name: &str) -> String {
    match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => format!("A workspace named {name:?} already exists."),
        other => other.to_string(),
    }
}

impl Store {
    pub fn create_workspace(&self, name: &str, root: Option<&str>, now: i64) -> Result<i64, String> {
        let name = clean_name(name)?;
        self.conn
            .execute("INSERT INTO workspaces (name, root, created_at) VALUES (?1, ?2, ?3)", params![name, root, now])
            .map_err(|e| name_taken(e, &name))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Set where a workspace keeps its files (once its id is known).
    pub fn set_workspace_root(&self, id: i64, root: &str) -> Result<(), String> {
        self.conn.execute("UPDATE workspaces SET root = ?2 WHERE id = ?1", params![id, root]).map(|_| ()).map_err(|e| e.to_string())
    }

    fn workspace_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Workspace> {
        Ok(Workspace { id: r.get(0)?, name: r.get(1)?, root: r.get(2)?, created_at: r.get(3)? })
    }

    pub fn list_workspaces(&self) -> rusqlite::Result<Vec<Workspace>> {
        let mut stmt = self.conn.prepare("SELECT id, name, root, created_at FROM workspaces ORDER BY id")?;
        stmt.query_map([], Self::workspace_from)?.collect()
    }

    pub fn get_workspace(&self, id: i64) -> rusqlite::Result<Option<Workspace>> {
        self.conn.query_row("SELECT id, name, root, created_at FROM workspaces WHERE id = ?1", [id], Self::workspace_from).optional()
    }

    pub fn rename_workspace(&self, id: i64, name: &str) -> Result<(), String> {
        let name = clean_name(name)?;
        let n = self.conn.execute("UPDATE workspaces SET name = ?2 WHERE id = ?1", params![id, name]).map_err(|e| name_taken(e, &name))?;
        if n == 1 { Ok(()) } else { Err("There is no such workspace.".into()) }
    }

    /// Remove an empty workspace. Never deletes content: refused while it has
    /// templates, slots or AI work other than connection tests (those move to
    /// the default workspace). Its account links go; the accounts stay.
    pub fn remove_workspace(&self, id: i64) -> Result<(), String> {
        if id == DEFAULT {
            return Err("The default workspace cannot be removed.".into());
        }
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        if tx.query_row("SELECT COUNT(*) FROM workspaces WHERE id = ?1", [id], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())? == 0 {
            return Err("There is no such workspace.".into());
        }
        let count = |sql: &str| tx.query_row(sql, [id], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string());
        let (templates, slots, work) = (
            count("SELECT COUNT(*) FROM templates WHERE workspace_id = ?1")?,
            count("SELECT COUNT(*) FROM slots WHERE workspace_id = ?1")?,
            count("SELECT COUNT(*) FROM ai_jobs WHERE workspace_id = ?1 AND kind != 'test_model'")?,
        );
        if templates + slots + work > 0 {
            return Err(format!("This workspace still has {templates} template(s), {slots} slot(s) and {work} AI job(s). It can only be removed when empty."));
        }
        tx.execute("UPDATE ai_jobs SET workspace_id = ?2 WHERE workspace_id = ?1", params![id, DEFAULT]).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM workspace_accounts WHERE workspace_id = ?1", [id]).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM workspaces WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    // ------------------------------------------------------------- accounts --

    pub fn link_account(&self, workspace: i64, account: i64) -> Result<(), String> {
        self.get_workspace(workspace).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
        self.get_account(account).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
        self.conn
            .execute("INSERT OR IGNORE INTO workspace_accounts (workspace_id, account_id) VALUES (?1, ?2)", params![workspace, account])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Refused while this workspace still has slots of the account to come.
    pub fn unlink_account(&self, workspace: i64, account: i64) -> Result<(), String> {
        let a = self.get_account(account).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
        let open: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM slots WHERE workspace_id = ?1 AND account = ?2 AND state IN ('planned','creating','ready')",
                params![workspace, a.handle],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if open > 0 {
            return Err(format!("{} has {open} planned slot(s) in this workspace. Cancel or move them first.", a.handle));
        }
        let n = self
            .conn
            .execute("DELETE FROM workspace_accounts WHERE workspace_id = ?1 AND account_id = ?2", params![workspace, account])
            .map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err(format!("{} is not linked to this workspace.", a.handle)) }
    }

    pub fn is_linked(&self, workspace: i64, account: i64) -> rusqlite::Result<bool> {
        self.conn
            .query_row("SELECT COUNT(*) FROM workspace_accounts WHERE workspace_id = ?1 AND account_id = ?2", params![workspace, account], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
    }

    /// The accounts linked to a workspace, oldest first.
    pub fn linked_accounts(&self, workspace: i64) -> rusqlite::Result<Vec<Account>> {
        Ok(self.list_accounts()?.into_iter().filter(|a| self.is_linked(workspace, a.id).unwrap_or(false)).collect())
    }

    pub fn account_workspaces(&self, account: i64) -> rusqlite::Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT workspace_id FROM workspace_accounts WHERE account_id = ?1 ORDER BY workspace_id")?;
        stmt.query_map([account], |r| r.get(0))?.collect()
    }

    /// The registered account behind a handle, if it is linked to the workspace.
    pub fn linked_account_by_handle(&self, workspace: i64, handle: &str) -> Result<Account, String> {
        let a = self.account_by_handle(handle).map_err(|e| e.to_string())?.ok_or_else(|| format!("{} is not a registered account.", handle.trim()))?;
        if !self.is_linked(workspace, a.id).map_err(|e| e.to_string())? {
            return Err(format!("{} is not linked to this workspace.", a.handle));
        }
        Ok(a)
    }

    // ------------------------------------------------------------ ownership --

    /// The workspace a row belongs to; `None` if there is no such row.
    pub fn owner(&self, kind: Owned, id: i64) -> rusqlite::Result<Option<i64>> {
        let sql = match kind {
            Owned::Template => "SELECT workspace_id FROM templates WHERE id = ?1",
            Owned::Variant => "SELECT t.workspace_id FROM variants v JOIN templates t ON t.id = v.template_id WHERE v.id = ?1",
            Owned::AiJob => "SELECT workspace_id FROM ai_jobs WHERE id = ?1",
            Owned::Slot => "SELECT workspace_id FROM slots WHERE id = ?1",
            Owned::Campaign => "SELECT workspace_id FROM campaigns WHERE id = ?1",
            Owned::Experiment => "SELECT workspace_id FROM experiments WHERE id = ?1",
        };
        self.conn.query_row(sql, [id], |r| r.get(0)).optional()
    }

    /// Whether `id` exists in this workspace. A row of another workspace is
    /// treated exactly like a missing one.
    pub fn owns(&self, workspace: i64, kind: Owned, id: i64) -> rusqlite::Result<bool> {
        Ok(self.owner(kind, id)? == Some(workspace))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pusher_core::slots::NewSlot;

    fn slot(account: &str, at: i64) -> NewSlot {
        NewSlot { account: account.into(), at, local_hour: 10, title: "t".into(), project_dir: "/p".into(), output: "/o.mp4".into() }
    }

    #[test]
    fn a_new_database_has_only_the_default_workspace() {
        let s = Store::open_in_memory().unwrap();
        let all = s.list_workspaces().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].id, all[0].name.as_str(), all[0].root.as_deref()), (DEFAULT, "Default", None));
    }

    #[test]
    fn workspaces_are_created_renamed_and_named_uniquely_ignoring_case() {
        let s = Store::open_in_memory().unwrap();
        let w = s.create_workspace("  Cocina ", Some("/data/cocina"), 5).unwrap();
        assert_eq!(s.get_workspace(w).unwrap().unwrap(), Workspace { id: w, name: "Cocina".into(), root: Some("/data/cocina".into()), created_at: 5 });
        assert_eq!(s.create_workspace("cocina", None, 6).unwrap_err(), "A workspace named \"cocina\" already exists.");
        for bad in ["", "  ", "a\nb", &"x".repeat(MAX_NAME + 1)] {
            assert_eq!(s.create_workspace(bad, None, 7).unwrap_err(), "The workspace name must be 1-80 characters on one line.", "{bad:?}");
        }
        s.rename_workspace(w, "Viajes").unwrap();
        assert_eq!(s.get_workspace(w).unwrap().unwrap().name, "Viajes");
        assert_eq!(s.rename_workspace(w, "default").unwrap_err(), "A workspace named \"default\" already exists.");
        assert_eq!(s.rename_workspace(99, "x").unwrap_err(), "There is no such workspace.");
        assert_eq!(s.list_workspaces().unwrap().len(), 2);
    }

    #[test]
    fn accounts_link_to_chosen_workspaces_and_unlinking_waits_for_planned_slots() {
        let s = Store::open_in_memory().unwrap();
        let w = s.create_workspace("Cocina", None, 1).unwrap();
        let a = s.add_account("@chef", "", 0, 1).unwrap();
        assert!(!s.is_linked(w, a).unwrap());
        s.link_account(w, a).unwrap();
        s.link_account(w, a).unwrap(); // idempotent
        assert_eq!(s.account_workspaces(a).unwrap(), vec![w]);
        assert_eq!(s.linked_accounts(w).unwrap().iter().map(|x| x.id).collect::<Vec<_>>(), vec![a]);
        assert!(s.linked_accounts(DEFAULT).unwrap().is_empty());
        assert_eq!(s.linked_account_by_handle(DEFAULT, "@chef").unwrap_err(), "@chef is not linked to this workspace.");
        assert_eq!(s.linked_account_by_handle(w, "@chef").unwrap().id, a);
        assert_eq!(s.link_account(99, a).unwrap_err(), "There is no such workspace.");
        assert_eq!(s.link_account(w, 99).unwrap_err(), "There is no such account.");

        let id = s.add_slot(w, &slot("@chef", 100)).unwrap();
        assert_eq!(s.unlink_account(w, a).unwrap_err(), "@chef has 1 planned slot(s) in this workspace. Cancel or move them first.");
        assert!(s.is_linked(w, a).unwrap(), "a refused unlink changes nothing");
        s.transition_slot(id, pusher_core::slots::SlotState::Cancelled, None).unwrap();
        s.unlink_account(w, a).unwrap();
        assert!(s.account_workspaces(a).unwrap().is_empty());
        assert_eq!(s.unlink_account(w, a).unwrap_err(), "@chef is not linked to this workspace.");
    }

    #[test]
    fn rows_belong_to_one_workspace_and_variants_follow_their_template() {
        let mut s = Store::open_in_memory().unwrap();
        let w = s.create_workspace("Cocina", None, 1).unwrap();
        let t = s.create_template(w, "t", "", &[], 1).unwrap();
        let v = s.add_variants(t, &[("v".into(), serde_json::json!({}))], 1).unwrap()[0];
        let j = s.create_ai_job(w, "chat_plan", None, 1).unwrap();
        let sl = s.add_slot(w, &slot("@x", 5)).unwrap();
        for (kind, id) in [(Owned::Template, t), (Owned::Variant, v), (Owned::AiJob, j), (Owned::Slot, sl)] {
            assert!(s.owns(w, kind, id).unwrap(), "{kind:?}");
            assert!(!s.owns(DEFAULT, kind, id).unwrap(), "{kind:?}");
        }
        assert_eq!(s.owner(Owned::Slot, 999).unwrap(), None);
        assert!(s.list_templates(DEFAULT).unwrap().is_empty());
        assert_eq!(s.list_templates(w).unwrap().len(), 1);
        assert_eq!(s.list_variants(w, None).unwrap().len(), 1);
        assert!(s.list_variants(DEFAULT, None).unwrap().is_empty());
        assert_eq!(s.list_slots_in(w).unwrap().len(), 1);
        assert!(s.list_slots_in(DEFAULT).unwrap().is_empty());
        assert_eq!(s.list_slots().unwrap().len(), 1, "the scheduler and the rules still see every workspace");
        assert_eq!(s.board_jobs(w, 10).unwrap().len(), 1);
        assert!(s.board_jobs(DEFAULT, 10).unwrap().is_empty());
    }

    #[test]
    fn only_an_empty_workspace_can_be_removed_and_nothing_else_is_deleted() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.remove_workspace(DEFAULT).unwrap_err(), "The default workspace cannot be removed.");
        assert_eq!(s.remove_workspace(42).unwrap_err(), "There is no such workspace.");
        let w = s.create_workspace("Cocina", None, 1).unwrap();
        let a = s.add_account("@chef", "", 0, 1).unwrap();
        s.link_account(w, a).unwrap();
        let t = s.create_template(w, "t", "", &[], 1).unwrap();
        assert_eq!(s.remove_workspace(w).unwrap_err(), "This workspace still has 1 template(s), 0 slot(s) and 0 AI job(s). It can only be removed when empty.");
        assert!(s.get_workspace(w).unwrap().is_some());
        assert!(s.get_template(t).unwrap().is_some());

        let empty = s.create_workspace("Vacío", None, 1).unwrap();
        s.link_account(empty, a).unwrap();
        let test = s.create_ai_job(empty, "test_model", None, 1).unwrap();
        s.remove_workspace(empty).unwrap();
        assert!(s.get_workspace(empty).unwrap().is_none());
        assert_eq!(s.account_workspaces(a).unwrap(), vec![w], "the account stays, linked where it was");
        assert!(s.get_account(a).unwrap().is_some());
        assert_eq!(s.owner(Owned::AiJob, test).unwrap(), Some(DEFAULT), "a connection test is kept, in the default workspace");
    }

    #[test]
    fn removing_an_account_removes_its_links() {
        let s = Store::open_in_memory().unwrap();
        let w = s.create_workspace("Cocina", None, 1).unwrap();
        let a = s.add_account("@chef", "", 0, 1).unwrap();
        s.link_account(w, a).unwrap();
        s.remove_account(a).unwrap();
        assert!(s.linked_accounts(w).unwrap().is_empty());
        assert!(s.account_workspaces(a).unwrap().is_empty());
    }

    #[test]
    fn a_migration_that_fails_part_way_changes_nothing() {
        let path = std::env::temp_dir().join(format!("pusher-ws-atomic-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let schema = |c: &Connection| -> Vec<String> {
            c.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
        };
        let before = {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(super::super::SCHEMA).unwrap();
            c.execute_batch(super::super::ai::SCHEMA).unwrap();
            c.execute_batch(super::super::accounts::SCHEMA).unwrap();
            // The index the migration creates for slots is already taken by a table.
            c.execute_batch("CREATE TABLE slots_workspace (x INTEGER);").unwrap();
            schema(&c)
        };
        assert!(Store::open(&path).is_err());
        let c = Connection::open(&path).unwrap();
        let after = schema(&c);
        let has_ws = |t: &str| c.prepare(&format!("PRAGMA table_info({t})")).unwrap().query_map([], |r| r.get::<_, String>(1)).unwrap().any(|n| n.unwrap() == "workspace_id");
        assert!(!has_ws("templates") && !has_ws("ai_jobs") && !has_ws("slots"), "no column was left behind");
        assert!(!after.iter().any(|s| s.contains("CREATE TABLE workspaces")), "no workspaces table");
        assert_eq!(after.iter().filter(|s| s.contains("workspace")).count(), before.iter().filter(|s| s.contains("workspace")).count());
        drop(c);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    #[test]
    fn a_database_from_before_workspaces_moves_whole_into_the_default_one_once() {
        let path = std::env::temp_dir().join(format!("pusher-ws-migrate-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            // The schema as it shipped before workspaces, with some content.
            let c = Connection::open(&path).unwrap();
            c.execute_batch(super::super::SCHEMA).unwrap();
            c.execute_batch(super::super::ai::SCHEMA).unwrap();
            c.execute_batch(super::super::plans::SCHEMA).unwrap();
            c.execute_batch(super::super::accounts::SCHEMA).unwrap();
            c.execute_batch(
                "INSERT INTO accounts (handle, created_at) VALUES ('@uno', 1), ('@dos', 1);
                 INSERT INTO templates (name, status, created_at, updated_at) VALUES ('old', 'draft', 1, 1);
                 INSERT INTO variants (template_id, title, brief, status, created_at) VALUES (1, 'v', '{}', 'approved', 1);
                 INSERT INTO ai_jobs (kind, state, created_at, updated_at) VALUES ('chat_plan', 'done', 1, 1);
                 INSERT INTO plans (job_id, reply, proposals, time_zone, created_at) VALUES (1, 'r', '[]', 'UTC', 1);
                 INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES ('@uno', 9, 1, 's', '/p', '/o', 'planned');",
            )
            .unwrap();
        }
        for _ in 0..2 {
            let s = Store::open(&path).unwrap();
            let all = s.list_workspaces().unwrap();
            assert_eq!(all.len(), 1, "opening again adds nothing");
            assert_eq!((all[0].id, all[0].name.as_str(), all[0].root.as_deref()), (DEFAULT, "Default", None));
            assert_eq!(s.linked_accounts(DEFAULT).unwrap().iter().map(|a| a.handle.as_str()).collect::<Vec<_>>(), vec!["@uno", "@dos"]);
            assert_eq!(s.list_templates(DEFAULT).unwrap().len(), 1);
            assert_eq!(s.list_variants(DEFAULT, None).unwrap().len(), 1);
            assert_eq!(s.list_slots_in(DEFAULT).unwrap().len(), 1);
            assert!(s.owns(DEFAULT, Owned::AiJob, 1).unwrap());
            assert!(s.get_plan(1).unwrap().is_some());
        }
        // A later account is not linked anywhere by a reopen.
        {
            let s = Store::open(&path).unwrap();
            let tres = s.add_account("@tres", "", 0, 2).unwrap();
            drop(s);
            let s = Store::open(&path).unwrap();
            assert!(s.account_workspaces(tres).unwrap().is_empty());
        }
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }
}
