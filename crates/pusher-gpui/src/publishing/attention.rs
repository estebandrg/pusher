//! What `attention.list` says needs the owner.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Item {
    pub text: String,
    pub high: bool,
}

#[derive(Default)]
pub(crate) struct Attention {
    pub items: Vec<Item>,
    pub error: Option<String>,
    asked: u64,
}

impl Attention {
    /// Taken before asking, so an older answer cannot replace a newer one.
    pub fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    pub fn answered(&mut self, ticket: u64, reply: Result<Value, String>) {
        if ticket != self.asked {
            return;
        }
        match reply.and_then(|v| items(&v)) {
            Ok(items) => (self.items, self.error) = (items, None),
            Err(e) => self.error = Some(e),
        }
    }

    pub fn hidden(&self) -> bool {
        self.items.is_empty() && self.error.is_none()
    }
}

fn items(reply: &Value) -> Result<Vec<Item>, String> {
    reply["items"]
        .as_array()
        .and_then(|list| list.iter().map(|v| Some(Item { text: v["text"].as_str()?.to_owned(), high: v["severity"] == "high" })).collect())
        .ok_or_else(|| "The daemon's answer could not be read.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(text: &str, high: bool) -> Item {
        Item { text: text.into(), high }
    }

    #[test]
    fn items_are_shown_in_the_daemons_order_and_an_empty_list_hides_the_card() {
        let mut a = Attention::default();
        assert!(a.hidden());
        let t = a.ask();
        a.answered(t, Ok(json!({"items": [
            {"kind": "disk_low", "severity": "low", "text": "The disk is nearly full."},
            {"kind": "relink", "severity": "high", "text": "Relink @a.", "account_id": 1}]})));
        assert_eq!(a.items, [item("The disk is nearly full.", false), item("Relink @a.", true)]);
        assert!(!a.hidden());
        let t = a.ask();
        a.answered(t, Ok(json!({"items": []})));
        assert!(a.hidden() && a.items.is_empty());
    }

    #[test]
    fn errors_are_the_daemons_own_words_and_a_good_answer_clears_them() {
        let mut a = Attention::default();
        let t = a.ask();
        a.answered(t, Err("unknown command".into()));
        assert_eq!((a.error.as_deref(), a.hidden()), (Some("unknown command"), false));
        let t = a.ask();
        a.answered(t, Ok(json!({"items": []})));
        assert_eq!((a.error.clone(), a.hidden()), (None, true));
        let t = a.ask();
        a.answered(t, Ok(json!({})));
        assert_eq!(a.error.as_deref(), Some("The daemon's answer could not be read."));
    }

    #[test]
    fn an_overtaken_answer_is_ignored() {
        let mut a = Attention::default();
        let old = a.ask();
        let new = a.ask();
        a.answered(new, Ok(json!({"items": [{"severity": "high", "text": "new"}]})));
        a.answered(old, Ok(json!({"items": []})));
        assert_eq!(a.items, [item("new", true)]);
    }
}
