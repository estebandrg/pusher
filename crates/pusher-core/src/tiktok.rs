//! TikTok Login Kit for desktop, as far as it can be pure: PKCE, the
//! authorization URL, reading the loopback callback, and token responses.
//! Written against TikTok's documentation (Login Kit for Desktop and the OAuth
//! endpoints). No I/O here.
//!
//! Details that differ from the usual OAuth recipe, per those docs:
//! the code challenge is the HEX encoding of SHA-256(code_verifier), not
//! base64url; scopes are comma separated; refresh tokens ROTATE.

use serde_json::Value;

pub const AUTH_URL: &str = "https://www.tiktok.com/v2/auth/authorize/";
pub const TOKEN_URL: &str = "https://open.tiktokapis.com/v2/oauth/token/";
pub const REVOKE_URL: &str = "https://open.tiktokapis.com/v2/oauth/revoke/";
pub const USERINFO_URL: &str = "https://open.tiktokapis.com/v2/user/info/";

/// What Pusher may ask for. Anything else is refused before it reaches TikTok.
pub const SCOPES: [&str; 6] = ["user.info.basic", "user.info.profile", "user.info.stats", "video.list", "video.upload", "video.publish"];

// ---------------------------------------------------------------- sha256 --

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
    0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------ pkce --

const VERIFIER_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

/// Bytes at or above this would favour some characters, so they are skipped.
pub const BIAS_LIMIT: usize = 256 - (256 % VERIFIER_CHARS.len());

/// Keep only the bytes that map evenly onto the alphabet.
pub fn unbiased(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().copied().filter(|b| (*b as usize) < BIAS_LIMIT).collect()
}

/// A code verifier from random bytes: 43-128 unreserved characters. The
/// caller supplies cryptographically random bytes, one per character.
pub fn verifier_from(random: &[u8]) -> Result<String, String> {
    if !(43..=128).contains(&random.len()) {
        return Err("a code verifier needs 43 to 128 characters".into());
    }
    // 256 is not a multiple of 66, so the biased top range is refused here;
    // callers filter with `unbiased` and draw more.
    if random.iter().any(|b| (*b as usize) >= BIAS_LIMIT) {
        return Err("random bytes in the biased range; draw again".into());
    }
    Ok(random.iter().map(|b| VERIFIER_CHARS[*b as usize % VERIFIER_CHARS.len()] as char).collect())
}

pub fn valid_verifier(v: &str) -> bool {
    (43..=128).contains(&v.len()) && v.bytes().all(|b| VERIFIER_CHARS.contains(&b))
}

/// TikTok: `code_challenge = hex(SHA256(code_verifier))`, method `S256`.
pub fn code_challenge(verifier: &str) -> String {
    hex(&sha256(verifier.as_bytes()))
}

// ------------------------------------------------------------------- urls --

/// Percent-encode a query component: only unreserved characters pass through.
pub fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode `application/x-www-form-urlencoded` (`+` is a space).
pub fn urldecode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = bytes.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Keep only known scopes, always include the basic one, drop repeats, keep a fixed order.
pub fn normalize_scopes(requested: &[&str]) -> Result<String, String> {
    if let Some(bad) = requested.iter().find(|s| !SCOPES.contains(s)) {
        return Err(format!("unknown scope {bad:?}"));
    }
    let wanted: Vec<&str> = SCOPES.iter().copied().filter(|s| *s == "user.info.basic" || requested.contains(s)).collect();
    Ok(wanted.join(","))
}

/// The page the owner is sent to.
pub fn authorize_url(base: &str, client_key: &str, scopes: &str, redirect_uri: &str, state: &str, challenge: &str) -> String {
    format!(
        "{base}?client_key={}&response_type=code&scope={}&redirect_uri={}&state={}&code_challenge={}&code_challenge_method=S256",
        urlencode(client_key),
        urlencode(scopes),
        urlencode(redirect_uri),
        urlencode(state),
        urlencode(challenge)
    )
}

/// What TikTok sends back to the loopback address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callback {
    pub code: Option<String>,
    pub state: Option<String>,
    pub scopes: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// Read the request line of `GET /callback/?code=..&state=.. HTTP/1.1`.
pub fn parse_callback(request: &str) -> Result<Callback, String> {
    let line = request.lines().next().ok_or("empty request")?;
    let mut parts = line.split(' ');
    if parts.next() != Some("GET") {
        return Err("only GET is accepted".into());
    }
    let target = parts.next().ok_or("no request target")?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/callback/" && path != "/callback" {
        return Err("not the callback path".into());
    }
    let mut cb = Callback { code: None, state: None, scopes: None, error: None, error_description: None };
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = urldecode(v).ok_or("malformed query")?;
        match k {
            "code" => cb.code = Some(v),
            "state" => cb.state = Some(v),
            "scopes" => cb.scopes = Some(v),
            "error" => cb.error = Some(v),
            "error_description" => cb.error_description = Some(v),
            _ => {}
        }
    }
    Ok(cb)
}

/// The user fields to ask for: only what the granted scopes allow.
pub fn user_fields(granted: &str) -> String {
    let has = |s: &str| granted.split(',').any(|g| g == s);
    let mut f = vec!["open_id", "display_name", "avatar_url"];
    if has("user.info.profile") {
        f.push("username");
    }
    if has("user.info.stats") {
        f.extend(["follower_count", "following_count", "likes_count", "video_count"]);
    }
    f.join(",")
}

// ----------------------------------------------------------------- tokens --

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub open_id: String,
    pub scope: String,
    pub expires_in: i64,
    pub refresh_expires_in: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// TikTok said no: its code and message.
    Api { code: String, message: String },
    /// The answer is not what the docs describe.
    Malformed(String),
}

impl ApiError {
    /// The refresh token or code is no longer usable: the owner must link again.
    pub fn needs_relink(&self) -> bool {
        matches!(self, ApiError::Api { code, .. } if code == "invalid_grant" || code == "invalid_request" || code == "invalid_token")
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Api { code, message } if message.is_empty() => write!(f, "TikTok answered {code}"),
            ApiError::Api { code, message } => write!(f, "TikTok answered {code}: {message}"),
            ApiError::Malformed(w) => write!(f, "Unreadable answer from TikTok: {w}"),
        }
    }
}

/// `{"error": "invalid_request", "error_description": ...}` or `{"error": {"code": ..}}`.
fn api_error(v: &Value) -> Option<ApiError> {
    match v.get("error")? {
        Value::String(code) if !code.is_empty() => Some(ApiError::Api { code: code.clone(), message: v.get("error_description").and_then(Value::as_str).unwrap_or("").to_owned() }),
        Value::Object(o) => {
            let code = o.get("code").and_then(Value::as_str).unwrap_or("");
            (code != "ok" && !code.is_empty()).then(|| ApiError::Api { code: code.to_owned(), message: o.get("message").and_then(Value::as_str).unwrap_or("").to_owned() })
        }
        _ => None,
    }
}

/// The answer of the token endpoint, for both the code exchange and a refresh.
pub fn parse_tokens(body: &str) -> Result<Tokens, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    let text = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| ApiError::Malformed(format!("missing {k}")));
    let num = |k: &str| v.get(k).and_then(Value::as_i64).filter(|n| *n > 0).ok_or_else(|| ApiError::Malformed(format!("missing {k}")));
    Ok(Tokens {
        access_token: text("access_token")?,
        refresh_token: text("refresh_token")?,
        open_id: text("open_id")?,
        scope: v.get("scope").and_then(Value::as_str).unwrap_or("").to_owned(),
        expires_in: num("expires_in")?,
        refresh_expires_in: num("refresh_expires_in")?,
    })
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Profile {
    pub open_id: String,
    pub display_name: String,
    pub avatar_url: String,
    pub username: Option<String>,
    pub followers: Option<i64>,
    pub following: Option<i64>,
    pub likes: Option<i64>,
    pub videos: Option<i64>,
}

/// `/v2/user/info/`: `{"data": {"user": {...}}, "error": {"code": "ok"}}`.
pub fn parse_profile(body: &str) -> Result<Profile, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    let u = v.pointer("/data/user").ok_or_else(|| ApiError::Malformed("no user in the answer".into()))?;
    let s = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let n = |k: &str| u.get(k).and_then(Value::as_i64);
    Ok(Profile {
        open_id: s("open_id"),
        display_name: s("display_name"),
        avatar_url: s("avatar_url"),
        username: u.get("username").and_then(Value::as_str).map(str::to_owned),
        followers: n("follower_count"),
        following: n("following_count"),
        likes: n("likes_count"),
        videos: n("video_count"),
    })
}

// ------------------------------------------------------------------ curl --

/// A configuration for `curl --config -`, so credentials travel on stdin and
/// never show in the process list. Values are quoted and escaped; a value
/// with a line break or other control character is refused outright.
pub fn curl_config(url: &str, form: &[(&str, &str)], bearer: Option<&str>, allow_http: bool) -> Result<String, String> {
    fn quote(v: &str) -> Result<String, String> {
        if v.chars().any(|c| c.is_control()) {
            return Err("a value contains a control character".into());
        }
        Ok(format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")))
    }
    let mut c = String::new();
    c.push_str("silent\nshow-error\nmax-time = 25\nmax-filesize = 1048576\n");
    c.push_str(&format!("proto = \"{}\"\n", if allow_http { "=https,http" } else { "=https" }));
    c.push_str(&format!("url = {}\n", quote(url)?));
    c.push_str("write-out = \"\\n%{http_code}\"\n");
    if let Some(token) = bearer {
        c.push_str(&format!("header = {}\n", quote(&format!("Authorization: Bearer {token}"))?));
    }
    if !form.is_empty() {
        c.push_str("header = \"Content-Type: application/x-www-form-urlencoded\"\nheader = \"Cache-Control: no-cache\"\n");
        for (k, v) in form {
            c.push_str(&format!("data-urlencode = {}\n", quote(&format!("{k}={v}"))?));
        }
    }
    Ok(c)
}

/// curl's output with `write-out`: the body, a newline, then the status code.
pub fn split_status(output: &str) -> Result<(u16, &str), String> {
    let (body, code) = output.rsplit_once('\n').ok_or("no status line from curl")?;
    Ok((code.trim().parse().map_err(|_| "unreadable status from curl")?, body))
}

// -------------------------------------------------------------- publishing --

pub const CREATOR_INFO_URL: &str = "https://open.tiktokapis.com/v2/post/publish/creator_info/query/";
pub const PUBLISH_INIT_URL: &str = "https://open.tiktokapis.com/v2/post/publish/video/init/";
pub const PUBLISH_STATUS_URL: &str = "https://open.tiktokapis.com/v2/post/publish/status/fetch/";

pub const PRIVACY_LEVELS: [&str; 4] = ["PUBLIC_TO_EVERYONE", "MUTUAL_FOLLOW_FRIENDS", "FOLLOWER_OF_CREATOR", "SELF_ONLY"];
/// TikTok's caption limit, in UTF-16 units.
pub const MAX_CAPTION_UTF16: usize = 2200;
const MIB: u64 = 1024 * 1024;
/// A video up to this size goes in one request; bigger ones are chunked.
pub const SINGLE_CHUNK_MAX: u64 = 64 * MIB;
const CHUNK: u64 = 32 * MIB;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatorInfo {
    pub username: String,
    pub nickname: String,
    pub privacy_options: Vec<String>,
    pub comment_disabled: bool,
    pub duet_disabled: bool,
    pub stitch_disabled: bool,
    pub max_duration_sec: i64,
}

/// `creator_info/query`. Errors can arrive with HTTP 200, so `error.code` decides.
pub fn parse_creator_info(body: &str) -> Result<CreatorInfo, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    let d = v.get("data").ok_or_else(|| ApiError::Malformed("no data in the answer".into()))?;
    let text = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let flag = |k: &str| d.get(k).and_then(Value::as_bool).unwrap_or(false);
    let options: Vec<String> = d.get("privacy_level_options").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    if options.is_empty() {
        return Err(ApiError::Malformed("TikTok offered no privacy level for this creator".into()));
    }
    Ok(CreatorInfo {
        username: text("creator_username"),
        nickname: text("creator_nickname"),
        privacy_options: options,
        comment_disabled: flag("comment_disabled"),
        duet_disabled: flag("duet_disabled"),
        stitch_disabled: flag("stitch_disabled"),
        max_duration_sec: d.get("max_video_post_duration_sec").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// What the owner decides for one post. Nothing here is guessed: the privacy
/// level is always an explicit choice among those TikTok offers this creator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostOptions {
    pub privacy_level: String,
    pub caption: String,
    pub disable_comment: bool,
    pub disable_duet: bool,
    pub disable_stitch: bool,
    /// Label the video "AI-generated" on TikTok.
    pub ai_label: bool,
}

/// Check the choices against what this creator may do before asking TikTok.
pub fn validate_post(opts: &PostOptions, info: &CreatorInfo) -> Result<(), String> {
    if !PRIVACY_LEVELS.contains(&opts.privacy_level.as_str()) {
        return Err("Choose who can see the post.".into());
    }
    if !info.privacy_options.contains(&opts.privacy_level) {
        return Err(format!("TikTok does not allow “{}” for this account right now. It offers: {}.", opts.privacy_level, info.privacy_options.join(", ")));
    }
    if opts.caption.encode_utf16().count() > MAX_CAPTION_UTF16 {
        return Err(format!("The caption is longer than {MAX_CAPTION_UTF16} characters."));
    }
    Ok(())
}

/// `[start, end]` byte ranges (inclusive) and the `chunk_size` to declare.
/// Up to 64 MiB is one chunk; larger videos use 32 MiB chunks, the last of
/// which absorbs the remainder (TikTok's rule: count = size / chunk, rounded down).
pub fn plan_chunks(size: u64) -> Result<(u64, Vec<(u64, u64)>), String> {
    if size == 0 {
        return Err("The video file is empty.".into());
    }
    if size <= SINGLE_CHUNK_MAX {
        return Ok((size, vec![(0, size - 1)]));
    }
    let count = size / CHUNK;
    if count > 1000 {
        return Err("The video is too large for TikTok (more than 1000 chunks).".into());
    }
    let mut ranges = Vec::with_capacity(count as usize);
    for i in 0..count {
        let start = i * CHUNK;
        let end = if i + 1 == count { size - 1 } else { start + CHUNK - 1 };
        ranges.push((start, end));
    }
    Ok((CHUNK, ranges))
}

/// The JSON for `video/init` with `FILE_UPLOAD`.
pub fn init_body(opts: &PostOptions, size: u64, chunk_size: u64, chunk_count: u64) -> String {
    serde_json::json!({
        "post_info": {
            "title": opts.caption,
            "privacy_level": opts.privacy_level,
            "disable_duet": opts.disable_duet,
            "disable_comment": opts.disable_comment,
            "disable_stitch": opts.disable_stitch,
            "brand_content_toggle": false,
            "brand_organic_toggle": false,
            "is_aigc": opts.ai_label,
        },
        "source_info": {"source": "FILE_UPLOAD", "video_size": size, "chunk_size": chunk_size, "total_chunk_count": chunk_count},
    })
    .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Init {
    pub publish_id: String,
    pub upload_url: String,
}

pub fn parse_init(body: &str) -> Result<Init, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    let get = |k: &str| v.pointer(&format!("/data/{k}")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| ApiError::Malformed(format!("missing {k}")));
    Ok(Init { publish_id: get("publish_id")?, upload_url: get("upload_url")? })
}

/// Where a post stands, from `status/fetch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostState {
    /// TikTok is still receiving or processing it.
    Processing(String),
    /// Posted.
    Complete,
    /// TikTok sent the owner a draft to finish in the app (an upload, not a direct post).
    Draft,
    Failed(String),
}

pub fn parse_post_status(body: &str) -> Result<PostState, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    let d = v.get("data").ok_or_else(|| ApiError::Malformed("no data in the answer".into()))?;
    let status = d.get("status").and_then(Value::as_str).ok_or_else(|| ApiError::Malformed("missing status".into()))?;
    Ok(match status {
        "PUBLISH_COMPLETE" => PostState::Complete,
        "SEND_TO_USER_INBOX" => PostState::Draft,
        "FAILED" => PostState::Failed(d.get("fail_reason").and_then(Value::as_str).unwrap_or("unknown").to_owned()),
        other => PostState::Processing(other.to_owned()),
    })
}

/// Bytes of an uploaded file TikTok says it has, from the same answer.
pub fn parse_uploaded_bytes(body: &str) -> Option<u64> {
    serde_json::from_str::<Value>(body).ok()?.pointer("/data/uploaded_bytes")?.as_u64()
}

// ------------------------------------------------------------ photo posts --

/// `content/init` for photo posts (carousels).
pub const PHOTO_INIT_URL: &str = "https://open.tiktokapis.com/v2/post/publish/content/init/";
/// A photo post holds 1 to 35 photos.
pub const MAX_PHOTOS: usize = 35;
pub const MAX_PHOTO_TITLE_UTF16: usize = 90;
pub const MAX_PHOTO_DESCRIPTION_UTF16: usize = 4000;
pub const MAX_PHOTO_BYTES: u64 = 20 * MIB;
/// "Up to 1080p": the short side at most 1080 and the long side at most 1920.
pub const MAX_PHOTO_SHORT_SIDE: u32 = 1080;
pub const MAX_PHOTO_LONG_SIDE: u32 = 1920;

/// What the owner decides for one photo post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoPost {
    pub title: String,
    pub description: String,
    pub privacy_level: String,
    pub disable_comment: bool,
    pub auto_add_music: bool,
    pub brand_content_toggle: bool,
    pub brand_organic_toggle: bool,
    pub ai_label: bool,
    /// Which photo (0-based) is the cover.
    pub cover_index: usize,
}

/// An address TikTok can pull a photo from: https, one line, no credentials, no fragment.
pub fn photo_url_ok(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?']).next().unwrap_or("");
    !host.is_empty() && !host.contains('@') && !url.contains('#') && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Check the choices and the photo addresses against what this creator may do before asking TikTok.
pub fn validate_photo_post(post: &PhotoPost, urls: &[String], info: &CreatorInfo) -> Result<(), String> {
    if urls.is_empty() {
        return Err("A photo post needs at least one photo.".into());
    }
    if urls.len() > MAX_PHOTOS {
        return Err(format!("A TikTok photo post holds at most {MAX_PHOTOS} photos; this one has {}.", urls.len()));
    }
    if let Some(bad) = urls.iter().position(|u| !photo_url_ok(u)) {
        return Err(format!("Photo {} does not have an https address TikTok can download from.", bad + 1));
    }
    if post.cover_index >= urls.len() {
        return Err(format!("The cover must be one of the {} photos (number 1 to {}).", urls.len(), urls.len()));
    }
    if !PRIVACY_LEVELS.contains(&post.privacy_level.as_str()) {
        return Err("Choose who can see the post.".into());
    }
    if !info.privacy_options.contains(&post.privacy_level) {
        return Err(format!("TikTok does not allow “{}” for this account right now. It offers: {}.", post.privacy_level, info.privacy_options.join(", ")));
    }
    if post.title.encode_utf16().count() > MAX_PHOTO_TITLE_UTF16 {
        return Err(format!("The title is longer than {MAX_PHOTO_TITLE_UTF16} characters."));
    }
    if post.description.encode_utf16().count() > MAX_PHOTO_DESCRIPTION_UTF16 {
        return Err(format!("The description is longer than {MAX_PHOTO_DESCRIPTION_UTF16} characters."));
    }
    Ok(())
}

/// The JSON for `content/init`: a direct photo post pulled from `urls`.
/// An empty title or description is left out.
pub fn photo_init_body(post: &PhotoPost, urls: &[String], info: &CreatorInfo) -> Result<String, String> {
    validate_photo_post(post, urls, info)?;
    let mut post_info = serde_json::json!({
        "privacy_level": post.privacy_level,
        "disable_comment": post.disable_comment,
        "auto_add_music": post.auto_add_music,
        "brand_content_toggle": post.brand_content_toggle,
        "brand_organic_toggle": post.brand_organic_toggle,
        "is_aigc": post.ai_label,
    });
    if !post.title.is_empty() {
        post_info["title"] = post.title.clone().into();
    }
    if !post.description.is_empty() {
        post_info["description"] = post.description.clone().into();
    }
    Ok(serde_json::json!({
        "post_info": post_info,
        "source_info": {"source": "PULL_FROM_URL", "photo_cover_index": post.cover_index, "photo_images": urls},
        "post_mode": "DIRECT_POST",
        "media_type": "PHOTO",
    })
    .to_string())
}

/// The `publish_id` of a `content/init` answer (there is no upload address: TikTok pulls the photos).
pub fn parse_photo_init(body: &str) -> Result<String, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    v.pointer("/data/publish_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).ok_or_else(|| ApiError::Malformed("missing publish_id".into()))
}

/// Whether a photo of this size is within TikTok's limits.
pub fn photo_size_ok(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("The photo has no size.".into());
    }
    let (short, long) = (width.min(height), width.max(height));
    if short > MAX_PHOTO_SHORT_SIDE || long > MAX_PHOTO_LONG_SIDE {
        return Err(format!("The photo is {width}x{height}; TikTok accepts up to 1080p ({MAX_PHOTO_SHORT_SIDE}x{MAX_PHOTO_LONG_SIDE}). Make it smaller."));
    }
    Ok(())
}

/// An error code or a status `fail_reason` of a photo post, in words the owner can act on.
pub fn explain_photo_reason(code: &str) -> String {
    match code {
        "url_ownership_unverified" => "TikTok could not verify that you own the address the photos are served from. In TikTok for Developers, open your app, then URL properties, and verify the domain or URL prefix saved as this account's photo address.".to_owned(),
        "photo_pull_failed" => "TikTok could not download the photos from the saved photo address. Check that the address reaches this computer (the forwarding to Pusher's photo port) and try again.".to_owned(),
        "picture_size_check_failed" => "TikTok does not accept the size of one of the photos (JPEG or WebP, up to 1080p and 20 MB).".to_owned(),
        "publish_cancelled" => "The post was cancelled before it finished.".to_owned(),
        other => match explain_api_error(other) {
            Some(text) => text.to_owned(),
            None => explain_failure(other).0,
        },
    }
}

// ---------------------------------------------------------------- metrics --

pub const VIDEO_QUERY_URL: &str = "https://open.tiktokapis.com/v2/video/query/";
/// What `/v2/video/query/` is asked for.
pub const VIDEO_FIELDS: &str = "id,view_count,like_count,comment_count,share_count,create_time";
/// TikTok answers at most this many video ids per request.
pub const MAX_VIDEO_IDS: usize = 20;

/// The post ids of a status answer (`publicaly_available_post_id`, spelled that
/// way by TikTok). Empty until the post is public and has passed moderation,
/// which can be after `PUBLISH_COMPLETE`.
pub fn parse_post_ids(body: &str) -> Result<Vec<i64>, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    let Some(list) = v.pointer("/data/publicaly_available_post_id") else { return Ok(vec![]) };
    if list.is_null() {
        return Ok(vec![]);
    }
    let list = list.as_array().ok_or_else(|| ApiError::Malformed("publicaly_available_post_id is not a list".into()))?;
    let mut ids = Vec::new();
    for item in list {
        let id = item.as_i64().or_else(|| item.as_str().and_then(|t| t.parse().ok())).filter(|n| *n > 0).ok_or_else(|| ApiError::Malformed("a post id is not a number".into()))?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// `/v2/video/query/?fields=...` on `base` (TikTok's, or a loopback test one).
pub fn video_query_url(base: &str) -> String {
    format!("{base}?fields={}", urlencode(VIDEO_FIELDS))
}

/// The request body: `{"filters":{"video_ids":["..."]}}`, 1 to 20 ids.
pub fn video_query_body(ids: &[i64]) -> Result<String, String> {
    if ids.is_empty() {
        return Err("Ask for at least one video.".into());
    }
    if ids.len() > MAX_VIDEO_IDS {
        return Err(format!("TikTok answers at most {MAX_VIDEO_IDS} videos per request."));
    }
    // TikTok documents the ids as strings: they are int64 and must not be rounded by a client.
    Ok(serde_json::json!({"filters": {"video_ids": ids.iter().map(i64::to_string).collect::<Vec<_>>()}}).to_string())
}

/// One video's numbers at the moment of the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoStats {
    pub id: i64,
    pub views: i64,
    pub likes: i64,
    pub comments: i64,
    pub shares: i64,
    pub created_at: Option<i64>,
}

/// `{"data":{"videos":[{...}]},"error":{"code":"ok"}}`. A video TikTok does not
/// return (deleted, private) is simply absent; a returned one with a missing
/// number is an error, never a zero.
pub fn parse_video_query(body: &str) -> Result<Vec<VideoStats>, ApiError> {
    let v: Value = serde_json::from_str(body).map_err(|e| ApiError::Malformed(e.to_string()))?;
    if let Some(e) = api_error(&v) {
        return Err(e);
    }
    let videos = match v.pointer("/data/videos") {
        None | Some(Value::Null) => return Ok(vec![]),
        Some(l) => l.as_array().ok_or_else(|| ApiError::Malformed("videos is not a list".into()))?,
    };
    let int = |o: &Value, k: &str| o.get(k).and_then(|x| x.as_i64().or_else(|| x.as_str().and_then(|t| t.parse().ok())));
    videos
        .iter()
        .map(|o| {
            let need = |k: &str| int(o, k).filter(|n| *n >= 0).ok_or_else(|| ApiError::Malformed(format!("a video has no {k}")));
            Ok(VideoStats {
                id: int(o, "id").filter(|n| *n > 0).ok_or_else(|| ApiError::Malformed("a video has no id".into()))?,
                views: need("view_count")?,
                likes: need("like_count")?,
                comments: need("comment_count")?,
                shares: need("share_count")?,
                created_at: int(o, "create_time"),
            })
        })
        .collect()
}

/// A fail reason in words, with whether trying again can help.
pub fn explain_failure(reason: &str) -> (String, bool) {
    let (text, retry) = match reason {
        "auth_removed" => ("You removed Pusher's access on TikTok while the video was being sent.", false),
        "duration_check_failed" => ("The video's length is not accepted by TikTok.", false),
        "file_format_check_failed" => ("TikTok does not accept this video format.", false),
        "frame_rate_check_failed" => ("TikTok does not accept this video's frame rate.", false),
        "internal" => ("A TikTok server was unavailable.", true),
        "spam_risk" | "spam_risk_text" => ("TikTok's safety review flagged the post. Do not retry.", false),
        "spam_risk_too_many_posts" => ("You reached TikTok's daily limit for posts made through apps. Post from the TikTok app, or try tomorrow.", false),
        "spam_risk_user_banned_from_posting" => ("TikTok has banned this account from posting.", false),
        other => return (format!("TikTok reported: {other}."), false),
    };
    (text.to_owned(), retry)
}

/// Why a TikTok error code means the owner has to act, not just retry.
pub fn explain_api_error(code: &str) -> Option<&'static str> {
    Some(match code {
        "unaudited_client_can_only_post_to_private_accounts" => "Your TikTok app has not passed the Content Posting audit, so it can only post to private accounts. Choose “Only me”, or request the audit at developers.tiktok.com.",
        "scope_not_authorized" => "This account was linked without the “Publish videos” permission. Unlink it and link it again with that permission on.",
        "privacy_level_option_mismatch" => "TikTok does not allow that privacy level for this account. Reopen the publish panel to see the current options.",
        "spam_risk_too_many_posts" => "You reached TikTok's daily limit for posts made through apps. Try again tomorrow.",
        "spam_risk_user_banned_from_posting" => "TikTok has banned this account from posting.",
        "spam_risk_too_many_pending_share" => "TikTok allows at most 5 unposted drafts in 24 hours. Post or delete some drafts in the TikTok app, then try again.",
        "reached_active_user_cap" => "Your TikTok app reached its daily limit of publishing users. Try again tomorrow.",
        "url_ownership_unverified" => "TikTok could not verify that you own the address the photos are served from. Verify the domain or URL prefix in TikTok for Developers (URL properties).",
        "rate_limit_exceeded" => "TikTok is limiting requests. Wait a minute and try again.",
        "access_token_invalid" => "TikTok no longer accepts this account's access. Link it again.",
        _ => return None,
    })
}

/// The video is sent only to a TikTok upload host over HTTPS. `local` allows a
/// loopback stand-in for tests.
pub fn upload_url_ok(url: &str, local: bool) -> bool {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(r) => (true, r),
        None => match url.strip_prefix("http://") {
            Some(r) => (false, r),
            None => return false,
        },
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h).to_ascii_lowercase();
    if secure && (host.ends_with(".tiktokapis.com") || host.ends_with(".tiktok.com")) {
        return true;
    }
    local && (host == "127.0.0.1" || host == "localhost")
}

// ----------------------------------------------------------- curl, extended --

/// What a request carries.
pub enum Body<'a> {
    None,
    Form(&'a [(&'a str, &'a str)]),
    /// A JSON document, sent as `application/json; charset=UTF-8`.
    Json(&'a str),
    /// The contents of a local file (a video chunk), with its media type and byte range.
    File { path: &'a str, content_type: &'a str, content_range: &'a str },
}

/// Like `curl_config`, for any method and body. Same rules: values are
/// quoted, control characters are refused, secrets stay on stdin.
pub fn curl_request(url: &str, method: &str, bearer: Option<&str>, body: Body<'_>, allow_http: bool) -> Result<String, String> {
    fn quote(v: &str) -> Result<String, String> {
        if v.chars().any(|c| c.is_control()) {
            return Err("a value contains a control character".into());
        }
        Ok(format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")))
    }
    if !["GET", "POST", "PUT"].contains(&method) {
        return Err("unsupported method".into());
    }
    let mut c = String::new();
    c.push_str("silent\nshow-error\nmax-time = 600\nmax-filesize = 1048576\n");
    c.push_str(&format!("proto = \"{}\"\n", if allow_http { "=https,http" } else { "=https" }));
    c.push_str(&format!("url = {}\nrequest = \"{method}\"\n", quote(url)?));
    c.push_str("write-out = \"\\n%{http_code}\"\n");
    if let Some(token) = bearer {
        c.push_str(&format!("header = {}\n", quote(&format!("Authorization: Bearer {token}"))?));
    }
    match body {
        Body::None => {}
        Body::Form(pairs) => {
            c.push_str("header = \"Content-Type: application/x-www-form-urlencoded\"\n");
            for (k, v) in pairs {
                c.push_str(&format!("data-urlencode = {}\n", quote(&format!("{k}={v}"))?));
            }
        }
        Body::Json(json) => {
            c.push_str("header = \"Content-Type: application/json; charset=UTF-8\"\n");
            c.push_str(&format!("data-raw = {}\n", quote(json)?));
        }
        Body::File { path, content_type, content_range } => {
            if !path.starts_with('/') {
                return Err("a file to send must be an absolute path".into());
            }
            c.push_str(&format!("header = {}\nheader = {}\n", quote(&format!("Content-Type: {content_type}"))?, quote(&format!("Content-Range: {content_range}"))?));
            c.push_str(&format!("data-binary = {}\n", quote(&format!("@{path}"))?));
        }
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_published_test_vectors() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
        // Padding edge cases: 55, 56 and 64 bytes cross block boundaries.
        for (n, want) in [(55, "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318"), (56, "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a"), (64, "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb")] {
            assert_eq!(hex(&sha256(&vec![b'a'; n])), want, "{n} bytes");
        }
    }

    #[test]
    fn the_challenge_is_hex_sha256_of_the_verifier_as_tiktok_documents() {
        let v = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        assert!(valid_verifier(v));
        let c = code_challenge(v);
        assert_eq!(c.len(), 64, "hex of 32 bytes, not base64url");
        assert!(c.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(c, hex(&sha256(v.as_bytes())));
        assert_eq!(code_challenge("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn verifiers_are_unbiased_in_range_and_in_alphabet() {
        let bytes: Vec<u8> = (0..64u8).collect();
        let v = verifier_from(&bytes).unwrap();
        assert!(valid_verifier(&v) && v.len() == 64);
        assert!(verifier_from(&bytes[..42]).is_err() && verifier_from(&vec![1; 129]).is_err());
        assert!(verifier_from(&vec![255; 64]).is_err(), "bytes above the unbiased limit are refused, not folded");
        assert_eq!(BIAS_LIMIT, 198);
        assert_eq!(unbiased(&[0, 197, 198, 255, 7]), [0, 197, 7], "only the biased bytes are dropped, not the whole draw");
        // Filtering real-looking random input and topping up always yields a valid verifier.
        let mut pool: Vec<u8> = (0..=255u8).cycle().take(1024).collect();
        pool = unbiased(&pool);
        assert!(valid_verifier(&verifier_from(&pool[..64]).unwrap()));
        assert!(!valid_verifier(&"a".repeat(42)) && !valid_verifier(&format!("{}!", "a".repeat(50))));
    }

    #[test]
    fn scopes_are_whitelisted_ordered_and_always_include_basic() {
        assert_eq!(normalize_scopes(&["video.publish", "user.info.stats"]).unwrap(), "user.info.basic,user.info.stats,video.publish");
        assert_eq!(normalize_scopes(&[]).unwrap(), "user.info.basic");
        assert_eq!(normalize_scopes(&["user.info.basic", "user.info.basic"]).unwrap(), "user.info.basic");
        assert!(normalize_scopes(&["video.delete"]).is_err());
        assert!(normalize_scopes(&["user.info.basic,video.publish"]).is_err(), "one scope per entry");
    }

    #[test]
    fn the_authorization_url_carries_every_documented_parameter_encoded() {
        let u = authorize_url(AUTH_URL, "key&1", "user.info.basic,video.publish", "http://127.0.0.1:5000/callback/", "st ate", &code_challenge("v"));
        assert!(u.starts_with("https://www.tiktok.com/v2/auth/authorize/?client_key=key%261&response_type=code&scope=user.info.basic%2Cvideo.publish&"));
        assert!(u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcallback%2F&state=st%20ate&code_challenge="));
        assert!(u.ends_with("&code_challenge_method=S256"));
        assert_eq!(urldecode(&urlencode("a b/ñ&=?")).as_deref(), Some("a b/ñ&=?"));
        assert_eq!(urldecode("a+b%2Bc").as_deref(), Some("a b+c"));
        assert_eq!(urldecode("%zz"), None);
        assert_eq!(urldecode("%e2%28"), None, "invalid UTF-8 is refused");
    }

    #[test]
    fn the_callback_is_read_from_the_request_line_and_nothing_else_is_trusted() {
        let ok = parse_callback("GET /callback/?code=abc%2F123&scopes=user.info.basic%2Cvideo.publish&state=xyz HTTP/1.1\r\nHost: 127.0.0.1:5\r\n\r\n").unwrap();
        assert_eq!((ok.code.as_deref(), ok.state.as_deref(), ok.scopes.as_deref()), (Some("abc/123"), Some("xyz"), Some("user.info.basic,video.publish")));
        let denied = parse_callback("GET /callback/?error=access_denied&error_description=The+user+denied&state=xyz HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!((denied.code, denied.error.as_deref(), denied.error_description.as_deref()), (None, Some("access_denied"), Some("The user denied")));
        for bad in ["POST /callback/?code=1 HTTP/1.1", "GET /other?code=1 HTTP/1.1", "GET /callback/?code=%zz HTTP/1.1", "", "GET"] {
            assert!(parse_callback(bad).is_err(), "{bad:?}");
        }
        assert!(parse_callback("GET /callback HTTP/1.1").is_ok());
        assert!(parse_callback("GET /callback/../etc?code=1 HTTP/1.1").is_err());
    }

    #[test]
    fn token_answers_parse_and_every_failure_shape_is_an_error_not_a_panic() {
        let ok = r#"{"access_token":"act.x","expires_in":7200,"open_id":"o-1","refresh_expires_in":15552000,"refresh_token":"rft.y","scope":"user.info.basic,video.publish","token_type":"Bearer"}"#;
        let t = parse_tokens(ok).unwrap();
        assert_eq!((t.access_token.as_str(), t.refresh_token.as_str(), t.expires_in, t.refresh_expires_in, t.scope.as_str()), ("act.x", "rft.y", 7200, 15_552_000, "user.info.basic,video.publish"));
        let e = parse_tokens(r#"{"error":"invalid_request","error_description":"Redirect_uri is not matched with the uri when requesting code.","log_id":"1"}"#).unwrap_err();
        assert!(e.to_string().contains("Redirect_uri is not matched") && e.needs_relink());
        assert!(matches!(parse_tokens(r#"{"access_token":"a"}"#), Err(ApiError::Malformed(_))));
        assert!(matches!(parse_tokens(r#"{"access_token":"a","refresh_token":"","open_id":"o","expires_in":1,"refresh_expires_in":1}"#), Err(ApiError::Malformed(m)) if m.contains("refresh_token")));
        assert!(matches!(parse_tokens("<html>"), Err(ApiError::Malformed(_))));
        assert!(!ApiError::Malformed("x".into()).needs_relink());
        assert!(!ApiError::Api { code: "rate_limit_exceeded".into(), message: String::new() }.needs_relink(), "a rate limit is not a lost link");
    }

    #[test]
    fn the_profile_reads_only_what_the_scopes_gave() {
        let body = r#"{"data":{"user":{"open_id":"o","display_name":"Cuenta Uno","avatar_url":"https://x/a.jpg","follower_count":1234,"likes_count":0}},"error":{"code":"ok","message":"","log_id":"1"}}"#;
        let p = parse_profile(body).unwrap();
        assert_eq!((p.display_name.as_str(), p.followers, p.likes, p.following, p.username), ("Cuenta Uno", Some(1234), Some(0), None, None));
        assert!(parse_profile(r#"{"data":{},"error":{"code":"access_token_invalid","message":"expired"}}"#).unwrap_err().to_string().contains("access_token_invalid"));
        assert!(matches!(parse_profile(r#"{"data":{"user":{"open_id":"o"}},"error":{"code":"ok"}}"#), Ok(_)));
        assert_eq!(user_fields("user.info.basic"), "open_id,display_name,avatar_url");
        assert_eq!(user_fields("user.info.basic,user.info.stats"), "open_id,display_name,avatar_url,follower_count,following_count,likes_count,video_count");
        assert!(user_fields("user.info.basic,user.info.profile").ends_with(",username"));
    }

    #[test]
    fn the_curl_config_keeps_secrets_off_the_command_line_and_escapes_values() {
        let c = curl_config("https://open.tiktokapis.com/v2/oauth/token/", &[("client_secret", "se\"cr\\et&=%"), ("grant_type", "refresh_token")], None, false).unwrap();
        assert!(c.contains("url = \"https://open.tiktokapis.com/v2/oauth/token/\"") && c.contains("proto = \"=https\""));
        assert!(c.contains("data-urlencode = \"client_secret=se\\\"cr\\\\et&=%\""), "{c}");
        assert!(c.contains("Content-Type: application/x-www-form-urlencoded"));
        let get = curl_config("https://open.tiktokapis.com/v2/user/info/?fields=open_id", &[], Some("act.abc"), false).unwrap();
        assert!(get.contains("header = \"Authorization: Bearer act.abc\"") && !get.contains("data-urlencode"));
        assert!(curl_config("https://x", &[("k", "a\nb")], None, false).is_err(), "no line break can start a new curl option");
        assert!(curl_config("https://x", &[], Some("t\r\nX: y"), false).is_err());
        assert!(curl_config("http://127.0.0.1:1", &[], None, true).unwrap().contains("=https,http"));
        assert_eq!(split_status("{\"a\":1}\n200").unwrap(), (200, "{\"a\":1}"));
        assert!(split_status("nonsense").is_err());
    }

    fn info(options: &[&str]) -> CreatorInfo {
        CreatorInfo { username: "u".into(), nickname: "n".into(), privacy_options: options.iter().map(|s| s.to_string()).collect(), comment_disabled: false, duet_disabled: false, stitch_disabled: false, max_duration_sec: 300 }
    }

    fn opts(privacy: &str) -> PostOptions {
        PostOptions { privacy_level: privacy.into(), caption: "Hello #pusher".into(), disable_comment: false, disable_duet: false, disable_stitch: false, ai_label: true }
    }

    #[test]
    fn creator_info_and_the_posting_choice_are_checked_before_calling_tiktok() {
        let body = r#"{"data":{"creator_avatar_url":"x","creator_username":"cuenta","creator_nickname":"Cuenta","privacy_level_options":["SELF_ONLY","MUTUAL_FOLLOW_FRIENDS"],"comment_disabled":true,"duet_disabled":false,"stitch_disabled":true,"max_video_post_duration_sec":300},"error":{"code":"ok","message":"","log_id":"1"}}"#;
        let i = parse_creator_info(body).unwrap();
        assert_eq!((i.username.as_str(), i.privacy_options.len(), i.comment_disabled, i.stitch_disabled, i.max_duration_sec), ("cuenta", 2, true, true, 300));
        assert!(parse_creator_info(r#"{"data":{},"error":{"code":"spam_risk_too_many_posts","message":"limit"}}"#).unwrap_err().to_string().contains("spam_risk_too_many_posts"), "a 200 with an error code is an error");
        assert!(matches!(parse_creator_info(r#"{"data":{"privacy_level_options":[]},"error":{"code":"ok"}}"#), Err(ApiError::Malformed(_))));
        assert!(validate_post(&opts("SELF_ONLY"), &info(&["SELF_ONLY"])).is_ok());
        let e = validate_post(&opts("PUBLIC_TO_EVERYONE"), &info(&["SELF_ONLY"])).unwrap_err();
        assert!(e.contains("does not allow") && e.contains("SELF_ONLY"), "{e}");
        assert!(validate_post(&opts("EVERYONE"), &info(&["SELF_ONLY"])).unwrap_err().contains("Choose who"));
        let mut long = opts("SELF_ONLY");
        long.caption = "é".repeat(2201);
        assert!(validate_post(&long, &info(&["SELF_ONLY"])).is_err());
        long.caption = "😀".repeat(1100); // 2200 UTF-16 units exactly
        assert!(validate_post(&long, &info(&["SELF_ONLY"])).is_ok());
        long.caption = "😀".repeat(1101);
        assert!(validate_post(&long, &info(&["SELF_ONLY"])).is_err(), "the limit counts UTF-16 units, as TikTok does");
    }

    #[test]
    fn chunking_follows_tiktoks_rules_for_small_exact_and_huge_files() {
        assert_eq!(plan_chunks(4 << 20).unwrap(), (4 << 20, vec![(0, (4 << 20) - 1)]), "under 5 MB: whole");
        assert_eq!(plan_chunks(64 << 20).unwrap().1.len(), 1, "up to 64 MiB: one request");
        assert!(plan_chunks(0).is_err());
        let size: u64 = 100 * (1 << 20) + 123;
        let (chunk, ranges) = plan_chunks(size).unwrap();
        assert_eq!((chunk, ranges.len() as u64), (32 << 20, size / chunk), "count = size / chunk, rounded down");
        assert_eq!(ranges[0].0, 0);
        assert_eq!(ranges.last().unwrap().1, size - 1, "the last chunk absorbs the trailing bytes");
        for w in ranges.windows(2) {
            assert_eq!(w[0].1 + 1, w[1].0, "no gap and no overlap");
        }
        let last = ranges.last().unwrap();
        let (first_len, last_len) = (ranges[0].1 - ranges[0].0 + 1, last.1 - last.0 + 1);
        assert!(first_len >= 5 << 20 && first_len <= 64 << 20 && last_len <= 128 << 20 && last_len >= chunk);
        assert!(plan_chunks(40_000 * (1 << 20)).is_err(), "more than 1000 chunks is refused");
    }

    #[test]
    fn the_init_body_and_answers_match_the_documented_shapes() {
        let v: Value = serde_json::from_str(&init_body(&opts("SELF_ONLY"), 4_194_304, 4_194_304, 1)).unwrap();
        assert_eq!((v["post_info"]["privacy_level"].as_str(), v["post_info"]["title"].as_str(), v["post_info"]["is_aigc"].as_bool(), v["post_info"]["brand_content_toggle"].as_bool()), (Some("SELF_ONLY"), Some("Hello #pusher"), Some(true), Some(false)));
        assert_eq!((v["source_info"]["source"].as_str(), v["source_info"]["video_size"].as_u64(), v["source_info"]["chunk_size"].as_u64(), v["source_info"]["total_chunk_count"].as_u64()), (Some("FILE_UPLOAD"), Some(4_194_304), Some(4_194_304), Some(1)));
        let i = parse_init(r#"{"data":{"publish_id":"v_pub_file~v2-1.123","upload_url":"https://open-upload.tiktokapis.com/video/?upload_id=1&upload_token=x"},"error":{"code":"ok","message":"","log_id":"1"}}"#).unwrap();
        assert_eq!(i.publish_id, "v_pub_file~v2-1.123");
        assert!(i.upload_url.contains("upload_token=x"), "the whole URL with its query is kept");
        let e = parse_init(r#"{"data":{},"error":{"code":"unaudited_client_can_only_post_to_private_accounts","message":"x"}}"#).unwrap_err();
        assert!(explain_api_error(match &e { ApiError::Api { code, .. } => code, _ => "" }).unwrap().contains("audit"));
        assert!(matches!(parse_init(r#"{"data":{"publish_id":"p"},"error":{"code":"ok"}}"#), Err(ApiError::Malformed(m)) if m.contains("upload_url")));
    }

    #[test]
    fn video_scope_is_known_and_sorted_between_stats_and_publish() {
        assert_eq!(normalize_scopes(&["video.publish", "video.list", "user.info.stats"]).unwrap(), "user.info.basic,user.info.stats,video.list,video.publish");
        assert_eq!(normalize_scopes(&["video.list"]).unwrap(), "user.info.basic,video.list");
    }

    #[test]
    fn post_ids_come_from_the_status_answer_only_once_public() {
        let done = r#"{"data":{"status":"PUBLISH_COMPLETE","publicaly_available_post_id":[7123456789012345678,7123456789012345679],"uploaded_bytes":1234},"error":{"code":"ok","message":"","log_id":"x"}}"#;
        assert_eq!(parse_post_ids(done).unwrap(), vec![7123456789012345678, 7123456789012345679]);
        assert_eq!(parse_post_status(done).unwrap(), PostState::Complete, "the state is still read as before");
        let early = r#"{"data":{"status":"PUBLISH_COMPLETE","publicaly_available_post_id":[]},"error":{"code":"ok","message":""}}"#;
        assert_eq!(parse_post_ids(early).unwrap(), Vec::<i64>::new());
        assert_eq!(parse_post_ids(r#"{"data":{"status":"PUBLISH_COMPLETE"},"error":{"code":"ok"}}"#).unwrap(), Vec::<i64>::new(), "no field yet");
        assert_eq!(parse_post_ids(r#"{"data":{"publicaly_available_post_id":["7123456789012345678",7123456789012345678]},"error":{"code":"ok"}}"#).unwrap(), vec![7123456789012345678], "strings are read, repeats dropped");
        assert!(parse_post_ids(r#"{"data":{"publicaly_available_post_id":["x"]},"error":{"code":"ok"}}"#).is_err());
        assert!(parse_post_ids(r#"{"data":{"publicaly_available_post_id":5},"error":{"code":"ok"}}"#).is_err());
        assert!(matches!(parse_post_ids(r#"{"data":{},"error":{"code":"invalid_publish_id","message":"no"}}"#), Err(ApiError::Api { .. })));
        assert!(parse_post_ids("not json").is_err());
    }

    #[test]
    fn the_video_query_asks_for_at_most_twenty_ids_and_reads_every_number() {
        assert_eq!(video_query_url("https://open.tiktokapis.com/v2/video/query/"), "https://open.tiktokapis.com/v2/video/query/?fields=id%2Cview_count%2Clike_count%2Ccomment_count%2Cshare_count%2Ccreate_time");
        assert_eq!(video_query_url(VIDEO_QUERY_URL), format!("{VIDEO_QUERY_URL}?fields={}", urlencode(VIDEO_FIELDS)));
        assert_eq!(video_query_body(&[7123456789012345678, 2]).unwrap(), r#"{"filters":{"video_ids":["7123456789012345678","2"]}}"#);
        let twenty: Vec<i64> = (1..=20).collect();
        assert!(video_query_body(&twenty).is_ok());
        assert!(video_query_body(&(1..=21).collect::<Vec<i64>>()).unwrap_err().contains("at most 20"));
        assert!(video_query_body(&[]).is_err());

        let body = r#"{"data":{"videos":[{"id":"7123456789012345678","create_time":1700000000,"view_count":1500,"like_count":120,"comment_count":8,"share_count":3},{"id":7123456789012345679,"create_time":1700000500,"view_count":0,"like_count":0,"comment_count":0,"share_count":0}],"cursor":0,"has_more":false},"error":{"code":"ok","message":"","log_id":"x"}}"#;
        assert_eq!(
            parse_video_query(body).unwrap(),
            vec![
                VideoStats { id: 7123456789012345678, views: 1500, likes: 120, comments: 8, shares: 3, created_at: Some(1_700_000_000) },
                VideoStats { id: 7123456789012345679, views: 0, likes: 0, comments: 0, shares: 0, created_at: Some(1_700_000_500) },
            ]
        );
        assert_eq!(parse_video_query(r#"{"data":{"videos":[]},"error":{"code":"ok"}}"#).unwrap(), vec![], "a video TikTok does not return is absent");
        assert_eq!(parse_video_query(r#"{"data":{},"error":{"code":"ok"}}"#).unwrap(), vec![]);
        let missing = r#"{"data":{"videos":[{"id":"5","view_count":1,"like_count":1,"comment_count":1}]},"error":{"code":"ok"}}"#;
        assert!(matches!(parse_video_query(missing), Err(ApiError::Malformed(m)) if m.contains("share_count")), "a missing number is an error, not a zero");
        assert!(matches!(parse_video_query(r#"{"data":{},"error":{"code":"scope_not_authorized","message":"no"}}"#), Err(ApiError::Api { code, .. }) if code == "scope_not_authorized"));
        assert!(parse_video_query("<html>").is_err());
    }

    #[test]
    fn post_status_maps_every_documented_state() {
        let st = |s: &str, extra: &str| parse_post_status(&format!(r#"{{"data":{{"status":"{s}"{extra}}},"error":{{"code":"ok"}}}}"#)).unwrap();
        assert_eq!(st("PROCESSING_UPLOAD", ""), PostState::Processing("PROCESSING_UPLOAD".into()));
        assert_eq!(st("PUBLISH_COMPLETE", ""), PostState::Complete);
        assert_eq!(st("SEND_TO_USER_INBOX", ""), PostState::Draft);
        assert_eq!(st("FAILED", r#","fail_reason":"duration_check_failed""#), PostState::Failed("duration_check_failed".into()));
        assert_eq!(st("FAILED", ""), PostState::Failed("unknown".into()));
        assert!(parse_post_status(r#"{"data":{},"error":{"code":"invalid_publish_id","message":"no"}}"#).is_err());
        assert!(explain_failure("internal").1 && !explain_failure("spam_risk").1 && !explain_failure("duration_check_failed").1);
        assert!(explain_failure("something_new").0.contains("something_new"), "an unknown reason is shown, not hidden");
        for code in ["scope_not_authorized", "rate_limit_exceeded", "access_token_invalid"] {
            assert!(explain_api_error(code).is_some(), "{code}");
        }
        assert_eq!(explain_api_error("spam_risk_too_many_pending_share"), Some("TikTok allows at most 5 unposted drafts in 24 hours. Post or delete some drafts in the TikTok app, then try again."));
        assert!(explain_api_error("nope").is_none());
    }

    #[test]
    fn curl_requests_carry_json_and_file_chunks_with_the_documented_headers() {
        let j = curl_request("https://open.tiktokapis.com/v2/post/publish/video/init/", "POST", Some("act.x"), Body::Json(r#"{"a":"b\"c"}"#), false).unwrap();
        assert!(j.contains("request = \"POST\"") && j.contains("Content-Type: application/json; charset=UTF-8") && j.contains("Authorization: Bearer act.x"));
        assert!(j.contains(r#"data-raw = "{\"a\":\"b\\\"c\"}""#), "{j}");
        let f = curl_request("https://up/video/?upload_id=1&upload_token=t", "PUT", None, Body::File { path: "/tmp/c.mp4", content_type: "video/mp4", content_range: "bytes 0-9/10" }, false).unwrap();
        assert!(f.contains("request = \"PUT\"") && f.contains("Content-Range: bytes 0-9/10") && f.contains("data-binary = \"@/tmp/c.mp4\"") && f.contains("Content-Type: video/mp4"));
        assert!(curl_request("https://x", "PUT", None, Body::File { path: "relative.mp4", content_type: "video/mp4", content_range: "bytes 0-1/2" }, false).is_err());
        assert!(curl_request("https://x", "DELETE", None, Body::None, false).is_err());
        assert!(curl_request("https://x", "POST", None, Body::Json("{\n}"), false).is_err(), "a line break cannot start a new curl option");
        assert!(curl_request("https://x", "GET", Some("t"), Body::None, false).unwrap().contains("request = \"GET\""));
    }

    #[test]
    fn the_video_is_only_ever_sent_to_a_tiktok_host_over_https() {
        assert!(upload_url_ok("https://open-upload.tiktokapis.com/video/?upload_id=1&upload_token=x", false));
        assert!(upload_url_ok("https://v16-upload.tiktok.com/x", false));
        for bad in ["http://open-upload.tiktokapis.com/x", "https://evil.com/x", "https://tiktokapis.com.evil.com/x", "https://open-upload.tiktokapis.com@evil.com/x", "https://nottiktokapis.com/x", "ftp://a.tiktokapis.com", "https://", "file:///etc/passwd", "http://127.0.0.1:9/x"] {
            assert!(!upload_url_ok(bad, false), "{bad}");
        }
        assert!(upload_url_ok("http://127.0.0.1:9/upload", true) && upload_url_ok("http://localhost:9/upload", true));
        assert!(!upload_url_ok("http://evil.com/x", true) && !upload_url_ok("http://127.0.0.1.evil.com/x", true), "test mode opens only loopback");
    }

    fn creator() -> CreatorInfo {
        CreatorInfo { username: "c".into(), nickname: "C".into(), privacy_options: vec!["SELF_ONLY".into(), "PUBLIC_TO_EVERYONE".into()], comment_disabled: false, duet_disabled: false, stitch_disabled: false, max_duration_sec: 300 }
    }

    fn photo_post() -> PhotoPost {
        PhotoPost { title: "Mi carrusel".into(), description: "desc".into(), privacy_level: "SELF_ONLY".into(), disable_comment: true, auto_add_music: true, brand_content_toggle: false, brand_organic_toggle: true, ai_label: true, cover_index: 1 }
    }

    fn urls(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("https://fotos.example.com/p/{i}.jpg")).collect()
    }

    #[test]
    fn the_photo_init_body_has_exactly_the_documented_shape() {
        let body = photo_init_body(&photo_post(), &urls(3), &creator()).unwrap();
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v, serde_json::json!({
            "post_info": {"title": "Mi carrusel", "description": "desc", "privacy_level": "SELF_ONLY", "disable_comment": true, "auto_add_music": true,
                          "brand_content_toggle": false, "brand_organic_toggle": true, "is_aigc": true},
            "source_info": {"source": "PULL_FROM_URL", "photo_cover_index": 1, "photo_images": urls(3)},
            "post_mode": "DIRECT_POST",
            "media_type": "PHOTO",
        }));
        let mut bare = photo_post();
        bare.title.clear();
        bare.description.clear();
        bare.cover_index = 0;
        let v: Value = serde_json::from_str(&photo_init_body(&bare, &urls(1), &creator()).unwrap()).unwrap();
        assert!(v["post_info"].get("title").is_none() && v["post_info"].get("description").is_none(), "empty text is left out");
    }

    #[test]
    fn photo_posts_are_refused_before_asking_tiktok_when_they_break_a_limit() {
        let ok = |p: &PhotoPost, u: &[String]| validate_photo_post(p, u, &creator());
        assert!(ok(&photo_post(), &urls(35)).is_ok() && ok(&photo_post(), &urls(2)).is_ok());
        assert_eq!(ok(&photo_post(), &[]).unwrap_err(), "A photo post needs at least one photo.");
        assert_eq!(ok(&photo_post(), &urls(36)).unwrap_err(), "A TikTok photo post holds at most 35 photos; this one has 36.");
        let mut p = photo_post();
        p.cover_index = 2;
        assert!(ok(&p, &urls(2)).unwrap_err().starts_with("The cover must be one of the 2 photos"));
        p.cover_index = 0;
        p.title = "a".repeat(90);
        assert!(ok(&p, &urls(1)).is_ok());
        p.title = "a".repeat(89) + "😀"; // 91 UTF-16 units, 90 characters
        assert_eq!(ok(&p, &urls(1)).unwrap_err(), "The title is longer than 90 characters.");
        p.title.clear();
        p.description = "d".repeat(4000);
        assert!(ok(&p, &urls(1)).is_ok());
        p.description.push('d');
        assert_eq!(ok(&p, &urls(1)).unwrap_err(), "The description is longer than 4000 characters.");
        p.description.clear();
        p.privacy_level = "MUTUAL_FOLLOW_FRIENDS".into();
        assert!(ok(&p, &urls(1)).unwrap_err().contains("does not allow") && ok(&p, &urls(1)).unwrap_err().contains("SELF_ONLY, PUBLIC_TO_EVERYONE"));
        p.privacy_level = "EVERYONE".into();
        assert_eq!(ok(&p, &urls(1)).unwrap_err(), "Choose who can see the post.");
        for bad in ["http://x.example/a.jpg", "https://u@x.example/a.jpg", "https:///a.jpg", "https://x.example/a b.jpg", "https://x.example/a.jpg#f", "ftp://x/a"] {
            assert!(!photo_url_ok(bad), "{bad}");
            assert!(ok(&photo_post(), &[bad.to_owned()]).unwrap_err().starts_with("Photo 1 does not have an https address"));
        }
    }

    #[test]
    fn photo_sizes_and_failures_are_explained() {
        assert!(photo_size_ok(1080, 1920).is_ok() && photo_size_ok(1920, 1080).is_ok() && photo_size_ok(1, 1).is_ok());
        assert!(photo_size_ok(1081, 1920).unwrap_err().contains("1081x1920") && photo_size_ok(1080, 1921).is_err() && photo_size_ok(0, 5).is_err());
        assert_eq!(parse_photo_init(r#"{"data":{"publish_id":"p_pub_url~v2.1"},"error":{"code":"ok","message":""}}"#).unwrap(), "p_pub_url~v2.1");
        assert!(matches!(parse_photo_init(r#"{"data":{},"error":{"code":"url_ownership_unverified","message":"m"}}"#), Err(ApiError::Api { code, .. }) if code == "url_ownership_unverified"));
        assert!(matches!(parse_photo_init(r#"{"data":{}}"#), Err(ApiError::Malformed(_))));
        for (code, word) in [("url_ownership_unverified", "URL properties"), ("unaudited_client_can_only_post_to_private_accounts", "private"), ("privacy_level_option_mismatch", "privacy level"), ("spam_risk_too_many_posts", "daily limit"), ("rate_limit_exceeded", "limiting requests"), ("photo_pull_failed", "download")] {
            assert!(explain_photo_reason(code).contains(word), "{code}: {}", explain_photo_reason(code));
        }
        assert_eq!(explain_photo_reason("mystery"), "TikTok reported: mystery.");
    }

    #[test]
    fn the_video_body_and_messages_are_unchanged_by_photo_support() {
        let opts = PostOptions { privacy_level: "SELF_ONLY".into(), caption: "c".into(), disable_comment: false, disable_duet: true, disable_stitch: false, ai_label: true };
        let v: Value = serde_json::from_str(&init_body(&opts, 10, 10, 1)).unwrap();
        assert_eq!(v, serde_json::json!({
            "post_info": {"title": "c", "privacy_level": "SELF_ONLY", "disable_duet": true, "disable_comment": false, "disable_stitch": false, "brand_content_toggle": false, "brand_organic_toggle": false, "is_aigc": true},
            "source_info": {"source": "FILE_UPLOAD", "video_size": 10, "chunk_size": 10, "total_chunk_count": 1},
        }));
        assert_eq!(PUBLISH_INIT_URL, "https://open.tiktokapis.com/v2/post/publish/video/init/");
        assert_eq!(explain_failure("spam_risk_too_many_posts").1, false);
    }
}
