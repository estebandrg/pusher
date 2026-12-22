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

const CALL: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(700);
/// 700 ms × 3000 ≈ 35 minutes: a long loop plus a long render, then give up.
const POLL_CAP: usize = 3000;
const TOLERATED_ERRORS: usize = 5;
/// Confirming runs the action (it may talk to a network): longer than a poll.
const DECIDE: Duration = Duration::from_secs(60);

/// Time a video step has spent in its current render stage.
pub(crate) struct Clock {
    pub stage: am::RenderStage,
    pub since: Instant,
    pub first_seen: Instant,
    pub total: Option<Duration>,
}

/// The agent run of one chat session (the latest one).
pub(crate) struct AgentRun {
    pub job: Option<i64>,
    pub run: Run,
    pub started: Instant,
    pub finished_after: Option<Duration>,
    pub clocks: HashMap<i64, Clock>,
}

impl AgentRun {
    pub fn new() -> Self {
        Self {
            job: None,
            run: Run { state: RunState::Running, reply: None, error: None, steps: Vec::new() },
            started: Instant::now(),
            finished_after: None,
            clocks: HashMap::new(),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.finished_after.unwrap_or_else(|| self.started.elapsed())
    }

    fn observe(&mut self) {
        let now = Instant::now();
        for s in self.run.steps.iter().filter(|s| s.tool == "create_video") {
            let stage = am::render_stage(s);
            let c = self.clocks.entry(s.id).or_insert(Clock { stage, since: now, first_seen: now, total: None });
            if c.stage != stage {
                c.stage = stage;
                c.since = now;
            }
            if stage.finished() && c.total.is_none() {
                c.total = Some(now.duration_since(c.first_seen));
            }
        }
    }
}

/// Everything the chat keeps about agent runs.
#[derive(Default)]
pub(crate) struct AgentState {
    pub runs: HashMap<u64, AgentRun>,
    /// Activity rows the owner expanded, keyed `"<session>-<job>"`.
    pub expanded: HashSet<String>,
    /// Preview frame per rendered file; `None` when ffmpeg could not make one.
    pub thumbs: HashMap<String, Option<PathBuf>>,
    thumbing: HashSet<String>,
    /// Pending actions whose Confirmar / Cancelar was clicked and the daemon has not answered yet.
    pub deciding: HashSet<String>,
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
            "time_zone": time_zone(),
            "history": am::history(&earlier),
        });
        let media = am::media_paths(&media);
        if !media.is_empty() {
            body["media"] = json!(media);
        }
        if !accounts.is_empty() {
            body["accounts"] = json!(accounts.iter().take(am::MEDIA_MAX).map(|a| json!({"id": a.id, "handle": a.handle, "network": a.network})).collect::<Vec<_>>());
        }
        self.chat_agent.runs.insert(sid, AgentRun::new());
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
            let _ = this.update(cx, |app, cx| match started {
                Ok(job) => {
                    if let Some(r) = app.chat_agent.runs.get_mut(&sid) {
                        r.job = Some(job);
                    }
                    app.agent_poll(sid, job, true, cx);
                }
                Err(e) => {
                    app.chat_agent.runs.remove(&sid);
                    app.typing = false;
                    let text = if e.starts_with("connect") {
                        "The agent is unavailable. Try sending the message again shortly.".to_string()
                    } else {
                        format!("The agent could not start: {e}")
                    };
                    app.say_card(sid, text, None);
                    app.chat_scroll.scroll_to_bottom();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Poll `agent.get` until the run and its renders are over. `finalize`
    /// turns the end of the loop into the assistant message.
    fn agent_poll(&mut self, sid: u64, job: i64, finalize: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let (mut errors, mut finalized) = (0usize, !finalize);
            for _ in 0..POLL_CAP {
                cx.background_executor().timer(POLL).await;
                let c = client.clone();
                let got = cx.background_executor().spawn(async move { c.call("agent.get", &json!({ "job": job }), CALL) }).await;
                let more = this.update(cx, |app, cx| match got {
                    Ok(v) => {
                        errors = 0;
                        app.agent_apply(sid, job, am::parse_run(&v), finalize && !finalized, &mut finalized, cx)
                    }
                    Err(e) => {
                        errors += 1;
                        if errors >= TOLERATED_ERRORS {
                            if !finalized {
                                finalized = true;
                                app.agent_fail(sid, format!("The agent stopped answering: {e}"), cx);
                            }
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
                if !finalized {
                    app.agent_fail(sid, "The agent did not finish in 35 minutes.".into(), cx);
                }
            });
        })
        .detach();
    }

    fn agent_fail(&mut self, sid: u64, text: String, cx: &mut Context<Self>) {
        self.typing = false;
        if let Some(r) = self.chat_agent.runs.get_mut(&sid) {
            r.finished_after.get_or_insert_with(|| r.started.elapsed());
            r.run.state = RunState::Failed;
        }
        self.say_card(sid, text, None);
        self.chat_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Take one `agent.get` answer. Returns whether polling should continue.
    fn agent_apply(&mut self, sid: u64, job: i64, run: Run, finalize: bool, finalized: &mut bool, cx: &mut Context<Self>) -> bool {
        let Some(live) = self.chat_agent.runs.get_mut(&sid).filter(|r| r.job == Some(job)) else {
            return false; // a newer message replaced this run
        };
        if run.steps.is_empty() && !live.run.steps.is_empty() && run.state != RunState::Running {
            // The daemon restarted: only the job row is left. Keep what we showed.
            live.run.state = run.state;
            return false;
        }
        let grew = run.steps.len() != live.run.steps.len();
        live.run = run;
        live.observe();
        if live.run.state != RunState::Running && live.finished_after.is_none() {
            live.finished_after = Some(live.started.elapsed());
        }
        let (state, reply, error) = (live.run.state, live.run.reply.clone(), live.run.error.clone());
        let card = am::has_actions(&live.run.steps).then(|| am::snapshot(job, live.elapsed().as_secs_f32(), &live.run.steps));
        let pending = am::needs_polling(&live.run);
        if finalize && state != RunState::Running {
            *finalized = true;
            self.typing = false;
            let text = match (state, reply, error) {
                (RunState::Failed, _, e) => format!("The agent could not finish: {}", e.unwrap_or_else(|| "unknown error".into())),
                (_, Some(r), _) => r,
                (_, None, Some(e)) => e,
                _ => "Done.".to_string(),
            };
            self.say_card(sid, text, card.clone());
            self.chat_scroll.scroll_to_bottom();
        } else if grew {
            self.chat_scroll.scroll_to_bottom();
        }
        if !pending {
            if let Some(card) = card {
                self.store.set_card(sid, job, card);
                self.refresh_recent(cx); // a finished render joins "Recent videos"
            }
        }
        self.agent_make_thumbs(cx);
        cx.notify();
        pending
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
            let command = if confirm { "agent.confirm" } else { "agent.cancel" };
            let reply = cx.background_executor().spawn(async move { client.call(command, &body, DECIDE) }).await;
            let _ = this.update(cx, |app, cx| {
                app.chat_agent.deciding.remove(&id);
                let (state, note) = am::outcome(confirm, &reply);
                app.agent_decided(sid, job, step_id, state, note, cx);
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
            self.store.set_card(sid, job, am::decide_card(&card, step_id, state, note.clone()));
        }
        for m in self.messages.iter_mut().filter(|_| self.current == sid) {
            if let Some(card) = m.card.as_ref().filter(|c| c["job"] == job) {
                m.card = Some(am::decide_card(card, step_id, state, note.clone()));
                m.parsed = Default::default();
            }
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

    /// Opening a chat: resume following a render the snapshot left unfinished
    /// and make the preview frames of its finished videos.
    pub(crate) fn agent_resume(&mut self, cx: &mut Context<Self>) {
        let sid = self.current;
        let card = self.messages.iter().rev().find_map(|m| m.parsed().card.as_ref());
        if let Some(card) = card.filter(|c| am::steps_pending(&c.steps)) {
            if self.chat_agent.runs.get(&sid).is_none_or(|r| r.job != Some(card.job)) {
                let mut r = AgentRun::new();
                r.job = Some(card.job);
                r.run = Run { state: RunState::Done, reply: None, error: None, steps: card.steps.clone() };
                r.finished_after = Some(Duration::from_secs_f32(card.elapsed.max(0.0)));
                r.observe();
                self.chat_agent.runs.insert(sid, r);
                self.agent_poll(sid, card.job, false, cx);
            }
        }
        self.agent_make_thumbs(cx);
    }
}
