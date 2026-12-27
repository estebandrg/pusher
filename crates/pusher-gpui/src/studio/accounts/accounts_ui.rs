//! The add-account form and the account card for TikTok, YouTube and Instagram.
//! What each card offers comes from the daemon's `readiness` (see `accounts_model`);
//! every daemon call runs on the background executor and comes back through a weak
//! entity update, like the rest of the studio.
//!
//! The few fields this page needs beyond the studio's own (redirect address, public
//! address, pasted address) keep their text here, in one app-wide global.

use super::*;
use super::accounts_model::*;
use gpui::{CursorStyle, Global, KeyDownEvent, MouseButton};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum AccField {
    Redirect,
    PublicBase,
    PublicPort,
    Paste,
    /// The note of the account being edited, apart from the add form's.
    EditNote,
}

#[derive(Clone)]
pub(super) struct AccountsUi {
    networks: Vec<NetworkInfo>,
    loading: bool,
    tried: Option<Instant>,
    /// The network chosen in the add form.
    form_network: &'static str,
    /// The daemon's refusal of the last add, verbatim.
    add_error: Option<String>,
    redirect: String,
    public_base: String,
    public_port: String,
    paste: String,
    /// The daemon's refusal of the last action on a card, verbatim.
    card_error: HashMap<i64, String>,
    limits_open: HashSet<i64>,
    /// The account whose deletion waits for a second press.
    deleting: Option<i64>,
    /// The account being edited and its chosen colour; its note is in `edit_note`.
    editing: Option<(i64, i64)>,
    edit_note: String,
    focus: HashMap<AccField, FocusHandle>,
}

impl Global for AccountsUi {}

impl AccountsUi {
    fn text_mut(&mut self, f: AccField) -> &mut String {
        match f {
            AccField::Redirect => &mut self.redirect,
            AccField::PublicBase => &mut self.public_base,
            AccField::PublicPort => &mut self.public_port,
            AccField::Paste => &mut self.paste,
            AccField::EditNote => &mut self.edit_note,
        }
    }

    fn network(&self, id: &str) -> Option<&NetworkInfo> {
        self.networks.iter().find(|n| n.id == id)
    }
}

fn max_len(f: AccField) -> usize {
    match f {
        AccField::PublicPort => 5,
        AccField::Redirect | AccField::PublicBase => 300,
        AccField::EditNote => 500,
        AccField::Paste => 2000,
    }
}

/// Open the owner's default browser on the network's own authorization page.
fn open_in_browser(url: &str) {
    if url.starts_with("https://") || url.starts_with("http://127.0.0.1") {
        let _ = std::process::Command::new("xdg-open").arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }
}

fn small(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.0)).text_color(muted(0.7)).child(text.into())
}

impl PusherApp {
    /// Create the page's state on first use and ask the daemon for its networks (once; retried later if it failed).
    pub(super) fn accounts_ui_init(&self, cx: &mut Context<Self>) {
        if !cx.has_global::<AccountsUi>() {
            let focus = [AccField::Redirect, AccField::PublicBase, AccField::PublicPort, AccField::Paste, AccField::EditNote].into_iter().map(|f| (f, cx.focus_handle().tab_stop(true))).collect();
            cx.set_global(AccountsUi {
                networks: vec![],
                loading: false,
                tried: None,
                form_network: NETWORK_IDS[0],
                add_error: None,
                redirect: String::new(),
                public_base: String::new(),
                public_port: String::new(),
                paste: String::new(),
                card_error: HashMap::new(),
                limits_open: HashSet::new(),
                deleting: None,
                editing: None,
                edit_note: String::new(),
                focus,
            });
        }
        let u = cx.global::<AccountsUi>();
        let due = u.networks.is_empty() && !u.loading && u.tried.is_none_or(|t| t.elapsed() > Duration::from_secs(15));
        if !due {
            return;
        }
        let u = cx.global_mut::<AccountsUi>();
        u.loading = true;
        u.tried = Some(Instant::now());
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("network.list", &json!({}), SHORT) }).await;
            let _ = this.update(cx, |_, cx| {
                let u = cx.global_mut::<AccountsUi>();
                u.loading = false;
                if let Ok(v) = reply {
                    u.networks = parse_networks(&v);
                }
                cx.notify();
            });
        }).detach();
    }

    fn on_acc_key(&mut self, field: AccField, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let command = key.modifiers.control || key.modifiers.platform;
        if key.modifiers.alt || key.key == "tab" {
            return;
        }
        let paste = if key.key == "v" && command { cx.read_from_clipboard().and_then(|i| i.text()) } else { None };
        if command && paste.is_none() {
            return;
        }
        let used = edit_line(cx.global_mut::<AccountsUi>().text_mut(field), &key.key, key.key_char.as_deref(), paste.as_deref(), max_len(field));
        if !used {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    /// A single-line field with its own text (the studio's `Field` enum has no room for these).
    fn acc_input(&self, field: AccField, id: SharedString, label: &str, value: &str, placeholder: &str, secret: bool, focus: FocusHandle, cx: &mut Context<Self>) -> Div {
        let on_focus = focus.clone();
        let shown = if secret { masked(value) } else { value.to_owned() };
        div().flex().flex_col().gap(px(4.0))
            .child(div().text_size(px(11.0)).text_color(muted(0.7)).child(label.to_owned()))
            .child(div().id(id).aria_label(label.to_owned()).track_focus(&focus)
                .flex().items_start().px(px(10.0)).py(px(7.0)).min_h(px(38.0)).rounded_md()
                .bg(rgb(tokens::SURFACE)).border_1().border_color(hex_a(tokens::TEXT, 0x32))
                .focus(|st| st.border_color(rgb(tokens::ACCENT)))
                .cursor(CursorStyle::IBeam).text_size(px(13.0))
                .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, window, cx| window.focus(&on_focus, cx)))
                .on_key_down(cx.listener(move |app, e: &KeyDownEvent, window, cx| app.on_acc_key(field, e, window, cx)))
                .child(div().min_w_0().w_full().text_color(if value.is_empty() { muted(0.6) } else { rgb(tokens::TEXT) }).child(if value.is_empty() { placeholder.to_owned() } else { shown })))
    }

    /// A daemon command from a card: the reply's `warning` (if any) is shown as it is; a refusal is
    /// kept on the card verbatim.
    fn acc_run(&mut self, name: &'static str, body: Value, what: &'static str, card: Option<i64>, after: impl FnOnce(&mut Self) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.studio.message = Some((Tone::Info, format!("{what}…")));
        if let Some(id) = card {
            cx.global_mut::<AccountsUi>().card_error.remove(&id);
        }
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call(name, &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(v) => {
                        app.studio.message = Some(match v["warning"].as_str().filter(|w| !w.is_empty()) {
                            Some(w) => (Tone::Info, w.to_owned()),
                            None => (Tone::Good, format!("{what}: done.")),
                        });
                        after(app);
                        if name == "account.update" {
                            let u = cx.global_mut::<AccountsUi>();
                            if u.editing.map(|e| e.0) == card {
                                u.editing = None;
                            }
                        }
                        app.studio_reload(cx);
                        app.refresh_metrics(cx);
                    }
                    Err(e) => match card {
                        Some(id) => {
                            app.studio.message = None;
                            cx.global_mut::<AccountsUi>().card_error.insert(id, e);
                        }
                        None => app.studio.message = Some((Tone::Bad, e)),
                    },
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// `account.add` from the form; a refusal stays in the form as the daemon worded it.
    fn account_add(&mut self, cx: &mut Context<Self>) {
        let network = cx.global::<AccountsUi>().form_network;
        if let Err(e) = validate_add(&self.studio.acc_handle, network) {
            cx.global_mut::<AccountsUi>().add_error = Some(e);
            cx.notify();
            return;
        }
        let body = add_body(&self.studio.acc_handle, network, &self.studio.acc_note, self.studio.acc_hue);
        let client = self.client.clone();
        cx.global_mut::<AccountsUi>().add_error = None;
        self.studio.message = Some((Tone::Info, "Add account…".into()));
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("account.add", &body, SHORT) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(v) => {
                        app.studio.message = Some((Tone::Good, "Account added. Open its card to see what it needs.".into()));
                        app.studio.acc_form_open = false;
                        app.studio.acc_handle.clear();
                        app.studio.acc_note.clear();
                        app.studio.acc_selected = v["id"].as_i64();
                        cx.global_mut::<AccountsUi>().editing = None;
                        app.studio_reload(cx);
                        app.refresh_metrics(cx);
                    }
                    Err(e) => {
                        app.studio.message = None;
                        cx.global_mut::<AccountsUi>().add_error = Some(e);
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn hue_swatches(&self, prefix: &'static str, chosen: i64, pick: fn(&mut Self, i64, &mut Context<Self>), cx: &mut Context<Self>) -> Vec<gpui::Stateful<Div>> {
        ["Rose", "Lilac", "Peach", "Mint", "Sky", "Coral"]
            .into_iter().enumerate().map(|(index, name)| {
                let i = index as i64;
                let selected = chosen == i;
                div().id(SharedString::from(format!("{prefix}-{i}")))
                    .aria_label(name).tab_index(0).cursor_pointer()
                    .size(px(30.0)).rounded_full().p(px(3.0))
                    .border_1().border_color(hex_a(hue_of(i), if selected { 255 } else { 0 }))
                    .focus(|st| st.border_color(rgb(tokens::TEXT)))
                    .hover(|st| st.bg(hex_a(tokens::TEXT, 0x20)))
                    .child(div().size_full().rounded_full().bg(rgb(hue_of(i)))
                        .flex().items_center().justify_center()
                        .children(selected.then(|| ui::icon("check", 14.0, rgb(tokens::BG)))))
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        pick(app, i, cx);
                        cx.notify();
                    }))
            }).collect()
    }

    pub(super) fn account_form(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let u = cx.global::<AccountsUi>().clone();
        let network = u.form_network;
        let label = network_name(network);
        let hue = hue_of(s.acc_hue);
        let handle = s.acc_handle.trim();
        let preview = if handle.is_empty() { handle_placeholder(network) } else { handle };
        let swatches = self.hue_swatches("acc-hue", s.acc_hue, |app, i, _| app.studio.acc_hue = i, cx);
        let picker = NETWORK_IDS.map(|id| {
            social::picker(network_name(id), id == network).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                let u = cx.global_mut::<AccountsUi>();
                u.form_network = id;
                u.add_error = None;
                cx.notify();
            }))
        });
        let identity = div().flex().items_center().gap_3().p_3()
            .rounded(px(12.0)).bg(hex_a(hue, 0x12)).border_1().border_color(hex_a(hue, 0x34))
            .child(channel_avatar(preview, hue, label))
            .child(div().flex().flex_col().flex_1().min_w_0().gap_1()
                .child(caption("Account preview"))
                .child(div().truncate().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(preview.to_owned()))
                .child(div().truncate().text_size(px(12.0)).text_color(muted(0.72)).child(if s.acc_note.trim().is_empty() { label.to_owned() } else { format!("{label} · {}", s.acc_note) })));
        ui::glass_card().flex().flex_none().flex_col().gap_3().p_4()
            .child(div().flex().items_center().gap_2().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD)
                .child(social::logo(label, 28.)).child(format!("New {label} account")))
            .child(div().flex().flex_col().gap(px(6.0)).child(caption("Network")).child(div().flex().flex_wrap().gap_2().children(picker)))
            .child(identity)
            .child(self.studio_field(Field::Handle, "acc-handle".into(), handle_label(network), &s.acc_handle, handle_placeholder(network), false, cx))
            .child(self.studio_field(Field::AccNote, "acc-note".into(), "Note (optional)", &s.acc_note, "What this account is for", false, cx))
            .child(div().flex().flex_wrap().items_center().gap_2().child(caption("Calendar color")).children(swatches))
            .children(u.add_error.clone().map(|e| note(Tone::Bad, &e)))
            .child(div().border_t_1().border_color(hex_a(tokens::TEXT, 0x1c)).pt_3().text_size(px(12.5)).text_color(muted(0.74))
                .child(format!("This saves the account in Pusher. Its card then says what {label} still needs: keys, then linking.")))
            .child(div().flex().justify_end().gap_2()
                .child(button("acc-save", "Add account", true).on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.account_add(cx))))
                .child(button("acc-cancel", "Cancel", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                    app.studio.acc_form_open = false;
                    cx.global_mut::<AccountsUi>().add_error = None;
                    cx.notify();
                }))))
    }

    /// Ask the daemon to start a link, open the network's page in the owner's browser and follow its
    /// progress (loopback) or wait for the pasted address (paste_url). A linked account that has to
    /// be linked again is unlinked first, as the daemon requires.
    fn account_link(&mut self, id: i64, network: String, unlink_first: bool, cx: &mut Context<Self>) {
        let scopes = is_tiktok(&network).then(|| chosen_scopes(&self.studio.link_on));
        let body = link_body(id, &network, if unlink_first { None } else { scopes });
        let client = self.client.clone();
        self.studio.message = Some((Tone::Info, "Starting the link…".into()));
        {
            let u = cx.global_mut::<AccountsUi>();
            u.card_error.remove(&id);
            u.paste.clear();
        }
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move {
                if unlink_first {
                    client.call("account.unlink", &json!({ "id": id }), SHORT)?;
                }
                client.call("account.link_start", &body, SHORT)
            }).await;
            let _ = this.update(cx, |app, cx| match reply {
                Ok(v) => {
                    let link = link_from_start(&v);
                    let url = link.url.clone().unwrap_or_default();
                    let waits = !pastes(&link);
                    app.studio.links.insert(id, link);
                    app.studio.message = None;
                    open_in_browser(&url);
                    if waits {
                        app.account_follow_link(id, cx);
                    }
                    app.studio_reload(cx);
                    cx.notify();
                }
                Err(e) => {
                    app.studio.message = None;
                    cx.global_mut::<AccountsUi>().card_error.insert(id, e);
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    /// Instagram: send the address the owner pasted back from the browser.
    fn account_finish(&mut self, id: i64, cx: &mut Context<Self>) {
        let body = match paste_body(id, &cx.global::<AccountsUi>().paste) {
            Ok(b) => b,
            Err(e) => {
                cx.global_mut::<AccountsUi>().card_error.insert(id, e);
                cx.notify();
                return;
            }
        };
        cx.global_mut::<AccountsUi>().card_error.remove(&id);
        if let Some(l) = self.studio.links.get_mut(&id) {
            l.state = "exchanging".into();
        }
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx.background_executor().spawn(async move { client.call("account.link_finish", &body, LONG) }).await;
            let _ = this.update(cx, |app, cx| {
                match reply {
                    Ok(_) => {
                        app.studio.links.remove(&id);
                        cx.global_mut::<AccountsUi>().paste.clear();
                        app.studio.message = Some((Tone::Good, "Account linked.".into()));
                        app.studio_reload(cx);
                        app.refresh_metrics(cx);
                    }
                    Err(e) => {
                        // The daemon's refusal as it is; the owner starts again with the link button.
                        if let Some(l) = app.studio.links.get_mut(&id) {
                            l.state = "failed".into();
                            l.error = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// Poll the daemon until a loopback link ends, then reload so the card shows the new state.
    fn account_follow_link(&mut self, id: i64, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            for _ in 0..240 {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let c = client.clone();
                let reply = cx.background_executor().spawn(async move { c.call("account.link_status", &json!({ "id": id }), SHORT) }).await;
                let Ok(v) = reply else { continue };
                let mut link = parse_link(&v);
                let done = matches!(link.state.as_str(), "linked" | "failed" | "idle");
                let alive = this.update(cx, |app, cx| {
                    if link.state == "idle" {
                        app.studio.links.remove(&id);
                    } else {
                        // The status reply has no mode of its own: keep the one the link started with.
                        link.mode = "loopback".into();
                        if link.url.is_none() {
                            link.url = app.studio.links.get(&id).and_then(|l| l.url.clone());
                        }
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

    fn save_keys(&mut self, a: &AccountView, cx: &mut Context<Self>) {
        let u = cx.global::<AccountsUi>();
        let redirect = needs_redirect(&a.network, u.network(&a.network));
        match keys_body(a.id, &a.network, redirect, &self.studio.acc_key, &self.studio.acc_secret, &u.redirect, &u.public_base, &u.public_port) {
            Err(e) => {
                cx.global_mut::<AccountsUi>().card_error.insert(a.id, e);
                cx.notify();
            }
            Ok(body) => self.acc_run("account.set_oauth", body, "Save keys", Some(a.id), |a| {
                a.studio.acc_key.clear();
                a.studio.acc_secret.clear();
            }, cx),
        }
    }

    fn save_public_address(&mut self, id: i64, cx: &mut Context<Self>) {
        let u = cx.global::<AccountsUi>();
        match public_body(id, &u.public_base, &u.public_port) {
            Err(e) => {
                cx.global_mut::<AccountsUi>().card_error.insert(id, e);
                cx.notify();
            }
            Ok(body) => self.acc_run("account.set_oauth", body, "Save public address", Some(id), |_| {}, cx),
        }
    }

    pub(super) fn account_card(&self, a: &AccountView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let u = cx.global::<AccountsUi>().clone();
        let id = a.id;
        let hue = hue_of(a.hue);
        let open = s.acc_selected == Some(id);
        let (label, label_hue) = auth_label(&a.auth_state, a.has_credentials);
        let linked = a.auth_state == "linked";
        let confirming = s.acc_confirm == Some(id);
        let net = a.network_label();
        let info = u.network(&a.network);
        let plan = card_plan(a, info);
        let link = s.links.get(&id).filter(|l| l.state != "linked");
        let shown_name = a.display_name.clone().filter(|n| !n.is_empty());
        let keys = key_labels(&a.network);
        let density = self.settings.density(crate::Area::Accounts);
        let head = div().id(SharedString::from(format!("acc-{id}"))).flex().flex_wrap().items_center().gap(px(density.padding())).cursor_pointer()
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.acc_selected = if app.studio.acc_selected == Some(id) { None } else { Some(id) };
                app.studio.acc_key.clear();
                app.studio.acc_secret.clear();
                let u = cx.global_mut::<AccountsUi>();
                u.card_error.remove(&id);
                u.editing = None;
                cx.notify();
            }))
            .child(channel_avatar(&a.handle, hue, a.platform().0))
            .child(div().flex().flex_col().flex_1().min_w(px(110.))
                .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).truncate().child(a.handle.clone()))
                .children(shown_name.clone().map(|n| div().text_size(px(12.0)).text_color(muted(0.75)).truncate().child(n)))
                .children((!a.note.is_empty()).then(|| div().text_size(px(11.5)).text_color(muted(0.5)).truncate().child(a.note.clone())))
                .children((!open).then(|| plan.items.first().map(|(m, _)| div().text_size(px(11.5)).text_color(rgb(tokens::PEACH)).truncate().child(m.clone()))).flatten()))
            .child(social::badge(a.platform().0, a.platform().1))
            .child(pill(label, label_hue))
            .child(ui::icon(if open { "chevron-down" } else { "chevron-right" }, 14.0, rgb(tokens::ACCENT)));

        // Real numbers, only for a linked account.
        let stats = linked.then(|| {
            let stat = |name: &str, n: Option<i64>| div().flex().flex_col().gap(px(1.0)).min_w(px(70.0))
                .child(div().text_size(px(18.0)).font_weight(FontWeight::SEMIBOLD).child(count_or_dash(n)))
                .child(div().text_size(px(11.0)).text_color(muted(0.55)).child(name.to_owned()));
            div().flex().flex_col().gap(px(6.0)).mt(px(8.0))
                .child(div().flex().flex_wrap().gap(px(18.0)).child(stat("followers", a.followers)).child(stat("following", a.following)).child(stat("likes", a.likes)).child(stat("videos", a.videos)))
                .children(self.metrics.account(id))
                .children(a.stats_at.map(|t| div().text_size(px(11.0)).text_color(muted(0.45)).child(format!("Updated {} ago", ago(crate::studio::now_secs(), t)))))
                .children(a.relink_soon.then(|| note(Tone::Bad, &format!("{net}'s authorization for this account ends within two weeks. Unlink it and link it again to renew it."))))
        });

        let details = open.then(|| {
            let link_panel = link.map(|l| {
                let url = l.url.clone().unwrap_or_default();
                let (copy_url, open_url) = (url.clone(), url);
                let net_again = net.clone();
                let cancel = button(SharedString::from(format!("acc-cancel-link-{id}")), "Cancel", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio.links.remove(&id);
                    cx.global_mut::<AccountsUi>().paste.clear();
                    app.acc_run("account.link_cancel", json!({ "id": id }), "Cancel", None, |_| {}, cx);
                }));
                let open_again = button(SharedString::from(format!("acc-open-{id}")), format!("Open {net_again} again"), true).on_click(cx.listener(move |_, _: &ClickEvent, _, _| open_in_browser(&open_url)));
                let copy = crate::decisions::icon_action(SharedString::from(format!("acc-copy-{id}")), "copy", "Copy link").on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_url.clone()));
                    app.studio.message = Some((Tone::Good, "Link copied.".into()));
                    cx.notify();
                }));
                let panel = div().flex().flex_col().gap(px(8.0)).p(px(12.0)).rounded_md().border_1().border_color(hex_a(tokens::SKY_BLUE, 0x55)).bg(hex_a(tokens::SKY_BLUE, 0x0c));
                match link_stage(l) {
                    LinkStage::Waiting => panel
                        .child(div().flex().items_center().gap(px(8.0)).child(ui::pulse_dot(tokens::SKY_BLUE, 9.0, true)).child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child(format!("Waiting for you to approve in {net}…"))).child(div().text_size(px(11.5)).text_color(muted(0.55)).child(format!("{} s left", l.seconds_left))))
                        .child(small(format!("Sign in to {net} and approve access. If the browser didn’t open, try again below.")))
                        .child(div().flex().flex_wrap().gap(px(8.0)).child(open_again).child(copy).child(cancel)),
                    LinkStage::NeedsPaste => panel
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child(format!("Approve in {net}, then paste the address back")))
                        .child(small(l.instructions.clone().unwrap_or_else(|| "After approving, copy the full address from the browser's address bar and paste it here.".into())))
                        .child(self.acc_input(AccField::Paste, SharedString::from(format!("acc-paste-{id}")), "Address from the browser", &u.paste, "https://…?code=…&state=…", false, u.focus[&AccField::Paste].clone(), cx))
                        .child(div().flex().flex_wrap().gap(px(8.0))
                            .child(button(SharedString::from(format!("acc-finish-{id}")), "Finish link", true).opacity(if u.paste.trim().is_empty() { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.account_finish(id, cx))))
                            .child(open_again).child(copy).child(cancel)),
                    LinkStage::Exchanging => panel.child(div().flex().items_center().gap(px(8.0)).child(ui::pulse_dot(tokens::MINT, 9.0, true)).child(div().text_size(px(13.0)).child(format!("Finishing the link with {net}…")))),
                    LinkStage::Failed(e) => panel.child(note(Tone::Bad, &e)).child(small("Start the link again to try once more.")),
                }
            });

            // What is missing, in the daemon's words.
            let readiness = if plan.ready {
                note(Tone::Good, &format!("Ready: this {net} account is linked and can publish and report its numbers."))
            } else {
                let rows = plan.items.iter().map(|(m, _)| div().flex().gap(px(8.0)).items_start()
                    .child(div().flex_none().mt(px(5.0)).size(px(6.0)).rounded_full().bg(rgb(tokens::PEACH)))
                    .child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(muted(0.9)).child(m.clone())));
                div().flex().flex_col().gap(px(6.0)).child(caption("Still missing")).children(rows)
            };

            let keys_form = plan.keys_form.then(|| {
                let prereq = plan.prerequisites.then(|| {
                    let list = info.map(|n| n.prerequisites.clone()).unwrap_or_default();
                    div().flex().flex_col().gap(px(4.0))
                        .child(caption(&format!("What you need first on {net}")))
                        .children(list.into_iter().enumerate().map(|(i, p)| small(format!("{}. {p}", i + 1))))
                });
                div().flex().flex_col().gap(px(8.0))
                    .children(prereq)
                    .child(self.studio_field(Field::ClientKey, "acc-key".into(), &if a.has_credentials { format!("{} (saved: type to replace)", keys.key) } else { keys.key.to_owned() }, &s.acc_key, keys.key_help, false, cx))
                    .child(self.studio_field(Field::ClientSecret, "acc-secret".into(), &if a.has_credentials { format!("{} (saved: type to replace)", keys.secret) } else { keys.secret.to_owned() }, &masked(&s.acc_secret), "Stored privately, never displayed", false, cx))
                    .children(plan.redirect_field.then(|| self.acc_input(AccField::Redirect, SharedString::from(format!("acc-redirect-{id}")), keys.redirect.unwrap_or("Redirect URI"), &u.redirect, "https://… registered in your Meta app", false, u.focus[&AccField::Redirect].clone(), cx)))
                    .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                        .child(button(SharedString::from(format!("acc-keys-{id}")), "Save keys", true).opacity(if s.acc_key.trim().is_empty() || s.acc_secret.trim().is_empty() { 0.5 } else { 1.0 }).on_click({
                            let a = a.clone();
                            cx.listener(move |app, _: &ClickEvent, _, cx| app.save_keys(&a, cx))
                        }))
                        .children(a.has_credentials.then(|| button(SharedString::from(format!("acc-clear-{id}")), "Remove keys", false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                            app.acc_run("account.clear_oauth", json!({ "id": id }), "Remove keys", Some(id), |_| {}, cx);
                        })))))
            });

            let public_address = plan.public_address.then(|| {
                div().flex().flex_col().gap(px(8.0)).p(px(12.0)).rounded_md().border_1().border_color(hex_a(tokens::LILAC, 0x44)).bg(hex_a(tokens::LILAC, 0x0a))
                    .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).child("Public address for videos (optional if cloudflared is installed)"))
                    .child(small("Instagram downloads each Reel from a public https address. Install cloudflared (Pusher opens a free tunnel for each post and closes it after), or point your own tunnel or host at a local port and enter both here."))
                    .child(self.acc_input(AccField::PublicBase, SharedString::from(format!("acc-public-base-{id}")), "Public address", &u.public_base, "https://clips.example.com", false, u.focus[&AccField::PublicBase].clone(), cx))
                    .child(self.acc_input(AccField::PublicPort, SharedString::from(format!("acc-public-port-{id}")), "Local port the tunnel forwards to", &u.public_port, "8787", false, u.focus[&AccField::PublicPort].clone(), cx))
                    .child(if a.has_credentials {
                        button(SharedString::from(format!("acc-public-{id}")), "Save address", true).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.save_public_address(id, cx))).into_any_element()
                    } else {
                        small("Saved together with the keys.").into_any_element()
                    })
            });

            let toggles = (is_tiktok(&a.network) && !linked && plan.link.is_some()).then(|| {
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
            });

            let link_button_shown = plan.link.filter(|_| link.is_none_or(|l| l.state == "failed"));
            let (net_for_link, unlink_first) = (a.network.clone(), plan.unlink_first);
            let limits_open = u.limits_open.contains(&id);
            let limits = if plan.limits.is_empty() { info.map(|n| n.limits.clone()).unwrap_or_default() } else { plan.limits.clone() };
            let edit_form = u.editing.filter(|e| e.0 == id).map(|(_, chosen)| {
                let swatches = self.hue_swatches("acc-edit-hue", chosen, |_, i, cx| {
                    if let Some(e) = cx.global_mut::<AccountsUi>().editing.as_mut() { e.1 = i; }
                }, cx);
                div().flex().flex_col().gap(px(8.0))
                    .child(self.acc_input(AccField::EditNote, SharedString::from(format!("acc-edit-note-{id}")), "Note (optional)", &u.edit_note, "What this account is for", false, u.focus[&AccField::EditNote].clone(), cx))
                    .child(div().flex().flex_wrap().items_center().gap_2().child(caption("Calendar color")).children(swatches))
                    .child(div().flex().flex_wrap().gap(px(8.0))
                        .child(button(SharedString::from(format!("acc-edit-save-{id}")), "Save", true).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                            let u = cx.global::<AccountsUi>();
                            let Some((_, hue)) = u.editing.filter(|e| e.0 == id) else { return };
                            let body = update_body(id, &u.edit_note, hue);
                            app.acc_run("account.update", body, "Save account", Some(id), |_| {}, cx);
                        })))
                        .child(button(SharedString::from(format!("acc-edit-cancel-{id}")), "Cancel", false).on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                            cx.global_mut::<AccountsUi>().editing = None;
                            cx.notify();
                        }))))
            });
            let edit_button = edit_form.is_none().then(|| {
                let (note, hue) = (a.note.clone(), a.hue);
                button(SharedString::from(format!("acc-edit-{id}")), "Edit", false).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    let u = cx.global_mut::<AccountsUi>();
                    u.editing = Some((id, hue.rem_euclid(6)));
                    u.edit_note = note.clone();
                    cx.notify();
                }))
            });
            div().flex().flex_col().gap(px(10.0)).mt(px(6.0)).pt(px(10.0)).border_t_1().border_color(hex_a(tokens::TEXT, 0x18))
                .children(a.link_error.clone().map(|e| note(Tone::Bad, &e)))
                .children(u.card_error.get(&id).map(|e| note(Tone::Bad, e)))
                .children(edit_form)
                .child(readiness)
                .children(keys_form)
                .children(public_address)
                .children(toggles)
                .children(link_panel)
                .children(link_button_shown.filter(|_| unlink_first).map(|_| small("This unlinks the account first, then starts a new link.")))
                .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                    .children(link_button_shown.map(|fix| {
                        let net_label = net.clone();
                        button(SharedString::from(format!("acc-link-{id}")), link_button(fix, &net_label), true).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.account_link(id, net_for_link.clone(), unlink_first, cx)))
                    }))
                    .children(plan.refresh.then(|| crate::decisions::icon_action(SharedString::from(format!("acc-refresh-{id}")), "refresh-cw", "Refresh numbers").on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.acc_run("account.refresh_profile", json!({ "id": id }), "Refresh", Some(id), |_| {}, cx);
                    }))))
                    .children(linked.then(|| button(SharedString::from(format!("acc-unlink-{id}")), format!("Disconnect {net} globally"), false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.acc_run("account.unlink", json!({ "id": id }), "Unlink", Some(id), |_| {}, cx);
                    }))))
                    .children(edit_button)
                    .child(div().flex_1())
                    .child(button(SharedString::from(format!("acc-del-{id}")), if confirming { "Click again to remove" } else { "Remove from workspace" }, false).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        if app.studio.acc_confirm == Some(id) {
                            app.studio.acc_confirm = None;
                            app.acc_run("workspace.unlink_account", json!({ "workspace": app.client.workspace, "account": id }), "Remove from workspace", Some(id), |a| a.studio.acc_selected = None, cx);
                        } else {
                            app.studio.acc_confirm = Some(id);
                            cx.notify();
                        }
                    })))
                    .child(button(SharedString::from(format!("acc-forget-{id}")), if u.deleting == Some(id) { "Click again: deletes its keys and link" } else { "Delete account" }, false)
                        .aria_label(format!("Delete {} from Pusher. Posts on {net} stay.", a.handle))
                        .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                            let u = cx.global_mut::<AccountsUi>();
                            if u.deleting.take() == Some(id) {
                                app.acc_run("account.remove", json!({ "id": id }), "Delete account", Some(id), |a| a.studio.acc_selected = None, cx);
                            } else {
                                u.deleting = Some(id);
                                cx.notify();
                            }
                        }))))
                .children((!limits.is_empty()).then(|| {
                    div().flex().flex_col().gap(px(4.0))
                        .child(div().id(SharedString::from(format!("acc-limits-{id}"))).tab_index(0).cursor_pointer().flex().items_center().gap(px(6.0))
                            .text_size(px(11.5)).text_color(muted(0.6))
                            .child(ui::icon(if limits_open { "chevron-down" } else { "chevron-right" }, 12.0, muted(0.6)))
                            .child(format!("Limits on {net}"))
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                let u = cx.global_mut::<AccountsUi>();
                                if !u.limits_open.remove(&id) { u.limits_open.insert(id); }
                                cx.notify();
                            })))
                        .children(limits_open.then(|| div().flex().flex_col().gap(px(3.0)).pl(px(18.0)).children(limits.iter().map(|l| small(l.clone())))))
                }))
        });
        ui::glass_card().flex().flex_none().flex_col().p(px(density.pick(8.,14.,21.))).child(head).children(stats).children(details)
    }
}
