//! Desktop composition root. Feature modules own their state transitions and views.

mod assets;
mod studio;
mod chat;
mod design;
mod infrastructure;
mod insights;
mod knowledge;
mod library;
mod publishing;
mod settings;
mod workspace;

use studio::flow_model;
use infrastructure::render_paths::RenderPaths;
use chat::{agent_model, chat_agent, chat_planner, chat_cards, chat_search, composer, mentions, planner_model, store, sidebar};
use design::{logic, postcards, social, tokens, ui};
use infrastructure::{client, daemon_launch, data, frame_log, persist, render_paths};
use insights::{metrics, overview_model};
use knowledge::{decisions, engram};
use library::{drawer, media, thumbs};
use publishing::{calendar_page, channel_schedule, outbox, posts_page};
use settings::appearance;
use workspace::{layout, workspaces};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Chat,
    Calendar,
    Posts,
    Metrics,
    Accounts,
    Decisions,
    Studio,
    Models,
}

/// Sections on the right rail. Chat is not one of them: chats live in the
/// left panel and there will be many.
const RAIL: [Page; 7] = [Page::Calendar, Page::Posts, Page::Metrics, Page::Studio, Page::Models, Page::Accounts, Page::Decisions];

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::Chat => "Chat",
            Page::Calendar => "Calendar",
            Page::Posts => "Posts",
            Page::Metrics => "Metrics",
            Page::Accounts => "Accounts",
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
            blocks: if self.from_user { agent_model::parse_blocks(&composer::sent_ranges(&self.text).0) } else { agent_model::parse_blocks(self.text.as_ref()) },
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
    input: composer::Draft,
    input_focus: FocusHandle,
    drafts: HashMap<u64, (composer::Draft, Vec<PathBuf>)>,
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
        assert!(!RAIL.iter().any(|page| page.label() == "Workspace"));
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
    fn chat_ux_user_text_has_markdown_but_no_card() {
        let user = message(true, "- not a list, just what I typed", None);
        assert!(matches!(user.parsed().blocks.as_slice(), [agent_model::Block::Bullet(_)]) && user.parsed().card.is_none());
        let plain = message(false, "ok", None);
        assert!(plain.parsed().card.is_none());
        assert_eq!(plain.parsed().blocks.len(), 1);
        let broken = message(false, "x", Some(json!({"steps": "nope"})));
        assert!(broken.parsed().card.is_none(), "a card without a job is ignored, not a crash");
    }
}
