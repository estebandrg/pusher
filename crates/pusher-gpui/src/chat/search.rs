use crate::*;

impl PusherApp {
    pub(crate) fn on_search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(crate) fn search_field(&self, cx: &mut Context<Self>) -> Div {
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
}
