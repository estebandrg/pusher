//! Scheduling a variant and publishing it, from the variant's card, to the network of
//! its account (TikTok, YouTube or Instagram). Publishing always needs the owner's explicit
//! choices: who can see the post (what that network offers), the caption, and a confirmation.
//! An account whose `readiness` says it cannot publish never opens the panel: it shows what is missing.

use super::*;
mod calendar;

fn caption(text: &str) -> Div {
    div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(muted(0.55)).child(text.to_uppercase())
}

fn tz() -> jiff::tz::TimeZone {
    jiff::tz::TimeZone::system()
}

impl PusherApp {
    /// Test hook: PUSHER_SCHED_OPEN=<variant id> or PUSHER_PUB_OPEN=<variant id> opens that
    /// panel a few seconds after start, as a click would.
    pub(crate) fn studio_demo_open(cx: &mut Context<Self>) {
        let sched: Option<i64> = dev_var("PUSHER_SCHED_OPEN").and_then(|v| v.parse().ok());
        let publish: Option<i64> = dev_var("PUSHER_PUB_OPEN").and_then(|v| v.parse().ok());
        if sched.is_none() && publish.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(9)).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(id) = sched {
                    app.studio.sched_open = Some(id);
                    app.studio.sched_account = app.studio.accounts.first().map(|a| a.id);
                    if dev_var("PUSHER_SCHED_AUTO").is_some() {
                        app.studio.sched_auto = true;
                        if let Some(acc) = app.studio.sched_account {
                            app.load_creator(acc, cx);
                        }
                    }
                }
                if let Some(id) = publish {
                    if let Some(v) = app.studio.variants.iter().find(|v| v.id == id).cloned() {
                        app.open_publish(&v, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A plain command whose reply only needs a reload and a message.
    fn pub_call(&mut self, name: &'static str, body: Value, what: &'static str, after: impl FnOnce(&mut Self) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let calendar_time = (self.page == Page::Calendar && name == "variant.schedule")
            .then(|| body["at"].as_i64()).flatten();
        self.studio.message = Some((Tone::Info, format!("{what}…")));
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call(name, &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(_) => {
                        app.studio.message = Some((Tone::Good, format!("{what}: done.")));
                        after(app);
                        if let Some(at) = calendar_time {
                            app.calendar_scheduled(at, cx);
                        }
                        app.studio_reload(cx);
                    }
                    Err(e) => app.studio.message = Some((Tone::Bad, format!("{what} failed: {e}"))),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn variant_schedule(&mut self, v: &VariantView, render_now: bool, cx: &mut Context<Self>) {
        let s = &self.studio;
        let Some(account) = s.sched_account else {
            self.studio.message = Some((Tone::Bad, "Choose the account this video is for.".into()));
            cx.notify();
            return;
        };
        let parsed = if render_now {
            let at = crate::studio::now_secs() + 120;
            jiff::Timestamp::from_second(at).map(|t| (at, t.to_zoned(tz()).hour() as u8)).map_err(|e| e.to_string())
        } else {
            parse_local_datetime(&s.sched_date, &s.sched_time, &tz())
        };
        match parsed {
            Err(e) => {
                self.studio.message = Some((Tone::Bad, e));
                cx.notify();
            }
            Ok((at, hour)) => {
                let id = v.id;
                let mut body = json!({ "id": id, "account_id": account, "at": at, "local_hour": hour });
                if s.sched_auto {
                    let chosen = s.accounts.iter().find(|a| a.id == account);
                    let network = chosen.map_or("tiktok", |a| a.network.as_str());
                    if let Some(lines) = chosen.and_then(publish_gate) {
                        self.studio.message = Some((Tone::Bad, format!("This account cannot publish automatically yet. {}", lines.join(" "))));
                        cx.notify();
                        return;
                    }
                    let (Some(privacy), true) = (effective_privacy(network, s.pub_privacy.as_deref()), s.pub_consent) else {
                        self.studio.message = Some((Tone::Bad, "To publish automatically, choose who can see the post and confirm it.".into()));
                        cx.notify();
                        return;
                    };
                    body["auto_publish"] = consent_fields(network, &privacy, &s.pub_caption, s.pub_allow, s.pub_ai);
                }
                self.pub_call("variant.schedule", body, "Schedule", |a| { a.studio.sched_open = None; a.studio.sched_auto = false; a.studio.pub_consent = false; }, cx);
            }
        }
    }

    /// Ask TikTok (through the daemon) what `account` may post, for the choices below.
    fn load_creator(&mut self, account: i64, cx: &mut Context<Self>) {
        self.studio.creator = None;
        self.studio.creator_error = None;
        self.studio.pub_privacy = None;
        // Only TikTok has per-account options to load.
        if self.studio.accounts.iter().find(|a| a.id == account).is_some_and(|a| !is_tiktok(&a.network)) {
            cx.notify();
            return;
        }
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("account.creator_info", &json!({ "id": account }), LONG) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(info) => {
                        let c = parse_creator(account, &info);
                        app.studio.pub_allow = [!c.comment_disabled, !c.duet_disabled, !c.stitch_disabled];
                        app.studio.creator = Some(c);
                    }
                    Err(e) => app.studio.creator_error = Some(e),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn open_publish(&mut self, v: &VariantView, cx: &mut Context<Self>) {
        let s = &mut self.studio;
        s.pub_open = Some(v.id);
        s.creator = None;
        s.creator_error = None;
        s.pub_privacy = None;
        s.pub_consent = false;
        s.pub_allow = [true; 3];
        s.pub_ai = true;
        s.pub_caption = if v.caption.is_empty() { v.title.clone() } else { v.caption.clone() };
        let handle = v.slot.as_ref().map(|x| x.account.clone()).unwrap_or_default();
        let Some(found) = account_for_handle(&s.accounts, &handle).cloned() else {
            s.creator_error = Some(format!("{handle} is not a registered account."));
            cx.notify();
            return;
        };
        // An account that cannot publish shows what is missing (the panel); nothing to ask.
        if publish_gate(&found).is_some() {
            cx.notify();
            return;
        }
        // YouTube and Instagram have no per-account options to load.
        if !is_tiktok(&found.network) {
            s.pub_privacy = effective_privacy(&found.network, None);
            cx.notify();
            return;
        }
        let account = found.id;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("account.creator_info", &json!({ "id": account }), LONG) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(info) => {
                        let c = parse_creator(account, &info);
                        // Interaction settings the creator turned off stay off.
                        app.studio.pub_allow = [!c.comment_disabled, !c.duet_disabled, !c.stitch_disabled];
                        app.studio.creator = Some(c);
                    }
                    Err(e) => app.studio.creator_error = Some(e),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// `draft`: send it to the owner's TikTok inbox (no privacy or caption; they add a trending sound in the app) instead of posting it.
    fn do_publish(&mut self, v: &VariantView, draft: bool, cx: &mut Context<Self>) {
        let s = &self.studio;
        let handle = v.slot.as_ref().map(|x| x.account.clone()).unwrap_or_default();
        let found = account_for_handle(&s.accounts, &handle);
        let network = found.map_or("tiktok".to_owned(), |a| a.network.clone());
        let label = found.map_or_else(|| "TikTok".to_owned(), |a| a.network_label());
        let privacy = if draft { Some("SELF_ONLY".to_owned()) } else { effective_privacy(&network, s.pub_privacy.as_deref()) };
        let (Some(slot), Some(privacy)) = (v.slot_id, privacy) else { return };
        if !s.pub_consent {
            self.studio.message = Some((Tone::Bad, "Confirm that you want to post this video first.".into()));
            cx.notify();
            return;
        }
        let mut body = consent_fields(&network, &privacy, &s.pub_caption, s.pub_allow, s.pub_ai);
        body["id"] = json!(slot);
        if draft {
            body["mode"] = json!("draft");
        }
        self.pub_call("slot.publish", body, if draft { "Send as draft" } else { "Publish" }, |a| { a.studio.pub_open = None; a.studio.pub_consent = false; }, cx);
        self.follow_publish(slot, label, draft, cx);
    }

    /// Check the post's progress until the network decides, refreshing the card as it goes.
    fn follow_publish(&mut self, slot: i64, label: String, draft: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            for _ in 0..400 {
                cx.background_executor().timer(Duration::from_millis(2000)).await;
                let c = client.clone();
                let reply = cx.background_executor().spawn(async move { c.call("publish.status", &json!({ "slot_id": slot }), SHORT) }).await;
                let status = reply.ok().and_then(|v| v["status"].as_str().map(str::to_owned)).unwrap_or_default();
                let done = matches!(status.as_str(), "complete" | "failed");
                if this.update(cx, |app, cx| {
                    app.studio_reload(cx);
                    if done {
                        app.studio.message = Some(if status == "complete" && draft { (Tone::Good, "Sent to your TikTok inbox as a draft. Open TikTok, add a trending sound and post it.".to_owned()) } else if status == "complete" { (Tone::Good, format!("Published on {label}.")) } else { (Tone::Bad, "Publishing failed. The card says why.".into()) });
                    }
                }).is_err() || done {
                    return;
                }
            }
        }).detach();
    }

    pub(crate) fn variant_publishing(&self, v: &VariantView, cx: &mut Context<Self>) -> Option<Div> {
        let s = &self.studio;
        let (phase, hue) = variant_phase(v);
        let active = matches!(v.status.as_str(), "scheduled" | "rendering" | "ready" | "sent_to_inbox" | "published");
        let id = v.id;
        let when = v.slot.as_ref().map(|x| format!("{} · {}", x.account, fmt_local(x.at, &tz())));
        let failure = v.publish.as_ref().filter(|p| p.status == "failed").and_then(|p| p.error.clone());
        let v_for_unsched = v.clone();
        let mut out = div().flex().flex_col().gap(px(8.0)).pt(px(6.0)).border_t_1().border_color(hex_a(tokens::TEXT, 0x14));
        let mut any = false;

        if active || v.publish.is_some() {
            any = true;
            out = out.child(div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(pill(phase, hue))
                .children(when.map(|w| div().text_size(px(12.0)).text_color(muted(0.7)).child(w)))
                .children(v.slot.as_ref().and_then(|x| x.reason.clone()).filter(|_| matches!(v.status.as_str(), "published" | "sent_to_inbox")).map(|r| div().text_size(px(11.5)).text_color(muted(0.5)).child(r))));
        }
        out = out.children(failure.map(|e| note(Tone::Bad, &e)));

        // Approved: choose when and for which account.
        if v.status == "approved" {
            any = true;
            let open = s.sched_open == Some(id);
            out = out.child(button(SharedString::from(format!("sched-toggle-{id}")), if open { "Close" } else { "Schedule…" }, true).on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                app.studio.sched_open = if app.studio.sched_open == Some(id) { None } else { Some(id) };
                if app.studio.sched_open.is_some() {
                    if app.studio.sched_account.is_none() { app.studio.sched_account = app.studio.accounts.first().map(|a| a.id); }
                    let f = app.studio.sched_focus.clone();
                    window.focus(&f, cx);
                }
                cx.notify();
            })));
            if open {
                out = out.child(self.schedule_form(v, cx));
            }
        }

        // Scheduled or ready: it can be unscheduled; ready: it can be published.
        if matches!(v.status.as_str(), "scheduled" | "ready" | "sent_to_inbox") {
            any = true;
            let mut row = div().flex().flex_wrap().gap(px(8.0));
            if matches!(v.status.as_str(), "ready" | "sent_to_inbox") {
                let open = s.pub_open == Some(id);
                let vp = v.clone();
                row = row.child(button(SharedString::from(format!("pub-toggle-{id}")), if open { "Close" } else if v.status == "sent_to_inbox" { "Publish or send again…" } else { "Publish…" }, true).on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                    if app.studio.pub_open == Some(vp.id) { app.studio.pub_open = None; cx.notify(); } else { app.open_publish(&vp, cx); let f = app.studio.caption_focus.clone(); window.focus(&f, cx); }
                })));
            }
            row = row.child(button(SharedString::from(format!("unsched-{id}")), "Unschedule", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.pub_call("variant.unschedule", json!({ "id": v_for_unsched.id }), "Unschedule", |_| {}, cx);
            })));
            out = out.child(row);
        }
        if matches!(v.status.as_str(), "ready" | "sent_to_inbox") && s.pub_open == Some(id) {
            out = out.child(self.publish_panel(v, cx));
        }
        any.then_some(out)
    }

    fn schedule_form(&self, v: &VariantView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let id = v.id;
        let accounts: Vec<_> = s.accounts.iter().map(|a| {
            let aid = a.id;
            let suffix = if a.auth_state != "linked" { " · not linked" } else if a.cannot_publish() { " · cannot publish yet" } else { "" };
            chip_button(SharedString::from(format!("sched-acc-{id}-{aid}")), format!("{} · {}{suffix}", a.handle, a.network_label()), s.sched_account == Some(aid), tokens::MINT)
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio.sched_account = Some(aid);
                    if app.studio.sched_auto { app.load_creator(aid, cx); }
                    cx.notify();
                }))
        }).collect();
        let vv = v.clone();
        let vn = v.clone();
        let example = example_slot_now();
        div().flex().flex_col().gap(px(8.0)).p(px(10.0)).rounded_md().bg(ui::card_wash(0x20182c,0x101020))
            .child(div().text_size(px(12.0)).text_color(muted(0.7)).child("Pusher renders the video ahead of time and keeps it ready. Unless you turn on automatic posting below, it never posts by itself: you publish it from here when it is ready."))
            .child(div().flex().flex_wrap().items_center().gap(px(6.0)).child(caption("Account")).children(accounts))
            .children(s.accounts.is_empty().then(|| note(Tone::Bad, "Add an account in Accounts first.")))
            .children(s.sched_account.and_then(|a| s.accounts.iter().find(|x| x.id == a)).filter(|a| a.cannot_publish()).map(|a| {
                note(Tone::Info, &format!("{} cannot publish to {} yet ({}). You can still schedule it and post by hand once it is ready.", a.handle, a.network_label(), a.missing_messages().first().cloned().unwrap_or_default()))
            }))
            .child(div().flex().flex_wrap().gap(px(10.0))
                .child(div().w(px(150.0)).child(self.studio_field(Field::SchedDate, "sched-date".into(), "Date (your time)", &s.sched_date, &example.0, false, cx)))
                .child(div().w(px(110.0)).child(self.studio_field(Field::SchedTime, "sched-time".into(), "Time", &s.sched_time, &example.1, false, cx))))
            .child(self.auto_publish_choice(v, cx))
            .child(div().flex().flex_wrap().gap(px(8.0))
                .child(button(SharedString::from(format!("sched-go-{id}")), "Schedule", true).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.variant_schedule(&vv, false, cx))))
                .when(self.page != Page::Calendar, |d| d.child(button(SharedString::from(format!("sched-now-{id}")), "Render now", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.variant_schedule(&vn, true, cx))))))
    }

    /// Opt-in: post automatically at the scheduled time, with choices made now.
    fn auto_publish_choice(&self, v: &VariantView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let id = v.id;
        let caption_default = if v.caption.is_empty() { v.title.clone() } else { v.caption.clone() };
        let toggle = chip_button(SharedString::from(format!("auto-{id}")), format!("{}Publish automatically at this time", if s.sched_auto { "✓ " } else { "" }), s.sched_auto, tokens::ACCENT)
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.sched_auto = !app.studio.sched_auto;
                app.studio.pub_consent = false;
                if app.studio.sched_auto {
                    app.studio.pub_caption = caption_default.clone();
                    app.studio.pub_ai = true;
                    if let Some(acc) = app.studio.sched_account {
                        app.load_creator(acc, cx);
                    }
                }
                cx.notify();
            }));
        let mut out = div().flex().flex_col().gap(px(8.0)).child(toggle);
        if !s.sched_auto {
            return out.child(div().text_size(px(11.0)).text_color(muted(0.5)).child("Off: the video is rendered and waits for you to publish it."));
        }
        let acc = s.sched_account.and_then(|a| s.accounts.iter().find(|x| x.id == a));
        let network = acc.map_or("tiktok", |a| a.network.as_str()).to_owned();
        let net = acc.map_or_else(|| "TikTok".to_owned(), |a| a.network_label());
        if acc.is_none_or(|a| a.auth_state != "linked") {
            return out.child(note(Tone::Bad, &format!("This account is not linked to {net}, so it cannot publish automatically. Link it in Accounts.")));
        }
        if let Some(lines) = acc.and_then(publish_gate) {
            return out.child(note(Tone::Bad, "This account cannot publish automatically yet:")).children(lines.into_iter().map(|l| note(Tone::Bad, &l)));
        }
        let tiktok = is_tiktok(&network);
        if tiktok && s.creator.as_ref().is_none_or(|c| Some(c.account_id) != s.sched_account) {
            if let Some(e) = &s.creator_error {
                return out.child(note(Tone::Bad, e));
            }
            let acc = s.sched_account;
            return out.child(div().flex().items_center().gap(px(8.0)).child(div().text_size(px(12.0)).text_color(muted(0.6)).child("Asking TikTok what this account can post…"))
                .child(button(SharedString::from(format!("auto-load-{id}")), "Load", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| { if let Some(a) = acc { app.load_creator(a, cx); } }))));
        }
        let options: Vec<(String, String)> = if tiktok {
            s.creator.as_ref().map(|c| c.options.iter().map(|o| (o.clone(), privacy_label(o).to_owned())).collect()).unwrap_or_default()
        } else {
            fixed_privacy_choices(&network).iter().map(|(l, t)| ((*l).to_owned(), (*t).to_owned())).collect()
        };
        let chosen = effective_privacy(&network, s.pub_privacy.as_deref());
        let levels: Vec<_> = options.into_iter().map(|(level, text)| {
            let on = chosen.as_deref() == Some(level.as_str());
            chip_button(SharedString::from(format!("auto-priv-{id}-{level}")), text, on, tokens::SKY_BLUE).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| { app.studio.pub_privacy = Some(level.clone()); cx.notify(); }))
        }).collect();
        out = out
            .child(div().flex().flex_col().gap(px(6.0)).child(caption("Who can see this post")).child(div().flex().flex_wrap().gap(px(6.0)).children(levels)))
            .child(self.studio_field(Field::PubCaption, "auto-caption".into(), "Caption", &s.pub_caption, "Describe the video", false, cx))
            .children(has_ai_label(&network).then(|| chip_button(SharedString::from(format!("auto-ai-{id}")), format!("{}Label as AI-generated", if s.pub_ai { "✓ " } else { "" }), s.pub_ai, tokens::LILAC).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.pub_ai = !app.studio.pub_ai; cx.notify(); }))))
            .child(chip_button(SharedString::from(format!("auto-consent-{id}")), format!("{}Post this video automatically at the time above", if s.pub_consent { "✓ " } else { "" }), s.pub_consent, tokens::ACCENT).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.pub_consent = !app.studio.pub_consent; cx.notify(); })))
            .child(div().text_size(px(11.0)).text_color(muted(0.5)).child("It posts once, at that time, only if Pusher is running and the video is rendered. If the time passes while Pusher is off, nothing is posted and the slot shows as missed."));
        out
    }

    fn publish_panel(&self, v: &VariantView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let id = v.id;
        let account = v.slot.as_ref().map(|x| x.account.clone()).unwrap_or_default();
        let acc = account_for_handle(&s.accounts, &account);
        let network = acc.map_or("tiktok", |a| a.network.as_str()).to_owned();
        let net = acc.map_or_else(|| "TikTok".to_owned(), |a| a.network_label());
        let tiktok = is_tiktok(&network);
        let panel = div().flex().flex_col().gap(px(10.0)).p(px(12.0)).rounded_md().border_1().border_color(hex_a(tokens::ACCENT, 0x44)).bg(rgb(tokens::PANEL));
        // An account that cannot publish directly but has the upload permission still sends drafts.
        if let (Some(lines), true) = (acc.and_then(publish_gate), acc.is_some_and(can_send_draft)) {
            let vd = v.clone();
            let blocker = draft_blocker(v, self.daemon_online);
            let ready = s.pub_consent && blocker.is_none();
            return panel
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(format!("{account} can only send drafts to {net}")))
                .children(lines.into_iter().map(|l| note(Tone::Bad, &l)))
                .child(div().text_size(px(12.0)).text_color(muted(0.65)).child("Posting directly needs the permission above. A draft goes to your TikTok inbox: open TikTok, add a trending sound and post it there."))
                .child(chip_button(SharedString::from(format!("consent-{id}")), format!("{}I want to send this video to {account}'s TikTok inbox", if s.pub_consent { "✓ " } else { "" }), s.pub_consent, tokens::ACCENT).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.pub_consent = !app.studio.pub_consent; cx.notify(); })))
                .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                    .child(button(SharedString::from(format!("pub-draft-{id}")), "Send as draft", true).opacity(if ready { 1.0 } else { 0.5 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if app.studio.pub_consent && draft_blocker(&vd, app.daemon_online).is_none() { app.do_publish(&vd, true, cx); }
                    })))
                    .children(blocker.map(|b| div().text_size(px(12.0)).text_color(muted(0.6)).child(b))));
        }
        // An account that cannot publish does not get a panel: it says what is missing.
        if let Some(lines) = acc.and_then(publish_gate) {
            return panel
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(format!("{account} cannot publish to {net} yet")))
                .children(lines.into_iter().map(|l| note(Tone::Bad, &l)))
                .child(div().text_size(px(12.0)).text_color(muted(0.65)).child("Fix this in Accounts, then open Publish again."));
        }
        let creator = if tiktok {
            if let Some(e) = &s.creator_error {
                return panel.child(note(Tone::Bad, e)).child(div().text_size(px(12.0)).text_color(muted(0.65)).child("Pusher needs TikTok's answer about what this account may post before it can publish."));
            }
            let Some(c) = &s.creator else {
                return panel.child(div().text_size(px(12.5)).text_color(muted(0.65)).child("Asking TikTok what this account can post…"));
            };
            Some(c)
        } else {
            None
        };
        let options: Vec<(String, String)> = match creator {
            Some(c) => c.options.iter().map(|o| (o.clone(), privacy_label(o).to_owned())).collect(),
            None => fixed_privacy_choices(&network).iter().map(|(l, t)| ((*l).to_owned(), (*t).to_owned())).collect(),
        };
        let chosen = effective_privacy(&network, s.pub_privacy.as_deref());
        let levels: Vec<_> = options.into_iter().map(|(level, text)| {
            let on = chosen.as_deref() == Some(level.as_str());
            chip_button(SharedString::from(format!("priv-{id}-{level}")), text, on, tokens::SKY_BLUE).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| { app.studio.pub_privacy = Some(level.clone()); cx.notify(); }))
        }).collect();
        let allow = |i: usize, label: &str, disabled: bool, cx: &mut Context<Self>| {
            let on = s.pub_allow[i] && !disabled;
            chip_button(SharedString::from(format!("allow-{id}-{i}")), format!("{}{label}{}", if on { "✓ " } else { "" }, if disabled { " (off in your TikTok settings)" } else { "" }), on, tokens::MINT).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                let off = app.studio.creator.as_ref().is_some_and(|c| [c.comment_disabled, c.duet_disabled, c.stitch_disabled][i]);
                if !off { app.studio.pub_allow[i] = !app.studio.pub_allow[i]; }
                cx.notify();
            }))
        };
        let vp = v.clone();
        let consented = chosen.is_some() && s.pub_consent;
        let blocker = publish_blocker(v, consented, self.daemon_online).or(if chosen.is_some() && !s.pub_consent { Some("Confirm that you want to post this video.") } else { None });
        let title = match creator {
            Some(c) => format!("Publish to @{} on TikTok", c.username.trim_start_matches('@')),
            None => format!("Publish to {account} on {net}"),
        };
        let level_hint = match network.as_str() {
            "youtube" => "Google keeps every upload private until it audits your API project, whatever you choose here.".to_owned(),
            "instagram" => "Instagram publishes Reels to everyone: there is no private option.".to_owned(),
            _ => "These are the options TikTok offers this account right now. If your TikTok app has not passed its audit, only “Only me” will work.".to_owned(),
        };
        let net_for_click = network.clone();
        panel
            .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().flex().flex_col().gap(px(6.0)).child(caption("Who can see this post")).child(div().flex().flex_wrap().gap(px(6.0)).children(levels))
                .child(div().text_size(px(11.0)).text_color(muted(0.5)).child(level_hint)))
            .child(self.studio_field(Field::PubCaption, "pub-caption".into(), if tiktok { "Caption (hashtags and @mentions work)" } else { "Caption" }, &s.pub_caption, "Describe the video", false, cx))
            .children(creator.map(|c| div().flex().flex_wrap().gap(px(6.0)).child(allow(0, "Comments", c.comment_disabled, cx)).child(allow(1, "Duets", c.duet_disabled, cx)).child(allow(2, "Stitches", c.stitch_disabled, cx))))
            .children(has_ai_label(&network).then(|| div().flex().flex_col().gap(px(3.0))
                .child(chip_button(SharedString::from(format!("ai-{id}")), format!("{}Label as AI-generated", if s.pub_ai { "✓ " } else { "" }), s.pub_ai, tokens::LILAC).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.pub_ai = !app.studio.pub_ai; cx.notify(); })))
                .child(div().text_size(px(10.5)).text_color(muted(0.45)).child("Platforms require AI-generated content to be labelled. Turn this off only if it does not apply."))))
            .child(div().flex().flex_col().gap(px(3.0))
                .child(chip_button(SharedString::from(format!("consent-{id}")), format!("{}I want to post this video to {account}", if s.pub_consent { "✓ " } else { "" }), s.pub_consent, tokens::ACCENT).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.pub_consent = !app.studio.pub_consent; cx.notify(); })))
                .child(div().text_size(px(10.5)).text_color(muted(0.45)).child(format!("By continuing you agree that Pusher sends this video and caption to {net} on your behalf."))))
            .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(button(SharedString::from(format!("pub-go-{id}")), "Publish now", true).opacity(if blocker.is_some() { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let ok = effective_privacy(&net_for_click, app.studio.pub_privacy.as_deref()).is_some() && app.studio.pub_consent;
                    if publish_blocker(&vp, ok, app.daemon_online).is_none() { app.do_publish(&vp, false, cx); }
                })))
                .children(tiktok.then(|| {
                    let vd = v.clone();
                    let ready = s.pub_consent && draft_blocker(v, self.daemon_online).is_none();
                    button(SharedString::from(format!("pub-draft-{id}")), "Send as draft", false).opacity(if ready { 1.0 } else { 0.5 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if app.studio.pub_consent && draft_blocker(&vd, app.daemon_online).is_none() { app.do_publish(&vd, true, cx); }
                    }))
                }))
                .children(blocker.map(|b| div().text_size(px(12.0)).text_color(muted(0.6)).child(b))))
            .children(tiktok.then(|| div().text_size(px(11.0)).text_color(muted(0.5)).child("Trending sounds cannot be added through TikTok's API. “Send as draft” puts the video in your TikTok inbox so you add a sound in the app and post it there (needs the Upload videos permission).")))
    }
}
