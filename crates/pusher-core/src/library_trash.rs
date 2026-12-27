//! Recoverable trash inside the media library.
//!
//! `delete` moves a file or folder into `<library>/.trash/<id>/payload` and writes
//! `<library>/.trash/<id>/manifest.json` (original relative path, time, kind). The trash is a
//! dot dir, so it never shows in media listings. `restore` puts an item back at its original
//! place; only `empty` ever removes data.

use crate::media_folders::{free_name, invalid, no_links, strictly_inside};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const TRASH: &str = ".trash";
const MANIFEST: &str = "manifest.json";
const PAYLOAD: &str = "payload";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::File => "file",
            Kind::Folder => "folder",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    /// Library-relative path, `/` separated.
    pub original: String,
    /// Unix seconds.
    pub deleted_at: u64,
    pub kind: Kind,
}

fn trash_dir(root: &Path) -> PathBuf {
    root.join(TRASH)
}

fn plain_trash(root: &Path) -> io::Result<PathBuf> {
    let dir = trash_dir(root);
    if fs::symlink_metadata(&dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err(invalid("the trash folder is a link, not a library folder"));
    }
    Ok(dir)
}

/// Move a file or folder into the trash. The library root, dot entries, paths outside the
/// library and paths through symlinked folders are refused.
pub fn delete(root: &Path, item: &Path) -> io::Result<Entry> {
    strictly_inside(root, item)?;
    no_links(root, item.parent().unwrap_or(root))?;
    let meta = fs::symlink_metadata(item)?;
    let kind = if meta.is_dir() { Kind::Folder } else { Kind::File };
    let relative = item.strip_prefix(root).map_err(|_| invalid("outside the media library"))?;
    let original = relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    let trash = plain_trash(root)?;
    fs::create_dir_all(&trash)?;
    let deleted_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut id = format!("{nanos}");
    for n in 2.. {
        match fs::create_dir(trash.join(&id)) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => id = format!("{nanos}-{n}"),
            Err(e) => return Err(e),
        }
    }
    let dir = trash.join(&id);
    let manifest = json!({"original": original, "deleted_at": deleted_at, "kind": kind.as_str()});
    let written = write_synced(&dir.join(MANIFEST), &manifest.to_string()).and_then(|_| fs::rename(item, dir.join(PAYLOAD)));
    if let Err(e) = written {
        // Nothing was moved; drop only the entry scaffolding we just made.
        let _ = fs::remove_file(dir.join(MANIFEST));
        let _ = fs::remove_dir(&dir);
        return Err(e);
    }
    Ok(Entry { id, original, deleted_at, kind })
}

/// A power cut after the item moved must not leave an empty manifest behind.
fn write_synced(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    io::Write::write_all(&mut file, text.as_bytes())?;
    file.sync_all()
}

/// A trashed item whose manifest cannot be read: listed so it can be seen and emptied.
fn damaged(trash: &Path, id: &str) -> Option<Entry> {
    let meta = fs::symlink_metadata(trash.join(id).join(PAYLOAD)).ok()?;
    let deleted_at = fs::metadata(trash.join(id)).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let kind = if meta.is_dir() { Kind::Folder } else { Kind::File };
    Some(Entry { id: id.to_owned(), original: format!("Damaged item {id}"), deleted_at, kind })
}

fn read_entry(trash: &Path, id: &str) -> io::Result<Entry> {
    let text = fs::read_to_string(trash.join(id).join(MANIFEST))?;
    let value: Value = serde_json::from_str(&text).map_err(|e| invalid(format!("trash manifest of {id} is damaged: {e}")))?;
    let original = value["original"].as_str().ok_or_else(|| invalid("trash manifest has no original path"))?.to_owned();
    let kind = match value["kind"].as_str() {
        Some("folder") => Kind::Folder,
        _ => Kind::File,
    };
    Ok(Entry { id: id.to_owned(), original, deleted_at: value["deleted_at"].as_u64().unwrap_or(0), kind })
}

/// Trash entries, oldest first. A library without trash lists nothing; damaged entries are listed as such.
pub fn list(root: &Path) -> io::Result<Vec<Entry>> {
    let trash = plain_trash(root)?;
    let reader = match fs::read_dir(&trash) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for item in reader {
        let item = item?;
        if !item.file_type()?.is_dir() {
            continue;
        }
        let id = item.file_name().to_string_lossy().into_owned();
        entries.extend(read_entry(&trash, &id).ok().or_else(|| damaged(&trash, &id)));
    }
    entries.sort_by(|a, b| (a.deleted_at, a.id.len(), &a.id).cmp(&(b.deleted_at, b.id.len(), &b.id)));
    Ok(entries)
}

/// Put a trashed item back at its original place. Missing folders are recreated; a taken name
/// gets the suffix rule. Returns the restored path.
pub fn restore(root: &Path, id: &str) -> io::Result<PathBuf> {
    if id.is_empty() || id.starts_with('.') || id.contains(['/', '\\', '\0']) {
        return Err(invalid(format!("{id:?} is not a trash id")));
    }
    let trash = plain_trash(root)?;
    let entry = read_entry(&trash, id).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound { io::Error::new(io::ErrorKind::NotFound, format!("trash item {id} not found")) } else { e }
    })?;
    let relative = Path::new(&entry.original);
    let mut parts = Vec::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) if !name.to_string_lossy().starts_with('.') => parts.push(name.to_owned()),
            _ => return Err(invalid(format!("{} is not a valid original path", entry.original))),
        }
    }
    let name = parts.pop().ok_or_else(|| invalid("trash manifest has no original path"))?;
    let mut parent = root.to_path_buf();
    for part in parts {
        parent.push(part);
        if fs::symlink_metadata(&parent).is_err() {
            fs::create_dir(&parent)?;
        }
        no_links(root, &parent)?;
        if !parent.is_dir() {
            return Err(invalid(format!("{} is not a folder", parent.display())));
        }
    }
    let target = free_name(&parent, &name);
    fs::rename(trash.join(id).join(PAYLOAD), &target)?;
    // Only bookkeeping is dropped here: the payload already left the entry.
    let _ = fs::remove_file(trash.join(id).join(MANIFEST));
    let _ = fs::remove_dir(trash.join(id));
    Ok(target)
}

/// Permanently remove everything in the trash. Returns how many entries were removed.
/// This is the only function that removes data.
pub fn empty(root: &Path) -> io::Result<usize> {
    let trash = plain_trash(root)?;
    let reader = match fs::read_dir(&trash) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for item in reader {
        let item = item?;
        let path = item.path();
        if item.file_type()?.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
        removed += 1;
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "library_trash_tests.rs"]
mod tests;
