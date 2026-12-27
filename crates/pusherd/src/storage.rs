//! `storage.summary`: how much disk Pusher's files take.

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

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;
