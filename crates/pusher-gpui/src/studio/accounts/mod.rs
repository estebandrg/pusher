//! The Accounts page
//! (a registry of accounts on TikTok, YouTube and Instagram, each card driven by
//! the daemon's readiness for its network). The form and the cards live in
//! `accounts_ui`; their pure rules in `accounts_model`.

use super::*;
use crate::social;

mod accounts_model;
mod accounts_ui;

const ACCOUNT_HUES: [u32; 6] = [tokens::ACCENT, tokens::LILAC, tokens::PEACH, tokens::MINT, tokens::SKY_BLUE, tokens::ACCENT_STRONG];

pub(super) fn hue_of(i: i64) -> u32 {
    ACCOUNT_HUES[i.rem_euclid(6) as usize]
}

pub(super) fn caption(text: &str) -> Div {
    div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(muted(0.55)).child(text.to_uppercase())
}

pub(super) fn channel_avatar(handle: &str, hue: u32, network: &str) -> Div {
    div().relative().size(px(44.0)).flex_none().flex().items_center().justify_center()
        .rounded_full().border_1().border_color(hex_a(hue, 0x78))
        .bg(hex_a(hue, 0x20)).text_color(rgb(hue))
        .font_weight(FontWeight::BOLD).text_size(px(18.0))
        .child(initial(handle))
        .child(div().absolute().right(px(-4.)).bottom(px(-3.)).rounded(px(7.))
            .bg(rgb(tokens::BG)).p(px(2.)).child(social::logo(network, 18.)))
}

impl PusherApp {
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

    pub(crate) fn accounts_view(&self, _frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        self.accounts_ui_init(cx);
        let s = &self.studio;
        let onboarding = s.network_filter == "All" && !s.linked_only && s.accounts.is_empty()
            && s.available_accounts.is_empty() && !s.acc_form_open;
        let header = div().flex().flex_none().items_center().when(narrow,|d|d.flex_wrap()).gap(px(8.0))
            .child(ui::page_title("users", "Accounts"))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.0))
                .text_color(muted(0.65)).children((!s.accounts.is_empty()).then(|| format!("{} in workspace", s.accounts.len()))))
            .children((!onboarding).then(|| (if s.acc_form_open {
                crate::decisions::icon_action("acc-add-toggle", "x", "Close account form")
            } else {
                button("acc-add-toggle", "Add account", true).child(ui::icon("plus", 15., rgb(tokens::BG)))
            }).on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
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
            div().id("accounts-body").flex().flex_col().flex_1().min_h_0().gap(px(self.settings.density(crate::Area::Accounts).gap())).overflow_y_scroll()
                .child(div().flex().flex_none().flex_wrap().gap_2()
                    .children(["All", "TikTok", "YouTube", "Instagram"].map(|name| {
                        social::filter(name, s.network_filter == name)
                            .on_click(cx.listener(move |a, _, _, c| { a.studio.network_filter = name; c.notify() }))
                    }))
                    .children((s.linked_only || !s.accounts.is_empty() || !s.available_accounts.is_empty()).then(|| chip_button("linked-only".into(), "Linked only".into(), s.linked_only, tokens::MINT)
                        .flex().items_center().gap_1().h(px(34.)).rounded(px(11.))
                        .child(ui::icon("link", 14., rgb(tokens::MINT)))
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
                            .child("Start with a handle on TikTok, YouTube or Instagram. Connect it when you’re ready."))
                        .child(button("acc-add-first", "Add account", true).h(px(38.)).child(ui::icon("arrow-up-right", 16., rgb(tokens::BG))).on_click(cx.listener(|app, _: &ClickEvent, window, cx| {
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
}
