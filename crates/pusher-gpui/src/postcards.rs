//! Rosefall landscape illustrations and the fresh-chat shortcuts.
use super::*;
use gpui::{relative, svg};

pub fn sky() -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .absolute()
                .size_full()
                .path("studio/aurora.svg")
                .text_color(hex_a(tokens::ACCENT, 0x49)),
        )
        .child(
            svg()
                .w(relative(0.97))
                .max_w(px(800.))
                .h_full()
                .path("studio/stars.svg")
                .text_color(hex_a(0xffc6db, 0xbc)),
        )
}

pub fn film() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w_full()
        .py_1()
        .child(
            svg()
                .path("studio/film.svg")
                .w(px(126.))
                .h(px(70.))
                .text_color(rgb(tokens::LILAC)),
        )
}

#[derive(Clone, Copy)]
struct Scene {
    page: Page,
    label: &'static str,
    art: &'static str,
    horizon: u32,
    sky: u32,
    ink: u32,
    light: u32,
}

const SCENES: [Scene; 3] = [
    Scene {
        page: Page::Studio,
        label: "Flow",
        art: "studio/dusk.svg",
        sky: 0x602343,
        horizon: 0xff987c,
        ink: 0x291123,
        light: 0xffdfb2,
    },
    Scene {
        page: Page::Calendar,
        label: "Calendar",
        art: "studio/city.svg",
        sky: 0x332158,
        horizon: 0xc699ec,
        ink: 0x1c1431,
        light: 0xffdeef,
    },
    Scene {
        page: Page::Metrics,
        label: "Metrics",
        art: "studio/tides.svg",
        sky: 0x143650,
        horizon: 0x76d6cd,
        ink: 0x0f2330,
        light: 0xb7f4eb,
    },
];

impl Scene {
    fn artwork(self, height: f32) -> Div {
        let sun = height * 0.39;
        div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .bg(gpui::linear_gradient(
                172.,
                gpui::linear_color_stop(rgb(self.sky), 0.),
                gpui::linear_color_stop(rgb(self.horizon), 0.72),
            ))
            .child(
                div()
                    .absolute()
                    .right(relative(0.18))
                    .top(px(height * 0.16))
                    .size(px(sun))
                    .rounded_full()
                    .bg(rgb(self.light))
                    .shadow(vec![ui::glow_shadow(self.light, 0.65, sun * 0.84)]),
            )
            .child(
                svg()
                    .absolute()
                    .size_full()
                    .path("studio/stars.svg")
                    .text_color(hex_a(0xffffff, 0x98)),
            )
            .child(
                svg()
                    .absolute()
                    .size_full()
                    .path(self.art)
                    .text_color(rgb(self.ink)),
            )
    }
}

/// Three overlapping frames from the same set as the welcome cards.
pub fn storyboard() -> Div {
    div()
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(px(140.))
        .w_full()
        .overflow_hidden()
        .child(
            svg()
                .absolute()
                .size_full()
                .path("studio/aurora.svg")
                .text_color(hex_a(tokens::LILAC, 0x65)),
        )
        .child(
            div()
                .relative()
                .w(px(270.))
                .h(px(112.))
                .flex_none()
                .children(
                    [(2, 2., 26.), (1, 154., 26.), (0, 78., 4.)].map(|(index, x, y)| {
                        let scene = SCENES[index];
                        div()
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(114.))
                            .p(px(5.))
                            .rounded(px(11.))
                            .border_1()
                            .border_color(hex_a(scene.light, 0x88))
                            .bg(ui::wash(scene.ink, 0x140f18))
                            .shadow(vec![ui::shadow(0.45, 18., 6., 0.)])
                            .child(scene.artwork(56.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .pt_1()
                                    .px_1()
                                    .child(ui::icon(scene.page.icon(), 12., rgb(scene.light)))
                                    .child(
                                        div()
                                            .h(px(3.))
                                            .rounded_full()
                                            .flex_1()
                                            .bg(hex_a(scene.light, 0x52)),
                                    )
                                    .child(div().size(px(5.)).rounded_full().bg(rgb(scene.light))),
                            )
                    }),
                ),
        )
}

impl PusherApp {
    pub(crate) fn studio_shortcuts(&self, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        let narrow = width < 500.;
        let art_height = (width * 0.108).clamp(42., if height < 680. { 54. } else { 82. });
        div()
            .flex()
            .flex_none()
            .w(relative(if width < 580. { 0.94 } else { 0.83 }))
            .max_w(px(780.))
            .gap(px(if narrow { 7. } else { 12. }))
            .children(SCENES.map(|scene| {
                let page = scene.page;
                div()
                    .id(SharedString::from(format!("shortcut-{}", scene.label)))
                    .tab_index(0)
                    .aria_label(page.label())
                    .flex_1()
                    .min_w_0()
                    .rounded(px(14.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(hex_a(scene.light, 0x3b))
                    .bg(ui::wash(scene.ink, 0x141018))
                    .shadow(vec![ui::shadow(0.24, 18., 6., -5.)])
                    .cursor_pointer()
                    .hover(move |s| s.border_color(rgb(scene.light)).bg(rgb(scene.ink)))
                    .focus(move |s| s.border_color(rgb(scene.light)))
                    .child(scene.artwork(art_height))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(if narrow { 7. } else { 12. }))
                            .h(px(if narrow { 34. } else { 41. }))
                            .child(ui::icon(
                                page.icon(),
                                if narrow { 14. } else { 16. },
                                rgb(scene.light),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(if narrow { 12. } else { 13. }))
                                    .child(scene.label),
                            )
                            .children(
                                (!narrow).then(|| ui::icon("arrow-up-right", 14., muted(0.66))),
                            ),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if page == Page::Metrics {
                            app.metrics.slot = None;
                        }
                        app.go(page, cx)
                    }))
            }))
    }
}
