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

/// Profile columns added after the registry shipped.
pub(super) fn migrate(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    let have: Vec<String> = conn.prepare("PRAGMA table_info(accounts)")?.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<_, _>>()?;
    for (name, ty) in [("open_id", "TEXT"), ("display_name", "TEXT"), ("avatar_url", "TEXT"), ("followers", "INTEGER"), ("following", "INTEGER"),
        ("likes", "INTEGER"), ("videos", "INTEGER"), ("scopes", "TEXT"), ("linked_at", "INTEGER"), ("stats_at", "INTEGER")] {
        if !have.iter().any(|c| c == name) {
            conn.execute(&format!("ALTER TABLE accounts ADD COLUMN {name} {ty}"), [])?;
        }
    }
    Ok(())
}

const COLUMNS: &str = "id, handle, network, note, hue, auth_state, open_id, display_name, avatar_url, followers, following, likes, videos, scopes, linked_at, stats_at";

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
    /// `not_configured` (no keys), `configured` (keys saved, not linked),
    /// `linked`, or `needs_relink` (TikTok no longer honours the stored token).
    pub auth_state: String,
    pub open_id: Option<String>,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub followers: Option<i64>,
    pub following: Option<i64>,
    pub likes: Option<i64>,
    pub videos: Option<i64>,
    pub scopes: Option<String>,
    pub linked_at: Option<i64>,
    pub stats_at: Option<i64>,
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
        Ok(Account {
            id: r.get(0)?, handle: r.get(1)?, network: r.get(2)?, note: r.get(3)?, hue: r.get(4)?, auth_state: r.get(5)?,
            open_id: r.get(6)?, display_name: r.get(7)?, avatar_url: r.get(8)?, followers: r.get(9)?, following: r.get(10)?,
            likes: r.get(11)?, videos: r.get(12)?, scopes: r.get(13)?, linked_at: r.get(14)?, stats_at: r.get(15)?,
        })
    }

    pub fn list_accounts(&self) -> rusqlite::Result<Vec<Account>> {
        let mut stmt = self.conn.prepare(&format!("SELECT {COLUMNS} FROM accounts ORDER BY id"))?;
        stmt.query_map([], Self::account_from)?.collect()
    }

    pub fn get_account(&self, id: i64) -> rusqlite::Result<Option<Account>> {
        self.conn.query_row(&format!("SELECT {COLUMNS} FROM accounts WHERE id = ?1"), [id], Self::account_from).optional()
    }

    pub fn update_account(&self, id: i64, note: &str, hue: i64) -> Result<(), String> {
        if note.chars().count() > MAX_NOTE {
            return Err(format!("The note must be at most {MAX_NOTE} characters."));
        }
        let n = self.conn.execute("UPDATE accounts SET note = ?2, hue = ?3 WHERE id = ?1", params![id, note.trim(), hue.rem_euclid(6)]).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such account.".into()) }
    }

    pub fn set_auth_state(&self, id: i64, state: &str) -> Result<(), String> {
        if !["not_configured", "configured", "linked", "needs_relink"].contains(&state) {
            return Err("unknown authorization state".into());
        }
        let n = self.conn.execute("UPDATE accounts SET auth_state = ?2 WHERE id = ?1", params![id, state]).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such account.".into()) }
    }

    /// The account another row already links to this TikTok user, if any.
    pub fn account_with_open_id(&self, open_id: &str) -> rusqlite::Result<Option<Account>> {
        self.conn.query_row(&format!("SELECT {COLUMNS} FROM accounts WHERE open_id = ?1 AND auth_state IN ('linked','needs_relink')"), [open_id], Self::account_from).optional()
    }

    /// Record a completed link: state, who the account is, what was granted.
    pub fn set_linked(&self, id: i64, p: &pusher_core::tiktok::Profile, scopes: &str, now: i64) -> Result<(), String> {
        let n = self.conn.execute(
            "UPDATE accounts SET auth_state = 'linked', open_id = ?2, display_name = ?3, avatar_url = ?4, followers = ?5, following = ?6,
             likes = ?7, videos = ?8, scopes = ?9, linked_at = ?10, stats_at = ?10 WHERE id = ?1",
            params![id, p.open_id, p.display_name, p.avatar_url, p.followers, p.following, p.likes, p.videos, scopes, now],
        ).map_err(|e| e.to_string())?;
        if n == 1 { Ok(()) } else { Err("There is no such account.".into()) }
    }

    /// Fresh numbers for an account that is already linked. A field TikTok
    /// did not send keeps its last value rather than turning into zero.
    pub fn set_profile(&self, id: i64, p: &pusher_core::tiktok::Profile, now: i64) -> Result<(), String> {
        self.conn.execute(
            "UPDATE accounts SET display_name = CASE WHEN ?2 = '' THEN display_name ELSE ?2 END, avatar_url = CASE WHEN ?3 = '' THEN avatar_url ELSE ?3 END,
             followers = COALESCE(?4, followers), following = COALESCE(?5, following), likes = COALESCE(?6, likes), videos = COALESCE(?7, videos), stats_at = ?8 WHERE id = ?1",
            params![id, p.display_name, p.avatar_url, p.followers, p.following, p.likes, p.videos, now],
        ).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Back to "keys saved": the profile is forgotten, the keys stay.
    pub fn set_unlinked(&self, id: i64) -> Result<(), String> {
        self.conn.execute(
            "UPDATE accounts SET auth_state = 'configured', open_id = NULL, display_name = NULL, avatar_url = NULL, followers = NULL, following = NULL,
             likes = NULL, videos = NULL, scopes = NULL, linked_at = NULL, stats_at = NULL WHERE id = ?1",
            [id],
        ).map(|_| ()).map_err(|e| e.to_string())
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
        let tx = self.conn.unchecked_transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM workspace_accounts WHERE account_id = ?1", [id]).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM accounts WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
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
        assert!(s.set_auth_state(a, "published").is_err(), "unknown states are refused");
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

    #[test]
    fn a_link_records_the_profile_keeps_old_numbers_when_a_field_is_missing_and_unlinks_cleanly() {
        use pusher_core::tiktok::Profile;
        let s = Store::open_in_memory().unwrap();
        let a = s.add_account("@a", "", 0, 1).unwrap();
        let b = s.add_account("@b", "", 0, 1).unwrap();
        let p = Profile { open_id: "o-1".into(), display_name: "Cuenta Uno".into(), avatar_url: "https://x/a.jpg".into(), followers: Some(1000), videos: Some(7), ..Profile::default() };
        s.set_linked(a, &p, "user.info.basic,user.info.stats", 50).unwrap();
        let acc = s.get_account(a).unwrap().unwrap();
        assert_eq!((acc.auth_state.as_str(), acc.display_name.as_deref(), acc.followers, acc.linked_at, acc.following), ("linked", Some("Cuenta Uno"), Some(1000), Some(50), None));
        assert_eq!(s.account_with_open_id("o-1").unwrap().unwrap().id, a);
        assert!(s.account_with_open_id("o-2").unwrap().is_none());
        // A later refresh that lacks the follower count does not turn it into zero.
        s.set_profile(a, &Profile { display_name: "Renamed".into(), videos: Some(8), ..Profile::default() }, 90).unwrap();
        let acc = s.get_account(a).unwrap().unwrap();
        assert_eq!((acc.display_name.as_deref(), acc.followers, acc.videos, acc.stats_at, acc.avatar_url.as_deref()), (Some("Renamed"), Some(1000), Some(8), Some(90), Some("https://x/a.jpg")));
        s.set_unlinked(a).unwrap();
        let acc = s.get_account(a).unwrap().unwrap();
        assert_eq!((acc.auth_state.as_str(), acc.open_id, acc.followers, acc.display_name), ("configured", None, None, None));
        assert!(s.account_with_open_id("o-1").unwrap().is_none());
        let _ = b;
    }

    #[test]
    fn a_database_from_before_profiles_gains_the_columns_and_keeps_its_accounts() {
        let path = std::env::temp_dir().join(format!("pusher-acc-legacy-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let c = rusqlite::Connection::open(&path).unwrap();
            c.execute_batch("CREATE TABLE accounts (id INTEGER PRIMARY KEY AUTOINCREMENT, handle TEXT NOT NULL, network TEXT NOT NULL DEFAULT 'tiktok', note TEXT NOT NULL DEFAULT '', hue INTEGER NOT NULL DEFAULT 0, auth_state TEXT NOT NULL DEFAULT 'not_configured', created_at INTEGER NOT NULL);
                 INSERT INTO accounts (handle, created_at) VALUES ('@old', 1);").unwrap();
        }
        let s = Store::open(&path).unwrap();
        let acc = s.list_accounts().unwrap();
        assert_eq!((acc.len(), acc[0].handle.as_str(), acc[0].followers), (1, "@old", None));
        s.set_linked(acc[0].id, &pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() }, "user.info.basic", 5).unwrap();
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }
}
