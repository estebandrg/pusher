//! Read-only local checks. Never run provider CLIs, read credentials or open SQLite.
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::SocketAddr;
use std::path::{Path, PathBuf};

const CLI: &str = "tools/hyperframes/node_modules/.bin/hyperframes";
const USAGE: &str = "Usage: pusherd [--doctor | --version | --help]
  No arguments   Start the local service
  --doctor       Check local render tools and the socket path without starting
  --version      Show the service version
  --help         Show this help
  restore <backup>                  Put a database copy back (service stopped)
  autostart enable|disable|status   Manage the systemd user unit of the service";

pub fn renderer() -> PathBuf {
    if let Some(path) = std::env::var_os("PUSHER_HF_CLI") {
        return path.into();
    }
    // A Cargo build launched from a desktop shortcut need not have the repo cwd.
    if let Ok(exe) = std::env::current_exe()
        && let Some(target) = exe.parent().and_then(Path::parent)
        && target.ends_with("target")
        && let Some(root) = target.parent()
    {
        let path = root.join(CLI);
        if path.is_file() {
            return path;
        }
    }
    CLI.into()
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn doctor() -> bool {
    let dir = pusher_core::paths::data_dir();
    let socket = dir.join("pusherd.sock");
    println!("Data: {}", dir.display());
    let mut ready = true;
    let socket_ok = match socket.symlink_metadata() {
        Ok(meta) => meta.file_type().is_socket(),
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
    };
    if !socket_ok || SocketAddr::from_pathname(&socket).is_err() {
        println!("ERROR socket: check the data directory, path length and pusherd.sock file type");
        ready = false;
    }
    if !executable(&renderer()) {
        println!("MISSING hyperframes: set PUSHER_HF_CLI to the pinned executable");
        ready = false;
    } else {
        println!("OK hyperframes");
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for name in ["node", "ffmpeg", "ffprobe", "yt-dlp"] {
        if std::env::split_paths(&path).any(|dir| executable(&dir.join(name))) {
            println!("OK {name}");
        } else if name == "yt-dlp" {
            println!("OPTIONAL yt-dlp: required only for YouTube footage");
        } else {
            println!("MISSING {name}: make the executable available on PATH");
            ready = false;
        }
    }
    ready
}

pub fn flags() -> Option<std::process::ExitCode> {
    use std::process::ExitCode;
    let mut args = std::env::args_os().skip(1);
    let flag = args.next()?;
    if flag == "restore"
        && let (Some(backup), None) = (args.next(), args.next())
    {
        return Some(crate::cli::restore(Path::new(&backup)));
    }
    if flag == "autostart" {
        use crate::cli::Autostart;
        let action = match (args.next().as_ref().and_then(|a| a.to_str()), args.next()) {
            (Some("enable"), None) => Some(Autostart::Enable),
            (Some("disable"), None) => Some(Autostart::Disable),
            (Some("status"), None) => Some(Autostart::Status),
            _ => None,
        };
        if let Some(action) = action {
            return Some(crate::cli::autostart(action));
        }
    }
    if args.next().is_none() && flag != "restore" && flag != "autostart" {
        match flag.to_str() {
            Some("--doctor") => {
                return Some(if doctor() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                });
            }
            Some("--help" | "-h") => println!("{USAGE}"),
            Some("--version" | "-V") => println!("pusherd {}", env!("CARGO_PKG_VERSION")),
            _ => {
                eprintln!("{USAGE}");
                return Some(ExitCode::from(2));
            }
        }
        return Some(ExitCode::SUCCESS);
    }
    eprintln!("{USAGE}");
    Some(ExitCode::from(2))
}
