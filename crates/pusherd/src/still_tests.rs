use super::*;
use crate::flow::{Runner, Shared, lock};
use crate::store::{DEFAULT_WORKSPACE, Store};
use pusher_core::models::{Assignment, ModelError, ModelRunner, Provider, Reply, Request, Role, Usage};
use pusher_core::still::{GridStyle, StillOptions};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------- helpers --

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("pusherd-still-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("media")).unwrap();
        fs::create_dir_all(dir.join("scratch")).unwrap();
        Self(dir)
    }
    fn lib(&self) -> PathBuf { self.0.join("media") }
    fn scratch(&self) -> PathBuf { self.0.join("scratch") }
}

impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("-version").output().is_ok()
}

fn ffmpeg_ok() -> bool { have("ffmpeg") && have("ffprobe") }

/// A real PNG made by ffmpeg, `w`x`h`.
fn make_png(path: &Path, w: u32, h: u32) {
    let ok = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i"]).arg(format!("testsrc=s={w}x{h}:d=1")).args(["-frames:v", "1"]).arg(path).status().unwrap().success();
    assert!(ok, "ffmpeg could not make {}", path.display());
}

fn size_of(path: &Path) -> (u32, u32) {
    let out = Command::new("ffprobe").args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0:s=x"]).arg(path).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (w, h) = s.split_once('x').unwrap_or_else(|| panic!("ffprobe said {s:?} for {}", path.display()));
    (w.parse().unwrap(), h.parse().unwrap())
}

/// Stands in for Chrome: records the page it was given and answers with a 300x200 PNG.
#[derive(Default)]
struct FakeEngine {
    pages: Mutex<Vec<(String, Vec<String>)>>,
    fail: bool,
}

impl Engine for FakeEngine {
    fn capture(&self, project: &Path, out_dir: &Path) -> Result<PathBuf, String> {
        let html = fs::read_to_string(project.join("index.html")).map_err(|e| e.to_string())?;
        let mut assets: Vec<String> = fs::read_dir(project.join("assets")).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        assets.sort();
        self.pages.lock().unwrap().push((html, assets));
        if self.fail {
            return Err("Chrome crashed".into());
        }
        let png = out_dir.join("at-0s.png");
        make_png(&png, 300, 200);
        Ok(png)
    }
}

fn opts(w: u64, h: u64, f: &str) -> StillOptions {
    StillOptions::resolve(Some((w, h)), Some(f)).unwrap()
}

fn photos(lib: &Path, folder: &str, names: &[&str]) {
    fs::create_dir_all(lib.join(folder)).unwrap();
    for n in names {
        fs::write(lib.join(folder).join(n), format!("bytes of {n}")).unwrap();
    }
}

fn store() -> Shared {
    Arc::new(Mutex::new(Store::open_in_memory().unwrap()))
}

fn spec(name: &str, folder: &str, count: usize) -> PhotoTemplateSpec {
    PhotoTemplateSpec { name: name.into(), notes: String::new(), folder: Some(folder.into()), photos: None, count, html: None, style: GridStyle::default(), width: 1080, height: 1920 }
}

struct FakeModel {
    replies: Mutex<Vec<Result<Value, ModelError>>>,
    prompts: Mutex<Vec<String>>,
}

impl FakeModel {
    fn new(replies: Vec<Result<Value, ModelError>>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies), prompts: Mutex::default() })
    }
}

impl ModelRunner for FakeModel {
    fn run(&self, r: &Request) -> Result<Reply, ModelError> {
        self.prompts.lock().unwrap().push(r.prompt.clone());
        let next = self.replies.lock().unwrap().remove(0);
        next.map(|value| Reply { value, usage: Usage { input_tokens: 10, output_tokens: 5, ..Usage::default() } })
    }
}

fn wait_job(s: &Shared, id: i64) -> crate::store::AiJob {
    for _ in 0..300 {
        let j = lock(s).get_ai_job(id).unwrap().unwrap();
        if j.state != "running" && j.state != "queued" {
            return j;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("job {id} never finished");
}

// ------------------------------------------------------------ render_html --

#[test]
fn a_page_becomes_a_still_of_exactly_the_requested_size_and_type() {
    if !ffmpeg_ok() { return; }
    let t = Scratch::new();
    let engine = FakeEngine::default();
    for (w, h, f, magic) in [(1080u64, 1920u64, "jpeg", &[0xFFu8, 0xD8][..]), (500, 500, "png", &[0x89, b'P'][..]), (640, 360, "webp", b"RI")] {
        let out = render_html(&engine, &t.scratch(), "<p>{{width}}x{{height}}</p>", &[], None, opts(w, h, f), &t.lib(), "page").unwrap();
        assert_eq!(size_of(&out), (w as u32, h as u32), "{f}");
        assert!(fs::read(&out).unwrap().starts_with(magic), "{f} file header");
        assert_eq!(out.extension().unwrap(), if f == "jpeg" { "jpg" } else { f });
    }
    assert_eq!(engine.pages.lock().unwrap()[0].0, "<p>1080x1920</p>", "the requested size reaches the page");
    assert_eq!(fs::read_dir(t.scratch()).unwrap().count(), 0, "scratch is removed");
}

#[test]
fn the_same_name_twice_gets_the_library_suffix_and_never_overwrites() {
    if !ffmpeg_ok() { return; }
    let t = Scratch::new();
    let engine = FakeEngine::default();
    let go = || render_html(&engine, &t.scratch(), "x", &[], None, opts(200, 200, "png"), &t.lib(), "grid").unwrap();
    let names: Vec<String> = (0..3).map(|_| go().file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["grid.png", "grid-2.png", "grid-3.png"]);
}

#[test]
fn a_failed_capture_leaves_no_file_and_no_scratch() {
    let t = Scratch::new();
    let engine = FakeEngine { fail: true, ..Default::default() };
    let err = render_html(&engine, &t.scratch(), "x", &[], None, opts(200, 200, "png"), &t.lib(), "grid").unwrap_err();
    assert_eq!(err, "Chrome crashed");
    assert_eq!(fs::read_dir(t.lib()).unwrap().count(), 0);
    assert_eq!(fs::read_dir(t.scratch()).unwrap().count(), 0);
}

#[test]
fn photos_are_copied_in_as_numbered_assets_and_text_is_escaped() {
    if !ffmpeg_ok() { return; }
    let t = Scratch::new();
    photos(&t.lib(), "fit", &["a b.jpg", "c.png"]);
    let engine = FakeEngine::default();
    let list = [t.lib().join("fit/a b.jpg"), t.lib().join("fit/c.png")];
    render_html(&engine, &t.scratch(), "<img src=\"{{photo1}}\"><img src=\"{{photo2}}\">{{#text}}<b>{{text}}</b>{{/text}}", &list, Some("<Go> hard"), opts(200, 200, "jpeg"), &t.lib(), "p").unwrap();
    let (html, assets) = engine.pages.lock().unwrap()[0].clone();
    assert_eq!(assets, ["photo-1.jpg", "photo-2.png"]);
    assert_eq!(html, "<img src=\"assets/photo-1.jpg\"><img src=\"assets/photo-2.png\"><b>&lt;Go&gt; hard</b>", "file names with spaces never reach the page");
}

// ------------------------------------------------------------ the CLI part --

#[cfg(unix)]
mod cli {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("fake-hyperframes");
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn a_missing_cli_says_it_could_not_start() {
        let t = Scratch::new();
        let e = HyperFramesEngine::new(t.0.join("nope"));
        let err = e.capture(&t.scratch(), &t.scratch()).unwrap_err();
        assert!(err.contains("could not start"), "{err}");
    }

    #[test]
    fn the_snapshot_command_is_asked_for_one_frame_at_zero_and_its_png_is_found() {
        if !ffmpeg_ok() { return; }
        let t = Scratch::new();
        let log = t.0.join("args.txt");
        let cli = script(&t.0, &format!("echo \"$@\" > {}\nout=\"\"\nwhile [ $# -gt 0 ]; do if [ \"$1\" = -o ]; then out=$2; fi; shift; done\nmkdir -p \"$out\"\nffmpeg -v error -y -f lavfi -i testsrc=s=64x64:d=1 -frames:v 1 \"$out/at-0s.png\"", log.display()));
        let project = t.0.join("project");
        fs::create_dir_all(&project).unwrap();
        let out_dir = t.0.join("snap");
        let png = HyperFramesEngine::new(cli).capture(&project, &out_dir).unwrap();
        assert_eq!(png, out_dir.join("at-0s.png"));
        let args = fs::read_to_string(log).unwrap();
        assert!(args.starts_with(&format!("snapshot {}", project.display())), "{args}");
        for flag in ["--at 0", "--no-end", "--keep", &format!("-o {}", out_dir.display())] {
            assert!(args.contains(flag), "{flag} in {args}");
        }
    }

    #[test]
    fn a_failing_cli_reports_the_end_of_its_error_output_and_a_silent_one_reports_no_png() {
        let t = Scratch::new();
        let cli = script(&t.0, "echo 'no browser found' >&2; exit 3");
        let err = HyperFramesEngine::new(cli).capture(&t.0, &t.0.join("o")).unwrap_err();
        assert!(err.contains("no browser found"), "{err}");
        let quiet = script(&t.0, "exit 0");
        let err = HyperFramesEngine::new(quiet).capture(&t.0, &t.0.join("o2")).unwrap_err();
        assert!(err.contains("no image"), "{err}");
    }

    #[test]
    fn a_hung_cli_is_stopped_at_the_deadline() {
        let t = Scratch::new();
        let cli = script(&t.0, "sleep 30");
        let mut e = HyperFramesEngine::new(cli);
        e.timeout = std::time::Duration::from_millis(300);
        let started = std::time::Instant::now();
        let err = e.capture(&t.0, &t.0.join("o")).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed().as_secs() < 10);
    }
}

/// Needs the pinned CLI and Chrome: `cargo test -p pusherd -- --ignored`.
#[test]
#[ignore]
fn the_real_cli_takes_a_still_of_a_page() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let t = Scratch::new();
    let engine = HyperFramesEngine::new(root.join("tools/hyperframes/node_modules/.bin/hyperframes"));
    let html = pusher_core::still::grid_html(6, 1080, 1920, &GridStyle::default()).unwrap();
    let list: Vec<PathBuf> = (0..6).map(|i| { let p = t.lib().join(format!("p{i}.png")); make_png(&p, 400, 600); p }).collect();
    let out = render_html(&engine, &t.scratch(), &html, &list, Some("Keep going"), opts(1080, 1920, "jpeg"), &t.lib(), "grid").unwrap();
    assert_eq!(size_of(&out), (1080, 1920));
}

// ------------------------------------------------------------ library paths --

#[test]
fn library_paths_stay_inside_the_library() {
    let t = Scratch::new();
    photos(&t.lib(), "fit", &["a.png"]);
    for bad in ["../x", "fit/../../x", "/etc", ".hidden", "fit/.x", "a\0b"] {
        assert!(library_folder(&t.lib(), bad, true).is_err(), "{bad:?}");
    }
    assert_eq!(library_folder(&t.lib(), "", true).unwrap(), t.lib());
    assert_eq!(library_folder(&t.lib(), "new/deep", true).unwrap(), t.lib().join("new/deep"));
    assert!(library_folder(&t.lib(), "other", false).unwrap_err().contains("not found"));
    assert!(!t.lib().join("other").exists(), "looking never creates");
    #[cfg(unix)]
    {
        let outside = t.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, t.lib().join("link")).unwrap();
        assert!(library_folder(&t.lib(), "link", true).unwrap_err().contains("not a plain folder"));
        assert!(library_folder(&t.lib(), "link/sub", true).is_err());
        assert!(!outside.join("sub").exists());
        fs::write(outside.join("s.png"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.join("s.png"), t.lib().join("fit/s.png")).unwrap();
        assert!(library_photo(&t.lib(), "fit/s.png").is_err(), "a linked file is not a library photo");
    }
}

#[test]
fn only_png_jpeg_and_webp_files_of_the_library_are_photos() {
    let t = Scratch::new();
    photos(&t.lib(), "fit", &["a.PNG", "b.jpeg", "c.webp", "d.mp4", "e.txt"]);
    assert!(library_photo(&t.lib(), "fit/a.PNG").is_ok());
    assert!(library_photo(&t.lib(), "fit/b.jpeg").is_ok() && library_photo(&t.lib(), "fit/c.webp").is_ok());
    assert!(library_photo(&t.lib(), "fit/d.mp4").unwrap_err().contains("not a photo"));
    assert!(library_photo(&t.lib(), "fit/e.txt").is_err());
    assert!(library_photo(&t.lib(), "fit/none.png").unwrap_err().contains("not found"));
    assert!(library_photo(&t.lib(), "fit").is_err());
}

#[test]
fn a_folder_gives_its_first_photos_by_name_and_a_list_must_match_the_count() {
    let t = Scratch::new();
    photos(&t.lib(), "fit", &["03.jpg", "01.jpg", "02.png", "notes.txt", ".hidden.jpg", "clip.mp4"]);
    fs::create_dir_all(t.lib().join("fit/sub")).unwrap();
    fs::write(t.lib().join("fit/sub/04.jpg"), b"x").unwrap();
    assert_eq!(pick_photos(&t.lib(), Some("fit"), None, 2).unwrap(), ["fit/01.jpg", "fit/02.png"]);
    assert_eq!(pick_photos(&t.lib(), Some("fit"), None, 3).unwrap(), ["fit/01.jpg", "fit/02.png", "fit/03.jpg"]);
    assert_eq!(pick_photos(&t.lib(), Some("fit"), None, 4).unwrap_err(), "“fit” has 3 photos; the template needs 4.");
    let list = vec!["fit/03.jpg".to_owned(), "fit/01.jpg".to_owned()];
    assert_eq!(pick_photos(&t.lib(), None, Some(&list), 2).unwrap(), list, "a given list keeps its order");
    assert_eq!(pick_photos(&t.lib(), None, Some(&list), 3).unwrap_err(), "The list has 2 photos; the template needs 3.");
    assert!(pick_photos(&t.lib(), None, Some(&["fit/none.jpg".to_owned()]), 1).is_err());
    assert_eq!(pick_photos(&t.lib(), None, None, 1).unwrap_err(), "Give a library folder or a list of photos.");
    assert!(pick_photos(&t.lib(), Some("nope"), None, 1).is_err());
}

// --------------------------------------------------------- photo templates --

#[test]
fn a_photo_template_keeps_its_kind_photos_and_a_six_slot_grid() {
    let t = Scratch::new();
    photos(&t.lib(), "fitness-img", &["1.jpg", "2.jpg", "3.jpg", "4.jpg", "5.jpg", "6.jpg", "7.jpg"]);
    let s = store();
    let video = lock(&s).create_template(DEFAULT_WORKSPACE, "Old video", "", &["/m/a.mp4".into()], 1).unwrap();
    let made = create_photo_template(&s, &t.lib(), DEFAULT_WORKSPACE, &spec("Grid of six", "fitness-img", 6), 10).unwrap();
    let id = made["id"].as_i64().unwrap();
    assert_eq!(made["photos"], json!(["fitness-img/1.jpg", "fitness-img/2.jpg", "fitness-img/3.jpg", "fitness-img/4.jpg", "fitness-img/5.jpg", "fitness-img/6.jpg"]));
    let got = lock(&s).get_template(id).unwrap().unwrap();
    assert_eq!((got.kind.as_str(), got.status.as_str(), got.media.len()), ("photo", "draft", 6));
    let layout = got.layout.unwrap();
    assert_eq!((layout["count"].as_u64(), layout["folder"].as_str(), layout["width"].as_u64()), (Some(6), Some("fitness-img"), Some(1080)));
    assert!(pusher_core::still::check_slots(layout["html"].as_str().unwrap(), 6).is_ok());
    assert_eq!(lock(&s).get_template(video).unwrap().unwrap().kind, "video", "existing templates are untouched");
}

#[test]
fn a_photo_template_is_refused_before_anything_is_stored() {
    let t = Scratch::new();
    photos(&t.lib(), "fit", &["1.jpg", "2.jpg"]);
    let s = store();
    let try_it = |mut sp: PhotoTemplateSpec, edit: &dyn Fn(&mut PhotoTemplateSpec)| { edit(&mut sp); create_photo_template(&s, &t.lib(), DEFAULT_WORKSPACE, &sp, 1).unwrap_err() };
    assert_eq!(try_it(spec("T", "fit", 3), &|_| {}), "“fit” has 2 photos; the template needs 3.");
    assert!(try_it(spec("", "fit", 2), &|_| {}).contains("name"));
    assert!(try_it(spec("T", "fit", 0), &|_| {}).contains("1-36"));
    assert!(try_it(spec("T", "fit", 37), &|_| {}).contains("1-36"));
    assert!(try_it(spec("T", "fit", 2), &|p| p.html = Some("<img src='{{photo1}}'>".into())).contains("{{photo2}}"));
    assert!(try_it(spec("T", "fit", 2), &|p| { p.folder = None; p.photos = None }).contains("folder or a list"));
    assert!(try_it(spec("T", "fit", 2), &|p| p.width = 10).contains("between"));
    assert!(try_it(spec("T", "../fit", 2), &|_| {}).contains("inside the media library"));
    assert!(lock(&s).list_templates(DEFAULT_WORKSPACE).unwrap().is_empty());
    // A custom page with every slot is stored as given.
    let mut sp = spec("Custom", "fit", 2);
    sp.html = Some("<img src='{{photo1}}'><img src='{{photo2}}'><p>{{text}}</p>".into());
    let id = create_photo_template(&s, &t.lib(), DEFAULT_WORKSPACE, &sp, 1).unwrap()["id"].as_i64().unwrap();
    assert_eq!(lock(&s).get_template(id).unwrap().unwrap().layout.unwrap()["html"], "<img src='{{photo1}}'><img src='{{photo2}}'><p>{{text}}</p>");
}

#[test]
fn variants_carry_their_own_text_and_a_photo_template_is_not_a_video_one() {
    let t = Scratch::new();
    photos(&t.lib(), "fit", &["1.jpg"]);
    let s = store();
    let id = create_photo_template(&s, &t.lib(), DEFAULT_WORKSPACE, &spec("T", "fit", 1), 1).unwrap()["id"].as_i64().unwrap();
    let ids = add_photo_variants(&s, DEFAULT_WORKSPACE, id, &[("Monday".into(), "  Show up\ntoday ".into()), ("Tuesday".into(), "Again".into())], 5).unwrap();
    let vs = lock(&s).list_variants(DEFAULT_WORKSPACE, Some(id)).unwrap();
    assert_eq!(vs.iter().map(|v| v.id).collect::<Vec<_>>(), ids);
    assert_eq!(vs[0].brief, json!({"kind": "photo", "title": "Monday", "text": "Show up today"}));
    assert_eq!((vs[0].status.as_str(), vs[1].brief["text"].as_str()), ("draft", Some("Again")));
    assert_eq!(add_photo_variants(&s, DEFAULT_WORKSPACE, id, &[("x".into(), "  ".into())], 5).unwrap_err(), "A photo variant needs text.");
    assert_eq!(add_photo_variants(&s, DEFAULT_WORKSPACE, id, &[], 5).unwrap_err(), "Give at least one variant.");
    let video = lock(&s).create_template(DEFAULT_WORKSPACE, "V", "", &[], 1).unwrap();
    assert_eq!(add_photo_variants(&s, DEFAULT_WORKSPACE, video, &[("x".into(), "y".into())], 5).unwrap_err(), "This is not a photo template.");
    assert_eq!(add_photo_variants(&s, DEFAULT_WORKSPACE, 999, &[("x".into(), "y".into())], 5).unwrap_err(), "There is no such template.");
    assert_eq!(lock(&s).list_variants(DEFAULT_WORKSPACE, None).unwrap().len(), 2, "refused requests store nothing");
}

// ------------------------------------------------------------- the writer --

fn writer_env(t: &Scratch, replies: Vec<Result<Value, ModelError>>) -> (Shared, Arc<FakeModel>, Runner, i64) {
    photos(&t.lib(), "fit", &["1.jpg", "2.jpg"]);
    let s = store();
    let id = create_photo_template(&s, &t.lib(), DEFAULT_WORKSPACE, &spec("Fitness grid", "fit", 2), 1).unwrap()["id"].as_i64().unwrap();
    let fake = FakeModel::new(replies);
    let runner: Runner = fake.clone();
    (s, fake, runner, id)
}

#[test]
fn the_variant_writer_writes_one_text_per_variant_and_the_usage_is_recorded() {
    let t = Scratch::new();
    let reply = json!({"variants": [
        {"title": "Mon", "text": "Sweat now, shine later"}, {"title": "Tue", "text": "  "}, {"title": "Wed", "text": "One more rep"}, {"title": "Thu", "text": "Extra"}, {"title": "Fri", "text": "Too many"}]});
    let (s, fake, runner, id) = writer_env(&t, vec![Ok(reply)]);
    assert!(start_photo_variants(&s, &runner, DEFAULT_WORKSPACE, id, 3, Some("motivational fitness"), 7).unwrap_err().contains("No model is assigned to Variant writer"));
    lock(&s).set_assignment(&Assignment { role: Role::VariantWriter, provider: Provider::Claude, model: "haiku".into() }).unwrap();
    let job = start_photo_variants(&s, &runner, DEFAULT_WORKSPACE, id, 3, Some("motivational fitness"), 7).unwrap();
    assert_eq!(wait_job(&s, job).state, "done");
    let vs = lock(&s).list_variants(DEFAULT_WORKSPACE, Some(id)).unwrap();
    assert_eq!(vs.iter().map(|v| (v.title.as_str(), v.brief["text"].as_str().unwrap(), v.brief["kind"].as_str().unwrap())).collect::<Vec<_>>(),
        [("Mon", "Sweat now, shine later", "photo"), ("Wed", "One more rep", "photo"), ("Thu", "Extra", "photo")], "a blank text is dropped and the batch is capped at the count");
    let prompt = fake.prompts.lock().unwrap()[0].clone();
    assert!(prompt.contains("motivational fitness") && prompt.contains("Fitness grid") && prompt.contains("exactly 3"), "{prompt}");
    assert!(lock(&s).usage_summary(0).unwrap().iter().any(|r| r.role == "variant_writer" && r.calls == 1));
}

#[test]
fn a_bad_answer_or_a_video_template_fails_cleanly_and_stores_no_variant() {
    let t = Scratch::new();
    let (s, _fake, runner, id) = writer_env(&t, vec![Ok(json!({"variants": [{"title": "x", "text": " "}]})), Err(ModelError::Failed("boom".into()))]);
    lock(&s).set_assignment(&Assignment { role: Role::VariantWriter, provider: Provider::Claude, model: "haiku".into() }).unwrap();
    for _ in 0..2 {
        let job = start_photo_variants(&s, &runner, DEFAULT_WORKSPACE, id, 2, None, 7).unwrap();
        assert_eq!(wait_job(&s, job).state, "failed");
    }
    assert!(lock(&s).list_variants(DEFAULT_WORKSPACE, None).unwrap().is_empty());
    let video = lock(&s).create_template(DEFAULT_WORKSPACE, "V", "", &[], 1).unwrap();
    assert_eq!(start_photo_variants(&s, &runner, DEFAULT_WORKSPACE, video, 2, None, 7).unwrap_err(), "This is not a photo template.");
    assert!(start_photo_variants(&s, &runner, DEFAULT_WORKSPACE, id, 0, None, 7).unwrap_err().contains("1-10"));
    assert!(start_photo_variants(&s, &runner, DEFAULT_WORKSPACE, id, 11, None, 7).unwrap_err().contains("1-10"));
}

// ---------------------------------------------------------- render to library --

fn rendered_env(t: &Scratch) -> (Shared, i64, Vec<i64>) {
    photos(&t.lib(), "fit", &["1.jpg", "2.jpg", "3.jpg", "4.jpg"]);
    let s = store();
    let id = create_photo_template(&s, &t.lib(), DEFAULT_WORKSPACE, &spec("Fitness grid", "fit", 4), 1).unwrap()["id"].as_i64().unwrap();
    let ids = add_photo_variants(&s, DEFAULT_WORKSPACE, id, &[("Day one".into(), "Start today".into()), ("Day two".into(), "Keep going".into()), ("Day three".into(), "Never quit".into())], 2).unwrap();
    (s, id, ids)
}

fn req(source: Source, o: StillOptions, folder: &str) -> StillRequest {
    StillRequest { source, text: None, photos: None, opts: o, folder: folder.into(), name: None }
}

#[test]
fn a_variant_renders_to_its_own_photo_in_the_requested_library_folder() {
    if !ffmpeg_ok() { return; }
    let t = Scratch::new();
    let (s, _id, ids) = rendered_env(&t);
    let engine = FakeEngine::default();
    let out = render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &req(Source::Variant(ids[1]), opts(1080, 1350, "jpeg"), "results/fitness")).unwrap();
    assert_eq!(out["path"], "results/fitness/day-two.jpg");
    assert_eq!((out["width"].as_u64(), out["height"].as_u64(), out["format"].as_str()), (Some(1080), Some(1350), Some("jpeg")));
    assert_eq!(size_of(&t.lib().join("results/fitness/day-two.jpg")), (1080, 1350));
    let (html, assets) = engine.pages.lock().unwrap()[0].clone();
    assert_eq!(assets, ["photo-1.jpg", "photo-2.jpg", "photo-3.jpg", "photo-4.jpg"]);
    assert!(html.contains("Keep going") && !html.contains("Start today") && !html.contains("{{"), "the variant's own text is on the page");
    let again = render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &req(Source::Variant(ids[1]), opts(1080, 1350, "jpeg"), "results/fitness")).unwrap();
    assert_eq!(again["path"], "results/fitness/day-two-2.jpg", "the suffix rule keeps the first");
    let named = render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &StillRequest { name: Some("Cover!".into()), ..req(Source::Variant(ids[0]), opts(200, 200, "png"), "") }).unwrap();
    assert_eq!(named["path"], "cover.png", "an empty folder is the library root");
}

#[test]
fn every_variant_of_a_template_renders_to_its_own_photo_or_only_the_chosen_ones() {
    if !ffmpeg_ok() { return; }
    let t = Scratch::new();
    let (s, id, ids) = rendered_env(&t);
    let engine = FakeEngine::default();
    let all = render_variants(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, id, None, opts(300, 300, "jpeg"), "out").unwrap();
    let paths: Vec<&str> = all["photos"].as_array().unwrap().iter().map(|p| p["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["out/day-one.jpg", "out/day-two.jpg", "out/day-three.jpg"]);
    assert_eq!(all["photos"][1]["variant_id"], ids[1]);
    let texts: Vec<String> = engine.pages.lock().unwrap().iter().map(|p| p.0.clone()).collect();
    assert!(texts[0].contains("Start today") && texts[2].contains("Never quit"), "each page has its variant's text");
    let some = render_variants(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, id, Some(vec![ids[2]]), opts(300, 300, "png"), "out").unwrap();
    assert_eq!(some["photos"].as_array().unwrap().len(), 1);
    assert_eq!(render_variants(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, id, Some(vec![999]), opts(300, 300, "png"), "out").unwrap_err(), "There is no such variant.");
    assert_eq!(fs::read_dir(t.lib().join("out")).unwrap().count(), 4, "a refused request wrote nothing");
}

#[test]
fn a_template_or_a_plain_page_renders_too_and_a_photo_template_needs_its_photos() {
    if !ffmpeg_ok() { return; }
    let t = Scratch::new();
    let (s, id, _) = rendered_env(&t);
    let engine = FakeEngine::default();
    let page = StillRequest { name: Some("poster".into()), ..req(Source::Html("<h1>{{text}}</h1>".into()), opts(400, 400, "webp"), "posters") };
    let out = render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &StillRequest { text: Some("Sale".into()), ..page }).unwrap();
    assert_eq!(out["path"], "posters/poster.webp");
    assert_eq!(engine.pages.lock().unwrap()[0].0, "<h1>Sale</h1>");
    let tpl = render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &req(Source::Template(id), opts(300, 300, "jpeg"), "posters")).unwrap();
    assert_eq!(tpl["path"], "posters/fitness-grid.jpg");
    assert!(!engine.pages.lock().unwrap()[1].0.contains("class=\"text\""), "no text section without text");
    // The photos are checked again at render time: a deleted one is named.
    fs::remove_file(t.lib().join("fit/3.jpg")).unwrap();
    let err = render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &req(Source::Template(id), opts(300, 300, "jpeg"), "posters")).unwrap_err();
    assert!(err.contains("fit/3.jpg") && err.contains("not found"), "{err}");
    assert_eq!(fs::read_dir(t.lib().join("posters")).unwrap().count(), 2);
    assert_eq!(render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &req(Source::Template(999), opts(300, 300, "jpeg"), "x")).unwrap_err(), "There is no such template.");
    assert!(render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &req(Source::Variant(999), opts(300, 300, "jpeg"), "x")).unwrap_err().contains("no such variant"));
    assert!(render_still(&s, &engine, &t.lib(), &t.scratch(), DEFAULT_WORKSPACE, &req(Source::Html("x".into()), opts(300, 300, "jpeg"), "../out")).is_err());
}

#[test]
fn a_template_of_another_workspace_is_missing() {
    let t = Scratch::new();
    let (s, id, ids) = rendered_env(&t);
    let other = lock(&s).create_workspace("Other", None, 1).unwrap();
    let engine = FakeEngine::default();
    assert_eq!(render_still(&s, &engine, &t.lib(), &t.scratch(), other, &req(Source::Template(id), opts(300, 300, "jpeg"), "x")).unwrap_err(), "There is no such template.");
    assert_eq!(render_still(&s, &engine, &t.lib(), &t.scratch(), other, &req(Source::Variant(ids[0]), opts(300, 300, "jpeg"), "x")).unwrap_err(), "There is no such variant.");
    assert_eq!(add_photo_variants(&s, other, id, &[("a".into(), "b".into())], 1).unwrap_err(), "There is no such template.");
    assert!(engine.pages.lock().unwrap().is_empty());
}

// ---------------------------------------------------------------- commands --

fn ctl(engine: &dyn Engine, s: &Shared, runner: &Runner, name: &str, body: Value) -> Result<Value, String> {
    command_with(engine, s, runner, name, &body.to_string()).expect("a still command")
}

#[test]
fn the_commands_validate_at_the_door_and_run_the_whole_flow_in_a_workspace_library() {
    if !ffmpeg_ok() { return; }
    let t = Scratch::new();
    let s = store();
    let fake = FakeModel::new(vec![Ok(json!({"variants": [{"title": "A", "text": "First"}, {"title": "B", "text": "Second"}]}))]);
    let runner: Runner = fake.clone();
    let ws = crate::flow::command(&s, &runner, "workspace.create", &json!({"name": "Fit", "root": t.0.join("ws")}).to_string()).unwrap().unwrap()["id"].as_i64().unwrap();
    let lib = t.0.join("ws/media");
    photos(&lib, "fitness-img", &["1.jpg", "2.jpg", "3.jpg", "4.jpg", "5.jpg", "6.jpg"]);
    let engine = FakeEngine::default();
    assert!(command_with(&engine, &s, &runner, "ping", "{}").is_none(), "not ours");
    let made = ctl(&engine, &s, &runner, "photo_template.create", json!({"workspace": ws, "name": "Grid", "folder": "fitness-img", "count": 6})).unwrap();
    let id = made["id"].as_i64().unwrap();
    assert_eq!(made["photos"].as_array().unwrap().len(), 6);
    let added = ctl(&engine, &s, &runner, "photo_variant.add", json!({"workspace": ws, "template_id": id, "title": "Hand", "text": "Mine"})).unwrap();
    assert_eq!(added["ids"].as_array().unwrap().len(), 1);
    lock(&s).set_assignment(&Assignment { role: Role::VariantWriter, provider: Provider::Claude, model: "haiku".into() }).unwrap();
    let job = ctl(&engine, &s, &runner, "photo_variants.generate", json!({"workspace": ws, "template_id": id, "count": 2, "guidance": "motivational fitness"})).unwrap()["job"].as_i64().unwrap();
    assert_eq!(wait_job(&s, job).state, "done");
    let out = ctl(&engine, &s, &runner, "still.render_variants", json!({"workspace": ws, "template_id": id, "folder": "results", "size": "1080x1350", "format": "png"})).unwrap();
    assert_eq!(out["photos"].as_array().unwrap().len(), 3);
    assert!(lib.join("results/hand.png").is_file() && lib.join("results/a.png").is_file() && lib.join("results/b.png").is_file());
    assert_eq!(size_of(&lib.join("results/a.png")), (1080, 1350));
    // Door checks: nothing is rendered or stored for a bad request.
    let before = engine.pages.lock().unwrap().len();
    for (name, body, want) in [
        ("still.render", json!({"html": "x", "size": "big", "folder": "o"}), "The size must look like 1080x1920."),
        ("still.render", json!({"html": "x", "format": "gif", "folder": "o"}), "The file type must be jpeg, png or webp."),
        ("still.render", json!({"html": "x", "width": 10, "height": 500, "folder": "o"}), "The size must be between 64 and 4096 pixels per side."),
        ("still.render", json!({"folder": "o"}), "Give one of html, template_id or variant_id."),
        ("still.render", json!({"html": "x", "template_id": 1, "folder": "o"}), "Give only one of html, template_id or variant_id."),
        ("still.render", json!({"html": "x", "bogus": 1, "folder": "o"}), "unknown field \"bogus\""),
        ("still.render", json!({"html": "x"}), "folder is required"),
        ("photo_template.create", json!({"workspace": ws, "name": "G", "count": 2}), "Give a library folder or a list of photos."),
        ("photo_variants.generate", json!({"template_id": id, "count": "two"}), "count must be an integer"),
    ] {
        let got = ctl(&engine, &s, &runner, name, body.clone()).unwrap_err();
        assert!(got.contains(want), "{name} {body}: {got}");
    }
    assert_eq!(engine.pages.lock().unwrap().len(), before);
    assert_eq!(lock(&s).list_templates(ws).unwrap().len(), 1);
    // The default workspace does not see the other one's template.
    assert_eq!(ctl(&engine, &s, &runner, "still.render", json!({"template_id": id, "folder": "o"})).unwrap_err(), "There is no such template.");
}

#[test]
fn video_commands_still_work_and_refuse_photo_templates_with_a_pointer_to_the_photo_ones() {
    let t = Scratch::new();
    photos(&t.lib(), "fit", &["1.jpg"]);
    let s = store();
    let fake = FakeModel::new(vec![]);
    let runner: Runner = fake.clone();
    let flow = |name: &str, body: Value| crate::flow::command(&s, &runner, name, &body.to_string()).expect("ours");
    let video = flow("template.create", json!({"name": "Clip", "media": ["/m/a.mp4"]})).unwrap()["id"].as_i64().unwrap();
    let got = flow("template.get", json!({"id": video})).unwrap();
    assert_eq!((got["kind"].as_str(), got["photo"].clone(), got["media"].clone()), (Some("video"), Value::Null, json!(["/m/a.mp4"])));
    let photo = create_photo_template(&s, &t.lib(), DEFAULT_WORKSPACE, &spec("Grid", "fit", 1), 1).unwrap()["id"].as_i64().unwrap();
    let got = flow("template.get", json!({"id": photo})).unwrap();
    assert_eq!((got["kind"].as_str(), got["photo"]["count"].as_u64(), got["photo"]["folder"].as_str()), (Some("photo"), Some(1), Some("fit")));
    assert_eq!(flow("template.list", json!({})).unwrap()["templates"].as_array().unwrap().len(), 2);
    assert!(flow("template.analyze", json!({"id": photo})).unwrap_err().contains("photo template"));
    assert!(flow("variants.generate", json!({"template_id": photo, "count": 2})).unwrap_err().contains("photo_variants.generate"));
    assert_eq!(lock(&s).get_template(photo).unwrap().unwrap().status, "draft", "a refused analysis changes nothing");
    let v = add_photo_variants(&s, DEFAULT_WORKSPACE, photo, &[("a".into(), "b".into())], 1).unwrap()[0];
    lock(&s).set_variant_status(v, "approved").unwrap();
    assert!(flow("variant.schedule", json!({"id": v, "account_id": 1, "at": crate::scheduler::unix_now() + 7200, "local_hour": 18})).unwrap_err().contains("photo variant is an image"));
    assert_eq!(lock(&s).get_variant(v).unwrap().unwrap().status, "approved", "the variant is not left reserved");
    assert_eq!(fake.prompts.lock().unwrap().len(), 0);
}
