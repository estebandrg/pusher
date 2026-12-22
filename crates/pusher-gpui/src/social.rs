//! Local, scalable platform marks. GPUI tints each SVG as a mask; stack
//! the note's two offset inks behind its white face at every resolution.
use super::*;

pub fn logo(name: &str, side: f32) -> Div {
    let base = div()
        .relative()
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    match name {
        "TikTok" => {
            let inset = side * 0.1;
            let note = |d: f32, ink| {
                ui::mark("tiktok", side * 0.8, ink)
                    .absolute()
                    .left(px(inset + d))
                    .top(px(inset + d))
            };
            base.rounded(px(side * 0.28))
                .bg(rgb(0x07060a))
                .child(note(-side * 0.045, 0x25f4ee))
                .child(note(side * 0.045, 0xfe2c55))
                .child(note(0., 0xffffff))
        }
        "Instagram" => base
            .rounded(px(side * 0.28))
            .bg(ui::wash(0x7844ef, 0xff7442))
            .child(ui::mark("instagram", side * 0.9, 0xffffff)),
        "YouTube" => base
            .child(div().absolute().size(px(side * 0.46)).bg(rgb(0xffffff)))
            .child(ui::mark("youtube", side, 0xff2342)),
        "All" => base.child(ui::icon("layers", side * 0.9, rgb(tokens::ACCENT))),
        _ => base.child(ui::icon("link", side * 0.9, rgb(tokens::LABEL))),
    }
}

pub fn badge(name: &str, hue: u32) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_full()
        .bg(hex_a(hue, 0x14))
        .text_size(px(12.))
        .text_color(rgb(tokens::TEXT))
        .child(logo(name, 18.))
        .child(name.to_owned())
}

pub fn filter(name: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("network-{name}")))
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(34.))
        .px_2()
        .rounded(px(11.))
        .border_1()
        .border_color(hex_a(
            if active { tokens::ACCENT } else { tokens::TEXT },
            if active { 155 } else { 28 },
        ))
        .bg(hex_a(tokens::ACCENT, if active { 42 } else { 4 }))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted(if active { 1. } else { 0.86 }))
        .cursor_pointer()
        .focus(|s| s.border_color(rgb(tokens::TEXT)))
        .hover(|s| s.bg(hex_a(tokens::ACCENT, 35)))
        .child(logo(name, 18.))
        .child(name)
}

/// The network choice of the add-account form: the brand mark and its name.
pub fn picker(name: &'static str, active: bool) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("pick-{name}")))
        .aria_label(format!("{name} account"))
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(40.))
        .px_3()
        .rounded(px(11.))
        .border_1()
        .border_color(hex_a(
            if active { tokens::ACCENT } else { tokens::TEXT },
            if active { 200 } else { 34 },
        ))
        .bg(hex_a(tokens::ACCENT, if active { 48 } else { 4 }))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted(if active { 1. } else { 0.8 }))
        .cursor_pointer()
        .focus(|s| s.border_color(rgb(tokens::TEXT)))
        .hover(|s| s.bg(hex_a(tokens::ACCENT, 35)))
        .child(logo(name, 22.))
        .child(name)
}

pub fn constellation() -> Div {
    let satellite = |name: &str, size: f32, color: u32| {
        div()
            .flex_none()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(size * 0.31))
            .border_1()
            .border_color(hex_a(color, 0x7a))
            .bg(ui::wash(0x302131, 0x100e15))
            .shadow(vec![
                ui::glow_shadow(color, 0.22, size * 0.64),
                ui::shadow(0.36, 16., 6., 0.),
            ])
            .child(logo(name, size * 0.72))
    };
    div()
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h(px(120.))
        .overflow_hidden()
        .child(ui::orbit().absolute())
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(21.))
                .child(
                    satellite("Instagram", 42., tokens::LILAC)
                        .relative()
                        .top(px(10.)),
                )
                .child(satellite("TikTok", 66., tokens::ACCENT))
                .child(
                    satellite("YouTube", 42., tokens::ACCENT_STRONG)
                        .relative()
                        .bottom(px(10.)),
                ),
        )
}
