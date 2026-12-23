//! Marketing decisions for the active workspace, backed by local Engram.

use crate::chat_search::{self, SearchQuery};
use crate::engram::{self, Decision, Engram, Memory, Section};
use crate::outbox::{self, Outbox};
use crate::tokens::{self, hex_a, muted};
use crate::{Frame, Page, PusherApp, ui};
use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, Div, FocusHandle, FontWeight, Hsla, KeyDownEvent, MouseButton,
    SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use std::time::{Duration, Instant};

const PAGE: usize = 40;
const STALE: Duration = Duration::from_secs(30);
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(350);
const TICK: Duration = Duration::from_secs(15);

#[derive(Clone, PartialEq)]
enum Load {
    Idle,
    Loading,
    Ready,
    Unavailable(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Info,
    Good,
    Warn,
    Bad,
}

#[derive(Default)]
struct Form {
    open: bool,
    title: String,
    what: String,
    why: String,
    saving: bool,
    status: Option<(Tone, String)>,
}

enum Outcome {
    Saved,
    Queued(String),
    Rejected(String),
    Local(String),
}

pub(crate) struct Decisions {
    engram: Result<Engram, String>,
    outbox: Outbox,
    items: Vec<Memory>,
    selected: Option<i64>,
    show_detail: bool,
    query: SearchQuery,
    limit: usize,
    has_more: bool,
    load: Load,
    generation: u64,
    search_gen: u64,
    loaded_at: Option<Instant>,
    form: Form,
    queued: usize,
    corrupt: usize,
    flushing: bool,
    search_focus: FocusHandle,
    title_focus: FocusHandle,
    what_focus: FocusHandle,
    why_focus: FocusHandle,
}

impl Decisions {
    pub(crate) fn new(cx: &mut Context<PusherApp>, client: &crate::client::DaemonClient) -> Self {
        let outbox = Outbox::new(client.local_dir().join("marketing-outbox.jsonl"));
        // The outbox is counted in the background (`decisions_count_queue`).
        let (queued, corrupt) = (0, 0);
        Self {
            engram: Engram::for_workspace(&client.data_dir(), client.workspace).map_err(|e| e.to_string()),
            outbox,
            items: Vec::new(),
            selected: None,
            show_detail: false,
            query: SearchQuery::default(),
            limit: PAGE,
            has_more: false,
            load: Load::Idle,
            generation: 0,
            search_gen: 0,
            loaded_at: None,
            form: Form::default(),
            queued,
            corrupt,
            flushing: false,
            search_focus: cx.focus_handle().tab_stop(true),
            title_focus: cx.focus_handle().tab_stop(true),
            what_focus: cx.focus_handle().tab_stop(true),
            why_focus: cx.focus_handle().tab_stop(true),
        }
    }
}

/// What the Decisions page says when Engram does not answer.
fn unavailable_copy(address: &str, queued: usize) -> String {
    let mut text = format!("Decisions are kept in Engram, and it is not answering at {address}. Start it with `engram run -d`, then press Retry.");
    if queued > 0 {
        text.push_str(&format!(" {queued} decision(s) recorded meanwhile wait in an outbox and are sent once it answers."));
    } else {
        text.push_str(" Decisions you record meanwhile wait in an outbox and are sent once it answers.");
    }
    text
}

/// Negative IDs only identify pending rows in this workspace; Engram assigns
/// the durable IDs on sync. Show the newest edit of each topic first.
fn pending_decisions(outbox: &Outbox, query: &str) -> Vec<Memory> {
    let Ok(snapshot) = outbox.snapshot() else { return Vec::new() };
    let query = query.trim().to_lowercase();
    let mut seen = std::collections::HashSet::new();
    snapshot.pending.into_iter().enumerate().rev().filter_map(|(index, note)| {
        let key = note.topic_key();
        if !seen.insert(key.clone()) { return None; }
        let content = note.content();
        if !note.title.to_lowercase().contains(&query) && !content.to_lowercase().contains(&query) {
            return None;
        }
        Some(Memory {
            id: -(index as i64 + 1),
            kind: "decision".into(),
            title: note.title,
            content,
            topic_key: Some(key),
            created_at: String::new(),
            updated_at: String::new(),
            revisions: 0,
        })
    }).collect()
}

fn section_hue(section: Section) -> u32 {
    match section {
        Section::What => tokens::SKY_BLUE,
        Section::Why => tokens::LILAC,
        Section::Where => tokens::MINT,
        Section::Learned => tokens::PEACH,
    }
}

fn tone_hue(tone: Tone) -> u32 {
    match tone {
        Tone::Info => tokens::SKY_BLUE,
        Tone::Good => tokens::MINT,
        Tone::Warn => tokens::PEACH,
        Tone::Bad => tokens::ACCENT_STRONG,
    }
}

/// `2026-12-16T19:34:14Z` -> `2026-12-16 19:34`.
fn when(memory: &Memory) -> String {
    if memory.id < 0 { return "Saved offline".into(); }
    let stamp = if memory.updated_at.is_empty() { &memory.created_at } else { &memory.updated_at };
    stamp.get(..16).unwrap_or(stamp).replace('T', " ")
}

/// Append to a single-line field: line breaks become spaces, controls are
/// dropped, and the field never grows past `max` characters.
fn push_line(field: &mut String, text: &str, max: usize) {
    let remaining = max.saturating_sub(field.chars().count());
    field.extend(
        text.chars()
            .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .take(remaining),
    );
}

// ----------------------------------------------------------- small views --

struct ActionHint(&'static str);

impl Render for ActionHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().rounded(px(7.)).px_2().py_1()
            .bg(rgb(0x281922)).border_1().border_color(hex_a(tokens::ACCENT, 0x55))
            .shadow(vec![ui::shadow(0.35, 12., 4., 0.)])
            .text_size(px(12.)).text_color(rgb(tokens::TEXT)).child(self.0)
    }
}

/// For reversible, familiar actions only. Keep confirmations explicit.
pub(crate) fn icon_action(
    id: impl Into<gpui::ElementId>, icon: &'static str, label: &'static str,
) -> Stateful<Div> {
    div().id(id).tab_index(0).aria_label(label).cursor_pointer()
        .tooltip(move |_, cx| cx.new(|_| ActionHint(label)).into())
        .size(px(32.)).flex_none().flex().items_center().justify_center()
        .rounded(px(10.)).border_1().border_color(hex_a(tokens::ACCENT, 0x28))
        .bg(hex_a(tokens::ACCENT, 0x0d))
        .hover(|s| s.bg(hex_a(tokens::ACCENT, 0x29)).border_color(hex_a(tokens::ACCENT, 0x75)))
        .focus(|s| s.border_color(rgb(tokens::TEXT)))
        .active(|s| s.bg(hex_a(tokens::ACCENT, 0x45)))
        .child(ui::icon(icon, 16., rgb(0xffa2c6)))
}

pub(crate) fn button(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, primary: bool) -> Stateful<Div> {
    let (bg, border, ink) = if primary {
        (ui::wash(0xff9cbe, 0xf55d9e), rgb(0xffa2c6), 0x2c0b1d)
    } else {
        (ui::wash(0x2a202b, 0x1c1720), hex_a(tokens::TEXT, 0x26), tokens::TEXT)
    };
    div().id(id).tab_index(0).flex_none().flex().items_center().justify_center()
        .gap(px(6.0)).h(px(32.0)).px(px(12.0)).rounded(px(9.0))
        .border_1().border_color(border).bg(bg)
        .shadow(if primary { vec![ui::glow_shadow(tokens::ACCENT, 0.16, 14.)] } else { vec![] })
        .text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(ink))
        .cursor_pointer()
        .focus(|s| s.border_color(rgb(tokens::TEXT)))
        .hover(move |s| s.bg(if primary { rgb(0xff94bd) } else { hex_a(tokens::ACCENT, 0x25) }))
        .active(|s| s.opacity(0.78))
        .child(label.into())
}

// ------------------------------------------------------------------ app --

impl PusherApp {
    pub(crate) fn start_decisions_tick(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |app, cx| app.decisions_flush(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Called when the tab opens.
    pub(crate) fn decisions_enter(&mut self, cx: &mut Context<Self>) {
        let d = &self.decisions;
        let stale = d.loaded_at.is_none_or(|t| t.elapsed() > STALE);
        if matches!(d.load, Load::Idle | Load::Unavailable(_) | Load::Failed(_)) || stale {
            self.decisions_reload(cx);
        }
        self.decisions_flush(cx);
    }

    fn decisions_reload(&mut self, cx: &mut Context<Self>) {
        let d = &mut self.decisions;
        let Ok(engram) = d.engram.clone() else {
            return;
        };
        d.generation += 1;
        let generation = d.generation;
        d.load = Load::Loading;
        let query = d.query.text().trim().to_owned();
        let limit = d.limit;
        let outbox = d.outbox.clone();
        cx.spawn(async move |this, cx| {
            let searching = !query.is_empty();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = if searching { engram.search(&query, 40) } else { engram.recent(limit + 1) };
                    match result {
                        Err(engram::Error::NotRunning | engram::Error::NoAnswer(_)) if outbox.path().exists() => {
                            Ok(pending_decisions(&outbox, &query))
                        }
                        other => other,
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| app.decisions_loaded(generation, searching, limit, result, cx));
        })
        .detach();
        cx.notify();
    }

    fn decisions_loaded(
        &mut self,
        generation: u64,
        searching: bool,
        limit: usize,
        result: Result<Vec<Memory>, engram::Error>,
        cx: &mut Context<Self>,
    ) {
        let d = &mut self.decisions;
        if generation != d.generation {
            return; // a newer request owns the screen
        }
        match result {
            Ok(mut items) => {
                d.has_more = !searching && items.len() > limit;
                items.truncate(if searching { 40 } else { limit });
                if d.selected.is_none_or(|id| !items.iter().any(|m| m.id == id)) {
                    d.selected = items.first().map(|m| m.id);
                }
                d.items = items;
                d.load = Load::Ready;
                d.loaded_at = Some(Instant::now());
            }
            Err(error @ engram::Error::NotRunning) => d.load = Load::Unavailable(error.to_string()),
            Err(error) => d.load = Load::Failed(error.to_string()),
        }
        cx.notify();
    }

    pub(crate) fn decisions_flush(&mut self, cx: &mut Context<Self>) {
        let d = &mut self.decisions;
        if d.flushing || d.queued == 0 {
            return;
        }
        let Ok(engram) = d.engram.clone() else {
            return;
        };
        d.flushing = true;
        let outbox = Outbox::new(d.outbox.path().to_path_buf());
        cx.spawn(async move |this, cx| {
            let report = cx.background_executor().spawn(async move { outbox::flush(&engram, &outbox) }).await;
            let _ = this.update(cx, |app, cx| {
                app.decisions.flushing = false;
                app.decisions.queued = report.remaining;
                app.decisions.corrupt = report.corrupt;
                if report.sent > 0 {
                    app.push_notice(
                        "circle-check",
                        tokens::MINT,
                        "Queued decisions sent",
                        format!("{} decision(s) reached Engram.", report.sent),
                    );
                    app.decisions_reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decisions_schedule_search(&mut self, cx: &mut Context<Self>) {
        self.decisions.search_gen += 1;
        let ticket = self.decisions.search_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let _ = this.update(cx, |app, cx| {
                if app.decisions.search_gen == ticket {
                    app.decisions.limit = PAGE;
                    app.decisions_reload(cx);
                }
            });
        })
        .detach();
    }

    fn on_decisions_search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = key.modifiers.control || key.modifiers.platform;
        if key.modifiers.alt || (command && key.key != "v") {
            return;
        }
        match key.key.as_str() {
            "tab" => return,
            "v" if command => match cx.read_from_clipboard().and_then(|item| item.text()) {
                Some(text) => self.decisions.query.paste(&text),
                None => return,
            },
            "backspace" => self.decisions.query.backspace(),
            "escape" => self.decisions.query.clear(),
            "space" => self.decisions.query.insert(" "),
            "enter" => {
                self.decisions.search_gen += 1;
                self.decisions.limit = PAGE;
                self.decisions_reload(cx);
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            _ => match key.key_char.as_deref() {
                Some(text) => self.decisions.query.insert(text),
                None => return,
            },
        }
        window.prevent_default();
        cx.stop_propagation();
        self.decisions_schedule_search(cx);
        cx.notify();
    }

    fn field_mut(&mut self, index: usize) -> &mut String {
        match index {
            0 => &mut self.decisions.form.title,
            1 => &mut self.decisions.form.what,
            _ => &mut self.decisions.form.why,
        }
    }

    fn on_decision_field_key(&mut self, index: usize, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = key.modifiers.control || key.modifiers.platform;
        if key.modifiers.alt {
            return;
        }
        let multiline = index != 0;
        match key.key.as_str() {
            "tab" => return,
            "enter" if command => {
                self.decisions_save(cx);
                window.prevent_default();
                cx.stop_propagation();
                return;
            }
            "enter" if !multiline => {
                let next = self.decisions.what_focus.clone();
                window.focus(&next, cx);
            }
            "enter" => chat_search::insert_draft(self.field_mut(index), "\n"),
            "v" if command => match cx.read_from_clipboard().and_then(|item| item.text()) {
                Some(text) if multiline => chat_search::insert_draft(self.field_mut(index), &text),
                Some(text) => push_line(self.field_mut(index), &text, engram::MAX_TITLE + 1),
                None => return,
            },
            _ if command => return,
            "backspace" => {
                self.field_mut(index).pop();
            }
            "space" => {
                if multiline {
                    chat_search::insert_draft(self.field_mut(index), " ");
                } else {
                    push_line(self.field_mut(index), " ", engram::MAX_TITLE + 1);
                }
            }
            "escape" => {
                // Never throw away typed text on a stray Escape.
                let f = &self.decisions.form;
                if f.title.is_empty() && f.what.is_empty() && f.why.is_empty() {
                    self.decisions.form.open = false;
                }
            }
            _ => match key.key_char.as_deref() {
                Some(text) if multiline => chat_search::insert_draft(self.field_mut(index), text),
                Some(text) => push_line(self.field_mut(index), text, engram::MAX_TITLE + 1),
                None => return,
            },
        }
        self.decisions.form.status = None;
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn decisions_save(&mut self, cx: &mut Context<Self>) {
        let d = &mut self.decisions;
        if d.form.saving {
            return;
        }
        let decision = match Decision::new(&engram::new_operation_id(), &d.form.title, &d.form.what, &d.form.why) {
            Ok(decision) => decision,
            Err(reason) => {
                d.form.status = Some((Tone::Warn, reason));
                cx.notify();
                return;
            }
        };
        let engram = match d.engram.clone() {
            Ok(engram) => engram,
            Err(reason) => {
                d.form.status = Some((Tone::Bad, reason));
                cx.notify();
                return;
            }
        };
        d.form.saving = true;
        d.form.status = Some((Tone::Info, "Saving…".into()));
        let outbox = Outbox::new(d.outbox.path().to_path_buf());
        let title = decision.title.clone();
        let counter = outbox.clone();
        cx.spawn(async move |this, cx| {
            let (outcome, queued) = cx
                .background_executor()
                .spawn(async move {
                    let outcome = (|| {
                    // Durable first: a crash or a stopped Engram never loses it.
                    if let Err(e) = outbox.push(&decision) {
                        return Outcome::Local(e.to_string());
                    }
                    match engram.save(&decision) {
                        Ok(_) => {
                            let _ = outbox.remove(&decision.operation_id);
                            Outcome::Saved
                        }
                        Err(e @ (engram::Error::NotRunning | engram::Error::NoAnswer(_) | engram::Error::BadReply(_))) => {
                            Outcome::Queued(e.to_string())
                        }
                        Err(e @ engram::Error::Http { status, .. }) if status >= 500 => Outcome::Queued(e.to_string()),
                        Err(e) => {
                            // Engram refused it: don't leave it stuck in the outbox.
                            let _ = outbox.remove(&decision.operation_id);
                            Outcome::Rejected(e.to_string())
                        }
                    }
                    })();
                    // Counted here, not on the UI thread, which must not wait on the outbox lock.
                    let queued = counter.snapshot().ok().map(|s| s.pending.len());
                    (outcome, queued)
                })
                .await;
            let _ = this.update(cx, |app, cx| app.decisions_saved(&title, outcome, queued, cx));
        })
        .detach();
        cx.notify();
    }

    /// Count what waits in the outbox, off the UI thread.
    pub(crate) fn decisions_count_queue(&mut self, cx: &mut Context<Self>) {
        let outbox = self.decisions.outbox.clone();
        cx.spawn(async move |this, cx| {
            let counted = cx.background_executor().spawn(async move { outbox.snapshot().map(|s| (s.pending.len(), s.corrupt)) }).await;
            let _ = this.update(cx, |app, cx| {
                if let Ok((queued, corrupt)) = counted {
                    app.decisions.queued = queued;
                    app.decisions.corrupt = corrupt;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn decisions_saved(&mut self, title: &str, outcome: Outcome, queued: Option<usize>, cx: &mut Context<Self>) {
        let d = &mut self.decisions;
        d.form.saving = false;
        d.queued = queued.unwrap_or(d.queued);
        match outcome {
            Outcome::Saved | Outcome::Queued(_) => {
                let saved = matches!(outcome, Outcome::Saved);
                d.form = Form::default();
                if saved {
                    self.push_notice("circle-check", tokens::MINT, "Decision saved", format!("“{title}” is in Engram."));
                    self.decisions_reload(cx);
                } else if let Outcome::Queued(why) = outcome {
                    self.decisions_reload(cx);
                    self.push_notice(
                        "triangle-alert",
                        tokens::PEACH,
                        "Decision queued locally",
                        format!("“{title}” will be sent when Engram answers. {why}"),
                    );
                }
            }
            Outcome::Rejected(reason) => d.form.status = Some((Tone::Bad, format!("Engram rejected it: {reason}"))),
            Outcome::Local(reason) => d.form.status = Some((Tone::Bad, format!("Not saved. {reason}"))),
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- view --

    pub(crate) fn decisions_view(&self, _frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("decisions-page")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(px(12.0))
            .gap(px(8.0))
            .child(self.decisions_header(cx))
            .child(self.decisions_toolbar(cx))
            .child(self.decisions_body(narrow, cx))
            .into_any_element()
    }

    fn decisions_header(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.decisions;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .child(ui::page_title("decisions", "Decisions"))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(muted(0.6))
                    .child(self.spaces.name().to_owned()),
            )
            .child(div().flex_1())
            .children((d.queued > 0).then(|| {
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(hex_a(tokens::PEACH, 0x26))
                    .text_size(px(11.0))
                    .text_color(rgb(tokens::PEACH))
                    .child(format!("{} queued offline", d.queued))
            }))
            .children((d.corrupt > 0).then(|| {
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(rgb(tokens::ACCENT_STRONG))
                    .child(format!("{} unreadable outbox line(s) kept", d.corrupt))
            }))
            .child(
                icon_action("decisions-refresh", "refresh-cw", "Reload decisions")
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                        app.decisions_reload(cx);
                        app.decisions_flush(cx);
                    })),
            )
            .child(
                (if d.form.open {
                    icon_action("decisions-record", "x", "Close form")
                } else {
                    button("decisions-record", "Record decision", true).child(ui::icon("plus", 15., rgb(tokens::BG)))
                }).on_click(
                    cx.listener(|app, _: &ClickEvent, window, cx| {
                        app.decisions.form.open = !app.decisions.form.open;
                        if app.decisions.form.open {
                            let focus = app.decisions.title_focus.clone();
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    }),
                ),
            )
    }

    fn decisions_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let d = &self.decisions;
        let query = d.query.text();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.0))
            .child(
                div()
                    .id("decisions-search")
                    .aria_label("Search decisions")
                    .track_focus(&d.search_focus)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded_md()
                    .bg(rgb(tokens::SURFACE))
                    .border_1()
                    .border_color(hex_a(tokens::TEXT, 0x32))
                    .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, _, window, cx| {
                            let focus = app.decisions.search_focus.clone();
                            window.focus(&focus, cx);
                        }),
                    )
                    .on_key_down(cx.listener(Self::on_decisions_search_key))
                    .child(ui::icon("search", 15.0, muted(0.6)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .text_color(if query.is_empty() { muted(0.45) } else { rgb(tokens::TEXT).into() })
                            .child(if query.is_empty() { "Search decisions…".to_owned() } else { query.to_owned() }),
                    )
                    .children((!query.is_empty()).then(|| {
                        div()
                            .id("decisions-search-clear")
                            .aria_label("Clear search")
                            .flex_none()
                            .size(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(hex_a(tokens::ACCENT, 0x20)))
                            .child(ui::icon("x", 14.0, muted(0.7)))
                            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                                app.decisions.query.clear();
                                app.decisions.limit = PAGE;
                                app.decisions_reload(cx);
                            }))
                    })),
            )
    }

    fn decisions_notice(&self, icon: &str, title: &str, body: &str, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .p(px(24.0))
            .child(ui::icon(icon, 26.0, muted(0.6)))
            .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(title.to_owned()))
            .child(div().max_w(px(380.0)).text_center().text_size(px(12.5)).text_color(muted(0.7)).child(body.to_owned()))
            .child(icon_action("decisions-retry", "refresh-cw", "Retry loading decisions").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                app.decisions_reload(cx);
                app.decisions_flush(cx);
            })))
    }

    fn decisions_body(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let d = &self.decisions;
        let items: Vec<_> = d.items.iter().collect();
        let left: Div = match (&d.engram, &d.load) {
            (Err(reason), _) => self.decisions_notice("triangle-alert", "Engram is not configured", reason, cx),
            (Ok(engram), Load::Unavailable(_)) => self.decisions_notice(
                "plug",
                "Decisions need Engram",
                &unavailable_copy(&engram.address(), d.queued),
                cx,
            ),
            (_, Load::Unavailable(reason)) => self.decisions_notice("plug", "Decisions need Engram", reason, cx),
            (_, Load::Failed(reason)) => self.decisions_notice("triangle-alert", "Could not load decisions", reason, cx),
            _ => self.decisions_list(&items, cx),
        };
        let has_selection = d.selected.is_some_and(|id| d.items.iter().any(|m| m.id == id));
        let right: Stateful<Div> = if d.form.open {
            self.decisions_form(cx)
        } else {
            self.decisions_detail(&items, narrow, cx)
        };
        if narrow {
            if d.form.open || (d.show_detail && has_selection) {
                right.flex_1().into_any_element()
            } else {
                left.flex_1().into_any_element()
            }
        } else {
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(8.0))
                .child(left.w(px(self.settings.density(crate::Area::Decisions).pick(260.,330.,380.))).flex_none())
                .child(right.flex_1().min_w_0())
                .into_any_element()
        }
    }

    fn decisions_list(&self, items: &[&Memory], cx: &mut Context<Self>) -> Div {
        let d = &self.decisions;
        let rows: Vec<_> = items.iter().map(|m| self.decisions_row(m, cx)).collect();
        let query = d.query.text().trim();
        let empty: Option<(String, bool)> = if !rows.is_empty() {
            None
        } else if d.load == Load::Loading || d.load == Load::Idle {
            Some(("Loading decisions…".into(), false))
        } else if !query.is_empty() {
            Some((format!("No decisions match “{query}”."), true))
        } else {
            Some(("Save your audience, positioning or brand voice for future campaigns.".into(), false))
        };
        ui::panel()
            .flex()
            .flex_col()
            .min_h_0()
            .p(px(6.0))
            .child(
                div()
                    .id("decisions-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.0))
                    .overflow_y_scroll()
                    .children(rows)
                    .children(empty.map(|(text, clearable)| {
                        if !clearable && d.load == Load::Ready {
                            return ui::empty_state("decisions", "No decisions yet", &text);
                        }
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(8.0))
                            .p(px(10.0))
                            .text_size(px(12.5))
                            .text_color(muted(0.65))
                            .child(text)
                            .children(clearable.then(|| {
                                icon_action("decisions-clear", "x", "Clear search").on_click(cx.listener(
                                    |app, _: &ClickEvent, _, cx| {
                                        app.decisions.query.clear();
                                        app.decisions.limit = PAGE;
                                        app.decisions_reload(cx);
                                    },
                                ))
                            }))
                    }))
                    .children((d.has_more && query.is_empty()).then(|| {
                        button("decisions-more", "Load more", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                            app.decisions.limit += PAGE;
                            app.decisions_reload(cx);
                        }))
                    })),
            )
    }

    fn decisions_row(&self, m: &Memory, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = m.id;
        let d = &self.decisions;
        let active = d.selected == Some(id) && !d.form.open;
        let bg: Hsla = if active { rgb(tokens::ROW_ACTIVE).into() } else { gpui::transparent_black() };
        let border: Hsla = if active { hex_a(tokens::ACCENT, 0x66).into() } else { gpui::transparent_black() };
        let meta = when(m);
        div()
            .id(SharedString::from(format!("decision-{id}")))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(self.settings.density(crate::Area::Decisions).pick(3.,6.,9.)))
            .px(px(10.0))
            .py(px(self.settings.density(crate::Area::Decisions).gap()))
            .rounded(px(10.0))
            .border_1()
            .border_color(border)
            .bg(bg)
            .cursor_pointer()
            .hover(|s| s.bg(hex_a(tokens::ACCENT, 0x14)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(ui::icon("decisions", 15.0, rgb(tokens::ACCENT)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .text_color(rgb(tokens::TEXT))
                            .child(m.title.clone()),
                    ),
            )
            .child(div().truncate().text_size(px(11.0)).text_color(muted(0.5)).child(meta))
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.decisions.selected = Some(id);
                app.decisions.show_detail = true;
                app.decisions.form.open = false;
                cx.notify();
            }))
    }

    fn decisions_detail(&self, items: &[&Memory], narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let d = &self.decisions;
        let selected = d
            .selected
            .and_then(|id| d.items.iter().find(|m| m.id == id))
            .or_else(|| items.first().copied());
        let pane = ui::panel().id("decision-detail").flex().flex_col().min_h_0().gap(px(10.0)).p(px(14.0)).overflow_y_scroll();
        let Some(m) = selected else {
            return pane.items_center().justify_center().child(
                div().text_size(px(12.5)).text_color(muted(0.55)).child("Select a decision to read it."),
            );
        };
        let (lead, parts) = engram::sections(&m.content);
        let context = format!("{}\n{}", m.title, m.content);
        pane.children(narrow.then(|| {
            icon_action("decision-back", "chevron-left", "Back to list").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                app.decisions.show_detail = false;
                cx.notify();
            }))
        }))
        .child(div().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(m.title.clone()))
        .child(icon_action("memory-draft", "message-square-plus", "Add to chat draft")
            .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                app.append_chat_context(&context);
                app.go(Page::Chat, cx);
                window.focus(&app.input_focus, cx);
            })))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .text_size(px(11.5))
                .text_color(muted(0.6))
                .child(self.spaces.name().to_owned())
                .child(when(m))
                .children((m.id > 0).then(|| format!("revision {}", m.revisions))),
        )
        .children((!lead.is_empty()).then(|| div().text_size(px(13.0)).text_color(muted(0.9)).child(lead.clone())))
        .children(parts.into_iter().map(|(section, text)| {
            let hue = section_hue(section);
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(hue))
                        .child(section.label().to_uppercase()),
                )
                .child(div().text_size(px(13.0)).child(text))
        }))
        .children(m.content.trim().is_empty().then(|| div().text_color(muted(0.5)).child("This memory has no content.")))
    }

    fn decisions_form(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let d = &self.decisions;
        let f = &d.form;
        let status = f.status.clone();
        let saving = f.saving;
        ui::panel()
            .id("decision-form")
            .flex()
            .flex_col()
            .min_h_0()
            .gap(px(10.0))
            .p(px(14.0))
            .overflow_y_scroll()
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Record a decision"))
            .child(div().text_size(px(12.0)).text_color(muted(0.6)).child(
                "Saved in Engram for this workspace; if Engram is not running it waits in an outbox and is sent when it answers. Reuse a title to update it. Ctrl+Enter saves."
            ))
            .child(self.decisions_field(0, "Title", &f.title, "e.g. Audience for the launch", false, cx))
            .child(self.decisions_field(1, "Marketing context", &f.what, "Audience, tone, positioning or campaign goals", true, cx))
            .child(self.decisions_field(2, "Why (optional)", &f.why, "The reason, so it still makes sense later", true, cx))
            .children(status.map(|(tone, text)| {
                div().text_size(px(12.0)).text_color(rgb(tone_hue(tone))).child(text)
            }))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(button("decision-save", if saving { "Saving…" } else { "Save decision" }, true).opacity(if saving { 0.6 } else { 1.0 }).on_click(
                        cx.listener(|app, _: &ClickEvent, _, cx| app.decisions_save(cx)),
                    ))
                    .child(button("decision-cancel", "Cancel", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                        app.decisions.form = Form::default();
                        cx.notify();
                    }))),
            )
    }

    fn decisions_field(
        &self,
        index: usize,
        label: &str,
        value: &str,
        placeholder: &str,
        multiline: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let d = &self.decisions;
        let focus = match index {
            0 => d.title_focus.clone(),
            1 => d.what_focus.clone(),
            _ => d.why_focus.clone(),
        };
        let on_click_focus = focus.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(div().text_size(px(11.0)).text_color(muted(0.7)).child(label.to_owned()))
            .child(
                div()
                    .id(SharedString::from(format!("decision-field-{index}")))
                    .aria_label(label.to_owned())
                    .track_focus(&focus)
                    .flex()
                    .items_start()
                    .px(px(10.0))
                    .py(px(8.0))
                    .min_h(px(if multiline { 88.0 } else { 34.0 }))
                    .rounded_md()
                    .bg(rgb(tokens::SURFACE))
                    .border_1()
                    .border_color(hex_a(tokens::TEXT, 0x32))
                    .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                    .cursor(CursorStyle::IBeam)
                    .text_size(px(13.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, window, cx| window.focus(&on_click_focus, cx)),
                    )
                    .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                        app.on_decision_field_key(index, event, window, cx)
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .w_full()
                            .text_color(if value.is_empty() { muted(0.4) } else { rgb(tokens::TEXT).into() })
                            .child(if value.is_empty() { placeholder.to_owned() } else { value.to_owned() }),
                    ),
            )
    }
}

impl PusherApp {
    pub(crate) fn decisions_page_opened(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Decisions {
            self.decisions_enter(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unavailable_state_names_engram_its_address_and_the_outbox() {
        let none = unavailable_copy("127.0.0.1:7437", 0);
        assert!(none.contains("127.0.0.1:7437") && none.contains("engram run -d") && none.contains("Retry"));
        assert!(unavailable_copy("127.0.0.1:7437", 2).contains("2 decision(s)"));
        assert!(!none.contains("Saved locally"));
    }

    fn memory(id: i64, kind: &str) -> Memory {
        Memory {
            id,
            kind: kind.into(),
            title: format!("t{id}"),
            content: String::new(),
            topic_key: None,
            created_at: "2026-12-16T10:00:00Z".into(),
            updated_at: String::new(),
            revisions: 1,
        }
    }

    #[test]
    fn pending_workspace_decisions_survive_reopening_offline() {
        let dir = std::env::temp_dir().join(engram::new_operation_id());
        let client = crate::client::DaemonClient::for_data_dir(dir.clone());
        let other = client.for_workspace(2, dir.join("other"));
        for (space, what) in [(&client, "Sports"), (&other, "Music")] {
            let outbox = Outbox::new(space.local_dir().join("marketing-outbox.jsonl"));
            outbox.push(&Decision::new(&engram::new_operation_id(), "Audience", what, "").unwrap()).unwrap();
        }
        for (space, what) in [(&other, "Music"), (&client, "Sports")] {
            let outbox = Outbox::new(space.local_dir().join("marketing-outbox.jsonl"));
            let notes = pending_decisions(&outbox, "audience");
            assert_eq!(notes.len(), 1);
            assert!(notes[0].content.contains(what));
            assert!(pending_decisions(&outbox, "missing").is_empty());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn when_prefers_updated_and_trims_to_the_minute() {
        let mut m = memory(1, "decision");
        assert_eq!(when(&m), "2026-12-16 10:00");
        m.updated_at = "2026-12-17T08:30:59.123Z".into();
        assert_eq!(when(&m), "2026-12-17 08:30");
        m.updated_at = "soon".into();
        assert_eq!(when(&m), "soon");
    }

    #[test]
    fn single_line_fields_flatten_pastes_and_respect_the_limit() {
        let mut title = String::new();
        push_line(&mut title, "a\r\nb\tc\u{7}d", 10);
        assert_eq!(title, "a  b cd");
        push_line(&mut title, "éééééééééé", 10);
        assert_eq!(title.chars().count(), 10);
    }

}
