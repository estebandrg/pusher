//! Chat without bubbles: plain text at the composer's width, and the agent's
//! work shown as a compact activity row plus one live card per action.

use crate::agent_model::{self as am, RenderStage, Step, StepStatus};
use crate::decisions::icon_action;
use crate::tokens::{self, hex_a, muted};
use crate::ui::{self, glow_shadow, shadow};
use crate::{Message, PusherApp};
use gpui::{
    AnyElement, Animation, AnimationExt as _, ClickEvent, Context, Div, FontWeight,
    Hsla, ObjectFit, SharedString, Stateful, Svg, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, relative, rgb, svg,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

const BAD: u32 = 0xff7a90;

/// The one width of the conversation: messages, cards and the composer all use it.
pub(crate) fn column(compact: bool, density: crate::Density) -> Div {
    div().w(relative(if compact { 0.94 } else { density.pick(0.75,0.83,0.92) })).max_w(px(density.pick(660.,780.,1020.))).min_w_0()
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
        RenderStage::Ready | RenderStage::Storyboard => tokens::MINT,
        RenderStage::Failed => BAD,
        RenderStage::Unavailable => tokens::PEACH,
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

#[path = "chat_markdown.rs"]
mod chat_markdown;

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
                .child(div().truncate().text_size(px(12.0)).text_color(muted(0.62)).child(chat_markdown::markdown(&am::parse_blocks(&sub), 0))),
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

fn status_glyph(s: &Step) -> AnyElement {
    let status = if s.tool == "create_video" {
        match am::render_stage(s) {
            RenderStage::Ready | RenderStage::Storyboard => StepStatus::Done,
            RenderStage::Failed => StepStatus::Failed,
            RenderStage::Unavailable => return ui::icon("triangle-alert", 14., rgb(tokens::PEACH)).into_any_element(),
            _ => StepStatus::Running,
        }
    } else {
        s.status
    };
    match status {
        StepStatus::Running => ui::spinner(14.0, rgb(tokens::ACCENT)).into_any_element(),
        StepStatus::Done => glyph("icons/circle-check.svg", 14.0, rgb(tokens::MINT)).into_any_element(),
        StepStatus::Failed => glyph("icons/circle-x.svg", 14.0, rgb(BAD)).into_any_element(),
    }
}

// ------------------------------------------------------------------ app --

impl PusherApp {
    /// One message of the conversation, without a bubble.
    pub(crate) fn message_row(&self, index: usize, m: &Message, cx: &mut Context<Self>) -> AnyElement {
        let parsed = m.parsed();
        let mut col = div().id(SharedString::from(format!("chat-reply-{}-{index}", self.current)))
            .flex().flex_col().gap_2().w_full().min_w_0();
        if let Some(card) = parsed.card.as_ref() {
            col = col.child(self.run_block(self.current, card.job, &card.steps, false, Duration::from_secs_f32(card.elapsed), cx));
        }
        if !m.text.is_empty() {
            let source = m.text.clone();
            col = col.child(div().flex().items_start().gap_2().w_full()
                .when(m.from_user, |d| d.pl_3().border_l_2().border_color(rgb(tokens::ACCENT)))
                .child(div().flex_1().min_w_0().child(chat_markdown::transcript(&parsed.blocks, index, self.settings.density(crate::Area::Chat))))
                .child(icon_action("copy-message", "copy", "Copy Markdown").size(px(26.))
                    .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(source.to_string())))));
        }
        col.into_any_element()
    }

    /// The run in progress under the last user message.
    pub(crate) fn live_run(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sid = self.current;
        let r = self.chat_agent.runs.get(&sid).filter(|r| r.run.state == am::RunState::Running)?;
        Some(self.run_block(sid, r.job.unwrap_or(0), &r.run.steps, true, r.elapsed(), cx))
    }

    fn run_block(
        &self, sid: u64, job: i64, steps: &[Step], running: bool, elapsed: Duration,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let calm = calm(cx);
        let key = format!("{sid}-{job}");
        let mut col = div().flex().flex_col().gap(px(10.0)).w_full().min_w_0();
        if running || am::has_actions(steps) {
            col = col.child(self.activity_row(&key, steps, running, elapsed, calm, cx));
            if let Some(total) = am::usage_summary(steps) {
                col = col.child(div().px_2().text_size(px(12.)).text_color(muted(0.74))
                    .child(format!("Model usage · {total}")));
            }
        }
        if self.chat_agent.expanded.contains(&key) {
            col = col.child(
                div().flex().flex_col().gap(px(2.0)).ml(px(10.0)).pl(px(12.0)).border_l_1().border_color(hex_a(tokens::ACCENT, 0x30))
                    .children(steps.iter().map(|s| {
                        let (path, hue) = look(&s.tool);
                        let detail = if s.tool == "create_video" {
                            let stage = am::render_stage(s);
                            if stage == RenderStage::Failed {
                                am::failure_reason(s).unwrap_or(stage.label())
                            } else {
                                stage.label()
                            }
                        } else {
                            s.data["pending"]["error"].as_str().or(s.detail.as_deref())
                                .or_else(|| am::failure_reason(s)).unwrap_or_default()
                        };
                        div().id(("activity-step", s.id as usize)).flex().items_start().gap_2().py_1().min_w_0().text_size(px(12.5))
                            .child(glyph(path, 13., rgb(hue)))
                            .child(div().flex_1().min_w_0().whitespace_normal()
                                .child(div().text_color(rgb(tokens::TEXT)).child(s.title.clone()))
                                .children(am::step_usage(s, steps).map(|line| div().text_size(px(11.5)).text_color(muted(0.76)).child(line)))
                                .children((!detail.is_empty()).then(|| div().text_color(muted(0.72)).child(chat_markdown::markdown(&am::parse_blocks(detail), s.id as usize)))))
                            .child(status_glyph(s))
                    })),
            );
        }
        for s in am::activity_steps(steps) {
            if s.tool == "tool_help" && s.status != StepStatus::Failed { continue; }
            // Fileless command receipts are in activity; never suppress a decision or failure.
            if (s.tool == "pusher" || s.tool == "experiment_status") && s.status != StepStatus::Failed && am::pending(s).is_none() && am::result_media(s).is_empty() {
                continue;
            }
            col = col.child(div().id(("step", s.id as usize)).child(self.step_card(sid, job, s, cx)));
        }
        col.into_any_element()
    }

    /// "Rendered 1 video · Scheduled 1 post" with a duration and a chevron; live while running.
    fn activity_row(&self, key: &str, steps: &[Step], running: bool, elapsed: Duration, calm: bool, cx: &mut Context<Self>) -> AnyElement {
        let open = self.chat_agent.expanded.contains(key);
        let mut summary = am::summary(steps);
        if !running && summary.is_empty() { summary = "Request details".into(); }
        let no_summary = summary.is_empty();
        let toggle = key.to_owned();
        let mut row = div().id(SharedString::from(format!("activity-{key}")))
            .flex().items_center().gap(px(9.0)).w_full().min_w_0().px(px(11.0)).py(px(8.0))
            .tab_index(0).aria_label("Activity details").aria_expanded(open)
            .focus(|s| s.border_color(rgb(tokens::ACCENT)))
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
            row = row.child(alive(
                div().child(glyph("icons/sparkles.svg", 15.0, rgb(tokens::ACCENT))),
                format!("think-icon-{key}"), calm, 1500, |e, w| e.opacity(0.45 + 0.55 * w),
            ));
            row = row.child(alive(
                div().flex_none().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(rgb(0xffc2da)).child(format!("{title}…")),
                format!("think-title-{key}"), calm, 1500, |e, w| e.opacity(0.55 + 0.45 * w),
            ));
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

    fn step_card(&self, sid: u64, job: i64, s: &Step, cx: &mut Context<Self>) -> AnyElement {
        let d = &s.data;
        let failed = s.status == StepStatus::Failed;
        let running = s.status == StepStatus::Running;
        let name = |key: &str, fallback: &str| d[key].as_str().filter(|v| !v.is_empty()).unwrap_or(fallback).to_owned();
        match s.tool.as_str() {
            "create_video" => self.video_card(sid, job, s, cx),
            "pusher" if am::pending(s).is_some() && !running => self.confirm_card(sid, job, s, cx),
            _ if failed => self.failure_card(sid, job, s, cx),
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
            "pusher" if !running => {
                let (path, hue) = look("pusher");
                let media = am::result_media(s);
                let label = match am::command(s).as_str() {
                    "photos.create" => "Photos created",
                    "sound.create" => "Earshot · Sound created",
                    "music.create" => "Studio · Instrumental created",
                    _ => "Media files",
                };
                let count = if media.len() == 1 { "1 file".to_owned() } else { format!("{} files", media.len()) };
                let mut card = shell(hue).child(head(path, hue, label, count, None));
                if !media.is_empty() {
                    // Every file the command made or named, a click opens it.
                    let tiles: Vec<AnyElement> = media.iter().take(12).enumerate().map(|(i, p)| {
                        let target = PathBuf::from(p);
                        let tile = div().id(SharedString::from(format!("pusher-media-{sid}-{job}-{}-{i}", s.id)))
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
                let mut row = div().flex().items_center().gap(px(9.0)).w_full().min_w_0().px(px(11.0)).py(px(8.0)).rounded(px(11.0))
                    .border_1().border_color(hex_a(hue, 0x38)).bg(hex_a(hue, 0x0d))
                    .child(glyph(path, 15.0, rgb(hue)))
                    .child(div().truncate().flex_1().min_w_0().text_size(px(13.0)).text_color(rgb(tokens::TEXT)).child(s.title.clone()))
                    .child(status_glyph(s));
                if let Some(detail) = &s.detail {
                    row = row.child(div().flex_none().text_size(px(12.0)).text_color(muted(0.5)).child(chat_markdown::markdown(&am::parse_blocks(detail), s.id as usize)));
                }
                row.into_any_element()
            }
        }
    }

    fn failure_card(&self, sid: u64, job: i64, s: &Step, cx: &mut Context<Self>) -> AnyElement {
        let fix = am::photo_fix(s);
        let photos = am::command_name(s) == "photos.create";
        let title = match am::command_name(s) {
            "photos.create" => "Couldn’t create photos",
            "schedule" => "Couldn’t schedule the post",
            "unschedule" | "variant.unschedule" => "Couldn’t unschedule the post",
            "generate_variants" => "Couldn’t generate variants",
            "create_template" => "Couldn’t create the template",
            "analyze_template" => "Couldn’t analyze the template",
            "add_account" => "Couldn’t add the account",
            _ => "Action failed",
        };
        let hue = if fix.is_some() { tokens::PEACH } else { BAD };
        div().flex().items_center().gap_2().w_full().min_w_0().p_2().rounded(px(11.))
            .border_1().border_color(hex_a(hue, 0x3c)).bg(hex_a(hue, 0x0d))
            .child(ui::icon_tile(if photos { "image" } else { "triangle-alert" }, 30., hue))
            .child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(muted(0.8))
                .child(div().text_color(rgb(hue)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(fix.unwrap_or("Expand activity for details.")))
            .children(fix.map(|_| crate::decisions::button(
                SharedString::from(format!("models-{sid}-{job}-{}", s.id)), "Models", false,
            ).child(ui::icon("arrow-up-right", 14., rgb(tokens::ACCENT)))
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.go(crate::Page::Models, cx)))))
            .into_any_element()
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
            "icons/sparkles.svg", hue, "Confirmation", String::new(),
            Some(badge_pill(badge, badge_hue).into_any_element()),
        )).child(div().text_size(px(13.)).whitespace_normal().child(p.summary.clone()));
        if p.error.is_some() {
            card = card.child(note("Couldn’t complete this action. Expand activity for details."));
        }
        if state == am::PendingState::Waiting {
            let (yes, no) = (p.id.clone(), p.id.clone());
            let step_id = s.id;
            card = card.child(
                div().flex().items_center().gap(px(8.0))
                    .child(if busy {
                        div().text_size(px(12.5)).text_color(muted(0.6)).child("Sending…").into_any_element()
                    } else {
                        pill_button(SharedString::from(format!("confirm-yes-{sid}-{job}-{step_id}")), "icons/circle-check.svg", "Confirmar", true)
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.agent_decide(sid, job, step_id, yes.clone(), true, cx)))
                            .into_any_element()
                    })
                    .children((!busy).then(|| {
                        pill_button(SharedString::from(format!("confirm-no-{sid}-{job}-{step_id}")), "icons/circle-x.svg", "Cancelar", false)
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.agent_decide(sid, job, step_id, no.clone(), false, cx)))
                    })),
            );
        }
        card.into_any_element()
    }

    fn video_card(&self, sid: u64, job: i64, s: &Step, cx: &mut Context<Self>) -> AnyElement {
        let stage = am::render_stage(s);
        let hue = stage_hue(stage);
        let key = format!("{sid}-{job}-{}", s.id);
        let output = s.data["output"].as_str().filter(|p| !p.is_empty());
        let title = s.data["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Video");
        let duration = s.data["duration"].as_f64().filter(|d| *d > 0.);
        let mut row = ui::glass_card().flex().items_center().min_w_0().w_full().p(px(10.)).gap(px(12.))
            .border_color(hex_a(hue, 0x52));
        let ready = output.filter(|_| stage == RenderStage::Ready);
        if let Some(path) = ready {
            let target = PathBuf::from(path);
            let preview = self.chat_agent.thumbs.get(path).and_then(Option::as_ref);
            row = row.child(div().id(SharedString::from(format!("video-thumb-{key}")))
                .tab_index(0).aria_label("Play video").cursor_pointer().relative().flex_none()
                .w(px(53.)).h(px(84.)).rounded(px(9.)).overflow_hidden()
                .bg(ui::wash(0x58223e, 0x201821)).border_1().border_color(hex_a(tokens::ACCENT, 0x52))
                .hover(|s| s.border_color(rgb(tokens::ACCENT))).focus(|s| s.border_color(rgb(tokens::TEXT)))
                .children(preview.map(|p| img(p.clone()).size_full().object_fit(ObjectFit::Cover)))
                .child(div().absolute().inset_0().flex().items_center().justify_center()
                    .child(div().size(px(25.)).flex().items_center().justify_center().rounded_full()
                        .bg(hex_a(0x100a0f, 0xa0)).child(ui::icon("play", 13., rgb(tokens::TEXT)))))
                .on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_path(&target))));
        } else {
            row = row.child(ui::icon_tile("clapperboard", 34., hue));
        }

        let state_icon = match stage {
            RenderStage::Ready | RenderStage::Storyboard => ui::icon("circle-check", 14., rgb(hue)),
            RenderStage::Failed | RenderStage::Unavailable => ui::icon("triangle-alert", 14., rgb(hue)),
            _ => ui::spinner(14., rgb(hue)),
        };
        let hint = match stage {
            RenderStage::Unavailable => Some("Reopen this chat to check again."),
            RenderStage::Failed => Some(am::failure_reason(s).and_then(|e| e.lines().next()).unwrap_or("The renderer stopped without a reason.")),
            RenderStage::Ready if ready.is_none() => Some("No output file was reported."),
            _ => None,
        };
        row = row.child(div().flex().flex_col().flex_1().min_w_0().gap(px(3.))
            .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(tokens::TEXT)).child(title.to_owned()))
            .child(div().flex().items_center().flex_wrap().gap_1().text_size(px(12.)).text_color(rgb(hue))
                .child(state_icon).child(stage.label())
                .children(duration.map(|d| div().text_color(muted(0.68)).child(if stage == RenderStage::Storyboard { format!("· {d:.1} s") } else { format!("· {d:.1} s · MP4") }))))
            .children(hint.map(|text| div().truncate().text_size(px(12.)).text_color(muted(0.72)).child(text.to_owned())))
            .children(ready.and_then(|p| Path::new(p).file_name()).map(|name| div().truncate()
                .text_size(px(11.5)).text_color(muted(0.58)).child(name.to_string_lossy().into_owned()))));
        if stage == RenderStage::Failed && s.data["render_job"].as_i64().is_some()
            && !self.chat_agent.runs.contains_key(&sid) {
            let step = s.id;
            if self.chat_agent.retrying.contains(&(sid, job, step)) {
                row = row.child(ui::spinner(16., rgb(tokens::ACCENT)));
            } else {
                row = row.child(crate::decisions::button("retry-video", "Retry", true)
                    .child(ui::icon("refresh-cw", 14., rgb(tokens::TEXT)))
                    .on_click(cx.listener(move |app, _, _, cx| app.retry_video(sid, job, step, cx))));
            }
        }
        if let Some(path) = ready {
            let target = PathBuf::from(path);
            let folder = target.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf);
            row = row.child(icon_action(SharedString::from(format!("video-open-{key}")), "play", "Open")
                .on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_path(&target))))
                .children(folder.map(|path| icon_action(SharedString::from(format!("video-folder-{key}")), "folder-open", "Show in folder")
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_path(&path)))));
        }
        let Some(revision) = s.data["revision"].as_str() else { return row.into_any_element() };
        let mut panel = div().flex().flex_col().gap_2().min_w_0().w_full().child(row);
        let canvas = &s.data["canvas"];
        let mut actions = div().flex().items_center().flex_wrap().gap_2()
            .child(div().text_size(px(11.)).text_color(muted(0.74))
                .child(format!("{} × {}  ·  {} fps  ·  v{}", canvas["width"], canvas["height"], canvas["fps"].as_str().unwrap_or("30"), revision)));
        if stage == RenderStage::Storyboard && !self.typing && self.input.text.is_empty() && self.media.selected.is_empty() {
            let command = format!("/render {revision}");
            actions = actions.child(pill_button(format!("export-{key}").into(), "icons/play.svg", "Render", true)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !app.typing && app.current == sid && app.input.text.is_empty() && app.media.selected.is_empty() {
                        app.input.insert(&command);
                        app.submit(cx);
                    }
                })));
        }
        if let Some(parent) = s.data["parent"].as_str() {
            let context = format!("Restore video revision {parent}.");
            actions = actions.child(pill_button(format!("parent-{key}").into(), "icons/refresh-cw.svg", "Restore previous", false)
                .on_click(cx.listener(move |app, _, _, cx| { app.append_chat_context(&context); cx.notify(); })));
        }
        panel = panel.child(actions);
        let frames = s.data["review"]["frames"].as_array().map(Vec::as_slice).unwrap_or_default();
        let mut strip = div().id(SharedString::from(format!("board-{key}"))).flex().gap_2().min_w_0().w_full().overflow_x_scroll();
        if let Some(shots) = s.data["storyboard"].as_array() {
            for (i, shot) in shots.iter().enumerate() {
                let id = shot["id"].as_str().unwrap_or("");
                let title = shot["title"].as_str().unwrap_or(id);
                let start = shot["start"].as_f64().unwrap_or(0.);
                let length = shot["duration"].as_f64().unwrap_or(0.);
                let middle = start + length / 2.;
                let still = frames.iter().find(|f| f["at"].as_f64().is_some_and(|t| (t-middle).abs()<0.002))
                    .and_then(|f| f["path"].as_str()).map(PathBuf::from);
                let context = format!("Video revision {revision}, scene {id}: ");
                strip = strip.child(div().id(SharedString::from(format!("shot-{key}-{i}")))
                    .tab_index(0).aria_label(format!("Edit {title}")).cursor_pointer().flex_none()
                    .w(px(132.)).flex().flex_col().gap_1().p_1().rounded(px(12.))
                    .bg(ui::wash(0x302439,0x16141d)).border_1().border_color(hex_a(hue,0x45))
                    .hover(|v|v.border_color(rgb(tokens::ACCENT)))
                    .child(div().rounded(px(8.)).overflow_hidden().h(px(88.)).bg(rgb(0x100e17))
                        .flex().items_center().justify_center()
                        .children(still.map(|p|img(p).size_full().object_fit(ObjectFit::Contain)))
                        .children(frames.is_empty().then(||ui::icon("clapperboard",22.,rgb(hue)))))
                    .child(div().px_1().truncate().text_size(px(12.)).child(format!("{:02}   {title}",i+1)))
                    .child(div().px_1().text_size(px(11.)).text_color(muted(0.7)).child(format!("{start:.1}s   ·   {length:.1}s   ·   Edit")))
                    .on_click(cx.listener(move |app,_,_,cx|{app.append_chat_context(&context);cx.notify();})));
            }
            panel = panel.child(strip);
        } else if !frames.is_empty() {
            for frame in frames {
                if let Some(path) = frame["path"].as_str() {
                    strip = strip.child(img(PathBuf::from(path)).w(px(88.)).h(px(88.)).flex_none().object_fit(ObjectFit::Contain));
                }
            }
            panel = panel.child(strip);
        }
        for warning in s.data["review"]["warnings"].as_array().into_iter().flatten().filter_map(|w|w.as_str()).take(2) {
            panel = panel.child(div().text_size(px(12.)).text_color(rgb(tokens::PEACH)).child(warning.to_owned()));
        }
        if let Some(level) = s.data["measured"]["levels"]["peak_db"].as_f64() {
            let label = if level <= -60. { "Nearly silent" } else if level >= -0.1 { "Check headroom" } else { "Audio peak" };
            panel = panel.child(div().text_size(px(11.)).text_color(muted(0.75)).child(format!("{label}  ·  {level:.1} dBFS")));
        }
        panel.into_any_element()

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
