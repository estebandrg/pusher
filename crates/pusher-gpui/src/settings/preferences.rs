//! User choices never absorb transient layout constraints from a small window.
use crate::Page;
use serde_json::{Value, json};
use std::{fs::File, io::Read, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Density {
    Compact,
    #[default]
    Standard,
    Expanded,
}
impl Density {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Expanded];
    pub fn label(self) -> &'static str {
        self.pick("Compact", "Standard", "Expanded")
    }
    pub fn pick<T>(self, small: T, normal: T, large: T) -> T {
        match self {
            Self::Compact => small,
            Self::Standard => normal,
            Self::Expanded => large,
        }
    }
    pub fn stacked(self, width: f32) -> bool {
        width < self.pick(640., 700., 830.)
    }
    /// Seven time columns need room for both the hour and its status icon.
    pub fn agenda(self, width: f32) -> bool {
        width < self.pick(720., 850., 1010.)
    }
    pub fn gap(self) -> f32 { self.pick(6., 10., 16.) }
    pub fn padding(self) -> f32 { self.pick(8., 12., 18.) }
    fn parse(v: &Value) -> Option<Self> {
        let key = v.as_str()?;
        Self::ALL.into_iter().find(|d| d.label().eq_ignore_ascii_case(key))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Area {
    Chat,
    Composer,
    Sessions,
    Library,
    Flow,
    Models,
    Calendar,
    Posts,
    Metrics,
    Accounts,
    Decisions,
}
impl Area {
    pub const ALL: [Self; 11] = [
        Self::Chat,
        Self::Composer,
        Self::Sessions,
        Self::Library,
        Self::Flow,
        Self::Models,
        Self::Calendar,
        Self::Posts,
        Self::Metrics,
        Self::Accounts,
        Self::Decisions,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Chat => "Conversation",
            Self::Composer => "Composer",
            Self::Sessions => "Chat sidebar",
            Self::Library => "Media library",
            Self::Flow => "Flow",
            Self::Models => "Models",
            Self::Calendar => "Calendar",
            Self::Posts => "Posts",
            Self::Metrics => "Metrics",
            Self::Accounts => "Accounts",
            Self::Decisions => "Decisions",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Composer => "composer",
            Self::Sessions => "sessions",
            Self::Library => "media",
            Self::Flow => "flow",
            Self::Models => "models",
            Self::Calendar => "calendar",
            Self::Posts => "posts",
            Self::Metrics => "metrics",
            Self::Accounts => "accounts",
            Self::Decisions => "decisions",
        }
    }
    pub fn section(self) -> Section {
        match self {
            Self::Chat | Self::Composer => Section::Chat,
            Self::Sessions | Self::Library => Section::Panels,
            _ => Section::Studio,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Section {
    #[default]
    Appearance,
    Layout,
    Chat,
    Panels,
    Studio,
}
impl Section {
    pub const ALL: [Self; 5] = [Self::Appearance, Self::Layout, Self::Chat, Self::Panels, Self::Studio];
    pub fn wide(width: f32) -> bool {
        width >= 790.
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub global: Density,
    areas: [Option<Density>; Area::ALL.len()],
    pub home: Page,
    pub intro: bool,
    pub background: bool,
    pub send_enter: bool,
    pub recent: bool,
    pub timestamps: bool,
    pub activity: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            global: Density::Standard,
            areas: [None; Area::ALL.len()],
            home: Page::Chat,
            intro: true,
            background: true,
            send_enter: true,
            recent: true,
            timestamps: true,
            activity: true,
        }
    }
}

impl Preferences {
    pub fn selection(self, area: Area) -> Option<Density> {
        self.areas[area as usize]
    }
    pub fn density(self, area: Area) -> Density {
        self.selection(area).unwrap_or(self.global)
    }
    pub fn set(&mut self, area: Area, value: Option<Density>) {
        self.areas[area as usize] = value
    }
    pub fn reset(&mut self, section: Section) {
        let base = Self::default();
        for a in Area::ALL {
            if a.section() == section {
                self.set(a, None);
            }
        }
        match section {
            Section::Appearance => self.background = base.background,
            Section::Layout => {
                self.global = base.global;
                self.home = base.home;
                self.activity = base.activity;
            }
            Section::Chat => {
                self.intro = base.intro;
                self.send_enter = base.send_enter;
            }
            Section::Panels => {
                self.recent = base.recent;
                self.timestamps = base.timestamps;
            }
            Section::Studio => {}
        }
    }
    pub fn encode(self) -> String {
        let mut areas = json!({});
        for a in Area::ALL {
            if let Some(d) = self.selection(a) {
                areas[a.key()] = json!(d.label());
            }
        }
        json!({"global":self.global.label(),"areas":areas,"home":self.home.label(),
            "intro":self.intro,"background":self.background,"send_enter":self.send_enter,
            "recent":self.recent,"timestamps":self.timestamps,"activity":self.activity})
        .to_string()
    }
    fn decode(raw: &str) -> Self {
        let Ok(data) = serde_json::from_str::<Value>(raw) else {
            return Self::default();
        };
        let mut p = Self::default();
        p.global = Density::parse(&data["global"]).unwrap_or_default();
        for a in Area::ALL {
            p.set(a, Density::parse(&data["areas"][a.key()]));
        }
        p.home = crate::RAIL.into_iter().find(|page| data["home"].as_str() == Some(page.label())).unwrap_or(Page::Chat);
        for (key, target) in [
            ("intro", &mut p.intro),
            ("background", &mut p.background),
            ("send_enter", &mut p.send_enter),
            ("recent", &mut p.recent),
            ("timestamps", &mut p.timestamps),
            ("activity", &mut p.activity),
        ] {
            if let Some(v) = data[key].as_bool() {
                *target = v;
            }
        }
        p
    }
    pub fn load(path: &Path) -> Self {
        let mut text = String::new();
        match File::open(path).and_then(|file| file.take(4097).read_to_string(&mut text)) {
            Ok(n) if n <= 4096 => Self::decode(&text),
            _ => Self::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_inherit_the_default_until_overridden_and_can_follow_it_again() {
        let mut p = Preferences::default();
        p.global = Density::Expanded;
        p.set(Area::Library, Some(Density::Compact));
        assert_eq!(p.density(Area::Library), Density::Compact);
        assert_eq!(p.density(Area::Sessions), Density::Expanded);
        p.set(Area::Library, None);
        assert_eq!(p.density(Area::Library), Density::Expanded);
    }

    #[test]
    fn settings_round_trip_and_malformed_values_are_local_to_the_field() {
        let mut p = Preferences {
            intro: false,
            send_enter: false,
            recent: false,
            activity: false,
            timestamps: false,
            background: false,
            home: Page::Calendar,
            global: Density::Compact,
            ..Default::default()
        };
        for area in Area::ALL {
            p.set(area, Some(Density::Expanded));
        }
        assert_eq!(Preferences::decode(&p.encode()), p);
        let mixed = Preferences::decode(r#"{"global":"invalid","intro":false,"areas":{"chat":"expanded","media":"giant"}}"#);
        assert!(!mixed.intro);
        assert_eq!(mixed.global, Density::Standard);
        assert_eq!(mixed.density(Area::Chat), Density::Expanded);
        assert_eq!(mixed.density(Area::Library), Density::Standard);
        assert_eq!(Preferences::decode("{"), Preferences::default());
    }

    #[test]
    fn resetting_a_section_does_not_clear_other_overrides() {
        let mut p = Preferences { recent: false, intro: false, ..Default::default() };
        p.set(Area::Composer, Some(Density::Compact));
        p.set(Area::Library, Some(Density::Expanded));
        p.reset(Section::Chat);
        assert!(p.intro);
        assert!(!p.recent);
        assert_eq!(p.selection(Area::Composer), None);
        assert_eq!(p.selection(Area::Library), Some(Density::Expanded));
    }

    #[test]
    fn narrow_views_use_safe_breakpoints_without_changing_the_saved_choice() {
        assert!(Density::Compact.stacked(399.));
        assert!(Density::Expanded.stacked(730.));
        assert!(!Density::Standard.stacked(730.));
        assert!(!Density::Expanded.stacked(1050.));
        assert!(!Section::wide(720.));
        assert!(Section::wide(1000.));
    }
}
