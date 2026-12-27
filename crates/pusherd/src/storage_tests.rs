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
