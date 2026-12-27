//! `metrics.export`: a workspace's posts and their latest numbers as CSV in its media library.

use crate::store::{ExportRow, Store};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const HEADER: &str = "slot_id,account,network,title,template,variant,scheduled_at,published_at,privacy,visibility,post_id,measured_at,views,likes,comments,shares";

/// A quoted cell that a spreadsheet reads as text, never as a formula. Nothing is an empty cell.
fn text_cell(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let formula = value.starts_with(['\t', '\r', '\n']) || value.trim_start().starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']);
    format!("\"{}{}\"", if formula { "'" } else { "" }, value.replace('"', "\"\""))
}

fn time_cell(at: Option<i64>) -> String {
    at.and_then(|at| jiff::Timestamp::from_second(at).ok()).map(|t| t.to_string()).unwrap_or_default()
}

fn csv(rows: &[ExportRow]) -> String {
    let mut out = format!("{HEADER}\r\n");
    for r in rows {
        let text = |v: &Option<String>| text_cell(v.as_deref().unwrap_or_default());
        let number = |v: Option<i64>| v.map(|v| v.to_string()).unwrap_or_default();
        let cells = [
            r.slot_id.to_string(),
            text_cell(&r.account),
            text(&r.network),
            text_cell(&r.title),
            text(&r.template),
            text(&r.variant),
            time_cell(Some(r.scheduled_at)),
            time_cell(r.published_at),
            text(&r.privacy),
            text(&r.visibility),
            text(&r.post_id),
            time_cell(r.measured_at),
            number(r.views),
            number(r.likes),
            number(r.comments),
            number(r.shares),
        ];
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

/// Write a new file in `dir`; an existing name (a file or a link) is never opened.
fn write_new(dir: &Path, now: i64, content: &str) -> Result<PathBuf, String> {
    let failed = |e: &dyn std::fmt::Display| format!("Could not write the export: {e}");
    let stamp = jiff::Timestamp::from_second(now).map_err(|e| failed(&e))?.strftime("%Y%m%d-%H%M%SZ").to_string();
    for n in 1.. {
        let suffix = if n == 1 { String::new() } else { format!("-{n}") };
        let path = dir.join(format!("metrics-{stamp}{suffix}.csv"));
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(e) = file.write_all(content.as_bytes()).and_then(|()| file.sync_all()) {
                    let _ = fs::remove_file(&path);
                    return Err(failed(&e));
                }
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(failed(&e)),
        }
    }
    unreachable!("the suffixes do not run out")
}

fn exports_dir(media: &Path) -> Result<PathBuf, String> {
    let failed = |e: io::Error| format!("Could not create the exports folder: {e}");
    fs::create_dir_all(media).map_err(failed)?;
    let dir = media.join("exports");
    match fs::create_dir(&dir) {
        Ok(()) => Ok(dir),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => Ok(dir),
            _ => Err("The exports folder in the media library is not a plain folder.".into()),
        },
        Err(e) => Err(failed(e)),
    }
}

pub(crate) fn metrics(store: &Mutex<Store>, workspace: i64, now: i64) -> Result<Value, String> {
    let (root, rows) = {
        let st = store.lock().unwrap_or_else(|e| e.into_inner());
        let w = st.get_workspace(workspace).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
        (crate::flow::workspace_root(&w)?, st.export_rows(workspace).map_err(|e| e.to_string())?)
    };
    let media = root.join("media");
    let path = write_new(&exports_dir(&media)?, now, &csv(&rows))?;
    let relative = path.strip_prefix(&media).unwrap_or(&path);
    Ok(json!({"path": path, "relative": relative, "rows": rows.len()}))
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
