//! Calendar entry point for the same approved-variant form used by Flow.
use super::*;

impl PusherApp {
    pub(crate) fn calendar_load_studio(&mut self, force: bool, cx: &mut Context<Self>) {
        let s = &self.studio;
        if s.load != Load::Loading && (force || s.loaded_at.is_none_or(|t| t.elapsed() > STALE)) {
            self.studio_reload(cx);
        }
    }

    pub(crate) fn calendar_accounts(&self) -> &[AccountView] {
        &self.studio.accounts
    }

    pub(crate) fn reset_upload_choice(&mut self) {
        let s = &mut self.studio;
        s.sched_open = None;
        s.sched_auto = false;
        s.pub_consent = false;
        s.pub_privacy = None;
        s.pub_open = None;
    }

    pub(crate) fn prepare_upload(&mut self, date: String, time: String, network: &str, handle: Option<&str>) {
        self.reset_upload_choice();
        let s = &mut self.studio;
        s.message = None;
        s.sched_date = date;
        s.sched_time = time;
        s.sched_account = s
            .accounts
            .iter()
            .find(|a| a.matches_filter(network, false) && handle.is_none_or(|h| a.handle.eq_ignore_ascii_case(h)))
            .map(|a| a.id);
    }

    pub(crate) fn calendar_upload_form(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let mut panel = ui::glass_card().flex().flex_none().flex_col().gap_3().p_3().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(ui::section_label("upload", "Schedule an upload", tokens::LILAC))
                .child(
                    crate::decisions::icon_action("close-upload", "x", "Close upload editor").on_click(cx.listener(
                        |app, _, _, cx| {
                            app.close_calendar_upload();
                            cx.notify()
                        },
                    )),
                ),
        );
        if let Some(gate) = self.studio_gate(cx) {
            return panel.child(gate);
        }
        panel = panel.children(s.message.as_ref().map(|(tone, text)| note(*tone, text)));
        let approved: Vec<_> = s.variants.iter().filter(|v| v.status == "approved").collect();
        if approved.is_empty() {
            return panel
                .child(note(Tone::Info, "Approve a video in Flow before scheduling it."))
                .child(
                    button("approve-variant", "Open Flow", true).on_click(cx.listener(|app, _, _, cx| {
                        app.studio.tab = Tab::Variants;
                        app.go(Page::Studio, cx);
                    })),
                );
        }
        if s.accounts.is_empty() {
            return panel
                .child(note(Tone::Info, "Connect a destination for this workspace first."))
                .child(
                    button("connect-destination", "Open Accounts", true)
                        .on_click(cx.listener(|app, _, _, cx| app.go(Page::Accounts, cx))),
                );
        }
        let choices = approved
            .iter()
            .map(|v| {
                let id = v.id;
                ui::choice_row(
                    format!("upload-{id}").into(),
                    format!("#{}   {}", id, v.title),
                    "video",
                    s.sched_open == Some(id),
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.reset_upload_choice();
                    app.studio.sched_open = Some(id);
                    app.studio.message = None;
                    cx.notify();
                }))
            })
            .collect::<Vec<_>>();
        panel
            .child(caption("Approved videos"))
            .child(
                div()
                    .id("upload-choices")
                    .max_h(px(156.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(choices),
            )
            .children(
                approved
                    .into_iter()
                    .find(|v| Some(v.id) == s.sched_open)
                    .map(|v| self.schedule_form(v, cx)),
            )
    }
}
