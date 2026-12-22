//! Artwork and the agent status chip for the unframed chat stage.

use crate::tokens::{self, hex_a, muted};
use crate::ui::icon;
use gpui::{
    App, ClickEvent, Div, IntoElement, RenderOnce,
    Stateful, Window, div, prelude::*, px, relative, rgb, svg,
};
use std::time::Duration;

const ART: [(&str, u32); 4] = [
    ("brand/stage-shadow.svg", 0x753553),
    ("brand/stage-grain.svg", 0xb15079),
    ("brand/stage-ribbon.svg", 0xeb799f),
    ("brand/stage-ink.svg", 0xffe6e7),
];

/// A face button with no hover style: GPUI allows one hover style per element,
/// so a caller that paints its own hover state starts from this base.
pub(super) fn face_button_base(id: &'static str) -> Stateful<Div> {
    div().id(id).tab_index(0)
        .flex_none().flex().items_center().justify_center().gap_1()
        .h(px(36.0)).min_w(px(36.0)).px_2()
        .rounded_lg().border_1().border_color(gpui::transparent_black())
        .focus(|s| s.border_color(rgb(tokens::ACCENT)))
        .active(|s| s.opacity(0.78)).cursor_pointer()
}

pub(super) fn face_button(id: &'static str) -> Stateful<Div> {
    face_button_base(id).hover(|s| s.bg(hex_a(tokens::TEXT, 0x12)))
}

pub(super) fn paperclip() -> gpui::Svg {
    svg().path("brand/paperclip.svg").size(px(16.0)).text_color(rgb(tokens::TEXT))
}

#[derive(IntoElement)]
pub(super) struct Lockup {
    pub elapsed: Duration,
    pub compact: bool,
}

// The original 240 × 72 artwork has a clear gutter at x = 75 in every layer.
// Clip the same cached masks for both passes, never resize or redraw the glyphs.
const SPLIT: f32 = 75.;
const START_MS: f32 = 130.;
const SYMBOL_MS: f32 = 900.;
const LETTERS_MS: f32 = 1180.;
const END_MS: f32 = START_MS + SYMBOL_MS + LETTERS_MS;

#[derive(Clone, Copy)]
enum Reveal {
    Symbol(f32),
    Letters(f32),
    Complete,
}

impl Reveal {
    fn at(ms: f32, reduced: bool) -> Self {
        if reduced || ms >= END_MS {
            return Self::Complete;
        }
        // A near-linear sweep keeps the long handwritten strokes moving.
        let sweep = |t: f32| {
            let t = t.clamp(0., 1.);
            t - 0.045 * (std::f32::consts::TAU * t).sin()
        };
        if ms < START_MS + SYMBOL_MS {
            Self::Symbol(sweep((ms - START_MS) / SYMBOL_MS))
        } else {
            Self::Letters(sweep((ms - START_MS - SYMBOL_MS) / LETTERS_MS))
        }
    }

    // Extremes of x+y for the emblem and x-y for the lettering, with room
    // for the luminous edge to clear the last pixels before the next pass.
    fn edge(self, y: f32) -> f32 {
        match self {
            Self::Symbol(t) => 16. + 114. * t - y,
            Self::Letters(t) => 25. + 171. * t + y,
            Self::Complete => 240.,
        }
    }
}

fn paint_lockup(bounds: gpui::Bounds<gpui::Pixels>, reveal: Reveal, window: &mut Window, cx: &App) {
    let sx = bounds.size.width.as_f32() / 240.;
    let sy = bounds.size.height.as_f32() / 72.;
    if sx <= 0. || sy <= 0. {
        return;
    }
    let rect = |x: f32, y: f32, w: f32, h: f32| {
        gpui::Bounds::new(
            gpui::point(bounds.origin.x + px(x * sx), bounds.origin.y + px(y * sy)),
            gpui::size(px(w * sx), px(h * sy)),
        )
    };
    let paint = |window: &mut Window, clip, highlight| {
        window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
            for (path, tint) in ART {
                let color = if highlight { 0xfff3ec } else { tint };
                let _ = window.paint_svg(
                    bounds,
                    path.into(),
                    None,
                    Default::default(),
                    rgb(color).into(),
                    cx,
                );
            }
        });
    };
    let (left, right) = match reveal {
        Reveal::Complete => {
            paint(window, bounds, false);
            return;
        }
        Reveal::Symbol(_) => (0., SPLIT),
        Reveal::Letters(_) => {
            paint(window, rect(0., 0., SPLIT, 72.), false);
            (SPLIT, 240.)
        }
    };

    // Two source pixels per strip follow the pixel-art staircase. Only the
    // advancing edge is pearl white; the trail immediately recovers its ink.
    for row in (0..72).step_by(2) {
        let y = row as f32;
        let edge = reveal.edge(y + 1.);
        let end = edge.clamp(left, right);
        let ink = (edge - 2.8).clamp(left, right);
        if ink > left {
            paint(window, rect(left, y, ink - left, 2.), false);
        }
        if end > ink {
            paint(window, rect(ink, y, end - ink, 2.), true);
        }
    }

    // Pin the glints to real turns in the mark and the handwritten baseline.
    // Each flares once as the drawing passes it, then fades without a timer.
    let anchors: &[(f32, f32)] = match reveal {
        Reveal::Symbol(_) => &[(9., 27.), (33., 11.), (36., 29.), (12., 60.), (57., 35.)],
        Reveal::Letters(_) => &[
            (83., 52.),
            (96., 21.),
            (132., 44.),
            (167., 19.),
            (196., 43.),
            (218., 40.),
        ],
        Reveal::Complete => return,
    };
    for &(x, y) in anchors {
        let age = reveal.edge(y) - x;
        if !(-3. ..17.).contains(&age) {
            continue;
        }
        let pulse = ((age + 3.) / 5.).min(1.) * ((17. - age) / 15.).min(1.);
        let radius = 11. + 6. * pulse;
        let _ = window.paint_svg(
            rect(x - radius, y - radius, radius * 2., radius * 2.),
            "fx/glow.svg".into(),
            None,
            Default::default(),
            hex_a(tokens::ACCENT, (pulse * 155.) as u8).into(),
            cx,
        );
        let ray = 4.5 * pulse;
        for (w, h) in [(ray, 0.36), (0.36, ray * 1.35)] {
            window.paint_quad(gpui::fill(
                rect(x - w, y - h, w * 2., h * 2.),
                hex_a(tokens::TEXT, (pulse * 248.) as u8),
            ));
        }
    }
}

impl RenderOnce for Lockup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reveal = Reveal::at(
            self.elapsed.as_secs_f32() * 1000.,
            crate::ui::reduced_motion(),
        );
        if !matches!(reveal, Reveal::Complete) {
            window.request_animation_frame();
        }
        div()
            .relative()
            .w(relative(0.88))
            .max_w(px(if self.compact { 414. } else { 640. }))
            .max_h(relative(0.84))
            .aspect_ratio(240. / 72.)
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| paint_lockup(bounds, reveal, window, cx),
                )
                .absolute()
                .inset_0(),
            )
    }
}

use crate::flow_model::{AgentModel, agent_model};

#[derive(IntoElement)]
pub(super) struct LocalMode {
    pub status: &'static str,
    pub session: u64,
}

impl RenderOnce for LocalMode {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        // The caller's static copy is replaced by the live assignment below.
        let _ = (self.status, self.session);
        let state = agent_model();
        let ready = matches!(state, AgentModel::Assigned { .. });
        div().id("chat-local-mode-control").relative().flex_none()
            .child(face_button("chat-local-mode-trigger")
                .bg(hex_a(tokens::ACCENT, 0x10))
                .text_size(px(12.0)).text_color(rgb(tokens::TEXT))
                .child(icon("sparkles", 15., if ready { rgb(tokens::LILAC) } else { muted(0.6) }))
                .child(crate::flow_model::chip_label(&state))
                .on_click(|_: &ClickEvent, window, cx| {
                    // The Models page is where the agent's model is chosen.
                    if let Some(Some(app)) = window.root::<crate::PusherApp>() {
                        app.update(cx, |app, cx| app.go(crate::Page::Models, cx));
                    }
                }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_symbol_finishes_before_the_opposite_letter_sweep() {
        let symbol = Reveal::at(START_MS + SYMBOL_MS / 2., false);
        assert!(matches!(symbol, Reveal::Symbol(_)));
        assert!(symbol.edge(12.) > symbol.edge(60.));
        let letters = Reveal::at(START_MS + SYMBOL_MS, false);
        assert!(matches!(letters, Reveal::Letters(0.)));
        assert!(letters.edge(60.) > letters.edge(12.));
        assert!(matches!(Reveal::at(END_MS, false), Reveal::Complete));
        assert!(matches!(Reveal::at(0., true), Reveal::Complete));
    }
}
