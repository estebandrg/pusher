//! Experiments in Metrics: what each comparison found, and what to do with it.

use crate::decisions::button;
use crate::*;
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(10);
/// How many variants "Write more like the winner" asks for.
const MORE: i64 = 3;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Experiment {
    id: i64,
    name: String,
    status: Status,
    /// "2 groups · 5 of 8 posts measured".
    progress: String,
    result: String,
    /// A finished comparison with a leader can be built on.
    leader: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Status {
    Running,
    Finished,
    Cancelled,
}

/// Running first, then the newest. An unreadable one is left out.
pub(crate) fn parse(reply: &Value) -> Vec<Experiment> {
    let mut all: Vec<Experiment> = reply["experiments"].as_array().into_iter().flatten().filter_map(one).collect();
    all.sort_by_key(|e| (e.status != Status::Running, std::cmp::Reverse(e.id)));
    all
}

fn one(v: &Value) -> Option<Experiment> {
    let status = match v["status"].as_str()? {
        "running" => Status::Running,
        "finished" => Status::Finished,
        "cancelled" => Status::Cancelled,
        _ => return None,
    };
    let metric = if v["metric"] == "engagement" { "engagement" } else { "views" };
    let verdict = &v["verdict"];
    let leader = verdict["leader"].as_str().map(str::to_owned);
    let result = match (status, &leader) {
        (Status::Cancelled, _) => "Cancelled. Nothing to compare.".into(),
        (_, Some(name)) => {
            let lift = (verdict["lift"].as_f64().unwrap_or(0.) * 100.).round() as i64;
            let sure = match verdict["confidence"].as_str() {
                Some("clear") => "Clear result.",
                Some("likely") => "Likely, not certain.",
                _ => "Too close to call.",
            };
            format!("“{name}” leads by {lift}% in {metric}. {sure}")
        }
        (Status::Running, None) => "Not enough numbers yet. Each post counts 24 hours after it goes out.".into(),
        (Status::Finished, None) => "No winner: too few posts were measured, or they tied.".into(),
    };
    Some(Experiment {
        id: v["id"].as_i64()?,
        name: v["name"].as_str()?.to_owned(),
        status,
        progress: format!("{} groups · {} of {} posts measured", v["arms"].as_i64()?, v["measured"].as_i64()?, v["posts"].as_i64()?),
        result,
        leader: leader.filter(|_| status == Status::Finished),
    })
}

#[derive(Default)]
pub(crate) struct Board {
    list: Vec<Experiment>,
    message: Option<(bool, String)>,
    /// The experiment whose cancellation waits for a second press.
    cancelling: Option<i64>,
    busy: bool,
}

impl PusherApp {
    pub(crate) fn load_experiments(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let workspace = client.workspace;
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("experiment.list", &json!({}), TIMEOUT) }).await;
            let _ = this.update(cx, |app, cx| {
                // The page already says when the service is away; keep the last list meanwhile.
                if let Ok(v) = reply
                    && app.client.workspace == workspace
                {
                    app.experiments.list = parse(&v);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn experiment_call(&mut self, name: &'static str, body: Value, done: impl FnOnce(&Value) -> String + 'static, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.experiments.busy, true) {
            return;
        }
        self.experiments.cancelling = None;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call(name, &body, TIMEOUT) }).await;
            let _ = this.update(cx, |app, cx| {
                app.experiments.busy = false;
                app.experiments.message = Some(match &reply {
                    Ok(v) => (true, done(v)),
                    Err(e) => (false, e.clone()),
                });
                app.load_experiments(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn experiments_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let board = &self.experiments;
        if board.list.is_empty() {
            return None;
        }
        let quiet = |text: String| div().text_size(px(12.)).text_color(muted(0.7)).child(text);
        let rows = board.list.iter().map(|e| {
            let id = e.id;
            let action = match (e.status, &e.leader) {
                (Status::Running, _) => {
                    let sure = board.cancelling == Some(id);
                    Some(button(SharedString::from(format!("experiment-cancel-{id}")), if sure { "Click again to cancel" } else { "Cancel" }, false)
                        .aria_label(format!("Cancel experiment {}. Uploads not rendered yet are cancelled.", e.name))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if app.experiments.cancelling == Some(id) {
                                app.experiment_call("experiment.cancel", json!({"id": id}), |v| {
                                    format!("Cancelled. {} planned uploads were taken out of the calendar.", v["cancelled"].as_i64().unwrap_or(0))
                                }, cx);
                            } else {
                                app.experiments.cancelling = Some(id);
                                cx.notify();
                            }
                        })))
                }
                (Status::Finished, Some(leader)) => {
                    Some(button(SharedString::from(format!("experiment-more-{id}")), format!("Write {MORE} more like it"), false)
                        .aria_label(format!("Write {MORE} new variants like {leader} with the Variant writer model"))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.experiment_call("experiment.promote", json!({"id": id, "count": MORE}), |_| {
                                format!("The Variant writer is working on {MORE} new variants. They will wait for your review in Flow.")
                            }, cx);
                        })))
                }
                _ => None,
            };
            div().flex().items_center().gap_2().min_w_0()
                .child(div().flex().flex_col().flex_1().min_w_0().gap(px(2.))
                    .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(e.name.clone()))
                    .child(div().text_size(px(12.5)).child(e.result.clone()))
                    .child(quiet(e.progress.clone())))
                .children(action.map(|b| b.opacity(if board.busy { 0.5 } else { 1. })))
        });
        Some(ui::glass_card().flex().flex_col().gap_3().p_3()
            .child(ui::section_header("activity", "Experiments", ""))
            .children(board.message.as_ref().map(|(good, text)| {
                div().text_size(px(12.)).text_color(rgb(if *good { tokens::MINT } else { tokens::PEACH })).child(text.clone())
            }))
            .children(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn experiment(id: i64, status: &str, metric: &str, verdict: Value) -> Value {
        json!({"id": id, "name": "Hooks", "metric": metric, "status": status, "arms": 2, "posts": 8, "measured": 5, "verdict": verdict})
    }
    fn only(status: &str, metric: &str, verdict: Value) -> Experiment {
        parse(&json!({"experiments": [experiment(1, status, metric, verdict)]})).remove(0)
    }
    fn led(confidence: &str) -> Value {
        json!({"leader": "Question", "lift": 0.625, "confidence": confidence})
    }
    fn open() -> Value {
        json!({"leader": null, "lift": null, "confidence": "inconclusive"})
    }

    #[test]
    fn a_result_is_told_with_how_sure_it_is() {
        let e = only("finished", "views", led("clear"));
        assert_eq!((e.result.as_str(), e.progress.as_str()), ("“Question” leads by 63% in views. Clear result.", "2 groups · 5 of 8 posts measured"));
        assert_eq!(only("finished", "engagement", led("likely")).result, "“Question” leads by 63% in engagement. Likely, not certain.");
        assert_eq!(only("finished", "views", led("inconclusive")).result, "“Question” leads by 63% in views. Too close to call.");
        assert!(only("finished", "views", open()).result.starts_with("No winner"));
        assert!(only("running", "views", open()).result.starts_with("Not enough numbers yet"));
        assert!(only("cancelled", "views", led("clear")).result.starts_with("Cancelled"));
    }

    #[test]
    fn only_a_finished_experiment_with_a_leader_can_be_built_on() {
        assert_eq!(only("finished", "views", led("likely")).leader.as_deref(), Some("Question"));
        for e in [only("running", "views", led("clear")), only("cancelled", "views", led("clear")), only("finished", "views", open())] {
            assert_eq!(e.leader, None);
        }
    }

    #[test]
    fn running_ones_come_first_then_the_newest_and_unreadable_ones_are_left_out() {
        let list = json!({"experiments": [experiment(1, "finished", "views", open()), {"id": 7}, experiment(2, "running", "views", open()), experiment(3, "finished", "views", open()), experiment(4, "paused", "views", open())]});
        assert_eq!(parse(&list).iter().map(|e| e.id).collect::<Vec<_>>(), [2, 3, 1]);
        assert!(parse(&json!({})).is_empty());
    }
}
