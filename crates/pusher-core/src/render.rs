//! Contract between the daemon and whatever renders video.
//! The daemon only knows "project directory in, verified mp4 out".

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Draft,
    Looks,
    Delivery,
}

impl Quality {
    pub fn as_cli_arg(self) -> &'static str {
        match self {
            Quality::Draft => "draft",
            Quality::Looks => "looks",
            Quality::Delivery => "delivery",
        }
    }
}

impl Quality {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "draft" => Quality::Draft,
            "looks" => Quality::Looks,
            "delivery" => Quality::Delivery,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderJob {
    /// Directory of the HyperFrames project (contains `index.html`).
    pub project_dir: PathBuf,
    /// Where the mp4 must be written.
    pub output: PathBuf,
    pub quality: Quality,
    /// Expected output size; the result is rejected if it differs.
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderOutput {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub duration_secs: f64,
}

#[derive(Debug, PartialEq)]
pub enum RenderError {
    /// The project failed its pre-render gate; messages are the error findings.
    CheckFailed(Vec<String>),
    /// An external command could not start or exited non-zero.
    Command { what: String, detail: String },
    /// The file was produced but is not what the job asked for.
    Verification(String),
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::CheckFailed(m) => write!(f, "check failed: {}", m.join("; ")),
            RenderError::Command { what, detail } => write!(f, "{what} failed: {detail}"),
            RenderError::Verification(d) => write!(f, "output verification failed: {d}"),
        }
    }
}

impl std::error::Error for RenderError {}

pub trait Renderer {
    fn render(&self, job: &RenderJob) -> Result<RenderOutput, RenderError>;
}
