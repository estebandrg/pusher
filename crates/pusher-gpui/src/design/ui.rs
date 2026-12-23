//! Reusable visual building blocks: icons, glass panes, chips, avatars,
//! sparklines, progress bars and the retained-scene motion sprites
//! (pulse rings, spinners, shimmer, glows, falling petals).
//!
//! Every looping effect here is an SVG sprite driven by gpui's
//! `TimedTransformation`: the window moves the already-painted sprite on the
//! GPU scene and re-presents it, so idling costs no view re-render.

use crate::data;
use crate::tokens::{self, hex_a, muted, tint};
use gpui::{
    Animation, AnimationExt as _, AnyElement, BoxShadow, Div, Easing, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Rgba, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Svg, TimedTransformation, Transformation, div,
    hsla, linear_color_stop, linear_gradient, point, px, rgb, size, svg,
};
use std::time::Duration;

/// Cap for retained-scene presents while only sprites animate.
pub const SPRITE_FPS: f32 = 30.0;

thread_local! {
    static GLASS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static REDUCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PAUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While the window is in the background the backdrop holds still: nobody sees
/// it, and the sprites would keep the GPU presenting 30 frames a second.
pub fn set_backdrop_paused(value: bool) { PAUSED.set(value); }
fn backdrop_paused() -> bool { PAUSED.get() }

pub fn set_reduced_motion(value: bool) { REDUCED.set(value); }
pub fn reduced_motion() -> bool { REDUCED.get() }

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

/// Every glow is rasterized once at this size and scaled on the GPU. GPUI
/// rasterizes an SVG on the UI thread for each distinct pixel size, and a
/// 1000 px glow costs seconds in a debug build.
const GLOW_BASE: f32 = 256.0;
/// Petals are rasterized once, at this size, then scaled.
const PETAL_BASE: (f32, f32) = (40.0, 66.0);

fn glow_sprite(name: &str, centre: (f32, f32), base: (f32, f32), color: impl Into<Hsla>) -> Svg {
    fx(name, base.0, base.1, color)
        .absolute()
        .left(px(centre.0 - base.0 / 2.0))
        .top(px(centre.1 - base.1 / 2.0))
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

pub fn wash(first: u32, last: u32) -> gpui::Background {
    linear_gradient(145., linear_color_stop(rgb(first), 0.), linear_color_stop(rgb(last), 1.))
}

pub fn mark(name: &str, side: f32, hue: u32) -> Svg {
    svg().path(SharedString::from(format!("brand/{name}.svg")))
        .size(px(side)).flex_none().text_color(rgb(hue))
}

pub fn section_label(icon_name: &str, text: &'static str, hue: u32) -> Div {
    div().flex().items_center().gap_2().flex_none()
        .child(icon(icon_name, 16., rgb(hue)))
        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(tokens::TEXT)).child(text))
}

/// A single engraved orbit shared by illustrated empty states.
pub fn orbit() -> Svg {
    svg().path("brand/orbit.svg").w(px(272.)).h(px(112.))
        .text_color(hex_a(tokens::ACCENT, 0xb0))
}

pub fn set_glass(level: u8) { GLASS.set(level.min(48)); }

pub fn card_wash(first: u32, last: u32) -> gpui::Background {
    let alpha = 255 - 3 * GLASS.get();
    linear_gradient(155., linear_color_stop(hex_a(first, alpha), 0.), linear_color_stop(hex_a(last, alpha), 1.))
}

pub fn surface_alpha(transparency: u8, chat: bool) -> u8 {
    let alpha = sidebar_alpha(transparency);
    if chat { alpha / 3 } else { alpha }
}

fn sidebar_alpha(transparency: u8) -> u8 {
    247 - transparency.min(48) * 4
}

/// Tint only the surface, never text, thumbnails or controls.
pub fn sidebar(transparency: u8) -> Div {
    let a = sidebar_alpha(transparency);
    panel().bg(linear_gradient(165., linear_color_stop(hex_a(0x1c131c, a), 0.),
        linear_color_stop(hex_a(0x0c0a10, a.saturating_sub(12)), 1.)))
}

pub fn panel() -> Div {
    div()
        .rounded(px(tokens::PANEL_RADIUS))
        .bg(linear_gradient(168., linear_color_stop(hex_a(0x160f16, sidebar_alpha(GLASS.get())), 0.), linear_color_stop(hex_a(0x09080c, sidebar_alpha(GLASS.get())), 1.)))
        .border_1()
        .border_color(hex_a(0xf2bad6, 0x24))
}

/// Rosefall surfaces use a tinted edge rather than a white overlay.
pub fn glass_card() -> Div {
    div()
        .rounded(px(14.0))
        .bg(card_wash(0x221923, 0x110f16))
        .border_1()
        .border_color(hex_a(0xffc8e0, 0x25))
        .shadow(vec![shadow(0.22, 14.0, 5.0, -4.0)])
}

/// One short entrance, never an idle animation. Keep the hit area in place.
pub fn reveal_choice<T: Styled + IntoElement + 'static>(id: impl Into<gpui::ElementId>, item: T) -> AnyElement {
    if reduced_motion() {
        return item.into_any_element();
    }
    item.with_animation(
        id,
        Animation::new(Duration::from_millis(170)).with_max_fps(SPRITE_FPS),
        |el, t| el.opacity(1. - 0.85 * (1. - t).powi(3)),
    ).into_any_element()
}

/// The tint identifies the choice; the rose edge identifies the selection.
pub fn choice(id: SharedString, label: impl Into<SharedString>, selected: bool, hue: u32) -> Stateful<Div> {
    div().id(id).tab_index(0).aria_label(label).aria_selected(selected)
        .flex_none().flex().items_center().gap(px(6.)).px(px(9.)).py_1()
        .rounded(px(10.)).border_1().cursor_pointer()
        .border_color(hex_a(tokens::ACCENT, if selected { 0xb0 } else { 0x2e }))
        .bg(linear_gradient(145.,
            linear_color_stop(hex_a(hue, if selected { 0x41 } else { 0x0f }), 0.),
            linear_color_stop(hex_a(tokens::ACCENT, if selected { 0x1a } else { 0x04 }), 1.)))
        .shadow(if selected { vec![glow_shadow(tokens::ACCENT, 0.12, 12.)] } else { vec![] })
        .text_size(px(12.)).font_weight(FontWeight::MEDIUM)
        .text_color(muted(if selected { 1. } else { 0.84 }))
        .hover(move |s| s.border_color(rgb(tokens::ACCENT)).bg(hex_a(hue, if selected { 0x40 } else { 0x20 })))
        .focus(|s| s.border_color(rgb(tokens::TEXT)))
        .active(|s| s.opacity(0.76))
}

/// Keep a fixed slot so adjacent options never jump under the pointer.
pub fn selection_mark(selected: bool) -> AnyElement {
    if !selected {
        return div().size(px(15.)).flex_none().rounded_full()
            .border_1().border_color(hex_a(tokens::TEXT, 0x3a)).into_any_element();
    }
    reveal_choice("selected-mark", div().size(px(15.)).flex_none().rounded_full()
        .flex().items_center().justify_center().bg(wash(0xffa8c8, tokens::ACCENT))
        .child(icon("check", 11., rgb(tokens::BG))))
}

/// A full-width choice for menus. Let long model IDs and folder paths wrap.
pub fn choice_row(id: SharedString, label: String, symbol: &str, selected: bool) -> Stateful<Div> {
    let hue = if selected { tokens::ACCENT } else { tokens::LILAC };
    choice(id, label.clone(), selected, hue)
        .py_2().gap_2().text_size(px(12.5))
        .border_color(hex_a(tokens::ACCENT, if selected { 0x74 } else { 0 }))
        .child(icon(symbol, 15., rgb(hue)))
        .child(div().flex_1().min_w_0().child(label))
        .children(selected.then(|| selection_mark(true)))
}

pub fn icon_tile(name: &str, tile: f32, hue: u32) -> Div {
    div()
        .size(px(tile))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(tile * 0.32))
        .bg(linear_gradient(
            145.0,
            linear_color_stop(hex_a(hue, 0x32), 0.0),
            linear_color_stop(hex_a(hue, 0x0b), 1.0),
        ))
        .border_1()
        .border_color(hex_a(hue, 0x44))
        .child(icon(name, tile * 0.54, rgb(hue)))
}

pub fn page_title(symbol: &str, title: &'static str) -> Div {
    let hue = match symbol {
        "flow" | "cpu" | "settings" => tokens::LILAC,
        "calendar" | "decisions" => tokens::PEACH,
        "activity" => tokens::MINT,
        _ => tokens::ACCENT,
    };
    div().flex().flex_none().items_center().gap_2()
        .child(icon_tile(symbol, 34., hue).shadow(vec![glow_shadow(hue, 0.12, 16.)]))
        .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::TEXT)).child(title))
}

pub fn badge(label: &str, hue: u32) -> Div {
    div().flex_none().flex().items_center().gap(px(5.0))
        .px(px(8.0)).py(px(3.0)).rounded(px(6.0))
        .bg(hex_a(hue, 0x18))
        .text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(hue))
        .child(div().size(px(5.0)).rounded_full().bg(rgb(hue)))
        .child(label.to_owned())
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
                .child(icon_tile(icon_name, 28.0, tokens::ACCENT))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(tokens::TEXT))
                        .child(title.to_owned()),
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(muted(0.67))
                .child(hint.to_owned()),
        )
}

// --- motion sprites ---------------------------------------------------------

pub fn spinner(px_size: f32, color: impl Into<Hsla>) -> Svg {
    if reduced_motion() { return icon("loader-circle", px_size, color); }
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
    if !live || reduced_motion() {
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
    if shimmer && !reduced_motion() {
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
pub fn backdrop(w: f32, h: f32, palette:crate::settings::Atmosphere) -> Div {
    let mut layer = div().absolute().inset_0().overflow_hidden();

    if reduced_motion() || backdrop_paused() { return chat_atmosphere(w, h, palette); }
    // Breathing, drifting radial glows behind everything.
    let lights = palette.lights();
    let glows: [(f32, f32, f32, u32, u8, u64, f32); 3] = [
        (0.12, 0.18, 760.0, lights[0], 0x40, 13_000, 46.0),
        (0.86, 0.78, 880.0, lights[1], 0x2c, 17_000, -52.0),
        (0.58, 0.02, 560.0, lights[2], 0x30, 11_000, 38.0),
    ];
    for (fx_, fy, d, hue, a, period, drift) in glows {
        let grow = size(d / GLOW_BASE, d / GLOW_BASE);
        layer = layer.child(
            glow_sprite("glow", (w * fx_, h * fy), (GLOW_BASE, GLOW_BASE), hex_a(hue, a))
                .with_timed_transformation(
                    TimedTransformation::new(Duration::from_millis(period))
                        .from(Transformation::alpha(0.45).with_scaling(grow))
                        .to(Transformation::translate(point(px(drift), px(drift * 0.6)))
                            .with_scaling(grow)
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

        let grow = size(width / PETAL_BASE.0, len / PETAL_BASE.1);
        let motion = TimedTransformation::new(Duration::from_millis(period))
            .from(Transformation::rotate(gpui::radians(rot0)).with_scaling(grow).with_alpha(0.0))
            .to(Transformation::translate(point(px(drift), px(travel)))
                .with_scaling(grow)
                .with_rotation(gpui::radians(rot0 + spin))
                .with_alpha(1.0))
            .with_alpha_easing(Easing::EaseOutQuint)
            .with_max_fps(SPRITE_FPS);

        layer = layer
            .child(
                glow_sprite("petal", (x + width / 2.0, y0 + len / 2.0), PETAL_BASE, hex_a(body, (alpha * 255.0) as u8))
                    .with_timed_transformation(motion),
            )
            .child(
                glow_sprite("petal-shine", (x + width / 2.0, y0 + len / 2.0), PETAL_BASE, hex_a(shine, (alpha * 0.8 * 255.0) as u8))
                    .with_timed_transformation(motion),
            );
    }
    layer
}

/// An asymmetrical rose-ink wash behind the chat itself. Soft edges are part
/// of the artwork; they are not a substitute for native backdrop blur.
pub fn chat_atmosphere(w: f32, h: f32, palette:crate::settings::Atmosphere) -> Div {
    let shadows = palette.shadows();
    let scale = (w * 0.8).max(h);
    let mut layer = div().absolute().inset_0().overflow_hidden();
    let reduced_motion = reduced_motion() || backdrop_paused() ||
        std::env::var_os("PUSHER_REDUCED_MOTION").is_some_and(|value| value == "1");
    let clouds = [
        // x, y, diameter, color, alpha, drift
        (0.71, 0.15, 1.16, shadows[0], 0xc0, -26.0),
        (0.48, 0.32, 0.89, shadows[1], 0xce, 19.0),
        (0.78, 0.40, 0.80, shadows[2], 0x96, 32.0),
        (0.28, 0.69, 0.68, shadows[3], 0xaa, -22.0),
        (0.58, 0.70, 0.90, shadows[4], 0xcf, 17.0),
        (0.94, 0.73, 0.67, shadows[5], 0xc8, -18.0),
    ];
    for (i, (x, y, diameter, hue, alpha, drift)) in clouds.into_iter().enumerate() {
        let d = scale * diameter;
        let grow = size(d / GLOW_BASE, d / GLOW_BASE);
        let cloud = glow_sprite("glow", (w * x, h * y), (GLOW_BASE, GLOW_BASE), hex_a(hue, alpha));
        layer = if reduced_motion {
            layer.child(cloud.with_transformation(Transformation::scale(grow)))
        } else {
            layer.child(cloud.with_timed_transformation(
                TimedTransformation::new(Duration::from_millis(13_000 + i as u64 * 1_400))
                    .from(Transformation::scale(grow))
                    .to(Transformation::translate(point(px(drift), px(-drift * 0.45))).with_scaling(grow))
                    .with_easing(Easing::EaseInOut)
                    .alternate()
                    .with_max_fps(SPRITE_FPS),
            ))
        };
    }
    layer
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
            div().relative().flex().items_center().justify_center().h(px(112.)).w_full().overflow_hidden()
                .child(orbit().absolute())
                .child(icon_tile(icon_name, 54., tokens::ACCENT)
                    .shadow(vec![glow_shadow(tokens::ACCENT, 0.28, 32.)])),
        )
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(div().max_w(px(460.)).text_center().text_size(px(12.0)).text_color(muted(0.72)).child(hint.to_owned()))
}

#[test]
fn sidebar_glass_follows_the_window_setting() {
    assert_eq!(sidebar_alpha(0), 247);
    assert!(sidebar_alpha(0) > sidebar_alpha(24));
    assert!(sidebar_alpha(24) > sidebar_alpha(48));
}
