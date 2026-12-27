//! The "disk used" card and freeing the renders of old posts.

use super::*;
use serde_json::{Value, json};

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    let units = ["KB", "MB", "GB", "TB"];
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", units[unit])
}

fn rows(data: &Value) -> Option<Vec<(&'static str, String)>> {
    [("renders", "Renders"), ("projects", "Projects"), ("library", "Media library"), ("trash", "Trash"), ("backups", "Database backups"), ("total", "Total")]
        .into_iter()
        .map(|(key, label)| Some((label, size(data[key].as_u64()?))))
        .collect()
}

const OLDER_THAN_DAYS: u64 = 30;

/// Freeing old renders: a dry run first, and a second press to delete.
#[derive(Debug, Default)]
pub(super) struct Cleanup {
    state: CleanupState,
}

#[derive(Debug, Default, Clone, PartialEq)]
enum CleanupState {
    #[default]
    Idle,
    Checking,
    Found { files: u64, bytes: u64 },
    Freeing,
    Done { files: u64, bytes: u64 },
    Failed(String),
}

impl Cleanup {
    /// What to send for this press, or nothing while an answer is awaited.
    fn press(&mut self) -> Option<Value> {
        let dry_run = match self.state {
            CleanupState::Checking | CleanupState::Freeing => return None,
            CleanupState::Found { files, .. } => files == 0,
            _ => true,
        };
        self.state = if dry_run { CleanupState::Checking } else { CleanupState::Freeing };
        Some(json!({"older_than_days": OLDER_THAN_DAYS, "dry_run": dry_run}))
    }

    /// True when files were deleted, so the disk use has to be measured again.
    fn answered(&mut self, reply: Result<Value, String>) -> bool {
        let freeing = self.state == CleanupState::Freeing;
        let counted = reply.and_then(|v| v["files"].as_u64().zip(v["bytes"].as_u64()).ok_or_else(|| "The service sent an incomplete answer.".to_owned()));
        self.state = match counted {
            Ok((files, bytes)) if freeing => CleanupState::Done { files, bytes },
            Ok((files, bytes)) => CleanupState::Found { files, bytes },
            Err(e) => CleanupState::Failed(e),
        };
        matches!(self.state, CleanupState::Done { .. })
    }
}

impl PusherApp {
    /// Measure in the background: walking a large library takes a while.
    pub(super) fn load_storage(&mut self, cx: &mut Context<Self>) {
        if self.studio.storage_loading {
            return;
        }
        self.studio.storage_loading = true;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("storage.summary", &json!({}), Duration::from_secs(60)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.studio.storage_loading = false;
                app.studio.storage = Some(reply);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn press_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(body) = self.studio.cleanup.press() else {
            return;
        };
        let client = self.client.clone();
        let workspace = client.workspace;
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("storage.cleanup", &body, Duration::from_secs(120)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                if app.studio.cleanup.answered(reply) {
                    app.load_storage(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cleanup_section(&self, cx: &mut Context<Self>) -> Div {
        let note = |text: String| div().text_size(px(12.)).text_color(muted(0.65)).child(text);
        let free = |id: &'static str, label: String| {
            div().flex().child(crate::decisions::button(id, label, false).on_click(cx.listener(|app, _, _, cx| app.press_cleanup(cx))))
        };
        let section = div().flex().flex_col().gap_2()
            .child(note(format!("Renders of posts published more than {OLDER_THAN_DAYS} days ago can be deleted.")));
        match &self.studio.cleanup.state {
            CleanupState::Idle => section.child(free("storage-free", "Free space".into())),
            CleanupState::Checking => section.child(note("Checking…".into())),
            CleanupState::Found { files: 0, .. } => section.child(note("No renders are old enough to delete.".into())).child(free("storage-free", "Check again".into())),
            CleanupState::Found { files, bytes } => section
                .child(note(format!("{files} file(s), {}. Nothing has been deleted yet.", size(*bytes))))
                .child(free("storage-delete", format!("Delete {files} file(s)"))),
            CleanupState::Freeing => section.child(note("Deleting…".into())),
            CleanupState::Done { files, bytes } => section.child(note(format!("Deleted {files} file(s), {}.", size(*bytes)))).child(free("storage-free", "Free space".into())),
            CleanupState::Failed(e) => section.child(note(e.clone()).text_color(rgb(tokens::PEACH))).child(free("storage-free", "Free space".into())),
        }
    }

    pub(super) fn storage_card(&self, cx: &mut Context<Self>) -> Div {
        let note = |text: String| div().text_size(px(12.)).text_color(muted(0.65)).child(text);
        let mut card = ui::panel().flex().flex_col().gap_2().p_3()
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Disk used on this computer · all workspaces"));
        match &self.studio.storage {
            None => card = card.child(note("Measuring…".into())),
            Some(Err(e)) => card = card.child(note(e.clone()).text_color(rgb(tokens::PEACH))),
            Some(Ok(data)) => match rows(data) {
                None => card = card.child(note("The service sent an incomplete answer.".into())),
                Some(rows) => {
                    card = card.children(rows.into_iter().map(|(label, value)| {
                        div().flex().justify_between().gap_3().text_size(px(12.5))
                            .child(div().child(label)).child(div().child(value))
                    }));
                    if let Some(n) = data["unreadable"].as_u64().filter(|n| *n > 0) {
                        card = card.child(note(format!("{n} item(s) could not be read and are not counted.")));
                    }
                }
            },
        }
        card.child(self.cleanup_section(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Cleanup, CleanupState, json, rows, size};

    #[test]
    fn sizes_are_readable_and_a_partial_reply_is_not_shown_as_zero() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(5 * 1024 * 1024 * 1024), "5.0 GB");
        let reply = json!({"renders": 1, "projects": 2, "library": 3, "trash": 4, "backups": 5, "total": 15, "unreadable": 0});
        let shown = rows(&reply).unwrap();
        assert_eq!(shown.iter().map(|(l, v)| (*l, v.as_str())).collect::<Vec<_>>(), [
            ("Renders", "1 B"), ("Projects", "2 B"), ("Media library", "3 B"), ("Trash", "4 B"), ("Database backups", "5 B"), ("Total", "15 B")]);
        assert_eq!(rows(&json!({"renders": 1})), None);
    }

    #[test]
    fn renders_are_deleted_only_by_a_second_press_after_a_dry_run() {
        let mut c = Cleanup::default();
        assert_eq!(c.press(), Some(json!({"older_than_days": 30, "dry_run": true})));
        assert_eq!(c.press(), None);
        assert!(!c.answered(Ok(json!({"files": 2, "bytes": 2048}))));
        assert_eq!(c.state, CleanupState::Found { files: 2, bytes: 2048 });
        assert_eq!(c.press(), Some(json!({"older_than_days": 30, "dry_run": false})));
        assert_eq!(c.press(), None);
        assert!(c.answered(Ok(json!({"files": 2, "bytes": 2048}))), "the disk use changed");
        assert_eq!(c.state, CleanupState::Done { files: 2, bytes: 2048 });
        assert_eq!(c.press().unwrap()["dry_run"], true);
    }

    #[test]
    fn nothing_found_or_a_refusal_never_leads_to_a_delete() {
        for reply in [Ok(json!({"files": 0, "bytes": 0})), Err("older_than_days must be at least 7.".to_owned()), Ok(json!({"files": 1}))] {
            let mut c = Cleanup::default();
            c.press();
            c.answered(reply);
            assert_eq!(c.press().unwrap()["dry_run"], true);
        }
        let mut c = Cleanup::default();
        c.press();
        c.answered(Err("older_than_days must be at least 7.".into()));
        assert_eq!(c.state, CleanupState::Failed("older_than_days must be at least 7.".into()));
    }
}
