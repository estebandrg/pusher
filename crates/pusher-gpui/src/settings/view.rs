use crate::*;

impl PusherApp {
    pub(crate) fn apply_appearance(&mut self, settings: appearance::Appearance, cx: &mut Context<Self>) {
        self.appearance = settings;
        self.appearance_saver.submit(settings);
        cx.notify();
    }

    pub(crate) fn settings(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let prefs = self.appearance;
        let level = prefs.transparency();
        div()
            .id("settings-page").flex_1().min_h_0().overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .text_color(rgb(tokens::TEXT))
            .child(div().flex().items_center().justify_between()
                .child(ui::page_title("settings", "Settings"))
                .child(Self::control("settings-close", "Close").track_focus(&self.settings_close_focus)
                    .on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                        app.settings_open = false;
                        app.settings_gear_focus.focus(window, cx);
                        cx.notify();
                    }))))
            .child(ui::glass_card().flex_none().flex().flex_col().gap_3().p_4()
                .child(ui::section_label("sparkles", "Motion", tokens::LILAC))
                .child(div().flex().items_center().justify_between().gap_2()
                    .child(div().flex_1().min_w_0().child("Animations")
                        .child(div().text_size(px(12.)).text_color(muted(0.68))
                            .child(if prefs.animations && ui::reduced_motion() { "Paused by system preferences" } else { "Logo, transitions and background effects" })))
                    .child(div().id("animations").tab_index(0).flex().items_center().gap_2()
                        .cursor_pointer().rounded(px(8.)).border_1().border_color(hex_a(tokens::ACCENT, 0))
                        .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                        .aria_label(if prefs.animations { "Turn animations off" } else { "Turn animations on" })
                        .child(div().text_size(px(12.)).text_color(muted(0.8)).child(if prefs.animations { "On" } else { "Off" }))
                        .child(div().relative().w(px(42.)).h(px(24.)).rounded_full()
                            .bg(if prefs.animations { ui::wash(0xff9eb8, tokens::ACCENT) } else { ui::wash(0x514350, 0x352d3a) })
                            .child(div().absolute().top(px(3.)).left(px(if prefs.animations { 21. } else { 3. }))
                                .size(px(18.)).rounded_full().bg(rgb(0xfff8fc)).shadow(vec![ui::shadow(0.3,4.,1.,0.)])))
                        .on_click(cx.listener(move |a, _, _, c| {
                            let mut next = prefs;
                            next.animations = !next.animations;
                            a.apply_appearance(next, c)
                        })))))
            .child(ui::glass_card().flex_none().flex().flex_col().gap_3().p_4()
            .child(ui::section_label("layers", "Appearance", tokens::PEACH))
            .child(div().flex().items_center().justify_between().gap_2()
                .child(div().text_size(px(13.0)).child(format!("Transparency · {level}%")))
                .child(div().flex().gap_1()
                    .child(Self::control("transparency-less", "−").aria_label("Decrease transparency").on_click(cx.listener(
                        move |app, _: &ClickEvent, _, cx| app.apply_appearance(prefs.adjust(-12), cx),
                    )))
                    .child(Self::control("transparency-more", "+").aria_label("Increase transparency").on_click(cx.listener(
                        move |app, _: &ClickEvent, _, cx| app.apply_appearance(prefs.adjust(12), cx),
                    )))))
            .child(div().flex().items_center().justify_between().gap_2()
                .child(div().text_size(px(13.0)).child("Compositor blur"))
                .child(Self::control("compositor-blur", match (prefs.blur(), level) {
                    (true, 0) => "On · paused",
                    (true, _) => "On",
                    _ => "Off",
                })
                    .aria_label(if prefs.blur() { "Turn compositor blur off" } else { "Request compositor blur" })
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.apply_appearance(prefs.toggle_blur(), cx);
                    }))))
            .child(div().text_size(px(12.0)).text_color(muted(0.75)).child(
                "Blur needs transparency above 0% and a compositor that supports background blur.",
            ))
            .child(Self::control("reset-appearance", "Restore defaults")
                .on_click(cx.listener(|a, _, _, c| a.apply_appearance(Default::default(), c)))))
            .children(self.appearance_save_failed.load(std::sync::atomic::Ordering::Relaxed).then(|| {
                div().text_size(px(12.0)).text_color(rgb(tokens::PEACH))
                    .child("Applied for this run, but could not save appearance.")
            }))
    }

}
