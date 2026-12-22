use super::*;
use std::time::SystemTime;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        // Tests run in parallel and can read the same clock: a counter keeps each dir unique.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp = format!("{}-{n}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos());
        let dir = std::env::temp_dir().join(format!("pusherd-library-{}-{stamp}", std::process::id()));
        fs::create_dir_all(dir.join("media")).unwrap();
        Self(dir)
    }
    fn lib(&self) -> PathBuf { self.0.join("media") }
}

impl Drop for Scratch {
    fn drop(&mut self) { fs::remove_dir_all(&self.0).unwrap(); }
}

fn ok(lib: &Path, cmd: &str, args: Value) -> Value { handle(lib, cmd, &args).unwrap() }
fn err(lib: &Path, cmd: &str, args: Value) -> String { handle(lib, cmd, &args).unwrap_err() }

#[test]
fn list_returns_folders_and_media_with_relative_paths_size_and_kind_without_trash() {
    let t = Scratch::new();
    let lib = t.lib();
    ok(&lib, "create_folder", json!({"name": "fitness"}));
    fs::write(lib.join("fitness/a.png"), b"12345").unwrap();
    fs::write(lib.join("clip.mp4"), b"12").unwrap();
    fs::write(lib.join("notes.txt"), b"x").unwrap();
    fs::create_dir_all(lib.join(".projects")).unwrap();
    fs::write(lib.join(".projects/p.png"), b"p").unwrap();
    ok(&lib, "delete", json!({"path": "clip.mp4"}));
    fs::write(lib.join("song.wav"), b"w").unwrap();
    let listed = ok(&lib, "list", json!({}));
    assert_eq!(listed["folders"], json!([{"path": "fitness", "name": "fitness"}]));
    assert_eq!(listed["media"], json!([
        {"path": "fitness/a.png", "name": "a.png", "kind": "image", "size": 5},
        {"path": "song.wav", "name": "song.wav", "kind": "audio", "size": 1},
    ]));
    assert_eq!(ok(&t.0.join("nothing"), "list", json!({})), json!({"folders": [], "media": []}));
}

#[test]
fn create_folder_nests_and_reports_clear_errors() {
    let t = Scratch::new();
    let lib = t.lib();
    assert_eq!(ok(&lib, "create_folder", json!({"name": "A"}))["path"], "A");
    assert_eq!(ok(&lib, "create_folder", json!({"parent": "A", "name": "B"}))["path"], "A/B");
    assert!(lib.join("A/B").is_dir());
    assert!(err(&lib, "create_folder", json!({"name": "A"})).contains("already exists"));
    assert!(err(&lib, "create_folder", json!({"name": ".hidden"})).contains("dot"));
    assert!(err(&lib, "create_folder", json!({"name": "x/y"})).contains("cannot contain"));
    assert!(err(&lib, "create_folder", json!({"parent": "Nope", "name": "x"})).contains("does not exist"));
    assert_eq!(err(&lib, "create_folder", json!({})), "name is required");
    assert_eq!(err(&lib, "create_folder", json!({"name": 3})), "name must be a text value");
    assert!(!lib.join("x").exists());
}

#[test]
fn absolute_and_parent_paths_are_rejected_and_nothing_changes() {
    let t = Scratch::new();
    let lib = t.lib();
    let outside = t.0.join("outside.png");
    fs::write(&outside, b"o").unwrap();
    fs::write(lib.join("a.png"), b"a").unwrap();
    let abs = outside.to_string_lossy().into_owned();
    assert!(err(&lib, "delete", json!({"path": abs})).contains("absolute"));
    assert!(err(&lib, "delete", json!({"path": "../outside.png"})).contains(".."));
    assert!(err(&lib, "rename", json!({"path": "a/../../outside.png", "name": "z.png"})).contains(".."));
    assert!(err(&lib, "move", json!({"path": "a.png", "to": ".."})).contains(".."));
    assert!(err(&lib, "move", json!({"path": "a.png", "to": "/tmp"})).contains("absolute"));
    assert!(err(&lib, "create_folder", json!({"parent": "..", "name": "x"})).contains(".."));
    assert_eq!(fs::read(&outside).unwrap(), b"o");
    assert_eq!(fs::read(lib.join("a.png")).unwrap(), b"a");
    assert!(ok(&lib, "trash_list", json!({}))["items"].as_array().unwrap().is_empty());
}

#[test]
fn rename_works_for_files_and_folders_with_the_suffix_rule() {
    let t = Scratch::new();
    let lib = t.lib();
    ok(&lib, "create_folder", json!({"name": "A"}));
    ok(&lib, "create_folder", json!({"name": "B"}));
    fs::write(lib.join("A/x.png"), b"x").unwrap();
    fs::write(lib.join("a.png"), b"1").unwrap();
    fs::write(lib.join("b.png"), b"2").unwrap();
    let r = ok(&lib, "rename", json!({"path": "a.png", "name": "c.png"}));
    assert_eq!(r, json!({"path": "c.png", "renamed": true}));
    assert_eq!(fs::read(lib.join("c.png")).unwrap(), b"1");
    assert!(!lib.join("a.png").exists());
    // taken name: suffix, both files keep their bytes
    assert_eq!(ok(&lib, "rename", json!({"path": "c.png", "name": "b.png"}))["path"], "b-2.png");
    assert_eq!(fs::read(lib.join("b.png")).unwrap(), b"2");
    assert_eq!(fs::read(lib.join("b-2.png")).unwrap(), b"1");
    // folder rename keeps contents; taken folder name is suffixed
    assert_eq!(ok(&lib, "rename", json!({"path": "A", "name": "B"}))["path"], "B-2");
    assert_eq!(fs::read(lib.join("B-2/x.png")).unwrap(), b"x");
    // same name: nothing happens
    assert_eq!(ok(&lib, "rename", json!({"path": "b.png", "name": "b.png"})), json!({"path": "b.png", "renamed": false}));
    // errors
    assert!(err(&lib, "rename", json!({"path": "missing.png", "name": "z.png"})).contains("not found"));
    assert!(err(&lib, "rename", json!({"path": "b.png", "name": "a/z.png"})).contains("cannot contain"));
    assert!(err(&lib, "rename", json!({"path": "", "name": "z"})).contains("library folder itself"));
    assert_eq!(fs::read(lib.join("b.png")).unwrap(), b"2");
}

#[test]
fn move_puts_items_into_folders_or_the_root_and_never_overwrites() {
    let t = Scratch::new();
    let lib = t.lib();
    ok(&lib, "create_folder", json!({"name": "A"}));
    ok(&lib, "create_folder", json!({"parent": "A", "name": "B"}));
    fs::write(lib.join("x.png"), b"top").unwrap();
    fs::write(lib.join("A/x.png"), b"inside").unwrap();
    assert_eq!(ok(&lib, "move", json!({"path": "x.png", "to": "A"}))["path"], "A/x-2.png");
    assert_eq!(fs::read(lib.join("A/x.png")).unwrap(), b"inside");
    assert_eq!(fs::read(lib.join("A/x-2.png")).unwrap(), b"top");
    assert_eq!(ok(&lib, "move", json!({"path": "A/B", "to": ""}))["path"], "B");
    assert!(lib.join("B").is_dir());
    assert_eq!(ok(&lib, "move", json!({"path": "A/x-2.png", "to": ""}))["path"], "x-2.png");
    assert!(err(&lib, "move", json!({"path": "A", "to": "A"})).contains("itself"));
    assert!(err(&lib, "move", json!({"path": "A", "to": "Nope"})).contains("does not exist"));
    assert!(err(&lib, "move", json!({"path": "x-2.png", "to": "A/x.png"})).contains("not a folder"));
    assert!(err(&lib, "move", json!({"path": "nope.png", "to": "A"})).contains("not found"));
    assert_eq!(fs::read(lib.join("x-2.png")).unwrap(), b"top");
}

#[test]
fn delete_goes_to_the_trash_and_restore_returns_it_with_the_same_bytes() {
    let t = Scratch::new();
    let lib = t.lib();
    ok(&lib, "create_folder", json!({"name": "A"}));
    fs::write(lib.join("A/x.png"), b"bytes").unwrap();
    fs::write(lib.join("y.png"), b"why").unwrap();
    let file = ok(&lib, "delete", json!({"path": "y.png"}));
    assert_eq!(file["trashed"]["original"], "y.png");
    assert_eq!(file["trashed"]["kind"], "file");
    let folder = ok(&lib, "delete", json!({"path": "A"}));
    assert_eq!(folder["trashed"]["kind"], "folder");
    assert!(!lib.join("A").exists() && !lib.join("y.png").exists());
    assert_eq!(ok(&lib, "list", json!({})), json!({"folders": [], "media": []}));
    let items = ok(&lib, "trash_list", json!({}));
    assert_eq!(items["items"].as_array().unwrap().len(), 2);
    let back = ok(&lib, "restore", json!({"id": folder["trashed"]["id"]}));
    assert_eq!(back["path"], "A");
    assert_eq!(fs::read(lib.join("A/x.png")).unwrap(), b"bytes");
    // original place taken: suffix rule
    fs::write(lib.join("y.png"), b"new").unwrap();
    assert_eq!(ok(&lib, "restore", json!({"id": file["trashed"]["id"]}))["path"], "y-2.png");
    assert_eq!(fs::read(lib.join("y.png")).unwrap(), b"new");
    assert_eq!(fs::read(lib.join("y-2.png")).unwrap(), b"why");
    assert!(ok(&lib, "trash_list", json!({}))["items"].as_array().unwrap().is_empty());
    assert!(err(&lib, "restore", json!({"id": "123"})).contains("not found"));
    assert!(err(&lib, "restore", json!({"id": "../x"})).contains("not a trash id"));
}

#[test]
fn delete_refuses_the_library_dot_dirs_and_missing_items() {
    let t = Scratch::new();
    let lib = t.lib();
    fs::create_dir_all(lib.join(".projects")).unwrap();
    fs::write(lib.join(".projects/p.png"), b"p").unwrap();
    assert!(err(&lib, "delete", json!({"path": ""})).contains("library folder itself"));
    assert!(err(&lib, "delete", json!({"path": ".projects"})).contains("not a library folder"));
    assert!(err(&lib, "delete", json!({"path": ".trash"})).contains("not a library folder"));
    assert!(err(&lib, "delete", json!({"path": "nope.png"})).contains("not found"));
    assert_eq!(fs::read(lib.join(".projects/p.png")).unwrap(), b"p");
}

#[test]
fn empty_trash_removes_only_trashed_items_and_reports_the_count() {
    let t = Scratch::new();
    let lib = t.lib();
    fs::write(lib.join("keep.png"), b"keep").unwrap();
    fs::write(lib.join("a.png"), b"a").unwrap();
    fs::write(lib.join("b.png"), b"b").unwrap();
    ok(&lib, "delete", json!({"path": "a.png"}));
    ok(&lib, "delete", json!({"path": "b.png"}));
    assert_eq!(ok(&lib, "empty_trash", json!({})), json!({"removed": 2}));
    assert!(ok(&lib, "trash_list", json!({}))["items"].as_array().unwrap().is_empty());
    assert_eq!(fs::read(lib.join("keep.png")).unwrap(), b"keep");
    assert_eq!(ok(&lib, "empty_trash", json!({})), json!({"removed": 0}));
}

#[test]
fn symlinked_folders_are_refused() {
    let t = Scratch::new();
    let lib = t.lib();
    let outside = t.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("o.png"), b"o").unwrap();
    std::os::unix::fs::symlink(&outside, lib.join("link")).unwrap();
    fs::write(lib.join("a.png"), b"a").unwrap();
    assert!(err(&lib, "delete", json!({"path": "link/o.png"})).contains("link"));
    assert!(err(&lib, "move", json!({"path": "a.png", "to": "link"})).contains("link"));
    assert!(err(&lib, "create_folder", json!({"parent": "link", "name": "x"})).contains("link"));
    assert_eq!(fs::read(outside.join("o.png")).unwrap(), b"o");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert_eq!(fs::read(lib.join("a.png")).unwrap(), b"a");
}

#[test]
fn unknown_commands_are_reported() {
    let t = Scratch::new();
    assert_eq!(err(&t.lib(), "explode", json!({})), "unknown library command \"explode\"");
}
