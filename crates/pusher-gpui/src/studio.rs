//! The Flow page (templates, variants, media) and the Models page (which CLI
//! and model does each job, and what it has used). Everything the daemon owns
//! is asked for through its socket on the background executor.

use crate::chat_search;
use crate::decisions::button;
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
    Board,
    Templates,
    Variants,
    Media,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    SchedDate,
    SchedTime,
    PubCaption,
    Handle,
    AccNote,
    ClientKey,
    ClientSecret,
    FishKey,
    Name,
    Notes,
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
pub(crate) enum Tone {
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
    thumbs: HashMap<std::path::PathBuf, preview_pages::Thumb>,
    thumbing: bool,
    media_selected: Option<std::path::PathBuf>,
    /// How many library tiles the Media tab draws.
    media_shown: usize,
    board: Vec<BoardColumn>,
    accounts: Vec<AccountView>,
    available_accounts: Vec<AccountView>,
    network_filter: &'static str,
    linked_only: bool,
    acc_form_open: bool,
    acc_handle: String,
    acc_note: String,
    acc_hue: i64,
    acc_selected: Option<i64>,
    acc_key: String,
    acc_secret: String,
    /// The Fish Audio key being typed; never kept after it is sent, never shown.
    fish_key: String,
    fish_has_key: bool,
    fish_model: String,
    fish_focus: FocusHandle,
    acc_confirm: Option<i64>,
    link_on: Vec<bool>,
    sched_open: Option<i64>,
    sched_auto: bool,
    sched_account: Option<i64>,
    sched_date: String,
    sched_time: String,
    pub_open: Option<i64>,
    creator: Option<CreatorUi>,
    creator_error: Option<String>,
    pub_privacy: Option<String>,
    pub_caption: String,
    pub_allow: [bool; 3],
    pub_ai: bool,
    pub_consent: bool,
    sched_focus: FocusHandle,
    time_focus: FocusHandle,
    caption_focus: FocusHandle,
    links: HashMap<i64, LinkUi>,
    handle_focus: FocusHandle,
    accnote_focus: FocusHandle,
    key_focus: FocusHandle,
    secret_focus: FocusHandle,
    usage_days: i64,
    daily: Vec<DailyRow>,
    open_role: Option<usize>,
    show_usage: bool,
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
    model_menu: Option<usize>,
}

impl Studio {
    pub(crate) fn new(cx: &mut Context<PusherApp>) -> Self {
        Self {
            tab: match dev_var("PUSHER_FLOW_TAB").as_deref() {
                Some("media") => Tab::Media,
                Some("board") => Tab::Board,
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
            thumbs: HashMap::new(),
            thumbing: false,
            media_shown: crate::studio::preview_pages::MEDIA_PAGE,
            media_selected: dev_var("PUSHER_MEDIA_PICK").map(std::path::PathBuf::from),
            board: vec![],
            accounts: vec![],
            available_accounts: vec![],
            network_filter: "All",
            linked_only: false,
            acc_form_open: false,
            acc_handle: String::new(),
            acc_note: String::new(),
            acc_hue: 0,
            acc_selected: dev_var("PUSHER_ACCOUNT_OPEN").and_then(|v| v.parse().ok()),
            acc_key: String::new(),
            acc_secret: String::new(),
            fish_key: String::new(),
            fish_has_key: false,
            fish_model: String::new(),
            fish_focus: cx.focus_handle().tab_stop(true),
            acc_confirm: None,
            link_on: LINK_SCOPES.iter().map(|s| s.3).collect(),
            sched_open: None,
            sched_auto: false,
            sched_account: None,
            sched_date: String::new(),
            sched_time: String::new(),
            pub_open: None,
            creator: None,
            creator_error: None,
            pub_privacy: None,
            pub_caption: String::new(),
            pub_allow: [true; 3],
            pub_ai: true,
            pub_consent: false,
            sched_focus: cx.focus_handle().tab_stop(true),
            time_focus: cx.focus_handle().tab_stop(true),
            caption_focus: cx.focus_handle().tab_stop(true),
            links: HashMap::new(),
            handle_focus: cx.focus_handle().tab_stop(true),
            accnote_focus: cx.focus_handle().tab_stop(true),
            key_focus: cx.focus_handle().tab_stop(true),
            secret_focus: cx.focus_handle().tab_stop(true),
            usage_days: 30,
            daily: vec![],
            show_usage: false,
            open_role: dev_var("PUSHER_MODELS_OPEN").and_then(|v| v.parse().ok()),
            selected: None,
            form_open: false,
            name: String::new(),
            notes: String::new(),
            picked: vec![],
            form_status: None,
            count: 3,
            message: None,
            model_text: vec![String::new(); 4],
            model_dirty: vec![false; 4],
            model_provider: vec!["claude".into(), "claude".into(), "claude".into(), "codex".into()],
            model_status: vec![None, None, None, None],
            suggestions: HashMap::new(),
            name_focus: cx.focus_handle().tab_stop(true),
            notes_focus: cx.focus_handle().tab_stop(true),
            model_menu: None,
        }
    }

    fn assigned(&self, role: &str) -> bool {
        self.assignments.iter().any(|a| a.role == role)
    }

    fn selected_template(&self) -> Option<&TemplateView> {
        self.selected.and_then(|id| self.templates.iter().find(|t| t.id == id)).or_else(|| self.templates.first())
    }
}

/// How a reload that asked `total` questions ended.
#[derive(Debug, PartialEq)]
enum Gathered {
    Offline,
    Failed(String),
    /// Something arrived; `missing` says what did not.
    Ready { missing: Option<String> },
}

fn gathered(failed: &[(&'static str, String)], total: usize) -> Gathered {
    let Some((_, first)) = failed.first() else { return Gathered::Ready { missing: None } };
    if failed.len() >= total {
        return if failed.iter().any(|(_, e)| e.starts_with("connect")) { Gathered::Offline } else { Gathered::Failed(first.clone()) };
    }
    let names: Vec<&str> = failed.iter().map(|(n, _)| *n).collect();
    Gathered::Ready { missing: Some(format!("Could not load {}: {first}. Open the page again to retry.", names.join(", "))) }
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
        let Some(target) = dev_var("PUSHER_FLOW_SWITCH") else { return };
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

    /// While the Board is on screen, ask the daemon what each role is doing.
    pub(crate) fn start_board_tick(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let Ok(client) = this.update(cx, |app, _| {
                    let watching = app.page == Page::Studio && app.studio.tab == Tab::Board && app.studio.load == Load::Ready;
                    watching.then(|| app.client.clone())
                }) else { break };
                let Some(client) = client else { continue };
                let reply = cx.background_executor().spawn(async move { client.call("board.get", &json!({}), SHORT) }).await;
                if this.update(cx, |app, cx| {
                    if let Ok(v) = reply {
                        app.studio.board = parse_board(&v);
                        cx.notify();
                    }
                }).is_err() { break; }
            }
        }).detach();
    }

    pub(crate) fn studio_page_opened(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Studio && self.studio.tab == Tab::Media {
            self.refresh_media(cx);
        }
        if matches!(page, Page::Studio | Page::Models | Page::Accounts) {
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
            // Every read goes out at once, so the page waits for the slowest
            // one instead of the sum of all of them, and what arrives is kept
            // even when another read fails.
            let since = crate::studio::now_secs() - days * 86_400;
            let offset = i64::from(jiff::Zoned::now().offset().seconds());
            let ask = |name: &'static str, body: Value| {
                let client = client.clone();
                cx.background_executor().spawn(async move { client.call(name, &body, SHORT) })
            };
            let models = ask("models.get", json!({}));
            let templates = ask("template.list", json!({}));
            let variants = ask("variants.list", json!({}));
            let usage = ask("usage.summary", json!({ "since": since }));
            let daily = ask("usage.daily", json!({ "since": crate::studio::now_secs() - 14 * 86_400, "offset": offset }));
            let accounts = ask("account.list", json!({}));
            let global = cx.background_executor().spawn({
                let client = client.clone();
                async move { client.global_accounts() }
            });
            let board = ask("board.get", json!({}));
            let (models, templates, variants, usage, daily, accounts, global, board) =
                (models.await, templates.await, variants.await, usage.await, daily.await, accounts.await, global.await, board.await);
            let _ = this.update(cx, |app, cx| {
                let s = &mut app.studio;
                let mut failed: Vec<(&'static str, String)> = Vec::new();
                fn keep<T>(failed: &mut Vec<(&'static str, String)>, name: &'static str, reply: Result<Value, String>, parse: impl FnOnce(&Value) -> T) -> Option<T> {
                    match reply {
                        Ok(v) => Some(parse(&v)),
                        Err(e) => {
                            failed.push((name, e));
                            None
                        }
                    }
                }
                if let Some(m) = keep(&mut failed, "models", models, |v| (parse_roles(v), parse_providers(v), parse_assignments(v), (v["fish"]["has_key"].as_bool().unwrap_or(false), v["fish"]["model"].as_str().unwrap_or("").to_owned()))) {
                    (s.roles, s.providers, s.assignments, (s.fish_has_key, s.fish_model)) = m;
                }
                if let Some(t) = keep(&mut failed, "templates", templates, parse_templates) { s.templates = t; }
                if let Some(v) = keep(&mut failed, "variants", variants, parse_variants) { s.variants = v; }
                if let Some(u) = keep(&mut failed, "usage", usage, parse_usage) { s.usage = u; }
                if let Some(d) = keep(&mut failed, "daily usage", daily, parse_daily) { s.daily = d; }
                let linked = keep(&mut failed, "accounts", accounts, parse_accounts);
                let all = keep(&mut failed, "all accounts", global, parse_accounts);
                if let Some(linked) = linked {
                    s.accounts = linked;
                }
                if let Some(all) = all {
                    s.available_accounts = all.into_iter().filter(|a| !s.accounts.iter().any(|linked| linked.id == a.id)).collect();
                }
                if let Some(b) = keep(&mut failed, "board", board, parse_board) { s.board = b; }
                for (i, (role, _)) in s.roles.iter().enumerate().take(4) {
                    if let (Some(a), false) = (s.assignments.iter().find(|a| &a.role == role), s.model_dirty[i]) {
                        s.model_text[i] = a.model.clone();
                        s.model_provider[i] = a.provider.clone();
                    }
                }
                match gathered(&failed, 8) {
                    Gathered::Offline => s.load = Load::Offline,
                    Gathered::Failed(e) => s.load = Load::Failed(e),
                    Gathered::Ready { missing } => {
                        s.load = Load::Ready;
                        // A partial page is shown, and the next visit asks again.
                        s.loaded_at = missing.is_none().then(Instant::now);
                        match missing {
                            Some(text) => s.message = Some((Tone::Bad, text)),
                            None if s.message.as_ref().is_some_and(|(_, t)| t.starts_with("Could not load ")) => s.message = None,
                            None => {}
                        }
                    }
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
            Field::AccNote => 500,
            Field::SchedDate => 10,
            Field::SchedTime => 5,
            Field::PubCaption => 2200,
            Field::Handle => 63,
            Field::ClientKey | Field::ClientSecret => 200,
            Field::FishKey => 400,
        };
        let paste = if key.key == "v" && command { cx.read_from_clipboard().and_then(|i| i.text()) } else { None };
        if command && paste.is_none() {
            return;
        }
        let target: &mut String = match field {
            Field::Name => &mut self.studio.name,
            Field::Notes => &mut self.studio.notes,
            Field::SchedDate => &mut self.studio.sched_date,
            Field::SchedTime => &mut self.studio.sched_time,
            Field::PubCaption => &mut self.studio.pub_caption,
            Field::Handle => &mut self.studio.acc_handle,
            Field::AccNote => &mut self.studio.acc_note,
            Field::ClientKey => &mut self.studio.acc_key,
            Field::ClientSecret => &mut self.studio.acc_secret,
            Field::FishKey => &mut self.studio.fish_key,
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

pub(crate) fn pill(label: &str, hue: u32) -> Div {
    ui::badge(label, hue)
}

// Older call sites include the check in the label. Render it once, as an icon.
fn chip_caption(label: &str, active: bool) -> &str {
    if active { label.strip_prefix("✓ ").unwrap_or(label) } else { label }
}

#[test]
fn selected_chip_replaces_one_legacy_check_without_changing_the_caption() {
    assert_eq!(chip_caption("✓ Publish automatically", true), "Publish automatically");
    assert_eq!(chip_caption("✓ ✓ filename", true), "✓ filename");
    assert_eq!(chip_caption("✓ filename", false), "✓ filename");
    assert_eq!(chip_caption("All accounts", true), "All accounts");
}

pub(crate) fn chip_button(id: SharedString, label: String, active: bool, hue: u32) -> Stateful<Div> {
    let caption = SharedString::from(chip_caption(&label, active).to_owned());
    ui::choice(id, caption.clone(), active, hue)
        .max_w_full()
        .child(ui::selection_mark(active))
        .child(div().min_w_0().child(caption))
}

fn section(title: &str, body: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(div().text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::ACCENT)).child(title.to_uppercase()))
        .child(div().text_size(px(13.0)).child(body))
}

pub(crate) fn note(tone: Tone, text: &str) -> Div {
    div().text_size(px(12.0)).text_color(rgb(tone_hue(tone))).child(text.to_owned())
}

impl PusherApp {
    fn studio_notice(&self, title: &str, body: &str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .p(px(24.0))
            .child(ui::icon_tile("plug", 54.0, tokens::ACCENT))
            .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).child(title.to_owned()))
            .child(div().max_w(px(380.0)).text_center().text_size(px(12.5)).text_color(muted(0.7)).child(body.to_owned()))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(crate::decisions::icon_action("studio-retry", "refresh-cw", "Retry").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.studio_reload(cx)))),
            )
            .into_any_element()
    }

    fn studio_gate(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match &self.studio.load {
            Load::Offline => Some(self.studio_notice("pusherd is not running", "Retry when the local service is ready.", cx)),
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
            Field::SchedDate => s.sched_focus.clone(),
            Field::SchedTime => s.time_focus.clone(),
            Field::PubCaption => s.caption_focus.clone(),
            Field::Handle => s.handle_focus.clone(),
            Field::AccNote => s.accnote_focus.clone(),
            Field::ClientKey => s.key_focus.clone(),
            Field::ClientSecret => s.secret_focus.clone(),
            Field::FishKey => s.fish_focus.clone(),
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
                    .min_h(px(if tall { 84.0 } else { 38.0 }))
                    .rounded_md()
                    .bg(rgb(tokens::SURFACE))
                    .border_1()
                    .border_color(hex_a(tokens::TEXT, 0x32))
                    .focus(|st| st.border_color(rgb(tokens::ACCENT)))
                    .cursor(CursorStyle::IBeam)
                    .text_size(px(13.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, window, cx| window.focus(&on_focus, cx)))
                    .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| app.on_studio_key(field, e, window, cx)))
                    .child(div().min_w_0().w_full().text_color(if value.is_empty() { muted(0.6) } else { rgb(tokens::TEXT) }).child(if value.is_empty() { placeholder.to_owned() } else { value.to_owned() })),
            )
    }

    pub(crate) fn studio_view(&self, _frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let tab = |id: &'static str, label: &str, t: Tab, cx: &mut Context<Self>| {
            let (symbol, hue) = match t {
                Tab::Board => ("layers", tokens::SKY_BLUE),
                Tab::Templates => ("layout-template", tokens::PEACH),
                Tab::Variants => ("git-branch", tokens::ACCENT),
                Tab::Media => ("video", tokens::LILAC),
            };
            ui::choice(id.into(), label.to_owned(), s.tab == t, hue)
                .h(px(32.)).child(ui::icon(symbol, 14., rgb(hue)))
                .child(label.to_owned()).child(ui::selection_mark(s.tab == t))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.tab = t;
                if t == Tab::Media {
                    app.refresh_media(cx);
                }
                cx.notify();
            }))
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .child(ui::page_title("flow", "Flow"))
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
        let tabs = div().flex().flex_none().flex_wrap().gap_2()
            .child(tab("flow-tab-board", "Board", Tab::Board, cx))
            .child(tab("flow-tab-templates", &format!("Templates {}", s.templates.len()), Tab::Templates, cx))
            .child(tab("flow-tab-variants", &format!("Variants {}", s.variants.len()), Tab::Variants, cx))
            .child(tab("flow-tab-media", &format!("Media {}", self.media.entries().len()), Tab::Media, cx));
        let body = self.studio_gate(cx).unwrap_or_else(|| match s.tab {
            Tab::Board => self.board_view(cx),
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
            .child(tabs)
            .children(s.message.clone().map(|(t, m)| note(t, &m)))
            .child(body)
            .into_any_element()
    }

    fn studio_templates(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        if s.templates.is_empty() {
            if s.form_open {
                return self.studio_form(cx).flex_1().into_any_element();
            }
            let steps = [
                ("01", "Set the style", "Describe the hook, pacing and tone to reuse."),
                ("02", "Explore variations", "Analyze the template and generate alternate scripts."),
                ("03", "Plan a release", "Review a variant, then choose an account and time."),
            ];
            return div().id("flow-intro").flex_1().min_h_0().overflow_y_scroll()
                .child(div().flex().justify_center().px_4().py(px(if narrow { 24. } else { 56. }))
                    .child(div().w_full().max_w(px(440.)).flex().flex_col()
                        .child(div().pb_4().text_size(px(21.)).font_weight(FontWeight::SEMIBOLD)
                            .child("Start with a template"))
                        .children(steps.map(|(number, title, hint)| {
                            div().flex().items_start().gap_3().py_3()
                                .border_t_1().border_color(hex_a(tokens::TEXT, 0x16))
                                .child(div().flex_none().pt(px(2.)).w(px(22.)).text_size(px(11.))
                                    .text_color(muted(0.55)).child(number))
                                .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(title))
                                    .child(div().text_size(px(12.)).text_color(muted(0.72)).child(hint)))
                        }))))
                .into_any_element();
        }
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
            div().id("template-list").flex().flex_col().flex_1().min_h_0().gap(px(2.0)).overflow_y_scroll().children(rows),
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
            .child(ui::section_label("layout-template", "New template", tokens::PEACH))
            .child(div().text_size(px(12.0)).text_color(muted(0.6)).child("A model reads the name, notes and file names, and writes down the style, structure and rules. It cannot open the files themselves."))
            .child(self.studio_field(Field::Name, "tpl-name".into(), "Name", &s.name, "e.g. Night walk reel", false, cx))
            .child(self.studio_field(Field::Notes, "tpl-notes".into(), "Notes: style, pace, what to keep", &s.notes, "Fast cuts, neon mood, no voice-over, 15 seconds…", true, cx))
            .child(div().text_size(px(11.0)).text_color(muted(0.7)).child(format!("Reference media from your library ({} selected)", s.picked.len())))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(media))
            .children(self.media.entries().is_empty().then(|| div().text_size(px(12.0)).text_color(muted(0.6)).child("The media library is empty. Import files from the folder icon first.")))
            .children(s.form_status.clone().map(|(t, m)| note(t, &m)))
            .child(div().flex().gap(px(8.0))
                .child(button("tpl-create", "Create template", true).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.studio_create_template(cx))))
                .child(crate::decisions::icon_action("tpl-cancel", "x", "Cancel").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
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
                        .child(button("count-less", "−", false).aria_label("Fewer variants").on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.count = app.studio.count.saturating_sub(1).max(1); cx.notify(); })))
                        .child(div().text_size(px(13.0)).child(format!("{count}")))
                        .child(button("count-more", "+", false).aria_label("More variants").on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.count = (app.studio.count + 1).min(10); cx.notify(); })))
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
        ui::glass_card().flex().flex_col().gap(px(8.0)).p(px(14.0))
            .child(div().flex().items_center().gap(px(6.0)).child(pill(&v.status, hue)).child(div().flex_1().min_w_0().truncate().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child(v.title.clone())))
            .children((!v.hook.is_empty()).then(|| div().text_size(px(12.5)).text_color(muted(0.9)).child(format!("Hook: {}", v.hook))))
            .children((!v.beats.is_empty()).then(|| div().text_size(px(12.0)).text_color(muted(0.75)).child(v.beats.iter().enumerate().map(|(i, b)| format!("{}. {b}", i + 1)).collect::<Vec<_>>().join("\n"))))
            .children((!v.media.is_empty()).then(|| div().text_size(px(11.5)).text_color(muted(0.55)).child(format!("Media: {}", v.media.iter().map(|m| base_name(m)).collect::<Vec<_>>().join(", ")))))
            .children((!v.audio.is_empty()).then(|| div().text_size(px(11.5)).text_color(muted(0.55)).child(v.audio.clone())))
            .child(div().flex().gap(px(6.0))
                .child(act("approve", "Approve", "approved", true, cx))
                .child(act("discard", "Discard", "discarded", false, cx)))
            .child(crate::metrics::numbers(&v.metrics))
            .children(self.variant_publishing(v, cx))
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
            .children(groups.is_empty().then(|| ui::empty_state("git-branch", "No variants yet", "Analyze a template, then generate scripts from its detail page.")))
            .children(groups)
            .into_any_element()
    }
}

#[path = "models_page.rs"]
mod models_page;
#[path = "crew_pages.rs"]
mod crew_pages;
#[path = "preview_pages.rs"]
mod preview_pages;
#[path = "publish_pages.rs"]
mod publish_pages;

pub(crate) fn role_label(role: &str) -> String {
    match role {
        "template_analyst" => "Template analyst".into(),
        "variant_writer" => "Variant writer".into(),
        "planner" => "Agent".into(),
        "photos-creator" => "Photos creator".into(),
        "connection_test" => "Connection test".into(),
        other => other.to_owned(),
    }
}

pub(crate) fn provider_missing(provider: &str, installed: bool) -> Option<&'static str> {
    (!installed).then_some(match provider {
        "claude" => "The claude CLI was not found on PATH.",
        _ => "The opencode CLI was not found on PATH.",
    })
}

impl PusherApp {
    pub(crate) fn open_recent(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.studio.tab = Tab::Media;
        self.compact_sidebar = false;
        self.studio.media_selected = Some(path);
        self.go(Page::Studio, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod gather_tests {
    use super::*;

    fn fail(name: &'static str, e: &str) -> (&'static str, String) {
        (name, e.to_owned())
    }

    #[test]
    fn nothing_failing_is_a_clean_load() {
        assert_eq!(gathered(&[], 8), Gathered::Ready { missing: None });
    }

    #[test]
    fn some_failures_keep_the_page_and_name_what_is_missing() {
        let got = gathered(&[fail("usage", "timed out"), fail("board", "read: timed out")], 8);
        assert_eq!(got, Gathered::Ready { missing: Some("Could not load usage, board: timed out. Open the page again to retry.".into()) });
    }

    #[test]
    fn every_read_failing_is_offline_or_failed() {
        let all = |e: &str| (0..8).map(|_| fail("x", e)).collect::<Vec<_>>();
        assert_eq!(gathered(&all("connect: No such file"), 8), Gathered::Offline);
        assert_eq!(gathered(&all("boom"), 8), Gathered::Failed("boom".into()));
    }
}
