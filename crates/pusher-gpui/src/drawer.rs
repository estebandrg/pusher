//! Local media drawer and composer references.

use crate::{PusherApp, media, tokens, ui};
use gpui::{uniform_list, ClickEvent, Context, Div, FocusHandle, KeyDownEvent, MouseButton, PathPromptOptions, Stateful, Window, div, prelude::*, px, rgb};
use std::path::{Path, PathBuf};

/// Height and spacing of a library row, in pixels.
const ROW_H: f32 = 72.0;
const ROW_GAP: f32 = 8.0;

pub(crate) struct MediaDrawer {
    pub open: bool,
    pub selected: Vec<PathBuf>,
    library: PathBuf,
    entries: Vec<PathBuf>,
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
            library,
            entries: Vec::new(),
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

    fn apply_list(&mut self, result: std::io::Result<Vec<PathBuf>>) {
        match result {
            Ok(entries) => {
                self.selected.retain(|path| entries.contains(path));
                self.entries = entries;
            }
            Err(e) => self.status = format!("Could not read media library: {e}"),
        }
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

fn button(id: &'static str, title: &'static str) -> Stateful<Div> {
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
            let result = cx.background_executor().spawn(async move { media::list(&library) }).await;
            let _ = this.update(cx, |app, cx| {
                if result.is_ok() {
                    app.media.status.clear();
                }
                app.media.apply_list(result);
                app.finish_media_operation(cx);
            });
        }).detach();
    }

    fn finish_media_operation(&mut self, cx: &mut Context<Self>) {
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
        let library = self.media.library();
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
                    (status, Some(media::list(&library)))
                }).await,
                Ok(None) => (String::new(), None),
                Err(e) => (format!("Could not open file picker: {e}"), None),
            };
            let _ = this.update(cx, |app, cx| {
                app.media.status = status;
                if let Some(entries) = entries {
                    app.media.apply_list(entries);
                }
                app.finish_media_operation(cx);
            });
        }).detach();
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
        let preview = if matches!(icon, "image" | "video") {
            self.media_picture(&path, gpui::ObjectFit::Cover, false)
        } else {
            ui::icon_tile(icon, 48.0, hue).into_any_element()
        };
        div().id(id).flex_none().h(px(ROW_H)).flex().items_center().gap_2().p_2()
            .rounded(px(12.0)).border_1().cursor_pointer()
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
            .child(div().flex().flex_none().items_center().justify_center()
                .size(px(20.0)).rounded_full().border_1()
                .border_color(tokens::hex_a(tokens::TEXT, 0x42))
                .bg(tokens::hex_a(tokens::ACCENT, if position.is_some() { 255 } else { 0 }))
                .text_color(rgb(tokens::BG)).text_size(px(11.0)).font_weight(gpui::FontWeight::BOLD)
                .children(position.map(|index| (index + 1).to_string())))
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                if let Some(index) = app.media.selected.iter().position(|p| p == &path) {
                    app.media.selected.remove(index);
                } else {
                    app.media.selected.push(path.clone());
                }
                cx.notify();
            }))
    }

    pub(crate) fn media_drawer(&self, cx: &mut Context<Self>) -> Div {
        let filter = self.media.query.trim();
        let shown = self.media.entries.iter().filter(|path| media::matches_query(path, filter)).count();
        // Only the rows in view are built, however long the library is.
        let rows = uniform_list("media-list", shown, cx.processor(|app: &mut PusherApp, range: std::ops::Range<usize>, _window, cx| {
            let filter = app.media.query.trim().to_owned();
            let visible: Vec<PathBuf> = app.media.entries.iter()
                .filter(|path| media::matches_query(path, &filter))
                .skip(range.start).take(range.len()).cloned().collect();
            visible.iter().map(|path| div().pb(px(ROW_GAP)).child(app.media_row(path, cx))).collect()
        })).flex_1().min_h_0();
        let empty = if self.media.busy { "Loading local media…" }
            else if !filter.is_empty() { "No matching media." }
            else { "Import videos, photos or audio to start your library." };
        let query = if self.media.query.is_empty() { "Search by name or type…".into() } else { self.media.query.clone() };
        ui::panel().flex().flex_col().min_w_0().min_h_0().gap_2().p_3().text_size(px(13.0))
            .child(div().flex_none().flex().items_center().justify_between().gap_2()
                .child(ui::icon_tile("folder-open", 28., tokens::LILAC))
                .child(div().flex_1().min_w_0().truncate().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).child("Media library"))
                .child(button("close-media", "Close").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_media(cx)))))
            .child(div().flex_none().flex().flex_wrap().gap_2()
                .child(crate::decisions::button("import-media", "Import files", true)
                    .child(ui::icon("plus", 14., rgb(tokens::BG))).opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.pick_media(cx))))
                .child(button("refresh-media", "Refresh").opacity(if self.media.busy { 0.5 } else { 1.0 })
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.refresh_media(cx); cx.notify(); }))))
            .child(div().id("media-search").flex_none().flex().items_center().gap_2().px_2().py_2()
                .rounded_md().bg(rgb(tokens::FIELD)).border_1().border_color(rgb(tokens::PANEL_BORDER))
                .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                .cursor(gpui::CursorStyle::IBeam).track_focus(&self.media.focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|app, _, window, cx| window.focus(&app.media.focus, cx)))
                .on_key_down(cx.listener(Self::on_media_search))
                .child(ui::icon("search", 15.0, tokens::muted(0.6)))
                .child(div().min_w_0().flex_1().truncate().child(query)))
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
        button(id, "Render selected").opacity(if enabled { 1.0 } else { 0.5 })
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                if enabled {
                    app.queue_selected(cx);
                }
            }))
    }

    pub(crate) fn composer_media(&self, cx: &mut Context<Self>) -> Div {
        div().flex().items_center().flex_wrap().gap_2()
            .child(button("chat-media", "Media library").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_media(cx))))
            .children((!self.media.selected.is_empty()).then(|| self.render_selected_button("chat-render-selected", cx)))
            .children((!self.media.selected.is_empty()).then(|| {
                div().min_w_0().truncate().text_size(px(12.0)).text_color(tokens::muted(0.7))
                    .child(format!("References: {}", self.media.references().replace('\n', ", ")))
            }))
    }

    pub(crate) fn workspace_media_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        button("workspace-media", "Open media library").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
            if !app.media.open {
                app.toggle_media(cx);
            }
        }))
    }
}
