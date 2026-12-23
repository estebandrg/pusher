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
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .gap_1()
                .child(title(label))
                .child(hint(detail)),
        )
        .child(
            div()
                .relative()
                .w(px(40.))
                .h(px(23.))
                .flex_none()
                .rounded_full()
                .bg(if on {
                    ui::wash(0xffa3bd, tokens::ACCENT)
                } else {
                    ui::wash(0x534553, 0x392f3d)
                })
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
    let tint = if prefs.background {
        prefs.atmosphere.shadows()[0]
    } else {
        0x1a151e
    };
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
                        .child(
                            svg()
                                .path("brand/signature.svg")
                                .w(relative(0.68))
                                .h(px(38.))
                                .text_color(rgb(0xffd6e6)),
                        )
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
                    d.child(
                        div()
                            .text_size(px(13.))
                            .text_color(muted(if active { 1. } else { 0.76 }))
                            .child(label),
                    )
                })
                .when(cramped, |d| d.flex_1().justify_center().px_1())
                .when(wide && active, |d| {
                    d.child(div().flex_1()).child(ui::icon("chevron-right", 14., rgb(color)))
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.settings.section = tab;
                    cx.notify();
                }))
        });
        let nav = div()
            .flex()
            .flex_none()
            .gap_1()
            .when(wide, |d| {
                d.w(px(182.))
                    .flex_col()
                    .pr_3()
                    .border_r_1()
                    .border_color(hex_a(tokens::TEXT, 0x18))
            })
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
            .when(failed, |d| {
                d.child(hint("Changes are active but could not be saved.").text_color(rgb(tokens::PEACH)))
            })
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
                            .child(glass_slider(level, cx))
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
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(ui::selection_mark(selected))
                        .child(density.label()),
                )
                .on_click(cx.listener(move |app, _, _, cx| app.customize(|p, _| p.global = density, cx)))
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .child(title("Default density"))
            .child(div().flex().flex_wrap().gap_2().children(cards))
            .child(hint(
                "Individual overrides stay in place. Small windows always keep essential controls within reach.",
            ))
            .child(
                group()
                    .child(
                        div().flex().flex_col().py_3().gap_2().child(title("Start on")).child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .children(std::iter::once(Page::Chat).chain(RAIL).map(|page| {
                                    ui::choice(
                                        format!("home-{}", page.label()).into(),
                                        page.label(),
                                        page == p.home,
                                        tokens::LILAC,
                                    )
                                    .child(ui::icon(page.icon(), 14., muted(0.8)))
                                    .child(page.label())
                                    .on_click(cx.listener(move |app, _, _, cx| app.customize(|p, _| p.home = page, cx)))
                                })),
                        ),
                    )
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
            let picker = div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(std::iter::once(None).chain(Density::ALL.map(Some)).map(|mode| {
                    let text = mode.map_or("Default", Density::label);
                    let id = format!("{}-{text}", area.name());
                    ui::choice(
                        id.into(),
                        format!("{} · {text}", area.name()),
                        p.selection(area) == mode,
                        section.info().2,
                    )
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
                        "Chats on the right",
                        "Place conversations to the right of the workspace.",
                        p.chats_right,
                        |p, _| p.chats_right = !p.chats_right,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Navigation on the right",
                        "Dock the page icons on the right edge.",
                        p.nav_right,
                        |p, _| p.nav_right = !p.nav_right,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Media on the right",
                        "Place the library to the right of the workspace.",
                        p.media_right,
                        |p, _| p.media_right = !p.media_right,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Adaptive chat strip",
                        "Use numbered chats when space runs low. Compact always uses the strip.",
                        p.auto_rail,
                        |p, _| p.auto_rail = !p.auto_rail,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Chat title previews",
                        "Show the conversation name when hovering over a number.",
                        p.rail_titles,
                        |p, _| p.rail_titles = !p.rail_titles,
                        cx,
                    ))
                    .child(line())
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
            Section::Studio => content.child(group()
                .child(title("Creative Engine"))
                .child(hint("This workspace only · Applies to new chat productions. Voice provider: Models → Voiceover."))
                .child(self.creative_controls(false, cx))
                .child(hint("Economy: up to 3 planner rounds instead of 6. Brand references: brand.txt alongside creative.json.")))
                .child(
                group()
                    .child(title("Calendar"))
                    .child(switch(
                        "Sunday first",
                        "Start both the weekly board and month grid on Sunday.",
                        p.sunday_first,
                        |p, _| p.sunday_first = !p.sunday_first,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Agenda view",
                        "Show scheduled posts as a list for every date range.",
                        p.calendar_agenda,
                        |p, _| p.calendar_agenda = !p.calendar_agenda,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Video previews",
                        "Show available thumbnails outside Compact mode.",
                        p.calendar_previews,
                        |p, _| p.calendar_previews = !p.calendar_previews,
                        cx,
                    ))
                    .child(line())
                    .child(switch(
                        "Account filters",
                        "Show account selectors below the platform filters.",
                        p.account_filters,
                        |p, _| p.account_filters = !p.account_filters,
                        cx,
                    )),
            ),
            _ => content,
        }
    }
}

#[test]
fn glass_track_maps_clicks_and_clamps_drags() {
    assert_eq!(glass_level(-10., 10., 96.), 0);
    assert_eq!(glass_level(52., 10., 96.), 21);
    assert_eq!(glass_level(161., 10., 96.), 48);
}

struct GlassDrag;
fn glass_level(x: f32, start: f32, width: f32) -> u8 {
    (((x - start) / width.max(1.)).clamp(0., 1.) * 48.).round() as u8
}

fn glass_slider(level: u8, cx: &mut Context<PusherApp>) -> Stateful<Div> {
    let ratio = f32::from(level) / 48.;
    let track = std::rc::Rc::new(Cell::new((0., 1.)));
    let bounds = track.clone();
    let set = |app: &mut PusherApp, x, left, width, cx: &mut Context<PusherApp>| {
        let value = glass_level(x, left, width);
        app.customize(|_, a| *a = a.adjust(i16::from(value) - i16::from(a.transparency())), cx)
    };
    div()
        .id("glass-slider")
        .tab_index(0)
        .aria_label(format!("Transparency {level}%. Use arrow keys to adjust."))
        .relative()
        .flex()
        .items_center()
        .h(px(32.))
        .mx_2()
        .cursor_pointer()
        .focus(|d| d.bg(hex_a(tokens::ACCENT, 0x15)))
        .child(
            gpui::canvas(
                move |b, _, _| bounds.set((b.origin.x.as_f32(), b.size.width.as_f32())),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(px(6.))
                .rounded_full()
                .bg(muted(0.15))
                .child(
                    div()
                        .w(relative(ratio))
                        .h_full()
                        .rounded_full()
                        .bg(ui::wash(tokens::LILAC, tokens::ACCENT)),
                )
                .child(
                    div()
                        .absolute()
                        .left(relative(ratio))
                        .top(px(-6.))
                        .ml(px(-9.))
                        .size(px(18.))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(tokens::ACCENT))
                        .bg(rgb(tokens::TEXT))
                        .shadow(vec![ui::glow_shadow(tokens::ACCENT, 0.4, 12.)]),
                ),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                let (left, width) = track.get();
                set(app, e.position.x.as_f32(), left, width, cx)
            }),
        )
        .on_drag(GlassDrag, |_, _, _, cx| cx.new(|_| SplitterPreview))
        .on_drag_move(cx.listener(move |app, e: &DragMoveEvent<GlassDrag>, _, cx| {
            set(
                app,
                e.event.position.x.as_f32(),
                e.bounds.origin.x.as_f32(),
                e.bounds.size.width.as_f32(),
                cx,
            )
        }))
        .on_key_down(cx.listener(|app, e: &KeyDownEvent, w, cx| {
            let delta = match e.keystroke.key.as_str() {
                "left" | "down" => -1,
                "right" | "up" => 1,
                "home" => -48,
                "end" => 48,
                _ => return,
            };
            w.prevent_default();
            cx.stop_propagation();
            app.customize(|_, a| *a = a.adjust(delta), cx)
        }))
}

impl PusherApp {
    /// Provider selection is workspace state, not an app-wide appearance preference.
    pub(crate) fn creative_controls(&self, voice: bool, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap_3().min_w_0();
        let profile = match &self.creative {
            Ok(p) => p,
            Err(e) => return body.child(hint(e.clone())),
        };
        for &(key, label, values) in pusher_core::creative::OPTIONS {
            if voice != matches!(key, "voice" | "speaker" | "alignment") || (matches!(key,"speaker" | "alignment") && profile.provider() != "kokoro") {
                continue;
            }
            let mut choices = div().flex().flex_wrap().gap_2();
            for &value in values {
                let caption = match value {
                    "fish" => "Fish Audio · Cloud",
                    "kokoro" => "Kokoro · Local",
                    "whisper" => "Whisper · Local",
                    "disabled" => "Off",
                    "anonymous" => "Public search · No login",
                    "online" => "Allow online lookup",
                    "offline" => "Cache only",
                    "procedural" => "Procedural · Local",
                    "musicgen" => "MusicGen · Local",
                    "lyria" => "Lyria · Google",
                    "estimated" => "Estimated",
                    other => other,
                };
                choices = choices.child(
                    ui::choice(format!("creative-{key}-{value}").into(), caption, profile.get(key) == value, tokens::LILAC)
                        .child(caption)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let path = app.client.local_dir().join("creative.json");
                            let saved = pusher_core::creative::Profile::read(&path).and_then(|mut updated| {
                                updated.set(key, value)?;
                                super::appearance::save_record(&path, &updated.encode()).map_err(|e| e.to_string())?;
                                Ok(updated)
                            });
                            match saved {
                                Ok(profile) => {
                                    if key == "voice" { app.studio.clear_narration_draft(); }
                                    app.creative = Ok(profile);
                                    app.creative_error = None;
                                }
                                Err(e) => app.creative_error = Some(format!("Not saved: {e}")),
                            }
                            cx.notify();
                        })),
                );
            }
            body = body.child(title(label)).child(choices);
            if key == "youtube" {
                body = body.child(hint("Allow public search terms to be sent to YouTube via yt-dlp. Approve each video and time range separately. No publishing account or cookies."));
            }
            if key == "catalogs" {
                body = body.child(hint("Online lookup sends search terms to Openverse and component requests to GitHub. Audio imports require confirmation."));
            }
            if key == "music" {
                body = body.child(hint(match profile.get(key) {
                    "lyria" => "After confirmation, Google receives the prompt and may charge for a full 30-second clip. Requires lyria.key.",
                    "musicgen" => "Local model required. Meta MusicGen weights are for non-commercial use.",
                    _ => "Original beats and chords. No model or network needed.",
                }));
            }
        }
        body.children(self.creative_error.clone().map(hint))
    }
}
