//! The five page views.

#[path = "chat_stage.rs"]
mod chat_stage;

use crate::{chat_cards, logic};
use crate::tokens::{self, hex_a, muted};
use crate::ui::{self, glass_card, icon, icon_tile, section_header};
use crate::{Frame, PusherApp, reveal};
use gpui::{
    AnyElement, Animation, AnimationExt as _, ClickEvent, Context, CursorStyle, Div, FontWeight,
    MouseButton, div, prelude::*, px,
    rgb,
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
        &self, f: &Frame, focused: bool, width: f32, height: f32, cx: &mut Context<Self>,
    ) -> AnyElement {
        let compact = width < 580.;
        let reduced_motion = crate::ui::reduced_motion() || cx.reduce_motion() || std::env::var_os("PUSHER_REDUCED_MOTION")
            .is_some_and(|value| value == "1");
        // Hide only the synthetic opening message, not real transcript content.
        let messages = match self.messages.as_slice() {
            [first, rest @ ..] if !first.from_user && crate::is_greeting(first.text.as_ref()) => rest,
            messages => messages,
        };
        // While the saved chats are still being read the transcript is blank, not "new".
        let fresh = messages.is_empty() && !self.typing && !self.store.is_loading();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, m) in messages.iter().enumerate() {
            rows.push(self.message_row(index, m, cx));
        }
        if let Some(live) = self.live_run(cx) {
            rows.push(live);
        } else if self.typing {
            rows.push(self.typing_row(reduced_motion).into_any_element());
        }
        if let Some(card) = self.plan_card(cx) {
            rows.push(card.into_any_element());
        }


        let can_send = !self.typing && (!self.input.text.trim().is_empty() || !self.media.selected.is_empty());
        let popup = self.mention_popup().map(|(token, list)| {
            let at = self.mention.selected.min(list.len() - 1);
            let menu = div().absolute().bottom_full().left_0().w(px(340.0)).max_w_full().occlude()
                .flex().flex_col().gap_1().p_1().rounded(px(14.)).bg(ui::wash(0x281923, 0x130d15))
                .border_1().border_color(hex_a(tokens::ACCENT, 0x55))
                .shadow(vec![ui::shadow(0.6, 30.0, 12.0, -6.0)])
                .children(list.into_iter().enumerate().map(|(i, s)| {
                    use crate::mentions::Pick;
                    let (token, pick) = (token.clone(), s.pick);
                    let (symbol, hue) = match &pick {
                        Pick::Folder => ("folder-open", tokens::PEACH),
                        Pick::Media(path) => crate::drawer::kind_of(path),
                        Pick::Account(_) => ("users", tokens::ACCENT),
                    };
                    ui::choice(format!("mention-{i}").into(), format!("Mention {}", s.label), i == at, hue)
                        .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                            app.mention_pick(&token, pick.clone(), cx);
                            window.focus(&app.input_focus, cx);
                        }))
                        .child(icon(symbol, 15., rgb(hue)))
                        .child(div().flex_1().min_w_0().truncate().child(s.label))
                        .child(div().max_w(px(106.)).truncate().text_size(px(11.)).text_color(muted(0.65)).child(s.detail))
                        .children((i == at).then(|| icon("chevron-right", 13., rgb(tokens::ACCENT))))
                }));
            ui::reveal_choice("mention-menu", menu)
        });
        let input_line = div().id("chat-draft").relative()
            .aria_label("Chat draft. Enter sends; Shift+Enter inserts a new line.")
            .flex().items_start().gap_1().w_full().min_w_0().min_h(px(32.0))
            .py_1().text_size(px(14.0)).cursor(CursorStyle::IBeam)
            .track_focus(&self.input_focus)
            .on_mouse_down(MouseButton::Left, cx.listener(|app, _, window, cx| {
                window.focus(&app.input_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::on_input_key))
            .children(popup)
            .child(div().id("chat-draft-scroll").min_w_0().flex_1().max_h(px(112.0))
                .overflow_y_scroll().track_scroll(&self.draft_scroll)
                .flex().flex_wrap().items_center().whitespace_normal()
                .text_color(rgb(tokens::TEXT))
                .children(if self.input.text.is_empty() && !focused {
                    let hint = if compact { "What should we create?" } else { "Ask for a video, a template, variants or a schedule…" };
                    vec![div().text_color(muted(0.75)).child(hint).into_any_element()]
                } else {
                    self.draft_parts(focused, cx)
                }));

        let attach = chat_stage::face_button("chat-open-library")
            .aria_label(if self.media.open { "Close media library" } else { "Open media library" })
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_media(cx)))
            .child(chat_stage::paperclip());

        let send = chat_stage::face_button_base("chat-send")
            .aria_label("Send note")
            .size(px(36.0)).rounded(px(12.0))
            .bg(if can_send { ui::wash(0xffadc0, tokens::ACCENT) } else { ui::wash(0x433140, 0x302631) })
            .hover(move |style| style.bg(rgb(if can_send { 0xffa3c6 } else { tokens::PANEL_BORDER })))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.submit(cx)))
            .child(icon("arrow-up", 19.0, rgb(if can_send { tokens::BG } else { tokens::TEXT })));

        let card = chat_cards::column(compact).flex().flex_col().flex_none().gap_2()
            .px_4().pt_4().pb_3().rounded(px(21.)).border_1()
            .border_color(hex_a(if focused { tokens::ACCENT } else { tokens::TEXT }, if focused { 0xa0 } else { 0x32 }))
            .bg(ui::wash(0x2b1b28, 0x17131c))
            .shadow(vec![ui::shadow(0.36, 28., 10., -4.), ui::glow_shadow(tokens::ACCENT, if focused { 0.14 } else { 0.04 }, 32.)])
            .children((!self.media.selected.is_empty()).then(|| {
                div().flex().flex_wrap().items_center().gap_2().text_size(px(12.0))
                    .children(self.media.selected.iter().enumerate()
                        .filter(|(_, path)| !self.input.references(path))
                        .map(|(i, path)| self.attachment_chip(path, i, cx)))
                    .child(div().flex_1())
                    .child(self.render_selected_button("chat-render-selected", cx)
                        .tab_index(0).border_1().border_color(hex_a(tokens::TEXT, 0x30))
                        .focus(|s| s.border_color(rgb(tokens::ACCENT))))
            }))
            .child(input_line)
            .child(div().flex().items_center().gap_1().w_full()
                .border_t_1().border_color(rgb(tokens::PANEL_BORDER)).pt_2()
                .child(attach)
                .child(crate::decisions::icon_action("chat-mention", "at-sign", "Mention an account or media")
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.input.start_mention();
                        app.mention.dismissed = None;
                        app.mention.selected = 0;
                        app.mention_load(cx);
                        app.reveal_caret();
                        window.focus(&app.input_focus, cx);
                        cx.notify();
                    })))
                .child(chat_stage::LocalMode {
                    session: self.current,
                    status: if self.daemon_online { "pusherd is connected. The agent makes videos, templates, variants and schedules from what you ask." }
                        else { "pusherd is offline. Messages are kept; try again when it is back." },
                })
                .child(div().flex_1())
                .children((!compact && focused && can_send).then(|| {
                    div().text_size(px(11.)).text_color(muted(0.6)).pr_2().child("Enter to send")
                }))
                .child(send));

        let stage = if fresh {
            div().relative().flex().flex_1().min_h_0().items_center().justify_center().overflow_hidden()
                .children((height >= 460.).then(|| crate::postcards::flourish(compact, can_send)))
                .child(chat_stage::Lockup { elapsed: f.since, compact })
                .into_any_element()
        } else {
            // Same column as the composer, so text and prompt always share one width.
            div().id("chat-messages").flex().flex_1().min_h_0().flex_col().items_center()
                .pt_4().pb_3()
                .overflow_y_scroll().track_scroll(&self.chat_scroll)
                .child(chat_cards::column(compact).flex().flex_col().gap_5().children(rows))
                .into_any_element()
        };

        div().flex().flex_1().min_h_0().min_w_0().flex_col()
            .child(stage)
            .child(div().flex().justify_center().flex_none().w_full().pt_2().pb_4().child(card))
            .child(self.channel_schedule_view(cx))
            .into_any_element()
    }

    fn chat_avatar() -> Div {
        ui::icon_tile("pusher-mark", 32., tokens::ACCENT)
            .shadow(vec![ui::glow_shadow(tokens::ACCENT, 0.14, 15.)])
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
                    .border_color(hex_a(hue, 0x38))
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_4()
                    .child(icon_tile("cpu", 38.0, hue))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(14.5)).font_weight(FontWeight::BOLD).child(label.clone()))
                            .child(div().text_size(px(12.5)).text_color(if assigned.is_some() { muted(0.85) } else { muted(0.72) }).child(text)),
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
                .into_any_element()
        };
        let link = |id: &'static str, label: &'static str, page: crate::Page, cx: &mut Context<Self>| {
            crate::decisions::button(id, label, false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.go(page, cx)))
        };
        page_body("workspace-scroll")
            .child(section_header("decisions", "Decisions", "kept in Engram, per workspace"))
            .child(div().flex().items_center().gap_2()
                .child(div().min_w_0().flex_1().text_size(px(13.0)).text_color(muted(0.75))
                    .child("Keep audience notes, brand voice and campaign decisions here."))
                .child(link("ws-memory", "Open decisions", crate::Page::Decisions, cx)))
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
