//! Minimal client for the local pusherd control socket.
//! One text command per line, one text reply per line.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

const IO_TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Clone)]
pub struct DaemonClient {
    socket_path: PathBuf,
}

impl DaemonClient {
    pub fn from_env() -> Self {
        let data_dir = std::env::var_os("PUSHER_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_default();
                home.join(".local/share/pusher")
            });
        Self {
            socket_path: data_dir.join("pusherd.sock"),
        }
    }

    pub fn data_dir(&self) -> PathBuf {
        self.socket_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn request(&self, line: &str) -> Result<String, String> {
        self.request_timeout(line, IO_TIMEOUT)
    }

    /// A model CLI listing can take seconds; the default timeout is for pings.
    pub fn request_timeout(&self, line: &str, timeout: Duration) -> Result<String, String> {
        let mut stream =
            UnixStream::connect(&self.socket_path).map_err(|e| format!("connect: {e}"))?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        stream
            .write_all(format!("{line}\n").as_bytes())
            .map_err(|e| format!("write: {e}"))?;
        stream.flush().map_err(|e| format!("flush: {e}"))?;
        let mut reader = BufReader::new(stream);
        let mut response = String::new();
        reader
            .read_line(&mut response)
            .map_err(|e| format!("read: {e}"))?;
        let response = response.trim().to_string();
        if response.is_empty() {
            Err("empty reply".into())
        } else {
            Ok(response)
        }
    }

    /// A daemon command that takes one JSON object: `ok <json>` becomes the
    /// value, `error: <reason>` becomes the error, anything else is unreadable.
    pub fn call(&self, name: &str, body: &serde_json::Value, timeout: Duration) -> Result<serde_json::Value, String> {
        let reply = self.request_timeout(&format!("{name} {body}"), timeout)?;
        parse_reply(&reply)
    }

    pub fn ping(&self) -> bool {
        matches!(self.request("ping"), Ok(reply) if reply == "pong")
    }

    pub fn enqueue(&self, project_dir: &str, output: &str) -> Result<String, String> {
        self.request(&format!("enqueue {project_dir} {output}"))
    }

    pub fn status(&self, id: i64) -> Result<String, String> {
        self.request(&format!("status {id}"))
    }
}

/// `ok <json>` -> the JSON; `error: <reason>` -> the reason.
pub fn parse_reply(reply: &str) -> Result<serde_json::Value, String> {
    if let Some(body) = reply.strip_prefix("ok ") {
        return serde_json::from_str(body).map_err(|e| format!("unreadable reply: {e}"));
    }
    match reply.strip_prefix("error: ") {
        Some(reason) => Err(reason.to_owned()),
        None => Err(format!("unexpected reply: {}", reply.chars().take(120).collect::<String>())),
    }
}

#[cfg(test)]
mod reply_tests {
    use super::*;

    #[test]
    fn replies_become_values_or_readable_errors() {
        assert_eq!(parse_reply("ok {\"job\":7}").unwrap()["job"], 7);
        assert_eq!(parse_reply("error: No model is assigned.").unwrap_err(), "No model is assigned.");
        assert!(parse_reply("ok {broken").unwrap_err().contains("unreadable"));
        assert!(parse_reply("pong").unwrap_err().contains("unexpected reply"));
    }
}
