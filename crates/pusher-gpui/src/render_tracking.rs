//! A reply is complete before its renders are. Only the durable render job
//! identifies a video after the agent has moved on or the daemon has restarted.

use super::{POLL, POLL_CAP, TOLERATED_ERRORS};
use crate::{Message, PusherApp, agent_model as am, store::Store};
use gpui::Context;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct RenderKey {
    workspace: i64,
    sid: u64,
    job: i64,
    step: i64,
    render: Option<i64>,
}

fn pending(step: &am::Step) -> bool {
    step.tool == "create_video" && step.status != am::StepStatus::Failed
        && (!am::render_stage(step).finished() || step.data["render_state"] == "unavailable")
}

fn resumable(messages: &[Message]) -> impl Iterator<Item = &am::Card> {
    messages.iter().filter_map(|m| m.parsed().card.as_ref()).filter(|c| c.steps.iter().any(pending))
}

fn keys(workspace: i64, sid: u64, card: &am::Card) -> impl Iterator<Item = RenderKey> + '_ {
    card.steps.iter().filter(|s| pending(s)).map(move |step| RenderKey {
        workspace, sid, job: card.job, step: step.id,
        render: step.data["render_job"].as_i64().filter(|id| *id > 0),
    })
}

pub(super) fn replace_card(store: &mut Store, messages: &mut [Message], current: u64, sid: u64, job: i64, card: Value) {
    if current == sid {
        if let Some(m) = messages.iter_mut().rev().find(|m| m.card.as_ref().is_some_and(|c| c["job"] == job)) {
            m.card = Some(card.clone());
            m.parsed = Default::default();
        }
    }
    store.set_card(sid, job, card);
}

#[derive(Debug, PartialEq)]
enum Report {
    Queued,
    Rendering,
    Ready,
    Failed(String),
    Unavailable,
}

impl Report {
    // An RPC error is not a render failure. Retry transient failures, then
    // show an unavailable status that can be checked again on the next open.
    fn parse(reply: &str) -> Option<Self> {
        match reply {
            "queued" => Some(Self::Queued),
            "rendering" => Some(Self::Rendering),
            "ready" => Some(Self::Ready),
            "unknown" => Some(Self::Unavailable),
            "failed" => Some(Self::Failed(String::new())),
            _ => reply.strip_prefix("failed: ").map(|e| Self::Failed(e.to_owned())),
        }
    }

    fn state(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Rendering => "rendering",
            Self::Ready => "ready",
            Self::Failed(_) => "failed",
            Self::Unavailable => "unavailable",
        }
    }
}

impl RenderKey {
    /// Re-read the current card rather than replaying the snapshot from the
    /// start of the poll: other renders and owner decisions can have changed.
    /// None means the target was removed, replaced or already finished.
    fn apply(self, workspace: i64, store: &mut Store, current: u64, messages: &mut [Message], report: &Report) -> Option<bool> {
        if self.workspace != workspace {
            return None;
        }
        let card = store.get(self.sid)?.messages.iter().rev().filter_map(|m| m.card.as_ref()).find(|c| c["job"] == self.job)?;
        let steps = card["steps"].as_array()?;
        let index = steps.iter().position(|s| s["id"] == self.step)?;
        let step = am::parse_step(&steps[index]);
        if !pending(&step) || step.data["render_job"].as_i64().filter(|id| *id > 0) != self.render {
            return None;
        }
        if step.data["render_state"] == report.state() {
            return Some(false);
        }
        let mut updated = card.clone();
        let data = &mut updated["steps"][index]["data"];
        if !data.is_object() {
            *data = json!({});
        }
        data["render_state"] = report.state().into();
        data["render_error"] = match report {
            Report::Failed(e) => json!(e),
            _ => Value::Null,
        };
        replace_card(store, messages, current, self.sid, self.job, updated);
        Some(true)
    }
}

impl PusherApp {
    pub(crate) fn agent_resume(&mut self, cx: &mut Context<Self>) {
        let pending: Vec<_> = resumable(&self.messages).flat_map(|card| keys(self.client.workspace, self.current, card)).collect();
        for key in pending {
            self.watch_render(key, cx);
        }
        self.agent_make_thumbs(cx);
    }

    pub(super) fn track_reply(&mut self, sid: u64, card: &Value, cx: &mut Context<Self>) {
        if let Some(card) = am::parse_card(card) {
            for key in keys(self.client.workspace, sid, &card) {
                self.watch_render(key, cx);
            }
        }
    }

    fn watch_render(&mut self, key: RenderKey, cx: &mut Context<Self>) {
        if !self.chat_agent.watching.insert(key) {
            return;
        }
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let mut errors = 0;
            for attempt in 1..=POLL_CAP {
                if attempt > 1 {
                    cx.background_executor().timer(POLL).await;
                }
                let report = if let Some(id) = key.render {
                    let c = client.clone();
                    let reply = cx.background_executor().spawn(async move { c.status(id) }).await;
                    reply.ok().and_then(|s| Report::parse(&s))
                } else {
                    Some(Report::Unavailable)
                };
                let report = match report {
                    Some(Report::Queued | Report::Rendering) if attempt == POLL_CAP => Report::Unavailable,
                    Some(report) => {
                        errors = 0;
                        report
                    }
                    None => {
                        errors += 1;
                        if errors < TOLERATED_ERRORS && attempt < POLL_CAP {
                            continue;
                        }
                        Report::Unavailable
                    }
                };
                let again = this.update(cx, |app, cx| {
                    let changed = key.apply(app.client.workspace, &mut app.store, app.current, &mut app.messages, &report);
                    let again = changed.is_some() && matches!(report, Report::Queued | Report::Rendering);
                    if !again {
                        app.chat_agent.watching.remove(&key);
                        if matches!(report, Report::Ready | Report::Failed(_)) && let Some(paths) = key.render.and_then(|id| app.chat_agent.retry_paths.remove(&id)) { paths.cleanup(); }
                    }
                    if changed == Some(true) {
                        if report == Report::Ready {
                            app.agent_make_thumbs(cx);
                            app.refresh_recent(cx);
                        }
                        cx.notify();
                    }
                    again
                });
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        }).detach();
    }
}

fn retry_target(store: &Store, sid: u64, job: i64, step: i64) -> Option<(Value, usize)> {
    let card = store.get(sid)?.messages.iter().rev().filter_map(|m| m.card.as_ref()).find(|c| c["job"] == job)?;
    let index = card["steps"].as_array()?.iter().position(|s| s["id"] == step)?;
    let s = am::parse_step(&card["steps"][index]);
    (s.tool == "create_video" && am::render_stage(&s) == am::RenderStage::Failed
        && s.data["render_job"].as_i64().is_some()).then(|| (card.clone(), index))
}

impl PusherApp {
    pub(crate) fn retry_video(&mut self, sid: u64, job: i64, step: i64, cx: &mut Context<Self>) {
        let Some((card, index)) = retry_target(&self.store, sid, job, step) else { return };
        let data = &card["steps"][index]["data"];
        let Some(project) = data["project_dir"].as_str().map(std::path::PathBuf::from) else { return };
        let previous = data["render_job"].clone();
        let client = self.client.clone();
        let workspace = client.workspace;
        if !self.chat_agent.retrying.insert((sid, job, step)) { return; }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                let base = client.data_dir().join("agent-videos");
                if project.parent() != Some(&base)
                    || !project.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with(&format!("job-{job}-")))
                    || !project.join("index.html").is_file() {
                    return Err("The original composition is no longer available.".to_string());
                }
                let name = format!("agent-{job}-{step}-retry-{}.mp4", std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
                let paths = crate::render_paths::RenderPaths::new(project, client.root.join("renders"), name, true)
                    .map_err(|e| e.to_string())?;
                let reply = client.enqueue(paths.project.to_str().unwrap(), paths.output.to_str().unwrap())?;
                let Some(id) = reply.strip_prefix("ok ").and_then(|s| s.trim().parse::<i64>().ok()) else {
                    paths.cleanup();
                    return Err(reply);
                };
                Ok((id, paths))
            }).await;
            let _ = this.update(cx, |app, cx| {
                if workspace != app.client.workspace { return; }
                app.chat_agent.retrying.remove(&(sid, job, step));
                cx.notify();
                // Re-read after the RPC: a sibling card may have changed in the meantime.
                let Some((mut card, i)) = retry_target(&app.store, sid, job, step) else { return };
                let s = &mut card["steps"][i];
                if s["data"]["render_job"] != previous { return; }
                match result {
                    Ok((id, paths)) => {
                        s["status"] = json!("done");
                        s["detail"] = Value::Null;
                        s["data"]["render_job"] = json!(id);
                        s["data"]["output"] = json!(paths.actual_output);
                        s["data"]["render_state"] = json!("queued");
                        s["data"]["render_error"] = Value::Null;
                        app.chat_agent.retry_paths.insert(id, paths);
                    }
                    Err(e) => s["data"]["render_error"] = json!(e),
                }
                app.track_reply(sid, &card, cx);
                replace_card(&mut app.store, &mut app.messages, app.current, sid, job, card);
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn video(job: i64, render: i64, state: &str) -> Value {
        json!({"job":job, "elapsed":2.0, "steps":[
            {"id":2, "tool":"create_video", "status":"done", "title":"Demo", "data":{"render_job":render, "render_state":state}}
        ]})
    }

    #[test]
    fn chat_ux_retry_targets_only_the_failed_saved_step() {
        let (mut store, sid, _) = conversation();
        assert!(retry_target(&store, sid, 7, 2).is_none());
        store.set_card(sid, 7, video(7, 81, "failed"));
        let (card, index) = retry_target(&store, sid, 7, 2).unwrap();
        assert_eq!(card["steps"][index]["data"]["render_job"], 81);
        assert!(retry_target(&store, sid, 7, 3).is_none());
        assert!(retry_target(&store, sid, 9, 2).is_none());
    }

    fn conversation() -> (Store, u64, Vec<Message>) {
        // No disk writes: exercise the store and visible cache before enabling its saver.
        let mut store = Store::loading(Default::default());
        let sid = store.create("Hello", 1);
        store.push_card(sid, false, "First", Some(video(7, 81, "rendering")), 2);
        store.push_card(sid, false, "Second", Some(video(8, 82, "queued")), 3);
        store.push_card(sid, false, "Last", Some(video(9, 83, "ready")), 4);
        let messages = PusherApp::load_messages(&store, sid, Instant::now());
        (store, sid, messages)
    }

    #[test]
    fn reopening_finds_all_pending_turns_even_when_the_newest_video_is_ready() {
        let (_, _, messages) = conversation();
        let jobs: Vec<_> = resumable(&messages).map(|c| c.job).collect();
        assert_eq!(jobs, [7, 8]);
    }

    #[test]
    fn completion_updates_the_cached_reply_and_history_without_replacing_a_later_turn() {
        let (mut store, sid, mut messages) = conversation();
        let stage = |m: &Message| am::render_stage(&m.parsed().card.as_ref().unwrap().steps[0]);
        assert_eq!(stage(&messages[1]), am::RenderStage::Rendering);
        let key = keys(1, sid, messages[1].parsed().card.as_ref().unwrap()).next().unwrap();
        assert_eq!(key.render, Some(81));
        assert_eq!(key.apply(1, &mut store, sid, &mut messages, &Report::Ready), Some(true));
        assert_eq!(stage(&messages[1]), am::RenderStage::Ready);
        assert_eq!(stage(&messages[2]), am::RenderStage::Queued);
        assert_eq!(messages.len(), 4);
        let reopened = PusherApp::load_messages(&store, sid, Instant::now());
        assert_eq!(stage(&reopened[1]), am::RenderStage::Ready);
        assert_eq!(stage(&reopened[2]), am::RenderStage::Queued);
    }

    #[test]
    fn two_videos_in_one_reply_can_finish_in_reverse_order_and_reopen_with_distinct_results() {
        let mut store = Store::loading(Default::default());
        let sid = store.create("Hello", 1);
        let mut card = video(4, 90, "rendering");
        let mut second = video(4, 91, "queued")["steps"][0].take();
        second["id"] = json!(3);
        card["steps"].as_array_mut().unwrap().push(second);
        store.push_card(sid, false, "Videos", Some(card), 2);
        let mut messages = PusherApp::load_messages(&store, sid, Instant::now());
        let jobs: Vec<_> = keys(1, sid, messages[1].parsed().card.as_ref().unwrap()).collect();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[1].apply(1, &mut store, sid, &mut messages, &Report::Ready), Some(true));
        let failed = Report::Failed("Failed render".into());
        assert_eq!(jobs[0].apply(1, &mut store, sid, &mut messages, &failed), Some(true));
        let steps = &messages[1].parsed().card.as_ref().unwrap().steps;
        assert_eq!(am::render_stage(&steps[0]), am::RenderStage::Failed);
        assert_eq!(am::render_stage(&steps[1]), am::RenderStage::Ready);
        assert_eq!(jobs[1].apply(1, &mut store, sid, &mut messages, &Report::Queued), None);
        let reopened = PusherApp::load_messages(&store, sid, Instant::now());
        assert_eq!(resumable(&reopened).count(), 0);
        assert_eq!(reopened[1].card, messages[1].card);
    }

    #[test]
    fn a_late_status_cannot_cross_workspaces_overwrite_a_decision_or_revive_a_finished_video() {
        let (mut store, sid, mut messages) = conversation();
        let key = keys(1, sid, messages[1].parsed().card.as_ref().unwrap()).next().unwrap();
        let mut card = video(7, 81, "rendering");
        card["steps"].as_array_mut().unwrap().push(json!({
            "id": 3, "tool": "pusher", "status": "done",
            "data": {"pending": {"id": "action", "summary": "Publish", "state": "waiting"}}
        }));
        store.set_card(sid, 7, am::decide_card(&card, 3, am::PendingState::Cancelled, None));
        let wrong_id = RenderKey { render: Some(99), ..key };
        assert_eq!(wrong_id.apply(1, &mut store, sid, &mut messages, &Report::Ready), None);
        assert_eq!(key.apply(2, &mut store, sid, &mut messages, &Report::Ready), None);
        let other = store.create("Other", 5);
        let failure = Report::parse("failed: output unavailable").unwrap();
        assert_eq!(key.apply(1, &mut store, other, &mut messages, &failure), Some(true));
        assert_eq!(messages[1].card, Some(video(7, 81, "rendering")), "do not change the open conversation");
        assert_eq!(key.apply(1, &mut store, sid, &mut messages, &Report::Rendering), None);
        let reopened = PusherApp::load_messages(&store, sid, Instant::now());
        let steps = &reopened[1].parsed().card.as_ref().unwrap().steps;
        assert_eq!(am::render_stage(&steps[0]), am::RenderStage::Failed);
        assert_eq!(steps[0].data["render_error"], "output unavailable");
        assert_eq!(am::pending(&steps[1]).unwrap().state, am::PendingState::Cancelled);
        store.delete(sid);
        assert_eq!(key.apply(1, &mut store, sid, &mut messages, &Report::Ready), None);
        assert!(store.get(sid).is_none());
    }

    #[test]
    fn a_lost_render_status_is_not_success_or_failure_and_is_retried_on_reopen() {
        let (mut store, sid, mut messages) = conversation();
        assert_eq!(Report::parse("error: busy"), None);
        let key = keys(1, sid, messages[1].parsed().card.as_ref().unwrap()).next().unwrap();
        let unknown = Report::parse("unknown").unwrap();
        assert_eq!(key.apply(1, &mut store, sid, &mut messages, &unknown), Some(true));
        assert_eq!(messages[1].card.as_ref().unwrap()["steps"][0]["data"]["render_state"], "unavailable");
        let reopened = PusherApp::load_messages(&store, sid, Instant::now());
        assert_eq!(resumable(&reopened).flat_map(|c| keys(1, sid, c)).next(), Some(key));
        assert_eq!(key.apply(1, &mut store, sid, &mut messages, &Report::Ready), Some(true));
        assert_eq!(resumable(&messages).count(), 1);
    }

    #[test]
    fn a_configuration_hint_and_a_lost_connection_do_not_echo_internal_output() {
        use super::super::agent_error;
        assert!(agent_error("No model is assigned to Planner. Choose one in Models.").contains("Models"));
        assert!(agent_error("connect: /tmp/private.sock").contains("local service"));
        for raw in ["connect: /tmp/private.sock", "unreadable reply: {internal}", "model returned a diagnostic"] {
            assert!(!agent_error(raw).contains(raw));
        }
    }
}
