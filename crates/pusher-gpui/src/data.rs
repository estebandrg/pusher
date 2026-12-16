//! Mock data (replaced by pusherd state in later milestones).

use crate::tokens;

pub struct Account {
    pub handle: &'static str,
    pub platform: &'static str,
    pub followers: u64,
    pub views: u64,
    pub delta: u64,
    pub color: u32,
    pub token_ok: bool,
    pub note: &'static str,
    pub trend: &'static [f32],
}

pub const ACCOUNTS: [Account; 3] = [
    Account {
        handle: "@cuenta1",
        platform: "TikTok",
        followers: 12_480,
        views: 318_900,
        delta: 128,
        color: tokens::ACCENT,
        token_ok: true,
        note: "token ok · counts from the last sync",
        trend: &[4.0, 5.0, 4.5, 6.0, 7.5, 7.0, 9.0, 8.5, 10.5, 12.0, 11.5, 14.0],
    },
    Account {
        handle: "@cuenta2",
        platform: "TikTok",
        followers: 3_210,
        views: 47_600,
        delta: 47,
        color: tokens::LILAC,
        token_ok: true,
        note: "token ok · counts from the last sync",
        trend: &[3.0, 3.2, 3.1, 4.0, 3.8, 4.6, 5.5, 5.1, 6.0, 6.2, 7.4, 7.0],
    },
    Account {
        handle: "@clips.rosas",
        platform: "TikTok",
        followers: 842,
        views: 9_300,
        delta: 12,
        color: tokens::PEACH,
        token_ok: false,
        note: "token expiring soon · re-link before publishing",
        trend: &[2.0, 2.4, 2.1, 2.2, 2.9, 2.6, 3.3, 3.1, 3.0, 3.8, 3.6, 4.1],
    },
];

pub fn account_color(handle: &str) -> u32 {
    ACCOUNTS
        .iter()
        .find(|a| a.handle == handle)
        .map_or(tokens::ACCENT, |a| a.color)
}

pub struct Slot {
    pub time: &'static str,
    pub title: &'static str,
    pub account: &'static str,
    pub state: &'static str,
}

/// (name, date, is today)
pub const DAYS: [(&str, u32, bool); 7] = [
    ("Mon", 14, false),
    ("Tue", 15, true),
    ("Wed", 16, false),
    ("Thu", 17, false),
    ("Fri", 18, false),
    ("Sat", 19, false),
    ("Sun", 20, false),
];

/// Mock "now" on the today column, as HH:MM.
pub const NOW: &str = "14:20";

pub fn slots_for(day: usize) -> &'static [Slot] {
    match day {
        0 => &[Slot { time: "18:00", title: "3 variations · sample", account: "@cuenta1", state: "published" }],
        1 => &[
            Slot { time: "09:00", title: "Morning hook · clip A", account: "@cuenta1", state: "published" },
            Slot { time: "18:00", title: "3 variations · sample", account: "@cuenta2", state: "scheduled" },
        ],
        2 => &[Slot { time: "12:30", title: "Tutorial cut", account: "@cuenta2", state: "scheduled" }],
        3 => &[Slot { time: "10:00", title: "Behind the petals", account: "@clips.rosas", state: "scheduled" }],
        4 => &[
            Slot { time: "19:00", title: "Weekly recap", account: "@cuenta1", state: "draft" },
            Slot { time: "13:00", title: "Hook remix v2", account: "@clips.rosas", state: "draft" },
        ],
        5 => &[Slot { time: "16:30", title: "Weekend mix", account: "@cuenta2", state: "draft" }],
        _ => &[],
    }
}

pub struct Post {
    pub title: &'static str,
    pub meta: &'static str,
    pub state: &'static str,
    pub when: &'static str,
    pub duration: &'static str,
    pub hues: (u32, u32),
}

pub const POSTS: [Post; 5] = [
    Post { title: "Sample clip · variation 1", meta: "1080×1920 · looks", state: "ready", when: "today 09:04", duration: "0:06", hues: (0xf4a1b5, 0x8a3a66) },
    Post { title: "Sample clip · variation 2", meta: "1080×1920 · looks", state: "ready", when: "today 09:11", duration: "0:06", hues: (0xc4a3f5, 0x5a3a8a) },
    Post { title: "Hook remix v2", meta: "1080×1920 · looks", state: "rendering", when: "started 2m ago", duration: "0:06", hues: (0xffbf9b, 0xa94a5c) },
    Post { title: "Weekly recap", meta: "1080×1920 · draft project", state: "queued", when: "waiting", duration: "0:12", hues: (0x9ec9ff, 0x3a4a8a) },
    Post { title: "Old intro test", meta: "1080×1920 · looks", state: "failed", when: "yesterday", duration: "0:06", hues: (0x8a6a7a, 0x3a2433) },
];

pub struct ModelRole {
    pub role: &'static str,
    pub name: &'static str,
    pub status: &'static str,
    pub detail: &'static str,
    pub icon: &'static str,
}

pub const ROLES: [ModelRole; 4] = [
    ModelRole { role: "Planner", name: "not configured", status: "pending", detail: "Turns chat requests into scheduled slots", icon: "bot" },
    ModelRole { role: "Copywriter", name: "not configured", status: "pending", detail: "Writes hooks, captions and hashtags", icon: "pen-line" },
    ModelRole { role: "Renderer", name: "HyperFrames 0.10.46", status: "ready", detail: "1080×1920 · looks quality", icon: "cpu" },
    ModelRole { role: "Publisher", name: "TikTok Content Posting API", status: "draft only", detail: "Public posting requires an app audit", icon: "send" },
];

pub struct Medium {
    pub name: &'static str,
    pub kind: &'static str,
    pub meta: &'static str,
}

pub const MEDIA: [Medium; 6] = [
    Medium { name: "sample clip", kind: "video", meta: "spike/sample · 6.0s · 1080×1920" },
    Medium { name: "rose gradient", kind: "image", meta: "assets · 1080×1920" },
    Medium { name: "hook overlay", kind: "template", meta: "HyperFrames HTML composition" },
    Medium { name: "voice 01", kind: "audio", meta: "not uploaded yet" },
    Medium { name: "caption pack", kind: "text", meta: "12 hooks · 8 CTAs" },
    Medium { name: "brand frame", kind: "image", meta: "logo + end card" },
];

pub fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "video" => "video",
        "image" => "image",
        "audio" => "music",
        "text" => "file-text",
        _ => "layout-template",
    }
}

/// (icon, hue) for a post/slot/role state.
pub fn state_style(state: &str) -> (&'static str, u32) {
    match state {
        "ready" | "published" => ("circle-check", tokens::MINT),
        "rendering" => ("loader-circle", tokens::ACCENT),
        "queued" => ("clock", tokens::LILAC),
        "scheduled" => ("calendar", tokens::SKY_BLUE),
        "failed" => ("circle-x", tokens::ACCENT_STRONG),
        "draft" | "draft only" => ("pencil", tokens::PEACH),
        "sending" => ("send", tokens::ACCENT),
        _ => ("clock", 0xb59aa8),
    }
}

pub const SUGGESTIONS: [(&str, &str); 4] = [
    ("calendar", "Plan 3 variations for tomorrow 18:00"),
    ("clapperboard", "Render the sample clip"),
    ("trending-up", "How did @cuenta1 do this week?"),
    ("wand-sparkles", "Write a hook for the sample clip"),
];

pub fn file_icon(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "mp4" | "mov" | "webm" => "video",
        "png" | "jpg" | "jpeg" | "svg" => "image",
        "mp3" | "wav" => "music",
        "html" | "json" | "md" | "toml" | "lock" | "txt" | "rs" => "file-text",
        _ => "file",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_icons_follow_the_extension() {
        assert_eq!(file_icon("clip.mp4"), "video");
        assert_eq!(file_icon("a.PNG"), "file");
        assert_eq!(file_icon("logo.png"), "image");
        assert_eq!(file_icon("Cargo.toml"), "file-text");
        assert_eq!(file_icon("README"), "file");
    }
}
