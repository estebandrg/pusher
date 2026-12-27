//! The library's trash inside the media drawer: put files back, or empty it.

use super::*;
use pusher_core::library_trash::{self, Entry};

/// What the drawer knows while the trash is open.
#[derive(Default)]
pub(super) struct TrashView {
    entries: Vec<Entry>,
    /// The owner pressed "Empty trash" once.
    confirming: bool,
}

pub(super) fn list(root: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries = library_trash::list(root)?;
    entries.reverse(); // the last thing thrown away is the first one wanted back
    Ok(entries)
}

/// (name, "Folder · from Trips / 2026 · 3h ago")
fn words(entry: &Entry, now: i64) -> (String, String) {
    let (place, name) = entry.original.rsplit_once('/').unwrap_or(("", &entry.original));
    let place = if place.is_empty() { "Library".to_owned() } else { place.replace('/', " / ") };
    let kind = if entry.kind == library_trash::Kind::Folder { "Folder · " } else { "" };
    (name.to_owned(), format!("{kind}from {place} · {} ago", crate::flow_model::ago(now, entry.deleted_at as i64)))
}

impl MediaDrawer {
    pub(super) fn show_trash(&mut self, entries: Vec<Entry>) {
        self.trash = Some(TrashView { entries, confirming: false });
    }
}

impl PusherApp {
    pub(super) fn toggle_trash(&mut self, cx: &mut Context<Self>) {
        if self.media.trash.take().is_some() {
            cx.notify();
            return;
        }
        if !self.media.busy {
            self.media.detail = None;
        }
        self.run_fs(cx, |root| Ok(FsOutcome::Trash { status: None, entries: list(root)? }));
    }

    /// Recoverable, so one press is enough.
    pub(super) fn trash_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.media.busy {
            self.media.detail = None;
        }
        self.media.move_menu = None;
        let showing = self.media.trash.is_some();
        self.run_fs(cx, move |root| {
            let entry = library_trash::delete(root, &path)?;
            let status = format!("Moved {} to the trash.", label(&path));
            Ok(if showing {
                FsOutcome::Trash { status: Some(status), entries: list(root)? }
            } else {
                FsOutcome::Trashed { status, id: entry.id }
            })
        });
    }

    /// Used by the trash rows and by Undo.
    pub(super) fn restore_trashed(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.media.busy && self.media.undo.as_ref() == Some(&id) {
            self.media.undo = None;
        }
        let showing = self.media.trash.is_some();
        self.run_fs(cx, move |root| {
            let back = library_trash::restore(root, &id)?;
            let status = format!("Restored {}.", label(&back));
            Ok(if showing {
                FsOutcome::Trash { status: Some(status), entries: list(root)? }
            } else {
                FsOutcome::Done { status, moved: Vec::new() }
            })
        });
    }

    fn empty_trash(&mut self, cx: &mut Context<Self>) {
        if !self.media.busy {
            self.media.undo = None;
        }
        self.run_fs(cx, |root| {
            let n = library_trash::empty(root)?;
            let status = format!("Deleted {n} item{} for good.", if n == 1 { "" } else { "s" });
            Ok(FsOutcome::Trash { status: Some(status), entries: list(root)? })
        });
    }

    pub(super) fn trash_card(&self, view: &TrashView, cx: &mut Context<Self>) -> Div {
        let now = crate::studio::now_secs();
        let small = |text: String| div().truncate().text_size(px(11.)).text_color(tokens::muted(0.7)).child(text);
        let rows = view.entries.iter().map(|entry| {
            let (name, detail) = words(entry, now);
            let id = entry.id.clone();
            div().flex().flex_none().items_center().gap_2().min_w_0()
                .child(div().flex_1().min_w_0().child(div().truncate().child(name.clone())).child(small(detail)))
                .child(button(SharedString::from(format!("restore-{id}")), "Restore").aria_label(format!("Restore {name}"))
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.restore_trashed(id.clone(), cx))))
        });
        ui::glass_card().flex_none().flex().flex_col().gap_2().p_2()
            .child(div().flex().items_center().justify_between()
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(format!("Trash · {}", view.entries.len())))
                .child(icon_action("close-trash", "x", "Close trash").size(px(24.)).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_trash(cx)))))
            .children(view.entries.is_empty().then(|| small("Files you delete wait here until you empty it.".into())))
            .child(div().id("trash-items").flex().flex_col().gap_2().max_h(px(220.)).overflow_y_scroll().children(rows))
            .children((!view.entries.is_empty()).then(|| {
                if view.confirming {
                    div().flex().flex_wrap().items_center().gap_2()
                        .child(div().w_full().text_size(px(12.)).child("Delete everything in the trash for good? This cannot be undone."))
                        .child(button("confirm-empty-trash", "Delete for good").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.empty_trash(cx))))
                        .child(button("cancel-empty-trash", "Keep").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                            if let Some(t) = &mut app.media.trash { t.confirming = false; }
                            cx.notify();
                        })))
                } else {
                    div().flex().child(button("empty-trash", "Empty trash").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                        if let Some(t) = &mut app.media.trash { t.confirming = true; }
                        cx.notify();
                    })))
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trash_lists_the_newest_first_with_where_each_item_was() {
        let root = std::env::temp_dir().join(format!("pusher-trash-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Trips/2026")).unwrap();
        std::fs::write(root.join("Trips/2026/a.mp4"), "a").unwrap();
        std::fs::write(root.join("b.png"), "b").unwrap();
        library_trash::delete(&root, &root.join("Trips/2026/a.mp4")).unwrap();
        library_trash::delete(&root, &root.join("b.png")).unwrap();
        library_trash::delete(&root, &root.join("Trips")).unwrap();
        let entries = list(&root).unwrap();
        let now = entries[0].deleted_at as i64 + 7200;
        let shown: Vec<_> = entries.iter().map(|e| words(e, now)).collect();
        assert_eq!(shown.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), ["Trips", "b.png", "a.mp4"]);
        assert!(shown[0].1.starts_with("Folder · from Library · ") && shown[1].1.starts_with("from Library · ") && shown[2].1.starts_with("from Trips / 2026 · "), "{shown:?}");
        assert!(shown.iter().all(|w| w.1.ends_with(" ago")));
        std::fs::remove_dir_all(root).unwrap();
    }
}
