//! The five page views.

#[path = "chat_stage.rs"]
mod chat_stage;

use crate::logic;
use crate::tokens::{self, hex_a, muted};
use crate::ui::{self, glass_card, icon, icon_tile, section_header};
use crate::{Frame, PusherApp, reveal};
use gpui::{
    AnyElement, Animation, AnimationExt as _, ClickEvent, Context, CursorStyle, Div, FontWeight,
    MouseButton, div, linear_color_stop, linear_gradient, prelude::*, px,
    relative, rgb,
};
use std::time::Duration;

/// Scrollable page body with standard padding.
fn page_body(id: &'static str) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_1()
        .min_h_0()
        .flex_col()
        .gap_4()
        .p_5()
        .overflow_y_scroll()
}

impl PusherApp {
    // ---------------------------------------------------------------- Chat --

    pub(crate) fn chat_view(
        &self, f: &Frame, focused: bool, compact: bool, cx: &mut Context<Self>,
    ) -> AnyElement {
        let reduced_motion = cx.reduce_motion() || std::env::var_os("PUSHER_REDUCED_MOTION")
            .is_some_and(|value| value == "1");
        // Hide only the synthetic opening message, not real transcript content.
        let messages = match self.messages.as_slice() {
            [first, rest @ ..] if !first.from_user && first.text.as_ref() == crate::GREETING => rest,
            messages => messages,
        };
        let fresh = messages.is_empty() && !self.typing;
        let mut rows: Vec<AnyElement> = Vec::new();
        for m in messages {
            let bubble = if m.from_user {
                div()
                    .max_w(px(560.0))
                    .px_4()
                    .py_3()
                    .rounded_2xl()
                    .rounded_br(px(6.0))
                    .bg(linear_gradient(
                        135.0,
                        linear_color_stop(rgb(tokens::ACCENT), 0.0),
                        linear_color_stop(rgb(0xee7f93), 1.0),
                    ))
                    .shadow(vec![ui::glow_shadow(tokens::ACCENT, 0.30, 26.0)])
                    .text_size(px(14.0))
                    .text_color(rgb(tokens::BG))
                    .child(m.text.clone())
            } else {
                glass_card()
                    .max_w(px(560.0))
                    .px_4()
                    .py_3()
                    .rounded_2xl()
                    .rounded_bl(px(6.0))
                    .text_size(px(14.0))
                    .child(m.text.clone())
            };
            let row = if m.from_user {
                div().flex().justify_end().w_full().child(bubble)
            } else {
                div()
                    .flex()
                    .items_end()
                    .gap_3()
                    .w_full()
                    .child(Self::chat_avatar())
                    .child(bubble)
            };
            rows.push(row.into_any_element());
        }
        if self.typing {
            rows.push(self.typing_row(reduced_motion).into_any_element());
        }
        if let Some(card) = self.plan_card(cx) {
            rows.push(card.into_any_element());
        }


        let can_send = !self.typing && (!self.input.trim().is_empty() || !self.media.selected.is_empty());
        let input_line = div().id("chat-draft")
            .aria_label("Chat draft. Enter sends; Shift+Enter inserts a new line.")
            .flex().items_start().gap_1().w_full().min_w_0().min_h(px(32.0))
            .py_1().text_size(px(14.0)).cursor(CursorStyle::IBeam)
            .track_focus(&self.input_focus)
            .on_mouse_down(MouseButton::Left, cx.listener(|app, _, window, cx| {
                window.focus(&app.input_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::on_input_key))
            .children(focused.then(|| div().mt(px(2.0)).flex_none().w(px(2.0))
                .h(px(17.0)).rounded_full().bg(rgb(tokens::ACCENT))))
            .child(div().id("chat-draft-scroll").min_w_0().flex_1().max_h(px(112.0))
                .overflow_y_scroll().track_scroll(&self.draft_scroll)
                .whitespace_normal()
                .text_color(if self.input.is_empty() { muted(0.75) } else { rgb(tokens::TEXT).into() })
                .child(if self.input.is_empty() {
                    "Write a note…".into()
                } else if self.input.ends_with('\n') {
                    // Keep the last blank line visible so Shift+Enter gives feedback.
                    format!("{}\u{200b}", self.input)
                } else {
                    self.input.clone()
                }));

        let attach = chat_stage::face_button("chat-open-library")
            .aria_label(if self.media.open { "Close media library" } else { "Open media library" })
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_media(cx)))
            .child(chat_stage::paperclip())
            .child(div().text_size(px(12.0)).child("Media"));

        let send = chat_stage::face_button_base("chat-send")
            .aria_label("Send note")
            .size(px(36.0)).rounded_full()
            .bg(rgb(if can_send { 0xff9db9 } else { 0x49313c }))
            .hover(move |style| style.bg(rgb(if can_send { 0xffb8cb } else { 0x49313c })))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.submit(cx)))
            .child(icon("arrow-up", 19.0, rgb(if can_send { tokens::BG } else { tokens::TEXT })));

        let card = div().flex().flex_col().flex_none().gap_2()
            .w(relative(if compact { 0.94 } else { 0.83 })).max_w(px(900.0)).min_w_0()
            .px_3().pt_3().pb_2().rounded_xl().border_1()
            .border_color(hex_a(if focused { tokens::ACCENT } else { tokens::TEXT }, if focused { 0xa0 } else { 0x32 }))
            .bg(hex_a(0x21151d, 0xee))
            .shadow(vec![ui::shadow(0.32, 24.0, 8.0, -4.0)])
            .children((!self.media.selected.is_empty()).then(|| {
                div().flex().flex_wrap().items_center().gap_2().text_size(px(12.0))
                    .child(div().flex_1().min_w_0().text_color(muted(0.85))
                        .child(format!("References: {}", self.media.references().replace('\n', ", "))))
                    .child(self.render_selected_button("chat-render-selected", cx)
                        .tab_index(0).border_1().border_color(hex_a(tokens::TEXT, 0x30))
                        .focus(|s| s.border_color(rgb(tokens::ACCENT))))
            }))
            .child(input_line)
            .child(div().flex().items_center().gap_1().w_full()
                .child(attach)
                .child(chat_stage::LocalMode {
                    session: self.current,
                    status: if self.daemon_online { "pusherd is connected. Ask for posts in plain words; you review the proposed slots before anything is scheduled." }
                        else { "pusherd is not running, so the planner cannot answer. Start it from the top bar." },
                })
                .child(div().flex_1())
                .child(send));

        let stage = if fresh {
            div().flex().flex_col().flex_1().min_h_0().items_center().justify_center()
                .child(chat_stage::Lockup { elapsed: f.since, compact })
                .child(div().h(relative(0.18)).flex_none())
                .into_any_element()
        } else {
            div().id("chat-messages").flex().flex_1().min_h_0().flex_col().gap_4()
                .px(px(if compact { 12.0 } else { 24.0 })).pt_4().pb_3()
                .overflow_y_scroll().track_scroll(&self.chat_scroll).children(rows)
                .into_any_element()
        };

        div().flex().flex_1().min_h_0().min_w_0().flex_col()
            .child(stage)
            .child(div().flex().justify_center().flex_none().w_full().pt_2().pb_4().child(card))
            .child(self.channel_schedule_view(cx))
            .into_any_element()
    }

    fn chat_avatar() -> Div {
        div().size(px(30.0)).flex_none().flex().items_center().justify_center()
            .child(icon("pusher-mark", 18.0, rgb(tokens::ACCENT)))
    }

    fn typing_row(&self, reduced_motion: bool) -> Div {
        let dots: Vec<_> = (0..3usize)
            .map(|i| {
                let dot = div()
                    .size(px(8.0))
                    .rounded_full()
                    .bg(rgb(tokens::ACCENT));
                if reduced_motion {
                    dot.into_any_element()
                } else {
                    dot.with_animation(
                        ("typing-dot", i),
                        Animation::new(Duration::from_millis(1100))
                            .repeat()
                            .with_max_fps(30.0),
                        move |el, d| {
                            let b = logic::bounce(d, i, 3);
                            el.relative().top(px(-6.0 * b)).opacity(0.45 + 0.55 * b)
                        },
                    ).into_any_element()
                }
            })
            .collect();
        div()
            .flex()
            .items_end()
            .gap_3()
            .child(Self::chat_avatar())
            .child(
                glass_card()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px_4()
                    .py(px(16.0))
                    .rounded_2xl()
                    .rounded_bl(px(6.0))
                    .children(dots),
            )
    }

    // ----------------------------------------------------------- Workspace --

    /// Only real things: the media library and what the daemon says each role uses.
    pub(crate) fn workspace_view(&self, f: &Frame, cx: &mut Context<Self>) -> AnyElement {
        let o = &self.overview;
        let roles: Vec<AnyElement> = o
            .roles
            .iter()
            .enumerate()
            .map(|(i, (role, label))| {
                let assigned = o.assignments.iter().find(|a| &a.role == role);
                let (text, hue) = match assigned {
                    Some(a) => (format!("{} · {}", a.provider, a.model), tokens::MINT),
                    None => ("No model assigned yet".to_string(), tokens::ACCENT),
                };
                let card = glass_card()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_4()
                    .child(icon_tile("cpu", 42.0, hue))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(14.5)).font_weight(FontWeight::BOLD).child(label.clone()))
                            .child(div().text_size(px(12.5)).text_color(if assigned.is_some() { muted(0.85) } else { muted(0.5) }).child(text)),
                    );
                reveal(div().child(self.lift_card(card, format!("role-{i}"), f.now, cx)), f.t(2 + i)).into_any_element()
            })
            .collect();
        let models: AnyElement = if o.models_known {
            div().flex().flex_col().gap_3().children(roles).into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(div().text_size(px(12.5)).text_color(muted(0.65)).child(match &o.load {
                    crate::calendar_page::Load::Idle | crate::calendar_page::Load::Loading => "Asking pusherd which models each role uses…".to_string(),
                    crate::calendar_page::Load::Offline => "pusherd is not running, so the model assignments are not known.".to_string(),
                    crate::calendar_page::Load::Unsupported => "This pusherd is older than the app. Restart it with the current build.".to_string(),
                    crate::calendar_page::Load::Failed(e) => format!("Could not read the model assignments: {e}"),
                    crate::calendar_page::Load::Ready => "pusherd did not report any model assignments.".to_string(),
                }))
                .children((o.load == crate::calendar_page::Load::Offline).then(|| {
                    crate::decisions::button("workspace-start-daemon", "Start pusherd", true).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.start_daemon(cx)))
                }))
                .into_any_element()
        };
        let link = |id: &'static str, label: &'static str, page: crate::Page, cx: &mut Context<Self>| {
            crate::decisions::button(id, label, false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.go(page, cx)))
        };
        page_body("workspace-scroll")
            .child(section_header("decisions", "Marketing memory", "local to this workspace"))
            .child(div().flex().items_center().gap_2()
                .child(div().min_w_0().flex_1().text_size(px(13.0)).text_color(muted(0.75))
                    .child("Keep audience notes, brand voice and campaign decisions here."))
                .child(link("ws-memory", "Open memory", crate::Page::Decisions, cx)))
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(section_header("folder", "Media library", "local files the renderer can pull from"))
                .child(self.workspace_media_button(cx)))
            .child(section_header("cpu", "Models by role", "what each stage uses right now"))
            .child(models)
            .child(section_header("layers", "Go to", "where the work happens"))
            .child(div().flex().flex_wrap().gap_2()
                .child(link("ws-flow", "Flow", crate::Page::Studio, cx))
                .child(link("ws-models", "Models", crate::Page::Models, cx))
                .child(link("ws-calendar", "Calendar", crate::Page::Calendar, cx))
                .child(link("ws-posts", "Posts", crate::Page::Posts, cx)))
            .into_any_element()
    }
}
