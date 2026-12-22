//! One selectable Markdown span. GPUI positions and runs both use UTF-8 bytes.
use gpui::{
    App, FocusHandle, HighlightStyle, IntoElement, MouseButton, RenderOnce, SharedString,
    StyledText, Window, div, prelude::*,
};
use std::ops::Range;

struct Selection {
    focus: FocusHandle,
    anchor: usize,
    end: usize,
}

fn word(text: &str, index: usize) -> Range<usize> {
    let mut start = index.min(text.len());
    let mut end = start;
    while let Some(c) = text[..start]
        .chars()
        .next_back()
        .filter(|c| !c.is_whitespace())
    {
        start -= c.len_utf8();
    }
    while let Some(c) = text[end..].chars().next().filter(|c| !c.is_whitespace()) {
        end += c.len_utf8();
    }
    start..end
}

#[derive(IntoElement)]
pub(super) struct Selectable(pub String, pub Vec<(Range<usize>, HighlightStyle)>);

impl RenderOnce for Selectable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = SharedString::from(self.0);
        let state = window.use_keyed_state("selection", cx, |_, cx| Selection {
            focus: cx.focus_handle(),
            anchor: 0,
            end: 0,
        });
        let sel = state.read(cx);
        let focus = sel.focus.clone();
        let range = sel.anchor.min(sel.end)..sel.anchor.max(sel.end);
        let selected = text
            .get(range.clone())
            .filter(|s| !s.is_empty() && focus.is_focused(window))
            .map(str::to_owned);
        let highlight = selected.as_ref().map(|_| {
            (
                range,
                HighlightStyle {
                    background_color: Some(gpui::rgb(0x974067).into()),
                    ..Default::default()
                },
            )
        });
        let span = StyledText::new(text.clone())
            .with_highlights(gpui::combine_highlights(self.1, highlight));
        let layout = span.layout().clone();
        let drag = layout.clone();
        let down = state.clone();
        let right = selected.clone();
        div()
            .id("select-text")
            .track_focus(&focus)
            .cursor_text()
            .child(span)
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                let index = layout
                    .index_for_position(ev.position)
                    .unwrap_or_else(|i| i)
                    .min(text.len());
                let range = if ev.click_count >= 2 {
                    word(&text, index)
                } else {
                    index..index
                };
                focus.focus(window, cx);
                down.update(cx, |s, cx| {
                    s.anchor = range.start;
                    s.end = range.end;
                    cx.notify();
                });
                cx.stop_propagation();
            })
            .on_mouse_move(move |ev, window, cx| {
                if ev.pressed_button == Some(MouseButton::Left)
                    && state.read(cx).focus.is_focused(window)
                {
                    let end = drag.index_for_position(ev.position).unwrap_or_else(|i| i);
                    state.update(cx, |s, cx| {
                        if s.end != end {
                            s.end = end;
                            cx.notify();
                        }
                    });
                }
            })
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                if let Some(s) = &right {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(s.clone()));
                    cx.stop_propagation();
                }
            })
            .on_key_down(move |ev, _, cx| {
                let key = &ev.keystroke;
                if (key.modifiers.control || key.modifiers.platform)
                    && key.key == "c"
                    && let Some(s) = &selected
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(s.clone()));
                    cx.stop_propagation();
                }
            })
    }
}

#[test]
fn chat_ux_selects_whole_utf8_word() {
    let s = "🧉 mañana video";
    assert_eq!(&s[word(s, "🧉 ma".len())], "mañana");
}
