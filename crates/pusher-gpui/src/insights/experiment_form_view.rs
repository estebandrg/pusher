//! Drawing the "new experiment" form and talking to the daemon for it.

use super::experiment_form::{Auto, Field, Form, MAX_ARMS, Preview, approved};
use super::hours::{Hour, suggestions, with_hour};
use crate::decisions::button;
use crate::flow_model::{parse_accounts, parse_creator};
use crate::studio::chip_button;
use crate::*;
use serde_json::{Value, json};

const SHORT: Duration = Duration::from_secs(10);
/// `experiment.create` composes every video before it answers.
const CREATE: Duration = Duration::from_secs(300);
const CREATOR: Duration = Duration::from_secs(30);
/// Name, four labels, times, start date, zone, caption.
const FIELDS: usize = 9;

fn slot(field: Field) -> usize {
    match field {
        Field::Name => 0,
        Field::Label(i) => 1 + i.min(MAX_ARMS - 1),
        Field::Times => 5,
        Field::StartsOn => 6,
        Field::Zone => 7,
        Field::Caption => 8,
    }
}

pub(crate) struct Open {
    pub form: Form,
    focus: Vec<FocusHandle>,
    /// `None` until the daemon answers.
    variants: Option<Result<Vec<(i64, String)>, String>>,
    auto: Auto,
    /// Suggested posting hours; `None` until the daemon answers.
    hours: Option<Result<Vec<Hour>, String>>,
    accounts_loaded: bool,
    accounts_error: Option<String>,
    creator_errors: Vec<(i64, String)>,
}

impl PusherApp {
    fn open_experiment_form(&mut self, cx: &mut Context<Self>) {
        self.experiments.forms += 1;
        let zone = jiff::tz::TimeZone::system().iana_name().unwrap_or("UTC").to_owned();
        let form = Form::new(self.client.workspace, self.experiments.forms, zone);
        let id = form.ticket().1;
        self.experiments.form = Some(Open { form, focus: (0..FIELDS).map(|_| cx.focus_handle()).collect(), variants: None, auto: Default::default(), hours: None,
            accounts_loaded: false, accounts_error: None, creator_errors: vec![] });
        self.experiment_form_read("variants.list", json!({}), SHORT, id, |open, reply| open.variants = Some(reply.map(|v| approved(&v))), cx);
        self.experiment_form_read("account.list", json!({}), SHORT, id, |open, reply| match reply {
            Ok(v) => {
                open.auto.accounts = parse_accounts(&v);
                open.accounts_loaded = true;
            }
            Err(e) => open.accounts_error = Some(e),
        }, cx);
        self.experiment_form_read("metrics.overview", json!({}), SHORT, id, |open, reply| open.hours = Some(reply.map(|v| suggestions(&v))), cx);
        cx.notify();
    }

    /// Run a read for the open form; the answer is dropped with another form or workspace.
    fn experiment_form_read(&mut self, name: &'static str, body: Value, timeout: Duration, id: u64, apply: impl FnOnce(&mut Open, Result<Value, String>) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let workspace = client.workspace;
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call(name, &body, timeout) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace == workspace
                    && let Some(open) = app.experiments.form.as_mut().filter(|o| o.form.ticket().1 == id)
                {
                    apply(open, reply);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Ask TikTok what each chosen account may post, once, when automatic publishing is on.
    fn experiment_creators(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.experiments.form else { return };
        if !open.form.draft().auto {
            return;
        }
        open.creator_errors.clear();
        let id = open.form.ticket().1;
        let missing: Vec<i64> = open.auto.accounts.iter()
            .filter(|a| crate::flow_model::is_tiktok(&a.network) && a.auth_state == "linked" && open.form.draft().accounts.contains(&a.id))
            .map(|a| a.id)
            .filter(|a| !open.auto.creators.iter().any(|c| c.account_id == *a))
            .collect();
        for account in missing {
            self.experiment_form_read("account.creator_info", json!({"id": account}), CREATOR, id, move |open, reply| match reply {
                Ok(v) => {
                    open.auto.creators.retain(|c| c.account_id != account);
                    open.auto.creators.push(parse_creator(account, &v));
                }
                Err(e) => open.creator_errors.push((account, e)),
            }, cx);
        }
    }

    fn experiment_preview(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.experiments.form else { return };
        if open.form.pending || open.form.workspace() != self.client.workspace {
            return;
        }
        let body = match open.form.request(&open.auto) {
            Ok(body) => body,
            Err(e) => {
                open.form.error = Some(e);
                cx.notify();
                return;
            }
        };
        open.form.pending = true;
        open.form.error = None;
        let ticket = open.form.ticket();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let asked = body.clone();
            let reply = cx.background_executor().spawn(async move { client.call("experiment.preview", &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                let workspace = app.client.workspace;
                if let Some(open) = &mut app.experiments.form {
                    open.form.previewed(ticket, workspace, asked, reply);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn experiment_create(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.experiments.form else { return };
        let Some(body) = open.form.creatable().cloned() else { return };
        if open.form.workspace() != self.client.workspace || std::mem::replace(&mut self.experiments.busy, true) {
            return;
        }
        open.form.pending = true;
        let (workspace, id, _) = open.form.ticket();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("experiment.create", &body, CREATE) }).await;
            let _ = this.update(cx, |app, cx| {
                app.experiments.busy = false;
                if app.client.workspace != workspace {
                    app.experiments.form.take_if(|o| o.form.ticket().1 == id);
                    return;
                }
                match reply {
                    Ok(v) => {
                        app.experiments.form.take_if(|o| o.form.ticket().1 == id);
                        app.experiments.message = Some((true, format!("Experiment created: {} posts scheduled.", v["posts"].as_i64().unwrap_or(0))));
                        app.load_experiments(cx);
                    }
                    Err(e) => match app.experiments.form.as_mut().filter(|o| o.form.ticket().1 == id) {
                        // The calendar may have changed: preview again before another try.
                        Some(open) => {
                            open.form.edit(|_| {});
                            open.form.error = Some(e);
                        }
                        None => app.experiments.message = Some((false, e)),
                    },
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn experiment_key(&mut self, field: Field, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let Some(open) = &mut self.experiments.form else { return };
        if Self::is_paste(key) {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                open.form.type_into(field, |s| s.extend(text.chars().filter(|c| !c.is_control())));
            }
        } else if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        } else {
            let typed = match key.key.as_str() {
                "backspace" => None,
                "space" => Some(" "),
                "enter" | "escape" | "tab" => return,
                _ => match key.key_char.as_deref() {
                    Some(text) => Some(text),
                    None => return,
                },
            };
            open.form.type_into(field, |s| match typed {
                Some(text) => s.push_str(text),
                None => {
                    s.pop();
                }
            });
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn experiment_field(&self, open: &Open, field: Field, label: &str, placeholder: &str, cx: &mut Context<Self>) -> Div {
        let value = open.form.text(field).to_owned();
        let focus = open.focus[slot(field)].clone();
        let on_focus = focus.clone();
        div().flex().flex_col().gap(px(4.)).min_w_0()
            .child(div().text_size(px(11.)).text_color(muted(0.7)).child(label.to_owned()))
            .child(div().id(SharedString::from(format!("experiment-field-{}", slot(field))))
                .aria_label(label.to_owned())
                .track_focus(&focus)
                .flex().items_start().px(px(10.)).py(px(7.)).min_h(px(36.)).rounded_md()
                .bg(rgb(tokens::SURFACE)).border_1().border_color(hex_a(tokens::TEXT, 0x32))
                .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                .cursor(CursorStyle::IBeam).text_size(px(13.))
                .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, window, cx| window.focus(&on_focus, cx)))
                .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| app.experiment_key(field, e, window, cx)))
                .child(div().min_w_0().w_full()
                    .text_color(if value.is_empty() { muted(0.6) } else { rgb(tokens::TEXT) })
                    .child(if value.is_empty() { placeholder.to_owned() } else { value })))
    }

    /// A chip that changes the open form.
    fn experiment_chip(&self, id: String, label: String, on: bool, hue: u32, change: impl Fn(&mut Form) + 'static, cx: &mut Context<Self>) -> Stateful<Div> {
        chip_button(SharedString::from(id), label, on, hue).on_click(cx.listener(move |app, _, _, cx| {
            if let Some(open) = &mut app.experiments.form {
                change(&mut open.form);
                app.experiment_creators(cx);
                cx.notify();
            }
        }))
    }

    /// The button that opens the form, or the form itself.
    pub(crate) fn experiment_form_view(&self, cx: &mut Context<Self>) -> Div {
        let Some(open) = self.experiments.form.as_ref().filter(|o| o.form.workspace() == self.client.workspace) else {
            return div().flex().child(button("experiment-new", "New experiment", false)
                .on_click(cx.listener(|app, _, _, cx| app.open_experiment_form(cx))));
        };
        let draft = open.form.draft();
        let quiet = |text: String| div().text_size(px(12.)).text_color(muted(0.7)).child(text);
        let wrong = |text: String| div().text_size(px(12.)).text_color(rgb(tokens::PEACH)).child(text);
        let row = || div().flex().flex_wrap().items_center().gap_2().min_w_0();

        let variants = match &open.variants {
            None => Some(quiet("Loading variants…".into())),
            Some(Err(e)) => Some(wrong(e.clone())),
            Some(Ok(v)) if v.is_empty() => Some(quiet("There are no approved, unscheduled variants in this workspace.".into())),
            Some(Ok(_)) => None,
        };
        let arms = draft.arms.iter().enumerate().map(|(i, arm)| {
            let free = open.variants.iter().flat_map(|v| v.iter()).flatten()
                .filter(|(id, _)| !draft.arms.iter().enumerate().any(|(other, a)| other != i && a.variants.contains(id)));
            let chips: Vec<_> = free.map(|(id, title)| {
                let id = *id;
                self.experiment_chip(format!("experiment-arm-{i}-{id}"), title.clone(), arm.variants.contains(&id), tokens::LILAC, move |f| f.toggle_variant(i, id), cx)
            }).collect();
            div().flex().flex_col().gap_2().min_w_0()
                .child(div().flex().items_end().gap_2()
                    .child(self.experiment_field(open, Field::Label(i), "Group label (1-6 variants)", "A", cx).flex_1())
                    .children((draft.arms.len() > 2).then(|| button(SharedString::from(format!("experiment-remove-arm-{i}")), "Remove group", false)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(open) = &mut app.experiments.form {
                                open.form.remove_arm(i);
                                cx.notify();
                            }
                        })))))
                .child(row().children(chips))
        }).collect::<Vec<_>>();

        let accounts: Vec<_> = open.auto.accounts.iter().map(|a| {
            let id = a.id;
            self.experiment_chip(format!("experiment-account-{id}"), format!("{} · {}", a.handle, a.network_label()), draft.accounts.contains(&id), tokens::MINT, move |f| f.toggle_account(id), cx)
        }).collect();

        let auto = self.experiment_chip("experiment-auto".into(), "Publish automatically".into(), draft.auto, tokens::ACCENT, |f| f.edit(|d| d.auto = !d.auto), cx);
        let mut publishing = div().flex().flex_col().gap_2().min_w_0().child(row().child(auto));
        if !draft.auto {
            publishing = publishing.child(quiet("Off: each video is rendered and waits for you to publish it.".into()));
        } else {
            match open.auto.choices(&draft.accounts) {
                Err(why) => {
                    publishing = publishing
                        .children(open.creator_errors.iter().map(|(_, e)| wrong(e.clone())))
                        .child(wrong(why))
                        .children((!open.creator_errors.is_empty()).then(|| row().child(button("experiment-creator-retry", "Retry", false)
                            .on_click(cx.listener(|app, _, _, cx| app.experiment_creators(cx))))));
                }
                Ok(levels) => {
                    let levels: Vec<_> = levels.into_iter().map(|(level, text)| {
                        let on = draft.privacy.as_deref() == Some(level.as_str());
                        self.experiment_chip(format!("experiment-privacy-{level}"), text, on, tokens::SKY_BLUE, move |f| f.edit(|d| d.privacy = Some(level.clone())), cx)
                    }).collect();
                    publishing = publishing
                        .child(quiet("Who can see the posts".into()))
                        .child(row().children(levels))
                        .child(self.experiment_field(open, Field::Caption, "Caption for every post", "Describe the videos", cx))
                        .child(row()
                            .child(self.experiment_chip("experiment-ai".into(), "Label as AI-generated".into(), draft.ai, tokens::LILAC, |f| f.edit(|d| d.ai = !d.ai), cx))
                            .child(self.experiment_chip("experiment-consent".into(), "Post these videos automatically at these times".into(), draft.consent, tokens::ACCENT, Form::consent, cx)))
                        .child(quiet("Each posts once, only if Pusher is running and the video is rendered.".into()));
                }
            }
        }

        let hours = match &open.hours {
            Some(Ok(hours)) if !hours.is_empty() => Some(row().child(quiet("Suggested from your measured posts".into())).children(hours.iter().map(|h| {
                let hour = h.hour;
                let added = with_hour(&draft.times, hour).is_none();
                self.experiment_chip(format!("experiment-hour-{hour}"), h.label(), added, tokens::MINT, move |f| f.add_hour(hour), cx)
            }))),
            Some(Err(e)) => Some(div().child(wrong(e.clone()))),
            _ => None,
        };

        let request = open.form.request(&open.auto);
        let ready = request.is_ok() && !open.form.pending;
        let creatable = open.form.creatable().is_some() && !open.form.pending;
        div().flex().flex_col().gap_3().min_w_0()
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("New experiment"))
            .child(self.experiment_field(open, Field::Name, "Name", "Which hook works?", cx))
            .children(variants)
            .children(arms)
            .children((draft.arms.len() < MAX_ARMS).then(|| row().child(button("experiment-add-arm", "Add group", false)
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(open) = &mut app.experiments.form {
                        open.form.add_arm();
                        cx.notify();
                    }
                })))))
            .child(quiet("Accounts".into()))
            .child(row().children(accounts))
            .children(open.accounts_error.clone().map(wrong))
            .children((open.accounts_loaded && open.auto.accounts.is_empty()).then(|| quiet("Link an account to this workspace in Accounts first.".into())))
            .child(self.experiment_field(open, Field::Times, "Local times (2 or more, different hours)", "12:00, 18:00", cx))
            .children(hours)
            .child(row()
                .child(quiet("Compare by".into()))
                .child(self.experiment_chip("experiment-views".into(), "Views".into(), !draft.engagement, tokens::SKY_BLUE, |f| f.edit(|d| d.engagement = false), cx))
                .child(self.experiment_chip("experiment-engagement".into(), "Engagement".into(), draft.engagement, tokens::SKY_BLUE, |f| f.edit(|d| d.engagement = true), cx)))
            .child(self.experiment_field(open, Field::StartsOn, "Start date (optional)", "Tomorrow", cx))
            .child(self.experiment_field(open, Field::Zone, "Time zone", "America/Bogota", cx))
            .child(publishing)
            .children(request.err().map(quiet))
            .children(open.form.error.clone().map(wrong))
            .children(open.form.preview().map(preview_view))
            .child(row()
                .child(button("experiment-preview", if open.form.pending { "Working…" } else { "Preview" }, !creatable)
                    .opacity(if ready { 1. } else { 0.5 })
                    .on_click(cx.listener(|app, _, _, cx| app.experiment_preview(cx))))
                .child(button("experiment-create", "Create experiment", creatable)
                    .opacity(if creatable { 1. } else { 0.5 })
                    .on_click(cx.listener(|app, _, _, cx| app.experiment_create(cx))))
                .child(button("experiment-close", "Close", false).on_click(cx.listener(|app, _, _, cx| {
                    app.experiments.form = None;
                    cx.notify();
                }))))
    }
}

fn preview_view(p: &Preview) -> Div {
    let line = |text: String| div().text_size(px(12.)).text_color(muted(0.7)).child(text);
    div().flex().flex_col().gap_1().min_w_0()
        .child(div().text_size(px(12.5)).child(if p.ok {
            format!("{} posts, all accepted.", p.rows.len())
        } else {
            "Some posts are refused; change the form and preview again.".into()
        }))
        .children(p.arms.iter().cloned().map(line))
        .children(p.rows.iter().map(|r| {
            div().flex().flex_col().pl_3().min_w_0()
                .child(div().text_size(px(12.5)).child(r.text.clone()))
                .child(div().text_size(px(12.)).text_color(rgb(if r.ok { tokens::MINT } else { tokens::PEACH })).child(r.verdict.clone()))
        }))
}
