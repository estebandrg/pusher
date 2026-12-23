//! Local synthesis only. No model downloads, shell, input files or caller-selected destinations.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

fn program() -> String {
    if let Ok(custom) = std::env::var("PUSHER_EARSHOT") {
        if Path::new(&custom).is_absolute() {
            return custom;
        }
    }
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/earshot/bin/earshot");
    if cfg!(debug_assertions) && local.is_file() {
        local.to_string_lossy().into_owned()
    } else {
        "earshot".to_owned()
    }
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("sound.wav"));
        let _ = fs::remove_dir(&self.0);
    }
}

pub fn create(library: &Path, description: &str, length: Option<&Value>) -> Result<Value, String> {
    let description = description.trim();
    if description.is_empty()
        || description.chars().count() > 240
        || description.starts_with('-')
        || description.chars().any(char::is_control)
    {
        return Err("Use a description of 1–240 characters on one line, not a CLI flag.".into());
    }
    let seconds = length
        .map(|value| {
            value
                .as_f64()
                .filter(|d| (0.1..=30.).contains(d))
                .ok_or("duration must be 0.1–30 seconds.")
        })
        .transpose()?;
    let id: String = crate::tiktok::random_bytes(10)?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let dir = fs::canonicalize(library)
        .map_err(|e| e.to_string())?
        .join(format!(".earshot-{id}"));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let scratch = Scratch(dir);
    let wav = scratch.0.join("sound.wav");
    let mut argv = vec![
        program(),
        "make".into(),
        description.into(),
        "-o".into(),
        wav.to_str()
            .ok_or("Earshot needs a UTF-8 library path.")?
            .into(),
        "--threads".into(),
        "2".into(),
    ];
    if let Some(d) = seconds {
        argv.extend(["--dur".into(), d.to_string()]);
    }
    let raw = crate::runner::run_argv(&argv, Duration::from_secs(60)).map_err(|error| match error {
        pusher_core::models::ModelError::Missing(_) => "Install Earshot or set PUSHER_EARSHOT to its absolute executable path, then restart pusherd.".into(),
        other => other.to_string(),
    })?;
    if raw.code != Some(0) {
        let reason: String = raw
            .stderr
            .lines()
            .last()
            .unwrap_or("Try a more specific sound.")
            .chars()
            .take(240)
            .collect();
        return Err(format!("Earshot could not make this sound: {reason}"));
    }
    if !wav
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 32_000_000)
    {
        return Err("Earshot returned no usable WAV.".into());
    }
    let probe = crate::compose::probe(&wav)?;
    let stem: String = description
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(5)
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .take(48)
        .collect();
    let file = format!("{}-{id}.wav", if stem.is_empty() { "sound" } else { &stem });
    crate::stop::check()?;
    // Publish a complete file without ever replacing an existing entry.
    fs::hard_link(&wav, library.join(&file)).map_err(|e| format!("Could not save sound: {e}"))?;
    Ok(json!({"file":file,"duration":probe.duration,"source":"Earshot"}))
}
