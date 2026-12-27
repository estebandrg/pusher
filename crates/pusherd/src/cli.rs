//! Subcommands that work on this installation while nothing else is running.

use crate::control::lock_data;
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const DB_FILES: [&str; 4] = ["pusher.db", "pusher.db-wal", "pusher.db-shm", "pusher.db-journal"];
const UNIT: &str = "pusherd.service";
const MARK: &str = "# Written by `pusherd autostart enable`.";

fn report(done: Result<ExitCode, String>) -> ExitCode {
    done.unwrap_or_else(|e| {
        eprintln!("pusherd: {e}");
        ExitCode::FAILURE
    })
}

pub fn restore(backup: &Path) -> ExitCode {
    report(restore_into(&pusher_core::paths::data_dir(), backup).map(|()| ExitCode::SUCCESS))
}

fn restore_into(data: &Path, backup: &Path) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("could not restore the database: {e}");
    fs::create_dir_all(data).map_err(|e| failed(&e))?;
    let running = || format!("the service is running ({}); stop pusherd first", data.display());
    // Held until the end, so no service starts halfway.
    let _owner = match lock_data(data) {
        Ok(owner) => owner,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Err(running()),
        Err(e) => return Err(format!("cannot lock {}: {e}", data.display())),
    };
    if UnixStream::connect(data.join("pusherd.sock")).is_ok() {
        return Err(running());
    }
    let partial = data.join("restore.partial.db");
    let _ = fs::remove_file(&partial);
    let ready = copy_database(backup, &partial).and_then(|()| {
        // Posts that went out after the copy look unsent in it: nothing goes out until the owner looked.
        Connection::open(&partial).and_then(|c| crate::store::Store::pause_copy(&c, crate::scheduler::unix_now())).map_err(|e| failed(&e))?;
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).map_err(|e| failed(&e))?;
        fs::File::open(&partial).and_then(|f| f.sync_all()).map_err(|e| failed(&e))
    });
    let done = ready.and_then(|()| replace(data, &partial).map_err(|e| failed(&e)));
    if done.is_err() {
        let _ = fs::remove_file(&partial);
    }
    if let Some(aside) = done? {
        println!("The previous database is kept in {}", aside.display());
    }
    println!("Restored {}. Posts published after that copy are not in it, so automatic publishing is paused: check the accounts, then resume it in Calendar.", backup.display());
    Ok(())
}

/// One complete file at `target` with what `source` and its `-wal` hold, if it is one of Pusher's.
fn copy_database(source: &Path, target: &Path) -> Result<(), String> {
    let not = |why: &dyn std::fmt::Display| format!("{} is not a Pusher database: {why}", source.display());
    if !source.is_file() {
        return Err(not(&"there is no such file"));
    }
    Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .and_then(|c| c.execute("VACUUM INTO ?1", [target.to_string_lossy()]))
        .map_err(|e| not(&e))?;
    let copy = Connection::open(target).map_err(|e| not(&e))?;
    let health: String = copy.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| not(&e))?;
    if health != "ok" {
        return Err(not(&"it is damaged"));
    }
    let tables: i64 = copy
        .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('jobs', 'slots')", [], |r| r.get(0))
        .map_err(|e| not(&e))?;
    if tables != 2 {
        return Err(not(&"Pusher's tables are missing"));
    }
    Ok(())
}

/// Move the current database and its logs into a folder of their own, then put `new` in its place.
/// A log left behind would be applied to the new file.
fn replace(data: &Path, new: &Path) -> std::io::Result<Option<PathBuf>> {
    let present: Vec<&str> = DB_FILES.into_iter().filter(|n| data.join(n).symlink_metadata().is_ok()).collect();
    let aside = if present.is_empty() { None } else { Some(new_folder(data)?) };
    let mut moved = Vec::new();
    let done = present
        .iter()
        .try_for_each(|name| {
            let (from, to) = (data.join(name), aside.as_ref().expect("made when anything is present").join(name));
            fs::rename(&from, &to).map(|()| moved.push((from, to)))
        })
        .and_then(|()| fs::rename(new, data.join("pusher.db")));
    if let Err(e) = done {
        for (from, to) in moved.into_iter().rev() {
            let _ = fs::rename(to, from);
        }
        return Err(e);
    }
    fs::File::open(data)?.sync_all()?;
    Ok(aside)
}

fn new_folder(data: &Path) -> std::io::Result<PathBuf> {
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ").to_string();
    let mut n = 1;
    loop {
        let dir = data.join(if n == 1 { format!("replaced-{stamp}") } else { format!("replaced-{stamp}-{n}") });
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

// -------------------------------------------------------------- autostart --

#[derive(Clone, Copy)]
pub enum Autostart {
    Enable,
    Disable,
    Status,
}

pub fn autostart(action: Autostart) -> ExitCode {
    report(unit_path().and_then(|unit| match action {
        Autostart::Enable => enable(&unit),
        Autostart::Disable => disable(&unit),
        Autostart::Status => status(&unit),
    }))
}

fn unit_path() -> Result<PathBuf, String> {
    let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let config = absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|h| h.join(".config")))
        .ok_or("set HOME or XDG_CONFIG_HOME to an absolute path")?;
    Ok(config.join("systemd/user").join(UNIT))
}

/// Whether there is a unit we wrote; someone else's is an error, never overwritten or removed.
fn ours(unit: &Path) -> Result<bool, String> {
    match unit.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("cannot read {}: {e}", unit.display())),
        Ok(meta) if meta.is_file() && fs::read_to_string(unit).is_ok_and(|t| t.starts_with(MARK)) => Ok(true),
        Ok(_) => Err(format!("{} was not written by Pusher; move it aside first", unit.display())),
    }
}

/// A value inside double quotes in a unit file (`%` would start a specifier).
fn quoted(value: &str) -> Result<String, String> {
    if value.chars().any(char::is_control) {
        return Err(format!("{value:?} cannot be written into a systemd unit"));
    }
    Ok(value.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"))
}

fn utf8(path: PathBuf) -> Result<String, String> {
    path.into_os_string().into_string().map_err(|p| format!("{p:?} cannot be written into a systemd unit"))
}

fn unit_text() -> Result<String, String> {
    let exe = utf8(std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?)?;
    // systemd refuses these in the program's path, however they are escaped.
    if exe.contains(['"', '\'', '\\']) {
        return Err(format!("systemd cannot start a program whose path has quotes or backslashes: {exe}"));
    }
    let absolute = |p: PathBuf| utf8(std::path::absolute(&p).unwrap_or(p));
    // The service starts without the shell's environment.
    let mut env = vec![("PUSHER_DATA_DIR", absolute(pusher_core::paths::data_dir())?)];
    if let Some(cli) = std::env::var_os("PUSHER_HF_CLI") {
        env.push(("PUSHER_HF_CLI", absolute(cli.into())?));
    }
    for name in ["PATH", "PUSHER_NOTIFICATIONS"] {
        if let Ok(value) = std::env::var(name) {
            env.push((name, value));
        }
    }
    let mut lines = String::new();
    for (name, value) in env {
        lines.push_str(&format!("Environment=\"{name}={}\"\n", quoted(&value)?));
    }
    Ok(format!(
        "{MARK}\n[Unit]\nDescription=Pusher service (scheduled posts)\n\n[Service]\nExecStart=\"{}\"\n{lines}Restart=on-failure\nRestartSec=30\n\n[Install]\nWantedBy=default.target\n",
        quoted(&exe)?
    ))
}

fn systemctl(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("systemctl").arg("--user").args(args).stdin(Stdio::null()).output().map_err(|e| format!("cannot run systemctl: {e}"))
}

fn systemctl_ok(args: &[&str]) -> Result<(), String> {
    let out = systemctl(args)?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!("systemctl --user {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
}

fn enable(unit: &Path) -> Result<ExitCode, String> {
    ours(unit)?;
    let text = unit_text()?;
    let failed = |e: std::io::Error| format!("cannot write {}: {e}", unit.display());
    fs::create_dir_all(unit.parent().ok_or("bad unit path")?).map_err(failed)?;
    let partial = unit.with_extension("partial");
    fs::write(&partial, text).and_then(|()| fs::rename(&partial, unit)).map_err(failed)?;
    systemctl_ok(&["daemon-reload"])?;
    systemctl_ok(&["enable", UNIT])?;
    println!("Enabled {}. The service starts when you next log in.", unit.display());
    println!("To start it at boot without logging in, run: loginctl enable-linger");
    Ok(ExitCode::SUCCESS)
}

fn disable(unit: &Path) -> Result<ExitCode, String> {
    if !ours(unit)? {
        println!("Autostart is not enabled: there is no {}", unit.display());
        return Ok(ExitCode::SUCCESS);
    }
    systemctl_ok(&["disable", UNIT])?;
    fs::remove_file(unit).map_err(|e| format!("cannot remove {}: {e}", unit.display()))?;
    systemctl_ok(&["daemon-reload"])?;
    println!("Disabled. A service that is running now keeps running.");
    Ok(ExitCode::SUCCESS)
}

/// Exit 0 only when systemd will start the service.
fn status(unit: &Path) -> Result<ExitCode, String> {
    if unit.symlink_metadata().is_err() {
        println!("disabled: there is no {}", unit.display());
        return Ok(ExitCode::FAILURE);
    }
    let out = systemctl(&["is-enabled", UNIT])?;
    let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if state.is_empty() {
        return Err(format!("systemctl could not tell: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    println!("{state}: {}", unit.display());
    Ok(if out.status.success() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}
