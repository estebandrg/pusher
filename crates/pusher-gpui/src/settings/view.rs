//! Controls use the width left after both drawers, not the native window width.
use super::{Appearance, Atmosphere, Preferences, Section};
use crate::*;
use gpui::{relative, svg};

impl Section {
    fn info(self) -> (&'static str, &'static str, u32, &'static str) {
        match self {
            Self::Appearance => ("Appearance", "sparkles", tokens::ACCENT, "Window glass, light and motion"),
            Self::Layout => ("Layout", "layers", tokens::LILAC, "The default for every view"),
            Self::Chat => ("Chat", "message-square", tokens::SKY_BLUE, "Reading, writing and sending"),
            Self::Panels => ("Sidebars", "folder-open", tokens::PEACH, "Conversations and media"),
            Self::Studio => ("Studio", "flow", tokens::MINT, "Spacing for each workspace tool"),
        }
    }
}

fn title(text: &'static str) -> Div {
    div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(text)
}
fn hint(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).text_color(muted(0.68)).child(text.into())
}
fn group() -> Div {
    div()
        .flex()
        .flex_none()
        .flex_col()
        .rounded(px(16.))
        .border_1()
        .border_color(hex_a(tokens::TEXT, 0x1b))
        .bg(hex_a(tokens::TEXT, 0x07))
        .px_3()
}
fn line() -> Div {
    div().h(px(1.)).w_full().bg(hex_a(tokens::TEXT, 0x15))
}

fn switch(
    label: &'static str,
    detail: &'static str,
    on: bool,
    change: fn(&mut Preferences, &mut Appearance),
    cx: &mut Context<PusherApp>,
) -> Stateful<Div> {
    div()
        .id(label)
        .tab_index(0)
        .aria_label(label)
        .aria_selected(on)
        .flex()
        .items_center()
        .gap_3()
        .py_3()
        .px_1()
        .cursor_pointer()
        .rounded(px(10.))
        .hover(|d| d.bg(hex_a(tokens::TEXT, 0x08)))
        .focus(|d| d.bg(hex_a(tokens::ACCENT, 0x18)))
        .child(div().flex().flex_col().min_w_0().flex_1().gap_1().child(title(label)).child(hint(detail)))
        .child(
            div()
                .relative()
                .w(px(40.))
                .h(px(23.))
                .flex_none()
                .rounded_full()
                .bg(if on { ui::wash(0xffa3bd, tokens::ACCENT) } else { ui::wash(0x534553, 0x392f3d) })
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .left(px(if on { 20. } else { 3. }))
                        .size(px(17.))
                        .rounded_full()
                        .bg(rgb(0xfff7f9))
                        .shadow(vec![ui::shadow(0.35, 4., 1., 0.)]),
                ),
        )
        .on_click(cx.listener(move |app, _, _, cx| app.customize(change, cx)))
}

fn desktop_preview(look: Appearance, prefs: Preferences) -> Div {
    let tint = if prefs.background { prefs.atmosphere.shadows()[0] } else { 0x1a151e };
    let lines = |selected: bool| {
        div()
            .rounded_full()
            .h(px(5.))
            .w(relative(if selected { 0.8 } else { 0.56 }))
            .bg(hex_a(if selected { tokens::ACCENT } else { tokens::TEXT }, 0x90))
    };
    div()
        .relative()
        .flex_none()
        .h(px(148.))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(18.))
        .bg(ui::wash(tint, 0x171122))
        .children(prefs.background.then(|| {
            svg()
                .path("studio/signal.svg")
                .absolute()
                .right(px(-52.))
                .top(px(-24.))
                .w(px(510.))
                .h(px(195.))
                .text_color(hex_a(prefs.atmosphere.lights()[0], 0x75))
        }))
        .child(
            div()
                .relative()
                .flex()
                .w(relative(0.76))
                .max_w(px(340.))
                .p_1()
                .h(px(106.))
                .gap_1()
                .rounded(px(12.))
                .border_1()
                .border_color(hex_a(tokens::TEXT, if look.blur() { 0x66 } else { 0x30 }))
                .bg(hex_a(tokens::CANVAS, 255 - look.transparency() * 4))
                .shadow(vec![ui::shadow(0.4, 20., 6., 0.)])
                .child(
                    ui::sidebar(look.transparency())
                        .w(relative(0.24))
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(ui::icon("layers", 13., rgb(tokens::ACCENT)))
                        .child(lines(true))
                        .child(lines(false))
                        .child(lines(false)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(svg().path("brand/signature.svg").w(relative(0.68)).h(px(38.)).text_color(rgb(0xffd6e6)))
                        .child(div().w(relative(0.8)).rounded_full().h(px(10.)).bg(hex_a(tokens::TEXT, 0x24))),
                )
                .child(
                    ui::sidebar(look.transparency())
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .p_1()
                        .children(["calendar", "flow", "settings"].map(|icon| ui::icon(icon, 13., rgb(tokens::LILAC)))),
                ),
        )
}

impl PusherApp {
    pub(crate) fn customize(&mut self, edit: impl FnOnce(&mut Preferences, &mut Appearance), cx: &mut Context<Self>) {
        let old = self.settings.prefs;
        self.settings.update(edit);
        self.widths.apply_presets(old, self.settings.prefs);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.settings_gear_focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn settings_view(&self, width: f32, height: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let section = self.settings.section;
        let wide = Section::wide(width) && height >= 420.;
        let cramped = width < 490. || (!wide && height < 560.);
        let (name, icon, hue, subtitle) = section.info();
        let options = Section::ALL.map(|tab| {
            let (label, symbol, color, _) = tab.info();
            let active = section == tab;
            div()
                .id(("prefs-tab", tab as usize))
                .aria_label(label)
                .aria_selected(active)
                .tab_index(0)
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(11.))
                .py_2()
                .px_2()
                .cursor_pointer()
                .bg(hex_a(color, if active { 0x21 } else { 0 }))
                .border_1()
                .border_color(hex_a(color, if active { 0x48 } else { 0 }))
                .hover(move |d| d.bg(hex_a(color, 0x17)))
                .focus(move |d| d.border_color(rgb(color)))
                .child(ui::icon(symbol, 17., if active { rgb(color) } else { muted(0.7) }))
                .when(!cramped, |d| {
                    d.child(div().text_size(px(13.)).text_color(muted(if active { 1. } else { 0.76 })).child(label))
                })
                .when(cramped, |d| d.flex_1().justify_center().px_1())
                .when(wide && active, |d| d.child(div().flex_1()).child(ui::icon("chevron-right", 14., rgb(color))))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.settings.section = tab;
                    cx.notify();
                }))
        });
        let nav = div()
            .flex()
            .flex_none()
            .gap_1()
            .when(wide, |d| d.w(px(182.)).flex_col().pr_3().border_r_1().border_color(hex_a(tokens::TEXT, 0x18)))
            .when(!wide, |d| d.flex_wrap())
            .children(options);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(ui::icon_tile(icon, 36., hue))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(19.)).font_weight(FontWeight::SEMIBOLD).child(name))
                    .when(!cramped, |d| d.child(hint(subtitle))),
            )
            .child(
                Self::control("reset-section", if cramped { "Reset" } else { "Reset section" })
                    .aria_label(format!("Reset {name} settings"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.customize(
                            |p, a| {
                                p.reset(section);
                                if section == Section::Appearance {
                                    *a = Appearance::default();
                                }
                            },
                            cx,
                        );
                        if section == Section::Panels {
                            for panel in [Panel::Sessions, Panel::Media] {
                                app.widths.preset(panel, app.settings.prefs);
                            }
                        }
                    })),
            );
        let controls = match section {
            Section::Appearance => self.appearance_controls(cx),
            Section::Layout => self.layout_controls(cx),
            _ => self.area_controls(section, width - if wide { 240. } else { 40. }, cx),
        };
        let body = div()
            .id(("settings-scroll", section as usize))
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .child(header)
            .child(ui::reveal_choice(("settings-enter", section as usize), controls));
        let failed = self.settings.failed.load(std::sync::atomic::Ordering::Relaxed) != 0;
        div()
            .id("settings-page")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_3()
            .p(px(if cramped {
                10.
            } else if wide {
                24.
            } else {
                16.
            }))
            .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    app.close_settings(w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(ui::page_title("settings", "Settings"))
                    .child(div().flex_1())
                    .when(!cramped && !failed, |d| d.child(hint("Saved locally · All workspaces")))
                    .child(
                        Self::control("settings-close", "")
                            .aria_label("Close settings")
                            .track_focus(&self.settings_close_focus)
                            .child(ui::icon("x", 17., muted(0.84)))
                            .on_click(cx.listener(|app, _, w, cx| app.close_settings(w, cx))),
                    ),
            )
            .when(failed, |d| d.child(hint("Changes are active but could not be saved.").text_color(rgb(tokens::PEACH))))
            .child(line())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap(px(if wide { 22. } else { 10. }))
                    .when(!wide, |d| d.flex_col())
                    .child(nav)
                    .child(body),
            )
    }

    fn appearance_controls(&self, cx: &mut Context<Self>) -> Div {
        let a = self.settings.look;
        let p = self.settings.prefs;
        let level = a.transparency();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .child(desktop_preview(a, p))
            .child(div().flex().flex_wrap().gap_2().children(Atmosphere::ALL.map(|palette| {
                let lights = palette.lights();
                let on = palette == p.atmosphere && p.background;
                ui::choice(
                    format!("ambient-{}", palette.label()).into(),
                    format!("Ambient light: {}", palette.label()),
                    on,
                    lights[0],
                )
                .flex_grow(1.)
                .justify_center()
                .py_2()
                .child(
                    div()
                        .size(px(15.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(ui::wash(lights[1], lights[0]))
                        .when(on, |d| d.child(ui::icon("check", 11., rgb(tokens::BG)))),
                )
                .child(palette.label())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.customize(
                        |p, _| {
                            p.atmosphere = palette;
                            p.background = true;
                        },
                        cx,
                    )
                }))
            })))
            .child(
                group()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .py_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(title("Transparency"))
                                    .child(ui::badge(&format!("{level}%"), tokens::ACCENT)),
                            )
                            .child(div().flex().items_center().gap_1().children((0..=8).map(|i| {
                                let value = i * 6;
                                div()
                                    .id(("glass", i as usize))
                                    .tab_index(0)
                                    .aria_label(format!("Transparency {value}%"))
                                    .aria_selected(value == level)
                                    .flex_1()
                                    .py_2()
                                    .cursor_pointer()
                                    .child(div().h(px(8.)).rounded_full().bg(if value <= level {
                                        rgb(tokens::ACCENT)
                                    } else {
                                        muted(0.14)
                                    }))
                                    .hover(|d| d.opacity(0.72))
                                    .focus(|d| d.bg(hex_a(tokens::ACCENT, 0x35)))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.customize(|_, a| *a = a.adjust(value as i16 - a.transparency() as i16), cx)
                                    }))
                            })))
                            .child(div().flex().justify_between().child(hint("Opaque")).child(hint("Glass"))),
                    )
                    .child(line())
                    .child(switch(
                        "Window blur",
                        "Requires transparency and system support.",
                        a.blur(),
                        |_, a| *a = a.toggle_blur(),
                        cx,
                    )),
            )
            .child(
                group()
                    .child(switch(
                        "Background light",
                        "Show the ambient artwork behind each view.",
                        p.background,
                        |p, _| p.background = !p.background,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Animations",
                        if a.animations && ui::reduced_motion() {
                            "Paused by system preferences."
                        } else {
                            "Transitions, glints and motion effects."
                        },
                        a.animations,
                        |_, a| a.animations = !a.animations,
                        cx,
                    )),
            )
    }

    fn layout_controls(&self, cx: &mut Context<Self>) -> Div {
        let p = self.settings.prefs;
        let cards = Density::ALL.map(|density| {
            let selected = p.global == density;
            let hue = density.pick(tokens::SKY_BLUE, tokens::ACCENT, tokens::LILAC);
            ui::choice(format!("density-{}", density.label()).into(), density.label(), selected, hue)
                .flex_col()
                .items_start()
                .flex_grow(1.)
                .w(px(124.))
                .p_3()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .w_full()
                        .h(px(72.))
                        .rounded(px(9.))
                        .bg(hex_a(tokens::CANVAS, 0x95))
                        .p_2()
                        .gap(px(density.pick(3., 5., 8.)))
                        .children((0..density.pick(5, 4, 3)).map(|i| {
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .rounded(px(2.))
                                        .size(px(density.pick(8., 10., 13.)))
                                        .bg(hex_a(hue, if i == 0 { 235 } else { 96 })),
                                )
                                .child(
                                    div()
                                        .w(relative(if i % 2 == 0 { 0.64 } else { 0.47 }))
                                        .h(px(4.))
                                        .rounded_full()
                                        .bg(hex_a(tokens::TEXT, 0x69)),
                                )
                        })),
                )
                .child(div().flex().gap_2().items_center().child(ui::selection_mark(selected)).child(density.label()))
                .on_click(cx.listener(move |app, _, _, cx| app.customize(|p, _| p.global = density, cx)))
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .child(title("Default density"))
            .child(div().flex().flex_wrap().gap_2().children(cards))
            .child(hint("Individual overrides stay in place. Small windows always keep essential controls within reach."))
            .child(
                group()
                    .child(div().flex().flex_col().py_3().gap_2().child(title("Start on")).child(
                        div().flex().flex_wrap().gap_1().children(std::iter::once(Page::Chat).chain(RAIL).map(|page| {
                            ui::choice(format!("home-{}", page.label()).into(), page.label(), page == p.home, tokens::LILAC)
                                .child(ui::icon(page.icon(), 14., muted(0.8)))
                                .child(page.label())
                                .on_click(cx.listener(move |app, _, _, cx| app.customize(|p, _| p.home = page, cx)))
                        })),
                    ))
                    .child(line())
                    .child(switch(
                        "Activity in toolbar",
                        "Show the studio status when there is space.",
                        p.activity,
                        |p, _| p.activity = !p.activity,
                        cx,
                    )),
            )
    }

    fn area_controls(&self, section: Section, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.settings.prefs;
        let mut rows = group();
        for (i, area) in Area::ALL.into_iter().filter(|a| a.section() == section).enumerate() {
            if i > 0 {
                rows = rows.child(line());
            }
            let picker =
                div().flex().flex_wrap().gap_1().children(std::iter::once(None).chain(Density::ALL.map(Some)).map(|mode| {
                    let text = mode.map_or("Default", Density::label);
                    let id = format!("{}-{text}", area.name());
                    ui::choice(id.into(), format!("{} · {text}", area.name()), p.selection(area) == mode, section.info().2)
                        .child(text)
                        .on_click(cx.listener(move |app, _, _, cx| app.customize(|p, _| p.set(area, mode), cx)))
                }));
            rows = rows.child(
                div()
                    .flex()
                    .py_3()
                    .gap_2()
                    .when(width < 535., |d| d.flex_col())
                    .when(width >= 535., |d| d.items_center().justify_between())
                    .child(title(area.name()))
                    .child(picker),
            );
        }
        let content = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_3()
            .child(hint(format!("Default follows Layout · {}", p.global.label())))
            .child(rows);
        match section {
            Section::Chat => content.child(
                group()
                    .child(switch(
                        "Opening animation",
                        "Play “Push anything” before the logo in empty chats.",
                        p.intro,
                        |p, _| p.intro = !p.intro,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Enter to send",
                        "When off, use Ctrl or ⌘ + Enter to send. Shift + Enter always starts a new line.",
                        p.send_enter,
                        |p, _| p.send_enter = !p.send_enter,
                        cx,
                    )),
            ),
            Section::Panels => content.child(
                group()
                    .child(switch(
                        "Chat timestamps",
                        "Show when each conversation was updated.",
                        p.timestamps,
                        |p, _| p.timestamps = !p.timestamps,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Recent videos",
                        "Keep a shortcut to recent work below your chats.",
                        p.recent,
                        |p, _| p.recent = !p.recent,
                        cx,
                    )),
            ),
            _ => content,
        }
    }
}
