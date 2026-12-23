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
        self == Self::Compact || width < self.pick(700., 700., 830.)
    }
    /// Seven time columns need room for both the hour and its status icon.
    pub fn agenda(self, width: f32) -> bool {
        width < self.pick(720., 850., 1010.)
    }
    pub fn gap(self) -> f32 {
        self.pick(6., 10., 16.)
    }
    pub fn padding(self) -> f32 {
        self.pick(8., 12., 18.)
    }
    pub fn columns(self, width: f32) -> usize {
        if self == Self::Compact || width < 274. {
            return 1;
        }
        ((width - 26.) / self.pick(124., 124., 172.)).floor().max(1.) as usize
    }

    pub fn rail_pitch(self, height: f32) -> f32 {
        // Title bar, outer padding and the always-accessible media button.
        self.pick(35_f32, 42., 51.)
            .min(((height - 96.) / crate::RAIL.len() as f32).max(31.))
    }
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
    Navigation,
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
    pub const ALL: [Self; 12] = [
        Self::Chat,
        Self::Composer,
        Self::Sessions,
        Self::Navigation,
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
            Self::Navigation => "Navigation rail",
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
            Self::Navigation => "navigation",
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
            Self::Sessions | Self::Navigation | Self::Library => Section::Panels,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Atmosphere {
    #[default]
    Rose,
    Iris,
    Lagoon,
    Amber,
}
impl Atmosphere {
    pub const ALL: [Self; 4] = [Self::Rose, Self::Iris, Self::Lagoon, Self::Amber];
    pub fn label(self) -> &'static str {
        match self {
            Self::Rose => "Rose",
            Self::Iris => "Iris",
            Self::Lagoon => "Lagoon",
            Self::Amber => "Amber",
        }
    }
    /// Foreground accents are unchanged: warning and status colors keep their meaning.
    pub fn lights(self) -> [u32; 3] {
        match self {
            Self::Rose => [0xf65e9f, 0xc4a3f5, 0xff718f],
            Self::Iris => [0xa987fc, 0x928afa, 0xe49cff],
            Self::Lagoon => [0x4edabf, 0x81abfc, 0x87dfcd],
            Self::Amber => [0xffac62, 0xf08384, 0xf4c287],
        }
    }
    pub fn shadows(self) -> [u32; 6] {
        match self {
            Self::Rose => [0x642139, 0x401328, 0x752642, 0x5a2449, 0x200914, 0x4d182c],
            Self::Iris => [0x432765, 0x2a1547, 0x583775, 0x393977, 0x140d27, 0x312262],
            Self::Lagoon => [0x104951, 0x102936, 0x116064, 0x202e54, 0x071725, 0x153753],
            Self::Amber => [0x633414, 0x42201a, 0x73401d, 0x5c2430, 0x23150b, 0x44251d],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub global: Density,
    areas: [Option<Density>; Area::ALL.len()],
    pub home: Page,
    pub intro: bool,
    pub background: bool,
    pub atmosphere: Atmosphere,
    pub send_enter: bool,
    pub recent: bool,
    pub timestamps: bool,
    pub activity: bool,
    pub chats_right: bool,
    pub media_right: bool,
    pub nav_right: bool,
    pub auto_rail: bool,
    pub rail_titles: bool,
    pub account_filters: bool,
    pub calendar_previews: bool,
    pub calendar_agenda: bool,
    pub sunday_first: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            global: Density::Standard,
            areas: [None; Area::ALL.len()],
            home: Page::Chat,
            intro: true,
            background: true,
            atmosphere: Atmosphere::Rose,
            send_enter: true,
            recent: true,
            timestamps: true,
            activity: true,
            chats_right: false,
            media_right: true,
            nav_right: true,
            auto_rail: true,
            rail_titles: true,
            account_filters: true,
            calendar_previews: true,
            calendar_agenda: false,
            sunday_first: false,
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
            Section::Appearance => {
                self.background = base.background;
                self.atmosphere = base.atmosphere;
            }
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
                self.chats_right = base.chats_right;
                self.media_right = base.media_right;
                self.nav_right = base.nav_right;
                self.auto_rail = base.auto_rail;
                self.rail_titles = base.rail_titles;

                self.timestamps = base.timestamps;
            }
            Section::Studio => {
                self.sunday_first = base.sunday_first;
                self.calendar_agenda = base.calendar_agenda;
                self.calendar_previews = base.calendar_previews;
                self.account_filters = base.account_filters;
            }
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
            "intro":self.intro,"background":self.background,"atmosphere":self.atmosphere.label(),"send_enter":self.send_enter,
            "recent":self.recent,"timestamps":self.timestamps,"activity":self.activity,
            "chats_right":self.chats_right,"media_right":self.media_right,
            "nav_right":self.nav_right,"auto_rail":self.auto_rail,"rail_titles":self.rail_titles,
            "account_filters":self.account_filters,
            "calendar_previews":self.calendar_previews,
            "calendar_agenda":self.calendar_agenda,
            "sunday_first":self.sunday_first})
        .to_string()
    }
    fn decode(raw: &str) -> Self {
        let Ok(data) = serde_json::from_str::<Value>(raw) else {
            return Self::default();
        };
        let mut p = Self::default();
        p.global = Density::parse(&data["global"]).unwrap_or_default();
        p.atmosphere = Atmosphere::ALL
            .into_iter()
            .find(|a| data["atmosphere"].as_str() == Some(a.label()))
            .unwrap_or_default();
        for a in Area::ALL {
            p.set(a, Density::parse(&data["areas"][a.key()]));
        }
        p.home = crate::RAIL
            .into_iter()
            .find(|page| data["home"].as_str() == Some(page.label()))
            .unwrap_or(Page::Chat);
        for (key, target) in [
            ("intro", &mut p.intro),
            ("background", &mut p.background),
            ("send_enter", &mut p.send_enter),
            ("recent", &mut p.recent),
            ("timestamps", &mut p.timestamps),
            ("activity", &mut p.activity),
            ("chats_right", &mut p.chats_right),
            ("media_right", &mut p.media_right),
            ("nav_right", &mut p.nav_right),
            ("auto_rail", &mut p.auto_rail),
            ("rail_titles", &mut p.rail_titles),
            ("account_filters", &mut p.account_filters),
            ("calendar_previews", &mut p.calendar_previews),
            ("calendar_agenda", &mut p.calendar_agenda),
            ("sunday_first", &mut p.sunday_first),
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
    fn atmosphere_selection_round_trips_and_resets_without_touching_layout() {
        let mut p = Preferences {
            global: Density::Expanded,
            ..Preferences::default()
        };
        for color in Atmosphere::ALL {
            p.atmosphere = color;
            assert_eq!(Preferences::decode(&p.encode()).atmosphere, color);
        }
        p.reset(Section::Appearance);
        assert_eq!(p.atmosphere, Atmosphere::Rose);
        assert_eq!(p.global, Density::Expanded);
    }

    #[test]
    fn resetting_a_section_does_not_clear_other_overrides() {
        let mut p = Preferences {
            recent: false,
            intro: false,
            ..Default::default()
        };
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
        assert!(Density::Compact.stacked(1400.));
        assert!(Density::Expanded.stacked(730.));
        assert!(!Density::Standard.stacked(730.));
        assert!(!Density::Expanded.stacked(1050.));
        assert!(!Section::wide(720.));
        assert!(Section::wide(1000.));
    }
}

#[cfg(test)]
mod sizing_tests {
    use super::*;
    #[test]
    fn library_never_squeezes_a_tile_and_navigation_fits_short_windows() {
        assert_eq!(Density::Compact.columns(500.), 1);
        assert_eq!(Density::Standard.columns(245.), 1);
        assert_eq!(Density::Standard.columns(308.), 2);
        assert_eq!(Density::Expanded.columns(408.), 2);
        assert!(Density::Standard.columns(500.) > Density::Expanded.columns(500.));
        assert!(Density::Expanded.rail_pitch(365.) * 7. + 96. <= 365.);
        assert!(Density::Standard.rail_pitch(800.) < Density::Expanded.rail_pitch(800.));
    }
}

#[test]
fn docking_round_trips_and_resets_independently() {
    let mut p = Preferences::decode("{}");
    assert!(!p.chats_right && p.media_right && p.nav_right);
    p.chats_right = true;
    p.media_right = false;
    p.nav_right = false;
    assert_eq!(Preferences::decode(&p.encode()), p);
    p.reset(Section::Panels);
    assert_eq!(p, Preferences::default());
}

#[test]
fn calendar_choices_survive_reopening_and_studio_reset_only_resets_studio() {
    let mut p = Preferences {
        chats_right: true,
        sunday_first: true,
        calendar_agenda: true,
        calendar_previews: false,
        account_filters: false,
        ..Default::default()
    };
    assert_eq!(Preferences::decode(&p.encode()), p);
    p.reset(Section::Studio);
    assert_eq!(
        p,
        Preferences {
            chats_right: true,
            ..Default::default()
        }
    );
}
