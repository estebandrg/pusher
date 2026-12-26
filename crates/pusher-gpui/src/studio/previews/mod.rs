//! Pictures for media files, shared by the library panel and Flow. Images are
//! drawn from their file, videos from a frame cached by ffmpeg, sounds by an icon.

use super::*;
use gpui::{ObjectFit, StyledImage, img};
use std::path::{Path, PathBuf};

#[derive(Clone, PartialEq)]
pub(crate) enum Thumb {
    Ready(PathBuf),
    Failed(String),
}

impl PusherApp {
    pub(crate) fn media_visible(&self) -> bool {
        self.media.open
    }

    /// Make a frame for every video that has none, one at a time, off the UI thread.
    pub(crate) fn studio_make_thumbs(&mut self, cx: &mut Context<Self>) {
        if self.studio.thumbing {
            return;
        }
        let candidates: Vec<_> = if self.media.open || (self.page == Page::Studio && self.studio.form_open) {
            self.media.entries().iter().collect()
        } else {
            // What is on screen without the library: recent videos and, in Flow,
            // the files that templates and drafts refer to.
            let used: std::collections::HashSet<_> = self.studio.templates.iter()
                .flat_map(|t| t.media.iter())
                .chain(self.studio.variants.iter().flat_map(|v| v.media.iter()))
                .map(Path::new)
                .collect();
            self.media.entries().iter()
                .filter(|p| self.page == Page::Studio && used.contains(p.as_path()))
                .chain(self.recent.iter().map(|(path, _)| path))
                .collect()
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
                    if app.media_visible() || app.page == Page::Studio {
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
                    .into_any_element(),
                Some(Thumb::Failed(_)) => placeholder("No preview"),
                None => placeholder("Preparing preview…"),
            },
            "music" => placeholder("Sound"),
            _ => placeholder("File"),
        }
    }
}
