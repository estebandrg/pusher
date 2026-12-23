use crate::*;

impl PusherApp {
    // --- chrome (Gentle Shell look) -------------------------------------------

    /// Hover tween wiring shared by the chrome widgets.
    pub(crate) fn hover_tween(&self, id: &SharedString, cx: &mut Context<Self>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let sid = id.clone();
        cx.listener(move |this, hovered: &bool, _window, cx| {
            this.set_tween(&sid, if *hovered { 1.0 } else { 0.0 }, Instant::now());
            cx.notify();
        })
    }

    pub(crate) fn label(text: &str) -> Div {
        div()
            .text_size(px(13.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(tokens::LABEL))
            .child(text.to_uppercase())
    }

    /// Small borderless icon button used in the panels' headers.
    pub(crate) fn mini_button(
        &self,
        id: &'static str,
        name: &'static str,
        now: Instant,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let sid = SharedString::from(id);
        let m = self.mix(id, now);
        div()
            .id(sid.clone())
            .size(px(30.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(9.0))
            .bg(hex_a(tokens::ACCENT, (0x24 as f32 * m) as u8))
            .cursor_pointer()
            .on_hover(self.hover_tween(&sid, cx))
            .child(ui::icon(name, 19.0, tokens::mix_hex(tokens::ICON_IDLE, tokens::ACCENT, m, 1.0)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| act(this, cx)))
    }

    pub(crate) fn rail(&self, now: Instant, height:f32, cx: &mut Context<Self>) -> Div {
        let pitch = self.settings.density(Area::Navigation).rail_pitch(height);
        let item = pitch-4.;
        let items: Vec<_> = RAIL.into_iter().map(|p| self.nav_item(p, now, item, cx)).collect();
        let pos = self.nav.value(now);
        let indicator = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(pos * pitch))
            .h(px(item))
            .rounded(px(12.0))
            .bg(ui::wash(0x4d1f37, 0x24111e))
            .shadow(vec![ui::glow_shadow(tokens::ACCENT, 0.15, 14.)])
            .border_1()
            .border_color(hex_a(tokens::ACCENT, 0x64))
            .opacity(if self.page == Page::Chat || self.settings_open { 0.0 } else { 1.0 });
        ui::sidebar(self.settings.look.transparency())
            .w(px(tokens::RAIL_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .p(px(4.0))
            .child(
                div().id("navigation-scroll")
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .w_full()
                    .gap(px(4.))
                    .child(indicator)
                    .children(items),
            )
            .child(self.icon_button("rail-media", "folder-open", self.media.open, now, cx, Self::toggle_media))
            .child(div().flex_1())

    }

    pub(crate) fn nav_item(&self, page: Page, now: Instant, item:f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let sid = SharedString::from(format!("nav-{}", page.label()));
        let m = self.mix(&sid, now);
        let active = !self.settings_open && self.page == page;
        div()
            .id(sid.clone())
            .aria_label(page.label()).tab_index(0).flex_none()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(item))
            .rounded(px(12.0))
            .bg(hex_a(tokens::ACCENT, if active { 0 } else { (0x16 as f32 * m) as u8 }))
            .cursor_pointer()
            .on_hover(self.hover_tween(&sid, cx))
            .child(ui::icon(
                page.icon(),
                (item*0.56).clamp(17.,24.),
                if active {
                    rgb(tokens::ACCENT)
                } else {
                    tokens::mix_hex(0xa89aa2, tokens::ACCENT, m, 1.0)
                },
            ))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.compact_sidebar = false;
                if window.viewport_size().width.as_f32() < layout::MEDIA_INLINE_MIN {
                    this.media.open = false;
                }
                if page == Page::Metrics { this.metrics.slot = None; if this.page == page { this.refresh_metrics(cx); } }
                this.go(page, cx);
                cx.notify();
            }))
    }

    /// Top-strip icon button; `lit` keeps it highlighted (open popover).
    pub(crate) fn icon_button(
        &self,
        id: &'static str,
        name: &'static str,
        lit: bool,
        now: Instant,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let sid = SharedString::from(id);
        let m = if lit { 1.0 } else { self.mix(id, now) };
        div()
            .id(sid.clone())
            .relative()
            .size(px(32.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(11.0))
            .bg(hex_a(tokens::ACCENT, (0x20 as f32 * m) as u8))
            .cursor_pointer()
            .on_hover(self.hover_tween(&sid, cx))
            .child(ui::icon(name, 22.0, tokens::mix_hex(tokens::ICON_IDLE, tokens::ACCENT, m, 1.0)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| act(this, cx)))
    }

    /// Chrome-only strip above the panels, like Gentle Shell's.
    pub(crate) fn top_strip(&self, now: Instant, vw: f32, show_sidebar_toggle: bool, cx: &mut Context<Self>) -> Div {

        let unread = self.unread();
        let mut bell = self.icon_button("tb-bell", "bell", self.notif_open, now, cx, |this, cx| {
            this.notif_open = !this.notif_open;
            if this.notif_open {
                this.settings_open = false;
                for n in &mut this.notices {
                    n.unread = false;
                }
            }
            cx.notify();
        });
        if unread > 0 {
            bell = bell.child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .right(px(1.0))
                    .min_w(px(16.0))
                    .h(px(16.0))
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(tokens::ACCENT))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(tokens::TEXT))
                    .child(unread.to_string()),
            );
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_3()
            .h(px(tokens::TOP_H))
            .px(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(7.0))
                    .child(self.workspace_trigger(vw, cx))
                    .children((self.settings.prefs.activity && vw >= 520.).then(|| self.studio_pulse(vw < 800.0, cx)))
                    .children(show_sidebar_toggle.then(|| {
                        let open = self.compact_sidebar;
                        let label = if open { "Close chats" } else { "Find chats" };
                        Self::control("tb-sessions", if vw >= 525.0 { label } else { "" })
                            .aria_label(label)
                            .children((vw < 525.0).then(|| ui::icon(
                                if open { "x" } else { "search" },
                                16.0,
                                rgb(tokens::ACCENT),
                            )))
                            .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                                app.compact_sidebar = !open;
                                if !open { app.media.open = false; }
                                if !open {
                                    app.search_focus.focus(window, cx);
                                } else if app.page == Page::Chat {
                                    app.input_focus.focus(window, cx);
                                }
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.icon_button("tb-refresh", "refresh-cw", false, now, cx, |this, cx| {
                        this.refreshed_at = Instant::now();
                        this.refresh_media(cx);
                        this.refresh_metrics(cx);
                        cx.notify();
                    }))
                    .child(bell)
                    .child(Self::control("tb-settings", "")
                        .aria_label("Settings")
                        .track_focus(&self.settings_gear_focus)
                        .child(ui::icon("settings", 20.0, rgb(tokens::ACCENT)))
                        .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                            app.settings_open = !app.settings_open;
                            if app.settings_open {
                                app.compact_sidebar = false;
                                app.media.open = false;
                                app.notif_open = false;
                                app.settings_close_focus.focus(window, cx);
                            }
                            cx.notify();
                        }))),
            )
    }

    pub(crate) fn control(id: &'static str, label: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .tab_index(0)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(px(30.0))
            .px_2()
            .rounded_md()
            .bg(rgb(tokens::FIELD))
            .border_1()
            .border_color(rgb(tokens::PANEL_BORDER))
            .focus(|s| s.border_color(rgb(tokens::ACCENT)))
            .hover(|s| s.bg(rgb(tokens::ROW_ACTIVE)))
            .text_size(px(12.0))
            .cursor_pointer()
            .child(label)
    }
}
