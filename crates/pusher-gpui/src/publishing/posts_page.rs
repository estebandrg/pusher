//! The Posts page: the videos that were created (ready or published) and the
//! ones whose publishing failed, from the daemon's `slots.overview`, each with
//! a frame of the video, its account, time, state and what happened on TikTok.

use crate::calendar_page::tone_hue;
use crate::decisions::{button, icon_action};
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

    pub(super) fn post_picture(&self, s: &OvSlot) -> AnyElement {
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

    fn post_card(&self, s: &OvSlot, narrow:bool, cx: &mut Context<Self>) -> Div {
        let density = self.settings.density(crate::Area::Posts);
        let thumb = if narrow { 48. } else { density.pick(46.,64.,98.) };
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
            icon_action(SharedString::from(format!("post-flow-{id}")), "flow", "Open in Flow")
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.go(Page::Studio, cx)))
        });
        ui::glass_card()
            .flex()
            .items_start()
            .flex_none().gap(px(if narrow {6.} else {density.pick(8.,14.,20.)}))
            .p(px(if narrow {8.} else {density.pick(8.,14.,20.)}))
            .children((density != crate::Density::Compact).then(||
                div()
                    .flex_none()
                    .w(px(thumb))
                    .h(px(thumb * 16. / 9.))
                    .rounded(px(10.0))
                    .overflow_hidden()
                    .bg(rgb(tokens::FIELD))
                    .border_1()
                    .border_color(hex_a(tokens::ACCENT, 0x44))
                    .child(self.post_picture(s))
            ))
            .child(info.child(crate::metrics::numbers(&s.metrics))
                .child(self.metrics_link(id, cx)))
            .children(go)
    }

    pub(crate) fn posts_view(&self, f: &Frame, width:f32, cx: &mut Context<Self>) -> AnyElement {
        let o = &self.overview;
        let posts = om::posts(&o.slots);
        let header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(ui::page_title("clapperboard", "Posts"))
            .children(
                o.loaded
                    .then(|| pill(&format!("{}", posts.len()), tokens::LILAC)),
            )
            .child(div().flex_1())
            .child(
                icon_action("posts-refresh", "refresh-cw", "Refresh posts")
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.overview_reload(cx))),
            );
        let body = self.overview_gate("Posts", cx).unwrap_or_else(|| {
            let cards: Vec<_> = posts.iter().map(|s| self.post_card(s, width<480., cx)).collect();
            div()
                .id("posts-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(self.settings.density(crate::Area::Posts).gap()))
                .overflow_y_scroll()
                .children(self.render_queue_card(f))
                .children(cards.is_empty().then(|| {
                    let (title, hint) = om::posts_empty(&o.slots);
                    ui::empty_state("clapperboard", title, &hint)
                        .child(div().flex().items_center().gap_2()
                            .child(button("posts-to-flow", "Open Flow", true)
                                .child(ui::icon("flow", 15., rgb(tokens::BG)))
                                .on_click(cx.listener(|app, _, _, cx| app.go(Page::Studio, cx))))
                            .child(button("posts-to-chat", "Ask in chat", false)
                                .child(ui::icon("message-square", 15., rgb(tokens::ACCENT)))
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.go(Page::Chat, cx);
                                    window.focus(&app.input_focus, cx);
                                }))))
                }))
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

    /// Progress of the render the owner started from the media drawer. It only
    /// shows while there is such a job; renders of slots, variants and the
    /// agent are shown on their own cards.
    fn render_queue_card(&self, f: &Frame) -> Option<Div> {
        let j = self.job.as_ref()?;
        let state = j.state.as_ref();
        let live = matches!(state, "rendering" | "queued" | "sending");
        let bar = self.job_bar.value(f.now);
        Some(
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
                        .child(match j.id {
                            Some(id) => format!("Render · job #{id}"),
                            None => "Render".to_string(),
                        }),
                )
                .child(ui::status_chip(state))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(muted(0.6))
                        .child(j.detail.to_string()),
                )
                .children((state != "failed").then(|| ui::progress_bar(140.0, bar, live))),
        )
    }
}
