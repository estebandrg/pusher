//! The Flow page (templates, variants, media) and the Models page (which CLI
//! and model does each job, and what it has used). Everything the daemon owns
//! is asked for through its socket on the background executor.

use crate::chat_search;
use crate::decisions::{button, type_chip};
use crate::flow_model::*;
use crate::tokens::{self, hex_a, muted};
use crate::{Frame, Page, PusherApp, ui};
use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, Div, FocusHandle, FontWeight, KeyDownEvent, MouseButton,
    SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const STALE: Duration = Duration::from_secs(20);
const SHORT: Duration = Duration::from_secs(5);
const LONG: Duration = Duration::from_secs(30);
const NAME_MAX: usize = 120;
const NOTES_MAX: usize = 4_000;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Templates,
    Variants,
    Media,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Name,
    Notes,
    Model(usize),
}

#[derive(Clone, PartialEq)]
enum Load {
    Idle,
    Loading,
    Ready,
    Offline,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Info,
    Good,
    Bad,
}

pub(crate) struct Studio {
    tab: Tab,
    load: Load,
    loaded_at: Option<Instant>,
    templates: Vec<TemplateView>,
    variants: Vec<VariantView>,
    roles: Vec<(String, String)>,
    providers: Vec<ProviderView>,
    assignments: Vec<AssignmentView>,
    usage: Vec<UsageView>,
    usage_days: i64,
    selected: Option<i64>,
    form_open: bool,
    name: String,
    notes: String,
    picked: Vec<String>,
    form_status: Option<(Tone, String)>,
    count: u64,
    message: Option<(Tone, String)>,
    model_text: Vec<String>,
    model_dirty: Vec<bool>,
    model_provider: Vec<String>,
    model_status: Vec<Option<(Tone, String)>>,
    suggestions: HashMap<String, Vec<String>>,
    name_focus: FocusHandle,
    notes_focus: FocusHandle,
    model_focus: Vec<FocusHandle>,
}

impl Studio {
    pub(crate) fn new(cx: &mut Context<PusherApp>) -> Self {
        Self {
            tab: match std::env::var("PUSHER_FLOW_TAB").ok().as_deref() {
                Some("media") => Tab::Media,
                Some("variants") => Tab::Variants,
                _ => Tab::Templates,
            },
            load: Load::Idle,
            loaded_at: None,
            templates: vec![],
            variants: vec![],
            roles: vec![],
            providers: vec![],
            assignments: vec![],
            usage: vec![],
            usage_days: 30,
            selected: None,
            form_open: false,
            name: String::new(),
            notes: String::new(),
            picked: vec![],
            form_status: None,
            count: 3,
            message: None,
            model_text: vec![String::new(); 3],
            model_dirty: vec![false; 3],
            model_provider: vec!["claude".into(); 3],
            model_status: vec![None, None, None],
            suggestions: HashMap::new(),
            name_focus: cx.focus_handle().tab_stop(true),
            notes_focus: cx.focus_handle().tab_stop(true),
            model_focus: (0..3).map(|_| cx.focus_handle().tab_stop(true)).collect(),
        }
    }

    fn assigned(&self, role: &str) -> bool {
        self.assignments.iter().any(|a| a.role == role)
    }

    fn selected_template(&self) -> Option<&TemplateView> {
        self.selected.and_then(|id| self.templates.iter().find(|t| t.id == id)).or_else(|| self.templates.first())
    }
}

fn tone_hue(t: Tone) -> u32 {
    match t {
        Tone::Info => tokens::SKY_BLUE,
        Tone::Good => tokens::MINT,
        Tone::Bad => tokens::ACCENT_STRONG,
    }
}

// ---------------------------------------------------------------- actions --

impl PusherApp {
    /// Test hook: PUSHER_FLOW_SWITCH=media|variants|templates switches the Flow
    /// tab a few seconds after start, as a click would, to exercise the redraw.
    pub(crate) fn studio_demo_switch(cx: &mut Context<Self>) {
        let Some(target) = std::env::var("PUSHER_FLOW_SWITCH").ok() else { return };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |app, cx| {
                app.studio.tab = match target.as_str() {
                    "media" => Tab::Media,
                    "variants" => Tab::Variants,
                    _ => Tab::Templates,
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn studio_page_opened(&mut self, page: Page, cx: &mut Context<Self>) {
        if matches!(page, Page::Studio | Page::Models) {
            let s = &self.studio;
            if matches!(s.load, Load::Idle | Load::Offline | Load::Failed(_)) || s.loaded_at.is_none_or(|t| t.elapsed() > STALE) {
                self.studio_reload(cx);
            }
        }
    }

    fn studio_reload(&mut self, cx: &mut Context<Self>) {
        self.studio.load = Load::Loading;
        let client = self.client.clone();
        let days = self.studio.usage_days;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let since = crate::studio::now_secs() - days * 86_400;
                    let models = client.call("models.get", &json!({}), SHORT)?;
                    let templates = client.call("template.list", &json!({}), SHORT)?;
                    let variants = client.call("variants.list", &json!({}), SHORT)?;
                    let usage = client.call("usage.summary", &json!({ "since": since }), SHORT)?;
                    Ok::<_, String>((models, templates, variants, usage))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let s = &mut app.studio;
                match result {
                    Ok((models, templates, variants, usage)) => {
                        s.roles = parse_roles(&models);
                        s.providers = parse_providers(&models);
                        s.assignments = parse_assignments(&models);
                        s.templates = parse_templates(&templates);
                        s.variants = parse_variants(&variants);
                        s.usage = parse_usage(&usage);
                        for (i, (role, _)) in s.roles.iter().enumerate().take(3) {
                            if let (Some(a), false) = (s.assignments.iter().find(|a| &a.role == role), s.model_dirty[i]) {
                                s.model_text[i] = a.model.clone();
                                s.model_provider[i] = a.provider.clone();
                            }
                        }
                        s.load = Load::Ready;
                        s.loaded_at = Some(Instant::now());
                    }
                    Err(e) if e.starts_with("connect") => s.load = Load::Offline,
                    Err(e) => s.load = Load::Failed(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Follow a daemon AI job until it ends, then reload and say how it went.
    fn studio_follow(&mut self, job: i64, what: &'static str, model_slot: Option<usize>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let mut outcome = Err("It did not finish in 10 minutes.".to_string());
            for _ in 0..400 {
                let c = client.clone();
                let reply = cx.background_executor().spawn(async move { c.call("ai.job", &json!({ "id": job }), SHORT) }).await;
                match reply {
                    Ok(j) if j["state"] == "done" => {
                        outcome = Ok(());
                        break;
                    }
                    Ok(j) if j["state"] == "failed" => {
                        outcome = Err(j["error"].as_str().unwrap_or("It failed.").to_owned());
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        outcome = Err(e);
                        break;
                    }
                }
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
            let _ = this.update(cx, |app, cx| {
                let tone = if outcome.is_ok() { Tone::Good } else { Tone::Bad };
                let text = match &outcome {
                    Ok(()) => format!("{what}: done."),
                    Err(e) => format!("{what} failed: {e}"),
                };
                match model_slot {
                    Some(i) => app.studio.model_status[i] = Some((tone, text)),
                    None => app.studio.message = Some((tone, text)),
                }
                app.studio_reload(cx);
            });
        })
        .detach();
    }

    fn studio_command(&mut self, name: &'static str, body: Value, what: &'static str, model_slot: Option<usize>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call(name, &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| match reply {
                Ok(v) => match v["job"].as_i64() {
                    Some(job) => app.studio_follow(job, what, model_slot, cx),
                    None => {
                        app.studio.message = Some((Tone::Good, format!("{what}: done.")));
                        app.studio_reload(cx);
                    }
                },
                Err(e) => {
                    match model_slot {
                        Some(i) => app.studio.model_status[i] = Some((Tone::Bad, e)),
                        None => app.studio.message = Some((Tone::Bad, format!("{what} failed: {e}"))),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        self.studio.message = Some((Tone::Info, format!("{what}…")));
        cx.notify();
    }

    fn studio_create_template(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.studio;
        if s.name.trim().is_empty() {
            s.form_status = Some((Tone::Bad, "Give the template a name.".into()));
            cx.notify();
            return;
        }
        let body = json!({ "name": s.name.trim(), "notes": s.notes.trim(), "media": s.picked });
        let client = self.client.clone();
        s.form_status = Some((Tone::Info, "Creating…".into()));
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("template.create", &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(v) => {
                        let s = &mut app.studio;
                        s.selected = v["id"].as_i64();
                        s.form_open = false;
                        s.name.clear();
                        s.notes.clear();
                        s.picked.clear();
                        s.form_status = None;
                        s.tab = Tab::Templates;
                        app.studio_reload(cx);
                    }
                    Err(e) => app.studio.form_status = Some((Tone::Bad, e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn studio_suggest(&mut self, provider: String, cx: &mut Context<Self>) {
        if self.studio.suggestions.contains_key(&provider) {
            return;
        }
        let client = self.client.clone();
        let p = provider.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("models.suggest", &json!({ "provider": p }), LONG) }).await;
            let _ = this.update(cx, |app, cx| {
                let list: Vec<String> = reply.ok().and_then(|v| v["models"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())).unwrap_or_default();
                app.studio.suggestions.insert(provider, list);
                cx.notify();
            });
        })
        .detach();
    }

    fn on_studio_key(&mut self, field: Field, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = key.modifiers.control || key.modifiers.platform;
        if key.modifiers.alt || key.key == "tab" {
            return;
        }
        let multiline = field == Field::Notes;
        let max = match field {
            Field::Name => NAME_MAX,
            Field::Notes => NOTES_MAX,
            Field::Model(_) => 100,
        };
        let paste = if key.key == "v" && command { cx.read_from_clipboard().and_then(|i| i.text()) } else { None };
        if command && paste.is_none() {
            return;
        }
        let target: &mut String = match field {
            Field::Name => &mut self.studio.name,
            Field::Notes => &mut self.studio.notes,
            Field::Model(i) => {
                self.studio.model_dirty[i] = true;
                &mut self.studio.model_text[i]
            }
        };
        let push = |t: &mut String, text: &str| {
            if multiline {
                chat_search::insert_draft(t, text);
            } else {
                let room = max.saturating_sub(t.chars().count());
                t.extend(text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control()).take(room));
            }
        };
        match (key.key.as_str(), paste) {
            (_, Some(text)) => push(target, &text),
            ("enter", _) if multiline => push(target, "\n"),
            ("enter", _) => {}
            ("backspace", _) => {
                target.pop();
            }
            ("space", _) => push(target, " "),
            ("escape", _) => return, // never discard typed text on a stray Escape
            (_, _) => match key.key_char.as_deref() {
                Some(text) => push(target, text),
                None => return,
            },
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ------------------------------------------------------------------ views --

fn pill(label: &str, hue: u32) -> Div {
    div().flex_none().px(px(8.0)).py(px(2.0)).rounded_full().bg(hex_a(hue, 0x26)).text_size(px(11.0)).text_color(rgb(hue)).child(label.to_owned())
}

fn chip_button(id: SharedString, label: String, active: bool, hue: u32) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .rounded_full()
        .border_1()
        .border_color(if active { hex_a(hue, 0x99) } else { hex_a(tokens::TEXT, 0x22) })
        .bg(if active { hex_a(hue, 0x26) } else { hex_a(tokens::TEXT, 0x00) })
        .text_size(px(12.0))
        .text_color(if active { rgb(hue) } else { muted(0.8) })
        .cursor_pointer()
        .focus(|s| s.border_color(rgb(tokens::ACCENT)))
        .hover(move |s| s.bg(hex_a(hue, 0x1c)))
        .child(label)
}

fn section(title: &str, body: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(div().text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::ACCENT)).child(title.to_uppercase()))
        .child(div().text_size(px(13.0)).child(body))
}

fn note(tone: Tone, text: &str) -> Div {
    div().text_size(px(12.0)).text_color(rgb(tone_hue(tone))).child(text.to_owned())
}

impl PusherApp {
    fn studio_notice(&self, title: &str, body: &str, cx: &mut Context<Self>) -> AnyElement {
        let offline = self.studio.load == Load::Offline;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .p(px(24.0))
            .child(ui::icon("plug", 26.0, muted(0.6)))
            .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(title.to_owned()))
            .child(div().max_w(px(380.0)).text_center().text_size(px(12.5)).text_color(muted(0.7)).child(body.to_owned()))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .children(offline.then(|| {
                        button("studio-start-daemon", "Start pusherd", true).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.start_daemon(cx)))
                    }))
                    .child(button("studio-retry", "Retry", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.studio_reload(cx)))),
            )
            .into_any_element()
    }

    fn studio_gate(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match &self.studio.load {
            Load::Offline => Some(self.studio_notice("pusherd is not running", "Templates, variants and models live in the daemon. Start it to continue.", cx)),
            Load::Failed(e) => Some(self.studio_notice("Could not load", e, cx)),
            Load::Idle | Load::Loading if self.studio.loaded_at.is_none() => {
                Some(div().flex().flex_1().items_center().justify_center().text_size(px(12.5)).text_color(muted(0.6)).child("Loading…").into_any_element())
            }
            _ => None,
        }
    }

    fn studio_field(&self, field: Field, id: SharedString, label: &str, value: &str, placeholder: &str, tall: bool, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let focus = match field {
            Field::Name => s.name_focus.clone(),
            Field::Notes => s.notes_focus.clone(),
            Field::Model(i) => s.model_focus[i].clone(),
        };
        let on_focus = focus.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children((!label.is_empty()).then(|| div().text_size(px(11.0)).text_color(muted(0.7)).child(label.to_owned())))
            .child(
                div()
                    .id(id)
                    .aria_label(label.to_owned())
                    .track_focus(&focus)
                    .flex()
                    .items_start()
                    .px(px(10.0))
                    .py(px(7.0))
                    .min_h(px(if tall { 84.0 } else { 32.0 }))
                    .rounded_md()
                    .bg(rgb(tokens::FIELD))
                    .border_1()
                    .border_color(rgb(tokens::PANEL_BORDER))
                    .focus(|st| st.border_color(rgb(tokens::ACCENT)))
                    .cursor(CursorStyle::IBeam)
                    .text_size(px(13.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, window, cx| window.focus(&on_focus, cx)))
                    .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| app.on_studio_key(field, e, window, cx)))
                    .child(div().min_w_0().w_full().text_color(if value.is_empty() { muted(0.4) } else { rgb(tokens::TEXT) }).child(if value.is_empty() { placeholder.to_owned() } else { value.to_owned() })),
            )
    }

    pub(crate) fn studio_view(&self, _frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let tab = |id: &'static str, label: &str, t: Tab, cx: &mut Context<Self>| {
            chip_button(id.into(), label.to_owned(), s.tab == t, tokens::ACCENT).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.tab = t;
                cx.notify();
            }))
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .child(ui::icon("flow", 20.0, rgb(tokens::ACCENT)))
            .child(div().flex_none().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Flow"))
            .child(tab("flow-tab-templates", &format!("Templates {}", s.templates.len()), Tab::Templates, cx))
            .child(tab("flow-tab-variants", &format!("Variants {}", s.variants.len()), Tab::Variants, cx))
            .child(tab("flow-tab-media", &format!("Media {}", self.media.entries().len()), Tab::Media, cx))
            .child(div().flex_1())
            .child(button("flow-new", if s.form_open { "Close form" } else { "New template" }, true).on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                app.studio.form_open = !app.studio.form_open;
                app.studio.tab = Tab::Templates;
                if app.studio.form_open {
                    let f = app.studio.name_focus.clone();
                    window.focus(&f, cx);
                    app.refresh_media(cx);
                }
                cx.notify();
            })));
        let body = self.studio_gate(cx).unwrap_or_else(|| match s.tab {
            Tab::Templates => self.studio_templates(narrow, cx),
            Tab::Variants => self.studio_variants(cx),
            Tab::Media => self.studio_media(cx),
        });
        div()
            .id("flow-page")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(px(12.0))
            .gap(px(8.0))
            .child(header)
            .children(s.message.clone().map(|(t, m)| note(t, &m)))
            .child(body)
            .into_any_element()
    }

    fn studio_templates(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let rows: Vec<_> = s.templates.iter().map(|t| {
            let id = t.id;
            let active = s.selected_template().is_some_and(|x| x.id == id) && !s.form_open;
            let (label, hue) = template_chip(&t.status);
            div()
                .id(SharedString::from(format!("template-{id}")))
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(3.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded_md()
                .border_1()
                .border_color(if active { hex_a(tokens::ACCENT, 0x66) } else { hex_a(tokens::TEXT, 0x00) })
                .bg(if active { rgb(tokens::ROW_ACTIVE) } else { hex_a(tokens::TEXT, 0x00) })
                .cursor_pointer()
                .hover(|st| st.bg(hex_a(tokens::TEXT, 0x0d)))
                .child(div().flex().items_center().gap(px(6.0)).child(pill(label, hue)).child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).child(t.name.clone())))
                .child(div().text_size(px(11.0)).text_color(muted(0.5)).child(format!("{} media · {} variants", t.media.len(), s.variants.iter().filter(|v| v.template_id == id && v.status != "discarded").count())))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio.selected = Some(id);
                    app.studio.form_open = false;
                    cx.notify();
                }))
        }).collect();
        let list = ui::panel().flex().flex_col().min_h_0().p(px(6.0)).child(
            div().id("template-list").flex().flex_col().flex_1().min_h_0().gap(px(2.0)).overflow_y_scroll().children(rows).children(s.templates.is_empty().then(|| {
                div().p(px(10.0)).text_size(px(12.5)).text_color(muted(0.65)).child("No templates yet. A template captures the style and rules new videos should follow.")
            })),
        );
        let right = if s.form_open { self.studio_form(cx) } else { self.studio_detail(cx) };
        if narrow {
            if s.form_open || s.selected.is_some() { right.into_any_element() } else { list.flex_1().into_any_element() }
        } else {
            div().flex().flex_1().min_h_0().gap(px(8.0)).child(list.w(px(280.0)).flex_none()).child(right.flex_1().min_w_0()).into_any_element()
        }
    }

    fn studio_form(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = &self.studio;
        let media: Vec<_> = self.media.entries().iter().map(|p| {
            let path = p.to_string_lossy().into_owned();
            let on = s.picked.contains(&path);
            let name = base_name(&path).to_owned();
            let toggle = path.clone();
            chip_button(SharedString::from(format!("pick-{path}")), format!("{}{name}", if on { "✓ " } else { "" }), on, tokens::MINT).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                let picked = &mut app.studio.picked;
                match picked.iter().position(|x| x == &toggle) {
                    Some(i) => {
                        picked.remove(i);
                    }
                    None => picked.push(toggle.clone()),
                }
                cx.notify();
            }))
        }).collect();
        ui::panel()
            .id("template-form")
            .flex()
            .flex_col()
            .min_h_0()
            .gap(px(10.0))
            .p(px(14.0))
            .overflow_y_scroll()
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("New template"))
            .child(div().text_size(px(12.0)).text_color(muted(0.6)).child("A model reads the name, notes and file names, and writes down the style, structure and rules. It cannot open the files themselves."))
            .child(self.studio_field(Field::Name, "tpl-name".into(), "Name", &s.name, "e.g. Night walk reel", false, cx))
            .child(self.studio_field(Field::Notes, "tpl-notes".into(), "Notes: style, pace, what to keep", &s.notes, "Fast cuts, neon mood, no voice-over, 15 seconds…", true, cx))
            .child(div().text_size(px(11.0)).text_color(muted(0.7)).child(format!("Reference media from your library ({} selected)", s.picked.len())))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(media))
            .children(self.media.entries().is_empty().then(|| div().text_size(px(12.0)).text_color(muted(0.6)).child("The media library is empty. Import files from the folder icon first.")))
            .children(s.form_status.clone().map(|(t, m)| note(t, &m)))
            .child(div().flex().gap(px(8.0))
                .child(button("tpl-create", "Create template", true).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.studio_create_template(cx))))
                .child(button("tpl-cancel", "Cancel", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                    app.studio.form_open = false;
                    cx.notify();
                }))))
    }

    fn studio_strip(&self, t: &TemplateView) -> Div {
        let at = stage(t, &self.studio.variants);
        div().flex().flex_wrap().items_center().gap(px(6.0)).children(STAGES.iter().enumerate().map(|(i, name)| {
            let live = i < LIVE_STAGES;
            let reached = live && i <= at;
            let hue = if reached { tokens::MINT } else if live { tokens::TEXT } else { tokens::LABEL };
            div().flex().items_center().gap(px(4.0))
                .child(div().px(px(9.0)).py(px(3.0)).rounded_full().border_1().border_color(hex_a(hue, if reached { 0x99 } else { 0x33 })).bg(hex_a(hue, if reached { 0x22 } else { 0x00 }))
                    .text_size(px(11.5)).text_color(rgb(hue)).child(if live { (*name).to_owned() } else { format!("{name} · next") }))
                .children((i + 1 < STAGES.len()).then(|| div().text_color(muted(0.35)).child("›")))
        }))
    }

    fn studio_detail(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = &self.studio;
        let pane = ui::panel().id("template-detail").flex().flex_col().min_h_0().gap(px(10.0)).p(px(14.0)).overflow_y_scroll();
        let Some(t) = s.selected_template() else {
            return pane.items_center().justify_center().child(div().text_size(px(12.5)).text_color(muted(0.55)).child("Create a template to start the flow."));
        };
        let id = t.id;
        let (label, hue) = template_chip(&t.status);
        let analyse_why = analyse_blocker(self.daemon_online, s.assigned("template_analyst"), &t.status);
        let variants_why = variants_blocker(self.daemon_online, s.assigned("variant_writer"), t.analysis.is_some());
        let count = s.count;
        let own: Vec<&VariantView> = s.variants.iter().filter(|v| v.template_id == id && v.status != "discarded").collect();
        pane
            .child(div().flex().items_center().gap(px(8.0)).child(div().flex_1().min_w_0().text_size(px(17.0)).font_weight(FontWeight::SEMIBOLD).child(t.name.clone())).child(pill(label, hue)))
            .child(self.studio_strip(t))
            .children((!t.notes.trim().is_empty()).then(|| section("Notes", t.notes.clone())))
            .children((!t.media.is_empty()).then(|| section("Reference media", t.media.iter().map(|m| format!("• {}", base_name(m))).collect::<Vec<_>>().join("\n"))))
            .children(t.error.clone().map(|e| note(Tone::Bad, &format!("Last attempt failed: {e}"))))
            .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(button("tpl-analyse", if t.analysis.is_some() { "Analyse again" } else { "Analyse" }, true).opacity(if analyse_why.is_some() { 0.5 } else { 1.0 })
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if analyse_blocker(app.daemon_online, app.studio.assigned("template_analyst"), app.studio.selected_template().map_or("", |t| t.status.as_str())).is_none() {
                            app.studio_command("template.analyze", json!({ "id": id }), "Analysis", None, cx);
                        }
                    })))
                .children(analyse_why.map(|w| div().text_size(px(12.0)).text_color(muted(0.6)).child(w))))
            .children(t.analysis.as_ref().map(|a| div().flex().flex_col().gap(px(10.0)).children(analysis_sections(a).into_iter().map(|(title, body)| section(title, body)))))
            .children(t.analysis.is_some().then(|| {
                div().flex().flex_col().gap(px(8.0))
                    .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(format!("Variants ({})", own.len())))
                    .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                        .child(button("count-less", "−", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.count = app.studio.count.saturating_sub(1).max(1); cx.notify(); })))
                        .child(div().text_size(px(13.0)).child(format!("{count}")))
                        .child(button("count-more", "+", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.count = (app.studio.count + 1).min(10); cx.notify(); })))
                        .child(button("tpl-generate", "Generate variants", true).opacity(if variants_why.is_some() { 0.5 } else { 1.0 })
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                let n = app.studio.count;
                                if variants_blocker(app.daemon_online, app.studio.assigned("variant_writer"), true).is_none() {
                                    app.studio_command("variants.generate", json!({ "template_id": id, "count": n }), "Variant generation", None, cx);
                                }
                            })))
                        .children(variants_why.map(|w| div().text_size(px(12.0)).text_color(muted(0.6)).child(w))))
                    .children(own.iter().map(|v| self.studio_variant_card(v, cx)))
            }))
    }

    fn studio_variant_card(&self, v: &VariantView, cx: &mut Context<Self>) -> Div {
        let id = v.id;
        let hue = match v.status.as_str() {
            "approved" => tokens::MINT,
            "discarded" => tokens::LABEL,
            _ => tokens::LILAC,
        };
        let act = |key: &'static str, label: &'static str, status: &'static str, primary: bool, cx: &mut Context<Self>| {
            button(SharedString::from(format!("{key}-{id}")), label, primary).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio_command("variant.set_status", json!({ "id": id, "status": status }), "Update", None, cx);
            }))
        };
        div().flex().flex_col().gap(px(5.0)).p(px(10.0)).rounded_md().border_1().border_color(hex_a(tokens::TEXT, 0x1c)).bg(rgb(tokens::FIELD))
            .child(div().flex().items_center().gap(px(6.0)).child(pill(&v.status, hue)).child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child(v.title.clone())))
            .children((!v.hook.is_empty()).then(|| div().text_size(px(12.5)).text_color(muted(0.9)).child(format!("Hook: {}", v.hook))))
            .children((!v.beats.is_empty()).then(|| div().text_size(px(12.0)).text_color(muted(0.75)).child(v.beats.iter().enumerate().map(|(i, b)| format!("{}. {b}", i + 1)).collect::<Vec<_>>().join("\n"))))
            .children((!v.media.is_empty()).then(|| div().text_size(px(11.5)).text_color(muted(0.55)).child(format!("Media: {}", v.media.iter().map(|m| base_name(m)).collect::<Vec<_>>().join(", ")))))
            .child(div().flex().gap(px(6.0))
                .child(act("approve", "Approve", "approved", true, cx))
                .child(act("discard", "Discard", "discarded", false, cx)))
    }

    fn studio_variants(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let groups: Vec<_> = s.templates.iter().filter_map(|t| {
            let own: Vec<&VariantView> = s.variants.iter().filter(|v| v.template_id == t.id).collect();
            (!own.is_empty()).then(|| {
                div().flex().flex_col().gap(px(6.0))
                    .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::ACCENT)).child(t.name.clone()))
                    .children(own.iter().map(|v| self.studio_variant_card(v, cx)))
            })
        }).collect();
        ui::panel().id("variants-pane").flex().flex_col().flex_1().min_h_0().gap(px(12.0)).p(px(12.0)).overflow_y_scroll()
            .children(groups.is_empty().then(|| div().text_size(px(12.5)).text_color(muted(0.65)).child("No variants yet. Analyse a template, then generate variants from its page. Scheduling and publishing come next.")))
            .children(groups)
            .into_any_element()
    }

    fn studio_media(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<_> = self.media.entries().iter().map(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let kind = crate::drawer::kind_of(p);
            div().flex().items_center().gap(px(8.0)).px(px(10.0)).py(px(6.0)).rounded_md().bg(rgb(tokens::FIELD))
                .child(ui::icon(kind.0, 16.0, rgb(kind.1)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).child(name))
        }).collect();
        ui::panel().id("media-pane").flex().flex_col().flex_1().min_h_0().gap(px(6.0)).p(px(12.0)).overflow_y_scroll()
            .child(div().flex().items_center().gap(px(8.0))
                .child(div().flex_1().text_size(px(12.0)).text_color(muted(0.65)).child("Your uploaded images, videos and sounds. Templates and variants draw from these."))
                .child(button("flow-open-library", "Open library", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                    if !app.media.open { app.toggle_media(cx); }
                }))))
            .children(rows.is_empty().then(|| div().text_size(px(12.5)).text_color(muted(0.65)).child("No media yet. Import files from the library.")))
            .children(rows)
            .into_any_element()
    }

    // ------------------------------------------------------------ models --

    pub(crate) fn models_view(&self, _frame: &Frame, _narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let header = div().flex().flex_none().items_center().gap(px(8.0))
            .child(ui::icon("cpu", 20.0, rgb(tokens::ACCENT)))
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Models"))
            .child(div().text_size(px(12.0)).text_color(muted(0.6)).child("Each job runs through your own claude or opencode CLI"))
            .child(div().flex_1())
            .child(button("models-reload", "Reload", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.studio_reload(cx))));
        let body = self.studio_gate(cx).unwrap_or_else(|| {
            let rows: Vec<_> = s.roles.iter().enumerate().take(3).map(|(i, (role, label))| self.models_row(i, role, label, cx)).collect();
            div().id("models-body").flex().flex_col().flex_1().min_h_0().gap(px(12.0)).overflow_y_scroll()
                .children(rows)
                .child(self.models_usage(cx))
                .into_any_element()
        });
        div().id("models-page").flex().flex_col().flex_1().min_h_0().min_w_0().p(px(12.0)).gap(px(8.0)).child(header).child(body).into_any_element()
    }

    fn models_row(&self, i: usize, role: &str, label: &str, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let provider = s.model_provider[i].clone();
        let saved = s.assignments.iter().find(|a| a.role == role);
        let installed = |p: &str| s.providers.iter().find(|x| x.name == p).is_none_or(|x| x.installed);
        let chips: Vec<_> = s.providers.iter().map(|p| {
            let name = p.name.clone();
            let pick = name.clone();
            chip_button(SharedString::from(format!("prov-{i}-{name}")), format!("{name}{}", if p.installed { "" } else { " · not installed" }), provider == name, tokens::SKY_BLUE)
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio.model_provider[i] = pick.clone();
                    app.studio.model_dirty[i] = true;
                    app.studio_suggest(pick.clone(), cx);
                    cx.notify();
                }))
        }).collect();
        let list = s.suggestions.get(&provider).cloned().unwrap_or_else(|| if provider == "claude" { vec!["haiku".into(), "sonnet".into(), "opus".into()] } else { vec![] });
        let hints: Vec<_> = filter_suggestions(&list, &s.model_text[i], 8).into_iter().map(|m| {
            let m = m.to_owned();
            let pick = m.clone();
            chip_button(SharedString::from(format!("sug-{i}-{m}")), m.clone(), s.model_text[i] == m, tokens::LILAC).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.model_text[i] = pick.clone();
                app.studio.model_dirty[i] = true;
                cx.notify();
            }))
        }).collect();
        let (text, p2) = (s.model_text[i].clone(), provider.clone());
        let unchanged = saved.is_some_and(|a| a.model == text && a.provider == provider);
        let role_id = role.to_owned();
        let role_id2 = role.to_owned();
        let text2 = text.clone();
        ui::panel().flex().flex_col().gap(px(8.0)).p(px(12.0))
            .child(div().flex().items_center().gap(px(8.0))
                .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child(label.to_owned()))
                .child(match saved {
                    Some(a) => pill(&format!("{} · {}", a.provider, a.model), tokens::MINT),
                    None => pill("not assigned", tokens::PEACH),
                }))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(chips))
            .child(self.studio_field(Field::Model(i), SharedString::from(format!("model-{i}")), "Model", &text, if provider == "claude" { "haiku, sonnet, opus or a full model id" } else { "provider/model, e.g. opencode/deepseek-v4.1-flash-free" }, false, cx))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(hints).children((provider != "claude" && !s.suggestions.contains_key(&provider)).then(|| {
                button(SharedString::from(format!("sug-load-{i}")), "Load model list", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.studio_suggest(p2.clone(), cx)))
            })))
            .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(button(SharedString::from(format!("model-save-{i}")), "Save", true).opacity(if text.trim().is_empty() || unchanged { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let model = app.studio.model_text[i].trim().to_owned();
                    if model.is_empty() { return; }
                    app.studio.model_dirty[i] = false;
                    let body = json!({ "role": role_id, "provider": app.studio.model_provider[i], "model": model });
                    app.studio_command("models.set", body, "Save", Some(i), cx);
                })))
                .child(button(SharedString::from(format!("model-test-{i}")), "Test connection", false).opacity(if text2.trim().is_empty() { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let model = app.studio.model_text[i].trim().to_owned();
                    if model.is_empty() { return; }
                    let body = json!({ "provider": app.studio.model_provider[i], "model": model });
                    let _ = &role_id2;
                    app.studio_command("models.test", body, "Connection test", Some(i), cx);
                })))
                .children(provider_missing(&provider, installed(&provider)).map(|w| note(Tone::Bad, w)))
                .children(s.model_status[i].clone().map(|(t, m)| note(t, &m))))
    }

    fn models_usage(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let period = |id: &'static str, label: &'static str, days: i64, cx: &mut Context<Self>| {
            chip_button(id.into(), label.to_owned(), s.usage_days == days, tokens::ACCENT).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.usage_days = days;
                app.studio_reload(cx);
            }))
        };
        let rows: Vec<_> = s.usage.iter().map(|u| {
            div().flex().flex_col().gap(px(2.0)).px(px(10.0)).py(px(7.0)).rounded_md().bg(rgb(tokens::FIELD))
                .child(div().flex().items_center().gap(px(6.0)).child(type_chip(&u.provider)).child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).child(format!("{} · {}", u.model, role_label(&u.role)))))
                .child(div().text_size(px(11.5)).text_color(muted(0.7)).child(format!(
                    "{} calls{} · in {} · out {} · cache {} · cost {} · {}",
                    u.calls,
                    if u.failures > 0 { format!(" ({} failed)", u.failures) } else { String::new() },
                    fmt_tokens(u.input), fmt_tokens(u.output), fmt_tokens(u.cache), fmt_cost(u.cost_usd), fmt_duration(u.duration_ms))))
        }).collect();
        ui::panel().flex().flex_col().gap(px(8.0)).p(px(12.0))
            .child(div().flex().items_center().gap(px(8.0)).child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child("Usage")).child(period("usage-7", "7 days", 7, cx)).child(period("usage-30", "30 days", 30, cx)))
            .children(rows.is_empty().then(|| div().text_size(px(12.5)).text_color(muted(0.65)).child("No model calls in this period.")))
            .children(rows)
            .child(div().text_size(px(11.5)).text_color(muted(0.55)).child("Costs are what each CLI reports; on a subscription they are an estimate, not a bill. Remaining quota is not shown because the CLIs do not report it."))
            .into_any_element()
    }
}

fn role_label(role: &str) -> String {
    match role {
        "template_analyst" => "Template analyst".into(),
        "variant_writer" => "Variant writer".into(),
        "planner" => "Planner".into(),
        "connection_test" => "Connection test".into(),
        other => other.to_owned(),
    }
}

fn provider_missing(provider: &str, installed: bool) -> Option<&'static str> {
    (!installed).then_some(match provider {
        "claude" => "The claude CLI was not found on PATH.",
        _ => "The opencode CLI was not found on PATH.",
    })
}
