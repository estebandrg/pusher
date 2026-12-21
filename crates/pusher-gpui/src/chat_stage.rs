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

const MARK_DELAY_MS: f32 = 180.;
const LAYER_GAP_MS: f32 = 65.;
const FADE_MS: f32 = 500.;
const MARK_END_MS: f32 = MARK_DELAY_MS + (ART.len() - 1) as f32 * LAYER_GAP_MS + FADE_MS;

fn layer_progress(ms: f32, layer: usize, reduced: bool) -> f32 {
    if reduced { return 1.; }
    let start = MARK_DELAY_MS + layer as f32 * LAYER_GAP_MS;
    crate::logic::ease_out(((ms - start) / FADE_MS).clamp(0., 1.))
}

impl RenderOnce for Lockup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let reduced = crate::ui::reduced_motion() || cx.reduce_motion()
            || std::env::var_os("PUSHER_REDUCED_MOTION").is_some_and(|v| v == "1");
        let ms = self.elapsed.as_secs_f32() * 1000.;
        if !reduced && ms < MARK_END_MS {
            window.request_animation_frame();
        }
        div().relative().w(relative(0.88))
            .max_w(px(if self.compact { 414. } else { 640. }))
            .max_h(relative(0.84)).aspect_ratio(240. / 72.)
            .children(ART.into_iter().enumerate().map(|(i, (path, tint))| {
                // The shadow settles first, then the ribbon and pearl ink register.
                let t = layer_progress(ms, i, reduced);
                svg().absolute().size_full().top(px((1. - t) * 4.))
                    .left(px((t - 1.) * (8. + 2. * i as f32)))
                    .path(path).text_color(rgb(tint)).opacity(t)
            }))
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
    fn mark_waits_then_reveals_in_layers_unless_motion_is_reduced() {
        assert_eq!(layer_progress(120., 0, false), 0.);
        assert!(layer_progress(420., 0, false) > layer_progress(420., 3, false));
        assert!(layer_progress(420., 3, false) < 1.);
        assert_eq!(layer_progress(950., 3, false), 1.);
        assert_eq!(layer_progress(0., 3, true), 1.);
    }

}
