//! `storage.summary`: how much disk Pusher's files take. `storage.cleanup`: free that of old renders.

use crate::store::Store;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Walk {
    /// `(device, inode)` of the files already counted.
    seen: HashSet<(u64, u64)>,
    unreadable: u64,
}

impl Walk {
    /// Bytes of the files under `top` not counted before. Links are never followed.
    fn bytes(&mut self, top: PathBuf) -> u64 {
        let mut total = 0;
        let mut pending = vec![top];
        while let Some(path) = pending.pop() {
            let read = fs::symlink_metadata(&path).and_then(|m| {
                if m.is_file() && self.seen.insert((m.dev(), m.ino())) {
                    total += m.len();
                } else if m.is_dir() {
                    for entry in fs::read_dir(&path)? {
                        pending.push(entry?.path());
                    }
                }
                Ok(())
            });
            if read.is_err_and(|e| e.kind() != io::ErrorKind::NotFound) {
                self.unreadable += 1;
            }
        }
        total
    }
}

/// Bytes by kind over every workspace root. Each file counts once, under the first kind that reaches it.
pub(crate) fn summary(data: &Path, roots: &[PathBuf]) -> Value {
    let mut walk = Walk::default();
    // A linked media folder is not followed, so neither is the trash inside it.
    let libraries: Vec<PathBuf> = roots.iter().map(|r| r.join("media")).filter(|m| fs::symlink_metadata(m).is_ok_and(|m| m.is_dir())).collect();
    let trash: u64 = libraries.iter().map(|m| walk.bytes(m.join(".trash"))).sum();
    let backups = walk.bytes(data.join("backups"));
    let renders: u64 = roots.iter().map(|r| walk.bytes(r.join("renders"))).sum();
    let mut projects: u64 = roots.iter().map(|r| walk.bytes(r.join("projects"))).sum();
    projects += walk.bytes(data.join("agent-videos"));
    let library: u64 = libraries.into_iter().map(|m| walk.bytes(m)).sum();
    json!({"renders": renders, "projects": projects, "library": library, "trash": trash, "backups": backups,
           "total": renders + projects + library + trash + backups, "unreadable": walk.unreadable})
}

pub(crate) const MIN_CLEANUP_DAYS: i64 = 7;

fn identity(m: &fs::Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}

/// The file at `path` when it is a plain file inside one of these `renders/` folders, reached without any link.
fn render_file(renders: &[PathBuf], path: &Path) -> Option<fs::Metadata> {
    let file = fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
    let parent = path.parent()?;
    renders.iter().any(|dir| {
        fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
            && parent.strip_prefix(dir).is_ok_and(|below| {
                fs::canonicalize(dir).ok().zip(fs::canonicalize(parent).ok()).is_some_and(|(dir, parent)| parent == dir.join(below).components().collect::<PathBuf>())
            })
    })
    .then_some(file)
}

/// Delete (or with `dry_run` only count) the rendered videos of posts published more than
/// `older_than_days` ago. A file that anything else still names is kept.
pub(crate) fn cleanup(st: &Store, roots: &[PathBuf], older_than_days: i64, dry_run: bool, now: i64) -> Result<Value, String> {
    if older_than_days < MIN_CLEANUP_DAYS {
        return Err(format!("older_than_days must be at least {MIN_CLEANUP_DAYS}."));
    }
    let renders: Vec<PathBuf> = roots.iter().map(|r| r.join("renders")).collect();
    let sql = |e: rusqlite::Error| e.to_string();
    let old: HashSet<i64> = st.published_before(now.saturating_sub(older_than_days.saturating_mul(86_400))).map_err(sql)?.into_iter().collect();
    let (mine, others): (Vec<_>, Vec<_>) = st.list_slots().map_err(sql)?.into_iter().partition(|s| old.contains(&s.id));
    // Compared as files, following links: any other name for a needed file protects it.
    let needed: HashSet<(u64, u64)> = others
        .into_iter()
        .map(|s| s.output)
        .chain(st.files_in_use().map_err(sql)?)
        .filter_map(|p| fs::metadata(p).ok())
        .map(|m| identity(&m))
        .collect();
    let mut seen = HashSet::new();
    let (mut files, mut bytes) = (0u64, 0u64);
    for slot in mine {
        let Some(file) = render_file(&renders, &slot.output) else { continue };
        if needed.contains(&identity(&file)) || !seen.insert(identity(&file)) || (!dry_run && fs::remove_file(&slot.output).is_err()) {
            continue;
        }
        files += 1;
        bytes += file.len();
    }
    Ok(json!({"files": files, "bytes": bytes}))
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
