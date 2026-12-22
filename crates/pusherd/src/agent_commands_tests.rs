//! The generic `pusher` tool: the owner's examples (S1-S4) as scripted agent plans against fakes
//! (OpenAI Images, TikTok, a still engine), the deny list, the gates and the RPCs behind them.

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
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).as_bytes());
        }
    });
    Fake { port, seen, stop }
}

fn openai_fake() -> Fake {
    serve(|_, body| {
        let n = body["n"].as_u64().unwrap_or(1);
        json!({"data": (0..n).map(|_| json!({"b64_json": "aGVsbG8="})).collect::<Vec<_>>()}).to_string()
    })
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
    openai: Fake,
    store: Shared,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Env {
    fn drop(&mut self) {
        *crate::openai::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *crate::still::TEST_ENGINE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        crate::tiktok::set_endpoints(None);
        crate::publish::POLL_MS.store(5000, Ordering::Relaxed);
        LONG_WAIT_SECS.store(crate::agent_commands::DEFAULT_LONG_WAIT_SECS, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// A data directory with a library, an OpenAI fake with a saved key, a Photos creator model and a fake still engine.
fn env_with(delay_ms: u64) -> Env {
    let guard = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = scratch("cmd");
    flow::set_data_dir(base.clone());
    let lib = base.join("media");
    std::fs::create_dir_all(&lib).unwrap();
    let openai = openai_fake();
    *crate::openai::TEST_BASE.lock().unwrap() = Some(format!("http://127.0.0.1:{}", openai.port));
    crate::openai::set_key(&base, "sk-test-SECRET-123").unwrap();
    let engine = Arc::new(FakeEngine { delay_ms, ..Default::default() });
    *crate::still::TEST_ENGINE.lock().unwrap() = Some(engine.clone());
    let store = store();
    lock(&store).set_assignment(&Assignment { role: Role::PhotosCreator, provider: Provider::Openai, model: "gpt-image-2.6-flare".into() }).unwrap();
    Env { base, lib, engine, openai, store, _guard: guard }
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
    let mut c = ctx(&e.store, Script::new(vec![act("x", vec![])]), &e.base, ok_check());
    c.runner = plan;
    c.message = message.into();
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
    // S1: two requests of three photos to the Images API with the assigned model, saved as PNG in the folder.
    let seen = e.openai.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].0.starts_with("POST /v1/images/generations"));
    assert_eq!((seen[0].1["model"].as_str(), seen[0].1["n"].as_u64(), seen[0].1["size"].as_str(), seen[0].1["output_format"].as_str()), (Some("gpt-image-2.6-flare"), Some(3), Some("1024x1536"), Some("png")));
    assert_eq!(seen[1].1["size"], "1024x1024");
    let made = ls(&e.lib.join("fitness-img"));
    assert_eq!(made.len(), 6, "{made:?}");
    assert!(made.iter().all(|n| n.ends_with(".png")));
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
fn photos_are_refused_clearly_without_a_model_or_a_key_and_nothing_is_requested_or_created() {
    let mut e = env();
    e.store = store(); // a store where no model is assigned to the Photos creator
    let args = json!({"description": "algo", "count": 2, "folder": "nuevas"});
    let (_, st) = chat(&e, "hazme fotos", Plan::new(done_after(1, vec![pusher("photos.create", args.clone())])));
    assert_eq!(st[0]["status"], "failed");
    assert!(st[0]["detail"].as_str().unwrap().contains("No model is assigned to Photos creator. Choose one in Models."), "{}", st[0]["detail"]);
    lock(&e.store).set_assignment(&Assignment { role: Role::PhotosCreator, provider: Provider::Openai, model: "gpt-image-2.6-flare".into() }).unwrap();
    crate::openai::clear_key(&e.base).unwrap();
    let (_, st) = chat(&e, "hazme fotos", Plan::new(done_after(1, vec![pusher("photos.create", args)])));
    assert!(st[0]["detail"].as_str().unwrap().contains("No OpenAI API key is saved"), "{}", st[0]["detail"]);
    assert!(e.openai.seen.lock().unwrap().is_empty());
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

#[test]
fn emptying_the_trash_runs_only_when_the_owner_asks_for_it() {
    let e = env();
    std::fs::write(e.lib.join("x.png"), b"x").unwrap();
    let step = |msg: &str| chat(&e, msg, Plan::new(done_after(1, vec![pusher("library.empty_trash", json!({}))]))).1.remove(0);
    call(&e, "library.delete", json!({"path": "x.png"})).unwrap();
    let refused = step("borra x.png");
    assert_eq!(refused["status"], "failed");
    assert!(refused["detail"].as_str().unwrap().contains("the owner's message did not ask for that"), "{}", refused["detail"]);
    assert_eq!(call(&e, "library.trash_list", json!({})).unwrap()["items"].as_array().unwrap().len(), 1, "still recoverable");
    let ok = step("vacía la papelera");
    assert_eq!((ok["status"].as_str(), ok["data"]["result"]["removed"].as_u64()), (Some("done"), Some(1)));
    assert_eq!(call(&e, "library.trash_list", json!({})).unwrap()["items"], json!([]));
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

#[test]
fn the_carousel_is_refused_with_the_domain_message_until_the_photo_address_is_set_then_it_posts() {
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
    // No photo address yet: the readiness words, and nothing reached TikTok.
    let (_, st) = chat(&e, message, Plan::new(done_after(1, vec![pusher("publish.photos", post.clone())])));
    assert_eq!(st[0]["status"], "failed");
    assert!(st[0]["detail"].as_str().unwrap().contains(crate::tiktok_photo::PHOTO_DOMAIN_MESSAGE), "{}", st[0]["detail"]);
    assert!(tt.seen.lock().unwrap().is_empty(), "nothing was sent");
    // The owner gives the verified address from the chat; the same request now posts.
    let addr = json!({"id": account, "photo_base_url": "https://photos.example.com/pusher", "photo_port": free_port()});
    let (_, st) = chat(&e, message, Plan::new(done_after(1, vec![pusher("account.set_oauth", addr), pusher("publish.photos", post)])));
    assert_eq!((st[0]["status"].as_str(), st[1]["status"].as_str()), (Some("done"), Some("done")), "{st:#?}");
    let job = st[1]["data"]["result"]["job"].as_i64().unwrap();
    let done = wait_for_post(&e, job);
    assert_eq!((done["state"].as_str(), done["publish_id"].as_str(), done["post_ids"].clone()), (Some("done"), Some("p_pub_url~v2-1.77"), json!([7_300_000_000_000_000_001i64])), "{done}");
    let seen = tt.seen.lock().unwrap().clone();
    let init = seen.iter().find(|(l, _)| l.starts_with("POST /v2/post/publish/content/init/")).expect("TikTok was asked to start the post");
    assert_eq!((init.1["media_type"].as_str(), init.1["post_info"]["privacy_level"].as_str(), init.1["source_info"]["photo_images"].as_array().unwrap().len()), (Some("PHOTO"), Some("SELF_ONLY"), 3));
    assert!(init.1["source_info"]["photo_images"][0].as_str().unwrap().starts_with("https://photos.example.com/pusher/"));
    // The saved keys kept the address; the chat can read the post's state through the agent too.
    let keys = crate::net::oauth_config(account).unwrap();
    assert_eq!((keys["photo_base_url"].as_str(), keys["client_key"].as_str()), (Some("https://photos.example.com/pusher"), Some("K")));
    let (_, st) = chat(&e, "como va el post de tiktok", Plan::new(done_after(1, vec![pusher("publish.photos_status", json!({"job": job}))])));
    assert_eq!(st[0]["data"]["result"]["state"], "done");
}

#[test]
fn posting_needs_the_owner_to_ask_for_it_and_a_png_or_a_missing_privacy_is_refused() {
    let e = env();
    let tt = tiktok_fake();
    let account = linked_tiktok(&e, &tt);
    ffmpeg_image(&e.lib.join("a.png"), 100, 100);
    let post = json!({"account_id": account, "photos": ["a.png"], "privacy_level": "SELF_ONLY"});
    let (_, st) = chat(&e, "hazme una foto de un gato", Plan::new(done_after(1, vec![pusher("publish.photos", post.clone()), pusher("slot.publish", json!({"id": 1, "privacy_level": "SELF_ONLY"}))])));
    assert!(st.iter().all(|s| s["status"] == "failed" && s["detail"].as_str().unwrap().contains("did not ask")), "{st:#?}");
    let (_, st) = chat(&e, "sube a tiktok la foto", Plan::new(done_after(1, vec![pusher("publish.photos", post), pusher("publish.photos", json!({"account_id": account, "photos": ["a.png"]}))])));
    assert!(st[0]["detail"].as_str().unwrap().contains("a.png is not a JPEG or WebP photo") || st[0]["detail"].as_str().unwrap().contains("photo"), "{}", st[0]["detail"]);
    assert!(st[1]["detail"].as_str().unwrap().contains("privacy_level must be a string"), "{}", st[1]["detail"]);
    assert!(tt.seen.lock().unwrap().is_empty());
    // auto_publish is a way of posting too.
    let (_, st) = chat(&e, "programa la variante", Plan::new(done_after(1, vec![pusher("variant.schedule", json!({"id": 1, "account_id": account, "at": 1, "local_hour": 10, "auto_publish": {"privacy_level": "SELF_ONLY"}}))])));
    assert!(st[0]["detail"].as_str().unwrap().contains("auto_publish"), "{}", st[0]["detail"]);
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
    assert!(st[0]["detail"].as_str().unwrap().contains("the owner types API keys in Models"));
    assert!(crate::openai::has_key(&e.base) && std::fs::read_to_string(e.base.join("openai/key")).unwrap().trim() == "sk-test-SECRET-123", "the key was neither replaced nor removed");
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
    assert!(prompt.contains("library.empty_trash") && prompt.contains("only when the owner's message asks"));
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
