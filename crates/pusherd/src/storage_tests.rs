use super::*;
use crate::store::Store;
use serde_json::json;
use std::fs;
use std::os::unix::fs::symlink;
use std::sync::{Arc, Mutex};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn scratch(tag: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("pusher-storage-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    Scratch(dir)
}
fn file(path: PathBuf, bytes: usize) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![0u8; bytes]).unwrap();
}

#[test]
fn bytes_are_counted_once_by_kind_and_links_are_never_followed() {
    let s = scratch("kinds");
    let data = s.0.join("data");
    let other = s.0.join("other");
    let outside = s.0.join("outside");
    file(data.join("renders/a.mp4"), 1);
    file(data.join("projects/p/index.html"), 2);
    file(data.join("agent-videos/job-1-1/index.html"), 4);
    file(data.join("media/clip.mp4"), 8);
    file(data.join("media/.projects/x"), 16);
    file(data.join("media/.trash/1/payload"), 32);
    file(data.join("backups/pusher-20200101T000000Z.db"), 64);
    file(data.join("pusher.db"), 1000);
    file(other.join("renders/b.mp4"), 128);
    file(other.join("media/b.jpg"), 256);
    file(outside.join("big"), 4096);
    // A second name for one file, links to files and folders, and a workspace whose media is a link.
    fs::hard_link(data.join("media/clip.mp4"), data.join("media/again.mp4")).unwrap();
    symlink(outside.join("big"), data.join("media/link.mp4")).unwrap();
    symlink(&outside, data.join("renders/linked")).unwrap();
    let linked = s.0.join("linked");
    fs::create_dir(&linked).unwrap();
    file(outside.join(".trash/1/payload"), 512);
    symlink(&outside, linked.join("media")).unwrap();
    // A root listed twice and a root inside another library add nothing.
    let got = summary(&data, &[data.clone(), other.clone(), linked, data.clone(), data.join("media")]);
    assert_eq!(got, json!({"renders": 129, "projects": 6, "library": 280, "trash": 32, "backups": 64, "total": 511, "unreadable": 0}));
}

/// A slot with this output; `published` = how many days ago its publish completed.
fn slot_with(st: &mut Store, account: i64, output: &Path, published: Option<i64>) -> i64 {
    use pusher_core::slots::{NewSlot, SlotState};
    let now = crate::scheduler::unix_now();
    let new = NewSlot { account: "@a".into(), at: now, local_hour: 1, title: "t".into(), project_dir: "/p".into(), output: output.into() };
    let id = st.add_slot(crate::store::DEFAULT_WORKSPACE, &new).unwrap();
    if let Some(days) = published {
        st.transition_slot(id, SlotState::Creating, None).unwrap();
        st.transition_slot(id, SlotState::Ready, None).unwrap();
        let p = st.begin_publish(id, account, "SELF_ONLY", "", 1).unwrap();
        st.set_publish(p, "complete", None, None, false, now - days * 86_400).unwrap();
        st.transition_slot(id, SlotState::Published, None).unwrap();
    }
    id
}

#[test]
fn s8_cleanup_counts_and_then_deletes_only_old_published_renders_nothing_else_needs() {
    let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let s = scratch("cleanup");
    let data = s.0.join("data");
    let outside = s.0.join("outside");
    let renders = data.join("renders");
    let named = |n: &str| renders.join(n);
    for (name, size) in [("old.mp4", 3), ("recent.mp4", 5), ("shared.mp4", 7), ("template.mp4", 11), ("variant.mp4", 13), ("orphan.mp4", 17), ("hand.mp4", 19)] {
        file(named(name), size);
    }
    file(outside.join("target.mp4"), 23);
    file(data.join("media/source.mp4"), 29);
    file(data.join("projects/p/clip.mp4"), 31);
    symlink(outside.join("target.mp4"), named("link.mp4")).unwrap();
    symlink(&outside, named("linked")).unwrap();
    crate::flow::set_data_dir(data.clone());
    let mut st = Store::open_in_memory().unwrap();
    let a = st.add_account("@a", "", 0, 1).unwrap();
    let outputs = [
        named("old.mp4"), named("shared.mp4"), named("template.mp4"), named("variant.mp4"), named("link.mp4"),
        named("linked/target.mp4"), data.join("media/source.mp4"), data.join("projects/p/clip.mp4"), named("gone.mp4"),
    ];
    for o in &outputs {
        slot_with(&mut st, a, o, Some(30));
    }
    slot_with(&mut st, a, &named("old.mp4"), Some(40)); // one file, two old posts: counted once
    slot_with(&mut st, a, &named("recent.mp4"), Some(6));
    slot_with(&mut st, a, &named("shared.mp4"), None); // still planned
    let hand = slot_with(&mut st, a, &named("hand.mp4"), None); // confirmed by hand: no completed publish
    for to in [pusher_core::slots::SlotState::Creating, pusher_core::slots::SlotState::Ready, pusher_core::slots::SlotState::Published] {
        st.transition_slot(hand, to, None).unwrap();
    }
    let t = st.create_template(crate::store::DEFAULT_WORKSPACE, "T", "", &[named("template.mp4").to_string_lossy().into_owned()], 1).unwrap();
    st.add_variants(t, &[("v".into(), json!({"media": [named("variant.mp4")]}))], 1).unwrap();
    let st = Arc::new(Mutex::new(st));
    let runner: Arc<dyn pusher_core::models::ModelRunner> = Arc::new(crate::runner::CliRunner);
    let run = |body: &str| crate::flow::command(&st, &runner, "storage.cleanup", body).expect("storage.cleanup is a daemon command");
    for bad in [r#"{"older_than_days":6,"dry_run":true}"#, r#"{"older_than_days":7}"#, r#"{"dry_run":false}"#, r#"{"older_than_days":7,"dry_run":"no"}"#, r#"{"older_than_days":7,"dry_run":false,"workspace":1}"#] {
        assert!(run(bad).is_err(), "{bad}");
    }
    assert_eq!(run(r#"{"older_than_days":7,"dry_run":true}"#).unwrap(), json!({"files": 1, "bytes": 3}));
    assert!(named("old.mp4").is_file(), "a dry run deletes nothing");
    assert_eq!(run(r#"{"older_than_days":31,"dry_run":true}"#).unwrap(), json!({"files": 0, "bytes": 0}), "old.mp4 also belongs to a newer post");
    assert_eq!(run(r#"{"older_than_days":7,"dry_run":false}"#).unwrap(), json!({"files": 1, "bytes": 3}));
    assert!(!named("old.mp4").exists());
    for kept in ["recent.mp4", "shared.mp4", "template.mp4", "variant.mp4", "orphan.mp4", "hand.mp4", "link.mp4"] {
        assert!(named(kept).exists(), "{kept}");
    }
    for kept in [outside.join("target.mp4"), data.join("media/source.mp4"), data.join("projects/p/clip.mp4")] {
        assert!(kept.is_file(), "{}", kept.display());
    }
    assert_eq!(run(r#"{"older_than_days":7,"dry_run":false}"#).unwrap(), json!({"files": 0, "bytes": 0}));
}

#[test]
fn an_empty_install_takes_nothing() {
    let s = scratch("empty");
    assert_eq!(summary(&s.0, &[s.0.clone()]), json!({"renders": 0, "projects": 0, "library": 0, "trash": 0, "backups": 0, "total": 0, "unreadable": 0}));
}

#[test]
fn the_command_covers_every_workspace_and_takes_no_fields() {
    let _serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let s = scratch("command");
    let data = s.0.join("data");
    let other = s.0.join("other");
    file(data.join("media/a.png"), 3);
    file(other.join("media/b.png"), 5);
    crate::flow::set_data_dir(data.clone());
    let st = Store::open_in_memory().unwrap();
    st.create_workspace("Cocina", other.to_str(), 1).unwrap();
    let st = Arc::new(Mutex::new(st));
    let runner: Arc<dyn pusher_core::models::ModelRunner> = Arc::new(crate::runner::CliRunner);
    let run = |body: &str| crate::flow::command(&st, &runner, "storage.summary", body).expect("storage.summary is a daemon command");
    assert_eq!(run("").unwrap()["library"], 8);
    assert!(run(r#"{"workspace":1}"#).unwrap_err().contains("workspace"));
}
