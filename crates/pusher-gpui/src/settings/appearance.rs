//! Versioned, bounded preferences for the studio surface.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_TRANSPARENCY: u8 = 48;
const READ_LIMIT: u64 = 64;
static WRITE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    transparency: u8,
    blur: bool,
    pub animations: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { transparency: 24, blur: false, animations: true }
    }
}

impl Appearance {
    pub fn transparency(self) -> u8 {
        self.transparency
    }

    pub fn blur(self) -> bool {
        self.blur
    }

    pub fn adjust(self, delta: i16) -> Self {
        Self {
            transparency: i16::from(self.transparency).saturating_add(delta).clamp(0, i16::from(MAX_TRANSPARENCY)) as u8,
            ..self
        }
    }

    pub fn toggle_blur(self) -> Self {
        Self { blur: !self.blur, ..self }
    }

    fn encode(self) -> String {
        format!("v2 {} {} {}\n", self.transparency, u8::from(self.blur), u8::from(self.animations))
    }

    fn decode(text: &str) -> Option<Self> {
        let mut fields = text.split_ascii_whitespace();
        let version = fields.next()?;
        let transparency = fields.next()?.parse::<u8>().ok()?;
        let blur = match fields.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let animations = match version {
            "v1" => true,
            "v2" => match fields.next()? {
                "1" => true,
                "0" => false,
                _ => return None,
            },
            _ => return None,
        };
        (transparency <= MAX_TRANSPARENCY && fields.next().is_none()).then_some(Self { transparency, blur, animations })
    }

    pub fn load(path: &Path) -> Self {
        let mut text = String::new();
        File::open(path)
            .and_then(|file| file.take(READ_LIMIT + 1).read_to_string(&mut text))
            .ok()
            .filter(|&len| len as u64 <= READ_LIMIT)
            .and_then(|_| Self::decode(&text))
            .unwrap_or_default()
    }

    /// Write and flush an exclusively created sibling before atomically replacing
    /// the preferences, so an interrupted write cannot truncate the old file.
    pub fn save(self, path: &Path) -> io::Result<()> {
        save_record(path, &self.encode())
    }
}

pub(super) fn save_record(path: &Path, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let sequence = WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("tmp-{}-{timestamp}-{sequence}", std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp)?;
    let written = file.write_all(content.as_bytes()).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_levels_are_bounded() {
        assert_eq!(Appearance::default().transparency(), 24);
        assert!(!Appearance::default().blur());
        assert_eq!(Appearance::default().adjust(-100).transparency(), 0);
        assert_eq!(Appearance::default().adjust(100).transparency(), 48);
        assert_eq!(Appearance::default().adjust(12).transparency(), 36);
    }

    #[test]
    fn persists_replacements_and_falls_back_on_missing_or_oversize_file() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("pusher-appearance-test-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }
        let scratch = Scratch(dir);
        let path = scratch.0.join("appearance.conf");
        let initial = Appearance::default();
        assert_eq!(Appearance::load(&path), initial);
        let next = initial.adjust(12).toggle_blur();
        initial.save(&path).unwrap();
        next.save(&path).unwrap();
        assert_eq!(Appearance::load(&path), next);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
        fs::write(&path, format!("{}{}", next.encode(), " ".repeat(64))).unwrap();
        assert_eq!(Appearance::load(&path), initial);
    }

    #[test]
    fn round_trips_and_rejects_invalid_records() {
        let legacy = Appearance::decode("v1 24 1").unwrap();
        assert!(legacy.animations);
        let off = Appearance { animations: false, ..legacy };
        assert_eq!(Appearance::decode(&off.encode()), Some(off));
        let settings = Appearance::default().adjust(12).toggle_blur();
        assert!(settings.blur());
        assert_eq!(Appearance::decode(&settings.encode()), Some(settings));
        for invalid in ["", "v2 24 1", "v1 49 0", "v1 -1 0", "v1 24 true", "v1 24 0 extra"] {
            assert_eq!(Appearance::decode(invalid), None, "{invalid:?}");
        }
    }
}
