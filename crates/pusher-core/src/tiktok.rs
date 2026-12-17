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
pub const SCOPES: [&str; 5] = ["user.info.basic", "user.info.profile", "user.info.stats", "video.upload", "video.publish"];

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
}
