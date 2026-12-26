//! One file up close, and the recoverable trash.

use super::*;

/// The name to save when `typed` replaces the name of `path`. The extension is
/// kept, so a rename can never drop a file out of the library.
pub(super) fn renamed(path: &Path, typed: &str) -> String {
    let typed = typed.trim();
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return typed.to_owned() };
    let has_it = Path::new(typed).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext));
    if typed.is_empty() || has_it { typed.to_owned() } else { format!("{typed}.{ext}") }
}

/// A generated sound's name without the content id at its end, so that sounds
/// can be told apart at a glance. Other names are left as they are.
pub(super) fn short_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    match stem.rsplit_once('-') {
        Some((head, id)) if id.len() >= 20 && id.chars().all(|c| c.is_ascii_hexdigit()) => head.replace('-', " "),
        _ => label(path),
    }
}

fn kind_word(path: &Path) -> &'static str {
    match kind_of(path).0 {
        "image" => "Image",
        "video" => "Video",
        "music" => "Sound",
        _ => "File",
    }
}

fn age(deleted_at: u64) -> String {
    let s = (crate::studio::now_secs().max(0) as u64).saturating_sub(deleted_at);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

/// Title row of a sub-view: back button and where you are.
fn back_row(title: &str, cx: &mut Context<PusherApp>) -> Div {
    div().flex_none().flex().items_center().gap_2()
        .child(icon_action("library-back", "chevron-left", "Back to the library").on_click(cx.listener(|app, _, _, cx| {
            app.close_media_view(cx);
        })))
        .child(div().flex_1().min_w_0().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_owned()))
}

impl PusherApp {
    pub(crate) fn show_media_detail(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.media.detail = Some(path);
        self.media.show_trash = false;
        self.media.move_menu = None;
        cx.notify();
    }

    pub(super) fn close_media_view(&mut self, cx: &mut Context<Self>) {
        self.media.detail = None;
        self.media.show_trash = false;
        self.media.confirm_empty = false;
        self.media.move_menu = None;
        self.media.name_dialog = None;
        cx.notify();
    }

    pub(super) fn trash_media(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.media.busy {
            return;
        }
        self.media.detail = None;
        self.media.move_menu = None;
        self.run_fs(cx, move |root| {
            let entry = library_trash::delete(root, &path)?;
            Ok(FsOutcome::Trashed { status: format!("Moved {} to the trash.", label(&path)), id: entry.id })
        });
    }

    pub(super) fn restore_media(&mut self, id: String, cx: &mut Context<Self>) {
        if self.media.busy {
            return;
        }
        self.media.undo = None;
        self.run_fs(cx, move |root| {
            let path = library_trash::restore(root, &id)?;
            Ok(FsOutcome::Done { status: format!("Restored {}.", label(&path)), moved: Vec::new() })
        });
    }

    fn empty_media_trash(&mut self, cx: &mut Context<Self>) {
        self.media.confirm_empty = false;
        self.media.undo = None;
        self.run_fs(cx, |root| {
            let n = library_trash::empty(root)?;
            Ok(FsOutcome::Done { status: format!("Emptied the trash: {n} item(s) removed for good."), moved: Vec::new() })
        });
    }

    pub(super) fn media_detail(&self, path: &Path, cx: &mut Context<Self>) -> Div {
        let name = label(path);
        let size = std::fs::metadata(path).map(|m| crate::thumbs::human_size(m.len())).unwrap_or_default();
        let place = path.parent()
            .and_then(|p| p.strip_prefix(&self.media.library).ok())
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| "Library".to_owned(), |p| p.to_string_lossy().replace('/', " / "));
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_uppercase();
        let selected = self.media.selected.iter().any(|p| p == path);
        let (pick, rename, moving, gone) = (path.to_owned(), path.to_owned(), path.to_owned(), path.to_owned());
        let height = self.settings.density(crate::Area::Library).pick(180., 250., 330.);
        div().flex_none().flex().flex_col().gap_3()
            .child(back_row("File", cx))
            .child(div().group("media-tile").relative().flex_none().w_full().h(px(height)).rounded(px(14.)).overflow_hidden()
                .bg(rgb(tokens::FIELD))
                .child(self.media_picture(path, gpui::ObjectFit::Contain, true))
                .children(self.preview_control(path, "detail", false, cx)))
            .child(div().flex().flex_col().gap_1()
                .child(div().text_size(px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).child(name))
                .child(div().text_size(px(11.5)).text_color(tokens::muted(0.65))
                    .child(format!("{} {ext}, {size}, in {place}", kind_word(path)))))
            .child(crate::decisions::button("detail-select", if selected { "Remove from selection" } else { "Select for chat or render" }, !selected)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if app.media.selected.contains(&pick) { app.detach_chat_media(&pick); }
                    else { arrange(&mut app.media.selected, &pick, None); }
                    cx.notify();
                })))
            .child(div().flex().flex_wrap().gap_2()
                .child(button("detail-rename", "Rename").gap_2().child(ui::icon("pencil", 13., tokens::muted(0.8)))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        let stem = rename.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        app.media.name_dialog = Some(NameDialog::Rename(rename.clone(), stem));
                        window.focus(&app.media.name_focus, cx);
                        cx.notify();
                    })))
                .child(button("detail-move", "Move").gap_2().child(ui::icon("folder-open", 13., tokens::muted(0.8)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.media.move_menu = (app.media.move_menu.as_ref() != Some(&moving)).then(|| moving.clone());
                        cx.notify();
                    })))
                .child(button("detail-delete", "Delete").gap_2().text_color(rgb(tokens::PEACH))
                    .child(ui::icon("trash", 13., rgb(tokens::PEACH)))
                    .on_click(cx.listener(move |app, _, _, cx| app.trash_media(gone.clone(), cx)))))
    }

    pub(super) fn media_trash(&self, cx: &mut Context<Self>) -> Div {
        let entries = self.media.trash.iter().rev().enumerate().map(|(i, entry)| {
            let id = entry.id.clone();
            div().flex().items_center().gap_2().p_2().rounded(px(11.)).bg(tokens::hex_a(tokens::TEXT, 0x08))
                .child(ui::icon(if entry.kind == library_trash::Kind::Folder { "folder" } else { kind_of(Path::new(&entry.original)).0 }, 15., tokens::muted(0.7)))
                .child(div().flex_1().min_w_0().flex().flex_col()
                    .child(div().truncate().text_size(px(12.5)).child(entry.original.clone()))
                    .child(div().text_size(px(11.)).text_color(tokens::muted(0.6)).child(format!("Deleted {}", age(entry.deleted_at)))))
                .child(button(("restore", i), "Restore").on_click(cx.listener(move |app, _, _, cx| app.restore_media(id.clone(), cx))))
        }).collect::<Vec<_>>();
        let count = self.media.trash.len();
        div().flex_none().flex().flex_col().gap_2()
            .child(back_row("Trash", cx))
            .children((count == 0).then(|| ui::empty_state("trash", "The trash is empty", "Deleted files wait here until you empty it.")))
            .children(entries)
            .children((count > 0 && !self.media.confirm_empty).then(|| button("trash-empty", "Empty trash").text_color(rgb(tokens::PEACH))
                .on_click(cx.listener(|app, _, _, cx| { app.media.confirm_empty = true; cx.notify(); }))))
            .children(self.media.confirm_empty.then(|| ui::glass_card().p_2().flex().flex_col().gap_2()
                .child(div().child(format!("Remove {count} item(s) for good? This cannot be undone.")))
                .child(div().flex().gap_2()
                    .child(button("trash-empty-yes", "Remove for good").text_color(rgb(tokens::PEACH))
                        .on_click(cx.listener(|app, _, _, cx| app.empty_media_trash(cx))))
                    .child(button("trash-empty-no", "Keep")
                        .on_click(cx.listener(|app, _, _, cx| { app.media.confirm_empty = false; cx.notify(); }))))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_keeps_the_extension_without_doubling_it() {
        let path = Path::new("/lib/beat.WAV");
        assert_eq!(renamed(path, " intro "), "intro.WAV");
        assert_eq!(renamed(path, "intro.wav"), "intro.wav");
        assert_eq!(renamed(path, "take 1.5"), "take 1.5.WAV");
        assert_eq!(renamed(path, "  "), "");
    }

    #[test]
    fn generated_sounds_drop_their_content_id_and_other_names_stay() {
        assert_eq!(short_name(Path::new("fast-clean-whoosh-eccbf2854037c4af79db.wav")), "fast clean whoosh");
        assert_eq!(short_name(Path::new("take-2.wav")), "take-2.wav");
        assert_eq!(short_name(Path::new("cafe.mp4")), "cafe.mp4");
    }
}
