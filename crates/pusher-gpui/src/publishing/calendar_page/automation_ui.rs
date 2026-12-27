//! The pause switch and the banner shown while publishing is paused.
use super::*;

impl PusherApp {
    pub(super) fn automation_load(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let ticket = self.overview.automation.ticket();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("automation.get", &json!({}), SHORT) })
                .await;
            // Global, so an answer still holds after a workspace switch.
            let _ = this.update(cx, |app, cx| {
                app.overview.automation.loaded(ticket, reply);
                cx.notify();
            });
        })
        .detach();
    }

    fn automation_set(&mut self, paused: Option<bool>, cx: &mut Context<Self>) {
        cx.notify();
        let Some(paused) = paused else {
            return;
        };
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("automation.set", &json!({"paused": paused}), SHORT) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.overview.automation.changed(reply);
                app.overview_reload(cx);
            });
        })
        .detach();
    }

    /// Pause while publishing runs; the daemon's errors about the switch.
    pub(super) fn automation_switch(&self, cx: &mut Context<Self>) -> Div {
        let a = &self.overview.automation;
        let mut row = div().flex().flex_none().flex_wrap().items_center().gap_2();
        // Also offered when the state could not be read: pausing is the safe press.
        if a.paused == Some(false) || (a.paused.is_none() && a.load_error.is_some()) {
            if a.paused == Some(false) {
                row = row.child(pill("Automatic publishing is on", tokens::MINT));
            }
            let label = if a.pending { "Pausing…" } else { "Pause all automatic publishing" };
            row = row.child(button("automation-pause", label, false).on_click(cx.listener(
                |app, _: &ClickEvent, _, cx| {
                    let send = app.overview.automation.pause();
                    app.automation_set(send, cx);
                },
            )));
        }
        row.children(a.load_error.as_ref().map(|e| note(Tone::Bad, e)))
            .children(a.set_error.as_ref().filter(|_| a.paused != Some(true)).map(|e| note(Tone::Bad, e)))
    }

    pub(super) fn paused_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let a = &self.overview.automation;
        if a.paused != Some(true) {
            return None;
        }
        let actions = div().flex().flex_wrap().gap_2();
        let actions = if a.pending {
            actions.child(pill("Resuming…", tokens::PEACH))
        } else if a.confirming {
            // "Keep paused" sits where "Resume…" was, so a double click cannot resume.
            actions
                .child(button("automation-keep", "Keep paused", false).on_click(cx.listener(
                    |app, _: &ClickEvent, _, cx| {
                        app.overview.automation.keep_paused();
                        cx.notify();
                    },
                )))
                .child(button("automation-resume-confirm", "Yes, resume publishing", true).on_click(
                    cx.listener(|app, _: &ClickEvent, _, cx| {
                        let send = app.overview.automation.resume();
                        app.automation_set(send, cx);
                    }),
                ))
        } else {
            actions.child(button("automation-resume", "Resume…", false).on_click(cx.listener(
                |app, _: &ClickEvent, _, cx| {
                    let send = app.overview.automation.resume();
                    app.automation_set(send, cx);
                },
            )))
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_2()
                .p_3()
                .rounded(px(12.))
                .border_1()
                .border_color(rgb(tokens::PEACH))
                .bg(hex_a(tokens::PEACH, 0x22))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("All automatic publishing is paused"),
                )
                .child(div().text_size(px(12.5)).child(
                    "Nothing is posted or retried in any workspace until you resume. A post whose time passes meanwhile is marked missed, never posted late.",
                ))
                .child(actions)
                .children(a.set_error.as_ref().map(|e| note(Tone::Bad, e))),
        )
    }
}
