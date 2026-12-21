//! Instagram API with Instagram Login: OAuth (the owner pastes the redirected
//! address back, because Meta only accepts a registered HTTPS redirect), the
//! long-lived token, the professional account's profile, publishing a Reel
//! from a public `video_url`, and its insights. Pure functions: no
//! network, no files.
//!
//! Verified only against local stand-in servers until the owner creates a
//! Meta app (see docs/daemon-protocol.md).

use crate::oauth::{SocialError, count, query_pairs, with_query};
use crate::tiktok::Profile;
use serde_json::Value;

const NET: &str = "Instagram";

pub const AUTH_URL: &str = "https://www.instagram.com/oauth/authorize";
pub const TOKEN_URL: &str = "https://api.instagram.com/oauth/access_token";
pub const EXCHANGE_URL: &str = "https://graph.instagram.com/access_token";
pub const REFRESH_URL: &str = "https://graph.instagram.com/refresh_access_token";
/// The Graph API version Pusher calls. Meta retires versions about two years
/// after release; change it here when it does.
pub const GRAPH_VERSION: &str = "v23.0";
pub const GRAPH_URL: &str = "https://graph.instagram.com/v23.0";

pub const BASIC: &str = "instagram_business_basic";
pub const PUBLISH: &str = "instagram_business_content_publish";
pub const INSIGHTS: &str = "instagram_business_manage_insights";
pub const SCOPES: [&str; 3] = [BASIC, PUBLISH, INSIGHTS];

pub const MAX_CAPTION_CHARS: usize = 2200;
/// The refresh of a long-lived token is attempted when it has this long left.
pub const RENEW_BEFORE_SECS: i64 = 7 * 86_400;

pub fn authorize_url(base: &str, app_id: &str, redirect_uri: &str, state: &str) -> String {
    with_query(base, &[("client_id", app_id), ("redirect_uri", redirect_uri), ("response_type", "code"), ("scope", &SCOPES.join(",")), ("state", state), ("force_reauth", "true")])
}

/// What Instagram appended to the redirect address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirect {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// Read the address the browser landed on after the owner approved (or not).
/// It must be the redirect registered for the app. Instagram appends `#_` to
/// the code; it is not part of it.
pub fn parse_redirect(pasted: &str, expected: &str) -> Result<Redirect, String> {
    let pasted = pasted.trim();
    let (before, rest) = pasted.split_once('?').ok_or("That address has no authorization in it. Copy the full address from the browser after you approve, the one that starts with your redirect address and has ?code=… in it.")?;
    if before.trim_end_matches('/') != expected.trim().trim_end_matches('/') {
        return Err(format!("That is not the redirect address Pusher asked Instagram to use ({expected}). Copy the address the browser ended on."));
    }
    let query = rest.split('#').next().unwrap_or("");
    let pairs = query_pairs(query).ok_or("The address is malformed.")?;
    let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let error = get("error").map(|e| get("error_description").filter(|d| !d.is_empty()).unwrap_or(e));
    Ok(Redirect { code: get("code").map(|c| c.trim_end_matches("#_").to_owned()).filter(|c| !c.is_empty()), state: get("state"), error })
}

/// Meta answers errors in three shapes: `{"error": {...}}` (Graph),
/// `{"error_type", "error_message"}` (the code exchange) and a bare message.
fn api_error(v: &Value) -> Option<SocialError> {
    if let Some(e) = v.get("error").filter(|e| e.is_object()) {
        let code = e.get("code").and_then(Value::as_i64).unwrap_or(0);
        let msg = e.get("error_user_msg").and_then(Value::as_str).or_else(|| e.get("message").and_then(Value::as_str)).unwrap_or("");
        let relink = code == 190 || e.get("type").and_then(Value::as_str) == Some("OAuthException") && matches!(e.get("error_subcode").and_then(Value::as_i64), Some(458 | 459 | 460 | 463 | 464 | 467));
        return Some(SocialError::new(NET, &code.to_string(), msg, relink));
    }
    if let Some(msg) = v.get("error_message").and_then(Value::as_str) {
        return Some(SocialError::new(NET, v.get("error_type").and_then(Value::as_str).unwrap_or("error"), msg, false));
    }
    None
}

fn parse(body: &str) -> Result<Value, SocialError> {
    let v: Value = serde_json::from_str(body).map_err(|e| SocialError::malformed(NET, &e.to_string()))?;
    match api_error(&v) {
        Some(e) => Err(e),
        None => Ok(v),
    }
}

/// The code exchange: a short-lived token, the account's id and what was granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortToken {
    pub access_token: String,
    pub user_id: String,
    pub permissions: Vec<String>,
}

fn id_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn parse_short_token(body: &str) -> Result<ShortToken, SocialError> {
    let v = parse(body)?;
    let t = v.get("data").and_then(|d| d.get(0)).unwrap_or(&v);
    let permissions = match t.get("permissions") {
        Some(Value::String(s)) => s.split([',', ' ']).filter(|p| !p.is_empty()).map(str::to_owned).collect(),
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    Ok(ShortToken {
        access_token: t.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| SocialError::malformed(NET, "no access_token"))?.to_owned(),
        user_id: id_text(t.get("user_id")).ok_or_else(|| SocialError::malformed(NET, "no user_id"))?,
        permissions,
    })
}

/// The long-lived token (exchange or refresh): `{"access_token", "expires_in"}`.
pub fn parse_long_token(body: &str) -> Result<(String, i64), SocialError> {
    let v = parse(body)?;
    Ok((
        v.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| SocialError::malformed(NET, "no access_token"))?.to_owned(),
        v.get("expires_in").and_then(Value::as_i64).filter(|n| *n > 0).ok_or_else(|| SocialError::malformed(NET, "no expires_in"))?,
    ))
}

pub fn profile_fields() -> &'static str {
    "user_id,username,name,account_type,profile_picture_url,followers_count,follows_count,media_count"
}

#[derive(Debug, Clone, PartialEq)]
pub struct IgProfile {
    pub profile: Profile,
    /// `BUSINESS`, `MEDIA_CREATOR`, or what Instagram says for a personal account.
    pub account_type: String,
}

impl IgProfile {
    /// Only professional accounts can publish through the API.
    pub fn professional(&self) -> bool {
        professional(&self.account_type)
    }
}

pub fn professional(account_type: &str) -> bool {
    matches!(account_type.to_ascii_uppercase().as_str(), "BUSINESS" | "MEDIA_CREATOR" | "CREATOR")
}

pub fn parse_profile(body: &str, fallback_id: &str) -> Result<IgProfile, SocialError> {
    let v = parse(body)?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let username = s("username");
    Ok(IgProfile {
        profile: Profile {
            open_id: id_text(v.get("user_id")).unwrap_or_else(|| fallback_id.to_owned()),
            display_name: if s("name").is_empty() { username.clone() } else { s("name") },
            avatar_url: s("profile_picture_url"),
            username: (!username.is_empty()).then_some(username),
            followers: count(v.get("followers_count")),
            following: count(v.get("follows_count")),
            likes: None,
            videos: count(v.get("media_count")),
        },
        account_type: s("account_type"),
    })
}

/// A Reel container made from a `video_url`: its id (Instagram then fetches the video itself).
pub fn parse_container_id(body: &str) -> Result<String, SocialError> {
    id_text(parse(body)?.get("id")).ok_or_else(|| SocialError::malformed(NET, "no container id"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerState {
    InProgress,
    Finished,
    Published,
    /// Instagram's processing failed or the container expired: the text says why.
    Failed(String, bool),
}

/// `?fields=status_code,status` on a container.
pub fn parse_container_state(body: &str) -> Result<ContainerState, SocialError> {
    let v = parse(body)?;
    let detail = v.get("status").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    Ok(match v.get("status_code").and_then(Value::as_str).unwrap_or("") {
        "FINISHED" => ContainerState::Finished,
        "PUBLISHED" => ContainerState::Published,
        "IN_PROGRESS" | "" => ContainerState::InProgress,
        "EXPIRED" => ContainerState::Failed("Instagram dropped the video before it was published (containers expire after 24 hours). Publish it again.".into(), true),
        _ => ContainerState::Failed(if detail.is_empty() { "Instagram could not process the video.".into() } else { format!("Instagram could not process the video: {detail}") }, false),
    })
}

pub fn parse_published(body: &str) -> Result<String, SocialError> {
    id_text(parse(body)?.get("id")).ok_or_else(|| SocialError::malformed(NET, "no media id"))
}

/// What the owner can do about a refused call.
pub fn explain_error(e: &SocialError) -> String {
    match e.code.as_str() {
        "190" => "Instagram no longer accepts this account's access. Link it again.".into(),
        "10" | "200" | "3" => "This account was linked without the permission this needs, or it is not a professional account. Make it a Business or Creator account and link it again, allowing every permission.".into(),
        "4" | "17" | "32" | "613" => "Instagram is limiting requests for this app. Wait a while and try again.".into(),
        "9" => "Instagram's limit of 100 API-published posts per 24 hours was reached. Try again later.".into(),
        _ => e.to_string(),
    }
}

pub const INSIGHT_METRICS: &str = "views,likes,comments,shares";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaStats {
    pub views: i64,
    pub likes: i64,
    pub comments: i64,
    pub shares: i64,
}

/// `{media}/insights`: `data[].values[0].value`, or `total_value.value` in the newer shape.
pub fn parse_insights(body: &str) -> Result<MediaStats, SocialError> {
    let v = parse(body)?;
    let data = v.get("data").and_then(Value::as_array).ok_or_else(|| SocialError::malformed(NET, "no data"))?;
    let get = |name: &str| {
        data.iter().find(|m| m.get("name").and_then(Value::as_str) == Some(name)).and_then(|m| count(m.pointer("/values/0/value").or_else(|| m.pointer("/total_value/value")))).unwrap_or(0)
    };
    Ok(MediaStats { views: get("views"), likes: get("likes"), comments: get("comments"), shares: get("shares") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_authorize_url_asks_for_the_three_scopes() {
        let u = authorize_url(AUTH_URL, "123", "https://example.com/cb", "st");
        for part in ["client_id=123", "response_type=code", "state=st", "redirect_uri=https%3A%2F%2Fexample.com%2Fcb", "instagram_business_basic%2Cinstagram_business_content_publish%2Cinstagram_business_manage_insights"] {
            assert!(u.contains(part), "{part} in {u}");
        }
    }

    #[test]
    fn the_pasted_address_must_be_the_registered_redirect_and_yields_code_and_state() {
        let r = parse_redirect(" https://example.com/cb?code=AQD123#_ ", "https://example.com/cb").unwrap();
        assert_eq!((r.code.as_deref(), r.state, r.error), (Some("AQD123"), None, None));
        let r = parse_redirect("https://example.com/cb/?code=C&state=S%20T#_", "https://example.com/cb").unwrap();
        assert_eq!((r.code.as_deref(), r.state.as_deref()), (Some("C"), Some("S T")));
        let denied = parse_redirect("https://example.com/cb?error=access_denied&error_reason=user_denied&error_description=The+user+denied", "https://example.com/cb").unwrap();
        assert_eq!((denied.code, denied.error.as_deref()), (None, Some("The user denied")));
        assert!(parse_redirect("https://example.com/cb", "https://example.com/cb").unwrap_err().contains("no authorization"));
        assert!(parse_redirect("https://evil.example/cb?code=C", "https://example.com/cb").unwrap_err().contains("not the redirect address"));
        assert!(parse_redirect("https://example.com/cb?code=%zz", "https://example.com/cb").is_err());
    }

    #[test]
    fn tokens_come_in_either_shape_and_errors_in_all_three() {
        let nested = parse_short_token(&json!({"data": [{"access_token": "IGQ1", "user_id": 1784, "permissions": "instagram_business_basic,instagram_business_content_publish"}]}).to_string()).unwrap();
        assert_eq!((nested.access_token.as_str(), nested.user_id.as_str(), nested.permissions.len()), ("IGQ1", "1784", 2));
        let flat = parse_short_token(&json!({"access_token": "IGQ2", "user_id": "99", "permissions": ["a", "b", "c"]}).to_string()).unwrap();
        assert_eq!((flat.user_id.as_str(), flat.permissions), ("99", vec!["a".to_owned(), "b".into(), "c".into()]));
        assert_eq!(parse_long_token(&json!({"access_token": "L", "token_type": "bearer", "expires_in": 5183944}).to_string()).unwrap(), ("L".to_owned(), 5_183_944));
        let bad = parse_short_token(&json!({"error_type": "OAuthException", "code": 400, "error_message": "Invalid authorization code"}).to_string()).unwrap_err();
        assert!(bad.to_string().contains("Invalid authorization code") && !bad.relink);
        let expired = parse_long_token(&json!({"error": {"message": "Error validating access token: Session has expired", "type": "OAuthException", "code": 190}}).to_string()).unwrap_err();
        assert!(expired.relink && explain_error(&expired).contains("Link it again"));
        assert!(parse_long_token("{}").is_err() && parse_short_token("<html>").is_err());
    }

    #[test]
    fn the_profile_says_whether_the_account_can_publish() {
        let body = json!({"user_id": "1784", "username": "mi.cuenta", "name": "", "account_type": "BUSINESS", "profile_picture_url": "https://ig/a.jpg", "followers_count": 321, "follows_count": 12, "media_count": 40}).to_string();
        let p = parse_profile(&body, "fallback").unwrap();
        assert_eq!((p.profile.open_id.as_str(), p.profile.display_name.as_str(), p.profile.followers, p.profile.following, p.profile.videos, p.professional()), ("1784", "mi.cuenta", Some(321), Some(12), Some(40), true));
        let personal = parse_profile(&json!({"username": "x", "account_type": "PERSONAL"}).to_string(), "fb").unwrap();
        assert_eq!((personal.profile.open_id.as_str(), personal.professional(), personal.profile.followers), ("fb", false, None));
        assert!(professional("MEDIA_CREATOR") && !professional(""));
    }

    #[test]
    fn containers_states_and_media_ids_are_parsed() {
        assert_eq!(parse_container_id(&json!({"id": "17995"}).to_string()).unwrap(), "17995");
        assert!(parse_container_id("{}").is_err());
        let st = |c: &str, s: &str| parse_container_state(&json!({"status_code": c, "status": s}).to_string()).unwrap();
        assert_eq!(st("FINISHED", ""), ContainerState::Finished);
        assert_eq!(st("IN_PROGRESS", ""), ContainerState::InProgress);
        assert_eq!(st("PUBLISHED", ""), ContainerState::Published);
        assert!(matches!(st("ERROR", "Error: Media upload has failed with error code 2207026"), ContainerState::Failed(m, false) if m.contains("2207026")));
        assert!(matches!(st("EXPIRED", ""), ContainerState::Failed(m, true) if m.contains("24 hours")));
        assert_eq!(parse_published(&json!({"id": "18001"}).to_string()).unwrap(), "18001");
    }

    #[test]
    fn insights_are_read_in_both_shapes_and_a_missing_metric_is_zero() {
        let old = json!({"data": [{"name": "views", "values": [{"value": 120}]}, {"name": "likes", "values": [{"value": 9}]}, {"name": "comments", "values": [{"value": 2}]}]}).to_string();
        assert_eq!(parse_insights(&old).unwrap(), MediaStats { views: 120, likes: 9, comments: 2, shares: 0 });
        let new = json!({"data": [{"name": "shares", "total_value": {"value": 4}}]}).to_string();
        assert_eq!(parse_insights(&new).unwrap().shares, 4);
        assert!(parse_insights("{}").is_err());
        assert!(parse_insights(&json!({"error": {"message": "m", "type": "OAuthException", "code": 100}}).to_string()).is_err());
    }
}
