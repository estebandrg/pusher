//! Shared types for the Pusher daemon and its clients (the GPUI app later).

pub mod render;

/// Lifecycle of a render job. Every transition is persisted by the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Rendering,
    Ready,
    Failed,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(self, JobState::Ready | JobState::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ready_and_failed_are_terminal() {
        assert!(!JobState::Queued.is_terminal());
        assert!(!JobState::Rendering.is_terminal());
        assert!(JobState::Ready.is_terminal());
        assert!(JobState::Failed.is_terminal());
    }
}
