//! Local media library and HyperFrames project preparation.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime};

pub use pusher_core::media_folders as folders;

#[derive(Clone, Copy)]
enum Kind {
    Image,
    Video,
    Audio,
}

fn media_type(path: &Path) -> Option<(Kind, String)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let kind = match extension.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" => Kind::Image,
        "mp4" | "mov" | "webm" | "m4v" => Kind::Video,
        "mp3" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "flac" => Kind::Audio,
        _ => return None,
    };
    Some((kind, extension))
}

/// Match all query words against the basename or the medium's type.
/// Type aliases never include parent directory names.
pub fn matches_query(path: &Path, query: &str) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let aliases = match media_type(path) {
        Some((Kind::Image, _)) => "image images imagen imágenes foto fotos photo photos",
        Some((Kind::Video, _)) => "video videos vídeo vídeos",
        Some((Kind::Audio, _)) => "audio audios music música sonido",
        None => "",
    };
    query.split_whitespace().all(|word| {
        let word = word.to_lowercase();
        name.contains(&word) || aliases.split_whitespace().any(|alias| alias == word)
    })
}

/// Return supported regular files in `dir` and every visible subfolder
/// (dot dirs such as `.projects` are skipped), sorted by path. Each entry is
/// the real file path. A new library is empty.
pub fn list(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = match fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound && current == dir => return Ok(Vec::new()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    pending.push(path);
                }
            } else if media_type(&path).is_some() && file_type.is_file() {
                paths.push(path);
            }
        }
    }
    paths.sort();
    Ok(paths)
}

/// Copy a local media file into the library, preserving its name when available.
pub fn import(dir: &Path, source: &Path) -> io::Result<PathBuf> {
    validate(source)?;
    let mut input = File::open(source)?;
    fs::create_dir_all(dir)?;
    let name = source.file_name().expect("validated extension");
    for suffix in 1.. {
        let target = if suffix == 1 {
            dir.join(name)
        } else {
            let mut name = source.file_stem().expect("validated extension").to_os_string();
            name.push(format!("-{suffix}."));
            name.push(source.extension().expect("validated extension"));
            dir.join(name)
        };
        let mut output = match OpenOptions::new().write(true).create_new(true).open(&target) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = io::copy(&mut input, &mut output) {
            drop(output);
            let _ = fs::remove_file(&target);
            return Err(e);
        }
        return Ok(target);
    }
    unreachable!("unbounded iterator")
}

fn validate(path: &Path) -> io::Result<(Kind, String)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, format!("unsupported media file: {}", path.display()));
    let media = media_type(path).ok_or_else(invalid)?;
    if !fs::metadata(path)?.is_file() {
        return Err(invalid());
    }
    Ok(media)
}

pub fn recent_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut videos: Vec<_> = paths.iter().filter(|p| matches!(media_type(p), Some((Kind::Video, _)))).cloned().collect();
    videos.sort();
    videos.sort_by_cached_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
    videos.truncate(12);
    videos
}

pub fn video_time(path: &Path) -> String {
    clip_timing(path, Kind::Video).map(|(seconds, _)| duration_label(seconds)).unwrap_or_else(|_| "–:––".into())
}

fn duration_label(seconds: f64) -> String {
    let s = seconds.round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) }
    else { format!("{}:{:02}", s / 60, s % 60) }
}

/// A hung or very slow probe must not hold a worker thread for ever.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Run `command` with no stdin and collect its output, killing it when it has
/// not finished within `limit` (the error kind is `TimedOut`).
pub(crate) fn output_within(mut command: Command, limit: Duration) -> io::Result<Output> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // Read both pipes while waiting so a chatty child cannot fill them and stall.
    let mut out = child.stdout.take().map(|mut p| std::thread::spawn(move || { let mut b = Vec::new(); let _ = p.read_to_end(&mut b); b }));
    let mut err = child.stderr.take().map(|mut p| std::thread::spawn(move || { let mut b = Vec::new(); let _ = p.read_to_end(&mut b); b }));
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{:?} did not finish within {} s", command.get_program(), limit.as_secs_f32())));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let collect = |handle: &mut Option<std::thread::JoinHandle<Vec<u8>>>| handle.take().and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(Output { status, stdout: collect(&mut out), stderr: collect(&mut err) })
}

fn clip_timing(path: &Path, kind: Kind) -> io::Result<(f64, bool)> {
    if matches!(kind, Kind::Image) {
        return Ok((2.0, false));
    }
    // Absolute local paths cannot be interpreted as ffprobe options or URLs.
    let mut probe = Command::new("ffprobe");
    probe
        .args(["-v", "error", "-show_entries", "stream=codec_type:format=duration", "-of", "default=nw=1"])
        .arg(fs::canonicalize(path)?);
    let output = output_within(probe, PROBE_TIMEOUT)?;
    let info = String::from_utf8_lossy(&output.stdout);
    let has_video = info.lines().any(|line| line == "codec_type=video");
    let has_audio = info.lines().any(|line| line == "codec_type=audio");
    let right_stream = match kind {
        Kind::Image => unreachable!(),
        Kind::Video => has_video,
        Kind::Audio => has_audio,
    };
    if output.status.success() && right_stream {
        if let Some(duration) = info.lines().find_map(|line| line.strip_prefix("duration="))
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.)
        {
            return Ok((duration, has_audio));
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, format!("could not read media duration or stream: {}", path.display())))
}

/// Build an independent 1080 × 1920 project with clips in selection order.
/// Selections are local paths; a prior render may live outside the library.
pub fn prepare(dir: &Path, selected: &[PathBuf]) -> io::Result<PathBuf> {
    if selected.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "select at least one media file"));
    }
    let mut clips = String::new();
    let mut assets = Vec::with_capacity(selected.len());
    let mut start = 0.;
    for (index, path) in selected.iter().enumerate() {
        let (kind, extension) = validate(path)?;
        let (duration, has_audio) = clip_timing(path, kind)?;
        let id = format!("asset-{}", index + 1);
        let name = format!("{id}.{extension}");
        let (tag, track, attrs, end) = match kind {
            Kind::Image => ("img", 0, " alt=\"\"", ""),
            Kind::Video if has_audio => ("video", 1, " playsinline data-has-audio=\"true\"", "</video>"),
            Kind::Video => ("video", 1, " playsinline muted", "</video>"),
            Kind::Audio => ("audio", 2, " data-volume=\"1\"", "</audio>"),
        };
        writeln!(clips, "<{tag} id=\"{id}\" class=\"clip\" src=\"assets/{name}\" data-start=\"{start}\" data-duration=\"{duration}\" data-track-index=\"{track}\"{attrs}>{end}").expect("writing to a String cannot fail");
        assets.push((path, name));
        start += duration;
    }
    let html = format!(r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=1080, height=1920">
<title>Pusher media</title>
<style>
html, body {{ margin: 0; overflow: hidden; background: #101018; }}
#root {{ position: relative; width: 1080px; height: 1920px; }}
img, video {{ position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; }}
</style>
</head>
<body>
<div id="root" data-composition-id="main" data-start="0" data-duration="{start}" data-width="1080" data-height="1920" data-no-timeline>
{clips}</div>
</body>
</html>
"#);
    let parent = dir.join(".projects");
    fs::create_dir_all(&parent)?;
    let project = new_project(&parent)?;
    let write_project = || -> io::Result<()> {
        let asset_dir = project.join("assets");
        fs::create_dir(&asset_dir)?;
        for (source, name) in assets {
            fs::copy(source, asset_dir.join(name))?;
        }
        fs::write(project.join("index.html"), html)
    };
    if let Err(e) = write_project() {
        let _ = fs::remove_dir_all(&project);
        return Err(e);
    }
    Ok(project)
}

fn new_project(parent: &Path) -> io::Result<PathBuf> {
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
    for suffix in 0.. {
        let project = parent.join(format!("media-{stamp}-{}-{suffix}", std::process::id()));
        match fs::create_dir(&project) {
            Ok(()) => return Ok(project),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("unbounded iterator")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_recurses_into_folders_and_skips_dot_dirs() {
        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("pusher-medialist-{}-{stamp}", std::process::id()));
        let b = root.join("A/B");
        fs::create_dir_all(&b).unwrap();
        fs::create_dir_all(root.join(".trash")).unwrap();
        fs::write(root.join("top.png"), b"1").unwrap();
        fs::write(root.join("A/mid.wav"), b"2").unwrap();
        fs::write(b.join("deep.mp4"), b"3").unwrap();
        fs::write(b.join("notes.txt"), b"4").unwrap();
        fs::write(root.join(".trash/gone.png"), b"6").unwrap();
        assert_eq!(list(&root).unwrap(), [b.join("deep.mp4"), root.join("A/mid.wav"), root.join("top.png")]);
        assert!(list(&root.join("missing")).unwrap().is_empty());
        assert!(matches_query(&b.join("deep.mp4"), "video deep"));
        fs::remove_dir_all(&root).unwrap();
    }
    use std::{fs, process::Command, time::SystemTime};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!("pusher-media-{}-{stamp}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn search_combines_filename_and_media_kind() {
        let path = Path::new("Costa Sur.JPG");
        assert!(matches_query(path, " foto   SUR "));
        assert!(matches_query(path, "jpg costa"));
        assert!(matches_query(path, ""));
        assert!(!matches_query(path, "video costa"));
        assert!(matches_query(Path::new("Beat.FLAC"), "audio beat"));
        assert!(matches_query(Path::new("Final.MOV"), "video final"));
    }

    #[test]
    fn library_lists_supported_imports_without_overwriting_or_exposing_other_files() {
        let tmp = Scratch::new();
        let dir = tmp.0.join("library");
        assert!(list(&dir).unwrap().is_empty());
        assert!(!dir.exists());
        let photo = tmp.0.join("Photo.JPG");
        fs::write(&photo, b"first").unwrap();
        let first = import(&dir, &photo).unwrap();
        fs::write(&photo, b"second").unwrap();
        let second = import(&dir, &photo).unwrap();
        let audio = tmp.0.join("voice.wav");
        fs::write(&audio, b"audio").unwrap();
        let voice = import(&dir, &audio).unwrap();
        let render = tmp.0.join("previous.mp4");
        fs::write(&render, b"mp4").unwrap();
        let video = import(&dir, &render).unwrap();
        let other = dir.join("notes.txt");
        fs::write(&other, b"notes").unwrap();
        fs::create_dir(dir.join("fake.png")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&photo, dir.join("linked.png")).unwrap();
        assert_eq!(first, dir.join("Photo.JPG"));
        assert_eq!(second, dir.join("Photo-2.JPG"));
        assert_eq!(fs::read(&first).unwrap(), b"first");
        assert_eq!(fs::read(&second).unwrap(), b"second");
        assert_eq!(fs::read(&voice).unwrap(), b"audio");
        assert_eq!(fs::read(&video).unwrap(), b"mp4");
        let expected = [second, first, video, voice];
        assert_eq!(list(&dir).unwrap(), expected);
        let count = fs::read_dir(&dir).unwrap().count();
        assert_eq!(import(&dir, &other).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), count);
        assert_eq!(list(&dir).unwrap(), expected);
    }

    #[test]
    fn preparation_copies_assets_with_safe_names_and_isolates_projects() {
        let tmp = Scratch::new();
        let dir = tmp.0.join("library");
        assert_eq!(prepare(&dir, &[]).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(!dir.exists());
        let first = tmp.0.join("a &' <photo>.PNG");
        let second = tmp.0.join("a \">photo.JPG");
        fs::write(&first, b"one").unwrap();
        fs::write(&second, b"two").unwrap();
        let selection = [first, second];
        let project = prepare(&dir, &selection).unwrap();
        let other = prepare(&dir, &selection).unwrap();
        assert_ne!(project, other);
        assert_eq!(fs::read(project.join("assets/asset-1.png")).unwrap(), b"one");
        assert_eq!(fs::read(project.join("assets/asset-2.jpg")).unwrap(), b"two");
        let html = fs::read_to_string(project.join("index.html")).unwrap();
        assert!(html.contains("data-width=\"1080\" data-height=\"1920\""));
        assert!(html.contains("data-no-timeline"));
        assert!(html.contains("src=\"assets/asset-1.png\""));
        assert!(html.contains("src=\"assets/asset-2.jpg\""));
        assert!(!html.contains("<photo>"));
        assert!(!html.contains("https://"));
        assert!(list(&dir).unwrap().is_empty());
        let count = fs::read_dir(project.parent().unwrap()).unwrap().count();
        assert_eq!(prepare(&dir, &[tmp.0.join("missing.png")]).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(project.parent().unwrap()).unwrap().count(), count);
    }

    fn run_bytes(command: &mut Command) -> Vec<u8> {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{command:?}: {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        output.stdout
    }

    fn run(command: &mut Command) -> String {
        String::from_utf8(run_bytes(command)).unwrap()
    }

    #[test]
    #[ignore = "requires installed HyperFrames, Chrome, FFmpeg and FFprobe"]
    fn renders_local_media() {
        let tmp = Scratch::new();
        let dir = tmp.0.join("library");
        let image = tmp.0.join("photo & hero.PNG");
        let video = tmp.0.join("previous output.mp4");
        let audio = tmp.0.join("voice.wav");
        run(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "color=red:s=64x64", "-frames:v", "1", "-threads", "1", "-update", "1"]).arg(&image));
        run(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "color=blue:s=64x64:d=1", "-c:v", "libx264", "-threads", "1"]).arg(&video));
        run(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=1"]).arg(&audio));
        let selection = [import(&dir, &image).unwrap(), video, import(&dir, &audio).unwrap()];
        let project = prepare(&dir, &selection).unwrap();
        let cli = std::env::var_os("PUSHER_HF_CLI").expect("set PUSHER_HF_CLI to the installed CLI");
        let config = tmp.0.join("config");
        let cache = tmp.0.join("cache");
        let local_cli = || {
            let mut command = Command::new(&cli);
            command.current_dir(&project).env("DO_NOT_TRACK", "1")
                .env("XDG_CONFIG_HOME", &config).env("XDG_CACHE_HOME", &cache);
            command
        };
        let check = run(local_cli().args(["check", "--json"]));
        assert!(check.replace(char::is_whitespace, "").contains("\"ok\":true"), "{check}");
        let output = tmp.0.join("rendered.mp4");
        run(local_cli().args(["render", "--quality", "draft", "--workers", "1", "-o"]).arg(&output));
        let probe = run(Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=codec_type,width,height:format=duration", "-of", "default=nw=1"]).arg(&output));
        println!("{probe}");
        for line in ["codec_type=video", "width=1080", "height=1920", "codec_type=audio"] {
            assert!(probe.lines().any(|l| l == line), "{probe}");
        }
        let duration: f64 = probe.lines().find_map(|l| l.strip_prefix("duration=")).unwrap().parse().unwrap();
        assert!((duration - 4.).abs() < 0.1, "{probe}");
        let sample_pixel = |time: &str| {
            run_bytes(Command::new("ffmpeg").args(["-v", "error", "-ss", time, "-i"])
                .arg(&output).args(["-an", "-frames:v", "1", "-vf", "crop=2:2,format=rgb24", "-threads", "1", "-f", "rawvideo", "-"]))
        };
        let photo_pixel = sample_pixel("0.5");
        let video_pixel = sample_pixel("2.5");
        assert!(photo_pixel[0] > 180 && photo_pixel[2] < 50, "{photo_pixel:?}");
        assert!(video_pixel[2] > 180 && video_pixel[0] < 50, "{video_pixel:?}");
        let voice = run_bytes(Command::new("ffmpeg").args(["-v", "error", "-ss", "3.2", "-i"])
            .arg(&output).args(["-vn", "-t", "0.3", "-ac", "1", "-f", "s16le", "-"]));
        assert!(voice.chunks_exact(2).any(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs() > 100));
        assert!(import(&dir, &output).unwrap().is_file());
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;
    #[test]
    fn recent_videos_ignore_images_and_show_clip_time() {
        let paths = ["a.jpg", "b.mp4", "c.wav", "d.mov"].map(PathBuf::from);
        assert_eq!(recent_paths(&paths), [paths[1].clone(),paths[3].clone()]);
        assert_eq!(duration_label(75.2), "1:15");
        assert_eq!(duration_label(3605.), "1:00:05");
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::*;

    #[test]
    fn a_command_that_finishes_returns_its_output_and_status() {
        let mut ok = Command::new("echo");
        ok.arg("hello");
        let out = output_within(ok, Duration::from_secs(5)).unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
        let failed = output_within(Command::new("false"), Duration::from_secs(5)).unwrap();
        assert!(!failed.status.success());
        assert!(output_within(Command::new("pusher-no-such-program"), Duration::from_secs(1)).is_err());
    }

    #[test]
    fn a_command_that_hangs_is_killed_at_the_limit() {
        let mut hang = Command::new("sleep");
        hang.arg("30");
        let started = Instant::now();
        let err = output_within(hang, Duration::from_millis(300)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(3), "it did not wait for the 30 s sleep");
    }

    #[test]
    fn a_chatty_command_cannot_fill_its_pipe_and_stall() {
        let mut chatty = Command::new("sh");
        chatty.args(["-c", "head -c 400000 /dev/zero | tr '\\0' x"]);
        let out = output_within(chatty, Duration::from_secs(10)).unwrap();
        assert_eq!(out.stdout.len(), 400_000);
    }
}
