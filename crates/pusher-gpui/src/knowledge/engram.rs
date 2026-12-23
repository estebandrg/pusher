//! A blocking client for the owner's local Engram, over loopback HTTP only.
//!
//! std-only on purpose: Pusher needs a handful of JSON calls, not a new
//! dependency. Every call blocks, so callers run them on the background
//! executor, never on the UI thread.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const TIMEOUT: Duration = Duration::from_secs(6);
const MAX_BODY: u64 = 4 * 1024 * 1024;
pub const DEFAULT_PORT: u16 = 7437;
/// Stable namespace, independent of mutable display names. Do not send the
/// owner's filesystem path to Engram or reuse the repository project.
pub fn marketing_project(dir: &std::path::Path, workspace: i64) -> String {
    let store = dir.as_os_str().as_encoded_bytes().iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    format!("pusher-marketing-{store:016x}-{workspace}")
}
pub const MAX_TITLE: usize = 120;
pub const MAX_TEXT: usize = 2_000;

// ---------------------------------------------------------------- errors --

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Nothing is listening: Engram is stopped.
    NotRunning,
    /// Something is there but did not answer (timeout, reset, ...).
    NoAnswer(String),
    /// Engram answered with an error status.
    Http { status: u16, message: String },
    /// The answer is not what Engram sends.
    BadReply(String),
    /// The configuration asks for something Pusher refuses (a remote host).
    Refused(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotRunning => write!(f, "Engram is not running. Start it with `engram run -d`."),
            Error::NoAnswer(why) => write!(f, "Engram did not answer: {why}"),
            Error::Http { status, message } => write!(f, "Engram answered {status}: {message}"),
            Error::BadReply(why) => write!(f, "Pusher cannot read Engram's reply: {why}"),
            Error::Refused(why) => write!(f, "{why}"),
        }
    }
}

// -------------------------------------------------------------- endpoint --

/// Where Engram listens. Only loopback is accepted: Pusher never sends a
/// decision to another machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    addr: SocketAddr,
}

impl Endpoint {
    pub fn loopback(port: u16) -> Self {
        Self { addr: SocketAddr::from((Ipv4Addr::LOCALHOST, port)) }
    }

    /// `url` (ENGRAM_URL) wins over `port` (ENGRAM_PORT); the default is 7437.
    pub fn parse(url: Option<&str>, port: Option<&str>) -> Result<Self, String> {
        if let Some(url) = url.map(str::trim).filter(|u| !u.is_empty()) {
            let rest = url
                .strip_prefix("http://")
                .ok_or("ENGRAM_URL must be an http:// loopback address; Pusher only talks to a local Engram")?;
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            if authority.contains('@') {
                return Err("ENGRAM_URL must not carry credentials".into());
            }
            let (host, url_port) = split_host_port(authority)?;
            let ip = match host {
                "127.0.0.1" | "localhost" => std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
                "[::1]" => std::net::IpAddr::V6(Ipv6Addr::LOCALHOST),
                other => {
                    return Err(format!(
                        "ENGRAM_URL host {other:?} is not loopback; Pusher only talks to a local Engram"
                    ));
                }
            };
            return Ok(Self { addr: SocketAddr::new(ip, url_port.unwrap_or(80)) });
        }
        let port = match port.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => p.parse::<u16>().map_err(|_| format!("ENGRAM_PORT {p:?} is not a port"))?,
            None => DEFAULT_PORT,
        };
        Ok(Self::loopback(port))
    }

    fn host_header(&self) -> String {
        match self.addr {
            SocketAddr::V4(a) => format!("{}:{}", a.ip(), a.port()),
            SocketAddr::V6(a) => format!("[{}]:{}", a.ip(), a.port()),
        }
    }
}

fn split_host_port(authority: &str) -> Result<(&str, Option<u16>), String> {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']').ok_or("ENGRAM_URL has an unclosed [")?;
        let host = &authority[..end + 2];
        let after = &rest[end + 1..];
        (host, after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port = match port {
        Some(p) => Some(p.parse::<u16>().map_err(|_| format!("ENGRAM_URL port {p:?} is not a port"))?),
        None => None,
    };
    Ok((host, port))
}

// ---------------------------------------------------------------- memory --

/// One Engram observation, as far as Pusher shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub content: String,
    pub topic_key: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub revisions: i64,
}

impl Memory {
    pub fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        Some(Self {
            id: value.get("id")?.as_i64()?,
            kind: ["type", "kind"]
                .iter()
                .find_map(|k| value.get(*k).and_then(Value::as_str))
                .unwrap_or("memory")
                .to_owned(),
            title: value.get("title").and_then(Value::as_str)?.to_owned(),
            content: text("content"),
            topic_key: value
                .get("topic_key")
                .and_then(Value::as_str)
                .filter(|k| !k.is_empty())
                .map(str::to_owned),
            created_at: text("created_at"),
            updated_at: text("updated_at"),
            revisions: value.get("revision_count").and_then(Value::as_i64).unwrap_or(1),
        })
    }
}

/// A list answer: a bare array, or an object holding one.
pub fn parse_memories(value: &Value) -> Vec<Memory> {
    let list = value
        .as_array()
        .or_else(|| ["observations", "results"].iter().find_map(|k| value.get(*k)?.as_array()));
    list.map(|items| items.iter().filter_map(Memory::from_value).collect())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    What,
    Why,
    Where,
    Learned,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Section::What => "What",
            Section::Why => "Why",
            Section::Where => "Where",
            Section::Learned => "Learned",
        }
    }

    fn by_name(name: &str) -> Option<Self> {
        [Section::What, Section::Why, Section::Where, Section::Learned]
            .into_iter()
            .find(|s| s.label().eq_ignore_ascii_case(name))
    }
}

fn marker(line: &str) -> Option<(Section, &str)> {
    let t = line.trim_start();
    if let Some(r) = t.strip_prefix("**") {
        let end = r.find("**")?;
        let name = r[..end].trim().trim_end_matches(':').trim();
        let rest = r[end + 2..].trim_start_matches(':').trim();
        return Section::by_name(name).map(|s| (s, rest));
    }
    let name = t.strip_prefix("## ")?.trim().trim_end_matches(':').trim();
    Section::by_name(name).map(|s| (s, ""))
}

/// Split a memory's content into its What / Why / Where / Learned sections.
/// Text before the first marker comes back as `lead`; content without any
/// marker is all `lead`.
pub fn sections(content: &str) -> (String, Vec<(Section, String)>) {
    let mut lead = String::new();
    let mut out: Vec<(Section, String)> = Vec::new();
    for line in content.lines() {
        if let Some((section, rest)) = marker(line) {
            out.push((section, rest.to_owned()));
        } else if let Some((_, text)) = out.last_mut() {
            text.push('\n');
            text.push_str(line);
        } else {
            lead.push_str(line);
            lead.push('\n');
        }
    }
    let out = out
        .into_iter()
        .map(|(s, t)| (s, t.trim().to_owned()))
        .filter(|(_, t)| !t.is_empty())
        .collect();
    (lead.trim().to_owned(), out)
}

// -------------------------------------------------------------- decision --

/// A decision the owner records. Validated once, here, so the outbox and
/// the HTTP call can trust it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub operation_id: String,
    pub title: String,
    pub what: String,
    pub why: String,
}

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn new_operation_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("pusher-{nanos}-{}-{}", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed))
}

impl Decision {
    pub fn new(operation_id: &str, title: &str, what: &str, why: &str) -> Result<Self, String> {
        let (title, what, why) = (title.trim(), what.trim(), why.trim());
        if title.is_empty() {
            return Err("Give the decision a title.".into());
        }
        if title.chars().count() > MAX_TITLE || title.contains(['\n', '\r']) {
            return Err(format!("The title must be one line of at most {MAX_TITLE} characters."));
        }
        if what.is_empty() {
            return Err("Say what was decided.".into());
        }
        if what.chars().count() > MAX_TEXT || why.chars().count() > MAX_TEXT {
            return Err(format!("Keep each text under {MAX_TEXT} characters."));
        }
        if operation_id.is_empty() || operation_id.len() > 128 || operation_id.chars().any(char::is_control) {
            return Err("The operation id is not valid.".into());
        }
        Ok(Self {
            operation_id: operation_id.to_owned(),
            title: title.to_owned(),
            what: what.to_owned(),
            why: why.to_owned(),
        })
    }

    /// Stable per title, so recording the same decision again updates it.
    pub fn topic_key(&self) -> String {
        format!("decision/{}", slug(&self.title))
    }

    pub fn content(&self) -> String {
        let mut content = format!("**What**: {}\n", self.what);
        if !self.why.is_empty() {
            content.push_str(&format!("**Why**: {}\n", self.why));
        }
        content.push_str("**Where**: recorded from Pusher's Decisions tab\n");
        content
    }
}

pub fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let short: String = out.chars().take(60).collect();
    let short = short.trim_end_matches('-');
    if short.is_empty() { "untitled".into() } else { short.to_owned() }
}

// ---------------------------------------------------------------- client --

#[derive(Clone)]
pub struct Engram {
    endpoint: Endpoint,
    token: Option<String>,
    project: String,
    session: Arc<Mutex<Option<String>>>,
}

impl Engram {
    pub fn new(endpoint: Endpoint, token: Option<String>, project: &str) -> Self {
        // A token with a line break would let it inject headers.
        let token = token.filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
        Self { endpoint, token, project: project.to_owned(), session: Arc::default() }
    }

    /// Where this client expects Engram, as `host:port`, for messages.
    pub fn address(&self) -> String {
        self.endpoint.host_header()
    }

    pub fn for_workspace(dir: &std::path::Path, workspace: i64) -> Result<Self, Error> {
        let url = std::env::var("ENGRAM_URL").ok();
        let port = std::env::var("ENGRAM_PORT").ok();
        let endpoint = Endpoint::parse(url.as_deref(), port.as_deref()).map_err(Error::Refused)?;
        let project = marketing_project(dir, workspace);
        Ok(Self::new(endpoint, std::env::var("ENGRAM_HTTP_TOKEN").ok(), &project))
    }

    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        let payload = body.map(Value::to_string);
        let raw = exchange(&self.endpoint, self.token.as_deref(), method, path, payload.as_deref())?;
        let (status, body) = parse_response(&raw)?;
        let json: Option<Value> = serde_json::from_slice(&body).ok();
        if !(200..300).contains(&status) {
            let message = json
                .as_ref()
                .and_then(|j| j.get("error")?.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("HTTP {status}"));
            return Err(Error::Http { status, message });
        }
        json.ok_or_else(|| Error::BadReply("the answer is not JSON".into()))
    }

    /// The newest memories of the project.
    pub fn recent(&self, limit: usize) -> Result<Vec<Memory>, Error> {
        let path = format!("/observations/recent?project={}&limit={limit}", encode(&self.project));
        self.listing(&path)
    }

    /// A list read. A project Engram has never seen has no memories yet; that
    /// is an empty list, not a failure.
    fn listing(&self, path: &str) -> Result<Vec<Memory>, Error> {
        match self.request("GET", path, None) {
            Ok(mut v) => {
                // A workspace decision must be positively attributed. Search
                // and recent use different envelopes, but share this guard.
                let list = if v.is_array() { &mut v } else if v.get("observations").is_some() {
                    &mut v["observations"]
                } else if v.get("results").is_some() {
                    &mut v["results"]
                } else {
                    return Ok(Vec::new());
                };
                if let Some(rows) = list.as_array_mut() {
                    rows.retain(|row| {
                        row["project"].as_str() == Some(self.project.as_str())
                            && row["type"].as_str().or_else(|| row["kind"].as_str()) == Some("decision")
                    });
                }
                Ok(parse_memories(&v))
            }
            Err(Error::Http { message, .. }) if message.to_ascii_lowercase().contains("not found") => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Memory>, Error> {
        let path = format!("/search?q={}&project={}&limit={limit}", encode(query), encode(&self.project));
        self.listing(&path)
    }

    pub fn memory(&self, id: i64) -> Result<Option<Memory>, Error> {
        match self.request("GET", &format!("/observations/{id}"), None) {
            Ok(v) => Ok(Memory::from_value(&v)),
            Err(Error::Http { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn ensure_session(&self) -> Result<String, Error> {
        let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = guard.as_ref() {
            return Ok(id.clone());
        }
        let id = new_operation_id();
        self.request("POST", "/sessions", Some(&json!({ "id": id, "project": self.project })))?;
        *guard = Some(id.clone());
        Ok(id)
    }

    /// Record a decision. The topic key makes a repeat an update, and the
    /// operation id makes a replay after a lost answer safe.
    pub fn save(&self, decision: &Decision) -> Result<i64, Error> {
        let session = self.ensure_session()?;
        let body = json!({
            "session_id": session,
            "type": "decision",
            "title": decision.title,
            "content": decision.content(),
            "project": self.project,
            "scope": "project",
            "topic_key": decision.topic_key(),
            "operation_id": decision.operation_id,
            "capture_prompt": false,
        });
        let answer = self.request("POST", "/observations", Some(&body))?;
        Ok(answer.get("id").and_then(Value::as_i64).unwrap_or(0))
    }
}

// ------------------------------------------------------------------ http --

fn connect_error(e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::ConnectionRefused {
        Error::NotRunning
    } else {
        Error::NoAnswer(e.to_string())
    }
}

fn exchange(
    endpoint: &Endpoint,
    token: Option<&str>,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<Vec<u8>, Error> {
    let mut stream = TcpStream::connect_timeout(&endpoint.addr, TIMEOUT).map_err(connect_error)?;
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept: application/json\r\nUser-Agent: pusher-gpui\r\n",
        endpoint.host_header()
    );
    if let Some(token) = token {
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    match body {
        Some(b) => head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}", b.len())),
        None => head.push_str("\r\n"),
    }
    stream.write_all(head.as_bytes()).map_err(|e| Error::NoAnswer(e.to_string()))?;
    let mut raw = Vec::new();
    (&mut stream)
        .take(MAX_BODY + 1)
        .read_to_end(&mut raw)
        .map_err(|e| Error::NoAnswer(e.to_string()))?;
    if raw.len() as u64 > MAX_BODY {
        return Err(Error::BadReply("the answer is larger than 4 MiB".into()));
    }
    Ok(raw)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

pub fn parse_response(raw: &[u8]) -> Result<(u16, Vec<u8>), Error> {
    let bad = |why: &str| Error::BadReply(why.to_owned());
    let split = find(raw, b"\r\n\r\n").ok_or_else(|| bad("incomplete HTTP reply"))?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| bad("the headers are not text"))?;
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| bad("not an HTTP reply"))?;
    let (mut chunked, mut length) = (false, None);
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            if key == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            } else if key == "content-length" {
                length = value.parse::<usize>().ok();
            }
        }
    }
    let rest = &raw[split + 4..];
    let body = if chunked {
        decode_chunked(rest).ok_or_else(|| bad("malformed chunked body"))?
    } else if let Some(n) = length {
        if rest.len() < n {
            return Err(bad("the body is truncated"));
        }
        rest[..n].to_vec()
    } else {
        rest.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = find(data, b"\r\n")?;
        let size = usize::from_str_radix(std::str::from_utf8(&data[..eol]).ok()?.split(';').next()?.trim(), 16).ok()?;
        data = &data[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        if data.len() < size + 2 || &data[size..size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

/// Percent-encode one URL component.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ----------------------------------------------------------------- tests --

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    #[test]
    fn endpoint_prefers_url_then_port_then_default_and_stays_on_loopback() {
        assert_eq!(Endpoint::parse(None, None).unwrap(), Endpoint::loopback(7437));
        assert_eq!(Endpoint::parse(None, Some(" 7500 ")).unwrap(), Endpoint::loopback(7500));
        assert_eq!(Endpoint::parse(Some("http://localhost:7600/"), Some("7500")).unwrap(), Endpoint::loopback(7600));
        assert_eq!(Endpoint::parse(Some("http://127.0.0.1"), None).unwrap(), Endpoint::loopback(80));
        let v6 = Endpoint::parse(Some("http://[::1]:7437/health"), None).unwrap();
        assert_eq!(v6.host_header(), "[::1]:7437");
        for bad in ["https://127.0.0.1:7437", "http://10.0.0.5:7437", "http://example.com", "http://u:p@127.0.0.1:1", "http://127.0.0.1:99999"] {
            assert!(Endpoint::parse(Some(bad), None).is_err(), "{bad}");
        }
        assert!(Endpoint::parse(None, Some("abc")).is_err());
    }

    #[test]
    fn response_parser_handles_length_chunked_and_errors() {
        let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]";
        assert_eq!(parse_response(ok).unwrap(), (200, b"[]".to_vec()));
        let chunked = b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"id\r\n5;ext=1\r\n\":7}\n\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), (201, b"{\"id\":7}\n".to_vec()));
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n[]").is_err());
        assert!(parse_response(b"garbage").is_err());
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n").is_err());
    }

    #[test]
    fn components_are_percent_encoded() {
        assert_eq!(encode("a b&c=ñ"), "a%20b%26c%3D%C3%B1");
        assert_eq!(encode("safe-_.~09azAZ"), "safe-_.~09azAZ");
    }

    #[test]
    fn memories_parse_from_arrays_and_wrapped_lists_and_skip_bad_rows() {
        let list = json!([
            {"id": 3, "type": "decision", "title": "T", "content": "C", "topic_key": "decision/t",
             "updated_at": "2026-12-16T10:00:00Z", "revision_count": 2},
            {"id": "bad", "title": "skipped"},
            {"id": 4, "title": "No type"}
        ]);
        let memories = parse_memories(&list);
        assert_eq!(memories.len(), 2);
        assert_eq!((memories[0].id, memories[0].kind.as_str(), memories[0].revisions), (3, "decision", 2));
        assert_eq!(memories[0].topic_key.as_deref(), Some("decision/t"));
        assert_eq!(memories[1].kind, "memory");
        assert_eq!(parse_memories(&json!({"results": [{"id": 1, "title": "R"}]})).len(), 1);
        assert!(parse_memories(&json!({"error": "x"})).is_empty());
    }

    #[test]
    fn sections_split_bold_and_heading_markers_and_keep_the_lead() {
        let (lead, parts) = sections("Intro line\n**What**: Use SQLite\nfor jobs\n**Why:** durable\n## Where\nstore.rs\n**Other**: ignored text");
        assert_eq!(lead, "Intro line");
        assert_eq!(parts[0], (Section::What, "Use SQLite\nfor jobs".to_owned()));
        assert_eq!(parts[1], (Section::Why, "durable".to_owned()));
        assert_eq!(parts[2].0, Section::Where);
        assert!(parts[2].1.starts_with("store.rs"));
        let (lead, parts) = sections("just prose\nno markers");
        assert_eq!(lead, "just prose\nno markers");
        assert!(parts.is_empty());
    }

    #[test]
    fn decisions_validate_and_derive_a_stable_topic_key() {
        let d = Decision::new("op-1", "  Use WAL mode  ", " keep synchronous FULL ", "").unwrap();
        assert_eq!(d.title, "Use WAL mode");
        assert_eq!(d.topic_key(), "decision/use-wal-mode");
        assert!(d.content().starts_with("**What**: keep synchronous FULL\n"));
        assert!(!d.content().contains("**Why**"));
        assert!(Decision::new("op", "", "x", "").is_err());
        assert!(Decision::new("op", "t", "  ", "").is_err());
        assert!(Decision::new("op", "two\nlines", "x", "").is_err());
        assert!(Decision::new("op", &"t".repeat(121), "x", "").is_err());
        assert!(Decision::new("op", "t", &"w".repeat(2001), "").is_err());
        assert!(Decision::new("", "t", "x", "").is_err());
        assert_eq!(slug("¡Hola,   Mundo!! "), "hola-mundo");
        assert_eq!(slug("***"), "untitled");
        assert!(slug(&"ab ".repeat(40)).chars().count() <= 60);
    }

    /// A one-shot local server: reads one request, replies with `reply`.
    fn serve_once(reply: &'static [u8]) -> (Endpoint, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = Endpoint::loopback(listener.local_addr().unwrap().port());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // Close the port before replying, so a follow-up connection is refused for certain.
            drop(listener);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                let end = line == "\r\n";
                request.push_str(&line);
                if end {
                    break;
                }
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(std::str::from_utf8(&body).unwrap());
            stream.write_all(reply).unwrap();
            request
        });
        (endpoint, handle)
    }

    #[test]
    fn marketing_reads_exclude_other_workspaces_and_development() {
        let (endpoint, server) = serve_once(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n[{\"id\":1,\"type\":\"decision\",\"title\":\"Build\",\"project\":\"pusher\"},{\"id\":2,\"type\":\"decision\",\"title\":\"Campaign\",\"project\":\"marketing-2\"},{\"id\":3,\"type\":\"decision\",\"title\":\"Other\",\"project\":\"marketing-3\"}]");
        let notes = Engram::new(endpoint, None, "marketing-2").recent(10).unwrap();
        assert_eq!(notes.iter().map(|note| note.id).collect::<Vec<_>>(), [2]);
        assert!(server.join().unwrap().contains("project=marketing-2&"));
    }

    #[test]
    fn unscoped_and_non_decision_records_stay_out_of_workspace_decisions() {
        let (endpoint, server) = serve_once(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n[{\"id\":1,\"title\":\"No project\",\"type\":\"decision\"},{\"id\":2,\"title\":\"Other\",\"project\":\"pusher-marketing-test-2\",\"type\":\"bugfix\"}]");
        let notes = Engram::new(endpoint, None, "pusher-marketing-test-2").recent(10).unwrap();
        assert!(notes.is_empty());
        server.join().unwrap();
    }

    #[test]
    fn recent_sends_a_project_scoped_get_and_parses_the_list() {
        let (endpoint, server) = serve_once(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n[{\"id\":9,\"type\":\"decision\",\"title\":\"A\",\"project\":\"pusher\"}]");
        let engram = Engram::new(endpoint, Some("secret".into()), "pusher");
        let list = engram.recent(5).unwrap();
        assert_eq!(list.len(), 1);
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /observations/recent?project=pusher&limit=5 HTTP/1.1\r\n"), "{request}");
        assert!(request.contains("Authorization: Bearer secret\r\n"));
        assert!(request.contains("Host: 127.0.0.1:"));
    }

    #[test]
    fn save_opens_one_session_then_posts_the_decision() {
        // First connection: POST /sessions. Second: POST /observations.
        let (endpoint, first) = serve_once(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        let engram = Engram::new(endpoint, None, "pusher");
        let d = Decision::new("op-7", "Use WAL", "keep it", "durability").unwrap();
        // The session call succeeds; the observation call finds nothing listening.
        let outcome = engram.save(&d);
        let request = first.join().unwrap();
        assert!(request.starts_with("POST /sessions HTTP/1.1\r\n"), "{request}");
        assert!(request.contains("\"project\":\"pusher\""));
        assert_eq!(outcome, Err(Error::NotRunning));
        assert!(engram.session.lock().unwrap().is_some(), "the session is remembered");
    }

    #[test]
    fn errors_separate_a_stopped_engram_from_a_bad_answer() {
        let closed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        assert_eq!(Engram::new(Endpoint::loopback(port), None, "p").recent(1), Err(Error::NotRunning));
        let (endpoint, server) = serve_once(b"HTTP/1.1 409 Conflict\r\nContent-Length: 29\r\nConnection: close\r\n\r\n{\"error\":\"project not found\"}");
        // A project Engram has never seen is an empty list, not an error.
        assert_eq!(Engram::new(endpoint, None, "p").recent(1), Ok(Vec::new()));
        server.join().unwrap();
        let (endpoint, server) = serve_once(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 21\r\nConnection: close\r\n\r\n{\"error\":\"disk full\"}");
        let error = Engram::new(endpoint, None, "p").recent(1).unwrap_err();
        server.join().unwrap();
        assert_eq!(error, Error::Http { status: 500, message: "disk full".into() });
        let (endpoint, server) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nnope");
        assert!(matches!(Engram::new(endpoint, None, "p").recent(1), Err(Error::BadReply(_))));
        server.join().unwrap();
    }

    #[test]
    fn a_token_with_a_line_break_is_dropped_not_injected() {
        let engram = Engram::new(Endpoint::loopback(1), Some("a\r\nX-Evil: 1".into()), "p");
        assert!(engram.token.is_none());
    }

    /// Kills the throwaway Engram when the test ends, however it ends.
    struct Throwaway(std::process::Child, std::path::PathBuf);

    impl Drop for Throwaway {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    /// Needs the `engram` binary. Starts a private server on a free port with
    /// its own data directory, so the owner's real memories are never touched.
    #[test]
    #[ignore = "starts a throwaway `engram serve` with a temporary data directory"]
    fn isolated_engram_round_trip_and_topic_upsert() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("pusher-engram-it-{}-{port}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A shell starts it so the data directory is set for that one process only.
        let script = format!(
            "unset ENGRAM_URL ENGRAM_PORT ENGRAM_HTTP_TOKEN; ENGRAM_DATA_DIR='{}' exec engram serve {port}",
            dir.display()
        );
        let child = std::process::Command::new("sh")
            .args(["-c", &script])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("sh must start");
        let _guard = Throwaway(child, dir);
        let engram = Engram::new(Endpoint::loopback(port), None, "pusher-it");
        let started = std::time::Instant::now();
        loop {
            match engram.recent(1) {
                Ok(_) => break,
                Err(Error::NotRunning) if started.elapsed() < Duration::from_secs(15) => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                Err(e) => panic!("the throwaway Engram did not come up: {e}"),
            }
        }
        assert!(engram.recent(5).unwrap().is_empty(), "a new project has no memories");

        let first = Decision::new(&new_operation_id(), "Render one video at a time", "One render at a time", "RAM").unwrap();
        engram.save(&first).expect("save a decision");
        let list = engram.recent(5).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].kind.as_str(), list[0].title.as_str()), ("decision", "Render one video at a time"));
        assert_eq!(list[0].topic_key.as_deref(), Some("decision/render-one-video-at-a-time"));
        let (_, parts) = sections(&list[0].content);
        assert_eq!(parts[0], (Section::What, "One render at a time".to_owned()));
        assert_eq!(parts[1], (Section::Why, "RAM".to_owned()));

        // The same title again is an update of the same memory, not a duplicate.
        let again = Decision::new(&new_operation_id(), "Render one video at a time", "Still one at a time", "RAM and CPU").unwrap();
        engram.save(&again).unwrap();
        let list = engram.recent(5).unwrap();
        assert_eq!(list.len(), 1, "same topic key updates in place");
        assert!(list[0].revisions >= 2, "revision count: {}", list[0].revisions);
        assert!(list[0].content.contains("Still one at a time"));

        // Replaying the exact same operation is safe.
        engram.save(&again).unwrap();
        assert_eq!(engram.recent(5).unwrap().len(), 1);

        // Search and read-by-id see it too.
        assert_eq!(engram.search("render", 5).unwrap().len(), 1);
        let one = engram.memory(list[0].id).unwrap().expect("by id");
        assert_eq!(one.id, list[0].id);

        // Reopening a workspace builds a new client. The same title in
        // another campaign or the repository must not replace its decision.
        let campaign = |id| Engram::new(Endpoint::loopback(port), None,
            &marketing_project(std::path::Path::new("/test-store"), id));
        for (client, audience) in [
            (campaign(1), "Runners"),
            (campaign(2), "Designers"),
            (Engram::new(Endpoint::loopback(port), None, "pusher"), "Developers"),
        ] {
            client.save(&Decision::new(&new_operation_id(), "Audience", audience, "").unwrap()).unwrap();
        }
        for (id, audience) in [(2, "Designers"), (1, "Runners"), (2, "Designers")] {
            let reopened = campaign(id);
            for notes in [reopened.recent(10).unwrap(), reopened.search("Audience", 10).unwrap()] {
                assert_eq!(notes.len(), 1, "workspace {id}");
                assert!(notes[0].content.contains(audience));
            }
        }

        // Other projects stay empty: Pusher never reads across projects.
        assert!(Engram::new(Endpoint::loopback(port), None, "someone-else").recent(5).unwrap().is_empty());
    }
}

#[cfg(test)]
mod marketing_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn marketing_identity_is_stable_and_never_uses_the_build_project() {
        let a = marketing_project(Path::new("/one"), 1);
        assert_ne!(a, "pusher");
        assert_eq!(a, marketing_project(Path::new("/one"), 1));
        assert_ne!(a, marketing_project(Path::new("/one"), 2));
        assert_ne!(a, marketing_project(Path::new("/two"), 1));
    }
}
