//! Session-title search kept independent of chat selection and editing.

const MAX_QUERY_CHARS: usize = 128;
pub(crate) const MAX_DRAFT_CHARS: usize = 8_000;

#[derive(Default)]
pub struct SearchQuery(String);

impl SearchQuery {
    pub fn text(&self) -> &str {
        &self.0
    }

    pub fn insert(&mut self, text: &str) {
        let remaining = MAX_QUERY_CHARS.saturating_sub(self.0.chars().count());
        self.0.extend(text.chars().filter(|ch| !ch.is_control()).take(remaining));
    }

    pub fn paste(&mut self, text: &str) {
        let remaining = MAX_QUERY_CHARS.saturating_sub(self.0.chars().count());
        self.0.extend(clipboard_chars(text).map(|ch| if ch == '\n' { ' ' } else { ch }).take(remaining));
    }

    pub fn backspace(&mut self) {
        self.0.pop();
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn matches(&self, title: &str) -> bool {
        let query = self.0.trim();
        query.is_empty() || title.to_lowercase().contains(&query.to_lowercase())
    }
}

/// Appends to the draft without splitting Unicode scalar values at the limit.
pub fn insert_draft(draft: &mut String, text: &str) {
    let remaining = MAX_DRAFT_CHARS.saturating_sub(draft.chars().count());
    draft.extend(clipboard_chars(text).take(remaining));
}

/// Treat CRLF as one line break, keep bare CR as a line break, and strip
/// non-text controls without allocating a second copy of the clipboard.
fn clipboard_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || {
        while let Some(ch) = chars.next() {
            match ch {
                '\r' => {
                    chars.next_if_eq(&'\n');
                    return Some('\n');
                }
                '\t' => return Some(' '),
                '\n' => return Some('\n'),
                ch if !ch.is_control() => return Some(ch),
                _ => {}
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_by_case_insensitive_title_substring() {
        let query = SearchQuery::default();
        assert!(query.matches("Any title"));
        let mut query = query;
        query.insert("  ÉDIT");
        assert_eq!(query.text(), "  ÉDIT");
        assert!(query.matches("First édit of the day"));
        assert!(!query.matches("Unrelated title"));
        query.clear();
        assert!(query.matches("Unrelated title"));
    }

    #[test]
    fn pasted_query_keeps_words_separated_and_respects_remaining_capacity() {
        let mut query = SearchQuery::default();
        query.insert("Rose");
        query.paste("\r\nedit\t🌹\0");
        assert_eq!(query.text(), "Rose edit 🌹");
        assert!(query.matches("New Rose Edit 🌹"));
        query.paste(&"é".repeat(200));
        assert_eq!(query.text().chars().count(), MAX_QUERY_CHARS);
    }

    #[test]
    fn draft_insertion_normalizes_line_endings_and_preserves_newlines() {
        let mut draft = String::from("First");
        insert_draft(&mut draft, "\n");
        insert_draft(&mut draft, "Second\r\nThird\rFourth\t🌹\0");
        assert_eq!(draft, "First\nSecond\nThird\nFourth 🌹");
    }

    #[test]
    fn draft_insertion_bounds_unicode_by_remaining_chars() {
        let mut draft = "é".repeat(7_999);
        insert_draft(&mut draft, "🌹extra");
        assert_eq!(draft.chars().count(), 8_000);
        assert!(draft.ends_with('🌹'));
        insert_draft(&mut draft, "\n");
        assert_eq!(draft.chars().count(), 8_000);
    }

    #[test]
    fn supports_character_deletion_and_bounded_single_line_input() {
        let mut query = SearchQuery::default();
        query.insert("Rose\n🌹");
        assert_eq!(query.text(), "Rose🌹");
        query.backspace();
        assert_eq!(query.text(), "Rose");
        query.clear();
        query.insert(&"🌹".repeat(300));
        assert_eq!(query.text().chars().count(), 128);
    }
}
