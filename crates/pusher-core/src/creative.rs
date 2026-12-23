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
