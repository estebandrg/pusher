use crate::*;

impl Render for PusherApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.media.sync_visibility(self.media_visible());
        let now = Instant::now();
        let _timer = frame_log::RenderTimer::start(self.page.label());
        // Loading fonts and opening the native window must not consume the reveal.
        if std::mem::take(&mut self.first_frame) {
            self.page_since = now;
        }
        let transparency = self.settings.look.transparency();
        ui::set_glass(transparency);
        let native_background = match (transparency, self.settings.look.blur()) {
            (0, _) => WindowBackgroundAppearance::Opaque,
            (_, true) => WindowBackgroundAppearance::Blurred,
            _ => WindowBackgroundAppearance::Transparent,
        };
        if self.applied_background != Some(native_background) {
            window.set_background_appearance(native_background);
            self.applied_background = Some(native_background);
        }
        let canvas_alpha = (255_u16 * u16::from(100 - transparency) / 100) as u8;
        ui::set_reduced_motion(!self.settings.look.animations || cx.reduce_motion()
            || std::env::var_os("PUSHER_REDUCED_MOTION").is_some_and(|v| v == "1"));
        if !std::mem::replace(&mut self.activation_watched, true) {
            // Repaint when the window comes to the front or goes behind.
            cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
        }
        ui::set_backdrop_paused(!window.is_window_active());
        let focused = self.input_focus.is_focused(window);
        self.set_tween("chat-focus", if focused { 1.0 } else { 0.0 }, now);
        self.set_tween("notif-open", if self.notif_open { 1.0 } else { 0.0 }, now);
        let notif_m = self.mix("notif-open", now);

        let frame = Frame {
            now,
            since: if ui::reduced_motion() { Duration::from_secs(3600) } else { now.saturating_duration_since(self.page_since) },
        };
        let viewport = window.viewport_size();
        let (vw, vh) = (viewport.width.as_f32(), viewport.height.as_f32());

        let layout = self.workspace_layout(vw);
        let page_t = logic::progress(frame.since, Duration::ZERO, Duration::from_millis(260));
        let content = if self.settings_open { self.settings_view(layout.composer, vh, cx).into_any_element() } else { match self.page {
            Page::Chat => self.chat_view(&frame, focused, layout.composer, vh, cx),
            Page::Calendar => self.calendar_view(&frame, layout.composer, cx),
            Page::Posts => self.posts_view(&frame, layout.composer, cx),
            Page::Metrics => self.metrics_view(cx),
            Page::Accounts => self.accounts_view(&frame, self.settings.density(Area::Accounts).stacked(layout.composer), cx),
            Page::Decisions => self.decisions_view(&frame, self.settings.density(Area::Decisions).stacked(layout.composer), cx),
            Page::Studio => self.studio_view(&frame, self.settings.density(Area::Flow).stacked(layout.composer), cx),
            Page::Models => self.models_view(&frame, self.settings.density(Area::Models).stacked(layout.composer), cx),
        }};

        if !ui::reduced_motion() && self.motion_active(now) {
            window.request_animation_frame();
        }

        let content = div().flex().flex_1().min_h_0().flex_col().child(content);
        let content = if self.page == Page::Chat { content } else { reveal(content, page_t) };
        let prefs = self.settings.prefs;
        let slim = layout.sessions == Some(layout::CHAT_RAIL);
        let mut sessions = layout.sessions.map(|width| div().flex().flex_none()
            .when(prefs.chats_right, |d| d.flex_row_reverse())
            .child(self.left_panel(now, Some(width), cx))
            .when(!slim, |d| d.child(self.splitter(Panel::Sessions, width, cx))));
        let mut media = layout.media.map(|width| div().flex().flex_none()
            .when(!prefs.media_right, |d| d.flex_row_reverse())
            .child(self.splitter(Panel::Media, width, cx))
            .child(self.media_drawer(width, cx).flex_none().w(px(width))));
        let mut rail = Some(self.rail(now, vh, cx));
        let mut dock = |right: bool| {
            let mut children = Vec::new();
            if prefs.chats_right == right { children.extend(sessions.take()); }
            if prefs.media_right == right { children.extend(media.take()); }
            if prefs.nav_right == right { children.extend(rail.take()); }
            if !right { children.reverse(); }
            children
        };
        div()
            .id("studio-workspace")
            .on_drag_move(cx.listener(Self::resize_splitter))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hex_a(tokens::CANVAS, canvas_alpha))
            .text_color(rgb(tokens::TEXT))
            .children(self.settings.prefs.background.then(|| if self.page == Page::Chat {
                ui::chat_atmosphere(vw, vh, self.settings.prefs.atmosphere).opacity(self.atmosphere_entry(&frame))
            } else {
                ui::backdrop(vw, vh, self.settings.prefs.atmosphere)
            }))
            .child(self.top_strip(now, vw, layout.sessions.is_none() || slim || self.compact_sidebar, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(tokens::GAP))
                    .px(px(tokens::GAP))
                    .pb(px(tokens::GAP))
                    .children(dock(false))
                    .children((layout.compact == Some(Panel::Sessions)).then(|| self.left_panel(now, None, cx)))
                    .children(layout.compact.is_none().then(||
                        ui::panel()
                            .bg(hex_a(tokens::PANEL, ui::surface_alpha(transparency, self.page == Page::Chat && !self.settings_open)))
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex_col()
                            .overflow_hidden()
                            .child(content),
                    ))
                    .children((layout.compact == Some(Panel::Media)).then(|| self.media_drawer((vw - tokens::RAIL_W - 18.).max(0.), cx).flex_1()))
                    .children(dock(true)),
            )
            .children(
                (self.notif_open || notif_m > 0.01).then(|| self.notifications(notif_m, now, cx)),
            )

            .children(self.spaces.open.then(|| self.workspace_menu(vw, vh, cx)))
    }
}
