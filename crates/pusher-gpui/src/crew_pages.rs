//! The Board (what each role is doing and on what) and the Accounts page
//! (a local registry of accounts plus a readiness card for TikTok's official
//! connection). Nothing here talks to TikTok.

use super::*;
use crate::social;
use crate::flow_model::*;

const ACCOUNT_HUES: [u32; 6] = [tokens::ACCENT, tokens::LILAC, tokens::PEACH, tokens::MINT, tokens::SKY_BLUE, tokens::ACCENT_STRONG];

fn hue_of(i: i64) -> u32 {
    ACCOUNT_HUES[i.rem_euclid(6) as usize]
}

fn caption(text: &str) -> Div {
    div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(muted(0.55)).child(text.to_uppercase())
}

fn channel_avatar(handle: &str, hue: u32, network: &str) -> Div {
    div().relative().size(px(44.0)).flex_none().flex().items_center().justify_center()
        .rounded_full().border_1().border_color(hex_a(hue, 0x78))
        .bg(hex_a(hue, 0x20)).text_color(rgb(hue))
        .font_weight(FontWeight::BOLD).text_size(px(18.0))
        .child(initial(handle))
        .child(div().absolute().right(px(-4.)).bottom(px(-3.)).rounded(px(7.))
            .bg(rgb(tokens::BG)).p(px(2.)).child(social::logo(network, 18.)))
}

impl PusherApp {
    // ------------------------------------------------------------- board --

    pub(crate) fn board_view(&self, _cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let now = crate::studio::now_secs();
        let cols: Vec<_> = s.board.iter().map(|c| {
            let busy = !c.active.is_empty();
            let assigned = s.assignments.iter().find(|a| a.role == c.role);
            let cards = c.active.iter().map(|j| {
                div().flex().flex_col().gap(px(3.0)).p(px(10.0)).rounded_md().border_1().border_color(hex_a(tokens::PEACH, 0x66)).bg(hex_a(tokens::PEACH, 0x10))
                    .child(div().flex().items_center().gap(px(6.0)).child(ui::pulse_dot(tokens::PEACH, 8.0, true)).child(div().flex_1().min_w_0().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child(j.label.clone())))
                    .child(div().font_family("monospace").text_size(px(11.5)).text_color(muted(0.7)).child(format!("{}/{}", j.provider, j.model)))
                    .child(div().text_size(px(11.5)).text_color(muted(0.55)).child(format!("{} for {}", if j.state == "queued" { "waiting" } else { "working" }, ago(now, j.created_at))))
            });
            let recent = c.recent.iter().map(|j| {
                let ok = j.state == "done";
                div().flex().flex_col().gap(px(1.0)).py(px(4.0))
                    .child(div().flex().items_center().gap(px(6.0)).child(div().text_size(px(12.0)).text_color(rgb(if ok { tokens::MINT } else { tokens::ACCENT_STRONG })).child(if ok { "✓" } else { "✗" }))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).text_color(muted(0.8)).child(j.label.clone()))
                        .child(div().flex_none().text_size(px(11.0)).text_color(muted(0.45)).child(format!("{} ago", ago(now, j.updated_at)))))
                    .children(j.error.clone().map(|e| div().text_size(px(11.0)).text_color(rgb(tokens::ACCENT_STRONG)).child(e)))
            });
            ui::panel().flex().flex_col().flex_1().min_w(px(240.0)).gap(px(8.0)).p(px(12.0))
                .child(div().flex().items_center().gap(px(8.0))
                    .child(ui::pulse_dot(if busy { tokens::PEACH } else { tokens::LABEL }, 9.0, busy))
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).child(role_label(&c.role)))
                    .child(div().flex_1())
                    .child(div().text_size(px(11.5)).text_color(muted(0.55)).child(if busy { "working" } else { "idle" })))
                .child(div().font_family("monospace").text_size(px(11.5)).text_color(match assigned { Some(_) => muted(0.7), None => rgb(tokens::PEACH) })
                    .child(match assigned { Some(a) => format!("{}/{}", a.provider, a.model), None => "no model assigned".into() }))
                .children(cards)
                .children((!busy).then(|| div().text_size(px(12.0)).text_color(muted(0.5)).child("Nothing in progress.")))
                .children((!c.recent.is_empty()).then(|| caption("Recent")))
                .children(recent)
        }).collect();
        ui::panel().id("board-pane").flex().flex_col().flex_1().min_h_0().gap(px(10.0)).p(px(12.0)).overflow_y_scroll()
            .child(div().text_size(px(12.0)).text_color(muted(0.65)).child("What each role is working on, and with which model. It refreshes while this tab is open."))
            .child(div().flex().flex_wrap().gap(px(10.0)).children(cols))
            .into_any_element()
    }

    // ---------------------------------------------------------- accounts --

    fn account_call(&mut self, name: &'static str, body: Value, what: &'static str, after: impl FnOnce(&mut Self) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.studio.message = Some((Tone::Info, format!("{what}…")));
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call(name, &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(_) => {
                        app.studio.message = Some((Tone::Good, format!("{what}: done.")));
                        after(app);
                        app.studio_reload(cx);
                        app.refresh_metrics(cx);
                    }
                    Err(e) => app.studio.message = Some((Tone::Bad, format!("{what} failed: {e}"))),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn accounts_view(&self, _frame: &Frame, _cx_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let onboarding = s.network_filter == "All" && !s.linked_only && s.accounts.is_empty()
            && s.available_accounts.is_empty() && !s.acc_form_open;
        let header = div().flex().flex_none().items_center().gap(px(8.0))
            .child(ui::page_title("users", "Accounts"))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.0))
                .text_color(muted(0.65)).children((!s.accounts.is_empty()).then(|| format!("{} in workspace", s.accounts.len()))))
            .children((!onboarding).then(|| button("acc-add-toggle", if s.acc_form_open { "Close" } else { "Add account" }, !s.acc_form_open).on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                app.studio.acc_form_open = !app.studio.acc_form_open;
                if app.studio.acc_form_open {
                    let f = app.studio.handle_focus.clone();
                    window.focus(&f, cx);
                }
                cx.notify();
            }))));
        let body = self.studio_gate(cx).unwrap_or_else(|| {
            let visible = |a: &&AccountView| a.matches_filter(s.network_filter, s.linked_only);
            let available: Vec<_> = s.available_accounts.iter().filter(visible).collect();
            let cards: Vec<_> = s.accounts.iter().filter(visible).map(|a| self.account_card(a, cx)).collect();
            div().id("accounts-body").flex().flex_col().flex_1().min_h_0().gap(px(10.0)).overflow_y_scroll()
                .child(div().flex().flex_none().flex_wrap().gap_2()
                    .children(["All", "TikTok", "YouTube", "Instagram"].map(|name| {
                        social::filter(name, s.network_filter == name)
                            .on_click(cx.listener(move |a, _, _, c| { a.studio.network_filter = name; c.notify() }))
                    }))
                    .children((s.linked_only || !s.accounts.is_empty() || !s.available_accounts.is_empty()).then(|| chip_button("linked-only".into(), "Linked only".into(), s.linked_only, tokens::MINT)
                        .flex().items_center().gap_1().h(px(34.)).rounded(px(11.))
                        .child(ui::icon(if s.linked_only { "circle-check" } else { "link" }, 14., rgb(tokens::MINT)))
                        .on_click(cx.listener(|a, _, _, c| { a.studio.linked_only = !a.studio.linked_only; c.notify() })))))
                .children((available.is_empty() && cards.is_empty() && (s.network_filter != "All" || s.linked_only))
                    .then(|| note(Tone::Info, "No accounts match these filters.")))
                .children(s.acc_form_open.then(|| self.account_form(cx)))
                .children((!available.is_empty()).then(|| {
                    div().flex().flex_col().gap_2().flex_none()
                        .child(caption("Link an existing account"))
                        .children(available.iter().map(|a| {
                            let id = a.id;
                            div().flex().items_center().gap_2()
                                .child(div().flex_1().min_w_0().truncate().child(a.handle.clone()))
                                .child(social::badge(a.platform().0, a.platform().1))
                                .child(button(SharedString::from(format!("attach-{id}")), "Add to workspace", false)
                                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                        app.account_call("workspace.link_account",
                                            json!({"workspace":app.client.workspace,"account":id}),
                                            "Add to workspace", |_| {}, cx);
                                    })))
                        }))
                }))
                .children(cards)
                .children(onboarding.then(|| {
                    ui::glass_card().flex().flex_none().flex_col().items_center().gap_3().p_4().pb_6()
                        .bg(ui::wash(0x2c1728, 0x100f18))
                        .child(social::constellation())
                        .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD)
                            .child("Add your first account"))
                        .child(div().text_size(px(13.0)).text_color(muted(0.74))
                            .child("Start with a TikTok handle. Connect it when you’re ready."))
                        .child(button("acc-add-first", "Add TikTok account", true).h(px(38.)).child(ui::icon("arrow-up-right", 16., rgb(tokens::BG))).on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                            app.studio.acc_form_open = true;
                            let f = app.studio.handle_focus.clone();
                            window.focus(&f, cx);
                            cx.notify();
                        })))
                }))
                .into_any_element()
        });
        div().id("accounts-page").flex().flex_col().flex_1().min_h_0().min_w_0().p(px(12.0)).gap(px(8.0))
            .child(header)
            .children(self.metrics.error.as_ref().map(|e| note(Tone::Bad, e)))
            .children(s.message.clone().map(|(t, m)| note(t, &m)))
            .child(body)
            .into_any_element()
    }

    fn account_form(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let hue = hue_of(s.acc_hue);
        let handle = s.acc_handle.trim();
        let preview = if handle.is_empty() { "@youraccount" } else { handle };
        let swatches = ["Rose", "Lilac", "Peach", "Mint", "Sky", "Coral"]
            .into_iter().enumerate().map(|(index, name)| {
                let i = index as i64;
                let selected = s.acc_hue == i;
                div().id(SharedString::from(format!("acc-hue-{i}")))
                    .aria_label(name).tab_index(0).cursor_pointer()
                    .size(px(30.0)).rounded_full().p(px(3.0))
                    .border_1().border_color(hex_a(hue_of(i), if selected { 255 } else { 0 }))
                    .focus(|st| st.border_color(rgb(tokens::TEXT)))
                    .hover(|st| st.bg(hex_a(tokens::TEXT, 0x20)))
                    .child(div().size_full().rounded_full().bg(rgb(hue_of(i)))
                        .flex().items_center().justify_center()
                        .children(selected.then(|| ui::icon("check", 14.0, rgb(tokens::BG)))))
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.studio.acc_hue = i;
                        cx.notify();
                    }))
            }).collect::<Vec<_>>();
        let identity = div().flex().items_center().gap_3().p_3()
            .rounded(px(12.0)).bg(hex_a(hue, 0x12)).border_1().border_color(hex_a(hue, 0x34))
            .child(channel_avatar(preview, hue, "TikTok"))
            .child(div().flex().flex_col().flex_1().min_w_0().gap_1()
                .child(caption("Account preview"))
                .child(div().truncate().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD)
                    .child(preview.to_owned()))
                .children((!s.acc_note.trim().is_empty()).then(|| {
                    div().truncate().text_size(px(12.0)).text_color(muted(0.72))
                        .child(s.acc_note.clone())
                })));
        ui::glass_card().flex().flex_none().flex_col().gap_3().p_4()
            .child(div().flex().items_center().gap_2().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD)
                .child(social::logo("TikTok", 28.)).child("New TikTok account"))
            .child(identity)
            .child(self.studio_field(Field::Handle, "acc-handle".into(), "TikTok handle", &s.acc_handle, "@youraccount", false, cx))
            .child(self.studio_field(Field::AccNote, "acc-note".into(), "Note (optional)", &s.acc_note, "What this account is for", false, cx))
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(caption("Calendar color")).children(swatches))
            .child(div().border_t_1().border_color(hex_a(tokens::TEXT, 0x1c)).pt_3()
                .text_size(px(12.5)).text_color(muted(0.74))
                .child("This saves the account in Pusher. Open its card to connect TikTok separately."))
            .child(div().flex().justify_end().gap_2()
                .child(button("acc-save", "Add account", true).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                    let body = json!({ "handle": app.studio.acc_handle, "note": app.studio.acc_note, "hue": app.studio.acc_hue });
                    app.account_call("account.add", body, "Add account", |a| {
                        a.studio.acc_form_open = false;
                        a.studio.acc_handle.clear();
                        a.studio.acc_note.clear();
                    }, cx);
                })))
                .child(button("acc-cancel", "Cancel", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.acc_form_open = false; cx.notify(); }))))
    }

    /// Ask the daemon to start a link, open TikTok in the owner's browser and follow its progress.
    fn account_link(&mut self, id: i64, cx: &mut Context<Self>) {
        let scopes = chosen_scopes(&self.studio.link_on);
        let client = self.client.clone();
        self.studio.message = Some((Tone::Info, "Starting the link…".into()));
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("account.link_start", &json!({ "id": id, "scopes": scopes }), SHORT) }).await;
            let _ = this.update(cx, |app, cx| match reply {
                Ok(v) => {
                    let url = v["url"].as_str().unwrap_or("").to_owned();
                    app.studio.links.insert(id, LinkUi { state: "waiting".into(), error: None, url: Some(url.clone()), seconds_left: v["seconds"].as_i64().unwrap_or(300) });
                    app.studio.message = None;
                    open_in_browser(&url);
                    app.account_follow_link(id, cx);
                    cx.notify();
                }
                Err(e) => {
                    app.studio.message = Some((Tone::Bad, format!("Could not start the link: {e}")));
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    /// Poll the daemon until the link ends, then reload so the card shows the new state.
    fn account_follow_link(&mut self, id: i64, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            for _ in 0..240 {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let c = client.clone();
                let reply = cx.background_executor().spawn(async move { c.call("account.link_status", &json!({ "id": id }), SHORT) }).await;
                let Ok(v) = reply else { continue };
                let link = parse_link(&v);
                let done = matches!(link.state.as_str(), "linked" | "failed" | "idle");
                let alive = this.update(cx, |app, cx| {
                    if link.state == "idle" {
                        app.studio.links.remove(&id);
                    } else {
                        app.studio.links.insert(id, link.clone());
                    }
                    if link.state == "linked" {
                        app.studio.message = Some((Tone::Good, "Account linked.".into()));
                        app.studio_reload(cx);
                        app.refresh_metrics(cx);
                    }
                    cx.notify();
                });
                if alive.is_err() || done {
                    return;
                }
            }
        }).detach();
    }

    fn account_card(&self, a: &AccountView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let id = a.id;
        let hue = hue_of(a.hue);
        let open = s.acc_selected == Some(id);
        let (label, label_hue) = auth_label(&a.auth_state, a.has_credentials);
        let linked = a.auth_state == "linked";
        let confirming = s.acc_confirm == Some(id);
        let link = s.links.get(&id).filter(|l| l.state != "linked");
        let shown_name = a.display_name.clone().filter(|n| !n.is_empty());
        let head = div().id(SharedString::from(format!("acc-{id}"))).flex().items_center().gap(px(12.0)).cursor_pointer()
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.acc_selected = if app.studio.acc_selected == Some(id) { None } else { Some(id) };
                app.studio.acc_key.clear();
                app.studio.acc_secret.clear();
                cx.notify();
            }))
            .child(channel_avatar(&a.handle, hue, a.platform().0))
            .child(div().flex().flex_col().flex_1().min_w_0()
                .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).truncate().child(a.handle.clone()))
                .children(shown_name.clone().map(|n| div().text_size(px(12.0)).text_color(muted(0.75)).truncate().child(n)))
                .children((!a.note.is_empty()).then(|| div().text_size(px(11.5)).text_color(muted(0.5)).truncate().child(a.note.clone()))))
            .child(social::badge(a.platform().0, a.platform().1))
            .child(pill(label, label_hue))
            .child(ui::icon(if open { "chevron-down" } else { "chevron-right" }, 14.0, rgb(tokens::ACCENT)));

        if a.network != "tiktok" {
            return ui::glass_card().flex_none().flex().flex_col().p_3().child(head)
                .children(open.then(|| note(Tone::Info, "Only TikTok connections are supported right now.")));
        }
        // Real numbers, only for a linked account.
        let stats = linked.then(|| {
            let stat = |name: &str, n: Option<i64>| div().flex().flex_col().gap(px(1.0)).min_w(px(70.0))
                .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child(count_or_dash(n)))
                .child(div().text_size(px(11.0)).text_color(muted(0.55)).child(name.to_owned()));
            let granted_stats = a.scopes.as_deref().is_some_and(|sc| sc.split(',').any(|x| x == "user.info.stats"));
            div().flex().flex_col().gap(px(6.0)).mt(px(8.0))
                .child(div().flex().flex_wrap().gap(px(18.0)).child(stat("followers", a.followers)).child(stat("following", a.following)).child(stat("likes", a.likes)).child(stat("videos", a.videos)))
                .children(self.metrics.account(id))
                .children((!a.metrics_scope).then(|| div().flex().flex_wrap().gap_2().items_center()
                    .child(note(Tone::Info, "Link again to see video numbers"))
                    .child(button(format!("relink-{id}"), "Link again", false)
                        .on_click(cx.listener(move |app, _, _, c| {
                            app.studio.acc_selected = Some(id);
                            app.studio.acc_key.clear();
                            app.studio.acc_secret.clear();
                            c.notify();
                        })))))
                .children((!granted_stats).then(|| note(Tone::Info, "Follower numbers were not requested when this account was linked. Link it again with “Follower numbers” on to see them.")))
                .children(a.stats_at.map(|t| div().text_size(px(11.0)).text_color(muted(0.45)).child(format!("Updated {} ago", ago(crate::studio::now_secs(), t)))))
                .children(a.relink_soon.then(|| note(Tone::Bad, "TikTok's authorization for this account ends within two weeks. Unlink it and link it again to renew it.")))
        });

        let details = open.then(|| {
            let can_edit_keys = !linked;
            let ready = a.has_credentials;
            let link_panel = link.map(|l| {
                let url = l.url.clone().unwrap_or_default();
                let (copy_url, open_url) = (url.clone(), url.clone());
                div().flex().flex_col().gap(px(8.0)).p(px(12.0)).rounded_md().border_1().border_color(hex_a(tokens::SKY_BLUE, 0x55)).bg(hex_a(tokens::SKY_BLUE, 0x0c))
                    .child(match l.state.as_str() {
                        "waiting" => div().flex().flex_col().gap(px(6.0))
                            .child(div().flex().items_center().gap(px(8.0)).child(ui::pulse_dot(tokens::SKY_BLUE, 9.0, true)).child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child("Waiting for you to approve in TikTok…")).child(div().text_size(px(11.5)).text_color(muted(0.55)).child(format!("{} s left", l.seconds_left))))
                            .child(div().text_size(px(12.0)).text_color(muted(0.7)).child("Your browser should have opened TikTok. Sign in with the account you want to link and approve. If nothing opened, use the buttons below."))
                            .child(div().flex().flex_wrap().gap(px(8.0))
                                .child(button(SharedString::from(format!("acc-open-{id}")), "Open TikTok again", true).on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_in_browser(&open_url))))
                                .child(button(SharedString::from(format!("acc-copy-{id}")), "Copy link", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_url.clone()));
                                    app.studio.message = Some((Tone::Good, "Link copied.".into()));
                                    cx.notify();
                                })))
                                .child(button(SharedString::from(format!("acc-cancel-link-{id}")), "Cancel", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    app.studio.links.remove(&id);
                                    app.account_call("account.link_cancel", json!({ "id": id }), "Cancel", |_| {}, cx);
                                })))),
                        "exchanging" => div().flex().items_center().gap(px(8.0)).child(ui::pulse_dot(tokens::MINT, 9.0, true)).child(div().text_size(px(13.0)).child("Finishing the link with TikTok…")),
                        _ => div().flex().flex_col().gap(px(6.0)).child(note(Tone::Bad, l.error.as_deref().unwrap_or("The link did not complete."))),
                    })
            });
            div().flex().flex_col().gap(px(10.0)).mt(px(6.0)).pt(px(10.0)).border_t_1().border_color(hex_a(tokens::TEXT, 0x18))
                .children(a.link_error.clone().map(|e| note(Tone::Bad, &e)))
                .children(if linked {
                    None
                } else {
                    Some(div().flex().flex_col().gap(px(8.0))
                        .child(div().text_size(px(12.0)).text_color(muted(0.7)).child("1. Create your TikTok developer app at developers.tiktok.com and add the Login Kit and Content Posting API products. 2. In Login Kit, register this redirect address (the port changes each time, so keep the *): "))
                        .child(div().font_family("monospace").text_size(px(12.5)).text_color(rgb(tokens::SKY_BLUE)).child("http://127.0.0.1:*/callback/"))
                        .child(div().text_size(px(12.0)).text_color(muted(0.7)).child("3. Paste its client key and secret below. 4. Choose what Pusher may do and link the account. Until your app passes TikTok's audit, posts can only be private.")))
                })
                .children(can_edit_keys.then(|| self.studio_field(Field::ClientKey, "acc-key".into(), if a.has_credentials { "Client key (saved: type to replace)" } else { "Client key" }, &s.acc_key, "From your TikTok developer app", false, cx)))
                .children(can_edit_keys.then(|| self.studio_field(Field::ClientSecret, "acc-secret".into(), if a.has_credentials { "Client secret (saved: type to replace)" } else { "Client secret" }, &masked(&s.acc_secret), "Stored privately, never displayed", false, cx)))
                .children(can_edit_keys.then(|| div().flex().flex_wrap().items_center().gap(px(8.0))
                    .child(button(SharedString::from(format!("acc-keys-{id}")), "Save keys", true).opacity(if s.acc_key.trim().is_empty() || s.acc_secret.trim().is_empty() { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if app.studio.acc_key.trim().is_empty() || app.studio.acc_secret.trim().is_empty() { return; }
                        let body = json!({ "id": id, "client_key": app.studio.acc_key, "client_secret": app.studio.acc_secret });
                        app.account_call("account.set_oauth", body, "Save keys", |a| { a.studio.acc_key.clear(); a.studio.acc_secret.clear(); }, cx);
                    })))
                    .children(a.has_credentials.then(|| button(SharedString::from(format!("acc-clear-{id}")), "Remove keys", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.account_call("account.clear_oauth", json!({ "id": id }), "Remove keys", |_| {}, cx);
                    }))))))
                .children((!linked && ready).then(|| {
                    let toggles: Vec<_> = LINK_SCOPES.iter().enumerate().map(|(i, (_, name, why, _))| {
                        let on = s.link_on.get(i).copied().unwrap_or(false);
                        div().flex().flex_col().gap(px(1.0))
                            .child(chip_button(SharedString::from(format!("scope-{id}-{i}")), format!("{}{name}", if on { "✓ " } else { "" }), on, tokens::MINT).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                if let Some(v) = app.studio.link_on.get_mut(i) { *v = !*v; }
                                cx.notify();
                            })))
                            .child(div().text_size(px(10.5)).text_color(muted(0.45)).max_w(px(190.0)).child(*why))
                    }).collect();
                    div().flex().flex_col().gap(px(8.0))
                        .child(div().text_size(px(11.0)).text_color(muted(0.7)).child("What Pusher may do on this account. Turn off anything your TikTok app is not approved for, or TikTok will refuse."))
                        .child(div().flex().flex_wrap().gap(px(10.0)).children(toggles))
                }))
                .children((linked && !a.metrics_scope).then(|| note(Tone::Info,
                    "Disconnect TikTok globally first. This affects every workspace using this account. Then enable Video numbers and link again.")))
                .children(link_panel)
                .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                    .children((!linked && ready && link.is_none_or(|l| l.state == "failed")).then(|| {
                        button(SharedString::from(format!("acc-link-{id}")), if a.auth_state == "needs_relink" { "Link again" } else { "Link TikTok account" }, true).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.account_link(id, cx)))
                    }))
                    .children(linked.then(|| button(SharedString::from(format!("acc-refresh-{id}")), "Refresh numbers", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.account_call("account.refresh_profile", json!({ "id": id }), "Refresh", |_| {}, cx);
                    }))))
                    .children(linked.then(|| button(SharedString::from(format!("acc-unlink-{id}")), "Disconnect TikTok globally", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.account_call("account.unlink", json!({ "id": id }), "Unlink", |_| {}, cx);
                    }))))
                    .child(div().flex_1())
                    .child(button(SharedString::from(format!("acc-del-{id}")), if confirming { "Click again to remove" } else { "Remove from workspace" }, false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if app.studio.acc_confirm == Some(id) {
                            app.studio.acc_confirm = None;
                            app.account_call("workspace.unlink_account", json!({ "workspace": app.client.workspace, "account": id }), "Remove from workspace", |a| a.studio.acc_selected = None, cx);
                        } else {
                            app.studio.acc_confirm = Some(id);
                            cx.notify();
                        }
                    }))))
        });
        ui::glass_card().flex().flex_none().flex_col().p(px(14.0)).child(head).children(stats).children(details)
    }
}

/// Open the owner's default browser. The address is TikTok's own authorization page.
fn open_in_browser(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://127.0.0.1") {
        let _ = std::process::Command::new("xdg-open").arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }
}
