//! The owner's social accounts, kept locally. This is a registry plus a
//! readiness card for the official TikTok connection: it never talks to TikTok.
//!
//! OAuth credentials are NOT stored in the database (its file is readable by
//! the user's other processes at 644). They live in `oauth/<id>.json`, mode
//! 600, and are never returned by a read: only whether they exist.

use super::Store;
use rusqlite::{OptionalExtension, params};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS accounts (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    handle     TEXT NOT NULL,
    network    TEXT NOT NULL DEFAULT 'tiktok',
    note       TEXT NOT NULL DEFAULT '',
    hue        INTEGER NOT NULL DEFAULT 0,
    auth_state TEXT NOT NULL DEFAULT 'not_configured',
    created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS accounts_handle ON accounts(lower(handle));
";

pub const MAX_HANDLE: usize = 64;
pub const MAX_NOTE: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: i64,
    pub handle: String,
    pub network: String,
    pub note: String,
    /// 0..=5, an index into the app's account colours.
    pub hue: i64,
    /// `not_configured` (no keys), `configured` (keys saved, authorization pending).
    pub auth_state: String,
}

/// `@name`: one word, no control characters, at most 64 characters.
pub fn normalize_handle(raw: &str) -> Result<String, String> {
    let name = raw.trim().trim_start_matches('@');
    if name.is_empty() || name.chars().count() + 1 > MAX_HANDLE {
        return Err(format!("The account name must be 1-{} characters.", MAX_HANDLE - 1));
    }
    if name.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '\\') {
        return Err("The account name cannot contain spaces or slashes.".into());
    }
    Ok(format!("@{name}"))
}

impl Store {
    pub fn add_account(&self, handle: &str, note: &str, hue: i64, now: i64) -> Result<i64, String> {
        let handle = normalize_handle(handle)?;
        if note.chars().count() > MAX_NOTE {
            return Err(format!("The note must be at most {MAX_NOTE} characters."));
        }
        self.conn
            .execute("INSERT INTO accounts (handle, note, hue, created_at) VALUES (?1, ?2, ?3, ?4)", params![handle, note.trim(), hue.rem_euclid(6), now])
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => format!("{handle} is already registered."),
                other => other.to_string(),
            })?;
        Ok(self.conn.last_insert_rowid())
    }

    fn account_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
        Ok(Account { id: r.get(0)?, handle: r.get(1)?, network: r.get(2)?, note: r.get(3)?, hue: r.get(4)?, auth_state: r.get(5)? })
    }

    pub fn list_accounts(&self) -> rusqlite::Result<Vec<Account>> {
        let mut stmt = self.conn.prepare("SELECT id, handle, network, note, hue, auth_state FROM accounts ORDER BY id")?;
        stmt.query_map([], Self::account_from)?.collect()
    }

    pub fn get_account(&self, id: i64) -> rusqlite::Result<Option<Account>> {
        self.conn.query_row("SELECT id, handle, network, note, hue, auth_state FROM accounts WHERE id = ?1", [id], Self::account_from).optional()
    }

    pub fn update_account(&self, id: i64, note: &str, hue: i64) -> Result<(), String> {
        if note.chars().count() > MAX_NOTE {
            return Err(format!("The note must be at most {MAX_NOTE} characters."));
        }
        let n = self.conn.execute("UPDATE accounts SET note = ?2, hue = ?3 WHERE id = ?1", params![id, note.trim(), hue.rem_euclid(6)]).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such account.".into()) }
    }

    pub fn set_auth_state(&self, id: i64, state: &str) -> Result<(), String> {
        if !["not_configured", "configured"].contains(&state) {
            return Err("unknown authorization state".into());
        }
        let n = self.conn.execute("UPDATE accounts SET auth_state = ?2 WHERE id = ?1", params![id, state]).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such account.".into()) }
    }

    /// Slots of this account that are still going to happen.
    pub fn open_slots_for(&self, handle: &str) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM slots WHERE account = ?1 AND state IN ('planned','creating','ready')",
            [handle],
            |r| r.get(0),
        )
    }

    pub fn remove_account(&self, id: i64) -> Result<(), String> {
        let account = self.get_account(id).map_err(|e| e.to_string())?.ok_or("There is no such account.")?;
        let open = self.open_slots_for(&account.handle).map_err(|e| e.to_string())?;
        if open > 0 {
            return Err(format!("{} has {open} planned slot(s). Cancel or move them first.", account.handle));
        }
        self.conn.execute("DELETE FROM accounts WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_normalised_validated_and_unique_ignoring_case() {
        assert_eq!(normalize_handle("  @Cuenta.Uno ").unwrap(), "@Cuenta.Uno");
        assert_eq!(normalize_handle("clips").unwrap(), "@clips");
        for bad in ["", "@", "a b", "a/b", "a\\b", "a\nb", &"x".repeat(64)] {
            assert!(normalize_handle(bad).is_err(), "{bad:?}");
        }
        let s = Store::open_in_memory().unwrap();
        s.add_account("@Cuenta1", "main", 2, 1).unwrap();
        assert_eq!(s.add_account("cuenta1", "", 0, 2).unwrap_err(), "@cuenta1 is already registered.");
        assert_eq!(s.list_accounts().unwrap().len(), 1);
        assert_eq!(s.list_accounts().unwrap()[0].auth_state, "not_configured");
    }

    #[test]
    fn notes_colours_and_auth_state_are_bounded_and_per_account() {
        let s = Store::open_in_memory().unwrap();
        let a = s.add_account("a", "", 9, 1).unwrap();
        assert_eq!(s.get_account(a).unwrap().unwrap().hue, 3, "colours wrap into 0..=5");
        s.update_account(a, "  notes  ", 1).unwrap();
        assert_eq!(s.get_account(a).unwrap().unwrap().note, "notes");
        assert!(s.update_account(a, &"n".repeat(501), 1).is_err());
        assert!(s.update_account(99, "", 1).is_err());
        s.set_auth_state(a, "configured").unwrap();
        assert!(s.set_auth_state(a, "linked").is_err(), "linking is not implemented, so it cannot be claimed");
        assert_eq!(s.get_account(a).unwrap().unwrap().auth_state, "configured");
    }

    #[test]
    fn an_account_with_planned_slots_cannot_be_removed() {
        let s = Store::open_in_memory().unwrap();
        let a = s.add_account("@a", "", 0, 1).unwrap();
        s.conn.execute("INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES ('@a', 1, 1, 't', '/p', '/o', 'planned')", []).unwrap();
        assert!(s.remove_account(a).unwrap_err().contains("1 planned slot"));
        s.conn.execute("UPDATE slots SET state = 'published'", []).unwrap();
        s.remove_account(a).unwrap();
        assert!(s.get_account(a).unwrap().is_none());
        assert!(s.remove_account(a).is_err());
    }
}
