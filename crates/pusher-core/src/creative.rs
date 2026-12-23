//! Shared, workspace-local production choices. The planner cannot change providers.
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub type OptionSpec = (&'static str, &'static str, &'static [&'static str]);
pub const SPEAKERS: &[&str] = &[
    "ef_dora",
    "em_alex",
    "em_santa",
    "af_heart",
    "af_nova",
    "am_adam",
    "am_michael",
    "bf_emma",
    "bm_george",
    "ff_siwis",
    "if_sara",
    "pf_dora",
];
pub const OPTIONS: &[OptionSpec] = &[
    ("voice", "Narration", &["fish", "kokoro"]),
    ("speaker", "Local voice", SPEAKERS),
    ("alignment", "Word timing", &["estimated", "whisper"]),
    (
        "freedom",
        "Creative freedom",
        &["balanced", "precise", "experimental"],
    ),
    ("motion", "Motion", &["natural", "reduced", "kinetic"]),
    (
        "sound",
        "Sound design",
        &["adaptive", "minimal", "immersive"],
    ),
    ("reuse", "Asset strategy", &["prefer", "original"]),
    ("brand", "Brand memory", &["on", "off"]),
    (
        "palette",
        "Brand palette",
        &[
            "automatic",
            "midnight",
            "paper",
            "neon",
            "warm film",
            "monochrome",
        ],
    ),
    (
        "type",
        "Typography",
        &[
            "automatic",
            "editorial",
            "geometric",
            "humanist",
            "monospace",
        ],
    ),
    (
        "learning",
        "Use workspace performance in chat",
        &["on", "off"],
    ),
    ("routing", "Planner routing", &["adaptive", "planner only"]),
    ("budget", "Planner rounds", &["standard", "economy"]),
    (
        "repairs",
        "Consecutive video repairs",
        &["2", "0", "1", "4"],
    ),
    ("review", "Frame review", &["smart", "off", "deep"]),
    ("youtube", "YouTube footage", &["disabled", "anonymous"]),
    ("catalogs", "External catalogs", &["offline", "online"]),
    ("music", "Music engine", &["procedural", "musicgen", "lyria"]),
    ("storyboard", "Storyboard", &["automatic", "interactive"]),
    ("frame", "Canvas", &["9:16", "16:9", "1:1", "4:5"]),
    ("fps", "Frames per second", &["30", "24", "60"]),
    (
        "quality",
        "Render quality",
        &["professional", "fast", "cinematic"],
    ),
];

#[derive(Clone, Debug)]
pub struct Profile(Value);
impl Profile {
    pub fn path(data: &Path, ws: i64) -> PathBuf {
        if ws == 1 {
            data.to_owned()
        } else {
            data.join("workspace-ui").join(ws.to_string())
        }
        .join("creative.json")
    }
    pub fn load(data: &Path, ws: i64) -> Result<Self, String> {
        Self::read(&Self::path(data, ws))
    }
    pub fn read(path: &Path) -> Result<Self, String> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self(json!({}))),
            Err(e) => return Err(format!("Cannot read creative.json: {e}")),
        };
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("Invalid creative.json: {e}"))?;
        if !v.is_object() {
            return Err("Expected an object in creative.json".into());
        }
        for &(key, _, allowed) in OPTIONS {
            if let Some(val) = v.get(key) {
                if !val.as_str().is_some_and(|s| allowed.contains(&s)) {
                    return Err(format!("Invalid {key} in creative.json"));
                }
            }
        }
        Ok(Self(v))
    }
    pub fn get(&self, key: &str) -> &str {
        self.0[key]
            .as_str()
            .unwrap_or_else(|| OPTIONS.iter().find(|s| s.0 == key).map_or("", |s| s.2[0]))
    }
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        if !OPTIONS.iter().any(|s| s.0 == key && s.2.contains(&value)) {
            return Err("Unknown production option".into());
        }
        self.0[key] = json!(value);
        Ok(())
    }
    pub fn dimensions(&self) -> (u32, u32) {
        match self.get("frame") {
            "16:9" => (1920, 1080),
            "1:1" => (1080, 1080),
            "4:5" => (1080, 1350),
            _ => (1080, 1920),
        }
    }
    pub fn rounds(&self) -> usize {
        if self.get("budget") == "economy" {
            3
        } else {
            6
        }
    }
    pub fn provider(&self) -> &str {
        self.get("voice")
    }
    pub fn encode(&self) -> String {
        self.0.to_string()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narration_is_a_workspace_choice_not_a_model_override() {
        let dir = std::env::temp_dir().join(format!("creative-test-{}", std::process::id()));
        let path = Profile::path(&dir, 2);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert_eq!(Profile::load(&dir, 1).unwrap().provider(), "fish");
        std::fs::write(&path, r#"{"voice":"kokoro","speaker":"ef_dora"}"#).unwrap();
        let local = Profile::load(&dir, 2).unwrap();
        assert_eq!(local.provider(), "kokoro");
        assert_eq!(local.get("speaker"), "ef_dora");
        assert_eq!(Profile::load(&dir, 1).unwrap().provider(), "fish");
        std::fs::write(&path, r#"{"voice":"invalid"}"#).unwrap();
        assert!(Profile::load(&dir, 2).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn production_choices_control_budgets_and_canvas() {
    let mut p = Profile(json!({}));
    assert_eq!(p.dimensions(), (1080, 1920));
    assert_eq!(p.rounds(), 6);
    p.set("budget", "economy").unwrap();
    p.set("frame", "16:9").unwrap();
    assert_eq!(p.rounds(), 3);
    assert_eq!(p.dimensions(), (1920, 1080));
    assert!(p.set("fps", "120").is_err());
}

/// A conversation chooses its source material independently of motion intensity.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VisualMode {
    #[default]
    Auto,
    Footage,
    Motion,
    Hybrid,
}

impl VisualMode {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Footage, Self::Motion, Self::Hybrid];

    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Footage => "footage",
            Self::Motion => "motion",
            Self::Hybrid => "hybrid",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }
}
