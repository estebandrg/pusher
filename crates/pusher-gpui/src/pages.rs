//! The five page views.

#[path = "chat_stage.rs"]
mod chat_stage;

use crate::data::{self, ACCOUNTS, DAYS, POSTS, ROLES};
use crate::logic::{self, compact, count_up, ease_in_out, ease_out, parse_hhmm, progress, time_to_y};
use crate::tokens::{self, hex_a, muted, tint};
use crate::ui::{self, chip, glass_card, icon, icon_tile, section_header, status_chip};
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

fn stat_label(text: &str) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::BOLD)
        .text_color(muted(0.45))
        .child(text.to_uppercase())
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
                    status: if self.daemon_online { "Renderer online · render separately from the media selection." }
                        else { "Renderer offline · media references and chat still work locally." },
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

    // ------------------------------------------------------------ Calendar --

    pub(crate) fn calendar_view(&self, f: &Frame, cx: &mut Context<Self>) -> AnyElement {
        const HOUR_H: f32 = 36.0;
        const START: u32 = 8;
        const END: u32 = 22;
        const GUTTER: f32 = 56.0;
        let grid_h = (END - START) as f32 * HOUR_H;

        let legend: Vec<_> = ACCOUNTS
            .iter()
            .map(|a| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.0))
                    .text_color(muted(0.7))
                    .child(div().size(px(8.0)).rounded_full().bg(rgb(a.color)))
                    .child(a.handle)
            })
            .collect();

        let header_days: Vec<_> = DAYS
            .iter()
            .map(|(name, date, today)| {
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .items_center()
                    .gap(px(3.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if *today { rgb(tokens::ACCENT) } else { muted(0.45).into() })
                            .child(name.to_uppercase()),
                    )
                    .child(
                        div()
                            .size(px(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(*today, |d| {
                                d.bg(linear_gradient(
                                    135.0,
                                    linear_color_stop(rgb(tokens::ACCENT), 0.0),
                                    linear_color_stop(rgb(tokens::ACCENT_STRONG), 1.0),
                                ))
                                .text_color(rgb(tokens::BG))
                                .shadow(vec![ui::glow_shadow(tokens::ACCENT, 0.45, 16.0)])
                            })
                            .child(date.to_string()),
                    )
            })
            .collect();

        let mut hour_lines: Vec<Div> = Vec::new();
        for h in 0..(END - START) {
            hour_lines.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(h as f32 * HOUR_H))
                    .h(px(1.0))
                    .bg(tint(0x0e)),
            );
            hour_lines.push(
                div()
                    .absolute()
                    .left(px(8.0))
                    .top(px(h as f32 * HOUR_H - 7.0))
                    .text_size(px(10.5))
                    .text_color(muted(0.38))
                    .child(format!("{:02}:00", START + h)),
            );
        }

        let now_y = time_to_y(parse_hhmm(data::NOW).unwrap_or(0), START, HOUR_H);
        let now_t = ease_out(progress(f.since, Duration::from_millis(300), Duration::from_millis(1100)));

        let mut columns: Vec<AnyElement> = Vec::new();
        for (d, (_, _, today)) in DAYS.iter().enumerate() {
            let mut col = div()
                .relative()
                .flex_1()
                .h(px(grid_h))
                .border_l_1()
                .border_color(tint(0x0e))
                .when(*today, |c| c.bg(hex_a(tokens::ACCENT, 0x0c)));
            for (si, s) in data::slots_for(d).iter().enumerate() {
                let hue = data::account_color(s.account);
                let y = time_to_y(parse_hhmm(s.time).unwrap_or(START * 60), START, HOUR_H);
                let (state_icon, state_hue) = data::state_style(s.state);
                let t = f.t(d + si + 1);
                let block = div()
                    .absolute()
                    .left(px(4.0))
                    .right(px(4.0))
                    .top(px(y + 2.0))
                    .h(px(HOUR_H * 1.05))
                    .overflow_hidden()
                    .rounded_lg()
                    .px(px(9.0))
                    .py(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .bg(linear_gradient(
                        135.0,
                        linear_color_stop(hex_a(hue, 0x3a), 0.0),
                        linear_color_stop(hex_a(hue, 0x16), 1.0),
                    ))
                    .border_1()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(3.0))
                            .bg(rgb(hue)),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(s.title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(10.5))
                            .text_color(muted(0.62))
                            .child(icon(state_icon, 11.0, rgb(state_hue)))
                            .child(s.time),
                    );
                let block = self.lift_card(block, format!("slot-{d}-{si}"), f.now, cx);
                // lift_card sets the base border color; tint it with the account hue at rest
                let block = if self.mix(&format!("slot-{d}-{si}"), f.now) < 0.01 {
                    block.border_color(hex_a(hue, 0x55))
                } else {
                    block
                };
                col = col.child(reveal(div().absolute().inset_0().child(block), t));
            }
            columns.push(col.into_any_element());
        }

        let now_line = div()
            .absolute()
            .left(px(GUTTER - 4.0))
            .right_0()
            .top(px(now_y - 5.0))
            .h(px(10.0))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(4.0))
                    .h(px(2.0))
                    .w(relative(now_t))
                    .rounded_full()
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(rgb(tokens::ACCENT_STRONG), 0.0),
                        linear_color_stop(hex_a(tokens::ACCENT_STRONG, 0x20), 1.0),
                    ))
                    .shadow(vec![ui::glow_shadow(tokens::ACCENT_STRONG, 0.7, 10.0)]),
            )
            .child(div().absolute().left_0().top(px(0.0)).child(ui::pulse_dot(
                tokens::ACCENT_STRONG,
                10.0,
                true,
            )));

        let grid = glass_card()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .border_b_1()
                    .border_color(tint(0x12))
                    .child(div().w(px(GUTTER)).flex_none())
                    .children(header_days),
            )
            .child(
                div()
                    .id("cal-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .relative()
                            .flex()
                            .h(px(grid_h + 8.0))
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .top(px(0.0))
                                    .children(hour_lines),
                            )
                            .child(div().w(px(GUTTER)).flex_none())
                            .children(columns)
                            .child(now_line)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(4.0))
                                    .top(px(now_y - 9.0))
                                    .child(chip("clock", data::NOW, tokens::ACCENT_STRONG)),
                            ),
                    ),
            );

        div()
            .flex()
            .flex_1()
            .min_h_0()
            .flex_col()
            .gap_3()
            .p_5()
            .child(reveal(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon("calendar", 16.0, rgb(tokens::ACCENT)))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Dec 14 – 20"),
                            )
                            .child(chip("clock", "this week", tokens::LILAC)),
                    )
                    .child(div().flex().items_center().gap_4().children(legend)),
                f.t(0),
            ))
            .child(reveal(grid, f.t(1)))
            .into_any_element()
    }

    // --------------------------------------------------------------- Posts --

    pub(crate) fn posts_view(&self, f: &Frame, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.job_busy;
        let (status_text, queue_state): (String, &str) = match &self.job {
            Some(j) => (j.detail.to_string(), j.state.as_ref()),
            None => (
                "Uses spike/sample · HyperFrames · 1080×1920".to_string(),
                "idle",
            ),
        };
        let btn_m = self.mix("render-btn", f.now);
        let button = div()
            .id("render-sample")
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_5()
            .py(px(10.0))
            .rounded_full()
            .cursor_pointer()
            .bg(linear_gradient(
                135.0,
                linear_color_stop(
                    hex_a(tokens::ACCENT, if busy { 0x50 } else { 0xff }),
                    0.0,
                ),
                linear_color_stop(
                    hex_a(tokens::ACCENT_STRONG, if busy { 0x50 } else { 0xff }),
                    1.0,
                ),
            ))
            .shadow(vec![ui::glow_shadow(
                tokens::ACCENT,
                if busy { 0.0 } else { 0.28 + 0.3 * btn_m },
                26.0,
            )])
            .relative()
            .top(px(-1.5 * btn_m))
            .active(|s| s.opacity(0.82))
            .on_hover(cx.listener(|this, h: &bool, _w, cx| {
                this.set_tween("render-btn", if *h { 1.0 } else { 0.0 }, std::time::Instant::now());
                cx.notify();
            }))
            .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| this.queue_render(cx)))
            .child(if busy {
                ui::spinner(16.0, rgb(tokens::BG)).into_any_element()
            } else {
                icon("play", 16.0, rgb(tokens::BG)).into_any_element()
            })
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(tokens::BG))
                    .child(if busy { "Working…" } else { "Render sample" }),
            );

        let queue_card = glass_card()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .p_4()
            .border_color(hex_a(tokens::ACCENT, 0x30))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon_tile("clapperboard", 44.0, tokens::ACCENT))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Render queue"),
                                    )
                                    .when(queue_state != "idle", |d| d.child(status_chip(queue_state))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(12.0))
                                    .text_color(muted(0.55))
                                    .child(icon("activity", 13.0, muted(0.45)))
                                    .child(status_text),
                            ),
                    ),
            )
            .child(button);

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut idx = 1usize;
        if let Some(j) = &self.job {
            let bar = self.job_bar.value(f.now);
            let state = j.state.to_string();
            let title = match j.id {
                Some(id) => format!("Sample render · job #{id}"),
                None => "Sample render".to_string(),
            };
            let live = state == "rendering" || state == "queued" || state == "sending";
            let row = self.post_row(
                "live",
                &title,
                "1080×1920 · looks · from spike/sample",
                &state,
                if state == "ready" { "just now" } else { "in progress" },
                "0:06",
                (tokens::ACCENT, 0x8a3a66),
                if state == "failed" { None } else { Some((bar, live)) },
                f,
                cx,
            );
            rows.push(reveal(row, f.t(idx)).into_any_element());
            idx += 1;
        }
        if self.job.is_none() {
            rows.push(
                reveal(
                    div()
                        .rounded_xl()
                        .border_1()
                        .border_dashed()
                        .border_color(tint(0x22))
                        .child(ui::empty_state(
                            "inbox",
                            "No render queued yet",
                            "Hit “Render sample” and the job shows up here with live progress.",
                        )),
                    f.t(idx),
                )
                .into_any_element(),
            );
            idx += 1;
        }
        for (i, p) in POSTS.iter().enumerate() {
            let prog = (p.state == "rendering").then_some((0.62, true));
            let row = self.post_row(
                &format!("post-{i}"),
                p.title,
                p.meta,
                p.state,
                p.when,
                p.duration,
                p.hues,
                prog,
                f,
                cx,
            );
            rows.push(reveal(row, f.t(idx + i)).into_any_element());
        }

        page_body("posts-scroll")
            .child(reveal(queue_card, f.t(0)))
            .child(section_header("clapperboard", "Recent posts", "mock until publishing is wired"))
            .child(div().flex().flex_col().gap_3().children(rows))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn post_row(
        &self,
        key: &str,
        title: &str,
        meta: &str,
        state: &str,
        when: &str,
        duration: &str,
        hues: (u32, u32),
        progress_bar: Option<(f32, bool)>,
        f: &Frame,
        cx: &mut Context<Self>,
    ) -> Div {
        let thumb = div()
            .relative()
            .w(px(48.0))
            .h(px(66.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .overflow_hidden()
            .bg(linear_gradient(
                160.0,
                linear_color_stop(rgb(hues.0), 0.0),
                linear_color_stop(rgb(hues.1), 1.0),
            ))
            .shadow(vec![ui::glow_shadow(hues.0, 0.28, 16.0)])
            .child(icon("play", 18.0, hex_a(0xffffff, 0xd0)))
            .child(
                div()
                    .absolute()
                    .right(px(3.0))
                    .bottom(px(3.0))
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .bg(hex_a(0x000000, 0x80))
                    .text_size(px(9.5))
                    .child(duration.to_owned()),
            );

        let mut info = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.0))
                    .text_color(muted(0.5))
                    .child(icon("clock", 12.0, muted(0.45)))
                    .child(when.to_owned())
                    .child("·")
                    .child(meta.to_owned()),
            );
        if let Some((frac, shimmer)) = progress_bar {
            info = info.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(ui::progress_bar(260.0, frac, shimmer))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted(0.55))
                            .child(format!("{}%", (frac * 100.0).round() as u32)),
                    ),
            );
        }

        let card = glass_card()
            .flex()
            .items_center()
            .gap_4()
            .p_3()
            .child(thumb)
            .child(info)
            .child(status_chip(state));
        // Returned as Div wrapper so callers can reveal() it uniformly.
        div().child(self.lift_card(card, format!("row-{key}"), f.now, cx))
    }

    // ------------------------------------------------------------ Accounts --

    pub(crate) fn accounts_view(&self, f: &Frame, cx: &mut Context<Self>) -> AnyElement {
        let mins = self.refreshed_at.elapsed().as_secs() / 60;
        let refreshed = match mins {
            0 => "refreshed just now".to_string(),
            1 => "refreshed 1m ago".to_string(),
            n => format!("refreshed {n}m ago"),
        };
        let count_t = |i: usize| progress(f.since, Duration::from_millis(180 + 130 * i as u64), Duration::from_millis(1400));
        let total_followers: u64 = ACCOUNTS.iter().map(|a| a.followers).sum();
        let total_views: u64 = ACCOUNTS.iter().map(|a| a.views).sum();
        let slots: u64 = (0..DAYS.len()).map(|d| data::slots_for(d).len() as u64).sum();

        let stat = |i: usize, ico: &'static str, label: &str, value: u64, hue: u32| {
            glass_card()
                .flex()
                .flex_1()
                .items_center()
                .gap_3()
                .p_4()
                .child(icon_tile(ico, 42.0, hue))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(stat_label(label))
                        .child(
                            div()
                                .text_size(px(26.0))
                                .font_weight(FontWeight::BOLD)
                                .child(compact(count_up(value, count_t(i)))),
                        ),
                )
        };
        let stats = div()
            .flex()
            .gap_3()
            .child(reveal(stat(0, "users", "Followers", total_followers, tokens::ACCENT), f.t(0)).flex_1())
            .child(reveal(stat(1, "eye", "Views reached", total_views, tokens::LILAC), f.t(1)).flex_1())
            .child(reveal(stat(2, "calendar", "Slots this week", slots, tokens::PEACH), f.t(2)).flex_1());

        let cards: Vec<_> = ACCOUNTS
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let spark_t = ease_in_out(progress(
                    f.since,
                    Duration::from_millis(300 + 140 * i as u64),
                    Duration::from_millis(1300),
                ));
                let token = if a.token_ok {
                    chip("circle-check", "token ok", tokens::MINT)
                } else {
                    chip("triangle-alert", "re-link soon", tokens::PEACH)
                };
                let card = glass_card()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(ui::avatar(&a.handle[1..2], 44.0, a.color))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_size(px(15.5))
                                            .font_weight(FontWeight::BOLD)
                                            .child(a.handle),
                                    )
                                    .child(chip("music", a.platform, a.color)),
                            )
                            .child(token),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(icon("users", 12.0, muted(0.45)))
                                            .child(stat_label("Followers")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(34.0))
                                            .font_weight(FontWeight::BOLD)
                                            .child(compact(count_up(a.followers, count_t(i)))),
                                    ),
                            )
                            .child(chip(
                                "arrow-up-right",
                                format!("+{} this week", a.delta),
                                tokens::MINT,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_3()
                            .rounded_xl()
                            .bg(tint(0x08))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(icon("eye", 12.0, muted(0.45)))
                                            .child(stat_label("Views")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(17.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(compact(count_up(a.views, count_t(i)))),
                                    ),
                            )
                            .child(ui::sparkline(a.trend, 270.0, 56.0, a.color, spark_t)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.5))
                            .text_color(muted(0.45))
                            .child(icon(
                                if a.token_ok { "link" } else { "triangle-alert" },
                                13.0,
                                muted(0.45),
                            ))
                            .child(a.note),
                    );
                reveal(
                    div().flex_1().child(self.lift_card(card, format!("acc-{i}"), f.now, cx)),
                    f.t(3 + i),
                )
                .flex_1()
            })
            .collect();

        page_body("accounts-scroll")
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_header("link", "Linked accounts", "auto-refresh every 5 min").flex_1())
                    .child(div().flex_none().ml_4().child(chip("refresh-cw", refreshed, tokens::SKY_BLUE))),
            )
            .child(stats)
            .child(div().flex().gap_3().children(cards))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(11.5))
                    .text_color(muted(0.4))
                    .child(icon("clock", 13.0, muted(0.4)))
                    .child("Follower and view counts are synced periodically, not streamed live."),
            )
            .into_any_element()
    }

    // ----------------------------------------------------------- Workspace --

    pub(crate) fn workspace_view(&self, f: &Frame, cx: &mut Context<Self>) -> AnyElement {
        let role_cards: Vec<_> = ROLES
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let card = glass_card()
                    .flex()
                    .items_start()
                    .gap_3()
                    .p_4()
                    .child(icon_tile(
                        r.icon,
                        42.0,
                        if r.status == "ready" { tokens::MINT } else { tokens::ACCENT },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::BOLD)
                                            .child(r.role),
                                    )
                                    .child(status_chip(r.status)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(if r.status == "pending" {
                                        muted(0.45)
                                    } else {
                                        muted(0.85)
                                    })
                                    .child(r.name),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(muted(0.45))
                                    .child(r.detail),
                            ),
                    );
                reveal(
                    div().flex_1().min_w_0().child(self.lift_card(card, format!("role-{i}"), f.now, cx)),
                    f.t(7 + i),
                )
                .flex_1()
            })
            .collect();

        let mut roles = role_cards.into_iter();
        let roles_a: Vec<_> = roles.by_ref().take(2).collect();
        let roles_b: Vec<_> = roles.collect();

        page_body("workspace-scroll")
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(section_header("folder", "Media library", "local files the renderer can pull from"))
                .child(self.workspace_media_button(cx)))
            .child(section_header("cpu", "Models by role", "what each stage uses right now"))
            .child(div().flex().gap_3().children(roles_a))
            .child(div().flex().gap_3().children(roles_b))
            .into_any_element()
    }
}
