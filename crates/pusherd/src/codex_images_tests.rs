use super::*;
use pusher_core::models::Reply;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

/// Stands in for `CliRunner`, launching a fake `codex` script instead of the one on `PATH`.
struct ScriptRunner(PathBuf);

impl ModelRunner for ScriptRunner {
    fn run(&self, request: &Request) -> Result<Reply, ModelError> {
        let mut argv = request.argv();
        argv[0] = self.0.display().to_string();
        let raw = crate::runner::run_argv(&argv, request.timeout)?;
        match raw.code {
            Some(0) => models::parse(request.provider, &raw.stdout, request.schema.as_ref()),
            code => Err(ModelError::Failed(format!("exit {code:?}: {}", raw.stderr.trim()))),
        }
    }
}

/// Fails the test when anything is launched.
struct Never;

impl ModelRunner for Never {
    fn run(&self, _: &Request) -> Result<Reply, ModelError> {
        panic!("codex must not run for a refused request");
    }
}

struct Dirs {
    root: PathBuf,
    home: PathBuf,
    lib: PathBuf,
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn dirs() -> Dirs {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!("pusher-codex-img-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&root);
    let (home, lib) = (root.join("codex-home"), root.join("media"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&lib).unwrap();
    Dirs { root, home, lib }
}

fn message(text: &str) -> String {
    json!({"type": "item.completed", "item": {"id": "item_9", "type": "agent_message", "text": text}}).to_string()
}

fn completed() -> String {
    json!({"type": "turn.completed", "usage": {"input_tokens": 10, "cached_input_tokens": 0, "output_tokens": 5, "reasoning_output_tokens": 0}}).to_string()
}

/// A `codex` script: records its arguments, makes `make` PNGs (400x300) in the fake home, prints `events`.
fn fake_codex(d: &Dirs, make: &[&str], events: &[String]) -> ScriptRunner {
    let events_file = d.root.join("events.jsonl");
    std::fs::write(&events_file, events.join("\n") + "\n").unwrap();
    let mut script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", d.root.join("args.txt").display());
    for name in make {
        let path = d.home.join("generated_images/thread-1").join(name);
        script += &format!("mkdir -p '{}' && ffmpeg -v error -y -f lavfi -i color=c=red:s=400x300 -frames:v 1 '{}'\n", path.parent().unwrap().display(), path.display());
    }
    script += &format!("cat '{}'\n", events_file.display());
    script_runner(d, &script)
}

fn script_runner(d: &Dirs, script: &str) -> ScriptRunner {
    let path = d.root.join("codex");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    ScriptRunner(path)
}

fn made(d: &Dirs, name: &str) -> String {
    d.home.join("generated_images/thread-1").join(name).display().to_string()
}

fn reply(paths: &[String]) -> String {
    message(&json!({"paths": paths}).to_string())
}

fn dimensions(path: &Path) -> String {
    let out = Command::new("ffprobe").args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0"]).arg(path).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

const PROMPT: &str = "Dark fitness person facing a mirror, from behind!";

fn make(d: &Dirs, runner: &dyn ModelRunner, n: u32, size: &str, format: &str, folder: &str) -> Result<Vec<PathBuf>, String> {
    generate_photos(runner, &d.home, "gpt-6.1-sol", PROMPT, n, size, format, &d.lib, folder)
}

fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn go(dir: &Path, base: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            out.push(p.strip_prefix(base).unwrap().display().to_string());
            if std::fs::symlink_metadata(&p).unwrap().is_dir() {
                go(&p, base, out);
            }
        }
    }
    go(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn photos_are_converted_to_the_size_and_type_saved_in_the_folder_with_the_suffix_rule_and_codex_files_stay() {
    let d = dirs();
    let (a, b) = (made(&d, "exec-a.png"), made(&d, "exec-b.png"));
    let warning = json!({"type": "item.completed", "item": {"type": "error", "message": "instructions are large", "severity": "warning"}}).to_string();
    let runner = fake_codex(&d, &["exec-a.png", "exec-b.png"], &[warning, reply(&[a.clone(), b.clone()]), completed()]);
    let files = make(&d, &runner, 2, "512x768", "jpeg", "fitness-img").unwrap();
    assert_eq!(files, [d.lib.join("fitness-img/dark-fitness-person-facing-a-mirror.jpeg"), d.lib.join("fitness-img/dark-fitness-person-facing-a-mirror-2.jpeg")]);
    assert!(files.iter().all(|f| dimensions(f) == "512,768"), "cover-cropped to the requested size");
    assert_eq!(std::fs::read(&files[0]).unwrap()[..2], [0xFF, 0xD8], "a real JPEG");
    // What Codex made is left exactly where it was.
    assert!(Path::new(&a).is_file() && Path::new(&b).is_file());
    assert_eq!(dimensions(Path::new(&a)), "400,300");
    // The command line Codex got: the flags that were measured, the model and a prompt asking for 2 images and JSON.
    let args = std::fs::read_to_string(d.root.join("args.txt")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert_eq!(&args[..10], ["exec", "--json", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config", "--ignore-rules", "-s", "read-only", "-m", "gpt-6.1-sol"]);
    let prompt = std::fs::read_to_string(d.root.join("args.txt")).unwrap();
    for needle in [PROMPT, "2 separate images", "2:3", "\"paths\""] {
        assert!(prompt.contains(needle), "{needle} in {prompt}");
    }
    // Another batch: png/webp, and the next free suffixes.
    let runner = fake_codex(&d, &["exec-c.png"], &[reply(&[made(&d, "exec-c.png")]), completed()]);
    let png = make(&d, &runner, 1, "256x256", "png", "fitness-img").unwrap();
    assert_eq!(png[0], d.lib.join("fitness-img/dark-fitness-person-facing-a-mirror.png"));
    assert_eq!(dimensions(&png[0]), "256,256");
    let webp = make(&d, &runner, 1, "320x480", "webp", "fitness-img").unwrap();
    assert_eq!(webp[0], d.lib.join("fitness-img/dark-fitness-person-facing-a-mirror.webp"));
    assert_eq!(dimensions(&webp[0]), "320,480");
    let again = make(&d, &runner, 1, "256x256", "png", "fitness-img").unwrap();
    assert_eq!(again[0], d.lib.join("fitness-img/dark-fitness-person-facing-a-mirror-2.png"));
}

#[test]
fn the_default_is_a_1024x1536_png_in_the_library_root_and_new_files_are_found_when_the_reply_lists_none() {
    let d = dirs();
    // The model forgot the JSON; the images are still there.
    let runner = fake_codex(&d, &["exec-1.png"], &[message("Done, I made it."), completed()]);
    let files = make(&d, &runner, 1, DEFAULT_SIZE, "png", "").unwrap();
    assert_eq!(files, [d.lib.join("dark-fitness-person-facing-a-mirror.png")]);
    assert_eq!(dimensions(&files[0]), "1024,1536");
}

#[test]
fn a_path_outside_generated_images_is_ignored_even_through_a_link() {
    let d = dirs();
    let outside = d.root.join("private/secret.png");
    std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
    std::fs::write(&outside, b"not for the library").unwrap();
    // Only the outside file is listed and a link to it sits among the generated images: nothing qualifies.
    let link = d.home.join("generated_images/thread-1/link.png");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let runner = fake_codex(&d, &[], &[reply(&[outside.display().to_string(), link.display().to_string()]), completed()]);
    let err = make(&d, &runner, 1, "256x256", "png", "").unwrap_err();
    assert!(err.contains("no new images"), "{err}");
    assert!(tree(&d.lib).is_empty(), "nothing is written");
    // With a real new image next to it, only that one is used.
    let runner = fake_codex(&d, &["exec-real.png"], &[reply(&[outside.display().to_string(), made(&d, "exec-real.png")]), completed()]);
    assert_eq!(make(&d, &runner, 2, "256x256", "png", "").unwrap().len(), 1);
    assert_eq!(std::fs::read(&outside).unwrap(), b"not for the library");
}

#[test]
fn images_from_before_the_run_are_not_taken_and_nothing_is_written_without_new_ones() {
    let d = dirs();
    let old = d.home.join("generated_images/thread-0/exec-old.png");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    let ok = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=blue:s=64x64", "-frames:v", "1"]).arg(&old).status().unwrap();
    assert!(ok.success());
    let hour_ago = SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&old).unwrap().set_modified(hour_ago).unwrap();
    // The reply even lists the old file.
    let runner = fake_codex(&d, &[], &[reply(&[old.display().to_string()]), completed()]);
    let err = make(&d, &runner, 1, "256x256", "png", "pics").unwrap_err();
    assert!(err.contains("no new images") && err.contains("Nothing was saved"), "{err}");
    assert!(tree(&d.lib).is_empty(), "not even the folder is left behind with files: {:?}", tree(&d.lib));
    assert!(old.is_file(), "Codex's files are never touched");
}

#[test]
fn codex_missing_is_a_clear_error_and_a_timeout_stops_it() {
    let d = dirs();
    let missing = ScriptRunner(d.root.join("no-such-codex"));
    let err = make(&d, &missing, 1, "256x256", "png", "").unwrap_err();
    assert!(err.contains("Codex CLI is not available") && err.contains("sign in"), "{err}");
    let slow = script_runner(&d, "#!/bin/sh\nsleep 30\n");
    let started = std::time::Instant::now();
    let err = generate_with_timeout(&slow, &d.home, "gpt-6.1-sol", PROMPT, 1, "256x256", "png", &d.lib, "", Duration::from_millis(300)).unwrap_err();
    assert!(err.contains("did not finish in time"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(tree(&d.lib).is_empty());
    // The allowed time grows with the number of images.
    assert_eq!((timeout_for(1), timeout_for(3), timeout_for(10)), (Duration::from_secs(240), Duration::from_secs(480), Duration::from_secs(1320)));
}

#[test]
fn a_warning_is_not_fatal_but_a_real_error_or_a_failed_turn_is() {
    let d = dirs();
    let hard = json!({"type": "item.completed", "item": {"type": "error", "message": "You exceeded your usage limit."}}).to_string();
    let runner = fake_codex(&d, &["exec-a.png"], &[hard, reply(&[made(&d, "exec-a.png")]), completed()]);
    let err = make(&d, &runner, 1, "256x256", "png", "").unwrap_err();
    assert!(err.contains("usage limit"), "{err}");
    let failed = json!({"type": "turn.failed", "error": {"message": "model not found"}}).to_string();
    let runner = fake_codex(&d, &[], &[failed]);
    assert!(make(&d, &runner, 1, "256x256", "png", "").unwrap_err().contains("model not found"));
    let exit = script_runner(&d, "#!/bin/sh\necho 'not logged in' >&2\nexit 1\n");
    assert!(make(&d, &exit, 1, "256x256", "png", "").unwrap_err().contains("not logged in"));
    assert!(tree(&d.lib).is_empty());
}

#[test]
fn the_request_is_checked_before_codex_runs() {
    let d = dirs();
    let go = |model: &str, prompt: &str, n: u32, size: &str, format: &str, folder: &str| generate_photos(&Never, &d.home, model, prompt, n, size, format, &d.lib, folder);
    for n in [0, 11] {
        assert!(go("m", PROMPT, n, "1024x1536", "png", "").unwrap_err().contains("1-10"));
    }
    for size in ["1024", "axb", "63x1000", "1000x4097", "0x16", "-16x16"] {
        assert!(go("m", PROMPT, 1, size, "png", "").unwrap_err().contains("each side 64-4096"), "{size}");
    }
    // ffmpeg makes the size, so TikTok's 1080x1920 (not a multiple of 16) is fine: it gets past the size check.
    let missing = d.lib.join("not-a-library");
    for size in ["1080x1920", "1000x1000", "64x4096"] {
        let err = generate_photos(&Never, &d.home, "m", PROMPT, 1, size, "jpeg", &missing, "").unwrap_err();
        assert!(err.contains("media library does not exist"), "{size}: {err}");
    }
    assert!(go("m", PROMPT, 1, "1024x1536", "gif", "").unwrap_err().contains("png, jpeg or webp"));
    assert!(go("m", "   ", 1, "1024x1536", "png", "").unwrap_err().contains("Describe the photo"));
    assert!(go("m", &"x".repeat(4001), 1, "1024x1536", "png", "").is_err());
    assert!(go("-m", PROMPT, 1, "1024x1536", "png", "").is_err());
    for folder in ["../out", "/abs", ".hidden", "a/.b"] {
        assert!(go("m", PROMPT, 1, "1024x1536", "png", folder).is_err(), "{folder}");
    }
    std::os::unix::fs::symlink(&d.root, d.lib.join("link")).unwrap();
    assert!(go("m", PROMPT, 1, "1024x1536", "png", "link").unwrap_err().contains("not a plain folder"));
    assert_eq!(tree(&d.lib), ["link"], "refused requests create nothing");
}

#[test]
fn models_are_suggested_from_the_codex_cache() {
    let d = dirs();
    assert!(suggest_models(&d.home).is_empty(), "no cache");
    std::fs::write(d.home.join("models_cache.json"), "not json").unwrap();
    assert!(suggest_models(&d.home).is_empty(), "unreadable cache");
    let cache = json!({"models": [{"slug": "gpt-6.3-astra", "display_name": "A"}, {"slug": "gpt-6.1-sol"}, {"slug": "bad slug"}, {"name": "no slug"}]});
    std::fs::write(d.home.join("models_cache.json"), cache.to_string()).unwrap();
    assert_eq!(suggest_models(&d.home), ["gpt-6.3-astra", "gpt-6.1-sol"]);
}

/// The owner's real Codex CLI (ChatGPT plan): `cargo test -p pusherd --bin pusherd the_real_codex_makes_a_photo -- --ignored`.
#[test]
#[ignore]
fn the_real_codex_makes_a_photo() {
    let library = std::env::temp_dir().join(format!("pusher-real-codex-{}", std::process::id()));
    std::fs::create_dir_all(&library).unwrap();
    let model = std::env::var("PUSHER_CODEX_MODEL").unwrap_or_else(|_| "gpt-6.1-sol".into());
    let files = generate_photos(&crate::runner::CliRunner, &codex_home(), &model, "a neon green stickman scientist on a black background", 1, "1080x1920", "jpeg", &library, "real-test").unwrap();
    assert_eq!(files.len(), 1);
    let probe = Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=width,height,codec_name", "-of", "csv=p=0"]).arg(&files[0]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "mjpeg,1080,1920");
    eprintln!("saved {}", files[0].display());
}
