//! The Media tab: a grid of previews. Images are drawn from their file, videos
//! from a frame cached by ffmpeg, sounds by an icon. Selecting one opens a
//! larger preview. Playback is not built; the preview says so.

use super::*;
use gpui::{ObjectFit, StyledImage, img};
use std::path::{Path, PathBuf};

/// Tiles drawn at first; the rest wait behind "Show more" so a big library stays light.
pub(crate) const MEDIA_PAGE: usize = 60;

#[derive(Clone, PartialEq)]
pub(crate) enum Thumb {
    Ready(PathBuf),
    Failed(String),
}

fn kind_name(icon: &str) -> &'static str {
    match icon {
        "image" => "Image",
        "video" => "Video",
        "music" => "Sound",
        _ => "File",
    }
}

impl PusherApp {
    /// Make a frame for every video that has none, one at a time, off the UI thread.
    pub(crate) fn studio_make_thumbs(&mut self, cx: &mut Context<Self>) {
        if self.studio.thumbing {
            return;
        }
        let library_visible = self.media.open || (self.page == Page::Studio && self.studio.tab == Tab::Media);
        let candidates: Vec<_> = if library_visible {
            self.media.entries().iter().collect()
        } else if self.page == Page::Studio && self.studio.tab == Tab::Templates {
            let covers: std::collections::HashSet<_> = self.studio.templates.iter()
                .flat_map(|t| t.media.iter().map(Path::new))
                .collect();
            self.media.entries().iter().filter(|p| covers.contains(p.as_path())).collect()
        } else {
            self.recent.iter().map(|(path, _)| path).collect()
        };
        let todo: Vec<PathBuf> = candidates.into_iter()
            .filter(|p| matches!(crate::drawer::kind_of(p).0, "video" | "image") && !self.studio.thumbs.contains_key(*p))
            .cloned().collect();
        if todo.is_empty() {
            return;
        }
        self.studio.thumbing = true;
        let dir = self.client.local_dir().join("thumbs");
        cx.spawn(async move |this, cx| {
            for p in todo {
                let (d, src) = (dir.clone(), p.clone());
                let made = cx.background_executor().spawn(async move { crate::thumbs::ensure(&d, &src) }).await;
                let ok = this.update(cx, |app, cx| {
                    app.studio.thumbs.insert(p, match made { Ok(t) => Thumb::Ready(t), Err(e) => Thumb::Failed(e) });
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |app, cx| {
                app.studio.thumbing = false;
                // Imports can complete while the previous batch is still rendering.
                app.studio_make_thumbs(cx);
            });
        })
        .detach();
    }

    pub(crate) fn start_thumb_tick(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if this.update(cx, |app, cx| {
                    if app.media.open || (app.page == Page::Studio && app.studio.tab == Tab::Media) {
                        app.studio_make_thumbs(cx);
                    }
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The picture for a media file at a given size, or why there is none.
    pub(crate) fn media_picture(&self, p: &Path, fit: ObjectFit, big: bool) -> AnyElement {
        let (icon, hue) = crate::drawer::kind_of(p);
        let placeholder = |text: &str| -> AnyElement {
            div().flex().flex_col().size_full().items_center().justify_center().gap(px(4.0))
                .child(ui::icon(icon, if big { 40.0 } else { 26.0 }, rgb(hue)))
                .child(div().text_size(px(11.0)).text_color(muted(0.55)).child(text.to_owned()))
                .into_any_element()
        };
        match icon {
            "image" => {
                // Small pictures come from a cached 480 px copy; only the large
                // preview (one image at a time) decodes the original.
                let source = match (big, self.studio.thumbs.get(p)) {
                    (true, _) | (false, Some(Thumb::Failed(_))) => Some(p.to_path_buf()),
                    (false, Some(Thumb::Ready(t))) => Some(t.clone()),
                    (false, None) => None,
                };
                match source {
                    Some(source) => img(source).w_full().h_full().object_fit(fit)
                        .with_fallback(move || div().flex().size_full().items_center().justify_center().text_size(px(11.0)).text_color(muted(0.55)).child("Preview unavailable").into_any_element())
                        .into_any_element(),
                    None => placeholder("Preparing preview…"),
                }
            }
            "video" => match self.studio.thumbs.get(p) {
                Some(Thumb::Ready(t)) => div().relative().size_full()
                    .child(img(t.clone()).w_full().h_full().object_fit(fit))
                    .child(div().absolute().right(px(6.0)).bottom(px(6.0)).size(px(22.0)).flex().items_center().justify_center().rounded_full().bg(hex_a(tokens::BG, 0xb0)).child(ui::icon("play", 12.0, rgb(tokens::TEXT))))
                    .into_any_element(),
                Some(Thumb::Failed(_)) => placeholder("No preview"),
                None => placeholder("Preparing preview…"),
            },
            "music" => placeholder("Sound"),
            _ => placeholder("File"),
        }
    }

    pub(crate) fn studio_media(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let density = self.settings.density(crate::Area::Library);
        let entries = self.media.entries().iter()
            .filter(|p| s.asset_kind.is_none_or(|kind| crate::drawer::kind_of(p).0 == kind));
        let total = entries.clone().count();
        let shown = s.media_shown.max(MEDIA_PAGE).min(total);
        let tiles: Vec<_> = entries.take(shown).map(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let on = s.media_selected.as_ref() == Some(p);
            let pick = p.clone();
            ui::glass_card().id(SharedString::from(format!("tile-{}", p.display())))
                .flex().flex_col().gap_2().w(px(density.pick(120.,150.,206.))).max_w_full().flex_none().cursor_pointer()
                .p(px(5.0)).border_color(if on { rgb(tokens::ACCENT) } else { hex_a(tokens::TEXT, 0x20) })
                .hover(|st| st.border_color(hex_a(tokens::ACCENT, 0x90)))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio.media_selected = if app.studio.media_selected.as_ref() == Some(&pick) { None } else { Some(pick.clone()) };
                    cx.notify();
                }))
                .child(div().w_full().h(px(density.pick(74.,100.,145.))).rounded(px(10.0)).overflow_hidden().bg(rgb(tokens::FIELD)).border_1().border_color(if on { rgb(tokens::ACCENT) } else { hex_a(tokens::TEXT, 0x1c) })
                    .child(self.media_picture(p, ObjectFit::Cover, false)))
                 .child(div().flex().items_center().gap_1().px_1().pb_1()
                    .child(ui::icon(crate::drawer::kind_of(p).0, 14.0, rgb(crate::drawer::kind_of(p).1)))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.0))
                        .text_color(if on { rgb(tokens::ACCENT) } else { muted(0.85) }).child(name)))
        }).collect();

        let big = s.media_selected.as_ref().filter(|p| self.media.entries().contains(*p)).map(|p| {
            let size = std::fs::metadata(p).map(|m| crate::thumbs::human_size(m.len())).unwrap_or_default();
            let (icon, _) = crate::drawer::kind_of(p);
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui::glass_card().flex().flex_col().flex_none().gap(px(8.0)).p(px(12.0))
                .child(div().h(px(density.pick(190.,300.,395.))).w_full().rounded_md().overflow_hidden().bg(rgb(tokens::FIELD)).child(self.media_picture(p, ObjectFit::Contain, true)))
                .child(div().flex().items_center().gap(px(8.0))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(pill(kind_name(icon), crate::drawer::kind_of(p).1))
                    .child(div().text_size(px(12.0)).text_color(muted(0.6)).child(size)))
                .children((icon != "image").then(|| div().text_size(px(11.5)).text_color(muted(0.55)).child(if icon == "video" { "The preview is one frame of the video. Playback is not built yet." } else { "Sounds have no picture to preview. Playback is not built yet." })))
        });

        ui::panel().id("media-pane").flex().flex_col().flex_1().min_h_0().gap(px(10.0)).p(px(12.0)).overflow_y_scroll()
            .child(div().flex().items_center().gap(px(8.0))
                .child(div().flex_1().text_size(px(13.)).text_color(muted(0.75)).child(format!("Library · {total} files")))
                .child(crate::decisions::icon_action("flow-open-library", "folder-open", "Open media library").on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                    if !app.media.open { app.toggle_media(cx); }
                }))))
            .children(big)
            .children(tiles.is_empty().then(|| ui::empty_state("folder-open","No matching files","Import media from the library or choose another filter.")))
            .child(div().flex().flex_wrap().gap(px(10.0)).children(tiles))
            .children((shown < total).then(|| button("flow-media-more", "Show more", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                app.studio.media_shown = app.studio.media_shown.max(MEDIA_PAGE) + MEDIA_PAGE;
                cx.notify();
            }))))
            .child(div().text_size(px(11.5)).text_color(muted(0.55)).children((total > MEDIA_PAGE).then(|| format!("Showing {shown} of {total}"))))
            .into_any_element()
    }
}
