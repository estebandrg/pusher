//! The Board (what each role is doing and on what) and the Accounts page
//! (a local registry of accounts plus a readiness card for TikTok's official
//! connection). Nothing here talks to TikTok.

use super::*;
use crate::flow_model::*;

const ACCOUNT_HUES: [u32; 6] = [tokens::ACCENT, tokens::LILAC, tokens::PEACH, tokens::MINT, tokens::SKY_BLUE, tokens::ACCENT_STRONG];

fn hue_of(i: i64) -> u32 {
    ACCOUNT_HUES[i.rem_euclid(6) as usize]
}

fn caption(text: &str) -> Div {
    div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(muted(0.55)).child(text.to_uppercase())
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
        let header = div().flex().flex_none().items_center().gap(px(8.0))
            .child(ui::icon("users", 20.0, rgb(tokens::ACCENT)))
            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child("Accounts"))
            .child(div().text_size(px(12.0)).text_color(muted(0.6)).child("TikTok channels you publish to"))
            .child(div().flex_1())
            .child(button("acc-add-toggle", if s.acc_form_open { "Close" } else { "Add account" }, true).on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                app.studio.acc_form_open = !app.studio.acc_form_open;
                if app.studio.acc_form_open {
                    let f = app.studio.handle_focus.clone();
                    window.focus(&f, cx);
                }
                cx.notify();
            })));
        let body = self.studio_gate(cx).unwrap_or_else(|| {
            let cards: Vec<_> = s.accounts.iter().map(|a| self.account_card(a, cx)).collect();
            div().id("accounts-body").flex().flex_col().flex_1().min_h_0().gap(px(10.0)).overflow_y_scroll()
                .children(s.acc_form_open.then(|| self.account_form(cx)))
                .children(cards)
                .children((s.accounts.is_empty() && !s.acc_form_open).then(|| {
                    div().flex().flex_col().items_start().gap(px(8.0)).p(px(12.0))
                        .child(div().text_size(px(13.0)).child("No accounts yet."))
                        .child(div().text_size(px(12.5)).text_color(muted(0.65)).child("Add the TikTok channels you publish to. Each one gets its own place in the calendar, and its own connection card."))
                        .child(button("acc-add-first", "Add your first account", true).on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
                            app.studio.acc_form_open = true;
                            let f = app.studio.handle_focus.clone();
                            window.focus(&f, cx);
                            cx.notify();
                        })))
                }))
                .child(div().text_size(px(11.5)).text_color(muted(0.5)).child("Follower and view counts are not shown: Pusher is not connected to TikTok yet, and it will not invent numbers."))
                .into_any_element()
        });
        div().id("accounts-page").flex().flex_col().flex_1().min_h_0().min_w_0().p(px(12.0)).gap(px(8.0))
            .child(header)
            .children(s.message.clone().map(|(t, m)| note(t, &m)))
            .child(body)
            .into_any_element()
    }

    fn account_form(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let swatches: Vec<_> = (0..6i64).map(|i| {
            let on = s.acc_hue == i;
            div().id(SharedString::from(format!("acc-hue-{i}"))).tab_index(0).size(px(22.0)).rounded_full().cursor_pointer().bg(rgb(hue_of(i)))
                .border_2().border_color(if on { rgb(tokens::TEXT) } else { hex_a(tokens::TEXT, 0x00) })
                .focus(|st| st.border_color(rgb(tokens::TEXT)))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| { app.studio.acc_hue = i; cx.notify(); }))
        }).collect();
        ui::panel().flex().flex_col().gap(px(10.0)).p(px(14.0))
            .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).child("Add an account"))
            .child(self.studio_field(Field::Handle, "acc-handle".into(), "TikTok handle", &s.acc_handle, "@yourchannel", false, cx))
            .child(self.studio_field(Field::AccNote, "acc-note".into(), "Note (optional)", &s.acc_note, "What this channel is for", false, cx))
            .child(div().flex().items_center().gap(px(8.0)).child(caption("Colour")).children(swatches))
            .child(div().flex().gap(px(8.0))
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

    fn account_card(&self, a: &AccountView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let id = a.id;
        let hue = hue_of(a.hue);
        let open = s.acc_selected == Some(id);
        let (label, label_hue) = auth_label(&a.auth_state, a.has_credentials);
        let confirming = s.acc_confirm == Some(id);
        let head = div().id(SharedString::from(format!("acc-{id}"))).flex().items_center().gap(px(12.0)).cursor_pointer()
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.acc_selected = if app.studio.acc_selected == Some(id) { None } else { Some(id) };
                app.studio.acc_key.clear();
                app.studio.acc_secret.clear();
                cx.notify();
            }))
            .child(div().size(px(38.0)).flex_none().flex().items_center().justify_center().rounded_full().bg(rgb(hue)).text_color(rgb(tokens::BG)).font_weight(FontWeight::SEMIBOLD).child(initial(&a.handle)))
            .child(div().flex().flex_col().flex_1().min_w_0()
                .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(a.handle.clone()))
                .children((!a.note.is_empty()).then(|| div().text_size(px(12.0)).text_color(muted(0.6)).truncate().child(a.note.clone()))))
            .child(pill("TikTok", tokens::ACCENT))
            .child(pill(label, label_hue))
            .child(ui::icon(if open { "chevron-down" } else { "chevron-right" }, 14.0, rgb(tokens::ACCENT)));
        let details = open.then(|| {
            div().flex().flex_col().gap(px(10.0)).mt(px(6.0)).pt(px(10.0)).border_t_1().border_color(hex_a(tokens::TEXT, 0x18))
                .child(div().text_size(px(12.0)).text_color(muted(0.7)).child("To publish, TikTok needs your own developer app: create it at developers.tiktok.com, add the Content Posting API, and paste its client key and secret here. Until that app passes TikTok's audit, posts can only be private. Pusher keeps the keys in a private file and never shows them again. Linking the account (authorization) is not built yet."))
                .child(self.studio_field(Field::ClientKey, "acc-key".into(), if a.has_credentials { "Client key (saved: type to replace)" } else { "Client key" }, &s.acc_key, "From your TikTok developer app", false, cx))
                .child(self.studio_field(Field::ClientSecret, "acc-secret".into(), if a.has_credentials { "Client secret (saved: type to replace)" } else { "Client secret" }, &masked(&s.acc_secret), "Stored privately, never displayed", false, cx))
                .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                    .child(button(SharedString::from(format!("acc-keys-{id}")), "Save keys", true).opacity(if s.acc_key.trim().is_empty() || s.acc_secret.trim().is_empty() { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if app.studio.acc_key.trim().is_empty() || app.studio.acc_secret.trim().is_empty() { return; }
                        let body = json!({ "id": id, "client_key": app.studio.acc_key, "client_secret": app.studio.acc_secret });
                        app.account_call("account.set_oauth", body, "Save keys", |a| { a.studio.acc_key.clear(); a.studio.acc_secret.clear(); }, cx);
                    })))
                    .children(a.has_credentials.then(|| button(SharedString::from(format!("acc-clear-{id}")), "Remove keys", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.account_call("account.clear_oauth", json!({ "id": id }), "Remove keys", |_| {}, cx);
                    }))))
                    .child(div().flex_1())
                    .child(button(SharedString::from(format!("acc-del-{id}")), if confirming { "Click again to remove" } else { "Remove account" }, false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if app.studio.acc_confirm == Some(id) {
                            app.studio.acc_confirm = None;
                            app.account_call("account.remove", json!({ "id": id }), "Remove account", |a| a.studio.acc_selected = None, cx);
                        } else {
                            app.studio.acc_confirm = Some(id);
                            cx.notify();
                        }
                    }))))
        });
        ui::panel().flex().flex_col().p(px(14.0)).child(head).children(details)
    }
}
