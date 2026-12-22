//! The slot calendar: pure types and rules, no I/O and no clock.
//!
//! A slot is `account + exact time + content + state`. Everything here takes
//! `now` as an argument, so the daemon's scheduler is testable without sleeping.
//!
//! Policy the owner asked for, enforced here and nowhere else:
//! - explicit rules are checked BEFORE a plan is accepted, and the caller gets
//!   a reason it can show;
//! - a slot whose time passed while nothing ran becomes `Missed`; nothing is
//!   rendered or published out of schedule on its own.

use std::path::PathBuf;

/// How long before a slot's time its render starts.
pub const DEFAULT_LEAD_SECS: i64 = 30 * 60;
/// How late a slot may be before it counts as missed.
pub const MISSED_GRACE_SECS: i64 = 5 * 60;
pub const MAX_ACCOUNT: usize = 64;
pub const MAX_TITLE: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    Planned,
    Creating,
    Ready,
    /// A TikTok draft reached the owner's inbox. Not a post: the owner may post it in the app
    /// (nothing tells Pusher), send the video again, or publish it directly.
    SentToInbox,
    Published,
    Failed,
    Missed,
    Cancelled,
}

impl SlotState {
    pub const ALL: [SlotState; 8] = [
        SlotState::Planned,
        SlotState::Creating,
        SlotState::Ready,
        SlotState::SentToInbox,
        SlotState::Published,
        SlotState::Failed,
        SlotState::Missed,
        SlotState::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SlotState::Planned => "planned",
            SlotState::Creating => "creating",
            SlotState::Ready => "ready",
            SlotState::SentToInbox => "sent_to_inbox",
            SlotState::Published => "published",
            SlotState::Failed => "failed",
            SlotState::Missed => "missed",
            SlotState::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == s)
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, SlotState::Published | SlotState::Cancelled)
    }

    /// Whether this slot counts as a post at its hour for the owner's rules.
    /// A missed, failed or cancelled slot never went out.
    pub fn occupies_its_hour(self) -> bool {
        matches!(self, SlotState::Planned | SlotState::Creating | SlotState::Ready | SlotState::Published)
    }

    /// The only legal moves. Anything else is a bug or a stale request.
    pub fn can_move_to(self, next: SlotState) -> bool {
        use SlotState::*;
        matches!(
            (self, next),
            (Planned, Creating | Cancelled | Missed)
                | (Creating, Ready | Failed | Cancelled | Missed)
                | (Ready, Published | SentToInbox | Missed | Cancelled)
                | (SentToInbox, SentToInbox | Published | Cancelled)
                | (Failed, Planned | Cancelled)
                | (Missed, Planned | Creating | Cancelled)
        )
    }
}

/// A slot the owner (or the planner) wants to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSlot {
    pub account: String,
    /// Unix seconds, UTC.
    pub at: i64,
    /// The hour of day (0-23) in the wall clock the owner wrote the time in.
    /// "Same hour twice in a row" is about this, not about UTC.
    pub local_hour: u8,
    pub title: String,
    pub project_dir: PathBuf,
    pub output: PathBuf,
}

impl NewSlot {
    pub fn validate(&self) -> Result<(), String> {
        let account = self.account.trim();
        if account.is_empty() || account.chars().count() > MAX_ACCOUNT || account.chars().any(char::is_control) {
            return Err(format!("The account must be 1-{MAX_ACCOUNT} characters without control characters."));
        }
        let title = self.title.trim();
        if title.is_empty() || title.chars().count() > MAX_TITLE || title.chars().any(char::is_control) {
            return Err(format!("The title must be 1-{MAX_TITLE} characters without control characters."));
        }
        if self.local_hour > 23 {
            return Err("The local hour must be between 0 and 23.".into());
        }
        if !self.project_dir.is_absolute() || !self.output.is_absolute() {
            return Err("Project and output paths must be absolute.".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub id: i64,
    pub account: String,
    pub at: i64,
    pub local_hour: u8,
    pub title: String,
    pub project_dir: PathBuf,
    pub output: PathBuf,
    pub state: SlotState,
    /// Why it is failed or missed, in words the owner can read.
    pub reason: Option<String>,
    /// The render job created for it, once it started.
    pub job_id: Option<i64>,
}

// ----------------------------------------------------------------- rules --

/// Owner constraints. Add a variant, a `check` arm and a test to grow the vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// "Never post at the same hour twice in a row on the same account."
    NeverSameHourTwiceInRow,
}

impl Rule {
    pub fn name(self) -> &'static str {
        match self {
            Rule::NeverSameHourTwiceInRow => "never_same_hour_twice_in_row",
        }
    }

    /// The rule in the owner's words, for the planner's prompt.
    pub fn description(self) -> &'static str {
        match self {
            Rule::NeverSameHourTwiceInRow => "Never post at the same hour of day twice in a row on the same account (consecutive posts of one account must be at different hours).",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Rule::NeverSameHourTwiceInRow].into_iter().find(|r| r.name() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub rule: Rule,
    pub message: String,
}

/// Check a candidate against the existing calendar. The first violation wins;
/// its message is written for the owner and for the AI that must correct the plan.
pub fn check_rules(rules: &[Rule], existing: &[Slot], candidate: &NewSlot) -> Result<(), Violation> {
    for rule in rules {
        match rule {
            Rule::NeverSameHourTwiceInRow => {
                let mut same_account: Vec<&Slot> = existing
                    .iter()
                    .filter(|s| s.account == candidate.account && s.state.occupies_its_hour())
                    .collect();
                same_account.sort_by_key(|s| s.at);
                let before = same_account.iter().rev().find(|s| s.at <= candidate.at);
                let after = same_account.iter().find(|s| s.at > candidate.at);
                for (neighbour, side) in [(before, "before"), (after, "after")] {
                    if let Some(n) = neighbour.filter(|n| n.local_hour == candidate.local_hour) {
                        return Err(Violation {
                            rule: *rule,
                            message: format!(
                                "{} already posts at {:02}:00 in the slot right {side} this one (\"{}\"); the same hour twice in a row is not allowed. Pick another hour.",
                                candidate.account, candidate.local_hour, n.title
                            ),
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------- scheduler --

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Its lead time arrived: enqueue the render.
    StartRender(i64),
    /// Its time passed without it going out.
    MarkMissed(i64),
}

/// What the scheduler should do now. Pure: the caller performs the actions.
/// A slot is only ever rendered ahead of its time, never after it was missed.
pub fn plan_step(slots: &[Slot], now: i64, lead: i64) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut due: Vec<&Slot> = Vec::new();
    for slot in slots {
        let late = now > slot.at + MISSED_GRACE_SECS;
        match slot.state {
            SlotState::Planned | SlotState::Creating | SlotState::Ready if late => {
                actions.push(Action::MarkMissed(slot.id));
            }
            SlotState::Planned if now >= slot.at - lead => due.push(slot),
            _ => {}
        }
    }
    due.sort_by_key(|s| (s.at, s.id));
    actions.extend(due.into_iter().map(|s| Action::StartRender(s.id)));
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;

    fn slot(id: i64, account: &str, at: i64, hour: u8, state: SlotState) -> Slot {
        Slot {
            id,
            account: account.into(),
            at,
            local_hour: hour,
            title: format!("clip {id}"),
            project_dir: "/p".into(),
            output: "/o.mp4".into(),
            state,
            reason: None,
            job_id: None,
        }
    }

    fn candidate(account: &str, at: i64, hour: u8) -> NewSlot {
        NewSlot { account: account.into(), at, local_hour: hour, title: "new".into(), project_dir: "/p".into(), output: "/o.mp4".into() }
    }

    #[test]
    fn states_round_trip_and_only_legal_moves_pass() {
        for s in SlotState::ALL {
            assert_eq!(SlotState::parse(s.as_str()), Some(s));
        }
        assert_eq!(SlotState::parse("nope"), None);
        use SlotState::*;
        let legal = [
            (Planned, Creating), (Planned, Cancelled), (Planned, Missed),
            (Creating, Ready), (Creating, Failed), (Creating, Cancelled), (Creating, Missed),
            (Ready, Published), (Ready, SentToInbox), (Ready, Missed), (Ready, Cancelled),
            (SentToInbox, SentToInbox), (SentToInbox, Published), (SentToInbox, Cancelled),
            (Failed, Planned), (Failed, Cancelled),
            (Missed, Planned), (Missed, Creating), (Missed, Cancelled),
        ];
        for from in SlotState::ALL {
            for to in SlotState::ALL {
                assert_eq!(from.can_move_to(to), legal.contains(&(from, to)), "{from:?} -> {to:?}");
            }
        }
        assert!(Published.is_terminal() && Cancelled.is_terminal() && !Missed.is_terminal());
        assert_eq!(SentToInbox.as_str(), "sent_to_inbox");
        assert!(!SentToInbox.is_terminal(), "the owner may still post it, or send it again");
    }

    #[test]
    fn a_draft_in_the_inbox_is_not_a_post_for_the_hour_rule() {
        let rules = [Rule::NeverSameHourTwiceInRow];
        let existing = [slot(1, "@a", 10 * H, 18, SlotState::SentToInbox)];
        assert!(check_rules(&rules, &existing, &candidate("@a", 34 * H, 18)).is_ok(), "nothing was posted at that hour");
        assert!(!SlotState::SentToInbox.occupies_its_hour() && SlotState::Published.occupies_its_hour());
        // The scheduler leaves it alone, however late it is.
        assert!(plan_step(&existing, 1000 * H, DEFAULT_LEAD_SECS).is_empty());
    }

    #[test]
    fn new_slots_are_validated() {
        assert!(candidate("@a", 0, 23).validate().is_ok());
        assert!(candidate("  ", 0, 1).validate().is_err());
        assert!(candidate("@a", 0, 24).validate().is_err());
        let mut bad = candidate("@a", 0, 1);
        bad.title = "x\ny".into();
        assert!(bad.validate().is_err());
        bad = candidate("@a", 0, 1);
        bad.output = "relative.mp4".into();
        assert!(bad.validate().is_err());
        bad = candidate(&"a".repeat(65), 0, 1);
        assert!(bad.validate().is_err());
    }

    #[test]
    fn same_hour_twice_in_a_row_is_rejected_on_the_same_account_only() {
        let rules = [Rule::NeverSameHourTwiceInRow];
        let existing = [slot(1, "@a", 10 * H, 18, SlotState::Planned), slot(2, "@b", 20 * H, 18, SlotState::Planned)];
        // Next slot of @a at the same hour: rejected, with a reason that names the hour.
        let error = check_rules(&rules, &existing, &candidate("@a", 34 * H, 18)).unwrap_err();
        assert_eq!(error.rule, Rule::NeverSameHourTwiceInRow);
        assert!(error.message.contains("18:00") && error.message.contains("before"), "{}", error.message);
        // Another hour is fine, another account is fine.
        assert!(check_rules(&rules, &existing, &candidate("@a", 34 * H, 19)).is_ok());
        assert!(check_rules(&rules, &existing, &candidate("@c", 34 * H, 18)).is_ok());
    }

    #[test]
    fn the_rule_looks_at_both_neighbours_and_ignores_slots_that_never_went_out() {
        let rules = [Rule::NeverSameHourTwiceInRow];
        let existing = [slot(1, "@a", 50 * H, 9, SlotState::Planned), slot(2, "@a", 10 * H, 9, SlotState::Missed)];
        // Inserting before the planned 09:00 slot at 09:00 collides with the one AFTER it.
        let error = check_rules(&rules, &existing, &candidate("@a", 26 * H, 9)).unwrap_err();
        assert!(error.message.contains("after"), "{}", error.message);
        // The missed slot at 09:00 does not count as a post.
        assert!(check_rules(&rules, &[slot(2, "@a", 10 * H, 9, SlotState::Missed)], &candidate("@a", 34 * H, 9)).is_ok());
        // Non-adjacent same hours are allowed: only consecutive posts matter.
        let spaced = [slot(1, "@a", 10 * H, 9, SlotState::Planned), slot(2, "@a", 34 * H, 12, SlotState::Planned)];
        assert!(check_rules(&rules, &spaced, &candidate("@a", 58 * H, 9)).is_ok());
        assert!(check_rules(&[], &existing, &candidate("@a", 26 * H, 9)).is_ok());
        assert_eq!(Rule::parse("never_same_hour_twice_in_row"), Some(Rule::NeverSameHourTwiceInRow));
        assert_eq!(Rule::parse("x"), None);
    }

    #[test]
    fn the_scheduler_renders_ahead_misses_the_late_and_never_renders_a_missed_slot() {
        let now = 1_000 * H;
        let slots = [
            slot(1, "@a", now + 10 * 60, 1, SlotState::Planned),                 // inside the lead: render
            slot(2, "@a", now + 2 * H, 2, SlotState::Planned),                   // far ahead: wait
            slot(3, "@a", now - 6 * 60, 3, SlotState::Planned),                  // 6 min late: missed
            slot(4, "@a", now - 60, 4, SlotState::Planned),                      // 1 min late: still inside the grace, render
            slot(5, "@a", now - 10 * 60, 5, SlotState::Ready),                   // ready but late: missed
            slot(6, "@a", now - 10 * 60, 6, SlotState::Missed),                  // already missed: nothing
            slot(7, "@a", now + 5 * 60, 7, SlotState::Creating),                 // in flight: nothing
            slot(8, "@a", now - 10 * 60, 8, SlotState::Published),               // done: nothing
        ];
        assert_eq!(
            plan_step(&slots, now, DEFAULT_LEAD_SECS),
            [Action::MarkMissed(3), Action::MarkMissed(5), Action::StartRender(4), Action::StartRender(1)]
        );
        assert!(plan_step(&[], now, DEFAULT_LEAD_SECS).is_empty());
    }
}
