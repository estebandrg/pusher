//! View models and small rules for the Flow and Models pages. Pure: no GPUI,
//! no I/O, so every rule here has a unit test.

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateView {
    pub id: i64,
    pub name: String,
    pub notes: String,
    pub media: Vec<String>,
    pub status: String,
    pub analysis: Option<Value>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlotInfo {
    pub state: String,
    pub at: i64,
    pub account: String,
    pub reason: Option<String>,
    pub output_exists: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PublishInfo {
    pub status: String,
    pub error: Option<String>,
    pub retry: bool,
    /// `direct` (posted) or `draft` (sent to the TikTok inbox); an older daemon sends none: direct.
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariantView {
    pub metrics: Value,
    pub slot_id: Option<i64>,
    pub slot: Option<SlotInfo>,
    pub publish: Option<PublishInfo>,
    pub id: i64,
    pub template_id: i64,
    pub title: String,
    pub hook: String,
    pub beats: Vec<String>,
    pub caption: String,
    pub media: Vec<String>,
    pub status: String,
    /// One line about the variant's voice, music, effects and captions; empty when it has none.
    pub audio: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageView {
    pub role: String,
    pub provider: String,
    pub model: String,
    pub calls: i64,
    pub failures: i64,
    pub input: i64,
    pub output: i64,
    pub cache: i64,
    pub cost_usd: Option<f64>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderView {
    pub name: String,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssignmentView {
    pub role: String,
    pub provider: String,
    pub model: String,
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn strings(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

pub fn parse_templates(reply: &Value) -> Vec<TemplateView> {
    reply["templates"].as_array().into_iter().flatten().filter_map(|t| {
        Some(TemplateView {
            id: t.get("id")?.as_i64()?,
            name: text(t, "name"),
            notes: text(t, "notes"),
            media: strings(t, "media"),
            status: text(t, "status"),
            analysis: t.get("analysis").filter(|a| !a.is_null()).cloned(),
            error: t.get("error").and_then(Value::as_str).map(str::to_owned),
        })
    }).collect()
}

/// "Voice: hola.mp3 · Music: bed.mp3 · 1 effect · Captions" from a variant's `audio` settings (empty for none).
pub fn audio_summary(audio: &Value) -> String {
    let name = |v: &Value| v["file"].as_str().map(|f| f.rsplit('/').next().unwrap_or(f).to_owned());
    let mut parts: Vec<String> = Vec::new();
    parts.extend(name(&audio["voice"]).map(|n| format!("Voice: {n}")));
    parts.extend(name(&audio["music"]).map(|n| format!("Music: {n}")));
    match audio["sfx"].as_array().map_or(0, Vec::len) {
        0 => {}
        1 => parts.push("1 effect".into()),
        n => parts.push(format!("{n} effects")),
    }
    if audio["captions"].as_bool().unwrap_or(false) {
        parts.push("Captions".into());
    }
    parts.join(" · ")
}

pub fn parse_variants(reply: &Value) -> Vec<VariantView> {
    reply["variants"].as_array().into_iter().flatten().filter_map(|v| {
        let brief = v.get("brief").cloned().unwrap_or(Value::Null);
        Some(VariantView {
            metrics: v["metrics"].clone(),
            id: v.get("id")?.as_i64()?,
            template_id: v.get("template_id")?.as_i64()?,
            title: text(v, "title"),
            hook: text(&brief, "hook"),
            beats: strings(&brief, "beats"),
            caption: text(&brief, "caption"),
            media: strings(&brief, "media"),
            status: text(v, "status"),
            audio: audio_summary(&v["audio"]),
            slot_id: v.get("slot_id").and_then(Value::as_i64),
            slot: v.get("slot").filter(|s| !s.is_null()).map(|s| SlotInfo {
                state: text(s, "state"),
                at: s.get("at").and_then(Value::as_i64).unwrap_or(0),
                account: text(s, "account"),
                reason: s.get("reason").and_then(Value::as_str).map(str::to_owned),
                output_exists: s.get("output_exists").and_then(Value::as_bool).unwrap_or(false),
            }),
            publish: v.get("publish").filter(|p| !p.is_null()).map(|p| PublishInfo {
                status: text(p, "status"),
                error: p.get("error").and_then(Value::as_str).map(str::to_owned),
                retry: p.get("retry").and_then(Value::as_bool).unwrap_or(false),
                mode: p.get("mode").and_then(Value::as_str).unwrap_or("direct").to_owned(),
            }),
        })
    }).collect()
}

pub fn parse_usage(reply: &Value) -> Vec<UsageView> {
    reply["rows"].as_array().into_iter().flatten().map(|r| {
        let n = |k: &str| r.get(k).and_then(Value::as_i64).unwrap_or(0);
        UsageView {
            role: text(r, "role"),
            provider: text(r, "provider"),
            model: text(r, "model"),
            calls: n("calls"),
            failures: n("failures"),
            input: n("input_tokens"),
            output: n("output_tokens"),
            cache: n("cache_read_tokens") + n("cache_write_tokens"),
            cost_usd: r.get("cost_usd").and_then(Value::as_f64),
            duration_ms: n("duration_ms"),
        }
    }).collect()
}

pub fn parse_providers(reply: &Value) -> Vec<ProviderView> {
    reply["providers"].as_array().into_iter().flatten().map(|p| ProviderView {
        name: text(p, "provider"),
        installed: p.get("installed").and_then(Value::as_bool).unwrap_or(false),
    }).collect()
}

pub fn parse_assignments(reply: &Value) -> Vec<AssignmentView> {
    reply["assignments"].as_array().into_iter().flatten().map(|a| AssignmentView {
        role: text(a, "role"),
        provider: text(a, "provider"),
        model: text(a, "model"),
    }).collect()
}

/// `(role id, label)` in the order the daemon lists them.
pub fn parse_roles(reply: &Value) -> Vec<(String, String)> {
    // The chat's model is called the Agent everywhere in the app (the chip, the board).
    reply["roles"].as_array().into_iter().flatten().map(|r| {
        let role = text(r, "role");
        let label = if role == "planner" { "Agent".to_owned() } else { text(r, "label") };
        (role, label)
    }).collect()
}

// ----------------------------------------------- scheduling and publishing --

/// "2026-12-20" and "18:30" in the owner's zone -> the instant and the local hour.
/// An impossible or non-existent local time (a DST gap) is refused, not shifted.
pub fn parse_local_datetime(date: &str, time: &str, tz: &jiff::tz::TimeZone) -> Result<(i64, u8), String> {
    let (date, time) = (date.trim(), time.trim());
    let d: jiff::civil::Date = date.parse().map_err(|_| "Write the date as YYYY-MM-DD, for example 2026-12-20.".to_string())?;
    let (h, m) = time.split_once(':').ok_or("Write the time as HH:MM, for example 18:30.")?;
    let (h, m): (i8, i8) = (h.parse().map_err(|_| "Write the time as HH:MM, for example 18:30.")?, m.parse().map_err(|_| "Write the time as HH:MM, for example 18:30.")?);
    if !(0..24).contains(&h) || !(0..60).contains(&m) || time.len() != 5 {
        return Err("Write the time as HH:MM (00:00 to 23:59), for example 18:30.".into());
    }
    let civil = d.at(h, m, 0, 0);
    let zoned = tz.to_ambiguous_zoned(civil).unambiguous().map_err(|_| "That local time does not exist or happens twice (a clock change). Pick another time.".to_string())?;
    Ok((zoned.timestamp().as_second(), h as u8))
}

/// The next full hour after `now` in the owner's zone, as the date and time a
/// schedule form shows as its example.
pub fn example_slot(now: jiff::Timestamp, tz: &jiff::tz::TimeZone) -> (String, String) {
    let local = now.to_zoned(tz.clone());
    let next = local
        .start_of_day()
        .ok()
        .and_then(|day| day.checked_add(jiff::Span::new().hours(i64::from(local.hour()) + 1)).ok())
        .unwrap_or(local);
    (next.date().to_string(), next.strftime("%H:%M").to_string())
}

/// The example for "now" in the system zone.
pub fn example_slot_now() -> (String, String) {
    example_slot(jiff::Timestamp::now(), &jiff::tz::TimeZone::system())
}

/// A developer hook (`PUSHER_*` variable): read only in debug builds, so a
/// release build never changes behaviour because of the environment.
pub fn dev_var(name: &str) -> Option<String> {
    if cfg!(debug_assertions) { std::env::var(name).ok() } else { None }
}

/// `2026-12-20 18:30` in the owner's zone.
pub fn fmt_local(at: i64, tz: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_second(at).map(|t| t.to_zoned(tz.clone()).strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// What an account may post, as TikTok reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatorUi {
    pub account_id: i64,
    pub username: String,
    pub options: Vec<String>,
    pub comment_disabled: bool,
    pub duet_disabled: bool,
    pub stitch_disabled: bool,
    pub max_duration_sec: i64,
}

pub fn parse_creator(account_id: i64, v: &Value) -> CreatorUi {
    CreatorUi {
        account_id,
        username: text(v, "username"),
        options: strings(v, "privacy_options"),
        comment_disabled: v.get("comment_disabled").and_then(Value::as_bool).unwrap_or(false),
        duet_disabled: v.get("duet_disabled").and_then(Value::as_bool).unwrap_or(false),
        stitch_disabled: v.get("stitch_disabled").and_then(Value::as_bool).unwrap_or(false),
        max_duration_sec: v.get("max_duration_sec").and_then(Value::as_i64).unwrap_or(0),
    }
}

/// The state of a variant as the owner should read it.
pub fn variant_phase(v: &VariantView) -> (&'static str, u32) {
    use crate::tokens::{ACCENT_STRONG, LILAC, MINT, PEACH, SKY_BLUE};
    if let Some(p) = &v.publish {
        match p.status.as_str() {
            "preparing" | "uploading" | "processing" => return ("publishing", PEACH),
            "failed" if matches!(v.status.as_str(), "ready" | "sent_to_inbox") => return ("publish failed", ACCENT_STRONG),
            _ => {}
        }
    }
    match v.status.as_str() {
        "scheduled" => ("scheduled", SKY_BLUE),
        "rendering" => ("rendering", PEACH),
        "ready" => ("ready to publish", MINT),
        "sent_to_inbox" => ("in TikTok inbox", SKY_BLUE),
        "published" => ("published", MINT),
        "approved" => ("approved", MINT),
        "discarded" => ("discarded", crate::tokens::LABEL),
        _ => ("draft", LILAC),
    }
}

/// Why the owner cannot publish yet, or `None` when they can.
pub fn publish_blocker(v: &VariantView, privacy_chosen: bool, online: bool) -> Option<&'static str> {
    if !online {
        return Some("pusherd is not running.");
    }
    if let Some(why) = send_blocker(v) {
        return Some(why);
    }
    if !privacy_chosen {
        return Some("Choose who can see the post.");
    }
    None
}

/// What stops a rendered video from going out at all: it is rendered (or already a draft in the
/// inbox, which can be sent again or posted) and no attempt is running.
fn send_blocker(v: &VariantView) -> Option<&'static str> {
    if !matches!(v.status.as_str(), "ready" | "sent_to_inbox") || v.slot.as_ref().is_none_or(|s| !s.output_exists) {
        return Some("The video is not rendered yet.");
    }
    if v.publish.as_ref().is_some_and(|p| matches!(p.status.as_str(), "preparing" | "uploading" | "processing")) {
        return Some("Publishing is already in progress.");
    }
    None
}

/// Why the owner cannot send the video as a draft yet. A draft needs no privacy choice.
pub fn draft_blocker(v: &VariantView, online: bool) -> Option<&'static str> {
    if !online {
        return Some("pusherd is not running.");
    }
    send_blocker(v)
}

/// What TikTok calls each privacy level, in words.
pub fn privacy_label(level: &str) -> &'static str {
    match level {
        "PUBLIC_TO_EVERYONE" => "Everyone",
        "MUTUAL_FOLLOW_FRIENDS" => "Friends (mutual follows)",
        "FOLLOWER_OF_CREATOR" => "Followers",
        "SELF_ONLY" => "Only me",
        _ => "Unknown",
    }
}

/// The privacy choices a network accepts, as (daemon level, words). TikTok's come from
/// `account.creator_info` per account, so this is empty for it.
pub fn fixed_privacy_choices(network: &str) -> &'static [(&'static str, &'static str)] {
    match network {
        "youtube" => &[("PUBLIC_TO_EVERYONE", "Public"), ("SELF_ONLY", "Private")],
        "instagram" => &[("PUBLIC_TO_EVERYONE", "Everyone")],
        _ => &[],
    }
}

/// The level to send: a choice the network does not accept never goes out.
/// Instagram publishes Reels to everyone, so it is always that.
pub fn effective_privacy(network: &str, chosen: Option<&str>) -> Option<String> {
    match network {
        "instagram" => Some("PUBLIC_TO_EVERYONE".into()),
        "youtube" => chosen.filter(|c| fixed_privacy_choices("youtube").iter().any(|(l, _)| l == c)).map(str::to_owned),
        _ => chosen.map(str::to_owned),
    }
}

/// Only TikTok has per-post comment/duet/stitch switches and an account-level creator query.
pub fn is_tiktok(network: &str) -> bool {
    network == "tiktok" || network.is_empty()
}

/// Whether the AI-generated label has a field on the network (Instagram's API has none).
pub fn has_ai_label(network: &str) -> bool {
    network != "instagram"
}

/// The consent fields of `slot.publish` / `auto_publish` for this network: TikTok's flags
/// only for TikTok, the AI label wherever the network has a field for it.
pub fn consent_fields(network: &str, privacy: &str, caption: &str, allow: [bool; 3], ai: bool) -> Value {
    let mut o = json!({ "privacy_level": privacy, "caption": caption });
    if is_tiktok(network) {
        o["disable_comment"] = json!(!allow[0]);
        o["disable_duet"] = json!(!allow[1]);
        o["disable_stitch"] = json!(!allow[2]);
    }
    if has_ai_label(network) {
        o["ai_label"] = json!(ai);
    }
    o
}

/// What the publish panel says instead of opening when the account cannot publish.
pub fn publish_gate(a: &AccountView) -> Option<Vec<String>> {
    let r = a.readiness.as_ref().filter(|r| !r.can_publish)?;
    let mut lines: Vec<String> = r.missing.iter().map(|m| m.message.clone()).collect();
    if lines.is_empty() {
        lines.push(format!("This {} account cannot publish yet.", a.network_label()));
    }
    Some(lines)
}

/// Whether a TikTok account can send drafts (it has `video.upload`), even when it cannot publish directly.
pub fn can_send_draft(a: &AccountView) -> bool {
    is_tiktok(&a.network) && a.readiness.as_ref().is_some_and(|r| r.draft_can_publish)
}

/// The account a slot's handle names. A handle can exist once per network, so with
/// several matches prefer one that can publish.
pub fn account_for_handle<'a>(accounts: &'a [AccountView], handle: &str) -> Option<&'a AccountView> {
    let mut found = accounts.iter().filter(|a| a.handle.eq_ignore_ascii_case(handle));
    let first = found.next()?;
    if !first.cannot_publish() {
        return Some(first);
    }
    Some(found.find(|a| !a.cannot_publish()).unwrap_or(first))
}

// ---------------------------------------------------------- board, accounts --

#[derive(Debug, Clone, PartialEq)]
pub struct BoardJobView {
    pub id: i64,
    pub state: String,
    pub error: Option<String>,
    pub provider: String,
    pub model: String,
    pub label: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardColumn {
    pub role: String,
    pub active: Vec<BoardJobView>,
    pub recent: Vec<BoardJobView>,
}

fn board_job(j: &Value) -> Option<BoardJobView> {
    Some(BoardJobView {
        id: j.get("id")?.as_i64()?,
        state: text(j, "state"),
        error: j.get("error").and_then(Value::as_str).map(str::to_owned),
        provider: text(j, "provider"),
        model: text(j, "model"),
        label: text(j, "label"),
        created_at: j.get("created_at").and_then(Value::as_i64).unwrap_or(0),
        updated_at: j.get("updated_at").and_then(Value::as_i64).unwrap_or(0),
    })
}

pub fn parse_board(reply: &Value) -> Vec<BoardColumn> {
    reply["columns"].as_array().into_iter().flatten().map(|c| BoardColumn {
        role: text(c, "role"),
        active: c["active"].as_array().into_iter().flatten().filter_map(board_job).collect(),
        recent: c["recent"].as_array().into_iter().flatten().filter_map(board_job).collect(),
    }).collect()
}

/// "12 s", "3 min", "2 h": how long ago, coarse on purpose.
pub fn ago(now: i64, then: i64) -> String {
    let d = (now - then).max(0);
    match d {
        d if d < 60 => format!("{d} s"),
        d if d < 3600 => format!("{} min", d / 60),
        d if d < 86_400 => format!("{} h", d / 3600),
        d => format!("{} d", d / 86_400),
    }
}

impl AccountView {
    pub fn matches_filter(&self, network: &str, linked_only: bool) -> bool {
        (network == "All" || self.network.eq_ignore_ascii_case(network))
            && (!linked_only || self.auth_state == "linked")
    }

    pub fn platform(&self) -> (&str, u32) {
        use crate::tokens::*;
        match self.network.as_str() {
            "tiktok" => ("TikTok", SKY_BLUE),
            "instagram" => ("Instagram", LILAC),
            "youtube" => ("YouTube", ACCENT_STRONG),
            "" => ("Unknown", LABEL),
            other => (other, LABEL),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AccountView {
    pub network: String,
    pub metrics_scope: bool,
    pub id: i64,
    pub handle: String,
    pub note: String,
    pub hue: i64,
    pub auth_state: String,
    pub has_credentials: bool,
    pub display_name: Option<String>,
    pub followers: Option<i64>,
    pub following: Option<i64>,
    pub likes: Option<i64>,
    pub videos: Option<i64>,
    pub scopes: Option<String>,
    pub stats_at: Option<i64>,
    pub relink_soon: bool,
    pub link_error: Option<String>,
    /// What the daemon says this account still needs; `None` from a daemon that predates networks.
    pub readiness: Option<Readiness>,
}

/// One thing an account still needs, in the daemon's words, with its machine code.
#[derive(Debug, Clone, PartialEq)]
pub struct Missing {
    pub code: String,
    pub message: String,
}

/// `readiness` of an `account.list` row.
#[derive(Debug, Clone, PartialEq)]
pub struct Readiness {
    pub label: String,
    pub link_mode: String,
    pub linked: bool,
    pub can_link: bool,
    pub can_publish: bool,
    /// TikTok only: the account can send videos as drafts (`readiness.draft.can_publish`).
    pub draft_can_publish: bool,
    pub can_measure: bool,
    pub missing: Vec<Missing>,
    pub limits: Vec<String>,
}

pub fn parse_readiness(v: &Value) -> Option<Readiness> {
    let r = v.get("readiness").filter(|r| r.is_object())?;
    let flag = |k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);
    Some(Readiness {
        label: text(r, "label"),
        link_mode: text(r, "link_mode"),
        linked: flag("linked"),
        can_link: flag("can_link"),
        can_publish: flag("can_publish"),
        draft_can_publish: r["draft"]["can_publish"].as_bool().unwrap_or(false),
        can_measure: flag("can_measure"),
        missing: r["missing"].as_array().into_iter().flatten().map(|m| Missing { code: text(m, "code"), message: text(m, "message") }).collect(),
        limits: strings(r, "limits"),
    })
}

impl AccountView {
    /// The network's own name: the daemon's `readiness.label`, else the known mark name.
    pub fn network_label(&self) -> String {
        match &self.readiness {
            Some(r) if !r.label.is_empty() => r.label.clone(),
            _ => self.platform().0.to_owned(),
        }
    }

    /// Whether the account is known to be unable to publish (an old daemon without readiness never blocks).
    pub fn cannot_publish(&self) -> bool {
        self.readiness.as_ref().is_some_and(|r| !r.can_publish)
    }

    /// Every missing message, in the daemon's order.
    pub fn missing_messages(&self) -> Vec<String> {
        self.readiness.iter().flat_map(|r| r.missing.iter().map(|m| m.message.clone())).collect()
    }
}

/// One entry of `network.list`.
#[derive(Debug, Clone, PartialEq)]
pub struct NetworkInfo {
    pub id: String,
    pub label: String,
    pub link_mode: String,
    pub keys_hint: String,
    pub needs_redirect_uri: bool,
    pub prerequisites: Vec<String>,
    pub limits: Vec<String>,
    pub verified_against: String,
}

pub fn parse_networks(reply: &Value) -> Vec<NetworkInfo> {
    reply["networks"].as_array().into_iter().flatten().filter_map(|n| {
        let id = text(n, "id");
        (!id.is_empty()).then(|| NetworkInfo {
            label: text(n, "label"),
            link_mode: text(n, "link_mode"),
            keys_hint: text(n, "keys_hint"),
            needs_redirect_uri: n.get("needs_redirect_uri").and_then(Value::as_bool).unwrap_or(false),
            prerequisites: strings(n, "prerequisites"),
            limits: strings(n, "limits"),
            verified_against: text(n, "verified_against"),
            id,
        })
    }).collect()
}

pub fn parse_accounts(reply: &Value) -> Vec<AccountView> {
    reply["accounts"].as_array().into_iter().flatten().filter_map(|a| {
        Some(AccountView {
            network: text(a, "network").trim().to_ascii_lowercase(),
            metrics_scope: a["metrics_scope"].as_bool().unwrap_or(false),
            id: a.get("id")?.as_i64()?,
            handle: text(a, "handle"),
            note: text(a, "note"),
            hue: a.get("hue").and_then(Value::as_i64).unwrap_or(0),
            auth_state: text(a, "auth_state"),
            has_credentials: a.get("has_credentials").and_then(Value::as_bool).unwrap_or(false),
            display_name: a.get("display_name").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned),
            followers: a.get("followers").and_then(Value::as_i64),
            following: a.get("following").and_then(Value::as_i64),
            likes: a.get("likes").and_then(Value::as_i64),
            videos: a.get("videos").and_then(Value::as_i64),
            scopes: a.get("scopes").and_then(Value::as_str).map(str::to_owned),
            stats_at: a.get("stats_at").and_then(Value::as_i64),
            relink_soon: a.get("relink_soon").and_then(Value::as_bool).unwrap_or(false),
            link_error: a.get("link_error").and_then(Value::as_str).map(str::to_owned),
            readiness: parse_readiness(a),
        })
    }).collect()
}

/// What an account's connection can honestly claim.
pub fn auth_label(state: &str, has_credentials: bool) -> (&'static str, u32) {
    use crate::tokens::{ACCENT_STRONG, MINT, PEACH, SKY_BLUE};
    match (state, has_credentials) {
        ("linked", _) => ("Linked", MINT),
        ("needs_relink", _) => ("Link expired · link again", ACCENT_STRONG),
        ("configured", true) => ("Keys saved · not linked", SKY_BLUE),
        ("configured", false) => ("Keys missing", PEACH),
        _ => ("Not configured", PEACH),
    }
}

/// The live state of a link in progress, as the daemon reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkUi {
    pub state: String,
    pub error: Option<String>,
    pub url: Option<String>,
    pub seconds_left: i64,
    /// `loopback` (the daemon waits for the browser) or `paste_url` (the owner pastes the final address).
    pub mode: String,
    pub instructions: Option<String>,
}

pub fn parse_link(reply: &Value) -> LinkUi {
    LinkUi {
        state: text(reply, "state"),
        error: reply.get("error").and_then(Value::as_str).map(str::to_owned),
        url: reply.get("url").and_then(Value::as_str).map(str::to_owned),
        seconds_left: reply.get("seconds_left").and_then(Value::as_i64).unwrap_or(0),
        mode: text(reply, "mode"),
        instructions: reply.get("instructions").and_then(Value::as_str).map(str::to_owned),
    }
}

/// The permission toggles in the link panel, in the order shown:
/// (daemon scope, label, why it matters, on by default).
pub const LINK_SCOPES: [(&str, &str, &str, bool); 5] = [
    ("user.info.stats", "Follower numbers", "Shows followers, likes and videos for the account.", true),
    ("video.list", "Video numbers", "Read views, likes, comments and shares of public videos.", true),
    ("video.publish", "Publish videos", "Lets Pusher post videos directly. Needs this permission approved on your TikTok app.", true),
    ("video.upload", "Upload drafts", "Sends videos to the TikTok app as drafts you finish there.", false),
    ("user.info.profile", "Profile details", "Username and verification badge.", false),
];

/// The scopes to request from the toggles. The basic profile is always added by the daemon.
pub fn chosen_scopes(on: &[bool]) -> Vec<&'static str> {
    LINK_SCOPES.iter().zip(on).filter(|(_, on)| **on).map(|(s, _)| s.0).collect()
}

/// "1.2K", "3.4M": follower counts read at a glance; small numbers stay exact.
pub fn fmt_count(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n if n >= 1_000 => format!("{:.1}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}

/// A missing number is a dash, never a zero: it may just not have been granted.
pub fn count_or_dash(n: Option<i64>) -> String {
    n.map_or_else(|| "—".into(), fmt_count)
}

/// One initial for the avatar.
pub fn initial(handle: &str) -> String {
    handle.trim_start_matches('@').chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into())
}

/// A secret shown as dots, never as text.
pub fn masked(secret: &str) -> String {
    "•".repeat(secret.chars().count().min(40))
}

// ---------------------------------------------------------------- charts --

#[derive(Debug, Clone, PartialEq)]
pub struct DailyRow {
    pub day: i64,
    pub provider: String,
    pub tokens: i64,
    pub cost_usd: Option<f64>,
}

pub fn parse_daily(reply: &Value) -> Vec<DailyRow> {
    reply["rows"].as_array().into_iter().flatten().filter_map(|r| {
        Some(DailyRow {
            day: r.get("day")?.as_i64()?,
            provider: text(r, "provider"),
            tokens: r.get("tokens").and_then(Value::as_i64).unwrap_or(0),
            cost_usd: r.get("cost_usd").and_then(Value::as_f64),
        })
    }).collect()
}

/// One column of the daily chart: tokens per provider, stacked.
#[derive(Debug, Clone, PartialEq)]
pub struct DayBar {
    pub day: i64,
    pub parts: Vec<(String, i64)>,
    pub total: i64,
}

/// The last `days` days ending at `today` (a day index), empty days included so
/// the chart keeps a steady time axis. Also returns the tallest column.
pub fn daily_bars(rows: &[DailyRow], today: i64, days: i64) -> (Vec<DayBar>, i64) {
    let bars: Vec<DayBar> = (today - days + 1..=today).map(|day| {
        let parts: Vec<(String, i64)> = rows.iter().filter(|r| r.day == day && r.tokens > 0).map(|r| (r.provider.clone(), r.tokens)).collect();
        DayBar { day, total: parts.iter().map(|p| p.1).sum(), parts }
    }).collect();
    let max = bars.iter().map(|b| b.total).max().unwrap_or(0);
    (bars, max)
}

/// Pixel height of a segment, at least 2 px when there is anything to show.
pub fn bar_height(value: i64, max: i64, full: f32) -> f32 {
    if value <= 0 || max <= 0 {
        0.0
    } else {
        (value as f32 / max as f32 * full).max(2.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderTotal {
    pub provider: String,
    pub calls: i64,
    pub failures: i64,
    pub tokens: i64,
    /// `None` unless at least one call reported a cost.
    pub cost_usd: Option<f64>,
}

/// Per-provider totals from the per-model usage rows, biggest first.
pub fn provider_totals(rows: &[UsageView]) -> Vec<ProviderTotal> {
    let mut out: Vec<ProviderTotal> = Vec::new();
    for r in rows {
        let idx = match out.iter().position(|t| t.provider == r.provider) {
            Some(i) => i,
            None => {
                out.push(ProviderTotal { provider: r.provider.clone(), calls: 0, failures: 0, tokens: 0, cost_usd: None });
                out.len() - 1
            }
        };
        let t = &mut out[idx];
        t.calls += r.calls;
        t.failures += r.failures;
        t.tokens += r.input + r.output + r.cache;
        if let Some(c) = r.cost_usd {
            t.cost_usd = Some(t.cost_usd.unwrap_or(0.0) + c);
        }
    }
    out.sort_by(|a, b| b.tokens.cmp(&a.tokens).then(a.provider.cmp(&b.provider)));
    out
}

/// `2026-12-16` from a day index counted in days since 1970-01-01.
pub fn day_label(day: i64) -> String {
    jiff::Timestamp::from_second(day * 86_400).map(|t| t.to_zoned(jiff::tz::TimeZone::UTC).date().to_string()).unwrap_or_default()
}

/// `12-16`, for axis ticks.
pub fn short_day(day: i64) -> String {
    day_label(day).get(5..).unwrap_or("").to_owned()
}

// ------------------------------------------------------------- workflow --

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Queue { All, Review, Approved, Release, Discarded }

impl Queue {
    pub fn accepts(self, v: &VariantView) -> bool {
        self == Self::All || self == match v.status.as_str() {
            "discarded" => Self::Discarded,
            "approved" => Self::Approved,
            "scheduled" | "rendering" | "ready" | "sent_to_inbox" | "published" => Self::Release,
            _ => Self::Review,
        }
    }

    pub fn count(self, items: &[VariantView]) -> usize {
        items.iter().filter(|v| self.accepts(v)).count()
    }
}

/// The four steps of a template, in the order the owner walks them.
pub const STEPS: [&str; 4] = ["Brief", "Analysis", "Drafts", "Release"];

/// Where a template needs the owner now, and what to do there.
pub fn next_step(template: &TemplateView, variants: &[VariantView]) -> (usize, String) {
    let own = || variants.iter().filter(|v| v.template_id == template.id);
    let review = own().filter(|v| Queue::Review.accepts(v)).count();
    let approved = own().filter(|v| Queue::Approved.accepts(v)).count();
    let release = own().filter(|v| Queue::Release.accepts(v)).count();
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    if template.status == "analyzing" {
        (1, "Analysing the brief".into())
    } else if review > 0 {
        (2, format!("Review {review} draft{}", plural(review)))
    } else if approved > 0 {
        (3, format!("Schedule {approved} approved draft{}", plural(approved)))
    } else if release > 0 {
        (3, format!("Follow {release} release{}", plural(release)))
    } else if template.status == "failed" {
        (1, "Analysis failed, try again".into())
    } else if template.analysis.is_some() {
        (2, "Write drafts".into())
    } else {
        (0, "Analyse the brief".into())
    }
}

/// Why the Analyse button cannot be used, or `None` when it can.
pub fn analyse_blocker(online: bool, assigned: bool, status: &str) -> Option<&'static str> {
    if !online {
        return Some("The local service is unavailable. Try again shortly.");
    }
    if !assigned {
        return Some("Assign a model to Template analyst in Models.");
    }
    if status == "analyzing" {
        return Some("Analysing…");
    }
    None
}

pub fn variants_blocker(online: bool, assigned: bool, analysed: bool) -> Option<&'static str> {
    if !online {
        return Some("The local service is unavailable. Try again shortly.");
    }
    if !analysed {
        return Some("Analyse the template first.");
    }
    if !assigned {
        return Some("Assign a model to Variant writer in Models.");
    }
    None
}

// ------------------------------------------------------------ formatting --

pub fn fmt_tokens(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}k", n / 1000),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3),
        n => n.to_string(),
    }
}

/// A missing cost is "not reported", never zero: a free model reports 0.
pub fn fmt_cost(cost: Option<f64>) -> String {
    match cost {
        None => "not reported".into(),
        Some(c) if c == 0.0 => "$0.00".into(),
        Some(c) if c < 0.01 => "<$0.01".into(),
        Some(c) => format!("${c:.2}"),
    }
}

pub fn fmt_duration(ms: i64) -> String {
    match ms {
        ms if ms < 1000 => format!("{ms} ms"),
        ms if ms < 60_000 => format!("{:.1} s", ms as f64 / 1000.0),
        ms => format!("{}m {:02}s", ms / 60_000, (ms % 60_000) / 1000),
    }
}

/// Suggestions that contain what the owner typed, best matches first.
pub fn filter_suggestions<'a>(all: &'a [String], query: &str, limit: usize) -> Vec<&'a str> {
    let q = query.trim().to_lowercase();
    let mut hits: Vec<&str> = all.iter().map(String::as_str).filter(|m| q.is_empty() || m.to_lowercase().contains(&q)).collect();
    hits.sort_by_key(|m| (!m.to_lowercase().starts_with(&q), m.len()));
    hits.truncate(limit);
    hits
}

/// A file name for display; the full path is not shown.
pub fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Section title and text of an analysis, in reading order. Empty fields are skipped.
pub fn analysis_sections(a: &Value) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for (key, title) in [("summary", "Summary"), ("style", "Style"), ("pacing", "Pacing"), ("audio", "Audio")] {
        let t = text(a, key);
        if !t.trim().is_empty() {
            out.push((title, t));
        }
    }
    let beats: Vec<String> = a["structure"].as_array().into_iter().flatten().map(|b| {
        let secs = b.get("seconds").and_then(Value::as_f64).map(|s| format!(" (~{s:.0}s)")).unwrap_or_default();
        format!("{}{secs}: {}", text(b, "beat"), text(b, "description"))
    }).collect();
    if !beats.is_empty() {
        out.push(("Structure", beats.join("\n")));
    }
    for (key, title) in [("rules", "Rules"), ("assumptions", "Assumptions the model made")] {
        let items = strings(a, key);
        if !items.is_empty() {
            out.push((title, items.iter().map(|i| format!("• {i}")).collect::<Vec<_>>().join("\n")));
        }
    }
    out
}

/// What the status chip says about the model behind the chat agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentModel {
    /// Still asking pusherd.
    Unknown,
    Offline,
    /// The planner role has no model assigned.
    Unassigned,
    Assigned { provider: String, model: String },
}

static AGENT_MODEL: std::sync::Mutex<AgentModel> = std::sync::Mutex::new(AgentModel::Unknown);

/// Called whenever the overview learns (or fails to learn) the model assignments.
pub fn set_agent_model(state: AgentModel) {
    if let Ok(mut current) = AGENT_MODEL.lock() {
        *current = state;
    }
}

pub fn agent_model_from(assignments: &[AssignmentView]) -> AgentModel {
    match assignments.iter().find(|a| a.role == "planner" && !(a.provider.is_empty() && a.model.is_empty())) {
        Some(a) => AgentModel::Assigned { provider: a.provider.clone(), model: a.model.clone() },
        None => AgentModel::Unassigned,
    }
}

/// "Agent · claude sonnet": the chip text for a state.
pub fn chip_label(state: &AgentModel) -> String {
    match state {
        AgentModel::Unknown => "Agent".into(),
        AgentModel::Offline => "Agent · offline".into(),
        AgentModel::Unassigned => "Agent · pick a model".into(),
        AgentModel::Assigned { provider, model } => {
            let name = [provider.as_str(), model.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
            format!("Agent · {name}")
        }
    }
}

pub fn agent_model() -> AgentModel {
    AGENT_MODEL.lock().map(|s| s.clone()).unwrap_or(AgentModel::Unknown)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_variants_audio_settings_become_one_line_and_none_is_empty() {
        let full = json!({"voice": {"file": "voiceovers/hola.mp3", "words_file": "voiceovers/hola.words.json"}, "music": {"file": "lofi/bed.mp3", "volume": 0.3},
            "sfx": [{"file": "fx/a.wav", "at": 2.0, "volume": 1.0}, {"file": "fx/b.wav", "at": 3.0, "volume": 1.0}], "captions": true});
        assert_eq!(audio_summary(&full), "Voice: hola.mp3 · Music: bed.mp3 · 2 effects · Captions");
        assert_eq!(audio_summary(&json!({"voice": null, "music": null, "sfx": [{"file": "x.wav"}], "captions": false})), "1 effect");
        assert_eq!(audio_summary(&Value::Null), "");
        let v = parse_variants(&json!({"variants": [{"id": 1, "template_id": 1, "audio": full}, {"id": 2, "template_id": 1, "audio": null}]}));
        assert_eq!((v[0].audio.starts_with("Voice: hola.mp3"), v[1].audio.as_str()), (true, ""));
    }

    #[test]
    fn the_example_post_time_is_the_next_full_hour_in_the_owners_zone() {
        let tz = jiff::tz::TimeZone::get("America/New_York").unwrap();
        let at = |s: &str| s.parse::<jiff::Timestamp>().unwrap();
        // 14:20 in New York -> 15:00 the same day.
        assert_eq!(example_slot(at("2026-12-20T19:20:00Z"), &tz), ("2026-12-20".to_string(), "15:00".to_string()));
        // Exactly on the hour still moves on to the next one.
        assert_eq!(example_slot(at("2026-12-20T19:00:00Z"), &tz), ("2026-12-20".to_string(), "15:00".to_string()));
        // 23:30 local rolls over to midnight of the next day.
        assert_eq!(example_slot(at("2026-12-21T04:30:00Z"), &tz), ("2026-12-21".to_string(), "00:00".to_string()));
        // What it shows is something the form accepts.
        let (d, t) = example_slot(at("2026-12-20T19:20:00Z"), &tz);
        assert!(parse_local_datetime(&d, &t, &tz).is_ok());
    }

    #[test]
    fn the_chip_names_the_planner_model_or_why_there_is_none() {
        let a = |role: &str, provider: &str, model: &str| AssignmentView { role: role.into(), provider: provider.into(), model: model.into() };
        let state = agent_model_from(&[a("variant_writer", "opencode", "x"), a("planner", "claude", "sonnet")]);
        assert_eq!(crate::flow_model::chip_label(&state), "Agent · claude sonnet");
        assert_eq!(chip_label(&agent_model_from(&[a("planner", "claude", "")])), "Agent · claude");
        assert_eq!(chip_label(&agent_model_from(&[a("variant_writer", "claude", "x")])), "Agent · pick a model");
        assert_eq!(chip_label(&AgentModel::Offline), "Agent · offline");
        assert_eq!(chip_label(&AgentModel::Unknown), "Agent");
    }

    use super::*;
    use serde_json::json;

    fn template(id: i64, status: &str, analysed: bool) -> TemplateView {
        TemplateView { id, name: "T".into(), notes: String::new(), media: vec![], status: status.into(), analysis: analysed.then(|| json!({})), error: None }
    }

    fn variant(template_id: i64, status: &str) -> VariantView {
        VariantView { metrics: Value::Null, slot_id: None, slot: None, publish: None, id: 1, template_id, title: "v".into(), hook: String::new(), beats: vec![], caption: String::new(), media: vec![], status: status.into(), audio: String::new() }
    }

    #[test]
    fn replies_parse_and_skip_rows_without_an_id() {
        let t = parse_templates(&json!({"templates": [
            {"id": 2, "name": "Night", "notes": "n", "media": ["/m/a b.mp4"], "status": "analyzed", "analysis": {"summary": "s"}, "error": null},
            {"name": "no id"}]}));
        assert_eq!((t.len(), t[0].id, t[0].media[0].as_str(), t[0].analysis.is_some(), t[0].error.clone()), (1, 2, "/m/a b.mp4", true, None));
        let v = parse_variants(&json!({"variants": [{"id": 5, "template_id": 2, "title": "One", "status": "draft",
            "brief": {"hook": "h", "beats": ["a", "b"], "caption": "c", "media": ["/m/a b.mp4"]}}]}));
        assert_eq!((v[0].hook.as_str(), v[0].beats.len(), v[0].media.len(), v[0].caption.as_str()), ("h", 2, 1, "c"));
        assert!(parse_variants(&json!({})).is_empty() && parse_templates(&json!({"templates": 3})).is_empty());
        let u = parse_usage(&json!({"rows": [{"role": "r", "provider": "claude", "model": "haiku", "calls": 2, "failures": 1,
            "input_tokens": 10, "output_tokens": 5, "cache_read_tokens": 3, "cache_write_tokens": 4, "cost_usd": null, "duration_ms": 900}]}));
        assert_eq!((u[0].cache, u[0].cost_usd, u[0].failures), (7, None, 1));
        let p = parse_providers(&json!({"providers": [{"provider": "claude", "installed": true}, {"provider": "opencode"}]}));
        assert_eq!((p[0].installed, p[1].installed), (true, false));
        assert_eq!(parse_assignments(&json!({"assignments": [{"role": "planner", "provider": "claude", "model": "haiku"}]}))[0].model, "haiku");
        assert_eq!(parse_roles(&json!({"roles": [{"role": "planner", "label": "Planner"}]})), [("planner".into(), "Agent".into())]);
    }

    #[test]
    fn flow_desk_keeps_the_inbox_separate_from_published_work() {
        let mut items = vec![variant(1, "draft"), variant(1,"discarded"), variant(2, "published")];
        assert_eq!(Queue::Review.count(&items), 1);
        assert_eq!(Queue::Release.count(&items), 1);
        items.push(variant(1,"sent_to_inbox"));
        items.push(variant(1,"published"));
        assert_eq!(Queue::Release.count(&items), 3);
        assert_eq!(Queue::All.count(&items), 5);
    }

    #[test]
    fn disabled_buttons_always_say_why_and_in_the_order_the_owner_can_fix_them() {
        assert!(analyse_blocker(false, false, "draft").unwrap().contains("local service"));
        assert!(analyse_blocker(true, false, "draft").unwrap().contains("Template analyst"));
        assert_eq!(analyse_blocker(true, true, "analyzing"), Some("Analysing…"));
        assert_eq!(analyse_blocker(true, true, "failed"), None, "a failed analysis can be retried");
        assert!(variants_blocker(true, true, false).unwrap().contains("Analyse the template first"));
        assert!(variants_blocker(true, false, true).unwrap().contains("Variant writer"));
        assert_eq!(variants_blocker(true, true, true), None);
    }

    #[test]
    fn numbers_are_shown_honestly() {
        assert_eq!([fmt_tokens(950), fmt_tokens(1500), fmt_tokens(34_345), fmt_tokens(2_500_000)], ["950", "1.5k", "34k", "2.5M"]);
        assert_eq!(fmt_cost(None), "not reported");
        assert_eq!(fmt_cost(Some(0.0)), "$0.00");
        assert_eq!(fmt_cost(Some(0.0042)), "<$0.01");
        assert_eq!(fmt_cost(Some(1.234)), "$1.23");
        assert_eq!([fmt_duration(450), fmt_duration(20_400), fmt_duration(125_000)], ["450 ms", "20.4 s", "2m 05s"]);
    }

    #[test]
    fn suggestions_filter_case_insensitively_prefix_first_and_are_capped() {
        let all: Vec<String> = ["opencode/deepseek-v4.1-flash-free", "moonshotai/kimi-k3", "opencode/big-pickle", "opencode/flint-v1.1-free"].map(String::from).into();
        assert_eq!(filter_suggestions(&all, "KIMI", 8), ["moonshotai/kimi-k3"]);
        assert_eq!(filter_suggestions(&all, "opencode/", 2).len(), 2);
        assert_eq!(filter_suggestions(&all, "opencode/", 8)[0], "opencode/big-pickle", "shorter prefix matches first");
        assert_eq!(filter_suggestions(&all, "", 8).len(), 4);
        assert!(filter_suggestions(&all, "zzz", 8).is_empty());
    }

    #[test]
    fn an_analysis_reads_in_order_and_skips_empty_fields() {
        let a = json!({"summary": "Fast", "style": "", "pacing": "quick", "structure": [{"beat": "hook", "seconds": 2.4, "description": "claim"}],
                       "rules": ["no text"], "assumptions": ["guessed"]});
        let s = analysis_sections(&a);
        assert_eq!(s.iter().map(|x| x.0).collect::<Vec<_>>(), ["Summary", "Pacing", "Structure", "Rules", "Assumptions the model made"]);
        assert_eq!(s[2].1, "hook (~2s): claim");
        assert_eq!(s[4].1, "• guessed");
        assert!(analysis_sections(&json!({})).is_empty());
        assert_eq!(base_name("/m/neon street.png"), "neon street.png");
    }

    fn usage(provider: &str, model: &str, calls: i64, tokens: i64, cost: Option<f64>) -> UsageView {
        UsageView { role: "r".into(), provider: provider.into(), model: model.into(), calls, failures: 0, input: tokens, output: 0, cache: 0, cost_usd: cost, duration_ms: 0 }
    }

    #[test]
    fn the_daily_chart_keeps_a_steady_axis_and_stacks_providers() {
        let rows = parse_daily(&json!({"rows": [
            {"day": 20_438, "provider": "claude", "tokens": 100, "cost_usd": 0.1},
            {"day": 20_438, "provider": "opencode", "tokens": 300, "cost_usd": null},
            {"day": 20_440, "provider": "claude", "tokens": 50},
            {"provider": "x"}]}));
        assert_eq!(rows.len(), 3, "a row without a day is skipped");
        let (bars, max) = daily_bars(&rows, 20_440, 3);
        assert_eq!(bars.iter().map(|b| (b.day, b.total)).collect::<Vec<_>>(), [(20_438, 400), (20_439, 0), (20_440, 50)]);
        assert_eq!((max, bars[0].parts.len()), (400, 2));
        assert_eq!(daily_bars(&[], 5, 4).1, 0);
        assert_eq!([bar_height(0, 10, 100.0), bar_height(1, 1000, 100.0), bar_height(5, 10, 100.0), bar_height(3, 0, 100.0)], [0.0, 2.0, 50.0, 0.0]);
    }

    #[test]
    fn providers_are_totalled_with_cost_only_when_something_reported_one() {
        let rows = [usage("claude", "haiku", 2, 100, Some(0.01)), usage("opencode", "a", 1, 900, None), usage("claude", "sonnet", 1, 50, None), usage("opencode", "b", 4, 100, Some(0.0))];
        let t = provider_totals(&rows);
        assert_eq!(t.iter().map(|p| (p.provider.as_str(), p.calls, p.tokens)).collect::<Vec<_>>(), [("opencode", 5, 1000), ("claude", 3, 150)]);
        assert_eq!((t[0].cost_usd, t[1].cost_usd), (Some(0.0), Some(0.01)));
        assert_eq!(provider_totals(&[usage("opencode", "a", 1, 5, None)])[0].cost_usd, None, "not reported stays not reported");
        assert!(provider_totals(&[]).is_empty());
    }

    #[test]
    fn day_indexes_read_as_dates() {
        assert_eq!(day_label(0), "1970-01-01");
        assert_eq!(day_label(20_438), "2025-12-16");
        assert_eq!(short_day(20_438), "12-16");
    }

    #[test]
    fn the_board_parses_columns_and_ages_are_coarse() {
        let b = parse_board(&json!({"columns": [
            {"role": "template_analyst", "active": [{"id": 3, "state": "running", "provider": "claude", "model": "haiku", "label": "Analysing “T”", "created_at": 100, "updated_at": 101}],
             "recent": [{"id": 2, "state": "failed", "error": "timeout", "provider": "opencode", "model": "m", "label": "x", "created_at": 1, "updated_at": 2}, {"state": "no id"}]}]}));
        assert_eq!((b.len(), b[0].active[0].label.as_str(), b[0].recent.len(), b[0].recent[0].error.as_deref()), (1, "Analysing “T”", 1, Some("timeout")));
        assert_eq!([ago(100, 90), ago(100, 100), ago(100, 200), ago(7300, 100), ago(200_000, 100)], ["10 s", "0 s", "0 s", "2 h", "2 d"]);
        assert_eq!(ago(5000, 4700), "5 min");
    }

    #[test]
    fn accounts_parse_and_never_claim_a_link_that_does_not_exist() {
        let a = parse_accounts(&json!({"accounts": [{"id": 1, "handle": "@cuenta.uno", "note": "main", "hue": 2, "auth_state": "configured", "has_credentials": true}, {"handle": "no id"}]}));
        assert_eq!((a.len(), a[0].hue, a[0].has_credentials), (1, 2, true));
        assert_eq!(auth_label("configured", true).0, "Keys saved · not linked");
        assert_eq!(auth_label("configured", false).0, "Keys missing");
        assert_eq!(auth_label("not_configured", false).0, "Not configured");
        assert_eq!(auth_label("linked", true).0, "Linked");
        assert!(auth_label("needs_relink", true).0.contains("link again"));
        assert!(!auth_label("configured", true).0.starts_with("Linked"), "saved keys alone never read as linked");
        assert_eq!((initial("@cuenta"), initial("ñandú"), initial("@")), ("C".into(), "Ñ".into(), "?".into()));
        assert_eq!(masked("abc123"), "••••••");
        assert!(!masked("KEY-123").contains('K'));
        assert_eq!(masked(&"x".repeat(100)).chars().count(), 40);
    }

    #[test]
    fn a_linked_account_shows_real_numbers_and_a_missing_one_is_a_dash() {
        let a = parse_accounts(&json!({"accounts": [{"id": 1, "handle": "@a", "auth_state": "linked", "has_credentials": true, "display_name": "Cuenta Uno",
            "followers": 12_345, "likes": 0, "videos": 7, "scopes": "user.info.basic,user.info.stats", "stats_at": 100, "relink_soon": true, "link_error": "rate limited"}]}));
        assert_eq!((a[0].display_name.as_deref(), a[0].followers, a[0].likes, a[0].following, a[0].relink_soon, a[0].link_error.as_deref()), (Some("Cuenta Uno"), Some(12_345), Some(0), None, true, Some("rate limited")));
        assert_eq!([count_or_dash(a[0].followers), count_or_dash(a[0].likes), count_or_dash(a[0].following)], ["12K", "0", "—"], "zero is a real zero; absent is a dash");
        assert_eq!([fmt_count(999), fmt_count(1500), fmt_count(10_000), fmt_count(2_500_000)], ["999", "1.5K", "10K", "2.5M"]);
    }

    #[test]
    fn link_progress_parses_and_the_toggles_become_daemon_scopes() {
        let l = parse_link(&json!({"state": "waiting", "url": "https://www.tiktok.com/v2/auth/authorize/?x=1", "seconds_left": 240}));
        assert_eq!((l.state.as_str(), l.url.is_some(), l.seconds_left, l.error), ("waiting", true, 240, None));
        let f = parse_link(&json!({"state": "failed", "error": "TikTok did not authorize the account: denied"}));
        assert_eq!((f.state.as_str(), f.error.as_deref(), f.url), ("failed", Some("TikTok did not authorize the account: denied"), None));
        assert_eq!(parse_link(&json!({"state": "idle"})).state, "idle");
        let defaults: Vec<bool> = LINK_SCOPES.iter().map(|s| s.3).collect();
        assert_eq!(chosen_scopes(&defaults), ["user.info.stats", "video.list", "video.publish"]);
        assert_eq!(chosen_scopes(&[false, false, false, false, false]), Vec::<&str>::new(), "basic is added by the daemon");
        assert_eq!(chosen_scopes(&[true, true, true, true, true]).len(), 5);
        assert!(LINK_SCOPES.iter().all(|s| pusher_core::tiktok::SCOPES.contains(&s.0)), "the UI only offers scopes the daemon accepts");
    }

    #[test]
    fn a_typed_date_and_time_become_an_instant_in_the_owners_zone() {
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(-3));
        let (at, hour) = parse_local_datetime("2026-12-20", "18:30", &tz).unwrap();
        assert_eq!(hour, 18);
        assert_eq!(at, 1_797_802_200, "21:30 UTC on 2026-12-20");
        assert_eq!(parse_local_datetime(" 2026-12-20 ", "00:00", &tz).unwrap().1, 0);
        for (d, t) in [("20/12/2026", "18:30"), ("2026-02-30", "18:30"), ("2026-12-20", "6:30"), ("2026-12-20", "24:00"), ("2026-12-20", "18:60"), ("2026-12-20", "1830"), ("", ""), ("2026-12-20", "18:30:00")] {
            assert!(parse_local_datetime(d, t, &tz).is_err(), "{d} {t}");
        }
        // A clock change: 02:30 does not exist on the spring-forward night in New York.
        if let Ok(ny) = jiff::tz::TimeZone::get("America/New_York") {
            assert!(parse_local_datetime("2026-03-08", "02:30", &ny).unwrap_err().contains("clock change"));
            assert!(parse_local_datetime("2026-11-01", "01:30", &ny).is_err(), "and 01:30 happens twice on the fall-back night");
            assert!(parse_local_datetime("2026-03-08", "03:30", &ny).is_ok());
        }
    }

    fn variant_with(status: &str, slot: Option<SlotInfo>, publish: Option<PublishInfo>) -> VariantView {
        VariantView { metrics: Value::Null, slot_id: slot.as_ref().map(|_| 1), slot, publish, id: 1, template_id: 1, title: "v".into(), hook: String::new(), beats: vec![], caption: String::new(), media: vec![], status: status.into(), audio: String::new() }
    }

    fn slot_info(state: &str, exists: bool) -> SlotInfo {
        SlotInfo { state: state.into(), at: 100, account: "@a".into(), reason: None, output_exists: exists }
    }

    #[test]
    fn variants_parse_their_slot_and_publish_state_and_read_in_plain_words() {
        let v = parse_variants(&json!({"variants": [{"id": 5, "template_id": 2, "title": "One", "status": "ready", "slot_id": 9, "brief": {"hook": "h"},
            "slot": {"state": "ready", "at": 1000, "account": "@a", "reason": null, "output_exists": true},
            "publish": {"status": "failed", "error": "TikTok refused", "retry": true, "privacy": "SELF_ONLY"}}]}));
        assert_eq!((v[0].slot_id, v[0].slot.as_ref().map(|s| (s.state.as_str(), s.at, s.output_exists)), v[0].publish.as_ref().map(|p| (p.status.as_str(), p.retry))), (Some(9), Some(("ready", 1000, true)), Some(("failed", true))));
        assert_eq!(variant_phase(&v[0]).0, "publish failed");
        assert_eq!(variant_phase(&variant_with("scheduled", Some(slot_info("planned", false)), None)).0, "scheduled");
        assert_eq!(variant_phase(&variant_with("ready", Some(slot_info("ready", true)), Some(PublishInfo { status: "uploading".into(), error: None, retry: false, mode: "direct".into() }))).0, "publishing");
        assert_eq!([variant_phase(&variant_with("rendering", None, None)).0, variant_phase(&variant_with("published", None, None)).0, variant_phase(&variant_with("approved", None, None)).0, variant_phase(&variant_with("draft", None, None)).0], ["rendering", "published", "approved", "draft"]);
        let none = parse_variants(&json!({"variants": [{"id": 1, "template_id": 1, "slot": null, "publish": null}]}));
        assert!(none[0].slot.is_none() && none[0].publish.is_none());
    }

    #[test]
    fn a_draft_in_the_inbox_reads_as_that_and_can_be_sent_again_or_posted() {
        let v = parse_variants(&json!({"variants": [{"id": 5, "template_id": 2, "title": "One", "status": "sent_to_inbox", "slot_id": 9,
            "slot": {"state": "sent_to_inbox", "at": 1000, "account": "@a", "reason": "Sent to your TikTok inbox as a draft. Open TikTok, add a trending sound and post it.", "output_exists": true},
            "publish": {"status": "complete", "error": null, "retry": false, "privacy": "SELF_ONLY", "mode": "draft"}}]}));
        assert_eq!(v[0].publish.as_ref().map(|p| p.mode.as_str()), Some("draft"));
        assert_eq!(variant_phase(&v[0]).0, "in TikTok inbox");
        // A failed resend or direct attempt on the draft says so, like for a ready video; a draft never shows "publishing" wrongly.
        let failed = PublishInfo { status: "failed".into(), error: Some("TikTok refused".into()), retry: true, mode: "draft".into() };
        assert_eq!(variant_phase(&variant_with("sent_to_inbox", Some(slot_info("sent_to_inbox", true)), Some(failed))).0, "publish failed");
        let sending = PublishInfo { status: "uploading".into(), error: None, retry: false, mode: "draft".into() };
        assert_eq!(variant_phase(&variant_with("sent_to_inbox", Some(slot_info("sent_to_inbox", true)), Some(sending))).0, "publishing");
        assert_eq!(parse_variants(&json!({"variants": [{"id": 1, "template_id": 1, "publish": {"status": "failed"}}]}))[0].publish.as_ref().map(|p| p.mode.as_str()), Some("direct"), "an older daemon sends no mode: it was a direct post");
        // The video is still there to publish for real, or to send again.
        assert_eq!(publish_blocker(&v[0], true, true), None);
        assert_eq!(draft_blocker(&v[0], true), None);
        assert!(draft_blocker(&v[0], false).unwrap().contains("pusherd"));
    }

    #[test]
    fn the_draft_button_has_its_own_blockers() {
        let ready = variant_with("ready", Some(slot_info("ready", true)), None);
        assert_eq!(draft_blocker(&ready, true), None, "no privacy choice is needed for a draft");
        assert!(draft_blocker(&variant_with("scheduled", Some(slot_info("planned", false)), None), true).unwrap().contains("not rendered"));
        assert!(draft_blocker(&variant_with("ready", Some(slot_info("ready", false)), None), true).unwrap().contains("not rendered"));
        let busy = variant_with("ready", Some(slot_info("ready", true)), Some(PublishInfo { status: "processing".into(), error: None, retry: false, mode: "draft".into() }));
        assert!(draft_blocker(&busy, true).unwrap().contains("in progress"));
    }

    #[test]
    fn an_account_with_only_the_upload_permission_can_send_drafts_but_not_publish() {
        let tiktok = |can_publish: bool, draft: Value| parse_accounts(&json!({"accounts": [{"id": 4, "handle": "@a", "network": "tiktok", "auth_state": "linked",
            "readiness": {"label": "TikTok", "linked": true, "can_link": true, "can_publish": can_publish, "missing": [{"code": "publish_permission", "message": "Link it again."}], "draft": draft}}]})).remove(0);
        let upload_only = tiktok(false, json!({"can_publish": true, "missing": []}));
        assert!(publish_gate(&upload_only).is_some(), "it still cannot publish directly");
        assert!(can_send_draft(&upload_only), "but drafts only need video.upload");
        assert!(!can_send_draft(&tiktok(false, json!({"can_publish": false, "missing": [{"code": "upload_permission", "message": "x"}]}))));
        assert!(!can_send_draft(&tiktok(false, Value::Null)), "an older daemon without readiness.draft offers nothing new");
        assert!(can_send_draft(&tiktok(true, json!({"can_publish": true, "missing": []}))));
        let youtube = parse_accounts(&json!({"accounts": [{"id": 5, "handle": "@y", "network": "youtube", "auth_state": "linked", "readiness": {"can_publish": false, "draft": {"can_publish": true}}}]})).remove(0);
        assert!(!can_send_draft(&youtube), "drafts exist only for TikTok");
    }

    #[test]
    fn the_publish_button_always_says_what_is_missing_and_never_allows_a_double_post() {
        let ready = variant_with("ready", Some(slot_info("ready", true)), None);
        assert_eq!(publish_blocker(&ready, true, true), None);
        assert!(publish_blocker(&ready, true, false).unwrap().contains("pusherd"));
        assert!(publish_blocker(&ready, false, true).unwrap().contains("who can see"), "the privacy choice is never assumed");
        assert!(publish_blocker(&variant_with("scheduled", Some(slot_info("planned", false)), None), true, true).unwrap().contains("not rendered"));
        assert!(publish_blocker(&variant_with("ready", Some(slot_info("ready", false)), None), true, true).unwrap().contains("not rendered"), "a missing file blocks it");
        for status in ["preparing", "uploading", "processing"] {
            let busy = variant_with("ready", Some(slot_info("ready", true)), Some(PublishInfo { status: status.into(), error: None, retry: false, mode: "direct".into() }));
            assert!(publish_blocker(&busy, true, true).unwrap().contains("in progress"), "{status}");
        }
        let failed = variant_with("ready", Some(slot_info("ready", true)), Some(PublishInfo { status: "failed".into(), error: Some("x".into()), retry: true, mode: "direct".into() }));
        assert_eq!(publish_blocker(&failed, true, true), None, "a failed attempt can be retried");
        assert_eq!([privacy_label("SELF_ONLY"), privacy_label("PUBLIC_TO_EVERYONE"), privacy_label("FOLLOWER_OF_CREATOR"), privacy_label("MUTUAL_FOLLOW_FRIENDS")], ["Only me", "Everyone", "Followers", "Friends (mutual follows)"]);
    }

    #[test]
    fn instants_read_back_in_local_time_and_creator_limits_parse() {
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(-3));
        assert_eq!(fmt_local(1_797_802_200, &tz), "2026-12-20 18:30");
        let (at, _) = parse_local_datetime("2026-12-20", "18:30", &tz).unwrap();
        assert_eq!(fmt_local(at, &tz), "2026-12-20 18:30", "what the owner typed is what they read back");
        let c = parse_creator(4, &json!({"username": "cuenta", "privacy_options": ["SELF_ONLY", "MUTUAL_FOLLOW_FRIENDS"], "comment_disabled": true, "max_duration_sec": 300}));
        assert_eq!((c.account_id, c.options.len(), c.comment_disabled, c.duet_disabled, c.max_duration_sec), (4, 2, true, false, 300));
        assert!(parse_creator(1, &json!({})).options.is_empty(), "no options means nothing can be chosen");
    }
}

#[test]
fn platform_filter_and_numbers_use_daemon_fields() {
    let rows = parse_accounts(&serde_json::json!({"accounts":[
        {"id":1,"handle":"@tiktok","network":"youtube","metrics_scope":true},
        {"id":2,"network":"instagram","auth_state":"linked"},{"id":3,"network":"tiktok"}]}));
    assert!(rows[0].metrics_scope && rows[0].matches_filter("YouTube", false));
    assert!(!rows[0].matches_filter("TikTok", false));
    assert!(rows[1].matches_filter("Instagram", true));
    assert!(!rows[2].matches_filter("All", true));
    let variants = parse_variants(&serde_json::json!({"variants":[{"id":2,"template_id":3,"metrics":{"views":0}}]}));
    assert_eq!(variants[0].metrics["views"], 0);
    let slots = crate::overview_model::parse_overview(&serde_json::json!({"slots":[{"id":2,"at":3,"metrics":{"views":42}}]}));
    assert_eq!(slots[0].metrics["views"], 42);
}

#[cfg(test)]
mod next_step_tests {
    use super::*;
    use serde_json::json;

    fn step(status: &str, analysed: bool, variants: &[(&str, i64)]) -> (usize, String) {
        let analysis = if analysed { json!({}) } else { Value::Null };
        let t = parse_templates(&json!({"templates":[{"id":1,"status":status,"analysis":analysis}]}));
        let list: Vec<_> = variants.iter().enumerate()
            .map(|(i, (s, template))| json!({"id":i,"template_id":template,"status":s})).collect();
        next_step(&t[0], &parse_variants(&json!({"variants":list})))
    }

    #[test]
    fn a_template_points_at_the_work_that_is_waiting() {
        assert_eq!(step("draft", false, &[]), (0, "Analyse the brief".into()));
        assert_eq!(step("analyzing", false, &[]).0, 1);
        assert_eq!(step("failed", false, &[]), (1, "Analysis failed, try again".into()));
        assert_eq!(step("analyzed", true, &[]), (2, "Write drafts".into()));
        assert_eq!(step("analyzed", true, &[("draft", 1), ("approved", 1)]), (2, "Review 1 draft".into()));
        assert_eq!(step("analyzed", true, &[("approved", 1), ("approved", 1)]), (3, "Schedule 2 approved drafts".into()));
        assert_eq!(step("analyzed", true, &[("published", 1)]), (3, "Follow 1 release".into()));
        // Discarded drafts and other templates' drafts are not work for this one.
        assert_eq!(step("analyzed", true, &[("discarded", 1), ("draft", 2)]), (2, "Write drafts".into()));
    }
}
