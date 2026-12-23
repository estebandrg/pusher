//! A local outbox for decisions, so one recorded while Engram is down is not lost.
//!
//! The decision is written (and synced) here BEFORE it is sent, and removed
//! only after Engram confirms. Lines that cannot be read are kept untouched
//! and counted, never dropped.

use crate::engram::{Decision, Engram, Error};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_ENTRIES: usize = 200;
const MAX_BYTES: u64 = 512 * 1024;
/// One writer at a time inside this process.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub struct Outbox {
    path: PathBuf,
}

pub struct Snapshot {
    pub pending: Vec<Decision>,
    /// Lines that are not a valid decision. They stay in the file.
    pub corrupt: usize,
}

fn parse_line(line: &str) -> Option<Decision> {
    let v: Value = serde_json::from_str(line).ok()?;
    let text = |k: &str| v.get(k).and_then(Value::as_str);
    Decision::new(text("operation_id")?, text("title")?, text("what")?, text("why").unwrap_or("")).ok()
}

impl Outbox {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_lines(&self) -> io::Result<Vec<String>> {
        match fs::read_to_string(&self.path) {
            Ok(text) => Ok(text.lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub fn snapshot(&self) -> io::Result<Snapshot> {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut snapshot = Snapshot { pending: Vec::new(), corrupt: 0 };
        for line in self.read_lines()? {
            match parse_line(&line) {
                Some(d) => snapshot.pending.push(d),
                None => snapshot.corrupt += 1,
            }
        }
        Ok(snapshot)
    }

    /// Append and sync. Refuses, with a reason, rather than grow without bound.
    pub fn push(&self, d: &Decision) -> io::Result<()> {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let size = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_BYTES || self.read_lines()?.len() >= MAX_ENTRIES {
            return Err(io::Error::other(
                "the local outbox is full; start Engram so the queued decisions can be sent",
            ));
        }
        let line = json!({
            "operation_id": d.operation_id, "title": d.title, "what": d.what, "why": d.why,
        })
        .to_string();
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&self.path)?;
        file.write_all(format!("{line}\n").as_bytes())?;
        file.sync_all()
    }

    /// Remove one decision after Engram confirmed it. Everything else,
    /// including lines that cannot be read, is kept as it was.
    pub fn remove(&self, operation_id: &str) -> io::Result<bool> {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let lines = self.read_lines()?;
        let keep: Vec<&String> = lines
            .iter()
            .filter(|l| parse_line(l).is_none_or(|d| d.operation_id != operation_id))
            .collect();
        if keep.len() == lines.len() {
            return Ok(false);
        }
        if keep.is_empty() {
            fs::remove_file(&self.path)?;
            return Ok(true);
        }
        let temp = self.path.with_extension(format!("tmp-{}", std::process::id()));
        let mut body = keep.iter().map(|l| l.as_str()).collect::<Vec<_>>().join("\n");
        body.push('\n');
        {
            let mut file = fs::File::create(&temp)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&temp, &self.path)?;
        Ok(true)
    }
}

#[derive(Debug, Default)]
pub struct FlushReport {
    pub sent: usize,
    pub remaining: usize,
    pub corrupt: usize,
    pub error: Option<String>,
}

/// Send what is queued, oldest first. A stopped Engram ends the pass (try
/// again later); a decision Engram rejects stays queued and the rest go on.
pub fn flush(engram: &Engram, outbox: &Outbox) -> FlushReport {
    let snapshot = match outbox.snapshot() {
        Ok(s) => s,
        Err(e) => return FlushReport { error: Some(format!("Cannot read the local outbox: {e}")), ..Default::default() },
    };
    let mut report = FlushReport { corrupt: snapshot.corrupt, ..Default::default() };
    for decision in &snapshot.pending {
        match engram.save(decision) {
            Ok(_) => match outbox.remove(&decision.operation_id) {
                Ok(_) => report.sent += 1,
                Err(e) => {
                    report.error = Some(format!("Sent, but could not update the local outbox: {e}"));
                    break;
                }
            },
            Err(e @ (Error::NotRunning | Error::NoAnswer(_))) => {
                report.error = Some(e.to_string());
                break;
            }
            Err(e) => {
                report.error.get_or_insert_with(|| e.to_string());
            }
        }
    }
    report.remaining = snapshot.pending.len() - report.sent;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engram::Endpoint;
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!("pusher-outbox-{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn outbox(&self) -> Outbox {
            Outbox::new(self.0.join("decisions-outbox.jsonl"))
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn decision(id: &str, title: &str) -> Decision {
        Decision::new(id, title, "what", "why").unwrap()
    }

    #[test]
    fn pushes_in_order_and_removes_only_the_confirmed_one() {
        let dir = Dir::new();
        let outbox = dir.outbox();
        for (id, title) in [("a", "First"), ("b", "Second"), ("c", "Third")] {
            outbox.push(&decision(id, title)).unwrap();
        }
        let titles = |o: &Outbox| o.snapshot().unwrap().pending.into_iter().map(|d| d.title).collect::<Vec<_>>();
        assert_eq!(titles(&outbox), ["First", "Second", "Third"]);
        assert!(outbox.remove("b").unwrap());
        assert!(!outbox.remove("b").unwrap(), "removing twice is a no-op");
        assert_eq!(titles(&outbox), ["First", "Third"]);
        outbox.remove("a").unwrap();
        outbox.remove("c").unwrap();
        assert!(!outbox.path().exists(), "an empty outbox leaves no file");
    }

    #[test]
    fn unreadable_lines_are_counted_and_survive_a_removal() {
        let dir = Dir::new();
        let outbox = dir.outbox();
        outbox.push(&decision("a", "Keep")).unwrap();
        let mut text = fs::read_to_string(outbox.path()).unwrap();
        text.push_str("{not json\n{\"operation_id\":\"x\",\"title\":\"\",\"what\":\"w\"}\n");
        fs::write(outbox.path(), text).unwrap();
        let snapshot = outbox.snapshot().unwrap();
        assert_eq!((snapshot.pending.len(), snapshot.corrupt), (1, 2));
        outbox.remove("a").unwrap();
        let text = fs::read_to_string(outbox.path()).unwrap();
        assert!(text.contains("{not json") && text.contains("\"title\":\"\""), "{text}");
        assert_eq!(outbox.snapshot().unwrap().corrupt, 2);
    }

    #[test]
    fn a_full_outbox_refuses_instead_of_growing() {
        let dir = Dir::new();
        let outbox = dir.outbox();
        for i in 0..MAX_ENTRIES {
            outbox.push(&decision(&format!("op-{i}"), "t")).unwrap();
        }
        let error = outbox.push(&decision("one-more", "t")).unwrap_err();
        assert!(error.to_string().contains("outbox is full"));
        assert_eq!(outbox.snapshot().unwrap().pending.len(), MAX_ENTRIES);
    }

    #[test]
    fn flush_with_engram_stopped_keeps_everything_queued() {
        let dir = Dir::new();
        let outbox = dir.outbox();
        outbox.push(&decision("a", "Queued")).unwrap();
        let closed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let report = flush(&Engram::new(Endpoint::loopback(port), None, "pusher"), &outbox);
        assert_eq!((report.sent, report.remaining), (0, 1));
        assert!(report.error.unwrap().contains("not running"));
        assert_eq!(outbox.snapshot().unwrap().pending.len(), 1);
    }
}
