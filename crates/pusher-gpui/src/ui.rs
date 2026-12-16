//! Reusable visual building blocks: icons, glass panes, chips, avatars,
//! sparklines, progress bars and the retained-scene motion sprites
//! (pulse rings, spinners, shimmer, glows, falling petals).
//!
//! Every looping effect here is an SVG sprite driven by gpui's
//! `TimedTransformation`: the window moves the already-painted sprite on the
//! GPU scene and re-presents it, so idling costs no view re-render.

use crate::data;
use crate::logic;
use crate::tokens::{self, hex_a, muted, tint};
use gpui::{
    BoxShadow, Corners, Div, Easing, FontWeight, Hsla, IntoElement, ParentElement, PathBuilder,
    Rgba, SharedString, Styled, Svg, TimedTransformation, Transformation, canvas, div, fill,
    hsla, linear_color_stop, linear_gradient, point, px, rgb, size, svg,
};
use std::time::Duration;

/// Cap for retained-scene presents while only sprites animate.
pub const SPRITE_FPS: f32 = 30.0;

pub fn icon(name: &str, px_size: f32, color: impl Into<Hsla>) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(px_size))
        .flex_none()
        .text_color(color)
}

fn fx(name: &str, w: f32, h: f32, color: impl Into<Hsla>) -> Svg {
    svg()
        .path(SharedString::from(format!("fx/{name}.svg")))
        .w(px(w))
        .h(px(h))
        .flex_none()
        .text_color(color)
}

pub fn shadow(alpha: f32, blur: f32, dy: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(0.0, 0.0, 0.0, alpha),
        offset: point(px(0.0), px(dy)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

pub fn glow_shadow(hex: u32, alpha: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color: Hsla::from(hex_a(hex, (alpha.clamp(0.0, 1.0) * 255.0) as u8)),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// Gentle Shell panel: near-black fill, 16px corners, neutral hairline border.
pub fn panel() -> Div {
    div()
        .rounded(px(tokens::PANEL_RADIUS))
        .bg(hex_a(tokens::PANEL, 0xf4))
        .border_1()
        .border_color(rgb(tokens::PANEL_BORDER))
}

pub fn glass_card() -> Div {
    div()
        .rounded_xl()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(tint(0x20), 0.0),
            linear_color_stop(tint(0x0e), 1.0),
        ))
        .border_1()
        .border_color(tint(0x28))
        .shadow(vec![shadow(0.28, 20.0, 8.0, -6.0)])
}

/// Rounded gradient tile holding an icon.
pub fn icon_tile(name: &str, tile: f32, hue: u32) -> Div {
    div()
        .size(px(tile))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(tile * 0.3))
        .bg(linear_gradient(
            135.0,
            linear_color_stop(hex_a(hue, 0x4a), 0.0),
            linear_color_stop(hex_a(hue, 0x14), 1.0),
        ))
        .border_1()
        .border_color(hex_a(hue, 0x55))
        .child(icon(name, tile * 0.5, rgb(hue)))
}

/// Gradient initial avatar.
pub fn avatar(initial: &str, diameter: f32, hue: u32) -> Div {
    div()
        .size(px(diameter))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(linear_gradient(
            135.0,
            linear_color_stop(rgb(hue), 0.0),
            linear_color_stop(tokens::mix_hex(hue, tokens::ACCENT_STRONG, 0.7, 1.0), 1.0),
        ))
        .shadow(vec![glow_shadow(hue, 0.35, 16.0)])
        .text_color(rgb(tokens::BG))
        .font_weight(FontWeight::BOLD)
        .text_size(px(diameter * 0.42))
        .child(initial.to_uppercase())
}

/// Pill with an icon and a label.
pub fn chip(icon_name: &str, label: impl Into<SharedString>, hue: u32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.0))
        .px(px(9.0))
        .py(px(3.0))
        .rounded_full()
        .bg(hex_a(hue, 0x1f))
        .border_1()
        .border_color(hex_a(hue, 0x44))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(hue))
        .child(icon(icon_name, 12.0, rgb(hue)))
        .child(label.into())
}

pub fn status_chip(state: &str) -> Div {
    let (name, hue) = data::state_style(state);
    let glyph = if state == "rendering" {
        spinner(12.0, rgb(hue)).into_any_element()
    } else {
        icon(name, 12.0, rgb(hue)).into_any_element()
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.0))
        .px(px(9.0))
        .py(px(3.0))
        .rounded_full()
        .bg(hex_a(hue, 0x1f))
        .border_1()
        .border_color(hex_a(hue, 0x44))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(hue))
        .child(glyph)
        .child(state.to_owned())
}

pub fn section_header(icon_name: &str, title: &str, hint: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .w_full()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(icon_name, 14.0, rgb(tokens::ACCENT)))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(muted(0.7))
                        .child(title.to_uppercase()),
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(muted(0.4))
                .child(hint.to_owned()),
        )
}

// --- motion sprites ---------------------------------------------------------

pub fn spinner(px_size: f32, color: impl Into<Hsla>) -> Svg {
    icon("loader-circle", px_size, color).with_timed_transformation(
        TimedTransformation::rotation(Duration::from_millis(900), Transformation::default())
            .with_max_fps(SPRITE_FPS),
    )
}

/// Solid dot with an expanding ring (connected / rendering indicator).
pub fn pulse_dot(hue: u32, dot: f32, live: bool) -> Div {
    let base = div()
        .relative()
        .size(px(dot))
        .flex_none()
        .child(div().size(px(dot)).rounded_full().bg(if live {
            rgb(hue)
        } else {
            rgb(0x8c6f7d)
        }));
    if !live {
        return base;
    }
    base.child(
        fx("ring", dot, dot, rgb(hue))
            .absolute()
            .top_0()
            .left_0()
            .with_timed_transformation(
                TimedTransformation::new(Duration::from_millis(1900))
                    .from(Transformation::alpha(0.9))
                    .to(Transformation::scale(size(3.0, 3.0)).with_alpha(0.0))
                    .with_scale_easing(Easing::EaseOutQuint)
                    .with_max_fps(SPRITE_FPS),
            ),
    )
}

/// Progress bar. `frac` of `width` is filled; a shimmer sweeps across the
/// fill while `shimmer` is set.
pub fn progress_bar(width: f32, frac: f32, shimmer: bool) -> Div {
    let fill_w = (width * frac.clamp(0.0, 1.0)).max(6.0);
    let mut fill_el = div()
        .relative()
        .h_full()
        .w(px(fill_w))
        .rounded_full()
        .overflow_hidden()
        .bg(linear_gradient(
            90.0,
            linear_color_stop(rgb(tokens::ACCENT_STRONG), 0.0),
            linear_color_stop(rgb(tokens::ACCENT), 1.0),
        ));
    if shimmer {
        fill_el = fill_el.child(
            fx("shimmer", 64.0, 6.0, rgba_white(0.75))
                .absolute()
                .top_0()
                .left_0()
                .with_timed_transformation(
                    TimedTransformation::new(Duration::from_millis(1400))
                        .from(Transformation::translate(point(px(-64.0), px(0.0))))
                        .to(Transformation::translate(point(px(fill_w), px(0.0))))
                        .with_max_fps(SPRITE_FPS),
                ),
        );
    }
    div()
        .w(px(width))
        .h(px(6.0))
        .flex_none()
        .rounded_full()
        .bg(tint(0x1a))
        .child(fill_el)
}

fn rgba_white(a: f32) -> Rgba {
    Rgba { r: 1.0, g: 1.0, b: 1.0, a }
}

/// Small deterministic xorshift generator for scattering petals.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }
}

/// Soft pink glows and falling Rosefall petals, all retained-scene sprites.
pub fn backdrop(w: f32, h: f32) -> Div {
    let mut layer = div().absolute().inset_0().overflow_hidden();

    // Breathing, drifting radial glows behind everything.
    let glows: [(f32, f32, f32, u32, u8, u64, f32); 3] = [
        (0.12, 0.18, 760.0, tokens::ACCENT, 0x40, 13_000, 46.0),
        (0.86, 0.78, 880.0, tokens::LILAC, 0x2c, 17_000, -52.0),
        (0.58, 0.02, 560.0, tokens::ACCENT_STRONG, 0x30, 11_000, 38.0),
    ];
    for (fx_, fy, d, hue, a, period, drift) in glows {
        layer = layer.child(
            fx("glow", d, d, hex_a(hue, a))
                .absolute()
                .left(px(w * fx_ - d / 2.0))
                .top(px(h * fy - d / 2.0))
                .with_timed_transformation(
                    TimedTransformation::new(Duration::from_millis(period))
                        .from(Transformation::alpha(0.45))
                        .to(Transformation::translate(point(px(drift), px(drift * 0.6)))
                            .with_alpha(1.0))
                        .with_easing(Easing::EaseInOut)
                        .alternate()
                        .with_max_fps(SPRITE_FPS),
                ),
        );
    }

    // Petals: each spawns at its own height, fades in, then tumbles and drifts
    // past the bottom edge (parallax: bigger = faster = more opaque).
    let mut rng = Rng(0x51f1_5eed);
    for i in 0..30usize {
        let l = i % 3;
        let depth = 0.6 + l as f32 * 0.32;
        let len = (24.0 + rng.next() * 40.0) * depth;
        let width = len * 0.6;
        let x = rng.next() * w;
        let y0 = h * rng.next().powi(3) * 0.8;
        let travel = h - y0 + len * 1.5;
        let period = ((105.0 - l as f32 * 24.0) * (0.8 + rng.next() * 0.5) * 1000.0) as u64;
        let drift = (rng.next() - 0.35) * 150.0 * depth;
        let spin = (rng.next() - 0.4) * 7.0;
        let rot0 = (rng.next() - 0.5) * 3.0;
        let alpha = (0.34 + rng.next() * 0.28) * (0.65 + l as f32 * 0.2);
        let (body, shine) = tokens::PETAL_SHADES[l];

        let motion = TimedTransformation::new(Duration::from_millis(period))
            .from(Transformation::rotate(gpui::radians(rot0)).with_alpha(0.0))
            .to(Transformation::translate(point(px(drift), px(travel)))
                .with_rotation(gpui::radians(rot0 + spin))
                .with_alpha(1.0))
            .with_alpha_easing(Easing::EaseOutQuint)
            .with_max_fps(SPRITE_FPS);

        layer = layer
            .child(
                fx("petal", width, len, hex_a(body, (alpha * 255.0) as u8))
                    .absolute()
                    .left(px(x))
                    .top(px(y0))
                    .with_timed_transformation(motion),
            )
            .child(
                fx("petal-shine", width, len, hex_a(shine, (alpha * 0.8 * 255.0) as u8))
                    .absolute()
                    .left(px(x))
                    .top(px(y0))
                    .with_timed_transformation(motion),
            );
    }
    layer
}

/// An asymmetrical rose-ink wash behind the chat itself. Soft edges are part
/// of the artwork; they are not a substitute for native backdrop blur.
pub fn chat_atmosphere(w: f32, h: f32) -> Div {
    let scale = (w * 0.8).max(h);
    let mut layer = div().absolute().inset_0().overflow_hidden();
    let reduced_motion =
        std::env::var_os("PUSHER_REDUCED_MOTION").is_some_and(|value| value == "1");
    let clouds = [
        // x, y, diameter, color, alpha, drift
        (0.71, 0.15, 1.16, 0x642139, 0xc0, -26.0),
        (0.48, 0.32, 0.89, 0x401328, 0xce, 19.0),
        (0.78, 0.40, 0.80, 0x752642, 0x96, 32.0),
        (0.28, 0.69, 0.68, 0x5a2449, 0xaa, -22.0),
        (0.58, 0.70, 0.90, 0x200914, 0xcf, 17.0),
        (0.94, 0.73, 0.67, 0x4d182c, 0xc8, -18.0),
    ];
    for (i, (x, y, diameter, hue, alpha, drift)) in clouds.into_iter().enumerate() {
        let d = scale * diameter;
        let cloud = fx("glow", d, d, hex_a(hue, alpha))
            .absolute()
            .left(px(w * x - d / 2.0))
            .top(px(h * y - d / 2.0));
        layer = if reduced_motion {
            layer.child(cloud)
        } else {
            layer.child(cloud.with_timed_transformation(
                TimedTransformation::new(Duration::from_millis(13_000 + i as u64 * 1_400))
                    .to(Transformation::translate(point(px(drift), px(-drift * 0.45))))
                    .with_easing(Easing::EaseInOut)
                    .alternate()
                    .with_max_fps(SPRITE_FPS),
            ))
        };
    }
    layer
}

// --- sparkline ----------------------------------------------------------------

/// Smooth sparkline that draws itself in as `reveal` goes 0 -> 1.
pub fn sparkline(values: &'static [f32], w: f32, h: f32, hue: u32, reveal: f32) -> Div {
    let pts = logic::sparkline_points(values, w, h, 4.0);
    let end = pts.last().copied();
    let shown = logic::partial_points(&pts, reveal);
    let mut wrap = div().relative().w(px(w)).h(px(h)).flex_none();
    wrap = wrap.child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if shown.len() < 2 {
                    return;
                }
                let o = bounds.origin;
                let at = |p: (f32, f32)| point(o.x + px(p.0), o.y + px(p.1));
                let curve = |b: &mut PathBuilder| {
                    b.move_to(at(shown[0]));
                    for pair in shown.windows(2) {
                        let (a, c) = (pair[0], pair[1]);
                        let mx = (a.0 + c.0) / 2.0;
                        b.cubic_bezier_to(at(c), at((mx, a.1)), at((mx, c.1)));
                    }
                };
                let last = shown[shown.len() - 1];
                let first = shown[0];
                let mut area = PathBuilder::fill();
                curve(&mut area);
                area.line_to(at((last.0, h)));
                area.line_to(at((first.0, h)));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(
                        path,
                        linear_gradient(
                            180.0,
                            linear_color_stop(hex_a(hue, 0x48), 0.0),
                            linear_color_stop(hex_a(hue, 0x00), 1.0),
                        ),
                    );
                }
                let mut line = PathBuilder::stroke(px(2.0));
                curve(&mut line);
                if let Ok(path) = line.build() {
                    window.paint_path(path, rgb(hue));
                }
                let r = 3.0;
                window.paint_quad(
                    fill(
                        gpui::Bounds::new(
                            point(o.x + px(last.0 - r), o.y + px(last.1 - r)),
                            size(px(r * 2.0), px(r * 2.0)),
                        ),
                        rgb(hue),
                    )
                    .corner_radii(Corners::all(px(r))),
                );
            },
        )
        .size_full(),
    );
    if let (true, Some((x, y))) = (reveal >= 1.0, end) {
        wrap = wrap.child(
            div()
                .absolute()
                .left(px(x - 3.0))
                .top(px(y - 3.0))
                .child(pulse_dot(hue, 6.0, true)),
        );
    }
    wrap
}

/// Empty-state block (icon in a glowing tile, title, hint).
pub fn empty_state(icon_name: &str, title: &str, hint: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .py_6()
        .child(
            icon_tile(icon_name, 44.0, tokens::ACCENT)
                .shadow(vec![glow_shadow(tokens::ACCENT, 0.25, 26.0)]),
        )
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(div().text_size(px(12.0)).text_color(muted(0.5)).child(hint.to_owned()))
}
