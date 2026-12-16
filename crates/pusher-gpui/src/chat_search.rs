//! Session-title search kept independent of chat selection and editing.

const MAX_QUERY_CHARS: usize = 128;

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
