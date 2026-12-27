//! Moving every missed post to new times, after the owner has read them.
use super::orbit::{column, quiet, row_bar};
use super::*;

impl PusherApp {
    fn recovery_plan(&mut self, cx: &mut Context<Self>) {
        let recovery = Recovery::new();
        let stamp = recovery.stamp();
        self.overview.recovery = Some(recovery);
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let workspace = client.workspace;
            let reply = cx.background_executor().spawn(async move { client.call("missed.plan", &json!({}), SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                if let Some(r) = app.overview.recovery.as_mut() {
                    r.planned(stamp, reply);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn recovery_apply(&mut self, cx: &mut Context<Self>) {
        let Some(recovery) = self.overview.recovery.as_mut() else {
            return;
        };
        let stamp = recovery.stamp();
        let Some(body) = recovery.apply() else {
            return;
        };
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let workspace = client.workspace;
            let reply = cx.background_executor().spawn(async move { client.call("missed.apply", &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                let Some(r) = app.overview.recovery.as_mut() else {
                    return;
                };
                if let Some(n) = r.applied(stamp, reply) {
                    app.overview.recovery = None;
                    app.overview.message = Some((Tone::Good, format!("{n} missed post{} moved.", if n == 1 { " was" } else { "s were" })));
                    app.overview_reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The button while posts are missed; the plan under review once asked.
    pub(super) fn recovery_view(&self, missed: bool, zone: &TimeZone, cx: &mut Context<Self>) -> Option<Div> {
        let Some(r) = &self.overview.recovery else {
            return missed.then(|| {
                row_bar().child(
                    button("recover-missed", "Recover missed posts", false)
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.recovery_plan(cx))),
                )
            });
        };
        let mut out = column()
            .p_2()
            .rounded(px(10.))
            .border_1()
            .border_color(hex_a(tokens::PEACH, 68))
            .child(caption("Recover missed posts"))
            .children(r.moves.iter().flatten().map(|m| {
                column()
                    .gap_0()
                    .child(div().text_size(px(12.5)).child(format!("{} · {}", fmt_local(m.at, zone), m.account)))
                    .child(quiet(m.title.clone()))
            }))
            .children(r.moves.as_ref().is_some_and(Vec::is_empty).then(|| quiet("There is nothing to move.".into())))
            .children(r.error.as_ref().map(|e| note(Tone::Bad, e)));
        let movable = r.moves.as_ref().is_some_and(|m| !m.is_empty());
        if movable {
            let keep = r.keep_auto_publish;
            out = out
                .child(row_bar().child(
                    chip_button("recovery-keep-auto".into(), "Keep automatic publishing".into(), keep, tokens::LILAC).on_click(cx.listener(
                        move |app, _: &ClickEvent, _, cx| {
                            if let Some(r) = app.overview.recovery.as_mut() {
                                r.set_keep(!keep);
                                cx.notify();
                            }
                        },
                    )),
                ))
                .child(quiet(if keep {
                    "Moved posts that publish by themselves will still do so.".into()
                } else {
                    "Moved posts will not publish by themselves.".into()
                }));
        }
        let mut actions = row_bar();
        actions = match r.busy {
            Some(Busy::Planning) => actions.child(quiet("Looking for free times…".into())),
            Some(Busy::Applying) => return Some(out.child(quiet("Moving…".into()))),
            None => actions
                .children(movable.then(|| {
                    button("recovery-apply", "Move to these times", true)
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.recovery_apply(cx)))
                }))
                .child(button("recovery-replan", "Plan again", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.recovery_plan(cx)))),
        };
        Some(out.child(actions.child(button("recovery-close", "Cancel", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
            app.overview.recovery = None;
            cx.notify();
        })))))
    }
}
