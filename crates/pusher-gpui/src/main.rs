mod render_paths;
use render_paths::RenderPaths;
mod appearance;
mod assets;
mod channel_schedule;
mod chat_planner;
mod agent_model;
mod chat_agent;
mod chat_cards;
mod planner_model;
mod daemon_launch;
mod decisions;
mod engram;
mod flow_model;
mod frame_log;
mod outbox;
mod persist;
mod studio;
mod thumbs;
mod chat_search;
mod client;
mod calendar_page;
mod data;
mod overview_model;
mod posts_page;
mod drawer;
mod layout;
mod logic;
mod media;
mod mentions;
mod metrics;
mod pages;
mod store;
mod sidebar;
mod postcards;
mod social;
mod tokens;
mod ui;
mod workspaces;

use client::DaemonClient;
use gpui::{
    App, Bounds, ClickEvent, Context, CursorStyle, Div, DragMoveEvent, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, Render, ScrollHandle, SharedString, Stateful,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowOptions,
    div, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use layout::{Layout, Panel, Widths};
use logic::Tween;
use std::cell::Cell;
use std::collections::HashMap;
use store::{Store, now_secs};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokens::{hex_a, muted};

const HOVER_MS: u64 = 190;
const NAV_PITCH: f32 = 42.0;
const NAV_ITEM_H: f32 = 38.0;

const SPLITTER_STEP: f32 = 16.0;
const PAGE_ANIM_MS: u64 = 2_000;
const TYPING_MS: u64 = 1_050;
const GREETING: &str = "Hi, I'm the Pusher agent. I create and render videos, templates and variants, schedule posts and add accounts. Tell me what you want — for example: “make a 2-second video of an expanding circle as a template” or “schedule my approved variants on @cuenta1 at 18:00”.";
/// The opening line earlier versions stored in every new chat.
const LEGACY_GREETING: &str = "Hi. Tell me what to create and when — for example: “make 3 variations from this clip and post them to @cuenta1 and @cuenta2 at 18:00”.";

/// True for the synthetic opening message (current or from an earlier version).
pub(crate) fn is_greeting(text: &str) -> bool {
    text == GREETING || text == LEGACY_GREETING
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Chat,
    Calendar,
    Posts,
    Metrics,
    Accounts,
    Workspace,
    Decisions,
    Studio,
    Models,
}

/// Sections on the right rail. Chat is not one of them: chats live in the
/// left panel and there will be many.
const RAIL: [Page; 8] = [Page::Calendar, Page::Posts, Page::Metrics, Page::Studio, Page::Models, Page::Accounts, Page::Workspace, Page::Decisions];

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::Chat => "Chat",
            Page::Calendar => "Calendar",
            Page::Posts => "Posts",
            Page::Metrics => "Metrics",
            Page::Accounts => "Accounts",
            Page::Workspace => "Workspace",
            Page::Decisions => "Decisions",
            Page::Studio => "Flow",
            Page::Models => "Models",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Page::Chat => "message-square",
            Page::Calendar => "calendar",
            Page::Posts => "clapperboard",
            Page::Metrics => "activity",
            Page::Accounts => "users",
            Page::Workspace => "layers",
            Page::Decisions => "decisions",
            Page::Studio => "flow",
            Page::Models => "cpu",
        }
    }

    fn rail_index(self) -> Option<usize> {
        RAIL.iter().position(|p| *p == self)
    }
}

pub struct Message {
    from_user: bool,
    text: SharedString,
    born: Instant,
    /// The agent's activity cards that came with this reply.
    card: Option<serde_json::Value>,
    /// What rendering needs from `text` and `card`, worked out once.
    parsed: std::cell::OnceCell<Parsed>,
}

/// A message read once: the transcript is drawn every frame, the text and card
/// only change when a new message is made.
#[derive(Default)]
pub struct Parsed {
    pub card: Option<agent_model::Card>,
    pub blocks: Vec<agent_model::Block>,
}

impl Message {
    pub fn parsed(&self) -> &Parsed {
        self.parsed.get_or_init(|| Parsed {
            card: self.card.as_ref().and_then(agent_model::parse_card),
            blocks: if self.from_user { Vec::new() } else { agent_model::parse_blocks(self.text.as_ref()) },
        })
    }
}

/// The one real job this UI can queue on pusherd.
pub struct Job {
    id: Option<i64>,
    state: SharedString,
    detail: SharedString,
}

/// Per-frame timing shared by the page builders.
pub struct Frame {
    now: Instant,
    since: Duration,
}

impl Frame {
    /// Linear entrance progress of the `i`-th staggered item.
    pub fn t(&self, i: usize) -> f32 {
        logic::stagger(self.since, i, 70, 420)
    }
}

/// Slide + fade an element in; `t` is linear progress 0..=1.
pub fn reveal<E: Styled>(el: E, t: f32) -> E {
    let e = logic::ease_out(t);
    el.relative().top(px((1.0 - e) * 16.0)).opacity(e)
}

/// A real event worth the user's attention (daemon link, render jobs).
pub struct Notice {
    icon: &'static str,
    hue: u32,
    title: String,
    body: String,
    at: u64,
    unread: bool,
}

struct SplitterDrag {
    panel: Panel,
    width: f32,
    origin_x: Cell<f32>,
}

impl SplitterDrag {
    fn target(&self, x: f32) -> f32 {
        self.width + self.panel.width_delta(x - self.origin_x.get())
    }
}

// GPUI owns drag capture and releases it on mouse-up, even away from the handle.
struct SplitterPreview;

impl Render for SplitterPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size(px(0.0))
    }
}

pub struct PusherApp {
    spaces: workspaces::Switcher,
    page: Page,
    page_since: Instant,
    first_frame: bool,
    activation_watched: bool,
    nav: Tween,
    tweens: HashMap<SharedString, Tween>,
    messages: Vec<Message>,
    typing: bool,
    input: String,
    input_focus: FocusHandle,
    drafts: HashMap<u64, String>,
    rename: Option<sidebar::Rename>,
    confirm_delete: Option<u64>,
    rename_focus: FocusHandle,
    recent: Vec<(PathBuf, String)>,
    metrics: metrics::Dashboard,
    recent_generation: u64,
    search: chat_search::SearchQuery,
    search_focus: FocusHandle,

    appearance: appearance::Appearance,
    appearance_path: PathBuf,
    applied_background: Option<WindowBackgroundAppearance>,
    settings_open: bool,
    settings_gear_focus: FocusHandle,
    settings_close_focus: FocusHandle,
    /// Preferences are written in the background; this says the last write failed.
    appearance_save_failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    appearance_saver: persist::Saver<appearance::Appearance>,
    channel_schedule: channel_schedule::ChannelSchedule,
    decisions: decisions::Decisions,
    studio: studio::Studio,
    overview: calendar_page::Overview,
    chat_plans: HashMap<u64, chat_planner::ChatPlan>,
    chat_agent: chat_agent::AgentState,

    chat_scroll: ScrollHandle,
    draft_scroll: ScrollHandle,
    search_scroll: ScrollHandle,
    client: DaemonClient,
    daemon_online: bool,
    refreshed_at: Instant,
    job: Option<Job>,
    job_busy: bool,
    job_bar: Tween,
    sample_project: Option<String>,
    store: Store,
    current: u64,
    notices: Vec<Notice>,
    notif_open: bool,
    compact_sidebar: bool,

    widths: Widths,
    splitter_press_x: f32,
    media: drawer::MediaDrawer,
    mention: mentions::State,
}

impl PusherApp {
    fn new(cx: &mut Context<Self>) -> Self {
        let client = DaemonClient::from_env();
        let active = workspaces::Space::restore(&client);
        Self::in_space(active, true, cx)
    }

    fn in_space(active: workspaces::Space, startup: bool, cx: &mut Context<Self>) -> Self {
        let client = DaemonClient::from_env().for_workspace(active.id, active.root.clone());
        let library = client.root.join("media");
        let now = Instant::now();
        // The history is read in the background (it grows without bound); until it
        // arrives the chat shows the greeting and `submit` waits.
        let history_path = client.local_dir().join("ui-sessions.json");
        let store = Store::loading(history_path.clone());
        let current = 0;
        let messages = vec![Message {
            from_user: false,
            text: GREETING.into(),
            born: now.checked_sub(Duration::from_secs(1)).unwrap_or(now),
            card: None,
            parsed: Default::default(),
        }];
        let appearance_path = client.data_dir().join("appearance.conf");
        let appearance_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let appearance_saver = {
            let (path, failed) = (appearance_path.clone(), appearance_failed.clone());
            persist::Saver::new(Duration::from_millis(200), Duration::from_secs(1), move |settings: appearance::Appearance| {
                failed.store(settings.save(&path).is_err(), std::sync::atomic::Ordering::Relaxed);
            })
        };
        let channel_schedule = channel_schedule::ChannelSchedule::new(cx);
        let decisions = decisions::Decisions::new(cx, &client);
        let studio = studio::Studio::new(cx);
        let overview = calendar_page::Overview::new(cx);
        let mut app = Self {
            spaces: workspaces::Switcher::new(active, cx),
            page: Page::Chat,
            page_since: now,
            first_frame: true,
            activation_watched: false,
            nav: Tween::new(0.0, now, Duration::from_millis(340)),
            tweens: HashMap::new(),
            messages,
            typing: false,
            input: String::new(),
            input_focus: cx.focus_handle().tab_stop(true),
            drafts: HashMap::new(),
            rename: None,
            confirm_delete: None,
            rename_focus: cx.focus_handle(),
            recent: Vec::new(),
            metrics: metrics::Dashboard::new(),
            recent_generation: 0,
            search: chat_search::SearchQuery::default(),
            search_focus: cx.focus_handle().tab_stop(true),

            appearance: appearance::Appearance::load(&appearance_path),
            appearance_path,
            applied_background: None,
            settings_open: std::env::var("PUSHER_START_PAGE").as_deref() == Ok("settings"),
            settings_gear_focus: cx.focus_handle().tab_stop(true),
            settings_close_focus: cx.focus_handle().tab_stop(true),
            appearance_save_failed: appearance_failed,
            appearance_saver,
            channel_schedule,
            decisions,
            studio,
            overview,
            chat_plans: HashMap::new(),
            chat_agent: Default::default(),

            chat_scroll: ScrollHandle::new(),
            draft_scroll: ScrollHandle::new(),
            search_scroll: ScrollHandle::new(),
            client,
            daemon_online: false,
            refreshed_at: now,
            job: None,
            job_busy: false,
            job_bar: Tween::new(0.0, now, Duration::from_millis(600)),
            sample_project: sample_project(),
            store,
            current,
            notices: Vec::new(),
            notif_open: false,
            compact_sidebar: false,

            widths: Widths::default(),
            splitter_press_x: 0.0,
            media: drawer::MediaDrawer::new(library, cx),
            mention: Default::default(),
        };

        app.refresh_media(cx);
        // Only the initial window starts the service. Replacing a workspace
        // reattaches to it without launching another process.
        let ping_client = app.client.clone();
        cx.spawn(async move |this, cx| {
            let mut launch = startup;
            loop {
                let client = ping_client.clone();
                let first = std::mem::take(&mut launch);
                let result = cx.background_executor().spawn(async move {
                    if first {
                        daemon_launch::ensure_running(
                            || client.ping(),
                            || daemon_launch::start(&client.data_dir()),
                        ).map(|_| true)
                    } else {
                        Ok(client.ping())
                    }
                }).await;
                if this.update(cx, |app, cx| {
                    let online = match result {
                        Ok(online) => online,
                        Err(reason) => {
                            app.push_notice("triangle-alert", tokens::PEACH, "Could not start the local service", reason);
                            cx.notify();
                            false
                        }
                    };
                    if app.daemon_online != online {
                        app.daemon_online = online;
                        if online {
                            app.studio_page_opened(app.page, cx);
                            app.overview_page_opened(app.page, cx);
                            app.refresh_metrics(cx);
                            if app.spaces.open { app.load_spaces(None, cx); }
                        }
                        cx.notify();
                    }
                }).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(4)).await;
            }
        }).detach();

        // The "refreshed Xm ago" label only changes once a minute.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                if this.update(cx, |_app, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        app.decisions_count_queue(cx);
        Self::start_decisions_tick(cx);
        if let Some(every) = frame_log::tour_interval() {
            cx.spawn(async move |this, cx| {
                for page in RAIL.into_iter().chain([Page::Chat]) {
                    cx.background_executor().timer(every).await;
                    eprintln!("[tour] opening {}", page.label());
                    if this.update(cx, |app, cx| app.go(page, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        frame_log::watch(cx, |app: &PusherApp| app.page.label().to_owned());
        // For checking a page without clicking: PUSHER_START_PAGE=flow|models|decisions|calendar|posts|accounts|workspace.
        let start = match std::env::var("PUSHER_START_PAGE").ok().as_deref() {
            Some("flow") => Some(Page::Studio),
            Some("models") => Some(Page::Models),
            Some("decisions") => Some(Page::Decisions),
            Some("calendar") => Some(Page::Calendar),
            Some("posts") => Some(Page::Posts),
            Some("metrics") => Some(Page::Metrics),
            Some("accounts") => Some(Page::Accounts),
            Some("workspace") => Some(Page::Workspace),
            _ => None,
        };
        if let Some(page) = start {
            app.go(page, cx);
        }
        Self::studio_demo_switch(cx);
        Self::start_board_tick(cx);
        Self::studio_demo_open(cx);
        Self::start_thumb_tick(cx);
        Self::start_overview_tick(cx);
        cx.spawn(async move |this, cx| {
            let sessions = cx.background_executor().spawn(async move { Store::read(&history_path) }).await;
            let _ = this.update(cx, |app, cx| app.history_loaded(sessions, cx));
        })
        .detach();
        if std::env::var_os("PUSHER_OPEN_MEDIA").is_some() {
            app.toggle_media(cx);
        }
        app.notices.shrink_to_fit();
        app
    }

    // --- real state: chats, files, notices ------------------------------------

    fn load_messages(store: &Store, id: u64, now: Instant) -> Vec<Message> {
        let born = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        store
            .get(id)
            .map(|s| {
                s.messages
                    .iter()
                    .map(|m| Message {
                        from_user: m.from_user,
                        text: m.text.clone().into(),
                        born,
                        card: m.card.clone(),
                        parsed: Default::default(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The saved chats arrived: open the newest one, or start the first.
    fn history_loaded(&mut self, sessions: Vec<store::ChatSession>, cx: &mut Context<Self>) {
        self.store.finish_load(sessions);
        let id = self
            .store
            .ordered_ids()
            .first()
            .copied()
            .unwrap_or_else(|| self.store.create(GREETING, now_secs()));
        self.current = id;
        self.messages = Self::load_messages(&self.store, id, Instant::now());
        self.chat_scroll.scroll_to_bottom();
        self.agent_resume(cx);
        cx.notify();
    }

    fn push_notice(&mut self, icon: &'static str, hue: u32, title: &str, body: String) {
        self.notices.insert(
            0,
            Notice { icon, hue, title: title.to_string(), body, at: now_secs(), unread: true },
        );
        self.notices.truncate(30);
    }

    fn unread(&self) -> usize {
        self.notices.iter().filter(|n| n.unread).count()
    }

    fn select_session(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.current != id {
            self.media.selected.clear();
            let next = self.drafts.remove(&id).unwrap_or_default();
            let previous = std::mem::replace(&mut self.input, next);
            if !previous.is_empty() {
                self.drafts.insert(self.current, previous);
            }
            self.draft_scroll.scroll_to_bottom();
        }
        self.compact_sidebar = false;
        self.current = id;
        self.messages = Self::load_messages(&self.store, id, Instant::now());
        self.chat_scroll.scroll_to_bottom();
        self.agent_resume(cx);
        self.go(Page::Chat, cx);
        cx.notify();
    }

    fn new_session(&mut self, cx: &mut Context<Self>) {
        if self.store.is_loading() {
            return;
        }
        self.rename = None;
        self.search.clear();
        let id = self.store.create(GREETING, now_secs());
        self.select_session(id, cx);
    }

    fn delete_session(&mut self, id: u64, cx: &mut Context<Self>) {
        self.store.delete(id);
        if self.current == id {
            self.input.clear();
            match self.store.ordered_ids().first().copied() {
                Some(next) => self.select_session(next, cx),
                None => self.new_session(cx),
            }
        }
        self.drafts.remove(&id);
        cx.notify();
    }

    // --- tweens -------------------------------------------------------------

    fn set_tween(&mut self, id: &str, target: f32, now: Instant) {
        self.tweens
            .entry(SharedString::from(id.to_owned()))
            .or_insert_with(|| Tween::new(0.0, now, Duration::from_millis(HOVER_MS)))
            .retarget(target, now);
    }

    pub(crate) fn mix(&self, id: &str, now: Instant) -> f32 {
        self.tweens.get(id).map_or(0.0, |t| t.value(now))
    }

    fn motion_active(&self, now: Instant) -> bool {
        let page_busy = now.saturating_duration_since(self.page_since)
            < Duration::from_millis(PAGE_ANIM_MS);
        let msg_busy = self
            .messages
            .iter()
            .any(|m| now < m.born + Duration::from_millis(420));
        page_busy
            || msg_busy
            || self.nav.active(now)
            || self.job_bar.active(now)
            || self.tweens.values().any(|t| t.active(now))
    }

    /// Turn `base` into a hoverable card whose lift, border and glow ease with the pointer.
    pub(crate) fn lift_card(
        &self,
        base: Div,
        id: String,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let m = self.mix(&id, now);
        let sid = SharedString::from(id);
        base.id(sid.clone())
            .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                this.set_tween(&sid, if *hovered { 1.0 } else { 0.0 }, Instant::now());
                cx.notify();
            }))
            .relative()
            .top(px(-2.5 * m))
            .border_color(tokens::mix_hex(0xffffff, tokens::ACCENT, m, 0.11 + 0.3 * m))
            .shadow(vec![
                ui::shadow(0.28 + 0.12 * m, 20.0 + 12.0 * m, 8.0 + 4.0 * m, -6.0),
                ui::glow_shadow(tokens::ACCENT, 0.20 * m, 32.0),
            ])
    }

    // --- actions ------------------------------------------------------------

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.settings_open {
            self.settings_open = false;
            cx.notify();
        }
        if self.notif_open {
            self.notif_open = false;
            cx.notify();
        }
        // Explicit Chat opens also restart the entrance when Chat was already active.
        if self.page == page && page != Page::Chat {
            return;
        }
        let now = Instant::now();
        self.page = page;
        self.page_since = now;
        if let Some(i) = page.rail_index() {
            self.nav.retarget(i as f32, now);
        }
        self.decisions_page_opened(page, cx);
        if matches!(page, Page::Metrics | Page::Accounts) {
            if page == Page::Accounts { self.metrics.slot = None; }
            self.refresh_metrics(cx);
        }
        self.studio_page_opened(page, cx);
        self.overview_page_opened(page, cx);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.input.trim().to_string();
        if self.store.is_loading() || self.typing || (text.is_empty() && self.media.selected.is_empty()) {
            return;
        }
        // The files go to the agent as attachments; the transcript only names them.
        let media = self.media.selected.clone();
        let shown = if media.is_empty() {
            text.clone()
        } else {
            let names = format!("Attached:\n{}", self.media.references());
            if text.is_empty() { names } else { format!("{text}\n\n{names}") }
        };
        let text = if text.is_empty() { "Use the attached media.".to_owned() } else { text };
        let accounts = mentions::still_mentioned(&text, &std::mem::take(&mut self.mention.chosen));
        self.mention.fetched = false;
        let sid = self.current;
        self.store.push(sid, true, &shown, now_secs());
        self.messages.push(Message {
            from_user: true,
            text: shown.into(),
            born: Instant::now(),
            card: None,
            parsed: Default::default(),
        });
        self.input.clear();
        self.typing = true;
        self.chat_scroll.scroll_to_bottom();
        cx.notify();

        self.agent_submit_media(sid, text, media, accounts, cx);
    }

    fn is_paste(key: &gpui::Keystroke) -> bool {
        key.key == "v"
            && (key.modifiers.control || key.modifiers.platform)
            && !key.modifiers.alt
            && !key.modifiers.shift
    }

    /// The open `@` popup: the token being typed and what it suggests.
    pub(crate) fn mention_popup(&self) -> Option<(mentions::Token, Vec<mentions::Suggestion>)> {
        let token = mentions::active_token(&self.input)?;
        if self.mention.dismissed.as_deref() == Some(token.text.as_str()) {
            return None;
        }
        let list = mentions::suggest(&token.text, &self.media.library(), &self.mention.media, &self.mention.accounts);
        (!list.is_empty()).then_some((token, list))
    }

    /// Put a suggestion in the draft; media joins the attachments, an account the mentions.
    pub(crate) fn mention_pick(&mut self, token: &mentions::Token, pick: mentions::Pick, cx: &mut Context<Self>) {
        match &pick {
            mentions::Pick::Media(path) => {
                if !self.media.selected.contains(path) {
                    self.media.selected.push(path.clone());
                }
            }
            mentions::Pick::Account(a) => {
                if !self.mention.chosen.iter().any(|c| c.id == a.id) {
                    self.mention.chosen.push(a.clone());
                }
            }
            mentions::Pick::Folder => {}
        }
        self.input = mentions::apply(&self.input, token, &pick);
        self.mention.selected = 0;
        self.draft_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Read the library and the connected accounts off the UI thread when a token opens.
    fn mention_load(&mut self, cx: &mut Context<Self>) {
        if self.mention.fetched || mentions::active_token(&self.input).is_none() {
            return;
        }
        self.mention.fetched = true;
        let (client, library) = (self.client.clone(), self.media.library());
        cx.spawn(async move |this, cx| {
            let (media, accounts) = cx
                .background_executor()
                .spawn(async move {
                    let media = media::list(&library).unwrap_or_default();
                    let accounts = client
                        .call("account.list", &serde_json::json!({}), Duration::from_secs(5))
                        .map(|v| flow_model::parse_accounts(&v))
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|a| a.auth_state == "linked")
                        .map(|a| mentions::Account { id: a.id, handle: a.handle, network: a.network })
                        .collect::<Vec<_>>();
                    (media, accounts)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.mention.media = media;
                app.mention.accounts = accounts;
                cx.notify();
            });
        })
        .detach();
    }

    /// Keys while the popup is open; `true` when one was used.
    fn mention_key(&mut self, key: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some((token, list)) = self.mention_popup() else { return false };
        let last = list.len() - 1;
        let at = self.mention.selected.min(last);
        match key.key.as_str() {
            "up" => self.mention.selected = at.saturating_sub(1),
            "down" => self.mention.selected = (at + 1).min(last),
            "enter" if key.modifiers.shift => return false,
            "enter" | "tab" => self.mention_pick(&token, list[at].pick.clone(), cx),
            "escape" => self.mention.dismissed = Some(token.text),
            _ => return false,
        }
        true
    }

    fn on_input_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if !(key.modifiers.control || key.modifiers.alt || key.modifiers.platform) && self.mention_key(key, cx) {
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if Self::is_paste(key) {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                chat_search::insert_draft(&mut self.input, &text);
            }
        } else {
            if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
                return;
            }
            match key.key.as_str() {
                "enter" if key.modifiers.shift => chat_search::insert_draft(&mut self.input, "\n"),
                "enter" => self.submit(cx),
                "backspace" => { self.input.pop(); }
                "space" => chat_search::insert_draft(&mut self.input, " "),
                "escape" => {} // Never treat Escape as discard.
                _ => match key.key_char.as_deref() {
                    Some(text) => chat_search::insert_draft(&mut self.input, text),
                    None => return,
                },
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        if key.key != "escape" {
            self.draft_scroll.scroll_to_bottom();
        }
        self.mention.selected = 0;
        match mentions::active_token(&self.input) {
            Some(t) if self.mention.dismissed.as_deref() == Some(t.text.as_str()) => {}
            Some(_) => self.mention.dismissed = None,
            None => {
                self.mention.dismissed = None;
                self.mention.fetched = false;
            }
        }
        self.mention_load(cx);
        cx.notify();
    }

    fn set_job(&mut self, id: Option<i64>, state: &str, detail: String, now: Instant) {
        let frac = match state {
            "sending" => 0.06,
            "queued" => 0.12,
            "rendering" => 0.62,
            "ready" => 1.0,
            _ => 0.0,
        };
        self.job_bar.retarget(frac, now);
        let was = self.job.as_ref().map(|j| j.state.to_string());
        if was.as_deref() != Some(state) {
            match state {
                "ready" => self.push_notice("circle-check", tokens::MINT, "Render finished", detail.clone()),
                "failed" => self.push_notice("circle-x", tokens::ACCENT_STRONG, "Render failed", detail.clone()),
                "queued" => self.push_notice("clapperboard", tokens::SKY_BLUE, "Render queued", detail.clone()),
                _ => {}
            }
        }
        self.job = Some(Job {
            id,
            state: SharedString::from(state.to_owned()),
            detail: detail.into(),
        });
    }

    fn queue_selected(&mut self, cx: &mut Context<Self>) {
        if !self.daemon_online || self.media.selected.is_empty() {
            return;
        }
        self.start_render(Some((self.media.library(), self.media.selected.clone())), cx);
    }

    fn start_render(&mut self, selection: Option<(PathBuf, Vec<PathBuf>)>, cx: &mut Context<Self>) {
        if self.job_busy {
            return;
        }
        self.job_busy = true;
        self.set_job(None, "sending", "sending to pusherd…".into(), Instant::now());
        cx.notify();

        let client = self.client.clone();
        let sample = self.sample_project.clone();
        let is_media = selection.is_some();
        cx.spawn(async move |this, cx| {
            let c = client.clone();
            let result = cx.background_executor().spawn(async move {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                let (project, out_dir, name) = match selection {
                    Some((library, paths)) => {
                        let project = media::prepare(&library, &paths).map_err(|e| format!("prepare media: {e}"))?;
                        // Keep in-progress or failed renderer output out of the library.
                        (project, c.root.join("renders"), format!("ui-media-{}.mp4", ts.as_nanos()))
                    }
                    None => {
                        let project = sample.ok_or("nothing to render")?;
                        (PathBuf::from(project), c.root.join("renders"), format!("ui-sample-{}.mp4", ts.as_secs()))
                    }
                };
                std::fs::create_dir_all(&out_dir).map_err(|e| format!("renders dir: {e}"))?;
                let paths = RenderPaths::new(project, out_dir, name, is_media)
                    .map_err(|e| format!("render paths: {e}"))?;
                let reply = c.enqueue(paths.project.to_str().unwrap(), paths.output.to_str().unwrap())?;
                Ok::<_, String>((reply, paths))
            }).await;

            let (result, paths) = match result {
                Ok((reply, paths)) => (Ok(reply), Some(paths)),
                Err(e) => (Err(e), None),
            };
            let queued = match result {
                Err(e) => Err(e),
                Ok(reply) if reply.starts_with("ok ") => reply[3..]
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("bad reply: {reply}")),
                Ok(reply) => Err(reply),
            };
            let job_id = queued.as_ref().ok().copied();
            let _ = this.update(cx, |app, cx| {
                let now = Instant::now();
                match &queued {
                    Ok(id) => app.set_job(Some(*id), "queued", format!("queued as job {id}"), now),
                    Err(e) => {
                        app.set_job(None, "failed", format!("error: {e}"), now);
                        app.job_busy = false;
                    }
                }
                cx.notify();
            });

            let Some(id) = job_id else {
                if let Some(paths) = paths { paths.cleanup(); }
                return;
            };
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let c = client.clone();
                let st = cx
                    .background_executor()
                    .spawn(async move { c.status(id) })
                    .await;
                let text = match st {
                    Ok(s) => s,
                    Err(e) => format!("error: {e}"),
                };
                let state = text.split_whitespace().next().unwrap_or("").trim_end_matches(':').to_string();
                let terminal = state == "ready"
                    || state == "unknown"
                    || state == "failed"
                    || state == "error";
                let library_result = if is_media && state == "ready" {
                    let library = this.read_with(cx, |app, _| app.media.library()).ok();
                    let output = paths.as_ref().map(|p| p.actual_output.clone());
                    match (library, output) {
                        (Some(library), Some(output)) => Some(cx.background_executor()
                            .spawn(async move { media::import(&library, &output) }).await),
                        _ => None,
                    }
                } else { None };
                if matches!(state.as_str(), "ready" | "failed" | "unknown") {
                    if let Some(paths) = paths.as_ref() { paths.cleanup(); }
                }
                let alive = this
                    .update(cx, |app, cx| {
                        let shown = match state.as_str() {
                            "unknown" | "error" | "failed" => "failed",
                            other => other,
                        };
                        let detail = match &library_result {
                            Some(Ok(path)) => format!("job {id} · ready · {}", path.display()),
                            Some(Err(e)) => format!("job {id} · ready · could not add render to library: {e}"),
                            None => format!("job {id} · {text}"),
                        };
                        app.set_job(Some(id), shown, detail, Instant::now());
                        if matches!(library_result, Some(Ok(_))) {
                            app.refresh_media(cx);
                        }
                        if terminal {
                            app.job_busy = false;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || terminal {
                    break;
                }
            }
        })
        .detach();
    }

    // --- chrome (Gentle Shell look) -------------------------------------------

    /// Hover tween wiring shared by the chrome widgets.
    fn hover_tween(&self, id: &SharedString, cx: &mut Context<Self>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let sid = id.clone();
        cx.listener(move |this, hovered: &bool, _window, cx| {
            this.set_tween(&sid, if *hovered { 1.0 } else { 0.0 }, Instant::now());
            cx.notify();
        })
    }

    fn label(text: &str) -> Div {
        div()
            .text_size(px(13.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(tokens::LABEL))
            .child(text.to_uppercase())
    }

    /// Small borderless icon button used in the panels' headers.
    fn mini_button(
        &self,
        id: &'static str,
        name: &'static str,
        now: Instant,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let sid = SharedString::from(id);
        let m = self.mix(id, now);
        div()
            .id(sid.clone())
            .size(px(30.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(9.0))
            .bg(hex_a(tokens::ACCENT, (0x24 as f32 * m) as u8))
            .cursor_pointer()
            .on_hover(self.hover_tween(&sid, cx))
            .child(ui::icon(name, 19.0, tokens::mix_hex(tokens::ICON_IDLE, tokens::ACCENT, m, 1.0)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| act(this, cx)))
    }

    fn workspace_layout(&self, viewport: f32) -> Layout {
        self.widths.resolve(viewport, self.media.open, self.compact_sidebar)
    }

    fn splitter(&self, panel: Panel, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = match panel {
            Panel::Sessions => "resize-sessions",
            Panel::Media => "resize-media",
        };
        let app = cx.weak_entity();
        div()
            .id(id)
            .tab_index(0)
            .w(px(layout::SPLITTER_W))
            .h_full()
            .flex_none()
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(hex_a(tokens::ACCENT, 0x45)))
            .focus(|s| s.bg(hex_a(tokens::ACCENT, 0x70)))
            .child(div().w(px(2.0)).h_full().bg(rgb(tokens::PANEL_BORDER)))
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event: &MouseDownEvent, _, _| {
                app.splitter_press_x = event.position.x.as_f32();
            }))
            .on_drag(SplitterDrag { panel, width, origin_x: Cell::new(0.0) }, move |drag, _, window, cx| {
                let _ = app.update(cx, |app, cx| {
                    drag.origin_x.set(app.splitter_press_x);
                    app.apply_splitter_width(drag.panel, drag.target(window.mouse_position().x.as_f32()), window, cx);
                });
                cx.new(|_| SplitterPreview)
            })
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
                    return;
                }
                let layout = app.workspace_layout(window.viewport_size().width.as_f32());
                let Some(width) = layout.width(panel) else { return; };
                match key.key.as_str() {
                    "left" => app.widths.resize(panel, width + panel.width_delta(-SPLITTER_STEP), layout),
                    "right" => app.widths.resize(panel, width + panel.width_delta(SPLITTER_STEP), layout),
                    "home" => app.widths.reset(panel),
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
    }

    fn resize_splitter(&mut self, event: &DragMoveEvent<SplitterDrag>, window: &mut Window, cx: &mut Context<Self>) {
        let drag = event.drag(cx);
        let panel = drag.panel;
        let target = drag.target(event.event.position.x.as_f32());
        self.apply_splitter_width(panel, target, window, cx);
    }

    fn apply_splitter_width(&mut self, panel: Panel, width: f32, window: &Window, cx: &mut Context<Self>) {
        let layout = self.workspace_layout(window.viewport_size().width.as_f32());
        self.widths.resize(panel, width, layout);
        cx.notify();
    }

    fn on_search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if Self::is_paste(key) {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.search.paste(&text);
            }
        } else {
            if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
                return;
            }
            match key.key.as_str() {
                "escape" => {
                    self.search.clear();
                }
                "backspace" => self.search.backspace(),
                "space" => self.search.insert(" "),
                _ => match key.key_char.as_deref() {
                    Some(text) => self.search.insert(text),
                    None => return,
                },
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        self.search_scroll.scroll_to_bottom();
        cx.notify();
    }

    fn search_field(&self, cx: &mut Context<Self>) -> Div {
        let query = self.search.text();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .mb_2()
            .child(
                div()
                    .id("chat-title-search")
                    .aria_label("Search chat titles")
                    .track_focus(&self.search_focus)
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(32.0))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(tokens::FIELD))
                    .border_1()
                    .border_color(rgb(tokens::PANEL_BORDER))
                    .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(|app, _: &MouseDownEvent, window, cx| {
                        app.search_focus.focus(window, cx);
                    }))
                    .on_key_down(cx.listener(Self::on_search_key))
                    .child(ui::icon("search", 14.0, rgb(tokens::ACCENT)))
                    .child(div().id("chat-query-scroll")
                        .flex_1().min_w_0().max_h(px(66.0))
                        .overflow_y_scroll().track_scroll(&self.search_scroll)
                        .whitespace_normal().text_size(px(13.0))
                        .text_color(muted(if query.is_empty() { 0.72 } else { 1.0 }))
                        .child(if query.is_empty() { "Search chats".to_owned() } else { query.to_owned() })),
            )
            .children((!query.is_empty()).then(|| {
                Self::control("chat-search-clear", "Clear")
                    .aria_label("Clear chat search")
                    .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                        app.search.clear();
                        app.search_focus.focus(window, cx);
                        cx.notify();
                    }))
            }))
    }

    fn rail(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let items: Vec<_> = RAIL.into_iter().map(|p| self.nav_item(p, now, cx)).collect();
        let pos = self.nav.value(now);
        let indicator = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(pos * NAV_PITCH))
            .h(px(NAV_ITEM_H))
            .rounded(px(12.0))
            .bg(ui::wash(0x4d1f37, 0x24111e))
            .shadow(vec![ui::glow_shadow(tokens::ACCENT, 0.15, 14.)])
            .border_1()
            .border_color(hex_a(tokens::ACCENT, 0x64))
            .opacity(if self.page == Page::Chat { 0.0 } else { 1.0 });
        ui::panel()
            .w(px(tokens::RAIL_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .p(px(4.0))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .w_full()
                    .gap(px(NAV_PITCH - NAV_ITEM_H))
                    .child(indicator)
                    .children(items),
            )
            .child(self.nav_item(Page::Chat, now, cx))
            .child(self.icon_button("rail-media", "folder-open", self.media.open, now, cx, Self::toggle_media))
            .child(div().flex_1())

    }

    fn nav_item(&self, page: Page, now: Instant, cx: &mut Context<Self>) -> Stateful<Div> {
        let sid = SharedString::from(format!("nav-{}", page.label()));
        let m = self.mix(&sid, now);
        let active = self.page == page;
        div()
            .id(sid.clone())
            .aria_label(page.label())
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(NAV_ITEM_H))
            .rounded(px(12.0))
            .bg(hex_a(tokens::ACCENT, if active { 0 } else { (0x16 as f32 * m) as u8 }))
            .cursor_pointer()
            .on_hover(self.hover_tween(&sid, cx))
            .child(ui::icon(
                page.icon(),
                21.0,
                if active {
                    rgb(tokens::ACCENT)
                } else {
                    tokens::mix_hex(0xa89aa2, tokens::ACCENT, m, 1.0)
                },
            ))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.compact_sidebar = false;
                if window.viewport_size().width.as_f32() < layout::MEDIA_INLINE_MIN {
                    this.media.open = false;
                }
                if page == Page::Metrics { this.metrics.slot = None; if this.page == page { this.refresh_metrics(cx); } }
                this.go(page, cx);
                cx.notify();
            }))
    }

    /// Top-strip icon button; `lit` keeps it highlighted (open popover).
    fn icon_button(
        &self,
        id: &'static str,
        name: &'static str,
        lit: bool,
        now: Instant,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let sid = SharedString::from(id);
        let m = if lit { 1.0 } else { self.mix(id, now) };
        div()
            .id(sid.clone())
            .relative()
            .size(px(32.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(11.0))
            .bg(hex_a(tokens::ACCENT, (0x20 as f32 * m) as u8))
            .cursor_pointer()
            .on_hover(self.hover_tween(&sid, cx))
            .child(ui::icon(name, 22.0, tokens::mix_hex(tokens::ICON_IDLE, tokens::ACCENT, m, 1.0)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| act(this, cx)))
    }

    /// Chrome-only strip above the panels, like Gentle Shell's.
    fn top_strip(&self, now: Instant, vw: f32, show_sidebar_toggle: bool, cx: &mut Context<Self>) -> Div {

        let unread = self.unread();
        let mut bell = self.icon_button("tb-bell", "bell", self.notif_open, now, cx, |this, cx| {
            this.notif_open = !this.notif_open;
            if this.notif_open {
                this.settings_open = false;
                for n in &mut this.notices {
                    n.unread = false;
                }
            }
            cx.notify();
        });
        if unread > 0 {
            bell = bell.child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .right(px(1.0))
                    .min_w(px(16.0))
                    .h(px(16.0))
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(tokens::ACCENT))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(tokens::TEXT))
                    .child(unread.to_string()),
            );
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_3()
            .h(px(tokens::TOP_H))
            .px(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(7.0))
                    .child(self.workspace_trigger(vw, cx))
                    .child(self.studio_pulse(vw < 800.0, cx))
                    .children(show_sidebar_toggle.then(|| {
                        let open = self.compact_sidebar;
                        let label = if open { "Close chats" } else { "Find chats" };
                        Self::control("tb-sessions", if vw >= 525.0 { label } else { "" })
                            .aria_label(label)
                            .children((vw < 525.0).then(|| ui::icon(
                                if open { "x" } else { "search" },
                                16.0,
                                rgb(tokens::ACCENT),
                            )))
                            .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                                app.compact_sidebar = !open;
                                if !open { app.media.open = false; }
                                if !open {
                                    app.search_focus.focus(window, cx);
                                } else if app.page == Page::Chat {
                                    app.input_focus.focus(window, cx);
                                }
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.icon_button("tb-refresh", "refresh-cw", false, now, cx, |this, cx| {
                        this.refreshed_at = Instant::now();
                        this.refresh_media(cx);
                        this.refresh_metrics(cx);
                        cx.notify();
                    }))
                    .child(bell)
                    .child(Self::control("tb-settings", "")
                        .aria_label("Appearance settings")
                        .track_focus(&self.settings_gear_focus)
                        .child(ui::icon("settings", 20.0, rgb(tokens::ACCENT)))
                        .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                            app.settings_open = !app.settings_open;
                            if app.settings_open {
                                app.compact_sidebar = false;
                                app.media.open = false;
                                app.notif_open = false;
                                app.settings_close_focus.focus(window, cx);
                            }
                            cx.notify();
                        }))),
            )
    }

    fn control(id: &'static str, label: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .tab_index(0)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(px(30.0))
            .px_2()
            .rounded_md()
            .bg(rgb(tokens::FIELD))
            .border_1()
            .border_color(rgb(tokens::PANEL_BORDER))
            .focus(|s| s.border_color(rgb(tokens::ACCENT)))
            .hover(|s| s.bg(rgb(tokens::ROW_ACTIVE)))
            .text_size(px(12.0))
            .cursor_pointer()
            .child(label)
    }

    fn apply_appearance(&mut self, settings: appearance::Appearance, cx: &mut Context<Self>) {
        self.appearance = settings;
        self.appearance_saver.submit(settings);
        cx.notify();
    }

    fn settings(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let prefs = self.appearance;
        let level = prefs.transparency();
        div()
            .id("settings-page").flex_1().min_h_0().overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .text_color(rgb(tokens::TEXT))
            .child(div().flex().items_center().justify_between()
                .child(ui::page_title("settings", "Settings"))
                .child(Self::control("settings-close", "Close").track_focus(&self.settings_close_focus)
                    .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                        app.settings_open = false;
                        app.settings_gear_focus.focus(window, cx);
                        cx.notify();
                    }))))
            .child(ui::glass_card().flex_none().flex().flex_col().gap_3().p_4()
                .child(ui::section_label("sparkles", "Motion", tokens::LILAC))
                .child(div().flex().items_center().justify_between().gap_2()
                    .child(div().flex_1().min_w_0().child("Animations")
                        .child(div().text_size(px(12.)).text_color(muted(0.68))
                            .child(if prefs.animations && ui::reduced_motion() { "Paused by system preferences" } else { "Logo, transitions and background effects" })))
                    .child(div().id("animations").tab_index(0).flex().items_center().gap_2()
                        .cursor_pointer().rounded(px(8.)).border_1().border_color(hex_a(tokens::ACCENT, 0))
                        .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                        .aria_label(if prefs.animations { "Turn animations off" } else { "Turn animations on" })
                        .child(div().text_size(px(12.)).text_color(muted(0.8)).child(if prefs.animations { "On" } else { "Off" }))
                        .child(div().relative().w(px(42.)).h(px(24.)).rounded_full()
                            .bg(if prefs.animations { ui::wash(0xff9eb8, tokens::ACCENT) } else { ui::wash(0x514350, 0x352d3a) })
                            .child(div().absolute().top(px(3.)).left(px(if prefs.animations { 21. } else { 3. }))
                                .size(px(18.)).rounded_full().bg(rgb(0xfff8fc)).shadow(vec![ui::shadow(0.3,4.,1.,0.)])))
                        .on_click(cx.listener(move |a, _, _, c| {
                            let mut next = prefs;
                            next.animations = !next.animations;
                            a.apply_appearance(next, c)
                        })))))
            .child(ui::glass_card().flex_none().flex().flex_col().gap_3().p_4()
            .child(ui::section_label("layers", "Appearance", tokens::PEACH))
            .child(div().flex().items_center().justify_between().gap_2()
                .child(div().text_size(px(13.0)).child(format!("Transparency · {level}%")))
                .child(div().flex().gap_1()
                    .child(Self::control("transparency-less", "−").aria_label("Decrease transparency").on_click(cx.listener(
                        move |app, _: &ClickEvent, _, cx| app.apply_appearance(prefs.adjust(-12), cx),
                    )))
                    .child(Self::control("transparency-more", "+").aria_label("Increase transparency").on_click(cx.listener(
                        move |app, _: &ClickEvent, _, cx| app.apply_appearance(prefs.adjust(12), cx),
                    )))))
            .child(div().flex().items_center().justify_between().gap_2()
                .child(div().text_size(px(13.0)).child("Compositor blur"))
                .child(Self::control("compositor-blur", match (prefs.blur(), level) {
                    (true, 0) => "On · paused",
                    (true, _) => "On",
                    _ => "Off",
                })
                    .aria_label(if prefs.blur() { "Turn compositor blur off" } else { "Request compositor blur" })
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.apply_appearance(prefs.toggle_blur(), cx);
                    }))))
            .child(div().text_size(px(12.0)).text_color(muted(0.75)).child(
                "Blur needs transparency above 0% and a compositor that supports background blur.",
            ))
            .child(Self::control("reset-appearance", "Restore defaults")
                .on_click(cx.listener(|a, _, _, c| a.apply_appearance(Default::default(), c)))))
            .children(self.appearance_save_failed.load(std::sync::atomic::Ordering::Relaxed).then(|| {
                div().text_size(px(12.0)).text_color(rgb(tokens::PEACH))
                    .child("Applied for this run, but could not save appearance.")
            }))
    }

    /// Notifications popover anchored under the bell; `m` is its open tween.
    fn notifications(&self, m: f32, now: Instant, cx: &mut Context<Self>) -> Div {
        let clock = now_secs();
        let rows: Vec<_> = self
            .notices
            .iter()
            .map(|n| {
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded(px(12.0))
                    .child(ui::icon_tile(n.icon, 34.0, n.hue))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(n.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(rgb(tokens::LABEL))
                                            .child(store::relative(clock, n.at)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .text_color(muted(0.68))
                                    .child(n.body.clone()),
                            ),
                    )
            })
            .collect();
        let clear = self.mini_button("notif-clear", "check", now, cx, |this, cx| {
            this.notices.clear();
            cx.notify();
        });
        div()
            .absolute()
            .top(px(tokens::TOP_H - 4.0 - 8.0 * (1.0 - m)))
            .right(px(18.0))
            .w(px(392.0))
            .max_h(px(480.0))
            .opacity(m)
            .occlude()
            .flex()
            .flex_col()
            .gap_1()
            .p(px(12.0))
            .rounded(px(tokens::PANEL_RADIUS))
            .bg(hex_a(0x0b060a, 0xfa))
            .border_1()
            .border_color(rgb(tokens::PANEL_BORDER))
            .shadow(vec![ui::shadow(0.6, 44.0, 18.0, -8.0)])
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .child(Self::label("Notifications"))
                    .child(clear),
            )
            .children(if rows.is_empty() {
                vec![div()
                    .px_3()
                    .py(px(18.0))
                    .text_size(px(14.0))
                    .text_color(rgb(tokens::LABEL))
                    .child("Nothing yet. Daemon and render events show up here.")]
            } else {
                rows
            })
    }
}

impl Render for PusherApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let _timer = frame_log::RenderTimer::start(self.page.label());
        // Loading fonts and opening the native window must not consume the reveal.
        if std::mem::take(&mut self.first_frame) {
            self.page_since = now;
        }
        let transparency = self.appearance.transparency();
        let native_background = match (transparency, self.appearance.blur()) {
            (0, _) => WindowBackgroundAppearance::Opaque,
            (_, true) => WindowBackgroundAppearance::Blurred,
            _ => WindowBackgroundAppearance::Transparent,
        };
        if self.applied_background != Some(native_background) {
            window.set_background_appearance(native_background);
            self.applied_background = Some(native_background);
        }
        let canvas_alpha = (255_u16 * u16::from(100 - transparency) / 100) as u8;
        ui::set_reduced_motion(!self.appearance.animations || cx.reduce_motion()
            || std::env::var_os("PUSHER_REDUCED_MOTION").is_some_and(|v| v == "1"));
        if !std::mem::replace(&mut self.activation_watched, true) {
            // Repaint when the window comes to the front or goes behind.
            cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
        }
        ui::set_backdrop_paused(!window.is_window_active());
        let focused = self.input_focus.is_focused(window);
        self.set_tween("chat-focus", if focused { 1.0 } else { 0.0 }, now);
        self.set_tween("notif-open", if self.notif_open { 1.0 } else { 0.0 }, now);
        let notif_m = self.mix("notif-open", now);

        let frame = Frame {
            now,
            since: if ui::reduced_motion() { Duration::from_secs(3600) } else { now.saturating_duration_since(self.page_since) },
        };
        let viewport = window.viewport_size();
        let (vw, vh) = (viewport.width.as_f32(), viewport.height.as_f32());

        let layout = self.workspace_layout(vw);
        let page_t = logic::progress(frame.since, Duration::ZERO, Duration::from_millis(260));
        let content = if self.settings_open { self.settings(cx).into_any_element() } else { match self.page {
            Page::Chat => self.chat_view(&frame, focused, layout.composer, vh, cx),
            Page::Calendar => self.calendar_view(&frame, cx),
            Page::Posts => self.posts_view(&frame, cx),
            Page::Metrics => self.metrics_view(cx),
            Page::Accounts => self.accounts_view(&frame, layout.composer < 700.0, cx),
            Page::Workspace => self.workspace_view(&frame, cx),
            Page::Decisions => self.decisions_view(&frame, layout.composer < 700.0, cx),
            Page::Studio => self.studio_view(&frame, layout.composer < 700.0, cx),
            Page::Models => self.models_view(&frame, layout.composer < 700.0, cx),
        }};

        if !ui::reduced_motion() && self.motion_active(now) {
            window.request_animation_frame();
        }

        let content = div().flex().flex_1().min_h_0().flex_col().child(content);
        let content = if self.page == Page::Chat { content } else { reveal(content, page_t) };
        div()
            .id("studio-workspace")
            .on_drag_move(cx.listener(Self::resize_splitter))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hex_a(tokens::CANVAS, canvas_alpha))
            .text_color(rgb(tokens::TEXT))
            .child(if self.page == Page::Chat {
                ui::chat_atmosphere(vw, vh)
            } else {
                ui::backdrop(vw, vh)
            })
            .child(self.top_strip(now, vw, layout.sessions.is_none(), cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(tokens::GAP))
                    .px(px(tokens::GAP))
                    .pb(px(tokens::GAP))
                    .children(layout.sessions.map(|width| div().flex().flex_none()
                        .child(self.left_panel(now, Some(width), cx))
                        .child(self.splitter(Panel::Sessions, width, cx))))
                    .children((layout.compact == Some(Panel::Sessions)).then(|| self.left_panel(now, None, cx)))
                    .children(layout.compact.is_none().then(||
                        ui::panel()
                            .bg(hex_a(tokens::PANEL, if self.page == Page::Chat { 0x38 } else { 0xf4 }))
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex_col()
                            .overflow_hidden()
                            .child(content),
                    ))
                    .children((layout.compact == Some(Panel::Media)).then(|| self.media_drawer(cx).flex_1()))
                    .child(self.rail(now, cx))
                    .children(layout.media.map(|width| div().flex().flex_none()
                        .child(self.splitter(Panel::Media, width, cx))
                        .child(self.media_drawer(cx).flex_none().w(px(width))))),
            )
            .children(
                (self.notif_open || notif_m > 0.01).then(|| self.notifications(notif_m, now, cx)),
            )

            .children(self.spaces.open.then(|| self.workspace_menu(vw, vh, cx)))
    }
}

/// The dev fixture project; only reachable in debug builds that set PUSHER_SAMPLE_PROJECT.
fn sample_project() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let p = PathBuf::from(std::env::var_os("PUSHER_SAMPLE_PROJECT")?);
    p.is_dir().then(|| p.to_string_lossy().into_owned())
}

fn main() {
    application().with_assets(assets::Assets).run(|cx: &mut App| {
        // Tab traversal must work before a control has been focused by the mouse.
        cx.intercept_keystrokes(|event, window, cx| {
            let key = &event.keystroke;
            if key.key == "tab" && !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform {
                if key.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                window.prevent_default();
                cx.stop_propagation();
            }
        }).detach();
        let bounds = Bounds::centered(None, size(px(1440.), px(860.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Pusher".into()),
                    ..Default::default()
                }),
                app_id: Some("dev.pusher.app".into()),
                ..Default::default()
            },
            |_window, cx| cx.new(|cx| PusherApp::new(cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn decisions_have_their_own_workspace_scoped_destination() {
        assert!(RAIL.contains(&Page::Decisions));
        assert_ne!(Page::Decisions.rail_index(), Page::Workspace.rail_index());
    }
}

#[cfg(test)]
mod message_cache_tests {
    use super::*;
    use serde_json::json;

    fn message(from_user: bool, text: &str, card: Option<serde_json::Value>) -> Message {
        Message { from_user, text: text.to_owned().into(), born: Instant::now(), card, parsed: Default::default() }
    }

    #[test]
    fn an_agent_message_is_read_once_and_matches_a_direct_read() {
        let card = json!({"job": 7, "elapsed": 2.5, "steps": []});
        let m = message(false, "# Title\n\nSome text\n- one\n- two", Some(card.clone()));
        let first = m.parsed();
        assert!(std::ptr::eq(first, m.parsed()), "the second call returns the same read");
        assert_eq!(first.blocks, agent_model::parse_blocks("# Title\n\nSome text\n- one\n- two"));
        let parsed = first.card.as_ref().expect("the card is read");
        assert_eq!((parsed.job, parsed.elapsed), (7, 2.5));
    }

    #[test]
    fn user_messages_and_plain_replies_carry_no_card_and_user_text_is_not_split() {
        let user = message(true, "- not a list, just what I typed", None);
        assert!(user.parsed().blocks.is_empty() && user.parsed().card.is_none());
        let plain = message(false, "ok", None);
        assert!(plain.parsed().card.is_none());
        assert_eq!(plain.parsed().blocks.len(), 1);
        let broken = message(false, "x", Some(json!({"steps": "nope"})));
        assert!(broken.parsed().card.is_none(), "a card without a job is ignored, not a crash");
    }
}
