//! The chat talks to the agent: a message becomes `chat.agent`, the run is
//! polled with `agent.get` and shown live as activity and cards. When the loop
//! ends the reply becomes the assistant message (with a card snapshot, so a
//! reopened chat still shows the cards); polling goes on while a video renders.

use crate::agent_model::{self as am, Run, RunState};
use crate::chat_planner::time_zone;
use crate::store::now_secs;
use crate::{Message, PusherApp};
use gpui::Context;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[path = "render_tracking.rs"]
mod render_tracking;

const CALL: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(700);
/// 700 ms × 3000 ≈ 35 minutes: a long loop plus a long render, then give up.
const POLL_CAP: usize = 3000;
const TOLERATED_ERRORS: usize = 5;
/// Confirming runs the action (it may talk to a network): longer than a poll.
const DECIDE: Duration = Duration::from_secs(620);

/// Only the active reply lives here. Saved replies own their video state.
pub(crate) struct AgentRun {
    pub job: Option<i64>,
    pub stopping: bool,
    pub stop_error: bool,
    pub run: Run,
    started: Instant,
}

impl AgentRun {
    fn new() -> Self {
        Self {
            job: None,
            stopping: false,
            stop_error: false,
            run: Run { state: RunState::Running, reply: None, error: None, steps: Vec::new() },
            started: Instant::now(),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

fn agent_error(reason: &str) -> &'static str {
    if reason.contains("No model is assigned to Planner") {
        "Choose a Planner model in Models before sending a message."
    } else if reason.starts_with("media must be") {
        "An attachment is no longer available. Select it again and resend your message."
    } else if reason.starts_with("There is no such account") || reason.contains("not linked to this workspace") {
        "A mentioned account is unavailable in this workspace. Check Accounts and try again."
    } else if reason.starts_with("cannot create the renders folder") {
        "Pusher could not create the renders folder. Check that the workspace is writable."
    } else if ["connect:", "read:", "write:", "flush:", "empty reply"].iter().any(|prefix| reason.starts_with(prefix)) {
        "Pusher lost contact with the local service. Check your recent activity before trying again."
    } else if reason.contains("answer is not valid") {
        "The Planner returned an unreadable reply. Try rephrasing your request."
    } else {
        "The assistant could not complete this request. Check the Planner in Models and try again."
    }
}

/// Everything the chat keeps about agent runs.
#[derive(Default)]
pub(crate) struct AgentState {
    pub visual_picker: Option<u64>,
    pub quick_model: Option<(String, String)>,
    pub runs: HashMap<u64, AgentRun>,
    pub retrying: HashSet<(u64, i64, i64)>,
    retry_paths: HashMap<i64, crate::render_paths::RenderPaths>,
    watching: HashSet<render_tracking::RenderKey>,
    /// Activity rows the owner expanded, keyed `"<session>-<job>"`.
    pub expanded: HashSet<String>,
    /// Preview frame per rendered file; `None` when ffmpeg could not make one.
    pub thumbs: HashMap<String, Option<PathBuf>>,
    thumbing: HashSet<String>,
    /// Pending actions whose Confirmar / Cancelar was clicked and the daemon has not answered yet.
    pub deciding: HashSet<String>,
}

impl AgentState {
    pub fn load(dir: &std::path::Path) -> Self {
        let quick_model = std::fs::read(dir.join("quick-agent.json")).ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok()).flatten();
        Self { quick_model, ..Self::default() }
    }

    pub fn set_quick(&mut self, dir: &std::path::Path, model: Option<(String,String)>) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("quick-agent.json"), serde_json::to_vec(&model)?)?;
        self.quick_model = model;
        Ok(())
    }
}

#[test]
fn economical_choice_is_opt_in_and_persists_per_workspace() {
    let dir = std::env::temp_dir().join(format!("routing-test-{}",std::process::id()));
    let mut state = AgentState::load(&dir);
    assert!(state.quick_model.is_none());
    state.set_quick(&dir, Some(("claude".into(),"haiku".into()))).unwrap();
    assert_eq!(AgentState::load(&dir).quick_model, state.quick_model);
    assert!(AgentState::load(&dir.join("other")).quick_model.is_none());
    state.set_quick(&dir,None).unwrap();
    assert!(AgentState::load(&dir).quick_model.is_none());
    std::fs::remove_file(dir.join("quick-agent.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

impl PusherApp {
    fn say_card(&mut self, sid: u64, text: String, card: Option<serde_json::Value>) {
        self.store.push_card(sid, false, &text, card.clone(), now_secs());
        if self.current == sid {
            self.messages.push(Message { from_user: false, text: text.into(), born: Instant::now(), card, parsed: Default::default() });
        }
    }

    /// Send the message to the agent. `typing` stays on until the loop ends.
    pub(crate) fn agent_submit(&mut self, sid: u64, text: String, cx: &mut Context<Self>) {
        self.agent_submit_media(sid, text, Vec::new(), Vec::new(), cx);
    }

    /// Like `agent_submit`, with the files the owner picked in the Media library:
    /// they go to the daemon as `media` (existing absolute paths, at most 20).
    /// `accounts` are the ones the owner mentioned with `@`: they go as `accounts: [{id, handle, network}]`.
    pub(crate) fn agent_submit_media(&mut self, sid: u64, text: String, media: Vec<PathBuf>, accounts: Vec<crate::mentions::Account>, cx: &mut Context<Self>) {
        // Earlier turns, without the opening greeting and without the message just sent.
        let mut earlier: Vec<(bool, String)> = self
            .store
            .get(sid)
            .map(|s| s.messages.iter().map(|m| (m.from_user, m.text.clone())).collect())
            .unwrap_or_default();
        earlier.pop();
        earlier.retain(|(user, t)| *user || !crate::is_greeting(t));
        let mut body = json!({
            "message": am::clip_message(&text),
            "visual_mode": self.store.visual_mode(sid).key(),
            "time_zone": time_zone(),
            "history": am::history(&earlier),
        });
        if let Some((provider, model)) = &self.chat_agent.quick_model {
            body["quick_model"] = json!({"provider":provider,"model":model});
        }
        let media = am::media_paths(&media);
        if !media.is_empty() {
            body["media"] = json!(media);
        }
        if !accounts.is_empty() {
            body["accounts"] = json!(accounts.iter().take(am::MEDIA_MAX).map(|a| json!({"id": a.id, "handle": a.handle, "network": a.network})).collect::<Vec<_>>());
        }
        self.chat_agent.visual_picker = None;
        let run = AgentRun::new();
        let started_at = run.started;
        self.chat_agent.runs.insert(sid, run);
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let renders = client.root.join("renders");
            let mut body = body;
            body["renders_dir"] = renders.to_string_lossy().into_owned().into();
            let c = client.clone();
            let started = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(&renders).map_err(|e| format!("cannot create the renders folder: {e}"))?;
                    c.call("chat.agent", &body, CALL)
                })
                .await
                .and_then(|v| v["job"].as_i64().ok_or_else(|| "The daemon did not return a job.".to_string()));
            let _ = this.update(cx, |app, cx| {
                let Some(r) = app.chat_agent.runs.get_mut(&sid).filter(|r| r.started == started_at) else { return };
                match started {
                    Ok(job) => {
                        r.job = Some(job);
                        if r.stopping { app.request_stop(sid, job, cx); }
                        app.agent_poll(sid, job, cx);
                    }
                    Err(e) => {
                        app.chat_agent.runs.remove(&sid);
                        app.typing = false;
                        app.say_card(sid, agent_error(&e).into(), None);
                        if app.current == sid {
                            app.chat_scroll.scroll_to_bottom();
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn stop_chat(&mut self, cx: &mut Context<Self>) {
        let sid = self.current;
        let Some(r) = self.chat_agent.runs.get_mut(&sid) else { return };
        if r.stopping { return; }
        r.stopping = true;
        r.stop_error = false;
        // The submit response may not yet contain the daemon's job id.
        if let Some(job) = r.job { self.request_stop(sid, job, cx); }
        cx.notify();
    }

    fn request_stop(&self, sid: u64, job: i64, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                client.call("agent.stop", &json!({"job":job}), CALL)
            }).await;
            if result.is_err() {
                let _ = this.update(cx, |app, cx| {
                    if let Some(r) = app.chat_agent.runs.get_mut(&sid).filter(|r| r.job == Some(job)) {
                        r.stopping = false;
                        r.stop_error = true;
                        cx.notify();
                    }
                });
            }
        }).detach();
    }

    /// Only poll the agent until it replies. Video jobs have their own lifetime.
    fn agent_poll(&mut self, sid: u64, job: i64, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let mut errors = 0;
            for _ in 0..POLL_CAP {
                cx.background_executor().timer(POLL).await;
                let c = client.clone();
                let got = cx.background_executor().spawn(async move { c.call("agent.get", &json!({ "job": job }), CALL) }).await;
                let more = this.update(cx, |app, cx| match got {
                    Ok(v) => {
                        errors = 0;
                        app.agent_apply(sid, job, am::parse_run(&v), cx)
                    }
                    Err(_) => {
                        errors += 1;
                        if errors >= TOLERATED_ERRORS {
                            app.agent_finish(sid, job, "Pusher lost contact with the assistant. Check your recent activity before trying again.".into(), cx);
                            return false;
                        }
                        true
                    }
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |app, cx| {
                app.agent_finish(sid, job, "The assistant did not finish in 35 minutes. Check your recent activity before trying again.".into(), cx);
            });
        })
        .detach();
    }

    fn agent_apply(&mut self, sid: u64, job: i64, mut run: Run, cx: &mut Context<Self>) -> bool {
        let Some(live) = self.chat_agent.runs.get_mut(&sid).filter(|r| r.job == Some(job)) else {
            return false;
        };
        // A restarted daemon knows the agent job but has lost its in-memory steps.
        // Preserve the last known render IDs so their durable status can be checked.
        let grew = run.steps.len() > live.run.steps.len();
        if run.steps.is_empty() {
            run.steps = std::mem::take(&mut live.run.steps);
        }
        live.run = run;
        if live.run.state == RunState::Running {
            if grew && self.current == sid {
                self.chat_scroll.scroll_to_bottom();
            }
            self.agent_make_thumbs(cx);
            cx.notify();
            return true;
        }
        let text = match (live.run.state, live.run.reply.take(), live.run.error.as_deref()) {
            (RunState::Failed, _, e) => agent_error(e.unwrap_or_default()).into(),
            (_, Some(reply), _) => reply,
            (_, None, Some(e)) => agent_error(e).into(),
            _ => "The assistant finished, but its reply is unavailable.".into(),
        };
        self.agent_finish(sid, job, text, cx);
        false
    }

    fn agent_finish(&mut self, sid: u64, job: i64, text: String, cx: &mut Context<Self>) {
        let Some(live) = self.chat_agent.runs.get(&sid).filter(|r| r.job == Some(job)) else {
            return;
        };
        let card = am::has_actions(&live.run.steps).then(|| am::snapshot(job, live.elapsed().as_secs_f32(), &live.run.steps));
        if live.run.steps.iter().any(|s| matches!(am::command(s).as_str(), "sound.create" | "music.create" | "voice.create" | "variant.voiceover")
            || s.data["voice"]["made"] == true) {
            self.mention.fetched = false;
            self.refresh_media(cx);
        }
        self.chat_agent.runs.remove(&sid);
        self.typing = false;
        self.say_card(sid, text, card.clone());
        if let Some(card) = card {
            self.track_reply(sid, &card, cx);
            self.refresh_recent(cx);
        }
        if self.current == sid {
            self.chat_scroll.scroll_to_bottom();
        }
        self.agent_make_thumbs(cx);
        cx.notify();
    }

    /// The owner's click on a pending action's card: the daemon runs it (`agent.confirm`) or drops it
    /// (`agent.cancel`), once; the card then shows what became of it.
    pub(crate) fn agent_decide(&mut self, sid: u64, job: i64, step_id: i64, id: String, confirm: bool, cx: &mut Context<Self>) {
        if !self.chat_agent.deciding.insert(id.clone()) {
            return; // a second click while the first is on its way
        }
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let body = json!({ "id": id });
            let workspace = client.local_dir();
            let command = if confirm { "agent.confirm" } else { "agent.cancel" };
            let reply = cx.background_executor().spawn(async move { client.call(command, &body, DECIDE) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.client.local_dir() != workspace { return; }
                app.chat_agent.deciding.remove(&id);
                if reply.as_ref().is_ok_and(|v| v["result"]["file"].is_string()) {
                    app.mention.fetched = false;
                    app.refresh_media(cx);
                }
                let (state, note) = am::outcome(confirm, &reply);
                app.agent_decided(sid, job, step_id, state, note, cx);
                if let Ok(answer) = &reply {
                    let source = &answer["result"];
                    if source["source"] == "youtube" && let Some(file) = source["file"].as_str() {
                        app.say_card(sid, format!("Imported `{file}` into Media. Send “Continue” to edit this clip with your original brief."), None);
                        if app.current == sid { app.chat_scroll.scroll_to_bottom(); }
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Write a decision into the live run, the open conversation and the saved card.
    fn agent_decided(&mut self, sid: u64, job: i64, step_id: i64, state: am::PendingState, note: Option<String>, cx: &mut Context<Self>) {
        if let Some(live) = self.chat_agent.runs.get_mut(&sid).filter(|r| r.job == Some(job)) {
            if let Some(step) = live.run.steps.iter_mut().find(|s| s.id == step_id) {
                am::decide(step, state, note.clone());
            }
        }
        let saved = self.store.get(sid).and_then(|s| s.messages.iter().rev().find_map(|m| m.card.clone().filter(|c| c["job"] == job)));
        if let Some(card) = saved {
            let updated = am::decide_card(&card, step_id, state, note);
            render_tracking::replace_card(&mut self.store, &mut self.messages, self.current, sid, job, updated);
        }
        cx.notify();
    }

    /// Frames for every finished video of the live runs and of the open chat.
    pub(crate) fn agent_make_thumbs(&mut self, cx: &mut Context<Self>) {
        let mut wanted: Vec<String> = Vec::new();
        let mut collect = |steps: &[am::Step]| {
            for s in steps.iter().filter(|s| s.tool == "create_video" && am::render_stage(s) == am::RenderStage::Ready) {
                if let Some(out) = s.data["output"].as_str().filter(|o| !o.is_empty()) {
                    wanted.push(out.to_owned());
                }
            }
        };
        for r in self.chat_agent.runs.values() {
            collect(&r.run.steps);
        }
        for m in &self.messages {
            if let Some(card) = m.parsed().card.as_ref() {
                collect(&card.steps);
            }
        }
        let st = &mut self.chat_agent;
        wanted.retain(|o| !st.thumbs.contains_key(o) && !st.thumbing.contains(o));
        wanted.sort();
        wanted.dedup();
        if wanted.is_empty() {
            return;
        }
        st.thumbing.extend(wanted.iter().cloned());
        let dir = self.client.local_dir().join("thumbs");
        cx.spawn(async move |this, cx| {
            for output in wanted {
                let (d, src) = (dir.clone(), PathBuf::from(&output));
                let made = cx.background_executor().spawn(async move { crate::thumbs::ensure(&d, &src) }).await;
                let ok = this.update(cx, |app, cx| {
                    app.chat_agent.thumbing.remove(&output);
                    app.chat_agent.thumbs.insert(output, made.ok());
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}
