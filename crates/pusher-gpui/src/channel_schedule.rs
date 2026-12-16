//! A local wall-clock plan. Nothing here sends, queues or publishes an upload.

#[path = "channel_schedule/model.rs"]
mod model;

use crate::{PusherApp, tokens, ui};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, PathBuilder, ScrollHandle, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, point, px, rgb,
};
use model::Slot;
use serde_json::{Value, json};
use std::path::PathBuf;

const FIELDS: [(&str, &str); 4] = [
    ("Channel", "Channel name"),
    ("Title", "Upload title"),
    ("Local date", "YYYY-MM-DD"),
    ("Local time", "HH:MM (24-hour)"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Panel {
    #[default]
    Strip,
    Graph,
    Form,
}

struct Plan {
    slots: Vec<Slot>,
    snapshot: Option<Vec<u8>>,
}

impl Plan {
    fn load(path: &std::path::Path) -> Result<Self, String> {
        let snapshot = model::read(path).map_err(|e| format!("Cannot read channel-schedule.json: {e}"))?;
        let slots = match &snapshot {
            Some(bytes) => decode(bytes).map_err(|e| format!("Invalid channel-schedule.json: {e}. The file was left untouched."))?,
            None => Vec::new(),
        };
        Ok(Self { slots, snapshot })
    }

    fn add(&mut self, path: &std::path::Path, slot: Slot) -> Result<(), String> {
        let rows: Vec<Value> = self.slots.iter().chain(std::iter::once(&slot)).map(|s| {
            json!({"channel": s.channel, "title": s.title, "date": s.date, "time": s.time})
        }).collect();
        let bytes = serde_json::to_vec_pretty(&json!({"version": 1, "slots": rows}))
            .map_err(|e| format!("Cannot encode upload plan: {e}"))?;
        model::save(path, self.snapshot.as_deref(), &bytes)
            .map_err(|e| format!("Cannot save channel-schedule.json: {e}"))?;
        self.snapshot = Some(bytes);
        self.slots.push(slot);
        Ok(())
    }
}

fn decode(bytes: &[u8]) -> Result<Vec<Slot>, String> {
    let root: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let root = root.as_object().ok_or("expected an object")?;
    if root.len() != 2 || root.get("version").and_then(Value::as_u64) != Some(1) {
        return Err("unsupported plan format".into());
    }
    root.get("slots").and_then(Value::as_array).ok_or("expected a slots list")?
        .iter().enumerate().map(|(i, row)| {
            let row = row.as_object().filter(|r| r.len() == 4)
                .ok_or_else(|| format!("slot {}: expected channel, title, date and time", i + 1))?;
            let field = |key: &str| row.get(key).and_then(Value::as_str)
                .ok_or_else(|| format!("slot {}: missing or invalid {key}", i + 1));
            Slot::new(field("channel")?, field("title")?, field("date")?, field("time")?)
                .map_err(|err| format!("slot {}: {}", i + 1, err.trim_end_matches('.')))
        }).collect()
}

pub(crate) struct ChannelSchedule {
    path: PathBuf,
    plan: Result<Plan, String>,
    panel: Panel,
    draft: [String; 4],
    error: Option<String>,
    toggle: FocusHandle,
    graph: FocusHandle,
    fields: [FocusHandle; 4],
    save: FocusHandle,
    graph_scroll: ScrollHandle,
    form_scroll: ScrollHandle,
    form_focus_subscriptions: Vec<Subscription>,
}

impl ChannelSchedule {
    pub(crate) fn load(path: PathBuf, cx: &mut Context<PusherApp>) -> Self {
        Self {
            plan: Plan::load(&path),
            path,
            panel: Panel::Strip,
            draft: Default::default(),
            error: None,
            toggle: cx.focus_handle().tab_stop(true),
            graph: cx.focus_handle().tab_stop(true),
            fields: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            save: cx.focus_handle().tab_stop(true),
            graph_scroll: ScrollHandle::new(),
            form_scroll: ScrollHandle::new(),
            form_focus_subscriptions: Vec::new(),
        }
    }
}

impl PusherApp {
    pub(crate) fn channel_schedule_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let schedule = &self.channel_schedule;
        let slots = schedule.plan.as_ref().map(|p| p.slots.as_slice()).unwrap_or_default();
        let failed = schedule.plan.is_err();
        let panel = schedule.panel;
        let label = match panel {
            Panel::Form => "Cancel slot",
            Panel::Graph => "Hide upload plan",
            Panel::Strip if failed => "Upload plan unavailable",
            Panel::Strip if slots.is_empty() => "Plan first upload",
            Panel::Strip => "Upload plan",
        };
        let header = div().flex().items_center().gap(px(6.0)).flex_none().min_w_0()
            .child(control("upload-plan-toggle", "git-branch", label)
                .flex_1().track_focus(&schedule.toggle)
                .children((panel == Panel::Strip && !failed && !slots.is_empty()).then(|| {
                    div().flex_none().text_color(tokens::muted(0.7)).child(format!("{} planned", slots.len()))
                }))
                .child(ui::icon(if panel == Panel::Strip { "chevron-right" } else { "chevron-down" }, 12.0, rgb(tokens::LILAC)))
                .on_click(cx.listener(|app, _: &ClickEvent, window, cx| app.toggle_upload_plan(window, cx))))
            .children((panel == Panel::Graph && !failed).then(|| {
                control("upload-plan-add", "plus", "Add slot")
                    .flex_none().on_click(cx.listener(|app, _: &ClickEvent, window, cx| app.open_upload_form(window, cx)))
            }));
        div().id("upload-plan").flex().flex_col().min_h_0().min_w_0().flex_shrink_1()
            .overflow_hidden().border_t_1().border_color(tokens::tint(0x27))
            .child(header)
            .children(match panel {
                Panel::Strip => None,
                Panel::Form => Some(self.upload_form(cx)),
                Panel::Graph => Some(self.upload_graph(slots, cx)),
            })
            .into_any_element()
    }

    fn toggle_upload_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.channel_schedule;
        match s.panel {
            Panel::Strip if s.plan.as_ref().is_ok_and(|p| p.slots.is_empty()) => {
                self.open_upload_form(window, cx);
                return;
            }
            Panel::Strip => s.panel = Panel::Graph,
            Panel::Graph => s.panel = Panel::Strip,
            Panel::Form => {
                s.draft = Default::default();
                s.error = None;
                s.panel = if s.plan.as_ref().is_ok_and(|p| p.slots.is_empty()) { Panel::Strip } else { Panel::Graph };
            }
        }
        window.focus(&s.toggle, cx);
        cx.notify();
    }

    fn open_upload_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.channel_schedule;
        if s.plan.is_err() {
            return;
        }
        if s.form_focus_subscriptions.is_empty() {
            for (index, handle) in s.fields.iter().chain(std::iter::once(&s.save)).enumerate() {
                s.form_focus_subscriptions.push(cx.on_focus(handle, window, move |app, _, cx| {
                    // Row 0 is the form hint; fields and the action follow it.
                    app.channel_schedule.form_scroll.scroll_to_item(index + 1);
                    cx.notify();
                }));
            }
        }
        s.panel = Panel::Form;
        s.form_scroll.scroll_to_item(1);
        window.focus(&s.fields[0], cx);
        cx.notify();
    }

    fn save_upload_slot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.channel_schedule;
        let [channel, title, date, time] = &s.draft;
        let result = Slot::new(channel, title, date, time).map_err(str::to_owned)
            .and_then(|slot| s.plan.as_mut().map_err(|e| e.clone())?.add(&s.path, slot));
        match result {
            Ok(()) => {
                s.error = None;
                s.draft = Default::default();
                s.panel = Panel::Graph;
                window.focus(&s.toggle, cx);
            }
            Err(error) => {
                s.error = Some(error);
                // The error appears immediately after the save button.
                s.form_scroll.scroll_to_item(6);
            }
        }
        cx.notify();
    }

    fn upload_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let schedule = &self.channel_schedule;
        div().id("upload-plan-form").flex().flex_col().min_h_0().min_w_0().max_h(px(236.0))
            .gap(px(4.0)).px(px(5.0)).pb(px(4.0)).overflow_y_scroll().track_scroll(&schedule.form_scroll)
            .child(div().flex_none().text_size(px(11.0)).text_color(tokens::muted(0.76))
                .child("Enter a new or existing channel. Times are local; nothing is published."))
            .children(FIELDS.iter().enumerate().map(|(i, &(label, hint))| {
                let value = &schedule.draft[i];
                div().id(("upload-slot-field", i)).track_focus(&schedule.fields[i])
                    .flex_none().flex().flex_col().gap(px(1.0)).px_2().py_1().min_w_0()
                    .rounded_md().border_1().border_color(tokens::tint(0x32)).bg(rgb(tokens::FIELD))
                    .focus(|s| s.border_color(rgb(tokens::LILAC))).cursor(gpui::CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |app, _, window, cx| window.focus(&app.channel_schedule.fields[i], cx)))
                    .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| app.upload_field_key(i, event, window, cx)))
                    .child(div().text_size(px(10.0)).text_color(rgb(tokens::LILAC)).child(label))
                    .child(div().text_size(px(12.0)).min_w_0().truncate()
                        .text_color(tokens::muted(if value.is_empty() { 0.64 } else { 1.0 }))
                        .child(if value.is_empty() { hint.to_owned() } else { value.clone() }))
            }))
            .child(control("upload-slot-save", "check", "Save planned slot").flex_none()
                .track_focus(&schedule.save).on_click(cx.listener(|app, _: &ClickEvent, window, cx| app.save_upload_slot(window, cx))))
            .children(schedule.error.as_ref().map(|err| div().flex_none().text_size(px(12.0)).text_color(rgb(tokens::PEACH)).child(err.clone())))
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    window.prevent_default();
                    app.toggle_upload_plan(window, cx);
                }
            }))
            .into_any_element()
    }

    fn upload_field_key(&mut self, i: usize, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let modified = key.modifiers.control || key.modifiers.platform;
        let text = if modified && !key.modifiers.alt && key.key == "v" {
            cx.read_from_clipboard().and_then(|item| item.text())
        } else if modified || key.modifiers.alt {
            None
        } else {
            match key.key.as_str() {
                "backspace" => {
                    self.channel_schedule.draft[i].pop();
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "enter" => {
                    window.prevent_default();
                    cx.stop_propagation();
                    if let Some(next) = self.channel_schedule.fields.get(i + 1) {
                        window.focus(next, cx);
                    } else {
                        self.save_upload_slot(window, cx);
                    }
                    return;
                }
                "space" => Some(" ".into()),
                "tab" | "escape" => None,
                _ => key.key_char.clone(),
            }
        };
        if let Some(text) = text {
            let field = &mut self.channel_schedule.draft[i];
            let remaining = 1024usize.saturating_sub(field.chars().count());
            field.extend(text.chars().filter(|c| !c.is_control()).take(remaining));
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn upload_graph(&self, slots: &[Slot], cx: &mut Context<Self>) -> AnyElement {
        let schedule = &self.channel_schedule;
        let (lanes, rows) = model::timeline(slots);
        let gutter = 32.0 + lanes.len() as f32 * 14.0;
        let mut content = div().flex().flex_col().w_full().flex_none().min_w(px(gutter + 142.0));
        content = content.child(div().px_2().py_1().text_size(px(11.0)).text_color(tokens::muted(0.76))
            .child("Local calendar · planned only · arrow keys to scroll"));
        if let Err(error) = &schedule.plan {
            content = content.child(div().px_2().py_1().text_size(px(12.0)).text_color(rgb(tokens::PEACH)).child(error.clone()));
        }
        for (index, row) in rows.iter().enumerate() {
            let active = lanes.iter().enumerate().filter_map(|(i, lane)| {
                (lane.first <= index && index <= lane.last).then_some((i, index == lane.first, index == lane.last))
            }).collect::<Vec<_>>();
            let slot = row.slot;
            let hue = lane_hue(row.lane);
            content = content.child(div().flex().items_stretch().min_h(px(48.0)).flex_none()
                .bg(tokens::tint(if index % 2 == 0 { 0x08 } else { 0x03 }))
                .child(lane_row(gutter, active, row.lane))
                .child(div().flex_1().min_w_0().flex().flex_col().justify_center().py_1().pr_2().whitespace_normal()
                    .child(div().text_size(px(11.0)).text_color(tokens::muted(0.82)).child(format!("{}  ·  {}", slot.date, slot.time)))
                    .child(div().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(hue)).child(slot.channel.clone()))
                    .child(div().text_size(px(12.0)).text_color(rgb(tokens::TEXT)).child(slot.title.clone()))));
        }
        div().id("upload-plan-timeline").min_h_0().min_w_0().max_h(px(214.0)).flex_shrink_1()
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
            .child(content).into_any_element()
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn plan_round_trips_and_invalid_file_is_left_untouched() {
        let dir = std::env::temp_dir().join(format!("pusher-channel-json-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { fs::remove_dir_all(&self.0).unwrap(); }
        }
        let folder = Fixture(dir);
        let path = folder.0.join("channel-schedule.json");
        let mut plan = Plan::load(&path).unwrap();
        assert!(plan.slots.is_empty());
        assert!(!path.exists());
        let slot = Slot::new("Travel", "Local \"night\" cuts", "2028-02-29", "23:00").unwrap();
        plan.add(&path, slot.clone()).unwrap();
        assert_eq!(Plan::load(&path).unwrap().slots, [slot.clone()]);
        let malformed = br#"{"version":1,"slots":[{"channel":"A","title":"C","date":"2028-02-30","time":"23:00"}]}"#;
        fs::write(&path, malformed).unwrap();
        assert!(Plan::load(&path).err().unwrap().contains("slot 1"));
        assert!(plan.add(&path, slot.clone()).is_err());
        assert_eq!(plan.slots, [slot]);
        assert_eq!(fs::read(&path).unwrap(), malformed);
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);
    }
}
