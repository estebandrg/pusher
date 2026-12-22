//! A session-local chat draft. Offsets are UTF-8 bytes, never character indices.
use crate::{
    chat_search,
    mentions::{self, Pick, Token},
};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Draft {
    pub text: String,
    caret: usize,
    column: Option<usize>,
    marks: Vec<(Range<usize>, Pick)>,
}

impl Draft {
    // The text is always the exact draft sent to the agent. Marks only decorate
    // ranges; insertion shifts later ranges, never the underlying account or path.
    fn replace(&mut self, range: Range<usize>, replacement: &str) {
        let delta = replacement.len() as isize - range.len() as isize;
        self.marks.retain_mut(|(m, _)| {
            if m.start >= range.end {
                m.start = m.start.saturating_add_signed(delta);
                m.end = m.end.saturating_add_signed(delta);
                true
            } else {
                m.end <= range.start
            }
        });
        self.text.replace_range(range.clone(), replacement);
        self.caret = range.start + replacement.len();
        self.column = None;
    }

    pub fn insert(&mut self, text: &str) {
        // Normalize and bound the insertion against the *whole* draft, suffix included.
        let end = self.text.len();
        chat_search::insert_draft(&mut self.text, text);
        let added = self.text.split_off(end);
        self.replace(self.caret..self.caret, &added);
    }

    pub fn start_mention(&mut self) {
        if self.token().is_some() {
            return;
        }
        let separator = self.text[..self.caret].chars().next_back().is_some_and(|c| !c.is_whitespace());
        let prefix = if separator { " @" } else { "@" };
        if self.text.chars().count() + prefix.len() <= chat_search::MAX_DRAFT_CHARS {
            self.insert(prefix);
        }
    }

    fn line(&self, at: usize) -> Range<usize> {
        let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = self.text[at..].find('\n').map_or(self.text.len(), |i| i + at);
        start..end
    }

    fn adjacent(&self, at: usize, right: bool) -> usize {
        for (r, _) in &self.marks {
            if right && r.start == at {
                return r.end;
            }
            if !right && r.end == at {
                return r.start;
            }
        }
        if right {
            at + self.text[at..].chars().next().map_or(0, char::len_utf8)
        } else {
            self.text[..at].char_indices().next_back().map_or(0, |(i, _)| i)
        }
    }

    pub fn edit(&mut self, key: &str, selected: &mut Vec<PathBuf>) -> bool {
        let at = self.caret;
        match key {
            "left" | "right" => self.caret = self.adjacent(at, key == "right"),
            "home" => self.caret = self.line(at).start,
            "end" => self.caret = self.line(at).end,
            "up" | "down" => {
                let line = self.line(at);
                let column = self.column.unwrap_or_else(|| {
                    let mut i = line.start;
                    let mut n = 0;
                    while i < at {
                        i = self.adjacent(i, true);
                        n += 1;
                    }
                    n
                });
                self.column = Some(column);
                let target =
                    if key == "up" { line.start.saturating_sub(1) } else { (line.end + 1).min(self.text.len()) };
                let line = self.line(target);
                self.caret = line.start;
                for _ in 0..column {
                    if self.caret >= line.end {
                        break;
                    }
                    self.caret = self.adjacent(self.caret, true);
                }
                return true;
            }
            "delete" | "backspace" => {
                let other = self.adjacent(at, key == "delete");
                let range = at.min(other)..at.max(other);
                if let Some(i) = self.marks.iter().position(|(r, _)| *r == range) {
                    self.remove(i, selected);
                } else {
                    self.replace(range, "");
                }
            }
            _ => return false,
        }
        self.column = None;
        true
    }

    pub fn token(&self) -> Option<Token> {
        let token = mentions::active_token(&self.text[..self.caret])?;
        self.marks.iter().all(|(r, _)| r.end <= token.start || r.start >= self.caret).then_some(token)
    }

    pub fn pick(&mut self, token: &Token, pick: Pick, selected: &mut Vec<PathBuf>) {
        if self.token().as_ref() != Some(token) {
            return;
        }
        let (range, replacement) = mentions::pick_edit(&self.text, token, &pick);
        let size = self.text.chars().count() - self.text[range.clone()].chars().count() + replacement.chars().count();
        if size > chat_search::MAX_DRAFT_CHARS {
            return;
        }
        self.replace(range, &replacement);
        if matches!(pick, Pick::Folder) {
            return;
        }
        if let Pick::Media(path) = &pick {
            if !selected.contains(path) {
                selected.push(path.clone());
            }
        }
        let position = self.marks.partition_point(|(r, _)| r.start < token.start);
        self.marks.insert(position, (token.start..self.caret - 1, pick));
    }

    pub fn accounts(&self) -> Vec<mentions::Account> {
        let chosen: Vec<_> = self
            .marks
            .iter()
            .filter_map(|(_, pick)| match pick {
                Pick::Account(account) => Some(account.clone()),
                _ => None,
            })
            .collect();
        mentions::still_mentioned(self.text.trim(), &chosen)
    }

    fn erase_mark(&mut self, i: usize) {
        let mut range = self.marks[i].0.clone();
        if self.text[range.end..].starts_with(' ') {
            range.end += 1;
        }
        let cursor = self.caret;
        let removed = cursor.min(range.end).saturating_sub(range.start);
        self.replace(range, "");
        self.caret = cursor - removed;
    }

    pub fn remove(&mut self, i: usize, selected: &mut Vec<PathBuf>) {
        let pick = self.marks[i].1.clone();
        self.erase_mark(i);
        if let Pick::Media(path) = &pick {
            if !self.marks.iter().any(|(_, other)| other == &pick) {
                selected.retain(|p| p != path);
            }
        }
    }

    pub fn detach(&mut self, path: &Path, selected: &mut Vec<PathBuf>) {
        selected.retain(|p| p != path);
        self.retain_media(selected);
    }

    pub fn retain_media(&mut self, selected: &[PathBuf]) {
        for i in (0..self.marks.len()).rev() {
            if matches!(&self.marks[i].1, Pick::Media(p) if !selected.contains(p)) {
                self.erase_mark(i);
            }
        }
    }

    pub fn references(&self, path: &Path) -> bool {
        self.marks.iter().any(|(_, pick)| matches!(pick, Pick::Media(p) if p == path))
    }

    pub fn append_context(&mut self, context: &str) {
        self.caret = self.text.len();
        if !self.text.is_empty() {
            self.insert("\n\n");
        }
        self.insert(context);
    }
}

use crate::{
    PusherApp, drawer, logic,
    tokens::{self, hex_a},
    ui,
};
use gpui::{AnyElement, ClickEvent, Context, Div, FontWeight, HighlightStyle, StyledText, div, prelude::*, px, rgb};

enum Part {
    Text(Range<usize>),
    Chip(usize),
    Break,
}

// GPUI wraps these direct children at word boundaries. Even an unbroken
// paste has bounded runs, so revealing the caret never scrolls to its start.
fn parts(text: &str, marks: impl Iterator<Item = Range<usize>>) -> Vec<Part> {
    let mut result = vec![];
    let mut start = 0;
    for (i, mark) in marks.chain(std::iter::once(text.len()..text.len())).enumerate() {
        let mut count = 0;
        let base = start;
        for (offset, c) in text[base..mark.start].char_indices() {
            let pos = base + offset;
            count += 1;
            if c == '\n' {
                result.push(Part::Text(start..pos));
                result.push(Part::Break);
                start = pos + 1;
                count = 0;
            } else if c.is_whitespace() || count == 24 {
                let end = pos + c.len_utf8();
                result.push(Part::Text(start..end));
                start = end;
                count = 0;
            }
        }
        result.push(Part::Text(start..mark.start));
        if !mark.is_empty() {
            result.push(Part::Chip(i));
        }
        start = mark.end;
    }
    result
}

fn line_break() -> AnyElement {
    div().flex_none().w_full().h(px(0.)).into_any_element()
}

fn bubble(label: &str) -> Div {
    let (glyph, hue, title) = match label.strip_prefix("@media/") {
        Some(name) => {
            let (glyph, hue) = drawer::kind_of(Path::new(name));
            (glyph, hue, name)
        }
        None => ("users", tokens::ACCENT, label),
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .rounded_full()
        .pl_2()
        .pr_1()
        .h(px(24.))
        .max_w_full()
        .bg(hex_a(hue, 0x20))
        .border_1()
        .border_color(hex_a(hue, 0x55))
        .text_color(rgb(hue))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(ui::icon(glyph, 13., rgb(hue)))
        .child(div().min_w_0().max_w(px(205.)).truncate().child(title.to_owned()))
}

impl Draft {
    fn layout(&self) -> (Vec<Part>, usize) {
        let parts = parts(&self.text, self.marks.iter().map(|(r, _)| r.clone()));
        let index = parts
            .iter()
            .position(|p| matches!(p, Part::Text(r) if r.start <= self.caret && self.caret <= r.end))
            .unwrap_or(0);
        (parts, index)
    }

    pub fn reveal(&self, scroll: &gpui::ScrollHandle) {
        scroll.scroll_to_item(self.layout().1);
    }
}

impl PusherApp {
    pub(crate) fn attachment_chip(&self, path: &Path, i: usize, cx: &mut Context<Self>) -> Div {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
        bubble(&format!("@media/{name}")).child(self.remove_chip(i, Some(path.to_owned()), &name, cx))
    }

    fn remove_chip(&self, i: usize, path: Option<PathBuf>, label: &str, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let (id, description) = match &path {
            Some(path) => ("detach", format!("Remove attachment {}", path.display())),
            None => ("unmention", format!("Remove mention {label}")),
        };
        div()
            .id((id, i))
            .tab_index(0)
            .aria_label(description)
            .cursor_pointer()
            .flex_none()
            .size(px(19.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .hover(|s| s.bg(hex_a(tokens::ACCENT, 0x45)))
            .focus(|s| s.bg(hex_a(tokens::ACCENT, 0x45)))
            .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                if let Some(path) = &path {
                    app.detach_chat_media(path);
                } else if i < app.input.marks.len() {
                    app.input.remove(i, &mut app.media.selected);
                    app.reveal_caret();
                }
                window.focus(&app.input_focus, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(ui::icon("x", 13., rgb(tokens::TEXT)))
    }

    pub(crate) fn draft_parts(&self, focused: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (parts, active) = self.input.layout();
        parts
            .into_iter()
            .enumerate()
            .map(|(index, part)| match part {
                Part::Break => line_break(),
                Part::Chip(i) => {
                    let label = &self.input.text[self.input.marks[i].0.clone()];
                    bubble(label).child(self.remove_chip(i, None, label, cx)).into_any_element()
                }
                Part::Text(range) => {
                    let cursor = (focused && active == index).then(|| self.input.caret - range.start);
                    let (text, caret) = logic::draft_with_caret(&self.input.text[range], cursor);
                    let accent = HighlightStyle {
                        color: Some(rgb(tokens::ACCENT).into()),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    };
                    div()
                        .flex_none()
                        .max_w_full()
                        .min_h(px(24.))
                        .child(StyledText::new(text).with_highlights(caret.map(|r| (r, accent))))
                        .into_any_element()
                }
            })
            .collect()
    }
}

// History stores plain text. Recognize handles only at word starts, using the
// saved attachment names to disambiguate filenames that contain spaces.
fn sent_ranges(text: &str) -> (String, Vec<Range<usize>>) {
    let (body, files) = text.rsplit_once("\n\nAttached:\n").unwrap_or((text, ""));
    let mut ranges = Vec::new();
    for (start, _) in body.match_indices('@') {
        if !body[..start].chars().next_back().is_none_or(char::is_whitespace)
            || ranges.last().is_some_and(|r: &Range<usize>| r.end > start)
        {
            continue;
        }
        let rest = &body[start + 1..];
        let len = if let Some(media) = rest.strip_prefix("media/") {
            let file = files
                .lines()
                .filter(|f| media.starts_with(f))
                .max_by_key(|f| f.len())
                .unwrap_or_else(|| media.split_whitespace().next().unwrap_or_default());
            if file.is_empty() {
                continue;
            }
            "media/".len() + file.len()
        } else {
            let end = rest.find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '.')).unwrap_or(rest.len());
            rest[..end].trim_end_matches('.').len()
        };
        if len > 0 {
            ranges.push(start..start + 1 + len);
        }
    }
    // Consume a name only once: two distinct paths can share a basename.
    let mut remaining: Vec<_> = files.lines().collect();
    for range in &ranges {
        if let Some(name) = body[range.clone()].strip_prefix("@media/") {
            if let Some(i) = remaining.iter().position(|f| *f == name) {
                remaining.remove(i);
            }
        }
    }
    let shown =
        if remaining.is_empty() { body.to_owned() } else { format!("{body}\n\nAttached:\n{}", remaining.join("\n")) };
    (shown, ranges)
}

pub(crate) fn sent_message(text: &str) -> AnyElement {
    let (body, marks) = sent_ranges(text);
    if marks.is_empty() {
        return div().child(body).into_any_element();
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .w_full()
        .children(parts(&body, marks.iter().cloned()).into_iter().map(|part| match part {
            Part::Text(r) => div().flex_none().max_w_full().min_h(px(23.)).child(body[r].to_owned()).into_any_element(),
            Part::Chip(i) => bubble(&body[marks[i].clone()]).pr_2().into_any_element(),
            Part::Break => line_break(),
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str) -> Draft {
        let mut d = Draft::default();
        d.insert(text);
        d
    }

    #[test]
    fn mention_shortcut_starts_one_token_at_the_caret_without_clipping_a_draft() {
        let mut d = draft("Plan mañana");
        for _ in 0..7 {
            d.edit("left", &mut vec![]);
        }
        d.start_mention();
        d.start_mention();
        assert_eq!(d.text, "Plan @ mañana");
        assert_eq!(d.token().unwrap().text, "@");
        let mut full = draft(&"a".repeat(chat_search::MAX_DRAFT_CHARS - 1));
        full.start_mention();
        assert!(!full.text.ends_with([' ', '@']));
    }

    #[test]
    fn edit_at_unicode_boundaries_and_keep_the_suffix_on_paste() {
        let mut d = draft("a🌹b");
        let mut selected = vec![];
        d.edit("left", &mut selected);
        d.insert("ñ\r\n\t");
        assert_eq!(d.text, "a🌹ñ\n b");
        d.edit("home", &mut selected);
        d.edit("delete", &mut selected);
        d.edit("backspace", &mut selected);
        assert_eq!(d.text, "a🌹ñb");
        d.edit("left", &mut selected);
        d.edit("backspace", &mut selected);
        d.edit("right", &mut selected);
        d.insert("!");
        assert_eq!(d.text, "añ!b");
        d.edit("end", &mut selected);
        d.edit("right", &mut selected);
        assert_eq!(d.caret, d.text.len());
        let mut full = draft(&"é".repeat(7999));
        full.edit("home", &mut selected);
        full.insert("🎥extra");
        assert_eq!(full.text, format!("🎥{}", "é".repeat(7999)));
    }

    #[test]
    fn arrows_preserve_column_across_short_and_empty_lines() {
        let mut d = draft("café\n\nñ\n1234");
        for (key, prefix) in [
            ("up", "café\n\nñ"),
            ("up", "café\n"),
            ("up", "café"),
            ("down", "café\n"),
            ("down", "café\n\nñ"),
            ("down", "café\n\nñ\n1234"),
        ] {
            d.edit(key, &mut vec![]);
            assert_eq!(&d.text[..d.caret], prefix);
        }
    }

    #[test]
    fn chips_move_with_edits_and_delete_as_one_without_reopening_the_popup() {
        let mut d = draft("post later");
        let mut selected = vec![];
        for _ in 0..5 {
            d.edit("left", &mut selected);
        }
        d.insert("@c");
        let account = mentions::Account { id: 1, handle: "clips".into(), network: "tiktok".into() };
        d.pick(&d.token().unwrap(), Pick::Account(account.clone()), &mut selected);
        assert_eq!(d.text, "post @clips later");
        assert_eq!(d.accounts(), [account]);
        assert_eq!(&d.text[..d.caret], "post @clips ");
        d.edit("home", &mut selected);
        d.insert("🌹");
        assert_eq!(&d.text[d.marks[0].0.clone()], "@clips");
        d.caret = d.marks[0].0.end;
        assert!(d.token().is_none());
        d.edit("left", &mut selected);
        assert_eq!(&d.text[..d.caret], "🌹post ");
        d.edit("delete", &mut selected);
        assert!(d.marks.is_empty());
        assert!(!d.text.contains("@clips"));
        assert!(d.accounts().is_empty());
    }

    #[test]
    fn detach_is_by_path_even_for_files_with_identical_names() {
        let (a, b) = (PathBuf::from("a/sea breeze.mp4"), PathBuf::from("b/sea breeze.mp4"));
        let mut d = draft("@media/sea");
        let mut selected = vec![b.clone()];
        d.pick(&d.token().unwrap(), Pick::Media(a.clone()), &mut selected);
        assert_eq!(selected, [b.clone(), a.clone()]);
        d.insert("later");
        d.detach(&a, &mut selected);
        assert_eq!(selected, [b]);
        assert_eq!(d.text, "later");
        assert_eq!(d.caret, d.text.len());
        assert!(d.marks.is_empty());
    }

    #[test]
    fn retained_paths_after_a_refresh_replace_stale_inline_chips() {
        let mut d = draft("use @media/sea");
        let mut selected = vec![];
        d.pick(&d.token().unwrap(), Pick::Media("old/sea.mp4".into()), &mut selected);
        d.insert("now");
        selected[0] = "new/sea.mp4".into();
        d.retain_media(&selected);
        assert!(d.marks.is_empty());
        assert_eq!(d.text, "use now");
        assert_eq!(selected, [PathBuf::from("new/sea.mp4")]);
    }

    #[test]
    fn sent_bubbles_preserve_punctuation_and_do_not_duplicate_attachment_names() {
        let text = "a@b, @clips. Use @media/sea breeze.mp4!\n\nAttached:\nsea breeze.mp4";
        let (body, ranges) = sent_ranges(text);
        assert_eq!(body, "a@b, @clips. Use @media/sea breeze.mp4!");
        assert_eq!(ranges.into_iter().map(|r| &body[r]).collect::<Vec<_>>(), ["@clips", "@media/sea breeze.mp4"]);
        assert_eq!(sent_ranges("mail a@b").0, "mail a@b");
        assert!(sent_ranges("mail a@b").1.is_empty());
        let mixed = "@media/a.mp4 with @clips\n\nAttached:\na.mp4\nb.mp4";
        assert_eq!(sent_ranges(mixed).0, "@media/a.mp4 with @clips\n\nAttached:\nb.mp4");
        assert_eq!(sent_ranges("@media/a.mp4\n\nAttached:\na.mp4\na.mp4").0, "@media/a.mp4\n\nAttached:\na.mp4");
    }

    #[test]
    fn context_appends_at_end_and_the_scroll_target_follows_the_caret() {
        let mut d = draft("first\n🌹\nlast");
        d.edit("up", &mut vec![]);
        let (parts, i) = d.layout();
        assert!(matches!(&parts[i], Part::Text(r) if &d.text[r.clone()] == "🌹"));
        d.append_context("note");
        assert_eq!(d.text, "first\n🌹\nlast\n\nnote");
        assert_eq!(d.caret, d.text.len());
    }

    #[test]
    fn an_over_limit_pick_leaves_the_draft_and_selection_untouched() {
        let text = format!("{} @m", "a".repeat(7997));
        let mut d = draft(&text);
        let mut selected = vec![];
        d.pick(&d.token().unwrap(), Pick::Media("clip.mp4".into()), &mut selected);
        assert_eq!(d.text, text);
        assert!(selected.is_empty());
        assert!(d.marks.is_empty());
    }
}
