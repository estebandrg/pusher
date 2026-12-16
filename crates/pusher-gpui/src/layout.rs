//! Pure width budgeting for the studio workspace (logical pixels).

pub const GAP: f32 = 6.0;
pub const RAIL_W: f32 = 46.0;
pub const SPLITTER_W: f32 = 8.0;
pub const MEDIA_INLINE_MIN: f32 = 760.0;
const SESSIONS_INLINE_MIN: f32 = 740.0;
const BOTH_INLINE_MIN: f32 = 1050.0;
const COMPOSER_MIN: f32 = 440.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Sessions,
    Media,
}

impl Panel {
    fn min(self) -> f32 {
        match self {
            Self::Sessions => 188.0,
            Self::Media => 236.0,
        }
    }

    fn max(self) -> f32 {
        match self {
            Self::Sessions => 440.0,
            Self::Media => 520.0,
        }
    }

    fn default_width(self) -> f32 {
        match self {
            Self::Sessions => 252.0,
            Self::Media => 308.0,
        }
    }

    pub fn width_delta(self, horizontal_delta: f32) -> f32 {
        match self {
            Self::Sessions => horizontal_delta,
            Self::Media => -horizontal_delta,
        }
    }
}

pub struct Widths {
    sessions: f32,
    media: f32,
}

impl Default for Widths {
    fn default() -> Self {
        Self {
            sessions: Panel::Sessions.default_width(),
            media: Panel::Media.default_width(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub sessions: Option<f32>,
    pub media: Option<f32>,
    pub compact: Option<Panel>,
    pub composer: f32,
}

impl Layout {
    pub fn width(self, panel: Panel) -> Option<f32> {
        match panel {
            Panel::Sessions => self.sessions,
            Panel::Media => self.media,
        }
    }
}

impl Widths {
    fn set(&mut self, panel: Panel, width: f32) {
        let width = width.clamp(panel.min(), panel.max());
        match panel {
            Panel::Sessions => self.sessions = width,
            Panel::Media => self.media = width,
        }
    }

    pub fn reset(&mut self, panel: Panel) {
        self.set(panel, panel.default_width());
    }

    pub fn resize(&mut self, panel: Panel, target: f32, layout: Layout) {
        if let Some(width) = layout.width(panel) {
            // Sessions have priority in `resolve`, so they can reclaim width
            // that Media borrowed as the left handle moved inward.
            let reclaimable = if panel == Panel::Sessions {
                layout.media.map_or(0.0, |media| media - Panel::Media.min())
            } else {
                0.0
            };
            let max = width + (layout.composer - COMPOSER_MIN).max(0.0) + reclaimable;
            let target = target.clamp(panel.min(), panel.max().min(max));
            // Don't discard a wider preference if the handle is already at its limit.
            if target != width {
                self.set(panel, target);
            }
        }
    }

    pub fn resolve(&self, viewport: f32, media_open: bool, sessions_open: bool, focused: bool) -> Layout {
        let sessions_min = if media_open { BOTH_INLINE_MIN } else { SESSIONS_INLINE_MIN };
        let compact = if focused {
            None
        } else if sessions_open && viewport < sessions_min {
            Some(Panel::Sessions)
        } else if media_open && viewport < MEDIA_INLINE_MIN {
            Some(Panel::Media)
        } else {
            None
        };
        let inline = !focused && compact.is_none();
        let sessions = inline && viewport >= sessions_min;
        let media = inline && media_open;
        // Outer padding, the fixed rail, and one gap per added sibling (the
        // splitter has no internal gap with the panel it controls).
        let available = viewport - RAIL_W - 3.0 * GAP
            - (sessions as u8 + media as u8) as f32 * (SPLITTER_W + GAP);
        let budget = available - COMPOSER_MIN;
        let sessions = sessions.then(|| {
            self.sessions.min(budget - if media { Panel::Media.min() } else { 0.0 })
        });
        let media = media.then(|| self.media.min(budget - sessions.unwrap_or(0.0)));
        Layout {
            sessions,
            media,
            compact,
            composer: (available - sessions.unwrap_or(0.0) - media.unwrap_or(0.0)).max(0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(viewport: f32, media: bool, sessions: bool, focused: bool) -> Layout {
        Widths::default().resolve(viewport, media, sessions, focused)
    }

    #[test]
    fn breakpoints_switch_between_navigation_and_split_panes() {
        assert_eq!(resolve(739.0, false, true, false).compact, Some(Panel::Sessions));
        assert!(resolve(740.0, false, true, false).sessions.is_some());
        assert_eq!(resolve(759.0, true, false, false).compact, Some(Panel::Media));
        assert!(resolve(760.0, true, false, false).media.is_some());
        assert_eq!(resolve(1049.0, true, true, false).compact, Some(Panel::Sessions));
        assert!(resolve(1050.0, true, true, false).sessions.is_some());
        assert!(resolve(1050.0, true, true, false).media.is_some());
    }

    #[test]
    fn inline_panes_never_consume_the_reserved_composer_space() {
        let mut widths = Widths::default();
        widths.set(Panel::Sessions, 10_000.0);
        widths.set(Panel::Media, 10_000.0);
        for (viewport, media) in [(740.0, false), (760.0, true), (1050.0, true), (1300.0, true)] {
            let layout = widths.resolve(viewport, media, false, false);
            assert!(layout.composer >= 440.0);
            for (panel, width) in [(Panel::Sessions, layout.sessions), (Panel::Media, layout.media)] {
                if let Some(width) = width {
                    assert!((panel.min()..=panel.max()).contains(&width));
                }
            }
        }
        assert_eq!(widths.resolve(1600.0, true, false, false).sessions, Some(Panel::Sessions.max()));
        assert_eq!(widths.resolve(1600.0, true, false, false).media, Some(Panel::Media.max()));
    }

    #[test]
    fn resize_clamps_and_reset_restores_each_default_independently() {
        let mut widths = Widths::default();
        let roomy = widths.resolve(1600.0, true, false, false);
        widths.resize(Panel::Sessions, -1000.0, roomy);
        widths.resize(Panel::Media, 10_000.0, roomy);
        let changed = widths.resolve(1600.0, true, false, false);
        assert_eq!(changed.sessions, Some(Panel::Sessions.min()));
        assert_eq!(changed.media, Some(Panel::Media.max()));

        widths.reset(Panel::Sessions);
        assert_eq!(widths.resolve(1600.0, true, false, false).sessions, Some(252.0));
        assert_eq!(widths.resolve(1600.0, true, false, false).media, changed.media);
        widths.reset(Panel::Media);
        assert_eq!(widths.resolve(1600.0, true, false, false), roomy);
    }

    #[test]
    fn left_splitter_can_retrace_its_path_at_the_two_panel_breakpoint() {
        let mut widths = Widths::default();
        let original = widths.resolve(1050.0, true, false, false);
        widths.resize(Panel::Sessions, 225.0, original);
        let narrower = widths.resolve(1050.0, true, false, false);
        assert_eq!(narrower.sessions, Some(225.0));
        assert!(narrower.media > original.media);
        widths.resize(Panel::Sessions, 252.0, narrower);
        assert_eq!(widths.resolve(1050.0, true, false, false), original);
    }

    #[test]
    fn focus_mode_and_narrow_navigation_do_not_rewrite_preferences() {
        let mut widths = Widths::default();
        widths.set(Panel::Sessions, 301.0);
        widths.set(Panel::Media, 390.0);
        let wide = widths.resolve(1600.0, true, true, false);
        let focused = widths.resolve(600.0, true, true, true);
        assert_eq!(focused.compact, None);
        assert_eq!(focused.sessions, None);
        assert_eq!(focused.media, None);
        assert_eq!(widths.resolve(600.0, true, false, false).compact, Some(Panel::Media));
        assert_eq!(widths.resolve(1600.0, true, true, false), wide);
    }

    #[test]
    fn mouse_and_keyboard_use_opposite_directions_for_the_right_splitter() {
        assert_eq!(Panel::Sessions.width_delta(16.0), 16.0);
        assert_eq!(Panel::Media.width_delta(16.0), -16.0);
    }
}
