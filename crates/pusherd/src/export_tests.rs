use super::*;
use crate::store::{DEFAULT_WORKSPACE, Store};
use pusher_core::slots::{NewSlot, SlotState};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn scratch(tag: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("pusher-export-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    Scratch(dir)
}

fn run(store: &Arc<Mutex<Store>>, body: Value) -> Result<Value, String> {
    let runner: Arc<dyn pusher_core::models::ModelRunner> = Arc::new(crate::runner::CliRunner);
    crate::flow::command(store, &runner, "metrics.export", &body.to_string()).expect("metrics.export is a daemon command")
}

fn slot(account: &str, title: &str, at: i64) -> NewSlot {
    NewSlot { account: account.into(), at, local_hour: 9, title: title.into(), project_dir: "/p".into(), output: "/o.mp4".into() }
}

const HEADER: &str = "slot_id,account,network,title,template,variant,scheduled_at,published_at,privacy,visibility,post_id,measured_at,views,likes,comments,shares\r\n";

#[test]
fn text_cells_are_quoted_and_never_start_a_formula() {
    assert_eq!(text_cell("plain"), "\"plain\"");
    assert_eq!(text_cell("a, \"b\"\nc"), "\"a, \"\"b\"\"\nc\"");
    for bad in ["=1+1", "+1", "-1", "@SUM(A1)", "\tx", "\rx", "\nx", "  =1", "＝1"] {
        assert_eq!(text_cell(bad), format!("\"'{bad}\""), "{bad:?}");
    }
    assert_eq!(text_cell(""), "", "nothing is an empty cell");
}

#[test]
fn the_export_holds_the_workspaces_posts_and_leaves_unmeasured_cells_empty() {
    let s = scratch("rows");
    let mut st = Store::open_in_memory().unwrap();
    let ws = st.create_workspace("Cocina", s.0.to_str(), 1).unwrap();
    let account = st.add_account("@chef", "", 0, 1).unwrap();
    let measured = st.add_slot(ws, &slot("@chef", "=HYPERLINK(\"x\"), now", 100)).unwrap();
    let publish = st.begin_publish(measured, account, "PUBLIC", "", 100).unwrap();
    st.set_publish(publish, "complete", Some("v~1"), None, false, 100).unwrap();
    st.begin_post_tracking(publish, 100, 160, &[7]).unwrap();
    st.add_video_snapshot(7, 200, 1, 1, 1, 1).unwrap();
    st.add_video_snapshot(7, 3600, 40, 0, 2, 3).unwrap();
    let manual = st.add_slot(ws, &slot("@chef", "By hand", 200)).unwrap();
    for state in [SlotState::Creating, SlotState::Ready, SlotState::Published] {
        st.transition_slot(manual, state, None).unwrap();
    }
    st.add_slot(ws, &slot("@chef", "Still planned", 300)).unwrap();
    let other = st.add_slot(DEFAULT_WORKSPACE, &slot("@chef", "Other workspace", 100)).unwrap();
    for state in [SlotState::Creating, SlotState::Ready, SlotState::Published] {
        st.transition_slot(other, state, None).unwrap();
    }
    let st = Arc::new(Mutex::new(st));

    let reply = run(&st, json!({"workspace": ws})).unwrap();
    let path = PathBuf::from(reply["path"].as_str().unwrap());
    assert_eq!(reply["rows"], 2);
    assert_eq!(path.parent().unwrap(), s.0.join("media/exports"));
    assert_eq!(reply["relative"].as_str().unwrap(), format!("exports/{}", path.file_name().unwrap().to_str().unwrap()));
    let csv = fs::read_to_string(&path).unwrap();
    let network = st.lock().unwrap().get_account(account).unwrap().unwrap().network;
    assert_eq!(csv, format!("{HEADER}\
        {measured},\"'@chef\",\"{network}\",\"'=HYPERLINK(\"\"x\"\"), now\",,,1970-01-01T00:01:40Z,1970-01-01T00:01:40Z,\"PUBLIC\",\"public\",\"7\",1970-01-01T01:00:00Z,40,0,2,3\r\n\
        {manual},\"'@chef\",\"{network}\",\"By hand\",,,1970-01-01T00:03:20Z,,,,,,,,,\r\n"));

    // A second export never overwrites the first.
    fs::write(&path, "mine").unwrap();
    let again = run(&st, json!({"workspace": ws})).unwrap();
    assert_ne!(again["path"], reply["path"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
}

#[test]
fn a_taken_name_gets_a_suffix_even_when_it_is_a_dangling_link() {
    let s = scratch("names");
    std::os::unix::fs::symlink(s.0.join("outside"), s.0.join("metrics-19700101-000000Z.csv")).unwrap();
    let path = write_new(&s.0, 0, "x").unwrap();
    assert_eq!(path, s.0.join("metrics-19700101-000000Z-2.csv"));
    assert!(!s.0.join("outside").exists());
}

#[test]
fn a_linked_exports_folder_is_refused_and_bad_requests_write_nothing() {
    let s = scratch("links");
    let root = s.0.join("ws");
    let outside = s.0.join("outside");
    fs::create_dir_all(root.join("media")).unwrap();
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("media/exports")).unwrap();
    let st = Store::open_in_memory().unwrap();
    let ws = st.create_workspace("Cocina", root.to_str(), 1).unwrap();
    let st = Arc::new(Mutex::new(st));
    assert_eq!(run(&st, json!({"workspace": ws})).unwrap_err(), "The exports folder in the media library is not a plain folder.");
    assert_eq!(run(&st, json!({"workspace": 99})).unwrap_err(), "There is no such workspace.");
    assert!(run(&st, json!({"workspace": ws, "path": "/tmp/x"})).unwrap_err().contains("path"));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}
