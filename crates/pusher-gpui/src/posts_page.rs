//! The Posts page: the videos that were created (ready or published) and the
//! ones whose publishing failed, from the daemon's `slots.overview`, each with
//! a frame of the video, its account, time, state and what happened on TikTok.

use crate::calendar_page::tone_hue;
use crate::decisions::button;
use crate::flow_model::fmt_local;
use crate::overview_model::{self as om, Kind, OvSlot};
use crate::studio::{Tone, note, pill};
use crate::tokens::{self, hex_a, muted};
use crate::{Frame, Page, PusherApp, ui};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, ObjectFit, SharedString, StyledImage, div,
    img, prelude::*, px, rgb,
};
use std::path::PathBuf;

const THUMB_W: f32 = 64.0;
const THUMB_H: f32 = 112.0;

#[derive(Clone, PartialEq)]
pub(crate) enum Thumb {
    Ready(PathBuf),
    Failed(String),
}

impl PusherApp {
    /// A frame for every post video that has none, one at a time, off the UI thread.
    pub(crate) fn overview_make_thumbs(&mut self, cx: &mut Context<Self>) {
        let o = &self.overview;
        if o.thumbing {
            return;
        }
        let todo: Vec<String> = om::posts(&o.slots)
            .into_iter()
            .filter(|s| {
                s.output_exists && !s.output.is_empty() && !o.thumbs.contains_key(&s.output)
            })
            .map(|s| s.output.clone())
            .collect();
        if todo.is_empty() {
            return;
        }
        self.overview.thumbing = true;
        let dir = self.client.local_dir().join("thumbs");
        cx.spawn(async move |this, cx| {
            for output in todo {
                let (d, src) = (dir.clone(), PathBuf::from(&output));
                let made = cx
                    .background_executor()
                    .spawn(async move { crate::thumbs::ensure(&d, &src) })
                    .await;
                let ok = this.update(cx, |app, cx| {
                    app.overview.thumbs.insert(
                        output,
                        match made {
                            Ok(t) => Thumb::Ready(t),
                            Err(e) => Thumb::Failed(e),
                        },
                    );
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |app, _| app.overview.thumbing = false);
        })
        .detach();
    }

    fn post_picture(&self, s: &OvSlot) -> AnyElement {
        let placeholder = |text: &str| -> AnyElement {
            div()
                .flex()
                .flex_col()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .child(ui::icon("video", 18.0, muted(0.5)))
                .child(
                    div()
                        .text_size(px(9.5))
                        .text_center()
                        .text_color(muted(0.55))
                        .child(text.to_owned()),
                )
                .into_any_element()
        };
        if !s.output_exists || s.output.is_empty() {
            return placeholder("No file");
        }
        match self.overview.thumbs.get(&s.output) {
            Some(Thumb::Ready(p)) => img(p.clone())
                .w_full()
                .h_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            Some(Thumb::Failed(_)) => placeholder("No preview"),
            None => placeholder("Preparing…"),
        }
    }

    fn post_card(&self, s: &OvSlot, cx: &mut Context<Self>) -> Div {
        let zone = jiff::tz::TimeZone::system();
        let (label, _, state_hue) = om::state_label(&s.state);
        let hue = om::account_hue(&s.account);
        let kind = om::kind(&s.state);
        let id = s.id;
        let failed = s.publish.as_ref().filter(|p| p.status == "failed");
        let mut info = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(om::display_title(s)),
                    )
                    .child(pill(label, state_hue))
                    .children(failed.map(|_| pill("Publish failed", tokens::ACCENT_STRONG))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(muted(0.6))
                    .child(div().text_color(rgb(hue)).child(s.account.clone()))
                    .child("·")
                    .child(fmt_local(s.at, &zone)),
            );
        let publish_line = match (&s.publish, kind) {
            (Some(p), _) => Some((
                om::publish_words(p),
                if p.status == "failed" {
                    Tone::Bad
                } else if p.status == "complete" {
                    Tone::Good
                } else {
                    Tone::Info
                },
            )),
            (None, Kind::Ready) => Some((
                "Ready to publish. It has not been posted yet.".to_owned(),
                Tone::Info,
            )),
            (None, Kind::Published) => Some(("Marked as published.".to_owned(), Tone::Good)),
            _ => None,
        };
        if let Some((text, tone)) = publish_line {
            info = info.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(tone_hue(tone)))
                    .child(text),
            );
        }
        if let Some(a) = &s.auto_publish {
            info = info.child(
                div()
                    .text_size(px(11.5))
                    .text_color(muted(0.55))
                    .child(om::auto_words(a)),
            );
        }
        if let Some(r) = &s.reason {
            info = info.child(
                div()
                    .text_size(px(11.5))
                    .text_color(muted(0.55))
                    .child(r.clone()),
            );
        }
        let go = s.variant_id.map(|_| {
            button(
                SharedString::from(format!("post-flow-{id}")),
                "Open in Flow",
                false,
            )
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.go(Page::Studio, cx)))
        });
        ui::glass_card()
            .flex()
            .items_start()
            .gap(px(12.0))
            .p(px(10.0))
            .child(
                div()
                    .flex_none()
                    .w(px(THUMB_W))
                    .h(px(THUMB_H))
                    .rounded_md()
                    .overflow_hidden()
                    .bg(rgb(tokens::FIELD))
                    .border_1()
                    .border_color(hex_a(tokens::TEXT, 0x1a))
                    .child(self.post_picture(s)),
            )
            .child(info)
            .children(go)
    }

    pub(crate) fn posts_view(&self, f: &Frame, cx: &mut Context<Self>) -> AnyElement {
        let o = &self.overview;
        let posts = om::posts(&o.slots);
        let header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(ui::icon("clapperboard", 20.0, rgb(tokens::ACCENT)))
            .child(
                div()
                    .flex_none()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Posts"),
            )
            .children(
                o.loaded
                    .then(|| pill(&format!("{}", posts.len()), tokens::LILAC)),
            )
            .child(div().flex_1())
            .child(
                button("posts-refresh", "Refresh", false)
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.overview_reload(cx))),
            );
        let body = self.overview_gate("Posts", cx).unwrap_or_else(|| {
            let cards: Vec<_> = posts.iter().map(|s| self.post_card(s, cx)).collect();
            div()
                .id("posts-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(8.0))
                .overflow_y_scroll()
                .child(self.render_queue_card(f, cx))
                .children(cards.is_empty().then(|| ui::empty_state("clapperboard", "No videos yet", "Once a planned slot has been created it shows up here, with what happened when it was published.")))
                .children(cards)
                .into_any_element()
        });
        div()
            .id("posts-page")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(px(12.0))
            .gap(px(8.0))
            .child(header)
            .children(
                o.message
                    .clone()
                    .map(|(t, m)| div().flex_none().child(note(t, &m))),
            )
            .child(body)
            .into_any_element()
    }

    /// The sample render the daemon can run: the real job, as before, in one compact row.
    fn render_queue_card(&self, f: &Frame, cx: &mut Context<Self>) -> Div {
        let busy = self.job_busy;
        let (status_text, state): (String, &str) = match &self.job {
            Some(j) => (j.detail.to_string(), j.state.as_ref()),
            None => (
                "Renders spike/sample with HyperFrames at 1080×1920.".to_string(),
                "idle",
            ),
        };
        let live = matches!(state, "rendering" | "queued" | "sending");
        let bar = self.job_bar.value(f.now);
        ui::glass_card()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .p(px(10.0))
            .child(ui::icon("activity", 14.0, muted(0.6)))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(match self.job.as_ref().and_then(|j| j.id) {
                        Some(id) => format!("Sample render · job #{id}"),
                        None => "Sample render".to_string(),
                    }),
            )
            .children((state != "idle").then(|| ui::status_chip(state)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.0))
                    .text_color(muted(0.6))
                    .child(status_text),
            )
            .children(
                (self.job.is_some() && state != "failed")
                    .then(|| ui::progress_bar(140.0, bar, live)),
            )
            .child(
                button(
                    "render-sample",
                    if busy { "Working…" } else { "Render sample" },
                    true,
                )
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.queue_render(cx))),
            )
    }
}
