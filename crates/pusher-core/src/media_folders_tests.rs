use super::*;
use std::fs;
use std::time::SystemTime;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        // Tests run in parallel and can read the same clock: a counter keeps each dir unique.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp = format!("{}-{n}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos());
        let dir = std::env::temp_dir().join(format!("pusher-folders-{}-{stamp}", std::process::id()));
        fs::create_dir_all(dir.join("media")).unwrap();
        Self(dir)
    }
    fn root(&self) -> PathBuf { self.0.join("media") }
}

impl Drop for Scratch {
    fn drop(&mut self) { fs::remove_dir_all(&self.0).unwrap(); }
}

fn kind(r: io::Result<impl std::fmt::Debug>) -> io::ErrorKind { r.unwrap_err().kind() }

#[test]
fn names_reject_separators_dots_hidden_and_empty() {
    assert_eq!(validate_name("  Trips 2026 ").unwrap(), "Trips 2026");
    for bad in ["", "   ", "a/b", "a\\b", "..", ".", ".hidden", ".projects", "x..y/z", "a\0b"] {
        assert_eq!(kind(validate_name(bad)), io::ErrorKind::InvalidInput, "{bad:?}");
    }
    assert_eq!(validate_name("a..b").unwrap(), "a..b");
}

#[test]
fn create_makes_nested_folders_and_rejects_bad_or_existing_names() {
    let t = Scratch::new();
    let root = t.root();
    let a = create(&root, &root, "A").unwrap();
    assert_eq!(a, root.join("A"));
    let b = create(&root, &a, "B").unwrap();
    assert!(b.is_dir());
    assert_eq!(kind(create(&root, &root, "A")), io::ErrorKind::AlreadyExists);
    assert_eq!(kind(create(&root, &root, "../x")), io::ErrorKind::InvalidInput);
    assert_eq!(kind(create(&root, &root, ".projects")), io::ErrorKind::InvalidInput);
    assert_eq!(kind(create(&root, &t.0, "outside")), io::ErrorKind::InvalidInput);
    assert!(!t.0.join("outside").exists());
    assert_eq!(subfolders(&root).unwrap(), [a.clone()]);
    assert_eq!(all(&root).unwrap(), [a, b]);
}

#[test]
fn rename_keeps_contents_and_suffixes_on_collision() {
    let t = Scratch::new();
    let root = t.root();
    let a = create(&root, &root, "A").unwrap();
    fs::write(a.join("x.png"), b"x").unwrap();
    let c = create(&root, &root, "C").unwrap();
    let renamed = rename(&root, &a, "Z").unwrap();
    assert_eq!(renamed, root.join("Z"));
    assert_eq!(fs::read(renamed.join("x.png")).unwrap(), b"x");
    assert!(!a.exists());
    assert_eq!(rename(&root, &c, "Z").unwrap(), root.join("Z-2"));
    assert_eq!(rename(&root, &root.join("Z-2"), "Z-2").unwrap(), root.join("Z-2"));
    assert_eq!(kind(rename(&root, &renamed, "a/b")), io::ErrorKind::InvalidInput);
    assert_eq!(kind(rename(&root, &renamed, ".x")), io::ErrorKind::InvalidInput);
    assert_eq!(kind(rename(&root, &root, "root")), io::ErrorKind::InvalidInput);
    assert!(renamed.is_dir());
}

#[test]
fn dot_dirs_and_paths_outside_the_library_are_never_touched() {
    let t = Scratch::new();
    let root = t.root();
    let projects = root.join(".projects");
    fs::create_dir(&projects).unwrap();
    fs::write(root.join("m.png"), b"m").unwrap();
    assert_eq!(kind(rename(&root, &projects, "open")), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &projects)), io::ErrorKind::InvalidInput);
    assert_eq!(kind(move_to(&root, &root.join("m.png"), &projects)), io::ErrorKind::InvalidInput);
    assert_eq!(kind(move_to(&root, &root.join("m.png"), &t.0)), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &t.0)), io::ErrorKind::InvalidInput);
    assert!(projects.is_dir() && root.join("m.png").is_file() && t.0.is_dir());
    assert!(subfolders(&root).unwrap().is_empty());
    assert!(all(&root).unwrap().is_empty());
}

#[test]
fn move_uses_the_import_suffix_rule_and_keeps_bytes() {
    let t = Scratch::new();
    let root = t.root();
    let a = create(&root, &root, "A").unwrap();
    fs::write(root.join("Photo.JPG"), b"root").unwrap();
    fs::write(a.join("Photo.JPG"), b"in-a").unwrap();
    fs::write(a.join("Photo-2.JPG"), b"in-a-2").unwrap();
    let moved = move_to(&root, &root.join("Photo.JPG"), &a).unwrap();
    assert_eq!(moved, a.join("Photo-3.JPG"));
    assert_eq!(fs::read(&moved).unwrap(), b"root");
    assert_eq!(fs::read(a.join("Photo.JPG")).unwrap(), b"in-a");
    assert!(!root.join("Photo.JPG").exists());
    // moving back to the root
    let back = move_to(&root, &a.join("Photo.JPG"), &root).unwrap();
    assert_eq!(back, root.join("Photo.JPG"));
    // same folder is a no-op
    assert_eq!(move_to(&root, &back, &root).unwrap(), back);
    assert_eq!(fs::read(&back).unwrap(), b"in-a");
    assert_eq!(kind(move_to(&root, &root.join("missing.png"), &a)), io::ErrorKind::NotFound);
}

#[test]
fn a_folder_cannot_move_into_itself_or_a_descendant() {
    let t = Scratch::new();
    let root = t.root();
    let a = create(&root, &root, "A").unwrap();
    let b = create(&root, &a, "B").unwrap();
    assert_eq!(kind(move_to(&root, &a, &a)), io::ErrorKind::InvalidInput);
    assert_eq!(kind(move_to(&root, &a, &b)), io::ErrorKind::InvalidInput);
    assert!(a.is_dir() && b.is_dir());
    let c = create(&root, &root, "C").unwrap();
    assert_eq!(move_to(&root, &b, &c).unwrap(), c.join("B"));
}

#[test]
fn deleting_a_folder_moves_everything_up_and_never_deletes_media() {
    let t = Scratch::new();
    let root = t.root();
    let a = create(&root, &root, "A").unwrap();
    let b = create(&root, &a, "B").unwrap();
    fs::write(b.join("deep.mp4"), b"deep").unwrap();
    fs::write(a.join("one.png"), b"one").unwrap();
    fs::write(root.join("one.png"), b"top").unwrap();
    assert_eq!(count(&a).unwrap(), 2);
    assert_eq!(delete(&root, &a).unwrap(), 2);
    assert!(!a.exists());
    assert_eq!(fs::read(root.join("one.png")).unwrap(), b"top");
    assert_eq!(fs::read(root.join("one-2.png")).unwrap(), b"one");
    assert_eq!(fs::read(root.join("B/deep.mp4")).unwrap(), b"deep");
    // an empty folder is simply removed
    let e = create(&root, &root, "E").unwrap();
    assert_eq!(count(&e).unwrap(), 0);
    assert_eq!(delete(&root, &e).unwrap(), 0);
    assert!(!e.exists());
    assert_eq!(kind(delete(&root, &root)), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &root.join("nope"))), io::ErrorKind::NotFound);
}

#[test]
fn all_lists_visible_folders_and_skips_dot_dirs() {
    let t = Scratch::new();
    let root = t.root();
    let a = create(&root, &root, "A").unwrap();
    let b = create(&root, &a, "B").unwrap();
    fs::write(root.join("top.png"), b"1").unwrap();
    fs::write(a.join("mid.wav"), b"2").unwrap();
    fs::write(b.join("deep.mp4"), b"3").unwrap();
    fs::write(b.join("notes.txt"), b"4").unwrap();
    let hidden = root.join(".projects/media-1/assets");
    fs::create_dir_all(&hidden).unwrap();
    fs::write(hidden.join("asset-1.png"), b"5").unwrap();
    fs::create_dir(root.join(".trash")).unwrap();
    fs::write(root.join(".trash/gone.png"), b"6").unwrap();
    assert_eq!(all(&root).unwrap(), [a.clone(), b.clone()]);
    assert!(all(&root.join("missing")).unwrap().is_empty());
}

#[test]
fn symlinked_folders_are_refused_so_nothing_leaves_or_enters_the_library_through_them() {
    let s = Scratch::new();
    let root = s.root();
    let outside = s.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("private.txt"), b"keep").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("sym")).unwrap();
    fs::write(root.join("clip.mp4"), b"clip").unwrap();
    // A move into the link would put the file outside the library.
    assert_eq!(kind(move_to(&root, &root.join("clip.mp4"), &root.join("sym"))), io::ErrorKind::InvalidInput);
    assert_eq!(fs::read(root.join("clip.mp4")).unwrap(), b"clip");
    // Deleting the link would pull the outside folder's contents in.
    assert_eq!(kind(delete(&root, &root.join("sym"))), io::ErrorKind::InvalidInput);
    assert_eq!(fs::read(outside.join("private.txt")).unwrap(), b"keep");
    assert!(!root.join("private.txt").exists());
    // Nothing is created, renamed or moved from beneath it either.
    assert_eq!(kind(create(&root, &root.join("sym"), "New")), io::ErrorKind::InvalidInput);
    assert_eq!(kind(move_to(&root, &root.join("sym").join("private.txt"), &root)), io::ErrorKind::InvalidInput);
    assert!(!outside.join("New").exists() && outside.join("private.txt").exists());
}

#[test]
fn deleting_a_folder_that_holds_a_file_of_its_own_name_keeps_both_bytes() {
    let s = Scratch::new();
    let root = s.root();
    fs::create_dir(root.join("b")).unwrap();
    fs::write(root.join("b").join("b"), b"inner").unwrap();
    assert_eq!(delete(&root, &root.join("b")).unwrap(), 1);
    assert_eq!(fs::read(root.join("b-2")).unwrap(), b"inner");
    assert!(!root.join("b").exists());
}
