//! Experiments in Metrics: what each comparison found, and what to do with it.

use super::metrics::visibility;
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

/// What the verdict says, without a lift the daemon did not give.
fn sentence(status: Status, v: &Value) -> String {
    let metric = if v["metric"] == "engagement" { "engagement" } else { "views" };
    let verdict = &v["verdict"];
    match (status, verdict["leader"].as_str()) {
        (Status::Cancelled, _) => "Cancelled. Nothing to compare.".into(),
        (_, Some(name)) => {
            let lift = verdict["lift"].as_f64().map(|l| format!(" by {}%", (l * 100.).round() as i64)).unwrap_or_default();
            let sure = match verdict["confidence"].as_str() {
                Some("clear") => "Clear result.",
                Some("likely") => "Likely, not certain.",
                _ => "Too close to call.",
            };
            format!("“{name}” leads{lift} in {metric}. {sure}")
        }
        (Status::Running, None) => "Not enough numbers yet. Each post counts 24 hours after it goes out.".into(),
        (Status::Finished, None) => "No winner: too few posts were measured, or they tied.".into(),
    }
}

/// Running first, then the newest. An unreadable one is left out.
pub(crate) fn parse(reply: &Value) -> Vec<Experiment> {
    let mut all: Vec<Experiment> = reply["experiments"].as_array().into_iter().flatten().filter_map(one).collect();
    all.sort_by_key(|e| (e.status != Status::Running, std::cmp::Reverse(e.id)));
    all
}

fn status(v: &Value) -> Option<Status> {
    match v["status"].as_str()? {
        "running" => Some(Status::Running),
        "finished" => Some(Status::Finished),
        "cancelled" => Some(Status::Cancelled),
        _ => None,
    }
}

fn one(v: &Value) -> Option<Experiment> {
    let status = status(v)?;
    let leader = v["verdict"]["leader"].as_str().map(str::to_owned);
    let result = sentence(status, v);
    Some(Experiment {
        id: v["id"].as_i64()?,
        name: v["name"].as_str()?.to_owned(),
        status,
        progress: format!("{} groups · {} of {} posts measured", v["arms"].as_i64()?, v["measured"].as_i64()?, v["posts"].as_i64()?),
        result,
        leader: leader.filter(|_| status == Status::Finished),
    })
}

#[derive(Debug, Clone, PartialEq)]
struct Detail {
    result: String,
    /// The daemon's own explanation of a missing winner or lift.
    reason: Option<String>,
    arms: Vec<Arm>,
}

#[derive(Debug, Clone, PartialEq)]
struct Arm {
    label: String,
    summary: String,
    posts: Vec<Post>,
}

#[derive(Debug, Clone, PartialEq)]
struct Post {
    title: String,
    numbers: String,
}

fn detail(reply: &Value) -> Option<Detail> {
    Some(Detail {
        result: sentence(status(reply)?, reply),
        reason: reply["verdict"]["reason"].as_str().map(str::to_owned),
        arms: reply["arms"].as_array()?.iter().map(arm).collect::<Option<_>>()?,
    })
}

fn arm(v: &Value) -> Option<Arm> {
    let (posts, measured) = (v["posts"].as_i64()?, v["measured"].as_i64()?);
    let means = match v["mean_views"].as_f64() {
        Some(views) => format!("mean at 24 h: {views} views, {}", engagement(&v["mean_engagement"])),
        None => "not measured yet".into(),
    };
    Some(Arm {
        label: v["label"].as_str()?.to_owned(),
        summary: format!("{posts} {} · {measured} measured · {means}", if posts == 1 { "post" } else { "posts" }),
        posts: v["results"].as_array()?.iter().map(post).collect(),
    })
}

fn engagement(rate: &Value) -> String {
    match rate.as_f64() {
        Some(r) => format!("{}% engagement", (r * 1000.).round() / 10.),
        None => "no engagement rate without views".into(),
    }
}

fn post(v: &Value) -> Post {
    let text = |key: &str| v[key].as_str().unwrap_or_default();
    let title = format!("{} · {} · {} {} · {}", text("variant_title"), text("account"), text("local_date"), text("local_time"), text("state").replace('_', " "));
    let numbers = if ["views", "likes", "comments", "shares"].iter().all(|key| v[*key].is_number()) {
        format!("{} views · {} likes · {} comments · {} shares · {}", v["views"], v["likes"], v["comments"], v["shares"], engagement(&v["engagement"]))
    } else {
        match (text("state"), text("visibility")) {
            ("cancelled" | "gone", _) => "Cancelled: no numbers".into(),
            ("failed", _) => "Failed: not measured".into(),
            ("missed", _) => "Missed: not measured".into(),
            (_, hidden @ ("private" | "untracked")) => visibility(hidden).into(),
            _ => "Not measured yet".into(),
        }
    };
    Post { title, numbers }
}

/// Whether an answer about one experiment still belongs to what is on screen.
fn wanted((workspace, id): (i64, i64), current: i64, open: Option<i64>) -> bool {
    workspace == current && open == Some(id)
}

#[derive(Default)]
pub(crate) struct Board {
    list: Vec<Experiment>,
    pub(super) message: Option<(bool, String)>,
    /// The experiment whose cancellation waits for a second press.
    cancelling: Option<i64>,
    /// The experiment whose results are shown, and what `experiment.get` said.
    open: Option<(i64, Option<Result<Detail, String>>)>,
    pub(super) busy: bool,
    pub(super) form: Option<super::experiment_form_view::Open>,
    /// Forms opened so far, to tell a late answer from the current form's.
    pub(super) forms: u64,
}

impl PusherApp {
    pub(crate) fn load_experiments(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let workspace = client.workspace;
        self.experiments.form.take_if(|o| o.form.workspace() != workspace);
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("experiment.list", &json!({}), TIMEOUT) }).await;
            let _ = this.update(cx, |app, cx| {
                // The page already says when the service is away; keep the last list meanwhile.
                if let Ok(v) = reply
                    && app.client.workspace == workspace
                {
                    app.experiments.list = parse(&v);
                    if let Some(id) = app.experiments.open.as_ref().map(|(id, _)| *id) {
                        app.load_experiment(id, cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load_experiment(&mut self, id: i64, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let asked = (client.workspace, id);
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("experiment.get", &json!({"id": id}), TIMEOUT) }).await;
            let _ = this.update(cx, |app, cx| {
                let open = app.experiments.open.as_ref().map(|(id, _)| *id);
                if wanted(asked, app.client.workspace, open) {
                    let shown = reply.and_then(|v| detail(&v).ok_or_else(|| "The results could not be read.".to_owned()));
                    app.experiments.open = Some((id, Some(shown)));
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

    pub(crate) fn experiments_card(&self, cx: &mut Context<Self>) -> Div {
        let board = &self.experiments;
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
                                    format!("Cancelled. {} planned uploads were taken out of the calendar; {} already rendered will not post by themselves.", v["cancelled"].as_i64().unwrap_or(0), v["disarmed"].as_i64().unwrap_or(0))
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
            let shown = board.open.as_ref().filter(|(open, _)| *open == id);
            let open = shown.is_some();
            let results = button(SharedString::from(format!("experiment-results-{id}")), if open { "Hide results" } else { "Results" }, false)
                .aria_expanded(open)
                .aria_label(format!("{} results of experiment {}", if open { "Hide" } else { "Show" }, e.name))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if open {
                        app.experiments.open = None;
                    } else {
                        app.experiments.open = Some((id, None));
                        app.load_experiment(id, cx);
                    }
                    cx.notify();
                }));
            let row = div().flex().items_center().gap_2().min_w_0()
                .child(div().flex().flex_col().flex_1().min_w_0().gap(px(2.))
                    .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(e.name.clone()))
                    .child(div().text_size(px(12.5)).child(e.result.clone()))
                    .child(quiet(e.progress.clone())))
                .child(results)
                .children(action.map(|b| b.opacity(if board.busy { 0.5 } else { 1. })));
            div().flex().flex_col().gap_2().min_w_0()
                .child(row)
                .children(shown.map(|(_, reply)| match reply {
                    None => quiet("Loading results…".into()),
                    Some(Err(e)) => quiet(e.clone()).text_color(rgb(tokens::PEACH)),
                    Some(Ok(d)) => results_view(d),
                }))
        });
        ui::glass_card().flex().flex_col().gap_3().p_3()
            .child(ui::section_header("activity", "Experiments", ""))
            .children(board.message.as_ref().map(|(good, text)| {
                div().text_size(px(12.)).text_color(rgb(if *good { tokens::MINT } else { tokens::PEACH })).child(text.clone())
            }))
            .children(rows)
            .child(self.experiment_form_view(cx))
    }
}

fn results_view(d: &Detail) -> Div {
    let line = |text: &str| div().text_size(px(12.)).text_color(muted(0.7)).child(text.to_owned());
    div().flex().flex_col().gap_3().pl_3().min_w_0()
        .child(div().flex().flex_col().gap(px(2.))
            .child(div().text_size(px(12.5)).child(d.result.clone()))
            .children(d.reason.as_deref().map(line)))
        .children(d.arms.iter().map(|arm| {
            div().flex().flex_col().gap_1().min_w_0()
                .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(arm.label.clone()))
                .child(line(&arm.summary))
                .children(arm.posts.iter().map(|p| {
                    div().flex().flex_col().pl_3().min_w_0()
                        .child(div().truncate().text_size(px(12.5)).child(p.title.clone()))
                        .child(line(&p.numbers))
                }))
        }))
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

    fn post(more: Value) -> Value {
        let mut post = json!({"variant_title": "Hook A", "account": "@me", "local_date": "2040-02-01", "local_time": "18:00", "state": "published", "visibility": "public",
            "measured": false, "views": null, "likes": null, "comments": null, "shares": null, "engagement": null});
        post.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        post
    }
    fn got(status: &str, verdict: Value, arms: Value) -> Detail {
        detail(&json!({"id": 1, "status": status, "metric": "views", "verdict": verdict, "arms": arms})).unwrap()
    }
    fn arm(posts: i64, measured: i64, views: Value, engagement: Value, results: Value) -> Value {
        json!({"label": "Question", "posts": posts, "measured": measured, "mean_views": views, "mean_engagement": engagement, "results": results})
    }

    #[test]
    fn each_arm_shows_its_counts_means_and_posts_with_their_numbers() {
        let measured = post(json!({"measured": true, "views": 200, "likes": 10, "comments": 2, "shares": 1, "engagement": 0.065}));
        let d = got("finished", led("clear"), json!([arm(2, 1, json!(200.0), json!(0.065), json!([measured, post(json!({"state": "planned", "visibility": "none"}))]))]));
        assert_eq!(d.result, "“Question” leads by 63% in views. Clear result.");
        assert_eq!(d.reason, None);
        let a = &d.arms[0];
        assert_eq!((a.label.as_str(), a.summary.as_str()), ("Question", "2 posts · 1 measured · mean at 24 h: 200 views, 6.5% engagement"));
        assert_eq!(a.posts[0].title, "Hook A · @me · 2040-02-01 18:00 · published");
        assert_eq!(a.posts[0].numbers, "200 views · 10 likes · 2 comments · 1 shares · 6.5% engagement");
        assert_eq!(a.posts[1].title, "Hook A · @me · 2040-02-01 18:00 · planned");
        assert_eq!(a.posts[1].numbers, "Not measured yet");
    }

    #[test]
    fn a_missing_number_is_never_made_up() {
        let zero = post(json!({"measured": true, "views": 0, "likes": 0, "comments": 0, "shares": 0}));
        let posts = json!([post(json!({"state": "cancelled"})), post(json!({"state": "failed"})), post(json!({"state": "missed"})), post(json!({"visibility": "private"})), post(json!({"visibility": "untracked"}))]);
        let open = json!({"leader": null, "lift": null, "confidence": "inconclusive", "reason": "Every arm needs at least 2 measured posts (the smallest has 0)."});
        let d = got("running", open, json!([arm(4, 0, Value::Null, Value::Null, posts), arm(1, 1, json!(0.0), Value::Null, json!([zero]))]));
        assert!(d.result.starts_with("Not enough numbers yet"));
        assert_eq!(d.reason.as_deref(), Some("Every arm needs at least 2 measured posts (the smallest has 0)."));
        assert_eq!(d.arms[0].summary, "4 posts · 0 measured · not measured yet");
        assert_eq!(d.arms[0].posts.iter().map(|p| p.numbers.as_str()).collect::<Vec<_>>(), [
            "Cancelled: no numbers", "Failed: not measured", "Missed: not measured",
            "Private post: TikTok gives no numbers for it", "Published before metrics existed: no numbers",
        ]);
        assert_eq!(d.arms[1].summary, "1 post · 1 measured · mean at 24 h: 0 views, no engagement rate without views");
        assert_eq!(d.arms[1].posts[0].numbers, "0 views · 0 likes · 0 comments · 0 shares · no engagement rate without views");
    }

    #[test]
    fn a_leader_without_a_lift_is_not_given_a_percentage() {
        let verdict = json!({"leader": "Question", "lift": null, "confidence": "inconclusive"});
        assert_eq!(only("finished", "views", verdict.clone()).result, "“Question” leads in views. Too close to call.");
        assert_eq!(got("finished", verdict, json!([])).result, "“Question” leads in views. Too close to call.");
        assert!(detail(&json!({"error": "x"})).is_none());
    }

    #[test]
    fn an_answer_is_dropped_after_switching_workspace_or_experiment() {
        assert!(wanted((1, 5), 1, Some(5)));
        assert!(!wanted((1, 5), 2, Some(5)));
        assert!(!wanted((1, 5), 1, Some(6)));
        assert!(!wanted((1, 5), 1, None));
    }
}
