//! What YouTube and Instagram linking share: the standard PKCE challenge,
//! query parsing, one error type that names the network, trusted upload
//! hosts, and a redaction for any text that might carry a secret.
//! (TikTok keeps its own, older helpers in `tiktok`.)

use crate::tiktok::{sha256, urldecode, urlencode};

/// An answer from a network's API that says no, or one that cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialError {
    pub network: &'static str,
    /// The provider's own code or reason (`invalid_grant`, `quotaExceeded`, `190`).
    pub code: String,
    pub message: String,
    /// The owner has to link again: the grant is gone, expired or revoked.
    pub relink: bool,
}

impl SocialError {
    pub fn new(network: &'static str, code: &str, message: &str, relink: bool) -> Self {
        Self { network, code: code.to_owned(), message: message.to_owned(), relink }
    }

    pub fn malformed(network: &'static str, what: &str) -> Self {
        Self::new(network, "malformed", &format!("unreadable answer ({what})"), false)
    }
}

impl std::fmt::Display for SocialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.code.as_str(), self.message.is_empty()) {
            ("malformed", _) => write!(f, "{} sent {}", self.network, self.message),
            (code, true) => write!(f, "{} answered {code}", self.network),
            (code, false) => write!(f, "{} answered {code}: {}", self.network, self.message),
        }
    }
}

/// base64url without padding (RFC 4648 §5).
pub fn base64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        if c.len() > 1 {
            out.push(A[(n >> 6) as usize & 63] as char);
        }
        if c.len() > 2 {
            out.push(A[n as usize & 63] as char);
        }
    }
    out
}

/// The standard PKCE `S256` challenge: base64url of the SHA-256 of the verifier
/// (TikTok alone uses hex; see `tiktok::code_challenge`).
pub fn pkce_challenge(verifier: &str) -> String {
    base64url(&sha256(verifier.as_bytes()))
}

/// `a=1&b=%20` decoded. `None` on a malformed escape.
pub fn query_pairs(query: &str) -> Option<Vec<(String, String)>> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            Some((urldecode(k)?, urldecode(&v.replace('+', "%20"))?))
        })
        .collect()
}

/// Build `base?k=v&...` with every value escaped.
pub fn with_query(base: &str, pairs: &[(&str, &str)]) -> String {
    let q: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v))).collect();
    format!("{base}{}{}", if base.contains('?') { "&" } else { "?" }, q.join("&"))
}

/// The video goes only to a host of the network over HTTPS (`suffixes` are
/// domain suffixes such as `.googleapis.com`); `local` also allows a loopback
/// stand-in for tests.
pub fn trusted_url(url: &str, suffixes: &[&str], local: bool) -> bool {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(r) => (true, r),
        None => match url.strip_prefix("http://") {
            Some(r) => (false, r),
            None => return false,
        },
    };
    // Browsers and many clients read a backslash as a slash: never trust a URL that has one.
    if url.contains('\\') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // No userinfo, no IPv6 literal; an optional numeric port.
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if port.is_some_and(|p| p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let host = host.to_ascii_lowercase();
    let label_ok = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if host.is_empty() || !host.split('.').all(label_ok) {
        return false;
    }
    if secure && suffixes.iter().any(|s| host.ends_with(s) || host == s.trim_start_matches('.')) {
        return true;
    }
    local && (host == "127.0.0.1" || host == "localhost")
}

/// Text that may be shown or stored with every secret-looking value cut out.
pub fn redact(text: &str) -> String {
    let mut out = text.to_owned();
    for key in ["access_token=", "client_secret=", "refresh_token=", "code=", "Bearer ", "OAuth "] {
        let mut from = 0;
        while let Some(i) = out[from..].find(key) {
            let start = from + i + key.len();
            let end = out[start..].find(|c: char| c == '&' || c == '"' || c == '\'' || c.is_whitespace()).map_or(out.len(), |e| start + e);
            out.replace_range(start..end, "***");
            from = start + 3;
        }
    }
    out
}

/// A count the API sends as a number or as a string (`"1234"`, as YouTube does).
pub fn count(v: Option<&serde_json::Value>) -> Option<i64> {
    match v? {
        serde_json::Value::Number(n) => n.as_i64(),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_and_the_s256_challenge_match_rfc_7636() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
        // RFC 7636 appendix B.
        assert_eq!(pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn queries_round_trip_and_bad_escapes_are_refused() {
        let url = with_query("https://x/a", &[("redirect_uri", "http://127.0.0.1:1/callback/"), ("scope", "a b")]);
        assert_eq!(url, "https://x/a?redirect_uri=http%3A%2F%2F127.0.0.1%3A1%2Fcallback%2F&scope=a%20b");
        let pairs = query_pairs(url.split_once('?').unwrap().1).unwrap();
        assert_eq!(pairs, vec![("redirect_uri".to_owned(), "http://127.0.0.1:1/callback/".to_owned()), ("scope".to_owned(), "a b".to_owned())]);
        assert_eq!(query_pairs("a=b+c").unwrap(), vec![("a".to_owned(), "b c".to_owned())]);
        assert!(query_pairs("a=%zz").is_none());
        assert!(with_query("https://x?a=1", &[("b", "2")]).ends_with("?a=1&b=2"));
    }

    #[test]
    fn only_the_networks_own_https_hosts_or_a_loopback_test_server_are_trusted() {
        let g = [".googleapis.com"];
        assert!(trusted_url("https://www.googleapis.com/upload/x?y=1", &g, false));
        assert!(trusted_url("https://googleapis.com/x", &g, false));
        for good in ["https://WWW.GoogleAPIs.com/x", "https://www.googleapis.com:443/x", "https://upload.googleapis.com", "https://www.googleapis.com?a=b", "https://www.googleapis.com/a%5Cb"] {
            assert!(trusted_url(good, &g, false), "{good}");
        }
        for bad in ["http://www.googleapis.com/x", "https://evil.example/x", "https://www.googleapis.com@evil.example/x", "https://evilgoogleapis.com/x", "ftp://x", "",
            "https://evil.example\\.googleapis.com/", "https://evil.example\\@www.googleapis.com/x", "https://www.googleapis.com\\@evil.example/x", "https://www.googleapis.com/x\\y",
            "https://user@www.googleapis.com/x", "https://user:pw@www.googleapis.com/x", "https://:@www.googleapis.com/", "https://www.googleapis.com:/x", "https://www.googleapis.com:44x/x",
            "https://www.googleapis.com.evil.example/x", "https://[::1]/x", "https://.googleapis.com/x", "https://a..googleapis.com/x", "https://www.googleapis.com /x", "https://www.googleapis.com%2f@evil.example/",
            "https:///www.googleapis.com/x", "https://evil.example?.googleapis.com/", "https://evil.example#.googleapis.com/"] {
            assert!(!trusted_url(bad, &g, false), "{bad}");
        }
        assert!(!trusted_url("http://127.0.0.1:9/x", &g, false));
        assert!(trusted_url("http://127.0.0.1:9/x", &g, true) && trusted_url("http://localhost:9/x", &g, true));
        assert!(!trusted_url("http://evil.example/x", &g, true));
    }

    #[test]
    fn redaction_cuts_out_every_secret_looking_value() {
        let r = redact("GET https://graph/me?access_token=ABC123&fields=id and Bearer XYZ then client_secret=S3 end");
        assert!(!r.contains("ABC123") && !r.contains("XYZ") && !r.contains("S3 "), "{r}");
        assert!(r.contains("fields=id") && r.contains("end"));
        assert_eq!(redact("nothing here"), "nothing here");
    }

    #[test]
    fn counts_may_be_numbers_or_strings() {
        let v = serde_json::json!({"a": 5, "b": "7", "c": "x"});
        assert_eq!((count(v.get("a")), count(v.get("b")), count(v.get("c")), count(v.get("d"))), (Some(5), Some(7), None, None));
    }
}
