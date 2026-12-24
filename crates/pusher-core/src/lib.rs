//! Shared types for the Pusher daemon and its clients (the GPUI app later).

pub mod audio;
pub mod creative;
pub mod instagram;
pub mod library_trash;
pub mod media_folders;
pub mod models;
pub mod oauth;
pub mod paths;
pub mod render;
pub mod slots;
pub mod still;
pub mod tiktok;
pub mod youtube;

/// Lifecycle of a render job. Every transition is persisted by the daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Rendering,
    Ready,
    Failed,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Rendering => "rendering",
            JobState::Ready => "ready",
            JobState::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "queued" => JobState::Queued,
            "rendering" => JobState::Rendering,
            "ready" => JobState::Ready,
            "failed" => JobState::Failed,
            _ => return None,
        })
    }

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

    #[test]
    fn state_strings_round_trip() {
        for s in [JobState::Queued, JobState::Rendering, JobState::Ready, JobState::Failed] {
            assert_eq!(JobState::parse(s.as_str()), Some(s));
        }
        assert_eq!(JobState::parse("nope"), None);
    }
}
