//! The one switch that pauses every automatic publish, in all workspaces.

use serde_json::Value;

#[derive(Default)]
pub(crate) struct Automation {
    /// `None` until the daemon first answers.
    pub paused: Option<bool>,
    /// Resume was pressed once and waits for the second press.
    pub confirming: bool,
    pub pending: bool,
    pub load_error: Option<String>,
    pub set_error: Option<String>,
    changes: u64,
}

impl Automation {
    /// Taken before asking `automation.get`, to drop an answer a change has overtaken.
    pub fn ticket(&self) -> u64 {
        self.changes
    }

    pub fn loaded(&mut self, ticket: u64, reply: Result<Value, String>) {
        if self.pending || ticket != self.changes {
            return;
        }
        match reply.and_then(|v| paused(&v)) {
            Ok(on) => {
                self.paused = Some(on);
                self.confirming &= on;
                self.load_error = None;
            }
            Err(e) => self.load_error = Some(e),
        }
    }

    /// The `paused` value to send, if this press sends one.
    pub fn pause(&mut self) -> Option<bool> {
        self.send(true)
    }

    pub fn resume(&mut self) -> Option<bool> {
        if !self.pending && !self.confirming {
            self.confirming = true;
            self.set_error = None;
            return None;
        }
        self.send(false)
    }

    pub fn keep_paused(&mut self) {
        self.confirming = false;
    }

    pub fn changed(&mut self, reply: Result<Value, String>) {
        self.pending = false;
        self.confirming = false;
        // Loads asked while the change was on its way are stale too.
        self.changes += 1;
        match reply.and_then(|v| paused(&v)) {
            Ok(on) => {
                self.paused = Some(on);
                self.load_error = None;
            }
            Err(e) => self.set_error = Some(e),
        }
    }

    fn send(&mut self, paused: bool) -> Option<bool> {
        if self.pending {
            return None;
        }
        self.pending = true;
        self.changes += 1;
        self.set_error = None;
        Some(paused)
    }
}

fn paused(reply: &Value) -> Result<bool, String> {
    reply["paused"].as_bool().ok_or_else(|| "The daemon's answer could not be read.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn known(paused: bool) -> Automation {
        let mut a = Automation::default();
        a.loaded(a.ticket(), Ok(json!({"paused": paused})));
        a
    }

    #[test]
    fn loading_takes_the_daemons_state_and_shows_its_error_verbatim() {
        let mut a = known(true);
        assert_eq!(a.paused, Some(true));
        a.loaded(a.ticket(), Err("database is locked".into()));
        assert_eq!(a.paused, Some(true), "the last known state stays");
        assert_eq!(a.load_error.as_deref(), Some("database is locked"));
        a.loaded(a.ticket(), Ok(json!({"paused": false})));
        assert_eq!((a.paused, a.load_error), (Some(false), None));
    }

    #[test]
    fn an_answer_without_the_flag_is_an_error_and_never_means_running() {
        let mut a = Automation::default();
        a.loaded(a.ticket(), Ok(json!({})));
        assert_eq!(a.paused, None);
        assert_eq!(a.load_error.as_deref(), Some("The daemon's answer could not be read."));
    }

    #[test]
    fn pausing_is_one_press() {
        let mut a = known(false);
        assert_eq!(a.pause(), Some(true));
        assert!(a.pending);
        assert_eq!(a.pause(), None, "not sent twice while waiting");
        a.changed(Ok(json!({"paused": true})));
        assert_eq!((a.paused, a.pending), (Some(true), false));
    }

    #[test]
    fn resuming_takes_a_second_press_and_can_be_backed_out() {
        let mut a = known(true);
        assert_eq!(a.resume(), None);
        assert!(a.confirming && !a.pending);
        a.keep_paused();
        assert!(!a.confirming);
        assert_eq!(a.resume(), None, "backing out starts over");
        assert_eq!(a.resume(), Some(false));
        assert!(a.pending);
        assert_eq!(a.resume(), None, "not sent twice while waiting");
        a.changed(Ok(json!({"paused": false})));
        assert_eq!((a.paused, a.pending, a.confirming), (Some(false), false, false));
    }

    #[test]
    fn a_refused_change_keeps_the_state_and_shows_the_error_until_the_next_press() {
        let mut a = known(true);
        a.resume();
        a.resume();
        a.changed(Err("disk is full".into()));
        assert_eq!((a.paused, a.pending, a.confirming), (Some(true), false, false));
        assert_eq!(a.set_error.as_deref(), Some("disk is full"));
        a.loaded(a.ticket(), Ok(json!({"paused": true})));
        assert_eq!(a.set_error.as_deref(), Some("disk is full"), "a refresh does not hide it");
        a.resume();
        assert_eq!(a.set_error, None);
    }

    #[test]
    fn a_load_that_a_change_overtook_is_dropped() {
        let mut a = known(false);
        let before = a.ticket();
        a.pause();
        let during = a.ticket();
        a.loaded(during, Ok(json!({"paused": false})));
        a.changed(Ok(json!({"paused": true})));
        a.loaded(before, Ok(json!({"paused": false})));
        a.loaded(during, Ok(json!({"paused": false})));
        assert_eq!(a.paused, Some(true));
    }

    #[test]
    fn a_resume_waiting_for_its_second_press_is_forgotten_once_nothing_is_paused() {
        let mut a = known(true);
        a.resume();
        a.loaded(a.ticket(), Ok(json!({"paused": false})));
        assert!(!a.confirming);
        a.loaded(a.ticket(), Ok(json!({"paused": true})));
        assert_eq!(a.resume(), None);
    }
}
