//! The create / edit campaign form inside the Calendar's campaigns card.
use super::orbit::{column, quiet, row_bar};
use super::*;
use crate::flow_model::privacy_label;
use crate::insights::hours::{Hour, suggestions, with_hour};
use crate::publishing::campaign_form::{Auto, Field, Form, Outcome, PRIVACY, Step, WEEKDAYS};

pub(super) struct FormView {
    form: Form,
    /// Tells this view's replies from those of one that was closed.
    opened: u64,
    /// Templates and the workspace's linked accounts, as (id, name).
    choices: Option<Result<Choices, String>>,
    /// Suggested posting hours; `None` until the daemon answers.
    hours: Option<Result<Vec<Hour>, String>>,
    focus: [FocusHandle; 6],
}

#[derive(Clone)]
struct Choices {
    templates: Vec<(i64, String)>,
    accounts: Vec<(i64, String)>,
}

impl FormView {
    pub(super) fn edits(&self, id: i64) -> bool {
        self.form.editing() == Some(id)
    }
}

fn named(reply: &Value, list: &str, name: &str) -> Vec<(i64, String)> {
    reply[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| Some((v["id"].as_i64()?, v[name].as_str()?.to_owned())))
        .collect()
}

impl PusherApp {
    pub(super) fn new_campaign_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let zone = tz().iana_name().unwrap_or("UTC").to_owned();
        self.open_campaign_form(Form::new(&zone), window, cx);
    }

    pub(super) fn edit_campaign_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.overview.campaign.as_ref().and_then(|c| c.raw.as_ref());
        if let Some(form) = raw.and_then(Form::edit) {
            self.open_campaign_form(form, window, cx);
        }
    }

    fn open_campaign_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview.form.as_ref().is_some_and(|v| v.form.busy == Some(Step::Save)) {
            return;
        }
        self.overview.forms_opened += 1;
        let view = FormView {
            form,
            opened: self.overview.forms_opened,
            choices: None,
            hours: None,
            focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        };
        window.focus(&view.focus[Field::Name as usize], cx);
        self.overview.form = Some(view);
        self.load_campaign_choices(cx);
        self.load_campaign_hours(cx);
        cx.notify();
    }

    fn load_campaign_choices(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.overview.form.as_mut() else {
            return;
        };
        view.choices = None;
        let opened = view.opened;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let workspace = client.workspace;
            let reply = cx
                .background_executor()
                .spawn(async move {
                    let templates = client.call("template.list", &json!({}), SHORT)?;
                    let accounts = client.call("account.list", &json!({}), SHORT)?;
                    Ok::<_, String>(Choices {
                        templates: named(&templates, "templates", "name"),
                        accounts: named(&accounts, "accounts", "handle"),
                    })
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                if let Some(view) = app.overview.form.as_mut().filter(|v| v.opened == opened) {
                    view.choices = Some(reply);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn load_campaign_hours(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = self.overview.form.as_ref().map(|v| v.opened) else {
            return;
        };
        let client = self.client.clone();
        let workspace = client.workspace;
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("metrics.overview", &json!({}), SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                if let Some(view) = app.overview.form.as_mut().filter(|v| v.opened == opened) {
                    view.hours = Some(reply.map(|v| suggestions(&v)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn change_campaign_form(&mut self, change: impl FnOnce(&mut Form), cx: &mut Context<Self>) {
        if let Some(view) = self.overview.form.as_mut() {
            change(&mut view.form);
            cx.notify();
        }
    }

    fn close_campaign_form(&mut self, cx: &mut Context<Self>) {
        self.overview.form = None;
        cx.notify();
    }

    fn send_campaign_form(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some(view) = self.overview.form.as_mut() else {
            return;
        };
        let Some((command, body, stamp)) = view.form.begin(step) else {
            cx.notify();
            return;
        };
        let opened = view.opened;
        let name = view.form.text(Field::Name).trim().to_owned();
        let editing = view.form.editing().is_some();
        // An update waits for a campaign that is composing a video.
        let wait = if step == Step::Save { REMOVE } else { SHORT };
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let workspace = client.workspace;
            let reply = cx.background_executor().spawn(async move { client.call(command, &body, wait) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.client.workspace != workspace {
                    return;
                }
                let Some(view) = app.overview.form.as_mut().filter(|v| v.opened == opened) else {
                    return;
                };
                if view.form.answered(stamp, step, reply) == Outcome::Saved {
                    app.overview.form = None;
                    let done = if editing { "saved" } else { "created" };
                    app.overview.message = Some((Tone::Good, format!("“{name}” was {done}.")));
                    app.overview_reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn on_campaign_key(&mut self, field: Field, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = key.modifiers.control || key.modifiers.platform;
        if key.modifiers.alt || matches!(key.key.as_str(), "tab" | "escape" | "enter") {
            return;
        }
        let paste = if key.key == "v" && command {
            cx.read_from_clipboard().and_then(|i| i.text())
        } else {
            None
        };
        if command && paste.is_none() {
            return;
        }
        let Some(view) = self.overview.form.as_mut() else {
            return;
        };
        let max = match field {
            Field::Name => 120,
            Field::Times | Field::TimeZone => 64,
            Field::EveryDays => 2,
            Field::StartsOn | Field::EndsOn => 10,
        };
        let mut value = view.form.text(field).to_owned();
        if let Some(text) = paste.as_deref().or(key.key_char.as_deref()).filter(|_| key.key != "backspace") {
            let room = max - value.chars().count().min(max);
            value.extend(text.chars().filter(|c| !c.is_control()).take(room));
        } else if key.key == "backspace" {
            value.pop();
        } else {
            return;
        }
        view.form.set_text(field, &value);
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn campaign_field(&self, view: &FormView, field: Field, label: &'static str, placeholder: &str, cx: &mut Context<Self>) -> Div {
        let focus = view.focus[field as usize].clone();
        let on_focus = focus.clone();
        let value = view.form.text(field);
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(div().text_size(px(11.0)).text_color(muted(0.7)).child(label))
            .child(
                div()
                    .id(SharedString::from(format!("campaign-field-{}", field as usize)))
                    .aria_label(label)
                    .track_focus(&focus)
                    .px(px(10.0))
                    .py(px(7.0))
                    .min_h(px(32.0))
                    .rounded_md()
                    .bg(rgb(tokens::SURFACE))
                    .border_1()
                    .border_color(hex_a(tokens::TEXT, 0x32))
                    .focus(|s| s.border_color(rgb(tokens::ACCENT)))
                    .cursor(CursorStyle::IBeam)
                    .text_size(px(13.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, window, cx| window.focus(&on_focus, cx)))
                    .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| app.on_campaign_key(field, e, window, cx)))
                    .child(
                        div()
                            .min_w_0()
                            .w_full()
                            .text_color(if value.is_empty() { muted(0.4) } else { rgb(tokens::TEXT) })
                            .child(if value.is_empty() { placeholder.to_owned() } else { value.to_owned() }),
                    ),
            )
    }

    fn campaign_chip(&self, id: String, label: String, on: bool, change: impl Fn(&mut Form) + 'static, cx: &mut Context<Self>) -> Stateful<Div> {
        chip_button(id.into(), label, on, tokens::LILAC)
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.change_campaign_form(&change, cx)))
    }

    pub(super) fn campaign_form_view(&self, view: &FormView, cx: &mut Context<Self>) -> Div {
        let form = &view.form;
        let original = form.original();
        let title = match original {
            Some(c) => format!("Edit “{}”", c["name"].as_str().unwrap_or_default()),
            None => "New campaign".into(),
        };
        let saving = form.busy == Some(Step::Save);
        let cancel = (!saving).then(|| {
            button("campaign-form-cancel", "Cancel", false)
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.close_campaign_form(cx)))
        });
        let out = column()
            .p_2()
            .rounded(px(10.))
            .border_1()
            .border_color(hex_a(tokens::LILAC, 68))
            .child(caption(&title));
        let choices = match &view.choices {
            None => return out.child(quiet("Loading…".into())).children(cancel),
            Some(Err(e)) => {
                return out.child(note(Tone::Bad, e)).child(
                    row_bar()
                        .child(button("campaign-form-retry", "Retry", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.load_campaign_choices(cx))))
                        .children(cancel),
                );
            }
            Some(Ok(choices)) => choices,
        };

        let template: Div = match original {
            Some(_) => {
                let name = choices.templates.iter().find(|t| Some(t.0) == form.template_id).map(|t| t.1.clone());
                quiet(format!(
                    "Template: {} · Starts {} · Time zone {} (these cannot be changed)",
                    name.unwrap_or_else(|| format!("#{}", form.template_id.unwrap_or_default())),
                    form.text(Field::StartsOn),
                    form.text(Field::TimeZone)
                ))
            }
            None => row_bar()
                .child(quiet("Template".into()))
                .children(choices.templates.iter().map(|(id, name)| {
                    let id = *id;
                    self.campaign_chip(format!("campaign-template-{id}"), name.clone(), form.template_id == Some(id), move |f| f.set_template(id), cx)
                }))
                .children(choices.templates.is_empty().then(|| quiet("No templates yet.".into()))),
        };

        // An account that was unlinked since stays listed, so it can be taken out.
        let gone = form.accounts.iter().filter(|a| !choices.accounts.iter().any(|c| c.0 == **a)).map(|a| (*a, format!("Account #{a}")));
        let accounts: Vec<(i64, String)> = choices.accounts.iter().cloned().chain(gone).collect();
        let accounts = row_bar()
            .child(quiet("Accounts".into()))
            .children(accounts.is_empty().then(|| quiet("No accounts linked to this workspace.".into())))
            .children(accounts.into_iter().map(|(id, handle)| {
                self.campaign_chip(format!("campaign-account-{id}"), handle, form.accounts.contains(&id), move |f| f.toggle_account(id), cx)
            }));

        let hours = match &view.hours {
            Some(Ok(hours)) if !hours.is_empty() => Some(row_bar().child(quiet("Suggested from your measured posts".into())).children(hours.iter().map(|h| {
                let hour = h.hour;
                let added = with_hour(form.text(Field::Times), hour).is_none();
                self.campaign_chip(format!("campaign-hour-{hour}"), h.label(), added, move |f| {
                    if let Some(times) = with_hour(f.text(Field::Times), hour) {
                        f.set_text(Field::Times, &times);
                    }
                }, cx)
            }))),
            Some(Err(e)) => Some(column().child(note(Tone::Bad, e))),
            _ => None,
        };

        let mode = row_bar()
            .child(self.campaign_chip("campaign-each".into(), "Every time, each day".into(), !form.rotate, |f| f.set_rotate(false), cx))
            .child(self.campaign_chip("campaign-rotate".into(), "One a day, in turn".into(), form.rotate, |f| f.set_rotate(true), cx));

        let mut cadence = row_bar()
            .child(self.campaign_chip("campaign-every".into(), "Every N days".into(), !form.weekly, |f| f.set_weekly(false), cx))
            .child(self.campaign_chip("campaign-weekly".into(), "Weekdays".into(), form.weekly, |f| f.set_weekly(true), cx));
        cadence = if form.weekly {
            cadence.children(WEEKDAYS.map(|day| {
                let label = day[..1].to_uppercase() + &day[1..];
                self.campaign_chip(format!("campaign-day-{day}"), label, form.weekdays.contains(&day), move |f| f.toggle_weekday(day), cx)
            }))
        } else {
            cadence.child(div().w(px(80.)).child(self.campaign_field(view, Field::EveryDays, "Days (1-30)", "1", cx)))
        };

        let mut dates = row_bar().items_end();
        if original.is_none() {
            dates = dates
                .child(div().w(px(150.)).child(self.campaign_field(view, Field::StartsOn, "Starts on", "YYYY-MM-DD (today)", cx)))
                .child(div().w(px(200.)).child(self.campaign_field(view, Field::TimeZone, "Time zone", "Europe/Madrid", cx)));
        }
        dates = dates.child(div().w(px(150.)).child(self.campaign_field(view, Field::EndsOn, "Ends on", "YYYY-MM-DD (never)", cx)));

        let mut auto = row_bar().child(quiet("Automatic publishing".into()));
        if let Some(stored) = original.map(|c| &c["auto_publish"]).filter(|a| !a.is_null()) {
            let now = if stored["mode"] == "draft" {
                "sends TikTok drafts".to_owned()
            } else {
                privacy_label(stored["privacy_level"].as_str().unwrap_or_default()).to_owned()
            };
            auto = auto.child(self.campaign_chip("campaign-auto-keep".into(), format!("Keep as is ({now})"), form.auto == Auto::Keep, |f| f.set_auto(Auto::Keep), cx));
        }
        auto = auto
            .child(self.campaign_chip("campaign-auto-off".into(), "Off".into(), form.auto == Auto::Off, |f| f.set_auto(Auto::Off), cx))
            .child(self.campaign_chip("campaign-auto-on".into(), "Publish by itself".into(), matches!(form.auto, Auto::On(_)), |f| {
                if !matches!(f.auto, Auto::On(_)) {
                    f.set_auto(Auto::On(None));
                }
            }, cx));
        let privacy = matches!(form.auto, Auto::On(_)).then(|| {
            column()
                .child(quiet("Every post of this campaign is published without asking again. Who can see them?".into()))
                .child(row_bar().children(PRIVACY.map(|level| {
                    self.campaign_chip(format!("campaign-privacy-{level}"), privacy_label(level).into(), form.auto == Auto::On(Some(level)), move |f| f.set_auto(Auto::On(Some(level))), cx)
                })))
        });

        let (generate, approve) = (form.auto_generate, form.auto_approve);
        let variants = column()
            .child(row_bar().child(self.campaign_chip("campaign-auto-generate".into(), "Auto-generate".into(), generate, move |f| f.set_auto_generate(!generate), cx)))
            .child(quiet("When approved variants run short, the Variant writer drafts more, at most once a day.".into()))
            .child(row_bar().child(self.campaign_chip("campaign-auto-approve".into(), "Auto-approve".into(), approve, move |f| f.set_auto_approve(!approve), cx)))
            .child(quiet("The drafts written by auto-generate are approved without your review. Needs auto-generate.".into()));

        let preview = form.preview.as_ref().map(|p| {
            let shown = p.rows.len() as u64;
            column()
                .child(caption("Preview"))
                .children(original.is_some().then(|| quiet("The edited rules applied from now; posts already in the calendar stay.".into())))
                .children((p.total == 0).then(|| quiet("Nothing would be scheduled in the planning window.".into())))
                .children((p.total > shown).then(|| quiet(format!("Showing {shown} of {}.", p.total))))
                .children(p.rows.iter().map(|(when, what)| column().gap_0().child(div().text_size(px(12.5)).child(when.clone())).child(quiet(what.clone()))))
        });
        let save = (form.preview.is_some() && !saving).then(|| {
            button("campaign-form-save", if original.is_some() { "Save changes" } else { "Create campaign" }, true)
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.send_campaign_form(Step::Save, cx)))
        });
        let actions = row_bar()
            .children(match form.busy {
                Some(Step::Preview) => Some(quiet("Previewing…".into()).into_any_element()),
                Some(Step::Save) => Some(quiet("Saving…".into()).into_any_element()),
                None => Some(
                    button("campaign-form-preview", "Preview", form.preview.is_none())
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.send_campaign_form(Step::Preview, cx)))
                        .into_any_element(),
                ),
            })
            .children(save)
            .children(cancel);

        out.child(self.campaign_field(view, Field::Name, "Name", "Evening posts", cx))
            .child(template)
            .child(accounts)
            .child(self.campaign_field(view, Field::Times, "Times (at least two different hours)", "18:00, 21:00", cx))
            .children(hours)
            .child(mode)
            .child(cadence)
            .child(dates)
            .child(variants)
            .child(auto)
            .children(privacy)
            .children(preview)
            .children(form.error.as_ref().map(|e| note(Tone::Bad, e)))
            .child(actions)
    }
}
