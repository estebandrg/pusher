use std::path::PathBuf;

/// The daemon accepts absolute, UTF-8, whitespace-free socket arguments. Keep the
/// real output path for importing the result and use private aliases only when needed.
pub(crate) struct RenderPaths {
    pub(crate) project: PathBuf,
    pub(crate) output: PathBuf,
    pub(crate) actual_output: PathBuf,
    aliases: Option<PathBuf>,
}

impl RenderPaths {
    fn socket_path(path: &std::path::Path) -> bool {
        path.is_absolute() && path.to_str().is_some_and(|s| !s.chars().any(char::is_whitespace))
    }

    pub(crate) fn new(project: PathBuf, out_dir: PathBuf, name: String, allow_aliases: bool) -> std::io::Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, symlink};
        let actual_output = out_dir.join(&name);
        if Self::socket_path(&project) && Self::socket_path(&actual_output) {
            return Ok(Self { project, output: actual_output.clone(), actual_output, aliases: None });
        }
        if !allow_aliases {
            return Err(std::io::Error::other("socket protocol needs absolute paths without whitespace"));
        }
        let scratch = std::env::temp_dir();
        let scratch = if Self::socket_path(&scratch) { scratch } else { PathBuf::from("/tmp") };
        let dir = scratch.join(format!("pusher-ui-{}-{name}", std::process::id()));
        let original_project = project.canonicalize()?;
        let original_out = out_dir.canonicalize()?;
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let project = dir.join("project");
        let out = dir.join("output");
        let paths = Self { project, output: out.join(name), actual_output, aliases: Some(dir) };
        if let Err(e) = symlink(original_project, &paths.project).and_then(|()| symlink(original_out, out)) {
            paths.cleanup();
            return Err(e);
        }
        Ok(paths)
    }

    pub(crate) fn cleanup(&self) {
        if let Some(dir) = &self.aliases {
            let _ = std::fs::remove_file(dir.join("project"));
            let _ = std::fs::remove_file(dir.join("output"));
            let _ = std::fs::remove_dir(dir);
        }
    }
}
