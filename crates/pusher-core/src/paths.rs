//! Shared by the desktop and service so they do not open different stores.
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    let path = resolve(
        std::env::var_os("PUSHER_DATA_DIR").map(PathBuf::from),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    );
    // Desktop startup can change working directory when spawning the daemon.
    std::path::absolute(&path).unwrap_or(path)
}

fn resolve(explicit: Option<PathBuf>, xdg: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    if let Some(path) = explicit.filter(|p| !p.as_os_str().is_empty()) {
        return path;
    }
    let legacy = home.map(|h| h.join(".local/share/pusher"));
    if let Some(base) = xdg.filter(|p| p.is_absolute()) {
        let preferred = base.join("pusher");
        // Never strand the only existing desktop workspace on an upgrade.
        if let Some(old) = &legacy
            && old != &preferred
            && !preferred.join("pusher.db").exists()
            && (old.join("pusher.db").is_file() || old.join("ui-sessions.json").is_file())
        {
            return old.clone();
        }
        return preferred;
    }
    legacy.unwrap_or_else(|| PathBuf::from("pusher"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_and_service_share_a_root_without_moving_existing_data() {
        let root = std::env::temp_dir().join(format!("pusher-paths-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let legacy = root.join(".local/share/pusher");
        let xdg = root.join("xdg");
        let choose = |explicit| resolve(explicit, Some(xdg.clone()), Some(root.clone()));
        assert_eq!(choose(None), xdg.join("pusher"));
        assert_eq!(
            resolve(None, Some("relative".into()), Some(root.clone())),
            legacy
        );
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("pusher.db"), "original").unwrap();
        assert_eq!(choose(None), legacy);
        assert_eq!(choose(Some(root.join("custom"))), root.join("custom"));
        std::fs::create_dir_all(xdg.join("pusher")).unwrap();
        std::fs::write(xdg.join("pusher/pusher.db"), "other").unwrap();
        assert_eq!(choose(None), xdg.join("pusher"));
        assert_eq!(
            std::fs::read_to_string(legacy.join("pusher.db")).unwrap(),
            "original"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
