//! `pusherd restore` and `pusherd autostart`, through the program itself. Everything lives in a
//! scratch directory and the only `systemctl` on PATH is a fake that records its arguments.

use rusqlite::Connection;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pusherd");

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pusher-cli-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for sub in ["data", "config", "bin", "home"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let fake = dir.join("bin/systemctl");
        // Shell builtins only: PATH has nothing else.
        fs::write(&fake, "#!/bin/sh\necho \"$*\" >> \"$FAKE_LOG\"\nif [ \"$2\" = is-enabled ]; then\n  if [ -f \"$FAKE_LOG.enabled\" ]; then echo enabled; exit 0; fi\n  echo disabled; exit 1\nfi\nif [ -f \"$FAKE_LOG.fail\" ]; then echo 'no bus' >&2; exit 1; fi\nif [ \"$2\" = enable ]; then : > \"$FAKE_LOG.enabled\"; fi\nexit 0\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        Self(dir)
    }

    fn command(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", self.0.join("home"))
            .env("PATH", self.0.join("bin"))
            .env("PUSHER_DATA_DIR", self.0.join("data"))
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("FAKE_LOG", self.0.join("calls"))
            .env("PUSHER_NOTIFICATIONS", "0")
            .current_dir(&self.0);
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(Path::new(BIN)).args(args).output().unwrap()
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.0.join("calls")).unwrap_or_default()
    }

    fn unit(&self) -> PathBuf {
        self.0.join("config/systemd/user/pusherd.service")
    }
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn database(path: &Path, title: &str) -> Connection {
    let c = Connection::open(path).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.execute_batch("CREATE TABLE jobs (id INTEGER); CREATE TABLE slots (title TEXT);").unwrap();
    c.execute("INSERT INTO slots VALUES (?1)", [title]).unwrap();
    c
}

fn title(path: &Path) -> String {
    Connection::open(path).unwrap().query_row("SELECT title FROM slots", [], |r| r.get(0)).unwrap()
}

fn aside(data: &Path) -> Vec<PathBuf> {
    fs::read_dir(data).unwrap().flatten().map(|e| e.path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("replaced-")).collect()
}

/// A current database whose latest row is only in its `-wal`, as after a kill.
fn current_with_wal(s: &Scratch) {
    let live = s.0.join("live");
    fs::create_dir(&live).unwrap();
    let c = database(&live.join("pusher.db"), "current");
    for name in ["pusher.db", "pusher.db-wal", "pusher.db-shm"] {
        fs::copy(live.join(name), s.0.join("data").join(name)).unwrap();
    }
    drop(c);
}

#[test]
fn s14_restore_puts_the_copy_in_place_and_keeps_the_current_database_aside() {
    let s = Scratch::new("restore");
    let data = s.0.join("data");
    let copy = s.0.join("copy.db");
    drop(database(&copy, "from the copy"));
    current_with_wal(&s);
    let out = s.run(&["restore", "copy.db"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(!data.join("pusher.db-wal").exists() && !data.join("pusher.db-shm").exists(), "no log of the old database is left next to the new one");
    assert_eq!(title(&data.join("pusher.db")), "from the copy");
    let paused: i64 = rusqlite::Connection::open(data.join("pusher.db")).unwrap().query_row("SELECT COUNT(*) FROM automation_pause", [], |r| r.get(0)).unwrap();
    assert_eq!(paused, 1, "nothing goes out from an old copy until the owner resumes");
    let kept = aside(&data);
    assert_eq!(kept.len(), 1);
    assert!(text(&out).contains(&kept[0].display().to_string()), "{}", text(&out));
    assert!(kept[0].join("pusher.db-wal").is_file());
    assert_eq!(title(&kept[0].join("pusher.db")), "current", "with what was only in its log");
    assert_eq!(title(&copy), "from the copy", "the copy itself stays");
    assert_eq!(fs::metadata(data.join("pusher.db")).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn s14_restore_works_without_a_current_database() {
    let s = Scratch::new("fresh");
    drop(database(&s.0.join("copy.db"), "from the copy"));
    let out = s.run(&["restore", "copy.db"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(title(&s.0.join("data/pusher.db")), "from the copy");
    assert!(aside(&s.0.join("data")).is_empty());
}

#[test]
fn s14_restore_refuses_what_is_not_a_pusher_database_and_a_running_service() {
    let s = Scratch::new("refuse");
    let data = s.0.join("data");
    drop(database(&data.join("pusher.db"), "current"));
    fs::write(s.0.join("text.db"), "this is only text, long enough that SQLite reads a header from it").unwrap();
    fs::write(s.0.join("empty.db"), "").unwrap();
    Connection::open(s.0.join("other.db")).unwrap().execute_batch("CREATE TABLE notes (x)").unwrap();
    for bad in ["text.db", "empty.db", "other.db", "missing.db", "."] {
        let out = s.run(&["restore", bad]);
        assert_eq!(out.status.code(), Some(1), "{bad}: {}", text(&out));
        assert!(text(&out).contains("not a Pusher database"), "{bad}: {}", text(&out));
    }
    drop(database(&s.0.join("copy.db"), "from the copy"));
    let untouched = |out: Output| {
        assert_eq!(out.status.code(), Some(1), "{}", text(&out));
        assert!(text(&out).contains("is running"), "{}", text(&out));
        assert_eq!(title(&data.join("pusher.db")), "current");
    };
    let lock = fs::File::open(&data).unwrap();
    lock.try_lock().unwrap();
    untouched(s.run(&["restore", "copy.db"]));
    drop(lock);
    // A service whose lock cannot be seen still answers on its socket.
    let socket = std::os::unix::net::UnixListener::bind(data.join("pusherd.sock")).unwrap();
    untouched(s.run(&["restore", "copy.db"]));
    drop(socket);
    assert!(aside(&data).is_empty());
    let left: Vec<_> = fs::read_dir(&data).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains("partial")).collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(s.run(&["restore"]).status.code(), Some(2));
    assert_eq!(s.run(&["restore", "a", "b"]).status.code(), Some(2));
}

#[test]
fn s15_autostart_writes_the_unit_and_only_enable_enables_it() {
    let s = Scratch::new("autostart");
    let out = s.run(&["autostart", "status"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(!s.unit().exists(), "looking changes nothing");
    // The unit points to the program that was run, wherever it is.
    let odd = s.0.join("my apps 100%");
    fs::create_dir(&odd).unwrap();
    let program = odd.join("pusherd");
    fs::copy(BIN, &program).unwrap();
    let out = s.command(&program).args(["autostart", "enable"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let unit = fs::read_to_string(s.unit()).unwrap();
    let exe = format!("ExecStart=\"{}\"\n", program.display().to_string().replace('%', "%%"));
    assert!(unit.contains(&exe), "{unit}");
    assert!(unit.contains(&format!("Environment=\"PUSHER_DATA_DIR={}\"\n", s.0.join("data").display())), "{unit}");
    assert!(unit.contains("Environment=\"PATH=") && unit.contains("WantedBy=default.target"), "{unit}");
    assert!(s.calls().ends_with("--user daemon-reload\n--user enable pusherd.service\n"), "{}", s.calls());
    let out = s.run(&["autostart", "status"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(text(&out).starts_with("enabled"), "{}", text(&out));
    let out = s.run(&["autostart", "disable"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(!s.unit().exists());
    assert!(s.calls().ends_with("--user disable pusherd.service\n--user daemon-reload\n"), "{}", s.calls());
}

#[test]
fn s15_autostart_leaves_other_units_alone_and_reports_a_failing_systemctl() {
    let s = Scratch::new("foreign");
    let out = s.run(&["autostart", "disable"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(s.calls(), "", "nothing to disable");
    fs::create_dir_all(s.unit().parent().unwrap()).unwrap();
    fs::write(s.unit(), "[Service]\nExecStart=/mine\n").unwrap();
    for action in ["enable", "disable"] {
        let out = s.run(&["autostart", action]);
        assert_eq!(out.status.code(), Some(1), "{action}: {}", text(&out));
        assert_eq!(fs::read_to_string(s.unit()).unwrap(), "[Service]\nExecStart=/mine\n");
    }
    assert_eq!(s.calls(), "");
    fs::remove_file(s.unit()).unwrap();
    fs::write(s.0.join("calls.fail"), "").unwrap();
    let out = s.run(&["autostart", "enable"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("no bus"), "{}", text(&out));
    for bad in [&["autostart"][..], &["autostart", "start"], &["autostart", "enable", "x"]] {
        assert_eq!(s.run(bad).status.code(), Some(2), "{bad:?}");
    }
}

#[test]
fn the_flags_from_before_still_answer_the_same() {
    let s = Scratch::new("flags");
    let out = s.run(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("pusherd {}\n", env!("CARGO_PKG_VERSION")));
    let out = s.run(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out).contains("--doctor") && text(&out).contains("restore <backup>") && text(&out).contains("autostart enable|disable|status"), "{}", text(&out));
    for bad in [&["--nope"][..], &["--version", "x"]] {
        let out = s.run(bad);
        assert_eq!(out.status.code(), Some(2), "{bad:?}");
        assert!(out.stdout.is_empty() && text(&out).starts_with("Usage: pusherd"), "{}", text(&out));
    }
}

#[test]
fn s16_status_says_so_when_the_service_is_not_running() {
    let s = Scratch::new("status");
    let out = s.run(&["status"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("pusherd: the service is not running ({}); start pusherd first\n", s.0.join("data").display())
    );
    assert!(fs::read_dir(s.0.join("data")).unwrap().next().is_none(), "nothing was created");
    assert_eq!(s.run(&["status", "now"]).status.code(), Some(2));
    assert!(String::from_utf8_lossy(&s.run(&["--help"]).stdout).contains("status  "));
}
