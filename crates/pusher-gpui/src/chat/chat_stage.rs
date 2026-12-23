//! Artwork and the agent status chip for the unframed chat stage.

use crate::tokens::{self, hex_a, muted};
use crate::ui::icon;
use gpui::{
    App, ClickEvent, Div, IntoElement, RenderOnce,
    Stateful, Window, div, prelude::*, px, relative, rgb, svg,
};
use std::time::Duration;

const SIGNATURE: &str = "brand/signature.svg";
const PHRASE: &str = "Push anything";

pub(super) fn intro(ms: f32, reduced: bool) -> (f32, f32) {
    if reduced { return (0., 1.); }
    let smooth = |t: f32| {
        let t = t.clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    (smooth(ms / 190.) * (1. - smooth((ms - 650.) / (START_MS - 650.))), smooth((ms - 650.) / (END_MS - 650.)))
}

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

// The emblem and handwriting are separate passes of the same vector mask.
const SPLIT: f32 = 70.;
const START_MS: f32 = 835.;
const SYMBOL_MS: f32 = 385.;
const LETTERS_MS: f32 = 740.;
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
            Self::Symbol(t) => 24. + 89. * t - y,
            Self::Letters(t) => 16. + 201. * t + y,
            Self::Complete => 240.,
        }
    }
}

// Distance behind the actual mask, in SVG units. Never illuminate unpainted ink.
fn glint(age: f32) -> f32 {
    (age / 3.).clamp(0., 1.) * ((19. - age) / 16.).clamp(0., 1.).powi(2)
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
            let layers = [(2.3, 0x792744), (1.25, 0xe65988), (0., 0xffe1e7)];
            for (dy, tint) in layers {
                if highlight && dy > 0. { continue; }
                let _ = window.paint_svg(rect(0., dy, 240., 72.), SIGNATURE.into(), None, Default::default(),
                    rgb(if highlight { 0xffffff } else { tint }).into(), cx);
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

    // Paint the body once; only the moving diagonal needs narrow masks.
    let first = reveal.edge(0.).min(reveal.edge(72.));
    let last = reveal.edge(0.).max(reveal.edge(72.));
    let solid = (first - 4.).clamp(left, right);
    if solid > left { paint(window, rect(left, 0., solid - left, 72.), false); }
    if last < left { return; }
    for row in 0..72 {
        let y = row as f32;
        let edge = reveal.edge(y + 0.5);
        let end = edge.clamp(solid, right);
        let ink = (edge - 3.).clamp(solid, right);
        if ink > solid { paint(window, rect(solid, y, ink - solid, 1.), false); }
        if end > ink { paint(window, rect(ink, y, end - ink, 1.), true); }
    }

    // Pin the glints to real turns in the mark and the handwritten baseline.
    // Each flares once as the drawing passes it, then fades without a timer.
    let anchors: &[(f32, f32)] = match reveal {
        Reveal::Symbol(_) => &[(5., 26.), (32., 13.), (61., 11.), (58., 43.)],
        Reveal::Letters(_) => &[
            (83., 51.),
            (96., 22.),
            (132., 47.),
            (167., 19.),
            (193., 45.),
            (228., 40.),
            (220., 25.),
        ],
        Reveal::Complete => return,
    };
    for &(x, y) in anchors {
        let age = reveal.edge(y) - x;
        let pulse = glint(age);
        if pulse == 0. {
            continue;
        }
        let radius = 13. + 9. * pulse;
        let _ = window.paint_svg(
            rect(x - radius, y - radius, radius * 2., radius * 2.),
            "fx/glow.svg".into(),
            None,
            Default::default(),
            hex_a(tokens::ACCENT, (pulse * 155.) as u8).into(),
            cx,
        );
        let ray = 5.8 * pulse;
        for (w, h) in [(ray, 0.36), (0.36, ray * 1.35)] {
            window.paint_quad(gpui::fill(
                rect(x - w, y - h, w * 2., h * 2.),
                hex_a(tokens::TEXT, (pulse * 248.) as u8),
            ));
        }
    }
}

impl RenderOnce for Lockup {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let ms = self.elapsed.as_secs_f32() * 1000.;
        let reduced = crate::ui::reduced_motion();
        let (phrase, haze) = intro(ms, reduced);
        let reveal = Reveal::at(ms, reduced);
        if !matches!(reveal, Reveal::Complete) {
            window.request_animation_frame();
        }
        div()
            .relative()
            .w(relative(0.88))
            .max_w(px(if self.compact { 414. } else { 640. }))
            .max_h(relative(0.84))
            .aspect_ratio(240. / 72.)
            .children((phrase > 0.).then(|| {
                div().absolute().inset_0().flex().items_center().justify_center()
                    .text_size(px(if self.compact { 27. } else { 42. }))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .children(PHRASE.chars().enumerate().map(|(i,c)| {
                        let t = ((ms - i as f32 * 17.) / 190.).clamp(0., 1.);
                        let lift = (1. - t).powi(3) * 18. - (1. - phrase) * 7.;
                        div().relative().top(px(lift)).opacity(t * phrase)
                            .text_color(rgb(if i < 4 { 0xfff0ed } else { 0xff8eb9 }))
                            .child(if c == ' ' { " ".to_owned() } else { c.to_string() })
                    }))
            }))
            .child(div().absolute().inset_0().flex().items_center().justify_center().opacity(haze)
                .child(svg().path("fx/glow.svg").w_full().h_full().text_color(hex_a(0xff5887, 0x46))))
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| { if ms >= START_MS || reduced { paint_lockup(bounds, reveal, window, cx); } },
                )
                .absolute()
                .inset_0(),
            )
    }
}

use crate::flow_model::{AgentModel, agent_model};

#[derive(IntoElement)]
pub(super) struct LocalMode {
    pub compact: bool,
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
                .aria_label(crate::flow_model::chip_label(&state))
                .when(!self.compact, |d| d.child(crate::flow_model::chip_label(&state)))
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
    fn opening_phrase_precedes_the_ink_and_respects_reduced_motion() {
        assert_eq!(intro(650., false), (1., 0.));
        assert_eq!(intro(START_MS, false).0, 0.);
        assert_eq!(intro(END_MS, false), (0., 1.));
        assert_eq!(intro(0., true), (0., 1.));
    }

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

#[test]
fn glints_never_lead_the_ink_and_the_sweep_starts_on_the_mark() {
    assert_eq!(glint(-1.),0.);
    assert_eq!(glint(0.),0.);
    assert_eq!(glint(3.),1.);
    assert_eq!(glint(19.),0.);
    assert!(Reveal::at(START_MS + 45.,false).edge(26.) >= 3.);
    assert!(Reveal::at(START_MS + SYMBOL_MS + 45.,false).edge(51.) >= 70.);
    assert!(END_MS <= 2000.);
}
