//! Chat without bubbles: plain text at the composer's width, and the agent's
//! work shown as a compact activity row plus one live card per action.

use crate::agent_model::{self as am, Block, Mark, RenderStage, Step, StepStatus};
use crate::chat_agent::Clock;
use crate::tokens::{self, hex_a, muted, tint};
use crate::ui::{self, glow_shadow, shadow};
use crate::{Message, PusherApp};
use gpui::{
    AnyElement, Animation, AnimationExt as _, ClickEvent, Context, Div, FontWeight,
    HighlightStyle, Hsla, ObjectFit, SharedString, Stateful, StyledText, Svg, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, relative, rgb, svg,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const BAD: u32 = 0xff7a90;

/// The one width of the conversation: messages, cards and the composer all use it.
pub(crate) fn column(compact: bool) -> Div {
    div().w(relative(if compact { 0.94 } else { 0.83 })).max_w(px(780.0)).min_w_0()
}

fn calm(cx: &Context<PusherApp>) -> bool {
    ui::reduced_motion() || cx.reduce_motion() || std::env::var_os("PUSHER_REDUCED_MOTION").is_some_and(|v| v == "1")
}

/// 0..1..0 over one loop.
fn wave(d: f32) -> f32 {
    0.5 + 0.5 * (d * std::f32::consts::TAU).sin()
}

/// Run `f` with a looping 0..1..0 wave unless motion is reduced.
fn alive(el: Div, id: String, calm: bool, ms: u64, f: impl Fn(Div, f32) -> Div + 'static) -> AnyElement {
    if calm {
        return el.into_any_element();
    }
    el.with_animation(
        SharedString::from(id),
        Animation::new(Duration::from_millis(ms)).repeat().with_max_fps(30.0),
        move |e, d| f(e, wave(d)),
    )
    .into_any_element()
}

fn glyph(path: &str, size: f32, color: impl Into<Hsla>) -> Svg {
    svg().path(SharedString::from(path.to_owned())).size(px(size)).flex_none().text_color(color)
}

/// Icon and hue of a tool.
fn look(tool: &str) -> (&'static str, u32) {
    match tool {
        "think" => ("icons/sparkles.svg", tokens::ACCENT),
        "create_video" => ("icons/clapperboard.svg", tokens::ACCENT),
        "schedule" => ("agent/calendar-check.svg", tokens::SKY_BLUE),
        "unschedule" => ("icons/calendar.svg", tokens::SKY_BLUE),
        "generate_variants" => ("agent/shapes.svg", tokens::LILAC),
        "set_variant_status" => ("icons/pen-line.svg", tokens::LILAC),
        "create_template" => ("icons/layout-template.svg", tokens::MINT),
        "analyze_template" => ("icons/search.svg", tokens::MINT),
        "add_account" => ("agent/user-plus.svg", tokens::PEACH),
        "create_campaign" | "pause_campaign" | "resume_campaign" => ("icons/refresh-cw.svg", tokens::PEACH),
        "create_experiment" | "experiment_status" => ("icons/lightbulb.svg", tokens::LILAC),
        "pusher" => ("icons/sparkles.svg", tokens::SKY_BLUE),
        _ => ("agent/wrench.svg", 0xd9b3c6),
    }
}

fn stage_hue(stage: RenderStage) -> u32 {
    match stage {
        RenderStage::Checking => tokens::LILAC,
        RenderStage::Queued => tokens::SKY_BLUE,
        RenderStage::Rendering => tokens::ACCENT,
        RenderStage::Ready => tokens::MINT,
        RenderStage::Failed => BAD,
    }
}

fn open_path(path: &Path) {
    let _ = std::process::Command::new("xdg-open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

// -------------------------------------------------------------- markdown --

fn inline(src: &str) -> AnyElement {
    let (plain, marks) = am::parse_inline(src);
    let code = HighlightStyle {
        color: Some(rgb(0xffb8d4).into()),
        background_color: Some(hex_a(tokens::ACCENT, 0x2a).into()),
        ..Default::default()
    };
    let bold = HighlightStyle { font_weight: Some(FontWeight::BOLD), color: Some(rgb(0xffffff).into()), ..Default::default() };
    let runs: Vec<_> = marks.into_iter().map(|(r, m)| (r, if m == Mark::Code { code } else { bold })).collect();
    StyledText::new(plain).with_highlights(runs).into_any_element()
}

/// Paragraphs, bullets, headings, `code` chips and **bold**.
fn markdown(blocks: &[Block]) -> Div {
    let mut col = div().flex().flex_col().gap(px(8.0)).w_full().min_w_0().text_size(px(14.5)).line_height(relative(1.55)).text_color(rgb(tokens::TEXT));
    for block in blocks {
        col = col.child(match block {
            Block::Para(p) => div().w_full().min_w_0().child(inline(p)),
            Block::Heading(h) => div().w_full().min_w_0().font_weight(FontWeight::SEMIBOLD).text_size(px(15.5)).child(inline(h)),
            Block::Bullet(b) => div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .w_full()
                .min_w_0()
                .pl(px(4.0))
                .child(div().mt(px(9.0)).size(px(5.0)).flex_none().rounded_full().bg(rgb(tokens::ACCENT)))
                .child(div().flex_1().min_w_0().child(inline(b))),
        });
    }
    col
}

// ----------------------------------------------------------------- parts --

fn badge_pill(label: &str, hue: u32) -> Div {
    ui::badge(label, hue)
}

fn head(icon_path: &str, hue: u32, title: &str, sub: String, right: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .w_full()
        .min_w_0()
        .child(
            div().size(px(34.0)).flex_none().flex().items_center().justify_center().rounded(px(11.0))
                .bg(linear_gradient(145.0, linear_color_stop(hex_a(hue, 0x3a), 0.0), linear_color_stop(hex_a(hue, 0x0c), 1.0)))
                .border_1().border_color(hex_a(hue, 0x50))
                .shadow(vec![glow_shadow(hue, 0.18, 14.0)])
                .child(glyph(icon_path, 18.0, rgb(hue))),
        )
        .child(
            div().flex().flex_col().flex_1().min_w_0().gap(px(1.0))
                .child(div().truncate().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::TEXT)).child(title.to_owned()))
                .child(div().truncate().text_size(px(12.0)).text_color(muted(0.62)).child(sub)),
        )
        .children(right)
}

fn shell(hue: u32) -> Div {
    div()
        .flex().flex_col().gap(px(11.0)).w_full().min_w_0().p(px(13.0))
        .rounded(px(15.0)).border_1().border_color(hex_a(hue, 0x3c))
        .bg(linear_gradient(145.0, linear_color_stop(hex_a(hue, 0x1c), 0.0), linear_color_stop(rgb(0x100a0f), 1.0)))
        .shadow(vec![shadow(0.32, 20.0, 7.0, -7.0), glow_shadow(hue, 0.07, 24.0)])
}

fn fact(icon_path: &str, text: String, hue: u32) -> Div {
    div().flex().items_center().gap(px(6.0)).px(px(9.0)).py(px(5.0)).rounded(px(9.0)).min_w_0()
        .bg(hex_a(tokens::TEXT, 0x0a)).border_1().border_color(hex_a(tokens::TEXT, 0x16))
        .text_size(px(12.5)).text_color(rgb(tokens::TEXT))
        .child(glyph(icon_path, 13.0, rgb(hue)))
        .child(div().truncate().child(text))
}

fn note(text: &str) -> Div {
    div().flex().items_start().gap(px(7.0)).px(px(10.0)).py(px(8.0)).rounded(px(10.0))
        .bg(hex_a(BAD, 0x14)).border_1().border_color(hex_a(BAD, 0x40))
        .text_size(px(12.5)).text_color(rgb(BAD))
        .child(glyph("icons/triangle-alert.svg", 14.0, rgb(BAD)))
        .child(div().flex_1().min_w_0().child(text.to_owned()))
}

/// Flexible progress bar; a light sweep runs across the fill while `live`.
fn bar(key: String, frac: f32, from: u32, to: u32, live: bool, calm: bool) -> Div {
    let mut fill = div()
        .relative().h_full().w(relative(frac.clamp(0.03, 1.0))).rounded_full().overflow_hidden()
        .bg(linear_gradient(90.0, linear_color_stop(rgb(from), 0.0), linear_color_stop(rgb(to), 1.0)))
        .shadow(vec![glow_shadow(to, 0.55, 12.0)]);
    if live && !calm {
        fill = fill.child(
            div().absolute().top_0().h_full().w(relative(0.38))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(hex_a(0xffffff, 0x00), 0.0),
                    linear_color_stop(hex_a(0xffffff, 0x70), 0.5),
                ))
                .with_animation(
                    SharedString::from(format!("sweep-{key}")),
                    Animation::new(Duration::from_millis(1250)).repeat().with_max_fps(30.0),
                    |el, d| el.left(relative(-0.38 + 1.38 * d)),
                ),
        );
    }
    div().w_full().h(px(7.0)).rounded_full().bg(tint(0x16)).child(fill)
}

fn pill_button(id: SharedString, icon_path: &str, label: &str, primary: bool) -> Stateful<Div> {
    let (bg, border, ink) = if primary {
        (ui::wash(0xff9cbe, 0xf55d9e), rgb(0xffa2c6), 0x2c0b1d)
    } else {
        (ui::wash(0x2a202b, 0x1c1720), hex_a(tokens::TEXT, 0x26), tokens::TEXT)
    };
    div().id(id).tab_index(0).flex_none().flex().items_center().justify_center().gap(px(6.0))
        .h(px(31.0)).px(px(12.0)).rounded(px(9.0)).border_1().border_color(border).bg(bg)
        .shadow(if primary { vec![glow_shadow(tokens::ACCENT, 0.18, 14.0)] } else { vec![] })
        .text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(ink))
        .cursor_pointer()
        .focus(|s| s.border_color(rgb(tokens::TEXT)))
        .hover(move |s| s.bg(if primary { rgb(0xff94bd) } else { hex_a(tokens::ACCENT, 0x25) }))
        .active(|s| s.opacity(0.78))
        .child(glyph(icon_path, 14.0, rgb(ink)))
        .child(label.to_owned())
}

fn status_glyph(status: StepStatus) -> AnyElement {
    match status {
        StepStatus::Running => ui::spinner(14.0, rgb(tokens::ACCENT)).into_any_element(),
        StepStatus::Done => glyph("icons/circle-check.svg", 14.0, rgb(tokens::MINT)).into_any_element(),
        StepStatus::Failed => glyph("icons/circle-x.svg", 14.0, rgb(BAD)).into_any_element(),
    }
}

// ------------------------------------------------------------------ app --

impl PusherApp {
    /// One message of the conversation, without a bubble.
    pub(crate) fn message_row(&self, m: &Message, cx: &mut Context<Self>) -> AnyElement {
        if m.from_user {
            return div().flex().items_stretch().gap(px(12.0)).w_full().min_w_0()
                .child(div().w(px(3.0)).flex_none().rounded_full().bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgb(tokens::ACCENT_STRONG), 0.0),
                    linear_color_stop(hex_a(tokens::ACCENT, 0x40), 1.0),
                )))
                .child(div().flex_1().min_w_0().py(px(2.0)).text_size(px(14.5)).line_height(relative(1.55)).font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(0xfff4f9)).whitespace_normal().child(m.text.clone()))
                .into_any_element();
        }
        let mut col = div().flex().flex_col().gap(px(10.0)).w_full().min_w_0();
        let parsed = m.parsed();
        if let Some(card) = parsed.card.as_ref() {
            let sid = self.current;
            let live = self.chat_agent.runs.get(&sid).filter(|r| r.job == Some(card.job));
            // The live run knows how the renders went since the snapshot was taken.
            let live_steps: Vec<Step>;
            let steps: &[Step] = match live {
                Some(r) => {
                    live_steps = r.run.steps.iter().filter(|s| s.tool != "think").cloned().collect();
                    &live_steps
                }
                None => &card.steps,
            };
            col = col.child(self.run_block(sid, card.job, steps, false, Duration::from_secs_f32(card.elapsed), live.map(|r| &r.clocks), cx));
        }
        col.child(markdown(&parsed.blocks)).into_any_element()
    }

    /// The run in progress under the last user message.
    pub(crate) fn live_run(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sid = self.current;
        let r = self.chat_agent.runs.get(&sid).filter(|r| r.run.state == am::RunState::Running)?;
        Some(self.run_block(sid, r.job.unwrap_or(0), &r.run.steps, true, r.elapsed(), Some(&r.clocks), cx))
    }

    fn run_block(
        &self, sid: u64, job: i64, steps: &[Step], running: bool, elapsed: Duration,
        clocks: Option<&HashMap<i64, Clock>>, cx: &mut Context<Self>,
    ) -> AnyElement {
        let calm = calm(cx);
        let key = format!("{sid}-{job}");
        let acted: Vec<&Step> = steps.iter().filter(|s| s.tool != "think").collect();
        let mut col = div().flex().flex_col().gap(px(10.0)).w_full().min_w_0();
        if running || !acted.is_empty() {
            col = col.child(self.activity_row(&key, steps, running, elapsed, calm, cx));
        }
        if self.chat_agent.expanded.contains(&key) {
            col = col.child(
                div().flex().flex_col().gap(px(2.0)).ml(px(10.0)).pl(px(12.0)).border_l_1().border_color(hex_a(tokens::ACCENT, 0x30))
                    .children(steps.iter().map(|s| {
                        let (path, hue) = look(&s.tool);
                        div().flex().items_center().gap(px(8.0)).py(px(3.0)).min_w_0().text_size(px(12.5))
                            .child(glyph(path, 13.0, rgb(hue)))
                            .child(div().truncate().text_color(rgb(tokens::TEXT)).child(s.title.clone()))
                            .children(s.detail.clone().map(|d| div().truncate().flex_1().min_w_0().text_color(muted(0.5)).child(d)))
                            .child(div().flex_1())
                            .child(status_glyph(s.status))
                    })),
            );
        }
        for s in acted {
            col = col.child(self.step_card(sid, job, s, clocks.and_then(|c| c.get(&s.id)), calm, cx));
        }
        col.into_any_element()
    }

    /// "Rendered 1 video · Scheduled 1 post" with a duration and a chevron; live while running.
    fn activity_row(&self, key: &str, steps: &[Step], running: bool, elapsed: Duration, calm: bool, cx: &mut Context<Self>) -> AnyElement {
        let open = self.chat_agent.expanded.contains(key);
        let summary = am::summary(steps);
        let no_summary = summary.is_empty();
        let toggle = key.to_owned();
        let mut row = div().id(SharedString::from(format!("activity-{key}")))
            .flex().items_center().gap(px(9.0)).w_full().min_w_0().px(px(11.0)).py(px(8.0))
            .rounded(px(11.0)).border_1().border_color(hex_a(if running { tokens::ACCENT } else { tokens::TEXT }, if running { 0x40 } else { 0x1a }))
            .bg(hex_a(tokens::TEXT, 0x07)).cursor_pointer()
            .hover(|s| s.bg(hex_a(tokens::TEXT, 0x0e)))
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                if !app.chat_agent.expanded.remove(&toggle) {
                    app.chat_agent.expanded.insert(toggle.clone());
                }
                cx.notify();
            }));
        if running {
            let title = am::current_title(steps).unwrap_or("Thinking").to_owned();
            let detail = steps.iter().rev().find(|s| s.status == StepStatus::Running).and_then(|s| s.detail.clone());
            row = row.child(alive(
                div().child(glyph("icons/sparkles.svg", 15.0, rgb(tokens::ACCENT))),
                format!("think-icon-{key}"), calm, 1500, |e, w| e.opacity(0.45 + 0.55 * w),
            ));
            row = row.child(alive(
                div().flex_none().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(0xffc2da)).child(format!("{title}…")),
                format!("think-title-{key}"), calm, 1500, |e, w| e.opacity(0.55 + 0.45 * w),
            ));
            if let Some(d) = detail {
                row = row.child(div().flex_none().text_size(px(12.0)).text_color(muted(0.5)).child(d));
            }
            if !summary.is_empty() {
                row = row.child(div().truncate().flex_1().min_w_0().text_size(px(12.5)).text_color(muted(0.55)).child(format!("· {summary}")));
            }
        } else {
            for tool in am::tools_used(steps).iter().take(4) {
                let (path, hue) = look(tool);
                row = row.child(glyph(path, 14.0, rgb(hue)));
            }
            row = row.child(div().truncate().flex_1().min_w_0().text_size(px(13.0)).text_color(muted(0.82)).child(summary));
        }
        // The summary is itself flex_1: a second spacer would halve its width and truncate it.
        if running && no_summary {
            row = row.child(div().flex_1());
        }
        row.child(div().flex_none().text_size(px(12.0)).text_color(rgb(tokens::LABEL)).child(am::format_duration(elapsed.as_secs_f32())))
            .child(glyph(if open { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" }, 14.0, muted(0.55)))
            .into_any_element()
    }

    fn step_card(&self, sid: u64, job: i64, s: &Step, clock: Option<&Clock>, calm: bool, cx: &mut Context<Self>) -> AnyElement {
        let d = &s.data;
        let failed = s.status == StepStatus::Failed;
        let running = s.status == StepStatus::Running;
        let name = |key: &str, fallback: &str| d[key].as_str().filter(|v| !v.is_empty()).unwrap_or(fallback).to_owned();
        match s.tool.as_str() {
            "create_video" => self.video_card(sid, s, clock, calm, cx),
            "schedule" if !failed && !running => {
                let title = name("variant_title", &s.title);
                let local = name("local", "—");
                let mut facts = div().flex().flex_wrap().items_center().gap(px(7.0))
                    .child(fact("icons/users.svg", name("account", "—"), tokens::PEACH))
                    .child(fact("icons/clock.svg", local.clone(), tokens::SKY_BLUE));
                if let Some(slot) = d["slot_id"].as_i64() {
                    facts = facts.child(fact("icons/calendar.svg", format!("Slot #{slot}"), tokens::LILAC));
                }
                shell(tokens::SKY_BLUE)
                    .child(head("agent/calendar-check.svg", tokens::SKY_BLUE, &title, format!("Scheduled for {local}"), Some(badge_pill("Scheduled", tokens::MINT).into_any_element())))
                    .child(facts)
                    .into_any_element()
            }
            "generate_variants" if !failed && !running => {
                let variants = d["variants"].as_array().cloned().unwrap_or_default();
                let sub = match d["template_id"].as_i64() {
                    Some(t) => format!("{} from template #{t}", variants.len()),
                    None => format!("{}", variants.len()),
                };
                shell(tokens::LILAC)
                    .child(head("agent/shapes.svg", tokens::LILAC, "Variants", sub, Some(badge_pill("Generated", tokens::MINT).into_any_element())))
                    .child(div().flex().flex_col().gap(px(6.0)).children(variants.iter().map(|v| {
                        div().flex().items_center().gap(px(9.0)).min_w_0().px(px(10.0)).py(px(6.0)).rounded(px(9.0))
                            .bg(hex_a(tokens::TEXT, 0x08)).border_1().border_color(hex_a(tokens::TEXT, 0x12))
                            .child(div().size(px(6.0)).flex_none().rounded_full().bg(rgb(tokens::LILAC)))
                            .child(div().truncate().flex_1().min_w_0().text_size(px(13.0)).text_color(rgb(tokens::TEXT))
                                .child(v["title"].as_str().filter(|t| !t.is_empty()).map_or_else(|| format!("Variant #{}", v["id"]), str::to_owned)))
                            .child(ui::status_chip(v["status"].as_str().unwrap_or("draft")))
                    })))
                    .into_any_element()
            }
            "create_template" if !failed && !running => shell(tokens::MINT)
                .child(head(
                    "icons/layout-template.svg", tokens::MINT, &name("name", &s.title),
                    d["template_id"].as_i64().map_or_else(|| "Template".to_owned(), |t| format!("Template #{t}")),
                    Some(badge_pill("Created", tokens::MINT).into_any_element()),
                ))
                .into_any_element(),
            "add_account" if !failed && !running => shell(tokens::PEACH)
                .child(head(
                    "agent/user-plus.svg", tokens::PEACH, &name("handle", &s.title),
                    s.detail.clone().unwrap_or_else(|| "Account added".into()),
                    Some(badge_pill("Added", tokens::MINT).into_any_element()),
                ))
                .into_any_element(),
            "pusher" if am::pending(s).is_some() && !running => self.confirm_card(sid, job, s, cx),
            "pusher" if !failed && !running => {
                let (path, hue) = look("pusher");
                let media = am::result_media(s);
                let mut card = shell(hue).child(head(path, hue, &am::command(s), s.detail.clone().unwrap_or_default(), Some(badge_pill("Done", tokens::MINT).into_any_element())));
                if !media.is_empty() {
                    // Every file the command made or named, a click opens it.
                    let tiles: Vec<AnyElement> = media.iter().take(12).enumerate().map(|(i, p)| {
                        let target = PathBuf::from(p);
                        let tile = div().id(SharedString::from(format!("pusher-media-{sid}-{}-{i}", s.id)))
                            .w(px(72.0)).h(px(96.0)).flex_none().rounded(px(9.0)).overflow_hidden().cursor_pointer()
                            .bg(rgb(0x160b1f)).border_1().border_color(hex_a(hue, 0x50))
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_path(&target)));
                        if am::is_image(p) {
                            tile.child(img(PathBuf::from(p)).w_full().h_full().object_fit(ObjectFit::Cover)).into_any_element()
                        } else {
                            tile.flex().items_center().justify_center().child(glyph("icons/play.svg", 18.0, rgb(0xffffff))).into_any_element()
                        }
                    }).collect();
                    card = card.child(div().flex().flex_wrap().gap(px(8.0)).children(tiles));
                }
                card.into_any_element()
            }
            "create_campaign" | "pause_campaign" | "resume_campaign" | "create_experiment" | "experiment_status" if !failed && !running => {
                let (path, hue) = look(&s.tool);
                let facts: Vec<String> = d["facts"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_owned)).collect();
                shell(hue)
                    .child(head(path, hue, &name("title", &s.title), s.detail.clone().unwrap_or_default(), Some(badge_pill(&name("badge", "Done"), tokens::MINT).into_any_element())))
                    .children((!facts.is_empty()).then(|| div().flex().flex_col().gap(px(6.0)).children(facts.into_iter().map(|f| fact("icons/clock.svg", f, hue)))))
                    .into_any_element()
            }
            _ => {
                let (path, hue) = look(&s.tool);
                let hue = if failed { BAD } else { hue };
                let mut row = div().flex().items_center().gap(px(9.0)).w_full().min_w_0().px(px(11.0)).py(px(8.0)).rounded(px(11.0))
                    .border_1().border_color(hex_a(hue, 0x38)).bg(hex_a(hue, 0x0d))
                    .child(glyph(path, 15.0, rgb(hue)))
                    .child(div().truncate().flex_1().min_w_0().text_size(px(13.0)).text_color(rgb(tokens::TEXT)).child(s.title.clone()))
                    .child(status_glyph(s.status));
                if failed {
                    if let Some(reason) = &s.detail {
                        return div().flex().flex_col().gap(px(6.0)).w_full().child(row).child(note(reason)).into_any_element();
                    }
                } else if let Some(detail) = &s.detail {
                    row = row.child(div().flex_none().text_size(px(12.0)).text_color(muted(0.5)).child(detail.clone()));
                }
                row.into_any_element()
            }
        }
    }

    /// The card of an action the agent prepared: what will happen, and Confirmar / Cancelar while it waits.
    fn confirm_card(&self, sid: u64, job: i64, s: &Step, cx: &mut Context<Self>) -> AnyElement {
        let Some(p) = am::pending(s) else { return div().into_any_element() };
        let state = am::shown(&p, crate::store::now_secs() as i64);
        let (hue, badge, badge_hue) = match state {
            am::PendingState::Waiting => (tokens::PEACH, "Waiting for you", tokens::PEACH),
            am::PendingState::Confirmed if s.status == StepStatus::Failed => (BAD, "Failed", BAD),
            am::PendingState::Confirmed => (tokens::MINT, "Confirmed", tokens::MINT),
            am::PendingState::Cancelled => (tokens::LABEL, "Cancelled", tokens::LABEL),
            am::PendingState::Expired => (tokens::LABEL, "Expired", tokens::LABEL),
        };
        let busy = self.chat_agent.deciding.contains(&p.id);
        let mut card = shell(hue).child(head(
            "icons/sparkles.svg", hue, &am::command(s), p.summary.clone(),
            Some(badge_pill(badge, badge_hue).into_any_element()),
        ));
        if let Some(problem) = p.error.as_deref() {
            card = card.child(note(problem));
        }
        if state == am::PendingState::Waiting {
            let (yes, no) = (p.id.clone(), p.id.clone());
            let step_id = s.id;
            card = card.child(
                div().flex().items_center().gap(px(8.0))
                    .child(if busy {
                        div().text_size(px(12.5)).text_color(muted(0.6)).child("Sending…").into_any_element()
                    } else {
                        pill_button(SharedString::from(format!("confirm-yes-{sid}-{step_id}")), "icons/circle-check.svg", "Confirmar", true)
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.agent_decide(sid, job, step_id, yes.clone(), true, cx)))
                            .into_any_element()
                    })
                    .children((!busy).then(|| {
                        pill_button(SharedString::from(format!("confirm-no-{sid}-{step_id}")), "icons/circle-x.svg", "Cancelar", false)
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.agent_decide(sid, job, step_id, no.clone(), false, cx)))
                    })),
            );
        }
        card.into_any_element()
    }

    fn video_card(&self, sid: u64, s: &Step, clock: Option<&Clock>, calm: bool, cx: &mut Context<Self>) -> AnyElement {
        let d = &s.data;
        let stage = am::render_stage(s);
        let hue = stage_hue(stage);
        let title = d["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(&s.title).to_owned();
        let seconds = d["duration"].as_f64().unwrap_or(0.0) as f32;
        let sub = if seconds > 0.0 { format!("{seconds:.1} s · 1080×1920 · MP4") } else { "1080×1920 · MP4".to_owned() };
        let in_stage = clock.map_or(0.0, |c| c.since.elapsed().as_secs_f32());
        let frac = am::stage_progress(stage, in_stage, seconds);
        let elapsed = clock.map(|c| c.total.unwrap_or_else(|| c.first_seen.elapsed())).map(|t| am::format_duration(t.as_secs_f32()));
        let output = d["output"].as_str().unwrap_or("").to_owned();
        let key = format!("{sid}-{}", s.id);

        let chip = div().flex().items_center().gap(px(6.0)).flex_none()
            .child(if stage.finished() {
                div().size(px(7.0)).flex_none().rounded_full().bg(rgb(hue)).shadow(vec![glow_shadow(hue, 0.6, 8.0)])
            } else {
                ui::pulse_dot(hue, 7.0, true)
            })
            .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(hue)).child(stage.label()))
            .into_any_element();
        let mut card = shell(hue).child(head("icons/clapperboard.svg", hue, &title, sub, Some(chip)));

        match stage {
            RenderStage::Failed => {
                let reason = d["render_error"].as_str().filter(|e| !e.is_empty()).map(str::to_owned).or_else(|| s.detail.clone())
                    .unwrap_or_else(|| "The video could not be rendered.".to_owned());
                card = card.child(note(&reason));
            }
            RenderStage::Ready => {
                let path = PathBuf::from(&output);
                let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let preview = match self.chat_agent.thumbs.get(&output) {
                    Some(Some(p)) => img(p.clone()).w_full().h_full().object_fit(ObjectFit::Cover).into_any_element(),
                    Some(None) => div().size_full().flex().items_center().justify_center().text_size(px(11.0)).text_color(muted(0.5)).child("No preview").into_any_element(),
                    None => div().size_full().flex().flex_col().items_center().justify_center().gap(px(8.0)).text_size(px(11.0)).text_color(muted(0.5))
                        .bg(hex_a(hue, 0x18)).child(ui::spinner(14.0, rgb(hue))).child("Preparing…").into_any_element(),
                };
                let (open_p, folder_p, thumb_p) = (path.clone(), path.clone(), path.clone());
                let thumb = div().id(SharedString::from(format!("video-thumb-{key}")))
                    .relative().w(px(94.0)).h(px(167.0)).flex_none().rounded(px(11.0)).overflow_hidden()
                    .bg(rgb(0x160b1f)).border_1().border_color(hex_a(tokens::MINT, 0x50)).cursor_pointer()
                    .shadow(vec![glow_shadow(tokens::MINT, 0.18, 18.0)])
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_path(&thumb_p)))
                    .child(preview)
                    .children(matches!(self.chat_agent.thumbs.get(&output), Some(Some(_))).then(|| div().absolute().top_0().left_0().size_full().flex().items_center().justify_center()
                        .child(div().size(px(34.0)).flex().items_center().justify_center().rounded_full()
                            .bg(hex_a(0x000000, 0x90)).border_1().border_color(hex_a(0xffffff, 0x60))
                            .child(glyph("icons/play.svg", 15.0, rgb(0xffffff))))));
                card = card.child(
                    div().flex().items_start().gap(px(14.0)).w_full().min_w_0()
                        .child(thumb)
                        .child(div().flex().flex_col().flex_1().min_w_0().gap(px(10.0))
                            .child(div().flex().flex_col().gap(px(2.0))
                                .child(div().truncate().text_size(px(13.0)).text_color(rgb(tokens::TEXT)).child(file))
                                .child(div().text_size(px(12.0)).text_color(muted(0.55))
                                    .child(match &elapsed { Some(t) => format!("Rendered in {t}"), None => "Rendered".to_owned() })))
                            .child(div().flex().flex_wrap().gap(px(8.0))
                                .child(pill_button(SharedString::from(format!("video-open-{key}")), "icons/play.svg", "Open", true)
                                    .on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_path(&open_p))))
                                .child(pill_button(SharedString::from(format!("video-folder-{key}")), "icons/folder-open.svg", "Show in folder", false)
                                    .on_click(cx.listener(move |_, _: &ClickEvent, _, _| {
                                        open_path(folder_p.parent().unwrap_or(Path::new("/")));
                                    }))))),
                );
            }
            _ => {
                card = card.child(bar(key.clone(), frac, tokens::ACCENT_STRONG, tokens::ACCENT, true, calm)).child(
                    div().flex().items_center().gap(px(8.0)).text_size(px(12.0))
                        .child(alive(
                            div().flex().items_center().gap(px(6.0)).text_color(rgb(hue))
                                .child(ui::spinner(12.0, rgb(hue))).child(format!("{}…", stage.label())),
                            format!("stage-{key}"), calm, 1600, |e, w| e.opacity(0.6 + 0.4 * w),
                        ))
                        .child(div().flex_1())
                        .child(div().text_color(rgb(tokens::LABEL)).child(format!("{}%", (frac * 100.0).round() as u32)))
                        .children(elapsed.map(|t| div().text_color(rgb(tokens::LABEL)).child(format!("· {t}")))),
                );
            }
        }
        // A rendering card breathes: its border and glow swell and fade.
        if stage.finished() {
            return card.into_any_element();
        }
        alive(card, format!("video-glow-{key}"), calm, 2200, move |e, w| {
            e.border_color(hex_a(hue, (0x30 as f32 + 0x50 as f32 * w) as u8))
                .shadow(vec![shadow(0.32, 20.0, 7.0, -7.0), glow_shadow(hue, 0.06 + 0.18 * w, 26.0)])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AssetSource;

    #[test]
    fn every_tool_icon_is_embedded() {
        for tool in ["think", "create_video", "schedule", "unschedule", "generate_variants", "set_variant_status", "create_template", "analyze_template", "add_account", "create_campaign", "pause_campaign", "resume_campaign", "create_experiment", "experiment_status", "pusher", "other"] {
            let (path, _) = look(tool);
            assert!(crate::assets::Assets.load(path).unwrap().is_some(), "{path}");
        }
        for path in ["icons/chevron-down.svg", "icons/chevron-right.svg", "icons/play.svg", "icons/folder-open.svg", "icons/circle-check.svg", "icons/circle-x.svg", "icons/triangle-alert.svg", "icons/users.svg", "icons/clock.svg", "icons/calendar.svg"] {
            assert!(crate::assets::Assets.load(path).unwrap().is_some(), "{path}");
        }
    }

    #[test]
    fn the_wave_stays_within_zero_and_one() {
        for i in 0..=100 {
            assert!((0.0..=1.0).contains(&wave(i as f32 / 100.0)));
        }
    }
}
