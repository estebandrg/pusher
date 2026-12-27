use super::*;
use crate::media_folders as folders;
use std::time::SystemTime;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        // Tests run in parallel and can read the same clock: a counter keeps each dir unique.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp = format!("{}-{n}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos());
        let dir = std::env::temp_dir().join(format!("pusher-trash-{}-{stamp}", std::process::id()));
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
fn delete_moves_a_file_to_the_trash_with_a_manifest_and_hides_it_from_listing() {
    let t = Scratch::new();
    let root = t.root();
    fs::write(root.join("a.png"), b"AAA").unwrap();
    let entry = delete(&root, &root.join("a.png")).unwrap();
    assert!(!root.join("a.png").exists());
    assert_eq!(entry.original, "a.png");
    assert_eq!(entry.kind, Kind::File);
    let listed = list(&root).unwrap();
    assert_eq!(listed, [entry.clone()]);
    assert!(root.join(".trash").join(&entry.id).join("manifest.json").is_file());
    let bytes: Vec<Vec<u8>> = fs::read_dir(root.join(".trash").join(&entry.id)).unwrap()
        .map(|e| e.unwrap().path()).filter(|p| p.is_file() && !p.ends_with("manifest.json")).map(|p| fs::read(p).unwrap()).collect();
    assert_eq!(bytes, [b"AAA".to_vec()]);
    assert!(folders::all(&root).unwrap().is_empty());
}

#[test]
fn deleting_a_folder_keeps_its_whole_tree_and_restore_puts_it_back() {
    let t = Scratch::new();
    let root = t.root();
    let a = folders::create(&root, &root, "A").unwrap();
    let b = folders::create(&root, &a, "B").unwrap();
    fs::write(b.join("deep.png"), b"deep").unwrap();
    fs::write(a.join("mid.png"), b"mid").unwrap();
    let entry = delete(&root, &a).unwrap();
    assert_eq!(entry.kind, Kind::Folder);
    assert!(!a.exists());
    let back = restore(&root, &entry.id).unwrap();
    assert_eq!(back, a);
    assert_eq!(fs::read(b.join("deep.png")).unwrap(), b"deep");
    assert_eq!(fs::read(a.join("mid.png")).unwrap(), b"mid");
    assert!(list(&root).unwrap().is_empty());
}

#[test]
fn restore_recreates_missing_folders_and_uses_the_suffix_rule_on_collision() {
    let t = Scratch::new();
    let root = t.root();
    let a = folders::create(&root, &root, "A").unwrap();
    let b = folders::create(&root, &a, "B").unwrap();
    fs::write(b.join("x.png"), b"old").unwrap();
    let entry = delete(&root, &b.join("x.png")).unwrap();
    // The folder chain is gone; a new file now sits at the original place.
    delete(&root, &a).unwrap();
    assert!(!a.exists());
    let restored = restore(&root, &entry.id).unwrap();
    assert_eq!(restored, b.join("x.png"));
    assert_eq!(fs::read(&restored).unwrap(), b"old");

    let second = delete(&root, &b.join("x.png")).unwrap();
    fs::write(b.join("x.png"), b"new").unwrap();
    let again = restore(&root, &second.id).unwrap();
    assert_eq!(again, b.join("x-2.png"));
    assert_eq!(fs::read(b.join("x.png")).unwrap(), b"new");
    assert_eq!(fs::read(b.join("x-2.png")).unwrap(), b"old");
}

#[test]
fn same_name_deleted_twice_gives_two_entries_with_their_own_bytes() {
    let t = Scratch::new();
    let root = t.root();
    fs::write(root.join("a.png"), b"1").unwrap();
    let first = delete(&root, &root.join("a.png")).unwrap();
    fs::write(root.join("a.png"), b"2").unwrap();
    let second = delete(&root, &root.join("a.png")).unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(list(&root).unwrap().len(), 2);
    restore(&root, &first.id).unwrap();
    restore(&root, &second.id).unwrap();
    assert_eq!(fs::read(root.join("a.png")).unwrap(), b"1");
    assert_eq!(fs::read(root.join("a-2.png")).unwrap(), b"2");
}

#[test]
fn empty_removes_trash_contents_only() {
    let t = Scratch::new();
    let root = t.root();
    assert_eq!(empty(&root).unwrap(), 0);
    fs::write(root.join("keep.png"), b"keep").unwrap();
    fs::write(root.join("a.png"), b"1").unwrap();
    fs::write(root.join("b.png"), b"2").unwrap();
    delete(&root, &root.join("a.png")).unwrap();
    delete(&root, &root.join("b.png")).unwrap();
    assert_eq!(empty(&root).unwrap(), 2);
    assert!(list(&root).unwrap().is_empty());
    assert_eq!(fs::read(root.join("keep.png")).unwrap(), b"keep");
}

#[test]
fn unsafe_targets_are_refused_and_nothing_moves() {
    let t = Scratch::new();
    let root = t.root();
    fs::write(root.join("a.png"), b"1").unwrap();
    fs::create_dir_all(root.join(".projects")).unwrap();
    fs::write(root.join(".projects/p.png"), b"p").unwrap();
    let outside = t.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("o.png"), b"o").unwrap();
    assert_eq!(kind(delete(&root, &root)), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &root.join(".projects"))), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &root.join(".projects/p.png"))), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &root.join(".trash"))), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &outside.join("o.png"))), io::ErrorKind::InvalidInput);
    assert_eq!(kind(delete(&root, &root.join("nope.png"))), io::ErrorKind::NotFound);
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
    assert_eq!(kind(delete(&root, &root.join("link/o.png"))), io::ErrorKind::InvalidInput);
    assert_eq!(fs::read(outside.join("o.png")).unwrap(), b"o");
    assert_eq!(fs::read(root.join(".projects/p.png")).unwrap(), b"p");
    assert_eq!(fs::read(root.join("a.png")).unwrap(), b"1");
    assert!(list(&root).unwrap().is_empty());
}

#[test]
fn restore_refuses_unknown_ids_and_symlinked_destinations() {
    let t = Scratch::new();
    let root = t.root();
    for bad in ["", "..", "../x", "a/b", ".x", "missing-1"] {
        assert!(restore(&root, bad).is_err(), "{bad:?}");
    }
    let a = folders::create(&root, &root, "A").unwrap();
    fs::write(a.join("x.png"), b"x").unwrap();
    let entry = delete(&root, &a.join("x.png")).unwrap();
    delete(&root, &a).unwrap();
    let outside = t.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("A")).unwrap();
    assert_eq!(kind(restore(&root, &entry.id)), io::ErrorKind::InvalidInput);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(list(&root).unwrap().len(), 2);
}

#[test]
fn an_entry_with_a_damaged_manifest_is_still_listed_and_can_be_emptied() {
    let t = Scratch::new();
    let root = t.root();
    fs::write(root.join("a.txt"), "a").unwrap();
    let entry = delete(&root, &root.join("a.txt")).unwrap();
    fs::write(root.join(TRASH).join(&entry.id).join(MANIFEST), "").unwrap();
    let listed = list(&root).unwrap();
    assert_eq!((listed.len(), listed[0].id.as_str(), listed[0].original.starts_with("Damaged")), (1, entry.id.as_str(), true));
    assert!(restore(&root, &entry.id).is_err());
    empty(&root).unwrap();
    assert!(list(&root).unwrap().is_empty());
}
