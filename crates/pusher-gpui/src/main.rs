mod render_paths;
use render_paths::RenderPaths;
mod appearance;
mod assets;
mod channel_schedule;
mod daemon_launch;
mod decisions;
mod engram;
mod flow_model;
mod outbox;
mod studio;
mod thumbs;
mod chat_search;
mod client;
mod data;
mod drawer;
mod layout;
mod logic;
mod media;
mod pages;
mod store;
mod tokens;
mod ui;

use client::DaemonClient;
use gpui::{
    App, Bounds, ClickEvent, Context, CursorStyle, Div, DragMoveEvent, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, Render, ScrollHandle, SharedString, Stateful,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowOptions,
    div, linear_color_stop, linear_gradient, prelude::*, px, rgb, size,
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
const WIDE_BAR_MIN: f32 = 850.0;
const SPLITTER_STEP: f32 = 16.0;
const PAGE_ANIM_MS: u64 = 2_000;
const TYPING_MS: u64 = 1_050;
const GREETING: &str = "Hi. Tell me what to create and when — for example: “make 3 variations from this clip and post them to @cuenta1 and @cuenta2 at 18:00”.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Chat,
    Calendar,
    Posts,
    Accounts,
    Workspace,
    Decisions,
    Studio,
    Models,
}

/// Sections on the right rail. Chat is not one of them: chats live in the
/// left panel and there will be many.
const RAIL: [Page; 7] = [Page::Calendar, Page::Posts, Page::Studio, Page::Models, Page::Accounts, Page::Workspace, Page::Decisions];

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::Chat => "Chat",
            Page::Calendar => "Calendar",
            Page::Posts => "Posts",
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
    page: Page,
    page_since: Instant,
    nav: Tween,
    tweens: HashMap<SharedString, Tween>,
    messages: Vec<Message>,
    typing: bool,
    input: String,
    input_focus: FocusHandle,
    drafts: HashMap<u64, String>,
    search: chat_search::SearchQuery,
    search_focus: FocusHandle,
    focus_search_open: bool,
    appearance: appearance::Appearance,
    appearance_path: PathBuf,
    applied_background: Option<WindowBackgroundAppearance>,
    settings_open: bool,
    settings_gear_focus: FocusHandle,
    settings_close_focus: FocusHandle,
    appearance_save_failed: bool,
    channel_schedule: channel_schedule::ChannelSchedule,
    decisions: decisions::Decisions,
    studio: studio::Studio,
    daemon_starting: bool,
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
    focus_mode: bool,
    widths: Widths,
    splitter_press_x: f32,
    media: drawer::MediaDrawer,
}

impl PusherApp {
    fn new(cx: &mut Context<Self>) -> Self {
        let client = DaemonClient::from_env();
        let now = Instant::now();
        let mut store = Store::load(client.data_dir().join("ui-sessions.json"));
        let current = store
            .ordered_ids()
            .first()
            .copied()
            .unwrap_or_else(|| store.create(GREETING, now_secs()));
        let messages = Self::load_messages(&store, current, now);
        let appearance_path = client.data_dir().join("appearance.conf");
        let channel_schedule = channel_schedule::ChannelSchedule::load(client.data_dir().join("channel-schedule.json"), cx);
        let decisions = decisions::Decisions::new(cx, &client.data_dir());
        let studio = studio::Studio::new(cx);
        let mut app = Self {
            page: Page::Chat,
            page_since: now,
            nav: Tween::new(0.0, now, Duration::from_millis(340)),
            tweens: HashMap::new(),
            messages,
            typing: false,
            input: String::new(),
            input_focus: cx.focus_handle().tab_stop(true),
            drafts: HashMap::new(),
            search: chat_search::SearchQuery::default(),
            search_focus: cx.focus_handle().tab_stop(true),
            focus_search_open: false,
            appearance: appearance::Appearance::load(&appearance_path),
            appearance_path,
            applied_background: None,
            settings_open: false,
            settings_gear_focus: cx.focus_handle().tab_stop(true),
            settings_close_focus: cx.focus_handle().tab_stop(true),
            appearance_save_failed: false,
            channel_schedule,
            decisions,
            studio,
            daemon_starting: false,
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
            focus_mode: false,
            widths: Widths::default(),
            splitter_press_x: 0.0,
            media: drawer::MediaDrawer::new(cx),
        };

        let ping_client = app.client.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let c = ping_client.clone();
                let online = cx.background_executor().spawn(async move { c.ping() }).await;
                let alive = this
                    .update(cx, |app, cx| {
                        if app.daemon_online != online {
                            app.daemon_online = online;
                            if online {
                                app.push_notice("plug", tokens::MINT, "pusherd connected", "The local daemon is reachable.".into());
                            } else {
                                app.push_notice("triangle-alert", tokens::PEACH, "pusherd disconnected", "Renders cannot be queued until it is back.".into());
                            }
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(4)).await;
            }
        })
        .detach();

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

        Self::start_decisions_tick(cx);
        // For checking a page without clicking: PUSHER_START_PAGE=flow|models|decisions|calendar|posts|accounts|workspace.
        let start = match std::env::var("PUSHER_START_PAGE").ok().as_deref() {
            Some("flow") => Some(Page::Studio),
            Some("models") => Some(Page::Models),
            Some("decisions") => Some(Page::Decisions),
            Some("calendar") => Some(Page::Calendar),
            Some("posts") => Some(Page::Posts),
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
                    })
                    .collect()
            })
            .unwrap_or_default()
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
        self.focus_search_open = false;
        self.current = id;
        self.messages = Self::load_messages(&self.store, id, Instant::now());
        self.chat_scroll.scroll_to_bottom();
        self.go(Page::Chat, cx);
        cx.notify();
    }

    fn new_session(&mut self, cx: &mut Context<Self>) {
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

    fn page_title(&self) -> String {
        match self.page {
            Page::Chat => self
                .store
                .get(self.current)
                .map_or_else(|| "Chat".to_string(), |s| s.title.clone()),
            other => other.label().to_string(),
        }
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
        self.studio_page_opened(page, cx);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let mut text = self.input.trim().to_string();
        if self.typing || (text.is_empty() && self.media.selected.is_empty()) {
            return;
        }
        if !self.media.selected.is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str("Local media references:\n");
            text.push_str(&self.media.references());
        }
        let sid = self.current;
        self.store.push(sid, true, &text, now_secs());
        self.messages.push(Message {
            from_user: true,
            text: text.clone().into(),
            born: Instant::now(),
        });
        self.input.clear();
        self.typing = true;
        self.chat_scroll.scroll_to_bottom();
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(TYPING_MS))
                .await;
            let _ = this.update(cx, |app, cx| {
                let reply = format!(
                    "Echo: “{text}”. The planner is not wired to pusherd yet, so nothing was scheduled."
                );
                app.store.push(sid, false, &reply, now_secs());
                if app.current == sid {
                    app.messages.push(Message {
                        from_user: false,
                        text: reply.into(),
                        born: Instant::now(),
                    });
                }
                app.typing = false;
                app.chat_scroll.scroll_to_bottom();
                cx.notify();
            });
        })
        .detach();
    }

    fn is_paste(key: &gpui::Keystroke) -> bool {
        key.key == "v"
            && (key.modifiers.control || key.modifiers.platform)
            && !key.modifiers.alt
            && !key.modifiers.shift
    }

    fn on_input_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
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

    fn queue_render(&mut self, cx: &mut Context<Self>) {
        self.start_render(None, cx);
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
                        (project, c.data_dir().join("renders"), format!("ui-media-{}.mp4", ts.as_nanos()))
                    }
                    None => {
                        let project = sample.ok_or("sample project not found (set PUSHER_SAMPLE_PROJECT)")?;
                        (PathBuf::from(project), c.data_dir().join("renders"), format!("ui-sample-{}.mp4", ts.as_secs()))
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
        self.widths.resolve(viewport, self.media.open, self.compact_sidebar, self.focus_mode)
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
                    if self.focus_search_open {
                        self.focus_search_open = false;
                        self.input_focus.focus(window, cx);
                    }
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

    /// Sessions list, shared by the inline, compact, and focus-mode views.
    fn left_panel(&self, now: Instant, width: Option<f32>, cx: &mut Context<Self>) -> Div {
        let clock = now_secs();
        let sessions: Vec<_> = self
            .store
            .ordered_ids()
            .into_iter()
            .filter(|&id| self.store.get(id).is_some_and(|session| self.search.matches(&session.title)))
            .map(|id| self.session_item(id, clock, now, cx))
            .collect();
        let empty = sessions.is_empty();
        let panel = ui::panel();
        let panel = match width {
            Some(width) => panel.w(px(width)).flex_none(),
            None => panel.flex_1().min_w_0(),
        };
        panel
            .h_full()
            .flex()
            .flex_col()
            .p(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(34.0))
                    .px(px(6.0))
                    .child(Self::label("Chats"))
                    .child(self.mini_button("new-chat", "message-square-plus", now, cx, |this, cx| {
                        this.new_session(cx);
                    })),
            )
            .child(self.search_field(cx))
            .child(
                div()
                    .id("sessions")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.0))
                    .overflow_y_scroll()
                    .children(empty.then(|| div().px_2().py_3().text_size(px(13.0))
                        .text_color(muted(0.76)).child(if self.search.text().trim().is_empty() {
                            "No chats yet"
                        } else {
                            "No matching chats"
                        })))
                    .children(sessions),
            )
    }

    fn session_item(&self, id: u64, clock: u64, now: Instant, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(s) = self.store.get(id) else {
            return div().id(SharedString::from(format!("ses-gone-{id}")));
        };
        let sid = SharedString::from(format!("ses-{id}"));
        let m = self.mix(&sid, now);
        let active = self.current == id && self.page == Page::Chat;
        let trailing = if m > 0.35 {
            div()
                .id(SharedString::from(format!("ses-del-{id}")))
                .size(px(24.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(|d| d.bg(hex_a(tokens::ACCENT, 0x30)))
                .child(ui::icon("x", 16.0, rgb(tokens::ACCENT)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        this.delete_session(id, cx);
                    }),
                )
                .into_any_element()
        } else {
            div()
                .flex_none()
                .text_size(px(13.0))
                .text_color(rgb(tokens::LABEL))
                .child(store::relative(clock, s.updated))
                .into_any_element()
        };
        div()
            .id(sid.clone())
            .tab_index(0)
            .focus(|s| s.bg(rgb(tokens::ROW_ACTIVE)))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.0))
            .w_full()
            .h(px(32.0))
            .px(px(12.0))
            .rounded(px(12.0))
            .bg(if active {
                hex_a(tokens::ROW_ACTIVE, 0xff)
            } else {
                hex_a(tokens::ACCENT, (0x14 as f32 * m) as u8)
            })
            .cursor_pointer()
            .on_hover(self.hover_tween(&sid, cx))
            .children(active.then(|| {
                div()
                    .absolute()
                    .left(px(1.0))
                    .top(px(9.0))
                    .bottom(px(9.0))
                    .w(px(3.0))
                    .rounded_full()
                    .bg(rgb(tokens::ACCENT))
            }))
            .child(ui::icon(
                "message-square",
                20.0,
                if active { rgb(tokens::ACCENT) } else { rgb(tokens::ICON_IDLE) },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.0))
                    .text_color(muted(if active { 1.0 } else { 0.82 + 0.1 * m }))
                    .child(s.title.clone()),
            )
            .child(trailing)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.select_session(id, cx);
                this.input_focus.focus(window, cx);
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
            .bg(rgb(tokens::ROW_ACTIVE))
            .border_1()
            .border_color(hex_a(tokens::ACCENT, 0x40))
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
            .child(self.icon_button("rail-media", "folder-open", self.media.open && !self.focus_mode, now, cx, Self::toggle_media))
            .child(div().flex_1())
            .child(div().pb(px(10.0)).child(ui::pulse_dot(
                if self.daemon_online { tokens::MINT } else { tokens::ACCENT_STRONG },
                9.0,
                self.daemon_online,
            )))
    }

    fn nav_item(&self, page: Page, now: Instant, cx: &mut Context<Self>) -> Stateful<Div> {
        let sid = SharedString::from(format!("nav-{}", page.label()));
        let m = self.mix(&sid, now);
        let active = self.page == page;
        div()
            .id(sid.clone())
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
                24.0,
                if active {
                    rgb(tokens::ACCENT)
                } else {
                    tokens::mix_hex(0xa89aa2, tokens::ACCENT, m, 1.0)
                },
            ))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.compact_sidebar = false;
                if !this.focus_mode && window.viewport_size().width.as_f32() < layout::MEDIA_INLINE_MIN {
                    this.media.open = false;
                }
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
        let roomy = vw >= WIDE_BAR_MIN;
        let (label, hue) = if self.daemon_online {
            ("pusherd · connected", tokens::MINT)
        } else {
            ("pusherd · not connected", tokens::ACCENT_STRONG)
        };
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
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(32.0))
                            .px(px(10.0))
                            .rounded(px(12.0))
                            .bg(rgb(tokens::FIELD))
                            .border_1()
                            .border_color(rgb(tokens::PANEL_BORDER))
                            .child(
                                div()
                                    .size(px(24.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.0))
                                    .bg(linear_gradient(
                                        135.0,
                                        linear_color_stop(rgb(tokens::ACCENT), 0.0),
                                        linear_color_stop(rgb(tokens::ACCENT_STRONG), 1.0),
                                    ))
                                    .child(ui::icon("pusher-mark", 20.0, rgb(tokens::BG))),
                            )
                            .children((vw >= 525.0).then(|| div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .child("Pusher"))),
                    )
                    .child(self.studio_pulse(vw < 800.0, cx))
                    .child(self.icon_button("tb-new", "plus", false, now, cx, move |this, cx| {
                        if vw < layout::MEDIA_INLINE_MIN && !this.focus_mode {
                            this.media.open = false;
                        }
                        this.new_session(cx);
                    }))
                    .child(div()
                        .id("workspace-focus-mode")
                        .tab_index(0)
                        .flex_none()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .border_1()
                        .border_color(rgb(tokens::PANEL_BORDER))
                        .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                        .hover(|s| s.bg(rgb(tokens::ROW_ACTIVE)))
                        .text_size(px(12.0))
                        .cursor_pointer()
                        .child(if self.focus_mode { "Exit focus" } else { "Focus" })
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                            app.focus_mode = !app.focus_mode;
                            app.focus_search_open = false;
                            cx.notify();
                        })))
                    .children(show_sidebar_toggle.then(|| {
                        let open = if self.focus_mode { self.focus_search_open } else { self.compact_sidebar };
                        let label = if open { "Close chats" } else { "Find chats" };
                        Self::control("tb-sessions", if vw >= 525.0 { label } else { "" })
                            .aria_label(label)
                            .children((vw < 525.0).then(|| ui::icon(
                                if open { "x" } else { "search" },
                                16.0,
                                rgb(tokens::ACCENT),
                            )))
                            .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                                if app.focus_mode {
                                    app.focus_search_open = !open;
                                } else {
                                    app.compact_sidebar = !open;
                                    if !open {
                                        app.media.open = false;
                                    }
                                }
                                if !open {
                                    app.search_focus.focus(window, cx);
                                } else if app.page == Page::Chat {
                                    app.input_focus.focus(window, cx);
                                }
                                cx.notify();
                            }))
                    }))
                    .children(roomy.then(|| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(16.0))
                            .text_color(muted(0.6))
                            .child(self.page_title())
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .pr(px(10.0))
                            .child(ui::pulse_dot(hue, 8.0, self.daemon_online))
                            .children(roomy.then(|| {
                                div()
                                    .whitespace_nowrap()
                                    .text_size(px(13.0))
                                    .text_color(rgb(hue))
                                    .child(label)
                            })),
                    )
                    .children((!self.daemon_online).then(|| {
                        Self::control("tb-start-daemon", if self.daemon_starting { "Starting…" } else { "Start pusherd" })
                            .aria_label("Start the local pusherd daemon")
                            .opacity(if self.daemon_starting { 0.6 } else { 1.0 })
                            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.start_daemon(cx)))
                    }))
                    .child(self.icon_button("tb-refresh", "refresh-cw", false, now, cx, |this, cx| {
                        this.refreshed_at = Instant::now();
                        this.refresh_media(cx);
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

    /// Launch pusherd detached; the existing 4 s ping notices when it answers.
    pub(crate) fn start_daemon(&mut self, cx: &mut Context<Self>) {
        if self.daemon_starting || self.daemon_online {
            return;
        }
        self.daemon_starting = true;
        let dir = self.client.data_dir();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    daemon_launch::start(&dir)?;
                    // The daemon needs a moment to open its socket.
                    for _ in 0..40 {
                        if client.ping() {
                            return Ok(());
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    Err("pusherd started but did not answer in 10 s; see pusherd.log in the data directory.".to_string())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.daemon_starting = false;
                match outcome {
                    Ok(()) => {
                        app.daemon_online = true;
                        app.push_notice("plug", tokens::MINT, "pusherd started", "The local daemon is running.".into());
                    }
                    Err(reason) => app.push_notice("triangle-alert", tokens::PEACH, "Could not start pusherd", reason),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_appearance(&mut self, settings: appearance::Appearance, cx: &mut Context<Self>) {
        self.appearance = settings;
        self.appearance_save_failed = settings.save(&self.appearance_path).is_err();
        cx.notify();
    }

    fn settings(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let prefs = self.appearance;
        let level = prefs.transparency();
        div()
            .absolute()
            .top(px(tokens::TOP_H + 4.0))
            .right(px(10.0))
            .w(px((width - 20.0).clamp(0.0, 330.0)))
            .occlude()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_xl()
            .border_1()
            .border_color(rgb(tokens::PANEL_BORDER))
            .bg(rgb(tokens::SURFACE))
            .shadow(vec![ui::shadow(0.65, 44.0, 16.0, -8.0)])
            .child(div().flex().items_center().justify_between()
                .child(Self::label("Appearance").text_color(rgb(tokens::TEXT)))
                .child(Self::control("settings-close", "Close").track_focus(&self.settings_close_focus)
                    .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                        app.settings_open = false;
                        app.settings_gear_focus.focus(window, cx);
                        cx.notify();
                    }))))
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
            .children(self.appearance_save_failed.then(|| {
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
        let focused = self.input_focus.is_focused(window);
        self.set_tween("chat-focus", if focused { 1.0 } else { 0.0 }, now);
        self.set_tween("notif-open", if self.notif_open { 1.0 } else { 0.0 }, now);
        let notif_m = self.mix("notif-open", now);

        let frame = Frame {
            now,
            since: now.saturating_duration_since(self.page_since),
        };
        let viewport = window.viewport_size();
        let (vw, vh) = (viewport.width.as_f32(), viewport.height.as_f32());

        let layout = self.workspace_layout(vw);
        let page_t = logic::progress(frame.since, Duration::ZERO, Duration::from_millis(260));
        let content = match self.page {
            Page::Chat => self.chat_view(&frame, focused, layout.composer < 580.0, cx),
            Page::Calendar => self.calendar_view(&frame, cx),
            Page::Posts => self.posts_view(&frame, cx),
            Page::Accounts => self.accounts_view(&frame, layout.composer < 700.0, cx),
            Page::Workspace => self.workspace_view(&frame, cx),
            Page::Decisions => self.decisions_view(&frame, layout.composer < 700.0, cx),
            Page::Studio => self.studio_view(&frame, layout.composer < 700.0, cx),
            Page::Models => self.models_view(&frame, layout.composer < 700.0, cx),
        };

        if self.motion_active(now) {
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
            .children((self.focus_mode && self.focus_search_open).then(|| {
                div()
                    .absolute()
                    .left(px(6.0))
                    .top(px(tokens::TOP_H + 4.0))
                    .bottom(px(6.0))
                    .w(px((vw - 12.0).clamp(0.0, 320.0)))
                    .occlude()
                    .child(self.left_panel(now, None, cx))
            }))
            .children(
                (self.notif_open || notif_m > 0.01).then(|| self.notifications(notif_m, now, cx)),
            )
            .children(self.settings_open.then(|| self.settings(vw, cx)))
    }
}

fn sample_project() -> Option<String> {
    if let Some(p) = std::env::var_os("PUSHER_SAMPLE_PROJECT") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    let fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spike/sample");
    fallback
        .canonicalize()
        .ok()
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned())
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
