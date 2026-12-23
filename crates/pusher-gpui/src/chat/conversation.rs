//! Conversation stage and composer.

#[path = "chat_stage.rs"]
mod chat_stage;

use crate::{chat_cards, logic};
use crate::tokens::{self, hex_a, muted};
use crate::ui::{self, glass_card, icon};
use crate::{Frame, PusherApp};
use gpui::{
    AnyElement, Animation, AnimationExt as _, ClickEvent, Context, CursorStyle, Div,
    MouseButton, div, prelude::*, px,
    rgb,
};
use std::time::Duration;

impl PusherApp {
    // ---------------------------------------------------------------- Chat --

    pub(crate) fn fresh_stage(&self) -> bool {
        let empty = self.messages.is_empty() || matches!(self.messages.as_slice(), [m] if !m.from_user && crate::is_greeting(&m.text));
        empty && !self.typing && !self.store.is_loading()
    }

    pub(crate) fn atmosphere_entry(&self, f: &Frame) -> f32 {
        if self.store.is_loading() { return 0.; }
        if !self.fresh_stage() || !self.settings.prefs.intro { return 1.; }
        chat_stage::intro(f.since.as_secs_f32() * 1000., ui::reduced_motion()).1
    }

    fn visual_picker(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        use pusher_core::creative::VisualMode::*;
        let selected = self.store.visual_mode(self.current);
        let mut choices = div().flex().flex_wrap().gap_1().w_full();
        for (mode, label, symbol, help, color) in [
            (Auto, "Auto", "sparkles", "Follow the brief", tokens::ACCENT),
            (Footage, "Footage", "video", "Edit real clips", tokens::MINT),
            (Motion, "Motion", "wand-sparkles", "Animate graphics", tokens::LILAC),
            (Hybrid, "Hybrid", "layers", "Clips + graphics", tokens::PEACH),
        ] {
            let active = selected == mode;
            choices = choices.child(div().id(mode.key()).tab_index(0)
                .aria_label(format!("{label}: {help}")).aria_selected(active)
                .flex().flex_col().flex_1().min_w(px(if narrow { 85. } else { 114. }))
                .rounded_lg().p_2().gap_1().border_1().cursor_pointer()
                .border_color(hex_a(color, if active { 0x88 } else { 0x20 }))
                .bg(hex_a(color, if active { 0x20 } else { 0x06 }))
                .hover(move |d| d.bg(hex_a(color, 0x24)))
                .focus(move |d| d.border_color(rgb(color)))
                .child(div().flex().items_center().gap_1().text_color(rgb(color)).text_size(px(12.))
                    .child(icon(symbol, 14., rgb(color))).child(label))
                .when(!narrow, |d| d.child(div().text_size(px(11.)).text_color(muted(0.8)).child(help)))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.store.set_visual_mode(app.current, mode);
                    app.chat_agent.visual_picker = None;
                    window.focus(&app.input_focus, cx);
                    cx.notify();
                })));
        }
        choices
    }

    pub(crate) fn chat_view(
        &self, f: &Frame, focused: bool, width: f32, height: f32, cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat = self.settings.density(crate::Area::Chat);
        let composer = self.settings.density(crate::Area::Composer);
        let compact = width < 580. || chat == crate::Density::Compact;
        let tight = width < 470. || height < 480.;
        let pad = if tight { 8. } else { composer.pick(10., 16., 22.) };
        let send_enter = self.settings.prefs.send_enter;
        let reduced_motion = crate::ui::reduced_motion() || cx.reduce_motion() || std::env::var_os("PUSHER_REDUCED_MOTION")
            .is_some_and(|value| value == "1");
        // Hide only the synthetic opening message, not real transcript content.
        let messages = match self.messages.as_slice() {
            [first, rest @ ..] if !first.from_user && crate::is_greeting(first.text.as_ref()) => rest,
            messages => messages,
        };
        // While the saved chats are still being read the transcript is blank, not "new".
        let fresh = self.fresh_stage();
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
            use crate::mentions::Pick;
            let at = self.mention.selected.min(list.len() - 1);
            let visible = (((height - 305.) / 45.).floor() as usize).clamp(2, 6);
            let start = at.saturating_sub(visible - 1);
            let count = list.len();
            let media_only = token.text.to_lowercase().starts_with("@media/");
            let menu = div().w_full().occlude().flex().flex_col().gap(px(2.)).p(px(6.))
                .rounded(px(17.)).bg(ui::wash(0x251b27, 0x130f17))
                .border_1().border_color(hex_a(tokens::TEXT, 0x28))
                .shadow(vec![ui::shadow(0.55, 32., 12., -6.)])
                .child(div().flex().items_center().gap_2().px_2().py_1()
                    .child(icon("at-sign", 15., rgb(tokens::ACCENT)))
                    .child(div().text_size(px(12.)).font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(if media_only { "Media library" } else { "References" }))
                    .child(div().flex_1())
                    .child(div().text_size(px(11.)).text_color(muted(0.66)).child(format!("{} / {}", at + 1, count)))
                    .children((count > visible).then(|| {
                        div().flex().items_center().gap_1()
                            .child(crate::decisions::icon_action("refs-prev","chevron-left","Previous reference")
                                .size(px(24.)).on_click(cx.listener(move |app,_,window,cx| {
                                    app.mention.selected = (at + count - 1) % count;
                                    window.focus(&app.input_focus,cx);
                                    cx.notify();
                                })))
                            .child(crate::decisions::icon_action("refs-next","chevron-right","Next reference")
                                .size(px(24.)).on_click(cx.listener(move |app,_,window,cx| {
                                    app.mention.selected = (at + 1) % count;
                                    window.focus(&app.input_focus,cx);
                                    cx.notify();
                                })))
                    })))
                .children(list.into_iter().enumerate().skip(start).take(visible).map(|(i, s)| {
                    let (token, pick) = (token.clone(), s.pick);
                    let (symbol, hue, title, detail) = match &pick {
                        Pick::Folder => ("folder-open", tokens::PEACH, "Browse media".to_owned(),
                            format!("{} files in this workspace", self.mention.media.len())),
                        Pick::Media(path) => {
                            let (symbol, hue) = crate::drawer::kind_of(path);
                            (symbol, hue, s.label, if s.detail.is_empty() { "Media library".to_owned() } else { s.detail })
                        }
                        Pick::Account(_) => ("users", tokens::MINT, s.label, s.detail),
                    };
                    div().id(("mention",i)).aria_label(format!("Reference {title}")).aria_selected(at == i)
                        .flex_none().flex().items_center().gap_2().px_2().h(px(43.)).rounded(px(11.)).cursor_pointer()
                        .bg(hex_a(hue,if i == at { 0x22 } else { 0 }))
                        .hover(move |d| d.bg(hex_a(hue,0x30)))
                        .child(ui::icon_tile(symbol, 30., hue))
                        .child(div().flex_1().min_w_0().flex().flex_col()
                            .child(div().truncate().text_size(px(13.)).child(title))
                            .child(div().truncate().text_size(px(11.)).text_color(muted(0.65)).child(detail)))
                        .children((i == at).then(|| icon(if matches!(&pick,Pick::Folder) { "chevron-right" } else { "check" }, 15., rgb(hue))))
                        .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                            app.mention_pick(&token, pick.clone(), cx);
                            window.focus(&app.input_focus, cx);
                        }))
                }))
                .children((height > 490.).then(|| div().px_2().py_1().text_size(px(11.)).text_color(muted(0.64))
                    .child("↑ ↓  Navigate     Enter  Select     Esc  Close")));
            ui::reveal_choice("mention-menu", div().absolute().bottom_full().left_0().w(px(380.)).max_w_full().pb_2().child(menu))
        });
        let input_line = div().id("chat-draft").relative()
            .aria_label(if send_enter { "Chat draft. Enter sends; Shift+Enter inserts a new line." }
                else { "Chat draft. Control or Command plus Enter sends; Enter inserts a new line." })
            .flex().items_start().gap_1().w_full().min_w_0().min_h(px(if tight { 26. } else { composer.pick(26.,32.,48.) }))
            .py_1().text_size(px(composer.pick(13.,14.,16.))).cursor(CursorStyle::IBeam)
            .track_focus(&self.input_focus)
            .on_mouse_down(MouseButton::Left, cx.listener(|app, _, window, cx| {
                window.focus(&app.input_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::on_input_key))
            .child(div().id("chat-draft-scroll").min_w_0().flex_1().max_h(px(composer.pick(76_f32,112.,168.).min((height * 0.25).max(42.))))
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

        let send = if let Some(run) = self.chat_agent.runs.get(&self.current) {
            chat_stage::face_button_base("chat-stop")
                .aria_label("Stop current request").h(px(36.)).px_3().gap_2().rounded(px(12.))
                .bg(ui::wash(0xffadc0, tokens::ACCENT)).text_color(rgb(tokens::BG))
                .hover(|d| d.bg(rgb(0xffb6ce))).opacity(if run.stopping { 0.7 } else { 1. })
                .child(div().size(px(12.)).rounded(px(3.)).bg(rgb(tokens::BG)))
                .child(if run.stopping { "Stopping…" } else if run.stop_error { "Retry stop" } else { "Stop" })
                .on_click(cx.listener(|app, _, _, cx| app.stop_chat(cx)))
        } else {
            chat_stage::face_button_base("chat-send")
            .aria_label("Send note")
            .size(px(36.0)).rounded(px(12.0))
            .bg(if can_send { ui::wash(0xffadc0, tokens::ACCENT) } else { ui::wash(0x433140, 0x302631) })
            .hover(move |style| style.bg(rgb(if can_send { 0xffa3c6 } else { tokens::PANEL_BORDER })))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.submit(cx)))
            .child(icon("arrow-up", 19.0, rgb(if can_send { tokens::BG } else { tokens::TEXT })))
        };

        let picker_open = self.chat_agent.visual_picker == Some(self.current);
        let mode = self.store.visual_mode(self.current);
        let (mode_name, symbol, tint) = match mode {
            pusher_core::creative::VisualMode::Auto => ("Auto", "clapperboard", tokens::ACCENT),
            pusher_core::creative::VisualMode::Footage => ("Footage", "video", tokens::MINT),
            pusher_core::creative::VisualMode::Motion => ("Motion", "wand-sparkles", tokens::LILAC),
            pusher_core::creative::VisualMode::Hybrid => ("Hybrid", "layers", tokens::PEACH),
        };
        let single_row = (composer == crate::Density::Compact || tight) && width >= 410.;
        let mut draft = Some(input_line);
        let card = chat_cards::column(compact,chat).relative().children(popup).flex().flex_col().flex_none().gap(px(composer.pick(4.,8.,12.)))
            .px(px(pad)).pt(px(pad)).pb(px(pad * 0.75)).rounded(px(composer.pick(15.,21.,25.))).border_1()
            .border_color(hex_a(if focused { tokens::ACCENT } else { tokens::TEXT }, if focused { 0xa0 } else { 0x32 }))
            .bg(ui::card_wash(0x2b1b28, 0x17131c))
            .shadow(vec![ui::shadow(0.36, 28., 10., -4.), ui::glow_shadow(tokens::ACCENT, if focused { 0.14 } else { 0.04 }, 32.)])
            .drag_over::<crate::drawer::DraggedMedia>(|d,_,_,_| d.border_color(rgb(tokens::MINT)).bg(hex_a(tokens::MINT,0x22)))
            .on_drop(cx.listener(|app, drag: &crate::drawer::DraggedMedia, window, cx| {
                app.attach_drop(drag, None, cx);
                window.focus(&app.input_focus, cx);
            }))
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
            .when(picker_open, |d| d.child(self.visual_picker(width < 560., cx)))
            .when(!single_row, |d| d.children(draft.take()))
            .child(div().flex().items_center().gap_1().w_full()
                .when(!single_row, |d| d.border_t_1().border_color(rgb(tokens::PANEL_BORDER)).pt_2())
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
                .when(single_row, |d| d.child(div().flex_1().min_w_0().children(draft.take())))
                .child(chat_stage::LocalMode {
                    compact: tight || single_row,
                    session: self.current,
                    status: if self.daemon_online { "pusherd is connected. The agent makes videos, templates, variants and schedules from what you ask." }
                        else { "pusherd is offline. Messages are kept; try again when it is back." },
                })
                .child(chat_stage::face_button("chat-visual-mode")
                    .aria_label(format!("Video source: {mode_name}"))
                    .bg(hex_a(tint, if picker_open { 0x28 } else { 0x10 }))
                    .text_color(rgb(tint)).text_size(px(12.))
                    .child(icon(symbol, 15., rgb(tint)))
                    .when(width >= 360. && (!single_row || width >= 500.), |d| d.child(mode_name).child(icon("chevron-down", 12., rgb(tint))))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.chat_agent.visual_picker = (!picker_open).then_some(app.current);
                        cx.notify();
                    })))
                .when(!single_row, |d| d.child(div().flex_1()))
                .children((!single_row && width > 780. && !compact && focused && can_send).then(|| {
                    div().text_size(px(11.)).text_color(muted(0.6)).pr_2().child(if send_enter { "Enter to send" } else { "Ctrl / ⌘ + Enter to send" })
                }))
                .child(send));

        let stage = if fresh {
            div().relative().flex().flex_1().min_h_0().items_center().justify_center().overflow_hidden()
                .children((height >= 460. && self.settings.prefs.background).then(|| crate::postcards::flourish(compact, can_send).opacity(self.atmosphere_entry(f))))
                .child(chat_stage::Lockup { elapsed: if self.settings.prefs.intro { f.since } else { Duration::from_secs(60) }, compact })
                .into_any_element()
        } else {
            // Same column as the composer, so text and prompt always share one width.
            div().id("chat-messages").flex().flex_1().min_h_0().flex_col().items_center()
                .pt_4().pb_3()
                .overflow_y_scroll().track_scroll(&self.chat_scroll)
                .child(chat_cards::column(compact,chat).flex().flex_col().gap(px(chat.pick(10.,20.,30.))).children(rows))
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
}
