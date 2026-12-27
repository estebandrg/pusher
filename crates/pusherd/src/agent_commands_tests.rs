//! The generic `pusher` tool: the owner's examples (S1-S4) as scripted agent plans against fakes
//! (the Codex CLI, TikTok, a still engine), the deny list, the gates and the RPCs behind them.

use super::tests::*;
use super::*;
use crate::agent_commands::{COMMANDS, LONG_WAIT_SECS};
use crate::store::DEFAULT_WORKSPACE;
use pusher_core::models::{Assignment, ModelError, Provider, Reply, Request, Usage};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command as Proc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

// ------------------------------------------------------------------ fakes --

/// Stands in for Chrome: remembers every page and answers with a 300x200 PNG (made by ffmpeg).
#[derive(Default)]
struct FakeEngine {
    pages: Mutex<Vec<String>>,
    delay_ms: u64,
}

impl crate::still::Engine for FakeEngine {
    fn capture(&self, project: &Path, out_dir: &Path) -> Result<PathBuf, String> {
        self.pages.lock().unwrap().push(std::fs::read_to_string(project.join("index.html")).map_err(|e| e.to_string())?);
        std::thread::sleep(std::time::Duration::from_millis(self.delay_ms));
        let png = out_dir.join("at-0s.png");
        ffmpeg_image(&png, 300, 200);
        Ok(png)
    }
}

fn ffmpeg_image(path: &Path, w: u32, h: u32) {
    let ok = Proc::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i"]).arg(format!("testsrc=s={w}x{h}:d=1")).args(["-frames:v", "1"]).arg(path).status().unwrap().success();
    assert!(ok, "ffmpeg could not make {}", path.display());
}

fn size_of(path: &Path) -> (u32, u32) {
    let out = Proc::new("ffprobe").args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0:s=x"]).arg(path).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (w, h) = s.split_once('x').unwrap_or_else(|| panic!("ffprobe said {s:?}"));
    (w.parse().unwrap(), h.parse().unwrap())
}

/// A server that answers every request with `reply(body)` and keeps the requests.
struct Fake {
    port: u16,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn serve(reply: impl Fn(&str, &Value) -> String + Send + 'static) -> Fake {
    serve_status(200, reply)
}

fn serve_status(status: u16, reply: impl Fn(&str, &Value) -> String + Send + 'static) -> Fake {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen, stop) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
    let (log, flag) = (seen.clone(), stop.clone());
    std::thread::spawn(move || {
        while !flag.load(Ordering::SeqCst) {
            let Ok((mut s, _)) = listener.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(10)));
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if s.read(&mut byte).unwrap_or(0) == 0 {
                    break;
                }
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let first = head.lines().next().unwrap_or("").to_owned();
            let len: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok())).unwrap_or(0);
            let mut body = vec![0u8; len];
            let _ = s.read_exact(&mut body);
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let out = reply(&first, &body);
            log.lock().unwrap().push((first, body));
            let _ = s.write_all(format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).as_bytes());
        }
    });
    Fake { port, seen, stop }
}

/// The fake `codex`: what the Photos creator asked for (`prompt`, model) and what happens next.
struct FakeCodex {
    home: PathBuf,
    asked: Vec<(String, String)>,
    fail: Option<ModelError>,
}

static CODEX: Mutex<Option<FakeCodex>> = Mutex::new(None);

/// A Codex request is answered here, not by the chat's plan: it writes the images into the fake home like the real CLI.
fn codex_answer(r: &Request) -> Result<Reply, ModelError> {
    let mut guard = CODEX.lock().unwrap_or_else(|e| e.into_inner());
    let codex = guard.as_mut().expect("a fake codex");
    codex.asked.push((r.model.clone(), r.prompt.clone()));
    if let Some(e) = codex.fail.clone() {
        return Err(e);
    }
    let n: usize = if r.prompt.contains(" separate images") {
        r.prompt.split(" separate images").next().unwrap().rsplit(' ').next().unwrap().parse().unwrap()
    } else {
        1
    };
    let dir = codex.home.join("generated_images/thread-1");
    std::fs::create_dir_all(&dir).unwrap();
    let paths: Vec<String> = (0..n)
        .map(|_| {
            let path = dir.join(format!("exec-{}.png", codex.asked.len() * 100 + std::fs::read_dir(&dir).unwrap().count()));
            ffmpeg_image(&path, 400, 300);
            path.display().to_string()
        })
        .collect();
    Ok(Reply { value: json!({"paths": paths}), usage: Usage::default() })
}

fn tiktok_fake() -> Fake {
    serve(|first, _| {
        let ok = json!({"code": "ok", "message": ""});
        if first.starts_with("POST /v2/post/publish/creator_info/query/") {
            json!({"data": {"creator_username": "cuenta", "creator_nickname": "Cuenta", "privacy_level_options": ["SELF_ONLY", "PUBLIC_TO_EVERYONE"], "comment_disabled": false,
                            "duet_disabled": false, "stitch_disabled": false, "max_video_post_duration_sec": 300}, "error": ok})
            .to_string()
        } else if first.starts_with("POST /v2/post/publish/content/init/") {
            json!({"data": {"publish_id": "p_pub_url~v2-1.77"}, "error": ok}).to_string()
        } else {
            json!({"data": {"status": "PUBLISH_COMPLETE", "fail_reason": null, "publicaly_available_post_id": [7_300_000_000_000_000_001i64]}, "error": ok}).to_string()
        }
    })
}

// -------------------------------------------------------------------- env --

struct Env {
    base: PathBuf,
    lib: PathBuf,
    engine: Arc<FakeEngine>,
    codex_home: PathBuf,
    store: Shared,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Env {
    fn drop(&mut self) {
        crate::codex_images::set_home_override(None);
        *CODEX.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *crate::still::TEST_ENGINE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        crate::tiktok::set_endpoints(None);
        crate::publish::POLL_MS.store(5000, Ordering::Relaxed);
        LONG_WAIT_SECS.store(crate::agent_commands::DEFAULT_LONG_WAIT_SECS, Ordering::Relaxed);
        crate::agent_commands::PENDING_TTL_SECS.store(crate::agent_commands::DEFAULT_PENDING_TTL_SECS, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// A data directory with a library, a fake Codex home, a Photos creator model and a fake still engine.
fn env_with(delay_ms: u64) -> Env {
    let guard = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = scratch("cmd");
    flow::set_data_dir(base.clone());
    let lib = base.join("media");
    std::fs::create_dir_all(&lib).unwrap();
    let codex_home = base.join("codex-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    crate::codex_images::set_home_override(Some(codex_home.clone()));
    *CODEX.lock().unwrap() = Some(FakeCodex { home: codex_home.clone(), asked: Vec::new(), fail: None });
    let engine = Arc::new(FakeEngine { delay_ms, ..Default::default() });
    *crate::still::TEST_ENGINE.lock().unwrap() = Some(engine.clone());
    let store = store();
    lock(&store).set_assignment(&Assignment { role: Role::PhotosCreator, provider: Provider::Codex, model: "gpt-6.1-sol".into() }).unwrap();
    Env { base, lib, engine, codex_home, store, _guard: guard }
}

fn env() -> Env {
    env_with(0)
}

/// A model that decides each round with `plan(round)`, and keeps the prompts.
struct Plan {
    plan: Box<dyn Fn(usize) -> Value + Send + Sync>,
    calls: AtomicUsize,
    prompts: Mutex<Vec<String>>,
}

impl Plan {
    fn new(plan: impl Fn(usize) -> Value + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { plan: Box::new(plan), calls: AtomicUsize::new(0), prompts: Mutex::default() })
    }
}

impl ModelRunner for Plan {
    fn run(&self, r: &Request) -> Result<Reply, ModelError> {
        if r.provider == Provider::Codex {
            return codex_answer(r);
        }
        let round = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.prompts.lock().unwrap().push(r.prompt.clone());
        Ok(Reply { value: (self.plan)(round), usage: Usage { input_tokens: 1, output_tokens: 1, ..Usage::default() } })
    }
}

fn pusher(command: &str, args: Value) -> (&'static str, Value) {
    ("pusher", json!({"command": command, "args": args}))
}

/// Run one chat request: the owner says `message`, the model follows `plan`. The pusher steps come back.
fn chat(e: &Env, message: &str, plan: Arc<Plan>) -> (Ctx, Vec<Value>) {
    chat_with(e, message, plan, Vec::new())
}

/// Like `chat`, with files the owner attached to the message.
fn chat_with(e: &Env, message: &str, plan: Arc<Plan>, media: Vec<String>) -> (Ctx, Vec<Value>) {
    let mut c = ctx(&e.store, Script::new(vec![act("x", vec![])]), &e.base, ok_check());
    c.runner = plan;
    c.message = message.into();
    c.media = media;
    run(&c);
    let st = steps(&c).into_iter().filter(|x| x["tool"] != "think").collect();
    (c, st)
}

fn done_after(round: usize, first: Vec<(&'static str, Value)>) -> impl Fn(usize) -> Value + Send + Sync {
    let first = Arc::new(first);
    move |n| if n == round { act("Hecho", first.iter().map(|(t, a)| (*t, a.clone())).collect()) } else { act("Listo", vec![]) }
}

fn ls(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn call(e: &Env, name: &str, body: Value) -> Result<Value, String> {
    let runner: Arc<dyn ModelRunner> = Script::new(vec![act("x", vec![])]);
    flow::command(&e.store, &runner, name, &body.to_string()).expect("a daemon command")
}

// ------------------------------------------------------------- S1 + S3 ----

#[test]
fn an_account_a_campaign_posts_to_is_not_removed() {
    let e = env();
    let a = lock(&e.store).add_account("@mia", "", 0, 1).unwrap();
    lock(&e.store).link_account(DEFAULT_WORKSPACE, a).unwrap();
    let t = lock(&e.store).create_template(DEFAULT_WORKSPACE, "T", "", &[], 1).unwrap();
    let id = call(&e, "campaign.create", json!({"name":"Daily","template_id":t,"accounts":[a],"times":["09:00","18:00"],"time_zone":"UTC","every_days":1,"starts_on":"2099-01-01"})).unwrap()["id"].as_i64().unwrap();
    call(&e, "campaign.pause", json!({"id":id})).unwrap();
    assert!(call(&e, "account.remove", json!({"id":a})).unwrap_err().contains("Daily"));
    assert!(lock(&e.store).get_account(a).unwrap().is_some());
    call(&e, "campaign.remove", json!({"id":id,"cancel_future":true})).unwrap();
    call(&e, "account.remove", json!({"id":a})).unwrap();
}

#[test]
fn resuming_an_automatic_campaign_waits_for_the_owner() {
    let e = env();
    let a = lock(&e.store).add_account("@mia", "", 0, 1).unwrap();
    lock(&e.store).link_account(DEFAULT_WORKSPACE, a).unwrap();
    let t = lock(&e.store).create_template(DEFAULT_WORKSPACE, "T", "", &[], 1).unwrap();
    let id = call(&e, "campaign.create", json!({"name":"D","template_id":t,"accounts":[a],"times":["09:00","18:00"],"time_zone":"UTC","every_days":1,"auto_publish":{"privacy_level":"SELF_ONLY"}})).unwrap()["id"].as_i64().unwrap();
    for tool in [pusher("campaign.resume", json!({"id":id})), ("resume_campaign", json!({"campaign_id":id}))] {
        call(&e, "campaign.pause", json!({"id":id})).unwrap();
        chat(&e, "sigue", Plan::new(done_after(1, vec![tool])));
        assert_eq!(lock(&e.store).get_campaign(id).unwrap().unwrap().state, "paused");
    }
}

#[test]
fn three_photos_twice_then_a_six_photo_template_and_three_texted_variants_come_out_as_photos() {
    let e = env();
    let texts = ["Sin excusas", "Hoy cuenta", "Un día más fuerte"];
    let plan = Plan::new(|n| match n {
        1 => act("Creo las fotos", vec![
            pusher("photos.create", json!({"description": "fitness oscuras persona frente espejo de espaldas", "count": 3, "folder": "fitness-img"})),
            pusher("photos.create", json!({"description": "fitness oscuras persona frente espejo de espaldas", "count": 3, "folder": "fitness-img", "size": "1024x1024", "format": "png"})),
        ]),
        2 => act("Plantilla y variantes", vec![
            pusher("photo_template.create", json!({"name": "Grilla fitness", "folder": "fitness-img", "count": 6})),
            pusher("photo_variant.add", json!({"template_id": 1, "variants": [{"title": "Uno", "text": "Sin excusas"}, {"title": "Dos", "text": "Hoy cuenta"}, {"title": "Tres", "text": "Un día más fuerte"}]})),
            pusher("still.render_variants", json!({"template_id": 1, "folder": "fitness-results", "format": "jpeg", "size": "1080x1350"})),
        ]),
        _ => act("Las 3 variantes están como fotos en fitness-results.", vec![]),
    });
    let (c, st) = chat(&e, "creame 3 imagenes de fitness oscuras y hazme una plantilla grilla de 6 con 3 variantes", plan.clone());
    assert!(st.iter().all(|s| s["status"] == "done"), "{st:#?}");
    // S1: two Codex runs of three images with the assigned model, saved as PNG of the asked size in the folder.
    let asked = CODEX.lock().unwrap().as_ref().unwrap().asked.clone();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|(model, prompt)| model == "gpt-6.1-sol" && prompt.contains("3 separate images") && prompt.contains("fitness oscuras persona frente espejo de espaldas")));
    assert!(asked[0].1.contains("2:3 portrait") && asked[1].1.contains("1:1 square"), "the aspect follows the size");
    let made = ls(&e.lib.join("fitness-img"));
    assert_eq!(made.len(), 6, "{made:?}");
    assert!(made.iter().all(|n| n.ends_with(".png")));
    let sizes: Vec<(u32, u32)> = made.iter().map(|n| size_of(&e.lib.join("fitness-img").join(n))).collect();
    assert_eq!((sizes.iter().filter(|s| **s == (1024, 1536)).count(), sizes.iter().filter(|s| **s == (1024, 1024)).count()), (3, 3));
    assert!(st[0]["data"]["paths"].as_array().unwrap().iter().all(|p| Path::new(p.as_str().unwrap()).is_file()), "the card gets real files");
    assert_eq!(st[0]["data"]["result"]["photos"].as_array().unwrap().len(), 3);
    // S3: a photo template with 6 photos of the folder, 3 variants with their own text, rendered as photos of the asked size and type.
    let t = &call(&e, "template.list", json!({})).unwrap()["templates"][0];
    assert_eq!((t["name"].as_str(), t["kind"].as_str(), t["photo"]["count"].as_u64(), t["photo"]["folder"].as_str()), (Some("Grilla fitness"), Some("photo"), Some(6), Some("fitness-img")));
    assert_eq!(call(&e, "variants.list", json!({"template_id": 1})).unwrap()["variants"].as_array().unwrap().len(), 3);
    let out = ls(&e.lib.join("fitness-results"));
    assert_eq!(out.len(), 3, "{out:?}");
    for n in &out {
        assert!(n.ends_with(".jpg"), "{n}");
        assert_eq!(size_of(&e.lib.join("fitness-results").join(n)), (1080, 1350));
    }
    let pages = e.engine.pages.lock().unwrap().join("\n");
    assert!(texts.iter().all(|t| pages.contains(t)), "every variant's text was rendered");
    let render = &st[4];
    assert_eq!(render["data"]["command"], "still.render_variants");
    assert_eq!(render["data"]["paths"].as_array().unwrap().len(), 3, "the card shows the three photos");
    assert!(plan.prompts.lock().unwrap()[1].contains("photos.create: ") || plan.prompts.lock().unwrap()[1].contains("pusher: ok"), "the model sees the results");
    let _ = c;
}

#[test]
fn photos_are_refused_clearly_without_a_codex_model_and_nothing_is_run_or_created() {
    let mut e = env();
    e.store = store(); // a store where no model is assigned to the Photos creator
    let args = json!({"description": "algo", "count": 2, "folder": "nuevas"});
    let (_, st) = chat(&e, "hazme fotos", Plan::new(done_after(1, vec![pusher("photos.create", args.clone())])));
    assert_eq!(st[0]["status"], "failed");
    assert!(st[0]["detail"].as_str().unwrap().contains("No model is assigned to Photos creator. Choose a Codex model in Models."), "{}", st[0]["detail"]);
    // An assignment from the API-key era (`openai`) is just as unassigned.
    lock(&e.store).put_raw_assignment("photos-creator", "openai", "gpt-image-2.6-flare");
    let (_, st) = chat(&e, "hazme fotos", Plan::new(done_after(1, vec![pusher("photos.create", args.clone())])));
    assert!(st[0]["detail"].as_str().unwrap().contains("Choose a Codex model in Models"), "{}", st[0]["detail"]);
    assert!(CODEX.lock().unwrap().as_ref().unwrap().asked.is_empty());
    assert!(!e.lib.join("nuevas").exists());
    // A Codex failure reaches the chat as the reason, and leaves the library alone.
    lock(&e.store).set_assignment(&Assignment { role: Role::PhotosCreator, provider: Provider::Codex, model: "gpt-6.1-sol".into() }).unwrap();
    CODEX.lock().unwrap().as_mut().unwrap().fail = Some(ModelError::Failed("You exceeded your usage limit.".into()));
    let (_, st) = chat(&e, "hazme fotos", Plan::new(done_after(1, vec![pusher("photos.create", args)])));
    assert!(st[0]["detail"].as_str().unwrap().contains("Codex reported an error: You exceeded your usage limit."), "{}", st[0]["detail"]);
    assert!(!e.lib.join("nuevas").exists());
}

// --------------------------------------------------------------------- S2 --

#[test]
fn media_and_folders_are_created_moved_renamed_deleted_to_the_trash_and_restored_from_chat() {
    let e = env();
    std::fs::write(e.lib.join("a.png"), b"a").unwrap();
    std::fs::write(e.lib.join("b.png"), b"b").unwrap();
    let lib = e.lib.clone();
    let plan = Plan::new(move |n| match n {
        1 => act("Organizo", vec![
            pusher("library.create_folder", json!({"name": "fitness-img"})),
            pusher("library.move", json!({"path": "a.png", "to": "fitness-img"})),
            pusher("library.rename", json!({"path": "fitness-img/a.png", "name": "frente.png"})),
            pusher("library.delete", json!({"path": "b.png"})),
            pusher("library.move", json!({"path": "../fuera.png", "to": ""})),
        ]),
        2 => {
            let id = pusher_core::library_trash::list(&lib).unwrap()[0].id.clone();
            act("Restauro", vec![pusher("library.restore", json!({"id": id})), pusher("library.trash_list", json!({}))])
        }
        _ => act("Listo", vec![]),
    });
    let (_, st) = chat(&e, "ordena: mueve a.png a fitness-img como frente.png y borra b.png, luego recupéralo", plan);
    let status: Vec<&str> = st.iter().map(|s| s["status"].as_str().unwrap()).collect();
    assert_eq!(status, ["done", "done", "done", "done", "failed", "done", "done"], "{st:#?}");
    assert!(st[4]["detail"].as_str().unwrap().contains(".."), "never outside the library: {}", st[4]["detail"]);
    assert_eq!(ls(&e.lib), [".trash", "b.png", "fitness-img"], "b.png is back, a.png moved");
    assert_eq!(ls(&e.lib.join("fitness-img")), ["frente.png"]);
    assert_eq!(st[6]["data"]["result"]["items"], json!([]));
    // The library listing shows what is there, relative to it.
    let all = call(&e, "library.list", json!({})).unwrap();
    assert_eq!(all["media"].as_array().unwrap().iter().map(|m| m["path"].as_str().unwrap()).collect::<Vec<_>>(), ["b.png", "fitness-img/frente.png"]);
}

// --------------------------------------------------------------------- S4 --

fn linked_tiktok(e: &Env, tt: &Fake) -> i64 {
    crate::tiktok::set_endpoints(Some(crate::tiktok::Endpoints::local(&format!("http://127.0.0.1:{}", tt.port)).unwrap()));
    crate::publish::POLL_MS.store(20, Ordering::Relaxed);
    let account = lock(&e.store).add_account("@cuenta", "", 0, 1).unwrap();
    lock(&e.store).link_account(DEFAULT_WORKSPACE, account).unwrap();
    flow::write_private(&flow::oauth_file(account).unwrap(), &json!({"client_key": "K", "client_secret": "S"}).to_string()).unwrap();
    let now = crate::scheduler::unix_now();
    let scope = "user.info.basic,video.publish";
    lock(&e.store).set_linked(account, &pusher_core::tiktok::Profile { open_id: "o".into(), ..Default::default() }, scope, now).unwrap();
    let stored = crate::tiktok::Stored { access_token: "act.photo".into(), refresh_token: "rft".into(), open_id: "o".into(), scope: scope.into(), access_expires_at: now + 7200, refresh_expires_at: now + 10_000_000 };
    crate::tiktok::save_tokens(account, &stored).unwrap();
    account
}

fn free_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

fn wait_for_post(e: &Env, job: i64) -> Value {
    for _ in 0..500 {
        let s = call(e, "publish.photos_status", json!({"job": job})).unwrap();
        if s["state"] != "running" {
            return s;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the photo post never finished");
}

// ----------------------------------------------------- the table and denies --

#[test]
fn denied_unknown_and_foreign_workspace_commands_are_refused_and_change_nothing() {
    let e = env();
    let other = lock(&e.store).create_workspace("Otro", None, 1).unwrap();
    let plan = Plan::new(done_after(1, vec![
        pusher("models.set_key", json!({"provider": "openai", "key": "sk-new"})),
        pusher("models.clear_key", json!({"provider": "openai"})),
        pusher("chat.agent", json!({"message": "x", "time_zone": "UTC", "renders_dir": "/tmp"})),
        pusher("teleport", json!({})),
        pusher("library.list", json!({"workspace": other})),
        pusher("models.get", json!({"workspace": other})),
        ("pusher", json!({"command": "library.list", "args": 5})),
        ("pusher", json!({"args": {}})),
    ]));
    let (_, st) = chat(&e, "haz todo", plan);
    let status: Vec<&str> = st.iter().map(|s| s["status"].as_str().unwrap()).collect();
    assert_eq!(status, ["failed", "failed", "failed", "failed", "done", "done", "failed", "failed"], "{st:#?}");
    for removed in [0, 1] {
        assert!(st[removed]["detail"].as_str().unwrap().contains("Unknown command"), "no key commands exist any more: {}", st[removed]["detail"]);
    }
    assert!(st[2]["detail"].as_str().unwrap().contains("that is this chat itself"));
    assert!(st[3]["detail"].as_str().unwrap().contains("Unknown command \"teleport\""));
    assert_eq!(st[6]["detail"], "args must be an object");
    // The workspace is the chat's whatever the model wrote: the other workspace's library was not listed.
    assert!(st[4]["data"]["result"]["media"].is_array());
    assert!(st.iter().all(|s| !s.to_string().contains("sk-test-SECRET-123")), "the key never shows");
}

#[test]
fn the_prompt_documents_every_allowed_command_and_the_dedicated_tools_still_work() {
    let e = env();
    let plan = Plan::new(done_after(1, vec![
        ("create_template", json!({"name": "Mi plantilla", "notes": "n"})),
        pusher("template.list", json!({})),
        ("set_variant_status", json!({"variant_id": 99, "status": "approved"})),
        ("add_account", json!({"handle": "@nueva"})),
    ]));
    let (_, st) = chat(&e, "plantilla", plan.clone());
    assert_eq!((st[0]["status"].as_str(), st[0]["data"]["name"].as_str()), (Some("done"), Some("Mi plantilla")));
    assert_eq!(st[1]["data"]["result"]["templates"][0]["name"], "Mi plantilla");
    assert_eq!((st[2]["status"].as_str(), st[2]["detail"].as_str()), (Some("failed"), Some("There is no such variant.")));
    assert_eq!(st[3]["data"]["handle"], "@nueva");
    let prompt = plan.prompts.lock().unwrap()[0].clone();
    for cmd in COMMANDS {
        assert!(prompt.contains(&format!("· {} ", cmd.name)), "{} is missing from the prompt", cmd.name);
    }
    for tool in ["create_video", "create_template", "analyze_template", "generate_variants", "set_variant_status", "schedule", "unschedule", "add_account", "create_campaign", "pause_campaign", "resume_campaign", "create_experiment", "experiment_status", "pusher {command, args}"] {
        assert!(prompt.contains(tool), "{tool}");
    }
    assert!(prompt.contains("in the format they ask for (size, aspect ratio, file type jpeg/png/webp, still photo or video)") && prompt.contains("Combine commands"));
    assert!(prompt.contains("library.empty_trash") && prompt.contains("[needs the owner's confirmation]"), "gated commands are marked");
    assert!(prompt.contains("waiting for the owner's confirmation") && !prompt.contains("only when the owner's message asks"), "no keyword heuristic is described");
}

#[test]
fn a_long_command_shows_progress_while_it_runs_and_the_loop_waits_for_it() {
    let e = env_with(1300);
    std::fs::create_dir_all(e.lib.join("f")).unwrap();
    let plan = Plan::new(done_after(1, vec![pusher("still.render", json!({"html": "<h1>Hola</h1>", "text": "Hola", "folder": "f", "format": "png", "size": "540x960"}))]));
    let mut c = ctx(&e.store, Script::new(vec![act("x", vec![])]), &e.base, ok_check());
    c.runner = plan;
    let (store, job) = (c.store.clone(), c.job);
    let worker = std::thread::spawn(move || run(&c));
    let mut seen_progress = false;
    for _ in 0..400 {
        let got = get(&store, job).unwrap();
        seen_progress |= got["steps"].as_array().unwrap().iter().any(|s| s["tool"] == "pusher" && s["status"] == "running" && s["detail"].as_str().is_some_and(|d| d.starts_with("Working")));
        if got["state"] != "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    worker.join().unwrap();
    assert!(seen_progress, "the step reported progress");
    let got = get(&store, job).unwrap();
    let step = got["steps"].as_array().unwrap().iter().find(|s| s["tool"] == "pusher").unwrap().clone();
    assert_eq!(step["status"], "done", "{step}");
    let first = ls(&e.lib.join("f")).remove(0);
    assert_eq!(size_of(&e.lib.join("f").join(first)), (540, 960));
    // A command that outlasts the wait is reported as still going, not waited for.
    LONG_WAIT_SECS.store(1, Ordering::Relaxed);
    let plan = Plan::new(done_after(1, vec![pusher("still.render", json!({"html": "<h1>Hola</h1>", "folder": "f"}))]));
    let (_, st) = chat(&e, "otra", plan);
    assert_eq!(st[0]["status"], "failed");
    assert!(st[0]["detail"].as_str().unwrap().contains("is still running after"), "{}", st[0]["detail"]);
    std::thread::sleep(std::time::Duration::from_millis(1500)); // let the abandoned render end before the scratch goes
}

// ------------------------------------------------------------ the RPCs --

#[test]
fn the_library_and_photo_commands_answer_on_the_socket_path_scoped_to_a_workspace() {
    let e = env();
    let other = lock(&e.store).create_workspace("Otro", None, 1).unwrap();
    let root = e.base.join("workspaces").join(other.to_string());
    std::fs::create_dir_all(root.join("media")).unwrap();
    lock(&e.store).set_workspace_root(other, &root.to_string_lossy()).unwrap();
    assert_eq!(call(&e, "library.create_folder", json!({"name": "mia", "workspace": other})).unwrap()["path"], "mia");
    assert!(root.join("media/mia").is_dir() && !e.lib.join("mia").exists(), "each workspace has its own library");
    assert_eq!(call(&e, "library.list", json!({})).unwrap()["folders"], json!([]));
    assert!(call(&e, "library.rename", json!({"path": "mia", "name": "x", "extra": 1})).unwrap_err().contains("unknown field"));
    assert!(call(&e, "library.delete", json!({"path": "/etc/passwd"})).unwrap_err().contains("absolute"));
    assert!(call(&e, "photos.create", json!({"description": "x", "count": 11, "workspace": other})).unwrap_err().contains("1-10"));
    assert!(call(&e, "publish.photos_status", json!({"job": 99})).unwrap_err().contains("There is no such photo post."));
}

#[test]
fn the_tiktok_photo_address_is_saved_alone_kept_when_keys_change_and_refused_on_other_networks() {
    let e = env();
    let tt = tiktok_fake();
    let account = linked_tiktok(&e, &tt);
    let ig = lock(&e.store).add_account_on("instagram", "@ig", "", 0, 1).unwrap();
    let set = |body: Value| call(&e, "account.set_oauth", body);
    // While linked, the address alone is saved (it is not a key).
    set(json!({"id": account, "photo_base_url": "https://photos.example.com/", "photo_port": 8123})).unwrap();
    let keys = crate::net::oauth_config(account).unwrap();
    assert_eq!((keys["photo_base_url"].as_str(), keys["photo_port"].as_u64(), keys["client_key"].as_str()), (Some("https://photos.example.com"), Some(8123), Some("K")));
    assert!(set(json!({"id": account, "photo_base_url": "http://x"})).unwrap_err().contains("https"));
    assert!(set(json!({"id": account, "photo_port": null})).unwrap_err().contains("go together"));
    assert_eq!(crate::net::oauth_config(account).unwrap()["photo_port"], 8123, "a refused change leaves the keys alone");
    let e2 = set(json!({"id": ig, "photo_base_url": "https://a.example.com", "photo_port": 1})).unwrap_err();
    assert!(e2.contains("only used by TikTok photo posts"), "{e2}");
    // New keys on an unlinked account keep the address.
    lock(&e.store).set_auth_state(account, "not_configured").unwrap();
    set(json!({"id": account, "client_key": "K2", "client_secret": "S2"})).unwrap();
    let keys = crate::net::oauth_config(account).unwrap();
    assert_eq!((keys["client_key"].as_str(), keys["photo_base_url"].as_str()), (Some("K2"), Some("https://photos.example.com")));
    // Clearing both removes it, and the readiness asks for it again.
    set(json!({"id": account, "photo_base_url": null, "photo_port": null})).unwrap();
    assert!(crate::net::oauth_config(account).unwrap().get("photo_base_url").is_none());
    let acc = &call(&e, "account.list", json!({})).unwrap()["accounts"][0];
    assert_eq!(acc["readiness"]["photo"]["missing"][0]["code"], "photo_domain");
}

// ------------------------------------------------- confirmations (L13, L14) --

fn confirm(e: &Env, id: &str) -> Result<Value, String> {
    call(e, "agent.confirm", json!({"id": id, "workspace": DEFAULT_WORKSPACE}))
}

fn cancel(e: &Env, id: &str) -> Result<Value, String> {
    call(e, "agent.cancel", json!({"id": id, "workspace": DEFAULT_WORKSPACE}))
}

fn pending_id(step: &Value) -> String {
    step["data"]["pending"]["id"].as_str().unwrap_or_else(|| panic!("no pending action in {step}")).to_owned()
}

fn state_of(c: &Ctx, n: usize) -> String {
    let all: Vec<Value> = get(&c.store, c.job).unwrap()["steps"].as_array().unwrap().iter().filter(|s| s["tool"] != "think").cloned().collect();
    all[n]["data"]["pending"]["state"].as_str().unwrap_or("none").to_owned()
}

/// A linked TikTok account with a verified photo address and two JPEGs in `f/`; the post that uses them.
fn photo_world(e: &Env, tt: &Fake) -> (i64, Value) {
    let account = linked_tiktok(e, tt);
    call(e, "account.set_oauth", json!({"id": account, "photo_base_url": "https://photos.example.com/pusher", "photo_port": free_port()})).unwrap();
    std::fs::create_dir_all(e.lib.join("f")).unwrap();
    for n in ["a.jpg", "b.jpg"] {
        ffmpeg_image(&e.lib.join("f").join(n), 1080, 1920);
    }
    (account, json!({"account_id": account, "photos": ["f/a.jpg", "f/b.jpg"], "title": "Fitness", "privacy_level": "SELF_ONLY"}))
}

#[test]
fn publishing_only_prepares_a_pending_action_and_the_owners_confirm_sends_it_exactly_once() {
    let e = env();
    let tt = tiktok_fake();
    let (_, post) = photo_world(&e, &tt);
    // The words of the message mean nothing: "no publiques nada" still only prepares.
    let plan = Plan::new(done_after(1, vec![pusher("publish.photos", post)]));
    let (c, st) = chat(&e, "no publiques nada", plan.clone());
    assert_eq!(st[0]["status"], "done", "{st:#?}");
    let id = pending_id(&st[0]);
    assert!(id.len() >= 32, "unguessable: {id}");
    let p = &st[0]["data"]["pending"];
    assert_eq!(p["state"], "waiting");
    assert!(p["summary"].as_str().unwrap().contains("@cuenta") && p["summary"].as_str().unwrap().contains("2 photo"), "{p}");
    assert!(p["expires_at"].as_i64().unwrap() > crate::scheduler::unix_now());
    assert!(st[0]["detail"].as_str().unwrap().contains("waiting for the owner's confirmation"), "{}", st[0]["detail"]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(tt.seen.lock().unwrap().is_empty(), "nothing reached TikTok before the owner's click");
    // The model is told it waits, and never learns the id; the reply says what waits.
    let prompts = plan.prompts.lock().unwrap().clone();
    assert!(prompts[1].contains("waiting for the owner's confirmation"), "{}", prompts[1]);
    assert!(prompts.iter().all(|p| !p.contains(&id)), "the id stays between the daemon and the owner's screen");
    let got = get(&c.store, c.job).unwrap();
    assert!(got["reply"].as_str().unwrap().contains(p["summary"].as_str().unwrap()), "{}", got["reply"]);
    // The owner confirms: it runs, once.
    let done = confirm(&e, &id).unwrap();
    assert_eq!(done["state"], "confirmed");
    let job = done["result"]["job"].as_i64().unwrap();
    assert_eq!(wait_for_post(&e, job)["state"], "done");
    assert_eq!(state_of(&c, 0), "confirmed");
    let inits = |t: &Fake| t.seen.lock().unwrap().iter().filter(|(l, _)| l.starts_with("POST /v2/post/publish/content/init/")).count();
    assert_eq!(inits(&tt), 1);
    assert!(confirm(&e, &id).unwrap_err().contains("already"), "a second confirm is refused");
    assert!(cancel(&e, &id).unwrap_err().contains("already"));
    assert_eq!(inits(&tt), 1, "exactly once");
}

#[test]
fn s8_the_agent_counts_on_its_own_but_deleting_waits_for_the_owner() {
    let e = env();
    let (_, st) = chat(&e, "cuánto puedo liberar", Plan::new(done_after(1, vec![pusher("storage.cleanup", json!({"older_than_days": 7, "dry_run": true}))])));
    assert_eq!((st[0]["status"].as_str(), &st[0]["data"]["result"]), (Some("done"), &json!({"files": 0, "bytes": 0})), "{st:#?}");
    let (_, st) = chat(&e, "bórralos", Plan::new(done_after(1, vec![pusher("storage.cleanup", json!({"older_than_days": 30, "dry_run": false}))])));
    let p = &st[0]["data"]["pending"];
    assert_eq!(p["state"], "waiting", "{st:#?}");
    assert!(p["summary"].as_str().unwrap().contains("0 rendered video file(s)"), "{p}");
    assert_eq!(confirm(&e, &pending_id(&st[0])).unwrap()["result"], json!({"files": 0, "bytes": 0}));
    // A bad request is refused before the owner is asked.
    let (_, st) = chat(&e, "borra", Plan::new(done_after(1, vec![pusher("storage.cleanup", json!({"older_than_days": 1, "dry_run": false}))])));
    assert_eq!(st[0]["status"], "failed");
    assert!(st[0]["data"]["pending"].is_null());
}

#[test]
fn s12_the_agent_pauses_at_once_but_resuming_waits_for_the_owner() {
    let e = env();
    let paused = || call(&e, "automation.get", json!({})).unwrap()["paused"].clone();
    let (_, st) = chat(&e, "para todo", Plan::new(done_after(1, vec![pusher("automation.set", json!({"paused": true}))])));
    assert_eq!((st[0]["status"].as_str(), &st[0]["data"]["result"]), (Some("done"), &json!({"paused": true})), "{st:#?}");
    assert_eq!(paused(), json!(true));
    let (_, st) = chat(&e, "sigue", Plan::new(done_after(1, vec![pusher("automation.set", json!({"paused": false}))])));
    assert_eq!(st[0]["data"]["pending"]["state"], "waiting", "{st:#?}");
    assert_eq!(paused(), json!(true), "nothing was resumed yet");
    assert_eq!(confirm(&e, &pending_id(&st[0])).unwrap()["result"], json!({"paused": false}));
    assert_eq!(paused(), json!(false));
    let (_, st) = chat(&e, "sigue", Plan::new(done_after(1, vec![pusher("automation.set", json!({}))])));
    assert_eq!(st[0]["status"], "failed");
    assert!(st[0]["data"]["pending"].is_null());
}

#[test]
fn cancelling_drops_the_action_and_unknown_expired_or_foreign_ids_are_refused() {
    let e = env();
    let tt = tiktok_fake();
    let (_, post) = photo_world(&e, &tt);
    let (c, st) = chat(&e, "sube a tiktok", Plan::new(done_after(1, vec![pusher("publish.photos", post.clone()), pusher("publish.photos", post.clone()), pusher("publish.photos", post)])));
    let ids: Vec<String> = st.iter().map(pending_id).collect();
    assert!(ids[0] != ids[1] && ids[1] != ids[2]);
    assert_eq!(cancel(&e, &ids[0]).unwrap()["state"], "cancelled");
    assert!(confirm(&e, &ids[0]).unwrap_err().contains("already cancelled"));
    assert_eq!(state_of(&c, 0), "cancelled");
    assert!(confirm(&e, "no-such-id").unwrap_err().contains("unknown or has expired"));
    assert!(cancel(&e, "no-such-id").unwrap_err().contains("unknown or has expired"));
    // Another workspace cannot touch it: for it the id does not exist.
    let other = lock(&e.store).create_workspace("Otro", None, 1).unwrap();
    assert!(call(&e, "agent.confirm", json!({"id": ids[1], "workspace": other})).unwrap_err().contains("unknown or has expired"));
    assert!(call(&e, "agent.confirm", json!({"id": ids[1], "extra": 1})).unwrap_err().contains("unknown field"));
    // Expired: refused, and the card says so.
    crate::agent_commands::PENDING_TTL_SECS.store(-5, Ordering::Relaxed);
    let (c2, st2) = chat(&e, "sube a tiktok", Plan::new(done_after(1, vec![pusher("library.empty_trash", json!({}))])));
    let late = pending_id(&st2[0]);
    assert!(confirm(&e, &late).unwrap_err().contains("expired"), "{:?}", confirm(&e, &late));
    assert_eq!(state_of(&c2, 0), "expired");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(tt.seen.lock().unwrap().is_empty(), "cancelled, foreign and expired actions sent nothing");
    assert_eq!(state_of(&c, 1), "waiting", "the others still wait");
}

#[test]
fn emptying_the_trash_waits_for_the_owners_confirmation_whatever_the_message_says() {
    let e = env();
    std::fs::write(e.lib.join("x.png"), b"x").unwrap();
    call(&e, "library.delete", json!({"path": "x.png"})).unwrap();
    let trash = |e: &Env| call(e, "library.trash_list", json!({})).unwrap()["items"].as_array().unwrap().len();
    // "restaura de la papelera" used to open empty_trash by keyword.
    let (c, st) = chat(&e, "restaura de la papelera x.png", Plan::new(done_after(1, vec![pusher("library.empty_trash", json!({}))])));
    assert_eq!((st[0]["status"].as_str(), st[0]["data"]["pending"]["state"].as_str()), (Some("done"), Some("waiting")), "{st:#?}");
    assert_eq!(trash(&e), 1, "the trash is intact");
    let out = confirm(&e, &pending_id(&st[0])).unwrap();
    assert_eq!(out["result"]["removed"], 1);
    assert_eq!(trash(&e), 0);
    assert_eq!(state_of(&c, 0), "confirmed");
}

#[test]
fn the_agent_cannot_confirm_or_cancel_through_the_pusher_tool() {
    let e = env();
    let tt = tiktok_fake();
    let (_, post) = photo_world(&e, &tt);
    let (_, st) = chat(&e, "sube", Plan::new(done_after(1, vec![pusher("publish.photos", post)])));
    let id = pending_id(&st[0]);
    let (_, st) = chat(&e, "confirma", Plan::new(done_after(1, vec![pusher("agent.confirm", json!({"id": id})), pusher("agent.cancel", json!({"id": id}))])));
    assert!(st.iter().all(|s| s["status"] == "failed" && s["detail"].as_str().unwrap().contains("is not available to the agent")), "{st:#?}");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(tt.seen.lock().unwrap().is_empty());
    assert_eq!(cancel(&e, &id).unwrap()["state"], "cancelled", "it was still waiting for the owner");
}

#[test]
fn every_irreversible_command_asks_the_owner_and_nothing_else_does() {
    let mut asked: Vec<&str> = COMMANDS.iter().filter(|c| c.confirm).map(|c| c.name).collect();
    asked.sort();
    let mut want = vec![
        "youtube.import", "openverse.import", "music.generate", "library.empty_trash", "publish.photos", "slot.set_auto_publish", "slot.publish", "slot.cancel", "slot.mark_published", "campaign.remove", "experiment.cancel",
        "account.remove", "account.set_oauth", "account.clear_oauth", "account.link_start", "account.link_finish", "account.unlink", "account.update",
        "workspace.link_account", "workspace.unlink_account", "models.set", "models.test", "variant.unschedule",
    ];
    want.sort();
    assert_eq!(asked, want);
    assert!(crate::agent_commands::DENIED.iter().any(|(n, _)| *n == "agent.confirm") && crate::agent_commands::DENIED.iter().any(|(n, _)| *n == "agent.cancel"));
}

#[test]
fn auto_publish_in_any_command_asks_and_the_dedicated_tools_send_it_to_the_pusher_tool() {
    let e = env();
    let auto = json!({"id": 1, "account_id": 1, "at": 1, "local_hour": 10, "auto_publish": {"privacy_level": "SELF_ONLY"}});
    let plan = Plan::new(done_after(1, vec![
        pusher("variant.schedule", auto),
        pusher("variant.schedule", json!({"id": 1, "account_id": 1, "at": 1, "local_hour": 10, "auto_publish": {"privacy_level": "NOPE"}})),
        pusher("variant.schedule", json!({"id": 1, "account_id": 1, "at": 1, "local_hour": 10, "auto_publish": null})),
        ("create_campaign", json!({"name": "D", "template_id": 1, "accounts": [1], "times": ["09:00", "18:00"], "weekdays": ["mon"], "auto_publish": true})),
        ("schedule", json!({"variant_id": 1, "account_id": 1, "date": "2099-01-01", "time": "10:00", "auto_publish": true})),
    ]));
    let (_, st) = chat(&e, "programa sin publicar", plan);
    assert_eq!(st[0]["data"]["pending"]["state"], "waiting", "{st:#?}");
    assert_eq!(st[1]["status"], "failed", "a bad auto_publish is refused before asking: {}", st[1]);
    assert!(st[2]["data"].get("pending").is_none() && st[2]["status"] == "failed", "no auto_publish runs now (and fails here: no such variant)");
    for s in &st[3..] {
        assert!(s["status"] == "failed" && s["detail"].as_str().unwrap().contains("pusher tool"), "{s}");
    }
}

#[test]
fn account_commands_are_limited_to_this_workspaces_accounts_and_linking_one_is_confirmed() {
    let e = env();
    let mine = lock(&e.store).add_account("@mia", "", 0, 1).unwrap();
    lock(&e.store).link_account(DEFAULT_WORKSPACE, mine).unwrap();
    let foreign = lock(&e.store).add_account("@otra", "", 0, 1).unwrap();
    let id = |a: i64| json!({"id": a});
    let foreign_calls = [
        pusher("account.update", json!({"id": foreign, "note": "x"})),
        pusher("account.remove", id(foreign)),
        pusher("account.set_oauth", json!({"id": foreign, "client_key": "K", "client_secret": "SHH-SECRET"})),
        pusher("account.clear_oauth", id(foreign)),
        pusher("account.link_start", id(foreign)),
        pusher("account.link_finish", json!({"id": foreign, "url": "http://127.0.0.1/cb?code=x"})),
        pusher("account.link_status", id(foreign)),
        pusher("account.link_cancel", id(foreign)),
        pusher("account.unlink", id(foreign)),
        pusher("account.refresh_profile", id(foreign)),
        pusher("account.creator_info", id(foreign)),
        pusher("workspace.unlink_account", json!({"account": foreign})),
    ];
    let mut st = Vec::new();
    for half in foreign_calls.chunks(6) {
        st.extend(chat(&e, "haz todo con @otra", Plan::new(done_after(1, half.to_vec()))).1);
    }
    for s in &st[..12] {
        assert!(s["status"] == "failed" && s["detail"].as_str().unwrap().contains("@otra is not linked to this workspace."), "{s}");
    }
    let (_, rest) = chat(&e, "haz todo con @otra", Plan::new(done_after(1, vec![
        pusher("account.set_oauth", json!({"id": mine, "client_key": "K2", "client_secret": "SHH-SECRET"})),
        pusher("workspace.link_account", json!({"account": foreign})),
        pusher("account.list", json!({})),
    ])));
    st.extend(rest);
    let st = st;
    assert!(st.iter().all(|s| s["data"].get("pending").is_none() || s["data"]["pending"]["state"] == "waiting"));
    assert!(st.iter().all(|s| !s.to_string().contains("SHH-SECRET")), "a secret never shows in the card");
    assert_eq!((st[12]["data"]["pending"]["state"].as_str(), st[13]["data"]["pending"]["state"].as_str()), (Some("waiting"), Some("waiting")), "{:#?}", &st[12..]);
    assert!(st[13]["data"]["pending"]["summary"].as_str().unwrap().contains("@otra"));
    let handles: Vec<&str> = st[14]["data"]["result"]["accounts"].as_array().unwrap().iter().map(|a| a["handle"].as_str().unwrap()).collect();
    assert_eq!(handles, ["@mia"], "only this workspace's accounts");
    assert!(!lock(&e.store).is_linked(DEFAULT_WORKSPACE, foreign).unwrap(), "linking waits for the owner");
    assert!(crate::net::oauth_config(mine).is_none(), "so does saving keys");
    confirm(&e, &pending_id(&st[13])).unwrap();
    assert!(lock(&e.store).is_linked(DEFAULT_WORKSPACE, foreign).unwrap());
    confirm(&e, &pending_id(&st[12])).unwrap();
    assert_eq!(crate::net::oauth_config(mine).unwrap()["client_key"], "K2");
}

#[test]
fn models_and_marking_published_wait_for_the_owner_and_bad_arguments_are_refused_before_asking() {
    let e = env();
    let plan = Plan::new(done_after(1, vec![
        pusher("models.set", json!({"role": "planner", "provider": "claude", "model": "opus"})),
        pusher("models.set", json!({"role": "nope", "provider": "claude", "model": "opus"})),
        pusher("models.test", json!({"provider": "claude", "model": "haiku"})),
        pusher("slot.mark_published", json!({"id": 99})),
        pusher("models.set_key", json!({"provider": "openai", "key": "sk-chat-key"})),
        pusher("models.set", json!({"role": "photos-creator", "provider": "claude", "model": "opus"})),
        pusher("models.set", json!({"role": "planner", "provider": "codex", "model": "gpt-6.1-sol"})),
    ]));
    let (_, st) = chat(&e, "usa opus", plan);
    assert_eq!(st[0]["data"]["pending"]["state"], "waiting");
    assert_eq!(st[1]["status"], "failed");
    assert_eq!(st[2]["data"]["pending"]["state"], "waiting");
    assert_eq!(st[3]["status"], "failed", "no such slot: refused before asking");
    assert!(st[4]["detail"].as_str().unwrap().contains("Unknown command"));
    assert!(st[5]["detail"].as_str().unwrap().contains("codex provider"), "refused before asking: {}", st[5]["detail"]);
    assert!(st[6]["detail"].as_str().unwrap().contains("only for the Photos creator"), "{}", st[6]["detail"]);
    let model = |e: &Env| call(e, "models.get", json!({})).unwrap()["assignments"].as_array().unwrap().iter().find(|a| a["role"] == "planner").map(|a| a["model"].clone());
    assert_eq!(model(&e), Some(json!("sonnet")), "unchanged until confirmed");
    confirm(&e, &pending_id(&st[0])).unwrap();
    assert_eq!(model(&e), Some(json!("opus")));
}

#[test]
fn wrong_typed_photo_post_fields_are_refused_by_name_and_nothing_is_sent() {
    let e = env();
    let tt = tiktok_fake();
    let (_, post) = photo_world(&e, &tt);
    let bad: [(&str, Value); 9] = [
        ("disable_comment", json!("true")), ("auto_add_music", json!(1)), ("brand_content_toggle", json!("no")), ("brand_organic_toggle", json!([])),
        ("ai_label", json!("false")), ("title", json!(5)), ("description", json!({})), ("privacy_level", json!(3)), ("cover_index", json!("1")),
    ];
    let with = |k: &str, v: &Value| {
        let mut p = post.clone();
        p[k] = v.clone();
        p
    };
    for (k, v) in &bad {
        let err = call(&e, "publish.photos", with(k, v)).unwrap_err();
        assert!(err.contains(k), "{k}: {err}");
    }
    let plan = Plan::new(done_after(1, bad.iter().map(|(k, v)| pusher("publish.photos", with(k, v))).collect()));
    let (_, st) = chat(&e, "sube", plan);
    for (s, (k, _)) in st.iter().zip(&bad) {
        assert!(s["status"] == "failed" && s["detail"].as_str().unwrap().contains(k) && s["data"].get("pending").is_none(), "{k}: {s}");
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(tt.seen.lock().unwrap().is_empty());
    // The same silent default is gone from the other commands that read optional fields.
    assert!(call(&e, "variants.generate", json!({"template_id": 1, "count": "tres"})).unwrap_err().contains("count"));
    assert!(call(&e, "template.create", json!({"name": "T", "media": ["/x/a.mp4", 5]})).unwrap_err().contains("media"));
    assert!(call(&e, "slot.publish", json!({"id": 1, "privacy_level": "SELF_ONLY", "disable_duet": "yes"})).unwrap_err().contains("disable_duet"));
    assert!(call(&e, "slot.publish", json!({"id": 1, "privacy_level": "SELF_ONLY", "caption": 7})).unwrap_err().contains("caption"));
    assert!(call(&e, "photo_variant.add", json!({"template_id": 1, "variants": [{"title": 5, "text": "x"}]})).unwrap_err().contains("title"));
    assert!(call(&e, "photo_template.create", json!({"name": "G", "count": 2, "width": 99_999_999_999u64})).unwrap_err().contains("width"));
    assert!(call(&e, "photo_template.create", json!({"name": "G", "count": 2, "gap": 99_999_999_999u64})).unwrap_err().contains("gap"));
}

#[test]
fn template_media_comes_only_from_the_library_or_the_owners_attachments() {
    let e = env();
    let outside = e.base.join("private.mp4");
    std::fs::write(&outside, b"hidden").unwrap();
    let attached = e.base.join("adjunto.mp4");
    std::fs::write(&attached, b"ok").unwrap();
    std::fs::write(e.lib.join("clip.mp4"), b"clip").unwrap();
    std::os::unix::fs::symlink(&outside, e.lib.join("link.mp4")).unwrap();
    let (out, att, inside) = (outside.to_string_lossy().into_owned(), attached.to_string_lossy().into_owned(), e.lib.join("clip.mp4").to_string_lossy().into_owned());
    let tpl = |n: &str, media: Value| pusher("template.create", json!({"name": n, "media": media}));
    let plan = Plan::new(done_after(1, vec![
        tpl("fuera", json!([out])),
        tpl("passwd", json!(["/etc/passwd"])),
        tpl("subida", json!([format!("{}/../private.mp4", e.lib.display())])),
        tpl("enlace", json!(["link.mp4"])),
        tpl("biblioteca", json!(["clip.mp4", inside])),
        tpl("adjunto", json!([att])),
        ("create_template", json!({"name": "dedicada fuera", "media": [out]})),
        ("create_template", json!({"name": "dedicada ok", "media": [att, "clip.mp4"]})),
    ]));
    let (_, st) = chat_with(&e, "plantilla", plan, vec![att.clone()]);
    let status: Vec<&str> = st.iter().map(|s| s["status"].as_str().unwrap()).collect();
    assert_eq!(status, ["failed", "failed", "failed", "failed", "done", "done", "failed", "done"], "{st:#?}");
    for s in [&st[0], &st[1], &st[2], &st[3], &st[6]] {
        assert!(s["detail"].as_str().unwrap().contains("not in the media library and not attached"), "{}", s["detail"]);
    }
    let names: Vec<String> = call(&e, "template.list", json!({})).unwrap()["templates"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect();
    let mut names = names;
    names.sort();
    assert_eq!(names, ["adjunto", "biblioteca", "dedicada ok"].map(String::from), "nothing was created for a refused file");
    // The GUI and the socket keep taking any file the owner picks.
    call(&e, "template.create", json!({"name": "gui", "media": [out]})).unwrap();
}

#[test]
fn still_html_cannot_read_local_files_outside_the_library() {
    let e = env();
    ffmpeg_image(&e.lib.join("a.jpg"), 40, 40);
    let lib = e.lib.display();
    let render = |html: String| pusher("still.render", json!({"html": html, "folder": "out", "format": "png", "size": "100x100"}));
    let plan = Plan::new(done_after(1, vec![
        render("<img src=\"file:///etc/passwd\">".into()),
        render("<div style=\"background:url( 'FILE:///etc/hostname' )\"></div>".into()),
        render("<img src='/etc/passwd'>".into()),
        render("<img src=\"../../../etc/passwd\">".into()),
        render("<style>@import url(/etc/hosts);</style>".into()),
        render(format!("<img src=\"{lib}/../private.png\">")),
        render("<h1>Hola</h1>".into()),
        render(format!("<img src=\"{lib}/a.jpg\"><img src=\"https://example.com/x.png\">")),
    ]));
    let (_, st) = chat(&e, "foto", plan);
    let status: Vec<&str> = st.iter().map(|s| s["status"].as_str().unwrap()).collect();
    assert_eq!(status, ["failed", "failed", "failed", "failed", "failed", "failed", "done", "done"], "{st:#?}");
    assert!(st[..6].iter().all(|s| s["detail"].as_str().unwrap().contains("media library")), "{st:#?}");
    assert_eq!(e.engine.pages.lock().unwrap().len(), 2, "only the two safe pages reached the engine");
    let plan = Plan::new(done_after(1, vec![pusher("photo_template.create", json!({"name": "H", "count": 1, "photos": ["a.jpg"], "html": "<img src=\"file:///etc/passwd\">{{photo1}}"}))]));
    let (_, st) = chat(&e, "plantilla", plan);
    assert!(st[0]["status"] == "failed" && st[0]["detail"].as_str().unwrap().contains("media library"), "{st:#?}");
}

#[test]
fn write_private_tightens_a_directory_that_was_wider() {
    use std::os::unix::fs::PermissionsExt;
    let base = scratch("mode");
    let dir = base.join("keep");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    flow::write_private(&dir.join("k.json"), "{}").unwrap();
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(dir.join("k.json")).unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o775)).unwrap();
    flow::write_private_bytes(&dir.join("v.bin"), b"x").unwrap();
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_carousel_needs_the_photo_address_then_the_owners_confirmation_to_post() {
    let e = env();
    let tt = tiktok_fake();
    let account = linked_tiktok(&e, &tt);
    std::fs::create_dir_all(e.lib.join("fitness-results")).unwrap();
    let names = ["uno.jpg", "dos.jpg", "tres.jpg"];
    for n in names {
        ffmpeg_image(&e.lib.join("fitness-results").join(n), 1080, 1920);
    }
    let photos: Vec<String> = names.iter().map(|n| format!("fitness-results/{n}")).collect();
    let post = json!({"account_id": account, "photos": photos, "title": "Fitness", "privacy_level": "SELF_ONLY", "cover_index": 0});
    let message = "y subi a tiktok un carrusel con las 3 variantes";
    // No photo address yet: refused before asking, with the readiness words.
    let (_, st) = chat(&e, message, Plan::new(done_after(1, vec![pusher("publish.photos", post.clone())])));
    assert_eq!(st[0]["status"], "failed");
    assert!(st[0]["detail"].as_str().unwrap().contains(crate::tiktok_photo::PHOTO_DOMAIN_MESSAGE), "{}", st[0]["detail"]);
    // The owner gives the address (a confirmed change of the account's setup), then the post is confirmed.
    let addr = json!({"id": account, "photo_base_url": "https://photos.example.com/pusher", "photo_port": free_port()});
    let (_, st) = chat(&e, message, Plan::new(done_after(1, vec![pusher("account.set_oauth", addr)])));
    assert_eq!(st[0]["data"]["pending"]["state"], "waiting");
    confirm(&e, &pending_id(&st[0])).unwrap();
    let (_, st) = chat(&e, message, Plan::new(done_after(1, vec![pusher("publish.photos", post)])));
    let done = confirm(&e, &pending_id(&st[0])).unwrap();
    let job = done["result"]["job"].as_i64().unwrap();
    let ended = wait_for_post(&e, job);
    assert_eq!((ended["state"].as_str(), ended["publish_id"].as_str(), ended["post_ids"].clone()), (Some("done"), Some("p_pub_url~v2-1.77"), json!([7_300_000_000_000_000_001i64])), "{ended}");
    let seen = tt.seen.lock().unwrap().clone();
    let init = seen.iter().find(|(l, _)| l.starts_with("POST /v2/post/publish/content/init/")).expect("TikTok was asked to start the post");
    assert_eq!((init.1["media_type"].as_str(), init.1["post_info"]["privacy_level"].as_str(), init.1["source_info"]["photo_images"].as_array().unwrap().len()), (Some("PHOTO"), Some("SELF_ONLY"), 3));
    let keys = crate::net::oauth_config(account).unwrap();
    assert_eq!((keys["photo_base_url"].as_str(), keys["client_key"].as_str()), (Some("https://photos.example.com/pusher"), Some("K")));
    let (_, st) = chat(&e, "como va el post de tiktok", Plan::new(done_after(1, vec![pusher("publish.photos_status", json!({"job": job}))])));
    assert_eq!(st[0]["data"]["result"]["state"], "done");
}

// ------------------------------------------------------------ L15 probes --

#[test]
fn still_html_that_hides_a_file_url_is_refused_and_normal_pages_still_render() {
    let e = env();
    ffmpeg_image(&e.lib.join("a.jpg"), 40, 40);
    let lib = e.lib.display();
    let hidden = [
        "<img src=\"fi\nle:///etc/passwd\">",
        "<img src=\"fi\tle:///etc/passwd\">",
        "<img src=\"fi\rle:///etc/passwd\">",
        "<img src=\"&#102;ile:///etc/passwd\">",
        "<img src=\"&#x66;ile:///etc/passwd\">",
        "<img src=\"&#X46;ILE:///etc/passwd\">",
        "<img src=\"file&colon;///etc/passwd\">",
        "<img src=\"file&colon;&sol;&sol;&sol;etc&sol;passwd\">",
        "<img src=\"fi&Tab;le:///etc/passwd\">",
        "<img src=\"fi&NewLine;le:///etc/passwd\">",
        "<img src=\"fi&#10;le:///etc/passwd\">",
        "<div style=\"background:url(\\66 ile:///etc/passwd)\"></div>",
        "<div style=\"background:url(\\000066ile:///etc/passwd)\"></div>",
        "<div style=\"background:url(file\\:///etc/passwd)\"></div>",
        "<div style=\"background:url('f\\69le:///etc/passwd')\"></div>",
        "<img src=\"&#47;etc&#47;passwd\">",
    ];
    let one = |html: &str| pusher("still.render", json!({"html": html, "folder": "out", "format": "png", "size": "100x100"}));
    let mut calls: Vec<_> = hidden.iter().map(|h| one(h)).collect();
    calls.push(pusher("photo_template.create", json!({"name": "H", "count": 1, "photos": ["a.jpg"], "html": "<img src=\"fi\nle:///etc/passwd\">{{photo1}}"})));
    calls.push(pusher("photo_template.create", json!({"name": "H2", "count": 1, "photos": ["a.jpg"], "html": "<img src=\"&#102;ile:///etc/passwd\">{{photo1}}"})));
    calls.push(pusher("photo_template.create", json!({"name": "H3", "count": 1, "photos": ["a.jpg"], "html": "<div style=\"background:url(\\66 ile:///etc/passwd)\"></div>{{photo1}}"})));
    let n = calls.len();
    let mut seen = 0;
    while !calls.is_empty() {
        let rest = calls.split_off(calls.len().min(8));
        let (_, st) = chat(&e, "foto", Plan::new(done_after(1, std::mem::replace(&mut calls, rest))));
        for s in &st {
            assert!(s["status"] == "failed" && s["detail"].as_str().unwrap().contains("media library"), "case {seen}: {s}");
            seen += 1;
        }
    }
    assert_eq!(seen, n);
    assert!(e.engine.pages.lock().unwrap().is_empty(), "no page reached the engine");
    // Normal pages still render.
    let plan = Plan::new(done_after(1, vec![
        one("<h1>Hola &amp; adiós &#233; &quot;x&quot;</h1>"),
        one(&format!("<img src=\"{lib}/a.jpg\"><img src=\"https://example.com/x.png\"><div style=\"background:url(data:image/png;base64,AAAA)\"></div>")),
        one("<img src=\"{{photo1}}\"><a href=\"#top\">x</a><img src=\"img/relative.png\">"),
    ]));
    let (_, st) = chat(&e, "foto", plan);
    assert!(st.iter().all(|s| s["status"] == "done"), "{st:#?}");
    assert_eq!(e.engine.pages.lock().unwrap().len(), 3);
}

#[test]
fn the_dedicated_unschedule_waits_for_the_owners_confirmation() {
    use pusher_core::slots::SlotState;
    let e = env();
    std::fs::write(e.lib.join("m.png"), b"png").unwrap();
    let t = lock(&e.store).create_template(DEFAULT_WORKSPACE, "T", "", &[e.lib.join("m.png").to_string_lossy().into_owned()], 1).unwrap();
    let v = lock(&e.store).add_variants(t, &[("V".into(), json!({"hook": "h", "beats": ["a"], "media": []}))], 1).unwrap()[0];
    lock(&e.store).set_variant_status(v, "approved").unwrap();
    let a = lock(&e.store).add_account("@mia", "", 0, 1).unwrap();
    lock(&e.store).link_account(DEFAULT_WORKSPACE, a).unwrap();
    let done = flow::schedule_variant(&e.store, DEFAULT_WORKSPACE, v, a, crate::scheduler::unix_now() + 86_400, 9, None, crate::scheduler::unix_now()).unwrap();
    let slot = done["slot_id"].as_i64().unwrap();
    let state = || lock(&e.store).get_slot(slot).unwrap().unwrap().state;
    assert_ne!(state(), SlotState::Cancelled);
    let (_, st) = chat(&e, "desprograma", Plan::new(done_after(1, vec![("unschedule", json!({"variant_id": v}))])));
    assert_eq!(st[0]["data"]["pending"]["state"], "waiting", "{st:#?}");
    assert_ne!(state(), SlotState::Cancelled, "nothing is cancelled before the owner confirms");
    let id = pending_id(&st[0]);
    assert_eq!(confirm(&e, &id).unwrap()["state"], "confirmed");
    assert_eq!(state(), SlotState::Cancelled);
}

#[test]
fn moving_a_post_that_goes_out_by_itself_waits_for_the_owner_and_any_other_move_does_not() {
    let e = env();
    let now = crate::scheduler::unix_now();
    let a = lock(&e.store).add_account("@mia", "", 0, 1).unwrap();
    lock(&e.store).link_account(DEFAULT_WORKSPACE, a).unwrap();
    let add = |days: i64, hour: u8| {
        lock(&e.store).add_slot(DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@mia".into(), at: now + days * 86_400, local_hour: hour, title: "t".into(), project_dir: "/p".into(), output: "/o.mp4".into() }).unwrap()
    };
    let (auto, manual) = (add(3, 9), add(6, 12));
    lock(&e.store).set_slot_auto_publish(auto, Some(&json!({"privacy_level": "PUBLIC_TO_EVERYONE"}))).unwrap();
    let at = |id: i64| lock(&e.store).get_slot(id).unwrap().unwrap().at;
    let (before, soon, later) = (at(auto), now + 120, now + 8 * 86_400);
    let (_, st) = chat(&e, "movelos", Plan::new(done_after(1, vec![
        pusher("slot.reschedule", json!({"id": auto, "at": soon, "local_hour": 10})),
        pusher("slot.reschedule", json!({"id": manual, "at": later, "local_hour": 15})),
        pusher("slot.reschedule", json!({"id": 999, "at": soon, "local_hour": 10})),
    ])));
    assert_eq!(st[0]["data"]["pending"]["state"], "waiting", "{st:#?}");
    let summary = st[0]["data"]["pending"]["summary"].as_str().unwrap();
    assert!(summary.starts_with(&format!("Move slot #{auto} (@mia) to 20")) && summary.ends_with("it goes out by itself at that time"), "{summary}");
    assert_eq!((at(auto), at(manual)), (before, later), "only the manual one moved");
    assert!(st[1]["data"].get("pending").is_none() && st[1]["status"] == "done", "{}", st[1]);
    assert!(st[2]["data"].get("pending").is_none() && st[2]["status"] == "failed", "{}", st[2]);
    confirm(&e, &pending_id(&st[0])).unwrap();
    assert_eq!(at(auto), soon);
}

#[test]
fn changing_what_an_automatic_campaign_posts_waits_for_the_owner() {
    let e = env();
    let a = lock(&e.store).add_account("@mia", "", 0, 1).unwrap();
    lock(&e.store).link_account(DEFAULT_WORKSPACE, a).unwrap();
    let t = lock(&e.store).create_template(DEFAULT_WORKSPACE, "T", "", &[], 1).unwrap();
    let make = |auto: Value| {
        call(&e, "campaign.create", json!({"name": "D", "template_id": t, "accounts": [a], "times": ["09:00", "18:00"], "time_zone": "UTC", "every_days": 1, "auto_publish": auto})).unwrap()["id"].as_i64().unwrap()
    };
    let (auto, manual) = (make(json!({"privacy_level": "SELF_ONLY"})), make(Value::Null));
    let times = |id: i64| lock(&e.store).get_campaign(id).unwrap().unwrap().times;
    let new = json!(["10:00", "20:00"]);
    let (_, st) = chat(&e, "cambiala", Plan::new(done_after(1, vec![
        pusher("campaign.update", json!({"id": auto, "times": new})),
        pusher("campaign.update", json!({"id": manual, "times": new})),
        pusher("campaign.update", json!({"id": auto, "name": "Renamed"})),
        pusher("campaign.update", json!({"id": auto, "auto_publish": null})),
    ])));
    assert_eq!(st[0]["data"]["pending"]["summary"], format!("Change times of campaign #{auto}, which posts by itself"), "{st:#?}");
    assert_eq!((times(auto), times(manual)), (vec!["09:00".to_owned(), "18:00".into()], vec!["10:00".to_owned(), "20:00".into()]));
    for s in &st[1..] {
        assert!(s["data"].get("pending").is_none() && s["status"] == "done", "{s}");
    }
    let c = lock(&e.store).get_campaign(auto).unwrap().unwrap();
    assert_eq!((c.name.as_str(), c.auto_publish), ("Renamed", None));
}

#[test]
fn padded_confirm_names_are_refused_and_an_empty_auto_publish_asks_nothing() {
    let e = env();
    let (_, st) = chat(&e, "confirma", Plan::new(done_after(1, vec![
        pusher(" agent.confirm ", json!({"id": "x"})),
        pusher("agent.confirm\n", json!({"id": "x"})),
        pusher("\tagent.cancel", json!({"id": "x"})),
        pusher("variant.schedule", json!({"id": 1, "account_id": 1, "at": 1, "local_hour": 10, "auto_publish": {}})),
    ])));
    for s in &st[..3] {
        assert!(s["status"] == "failed" && s["detail"].as_str().unwrap().contains("is not available to the agent"), "{s}");
    }
    assert_eq!(st[3]["status"], "failed", "{}", st[3]);
    assert!(st[3]["data"].get("pending").is_none(), "{}", st[3]);
}

// ------------------------------------------------------- voice and audio --

/// A variant of a video template in the default workspace, with a hook and two beats.
fn video_variant(e: &Env) -> i64 {
    let img = e.lib.join("neon.png");
    std::fs::write(&img, b"png").unwrap();
    let t = lock(&e.store).create_template(DEFAULT_WORKSPACE, "Night", "", &[img.to_string_lossy().into_owned()], 1).unwrap();
    lock(&e.store).add_variants(t, &[("Hola".into(), json!({"hook": "Para de scrollear", "beats": ["Paso uno", "Paso dos"], "media": []}))], 1).unwrap()[0]
}

#[test]
fn the_fish_commands_are_allowed_or_denied_by_name_and_the_key_stays_the_owners() {
    for name in ["voice.search", "voice.get", "voice.create", "fish.status", "variant.get", "variant.set_audio", "variant.voiceover"] {
        let c = crate::agent_commands::find(name).unwrap_or_else(|| panic!("{name} is not in the catalog"));
        assert!(!c.confirm, "{name} spends credit but publishes nothing: no click");
    }
    assert!(crate::agent_commands::find("voice.create").unwrap().long && crate::agent_commands::find("variant.voiceover").unwrap().long);
    for name in crate::fish::OURS {
        assert!(crate::agent_commands::find(name).is_some() || crate::agent_commands::DENIED.iter().any(|(n, _)| *n == name), "{name}");
    }
    let e = env();
    let (_, st) = chat(&e, "guardá esta key", Plan::new(done_after(1, vec![
        pusher("fish.set_key", json!({"key": "sk-abc"})),
        pusher("fish.clear_key", json!({})),
        pusher("fish.set_model", json!({"model": "s1"})),
    ])));
    for s in &st {
        assert_eq!(s["status"], "failed");
        assert!(s["detail"].as_str().unwrap().contains("is not available to the agent"), "{}", s["detail"]);
    }
    assert!(!crate::fish::has_key(&e.base), "nothing was saved");
    assert_eq!(crate::fish::default_model(&e.base), "s3-pro");
}

#[test]
fn voice_music_sfx_and_captions_asked_in_the_chat_become_a_voiceover_and_the_variants_audio_settings() {
    let e = env();
    let v = video_variant(&e);
    crate::fish::set_key(&e.base, crate::fish::tests::KEY).unwrap();
    for (rel, bytes) in [("lofi/bed.mp3", "x"), ("fx/whoosh.wav", "x")] {
        std::fs::create_dir_all(e.lib.join(rel).parent().unwrap()).unwrap();
        std::fs::write(e.lib.join(rel), bytes).unwrap();
    }
    let f = crate::fish::tests::fake(vec![
        ("GET /model?".to_owned(), 200, "application/json", crate::fish::tests::list(vec![crate::fish::tests::voice_item(crate::fish::tests::ID_A, "Ana")])),
        crate::fish::tests::tts_route(crate::fish::tests::two_chunk_stream()),
    ]);
    let plan = Plan::new(done_after(1, vec![
        pusher("voice.search", json!({"query": "Ana", "language": "es"})),
        pusher("variant.voiceover", json!({"variant": v, "voice": "Ana", "language": "es"})),
        pusher("variant.set_audio", json!({"variant": v, "music": {"file": "lofi/bed.mp3", "volume": 0.3}, "sfx": [{"file": "fx/whoosh.wav", "at": 2}], "captions": true})),
        pusher("variant.get", json!({"id": v})),
    ]));
    let (_, st) = chat(&e, "hacé la voz con la voz Ana, música de la carpeta lofi, un whoosh al segundo 2 y subtítulos", plan.clone());
    assert!(st.iter().all(|s| s["status"] == "done"), "{st:#?}");
    assert_eq!(st[0]["data"]["result"]["voices"][0]["title"], "Ana");
    assert_eq!(st[1]["data"]["command"], "variant.voiceover");
    assert_eq!(st[1]["data"]["result"]["voice"]["title"], "Ana");
    let want = json!({"voice": {"file": "voiceovers/para-de-scrollear-paso-uno-paso.mp3", "words_file": "voiceovers/para-de-scrollear-paso-uno-paso.words.json"},
        "music": {"file": "lofi/bed.mp3", "volume": 0.3}, "sfx": [{"file": "fx/whoosh.wav", "at": 2.0, "volume": 1.0}], "captions": true});
    assert_eq!(st[2]["data"]["result"]["audio"], want);
    assert_eq!(st[3]["data"]["result"]["audio"], want);
    assert_eq!(lock(&e.store).get_variant(v).unwrap().unwrap().audio, Some(want));
    assert!(e.lib.join("voiceovers/para-de-scrollear-paso-uno-paso.mp3").is_file());
    let tts = f.requests().into_iter().find(|r| r.starts_with("POST /v1/tts")).unwrap();
    assert!(tts.contains("Para de scrollear. Paso uno. Paso dos."), "the variant's own script is spoken: {tts}");
    assert!(!st[1]["data"].to_string().contains(crate::fish::tests::KEY));
    let prompt = plan.prompts.lock().unwrap()[0].clone();
    for want in ["the voice is chosen per request", "voice.search first", "Turn captions on only when the owner asks", "sound files of the media library", "· variant.voiceover ", "· voice.search ", "· variant.set_audio "] {
        assert!(prompt.contains(want), "{want}");
    }
    drop(f);
}

// ------------------------------------------------------- S5 (TikTok drafts) --

#[test]
fn a_draft_goes_through_the_confirmation_card_and_an_invalid_mode_is_refused_with_nothing_sent() {
    let e = env();
    let tt = tiktok_fake();
    let account = linked_tiktok(&e, &tt);
    let slot = {
        let s = lock(&e.store);
        let slot = s.add_slot(DEFAULT_WORKSPACE, &pusher_core::slots::NewSlot { account: "@cuenta".into(), at: 5, local_hour: 1, title: "t".into(), project_dir: e.base.clone(), output: e.base.join("x.mp4") }).unwrap();
        slot
    };
    let _ = account;
    // The catalog and the prompt tell the model about the mode.
    let text = crate::agent_commands::prompt_section();
    assert!(text.contains("mode?: direct|draft"), "{text}");
    // A draft (no privacy_level needed) only prepares a card that says it is a draft.
    let (_, st) = chat(&e, "quiero un sonido en tendencia", Plan::new(done_after(1, vec![pusher("slot.publish", json!({"id": slot, "mode": "draft"}))])));
    assert_eq!(st[0]["status"], "done", "{st:#?}");
    let summary = st[0]["data"]["pending"]["summary"].as_str().unwrap().to_owned();
    assert!(summary.contains("as a draft") && summary.contains(&format!("#{slot}")), "{summary}");
    // A mode that does not exist is refused before asking, and direct still needs its privacy.
    let bad = ["publish", "Draft", ""];
    let (_, st) = chat(&e, "sube", Plan::new(done_after(1, bad.iter().map(|m| pusher("slot.publish", json!({"id": slot, "privacy_level": "SELF_ONLY", "mode": m}))).collect())));
    for s in &st {
        assert!(s["status"] == "failed" && s["detail"].as_str().unwrap().contains("mode must be \"direct\" or \"draft\"") && s["data"].get("pending").is_none(), "{s}");
    }
    assert_eq!(call(&e, "slot.publish", json!({"id": slot, "mode": 5})).unwrap_err(), "mode must be \"direct\" or \"draft\".");
    assert_eq!(call(&e, "slot.publish", json!({"id": slot, "privacy_level": "SELF_ONLY", "mode": "inbox"})).unwrap_err(), "mode must be \"direct\" or \"draft\".");
    assert!(call(&e, "slot.publish", json!({"id": slot})).unwrap_err().contains("privacy_level must be a string"), "a direct post still needs the privacy choice");
    assert_eq!(call(&e, "publish.status", json!({"slot_id": slot})).unwrap()["status"], "none", "nothing started");
    // The stored consent keeps the mode only for drafts.
    assert_eq!(flow::parse_auto_publish(&json!({"privacy_level": "SELF_ONLY"})).unwrap().get("mode"), None);
    let d = flow::parse_auto_publish(&json!({"mode": "draft"})).unwrap();
    assert_eq!((d["mode"].as_str(), flow::post_mode(&d)), (Some("draft"), crate::publish::PostMode::Draft));
    assert!(flow::parse_auto_publish(&json!({"privacy_level": "SELF_ONLY", "mode": "x"})).is_err());
    // The card of an automatic draft says it goes to the inbox; an automatic post still says it posts by itself.
    let (_, st) = chat(&e, "auto", Plan::new(done_after(1, vec![
        pusher("slot.set_auto_publish", json!({"id": slot, "auto_publish": {"mode": "draft"}})),
        pusher("slot.set_auto_publish", json!({"id": slot, "auto_publish": {"privacy_level": "SELF_ONLY"}})),
    ])));
    let (draft, direct) = (st[0]["data"]["pending"]["summary"].as_str().unwrap(), st[1]["data"]["pending"]["summary"].as_str().unwrap());
    assert_eq!(draft, format!("Send slot #{slot} to its TikTok account's inbox as a draft when it is due (nothing is posted; the owner adds a sound and posts it in the app)"));
    assert_eq!(direct, format!("Let slot #{slot} post by itself when it is due"));
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(tt.seen.lock().unwrap().is_empty(), "nothing reached TikTok");
}

#[test]
fn earshot_rejects_output_overrides_and_invalid_inputs_before_running() {
    let e = env();
    for (body, reason) in [
        (json!({"description":"whoosh","output":"../x.wav"}),"unknown field"),
        (json!({"description":"--spec"}),"description"),
        (json!({"description":"whoosh","duration":99}),"duration"),
        (json!({"description":" "}),"description"),
    ] {
        let error = call(&e,"sound.create",body).unwrap_err();
        assert!(error.contains(reason),"{error}");
    }
    assert!(ls(&e.lib).is_empty());
}

#[test]
#[ignore = "requires the local Earshot CLI and ffprobe"]
fn earshot_real_local_sound_in_chat_becomes_a_playable_workspace_file() {
    let e = env();
    let plan = Plan::new(done_after(1,vec![pusher("sound.create",json!({"description":"a soft airy whoosh","duration":0.8}))]));
    let (_,rows) = chat(&e,"Create a whoosh",plan.clone());
    assert_eq!(rows[0]["status"],"done","{}",rows[0]["detail"]);
    let rel = rows[0]["data"]["result"]["file"].as_str().unwrap();
    let path = e.lib.join(rel);
    assert_eq!(rows[0]["data"]["paths"],json!([path]));
    assert!(path.is_file() && path.starts_with(&e.lib));
    assert_eq!(ls(&e.lib),[rel]);
    assert!(crate::compose::probe(&path).unwrap().has_audio);
    assert!(plan.prompts.lock().unwrap()[1].contains(rel));
}

#[test]
fn original_music_in_chat_is_a_workspace_wav_with_a_tempo_grid() {
    let e = env();
    assert!(call(&e,"music.create",json!({"duration":1.0,"bpm":999})).is_err());
    assert!(ls(&e.lib).is_empty());
    let plan = Plan::new(done_after(1,vec![pusher("music.create",json!({"mood":"orbit","duration":2.0,"bpm":120}))]));
    let (_,rows) = chat(&e,"Create music",plan.clone());
    assert_eq!(rows[0]["status"],"done","{}",rows[0]["detail"]);
    let result = &rows[0]["data"]["result"];
    let rel = result["file"].as_str().unwrap();
    let path = e.lib.join(rel);
    assert_eq!(rows[0]["data"]["paths"],json!([path]));
    assert_eq!(result["beat_seconds"],0.5);
    assert_eq!(ls(&e.lib),[rel]);
    assert_eq!(crate::compose::probe(&path).unwrap().duration,2.);
    let wav = std::fs::read(&path).unwrap();
    assert_eq!(&wav[..4],b"RIFF");
    assert!(wav[44..].iter().any(|v| *v>0));
    assert!(plan.prompts.lock().unwrap()[1].contains(rel));
}

#[test]
fn music_generation_is_bound_to_the_profile_and_waits_for_a_click() {
    let e = env();
    let request=json!({"provider":"lyria","prompt":"Soft piano","duration":5});
    let err=call(&e,"music.generate",request.clone()).unwrap_err();
    assert!(err.contains("Studio"),"{err}");
    let file=e.base.join("creative.json");
    std::fs::write(&file,r#"{"music":"lyria"}"#).unwrap();
    let (_,rows)=chat(&e,"Compose",Plan::new(done_after(1,vec![pusher("music.generate",request)])));
    assert!(rows[0]["data"]["pending"]["summary"].as_str().unwrap().contains("Soft piano"));
    std::fs::write(&file,r#"{"music":"musicgen"}"#).unwrap();
    assert!(confirm(&e,&pending_id(&rows[0])).unwrap_err().contains("Studio"));
    assert!(ls(&e.lib).is_empty());
}

#[test]
fn external_catalogs_require_workspace_opt_in_and_import_confirmation() {
    let e = env();
    let id = "12345678-9abc-def0-1234-56789abcdef0";
    for (name,args) in [
        ("openverse.search",json!({"query":"ocean"})),
        ("openverse.import",json!({"id":id})),
        ("catalog.search",json!({"query":"typography","online":true})),
        ("catalog.fetch",json!({"kind":"component","name":"text-state-swap"})),
    ] {
        assert!(call(&e,name,args).unwrap_err().contains("Studio"));
    }
    std::fs::write(e.base.join("creative.json"),r#"{"catalogs":"online"}"#).unwrap();
    let (_,rows)=chat(&e,"Import",Plan::new(done_after(1,vec![pusher("openverse.import",json!({"id":id}))])));
    assert!(rows[0]["data"]["pending"]["summary"].as_str().unwrap().contains(id));
    std::fs::write(e.base.join("creative.json"),"{}").unwrap();
    assert!(confirm(&e,&pending_id(&rows[0])).unwrap_err().contains("Studio"));
    assert!(ls(&e.lib).is_empty());
}

#[test]
fn public_footage_needs_opt_in_and_a_separate_bound_approval() {
    let e=env();
    let args=json!({"id":"abc_123-AZ9","start":12,"duration":7});
    assert!(call(&e,"youtube.search",json!({"query":"posing"})).unwrap_err().contains("Studio"));
    assert!(call(&e,"youtube.import",args.clone()).unwrap_err().contains("Studio"));
    let config=e.base.join("creative.json");
    std::fs::write(&config,r#"{"youtube":"anonymous"}"#).unwrap();
    for bad in [json!({"id":"../bad","duration":3}),json!({"id":"abc_123-AZ9","duration":65}),json!({"id":"abc_123-AZ9","duration":7,"cookies":"browser"})] {
        assert!(call(&e,"youtube.import",bad).is_err());
    }
    assert!(call(&e,"youtube.import",args.clone()).unwrap_err().contains("confirm"));
    let (_,rows)=chat(&e,"Import",Plan::new(done_after(1,vec![pusher("youtube.import",args)])));
    let summary=rows[0]["data"]["pending"]["summary"].as_str().unwrap();
    assert!(summary.contains("abc_123-AZ9") && summary.contains("12") && summary.contains("19"),"{summary}");
    assert!(ls(&e.lib).is_empty());
    std::fs::write(&config,"{}").unwrap();
    assert!(confirm(&e,&pending_id(&rows[0])).unwrap_err().contains("Studio"));
    assert!(ls(&e.lib).is_empty());
}

#[test]
fn s17_the_agent_moves_missed_posts_at_once_but_keeping_auto_publish_waits_for_the_owner() {
    let e = env();
    let missed = |title: &str| {
        let st = lock(&e.store);
        let a = st.account_by_handle("@missed").unwrap().map(|a| a.id).unwrap_or_else(|| {
            let id = st.add_account("@missed", "", 0, 1).unwrap();
            st.link_account(DEFAULT_WORKSPACE, id).unwrap();
            id
        });
        let new = pusher_core::slots::NewSlot { account: "@missed".into(), at: 1_000_000, local_hour: 3, title: title.into(), project_dir: format!("/p/{title}").into(), output: format!("/nowhere/{title}.mp4").into() };
        let id = st.add_slot(DEFAULT_WORKSPACE, &new).unwrap();
        st.set_slot_account(id, a).unwrap();
        st.set_slot_auto_publish(id, Some(&json!({"privacy_level": "SELF_ONLY"}))).unwrap();
        st.transition_slot(id, pusher_core::slots::SlotState::Missed, None).unwrap();
        id
    };
    let slot = |id: i64| {
        let st = lock(&e.store);
        (st.get_slot(id).unwrap().unwrap().state.as_str(), st.slot_auto_publish(id).unwrap().is_some())
    };
    let (one, two) = (missed("one"), missed("two"));
    let later = crate::scheduler::unix_now() + 3 * 86_400;
    let (_, st) = chat(&e, "qué se perdió", Plan::new(done_after(1, vec![pusher("attention.list", json!({})), pusher("missed.plan", json!({}))])));
    assert!(st.iter().all(|s| s["status"] == "done" && s["data"]["pending"].is_null()), "{st:#?}");
    let (_, st) = chat(&e, "muévelo", Plan::new(done_after(1, vec![pusher("missed.apply", json!({"moves": [{"slot_id": one, "at": later}]}))])));
    assert_eq!((st[0]["status"].as_str(), &st[0]["data"]["result"]), (Some("done"), &json!({"moved": 1})), "{st:#?}");
    assert_eq!(slot(one), ("planned", false));

    let keep = json!({"moves": [{"slot_id": two, "at": later + 7200}], "keep_auto_publish": true});
    let (_, st) = chat(&e, "muévelo y que salga solo", Plan::new(done_after(1, vec![pusher("missed.apply", keep)])));
    assert_eq!(st[0]["data"]["pending"]["state"], "waiting", "{st:#?}");
    assert!(st[0]["data"]["pending"]["summary"].as_str().unwrap().contains("by itself"), "{st:#?}");
    assert_eq!(slot(two), ("missed", true), "nothing moved yet");
    assert_eq!(confirm(&e, &pending_id(&st[0])).unwrap()["result"], json!({"moved": 1}));
    assert_eq!(slot(two), ("planned", true));

    // A move that cannot be applied is refused before the owner is asked.
    let bad = json!({"moves": [{"slot_id": one, "at": later}], "keep_auto_publish": true});
    let (_, st) = chat(&e, "otra vez", Plan::new(done_after(1, vec![pusher("missed.apply", bad)])));
    assert_eq!(st[0]["status"], "failed", "{st:#?}");
    assert!(st[0]["data"]["pending"].is_null());
}
