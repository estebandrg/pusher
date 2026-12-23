//! Thumbnails: one frame pulled out with ffmpeg, at most 480 px wide, cached on
//! disk. Videos need one to have a picture at all; library images get one so
//! the grid never decodes full-resolution originals on every frame.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

const TIMEOUT: Duration = Duration::from_secs(20);

/// Where the thumbnail of `source` lives. The name depends on the file's size
/// and modification time, so replacing a file never shows a stale frame.
pub fn thumb_path(dir: &Path, source: &Path, size: u64, mtime_secs: u64) -> PathBuf {
    let mut h = DefaultHasher::new();
    (source, size, mtime_secs).hash(&mut h);
    dir.join(format!("{:016x}.jpg", h.finish()))
}

fn run_ffmpeg(source: &Path, out: &Path, seek: &str) -> bool {
    let child = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-ss", seek, "-i"])
        .arg(source)
        .args(["-frames:v", "1", "-vf", "scale='min(480,iw)':-2", "-q:v", "4"])
        .arg(out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return false };
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success() && out.metadata().map(|m| m.len() > 0).unwrap_or(false),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => return false,
        }
    }
}

/// The cached thumbnail, made first if needed. Blocking: run it off the UI thread.
pub fn ensure(dir: &Path, source: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(source).map_err(|e| format!("cannot read the file: {e}"))?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let target = thumb_path(dir, source, meta.len(), mtime);
    if target.metadata().map(|m| m.len() > 0).unwrap_or(false) {
        return Ok(target);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create the preview cache: {e}"))?;
    let tmp = target.with_extension("part.jpg");
    // A frame at 1 s avoids a black first frame; a clip shorter than that falls back to the start.
    // A still image has no second 1 to seek to.
    let still = crate::drawer::kind_of(source).0 == "image";
    let made = (!still && run_ffmpeg(source, &tmp, "1")) || run_ffmpeg(source, &tmp, "0");
    if !made {
        let _ = std::fs::remove_file(&tmp);
        return Err("ffmpeg could not read a frame from this video".into());
    }
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

/// "1.4 MB", for the preview caption.
pub fn human_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_name_follows_the_file_and_changes_when_it_does() {
        let d = Path::new("/c");
        let a = thumb_path(d, Path::new("/m/a.mp4"), 10, 5);
        assert_eq!(a, thumb_path(d, Path::new("/m/a.mp4"), 10, 5));
        assert_ne!(a, thumb_path(d, Path::new("/m/a.mp4"), 11, 5), "a different size is a different file");
        assert_ne!(a, thumb_path(d, Path::new("/m/a.mp4"), 10, 6), "a newer file is a different file");
        assert_ne!(a, thumb_path(d, Path::new("/m/b.mp4"), 10, 5));
        assert!(a.starts_with("/c") && a.extension().unwrap() == "jpg");
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!([human_size(512), human_size(2048), human_size(1_572_864), human_size(3 << 30)], ["512 B", "2 KB", "1.5 MB", "3.0 GB"]);
    }

    #[test]
    fn a_real_clip_gets_a_thumbnail_that_is_cached_and_a_broken_one_fails_cleanly() {
        if Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
            return; // no ffmpeg on this machine: nothing to check
        }
        let dir = std::env::temp_dir().join(format!("pusher-thumbs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip with spaces.mp4");
        let ok = Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "color=c=0xf65e9f:s=320x568:d=0.5:r=10", "-pix_fmt", "yuv420p"]).arg(&clip).status().unwrap().success();
        assert!(ok, "the fixture clip is made");
        let cache = dir.join("cache");
        let t = ensure(&cache, &clip).expect("a 0.5 s clip still gets a frame (seek falls back to 0)");
        assert!(t.metadata().unwrap().len() > 100);
        let again = ensure(&cache, &clip).unwrap();
        assert_eq!(t, again, "second call reuses the cache");
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1, "no stray partial file");
        let bad = dir.join("broken.mp4");
        std::fs::write(&bad, b"not a video").unwrap();
        assert!(ensure(&cache, &bad).unwrap_err().contains("could not read"));
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1, "a failure leaves nothing behind");
        assert!(ensure(&cache, &dir.join("missing.mp4")).is_err());
        // A big photo gets a small cached picture; a second call reuses it.
        let photo = dir.join("photo.png");
        assert!(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "color=c=0x3355aa:s=1600x900", "-frames:v", "1"]).arg(&photo).status().unwrap().success());
        let small = ensure(&cache, &photo).expect("a still image gets a thumbnail");
        let dims = Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=width,height", "-of", "csv=p=0"]).arg(&small).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&dims.stdout).trim(), "480,270");
        assert_eq!(small, ensure(&cache, &photo).unwrap());
        // A picture already smaller than the cap is not blown up.
        let tiny = dir.join("tiny.png");
        assert!(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "color=c=0x3355aa:s=100x60", "-frames:v", "1"]).arg(&tiny).status().unwrap().success());
        let kept = ensure(&cache, &tiny).unwrap();
        let dims = Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=width,height", "-of", "csv=p=0"]).arg(&kept).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&dims.stdout).trim(), "100,60");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
