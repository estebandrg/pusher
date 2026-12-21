//! HTTPS for the YouTube and Instagram connections, through the owner's
//! system `curl` like TikTok's (`tiktok::curl`): the whole request, tokens
//! included, travels on curl's stdin, never in a process list. Unlike the
//! TikTok helpers this one can send any header, send a whole file as the body
//! and read the response headers (YouTube's upload session is a `Location`).

use pusher_core::oauth::redact;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

pub enum Body<'a> {
    None,
    Form(&'a [(&'a str, &'a str)]),
    Json(&'a str),
    /// The contents of a file, streamed (a rendered video).
    File(&'a std::path::Path),
}

pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: Vec<(&'a str, String)>,
    pub body: Body<'a>,
    /// Plain http is allowed only for a loopback test server.
    pub allow_http: bool,
    pub max_time_secs: u32,
}

impl<'a> Request<'a> {
    pub fn new(method: &'a str, url: &'a str, allow_http: bool) -> Self {
        Self { method, url, headers: Vec::new(), body: Body::None, allow_http, max_time_secs: 60 }
    }

    pub fn header(mut self, name: &'a str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub fn bearer(self, token: &str) -> Self {
        self.header("Authorization", format!("Bearer {token}"))
    }

    pub fn body(mut self, body: Body<'a>) -> Self {
        self.body = body;
        self
    }

    pub fn max_time(mut self, secs: u32) -> Self {
        self.max_time_secs = secs;
        self
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn quote(v: &str) -> Result<String, String> {
    if v.chars().any(char::is_control) {
        return Err("a value contains a control character".into());
    }
    Ok(format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// The curl configuration for `req`. Values are quoted; one with a control
/// character is refused.
pub fn config(req: &Request<'_>) -> Result<String, String> {
    if !["GET", "POST", "PUT"].contains(&req.method) {
        return Err("unsupported method".into());
    }
    let mut c = String::new();
    c.push_str(&format!("silent\nshow-error\ninclude\nmax-time = {}\nmax-filesize = 4194304\n", req.max_time_secs));
    c.push_str(&format!("proto = \"{}\"\n", if req.allow_http { "=https,http" } else { "=https" }));
    c.push_str(&format!("url = {}\nrequest = \"{}\"\n", quote(req.url)?, req.method));
    c.push_str("write-out = \"\\n%{http_code}\"\n");
    // No `Expect: 100-continue` round trip before a big body.
    c.push_str("header = \"Expect:\"\n");
    for (k, v) in &req.headers {
        if k.contains(':') || k.chars().any(char::is_control) {
            return Err("a header name is not valid".into());
        }
        c.push_str(&format!("header = {}\n", quote(&format!("{k}: {v}"))?));
    }
    match &req.body {
        Body::None => {}
        Body::Form(pairs) => {
            c.push_str("header = \"Content-Type: application/x-www-form-urlencoded\"\n");
            for (k, v) in *pairs {
                c.push_str(&format!("data-urlencode = {}\n", quote(&format!("{k}={v}"))?));
            }
        }
        Body::Json(json) => {
            c.push_str("header = \"Content-Type: application/json; charset=UTF-8\"\n");
            c.push_str(&format!("data-raw = {}\n", quote(json)?));
        }
        Body::File(path) => {
            let p = path.to_string_lossy();
            if !p.starts_with('/') {
                return Err("a file to send must be an absolute path".into());
            }
            c.push_str(&format!("upload-file = {}\n", quote(&p)?));
        }
    }
    Ok(c)
}

/// Split curl's `--include` output (`HTTP/1.1 200 OK` head, blank line, body,
/// then `\n<status>` from write-out). Interim `1xx` heads are skipped.
pub fn parse_output(out: &str) -> Result<Response, String> {
    let (rest, code) = out.rsplit_once('\n').ok_or("no status line from curl")?;
    let status: u16 = code.trim().parse().map_err(|_| "unreadable status from curl")?;
    let mut rest = rest;
    loop {
        let (head, tail) = rest.split_once("\r\n\r\n").ok_or("no response head from curl")?;
        let first = head.lines().next().unwrap_or("");
        if first.split(' ').nth(1).is_some_and(|c| c.starts_with('1')) {
            rest = tail;
            continue;
        }
        let headers = head.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
        return Ok(Response { status, headers, body: tail.to_owned() });
    }
}

/// Send `req`. A transport failure is an error with secrets cut out.
pub fn send(req: &Request<'_>) -> Result<Response, String> {
    let config = config(req)?;
    let mut child = Command::new("curl")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl is required and could not start ({e})"))?;
    child.stdin.take().expect("piped").write_all(config.as_bytes()).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut err = String::new();
    child.stdout.take().expect("piped").read_to_end(&mut out).map_err(|e| e.to_string())?;
    child.stderr.take().expect("piped").read_to_string(&mut err).ok();
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        let why: String = redact(err.trim()).chars().take(200).collect();
        return Err(if why.is_empty() { format!("curl exited with {status}") } else { why });
    }
    parse_output(&String::from_utf8_lossy(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_keeps_secrets_on_stdin_quotes_values_and_refuses_control_characters() {
        let r = Request::new("POST", "https://x.example/a?b=1", false).bearer("tok\"en").header("offset", "0").body(Body::Form(&[("k", "v w")]));
        let c = config(&r).unwrap();
        assert!(c.contains("proto = \"=https\"") && c.contains("include") && c.contains("header = \"Authorization: Bearer tok\\\"en\"") && c.contains("data-urlencode = \"k=v w\""), "{c}");
        assert!(config(&Request::new("PUT", "http://127.0.0.1:1/u", true).body(Body::File(std::path::Path::new("/tmp/v.mp4")))).unwrap().contains("upload-file = \"/tmp/v.mp4\""));
        assert!(config(&Request::new("PUT", "http://127.0.0.1:1/u", true).body(Body::File(std::path::Path::new("v.mp4")))).is_err());
        assert!(config(&Request::new("POST", "https://x/\n", false)).is_err());
        assert!(config(&Request::new("POST", "https://x", false).header("Bad:Name", "v")).is_err());
        assert!(config(&Request::new("DELETE", "https://x", false)).is_err());
    }

    #[test]
    fn the_response_head_body_and_status_are_split_and_interim_heads_are_skipped() {
        let out = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nLocation: http://127.0.0.1:1/session\r\nContent-Type: application/json\r\n\r\n{\"id\":\"a\"}\n200";
        let r = parse_output(out).unwrap();
        assert_eq!((r.status, r.header("location"), r.body.as_str()), (200, Some("http://127.0.0.1:1/session"), "{\"id\":\"a\"}"));
        assert!(parse_output("garbage").is_err());
        let empty = parse_output("HTTP/1.1 204 No Content\r\n\r\n\n204").unwrap();
        assert_eq!((empty.status, empty.body.as_str()), (204, ""));
    }
}
