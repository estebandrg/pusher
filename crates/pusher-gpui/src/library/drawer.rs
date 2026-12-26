//! Local media drawer and composer references.

use crate::decisions::icon_action;
use crate::media::folders;
use crate::{PusherApp, media, tokens, ui};
use gpui::{AnyElement, uniform_list, ClickEvent, Context, Div, FocusHandle, KeyDownEvent, MouseButton, PathPromptOptions, Render, SharedString, Stateful, Window, div, prelude::*, px, rgb};
use std::path::{Path, PathBuf};

#[path = "trash.rs"]
mod trash;

const ROW_GAP: f32 = 8.0;

/// A media row being dragged towards a folder row.
#[derive(Clone)]
pub(crate) struct DraggedMedia {
    path: PathBuf,
}

struct DragPreview(String);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().items_center().gap_2().px_3().py_2().max_w(px(240.)).rounded(px(12.))
            .border_1().border_color(rgb(tokens::ACCENT)).bg(ui::wash(0x4a2338, 0x211721))
            .shadow(vec![ui::glow_shadow(tokens::ACCENT,0.22,20.)])
            .child(ui::icon("plus", 14., rgb(tokens::ACCENT)))
            .child(div().min_w_0().truncate().text_color(rgb(tokens::TEXT)).text_size(px(12.)).child(self.0.clone()))
    }
}

/// The folder name being typed.
enum NameDialog {
    Sound(String),
    New(String),
    Rename(PathBuf, String),
}

/// What a background filesystem operation reports back.
enum FsOutcome {
    /// Finished; `moved` lists (old, new) paths so selection and view follow.
    Done { status: String, moved: Vec<(PathBuf, PathBuf)> },
    /// A non-empty folder needs the owner's yes before it is deleted.
    Confirm(PathBuf, usize),
    /// The trash changed or was opened: what it holds now.
    Trash { status: Option<String>, entries: Vec<pusher_core::library_trash::Entry> },
}

/// A row of the library list.
enum Row {
    Folder(PathBuf),
    Media(PathBuf),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Filter {
    #[default]
    All,
    Images,
    Video,
    Audio,
    Selected,
}

impl Filter {
    const OPTIONS: [(Self, &'static str, &'static str); 5] = [
        (Self::All, "All", "layers"),
        (Self::Images, "Images", "image"),
        (Self::Video, "Video", "video"),
        (Self::Audio, "Audio", "music"),
        (Self::Selected, "Selected", "circle-check"),
    ];
}

fn browse(current: &Path, folders: &[PathBuf], entries: &[PathBuf], selected: &[PathBuf], filter: Filter, query: &str) -> Vec<Row> {
    let query = query.trim();
    let mut rows = Vec::new();
    if filter == Filter::All {
        let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        rows.extend(folders.iter().filter(|p| {
            if words.is_empty() { return p.parent() == Some(current); }
            let name = label(p).to_lowercase();
            words.iter().all(|w| name.contains(w))
        }).cloned().map(Row::Folder));
    }
    let source = if filter == Filter::Selected { selected } else { entries };
    rows.extend(source.iter().filter(|p| {
        let matches = match filter {
            Filter::All => !query.is_empty() || p.parent() == Some(current),
            Filter::Selected => true,
            Filter::Images => kind_of(p).0 == "image",
            Filter::Audio => kind_of(p).0 == "music",
            Filter::Video => kind_of(p).0 == "video",
        };
        matches && (query.is_empty() || media::matches_query(p, query))
    }).cloned().map(Row::Media));
    rows
}

/// A drop onto a selected item inserts before it. Attaching again is idempotent.
fn arrange(selected: &mut Vec<PathBuf>, path: &Path, before: Option<&Path>) {
    if before == Some(path) { return; }
    if let Some(i) = selected.iter().position(|p| p == path) {
        if before.is_none() { return; }
        selected.remove(i);
    }
    let index = before.and_then(|target| selected.iter().position(|p| p == target)).unwrap_or(selected.len());
    selected.insert(index, path.to_owned());
}

fn import_files(library: &Path, paths: Vec<PathBuf>) -> String {
    let mut imported = 0;
    let mut errors = Vec::new();
    for path in paths {
        match media::import(library, &path) {
            Ok(_) => imported += 1,
            Err(e) => errors.push(format!("{}: {e}", label(&path))),
        }
    }
    let mut status = format!("Imported {imported} file(s).");
    if !errors.is_empty() {
        status.push_str(&format!(" Could not import {}: {}", errors.len(), errors.join("; ")));
    }
    status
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
    /// The trash, while it is open.
    trash: Option<trash::TrashView>,
    name_focus: FocusHandle,
    query: String,
    filter: Filter,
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
            trash: None,
            name_focus: cx.focus_handle().tab_stop(true),
            query: String::new(),
            filter: Filter::All,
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
                    let status = import_files(&library, paths);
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
                    Ok(FsOutcome::Trash { status, entries }) => {
                        app.media.status = status.unwrap_or_default();
                        app.media.show_trash(entries);
                    }
                    Ok(FsOutcome::Confirm(folder, count)) => app.media.confirm_delete = Some((folder, count)),
                    Err(e) => app.media.status = format!("Could not do that: {e}"),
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

    pub(crate) fn open_sound_designer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.media.open { self.toggle_media(cx); }
        self.media.name_dialog = Some(NameDialog::Sound(String::new()));
        window.focus(&self.media.name_focus, cx);
        cx.notify();
    }

    fn make_sound(&mut self, description: String, music: Option<(&'static str, u32)>, cx: &mut Context<Self>) {
        if self.media.busy || (music.is_none() && description.trim().is_empty()) {
            self.media.name_dialog = Some(NameDialog::Sound(description));
            self.media.status = if self.media.busy { "Wait for the library to finish." } else { "Describe a sound first." }.into();
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let workspace = client.workspace;
        self.media.busy = true;
        self.media.status = if music.is_some() { "Composing an instrumental…" } else { "Earshot · Creating a local WAV…" }.into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (command, request) = match music {
                Some((mood, bpm)) => ("music.create", serde_json::json!({"duration":15,"mood":mood,"bpm":bpm})),
                None => ("sound.create", serde_json::json!({"description":description})),
            };
            let result = cx.background_executor().spawn(async move {
                client.call(command,&request,std::time::Duration::from_secs(70))
            }).await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace { return; }
                app.media.busy = false;
                match result {
                    Ok(v) => {
                        app.media.filter = Filter::Audio;
                        app.media.query = v["file"].as_str().unwrap_or_default().to_owned();
                        app.mention.fetched = false;
                        app.refresh_media(cx);
                    }
                    Err(error) => {
                        app.media.status = error;
                        app.media.name_dialog = Some(NameDialog::Sound(description));
                        app.finish_media_operation(cx);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn submit_name(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.media.name_dialog.take() else { return };
        let current = self.media.current.clone();
        match dialog {
            NameDialog::Sound(description) => self.make_sound(description, None, cx),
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
            NameDialog::Sound(text) | NameDialog::New(text) | NameDialog::Rename(_, text) => text,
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

    pub(crate) fn attach_drop(&mut self, drag: &DraggedMedia, before: Option<&Path>, cx: &mut Context<Self>) {
        if self.media.entries.contains(&drag.path) {
            arrange(&mut self.media.selected, &drag.path, before);
            cx.notify();
        }
    }

    fn library_tile(&self, row: &Row, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let (path, folder) = match row {
            Row::Folder(p) => (p, true),
            Row::Media(p) => (p, false),
        };
        let position = self.media.selected.iter().position(|p| p == path);
        let selected = position.is_some();
        let (icon, hue) = if folder { ("folder", tokens::LILAC) } else { kind_of(path) };
        let name = label(path);
        let preview_height = self.settings.density(crate::Area::Library).pick(72.,92.,130.);
        let key = path.to_string_lossy().to_string();
        let mut cover = div().relative().flex_none().rounded(px(10.)).overflow_hidden()
            .bg(ui::wash(0x322338, 0x18141e)).flex().items_center().justify_center()
            .when(compact, |d| d.w(px(50.)).h(px(50.)))
            .when(!compact, |d| d.w_full().h(px(preview_height)));
        let info;
        if folder {
            let contents: Vec<_> = self.media.entries.iter().filter(|p| p.starts_with(path)).collect();
            info = match contents.len() { 0 => "Empty".into(), 1 => "1 file".into(), n => format!("{n} files") };
            let previews = contents.iter().filter(|p| matches!(kind_of(p).0, "image" | "video")).take(2);
            cover = cover.child(ui::icon("folder", if compact {25.} else {44.}, rgb(hue)));
            if !compact {
                cover = cover.children(previews.enumerate().map(|(i,p)| {
                    div().absolute().right(px(6. + i as f32 * 24.)).bottom(px(6.))
                        .w(px(34.)).h(px(42.)).rounded(px(7.)).border_1().border_color(rgb(tokens::PANEL))
                        .bg(rgb(tokens::SURFACE)).overflow_hidden()
                        .child(self.media_picture(p, gpui::ObjectFit::Cover, false))
                }));
            }
        } else {
            let ext = path.extension().unwrap_or_default().to_string_lossy().to_uppercase();
            info = match path.parent().filter(|p| *p != self.media.current) {
                Some(p) => format!("{ext} · {}", label(p)),
                None => ext,
            };
            cover = if icon == "music" {
                cover.child(ui::icon("music", if compact {22.} else {34.}, rgb(hue)))
            } else { cover.child(self.media_picture(path, gpui::ObjectFit::Cover, false)) };
        }
        if let Some(n) = position {
            cover = cover.child(div().absolute().left_1().top_1().child(ui::reveal_choice("order-in",
                div().flex().items_center().justify_center().rounded_full().size(px(21.))
                    .bg(ui::wash(0xffb3ce,tokens::ACCENT)).text_color(rgb(tokens::BG)).text_size(px(11.))
                    .font_weight(gpui::FontWeight::BOLD).child((n+1).to_string()))));
        }
        let title = div().flex_1().min_w_0().flex().flex_col().gap_1()
            .child(div().truncate().text_size(px(12.5)).font_weight(gpui::FontWeight::MEDIUM).child(name.clone()))
            .child(div().text_size(px(11.)).truncate().text_color(rgb(hue)).child(info));
        let mut bar = div().flex().items_center().gap_1().min_w_0()
            .when(compact, |d| d.flex_1()).when(!compact, |d| d.w_full()).child(title);
        let target = path.clone();
        if folder {
            let rename = path.clone();
            bar = bar.child(icon_action(SharedString::from(format!("rename:{key}")), "pencil", "Rename folder").size(px(25.))
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.media.name_dialog = Some(NameDialog::Rename(rename.clone(), label(&rename)));
                    window.focus(&app.media.name_focus, cx);
                    cx.notify();
                })));
            let delete = path.clone();
            cover = cover.child(div().absolute().top_1().right_1()
                .child(icon_action(SharedString::from(format!("delete:{key}")), "trash", "Delete folder").size(px(22.)).bg(rgb(tokens::PANEL))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.request_delete(delete.clone(), cx);
                    }))));
        } else {
            let (item, gone) = (path.clone(), path.clone());
            let discard = icon_action(SharedString::from(format!("trash:{key}")), "trash", "Move to trash").size(px(22.)).bg(rgb(tokens::PANEL))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.trash_file(gone.clone(), cx);
                }));
            if compact { bar = bar.child(discard); }
            else { cover = cover.child(div().absolute().top_1().right_1().child(discard)); }
            bar = bar.child(icon_action(SharedString::from(format!("move:{key}")), "folder-open", "Move to folder").size(px(26.))
                .aria_expanded(self.media.move_menu.as_ref() == Some(path))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.media.move_menu = (app.media.move_menu.as_ref() != Some(&item)).then(|| item.clone());
                    cx.notify();
                })));
        }
        let dest = path.clone();
        let mut tile = div().id(SharedString::from(key.clone())).tab_index(0).aria_label(name.clone()).aria_selected(selected)
            .flex().flex_1().min_w_0().gap_2().p(px(7.)).rounded(px(15.)).border_1().cursor_pointer()
            .when(compact, |d| d.items_center().h(px(66.)))
            .when(!compact, |d| d.flex_col().h(px(preview_height + 62.)))
            .bg(tokens::hex_a(if selected { tokens::ACCENT } else { hue }, if selected {0x24} else {0x0b}))
            .border_color(tokens::hex_a(if selected { tokens::ACCENT } else { hue }, if selected {0xcd} else {0x30}))
            .hover(move |d| d.bg(tokens::hex_a(hue,0x20)).border_color(rgb(hue)).shadow(vec![ui::glow_shadow(hue,0.12,14.)]))
            .focus(|d| d.border_color(rgb(tokens::TEXT)))
            .child(cover).child(bar)
            .on_click(cx.listener(move |app, _, _, cx| {
                if folder { app.open_folder(target.clone(), cx); }
                else if app.media.selected.contains(&target) { app.detach_chat_media(&target); }
                else { arrange(&mut app.media.selected, &target, None); }
                cx.notify();
            }));
        if folder || selected {
            tile = tile.drag_over::<DraggedMedia>(|d,_,_,_| d.bg(tokens::hex_a(tokens::MINT, 0x24)).border_color(rgb(tokens::MINT)))
                .on_drop(cx.listener(move |app, drag: &DraggedMedia, _, cx| {
                    if folder { app.move_item(drag.path.clone(), dest.clone(), cx); }
                    else { app.attach_drop(drag, Some(&dest), cx); }
                }));
        }
        if !folder {
            tile = tile.on_drag(DraggedMedia { path: path.clone() }, move |_, _, _, cx| cx.new(|_| DragPreview(name.clone())));
        }
        ui::reveal_choice(format!("tile-in-{key}"), tile)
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
                NameDialog::Sound(text) => ("Earshot · Describe a sound in English".to_owned(), text),
                NameDialog::New(text) => ("New folder name — Enter to create, Esc to cancel".to_owned(), text),
                NameDialog::Rename(folder, text) => (format!("Rename {} — Enter to save, Esc to cancel", label(folder)), text),
            };
            out.push(div().flex_none().flex().flex_col().gap_1()
                .child(div().text_color(tokens::muted(0.7)).text_size(px(11.5)).child(title))
                .child(div().id("folder-name").flex().items_center().px_2().py_2().rounded_md().bg(rgb(tokens::FIELD))
                    .border_1().border_color(rgb(tokens::ACCENT)).track_focus(&self.media.name_focus)
                    .on_key_down(cx.listener(Self::on_name_key))
                    .on_mouse_down(MouseButton::Left, cx.listener(|app,_,window,cx| window.focus(&app.media.name_focus,cx)))
                    .child(div().min_w_0().flex_1().truncate().child(format!("{text}▏")))));
            if matches!(dialog, NameDialog::Sound(_)) {
                out.push(div().flex().flex_col().gap_2()
                    .child(div().flex().flex_wrap().gap_1().children([
                        ("Air", "a soft airy whoosh"), ("Chime", "a warm success chime"), ("Pop", "a playful bubble pop"),
                    ].map(|(label, prompt)| button(SharedString::from(format!("sfx-{label}")), label)
                        .on_click(cx.listener(move |app,_,window,cx| {
                            app.media.name_dialog = Some(NameDialog::Sound(prompt.into()));
                            window.focus(&app.media.name_focus, cx);
                            cx.notify();
                        })))))
                    .child(div().text_size(px(11.5)).text_color(tokens::muted(0.7)).child("Or compose a 15-second instrumental"))
                    .child(div().flex().flex_wrap().gap_1().children([
                        ("Orbit · 96", "orbit", 96), ("Lift · 120", "lift", 120), ("Dusk · 72", "dusk", 72),
                    ].map(|(label, mood, bpm)| button(SharedString::from(format!("music-{mood}")), label)
                        .on_click(cx.listener(move |app,_,_,cx| {
                            if let Some(NameDialog::Sound(draft)) = app.media.name_dialog.take() {
                                app.make_sound(draft, Some((mood,bpm)), cx);
                            }
                        })))))
                    .child(div().flex().items_center().gap_2()
                        .child(crate::decisions::button("sfx-render","Create WAV",true).flex_1()
                            .on_click(cx.listener(|app,_,_,cx| app.submit_name(cx))))
                        .child(button("sfx-cancel","Cancel").on_click(cx.listener(|app,_,_,cx| {
                            app.media.name_dialog = None; cx.notify();
                        })))));
            }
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

    pub(crate) fn media_drawer(&self, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = &self.media;
        let filter = m.query.trim();
        let items = browse(&m.current, &m.folders, &m.entries, &m.selected, m.filter, filter);
        let shown = items.len();
        let density = self.settings.density(crate::Area::Library);
        let columns = density.columns(width);
        let compact = density == crate::Density::Compact || width < 274.;
        let id = format!("media-list-{:?}-{density:?}-{compact}-{columns}-{}", m.filter, m.current.display());
        let rows = uniform_list(SharedString::from(id), shown.div_ceil(columns), cx.processor(move |app: &mut PusherApp, range: std::ops::Range<usize>, _, cx| {
            range.map(|i| {
                div().flex().w_full().gap(px(ROW_GAP)).pb(px(ROW_GAP)).children((0..columns).map(|col| {
                    match items.get(i * columns + col) {
                        Some(row) => app.library_tile(row, compact, cx),
                        None => div().flex_1().into_any_element(),
                    }
                }))
            }).collect()
        })).flex_1().min_h(px(if compact { 78. } else { density.pick(136.,164.,202.) }));
        let empty = if self.media.busy { "Loading local media…" }
            else if m.filter == Filter::Selected && m.selected.is_empty() { "Select files to build a sequence." }
            else if !filter.is_empty() || m.filter != Filter::All { "No matching media." }
            else if self.media.current != self.media.library { "This folder is empty. Drag media here or import files." }
            else { "Import videos, photos or audio to start your library." };
        let query = if self.media.query.is_empty() { "Search by name or type…".into() } else { self.media.query.clone() };
        ui::sidebar(self.settings.look.transparency()).id("library-panel").overflow_y_scroll()
            .flex().flex_col().min_w_0().min_h_0().gap(px(density.pick(4.,8.,10.))).p(px(density.pick(7.,12.,14.))).text_size(px(13.0))
            .drag_over::<gpui::ExternalPaths>(|d,_,_,_| d.border_color(rgb(tokens::MINT)).bg(tokens::hex_a(tokens::MINT,0x22)))
            .on_drop(cx.listener(|app, drag: &gpui::ExternalPaths, _, cx| {
                let paths = drag.paths().to_vec();
                let target = app.media.current.clone();
                app.run_fs(cx, move |_| Ok(FsOutcome::Done { status: import_files(&target, paths), moved: vec![] }));
            }))
            .child(div().flex_none().flex().items_center().justify_between().gap_2()
                .child(ui::icon("folder-open", 22., rgb(tokens::LILAC)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).child("Media library"))
                .child(icon_action("media-display", if density == crate::Density::Compact {"layers"} else {"inbox"},
                    if density == crate::Density::Compact {"Show gallery"} else {"Show list"})
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let mode = if density == crate::Density::Compact {crate::Density::Standard} else {crate::Density::Compact};
                        app.customize(|p,_| p.set(crate::Area::Library,Some(mode)),cx);
                    })))
                .child(icon_action("open-trash", "trash", "Trash").aria_expanded(m.trash.is_some())
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_trash(cx))))
                .child(icon_action("close-media", "x", "Close media library").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_media(cx)))))
            .child(div().flex_none().flex().flex_wrap().gap_2()
                .child(crate::decisions::button("import-media", "Import", true).flex_1().px_2()
                    .child(ui::icon("plus", 14., rgb(tokens::BG))).opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.pick_media(cx))))
                .child(button("new-folder", "New folder").px_2().opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                        app.media.name_dialog = Some(NameDialog::New(String::new()));
                        window.focus(&app.media.name_focus, cx);
                        cx.notify();
                    })))
                .child(icon_action("refresh-media", "refresh-cw", "Refresh media library").opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.refresh_media(cx); cx.notify(); }))))
            .child(button("make-sound","Create sound").flex_none().gap_2()
                .child(ui::icon("music", 15., rgb(tokens::MINT)))
                .child(div().flex_1())
                .child(div().text_size(px(11.)).text_color(tokens::muted(0.72)).child("Earshot"))
                .on_click(cx.listener(|app,_,window,cx| app.open_sound_designer(window,cx))))
            .child(div().id("media-search").flex_none().flex().items_center().gap_2().px_2().py_2()
                .rounded_md().bg(rgb(tokens::FIELD)).border_1().border_color(rgb(tokens::PANEL_BORDER))
                .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                .cursor(gpui::CursorStyle::IBeam).track_focus(&self.media.focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|app, _, window, cx| window.focus(&app.media.focus, cx)))
                .on_key_down(cx.listener(Self::on_media_search))
                .child(ui::icon("search", 15.0, tokens::muted(0.6)))
                .child(div().min_w_0().flex_1().truncate().child(query))
                .children((!filter.is_empty()).then(|| icon_action("clear-search","x","Clear search").size(px(22.)).on_click(cx.listener(|app,_,_,cx| { app.media.query.clear(); cx.notify(); })))))
            .child(div().flex().flex_none().flex_wrap().gap_1().children(Filter::OPTIONS.map(|(kind, label, icon)| {
                let active = m.filter == kind;
                ui::choice(format!("filter-{label}").into(),label,active,tokens::ACCENT)
                    .h(px(30.)).px_2()
                    .child(ui::icon(icon,14.,if active {rgb(tokens::ACCENT).into()} else {tokens::muted(0.75)}))
                    .child(label)
                    .on_click(cx.listener(move |app,_,_,cx| {
                        app.media.filter = kind;
                        app.media.move_menu = None;
                        cx.notify();
                    }))
            })))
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
                .child(div().min_w_0().flex_1().truncate().text_color(tokens::muted(0.8)).child(self.media.breadcrumb()))
                .child(div().text_size(px(11.)).text_color(tokens::muted(0.64)).child(if m.filter != Filter::All || !filter.is_empty() {
                    format!("{shown} · All folders")
                } else { format!("{shown} item{}", if shown == 1 { "" } else { "s" }) })))
            .children(self.folder_prompts(cx))
            .children(m.trash.as_ref().map(|view| self.trash_card(view, cx)))
            .children(self.media.move_menu.as_ref().map(|item| self.move_menu(item, cx)))
            .children((shown == 0).then(|| ui::glass_card().p_3().flex().flex_col()
                .items_center().gap_2().child(crate::postcards::film())
                .child(div().text_color(tokens::muted(0.78)).child(empty))))
            .children((shown > 0).then_some(rows))
            .children((!self.media.status.is_empty()).then(|| div().id("media-status").max_h(px(72.0))
                .overflow_y_scroll().text_color(tokens::muted(0.7)).child(self.media.status.clone())))
            .child(div().flex_none().flex().items_center().flex_wrap().gap_2().p_2().rounded(px(13.))
                .bg(tokens::hex_a(tokens::ACCENT,0x12)).border_1().border_color(tokens::hex_a(tokens::ACCENT,0x30))
                .drag_over::<DraggedMedia>(|d,_,_,_| d.border_color(rgb(tokens::MINT)))
                .on_drop(cx.listener(|app,drag: &DraggedMedia,_,cx| app.attach_drop(drag,None,cx)))
                .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                    .child(div().text_color(rgb(tokens::TEXT)).child(format!("{} selected", m.selected.len())))
                    .child(div().text_size(px(11.)).text_color(tokens::muted(0.7)).child(if m.selected.is_empty() { "Drop here to select" } else { "Drop on a selected tile to reorder" })))
                .children((!m.selected.is_empty()).then(|| icon_action("clear-selection","x","Clear selection")
                    .on_click(cx.listener(|app,_,_,cx| {
                        app.media.selected.clear();
                        app.input.retain_media(&app.media.selected);
                        app.reveal_caret();
                        cx.notify();
                    }))))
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
}

#[cfg(test)]
mod drawer_tests {
    use super::*;

    #[test]
    fn filters_combine_kind_selection_and_text_across_folders() {
        let files = ["one/Sky.mp4", "two/Sky.png", "three/beat.WAV"].map(PathBuf::from);
        let selected = vec![files[2].clone(), files[0].clone()];
        let visible = |filter, text| browse(Path::new(""), &[], &files, &selected, filter, text)
            .into_iter().filter_map(|r| match r { Row::Media(p) => Some(p), _ => None }).collect::<Vec<_>>();
        assert_eq!(visible(Filter::Video, "sky"), [files[0].clone()]);
        assert_eq!(visible(Filter::Images, "Sky"), [files[1].clone()]);
        assert_eq!(visible(Filter::Audio, "beat"), [files[2].clone()]);
        assert_eq!(visible(Filter::Selected, ""), selected);
        assert_eq!(visible(Filter::Selected, "sky"), [files[0].clone()]);
        assert!(visible(Filter::All, "").is_empty());
        assert_eq!(visible(Filter::All, "sky"), files[..2]);
    }

    #[test]
    fn dragging_into_the_sequence_preserves_order_and_never_duplicates() {
        let [a,b,c] = ["a.png","b.png","c.png"].map(PathBuf::from);
        let mut sequence = vec![a.clone(),b.clone()];
        arrange(&mut sequence, &c, Some(&b));
        assert_eq!(sequence,[a.clone(),c.clone(),b.clone()]);
        arrange(&mut sequence, &b, Some(&a));
        arrange(&mut sequence, &b, None);
        assert_eq!(sequence,[b,a,c]);
    }
}
