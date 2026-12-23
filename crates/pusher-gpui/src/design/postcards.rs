//! Decorative artwork for the chat and media empty states.
use crate::*;
use gpui::{relative, svg};

pub fn flourish(compact: bool, composing: bool) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .w_full()
                .max_w(px(if compact { 466. } else { 720. }))
                .aspect_ratio(720. / 306.)
                .max_h(relative(0.96))
                .path("studio/flourish.svg")
                .text_color(hex_a(tokens::ACCENT, if composing { 0x24 } else { 0x66 })),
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
