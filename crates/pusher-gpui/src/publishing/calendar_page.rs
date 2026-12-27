//! Calendar and the live publishing overview shared with Posts.
mod automation_ui;
mod campaign_form_ui;
mod planner;
mod orbit;
mod recovery_ui;

use crate::decisions::{button, icon_action};
use crate::flow_model::{
    example_slot_now,
    fmt_local, parse_assignments, parse_local_datetime,
};
use crate::overview_model::{self as om, Kind, OvPublish, OvSlot};
use super::automation::Automation;
use super::campaign_model::{self, Campaign};
use super::recovery::{Busy, Recovery};
use crate::posts_page::Thumb;
use crate::studio::{Tone, chip_button, note, now_secs, pill};
use crate::tokens::{self, hex_a, muted};
use crate::{Frame, Page, PusherApp, ui};
use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, Div, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const SHORT: Duration = Duration::from_secs(5);
const STALE: Duration = Duration::from_secs(15);
const BACKGROUND: Duration = Duration::from_secs(60);
/// Removing waits for a campaign that is composing a video.
const REMOVE: Duration = Duration::from_secs(120);

#[derive(Clone, PartialEq)]
pub(crate) enum Load {
    Idle,
    Loading,
    Ready,
    Offline,
    /// The daemon is older than the app and does not know `slots.overview`.
    Unsupported,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum OvField {
    Date,
    Time,
}

pub(crate) struct Overview {
    pub load: Load,
    pub loaded: bool,
    tried_at: Option<Instant>,
    pub slots: Vec<OvSlot>,
    planner: planner::Planner,
    selected: Option<i64>,
    live_publish: HashMap<i64, OvPublish>,
    resched: Option<i64>,
    date: String,
    time: String,
    date_focus: FocusHandle,
    time_focus: FocusHandle,
    pub message: Option<(Tone, String)>,
    pub thumbs: HashMap<String, Thumb>,
    pub thumbing: bool,
    announced: HashSet<i64>,
    failures_told: HashSet<i64>,
    campaigns: Vec<Campaign>,
    campaigns_open: bool,
    campaign: Option<OpenCampaign>,
    form: Option<campaign_form_ui::FormView>,
    forms_opened: u64,
    automation: Automation,
    recovery: Option<Recovery>,
}

struct OpenCampaign {
    id: i64,
    /// `None` until the daemon first answers.
    detail: Option<Result<campaign_model::Detail, String>>,
    /// The `campaign.get` answer behind `detail`, for editing.
    raw: Option<Value>,
    confirm_remove: bool,
    removing: bool,
}

impl Overview {
    pub(crate) fn new(cx: &mut Context<PusherApp>) -> Self {
        Self {
            load: Load::Idle,
            loaded: false,
            tried_at: None,
            slots: vec![],
            planner: planner::Planner::default(),
            selected: None,
            live_publish: HashMap::new(),
            resched: None,
            date: String::new(),
            time: String::new(),
            date_focus: cx.focus_handle().tab_stop(true),
            time_focus: cx.focus_handle().tab_stop(true),
            message: None,
            thumbs: HashMap::new(),
            thumbing: false,
            announced: HashSet::new(),
            failures_told: HashSet::new(),
            campaigns: Vec::new(),
            campaigns_open: false,
            campaign: None,
            form: None,
            forms_opened: 0,
            automation: Automation::default(),
            recovery: None,
        }
    }
}

pub(crate) fn tone_hue(t: Tone) -> u32 {
    match t {
        Tone::Info => tokens::SKY_BLUE,
        Tone::Good => tokens::MINT,
        Tone::Bad => tokens::ACCENT_STRONG,
    }
}

fn tz() -> TimeZone {
    TimeZone::system()
}

fn caption(text: &str) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(muted(0.55))
        .child(text.to_uppercase())
}

fn row(label: &str, value: impl IntoElement) -> Div {
    div()
        .flex()
        .gap(px(8.0))
        .text_size(px(12.5))
        .child(
            div()
                .flex_none()
                .w(px(96.0))
                .text_color(muted(0.55))
                .child(label.to_owned()),
        )
        .child(div().flex_1().min_w_0().child(value))
}

impl PusherApp {
    // ------------------------------------------------------------- loading --

    pub(crate) fn overview_page_opened(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Calendar {
            self.calendar_load_studio(false, cx);
        } else if self.overview.planner.adding {
            self.close_calendar_upload();
        }
        if !matches!(page, Page::Calendar | Page::Posts) {
            return;
        }
        let o = &self.overview;
        if o.load != Load::Loading
            && (o.load != Load::Ready || o.tried_at.is_none_or(|t| t.elapsed() > STALE))
        {
            self.overview_reload(cx);
        }
    }

    /// Keep the overview fresh: while a page that shows it is open, and now and
    /// then in the background so missed slots reach the notices.
    pub(crate) fn start_overview_tick(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if this
                    .update(cx, |app, cx| {
                        let watching =
                            matches!(app.page, Page::Calendar | Page::Posts);
                        let o = &app.overview;
                        let age = o.tried_at.map(|t| t.elapsed());
                        let due = match o.load {
                            Load::Loading => false,
                            Load::Idle => app.daemon_online || watching,
                            Load::Offline | Load::Failed(_) | Load::Unsupported => {
                                app.daemon_online
                                    && age.is_none_or(|a| {
                                        a > if watching { STALE } else { BACKGROUND }
                                    })
                            }
                            Load::Ready => {
                                age.is_none_or(|a| a > if watching { STALE } else { BACKGROUND })
                            }
                        };
                        if due {
                            app.overview_reload(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn overview_reload(&mut self, cx: &mut Context<Self>) {
        self.overview.load = Load::Loading;
        self.overview.tried_at = Some(Instant::now());
        self.automation_load(cx);
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let workspace = client.workspace;
            let (slots, models, campaigns) = cx
                .background_executor()
                .spawn(async move {
                    let slots = client.call("slots.overview", &json!({}), SHORT);
                    let models = if slots.is_ok() {
                        client.call("models.get", &json!({}), SHORT).ok()
                    } else {
                        None
                    };
                    let campaigns = if slots.is_ok() {
                        client.call("campaign.list", &json!({}), SHORT).ok()
                    } else {
                        None
                    };
                    (slots, models, campaigns)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return; // an answer about the workspace the owner just left
                }
                let o = &mut app.overview;
                if let Some(v) = campaigns {
                    o.campaigns = campaign_model::parse(&v);
                    o.campaign = o.campaign.take().filter(|open| o.campaigns.iter().any(|c| c.id == open.id));
                    if let Some(id) = o.campaign.as_ref().map(|c| c.id) {
                        app.campaign_load(id, cx);
                    }
                }
                let o = &mut app.overview;
                match slots {
                    Ok(v) => {
                        o.slots = om::parse_overview(&v);
                        o.loaded = true;
                        o.load = Load::Ready;
                        if let Some(m) = models {
                            crate::flow_model::set_agent_model(crate::flow_model::agent_model_from(&parse_assignments(&m)));
                        }
                        if o.selected
                            .is_some_and(|id| !o.slots.iter().any(|s| s.id == id))
                        {
                            o.selected = None;
                        }
                        app.announce_missed();
                        app.announce_failures();
                        app.overview_make_thumbs(cx);
                    }
                    Err(e) if e.starts_with("connect") => {
                        o.load = Load::Offline;
                        crate::flow_model::set_agent_model(crate::flow_model::AgentModel::Offline);
                    }
                    Err(e) if om::is_unknown_command(&e) => o.load = Load::Unsupported,
                    Err(e) => o.load = Load::Failed(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Tell the owner once per slot that it was missed, wherever they are in the app.
    fn announce_missed(&mut self) {
        let fresh = om::missed(&self.overview.slots)
            .into_iter()
            .filter(|s| !self.overview.announced.contains(&s.id))
            .map(|s| s.id)
            .collect::<Vec<_>>();
        if fresh.is_empty() {
            return;
        }
        self.overview.announced.extend(fresh.iter().copied());
        let body = format!(
            "{} planned post{} did not run because Pusher was not running or publishing was paused. Open Calendar to run, reschedule or discard.",
            fresh.len(),
            if fresh.len() == 1 { "" } else { "s" }
        );
        self.push_notice("triangle-alert", tokens::WARN, "Missed posts", body);
    }

    /// Tell the owner once per failure, wherever they are in the app.
    fn announce_failures(&mut self) {
        let all = om::failures(&self.overview.slots);
        let ids: Vec<i64> = all.iter().map(|(id, _)| *id).collect();
        let fresh = om::untold(&ids, &mut self.overview.failures_told);
        let (title, body) = match fresh.as_slice() {
            [] => return,
            [id] => {
                let why = all.iter().find(|(i, _)| i == id).map_or("", |(_, why)| why.as_str());
                ("Post not published", format!("“{}”: {why}", self.slot_title(*id)))
            }
            many => ("Posts not published", format!("{} posts failed. Open Calendar to see why and decide.", many.len())),
        };
        self.push_notice("circle-x", tokens::ACCENT_STRONG, title, body);
    }

    // ----------------------------------------------------------- campaigns --

    fn toggle_campaign(&mut self, id: i64, cx: &mut Context<Self>) {
        let o = &mut self.overview;
        if o.campaign.take().is_none_or(|c| c.id != id) {
            o.campaign = Some(OpenCampaign { id, detail: None, raw: None, confirm_remove: false, removing: false });
            self.campaign_load(id, cx);
        }
        cx.notify();
    }

    fn confirm_campaign_remove(&mut self, id: i64, on: bool, cx: &mut Context<Self>) {
        if let Some(open) = self.overview.campaign.as_mut().filter(|c| c.id == id) {
            open.confirm_remove = on;
            cx.notify();
        }
    }

    fn campaign_load(&mut self, id: i64, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let workspace = client.workspace;
            let reply = cx
                .background_executor()
                .spawn(async move {
                    let mut reply = client.call("campaign.get", &json!({"id": id, "limit": 500}), SHORT)?;
                    if let Ok(t) = client.call("template.get", &json!({"id": reply["template_id"]}), SHORT) {
                        reply["template_name"] = t["name"].clone();
                    }
                    Ok::<_, String>(reply)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                let accounts: Vec<(i64, &str)> = app.calendar_accounts().iter().map(|a| (a.id, a.handle.as_str())).collect();
                let raw = reply.as_ref().ok().cloned();
                let detail = reply.and_then(|v| campaign_model::detail(&v, &accounts).ok_or_else(|| "The daemon's answer could not be read.".to_owned()));
                if let Some(open) = app.overview.campaign.as_mut().filter(|c| c.id == id) {
                    open.detail = Some(detail);
                    open.raw = raw;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn campaign_remove(&mut self, id: i64, name: String, cancel: bool, cx: &mut Context<Self>) {
        let Some(open) = self.overview.campaign.as_mut().filter(|c| c.id == id && !c.removing) else {
            return;
        };
        open.removing = true;
        self.overview.message = Some((Tone::Info, "Remove…".into()));
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let workspace = client.workspace;
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("campaign.remove", &json!({"id": id, "cancel_future": cancel}), REMOVE) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                let o = &mut app.overview;
                match reply {
                    Ok(v) => {
                        o.message = Some((Tone::Good, campaign_model::removed(&name, cancel, &v)));
                        o.campaigns.retain(|c| c.id != id);
                        o.form = o.form.take().filter(|f| !f.edits(id));
                        o.campaign = o.campaign.take().filter(|c| c.id != id);
                        app.overview_reload(cx);
                    }
                    Err(e) => {
                        o.message = Some((Tone::Bad, format!("Remove failed: {e}")));
                        if let Some(open) = o.campaign.as_mut().filter(|c| c.id == id) {
                            open.removing = false;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Show a campaign's post in the calendar, whatever period and filters are on.
    fn show_slot(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(slot) = self.overview.slots.iter().find(|s| s.id == id) else {
            return;
        };
        self.overview.planner = planner::Planner {
            focus: om::local_date(slot.at, &tz()),
            cancelled: om::kind(&slot.state) == Kind::Cancelled,
            ..Default::default()
        };
        self.overview.selected = None;
        self.select_slot(id, cx);
    }

    // ------------------------------------------------------------- actions --

    fn slot_title(&self, id: i64) -> String {
        self.overview
            .slots
            .iter()
            .find(|s| s.id == id)
            .map_or_else(|| format!("Post #{id}"), om::display_title)
    }

    /// One daemon command about a slot; then a clear message and a reload.
    fn slot_call(
        &mut self,
        name: &'static str,
        body: Value,
        what: &'static str,
        done: String,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        self.overview.message = Some((Tone::Info, format!("{what}…")));
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call(name, &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(_) => {
                        app.overview.message = Some((Tone::Good, done));
                        app.overview.resched = None;
                        app.overview_reload(cx);
                    }
                    Err(e) if om::is_unknown_command(&e) => {
                        app.overview.message = Some((Tone::Bad, format!("{what} failed: this pusherd is older than the app and does not know “{name}”. Restart it with the current build.")));
                    }
                    Err(e) => app.overview.message = Some((Tone::Bad, format!("{what} failed: {e}"))),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn slot_run_now(&mut self, id: i64, cx: &mut Context<Self>) {
        let at = now_secs() + 120;
        let zone = tz();
        let Ok(t) = jiff::Timestamp::from_second(at) else {
            return;
        };
        let hour = t.to_zoned(zone.clone()).hour();
        let done = format!(
            "“{}” runs now: it is planned for {} and Pusher creates it from here.",
            self.slot_title(id),
            fmt_local(at, &zone)
        );
        self.slot_call(
            "slot.run_now",
            json!({ "id": id, "at": at, "local_hour": hour }),
            "Run now",
            done,
            cx,
        );
    }

    fn slot_reschedule(&mut self, id: i64, cx: &mut Context<Self>) {
        let zone = tz();
        match parse_local_datetime(&self.overview.date, &self.overview.time, &zone) {
            Err(e) => {
                self.overview.message = Some((Tone::Bad, e));
                cx.notify();
            }
            Ok((at, hour)) => {
                let done = format!(
                    "“{}” is rescheduled for {}.",
                    self.slot_title(id),
                    fmt_local(at, &zone)
                );
                self.slot_call(
                    "slot.reschedule",
                    json!({ "id": id, "at": at, "local_hour": hour }),
                    "Reschedule",
                    done,
                    cx,
                );
            }
        }
    }

    fn slot_discard(&mut self, id: i64, cx: &mut Context<Self>) {
        let done = format!(
            "“{}” was discarded. It will not run or be posted.",
            self.slot_title(id)
        );
        self.slot_call("slot.discard", json!({ "id": id }), "Discard", done, cx);
    }

    fn slot_cancel(&mut self, id: i64, cx: &mut Context<Self>) {
        let done = format!("“{}” was cancelled.", self.slot_title(id));
        self.slot_call("slot.cancel", json!({ "id": id }), "Cancel", done, cx);
    }

    fn slot_auto_off(&mut self, id: i64, cx: &mut Context<Self>) {
        let done = format!(
            "“{}” will not post by itself. You publish it from Flow.",
            self.slot_title(id)
        );
        self.slot_call(
            "slot.set_auto_publish",
            json!({ "id": id, "auto_publish": null }),
            "Turn off auto-publish",
            done,
            cx,
        );
    }

    fn toggle_resched(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview.resched == Some(id) {
            self.overview.resched = None;
        } else {
            let zone = tz();
            let at = self
                .overview
                .slots
                .iter()
                .find(|s| s.id == id)
                .map_or_else(now_secs, |s| s.at);
            let tomorrow = fmt_local(now_secs() + 86_400, &zone);
            self.overview.date = tomorrow.chars().take(10).collect();
            self.overview.time = om::local_hm(at, &zone);
            let f = self.overview.date_focus.clone();
            window.focus(&f, cx);
        }
        cx.notify();
    }

    fn select_slot(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.overview.selected == Some(id) {
            self.overview.selected = None;
            cx.notify();
            return;
        }
        self.overview.selected = Some(id);
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(
                    async move { client.call("publish.status", &json!({ "slot_id": id }), SHORT) },
                )
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Some(p) = reply.ok().and_then(|v| om::parse_publish_status(&v)) {
                    app.overview.live_publish.insert(id, p);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn on_overview_key(
        &mut self,
        field: OvField,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let command = key.modifiers.control || key.modifiers.platform;
        if key.modifiers.alt || key.key == "tab" {
            return;
        }
        let max: usize = match field {
            OvField::Date => 10,
            OvField::Time => 5,
        };
        let paste = if key.key == "v" && command {
            cx.read_from_clipboard().and_then(|i| i.text())
        } else {
            None
        };
        if command && paste.is_none() {
            return;
        }
        let target = match field {
            OvField::Date => &mut self.overview.date,
            OvField::Time => &mut self.overview.time,
        };
        let push = |t: &mut String, text: &str| {
            let room = max.saturating_sub(t.chars().count());
            t.extend(
                text.chars()
                    .filter(|c| !c.is_control() && !c.is_whitespace())
                    .take(room),
            );
        };
        match (key.key.as_str(), paste) {
            (_, Some(text)) => push(target, &text),
            ("enter", _) => {}
            ("backspace", _) => {
                target.pop();
            }
            ("escape", _) => return,
            (_, _) => match key.key_char.as_deref() {
                Some(text) => push(target, text),
                None => return,
            },
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    // --------------------------------------------------------------- views --

    fn ov_field(
        &self,
        field: OvField,
        id: &'static str,
        label: &str,
        value: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let focus = match field {
            OvField::Date => self.overview.date_focus.clone(),
            OvField::Time => self.overview.time_focus.clone(),
        };
        let on_focus = focus.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(muted(0.7))
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .id(id)
                    .aria_label(label.to_owned())
                    .track_focus(&focus)
                    .flex()
                    .items_start()
                    .px(px(10.0))
                    .py(px(7.0))
                    .min_h(px(32.0))
                    .rounded_md()
                    .bg(rgb(tokens::SURFACE))
                    .border_1()
                    .border_color(hex_a(tokens::TEXT, 0x32))
                    .focus(|st| st.border_color(rgb(tokens::ACCENT)))
                    .cursor(CursorStyle::IBeam)
                    .text_size(px(13.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, window, cx| window.focus(&on_focus, cx)),
                    )
                    .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| {
                        app.on_overview_key(field, e, window, cx)
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .w_full()
                            .text_color(if value.is_empty() {
                                muted(0.4)
                            } else {
                                rgb(tokens::TEXT)
                            })
                            .child(if value.is_empty() {
                                placeholder.to_owned()
                            } else {
                                value.to_owned()
                            }),
                    ),
            )
    }

    /// The notice that stands in for a page when the daemon cannot answer.
    pub(crate) fn overview_gate(&self, what: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = &self.overview;
        let (title, body): (&str, String) = match &o.load {
            Load::Offline => (
                "pusherd is not running",
                format!("Retry when the local service is ready to load {what}."),
            ),
            Load::Unsupported => (
                "This pusherd is older than the app",
                format!(
                    "It does not know “slots.overview”, so {what} cannot be shown. Restart pusherd with the current build, then retry."
                ),
            ),
            Load::Failed(e) => ("Could not load", e.clone()),
            Load::Idle | Load::Loading if !o.loaded => {
                return Some(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.5))
                        .text_color(muted(0.6))
                        .child("Loading…")
                        .into_any_element(),
                );
            }
            _ => return None,
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .p(px(24.0))
                .child(ui::icon_tile("plug", 54.0, tokens::ACCENT))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .max_w(px(420.0))
                        .text_center()
                        .text_size(px(12.5))
                        .text_color(muted(0.7))
                        .child(body),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(icon_action("overview-retry", "refresh-cw", "Retry loading posts").on_click(
                            cx.listener(|app, _: &ClickEvent, _, cx| app.overview_reload(cx)),
                        )),
                )
                .into_any_element(),
        )
    }

    /// Run now / Reschedule / Discard for a slot that did not run. The date and
    /// time fields are scoped to the selected post.
    fn decision_row(&self, s: &OvSlot, cx: &mut Context<Self>) -> Div {
        let id = s.id;
        let o = &self.overview;
        let open = o.resched == Some(id);
        let mut out = div().flex().flex_col().gap(px(8.0)).child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    button(SharedString::from(format!("run-now-{id}")), "Run now", true).on_click(
                        cx.listener(move |app, _: &ClickEvent, _, cx| app.slot_run_now(id, cx)),
                    ),
                )
                .child(
                    button(
                        SharedString::from(format!("resched-{id}")),
                        if open { "Close" } else { "Reschedule…" },
                        false,
                    )
                    .on_click(cx.listener(
                        move |app, _: &ClickEvent, window, cx| app.toggle_resched(id, window, cx),
                    )),
                )
                .child(
                    button(
                        SharedString::from(format!("discard-{id}")),
                        "Discard",
                        false,
                    )
                    .on_click(
                        cx.listener(move |app, _: &ClickEvent, _, cx| app.slot_discard(id, cx)),
                    ),
                ),
        );
        if open {
            let example = example_slot_now();
            out = out.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(10.0))
                    .child(div().w(px(150.0)).child(self.ov_field(
                        OvField::Date,
                        "resched-date",
                        "Date (your time)",
                        &o.date,
                        &example.0,
                        cx,
                    )))
                    .child(div().w(px(110.0)).child(self.ov_field(
                        OvField::Time,
                        "resched-time",
                        "Time",
                        &o.time,
                        &example.1,
                        cx,
                    )))
                    .child(
                        button(
                            SharedString::from(format!("resched-go-{id}")),
                            "Reschedule",
                            true,
                        )
                        .on_click(cx.listener(
                            move |app, _: &ClickEvent, _, cx| app.slot_reschedule(id, cx),
                        )),
                    ),
            );
        }
        out
    }

    fn slot_details(&self, s: &OvSlot, zone: &TimeZone, cx: &mut Context<Self>) -> Div {
        let id = s.id;
        let kind = om::kind(&s.state);
        let (label, _, state_hue) = om::state_label(&s.state);
        let hue = om::account_hue(&s.account);
        let publish = self.overview.live_publish.get(&id).or(s.publish.as_ref());
        let file = if s.output.is_empty() {
            "Not created yet."
        } else if s.output_exists {
            "The video file is ready."
        } else if matches!(kind, Kind::Ready | Kind::SentToInbox | Kind::Published) {
            "The video file is missing from disk."
        } else {
            "Not created yet."
        };
        let video = [s.variant_title.as_str(), s.template_name.as_str()]
            .iter()
            .filter(|t| !t.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" · ");
        let publishing: AnyElement = match publish {
            Some(p) => {
                let failed = p.status == "failed";
                div()
                    .text_color(if failed {
                        rgb(tokens::ACCENT_STRONG)
                    } else {
                        rgb(tokens::TEXT)
                    })
                    .child(om::publish_words(p))
                    .into_any_element()
            }
            None => div()
                .text_color(muted(0.7))
                .child("No publishing attempt yet.")
                .into_any_element(),
        };
        let auto = match &s.auto_publish {
            Some(a) => om::auto_words(a),
            None => "Off. You publish it yourself from Flow.".to_owned(),
        };
        let can_cancel = matches!(kind, Kind::Planned | Kind::Ready | Kind::SentToInbox);
        let can_turn_off = s.auto_publish.is_some() && matches!(kind, Kind::Planned | Kind::Ready);
        let decide = matches!(kind, Kind::Failed | Kind::Missed);
        let mut actions = div().flex().flex_wrap().gap(px(8.0));
        if can_turn_off {
            actions = actions.child(
                button(
                    SharedString::from(format!("auto-off-{id}")),
                    "Turn off auto-publish",
                    false,
                )
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.slot_auto_off(id, cx))),
            );
        }
        if can_cancel {
            actions = actions.child(
                button(
                    SharedString::from(format!("cancel-{id}")),
                    "Cancel post",
                    false,
                )
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.slot_cancel(id, cx))),
            );
        }
        actions = actions
            .child(
                icon_action(SharedString::from(format!("open-flow-{id}")), "flow", "Open Flow")
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.go(Page::Studio, cx))),
            )
            .child(
                icon_action(SharedString::from(format!("close-{id}")), "x", "Close post details").on_click(
                    cx.listener(|app, _: &ClickEvent, _, cx| {
                        app.overview.selected = None;
                        cx.notify();
                    }),
                ),
            );
        ui::panel()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.0))
            .p(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(om::display_title(s)),
                    )
                    .child(pill(label, state_hue)),
            )
            .child(row(
                "Account",
                div().text_color(rgb(hue)).child(s.account.clone()),
            ))
            .child(row(
                "When",
                format!("{} (your time)", fmt_local(s.at, zone)),
            ))
            .children(s.reason.clone().map(|r| row("Reason", r)))
            .children((!video.is_empty()).then(|| row("Video", video)))
            .child(row("File", file))
            .child(row("Auto-publish", auto))
            .child(row("Publishing", publishing))
            .child(crate::metrics::numbers(&s.metrics))
            .children(decide.then(|| self.decision_row(s, cx)))
            .child(actions)
    }
}
