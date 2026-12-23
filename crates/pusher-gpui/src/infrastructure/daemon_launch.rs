//! Start the local daemon when Pusher opens, reusing a running instance.
//!
//! The daemon outlives the window: it is launched detached, in its own process
//! group, with its output in the data directory.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where to find the daemon and the renderer it needs.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub binary: PathBuf,
    /// The repository root when the pinned HyperFrames CLI lives under it.
    pub workdir: Option<PathBuf>,
}

fn is_file(p: &Path) -> bool {
    p.metadata().map(|m| m.is_file()).unwrap_or(false)
}

/// Prefer the daemon built next to this app (target/debug/pusherd), then `PATH`.
pub fn locate(exe: &Path, path_var: Option<&std::ffi::OsStr>) -> Option<Found> {
    let dir = exe.parent()?;
    let beside = dir.join("pusherd");
    let binary = if is_file(&beside) {
        beside
    } else {
        std::env::split_paths(path_var?).map(|d| d.join("pusherd")).find(|c| is_file(c))?
    };
    // target/<profile>/pusherd -> the repository root holds tools/hyperframes.
    let workdir = dir
        .ancestors()
        .skip(1)
        .take(3)
        .find(|root| is_file(&root.join("tools/hyperframes/node_modules/.bin/hyperframes")))
        .map(Path::to_path_buf);
    Some(Found { binary, workdir })
}

/// Called on the background executor, never on GPUI's render thread.
pub fn ensure_running(ping: impl Fn() -> bool, launch: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if ping() {
        return Ok(());
    }
    launch()?;
    for _ in 0..40 {
        if ping() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err("The local service did not respond within 10 seconds. Check pusherd.log.".into())
}

pub fn start(data_dir: &Path) -> Result<(), String> {
    // A slow daemon can miss a ping while initializing. Never start a
    // competing process if its socket is accepting connections.
    use std::io::ErrorKind;
    match crate::client::connect_within(&data_dir.join("pusherd.sock"), crate::client::CONNECT_TIMEOUT) {
        Ok(_) => return Ok(()),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {}
        Err(e) if e.kind() == ErrorKind::TimedOut => return Err("The local service is running but not answering. Wait a moment or restart pusherd.".into()),
        Err(e) => return Err(format!("Cannot reach the local daemon: {e}")),
    }
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this app: {e}"))?;
    let found = locate(&exe, std::env::var_os("PATH").as_deref())
        .ok_or("pusherd was not found next to Pusher or on PATH. Build it with `cargo build -p pusherd`.")?;
    std::fs::create_dir_all(data_dir).map_err(|e| format!("cannot create {}: {e}", data_dir.display()))?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("pusherd.log"))
        .map_err(|e| format!("cannot open the daemon log: {e}"))?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&found.binary);
    cmd.env("PUSHER_DATA_DIR", data_dir);
    cmd.stdin(Stdio::null()).stdout(Stdio::from(log)).stderr(Stdio::from(err));
    if let Some(dir) = found.workdir {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // closing the window must not stop the daemon
    }
    cmd.spawn().map_err(|e| format!("cannot start {}: {e}", found.binary.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let d = std::env::temp_dir().join(format!("pusher-launch-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn touch(&self, rel: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"").unwrap();
            p
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_daemon_beside_the_app_wins_and_the_repo_root_is_found() {
        let t = Tmp::new();
        let exe = t.touch("target/debug/pusher-gpui");
        let daemon = t.touch("target/debug/pusherd");
        t.touch("tools/hyperframes/node_modules/.bin/hyperframes");
        let elsewhere = Tmp::new();
        let other = elsewhere.touch("bin/pusherd");
        let path = std::env::join_paths([other.parent().unwrap()]).unwrap();
        let found = locate(&exe, Some(&path)).unwrap();
        assert_eq!(found, Found { binary: daemon, workdir: Some(t.0.clone()) });
    }

    #[test]
    fn falls_back_to_path_and_reports_nothing_when_absent() {
        let t = Tmp::new();
        let exe = t.touch("app/pusher-gpui");
        assert_eq!(locate(&exe, None), None);
        let bins = Tmp::new();
        let daemon = bins.touch("bin/pusherd");
        let path = std::env::join_paths([daemon.parent().unwrap()]).unwrap();
        assert_eq!(locate(&exe, Some(&path)), Some(Found { binary: daemon, workdir: None }));
        let empty = std::env::join_paths([t.0.join("nowhere")]).unwrap();
        assert_eq!(locate(&exe, Some(&empty)), None);
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn startup_reuses_an_existing_daemon_or_launches_once() {
        ensure_running(|| true, || panic!("already running")).unwrap();
        let ready = std::cell::Cell::new(false);
        ensure_running(|| ready.get(), || {
            assert!(!ready.replace(true));
            Ok(())
        }).unwrap();
        assert!(ready.get());
        assert_eq!(ensure_running(|| false, || Err("missing".into())), Err("missing".into()));
    }
}
