//! Local desktop preferences, independent of account and workspace data.
mod appearance;
mod preferences;
mod view;
use crate::persist::Saver;
use appearance::Appearance;
use preferences::Section;
pub(crate) use preferences::{Area, Atmosphere, Density, Preferences};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

pub(crate) struct Settings {
    pub look: Appearance,
    pub prefs: Preferences,
    section: Section,
    failed: Arc<AtomicU8>,
    looks: Saver<Appearance>,
    layouts: Saver<Preferences>,
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        let look = dir.join("appearance.conf");
        let layout = dir.join("desktop.json");
        let failed = Arc::new(AtomicU8::new(0));
        let report = |bit: u8| {
            let state = failed.clone();
            move |saved: bool| {
                if saved {
                    state.fetch_and(!bit, Ordering::Relaxed);
                } else {
                    state.fetch_or(bit, Ordering::Relaxed);
                }
            }
        };
        let (a, b) = (report(1), report(2));
        let (quiet, limit) = (Duration::from_millis(200), Duration::from_secs(1));
        Self {
            look: Appearance::load(&look),
            prefs: Preferences::load(&layout),
            section: Section::default(),
            failed,
            looks: Saver::new(quiet, limit, move |v: Appearance| a(v.save(&look).is_ok())),
            layouts: Saver::new(quiet, limit, move |v: Preferences| b(appearance::save_record(&layout, &v.encode()).is_ok())),
        }
    }

    pub fn flush(&self) {
        self.looks.flush();
        self.layouts.flush();
    }

    pub fn density(&self, area: Area) -> Density {
        self.prefs.density(area)
    }

    fn update(&mut self, edit: impl FnOnce(&mut Preferences, &mut Appearance)) {
        let (old, look) = (self.prefs, self.look);
        edit(&mut self.prefs, &mut self.look);
        if old != self.prefs {
            self.layouts.submit(self.prefs);
        }
        if look != self.look {
            self.looks.submit(self.look);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_records_survive_reopening_without_migrating_legacy_appearance() {
        let path = std::env::temp_dir().join(format!(
            "desktop-preferences-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        let old = path.join("appearance.conf");
        std::fs::write(&old, "v1 36 1").unwrap();
        let mut s = Settings::load(&path);
        s.update(|p, _| p.set(Area::Chat, Some(Density::Compact)));
        s.flush();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "v1 36 1");
        s.update(|_, a| a.animations = false);
        drop(s);
        let restored = Settings::load(&path);
        assert_eq!(restored.density(Area::Chat), Density::Compact);
        assert_eq!(restored.look.transparency(), 36);
        assert!(!restored.look.animations && restored.look.blur());
        drop(restored);
        std::fs::remove_dir_all(path).unwrap();
    }
}
