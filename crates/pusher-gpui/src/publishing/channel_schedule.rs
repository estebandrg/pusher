//! The upload-plan rails under the chat. Everything shown here is what pusherd
//! reports in `slots.overview`; scheduling happens through the agent or the
//! Calendar, never from a local file.

#[path = "channel_schedule/model.rs"]
mod model;

use crate::{Page, PusherApp, tokens, ui};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, PathBuilder, ScrollHandle, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, div, point, px, rgb,
};
use model::Slot;
use std::time::Duration;

const WAITING: u32 = 0xffcc72;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    Strip,
    Graph,
}

pub(crate) struct ChannelSchedule {
    panel: Panel,
    toggle: FocusHandle,
    graph: FocusHandle,
    graph_scroll: ScrollHandle,
    pulse_focus: FocusHandle,
    local_clock: jiff::Zoned,
}

impl ChannelSchedule {
    pub(crate) fn new(cx: &mut Context<PusherApp>) -> Self {
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(15)).await;
                let local = cx.background_executor().spawn(async { jiff::Zoned::now() }).await;
                if app.update(cx, |app, cx| {
                    let clock = &mut app.channel_schedule.local_clock;
                    let changed_day = clock.date() != local.date();
                    *clock = local;
                    if changed_day {
                        cx.notify();
                    }
                }).is_err() {
                    break;
                }
            }
        }).detach();
        Self {
            panel: Panel::Strip,
            toggle: cx.focus_handle().tab_stop(true),
            graph: cx.focus_handle().tab_stop(true),
            graph_scroll: ScrollHandle::new(),
            pulse_focus: cx.focus_handle().tab_stop(true),
            local_clock: jiff::Zoned::now(),
        }
    }
}

type Plan = Result<Vec<Slot>, String>;

impl PusherApp {
    /// The daemon's slots, or why they are not known.
    fn upload_plan(&self) -> Plan {
        use crate::calendar_page::Load;
        let o = &self.overview;
        if !o.loaded {
            return Err(match &o.load {
                Load::Offline => "pusherd is not running, so the plan is not known.".to_owned(),
                Load::Failed(e) => format!("Could not read the plan: {e}"),
                Load::Unsupported => "This pusherd does not report slots yet.".to_owned(),
                _ => "Loading the plan from pusherd…".to_owned(),
            });
        }
        Ok(model::from_overview(&o.slots, self.channel_schedule.local_clock.time_zone()))
    }

    fn upload_pulse(&self, plan: &Plan) -> Option<model::Pulse> {
        model::pulse(plan.as_ref().ok().map(Vec::as_slice), &self.channel_schedule.local_clock.date().to_string())
    }

    pub(crate) fn studio_pulse(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let plan = self.upload_plan();
        let pulse = self.upload_pulse(&plan);
        let (uploaded, waiting) = pulse.map_or((None, None), |p| (Some(p.uploaded_today), Some(p.waiting)));
        let description = match (uploaded, waiting) {
            (Some(done), Some(left)) => format!("Upload plan summary: {done} published today, {left} waiting. Open upload plan."),
            _ => "Upload plan summary unavailable. Open upload plan for details.".to_owned(),
        };
        div().id("studio-pulse").aria_label(description).track_focus(&self.channel_schedule.pulse_focus)
            .flex_none().flex().items_center().h(px(28.0)).px_1().gap(px(if compact { 5.0 } else { 8.0 }))
            .rounded_md().border_1().border_color(tokens::tint(0x00)).cursor_pointer()
            .hover(|s| s.bg(tokens::tint(0x12))).focus(|s| s.border_color(rgb(tokens::LILAC)))
            .child(pulse_counter(uploaded, tokens::ACCENT, "Published today", compact))
            .child(div().flex_none().w(px(1.0)).h(px(12.0)).bg(tokens::tint(0x2a)))
            .child(pulse_counter(waiting, WAITING, "Waiting", compact))
            .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                if app.page != Page::Chat {
                    app.go(Page::Chat, cx);
                }
                app.compact_sidebar = false;
                app.settings_open = false;
                app.notif_open = false;
                if window.viewport_size().width.as_f32() < crate::layout::MEDIA_INLINE_MIN {
                    // A compact media pane would otherwise replace the destination.
                    app.media.open = false;
                }
                app.channel_schedule.panel = Panel::Graph;
                app.channel_schedule.graph_scroll.scroll_to_top_of_item(0);
                window.focus(&app.channel_schedule.graph, cx);
                cx.notify();
            })).into_any_element()
    }

    pub(crate) fn channel_schedule_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let schedule = &self.channel_schedule;
        let plan = self.upload_plan();
        let failed = plan.is_err();
        let slots = plan.as_ref().map(Vec::as_slice).unwrap_or_default();
        let waiting = self.upload_pulse(&plan).map_or(0, |p| p.waiting);
        let panel = schedule.panel;
        let label = match panel {
            Panel::Graph => "Hide upload plan",
            Panel::Strip if failed => "Upload plan unavailable",
            Panel::Strip if slots.is_empty() => "Upload plan · nothing planned",
            Panel::Strip => "Upload plan",
        };
        let header = div().flex().items_center().gap(px(6.0)).flex_none().min_w_0()
            .child(control("upload-plan-toggle", "git-branch", label)
                .flex_1().track_focus(&schedule.toggle)
                .children((panel == Panel::Strip && !failed && !slots.is_empty()).then(|| {
                    div().flex_none().text_color(tokens::muted(0.7)).child(format!("{waiting} waiting"))
                }))
                .child(ui::icon(if panel == Panel::Strip { "chevron-right" } else { "chevron-down" }, 12.0, rgb(tokens::LILAC)))
                .on_click(cx.listener(|app, _: &ClickEvent, window, cx| app.toggle_upload_plan(window, cx))))
            .children((panel == Panel::Graph).then(|| {
                crate::decisions::icon_action("upload-plan-calendar", "calendar", "Open Calendar")
                    .flex_none().on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.go(Page::Calendar, cx)))
            }));
        div().id("upload-plan").flex().flex_col().min_h_0().min_w_0().flex_shrink_1()
            .overflow_hidden().border_t_1().border_color(tokens::tint(0x27))
            .child(header)
            .children((panel == Panel::Graph).then(|| self.upload_graph(&plan, cx)))
            .into_any_element()
    }

    fn toggle_upload_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.channel_schedule;
        s.panel = if s.panel == Panel::Strip { Panel::Graph } else { Panel::Strip };
        window.focus(&s.toggle, cx);
        cx.notify();
    }

    fn upload_graph(&self, plan: &Plan, cx: &mut Context<Self>) -> AnyElement {
        let schedule = &self.channel_schedule;
        let slots = plan.as_ref().map(Vec::as_slice).unwrap_or_default();
        let (lanes, rows) = model::timeline(slots);
        let gutter = 32.0 + lanes.len() as f32 * 14.0;
        let pulse = self.upload_pulse(plan);
        let next = pulse.as_ref().and_then(|p| p.next);
        let summary = match &pulse {
            Some(p) => format!("{} published today · {} waiting", p.uploaded_today, p.waiting),
            None => "Upload plan summary unavailable".into(),
        };
        let next_detail = next.and_then(|i| slots.get(i)).map(|slot| {
            format!("Next waiting: {} · {} · {} {}", slot.title, slot.channel, slot.date, slot.time)
        }).or_else(|| pulse.as_ref().map(|_| "Nothing planned. Ask the agent in this chat to schedule a video, or open Calendar.".into()));
        let details = div().flex_none().flex().flex_col().gap(px(2.0)).px_2().py_1().text_size(px(11.0))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::TEXT)).child(summary))
            .children(next_detail.map(|detail| div().text_color(rgb(WAITING)).child(detail)))
            .child(div().text_color(tokens::muted(0.76)).child("Live from pusherd · change it in Calendar or ask the agent · arrow keys to scroll"))
            .children(plan.as_ref().err()
                .map(|error| div().text_color(rgb(tokens::PEACH)).child(error.clone())));
        let items = rows.iter().enumerate().map(|(index, row)| {
            let active = lanes.iter().enumerate().filter_map(|(i, lane)| {
                (lane.first <= index && index <= lane.last).then_some((i, index == lane.first, index == lane.last))
            }).collect::<Vec<_>>();
            let slot = row.slot;
            let hue = lane_hue(row.lane);
            let slot_index = row.index;
            let is_next = Some(slot_index) == next;
            div().id(("upload-plan-row", slot_index)).flex().items_stretch().min_h(px(48.0))
                .min_w(px(gutter + 170.0)).flex_none()
                .bg(if is_next { tokens::hex_a(WAITING, 0x19) } else { tokens::tint(if index % 2 == 0 { 0x08 } else { 0x03 }) })
                .child(lane_row(gutter, active, row.lane))
                .child(div().flex_1().min_w_0().flex().flex_col().justify_center().py_1().pr_2().whitespace_normal()
                    .child(div().text_size(px(11.0)).text_color(if is_next { rgb(WAITING) } else { tokens::muted(0.82) })
                        .child(format!("{}{}  ·  {}", if is_next { "NEXT · " } else { "" }, slot.date, slot.time)))
                    .child(div().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(hue)).child(slot.channel.clone()))
                    .child(div().text_size(px(12.0)).text_color(rgb(tokens::TEXT)).child(slot.title.clone()))
                    .child(div().text_size(px(11.0)).text_color(if slot.confirmed_day.is_some() { rgb(tokens::ACCENT) } else { tokens::muted(0.7) })
                        .child(slot.state)))
        });
        div().id("upload-plan-timeline").flex().flex_col().min_h_0().min_w_0().max_h(px(214.0)).flex_shrink_1()
            .border_1().border_color(tokens::tint(0x16)).focus(|s| s.border_color(rgb(tokens::LILAC)))
            .track_focus(&schedule.graph).overflow_scroll().track_scroll(&schedule.graph_scroll)
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                let scroll = &app.channel_schedule.graph_scroll;
                let offset = scroll.offset();
                let step = px(36.0);
                let page = scroll.bounds().size.height;
                let target = match event.keystroke.key.as_str() {
                    "left" => point(offset.x + step, offset.y),
                    "right" => point(offset.x - step, offset.y),
                    "up" => point(offset.x, offset.y + step),
                    "down" => point(offset.x, offset.y - step),
                    "pageup" => point(offset.x, offset.y + page),
                    "pagedown" => point(offset.x, offset.y - page),
                    "home" => point(offset.x, px(0.0)),
                    "end" => point(offset.x, -scroll.max_offset().y),
                    "escape" => {
                        window.prevent_default();
                        cx.stop_propagation();
                        app.toggle_upload_plan(window, cx);
                        return;
                    }
                    _ => return,
                };
                let max = scroll.max_offset();
                scroll.set_offset(point(target.x.clamp(-max.x, px(0.0)), target.y.clamp(-max.y, px(0.0))));
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(details).children(items).into_any_element()
    }
}

fn pulse_counter(count: Option<usize>, hue: u32, label: &str, compact: bool) -> Div {
    let color = if count.is_some() { rgb(hue) } else { tokens::muted(0.5) };
    div().flex().items_center().flex_none().gap(px(4.0)).text_size(px(11.0))
        .child(div().size(px(6.0)).rounded_full().bg(color))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color)
            .child(count.map_or_else(|| "—".into(), |count| count.to_string())))
        .children((!compact).then(|| div().text_color(tokens::muted(0.82)).child(label.to_owned())))
}

fn control(id: &'static str, icon: &str, label: &str) -> Stateful<Div> {
    div().id(id).tab_index(0).flex().items_center().min_w_0().gap(px(6.0)).h(px(32.0)).px_2()
        .rounded_md().border_1().border_color(tokens::tint(0x00)).text_size(px(11.0))
        .text_color(rgb(tokens::TEXT)).cursor_pointer()
        .focus(|s| s.border_color(rgb(tokens::LILAC)))
        .hover(|s| s.bg(tokens::hex_a(tokens::LILAC, 0x1a)))
        .child(ui::icon(icon, 14.0, rgb(tokens::LILAC)))
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()))
}

fn lane_hue(lane: usize) -> u32 {
    const HUES: [u32; 5] = [tokens::ACCENT, tokens::SKY_BLUE, tokens::MINT, tokens::PEACH, tokens::LILAC];
    HUES[lane % HUES.len()]
}

/// Time runs down the trunk. Each colored lane forks at its first slot and
/// rejoins at its last; the ring on that lane marks an actual planned slot.
fn lane_row(width: f32, active: Vec<(usize, bool, bool)>, selected: usize) -> Div {
    div().relative().w(px(width)).flex_none().child(canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let height = bounds.size.height.as_f32();
            let y = height / 2.0;
            let x_at = |lane: usize| 26.0 + lane as f32 * 14.0;
            let at = |x, y| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let trunk = 10.0;
            let mut axis = PathBuilder::stroke(px(1.0));
            axis.move_to(at(trunk, 0.0));
            axis.line_to(at(trunk, height));
            if let Ok(path) = axis.build() {
                window.paint_path(path, tokens::muted(0.44));
            }
            // Paint longer connections first so the nearer lanes stay legible.
            for &(lane, first, last) in active.iter().rev() {
                let x = x_at(lane);
                let mut branch = PathBuilder::stroke(px(1.5));
                if first {
                    branch.move_to(at(trunk, y - 16.0));
                    branch.cubic_bezier_to(at(x, y - 6.0), at(x, y - 16.0), at(x, y - 12.0));
                } else {
                    branch.move_to(at(x, 0.0));
                }
                if last {
                    branch.line_to(at(x, y + 6.0));
                    branch.cubic_bezier_to(at(trunk, y + 16.0), at(x, y + 12.0), at(x, y + 16.0));
                } else {
                    branch.line_to(at(x, height));
                }
                if let Ok(path) = branch.build() {
                    window.paint_path(path, tokens::hex_a(lane_hue(lane), if lane == selected { 0xe8 } else { 0x78 }));
                }
            }
            let dot = |x, y, radius, hue| gpui::fill(
                gpui::Bounds::new(at(x - radius, y - radius), gpui::size(px(radius * 2.0), px(radius * 2.0))), rgb(hue),
            ).corner_radii(gpui::Corners::all(px(radius)));
            let hue = lane_hue(selected);
            if let Some(&(_, first, last)) = active.iter().find(|(lane, _, _)| *lane == selected) {
                if first {
                    window.paint_quad(dot(trunk, y - 16.0, 2.0, hue));
                }
                if last {
                    window.paint_quad(dot(trunk, y + 16.0, 2.0, hue));
                }
            }
            let x = x_at(selected);
            window.paint_quad(dot(x, y, 4.5, hue));
            window.paint_quad(dot(x, y, 2.2, tokens::PANEL));
        },
    ).absolute().inset_0())
}

