//! Chat sessions persisted on disk (one JSON file in the Pusher data dir).

use crate::persist::Saver;
use pusher_core::creative::VisualMode;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredMsg {
    pub from_user: bool,
    pub text: String,
    /// Snapshot of the agent's activity cards for this reply (older files have none).
    pub card: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatSession {
    pub id: u64,
    pub title: String,
    custom_title: bool,
    visual_mode: VisualMode,
    pub updated: u64,
    pub messages: Vec<StoredMsg>,
}

pub struct Store {
    pub sessions: Vec<ChatSession>,
    /// History is still being read from disk; nothing may be written until it is.
    loading: bool,
    /// Writes happen here, off the UI thread, a moment after the last change.
    saver: Saver<Vec<ChatSession>>,
}

pub const NEW_TITLE: &str = "New chat";

/// Title from the first user message: first line, trimmed to 36 chars.
pub fn derive_title(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return NEW_TITLE.to_string();
    }
    let mut title: String = line.chars().take(36).collect();
    if line.chars().count() > 36 {
        title.push('…');
    }
    title
}

/// "now", "5m", "3h", "yesterday", "4d".
pub fn relative(now: u64, then: u64) -> String {
    let d = now.saturating_sub(then);
    match d {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86_399 => format!("{}h", d / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => format!("{}d", d / 86_400),
    }
}

impl Store {
    /// Read the history at `path`; a missing or unreadable file gives no sessions.
    /// Blocking: run it off the UI thread.
    pub fn read(path: &std::path::Path) -> Vec<ChatSession> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("sessions").and_then(|s| s.as_array().cloned()))
            .map(|arr| arr.iter().filter_map(parse_session).collect())
            .unwrap_or_default()
    }

    fn with_sessions(path: PathBuf, sessions: Vec<ChatSession>, loading: bool) -> Self {
        let saver = Saver::new(SAVE_DELAY, SAVE_MAX_WAIT, move |sessions: Vec<ChatSession>| {
            if let Err(e) = write_sessions(&path, &sessions) {
                eprintln!("[pusher] could not save the chat history to {}: {e}", path.display());
            }
        });
        Self { sessions, loading, saver }
    }

    /// Load from `path`; a missing or unreadable file gives an empty store.
    /// Blocking; the app uses [`Store::loading`] and [`Store::finish_load`] instead.
    pub fn load(path: PathBuf) -> Self {
        let sessions = Self::read(&path);
        Self::with_sessions(path, sessions, false)
    }

    /// An empty store whose history is being read elsewhere. It never writes
    /// until [`Store::finish_load`], so the file cannot be overwritten half-read.
    pub fn loading(path: PathBuf) -> Self {
        Self::with_sessions(path, Vec::new(), true)
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// Adopt the history read in the background.
    pub fn finish_load(&mut self, sessions: Vec<ChatSession>) {
        self.sessions = sessions;
        self.loading = false;
    }

    /// Queue the whole history for writing; returns at once.
    pub fn save(&self) {
        if !self.loading {
            self.saver.submit(self.sessions.clone());
        }
    }

    /// Wait until every queued write is on disk (tests, exit).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn flush(&self) {
        self.saver.flush();
    }

    pub fn rename(&mut self, id: u64, title: &str) -> Result<(), &'static str> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 128 || title.chars().any(char::is_control) {
            return Err("Enter a single-line title");
        }
        let s = self.sessions.iter_mut().find(|s| s.id == id).ok_or("Chat not found")?;
        s.title = title.to_owned();
        s.custom_title = true;
        self.save();
        Ok(())
    }

    pub fn visual_mode(&self, id: u64) -> VisualMode {
        self.get(id).map(|s| s.visual_mode).unwrap_or_default()
    }

    pub fn set_visual_mode(&mut self, id: u64, mode: VisualMode) {
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
            session.visual_mode = mode;
            self.save();
        }
    }

    pub fn get(&self, id: u64) -> Option<&ChatSession> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Create a session with an opening assistant message and return its id.
    pub fn create(&mut self, greeting: &str, now: u64) -> u64 {
        let id = self.sessions.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        self.sessions.push(ChatSession {
            id,
            title: NEW_TITLE.to_string(),
            custom_title: false,
            visual_mode: VisualMode::Auto,
            updated: now,
            messages: vec![StoredMsg { from_user: false, text: greeting.to_string(), card: None }],
        });
        self.save();
        id
    }

    /// Append a message; the first user message names an untitled session.
    pub fn push(&mut self, id: u64, from_user: bool, text: &str, now: u64) {
        self.push_card(id, from_user, text, None, now);
    }

    /// Replace the card snapshot of the message that carries job `job` (its renders moved on).
    pub fn set_card(&mut self, id: u64, job: i64, card: Value) {
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) else { return };
        let found = s.messages.iter_mut().rev().find(|m| m.card.as_ref().is_some_and(|c| c["job"] == job));
        if let Some(m) = found {
            m.card = Some(card);
            self.save();
        }
    }

    /// Append a message with an optional card snapshot.
    pub fn push_card(&mut self, id: u64, from_user: bool, text: &str, card: Option<Value>, now: u64) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id) {
            if from_user && !s.custom_title && s.title == NEW_TITLE {
                s.title = derive_title(text);
            }
            s.messages.push(StoredMsg { from_user, text: text.to_string(), card });
            s.updated = now;
            self.save();
        }
    }

    pub fn delete(&mut self, id: u64) {
        self.sessions.retain(|s| s.id != id);
        self.save();
    }

    /// Session ids, most recently updated first.
    pub fn ordered_ids(&self) -> Vec<u64> {
        let mut v: Vec<_> = self.sessions.iter().map(|s| (s.updated, s.id)).collect();
        v.sort_by(|a, b| b.cmp(a));
        v.into_iter().map(|(_, id)| id).collect()
    }
}

const SAVE_DELAY: Duration = Duration::from_millis(250);
const SAVE_MAX_WAIT: Duration = Duration::from_millis(1500);

fn write_sessions(path: &std::path::Path, sessions: &[ChatSession]) -> std::io::Result<()> {
    let sessions: Vec<Value> = sessions
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "title": s.title,
                "custom_title": s.custom_title,
                "visual_mode": s.visual_mode.key(),
                "updated": s.updated,
                "messages": s.messages.iter()
                    .map(|m| match &m.card {
                        Some(card) => json!({"from_user": m.from_user, "text": m.text, "card": card}),
                        None => json!({"from_user": m.from_user, "text": m.text}),
                    })
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json!({ "sessions": sessions }).to_string())?;
    std::fs::rename(&tmp, path)
}

fn parse_session(v: &Value) -> Option<ChatSession> {
    Some(ChatSession {
        id: v.get("id")?.as_u64()?,
        visual_mode: v["visual_mode"].as_str().and_then(VisualMode::parse).unwrap_or_default(),
        custom_title: v["custom_title"].as_bool().unwrap_or(false),
        title: v.get("title")?.as_str()?.to_string(),
        updated: v.get("updated")?.as_u64().unwrap_or(0),
        messages: v
            .get("messages")?
            .as_array()?
            .iter()
            .filter_map(|m| {
                Some(StoredMsg {
                    from_user: m.get("from_user")?.as_bool()?,
                    text: m.get("text")?.as_str()?.to_string(),
                    card: m.get("card").filter(|c| c.is_object()).cloned(),
                })
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn visual_mode_survives_reload_without_affecting_other_chats() {
        let path = tmp("visual-mode");
        let mut store = Store::load(path.clone());
        let a = store.create("hello", 1);
        let b = store.create("hello", 2);
        store.set_visual_mode(a, VisualMode::Hybrid);
        store.flush();
        let reloaded = Store::load(path.clone());
        assert_eq!(reloaded.visual_mode(a), VisualMode::Hybrid);
        assert_eq!(reloaded.visual_mode(b), VisualMode::Auto);
        let old = json!({"id":9,"title":"old","updated":0,"messages":[]});
        assert_eq!(parse_session(&old).unwrap().visual_mode, VisualMode::Auto);
        let _ = std::fs::remove_file(path);
    }
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("pusher-store-{tag}-{}.json", std::process::id()))
    }

    #[test]
    fn titles_come_from_the_first_line_and_are_capped() {
        assert_eq!(derive_title("  make 3 clips \nsecond line"), "make 3 clips");
        assert_eq!(derive_title(""), NEW_TITLE);
        let t = derive_title(&"x".repeat(60));
        assert_eq!(t.chars().count(), 37);
        assert!(t.ends_with('…'));
    }

    #[test]
    fn relative_time_buckets() {
        assert_eq!(relative(1000, 1000), "now");
        assert_eq!(relative(1000, 1000 - 300), "5m");
        assert_eq!(relative(100_000, 100_000 - 7_300), "2h");
        assert_eq!(relative(300_000, 300_000 - 100_000), "yesterday");
        assert_eq!(relative(1_000_000, 1_000_000 - 400_000), "4d");
        assert_eq!(relative(5, 10), "now");
    }

    #[test]
    fn sessions_persist_across_reload_and_name_themselves() {
        let path = tmp("roundtrip");
        let _ = std::fs::remove_file(&path);
        let mut s = Store::load(path.clone());
        assert!(s.sessions.is_empty());
        let a = s.create("hello", 10);
        let b = s.create("hello", 20);
        s.push(a, true, "Plan 3 variations for tomorrow", 30);
        s.push(a, false, "ok", 31);
        s.flush();

        let r = Store::load(path.clone());
        assert_eq!(r.sessions.len(), 2);
        let ra = r.get(a).unwrap();
        assert_eq!(ra.title, "Plan 3 variations for tomorrow");
        assert_eq!(ra.messages.len(), 3);
        assert!(ra.messages[1].from_user && !ra.messages[2].from_user);
        assert_eq!(r.get(b).unwrap().title, NEW_TITLE);
        assert_eq!(r.ordered_ids(), vec![a, b]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn card_snapshots_persist_and_old_files_without_them_still_load() {
        let path = tmp("card");
        std::fs::write(&path, r#"{"sessions":[{"id":1,"title":"Old","updated":5,"messages":[{"from_user":true,"text":"hi"},{"from_user":false,"text":"yo"}]}]}"#).unwrap();
        let mut s = Store::load(path.clone());
        let old = s.get(1).unwrap();
        assert_eq!(old.messages.len(), 2);
        assert!(old.messages.iter().all(|m| m.card.is_none()));
        s.push_card(1, false, "done", Some(json!({"job": 9, "steps": []})), 6);
        s.set_card(1, 9, json!({"job": 9, "steps": [1]}));
        s.set_card(1, 404, json!({"job": 404}));
        s.flush();
        let r = Store::load(path.clone());
        let m = r.get(1).unwrap().messages.last().unwrap();
        assert_eq!(m.text, "done");
        assert_eq!(m.card, Some(json!({"job": 9, "steps": [1]})));
        assert_eq!(r.get(1).unwrap().messages.len(), 3, "an unknown job changes nothing");
        assert!(r.get(1).unwrap().messages[0].card.is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn delete_removes_only_that_session_and_bad_files_load_empty() {
        let path = tmp("delete");
        let mut s = Store::load(path.clone());
        let a = s.create("hi", 1);
        let b = s.create("hi", 2);
        s.delete(a);
        s.flush();
        assert_eq!(Store::load(path.clone()).sessions.iter().map(|x| x.id).collect::<Vec<_>>(), vec![b]);
        std::fs::write(&path, "not json").unwrap();
        assert!(Store::load(path.clone()).sessions.is_empty());
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod rename_tests {
    use super::*;

    #[test]
    fn explicit_titles_survive_new_messages_and_restart() {
        let path = std::env::temp_dir().join(crate::engram::new_operation_id());
        let mut store = Store::load(path.clone());
        let id = store.create("Hello", 10);
        assert!(store.rename(id, "  Launch 🌸  ").is_ok());
        assert!(store.rename(id, "   ").is_err());
        store.push(id, true, "First message", 11);
        store.flush();
        assert_eq!(Store::load(path.clone()).get(id).unwrap().title, "Launch 🌸");
        assert!(store.rename(id, NEW_TITLE).is_ok());
        store.push(id, true, "Second message", 12);
        store.flush();
        assert_eq!(Store::load(path.clone()).get(id).unwrap().title, NEW_TITLE);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_rename_is_queued_not_written_inline_and_lands_on_flush() {
        let path = std::env::temp_dir().join(crate::engram::new_operation_id());
        let mut store = Store::load(path.clone());
        let id = store.create("Hello", 10);
        store.flush();
        assert!(store.rename(id, "Plan").is_ok());
        assert_eq!(store.get(id).unwrap().title, "Plan", "visible at once");
        assert_eq!(Store::read(&path)[0].title, NEW_TITLE, "the file is written later, off this thread");
        store.flush();
        assert_eq!(Store::read(&path)[0].title, "Plan");
        assert_eq!(store.rename(id, "  ").unwrap_err(), "Enter a single-line title");
        assert_eq!(store.rename(99, "x").unwrap_err(), "Chat not found");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_store_still_loading_never_overwrites_the_history_on_disk() {
        let path = std::env::temp_dir().join(crate::engram::new_operation_id());
        let mut seeded = Store::load(path.clone());
        seeded.create("Old chat", 1);
        seeded.flush();
        let mut store = Store::loading(path.clone());
        assert!(store.is_loading() && store.sessions.is_empty());
        store.save();
        store.flush();
        assert_eq!(Store::read(&path).len(), 1, "the saved chat is still there");
        store.finish_load(Store::read(&path));
        assert!(!store.is_loading());
        assert_eq!(store.ordered_ids(), vec![1]);
        let id = store.create("New chat", 2);
        store.flush();
        assert_eq!(Store::read(&path).iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, id]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn many_messages_in_a_row_do_not_wait_for_the_disk() {
        let path = std::env::temp_dir().join(crate::engram::new_operation_id());
        let mut store = Store::load(path.clone());
        let id = store.create("Hello", 1);
        let started = std::time::Instant::now();
        for n in 0..200 {
            store.push(id, n % 2 == 0, &format!("message {n}"), 2 + n);
        }
        assert!(started.elapsed() < std::time::Duration::from_millis(250), "pushes only queue the write");
        store.flush();
        assert_eq!(Store::read(&path)[0].messages.len(), 201);
        std::fs::remove_file(path).unwrap();
    }
}
