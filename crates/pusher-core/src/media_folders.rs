//! Folders of the media library: real subdirectories of the library dir.
//! Pure filesystem rules, no UI. Dot entries (`.projects`, …) are never listed,
//! renamed, moved or deleted, and media is never deleted by a folder operation.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub(crate) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// A folder name the user typed: trimmed, one path component, not hidden.
pub fn validate_name(name: &str) -> io::Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("folder name is empty"));
    }
    if name.starts_with('.') {
        return Err(invalid("folder names cannot start with a dot"));
    }
    if name.contains(['/', '\\', '\0']) {
        return Err(invalid("folder names cannot contain / or \\"));
    }
    Ok(name.to_owned())
}

/// `path` is `root` or lives under it through visible, plain components only.
pub(crate) fn inside(root: &Path, path: &Path) -> io::Result<()> {
    let relative = path.strip_prefix(root).map_err(|_| invalid(format!("{} is outside the media library", path.display())))?;
    for part in relative.components() {
        match part {
            Component::Normal(name) if !name.to_string_lossy().starts_with('.') => {}
            _ => return Err(invalid(format!("{} is not a library folder", path.display()))),
        }
    }
    Ok(())
}

/// Every folder from `root` down to `path` (inclusive) is a real directory, not a symlink,
/// so no operation can reach outside the library or pull outside files in through a link.
pub(crate) fn no_links(root: &Path, path: &Path) -> io::Result<()> {
    let mut at = root.to_path_buf();
    for part in path.strip_prefix(root).map_err(|_| invalid("outside the media library"))?.components() {
        at.push(part);
        if fs::symlink_metadata(&at).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(invalid(format!("{} is a link, not a library folder", at.display())));
        }
    }
    Ok(())
}

/// Like `inside`, but the library root itself is not a valid target.
pub(crate) fn strictly_inside(root: &Path, path: &Path) -> io::Result<()> {
    inside(root, path)?;
    if path == root {
        return Err(invalid("the library folder itself cannot be changed"));
    }
    Ok(())
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// The import suffix rule (`media::import`): `name`, then `stem-2.ext`, `stem-3.ext`…
pub(crate) fn free_name(dir: &Path, name: &OsStr) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first) {
        return first;
    }
    let as_path = Path::new(name);
    let stem = as_path.file_stem().unwrap_or(name);
    for suffix in 2.. {
        let mut candidate = stem.to_os_string();
        candidate.push(format!("-{suffix}"));
        if let Some(ext) = as_path.extension() {
            candidate.push(".");
            candidate.push(ext);
        }
        let target = dir.join(candidate);
        if !exists(&target) {
            return target;
        }
    }
    unreachable!("unbounded iterator")
}

fn visible(entry: &fs::DirEntry) -> bool {
    !entry.file_name().to_string_lossy().starts_with('.')
}

/// Create folder `name` under `parent` (inside `root`). An existing name is an error.
pub fn create(root: &Path, parent: &Path, name: &str) -> io::Result<PathBuf> {
    let name = validate_name(name)?;
    inside(root, parent)?;
    no_links(root, parent)?;
    let path = parent.join(name);
    fs::create_dir(&path)?;
    Ok(path)
}

/// Rename a folder in place; a taken name gets the suffix rule (`Name-2`).
pub fn rename(root: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    rename_item(root, folder, name)
}

/// Rename a file or folder in place (same rules as `rename`).
pub fn rename_item(root: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    let name = validate_name(name)?;
    strictly_inside(root, folder)?;
    let parent = folder.parent().ok_or_else(|| invalid("folder has no parent"))?;
    no_links(root, parent)?;
    if folder.file_name() == Some(OsStr::new(&name)) {
        return Ok(folder.to_path_buf());
    }
    let target = free_name(parent, OsStr::new(&name));
    fs::rename(folder, &target)?;
    Ok(target)
}

/// Move a file or folder into `dest`; a taken name gets the suffix rule.
/// Moving to where it already is returns the same path.
pub fn move_to(root: &Path, item: &Path, dest: &Path) -> io::Result<PathBuf> {
    strictly_inside(root, item)?;
    inside(root, dest)?;
    no_links(root, item.parent().unwrap_or(root))?;
    no_links(root, dest)?;
    fs::symlink_metadata(item)?;
    if dest.starts_with(item) {
        return Err(invalid("a folder cannot be moved into itself"));
    }
    if item.parent() == Some(dest) {
        return Ok(item.to_path_buf());
    }
    let name = item.file_name().ok_or_else(|| invalid("item has no name"))?;
    let target = free_name(dest, name);
    fs::rename(item, &target)?;
    Ok(target)
}

/// Number of visible entries directly inside `folder`.
pub fn count(folder: &Path) -> io::Result<usize> {
    let mut n = 0;
    for entry in fs::read_dir(folder)? {
        if visible(&entry?) {
            n += 1;
        }
    }
    Ok(n)
}

/// Delete a folder after moving its entries to its parent (suffix rule on
/// collisions). Returns how many entries moved. Entries are never deleted: if
/// anything but hidden files cannot be moved the folder stays.
pub fn delete(root: &Path, folder: &Path) -> io::Result<usize> {
    strictly_inside(root, folder)?;
    no_links(root, folder)?;
    let parent = folder.parent().ok_or_else(|| invalid("folder has no parent"))?;
    let mut moved = 0;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !visible(&entry) {
            continue;
        }
        let target = free_name(parent, &entry.file_name());
        fs::rename(entry.path(), target)?;
        moved += 1;
    }
    // `remove_dir` refuses a non-empty directory, so hidden leftovers keep it.
    fs::remove_dir(folder)?;
    Ok(moved)
}

/// Visible folders directly inside `dir`, sorted. Symlinks are not followed.
pub fn subfolders(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if visible(&entry) && entry.file_type()?.is_dir() {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// Every visible folder below `root`, sorted by path. A missing root is empty.
pub fn all(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        match subfolders(&dir) {
            Ok(children) => {
                pending.extend(children.iter().cloned());
                found.extend(children);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
#[path = "media_folders_tests.rs"]
mod tests;
