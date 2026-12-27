//! "Recover missed posts": the plan the owner reviews, then applies.

use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

const UNREADABLE: &str = "The daemon's answer could not be read.";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Move {
    pub slot_id: i64,
    pub title: String,
    pub account: String,
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Busy {
    Planning,
    Applying,
}

pub(crate) struct Recovery {
    stamp: u64,
    pub busy: Option<Busy>,
    /// `None` until the daemon proposes one.
    pub moves: Option<Vec<Move>>,
    pub keep_auto_publish: bool,
    pub error: Option<String>,
}

impl Recovery {
    /// A new one is already asking for its plan.
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self { stamp: NEXT.fetch_add(1, Ordering::Relaxed), busy: Some(Busy::Planning), moves: None, keep_auto_publish: false, error: None }
    }

    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    pub fn planned(&mut self, stamp: u64, reply: Result<Value, String>) {
        if stamp != self.stamp || self.busy != Some(Busy::Planning) {
            return;
        }
        self.busy = None;
        match reply.and_then(|v| moves(&v)) {
            Ok(moves) => self.moves = Some(moves),
            Err(e) => self.error = Some(e),
        }
    }

    pub fn set_keep(&mut self, on: bool) {
        if self.busy.is_none() {
            self.keep_auto_publish = on;
        }
    }

    /// The `missed.apply` body, once: only what was reviewed.
    pub fn apply(&mut self) -> Option<Value> {
        if self.busy.is_some() {
            return None;
        }
        let moves: Vec<Value> = self.moves.as_ref().filter(|m| !m.is_empty())?.iter().map(|m| json!({"slot_id": m.slot_id, "at": m.at})).collect();
        (self.busy, self.error) = (Some(Busy::Applying), None);
        Some(json!({"moves": moves, "keep_auto_publish": self.keep_auto_publish}))
    }

    /// How many posts moved, when this answer ends the recovery.
    pub fn applied(&mut self, stamp: u64, reply: Result<Value, String>) -> Option<usize> {
        if stamp != self.stamp || self.busy != Some(Busy::Applying) {
            return None;
        }
        self.busy = None;
        match reply {
            Ok(_) => self.moves.as_ref().map(Vec::len),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
}

/// Every move or none: what is applied must be what was reviewed.
fn moves(reply: &Value) -> Result<Vec<Move>, String> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    reply["moves"]
        .as_array()
        .and_then(|list| {
            list.iter()
                .map(|v| Some(Move { slot_id: v["slot_id"].as_i64()?, title: text(&v["title"]), account: text(&v["account"]), at: v["at"].as_i64()? }))
                .collect()
        })
        .ok_or_else(|| UNREADABLE.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Value {
        json!({"moves": [
            {"slot_id": 4, "title": "Hook", "account": "@a", "at": 1_800_000_000},
            {"slot_id": 9, "title": "Other", "account": "@b", "at": 1_800_086_400}]})
    }

    fn planned() -> Recovery {
        let mut r = Recovery::new();
        r.planned(r.stamp(), Ok(plan()));
        r
    }

    #[test]
    fn nothing_is_applied_before_a_plan_is_reviewed() {
        let mut r = Recovery::new();
        assert_eq!((r.busy, r.apply()), (Some(Busy::Planning), None));
        let mut r = planned();
        assert_eq!(r.busy, None);
        assert_eq!(r.moves.as_ref().unwrap()[0], Move { slot_id: 4, title: "Hook".into(), account: "@a".into(), at: 1_800_000_000 });
        assert!(!r.keep_auto_publish);
        assert_eq!(r.apply(), Some(json!({"moves": [{"slot_id": 4, "at": 1_800_000_000}, {"slot_id": 9, "at": 1_800_086_400}], "keep_auto_publish": false})));
        assert_eq!((r.busy, r.apply()), (Some(Busy::Applying), None));
    }

    #[test]
    fn automatic_publishing_is_kept_only_when_the_owner_checks_it() {
        let mut r = planned();
        r.set_keep(true);
        assert_eq!(r.apply().unwrap()["keep_auto_publish"], true);
        r.set_keep(false);
        assert!(r.keep_auto_publish, "what was sent cannot change on the way");
    }

    #[test]
    fn a_plan_with_nothing_to_move_or_unreadable_cannot_be_applied() {
        let mut r = Recovery::new();
        r.planned(r.stamp(), Ok(json!({"moves": []})));
        assert_eq!((r.moves.clone(), r.apply()), (Some(vec![]), None));
        let mut r = Recovery::new();
        r.planned(r.stamp(), Ok(json!({"moves": [{"slot_id": 4, "at": 1}, {"title": "no id"}]})));
        assert_eq!((r.moves.clone(), r.error.as_deref()), (None, Some(UNREADABLE)));
    }

    #[test]
    fn errors_are_the_daemons_own_words_and_the_plan_stays() {
        let mut r = Recovery::new();
        r.planned(r.stamp(), Err("No free time.".into()));
        assert_eq!((r.error.as_deref(), r.busy), (Some("No free time."), None));
        let mut r = planned();
        r.apply();
        assert_eq!(r.applied(r.stamp(), Err("That time is taken.".into())), None);
        assert_eq!((r.error.as_deref(), r.busy, r.moves.as_ref().map(Vec::len)), (Some("That time is taken."), None, Some(2)));
        r.apply();
        assert_eq!(r.error, None);
        assert_eq!(r.applied(r.stamp(), Ok(json!({}))), Some(2));
    }

    #[test]
    fn an_answer_to_a_closed_recovery_is_ignored() {
        let old = Recovery::new();
        let mut r = Recovery::new();
        r.planned(old.stamp(), Ok(plan()));
        assert_eq!((r.moves.clone(), r.busy), (None, Some(Busy::Planning)));
    }
}
