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
    pub workspace: i64,
    pub root: PathBuf,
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
        Self::for_data_dir(data_dir)
    }

    pub fn for_data_dir(data_dir: PathBuf) -> Self {
        Self {
            socket_path: data_dir.join("pusherd.sock"),
            workspace: 1,
            root: data_dir,
        }
    }

    pub fn for_workspace(&self, workspace: i64, root: PathBuf) -> Self {
        Self { socket_path: self.socket_path.clone(), workspace, root }
    }

    // Keep private UI state out of user-selected media roots.
    pub fn local_dir(&self) -> PathBuf {
        if self.workspace == 1 {
            self.data_dir()
        } else {
            self.data_dir().join("workspace-ui").join(self.workspace.to_string())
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
        let body = workspace_body(self.workspace, name, body);
        let reply = self.request_timeout(&format!("{name} {body}"), timeout)?;
        parse_reply(&reply)
    }

    pub fn global_accounts(&self) -> Result<serde_json::Value, String> {
        parse_reply(&self.request("account.list {}")?)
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

fn workspace_body(id: i64, name: &str, body: &serde_json::Value) -> serde_json::Value {
    let mut scoped = body.clone();
    if name.starts_with("slot.") || matches!(name,
        "models.test" | "template.create" | "template.list" | "template.get" |
        "template.analyze" | "variants.generate" | "variants.list" | "variant.set_status" |
        "variant.schedule" | "variant.unschedule" | "ai.job" | "account.add" |
        "metrics.post" | "metrics.overview" | "account.list" | "board.get" | "slots.overview" | "publish.status" |
        "chat.plan" | "plan.get" | "plan.accept" | "rules.check" | "chat.agent" | "agent.get"
    ) {
        scoped["workspace"] = id.into();
    }
    scoped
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

#[cfg(test)]
mod workspace_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scopes_campaign_commands_but_not_global_settings() {
        for command in ["chat.plan", "account.list", "account.add", "slot.add", "plan.accept",
                        "chat.agent", "agent.get", "metrics.post", "metrics.overview", "slots.overview", "template.list", "variants.list", "models.test", "rules.check"] {
            assert_eq!(workspace_body(7, command, &json!({"id":11})), json!({"id":11,"workspace":7}));
        }
        for command in ["models.get", "models.set", "usage.get", "workspace.list", "account.link_start"] {
            assert_eq!(workspace_body(7, command, &json!({})), json!({}));
        }
    }

    #[test]
    fn delayed_workspace_client_retains_its_scope_after_a_switch() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(crate::engram::new_operation_id());
        std::fs::create_dir(&dir).unwrap();
        let socket = UnixListener::bind(dir.join("pusherd.sock")).unwrap();
        let base = DaemonClient::for_data_dir(dir.clone());
        let old = base.for_workspace(2, dir.join("a"));
        let new = base.for_workspace(3, dir.join("b"));
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..3 {
                let (mut stream, _) = socket.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                requests.push(line);
                stream.write_all(b"ok {}\n").unwrap();
            }
            requests
        });
        new.call("board.get", &json!({}), IO_TIMEOUT).unwrap();
        old.call("board.get", &json!({}), IO_TIMEOUT).unwrap();
        new.global_accounts().unwrap();
        assert_eq!(server.join().unwrap(), [
            "board.get {\"workspace\":3}\n", "board.get {\"workspace\":2}\n", "account.list {}\n"
        ]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn switching_keeps_socket_and_isolates_local_data() {
        let a = DaemonClient::from_env();
        let b = a.for_workspace(7, "/tmp/campaign".into());
        assert_eq!(a.socket_path, b.socket_path);
        assert_ne!(a.local_dir(), b.local_dir());
        assert_eq!(a.local_dir(), a.data_dir());
        assert_eq!(b.root.join("media"), PathBuf::from("/tmp/campaign/media"));
    }
}
