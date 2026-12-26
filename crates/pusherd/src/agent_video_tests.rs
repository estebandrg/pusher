//! `create_video` with library assets and an audio plan, through the scripted agent and the fake Fish server.

use super::tests::*;
use super::*;
use crate::fish::tests::{ID_A, KEY, Route, fake, list, tts_route, two_chunk_stream, voice_item};
use crate::store::DEFAULT_WORKSPACE;
use std::sync::atomic::Ordering;

const PLAIN_PAGE: &str = r##"<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=1080, height=1920" />
    <script src="https://cdn.jsdelivr.net/npm/gsap@3.15.0/dist/gsap.min.js"></script>
    <style>
      * { margin: 0; padding: 0; box-sizing: border-box; }
      html, body { margin: 0; width: 1080px; height: 1920px; overflow: hidden; background: #0b0610; }
      #root { position: relative; width: 100%; height: 100%; overflow: hidden; font-family: sans-serif; background: #0b0610; }
#dot{position:absolute;left:440px;top:860px;width:200px;height:200px;border-radius:50%;background:#ff4fa3}
    </style>
  </head>
  <body>
    <div id="root" data-composition-id="main" data-start="0" data-duration="2" data-width="1080" data-height="1920">
<div id="dot" class="clip" data-start="0" data-duration="2" data-track-index="0"></div>
    </div>
    <script>
      window.__timelines = window.__timelines || {};
      const tl = gsap.timeline({ paused: true });
      {
tl.fromTo('#dot', {scale: 0.1}, {scale: 4, duration: 2}, 0);
      }
      tl.set({}, {}, 2);
      window.__timelines["main"] = tl;
      tl.seek(0);
    </script>
  </body>
</html>
"##;

fn circle() -> Value {
    json!({"title": "Circle", "duration": 2, "html": "<div id=\"dot\" class=\"clip\" data-start=\"0\" data-duration=\"2\" data-track-index=\"0\"></div>",
           "css": "#dot{position:absolute;left:440px;top:860px;width:200px;height:200px;border-radius:50%;background:#ff4fa3}",
           "script": "tl.fromTo('#dot', {scale: 0.1}, {scale: 4, duration: 2}, 0);"})
}

fn with(mut v: Value, extra: Value) -> Value {
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn voice_routes() -> Vec<Route> {
    vec![("GET /model?".to_owned(), 200, "application/json", list(vec![voice_item(ID_A, "Ana")])), tts_route(two_chunk_stream())]
}

/// A quiet 8 kHz mono wav of `secs` seconds: a real sound file for ffprobe.
fn wav(secs: u32) -> Vec<u8> {
    let n = 8000 * secs;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + n).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&8u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&n.to_le_bytes());
    b.extend(std::iter::repeat_n(128u8, n as usize));
    b
}

/// Fish's fake audio is not a real mp3: a voice file is "probed" through its words sidecar.
fn probe_by_sidecar() -> Box<dyn Fn(&Path) -> Result<crate::compose::Probe, String> + Send + Sync> {
    Box::new(|p| {
        if p.extension().is_some_and(|e| e == "mp3") {
            if let Ok(t) = std::fs::read_to_string(p.with_extension("words.json")) {
                let duration = pusher_core::audio::parse_sidecar(&t)?.0;
                return Ok(crate::compose::Probe { kind: crate::compose::Kind::Audio, extension: "mp3".into(), duration, has_audio: true });
            }
        }
        crate::compose::probe(p)
    })
}

struct World {
    s: Shared,
    base: PathBuf,
    lib: PathBuf,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn world(tag: &str) -> World {
    let serial = crate::tiktok::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let base = scratch(tag);
    flow::set_data_dir(base.clone());
    let lib = base.join("media");
    std::fs::create_dir_all(&lib).unwrap();
    crate::fish::set_key(&base, KEY).unwrap();
    World { s: store(), base, lib, _serial: serial }
}

fn put(w: &World, rel: &str, bytes: &[u8]) {
    let p = w.lib.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

const SIDECAR: &str = r#"{"duration": 2.0, "words": [{"text": "Hola", "start": 0.1, "end": 0.5}, {"text": "mundo", "start": 0.6, "end": 1.2}]}"#;

/// One create_video action run through the loop; the first prompt and the video step come back.
fn run_video(w: &World, args: Value) -> (Ctx, Value, Arc<Script>) {
    let r = Script::new(vec![act("Creo", vec![("create_video", args)]), act("Listo", vec![])]);
    let mut c = ctx(&w.s, r.clone(), &w.base, ok_check());
    c.probe = probe_by_sidecar();
    run(&c);
    let step = steps(&c).into_iter().find(|x| x["tool"] == "create_video").unwrap();
    (c, step, r)
}

fn index_of(c: &Ctx) -> String {
    std::fs::read_to_string(c.videos_base.join("agent-videos").join(format!("job-{}-1", c.job)).join("index.html")).unwrap()
}

fn nothing_rendered(w: &World, c: &Ctx) {
    assert!(!c.videos_base.join("agent-videos").join(format!("job-{}-1", c.job)).exists(), "no project was written");
    assert!(lock(&w.s).claim_next().unwrap().is_none(), "nothing was queued");
}

// ------------------------------------------------------------------ pins --

#[test]
fn a_video_without_audio_or_assets_is_the_same_page_as_before() {
    let w = world("pin");
    let (c, step, _) = run_video(&w, circle());
    assert_eq!(step["status"], "done");
    assert_eq!(index_of(&c), PLAIN_PAGE);
    assert!(step["data"]["audio"].is_null() && step["data"]["assets"].is_null() && step["data"]["requested_duration"].is_null());
    assert!(!c.videos_base.join("agent-videos").join(format!("job-{}-1", c.job)).join("assets").exists());
}

// ----------------------------------------------------------------- voice --

#[test]
fn a_voice_made_from_text_is_saved_in_the_library_and_lengthens_the_video() {
    let w = world("voice");
    let f = fake(voice_routes());
    let args = with(circle(), json!({"audio": {"voice": {"text": "Hola mundo, adiós.", "voice": "ana", "language": "es"}}}));
    let (c, step, _) = run_video(&w, args);
    assert_eq!(step["status"], "done", "{step}");
    let tts: Vec<String> = f.requests().into_iter().filter(|r| r.starts_with("POST /v1/tts")).collect();
    assert_eq!(tts.len(), 1, "Fish is called once");
    assert!(w.lib.join("voiceovers/hola-mundo-adios.mp3").is_file() && w.lib.join("voiceovers/hola-mundo-adios.words.json").is_file());
    let html = index_of(&c);
    // The voice (1.7 s) plus the 0.6 s tail is longer than the 2 s asked: the page, the timeline and the card all say 2.3.
    assert!(html.contains("<audio id=\"voice\" class=\"clip\" src=\"assets/voice.mp3\" data-start=\"0\" data-duration=\"1.7\""), "{html}");
    assert!(html.contains("data-composition-id=\"main\" data-start=\"0\" data-duration=\"2.3\"") && html.contains("tl.set({}, {}, 2.3);"), "{html}");
    assert!(html.contains(" data-pusher-audio-plan=\"true\">") && !html.contains("class=\"caption"), "{html}");
    let dir = c.videos_base.join("agent-videos").join(format!("job-{}-1", c.job));
    assert!(dir.join("assets/voice.mp3").is_file());
    let d = &step["data"];
    assert_eq!((d["duration"].as_f64(), d["requested_duration"].as_f64()), (Some(2.3), Some(2.0)));
    assert_eq!((d["voice"]["title"].as_str(), d["voice"]["id"].as_str(), d["voice"]["file"].as_str()), (Some("Ana"), Some(ID_A), Some("voiceovers/hola-mundo-adios.mp3")));
    assert_eq!(d["voice"]["duration"].as_f64(), Some(1.7));
    drop(f);
}

#[test]
fn a_voice_shorter_than_the_request_keeps_the_requested_length() {
    let w = world("short");
    let f = fake(voice_routes());
    let args = with(circle(), json!({"duration": 5, "audio": {"voice": {"text": "Hola mundo, adiós.", "voice": ID_A}}}));
    let (c, step, _) = run_video(&w, args);
    assert_eq!(step["status"], "done", "{step}");
    let html = index_of(&c);
    assert!(html.contains("data-duration=\"5\" data-width") && html.contains("tl.set({}, {}, 5);"), "{html}");
    assert!(step["data"]["requested_duration"].is_null() && step["data"]["duration"].as_f64() == Some(5.0));
    drop(f);
}

#[test]
fn library_music_effects_captions_and_a_library_voice_become_the_expected_tags() {
    let w = world("mix");
    put(&w, "voz/hola.mp3", b"x");
    put(&w, "voz/hola.words.json", SIDECAR.as_bytes());
    put(&w, "lofi/bed.wav", &wav(10));
    put(&w, "fx/whoosh.wav", &wav(1));
    let args = with(circle(), json!({"duration": 4, "audio": {
        "voice": {"file": "voz/hola.mp3"}, "music": {"file": "lofi/bed.wav", "volume": 0.4}, "sfx": [{"file": "fx/whoosh.wav", "at": 1, "volume": 0.8}], "captions": true}}));
    let (c, step, _) = run_video(&w, args);
    assert_eq!(step["status"], "done", "{step}");
    let html = index_of(&c);
    for tag in [
        "<audio id=\"music\" class=\"clip\" src=\"assets/music.wav\" data-start=\"0\" data-duration=\"4\" data-track-index=\"5\" data-volume=\"0.4\"",
        "data-automation='",
        "<audio id=\"voice\" class=\"clip\" src=\"assets/voice.mp3\"",
        "<audio id=\"sfx0\" class=\"clip\" src=\"assets/sfx-1.wav\" data-start=\"1\" data-duration=\"1\" data-track-index=\"7\" data-volume=\"0.8\"",
        "<div id=\"pusher-caption-0\" class=\"pusher-caption clip\"",
        "#root > .pusher-caption { position: absolute;",
        " data-pusher-audio-plan=\"true\">",
    ] {
        assert!(html.contains(tag), "{tag}\n{html}");
    }
    assert_eq!(step["data"]["voice"]["file"], "voz/hola.mp3");
    assert!(step["data"]["voice"]["title"].is_null() && step["data"]["audio"]["captions"] == json!(true));
    let dir = c.videos_base.join("agent-videos").join(format!("job-{}-1", c.job)).join("assets");
    for f in ["voice.mp3", "music.wav", "sfx-1.wav"] {
        assert!(dir.join(f).is_file(), "{f}");
    }
}

#[test]
fn motion_targets_cannot_capture_automatic_captions() {
    let w = world("caption-layer");
    put(&w, "voice.mp3", b"x");
    put(&w, "voice.words.json", SIDECAR.as_bytes());
    let args = with(circle(), json!({
        "html": "<svg class='clip' data-start='0' data-duration='2' data-track-index='30'><g id='c0'/></svg>",
        "css": ".caption { opacity: 0 }",
        "script": "tl.fromTo('#c0', {y:-900}, {y:60,duration:0.35}, 1);",
        "audio": {"voice":{"file":"voice.mp3"}, "captions":true}
    }));
    let (ctx, step, _) = run_video(&w, args);
    assert_eq!(step["status"], "done", "{step}");
    let page = index_of(&ctx);
    assert!(page.contains("<g id='c0'/>") && page.contains("tl.fromTo('#c0'"));
    assert!(!page.contains("id=\"c0\"") && !page.contains("class=\"caption clip\""));
    assert!(page.contains("id=\"pusher-caption-0\" class=\"pusher-caption clip\""));
    assert!(page.contains("#root > .pusher-caption { position: absolute; z-index: 10000;"));
    assert!(page.contains("data-track-index=\"100\">Hola mundo</div>"));
    assert!(!page.contains("data-layout-allow-occlusion"));
}

#[test]
fn a_bad_audio_request_is_refused_before_fish_is_called_and_nothing_is_rendered() {
    let w = world("bad");
    put(&w, "voz/hola.mp3", b"x");
    put(&w, "docs/notes.txt", b"x");
    let outside = w.base.join("secret.wav");
    std::fs::write(&outside, wav(1)).unwrap();
    std::os::unix::fs::symlink(&outside, w.lib.join("link.wav")).unwrap();
    let say = json!({"text": "Hola mundo", "voice": "ana"});
    let cases = [
        (json!({"music": {"file": "../secret.wav"}, "voice": say}), "must be a name inside the media library"),
        (json!({"music": {"file": "nope/bed.wav"}, "voice": say}), "was not found in the media library"),
        (json!({"music": {"file": "link.wav"}, "voice": say}), "is not a plain file"),
        (json!({"music": {"file": "docs/notes.txt"}, "voice": say}), "is not a sound file"),
        (json!({"sfx": [{"file": "fx/none.wav", "at": 1}], "voice": say}), "was not found in the media library"),
        (json!({"voice": {"file": "voz/hola.mp3"}}), "has no word timings"),
        (json!({"captions": true}), "Captions need a voice"),
        (json!({"voice": {"text": "x", "voice": "ana", "bogus": 1}}), "unknown field"),
        (json!({"bogus": 1}), "unknown field"),
    ];
    for (audio, why) in cases {
        let f = fake(voice_routes());
        let (c, step, _) = run_video(&w, with(circle(), json!({"audio": audio.clone()})));
        assert_eq!(step["status"], "failed", "{audio}");
        assert!(step["detail"].as_str().unwrap().contains(why), "{audio}: {}", step["detail"]);
        assert!(f.requests().is_empty(), "{audio}: Fish was not called");
        nothing_rendered(&w, &c);
        drop(f);
    }
    assert!(!w.lib.join("voiceovers").exists());
}

#[test]
fn a_fish_failure_comes_back_as_a_tool_error_and_renders_nothing() {
    let w = world("402");
    let args = with(circle(), json!({"audio": {"voice": {"text": "Hola mundo", "voice": ID_A}}}));
    let f = fake(vec![("POST /v1/tts".to_owned(), 402, "application/json", r#"{"status":402,"message":"Payment Required"}"#.to_owned())]);
    let (c, step, r) = run_video(&w, args.clone());
    assert_eq!(step["status"], "failed");
    let why = step["detail"].as_str().unwrap();
    assert!(why.contains("The voice could not be made, so no video was created") && why.contains("no API credit"), "{why}");
    assert!(!why.contains(KEY));
    assert!(r.prompts.lock().unwrap()[1].contains("no API credit"), "the model sees why");
    nothing_rendered(&w, &c);
    drop(f);
    // An unknown name lists the close titles; no key says where to add it.
    let f = fake(voice_routes());
    let (c, step, _) = run_video(&w, with(circle(), json!({"audio": {"voice": {"text": "Hola", "voice": "An"}}})));
    assert_eq!(step["status"], "failed");
    assert!(step["detail"].as_str().unwrap().contains("Ana"), "{}", step["detail"]);
    nothing_rendered(&w, &c);
    drop(f);
    crate::fish::clear_key(&w.base).unwrap();
    let (c, step, _) = run_video(&w, args);
    assert!(step["detail"].as_str().unwrap().contains("No Fish Audio API key"), "{}", step["detail"]);
    nothing_rendered(&w, &c);
}

#[test]
fn a_voice_too_long_for_a_post_is_refused_and_says_where_the_voice_was_saved() {
    let w = world("long");
    put(&w, "voz/largo.mp3", b"x");
    put(&w, "voz/largo.words.json", br#"{"duration": 59.9, "words": [{"text": "Hola", "start": 0.1, "end": 0.5}]}"#);
    let (c, step, _) = run_video(&w, with(circle(), json!({"audio": {"voice": {"file": "voz/largo.mp3"}}})));
    assert_eq!(step["status"], "failed");
    assert!(step["detail"].as_str().unwrap().contains("too long"), "{}", step["detail"]);
    nothing_rendered(&w, &c);
}

// ----------------------------------------------------------------- assets --

#[test]
fn library_files_are_copied_as_assets_and_the_page_uses_them_by_name() {
    let w = world("assets");
    put(&w, "photos/Neon Girl!.PNG", b"png");
    put(&w, "photos/neon-girl.png", b"other");
    let page = json!({"html": "<img id=\"p\" class=\"clip\" src=\"assets/neon-girl.png\" data-start=\"0\" data-duration=\"2\" data-track-index=\"0\"><img id=\"q\" class=\"clip\" src=\"assets/neon-girl-2.png\" data-start=\"0\" data-duration=\"2\" data-track-index=\"1\">"});
    let (c, step, _) = run_video(&w, with(circle(), with(page, json!({"assets": ["photos/Neon Girl!.PNG", "photos/neon-girl.png", "photos/neon-girl.png"]}))));
    assert_eq!(step["status"], "done", "{step}");
    let dir = c.videos_base.join("agent-videos").join(format!("job-{}-1", c.job));
    assert_eq!(std::fs::read(dir.join("assets/neon-girl.png")).unwrap(), b"png");
    assert_eq!(std::fs::read(dir.join("assets/neon-girl-2.png")).unwrap(), b"other");
    assert_eq!(step["data"]["assets"], json!([
        {"library": "photos/Neon Girl!.PNG", "name": "assets/neon-girl.png"},
        {"library": "photos/neon-girl.png", "name": "assets/neon-girl-2.png"}]));
    assert!(index_of(&c).contains("src=\"assets/neon-girl.png\""));
}

#[test]
fn assets_outside_the_library_and_pages_naming_other_files_are_refused() {
    let w = world("assetsbad");
    put(&w, "photos/a.png", b"png");
    put(&w, ".trash/b.png", b"png");
    put(&w, "docs/n.txt", b"x");
    let outside = w.base.join("secret.png");
    std::fs::write(&outside, b"x").unwrap();
    std::os::unix::fs::symlink(&outside, w.lib.join("photos/link.png")).unwrap();
    let img = |src: &str| json!({"html": format!("<img class=\"clip\" src=\"{src}\" data-start=\"0\" data-duration=\"2\" data-track-index=\"0\">")});
    let cases = [
        (json!({"assets": ["../secret.png"]}), "must be a name inside the media library"),
        (json!({"assets": [".trash/b.png"]}), "must be a name inside the media library"),
        (json!({"assets": ["/etc/passwd"]}), "must be a name inside the media library"),
        (json!({"assets": ["photos/link.png"]}), "is not a plain file"),
        (json!({"assets": ["photos/missing.png"]}), "was not found"),
        (json!({"assets": ["docs/n.txt"]}), "is not an image, video or sound file"),
        (json!({"assets": "photos/a.png"}), "assets must be a list"),
        (with(img("assets/other.png"), json!({"assets": ["photos/a.png"]})), "assets/other.png, which is not one of the video's files. Available: a.png"),
        (img("file:///etc/passwd"), "names a local file"),
        (img("/etc/passwd"), "names a local file"),
        (img("../secret.png"), "names a local file"),
    ];
    for (extra, why) in cases {
        let (c, step, _) = run_video(&w, with(circle(), with(extra.clone(), json!({}))));
        assert_eq!(step["status"], "failed", "{extra}");
        assert!(step["detail"].as_str().unwrap().contains(why), "{extra}: {}", step["detail"]);
        nothing_rendered(&w, &c);
    }
}

// ---------------------------------------------------------------- measured --

fn rendered_by_a_worker(w: &World, outcome: Result<(), &'static str>) -> std::thread::JoinHandle<()> {
    let s = w.s.clone();
    std::thread::spawn(move || {
        for _ in 0..500 {
            let claimed = lock(&s).claim_next().unwrap();
            if let Some((id, _)) = claimed {
                match outcome {
                    Ok(()) => lock(&s).mark_ready(id).unwrap(),
                    Err(e) => lock(&s).mark_failed(id, e).unwrap(),
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    })
}

#[test]
fn the_result_reports_what_the_rendered_file_really_holds() {
    let w = world("measured");
    let worker = rendered_by_a_worker(&w, Ok(()));
    let r = Script::new(vec![act("Creo", vec![("create_video", circle())]), act("Listo", vec![])]);
    let mut c = ctx(&w.s, r.clone(), &w.base, ok_check());
    c.render_wait = std::time::Duration::from_secs(10);
    c.measure = Box::new(|p| {
        assert!(p.to_string_lossy().ends_with("agent-1-1.mp4") || p.extension().is_some_and(|e| e == "mp4"));
        Ok(json!({"duration": 7.4, "width": 1080, "height": 1920, "has_audio": true, "size_bytes": 1234}))
    });
    run(&c);
    worker.join().unwrap();
    let step = steps(&c).into_iter().find(|x| x["tool"] == "create_video").unwrap();
    assert_eq!((step["status"].as_str(), step["data"]["render_state"].as_str()), (Some("done"), Some("ready")));
    assert_eq!(step["data"]["measured"], json!({"duration": 7.4, "width": 1080, "height": 1920, "has_audio": true, "size_bytes": 1234}));
    assert_eq!(step["detail"], "Rendered: 7.4 s, 1080x1920, with sound");
    assert!(r.prompts.lock().unwrap()[1].contains("\"has_audio\":true") && r.prompts.lock().unwrap()[1].contains("\"duration\":7.4"), "the model sees the measured facts");
}

#[test]
fn a_failed_render_comes_back_to_the_model_as_a_tool_error() {
    let w = world("renderfail");
    let worker = rendered_by_a_worker(&w, Err("the render has no audio stream"));
    let r = Script::new(vec![act("Creo", vec![("create_video", circle())]), act("Listo", vec![])]);
    let mut c = ctx(&w.s, r.clone(), &w.base, ok_check());
    c.render_wait = std::time::Duration::from_secs(10);
    run(&c);
    worker.join().unwrap();
    let step = steps(&c).into_iter().find(|x| x["tool"] == "create_video").unwrap();
    assert_eq!(step["status"], "failed");
    assert_eq!(step["detail"], "The render failed: the render has no audio stream");
    assert!(r.prompts.lock().unwrap()[1].contains("The render failed: the render has no audio stream"));
}

#[test]
fn a_real_mp4_is_measured_with_ffprobe() {
    if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
        return;
    }
    let base = scratch("ffprobe");
    let out = base.join("t.mp4");
    let ok = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=black:s=64x48:d=1", "-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono", "-t", "1", "-shortest", "-pix_fmt", "yuv420p"])
        .arg(&out)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok);
    let m = crate::agent_video::measure_output(&out).unwrap();
    assert_eq!(m["levels"]["near_silent"], true);
    assert_eq!((m["width"].as_i64(), m["height"].as_i64(), m["has_audio"].as_bool()), (Some(64), Some(48), Some(true)));
    assert!((m["duration"].as_f64().unwrap() - 1.0).abs() < 0.2, "{m}");
    let _ = std::fs::remove_dir_all(&base);
}

// ----------------------------------------------------------- the S7 request --

#[test]
fn the_motivational_stickman_request_is_one_voice_search_and_one_video_with_its_voice() {
    let w = world("s7");
    let f = fake(voice_routes());
    let search = ("pusher", json!({"command": "voice.search", "args": {"query": "motivadora", "language": "es"}}));
    let video = with(circle(), json!({"title": "Stickmans neon", "duration": 7, "audio": {"voice": {"text": "Hola mundo, adiós.", "voice": "Ana", "language": "es"}}}));
    let r = Script::new(vec![act("Busco la voz", vec![search]), act("Hago el video", vec![("create_video", video)]), act("Listo: 7 s con la voz Ana", vec![])]);
    let mut c = ctx(&w.s, r.clone(), &w.base, ok_check());
    c.probe = probe_by_sidecar();
    run(&c);
    let tools: Vec<String> = steps(&c).iter().map(|x| x["tool"].as_str().unwrap().to_owned()).filter(|t| t != "think").collect();
    assert_eq!(tools, ["pusher", "create_video"], "no template, variant, approval or schedule");
    let st = steps(&c);
    assert!(st.iter().filter(|x| x["tool"] != "think").all(|x| x["status"] == "done"), "{st:?}");
    let reqs = f.requests();
    assert!(reqs.iter().filter(|q| q.starts_with("GET /model?")).count() >= 1);
    assert_eq!(reqs.iter().filter(|q| q.starts_with("POST /v1/tts")).count(), 1);
    assert_eq!(get(&w.s, c.job).unwrap()["state"], "done");
    assert!(lock(&w.s).list_templates(DEFAULT_WORKSPACE).unwrap().is_empty() && lock(&w.s).list_variants(DEFAULT_WORKSPACE, None).unwrap().is_empty());
    assert!(lock(&w.s).list_slots().unwrap().is_empty());
    assert_eq!(r.calls.load(Ordering::SeqCst), 3);
    drop(f);
}

#[test]
fn the_prompt_teaches_the_general_rules_not_one_case() {
    let w = world("prompt");
    let (_, _, r) = run_video(&w, circle());
    let p = r.prompts.lock().unwrap()[0].clone();
    for want in [
        "create_video {title, duration (seconds, 0.5-60), html, css?, script?, assets?: [library paths], audio?:",
        "{text, voice, speed?, language?, model?}",
        "{file, words_file?}",
        "assets/<name>",
        "one finished mp4",
        "voice.search",
        "2.3 words per second",
        "data-track-index is not paint order",
        "below all text",
        "pusher-caption-",
        "check the measured result",
        "say exactly what is missing",
        "Never approve, schedule, publish or delete unless the owner asked",
        "aptions only when the owner asks",
        "library.list",
    ] {
        assert!(p.contains(want), "{want}");
    }
}

#[test]
fn retry_repairs_only_the_requested_css_and_reuses_identical_fish_audio() {
    let w = world("patch");
    let f = fake(voice_routes());
    let video = with(circle(), json!({"audio":{"voice":{"voice":ID_A,"text":"Hola mundo, adiós."}}}));
    let repair = json!({"repair_step":2,"edits":[{"field":"css","find":"440px","replace":"442px"}]});
    let r = Script::new(vec![
        act("Create", vec![("create_video",video)]),
        act("Fix", vec![("create_video",repair)]),
        act("Done",vec![])
    ]);
    let checks = std::sync::atomic::AtomicUsize::new(0);
    let mut c = ctx(&w.s, r.clone(), &w.base, Box::new(move |dir| {
        if checks.fetch_add(1, Ordering::SeqCst) == 0 { return Err(vec!["Move #dot".into()]); }
        let page = std::fs::read_to_string(dir.join("index.html")).unwrap();
        assert!(page.contains("left:442px") && page.contains("tl.fromTo('#dot'"));
        Ok(())
    }));
    c.probe = probe_by_sidecar();
    run(&c);
    let got = steps(&c);
    assert_eq!(got[3]["status"], "done", "{got:?}");
    assert_eq!(got[3]["data"]["voice"]["reused"], true);
    assert_eq!(got[3]["data"]["voice"]["file"], got[1]["data"]["voice"]["file"]);
    assert_eq!(f.requests().iter().filter(|q| q.starts_with("POST /v1/tts")).count(), 1);
    assert!(r.prompts.lock().unwrap()[1].contains("repair_step=2"));
}

#[test]
fn ambiguous_repair_never_rewrites_an_unrelated_element() {
    let w = world("ambiguous");
    let r = Script::new(vec![
        act("Create", vec![("create_video", circle())]),
        act("Edit", vec![("create_video", json!({"repair_step":2,"edits":[{"field":"css","find":"px","replace":"em"}]}))]),
        act("End",vec![])
    ]);
    let c = ctx(&w.s, r, &w.base, Box::new(|_| Err(vec!["bad css".into()])));
    run(&c);
    assert!(steps(&c)[3]["detail"].as_str().unwrap().contains("exactly once"));
    assert!(lock(&w.s).claim_next().unwrap().is_none());
}

#[test]
fn economical_finish_only_skips_the_summary_for_a_verified_file() {
    for duration in [2.0, 5.0] {
        let w = world("finish");
        let worker = rendered_by_a_worker(&w, Ok(()));
        let mut plan = act("Creo", vec![("create_video", circle())]);
        plan["actions"][0]["finish_reply"] = json!("Listo.");
        let r = Script::new(vec![plan, act("Revisar",vec![])]);
        let mut c = ctx(&w.s,r.clone(),&w.base,ok_check());
        c.render_wait = std::time::Duration::from_secs(10);
        c.measure = Box::new(move |_| Ok(json!({"duration":duration,"width":1080,"height":1920,"has_audio":false,"size_bytes":500})));
        run(&c);
        worker.join().unwrap();
        assert_eq!(r.calls.load(Ordering::SeqCst), if duration == 2.0 { 1 } else { 2 });
        assert_eq!(get(&w.s,c.job).unwrap()["reply"], if duration == 2.0 { "Listo." } else { "Revisar" });
    }
}

#[test]
fn footage_policy_refuses_an_illustrated_substitute_before_render() {
    let w = world("actual-footage");
    for (mode, message) in [
        (VisualMode::Auto, "Creame un video de 7 segundos de mike mentzer posando. edit oara tiktok, efectos oscuros musica grave."),
        (VisualMode::Footage, "Seven seconds, dark edit"),
        (VisualMode::Hybrid, "Seven seconds with overlay"),
    ] {
        let runner = Script::new(vec![act("Creating", vec![("create_video", circle())]), act("Done", vec![])]);
        let mut c = ctx(&w.s, runner, &w.base, ok_check());
        c.visual_mode = mode;
        c.message = message.into();
        run(&c);
        let step = steps(&c).into_iter().find(|s|s["tool"]=="create_video").unwrap();
        assert_eq!(step["status"], "failed", "{step}");
        assert!(step["detail"].as_str().unwrap().contains("footage"));
        nothing_rendered(&w, &c);
    }
}

#[test]
fn footage_policy_motion_draws_graphics_but_refuses_video_sources() {
    for (extra, success) in [(json!({}), true), (json!({"html":"<video src='https://example.org/movie.mp4'></video>"}), false)] {
        let w = world("motion-only");
        let runner = Script::new(vec![act("Creating", vec![("create_video", with(circle(),extra))]), act("Done",vec![])]);
        let mut c = ctx(&w.s,runner,&w.base,ok_check());
        c.visual_mode = VisualMode::Motion;
        run(&c);
        let step = steps(&c).into_iter().find(|s|s["tool"]=="create_video").unwrap();
        assert_eq!(step["status"] == "done", success, "{step}");
        if !success { nothing_rendered(&w,&c); }
    }
}

#[test]
fn footage_policy_places_real_clips_with_measured_cuts() {
    let w = world("footage-beats");
    let path = w.lib.join("take.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args(["-nostdin","-v","error","-f","lavfi","-i","testsrc2=size=128x96:rate=12:duration=4","-c:v","libx264"])
        .arg(&path).status().unwrap();
    assert!(made.success());
    let mut track = wav(4);
    track[44+7200..44+7520].fill(64);
    put(&w,"pulse.wav",&track);
    let spec = json!({"title":"Cut","duration":2,"footage":[{"file":"take.mp4","in":0.2},{"file":"take.mp4","in":1.5}],"audio":{"music":{"file":"pulse.wav"}}});
    let (c, step, _) = run_video(&w,spec);
    assert_eq!(step["status"],"done","{step}");
    let page = index_of(&c);
    assert_eq!(page.matches("<video ").count(),2);
    assert!(page.contains("data-media-start=\"1.5\"") && page.contains("assets/take.mp4"));
    assert_eq!(step["data"]["cuts"][1]["start"],0.9);
    assert_eq!(step["data"]["cuts"][1]["duration"],1.1);
}

#[test]
fn footage_analysis_finds_the_action_and_hybrid_adds_it_behind_graphics() {
    let w = world("hybrid");
    let status = std::process::Command::new("ffmpeg")
        .args(["-nostdin","-v","error","-f","lavfi","-i","color=c=black:s=128x96:r=12:d=2","-f","lavfi","-i","testsrc2=s=128x96:r=12:d=2","-filter_complex","[0:v][1:v]concat=n=2:v=1:a=0","-c:v","libx264"])
        .arg(w.lib.join("demo.mp4")).status().unwrap();
    assert!(status.success());
    let spec=with(circle(),json!({"footage":[{"file":"demo.mp4"}]}));
    let runner=Script::new(vec![
        act("Inspect",vec![("pusher",json!({"command":"footage.analyze","args":{"file":"demo.mp4","length":1}}))]),
        act("Compose",vec![("create_video",spec)]),act("Done",vec![])]);
    let mut c=ctx(&w.s,runner,&w.base,ok_check());
    c.visual_mode=VisualMode::Hybrid;
    run(&c);
    let cards=steps(&c);
    let info=&cards.iter().find(|s|s["tool"]=="pusher").unwrap()["data"]["result"];
    assert!(info["suggested_in"][0].as_f64().unwrap()>=2.0,"{info}");
    let page=index_of(&c);
    assert!(page.find("<video ").unwrap()<page.find("id=\"dot\"").unwrap());
    assert!(page.contains("data-media-start=\"2\""));
}

#[test]
fn auto_continuation_keeps_the_approved_source_requirement() {
    let w = world("continue-footage");
    let runner = Script::new(vec![act("Making it", vec![("create_video", circle())]), act("Done", vec![])]);
    let mut c = ctx(&w.s, runner, &w.base, ok_check());
    c.message = "Continue".into();
    c.history = vec![
        ("user".into(), "A seven-second posing edit for TikTok".into()),
        ("assistant".into(), "Imported `youtube-abc_123-AZ9-12-1234.mp4` into Media. Send “Continue” to edit this clip with your original brief.".into()),
    ];
    run(&c);
    nothing_rendered(&w, &c);
    let cards = steps(&c);
    assert!(cards.iter().any(|s| s["tool"] == "create_video" && s["status"] == "failed"));
}

#[test]
#[ignore = "requires the pinned HyperFrames CLI, Chrome and FFmpeg"]
fn real_footage_round_trip_preserves_source_offsets_and_cut_order() {
    use pusher_core::render::Renderer;
    use std::process::Command;
    let w = world("real-footage");
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/hyperframes/node_modules");
    let src = w.lib.join("two colors.mp4");
    let status = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=c=red:s=180x320:r=24:d=2",
               "-f", "lavfi", "-i", "color=c=blue:s=180x320:r=24:d=2",
               "-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0", "-c:v", "libx264"])
        .arg(&src).status().unwrap();
    assert!(status.success());
    let spec = json!({"title":"Reverse the cuts","duration":2,
        "footage":[{"file":"two colors.mp4","in":2.5},{"file":"two colors.mp4","in":0.5}]});
    let runner = Script::new(vec![act("Edit", vec![("create_video", spec)]), act("Done", vec![])]);
    let mut c = ctx(&w.s, runner, &w.base, ok_check());
    c.visual_mode = VisualMode::Footage;
    run(&c);
    let (_, mut job) = lock(&w.s).claim_next().unwrap().expect("real edit queued");
    let page = job.project_dir.join("index.html");
    let html = std::fs::read_to_string(&page).unwrap();
    std::fs::copy(tools.join("hyperframes/dist/vendor/npm/gsap@3.15.0/dist/gsap.min.js"),
                  job.project_dir.join("gsap.min.js")).unwrap();
    std::fs::write(&page, html.replace(GSAP_CDN, "./gsap.min.js")).unwrap();
    job.quality = Quality::Draft;
    let renderer = crate::hyperframes::HyperFramesRenderer::new(tools.join(".bin/hyperframes"));
    let result = renderer.render(&job).unwrap();
    assert!((result.duration_secs - 2.).abs() < 0.1);
    for (time, dominant) in [("0.5", 2), ("1.5", 0)] {
        let sample = Command::new("ffmpeg").args(["-v","error","-ss",time,"-i"]).arg(&job.output)
            .args(["-frames:v","1","-vf","scale=1:1","-pix_fmt","rgb24","-f","rawvideo","-"]).output().unwrap();
        assert!(sample.status.success());
        assert_eq!(sample.stdout.len(), 3);
        assert!(sample.stdout[dominant] > 180 && sample.stdout[2-dominant] < 60, "{time}: {:?}", sample.stdout);
    }
}
