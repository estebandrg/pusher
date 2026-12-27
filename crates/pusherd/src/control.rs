//! Local control channel: a Unix socket speaking one text command per line.
//! Commands: `ping`, `enqueue <project_dir> <output>`, `status <id>`.
//! Paths cannot contain spaces (stub protocol).
//!
//! Slot commands take ONE JSON object per line, so paths may contain spaces:
//! `slot.add`, `slot.list`, `slot.get`, `slot.cancel`, `slot.reschedule`,
//! `slot.run_now`, `slot.mark_published`, `rules.check`. Replies are
//! `ok <json>` or `error: <reason>`. See docs/daemon-protocol.md.

use crate::store::{DEFAULT_WORKSPACE, Owned, Store};
use pusher_core::render::{Quality, RenderJob};
use pusher_core::slots::{self, NewSlot, Rule, Slot, SlotState};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

fn lock(store: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

/// A request line is a command and at most this much JSON.
const MAX_LINE: usize = 16 * 1024;
// 20 history entries, a new message, JSON escaping and media paths.
const MAX_CHAT_LINE: usize = 384 * 1024;
/// The rules the owner has stated. Always on; the vocabulary grows in `slots::Rule`.
const RULES: [Rule; 1] = [Rule::NeverSameHourTwiceInRow];

fn slot_json(s: &Slot) -> Value {
    json!({
        "id": s.id, "account": s.account, "at": s.at, "local_hour": s.local_hour, "title": s.title,
        "project_dir": s.project_dir, "output": s.output, "state": s.state.as_str(),
        "reason": s.reason, "job_id": s.job_id,
    })
}

/// Reads `key` as a string/integer, refusing unknown fields so typos are errors.
fn fields<'a>(obj: &'a serde_json::Map<String, Value>, allowed: &[&str]) -> Result<&'a serde_json::Map<String, Value>, String> {
    match obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("unknown field {k:?}")),
        None => Ok(obj),
    }
}

fn int(obj: &serde_json::Map<String, Value>, key: &str) -> Result<i64, String> {
    obj.get(key).and_then(Value::as_i64).ok_or_else(|| format!("{key} must be an integer"))
}

fn text<'a>(obj: &'a serde_json::Map<String, Value>, key: &str) -> Result<&'a str, String> {
    obj.get(key).and_then(Value::as_str).ok_or_else(|| format!("{key} must be a string"))
}

fn new_slot(obj: &serde_json::Map<String, Value>) -> Result<NewSlot, String> {
    let fields = fields(obj, &["account", "at", "local_hour", "title", "project_dir", "output"])?;
    let hour = int(fields, "local_hour")?;
    let slot = NewSlot {
        account: text(fields, "account")?.to_owned(),
        at: int(fields, "at")?,
        local_hour: u8::try_from(hour).map_err(|_| "local_hour must be 0-23".to_owned())?,
        title: text(fields, "title")?.to_owned(),
        project_dir: text(fields, "project_dir")?.into(),
        output: text(fields, "output")?.into(),
    };
    slot.validate()?;
    Ok(slot)
}

fn slot_command(store: &Mutex<Store>, name: &str, body: &str) -> Result<Value, String> {
    let value: Value = if body.trim().is_empty() { json!({}) } else { serde_json::from_str(body).map_err(|e| format!("invalid JSON: {e}"))? };
    let mut map = value.as_object().ok_or("expected a JSON object")?.clone();
    // The workspace is read (and checked) before the store is held.
    let ws = crate::flow::take_workspace(store, &mut map)?.unwrap_or(DEFAULT_WORKSPACE);
    let obj = &map;
    if matches!(name, "slot.get" | "slot.cancel" | "slot.discard" | "slot.mark_published" | "slot.reschedule" | "slot.run_now") {
        // Another workspace's slot answers like a missing one. Unknown fields and a
        // bad id keep their own errors below.
        if let Some(id) = obj.get("id").and_then(Value::as_i64) {
            crate::flow::mine(store, ws, Owned::Slot, id, "There is no such slot.")?;
        }
    }
    let store = lock(store);
    let id_of = |obj: &serde_json::Map<String, Value>| int(obj, "id");
    match name {
        "slot.add" | "rules.check" => {
            let candidate = new_slot(obj)?;
            let account = store.linked_account_by_handle(ws, &candidate.account)?;
            let existing = store.list_slots().map_err(|e| e.to_string())?;
            slots::check_rules(&RULES, &existing, &candidate).map_err(|v| format!("rule {}: {}", v.rule.name(), v.message))?;
            crate::repeat::refuse(&store, account.id, &candidate.project_dir, Some(&candidate.output), None)?;
            if name == "rules.check" {
                return Ok(json!({"accepted": true}));
            }
            let id = store.add_slot(ws, &candidate).map_err(|e| e.to_string())?;
            Ok(json!({"id": id}))
        }
        "slot.list" => {
            let (from, to) = crate::flow::slot_bounds(obj)?;
            let list = store.list_slots_in(ws).map_err(|e| e.to_string())?;
            let shown: Vec<Value> = list.iter().filter(|s| from.is_none_or(|f| s.at >= f) && to.is_none_or(|t| s.at < t)).map(slot_json).collect();
            Ok(json!({"slots": shown}))
        }
        "slot.get" => {
            fields(obj, &["id"])?;
            match store.get_slot(id_of(obj)?).map_err(|e| e.to_string())? {
                Some(s) => Ok(slot_json(&s)),
                None => Err("There is no such slot.".into()),
            }
        }
        "slot.cancel" | "slot.discard" => {
            fields(obj, &["id"])?;
            store.transition_slot(id_of(obj)?, SlotState::Cancelled, Some("Cancelled by the owner.")).map(|()| json!({}))
        }
        "slot.mark_published" => {
            // Manual confirmation only: Pusher has no publisher yet and never claims one.
            fields(obj, &["id"])?;
            store.transition_slot(id_of(obj)?, SlotState::Published, Some("Confirmed by the owner.")).map(|()| json!({}))
        }
        "slot.reschedule" | "slot.run_now" => {
            fields(obj, &["id", "at", "local_hour"])?;
            let id = id_of(obj)?;
            let (at, hour) = (int(obj, "at")?, u8::try_from(int(obj, "local_hour")?).map_err(|_| "local_hour must be 0-23".to_owned())?);
            if hour > 23 {
                return Err("local_hour must be 0-23".into());
            }
            // The rule applies to the new time too, against the other slots.
            let current = store.get_slot(id).map_err(|e| e.to_string())?.ok_or("There is no such slot.")?;
            let others: Vec<Slot> = store.list_slots().map_err(|e| e.to_string())?.into_iter().filter(|s| s.id != id).collect();
            let candidate = NewSlot { at, local_hour: hour, account: current.account.clone(), title: current.title.clone(), project_dir: current.project_dir.clone(), output: current.output.clone() };
            slots::check_rules(&RULES, &others, &candidate).map_err(|v| format!("rule {}: {}", v.rule.name(), v.message))?;
            // Bringing back a post that did not happen must not double one scheduled since.
            if matches!(current.state, SlotState::Missed | SlotState::Failed)
                && let Some(account) = store.account_for_slot(id, &candidate.account)?
            {
                crate::repeat::refuse(&store, account.id, &candidate.project_dir, Some(&candidate.output), Some(id))?;
            }
            store.reschedule_slot(id, at, hour).map(|()| json!({}))
        }
        _ => Err("unknown command".into()),
    }
}

pub fn handle(store: &Mutex<Store>, line: &str) -> String {
    if line.len() > MAX_LINE {
        return "error: request too large".into();
    }
    if let Some((name, body)) = line.trim_start().split_once(char::is_whitespace).or(Some((line.trim(), ""))) {
        if name.starts_with("slot.") || name.starts_with("rules.") {
            return match slot_command(store, name, body) {
                Ok(v) => format!("ok {v}"),
                Err(e) => format!("error: {e}"),
            };
        }
    }
    let mut it = line.split_whitespace();
    match it.next() {
        Some("ping") => "pong".into(),
        Some("enqueue") => {
            let (Some(project), Some(output), None) = (it.next(), it.next(), it.next()) else {
                return "error: usage: enqueue <project_dir> <output>".into();
            };
            if !Path::new(project).is_absolute() || !Path::new(output).is_absolute() {
                return "error: paths must be absolute".into();
            }
            let job = RenderJob {
                project_dir: project.into(),
                output: output.into(),
                quality: Quality::Looks,
                width: 1080,
                height: 1920,
            };
            match lock(store).enqueue(&job) {
                Ok(id) => format!("ok {id}"),
                Err(e) => format!("error: {e}"),
            }
        }
        Some("status") => {
            let Some(Ok(id)) = it.next().map(str::parse::<i64>) else {
                return "error: usage: status <id>".into();
            };
            match lock(store).state(id) {
                Ok(None) => "unknown".into(),
                Ok(Some((state, Some(err)))) => format!("{}: {err}", state.as_str()),
                Ok(Some((state, None))) => state.as_str().into(),
                Err(e) => format!("error: {e}"),
            }
        }
        _ => "error: unknown command".into(),
    }
}

/// The lock that makes one process the owner of a data directory, held while the file lives.
pub fn lock_data(dir: &Path) -> io::Result<std::fs::File> {
    let directory = std::fs::File::open(dir)?;
    directory.try_lock()?;
    Ok(directory)
}

/// Binds the socket. Fails with `AddrInUse` if another daemon answers on it;
/// a stale socket file left by a dead process is replaced.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    let listener = match UnixListener::bind(path) {
        Ok(listener) => listener,
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            if !std::fs::symlink_metadata(path)?.file_type().is_socket() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "not a socket; move the file aside"));
            }
            match UnixStream::connect(path) {
                Ok(_) => return Err(e),
                Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(path)?;
                    UnixListener::bind(path)?
                }
                Err(err) => return Err(err),
            }
        }
        Err(e) => return Err(e),
    };
    // Single user: only the owner may talk to the daemon.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn serve_connection(stream: UnixStream, store: &Arc<Mutex<Store>>, runner: &Arc<dyn pusher_core::models::ModelRunner>) -> io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        // Never buffer more than one request's worth, whatever a client sends.
        let mut raw = Vec::new();
        let n = (&mut reader).take(MAX_LINE as u64 + 2).read_until(b'\n', &mut raw)?;
        if n == 0 {
            return Ok(());
        }
        // Only extend an identified chat frame. A multibyte character may
        // straddle the first read, so decode only after receiving the rest.
        let chat = raw.trim_ascii_start().strip_prefix(b"chat.agent")
            .is_some_and(|tail| tail.first().is_some_and(u8::is_ascii_whitespace));
        let limit = if chat { MAX_CHAT_LINE } else { MAX_LINE };
        if chat && raw.len() == MAX_LINE + 2 && !raw.ends_with(b"\n") {
            (&mut reader).take((limit - MAX_LINE) as u64).read_until(b'\n', &mut raw)?;
        }
        let frame = raw.strip_suffix(b"\r\n").or_else(|| raw.strip_suffix(b"\n")).unwrap_or(&raw);
        if frame.len() > limit {
            writeln!(out, "error: request too large")?;
            return Ok(());
        }
        let Ok(line) = std::str::from_utf8(frame) else {
            writeln!(out, "error: request must be UTF-8")?;
            continue;
        };
        // Model/content-flow commands may start work on a thread.
        let (name, body) = line.trim_start().split_once(char::is_whitespace).unwrap_or((line.trim(), ""));
        let reply = match crate::flow::command(store, runner, name, body) {
            Some(Ok(v)) => format!("ok {v}"),
            Some(Err(e)) => format!("error: {e}"),
            None => handle(store, line),
        };
        // A multiline tool error must not become the next command's reply.
        if reply.contains(['\r', '\n']) {
            writeln!(out, "{}", reply.replace(['\r', '\n'], " "))?;
        } else {
            writeln!(out, "{reply}")?;
        }
    }
}

/// Serves connections forever; one thread per connection.
pub fn serve(listener: UnixListener, store: Arc<Mutex<Store>>) {
    serve_with(listener, store, Arc::new(crate::runner::CliRunner));
}

pub fn serve_with(listener: UnixListener, store: Arc<Mutex<Store>>, runner: Arc<dyn pusher_core::models::ModelRunner>) {
    for stream in listener.incoming().flatten() {
        let (store, runner) = (store.clone(), runner.clone());
        std::thread::spawn(move || {
            let _ = serve_connection(stream, &store, &runner);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store with the account "@a" registered and linked to the default workspace.
    fn store() -> Mutex<Store> {
        let st = Store::open_in_memory().unwrap();
        let a = st.add_account("@a", "", 0, 1).unwrap();
        st.link_account(DEFAULT_WORKSPACE, a).unwrap();
        Mutex::new(st)
    }

    fn sock(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("pusher-{name}-{}.sock", std::process::id()))
    }

    #[test]
    fn ping_pong() {
        assert_eq!(handle(&store(), "ping"), "pong");
    }

    #[test]
    fn enqueue_then_status_reports_queued() {
        let s = store();
        assert_eq!(handle(&s, "enqueue /p/a /o/a.mp4"), "ok 1");
        assert_eq!(handle(&s, "status 1"), "queued");
    }

    #[test]
    fn unknown_id_and_bad_input_are_reported_not_panics() {
        let s = store();
        assert_eq!(handle(&s, "status 99"), "unknown");
        assert!(handle(&s, "status abc").starts_with("error:"));
        assert!(handle(&s, "enqueue onlyone").starts_with("error:"));
        assert!(handle(&s, "dance").starts_with("error:"));
        assert_eq!(handle(&s, "status 1"), "unknown"); // rejected input stored nothing
    }

    #[test]
    fn relative_paths_are_rejected_and_store_nothing() {
        let s = store();
        assert!(handle(&s, "enqueue rel/p /o/a.mp4").starts_with("error:"));
        assert!(handle(&s, "enqueue /p/a rel/a.mp4").starts_with("error:"));
        assert_eq!(handle(&s, "status 1"), "unknown");
    }

    #[test]
    fn second_daemon_is_refused_but_stale_socket_is_replaced() {
        let p = sock("bind");
        let _ = std::fs::remove_file(&p);
        let live = bind(&p).unwrap();
        let st = Arc::new(store());
        let st2 = st.clone();
        let l2 = live.try_clone().unwrap();
        std::thread::spawn(move || serve(l2, st2));
        assert_eq!(bind(&p).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        drop(live);
        // simulate a dead daemon: file exists, nobody listens
        let _ = std::fs::remove_file(&p);
        drop(UnixListener::bind(&p).unwrap());
        assert!(p.exists());
        assert!(bind(&p).is_ok());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn serves_commands_over_the_socket() {
        let p = sock("serve");
        let _ = std::fs::remove_file(&p);
        let l = bind(&p).unwrap();
        let st = Arc::new(store());
        std::thread::spawn(move || serve(l, st));
        let mut c = UnixStream::connect(&p).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        for (cmd, want) in [("ping", "pong"), ("enqueue /p/a /o/a.mp4", "ok 1"), ("status 1", "queued")] {
            writeln!(c, "{cmd}").unwrap();
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), want);
        }
        let _ = std::fs::remove_file(&p);
    }

    fn cmd(s: &Mutex<Store>, name: &str, body: Value) -> String {
        handle(s, &format!("{name} {body}"))
    }

    fn add(at: i64, hour: u8) -> Value {
        json!({"account": "@a", "at": at, "local_hour": hour, "title": "Night cut", "project_dir": "/my projects/a b", "output": format!("/my out/a b {at}.mp4")})
    }

    #[test]
    fn invalid_calendar_bounds_are_not_an_unfiltered_query() {
        let s = store();
        assert!(cmd(&s, "slot.add", add(1000, 18)).starts_with("ok "));
        for key in ["from", "to"] {
            assert_eq!(cmd(&s, "slot.list", json!({(key):"yesterday"})), format!("error: {key} must be an integer"));
        }
        assert_eq!(cmd(&s, "slot.list", json!({"to":1000})), r#"ok {"slots":[]}"#);
        assert_eq!(cmd(&s, "slot.list", json!({"from":1000})), cmd(&s, "slot.list", json!({})));
    }

    #[test]
    fn slot_commands_take_paths_with_spaces_and_list_them_back() {
        let s = store();
        assert_eq!(cmd(&s, "slot.add", add(1_000, 18)), "ok {\"id\":1}");
        let listed = cmd(&s, "slot.list", json!({}));
        let body: Value = serde_json::from_str(listed.strip_prefix("ok ").unwrap()).unwrap();
        assert_eq!(body["slots"][0]["project_dir"], "/my projects/a b");
        assert_eq!(body["slots"][0]["state"], "planned");
        let got = cmd(&s, "slot.get", json!({"id": 1}));
        assert!(got.starts_with("ok {") && got.contains("Night cut"));
        // Key order is not part of the protocol (another crate may enable serde_json's
        // preserve_order), so compare the document, not its text.
        let plain: Value = serde_json::from_str(handle(&s, "slot.list").strip_prefix("ok ").unwrap()).unwrap();
        assert_eq!(plain["slots"][0]["output"], "/my out/a b 1000.mp4");
        assert_eq!(plain["slots"][0]["job_id"], Value::Null);
        // A window filter.
        let none = cmd(&s, "slot.list", json!({"from": 2000}));
        assert_eq!(none, "ok {\"slots\":[]}");
    }

    #[test]
    fn the_owner_rule_rejects_with_a_reason_and_stores_nothing() {
        let s = store();
        cmd(&s, "slot.add", add(100_000, 18));
        let verdict = cmd(&s, "rules.check", add(190_000, 18));
        assert!(verdict.starts_with("error: rule never_same_hour_twice_in_row:"), "{verdict}");
        assert!(verdict.contains("18:00"));
        assert!(cmd(&s, "slot.add", add(190_000, 18)).starts_with("error: rule "));
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1, "a rejected plan stores nothing");
        assert_eq!(cmd(&s, "rules.check", add(190_000, 19)), "ok {\"accepted\":true}");
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1, "a dry run stores nothing");
        assert_eq!(cmd(&s, "slot.add", add(190_000, 19)), "ok {\"id\":2}");
    }

    #[test]
    fn bad_requests_get_clear_errors_and_change_nothing() {
        let s = store();
        for (name, body, expect) in [
            ("slot.add", "not json".to_string(), "invalid JSON"),
            ("slot.add", add(1, 25).to_string(), "local hour"),
            ("slot.add", json!({"account": "@a", "at": 1, "local_hour": 1, "title": "t", "project_dir": "rel", "output": "/o"}).to_string(), "absolute"),
            ("slot.add", json!({"account": "@a", "at": 1, "local_hour": 1, "title": "t", "project_dir": "/p", "output": "/o", "extra": 1}).to_string(), "unknown field"),
            ("slot.get", json!({"id": 99}).to_string(), "no such slot"),
            ("slot.cancel", json!({"id": 99}).to_string(), "no such slot"),
            ("slot.nope", "{}".to_string(), "unknown command"),
            ("slot.add", "[]".to_string(), "expected a JSON object"),
        ] {
            let reply = handle(&s, &format!("{name} {body}"));
            assert!(reply.starts_with("error: ") && reply.contains(expect), "{name}: {reply}");
        }
        assert!(lock(&s).list_slots().unwrap().is_empty());
        assert_eq!(handle(&s, &format!("slot.add {}", "x".repeat(20_000))), "error: request too large");
    }

    #[test]
    fn cancel_publish_and_reschedule_follow_the_state_machine() {
        let s = store();
        cmd(&s, "slot.add", add(50_000, 9));
        // Planned cannot be published; the reason says why.
        assert!(cmd(&s, "slot.mark_published", json!({"id": 1})).contains("planned slot cannot become published"));
        // Reschedule keeps the owner rule: same account, other slot at 10:00 next.
        cmd(&s, "slot.add", add(140_000, 10));
        assert!(cmd(&s, "slot.reschedule", json!({"id": 1, "at": 130_000, "local_hour": 10})).starts_with("error: rule "));
        assert_eq!(cmd(&s, "slot.reschedule", json!({"id": 1, "at": 60_000, "local_hour": 11})), "ok {}");
        assert_eq!(cmd(&s, "slot.cancel", json!({"id": 1})), "ok {}");
        assert!(cmd(&s, "slot.reschedule", json!({"id": 1, "at": 1, "local_hour": 1})).contains("cancelled slot cannot be rescheduled"));
        assert!(cmd(&s, "slot.cancel", json!({"id": 1})).starts_with("error: "));
    }

    #[test]
    fn s10_the_same_video_is_not_scheduled_twice_on_one_account() {
        let s = store();
        let other = {
            let st = lock(&s);
            let b = st.add_account("@b", "", 0, 1).unwrap();
            st.link_account(DEFAULT_WORKSPACE, b).unwrap();
            b
        };
        assert!(other > 0);
        let dir = std::env::temp_dir().join(format!("pusher-same-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (one, copy, different) = (dir.join("one.mp4"), dir.join("copy.mp4"), dir.join("different.mp4"));
        std::fs::write(&one, b"video").unwrap();
        std::fs::write(&copy, b"video").unwrap();
        std::fs::write(&different, b"vidEo").unwrap();
        let body = |account: &str, at: i64, output: &Path| json!({"account": account, "at": at, "local_hour": at / 3600 % 24, "title": "t", "project_dir": "/p", "output": output});
        // 2100-01-01, at different hours.
        let at = 4_102_444_800i64;
        assert_eq!(cmd(&s, "slot.add", body("@a", at + 3600, &one)), "ok {\"id\":1}");
        let when = jiff::Timestamp::from_second(at + 3600).unwrap().to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string();
        for (name, output) in [("slot.add", &one), ("slot.add", &copy), ("rules.check", &copy)] {
            assert_eq!(cmd(&s, name, body("@a", at + 7200, output)), format!("error: This video is already scheduled on @a for {when}."));
        }
        assert_eq!(lock(&s).list_slots().unwrap().len(), 1);
        assert!(cmd(&s, "slot.add", body("@b", at + 7200, &one)).starts_with("ok "), "another account may post it");
        assert!(cmd(&s, "slot.add", body("@a", at + 7200, &different)).starts_with("ok "));
        // It went out: said as such.
        for to in [SlotState::Creating, SlotState::Ready, SlotState::Published] {
            lock(&s).transition_slot(1, to, None).unwrap();
        }
        assert_eq!(cmd(&s, "slot.add", body("@a", at + 10_800, &one)), format!("error: This video already went out on @a on {when}."));
        // A slot that never went out does not block, and cannot come back once the video is scheduled again.
        let spare = dir.join("spare.mp4");
        std::fs::write(&spare, b"spare").unwrap();
        cmd(&s, "slot.add", body("@a", at + 14_400, &spare));
        lock(&s).transition_slot(4, SlotState::Missed, None).unwrap();
        assert!(cmd(&s, "slot.add", body("@a", at + 18_000, &spare)).starts_with("ok "));
        let back = cmd(&s, "slot.reschedule", json!({"id": 4, "at": at + 21_600, "local_hour": 6}));
        assert!(back.starts_with("error: This video is already scheduled on @a for "), "{back}");
        assert_eq!(lock(&s).get_slot(4).unwrap().unwrap().state, SlotState::Missed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_original_commands_are_unchanged() {
        let s = store();
        assert_eq!(handle(&s, "ping"), "pong");
        assert_eq!(handle(&s, "enqueue /p/a /o/a.mp4"), "ok 1");
        assert_eq!(handle(&s, "status 1"), "queued");
        assert_eq!(handle(&s, "enqueue relative /o"), "error: paths must be absolute");
        assert_eq!(handle(&s, "bogus"), "error: unknown command");
    }
}
