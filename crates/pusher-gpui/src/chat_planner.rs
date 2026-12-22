//! The chat talks to the Planner: a message becomes `chat.plan`, the reply is
//! shown as the assistant's answer, and the proposed slots wait in a card for
//! the owner to accept. Nothing is scheduled until the owner says so.

use crate::decisions::button;
use crate::planner_model::{self, Plan};
use crate::studio::{Tone, chip_button, note};
use crate::tokens::{self, hex_a, muted};
use crate::store::now_secs;
use crate::{Message, PusherApp};
use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, div, prelude::*, px, rgb};
use serde_json::json;
use std::time::{Duration, Instant};

#[allow(dead_code)] // the planner flow is kept, but chat now goes through the agent
const CALL: Duration = Duration::from_secs(10);

/// The plan offered in one chat session.
pub(crate) struct ChatPlan {
    pub job: i64,
    pub plan: Plan,
    pub chosen: Vec<usize>,
    pub status: Option<(Tone, String)>,
    pub busy: bool,
}

pub(crate) fn time_zone() -> String {
    jiff::tz::TimeZone::system().iana_name().unwrap_or("UTC").to_owned()
}

impl PusherApp {
    fn say(&mut self, sid: u64, text: String) {
        self.store.push(sid, false, &text, now_secs());
        if self.current == sid {
            self.messages.push(Message { from_user: false, text: text.into(), born: Instant::now(), card: None, parsed: Default::default() });
        }
    }

    /// Ask the Planner. The typing indicator stays on until it answers.
    #[allow(dead_code)]
    pub(crate) fn plan_submit(&mut self, sid: u64, text: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let c = client.clone();
            let body = json!({ "message": text, "time_zone": time_zone() });
            let started = cx.background_executor().spawn(async move { c.call("chat.plan", &body, CALL) }).await;
            let outcome: Result<(i64, Plan), String> = match started.and_then(|v| v["job"].as_i64().ok_or_else(|| "The daemon did not return a job.".to_string())) {
                Err(e) => Err(e),
                Ok(job) => {
                    let mut result = Err("The planner did not answer in 10 minutes.".to_string());
                    for _ in 0..400 {
                        cx.background_executor().timer(Duration::from_millis(1500)).await;
                        let c = client.clone();
                        let state = cx.background_executor().spawn(async move { c.call("ai.job", &json!({ "id": job }), CALL) }).await;
                        match state {
                            Ok(j) if j["state"] == "done" => {
                                let c = client.clone();
                                let got = cx.background_executor().spawn(async move { c.call("plan.get", &json!({ "job": job }), CALL) }).await;
                                result = got.map(|v| (job, planner_model::parse_plan(&v)));
                                break;
                            }
                            Ok(j) if j["state"] == "failed" => {
                                result = Err(j["error"].as_str().unwrap_or("The planner failed.").to_owned());
                                break;
                            }
                            Ok(_) => {}
                            Err(e) => {
                                result = Err(e);
                                break;
                            }
                        }
                    }
                    result
                }
            };
            let _ = this.update(cx, |app, cx| {
                app.typing = false;
                match outcome {
                    Ok((job, plan)) => {
                        let reply = if plan.reply.trim().is_empty() { planner_model::summary(&plan) } else { plan.reply.clone() };
                        app.say(sid, reply);
                        if !plan.proposals.is_empty() {
                            // Everything that passed the checks starts selected; the owner can untick.
                            let chosen = plan.proposals.iter().filter(|p| p.ok).map(|p| p.index).collect();
                            app.chat_plans.insert(sid, ChatPlan { job, plan, chosen, status: None, busy: false });
                        }
                    }
                    Err(e) if e.starts_with("connect") => app.say(sid, "The planner is unavailable. Try sending the message again shortly.".into()),
                    Err(e) => app.say(sid, format!("The planner could not answer: {e}")),
                }
                app.chat_scroll.scroll_to_bottom();
                cx.notify();
            });
        })
        .detach();
    }

    fn plan_accept(&mut self, sid: u64, cx: &mut Context<Self>) {
        let Some(p) = self.chat_plans.get_mut(&sid) else { return };
        let indexes = planner_model::acceptable(&p.plan, &p.chosen);
        if indexes.is_empty() {
            p.status = Some((Tone::Bad, "Choose at least one slot that passed the checks.".into()));
            cx.notify();
            return;
        }
        p.busy = true;
        let (job, client) = (p.job, self.client.clone());
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("plan.accept", &json!({ "job": job, "indexes": indexes }), Duration::from_secs(60)) }).await;
            let _ = this.update(cx, |app, cx| {
                let message = match reply {
                    Ok(v) => {
                        let results = planner_model::parse_accept(&v);
                        let done = results.iter().filter(|r| r.ok).count();
                        let failed: Vec<String> = results.iter().filter(|r| !r.ok).map(|r| format!("#{}: {}", r.index + 1, r.reason.clone().unwrap_or_default())).collect();
                        if failed.is_empty() {
                            app.chat_plans.remove(&sid);
                            format!("Scheduled {done} slot(s). They are in the Calendar; Pusher renders each one ahead of time.")
                        } else {
                            if let Some(p) = app.chat_plans.get_mut(&sid) {
                                p.busy = false;
                                p.status = Some((Tone::Bad, failed.join("\n")));
                            }
                            format!("Scheduled {done} slot(s); {} could not be scheduled.", failed.len())
                        }
                    }
                    Err(e) => {
                        if let Some(p) = app.chat_plans.get_mut(&sid) {
                            p.busy = false;
                            p.status = Some((Tone::Bad, e.clone()));
                        }
                        format!("Nothing was scheduled: {e}")
                    }
                };
                app.say(sid, message);
                app.chat_scroll.scroll_to_bottom();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The card under the conversation with the slots the Planner proposed.
    pub(crate) fn plan_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let sid = self.current;
        let p = self.chat_plans.get(&sid)?;
        let rows: Vec<_> = p.plan.proposals.iter().map(|x| {
            let i = x.index;
            let on = p.chosen.contains(&i);
            let line = format!("{} · {} · {}", x.variant_title, x.account, x.local);
            if x.ok {
                div().flex().flex_col().gap(px(2.0)).child(chip_button(SharedString::from(format!("plan-{sid}-{i}")), format!("{}{line}", if on { "✓ " } else { "" }), on, tokens::MINT).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    if let Some(p) = app.chat_plans.get_mut(&app.current) {
                        match p.chosen.iter().position(|c| *c == i) {
                            Some(k) => {
                                p.chosen.remove(k);
                            }
                            None => p.chosen.push(i),
                        }
                    }
                    cx.notify();
                })))
            } else {
                div().flex().flex_col().gap(px(2.0)).child(div().text_size(px(12.5)).text_color(muted(0.55)).child(format!("✗ {line}"))).children(x.reason.clone().map(|r| note(Tone::Bad, &r)))
            }
        }).collect();
        let can = !p.busy && !planner_model::acceptable(&p.plan, &p.chosen).is_empty();
        Some(
            div().flex().flex_col().gap(px(8.0)).p(px(12.0)).rounded_lg().border_1().border_color(hex_a(tokens::ACCENT, 0x55)).bg(hex_a(tokens::ACCENT, 0x0c))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child("Proposed schedule"))
                .child(div().text_size(px(12.0)).text_color(muted(0.65)).child(planner_model::summary(&p.plan)))
                .children(rows)
                .children(p.status.clone().map(|(t, m)| note(t, &m)))
                .child(div().flex().gap(px(8.0))
                    .child(button(SharedString::from(format!("plan-accept-{sid}")), if p.busy { "Scheduling…" } else { "Schedule selected" }, true).opacity(if can { 1.0 } else { 0.5 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.plan_accept(sid, cx))))
                    .child(crate::decisions::icon_action(SharedString::from(format!("plan-dismiss-{sid}")), "x", "Dismiss proposal").on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.chat_plans.remove(&sid);
                        cx.notify();
                    }))))
                .child(div().text_size(px(11.0)).text_color(rgb(tokens::LABEL)).child("Videos are rendered before their time. Whether each one is posted automatically is decided when it is scheduled; by default you publish it yourself.")),
        )
    }
}
