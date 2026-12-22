//! Local media drawer and composer references.

use crate::decisions::icon_action;
use crate::media::folders;
use crate::{PusherApp, media, tokens, ui};
use gpui::{uniform_list, ClickEvent, Context, Div, FocusHandle, KeyDownEvent, MouseButton, PathPromptOptions, Render, SharedString, Stateful, Window, div, prelude::*, px, rgb};
use std::path::{Path, PathBuf};

/// Height and spacing of a library row, in pixels.
const ROW_H: f32 = 72.0;
const ROW_GAP: f32 = 8.0;

/// A media row being dragged towards a folder row.
#[derive(Clone)]
struct DraggedMedia {
    path: PathBuf,
}

struct DragPreview(String);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().rounded_md().bg(rgb(tokens::ACCENT)).text_color(rgb(tokens::BG))
            .text_size(px(12.0)).child(self.0.clone())
    }
}

/// The folder name being typed.
enum NameDialog {
    New(String),
    Rename(PathBuf, String),
}

/// What a background filesystem operation reports back.
enum FsOutcome {
    /// Finished; `moved` lists (old, new) paths so selection and view follow.
    Done { status: String, moved: Vec<(PathBuf, PathBuf)> },
    /// A non-empty folder needs the owner's yes before it is deleted.
    Confirm(PathBuf, usize),
}

/// A row of the library list.
enum Row {
    Folder(PathBuf),
    Media(PathBuf),
}

type Listing = std::io::Result<(Vec<PathBuf>, Vec<PathBuf>)>;

fn scan(library: &Path) -> Listing {
    Ok((media::list(library)?, folders::all(library)?))
}

pub(crate) struct MediaDrawer {
    pub open: bool,
    pub selected: Vec<PathBuf>,
    library: PathBuf,
    /// Every media file below the library (recursive), for search and other pages.
    entries: Vec<PathBuf>,
    /// Every folder below the library.
    folders: Vec<PathBuf>,
    /// The folder the drawer shows.
    current: PathBuf,
    name_dialog: Option<NameDialog>,
    confirm_delete: Option<(PathBuf, usize)>,
    move_menu: Option<PathBuf>,
    name_focus: FocusHandle,
    query: String,
    focus: FocusHandle,
    busy: bool,
    refresh_pending: bool,
    status: String,
}

impl MediaDrawer {
    pub fn new(library: PathBuf, cx: &mut Context<PusherApp>) -> Self {
        Self {
            open: false,
            selected: Vec::new(),
            current: library.clone(),
            library,
            entries: Vec::new(),
            folders: Vec::new(),
            name_dialog: None,
            confirm_delete: None,
            move_menu: None,
            name_focus: cx.focus_handle().tab_stop(true),
            query: String::new(),
            focus: cx.focus_handle().tab_stop(true),
            busy: false,
            refresh_pending: false,
            status: String::new(),
        }
    }

    pub fn entries(&self) -> &[PathBuf] {
        &self.entries
    }

    pub fn library(&self) -> PathBuf {
        self.library.clone()
    }

    fn apply_listing(&mut self, result: Listing) {
        match result {
            Ok((entries, folders)) => {
                self.selected.retain(|path| entries.contains(path));
                self.entries = entries;
                self.folders = folders;
                // A vanished current folder falls back to its nearest existing parent.
                while self.current != self.library && !self.folders.contains(&self.current) {
                    self.current = self.current.parent().map(Path::to_path_buf).unwrap_or_else(|| self.library.clone());
                    if !self.current.starts_with(&self.library) {
                        self.current = self.library.clone();
                    }
                }
                if self.move_menu.as_ref().is_some_and(|p| !self.entries.contains(p)) {
                    self.move_menu = None;
                }
            }
            Err(e) => self.status = format!("Could not read media library: {e}"),
        }
    }

    /// Follow paths changed by a folder operation (selection and current folder).
    fn follow(&mut self, moved: &[(PathBuf, PathBuf)]) {
        let remap = |path: &mut PathBuf| {
            for (old, new) in moved {
                if let Ok(rest) = path.strip_prefix(old) {
                    *path = new.join(rest);
                    return;
                }
            }
        };
        self.selected.iter_mut().for_each(remap);
        remap(&mut self.current);
    }

    fn rows(&self) -> Vec<Row> {
        let query = self.query.trim();
        if query.is_empty() {
            let here = |p: &&PathBuf| p.parent() == Some(self.current.as_path());
            self.folders.iter().filter(here).cloned().map(Row::Folder)
                .chain(self.entries.iter().filter(here).cloned().map(Row::Media)).collect()
        } else {
            // Search looks through every folder.
            let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
            self.folders.iter().filter(|p| {
                let name = label(p).to_lowercase();
                words.iter().all(|w| name.contains(w))
            }).cloned().map(Row::Folder)
                .chain(self.entries.iter().filter(|p| media::matches_query(p, query)).cloned().map(Row::Media)).collect()
        }
    }

    /// "Library / Trips / 2026" for the current folder.
    fn breadcrumb(&self) -> String {
        let mut text = String::from("Library");
        if let Ok(rest) = self.current.strip_prefix(&self.library) {
            for part in rest.components() {
                text.push_str(" / ");
                text.push_str(&part.as_os_str().to_string_lossy());
            }
        }
        text
    }

    pub fn references(&self) -> String {
        self.selected.iter().map(|path| label(path)).collect::<Vec<_>>().join("\n")
    }
}

/// The icon and hue that tell a file's kind apart.
pub fn kind_of(path: &Path) -> (&'static str, u32) {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" => ("image", tokens::LILAC),
        "mp3" | "wav" | "ogg" | "aac" | "m4a" | "opus" | "flac" => ("music", tokens::SKY_BLUE),
        "mp4" | "mov" | "webm" | "m4v" => ("video", tokens::ACCENT),
        _ => ("file", tokens::PEACH),
    }
}

fn label(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn button(id: impl Into<gpui::ElementId>, title: impl Into<SharedString>) -> Stateful<Div> {
    crate::decisions::button(id, title, false)
}

impl PusherApp {
    pub(crate) fn toggle_media(&mut self, cx: &mut Context<Self>) {
        let was_open = self.media.open;
        self.media.open = !was_open;
        if self.media.open {
            self.compact_sidebar = false;
            if !was_open {
                self.refresh_media(cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn refresh_media(&mut self, cx: &mut Context<Self>) {
        if self.media.busy {
            self.media.refresh_pending = true;
            return;
        }
        self.media.busy = true;
        let library = self.media.library();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { scan(&library) }).await;
            let _ = this.update(cx, |app, cx| {
                if result.is_ok() {
                    app.media.status.clear();
                }
                app.media.apply_listing(result);
                app.finish_media_operation(cx);
            });
        }).detach();
    }

    fn finish_media_operation(&mut self, cx: &mut Context<Self>) {
        // A refresh can prune selections and a move can change their paths.
        // Remapped files remain attached, but an old inline reference must go.
        self.input.retain_media(&self.media.selected);
        self.media.busy = false;
        if std::mem::take(&mut self.media.refresh_pending) {
            self.refresh_media(cx);
        } else {
            self.refresh_recent(cx);
        }
        cx.notify();
    }

    fn pick_media(&mut self, cx: &mut Context<Self>) {
        if self.media.busy {
            return;
        }
        self.media.busy = true;
        self.media.status.clear();
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import local media".into()),
        });
        let library = self.media.current.clone();
        let root = self.media.library();
        cx.spawn(async move |this, cx| {
            let picked = response.await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string()));
            let (status, entries) = match picked {
                Ok(Some(paths)) => cx.background_executor().spawn(async move {
                    let mut imported = 0;
                    let mut errors = Vec::new();
                    for path in paths {
                        match media::import(&library, &path) {
                            Ok(_) => imported += 1,
                            Err(e) => errors.push(format!("{}: {e}", label(&path))),
                        }
                    }
                    let mut status = format!("Imported {imported} file(s).");
                    if !errors.is_empty() {
                        status.push_str(&format!(" Could not import {}: {}", errors.len(), errors.join("; ")));
                    }
                    (status, Some(scan(&root)))
                }).await,
                Ok(None) => (String::new(), None),
                Err(e) => (format!("Could not open file picker: {e}"), None),
            };
            let _ = this.update(cx, |app, cx| {
                app.media.status = status;
                if let Some(entries) = entries {
                    app.media.apply_listing(entries);
                }
                app.finish_media_operation(cx);
            });
        }).detach();
        cx.notify();
    }

    /// Run blocking folder work off the UI thread, then re-scan the library.
    fn run_fs(&mut self, cx: &mut Context<Self>, work: impl FnOnce(&Path) -> std::io::Result<FsOutcome> + Send + 'static) {
        if self.media.busy {
            self.media.status = "Wait for the current operation to finish.".into();
            cx.notify();
            return;
        }
        self.media.busy = true;
        let library = self.media.library();
        cx.spawn(async move |this, cx| {
            let (outcome, listing) = cx.background_executor().spawn(async move {
                let outcome = work(&library);
                (outcome, scan(&library))
            }).await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(FsOutcome::Done { status, moved }) => {
                        app.media.status = status;
                        app.media.follow(&moved);
                    }
                    Ok(FsOutcome::Confirm(folder, count)) => app.media.confirm_delete = Some((folder, count)),
                    Err(e) => app.media.status = format!("Folder operation failed: {e}"),
                }
                app.media.apply_listing(listing);
                app.finish_media_operation(cx);
            });
        }).detach();
        cx.notify();
    }

    fn open_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.media.current = folder;
        self.media.query.clear();
        self.media.move_menu = None;
        cx.notify();
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        if self.media.current != self.media.library {
            if let Some(parent) = self.media.current.parent().map(Path::to_path_buf) {
                self.open_folder(parent, cx);
            }
        }
    }

    fn submit_name(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.media.name_dialog.take() else { return };
        let current = self.media.current.clone();
        match dialog {
            NameDialog::New(name) => self.run_fs(cx, move |root| {
                let made = folders::create(root, &current, &name)?;
                Ok(FsOutcome::Done { status: format!("Created folder {}.", label(&made)), moved: Vec::new() })
            }),
            NameDialog::Rename(folder, name) => self.run_fs(cx, move |root| {
                let renamed = folders::rename(root, &folder, &name)?;
                Ok(FsOutcome::Done { status: format!("Renamed to {}.", label(&renamed)), moved: vec![(folder, renamed)] })
            }),
        }
    }

    fn request_delete(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.run_fs(cx, move |root| {
            let count = folders::count(&folder)?;
            if count > 0 {
                return Ok(FsOutcome::Confirm(folder, count));
            }
            folders::delete(root, &folder)?;
            Ok(FsOutcome::Done { status: format!("Deleted empty folder {}.", label(&folder)), moved: Vec::new() })
        });
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some((folder, _)) = self.media.confirm_delete.take() else { return };
        self.run_fs(cx, move |root| {
            let n = folders::delete(root, &folder)?;
            Ok(FsOutcome::Done { status: format!("Deleted folder {}; moved {n} item(s) to its parent.", label(&folder)), moved: Vec::new() })
        });
    }

    fn move_item(&mut self, item: PathBuf, dest: PathBuf, cx: &mut Context<Self>) {
        self.media.move_menu = None;
        if item.parent() == Some(dest.as_path()) {
            return;
        }
        self.run_fs(cx, move |root| {
            let target = folders::move_to(root, &item, &dest)?;
            Ok(FsOutcome::Done { status: format!("Moved {} to {}.", label(&target), label(&dest)), moved: vec![(item, target)] })
        });
    }

    fn on_name_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform {
            return;
        }
        let Some(dialog) = self.media.name_dialog.as_mut() else { return };
        let text = match dialog {
            NameDialog::New(text) | NameDialog::Rename(_, text) => text,
        };
        match ks.key.as_str() {
            "enter" => return self.submit_name(cx),
            "escape" => self.media.name_dialog = None,
            "backspace" => { text.pop(); }
            "space" => text.push(' '),
            _ => {
                if let Some(typed) = &ks.key_char {
                    if !typed.chars().any(char::is_control) {
                        text.push_str(typed);
                    }
                }
            }
        }
        cx.notify();
    }

    fn on_media_search(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform {
            return;
        }
        match ks.key.as_str() {
            "backspace" => { self.media.query.pop(); }
            "escape" => self.media.query.clear(),
            "space" => self.media.query.push(' '),
            _ => {
                if let Some(text) = &ks.key_char {
                    if !text.chars().any(char::is_control) {
                        self.media.query.push_str(text);
                    }
                }
            }
        }
        cx.notify();
    }

    /// One library row. Rows are all this tall, which is what lets the list
    /// draw only the ones on screen.
    fn media_row(&self, path: &Path, cx: &mut Context<Self>) -> Stateful<Div> {
        let name = label(path);
        let position = self.media.selected.iter().position(|item| item == path);
        let (icon, hue) = kind_of(path);
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("file").to_uppercase();
        let id: gpui::SharedString = path.to_string_lossy().into_owned().into();
        let path = path.to_path_buf();
        let drag = DraggedMedia { path: path.clone() };
        let preview_name = name.clone();
        let move_id: SharedString = format!("move:{id}").into();
        let move_path = path.clone();
        let preview = if matches!(icon, "image" | "video") {
            self.media_picture(&path, gpui::ObjectFit::Cover, false)
        } else {
            ui::icon_tile(icon, 48.0, hue).into_any_element()
        };
        div().id(id).tab_index(0).aria_label(name.clone()).aria_selected(position.is_some())
            .flex_none().h(px(ROW_H)).flex().items_center().gap_2().p_2()
            .rounded(px(12.0)).border_1().cursor_pointer()
            .focus(|s| s.border_color(rgb(tokens::TEXT)))
            .border_color(tokens::hex_a(tokens::ACCENT, if position.is_some() { 0xb0 } else { 0x22 }))
            .bg(if position.is_some() { ui::wash(0x41192e, 0x211520) } else { ui::wash(0x221a25, 0x141017) })
            .hover(|s| s.border_color(rgb(tokens::ACCENT)))
            .child(div().flex_none().w(px(72.)).h(px(54.)).rounded(px(9.)).overflow_hidden()
                .flex().items_center().justify_center().child(preview))
            .child(div().flex().flex_col().min_w_0().flex_1().gap_1()
                .child(div().truncate().text_size(px(12.5)).child(name))
                .child(div().flex().items_center().gap_1()
                    .child(ui::icon(icon, 12., rgb(hue)))
                    .child(div().text_size(px(10.5)).text_color(rgb(hue)).child(ext))))
            .child(icon_action(move_id, "folder-open", "Move to folder")
                .aria_expanded(self.media.move_menu.as_ref() == Some(&move_path)).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                app.media.move_menu = if app.media.move_menu.as_ref() == Some(&move_path) { None } else { Some(move_path.clone()) };
                cx.notify();
            })))
            .child(div().flex().flex_none().items_center().justify_center()
                .size(px(20.)).rounded_full().border_1()
                .border_color(tokens::hex_a(tokens::TEXT, 0x42))
                .children(position.map(|index| ui::reveal_choice("media-order", div()
                    .flex().items_center().justify_center().size(px(20.)).rounded_full()
                    .bg(ui::wash(0xffa8c8, tokens::ACCENT)).text_color(rgb(tokens::BG))
                    .text_size(px(11.)).font_weight(gpui::FontWeight::BOLD).child((index + 1).to_string())))))
            .on_drag(drag, move |_, _, _, cx| {
                let name = preview_name.clone();
                cx.new(|_| DragPreview(name))
            })
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                if app.media.selected.contains(&path) {
                    app.detach_chat_media(&path);
                } else {
                    app.media.selected.push(path.clone());
                }
                cx.notify();
            }))
    }

    /// A folder row: click opens it, dropping a media row on it moves the media in.
    fn folder_row(&self, folder: &Path, cx: &mut Context<Self>) -> Div {
        let name = label(folder);
        let id: SharedString = folder.to_string_lossy().into_owned().into();
        let (open, rename, delete, drop) = (folder.to_path_buf(), folder.to_path_buf(), folder.to_path_buf(), folder.to_path_buf());
        let count = self.media.entries.iter().filter(|p| p.starts_with(folder)).count();
        div().flex_none().h(px(ROW_H)).flex().items_center().gap_2().p_2()
            .rounded(px(12.0)).border_1().border_color(tokens::hex_a(tokens::LILAC, 0x44))
            .bg(ui::wash(0x221a25, 0x141017))
            .drag_over::<DraggedMedia>(|s, _, _, _| s.border_color(rgb(tokens::ACCENT)).bg(tokens::hex_a(tokens::ACCENT, 0x30)))
            .on_drop(cx.listener(move |app, dragged: &DraggedMedia, _, cx| {
                app.move_item(dragged.path.clone(), drop.clone(), cx);
            }))
            .child(div().id(SharedString::from(format!("open:{id}"))).flex().flex_1().min_w_0().items_center().gap_2().cursor_pointer()
                .child(ui::icon_tile("folder", 40.0, tokens::LILAC))
                .child(div().flex().flex_col().min_w_0().flex_1()
                    .child(div().truncate().text_size(px(12.5)).child(name.clone()))
                    .child(div().text_size(px(10.5)).text_color(tokens::muted(0.65)).child(format!("{count} media"))))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.open_folder(open.clone(), cx))))
            .child(icon_action(SharedString::from(format!("rename:{id}")), "pencil", "Rename folder").on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                app.media.name_dialog = Some(NameDialog::Rename(rename.clone(), label(&rename)));
                window.focus(&app.media.name_focus, cx);
                cx.notify();
            })))
            .child(button(SharedString::from(format!("delete:{id}")), "Delete").h(px(26.0)).px(px(8.0)).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.request_delete(delete.clone(), cx);
            })))
    }

    /// Destination list for the Move menu of one media file.
    fn move_menu(&self, item: &Path, cx: &mut Context<Self>) -> Div {
        let mut targets = vec![self.media.library.clone()];
        targets.extend(self.media.folders.iter().cloned());
        let menu = ui::glass_card().flex_none().flex().flex_col().gap_1().p_2().max_h(px(180.0))
            .border_color(tokens::hex_a(tokens::ACCENT, 0x50))
            .child(div().flex().items_center().justify_between()
                .child(div().truncate().text_color(tokens::muted(0.8)).child(format!("Move {} to…", label(item))))
                .child(icon_action("move-cancel", "x", "Cancel move").on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.media.move_menu = None; cx.notify(); }))));
        let mut list = div().id("move-targets").flex().flex_col().gap_1().overflow_y_scroll();
        for target in targets {
            if item.parent() == Some(target.as_path()) {
                continue;
            }
            let text = match target.strip_prefix(&self.media.library) {
                Ok(rest) if !rest.as_os_str().is_empty() => rest.to_string_lossy().replace('/', " / "),
                _ => "Library (top level)".to_owned(),
            };
            let (item, dest) = (item.to_path_buf(), target.clone());
            list = list.child(ui::choice_row(format!("move-to:{}", target.display()).into(), text, "folder", false)
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.move_item(item.clone(), dest.clone(), cx))));
        }
        menu.child(ui::reveal_choice("move-options", list))
    }

    /// Name field and delete confirmation.
    fn folder_prompts(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let mut out = Vec::new();
        if let Some(dialog) = &self.media.name_dialog {
            let (title, text) = match dialog {
                NameDialog::New(text) => ("New folder name — Enter to create, Esc to cancel".to_owned(), text),
                NameDialog::Rename(folder, text) => (format!("Rename {} — Enter to save, Esc to cancel", label(folder)), text),
            };
            out.push(div().flex_none().flex().flex_col().gap_1()
                .child(div().text_color(tokens::muted(0.7)).text_size(px(11.5)).child(title))
                .child(div().id("folder-name").flex().items_center().px_2().py_2().rounded_md().bg(rgb(tokens::FIELD))
                    .border_1().border_color(rgb(tokens::ACCENT)).track_focus(&self.media.name_focus)
                    .on_key_down(cx.listener(Self::on_name_key))
                    .child(div().min_w_0().flex_1().truncate().child(format!("{text}▏")))));
        }
        if let Some((folder, count)) = &self.media.confirm_delete {
            out.push(ui::glass_card().flex_none().flex().flex_col().gap_2().p_2()
                .child(div().child(format!("{} has {count} item(s). Delete the folder and move them to the parent folder? Nothing is deleted.", label(folder))))
                .child(div().flex().gap_2()
                    .child(button("confirm-delete-folder", "Delete folder").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.confirm_delete(cx))))
                    .child(button("cancel-delete-folder", "Keep").on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.media.confirm_delete = None; cx.notify(); })))));
        }
        out
    }

    pub(crate) fn media_drawer(&self, cx: &mut Context<Self>) -> Div {
        let filter = self.media.query.trim();
        let shown = self.media.rows().len();
        // Only the rows in view are built, however long the library is.
        let rows = uniform_list("media-list", shown, cx.processor(|app: &mut PusherApp, range: std::ops::Range<usize>, _window, cx| {
            let visible: Vec<Row> = app.media.rows().into_iter().skip(range.start).take(range.len()).collect();
            visible.iter().map(|row| div().pb(px(ROW_GAP)).child(match row {
                Row::Folder(path) => app.folder_row(path, cx).into_any_element(),
                Row::Media(path) => app.media_row(path, cx).into_any_element(),
            })).collect()
        })).flex_1().min_h_0();
        let empty = if self.media.busy { "Loading local media…" }
            else if !filter.is_empty() { "No matching media." }
            else if self.media.current != self.media.library { "This folder is empty. Drag media here or import files." }
            else { "Import videos, photos or audio to start your library." };
        let query = if self.media.query.is_empty() { "Search by name or type…".into() } else { self.media.query.clone() };
        ui::panel().flex().flex_col().min_w_0().min_h_0().gap_2().p_3().text_size(px(13.0))
            .child(div().flex_none().flex().items_center().justify_between().gap_2()
                .child(ui::icon_tile("folder-open", 28., tokens::LILAC))
                .child(div().flex_1().min_w_0().truncate().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).child("Media library"))
                .child(icon_action("close-media", "x", "Close media library").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_media(cx)))))
            .child(div().flex_none().flex().flex_wrap().gap_2()
                .child(crate::decisions::button("import-media", "Import files", true)
                    .child(ui::icon("plus", 14., rgb(tokens::BG))).opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.pick_media(cx))))
                .child(button("new-folder", "New folder").opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                        app.media.name_dialog = Some(NameDialog::New(String::new()));
                        window.focus(&app.media.name_focus, cx);
                        cx.notify();
                    })))
                .child(icon_action("refresh-media", "refresh-cw", "Refresh media library").opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.refresh_media(cx); cx.notify(); }))))
            .child(div().id("media-search").flex_none().flex().items_center().gap_2().px_2().py_2()
                .rounded_md().bg(rgb(tokens::FIELD)).border_1().border_color(rgb(tokens::PANEL_BORDER))
                .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                .cursor(gpui::CursorStyle::IBeam).track_focus(&self.media.focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|app, _, window, cx| window.focus(&app.media.focus, cx)))
                .on_key_down(cx.listener(Self::on_media_search))
                .child(ui::icon("search", 15.0, tokens::muted(0.6)))
                .child(div().min_w_0().flex_1().truncate().child(query)))
            .child(div().flex_none().flex().items_center().gap_2()
                .child(icon_action("folder-up", "arrow-up", "Parent folder")
                    .opacity(if self.media.current == self.media.library { 0.4 } else { 1.0 })
                    .drag_over::<DraggedMedia>(|s, _, _, _| s.border_color(rgb(tokens::ACCENT)))
                    .on_drop(cx.listener(|app, dragged: &DraggedMedia, _, cx| {
                        if let Some(parent) = app.media.current.parent().map(Path::to_path_buf).filter(|_| app.media.current != app.media.library) {
                            app.move_item(dragged.path.clone(), parent, cx);
                        }
                    }))
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.go_up(cx))))
                .child(div().min_w_0().flex_1().truncate().text_color(tokens::muted(0.8)).child(self.media.breadcrumb())))
            .children(self.folder_prompts(cx))
            .children(self.media.move_menu.as_ref().map(|item| self.move_menu(item, cx)))
            .children((shown == 0).then(|| ui::glass_card().p_3().flex().flex_col()
                .items_center().gap_2().child(crate::postcards::film())
                .child(div().text_color(tokens::muted(0.78)).child(empty))))
            .children((shown > 0).then_some(rows))
            .children((!self.media.status.is_empty()).then(|| div().id("media-status").max_h(px(72.0))
                .overflow_y_scroll().text_color(tokens::muted(0.7)).child(self.media.status.clone())))
            .child(div().flex_none().flex().items_center().flex_wrap().gap_2()
                .child(div().text_color(tokens::muted(0.65)).child(format!("{} selected", self.media.selected.len())))
                .child(self.render_selected_button("drawer-render-selected", cx)))
            .children(self.job.as_ref().map(|j| div().flex_none().text_color(tokens::muted(0.7)).truncate().child(j.detail.clone())))
    }

    pub(crate) fn render_selected_button(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let enabled = !self.media.selected.is_empty() && !self.job_busy && self.daemon_online;
        icon_action(id, "play", "Render selected").opacity(if enabled { 1.0 } else { 0.5 })
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                if enabled {
                    app.queue_selected(cx);
                }
            }))
    }

    pub(crate) fn composer_media(&self, cx: &mut Context<Self>) -> Div {
        div().flex().items_center().flex_wrap().gap_2()
            .child(icon_action("chat-media", "folder-open", "Media library").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_media(cx))))
            .children((!self.media.selected.is_empty()).then(|| self.render_selected_button("chat-render-selected", cx)))
            .children((!self.media.selected.is_empty()).then(|| {
                div().min_w_0().truncate().text_size(px(12.0)).text_color(tokens::muted(0.7))
                    .child(format!("References: {}", self.media.references().replace('\n', ", ")))
            }))
    }

    pub(crate) fn workspace_media_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        icon_action("workspace-media", "folder-open", "Open media library").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
            if !app.media.open {
                app.toggle_media(cx);
            }
        }))
    }
}
