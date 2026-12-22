//! Workspace media library commands (folders, rename, move, trash) for the agent and the app.
//!
//! Plain functions: each takes the workspace library dir plus JSON args and returns JSON.
//! Every path in the args is library-relative; absolute paths and `..` are refused.

use pusher_core::{library_trash, media_folders as folders};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Run one library command. `cmd` is one of: list, create_folder, rename, move, delete,
/// trash_list, restore, empty_trash.
pub fn handle(library: &Path, cmd: &str, args: &Value) -> Result<Value, String> {
    match cmd {
        "list" => list(library),
        "create_folder" => create_folder(library, args),
        "rename" => rename(library, args),
        "move" => move_item(library, args),
        "delete" => delete(library, args),
        "trash_list" => trash_list(library),
        "restore" => restore(library, args),
        "empty_trash" => empty_trash(library),
        other => Err(format!("unknown library command {other:?}")),
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s),
        Some(_) => Err(format!("{key} must be a text value")),
        None => Err(format!("{key} is required")),
    }
}

fn optional<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    if args.get(key).map_or(true, Value::is_null) {
        return Ok("");
    }
    text(args, key)
}

/// A library-relative path to a real path under `library`. `""` is the library itself.
fn resolve(library: &Path, relative: &str) -> Result<PathBuf, String> {
    if relative.contains('\0') {
        return Err("paths cannot contain NUL".into());
    }
    let mut path = library.to_path_buf();
    for part in Path::new(relative).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir => return Err(format!("{relative:?} uses .. which is not allowed; paths are relative to the media library")),
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("{relative:?} is absolute; use a path relative to the media library"))
            }
        }
    }
    Ok(path)
}

fn relative(library: &Path, path: &Path) -> String {
    path.strip_prefix(library)
        .map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
        .unwrap_or_default()
}

fn describe(what: &str, e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => format!("{what}: not found in the media library"),
        io::ErrorKind::AlreadyExists => format!("{what}: that name already exists"),
        io::ErrorKind::InvalidInput => format!("{what}: {e}"),
        _ => format!("{what}: {e}"),
    }
}

fn media_kind(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" => "image",
        "mp4" | "mov" | "webm" | "m4v" => "video",
        "mp3" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "flac" => "audio",
        _ => return None,
    })
}

fn list(library: &Path) -> Result<Value, String> {
    let all = folders::all(library).map_err(|e| describe("list", e))?;
    let mut dirs = vec![library.to_path_buf()];
    dirs.extend(all.iter().cloned());
    let mut media = Vec::new();
    for dir in dirs {
        let reader = match fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(describe("list", e)),
        };
        for entry in reader {
            let entry = entry.map_err(|e| describe("list", e))?;
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
            let Some(kind) = media_kind(&path).filter(|_| is_file && !hidden) else { continue };
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            media.push(json!({"path": relative(library, &path), "name": entry.file_name().to_string_lossy(), "kind": kind, "size": size}));
        }
    }
    media.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let folders: Vec<Value> = all.iter().map(|f| json!({"path": relative(library, f), "name": f.file_name().unwrap_or_default().to_string_lossy()})).collect();
    Ok(json!({"folders": folders, "media": media}))
}

fn create_folder(library: &Path, args: &Value) -> Result<Value, String> {
    let parent = resolve(library, optional(args, "parent")?)?;
    let name = text(args, "name")?;
    let made = folders::create(library, &parent, name).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => format!("create_folder: a folder or file named {:?} already exists there", name.trim()),
        io::ErrorKind::NotFound => "create_folder: the parent folder does not exist".to_owned(),
        _ => describe("create_folder", e),
    })?;
    Ok(json!({"path": relative(library, &made)}))
}

fn rename(library: &Path, args: &Value) -> Result<Value, String> {
    let item = resolve(library, text(args, "path")?)?;
    let name = text(args, "name")?;
    fs::symlink_metadata(&item).map_err(|e| describe("rename", e)).and_then(|_| Ok(()))?;
    let done = folders::rename_item(library, &item, name).map_err(|e| describe("rename", e))?;
    Ok(json!({"path": relative(library, &done), "renamed": done != item}))
}

fn move_item(library: &Path, args: &Value) -> Result<Value, String> {
    let item = resolve(library, text(args, "path")?)?;
    let dest = resolve(library, optional(args, "to")?)?;
    match fs::symlink_metadata(&dest) {
        Ok(m) if m.file_type().is_symlink() => return Err("move: the destination is a link, not a library folder".into()),
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err("move: the destination is not a folder".into()),
        Err(_) => return Err("move: the destination folder does not exist".into()),
    }
    let done = folders::move_to(library, &item, &dest).map_err(|e| describe("move", e))?;
    Ok(json!({"path": relative(library, &done)}))
}

fn entry_json(entry: &library_trash::Entry) -> Value {
    json!({"id": entry.id, "original": entry.original, "deleted_at": entry.deleted_at, "kind": entry.kind.as_str()})
}

fn delete(library: &Path, args: &Value) -> Result<Value, String> {
    let item = resolve(library, text(args, "path")?)?;
    let entry = library_trash::delete(library, &item).map_err(|e| describe("delete", e))?;
    Ok(json!({"trashed": entry_json(&entry)}))
}

fn trash_list(library: &Path) -> Result<Value, String> {
    let entries = library_trash::list(library).map_err(|e| describe("trash_list", e))?;
    Ok(json!({"items": entries.iter().map(entry_json).collect::<Vec<_>>()}))
}

fn restore(library: &Path, args: &Value) -> Result<Value, String> {
    let id = text(args, "id")?;
    let path = library_trash::restore(library, id).map_err(|e| describe("restore", e))?;
    Ok(json!({"path": relative(library, &path)}))
}

fn empty_trash(library: &Path) -> Result<Value, String> {
    let removed = library_trash::empty(library).map_err(|e| describe("empty_trash", e))?;
    Ok(json!({"removed": removed}))
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod tests;
