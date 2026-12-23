//! Native, selectable Markdown for chat messages. No HTML or URL handlers.

use crate::agent_model::{Alignment, Block, Mark, parse_inline};
use crate::tokens::{self, hex_a};
use crate::ui;
use gpui::{Div, FontStyle, FontWeight, HighlightStyle, SharedString, div, prelude::*, px, relative, rgb};

#[path = "selectable.rs"]
mod selectable;
use selectable::Selectable;

fn inline(src: &str) -> Selectable {
    let (plain, marks) = parse_inline(src);
    let runs = marks.into_iter().map(|(range, mark)| {
        let style = match mark {
            Mark::Code => HighlightStyle {
                color: Some(rgb(0xffb8d4).into()),
                background_color: Some(hex_a(tokens::ACCENT, 0x2a).into()),
                ..Default::default()
            },
            Mark::Bold => HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                color: Some(rgb(0xffffff).into()),
                ..Default::default()
            },
            Mark::Emphasis => HighlightStyle {
                font_style: Some(FontStyle::Italic),
                color: Some(rgb(tokens::LILAC).into()),
                ..Default::default()
            },
        };
        (range, style)
    });
    Selectable(plain, runs.collect())
}

fn list_item(marker: Div, text: &str) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .w_full()
        .min_w_0()
        .pl_1()
        .child(marker.flex_none())
        .child(div().flex_1().min_w_0().child(inline(text)))
}

fn panel() -> Div {
    div()
        .w_full()
        .min_w_0()
        .rounded(px(12.))
        .overflow_hidden()
        .border_1()
        .border_color(hex_a(tokens::LILAC, 0x38))
        .bg(rgb(tokens::SURFACE))
}

fn code(id: SharedString, language: &str, text: &str) -> Div {
    let source = SharedString::from(text.to_owned());
    let clipboard = source.clone();
    let copy = crate::decisions::icon_action(SharedString::from(format!("{id}-copy")), "copy", "Copy code")
        .size(px(26.))
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(clipboard.to_string()));
        });
    panel()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(hex_a(tokens::LILAC, 0x12))
                .child(ui::icon("file-text", 14., rgb(tokens::LILAC)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(tokens::LILAC))
                        .child(if language.is_empty() { "Code" } else { language }.to_owned()),
                )
                .child(copy),
        )
        .child(
            div().id(id).flex().w_full().min_w_0().overflow_x_scroll().child(
                div()
                    .flex_none()
                    .p_3()
                    .whitespace_nowrap()
                    .font_family("monospace")
                    .text_size(px(13.))
                    .line_height(relative(1.6))
                    .child(Selectable(source.to_string(), vec![])),
            ),
        )
}

fn table(id: SharedString, align: &[Alignment], rows: &[Vec<String>]) -> Div {
    // All rows share column widths and a single scroll offset. Long cells wrap
    // while compact tables distribute any spare width across the columns.
    let widths: Vec<f32> = (0..align.len())
        .map(|i| {
            let chars = rows.iter().map(|row| row[i].chars().count()).max().unwrap_or(0);
            (chars as f32 * 8. + 28.).clamp(86., 280.)
        })
        .collect();
    let grid = div()
        .flex()
        .flex_col()
        .min_w_full()
        .w(px(widths.iter().sum()))
        .text_size(px(13.))
        .line_height(relative(1.45))
        .children(rows.iter().enumerate().map(|(index, row)| {
            let stripe = if index % 2 == 0 { 0x0b } else { 0 };
            let row_style = div().flex().items_stretch().w_full().flex_none();
            let row_style = if index == 0 {
                row_style.bg(ui::wash(0x3b172c, 0x251b32)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0xffc5de))
            } else {
                row_style.border_t_1().border_color(hex_a(tokens::TEXT, 0x12)).bg(hex_a(tokens::LILAC, stripe))
            };
            row_style.children(row.iter().enumerate().map(|(i, cell)| {
                let col = div()
                    .w(px(widths[i]))
                    .flex_grow(1.)
                    .min_w_0()
                    .px_3()
                    .py_2()
                    .whitespace_normal()
                    .when(i > 0, |s| s.border_l_1().border_color(hex_a(tokens::TEXT, 0x11)));
                match align[i] {
                    Alignment::Left => col,
                    Alignment::Center => col.text_center(),
                    Alignment::Right => col.text_right(),
                }
                .id(("cell", index * align.len() + i)).child(inline(cell))
            }))
        }));
    panel().child(div().id(id).w_full().min_w_0().overflow_x_scroll().child(grid))
}

pub(super) fn markdown(blocks: &[Block], key: usize) -> Div {
    transcript(blocks, key, crate::Density::Standard)
}

pub(super) fn transcript(blocks: &[Block], key: usize, density: crate::Density) -> Div {
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(density.pick(5.,8.,13.)))
        .w_full()
        .min_w_0()
        .text_size(px(density.pick(13.,14.5,16.)))
        .line_height(relative(density.pick(1.4,1.55,1.65)))
        .text_color(rgb(tokens::TEXT));
    for (index, block) in blocks.iter().enumerate() {
        let scroll_id = || SharedString::from(format!("markdown-{key}-{index}"));
        let piece = match block {
            Block::Para(p) => div().w_full().min_w_0().child(inline(p)),
            Block::Literal(s) => div().w_full().min_w_0().whitespace_normal().child(Selectable(s.clone(), vec![])),
            Block::Heading(h) => div()
                .w_full()
                .min_w_0()
                .pt_1()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(density.pick(15.,17.,19.)))
                .text_color(rgb(0xffc5de))
                .child(inline(h)),
            Block::Bullet(b) => list_item(div().mt(px(9.)).size(px(5.)).rounded_full().bg(rgb(tokens::ACCENT)), b),
            Block::Numbered(number, text) => list_item(ui::badge(number, tokens::ACCENT), text),
            Block::Quote(text) => div()
                .w_full()
                .min_w_0()
                .rounded(px(8.))
                .border_l_2()
                .border_color(rgb(tokens::LILAC))
                .bg(hex_a(tokens::LILAC, 0x12))
                .px_3()
                .py_2()
                .text_color(rgb(0xe0d2f3))
                .child(inline(text)),
            Block::Code { language, text } => code(scroll_id(), language, text),
            Block::Table { align, rows } => table(scroll_id(), align, rows),
        };
        col = col.child(piece.id(("block", index)));
    }
    col
}
