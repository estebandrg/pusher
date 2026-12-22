//! Embedded SVG assets (Lucide-style icons and effect sprites) served to gpui.

use anyhow::Result;
use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

const FILES: &[(&str, &[u8])] = &[
    ("brand/claude.svg", include_bytes!("../assets/brand/claude.svg")),
    ("brand/opencode.svg", include_bytes!("../assets/brand/opencode.svg")),
    ("brand/fish.svg", include_bytes!("../assets/brand/fish.svg")),
    ("brand/codex.svg", include_bytes!("../assets/brand/codex.svg")),
    ("studio/flourish.svg", include_bytes!("../assets/studio/flourish.svg")),
    ("studio/film.svg", include_bytes!("../assets/studio/film.svg")),
    ("brand/tiktok.svg", include_bytes!("../assets/brand/tiktok.svg")),
    ("brand/youtube.svg", include_bytes!("../assets/brand/youtube.svg")),
    ("brand/instagram.svg", include_bytes!("../assets/brand/instagram.svg")),
    ("brand/orbit.svg", include_bytes!("../assets/brand/orbit.svg")),
    ("brand/heart.svg", include_bytes!("../assets/brand/heart.svg")),
    ("brand/share.svg", include_bytes!("../assets/brand/share.svg")),
    ("brand/stage-shadow.svg", include_bytes!("../assets/brand/stage-shadow.svg")),
    ("brand/stage-grain.svg", include_bytes!("../assets/brand/stage-grain.svg")),
    ("brand/stage-ribbon.svg", include_bytes!("../assets/brand/stage-ribbon.svg")),
    ("brand/stage-ink.svg", include_bytes!("../assets/brand/stage-ink.svg")),
    ("brand/paperclip.svg", include_bytes!("../assets/brand/paperclip.svg")),
    ("icons/activity.svg", include_bytes!("../assets/icons/activity.svg")),
    ("icons/trash.svg", include_bytes!("../assets/icons/trash.svg")),
    ("icons/at-sign.svg", include_bytes!("../assets/icons/at-sign.svg")),
    ("icons/arrow-up.svg", include_bytes!("../assets/icons/arrow-up.svg")),
    ("icons/arrow-up-right.svg", include_bytes!("../assets/icons/arrow-up-right.svg")),
    ("icons/bot.svg", include_bytes!("../assets/icons/bot.svg")),
    ("icons/calendar.svg", include_bytes!("../assets/icons/calendar.svg")),
    ("icons/check.svg", include_bytes!("../assets/icons/check.svg")),
    ("icons/circle-check.svg", include_bytes!("../assets/icons/circle-check.svg")),
    ("icons/circle-x.svg", include_bytes!("../assets/icons/circle-x.svg")),
    ("icons/clapperboard.svg", include_bytes!("../assets/icons/clapperboard.svg")),
    ("icons/clock.svg", include_bytes!("../assets/icons/clock.svg")),
    ("icons/copy.svg", include_bytes!("../assets/icons/copy.svg")),
    ("icons/cpu.svg", include_bytes!("../assets/icons/cpu.svg")),
    ("icons/eye.svg", include_bytes!("../assets/icons/eye.svg")),
    ("icons/file-text.svg", include_bytes!("../assets/icons/file-text.svg")),
    ("icons/folder.svg", include_bytes!("../assets/icons/folder.svg")),
    ("icons/git-branch.svg", include_bytes!("../assets/icons/git-branch.svg")),
    ("icons/hard-drive.svg", include_bytes!("../assets/icons/hard-drive.svg")),
    ("icons/image.svg", include_bytes!("../assets/icons/image.svg")),
    ("icons/inbox.svg", include_bytes!("../assets/icons/inbox.svg")),
    ("icons/layers.svg", include_bytes!("../assets/icons/layers.svg")),
    ("icons/layout-template.svg", include_bytes!("../assets/icons/layout-template.svg")),
    ("icons/lightbulb.svg", include_bytes!("../assets/icons/lightbulb.svg")),
    ("icons/link.svg", include_bytes!("../assets/icons/link.svg")),
    ("icons/loader-circle.svg", include_bytes!("../assets/icons/loader-circle.svg")),
    ("icons/message-square.svg", include_bytes!("../assets/icons/message-square.svg")),
    ("icons/music.svg", include_bytes!("../assets/icons/music.svg")),
    ("icons/pen-line.svg", include_bytes!("../assets/icons/pen-line.svg")),
    ("icons/pencil.svg", include_bytes!("../assets/icons/pencil.svg")),
    ("icons/play.svg", include_bytes!("../assets/icons/play.svg")),
    ("icons/plug.svg", include_bytes!("../assets/icons/plug.svg")),
    ("icons/plus.svg", include_bytes!("../assets/icons/plus.svg")),
    ("icons/refresh-cw.svg", include_bytes!("../assets/icons/refresh-cw.svg")),
    ("icons/send.svg", include_bytes!("../assets/icons/send.svg")),
    ("icons/sparkles.svg", include_bytes!("../assets/icons/sparkles.svg")),
    ("icons/trending-up.svg", include_bytes!("../assets/icons/trending-up.svg")),
    ("icons/triangle-alert.svg", include_bytes!("../assets/icons/triangle-alert.svg")),
    ("icons/upload.svg", include_bytes!("../assets/icons/upload.svg")),
    ("icons/x.svg", include_bytes!("../assets/icons/x.svg")),
    ("icons/flow.svg", include_bytes!("../assets/icons/flow.svg")),
    ("icons/decisions.svg", include_bytes!("../assets/icons/decisions.svg")),
    ("icons/chevron-left.svg", include_bytes!("../assets/icons/chevron-left.svg")),
    ("icons/pusher-mark.svg", include_bytes!("../assets/icons/pusher-mark.svg")),
    ("icons/users.svg", include_bytes!("../assets/icons/users.svg")),
    ("icons/video.svg", include_bytes!("../assets/icons/video.svg")),
    ("icons/wand-sparkles.svg", include_bytes!("../assets/icons/wand-sparkles.svg")),
    ("icons/bell.svg", include_bytes!("../assets/icons/bell.svg")),
    ("icons/chevron-down.svg", include_bytes!("../assets/icons/chevron-down.svg")),
    ("icons/chevron-right.svg", include_bytes!("../assets/icons/chevron-right.svg")),
    ("icons/file.svg", include_bytes!("../assets/icons/file.svg")),
    ("icons/folder-open.svg", include_bytes!("../assets/icons/folder-open.svg")),
    ("icons/message-square-plus.svg", include_bytes!("../assets/icons/message-square-plus.svg")),
    ("icons/search.svg", include_bytes!("../assets/icons/search.svg")),
    ("icons/settings.svg", include_bytes!("../assets/icons/settings.svg")),
    ("agent/calendar-check.svg", include_bytes!("../assets/agent/calendar-check.svg")),
    ("agent/user-plus.svg", include_bytes!("../assets/agent/user-plus.svg")),
    ("agent/shapes.svg", include_bytes!("../assets/agent/shapes.svg")),
    ("agent/external-link.svg", include_bytes!("../assets/agent/external-link.svg")),
    ("agent/circle-play.svg", include_bytes!("../assets/agent/circle-play.svg")),
    ("agent/wrench.svg", include_bytes!("../assets/agent/wrench.svg")),
    ("agent/radio.svg", include_bytes!("../assets/agent/radio.svg")),
    ("fx/dot.svg", include_bytes!("../assets/fx/dot.svg")),
    ("fx/glow.svg", include_bytes!("../assets/fx/glow.svg")),
    ("fx/petal.svg", include_bytes!("../assets/fx/petal.svg")),
    ("fx/petal-shine.svg", include_bytes!("../assets/fx/petal-shine.svg")),
    ("fx/ring.svg", include_bytes!("../assets/fx/ring.svg")),
    ("fx/shimmer.svg", include_bytes!("../assets/fx/shimmer.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        crate::frame_log::asset_loaded(path);
        Ok(FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_file_is_a_stroke_or_fill_svg() {
        for (name, bytes) in FILES {
            let text = std::str::from_utf8(bytes).expect("utf8");
            assert!(text.contains("<svg"), "{name} is not an svg");
            if name.starts_with("icons/") {
                assert!(text.contains(r#"viewBox="0 0 24 24""#), "{name} viewBox");
                assert!(text.contains(r#"stroke="currentColor""#), "{name} stroke");
                assert!(text.contains(r#"stroke-width="1.75""#), "{name} width");
            }
        }
    }

    #[test]
    fn load_finds_known_and_ignores_unknown() {
        assert!(Assets.load("icons/at-sign.svg").unwrap().is_some());
        assert!(Assets.load("icons/copy.svg").unwrap().is_some());
        for name in ["claude", "opencode", "codex", "fish"] {
            assert!(Assets.load(&format!("brand/{name}.svg")).unwrap().is_some(), "{name}");
        }
        assert!(Assets.load("icons/git-branch.svg").unwrap().is_some());
        for art in ["flourish", "film"] {
            assert!(Assets.load(&format!("studio/{art}.svg")).unwrap().is_some(), "{art}");
        }
        for mark in ["tiktok", "youtube", "instagram", "orbit", "heart", "share"] {
            assert!(Assets.load(&format!("brand/{mark}.svg")).unwrap().is_some(), "{mark}");
        }
        assert!(Assets.load("icons/sparkles.svg").unwrap().is_some());
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
        assert!(Assets.list("icons/").unwrap().len() >= 25);
    }
}
