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
        let mut stream =
            UnixStream::connect(&self.socket_path).map_err(|e| format!("connect: {e}"))?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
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
