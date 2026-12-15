//! Local control channel: a Unix socket speaking one text command per line.
//! Commands: `ping`, `enqueue <project_dir> <output>`, `status <id>`.
//! Paths cannot contain spaces (stub protocol).

use crate::store::Store;
use pusher_core::render::{Quality, RenderJob};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

fn lock(store: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn handle(store: &Mutex<Store>, line: &str) -> String {
    let mut it = line.split_whitespace();
    match it.next() {
        Some("ping") => "pong".into(),
        Some("enqueue") => {
            let (Some(project), Some(output), None) = (it.next(), it.next(), it.next()) else {
                return "error: usage: enqueue <project_dir> <output>".into();
            };
            if !Path::new(project).is_absolute() || !Path::new(output).is_absolute() {
                return "error: paths must be absolute".into();
            }
            let job = RenderJob {
                project_dir: project.into(),
                output: output.into(),
                quality: Quality::Looks,
                width: 1080,
                height: 1920,
            };
            match lock(store).enqueue(&job) {
                Ok(id) => format!("ok {id}"),
                Err(e) => format!("error: {e}"),
            }
        }
        Some("status") => {
            let Some(Ok(id)) = it.next().map(str::parse::<i64>) else {
                return "error: usage: status <id>".into();
            };
            match lock(store).state(id) {
                Ok(None) => "unknown".into(),
                Ok(Some((state, Some(err)))) => format!("{}: {err}", state.as_str()),
                Ok(Some((state, None))) => state.as_str().into(),
                Err(e) => format!("error: {e}"),
            }
        }
        _ => "error: unknown command".into(),
    }
}

/// Binds the socket. Fails with `AddrInUse` if another daemon answers on it;
/// a stale socket file left by a dead process is replaced.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(io::Error::new(io::ErrorKind::AddrInUse, "another pusherd is running"));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    // Single user: only the owner may talk to the daemon.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn serve_connection(stream: UnixStream, store: &Mutex<Store>) -> io::Result<()> {
    let mut out = stream.try_clone()?;
    for line in BufReader::new(stream).lines() {
        writeln!(out, "{}", handle(store, &line?))?;
    }
    Ok(())
}

/// Serves connections forever; one thread per connection.
pub fn serve(listener: UnixListener, store: Arc<Mutex<Store>>) {
    for stream in listener.incoming().flatten() {
        let store = store.clone();
        std::thread::spawn(move || {
            let _ = serve_connection(stream, &store);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Mutex<Store> {
        Mutex::new(Store::open_in_memory().unwrap())
    }

    fn sock(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("pusher-{name}-{}.sock", std::process::id()))
    }

    #[test]
    fn ping_pong() {
        assert_eq!(handle(&store(), "ping"), "pong");
    }

    #[test]
    fn enqueue_then_status_reports_queued() {
        let s = store();
        assert_eq!(handle(&s, "enqueue /p/a /o/a.mp4"), "ok 1");
        assert_eq!(handle(&s, "status 1"), "queued");
    }

    #[test]
    fn unknown_id_and_bad_input_are_reported_not_panics() {
        let s = store();
        assert_eq!(handle(&s, "status 99"), "unknown");
        assert!(handle(&s, "status abc").starts_with("error:"));
        assert!(handle(&s, "enqueue onlyone").starts_with("error:"));
        assert!(handle(&s, "dance").starts_with("error:"));
        assert_eq!(handle(&s, "status 1"), "unknown"); // rejected input stored nothing
    }

    #[test]
    fn relative_paths_are_rejected_and_store_nothing() {
        let s = store();
        assert!(handle(&s, "enqueue rel/p /o/a.mp4").starts_with("error:"));
        assert!(handle(&s, "enqueue /p/a rel/a.mp4").starts_with("error:"));
        assert_eq!(handle(&s, "status 1"), "unknown");
    }

    #[test]
    fn second_daemon_is_refused_but_stale_socket_is_replaced() {
        let p = sock("bind");
        let _ = std::fs::remove_file(&p);
        let live = bind(&p).unwrap();
        let st = Arc::new(store());
        let st2 = st.clone();
        let l2 = live.try_clone().unwrap();
        std::thread::spawn(move || serve(l2, st2));
        assert_eq!(bind(&p).unwrap_err().kind(), io::ErrorKind::AddrInUse);
        drop(live);
        // simulate a dead daemon: file exists, nobody listens
        let _ = std::fs::remove_file(&p);
        drop(UnixListener::bind(&p).unwrap());
        assert!(p.exists());
        assert!(bind(&p).is_ok());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn serves_commands_over_the_socket() {
        let p = sock("serve");
        let _ = std::fs::remove_file(&p);
        let l = bind(&p).unwrap();
        let st = Arc::new(store());
        std::thread::spawn(move || serve(l, st));
        let mut c = UnixStream::connect(&p).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        for (cmd, want) in [("ping", "pong"), ("enqueue /p/a /o/a.mp4", "ok 1"), ("status 1", "queued")] {
            writeln!(c, "{cmd}").unwrap();
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), want);
        }
        let _ = std::fs::remove_file(&p);
    }
}
