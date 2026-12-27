//! Pure rules of the Accounts page for TikTok, YouTube and Instagram: the add form,
//! what each card shows from `readiness`, the keys/public-address/paste-URL bodies.
//! No GPUI and no I/O, so each rule has a unit test.

use crate::flow_model::*;
use serde_json::{Value, json};

/// The networks of the picker, in the order shown (TikTok first: the default).
pub const NETWORK_IDS: [&str; 3] = ["tiktok", "youtube", "instagram"];

/// The name of a network as the owner reads it.
pub fn network_name(id: &str) -> &'static str {
    match id {
        "youtube" => "YouTube",
        "instagram" => "Instagram",
        _ => "TikTok",
    }
}

/// The label of the handle field, per network.
pub fn handle_label(network: &str) -> &'static str {
    match network {
        "youtube" => "YouTube channel handle",
        "instagram" => "Instagram username",
        _ => "TikTok handle",
    }
}

pub fn handle_placeholder(network: &str) -> &'static str {
    match network {
        "youtube" => "@yourchannel",
        _ => "@youraccount",
    }
}

/// Field names of the keys form, per network (the docs' labels).
pub struct KeyLabels {
    pub key: &'static str,
    pub secret: &'static str,
    pub redirect: Option<&'static str>,
    pub key_help: &'static str,
}

pub fn key_labels(network: &str) -> KeyLabels {
    match network {
        "youtube" => KeyLabels { key: "OAuth client ID", secret: "Client secret", redirect: None, key_help: "From your Google Cloud “Desktop app” OAuth client" },
        "instagram" => KeyLabels { key: "App ID", secret: "App secret", redirect: Some("Redirect URI"), key_help: "From your Meta app (Instagram API with Instagram Login)" },
        _ => KeyLabels { key: "Client key", secret: "Client secret", redirect: None, key_help: "From your TikTok developer app" },
    }
}

/// Whether the keys form asks for a redirect address: the daemon's `needs_redirect_uri`,
/// else (no `network.list` yet) what is known of the networks.
pub fn needs_redirect(network: &str, info: Option<&NetworkInfo>) -> bool {
    info.map_or(network == "instagram", |n| n.needs_redirect_uri)
}

/// Checks only what the daemon cannot say better; its refusals are shown as they come.
pub fn validate_add(handle: &str, network: &str) -> Result<(), String> {
    if !NETWORK_IDS.contains(&network) {
        return Err(format!("Unknown network “{network}”. Choose TikTok, YouTube or Instagram."));
    }
    if handle.trim().is_empty() {
        return Err(format!("Enter the {}.", handle_label(network).to_lowercase()));
    }
    Ok(())
}

pub fn add_body(handle: &str, network: &str, note: &str, hue: i64) -> Value {
    json!({ "handle": handle.trim(), "network": network, "note": note, "hue": hue })
}

/// `account.update` overwrites both fields, so both always go.
pub fn update_body(id: i64, note: &str, hue: i64) -> Value {
    json!({ "id": id, "note": note, "hue": hue })
}

/// The action that fixes one `missing` item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fix {
    Keys,
    Link,
    LinkAgain,
    AllPermissions,
    PublicAddress,
    ProfessionalAccount,
    Nothing,
}

pub fn fix_for(code: &str) -> Fix {
    match code {
        "keys" | "redirect_uri" => Fix::Keys,
        "link" => Fix::Link,
        "relink" => Fix::LinkAgain,
        "publish_permission" | "measure_permission" => Fix::AllPermissions,
        "public_url" => Fix::PublicAddress,
        "professional_account" => Fix::ProfessionalAccount,
        _ => Fix::Nothing,
    }
}

/// What a card offers, from the account's `readiness`.
#[derive(Debug, Clone, PartialEq)]
pub struct CardPlan {
    /// Nothing missing: linked, permitted and eligible.
    pub ready: bool,
    /// Each missing message in the daemon's order, with its fix.
    pub items: Vec<(String, Fix)>,
    /// The keys form (also to replace saved keys); only while the account is not linked.
    pub keys_form: bool,
    pub redirect_field: bool,
    /// The network's prerequisite list goes with the form while keys are missing.
    pub prerequisites: bool,
    /// The link button, if linking can start.
    pub link: Option<Fix>,
    /// A linked account has to be unlinked before the daemon lets it link again.
    pub unlink_first: bool,
    pub public_address: bool,
    pub refresh: bool,
    pub limits: Vec<String>,
}

pub fn card_plan(a: &AccountView, info: Option<&NetworkInfo>) -> CardPlan {
    let linked = a.auth_state == "linked";
    let redirect_field = needs_redirect(&a.network, info);
    let Some(r) = &a.readiness else {
        // A daemon that predates readiness: keys, then link.
        return CardPlan { ready: linked, items: vec![], keys_form: !linked, redirect_field, prerequisites: !a.has_credentials, link: (!linked && a.has_credentials).then_some(Fix::Link), unlink_first: false, public_address: false, refresh: linked, limits: vec![] };
    };
    let items: Vec<(String, Fix)> = r.missing.iter().map(|m| (m.message.clone(), fix_for(&m.code))).collect();
    let has = |f: Fix| items.iter().any(|(_, x)| *x == f);
    let link = [Fix::LinkAgain, Fix::Link, Fix::AllPermissions].into_iter().find(|f| has(*f)).filter(|_| r.can_link);
    CardPlan {
        ready: r.missing.is_empty(),
        keys_form: !r.linked,
        redirect_field,
        prerequisites: has(Fix::Keys),
        unlink_first: r.linked && link.is_some(),
        link,
        public_address: a.network == "instagram",
        refresh: r.linked,
        limits: r.limits.clone(),
        items,
    }
}

/// The text of the link button.
pub fn link_button(fix: Fix, label: &str) -> String {
    match fix {
        Fix::LinkAgain => "Link again".into(),
        Fix::AllPermissions => "Link again, allowing every permission".into(),
        _ => format!("Link {label} account"),
    }
}

/// What the keys form sends. Only Instagram sends `redirect_uri` (the others refuse it);
/// a public address typed with the keys goes with them, and an empty one is left out so a saved one stays.
pub fn keys_body(id: i64, network: &str, redirect_needed: bool, key: &str, secret: &str, redirect: &str, public_base: &str, public_port: &str) -> Result<Value, String> {
    let labels = key_labels(network);
    if key.trim().is_empty() || secret.trim().is_empty() {
        return Err(format!("Enter the {} and the {}.", labels.key, labels.secret.to_lowercase()));
    }
    let mut body = json!({ "id": id, "client_key": key, "client_secret": secret });
    if redirect_needed {
        let r = redirect.trim();
        if !r.starts_with("https://") || r.len() <= "https://".len() {
            return Err("Enter the https address registered as the redirect URI in your Meta app.".into());
        }
        body["redirect_uri"] = json!(r);
        if !public_base.trim().is_empty() || !public_port.trim().is_empty() {
            let p = public_body(id, public_base, public_port)?;
            body["public_base_url"] = p["public_base_url"].clone();
            body["public_port"] = p["public_port"].clone();
        }
    }
    Ok(body)
}

/// The public address of an Instagram account: both fields or neither; neither clears it.
pub fn public_body(id: i64, base: &str, port: &str) -> Result<Value, String> {
    let (base, port) = (base.trim(), port.trim());
    if base.is_empty() && port.is_empty() {
        return Ok(json!({ "id": id, "public_base_url": null, "public_port": null }));
    }
    if base.is_empty() || port.is_empty() {
        return Err("Enter both the public address and the port, or leave both empty to clear them.".into());
    }
    if !base.starts_with("https://") || base.len() <= "https://".len() {
        return Err("The public address must start with https://, for example https://clips.example.com.".into());
    }
    let port: u16 = port.parse().ok().filter(|p| *p >= 1).ok_or("The port must be a number between 1 and 65535.")?;
    Ok(json!({ "id": id, "public_base_url": base, "public_port": port }))
}

/// `account.link_start` body: only TikTok chooses scopes; the others' are fixed and refused.
pub fn link_body(id: i64, network: &str, scopes: Option<Vec<&str>>) -> Value {
    match (is_tiktok(network), scopes) {
        (true, Some(s)) => json!({ "id": id, "scopes": s }),
        _ => json!({ "id": id }),
    }
}

/// `account.link_finish` body from what the owner pasted.
pub fn paste_body(id: i64, pasted: &str) -> Result<Value, String> {
    let url = pasted.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Paste the full address from the browser's address bar, starting with https://.".into());
    }
    Ok(json!({ "id": id, "url": url }))
}

/// The two ways a link ends in the app: the daemon waits for the browser, or the owner pastes the address.
pub fn pastes(link: &LinkUi) -> bool {
    link.mode == "paste_url"
}

/// Where a link in progress stands, for the card.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkStage {
    /// Loopback: the daemon is polled until it answers.
    Waiting,
    /// Paste-URL: the owner has to paste the final address.
    NeedsPaste,
    Exchanging,
    Failed(String),
}

pub fn link_stage(link: &LinkUi) -> LinkStage {
    match (link.state.as_str(), pastes(link)) {
        ("exchanging", _) => LinkStage::Exchanging,
        ("failed", _) => LinkStage::Failed(link.error.clone().unwrap_or_else(|| "The link did not complete.".into())),
        (_, true) => LinkStage::NeedsPaste,
        _ => LinkStage::Waiting,
    }
}

/// A link entry created from the reply of `account.link_start`.
pub fn link_from_start(reply: &Value) -> LinkUi {
    LinkUi {
        state: "waiting".into(),
        error: None,
        url: reply.get("url").and_then(Value::as_str).map(str::to_owned),
        seconds_left: reply.get("seconds").and_then(Value::as_i64).unwrap_or(300),
        mode: reply.get("mode").and_then(Value::as_str).unwrap_or("loopback").to_owned(),
        instructions: reply.get("instructions").and_then(Value::as_str).map(str::to_owned),
    }
}

/// Apply one key press to a single-line field. Returns whether the key was used.
pub fn edit_line(target: &mut String, key: &str, key_char: Option<&str>, paste: Option<&str>, max: usize) -> bool {
    let push = |t: &mut String, text: &str| {
        let room = max.saturating_sub(t.chars().count());
        t.extend(text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control()).take(room));
    };
    match (key, paste) {
        (_, Some(text)) => push(target, text.trim()),
        ("backspace", _) => {
            target.pop();
        }
        ("space", _) => push(target, " "),
        ("enter", _) => {}
        ("escape", _) => return false,
        _ => match key_char {
            Some(text) => push(target, text),
            None => return false,
        },
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(network: &str, state: &str, keys: bool, readiness: Value) -> AccountView {
        parse_accounts(&json!({"accounts": [{"id": 4, "handle": "@clips", "network": network, "auth_state": state, "has_credentials": keys, "readiness": readiness}]})).remove(0)
    }

    fn readiness(network: &str, label: &str, linked: bool, can_link: bool, can_publish: bool, missing: &[(&str, &str)]) -> Value {
        json!({"network": network, "label": label, "link_mode": if network == "instagram" { "paste_url" } else { "loopback" }, "linked": linked, "can_link": can_link, "can_publish": can_publish, "can_measure": can_publish,
               "missing": missing.iter().map(|(c, m)| json!({"code": c, "message": m})).collect::<Vec<_>>(), "limits": ["Reels are public."]})
    }

    #[test]
    fn the_picker_has_the_three_networks_with_their_own_handle_labels() {
        assert_eq!(NETWORK_IDS, ["tiktok", "youtube", "instagram"]);
        assert_eq!(NETWORK_IDS.map(handle_label), ["TikTok handle", "YouTube channel handle", "Instagram username"]);
        assert_eq!(NETWORK_IDS.map(network_name), ["TikTok", "YouTube", "Instagram"]);
        assert_eq!(handle_placeholder("youtube"), "@yourchannel");
    }

    #[test]
    fn the_add_form_sends_the_chosen_network_and_checks_only_the_obvious() {
        assert_eq!(add_body(" @clips ", "youtube", "n", 2), json!({"handle": "@clips", "network": "youtube", "note": "n", "hue": 2}));
        assert!(validate_add("@clips", "instagram").is_ok());
        assert_eq!(validate_add("  ", "youtube").unwrap_err(), "Enter the youtube channel handle.");
        assert!(validate_add("@x", "myspace").unwrap_err().contains("Unknown network"));
    }

    #[test]
    fn editing_sends_both_note_and_colour_because_the_daemon_overwrites_both() {
        assert_eq!(update_body(4, "Main channel", 3), json!({"id": 4, "note": "Main channel", "hue": 3}));
        assert_eq!(update_body(4, "", 0), json!({"id": 4, "note": "", "hue": 0}), "an emptied note is sent, not left out");
    }

    #[test]
    fn key_labels_follow_the_network() {
        assert_eq!((key_labels("tiktok").key, key_labels("tiktok").secret), ("Client key", "Client secret"));
        assert_eq!((key_labels("youtube").key, key_labels("youtube").redirect), ("OAuth client ID", None));
        let ig = key_labels("instagram");
        assert_eq!((ig.key, ig.secret, ig.redirect), ("App ID", "App secret", Some("Redirect URI")));
        let info = NetworkInfo { id: "youtube".into(), label: "YouTube".into(), link_mode: "loopback".into(), keys_hint: String::new(), needs_redirect_uri: false, prerequisites: vec![], limits: vec![], verified_against: String::new() };
        assert!(needs_redirect("instagram", None) && !needs_redirect("youtube", None));
        assert!(!needs_redirect("instagram", Some(&info)), "the daemon's answer wins");
    }

    #[test]
    fn a_missing_item_maps_to_the_action_that_fixes_it() {
        let got: Vec<Fix> = ["keys", "redirect_uri", "link", "relink", "publish_permission", "measure_permission", "public_url", "professional_account", "other"].map(fix_for).to_vec();
        assert_eq!(got, [Fix::Keys, Fix::Keys, Fix::Link, Fix::LinkAgain, Fix::AllPermissions, Fix::AllPermissions, Fix::PublicAddress, Fix::ProfessionalAccount, Fix::Nothing]);
    }

    #[test]
    fn a_ready_card_lists_nothing_missing_and_offers_refresh() {
        let a = account("youtube", "linked", true, readiness("youtube", "YouTube", true, true, true, &[]));
        let p = card_plan(&a, None);
        assert!(p.ready && p.items.is_empty() && p.link.is_none() && p.refresh && !p.keys_form);
        assert_eq!(p.limits, ["Reels are public."]);
    }

    #[test]
    fn a_card_without_keys_shows_the_message_and_the_keys_form_not_the_link() {
        let a = account("instagram", "not_configured", false, readiness("instagram", "Instagram", false, false, false, &[("keys", "Save the Instagram app ID and app secret of your Meta app …")]));
        let p = card_plan(&a, None);
        assert!(!p.ready && p.keys_form && p.redirect_field && p.prerequisites && p.link.is_none() && p.public_address, "Instagram's public address can be typed with the keys");
        assert_eq!(p.items, [("Save the Instagram app ID and app secret of your Meta app …".to_owned(), Fix::Keys)]);
    }

    #[test]
    fn keys_saved_but_not_linked_offers_the_link_of_that_network() {
        let a = account("instagram", "configured", true, readiness("instagram", "Instagram", false, true, false, &[("link", "Link this account to Instagram.")]));
        let p = card_plan(&a, None);
        assert_eq!((p.link, p.unlink_first, p.prerequisites, p.public_address), (Some(Fix::Link), false, false, true));
        assert_eq!(link_button(Fix::Link, "Instagram"), "Link Instagram account");
        assert_eq!(link_button(Fix::Link, "YouTube"), "Link YouTube account");
    }

    #[test]
    fn messages_stay_in_the_daemons_order_with_their_fixes() {
        let a = account("instagram", "linked", true, readiness("instagram", "Instagram", true, true, false, &[
            ("publish_permission", "Linked without publish."), ("public_url", "Install cloudflared."), ("professional_account", "Switch to Business."), ("measure_permission", "No numbers.")]));
        let p = card_plan(&a, None);
        assert_eq!(p.items.iter().map(|i| i.1).collect::<Vec<_>>(), [Fix::AllPermissions, Fix::PublicAddress, Fix::ProfessionalAccount, Fix::AllPermissions]);
        assert_eq!(p.link, Some(Fix::AllPermissions));
        assert!(p.unlink_first, "a linked account is unlinked before it links again");
        assert!(!p.keys_form && p.public_address && p.refresh);
        assert_eq!(link_button(Fix::AllPermissions, "Instagram"), "Link again, allowing every permission");
    }

    #[test]
    fn a_grant_that_ended_says_link_again() {
        let a = account("youtube", "needs_relink", true, readiness("youtube", "YouTube", false, true, false, &[("relink", "YouTube no longer honours the saved authorization. Link the account again.")]));
        let p = card_plan(&a, None);
        assert_eq!((p.link, p.unlink_first), (Some(Fix::LinkAgain), false));
        assert_eq!(link_button(Fix::LinkAgain, "YouTube"), "Link again");
    }

    #[test]
    fn a_daemon_without_readiness_still_gets_a_working_card() {
        let a = parse_accounts(&json!({"accounts": [{"id": 1, "handle": "@a", "network": "tiktok", "auth_state": "configured", "has_credentials": true}]})).remove(0);
        let p = card_plan(&a, None);
        assert!(!p.ready && p.keys_form && p.link == Some(Fix::Link) && p.items.is_empty());
        assert_eq!(a.network_label(), "TikTok");
    }

    #[test]
    fn wording_never_names_tiktok_for_another_network() {
        let y = account("youtube", "linked", true, readiness("youtube", "YouTube", true, true, true, &[]));
        let i = account("instagram", "configured", true, readiness("instagram", "Instagram", false, true, false, &[("link", "Link this account to Instagram.")]));
        assert_eq!((y.network_label().as_str(), i.network_label().as_str()), ("YouTube", "Instagram"));
        for a in [&y, &i] {
            let l = a.network_label();
            assert!(!link_button(Fix::Link, &l).contains("TikTok"));
        }
        let no_label = account("youtube", "linked", true, json!({"missing": []}));
        assert_eq!(no_label.network_label(), "YouTube", "without readiness.label the network's own name is used");
    }

    #[test]
    fn keys_are_required_and_only_instagram_sends_a_redirect() {
        assert_eq!(keys_body(1, "tiktok", false, "k", "s", "ignored", "", "").unwrap(), json!({"id": 1, "client_key": "k", "client_secret": "s"}));
        assert_eq!(keys_body(1, "youtube", false, "id", "s", "", "", "").unwrap(), json!({"id": 1, "client_key": "id", "client_secret": "s"}));
        assert_eq!(keys_body(1, "youtube", false, " ", "s", "", "", "").unwrap_err(), "Enter the OAuth client ID and the client secret.");
        assert_eq!(keys_body(1, "instagram", true, "app", "", "https://x.example/cb", "", "").unwrap_err(), "Enter the App ID and the app secret.");
        assert!(keys_body(1, "instagram", true, "app", "s", "", "", "").unwrap_err().contains("redirect"));
        assert!(keys_body(1, "instagram", true, "app", "s", "http://x.example", "", "").is_err(), "Meta needs https");
        assert_eq!(keys_body(1, "instagram", true, "app", "s", " https://x.example/cb ", "", "").unwrap(), json!({"id": 1, "client_key": "app", "client_secret": "s", "redirect_uri": "https://x.example/cb"}));
        let with_public = keys_body(1, "instagram", true, "app", "s", "https://x.example/cb", "https://clips.example.com", "8787").unwrap();
        assert_eq!((&with_public["public_base_url"], &with_public["public_port"]), (&json!("https://clips.example.com"), &json!(8787)));
    }

    #[test]
    fn the_public_address_is_both_fields_or_neither() {
        assert_eq!(public_body(3, "https://clips.example.com", "8787").unwrap(), json!({"id": 3, "public_base_url": "https://clips.example.com", "public_port": 8787}));
        assert_eq!(public_body(3, "", " ").unwrap(), json!({"id": 3, "public_base_url": null, "public_port": null}), "empty clears");
        assert!(public_body(3, "https://a.example", "").unwrap_err().contains("both"));
        assert!(public_body(3, "", "80").unwrap_err().contains("both"));
        assert!(public_body(3, "http://a.example", "80").unwrap_err().contains("https://"));
        for bad in ["0", "70000", "abc", "-1"] {
            assert!(public_body(3, "https://a.example", bad).unwrap_err().contains("port"), "{bad}");
        }
    }

    #[test]
    fn only_tiktok_sends_scopes_when_linking() {
        assert_eq!(link_body(2, "tiktok", Some(vec!["video.publish"])), json!({"id": 2, "scopes": ["video.publish"]}));
        assert_eq!(link_body(2, "tiktok", None), json!({"id": 2}));
        assert_eq!(link_body(2, "youtube", Some(vec!["video.publish"])), json!({"id": 2}));
        assert_eq!(link_body(2, "instagram", Some(vec!["x"])), json!({"id": 2}));
    }

    #[test]
    fn the_pasted_address_is_trimmed_and_must_look_like_one() {
        assert_eq!(paste_body(5, "  https://x.example/cb?code=A&state=B#_ \n").unwrap(), json!({"id": 5, "url": "https://x.example/cb?code=A&state=B#_"}));
        assert!(paste_body(5, "").is_err());
        assert!(paste_body(5, "code=ABC").is_err());
    }

    #[test]
    fn a_link_in_progress_reads_by_mode() {
        let ig = link_from_start(&json!({"url": "https://www.instagram.com/oauth/authorize?x=1", "mode": "paste_url", "instructions": "After approving, copy the address.", "seconds": 600}));
        assert!(pastes(&ig) && ig.instructions.as_deref() == Some("After approving, copy the address."));
        assert_eq!(link_stage(&ig), LinkStage::NeedsPaste);
        let yt = link_from_start(&json!({"url": "https://accounts.google.com/x", "mode": "loopback", "seconds": 300}));
        assert_eq!((link_stage(&yt), yt.seconds_left), (LinkStage::Waiting, 300));
        let failed = LinkUi { state: "failed".into(), error: Some("That address does not match the redirect.".into()), ..ig.clone() };
        assert_eq!(link_stage(&failed), LinkStage::Failed("That address does not match the redirect.".into()));
        assert_eq!(link_stage(&LinkUi { state: "exchanging".into(), ..yt }), LinkStage::Exchanging);
    }

    #[test]
    fn typing_edits_one_line_and_pastes_flatten_newlines() {
        let mut t = String::new();
        assert!(edit_line(&mut t, "a", Some("a"), None, 5));
        assert!(edit_line(&mut t, "space", None, None, 5));
        assert!(edit_line(&mut t, "b", Some("b"), None, 5));
        assert_eq!(t, "a b");
        edit_line(&mut t, "backspace", None, None, 5);
        assert_eq!(t, "a ");
        edit_line(&mut t, "v", None, Some("  https://x.example\n"), 12);
        assert_eq!(t.chars().count(), 12, "capped");
        assert!(!edit_line(&mut t, "escape", None, None, 5), "Escape never discards text");
        assert!(!edit_line(&mut t, "f1", None, None, 5));
    }
}
