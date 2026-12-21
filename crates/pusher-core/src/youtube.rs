//! YouTube Data API v3: Google OAuth for installed apps (loopback + PKCE),
//! the channel profile, resumable upload of a video, its processing status and
//! its statistics. Pure functions: no network, no files.
//!
//! Verified only against local stand-in servers until the owner creates a
//! Google Cloud OAuth client (see docs/daemon-protocol.md).

use crate::oauth::{SocialError, count, with_query};
use crate::tiktok::Profile;
use serde_json::{Value, json};

const NET: &str = "YouTube";

pub const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
pub const CHANNELS_URL: &str = "https://www.googleapis.com/youtube/v3/channels";
pub const VIDEOS_URL: &str = "https://www.googleapis.com/youtube/v3/videos";
pub const UPLOAD_URL: &str = "https://www.googleapis.com/upload/youtube/v3/videos";

pub const SCOPE_UPLOAD: &str = "https://www.googleapis.com/auth/youtube.upload";
pub const SCOPE_READONLY: &str = "https://www.googleapis.com/auth/youtube.readonly";
/// The short names Pusher stores and shows.
pub const UPLOAD: &str = "youtube.upload";
pub const READONLY: &str = "youtube.readonly";

pub const MAX_TITLE_CHARS: usize = 100;
pub const MAX_VIDEO_IDS: usize = 50;

/// The page the owner is sent to. `access_type=offline` + `prompt=consent` make
/// Google return a refresh token every time.
pub fn authorize_url(base: &str, client_id: &str, redirect_uri: &str, state: &str, challenge: &str) -> String {
    let scope = format!("{SCOPE_UPLOAD} {SCOPE_READONLY}");
    with_query(base, &[
        ("client_id", client_id), ("redirect_uri", redirect_uri), ("response_type", "code"), ("scope", &scope), ("state", state),
        ("code_challenge", challenge), ("code_challenge_method", "S256"), ("access_type", "offline"), ("prompt", "consent"),
    ])
}

/// The granted scopes (Google sends full URLs, space separated) as short names.
pub fn short_scopes(granted: &str) -> String {
    let has = |full: &str| granted.split([' ', ',']).any(|s| s == full);
    [(SCOPE_UPLOAD, UPLOAD), (SCOPE_READONLY, READONLY)].iter().filter(|(full, _)| has(full)).map(|(_, short)| *short).collect::<Vec<_>>().join(",")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    /// Only the code exchange returns one (a refresh keeps the old).
    pub refresh_token: Option<String>,
    pub expires_in: i64,
    /// Short names, see `short_scopes`.
    pub scope: String,
}

/// An OAuth error body: `{"error": "invalid_grant", "error_description": ".."}`
/// or an API error `{"error": {"code": 403, "message": "..", "errors": [{"reason": ".."}]}}`.
fn api_error(v: &Value) -> Option<SocialError> {
    match v.get("error")? {
        Value::String(code) if !code.is_empty() => {
            let relink = code == "invalid_grant";
            Some(SocialError::new(NET, code, v.get("error_description").and_then(Value::as_str).unwrap_or(""), relink))
        }
        Value::Object(o) => {
            let reason = o.get("errors").and_then(|e| e.get(0)).and_then(|e| e.get("reason")).and_then(Value::as_str).or_else(|| o.get("status").and_then(Value::as_str)).unwrap_or("error");
            let http = o.get("code").and_then(Value::as_i64).unwrap_or(0);
            let relink = http == 401 || reason == "authError" || reason == "UNAUTHENTICATED";
            Some(SocialError::new(NET, reason, o.get("message").and_then(Value::as_str).unwrap_or(""), relink))
        }
        _ => None,
    }
}

fn parse(body: &str) -> Result<Value, SocialError> {
    let v: Value = serde_json::from_str(body).map_err(|e| SocialError::malformed(NET, &e.to_string()))?;
    match api_error(&v) {
        Some(e) => Err(e),
        None => Ok(v),
    }
}

/// The answer of the token endpoint (code exchange or refresh).
pub fn parse_tokens(body: &str) -> Result<Tokens, SocialError> {
    let v = parse(body)?;
    let access = v.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| SocialError::malformed(NET, "no access_token"))?;
    Ok(Tokens {
        access_token: access.to_owned(),
        refresh_token: v.get("refresh_token").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned),
        expires_in: v.get("expires_in").and_then(Value::as_i64).filter(|n| *n > 0).ok_or_else(|| SocialError::malformed(NET, "no expires_in"))?,
        scope: short_scopes(v.get("scope").and_then(Value::as_str).unwrap_or("")),
    })
}

/// `channels?part=snippet,statistics&mine=true`. A Google account without a
/// channel answers with no items, which is an error the owner can fix.
pub fn parse_channel(body: &str) -> Result<Profile, SocialError> {
    let v = parse(body)?;
    let item = v.get("items").and_then(|i| i.get(0)).ok_or_else(|| SocialError::new(NET, "no_channel", "this Google account has no YouTube channel; create one at youtube.com and link again", false))?;
    let s = |p: &str| item.pointer(p).and_then(Value::as_str).unwrap_or("").to_owned();
    let stats = item.get("statistics");
    let hidden = stats.and_then(|s| s.get("hiddenSubscriberCount")).and_then(Value::as_bool).unwrap_or(false);
    Ok(Profile {
        open_id: item.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| SocialError::malformed(NET, "no channel id"))?.to_owned(),
        display_name: s("/snippet/title"),
        avatar_url: s("/snippet/thumbnails/default/url"),
        username: item.pointer("/snippet/customUrl").and_then(Value::as_str).map(str::to_owned),
        followers: if hidden { None } else { count(stats.and_then(|s| s.get("subscriberCount"))) },
        following: None,
        likes: None,
        videos: count(stats.and_then(|s| s.get("videoCount"))),
    })
}

/// YouTube privacy for the owner's choice: public only when they chose public.
/// (Videos from an API project Google has not audited are locked private anyway.)
pub fn privacy_status(privacy_level: &str) -> &'static str {
    if privacy_level == "PUBLIC_TO_EVERYONE" { "public" } else { "private" }
}

/// Trim to YouTube's title limit on a character boundary.
pub fn clean_title(title: &str) -> String {
    let t: String = title.chars().filter(|c| !c.is_control() && *c != '<' && *c != '>').collect();
    t.trim().chars().take(MAX_TITLE_CHARS).collect()
}

/// The metadata sent when the resumable upload session is opened.
pub fn upload_metadata(title: &str, description: &str, privacy_level: &str, ai_label: bool) -> String {
    json!({
        "snippet": {"title": clean_title(title), "description": description, "categoryId": "22"},
        "status": {"privacyStatus": privacy_status(privacy_level), "selfDeclaredMadeForKids": false, "containsSyntheticMedia": ai_label},
    })
    .to_string()
}

/// A finished upload answers with the video resource.
pub fn parse_uploaded(body: &str) -> Result<String, SocialError> {
    let v = parse(body)?;
    v.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| SocialError::malformed(NET, "no video id"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoState {
    Processing,
    Processed,
    Failed(String),
    /// The video is not in the list: deleted, or not visible to this channel.
    Gone,
}

/// `videos?part=status,processingDetails&id=..`.
pub fn parse_video_state(body: &str) -> Result<VideoState, SocialError> {
    let v = parse(body)?;
    let Some(item) = v.get("items").and_then(|i| i.get(0)) else { return Ok(VideoState::Gone) };
    let text = |p: &str| item.pointer(p).and_then(Value::as_str).unwrap_or("");
    Ok(match text("/status/uploadStatus") {
        "processed" => VideoState::Processed,
        "failed" => VideoState::Failed(explain_failure(text("/status/failureReason"))),
        "rejected" => VideoState::Failed(explain_rejection(text("/status/rejectionReason"))),
        "deleted" => VideoState::Gone,
        _ if text("/processingDetails/processingStatus") == "failed" => VideoState::Failed("YouTube could not process the video.".into()),
        _ => VideoState::Processing,
    })
}

fn explain_failure(reason: &str) -> String {
    match reason {
        "codec" => "YouTube could not read the video's codec.",
        "conversion" => "YouTube could not convert the video.",
        "emptyFile" => "YouTube received an empty file.",
        "invalidFile" => "YouTube says the file is not a valid video.",
        "tooSmall" => "The video file is too small for YouTube.",
        "uploadAborted" => "The upload was aborted.",
        "" => "YouTube failed to process the video.",
        other => return format!("YouTube failed to process the video ({other})."),
    }
    .to_owned()
}

fn explain_rejection(reason: &str) -> String {
    match reason {
        "copyright" => "YouTube rejected the video for a copyright claim.",
        "duplicate" => "YouTube rejected the video: this channel already uploaded it.",
        "inappropriate" => "YouTube rejected the video as inappropriate.",
        "length" => "YouTube rejected the video: it is too long.",
        "termsOfUse" => "YouTube rejected the video for a terms of use violation.",
        "trademark" => "YouTube rejected the video for a trademark claim.",
        "uploaderAccountClosed" | "uploaderAccountSuspended" => "The YouTube account cannot upload videos.",
        "" => "YouTube rejected the video.",
        other => return format!("YouTube rejected the video ({other})."),
    }
    .to_owned()
}

/// What the owner can do about a refused call.
pub fn explain_error(e: &SocialError) -> String {
    match e.code.as_str() {
        "quotaExceeded" | "dailyLimitExceeded" => "The Google Cloud project used up its YouTube Data API quota for today (an upload costs 1,600 of the default 10,000 units). It resets at midnight Pacific time; you can request more in Google Cloud.".into(),
        "uploadLimitExceeded" => "This YouTube channel reached its upload limit for now. Try again later.".into(),
        "youtubeSignupRequired" | "no_channel" => "This Google account has no YouTube channel. Create one at youtube.com and link again.".into(),
        "forbidden" | "insufficientPermissions" | "ACCESS_TOKEN_SCOPE_INSUFFICIENT" => "This account was linked without permission for this. Unlink it and link it again, allowing every permission Google asks for.".into(),
        "authError" | "UNAUTHENTICATED" => "YouTube no longer accepts this account's access. Link it again.".into(),
        "invalid_grant" => "Google no longer accepts this account's authorization. If the Google Cloud app is still in “Testing”, Google ends authorizations after 7 days. Link it again.".into(),
        _ => e.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoStats {
    pub id: String,
    pub views: i64,
    pub likes: i64,
    pub comments: i64,
}

/// `videos?part=statistics&id=a,b`. A hidden like count counts as zero.
pub fn parse_video_stats(body: &str) -> Result<Vec<VideoStats>, SocialError> {
    let v = parse(body)?;
    let items = v.get("items").and_then(Value::as_array).ok_or_else(|| SocialError::malformed(NET, "no items"))?;
    Ok(items
        .iter()
        .filter_map(|i| {
            let st = i.get("statistics")?;
            Some(VideoStats { id: i.get("id")?.as_str()?.to_owned(), views: count(st.get("viewCount")).unwrap_or(0), likes: count(st.get("likeCount")).unwrap_or(0), comments: count(st.get("commentCount")).unwrap_or(0) })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_authorize_url_asks_for_offline_access_pkce_and_both_scopes() {
        let u = authorize_url(AUTH_URL, "cid.apps", "http://127.0.0.1:5/callback/", "st", "chal");
        for part in ["client_id=cid.apps", "response_type=code", "code_challenge=chal", "code_challenge_method=S256", "access_type=offline", "prompt=consent", "state=st",
            "redirect_uri=http%3A%2F%2F127.0.0.1%3A5%2Fcallback%2F", "youtube.upload%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube.readonly"] {
            assert!(u.contains(part), "{part} in {u}");
        }
    }

    #[test]
    fn tokens_scopes_and_errors_are_read_from_googles_answers() {
        let t = parse_tokens(&json!({"access_token": "ya29.a", "expires_in": 3599, "refresh_token": "1//r", "scope": format!("{SCOPE_UPLOAD} {SCOPE_READONLY} openid"), "token_type": "Bearer"}).to_string()).unwrap();
        assert_eq!((t.access_token.as_str(), t.refresh_token.as_deref(), t.expires_in, t.scope.as_str()), ("ya29.a", Some("1//r"), 3599, "youtube.upload,youtube.readonly"));
        let refreshed = parse_tokens(&json!({"access_token": "ya29.b", "expires_in": 3599, "scope": SCOPE_UPLOAD}).to_string()).unwrap();
        assert_eq!((refreshed.refresh_token, refreshed.scope.as_str()), (None, "youtube.upload"));
        let gone = parse_tokens(&json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."}).to_string()).unwrap_err();
        assert!(gone.relink && explain_error(&gone).contains("7 days"));
        assert!(parse_tokens("{}").is_err() && parse_tokens("nope").is_err());
        assert!(!parse_tokens(&json!({"error": "invalid_client"}).to_string()).unwrap_err().relink);
    }

    #[test]
    fn the_channel_is_the_profile_and_a_missing_channel_is_explained() {
        let body = json!({"items": [{"id": "UC123", "snippet": {"title": "Mi canal", "customUrl": "@mi", "thumbnails": {"default": {"url": "https://yt/a.jpg"}}}, "statistics": {"subscriberCount": "1500", "videoCount": "12", "viewCount": "99"}}]}).to_string();
        let p = parse_channel(&body).unwrap();
        assert_eq!((p.open_id.as_str(), p.display_name.as_str(), p.avatar_url.as_str(), p.followers, p.videos, p.following), ("UC123", "Mi canal", "https://yt/a.jpg", Some(1500), Some(12), None));
        let hidden = json!({"items": [{"id": "UC1", "statistics": {"hiddenSubscriberCount": true, "subscriberCount": "0", "videoCount": "1"}}]}).to_string();
        assert_eq!(parse_channel(&hidden).unwrap().followers, None, "a hidden count is unknown, not zero");
        let none = parse_channel(&json!({"items": []}).to_string()).unwrap_err();
        assert_eq!(none.code, "no_channel");
        assert!(explain_error(&none).contains("no YouTube channel"));
    }

    #[test]
    fn only_a_public_choice_is_public_titles_are_cut_and_metadata_declares_audience_and_ai() {
        assert_eq!([privacy_status("PUBLIC_TO_EVERYONE"), privacy_status("SELF_ONLY"), privacy_status("MUTUAL_FOLLOW_FRIENDS"), privacy_status("?")], ["public", "private", "private", "private"]);
        assert_eq!(clean_title(&"é".repeat(150)).chars().count(), 100);
        assert_eq!(clean_title("  a<b>\nc "), "abc");
        let m: Value = serde_json::from_str(&upload_metadata("Night cut", "desc #x", "SELF_ONLY", true)).unwrap();
        assert_eq!((m["snippet"]["title"].as_str(), m["snippet"]["description"].as_str(), m["status"]["privacyStatus"].as_str(), m["status"]["selfDeclaredMadeForKids"].as_bool(), m["status"]["containsSyntheticMedia"].as_bool()),
            (Some("Night cut"), Some("desc #x"), Some("private"), Some(false), Some(true)));
    }

    #[test]
    fn upload_results_video_states_and_stats_are_parsed() {
        assert_eq!(parse_uploaded(&json!({"id": "abc123", "kind": "youtube#video"}).to_string()).unwrap(), "abc123");
        assert!(parse_uploaded("{}").is_err());
        let state = |s: &str, extra: Value| parse_video_state(&json!({"items": [{"status": {"uploadStatus": s}, "processingDetails": extra}]}).to_string()).unwrap();
        assert_eq!(state("processed", json!({})), VideoState::Processed);
        assert_eq!(state("uploaded", json!({"processingStatus": "processing"})), VideoState::Processing);
        assert_eq!(state("uploaded", json!({"processingStatus": "failed"})), VideoState::Failed("YouTube could not process the video.".into()));
        assert_eq!(state("deleted", json!({})), VideoState::Gone);
        assert!(matches!(parse_video_state(&json!({"items": [{"status": {"uploadStatus": "rejected", "rejectionReason": "duplicate"}}]}).to_string()).unwrap(), VideoState::Failed(m) if m.contains("already uploaded")));
        assert!(matches!(parse_video_state(&json!({"items": [{"status": {"uploadStatus": "failed", "failureReason": "codec"}}]}).to_string()).unwrap(), VideoState::Failed(m) if m.contains("codec")));
        assert_eq!(parse_video_state(&json!({"items": []}).to_string()).unwrap(), VideoState::Gone);
        let stats = parse_video_stats(&json!({"items": [{"id": "a", "statistics": {"viewCount": "10", "likeCount": "3", "commentCount": "1"}}, {"id": "b", "statistics": {"viewCount": "5"}}, {"id": "c"}]}).to_string()).unwrap();
        assert_eq!(stats, vec![VideoStats { id: "a".into(), views: 10, likes: 3, comments: 1 }, VideoStats { id: "b".into(), views: 5, likes: 0, comments: 0 }]);
    }

    #[test]
    fn quota_and_scope_errors_say_what_to_do() {
        let quota = parse_uploaded(&json!({"error": {"code": 403, "message": "quota", "errors": [{"reason": "quotaExceeded"}]}}).to_string()).unwrap_err();
        assert!(explain_error(&quota).contains("1,600") && !quota.relink);
        let auth = parse_uploaded(&json!({"error": {"code": 401, "message": "Invalid Credentials", "errors": [{"reason": "authError"}]}}).to_string()).unwrap_err();
        assert!(auth.relink);
    }
}
