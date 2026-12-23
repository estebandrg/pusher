//! Still renders and photo templates (daemon side).
//!
//! Any HTML page can be rendered as a still image: the page goes into a small
//! project, the pinned HyperFrames CLI takes a screenshot (`snapshot`), and
//! ffmpeg scales and encodes it to the requested size and file type. A photo
//! template is an HTML page with photo slots filled from library photos; its
//! variants carry their own text. Results are saved into the media library
//! with the library's suffix rule. Options and naming live in
//! `pusher_core::still`; this module runs the processes and touches the files.

use crate::flow::{self, Runner, Shared, lock};
use crate::store::{Owned, Template, Variant};
use pusher_core::models::{ModelRunner, Role};
use pusher_core::still::{self, GridStyle, StillOptions};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_NAME: usize = 120;
const MAX_NOTES: usize = 4_000;
const MAX_VARIANTS: u64 = 10;
const MAX_GUIDANCE: usize = 500;
const PHOTO_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

// ------------------------------------------------------------------ engine --

/// Takes a screenshot of a page. The real one is HyperFrames; tests use fakes.
pub(crate) trait Engine {
    /// Capture the page of `project` (`index.html` + `assets/`) as a PNG inside `out_dir`.
    fn capture(&self, project: &Path, out_dir: &Path) -> Result<PathBuf, String>;
}

/// The pinned HyperFrames CLI: `snapshot <project> --at 0 --no-end --keep -o <dir>`.
pub(crate) struct HyperFramesEngine {
    pub cli: PathBuf,
    pub timeout: Duration,
}

impl HyperFramesEngine {
    pub fn new(cli: impl Into<PathBuf>) -> Self {
        let cli = cli.into();
        let cli = std::path::absolute(&cli).unwrap_or(cli);
        Self { cli, timeout: Duration::from_secs(150) }
    }
}

fn find_png(dir: &Path) -> Option<PathBuf> {
    let exact = dir.join("at-0s.png");
    if exact.is_file() {
        return Some(exact);
    }
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) && !p.file_name().is_some_and(|n| n.to_string_lossy().contains("sheet")))
        .collect();
    found.sort();
    found.into_iter().next()
}

impl Engine for HyperFramesEngine {
    fn capture(&self, project: &Path, out_dir: &Path) -> Result<PathBuf, String> {
        self.capture_times(project, out_dir, "0")?;
        find_png(out_dir).ok_or_else(|| "HyperFrames wrote no image.".to_owned())
    }
}

impl HyperFramesEngine {
    pub(crate) fn capture_times(&self, project:&Path, out_dir:&Path, times:&str) -> Result<(),String> {
        fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
        let log = fs::File::create(out_dir.join("snapshot.log")).map_err(|e| e.to_string())?;
        use std::os::unix::process::CommandExt;
        crate::stop::check()?;
        let mut child = Command::new(&self.cli).process_group(0)
            .arg("snapshot")
            .arg(project)
            .args(["--at", times, "--no-end", "--keep", "-o"])
            .arg(out_dir)
            .current_dir(project)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .spawn()
            .map_err(|e| format!("The HyperFrames CLI could not start ({e})."))?;
        let started = Instant::now();
        let status = loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(s) => break s,
                None if crate::stop::stopped() || started.elapsed() > self.timeout => {
                    crate::runner::kill_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("The still timed out and was stopped.".into());
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        if !status.success() {
            let err = fs::read_to_string(out_dir.join("snapshot.log")).unwrap_or_default();
            let tail: String = err.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
            return Err(format!("HyperFrames snapshot failed: {}", if tail.is_empty() { status.to_string() } else { tail }));
        }
        Ok(())
    }
}

/// Finds the CLI only when a render is asked for.
struct LazyEngine;

/// Tests that drive `flow::command` put a fake page-capturer here (holding `tiktok::SERIAL`).
#[cfg(test)]
pub(crate) static TEST_ENGINE: Mutex<Option<std::sync::Arc<dyn Engine + Send + Sync>>> = Mutex::new(None);

impl Engine for LazyEngine {
    fn capture(&self, project: &Path, out_dir: &Path) -> Result<PathBuf, String> {
        #[cfg(test)]
        if let Some(fake) = TEST_ENGINE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return fake.capture(project, out_dir);
        }
        HyperFramesEngine::new(flow::hyperframes_cli()?).capture(project, out_dir)
    }
}

// ------------------------------------------------------------ render a page --

/// One Chrome at a time.
static RENDER: Mutex<()> = Mutex::new(());

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_ffmpeg(png: &Path, out: &Path, o: StillOptions) -> Result<(), String> {
    let filter = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}", w = o.width, h = o.height);
    let result = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(png)
        .args(["-vf", &filter, "-frames:v", "1"])
        .args(o.format.ffmpeg_args())
        .arg(out)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ffmpeg is required to save a still and could not start ({e})."))?;
    if !result.status.success() || !out.is_file() {
        let err = String::from_utf8_lossy(&result.stderr);
        let tail: String = err.lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
        return Err(format!("ffmpeg could not make the image: {tail}"));
    }
    Ok(())
}

/// Take the free file name atomically, so two renders never share one.
fn reserve(dir: &Path, stem: &str, format: pusher_core::still::StillFormat) -> Result<PathBuf, String> {
    loop {
        let path = still::output_path(dir, stem, format);
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not save {}: {e}", path.display())),
        }
    }
}

/// Render `html` (placeholders filled from `photos` and `text`) to `out_dir/<stem>.<ext>`.
/// `scratch_root` holds the working files, which are always removed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_html(engine: &dyn Engine, scratch_root: &Path, html: &str, photos: &[PathBuf], text: Option<&str>, o: StillOptions, out_dir: &Path, stem: &str) -> Result<PathBuf, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = scratch_root.join(format!("still-{}-{n}", std::process::id()));
    let _clean = Cleanup(work.clone());
    let project = work.join("project");
    fs::create_dir_all(project.join("assets")).map_err(|e| format!("Could not prepare the render: {e}"))?;
    let mut names = Vec::new();
    for (i, src) in photos.iter().enumerate() {
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg").to_ascii_lowercase();
        let name = format!("photo-{}.{ext}", i + 1);
        fs::copy(src, project.join("assets").join(&name)).map_err(|e| format!("Could not read {}: {e}", src.display()))?;
        names.push(format!("assets/{name}"));
    }
    fs::write(project.join("index.html"), still::fill(html, &names, text, o.width, o.height)).map_err(|e| e.to_string())?;
    let _one = RENDER.lock().unwrap_or_else(|e| e.into_inner());
    let snap = work.join("snapshot");
    fs::create_dir_all(&snap).map_err(|e| format!("Could not prepare the render: {e}"))?;
    let png = engine.capture(&project, &snap)?;
    let result = work.join(format!("result.{}", o.format.ext()));
    run_ffmpeg(&png, &result, o)?;
    fs::create_dir_all(out_dir).map_err(|e| format!("Could not create the folder: {e}"))?;
    let target = reserve(out_dir, stem, o.format)?;
    if let Err(e) = fs::copy(&result, &target) {
        let _ = fs::remove_file(&target);
        return Err(format!("Could not save the image: {e}"));
    }
    Ok(target)
}

// ----------------------------------------------------------- library paths --

pub(crate) fn parts(rel: &str) -> Result<Vec<&str>, String> {
    let bad = |p: &str| p == ".." || p.starts_with('.') || p.chars().any(|c| c.is_control() || c == '\\') || p.chars().count() > 100;
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    if rel.starts_with('/') || parts.iter().any(|p| bad(p)) {
        return Err(format!("“{rel}” must be a name inside the media library (no dots, no leading slash)."));
    }
    Ok(parts)
}

/// `rel` as a real folder inside `library`, never through a link. `create` makes missing folders.
pub(crate) fn library_folder(library: &Path, rel: &str, create: bool) -> Result<PathBuf, String> {
    let mut at = library.to_path_buf();
    if !at.is_dir() {
        return Err("The media library does not exist.".into());
    }
    for part in parts(rel)? {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(format!("“{part}” is not a plain folder in the library.")),
            Ok(_) => {}
            Err(_) if create => fs::create_dir(&at).map_err(|e| format!("Could not create the folder “{part}”: {e}"))?,
            Err(_) => return Err(format!("“{rel}” was not found in the media library.")),
        }
    }
    Ok(at)
}

fn is_photo_name(name: &str) -> bool {
    Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| PHOTO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A library-relative png, jpeg or webp file as a real path (not a link).
pub(crate) fn library_photo(library: &Path, rel: &str) -> Result<PathBuf, String> {
    let ps = parts(rel)?;
    let (name, dirs) = ps.split_last().ok_or_else(|| format!("“{rel}” is not a photo."))?;
    if !is_photo_name(name) {
        return Err(format!("“{rel}” is not a photo (png, jpeg or webp)."));
    }
    let dir = library_folder(library, &dirs.join("/"), false).map_err(|e| if e.contains("was not found") { format!("“{rel}” was not found in the media library.") } else { e })?;
    let path = dir.join(name);
    match fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_file() => Ok(path),
        Ok(_) => Err(format!("“{rel}” is not a plain file of the library.")),
        Err(_) => Err(format!("“{rel}” was not found in the media library.")),
    }
}

fn relative(library: &Path, path: &Path) -> String {
    path.strip_prefix(library).map(|r| r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")).unwrap_or_default()
}

/// The first `count` photos of a library folder (by name), or exactly the given list.
pub(crate) fn pick_photos(library: &Path, folder: Option<&str>, list: Option<&[String]>, count: usize) -> Result<Vec<String>, String> {
    if let Some(list) = list {
        if list.len() != count {
            return Err(format!("The list has {} photos; the template needs {count}.", list.len()));
        }
        return list.iter().map(|rel| library_photo(library, rel).map(|p| relative(library, &p))).collect();
    }
    let folder = folder.ok_or("Give a library folder or a list of photos.")?;
    let dir = library_folder(library, folder, false)?;
    let mut names: Vec<String> = fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && is_photo_name(n))
        .collect();
    names.sort();
    if names.len() < count {
        return Err(format!("“{folder}” has {} photos; the template needs {count}.", names.len()));
    }
    let base = relative(library, &dir);
    Ok(names.into_iter().take(count).map(|n| if base.is_empty() { n } else { format!("{base}/{n}") }).collect())
}

// --------------------------------------------------------- photo templates --

pub(crate) struct PhotoTemplateSpec {
    pub name: String,
    pub notes: String,
    /// Library folder the photos come from (the first `count`, by name).
    pub folder: Option<String>,
    /// Or exactly these library photos, in order.
    pub photos: Option<Vec<String>>,
    pub count: usize,
    /// A page with `{{photo1}}`…`{{photoN}}` slots; a grid is made when absent.
    pub html: Option<String>,
    pub style: GridStyle,
    /// The canvas the grid is laid out for.
    pub width: u32,
    pub height: u32,
}

fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("The name must be 1-{MAX_NAME} characters on one line."));
    }
    Ok(())
}

/// Store a photo template of the workspace. Returns `{id, photos, count}`.
pub(crate) fn create_photo_template(store: &Shared, library: &Path, ws: i64, spec: &PhotoTemplateSpec, now: i64) -> Result<Value, String> {
    let name = spec.name.trim();
    check_name(name)?;
    if spec.notes.chars().count() > MAX_NOTES {
        return Err(format!("The notes must be at most {MAX_NOTES} characters."));
    }
    if !(1..=still::MAX_SLOTS).contains(&spec.count) {
        return Err(format!("A photo template holds 1-{} photos.", still::MAX_SLOTS));
    }
    StillOptions::resolve(Some((spec.width as u64, spec.height as u64)), None)?;
    let html = match &spec.html {
        Some(h) => {
            still::check_slots(h, spec.count)?;
            h.clone()
        }
        None => still::grid_html(spec.count, spec.width, spec.height, &spec.style)?,
    };
    let photos = pick_photos(library, spec.folder.as_deref(), spec.photos.as_deref(), spec.count)?;
    let folder = spec.folder.as_deref().map(|f| parts(f).map(|p| p.join("/"))).transpose()?;
    let layout = json!({"html": html, "count": spec.count, "folder": folder, "width": spec.width, "height": spec.height});
    let id = lock(store).create_photo_template(ws, name, spec.notes.trim(), &photos, &layout, now).map_err(|e| e.to_string())?;
    Ok(json!({"id": id, "photos": photos, "count": spec.count}))
}

fn photo_template(store: &Shared, ws: i64, id: i64) -> Result<Template, String> {
    flow::mine(store, ws, Owned::Template, id, "There is no such template.")?;
    let t = lock(store).get_template(id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
    if t.kind != "photo" {
        return Err("This is not a photo template.".into());
    }
    Ok(t)
}

/// Add variants (title + text) to a photo template. Returns their ids.
pub(crate) fn add_photo_variants(store: &Shared, ws: i64, template_id: i64, items: &[(String, String)], now: i64) -> Result<Vec<i64>, String> {
    photo_template(store, ws, template_id)?;
    if items.is_empty() {
        return Err("Give at least one variant.".into());
    }
    if items.len() as u64 > MAX_VARIANTS {
        return Err(format!("Add at most {MAX_VARIANTS} variants at a time."));
    }
    let mut rows = Vec::new();
    for (title, text) in items {
        let text = still::clean_text(text).ok_or("A photo variant needs text.")?;
        let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME).collect();
        let title = if title.is_empty() { "Untitled".to_owned() } else { title };
        rows.push((title.clone(), json!({"kind": "photo", "title": title, "text": text})));
    }
    lock(store).add_variants_from_job(template_id, &rows, now, None).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ writer --

pub(crate) fn photo_variants_schema() -> Value {
    json!({
        "type": "object", "required": ["variants"],
        "properties": {"variants": {"type": "array", "minItems": 1, "maxItems": MAX_VARIANTS, "items": {
            "type": "object", "required": ["title", "text"],
            "properties": {"title": {"type": "string", "minLength": 1, "maxLength": MAX_NAME}, "text": {"type": "string", "minLength": 1, "maxLength": still::MAX_TEXT_CHARS}}
        }}}
    })
}

pub(crate) fn photo_variants_prompt(t: &Template, count: u64, guidance: Option<&str>) -> String {
    let slots = t.layout.as_ref().and_then(|l| l["count"].as_u64()).unwrap_or(t.media.len() as u64);
    format!(
        "You write the text for variants of a still photo post (a picture made of {slots} photo(s)) for a social marketing tool.\n\n\
         Template: {name}\nOwner's notes:\n{notes}\nWhat the text should be like:\n{guidance}\n\n\
         Write exactly {count} variants. Each has a short title (a label for the owner) and the text printed on the image: \
         one or two short lines, at most {max} characters, different from the other variants. Plain text only.",
        name = t.name,
        notes = if t.notes.trim().is_empty() { "(none)" } else { t.notes.trim() },
        guidance = guidance.map(str::trim).filter(|g| !g.is_empty()).unwrap_or("(the owner gave no direction; fit the template's name and notes)"),
        max = still::MAX_TEXT_CHARS,
    )
}

pub(crate) fn run_photo_variants(store: &std::sync::Mutex<crate::store::Store>, runner: &dyn ModelRunner, template_id: i64, count: u64, guidance: Option<&str>, job: i64, now: impl Fn() -> i64) {
    let outcome = (|| -> Result<(), String> {
        let t = lock(store).get_template(template_id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
        let a = flow::assignment_for(store, Role::VariantWriter)?;
        let value = flow::run_recorded(store, runner, &a, a.role.as_str(), &photo_variants_prompt(&t, count, guidance), &photo_variants_schema(), "template", Some(template_id), now()).map_err(|e| e.to_string())?;
        let rows: Vec<(String, Value)> = value["variants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                let text = still::clean_text(v["text"].as_str()?)?;
                let title: String = v["title"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME).collect();
                let title = if title.is_empty() { "Untitled".to_owned() } else { title };
                Some((title.clone(), json!({"kind": "photo", "title": title, "text": text})))
            })
            .take(count as usize)
            .collect();
        if rows.is_empty() {
            return Err("The model wrote no usable text.".into());
        }
        lock(store).add_variants_from_job(template_id, &rows, now(), Some(job)).map_err(|e| e.to_string())?;
        Ok(())
    })();
    let s = lock(store);
    let _ = match outcome {
        Ok(()) => s.set_ai_job(job, "done", None, now()),
        Err(why) => s.set_ai_job(job, "failed", Some(&why), now()),
    };
}

/// Start the job that writes `count` variant texts for a photo template (the Variant writer role,
/// like `variants.generate`). Returns the job id; refused, with nothing created, when the count is
/// outside 1-10, the template is not a photo template, or no model is assigned.
pub(crate) fn start_photo_variants(store: &Shared, runner: &Runner, ws: i64, template_id: i64, count: u64, guidance: Option<&str>, now: i64) -> Result<i64, String> {
    if !(1..=MAX_VARIANTS).contains(&count) {
        return Err(format!("Ask for 1-{MAX_VARIANTS} variants."));
    }
    let guidance = guidance.map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned);
    if guidance.as_ref().is_some_and(|g| g.chars().count() > MAX_GUIDANCE) {
        return Err(format!("The direction must be at most {MAX_GUIDANCE} characters."));
    }
    let t = photo_template(store, ws, template_id)?;
    let a = flow::assignment_for(store, Role::VariantWriter)?;
    let job = {
        let s = lock(store);
        let job = s.create_ai_job(ws, "generate_photo_variants", Some(template_id), now).map_err(|e| e.to_string())?;
        let _ = s.describe_ai_job(job, a.role.as_str(), a.provider.as_str(), &a.model, &format!("Writing {count} photo variant(s) of “{}”", t.name));
        s.set_ai_job(job, "running", None, now).map_err(|e| e.to_string())?;
        job
    };
    let (store, runner) = (store.clone(), runner.clone());
    std::thread::spawn(move || run_photo_variants(&store, runner.as_ref(), template_id, count, guidance.as_deref(), job, crate::scheduler::unix_now));
    Ok(job)
}

// ------------------------------------------------------------------ render --

pub(crate) enum Source {
    /// A page given as text; placeholders are filled from `photos` and `text`.
    Html(String),
    /// A photo template (its photos, no text unless the request has some).
    Template(i64),
    /// A variant of a photo template: its text, and its own photos if it names some.
    Variant(i64),
}

pub(crate) struct StillRequest {
    pub source: Source,
    /// Overrides the variant's text (or gives a page its `{{text}}`).
    pub text: Option<String>,
    /// Library-relative photos for the slots (a page, or to override the template's).
    pub photos: Option<Vec<String>>,
    pub opts: StillOptions,
    /// Library folder the result goes to (`""` is the library itself); created if missing.
    pub folder: String,
    /// File name (without extension); defaults to the variant's title or the template's name.
    pub name: Option<String>,
}

struct Job {
    html: String,
    photos: Vec<PathBuf>,
    text: Option<String>,
    stem: String,
}

fn string_list(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

fn variant_of(store: &Shared, ws: i64, id: i64) -> Result<(Variant, Template), String> {
    flow::mine(store, ws, Owned::Variant, id, "There is no such variant.")?;
    let st = lock(store);
    let v = st.get_variant(id).map_err(|e| e.to_string())?.ok_or("There is no such variant.")?;
    let t = st.get_template(v.template_id).map_err(|e| e.to_string())?.ok_or("There is no such template.")?;
    if t.kind != "photo" {
        return Err("This is not a photo template.".into());
    }
    Ok((v, t))
}

fn layout_html(t: &Template) -> Result<String, String> {
    t.layout.as_ref().and_then(|l| l["html"].as_str()).map(str::to_owned).ok_or_else(|| "The template has no layout.".to_owned())
}

fn photo_paths(library: &Path, rels: &[String]) -> Result<Vec<PathBuf>, String> {
    rels.iter().map(|r| library_photo(library, r)).collect()
}

fn prepare(store: &Shared, library: &Path, ws: i64, req: &StillRequest) -> Result<Job, String> {
    let text = req.text.as_deref().and_then(still::clean_text);
    let stem_of = |fallback: &str| still::file_stem(req.name.as_deref().unwrap_or(fallback), "still");
    match &req.source {
        Source::Html(h) => Ok(Job { html: h.clone(), photos: photo_paths(library, req.photos.as_deref().unwrap_or(&[]))?, text, stem: stem_of("") }),
        Source::Template(id) => {
            let t = photo_template(store, ws, *id)?;
            let rels = req.photos.clone().unwrap_or_else(|| t.media.clone());
            Ok(Job { html: layout_html(&t)?, photos: photo_paths(library, &rels)?, text, stem: stem_of(&t.name) })
        }
        Source::Variant(id) => {
            let (v, t) = variant_of(store, ws, *id)?;
            let rels = req.photos.clone().or_else(|| string_list(&v.brief["photos"])).unwrap_or_else(|| t.media.clone());
            let text = text.or_else(|| v.brief["text"].as_str().and_then(still::clean_text));
            Ok(Job { html: layout_html(&t)?, photos: photo_paths(library, &rels)?, text, stem: stem_of(&v.title) })
        }
    }
}

fn describe(library: &Path, out: &Path, o: StillOptions) -> Value {
    json!({"path": relative(library, out), "width": o.width, "height": o.height, "format": o.format.as_str()})
}

/// Render one still into the library. Returns `{path, width, height, format}` (`path` is library-relative).
pub(crate) fn render_still(store: &Shared, engine: &dyn Engine, library: &Path, scratch: &Path, ws: i64, req: &StillRequest) -> Result<Value, String> {
    let job = prepare(store, library, ws, req)?;
    let dir = library_folder(library, &req.folder, true)?;
    let out = render_html(engine, scratch, &job.html, &job.photos, job.text.as_deref(), req.opts, &dir, &job.stem)?;
    Ok(describe(library, &out, req.opts))
}

/// Render the variants of a photo template (all not discarded, or only `ids`), each to its own photo.
/// Returns `{photos: [{variant_id, path, width, height, format}]}`. Everything is checked before the
/// first render, so a refused request writes nothing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_variants(store: &Shared, engine: &dyn Engine, library: &Path, scratch: &Path, ws: i64, template_id: i64, ids: Option<Vec<i64>>, o: StillOptions, folder: &str) -> Result<Value, String> {
    photo_template(store, ws, template_id)?;
    let ids = match ids {
        Some(ids) => {
            for id in &ids {
                if variant_of(store, ws, *id).map(|(v, _)| v.template_id != template_id).unwrap_or(true) {
                    return Err("There is no such variant.".into());
                }
            }
            ids
        }
        None => lock(store).list_variants(ws, Some(template_id)).map_err(|e| e.to_string())?.into_iter().filter(|v| v.status != "discarded").map(|v| v.id).collect(),
    };
    if ids.is_empty() {
        return Err("This template has no variants to render.".into());
    }
    let reqs: Vec<StillRequest> = ids.iter().map(|id| StillRequest { source: Source::Variant(*id), text: None, photos: None, opts: o, folder: folder.to_owned(), name: None }).collect();
    let jobs: Vec<Job> = reqs.iter().map(|r| prepare(store, library, ws, r)).collect::<Result<_, _>>()?;
    let dir = library_folder(library, folder, true)?;
    let mut photos = Vec::new();
    for (id, job) in ids.iter().zip(&jobs) {
        let out = render_html(engine, scratch, &job.html, &job.photos, job.text.as_deref(), o, &dir, &job.stem)
            .map_err(|e| format!("Variant {id}: {e}{}", if photos.is_empty() { String::new() } else { format!(" ({} photo(s) were already saved)", photos.len()) }))?;
        let mut d = describe(library, &out, o);
        d["variant_id"] = json!(id);
        photos.push(d);
    }
    Ok(json!({"photos": photos}))
}

// -------------------------------------------------------- page references --

/// The page as a browser would read its text: HTML character references (decimal, hex and the named
/// ones that stand for ASCII) and CSS escapes (`\66 `, `\000066`, `\:`) decoded. Done twice so a
/// reference hidden behind another one is found too.
fn normalize(html: &str) -> String {
    let mut s = html.to_owned();
    for _ in 0..2 {
        s = css_unescape(&decode_entities(&s));
    }
    s
}

fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "colon" => ':', "sol" => '/', "bsol" => '\\', "Tab" => '\t', "NewLine" => '\n', "period" => '.', "comma" => ',', "semi" => ';',
        "lpar" => '(', "rpar" => ')', "quot" | "QUOT" => '"', "amp" | "AMP" => '&', "lt" | "LT" => '<', "gt" | "GT" => '>', "apos" => '\'',
        "lowbar" | "UnderBar" => '_', "hyphen" | "dash" => '-', "excl" => '!', "num" => '#', "dollar" => '$', "percnt" => '%', "ast" | "midast" => '*',
        "plus" => '+', "equals" => '=', "quest" => '?', "commat" => '@', "lsqb" | "lbrack" => '[', "rsqb" | "rbrack" => ']', "Hat" => '^',
        "grave" | "DiacriticalGrave" => '`', "lcub" | "lbrace" => '{', "rcub" | "rbrace" => '}', "vert" | "verbar" | "VerticalLine" => '|',
        "nbsp" | "NonBreakingSpace" => ' ',
        _ => return None,
    })
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let (decoded, used) = if let Some(num) = tail.strip_prefix('#') {
            let hex = num.starts_with(['x', 'X']);
            let digits = if hex { &num[1..] } else { num };
            let n = digits.find(|c: char| !c.is_digit(if hex { 16 } else { 10 })).unwrap_or(digits.len());
            let value = u32::from_str_radix(&digits[..n.min(8)], if hex { 16 } else { 10 }).ok().and_then(char::from_u32);
            let semi = usize::from(digits[n..].starts_with(';'));
            (value.filter(|_| n > 0), 1 + usize::from(hex) + n + semi)
        } else {
            let n = tail.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tail.len());
            if tail[n..].starts_with(';') { (named_entity(&tail[..n]), n + 1) } else { (None, 0) }
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[used..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn css_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
            hex.extend(chars.next());
        }
        if hex.is_empty() {
            match chars.next() {
                Some('\n') | None => {}
                Some(other) => out.push(other),
            }
        } else {
            if chars.peek().is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}')) {
                chars.next();
            }
            out.push(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
        }
    }
    out
}

/// What a page may read from this computer: its own library photos, and nothing else. The owner's
/// files are reached through the `{{photoN}}` placeholders; a model's page cannot name `file:` URLs,
/// absolute paths outside the library, or climb out of its folder with `..`.
pub(crate) fn check_page_references(html: &str, library: &Path) -> Result<(), String> {
    let refuse = |what: &str| Err(format!("The page reads {what}, which is not in the media library. Use library photos through the {{{{photo1}}}} placeholders, or https addresses."));
    if html.to_ascii_lowercase().contains("file&") {
        return refuse("a local file (file:)");
    }
    // What a browser would read: character references and CSS escapes decoded.
    let decoded = normalize(html);
    // Browsers drop tabs, newlines and other control characters inside a URL, so `fi<TAB>le:` is `file:`.
    let squeezed: String = decoded.chars().filter(|c| !c.is_ascii_control() && !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    if squeezed.contains("file:") {
        return refuse("a local file (file:)");
    }
    // For the address checks, control characters become spaces so that attribute boundaries survive.
    let html: &str = &decoded.chars().map(|c| if c.is_ascii_control() { ' ' } else { c }).collect::<String>();
    let lower = html.to_ascii_lowercase();
    let lib = fs::canonicalize(library).unwrap_or_else(|_| library.to_path_buf());
    let mut found: Vec<&str> = Vec::new();
    // url( … ) and @import
    let mut from = 0;
    while let Some(at) = lower[from..].find("url(") {
        let start = from + at + 4;
        let end = lower[start..].find(')').map_or(lower.len(), |e| start + e);
        found.push(&html[start..end]);
        from = end.max(start);
    }
    // attributes that name a file or an address
    for attr in ["src", "href", "srcset", "poster", "data", "action", "formaction", "background", "xlink:href"] {
        let mut from = 0;
        while let Some(at) = lower[from..].find(attr) {
            let (start, mut i) = (from + at, from + at + attr.len());
            from = i;
            if lower[..start].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let rest = lower[i..].trim_start();
            if !rest.starts_with('=') {
                continue;
            }
            i = lower.len() - rest.len() + 1;
            let tail = lower[i..].trim_start();
            i = lower.len() - tail.len();
            let value = match tail.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let end = tail[1..].find(q).map_or(lower.len(), |e| i + 1 + e);
                    &html[i + 1..end]
                }
                Some(_) => {
                    let end = tail.find(|c: char| c.is_whitespace() || c == '>').map_or(lower.len(), |e| i + e);
                    &html[i..end]
                }
                None => "",
            };
            found.push(value);
        }
    }
    for raw in found {
        for token in raw.split(|c: char| c == ',' || c.is_whitespace()).map(|t| t.trim_matches(|c| c == '"' || c == '\'' || c == ';')).filter(|t| !t.is_empty()) {
            let web = token.starts_with("https://") || token.starts_with("http://") || token.starts_with("data:") || token.starts_with("//") || token.starts_with('#');
            if token.starts_with('\\') || (!web && token.contains("..")) {
                return refuse(&format!("{token:?}"));
            }
            if token.starts_with('/') && !token.starts_with("//") {
                let inside = !token.contains('%') && !token.contains("..") && fs::canonicalize(token).is_ok_and(|p| p.starts_with(&lib));
                if !inside {
                    return refuse(&format!("{token:?}"));
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- commands --

/// The media library of a workspace, and where its render scratch files go.
pub(crate) fn workspace_dirs(store: &Shared, ws: i64) -> Result<(PathBuf, PathBuf), String> {
    let w = lock(store).get_workspace(ws).map_err(|e| e.to_string())?.ok_or("There is no such workspace.")?;
    let root = flow::workspace_root(&w)?;
    let scratch = root.join("renders").join("stills");
    fs::create_dir_all(root.join("media")).map_err(|e| format!("Could not prepare {}: {e}", root.join("media").display()))?;
    fs::create_dir_all(&scratch).map_err(|e| format!("Could not prepare {}: {e}", scratch.display()))?;
    Ok((root.join("media"), scratch))
}

fn get_u64(o: &Map<String, Value>, k: &str) -> Result<Option<u64>, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| format!("{k} must be an integer")),
    }
}

fn get_u32(o: &Map<String, Value>, k: &str) -> Result<Option<u32>, String> {
    match get_u64(o, k)? {
        None => Ok(None),
        Some(n) => u32::try_from(n).map(Some).map_err(|_| format!("{k} is too large (at most {}).", u32::MAX)),
    }
}

fn get_str<'a>(o: &'a Map<String, Value>, k: &str) -> Result<Option<&'a str>, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or_else(|| format!("{k} must be a string")),
    }
}

fn need_str<'a>(o: &'a Map<String, Value>, k: &str) -> Result<&'a str, String> {
    get_str(o, k)?.ok_or_else(|| format!("{k} is required"))
}

fn need_id(o: &Map<String, Value>, k: &str) -> Result<i64, String> {
    o.get(k).and_then(Value::as_i64).ok_or_else(|| format!("{k} must be an integer"))
}

fn get_list(o: &Map<String, Value>, k: &str) -> Result<Option<Vec<String>>, String> {
    match o.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a.iter().map(|v| v.as_str().map(str::to_owned).ok_or_else(|| format!("{k} must be a list of text"))).collect::<Result<_, _>>().map(Some),
        Some(_) => Err(format!("{k} must be a list")),
    }
}

/// `size` ("1080x1920") or `width` + `height`, and `format`; defaults 1080x1920 JPEG.
fn options(o: &Map<String, Value>) -> Result<StillOptions, String> {
    let size = match (get_str(o, "size")?, get_u64(o, "width")?, get_u64(o, "height")?) {
        (Some(s), None, None) => {
            let (w, h) = still::parse_size(s)?;
            Some((w as u64, h as u64))
        }
        (None, Some(w), Some(h)) => Some((w, h)),
        (None, None, None) => None,
        (None, _, _) => return Err("Give width and height together, or a size like 1080x1920.".into()),
        _ => return Err("Give either size or width and height.".into()),
    };
    StillOptions::resolve(size, get_str(o, "format")?)
}

const RENDER_FIELDS: [&str; 10] = ["html", "template_id", "variant_id", "text", "photos", "size", "width", "height", "format", "folder"];

fn parse_render(o: &Map<String, Value>) -> Result<StillRequest, String> {
    flow::only(o, &[&RENDER_FIELDS[..], &["name"]].concat())?;
    let opts = options(o)?;
    let given = ["html", "template_id", "variant_id"].iter().filter(|k| o.get(**k).is_some_and(|v| !v.is_null())).count();
    if given == 0 {
        return Err("Give one of html, template_id or variant_id.".into());
    }
    if given > 1 {
        return Err("Give only one of html, template_id or variant_id.".into());
    }
    let source = if let Some(h) = get_str(o, "html")? {
        Source::Html(h.to_owned())
    } else if o.get("template_id").is_some_and(|v| !v.is_null()) {
        Source::Template(need_id(o, "template_id")?)
    } else {
        Source::Variant(need_id(o, "variant_id")?)
    };
    Ok(StillRequest { source, text: get_str(o, "text")?.map(str::to_owned), photos: get_list(o, "photos")?, opts, folder: need_str(o, "folder")?.to_owned(), name: get_str(o, "name")?.map(str::to_owned) })
}

fn parse_template(o: &Map<String, Value>) -> Result<PhotoTemplateSpec, String> {
    flow::only(o, &["name", "notes", "folder", "photos", "count", "html", "gap", "background", "text_position", "width", "height"])?;
    let style = GridStyle {
        gap: get_u32(o, "gap")?.unwrap_or(GridStyle::default().gap),
        background: get_str(o, "background")?.map(str::to_owned).unwrap_or_else(|| GridStyle::default().background),
        text: get_str(o, "text_position")?.map(str::to_owned).unwrap_or_else(|| GridStyle::default().text),
    };
    let photos = get_list(o, "photos")?;
    let count = match get_u64(o, "count")? {
        Some(c) => c as usize,
        None => photos.as_ref().map(Vec::len).ok_or("count must be an integer")?,
    };
    Ok(PhotoTemplateSpec {
        name: need_str(o, "name")?.to_owned(),
        notes: get_str(o, "notes")?.unwrap_or("").to_owned(),
        folder: get_str(o, "folder")?.map(str::to_owned),
        photos,
        count,
        html: get_str(o, "html")?.map(str::to_owned),
        style,
        width: get_u32(o, "width")?.unwrap_or(still::DEFAULT_WIDTH),
        height: get_u32(o, "height")?.unwrap_or(still::DEFAULT_HEIGHT),
    })
}

/// The commands of this module.
pub(crate) const OURS: [&str; 5] = ["still.render", "still.render_variants", "photo_template.create", "photo_variant.add", "photo_variants.generate"];

/// The daemon commands of this module; `None` when `name` is not one of them.
pub fn command(store: &Shared, runner: &Runner, name: &str, body: &str) -> Option<Result<Value, String>> {
    command_with(&LazyEngine, store, runner, name, body)
}

pub(crate) fn command_with(engine: &dyn Engine, store: &Shared, runner: &Runner, name: &str, body: &str) -> Option<Result<Value, String>> {
    if !OURS.contains(&name) {
        return None;
    }
    Some((|| {
        let value: Value = if body.trim().is_empty() { json!({}) } else { serde_json::from_str(body).map_err(|e| format!("invalid JSON: {e}"))? };
        let mut map = value.as_object().ok_or("expected a JSON object")?.clone();
        let ws = flow::take_workspace(store, &mut map)?.unwrap_or(crate::store::DEFAULT_WORKSPACE);
        let o = &map;
        let now = crate::scheduler::unix_now();
        match name {
            "still.render" => {
                let req = parse_render(o)?;
                // Ownership before any path work: another workspace's row is simply missing.
                match req.source {
                    Source::Template(id) => {
                        photo_template(store, ws, id)?;
                    }
                    Source::Variant(id) => {
                        variant_of(store, ws, id)?;
                    }
                    Source::Html(_) => {}
                }
                let (library, scratch) = workspace_dirs(store, ws)?;
                if let Source::Html(h) = &req.source {
                    check_page_references(h, &library)?;
                }
                render_still(store, engine, &library, &scratch, ws, &req)
            }
            "still.render_variants" => {
                flow::only(o, &["template_id", "variant_ids", "size", "width", "height", "format", "folder"])?;
                let opts = options(o)?;
                let template_id = need_id(o, "template_id")?;
                let ids = match o.get("variant_ids") {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(a)) => Some(a.iter().map(|v| v.as_i64().ok_or("variant_ids must be a list of integers")).collect::<Result<Vec<_>, _>>()?),
                    Some(_) => return Err("variant_ids must be a list of integers".into()),
                };
                let folder = need_str(o, "folder")?;
                photo_template(store, ws, template_id)?;
                let (library, scratch) = workspace_dirs(store, ws)?;
                render_variants(store, engine, &library, &scratch, ws, template_id, ids, opts, folder)
            }
            "photo_template.create" => {
                let spec = parse_template(o)?;
                let (library, _) = workspace_dirs(store, ws)?;
                if let Some(h) = &spec.html {
                    check_page_references(h, &library)?;
                }
                create_photo_template(store, &library, ws, &spec, now)
            }
            "photo_variant.add" => {
                flow::only(o, &["template_id", "title", "text", "variants"])?;
                let template_id = need_id(o, "template_id")?;
                let items: Vec<(String, String)> = match o.get("variants") {
                    Some(Value::Array(a)) => a
                        .iter()
                        .map(|v| {
                            let item = v.as_object().ok_or("each variant needs text")?;
                            Ok((get_str(item, "title")?.unwrap_or("").to_owned(), item.get("text").and_then(Value::as_str).ok_or("each variant needs text")?.to_owned()))
                        })
                        .collect::<Result<_, String>>()?,
                    Some(_) => return Err("variants must be a list".into()),
                    None => vec![(get_str(o, "title")?.unwrap_or("").to_owned(), need_str(o, "text")?.to_owned())],
                };
                Ok(json!({"ids": add_photo_variants(store, ws, template_id, &items, now)?}))
            }
            "photo_variants.generate" => {
                flow::only(o, &["template_id", "count", "guidance"])?;
                let count = get_u64(o, "count")?.ok_or("count must be an integer")?;
                let job = start_photo_variants(store, runner, ws, need_id(o, "template_id")?, count, get_str(o, "guidance")?, now)?;
                Ok(json!({"job": job}))
            }
            _ => unreachable!("listed in OURS"),
        }
    })())
}

#[cfg(test)]
#[path = "still_tests.rs"]
mod tests;
