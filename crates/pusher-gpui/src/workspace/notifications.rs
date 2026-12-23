use crate::*;

impl PusherApp {
    pub(crate) fn push_notice(&mut self, icon: &'static str, hue: u32, title: &str, body: String) {
        self.notices.insert(
            0,
            Notice { icon, hue, title: title.to_string(), body, at: now_secs(), unread: true },
        );
        self.notices.truncate(30);
    }

    pub(crate) fn unread(&self) -> usize {
        self.notices.iter().filter(|n| n.unread).count()
    }

    /// Notifications popover anchored under the bell; `m` is its open tween.
    pub(crate) fn notifications(&self, m: f32, now: Instant, cx: &mut Context<Self>) -> Div {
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
