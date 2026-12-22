use super::*;
use crate::fish::tests::{cleanup, dirs, fake, list, tts_route, two_chunk_stream, voice_item, ID_A, KEY};
use crate::flow::{lock, Shared};
use crate::store::Store;
use std::process::Command;
use std::sync::{Arc, Mutex};

const SIDECAR: &str = r#"{"duration": 2.0, "words": [{"text": "Hola", "start": 0.1, "end": 0.5}, {"text": "mundo", "start": 0.6, "end": 1.2}]}"#;

struct World {
    s: Shared,
    data: PathBuf,
    lib: PathBuf,
    ws: i64,
    variant: i64,
    template: i64,
}

impl Drop for World {
    fn drop(&mut self) {
        cleanup(&self.data);
    }
}

fn world() -> World {
    let (data, lib) = dirs();
    let s: Shared = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let ws = lock(&s).create_workspace("Voz", Some(data.parent().unwrap().to_str().unwrap()), 1).unwrap();
    let img = lib.join("neon.png");
    std::fs::write(&img, b"png").unwrap();
    let template = lock(&s).create_template(ws, "Night", "", &[img.to_string_lossy().into_owned()], 1).unwrap();
    let variant = lock(&s).add_variants(template, &[("Hola".into(), json!({"hook": "Para de scrollear", "beats": ["Paso uno", "Paso dos."], "media": []}))], 1).unwrap()[0];
    World { s, data, lib, ws, variant, template }
}

fn put(w: &World, rel: &str, bytes: &[u8]) {
    let p = w.lib.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

/// A library with a voice (and its timings), music and an effect, as plain files.
fn files(w: &World) {
    put(w, "voz/hola.mp3", b"x");
    put(w, "voz/hola.words.json", SIDECAR.as_bytes());
    put(w, "lofi/bed.mp3", b"x");
    put(w, "fx/whoosh.wav", b"x");
}

fn go(w: &World, name: &str, body: Value) -> Result<Value, String> {
    let mut o = body.as_object().unwrap().clone();
    o.insert("workspace".into(), json!(w.ws));
    crate::flow::command(&w.s, &(Arc::new(NoModel) as crate::flow::Runner), name, &Value::Object(o).to_string()).expect("a daemon command")
}

struct NoModel;
impl pusher_core::models::ModelRunner for NoModel {
    fn run(&self, _: &pusher_core::models::Request) -> Result<pusher_core::models::Reply, pusher_core::models::ModelError> {
        Err(pusher_core::models::ModelError::Failed("no model".into()))
    }
}

fn stored(w: &World) -> Option<Value> {
    lock(&w.s).get_variant(w.variant).unwrap().unwrap().audio
}

#[test]
fn set_audio_stores_the_settings_and_get_and_list_show_them() {
    let w = world();
    files(&w);
    assert_eq!(go(&w, "variant.get", json!({"id": w.variant})).unwrap()["audio"], Value::Null, "a variant without settings has no audio");
    let r = go(&w, "variant.set_audio", json!({"variant": w.variant, "voice": {"file": "voz/hola.mp3"}, "music": {"file": "lofi/bed.mp3", "volume": 0.5},
        "sfx": [{"file": "fx/whoosh.wav", "at": 2}], "captions": true})).unwrap();
    let want = json!({"voice": {"file": "voz/hola.mp3", "words_file": "voz/hola.words.json"}, "music": {"file": "lofi/bed.mp3", "volume": 0.5},
        "sfx": [{"file": "fx/whoosh.wav", "at": 2.0, "volume": 1.0}], "captions": true});
    assert_eq!(r, json!({"variant": w.variant, "audio": want}));
    assert_eq!(stored(&w), Some(want.clone()));
    assert_eq!(go(&w, "variant.get", json!({"id": w.variant})).unwrap()["audio"], want);
    assert_eq!(go(&w, "variants.list", json!({})).unwrap()["variants"][0]["audio"], want);
    // The default music level is the plan's; a given words file is used as is.
    put(&w, "voz/otra.json", SIDECAR.as_bytes());
    let r = go(&w, "variant.set_audio", json!({"variant": w.variant, "voice": {"file": "voz/hola.mp3", "words_file": "voz/otra.json"}, "music": {"file": "lofi/bed.mp3"}})).unwrap();
    assert_eq!((r["audio"]["voice"]["words_file"].as_str(), r["audio"]["music"]["volume"].as_f64()), (Some("voz/otra.json"), Some(0.35)));
}

#[test]
fn set_audio_changes_only_what_is_named_and_clears_with_null() {
    let w = world();
    files(&w);
    go(&w, "variant.set_audio", json!({"variant": w.variant, "voice": {"file": "voz/hola.mp3"}, "music": {"file": "lofi/bed.mp3"}, "sfx": [{"file": "fx/whoosh.wav", "at": 1}], "captions": true})).unwrap();
    let a = go(&w, "variant.set_audio", json!({"variant": w.variant, "captions": false})).unwrap()["audio"].clone();
    assert_eq!((a["captions"].as_bool(), a["voice"]["file"].as_str(), a["music"]["file"].as_str(), a["sfx"].as_array().unwrap().len()), (Some(false), Some("voz/hola.mp3"), Some("lofi/bed.mp3"), 1));
    let a = go(&w, "variant.set_audio", json!({"variant": w.variant, "music": null})).unwrap()["audio"].clone();
    assert_eq!((a["music"].clone(), a["voice"]["file"].as_str(), a["sfx"].as_array().unwrap().len()), (Value::Null, Some("voz/hola.mp3"), 1));
    let a = go(&w, "variant.set_audio", json!({"variant": w.variant, "sfx": []})).unwrap()["audio"].clone();
    assert_eq!(a["sfx"], json!([]));
    // Everything cleared: the variant is back to having no audio settings.
    let r = go(&w, "variant.set_audio", json!({"variant": w.variant, "voice": null})).unwrap();
    assert_eq!(r["audio"], Value::Null);
    assert_eq!(stored(&w), None);
}

#[test]
fn bad_audio_settings_are_refused_with_the_reason_and_change_nothing() {
    let w = world();
    files(&w);
    put(&w, "voz/mala.mp3", b"x");
    put(&w, "voz/mala.words.json", b"{nope");
    put(&w, "pic.png", b"x");
    put(&w, "voz/solo.mp3", b"x");
    let good = json!({"variant": w.variant, "music": {"file": "lofi/bed.mp3"}});
    go(&w, "variant.set_audio", good).unwrap();
    let before = stored(&w);
    assert!(before.is_some());
    std::os::unix::fs::symlink("/etc/hostname", w.lib.join("link.mp3")).unwrap();
    let v = w.variant;
    for (args, why) in [
        (json!({"variant": v, "music": {"file": "/etc/passwd"}}), "inside the media library"),
        (json!({"variant": v, "music": {"file": "../secret.mp3"}}), "inside the media library"),
        (json!({"variant": v, "music": {"file": "link.mp3"}}), "not a plain file"),
        (json!({"variant": v, "music": {"file": "lofi/missing.mp3"}}), "was not found in the media library"),
        (json!({"variant": v, "music": {"file": "pic.png"}}), "not a sound file"),
        (json!({"variant": v, "music": {"file": "lofi/bed.mp3", "volume": 4}}), "Music volume must be between 0 and 3.98"),
        (json!({"variant": v, "music": {"file": "lofi/bed.mp3", "volume": "loud"}}), "volume must be a number"),
        (json!({"variant": v, "music": {"file": "lofi/bed.mp3", "extra": 1}}), "unknown field"),
        (json!({"variant": v, "music": "lofi/bed.mp3"}), "music must be an object"),
        (json!({"variant": v, "sfx": [{"file": "fx/whoosh.wav", "at": -1}]}), "Sound effect 1 starts before 0"),
        (json!({"variant": v, "sfx": [{"file": "fx/whoosh.wav", "at": 60}]}), "Sound effect 1 starts at 60 s"),
        (json!({"variant": v, "sfx": [{"file": "fx/whoosh.wav"}]}), "at must be a number"),
        (json!({"variant": v, "sfx": [{"file": "fx/whoosh.wav", "at": 1, "volume": 9}]}), "Sound effect 1 volume"),
        (json!({"variant": v, "sfx": {"file": "fx/whoosh.wav"}}), "sfx must be a list"),
        (json!({"variant": v, "voice": {"file": "voz/solo.mp3"}}), "no word timings"),
        (json!({"variant": v, "voice": {"file": "voz/mala.mp3"}}), "Word timings are not valid JSON"),
        (json!({"variant": v, "voice": {"file": "voz/hola.mp3", "words_file": "voz/hola.mp3"}}), "words_file must be a .json file"),
        (json!({"variant": v, "captions": true}), "Captions need a voiceover"),
        (json!({"variant": v, "captions": "yes"}), "captions must be true or false"),
        (json!({"variant": v, "volume": 1}), "unknown field"),
        (json!({"variant": v}), "Give at least one of"),
        (json!({"variant": 99, "captions": false}), "There is no such variant."),
        (json!({"captions": false}), "variant must be an integer"),
    ] {
        let e = go(&w, "variant.set_audio", args.clone()).unwrap_err();
        assert!(e.contains(why), "{args}: {e}");
        assert_eq!(stored(&w), before, "{args} changed the settings");
    }
}

#[test]
fn audio_cannot_change_on_another_workspaces_photo_or_already_scheduled_variant() {
    let w = world();
    files(&w);
    let other = lock(&w.s).create_workspace("Otro", Some(w.data.parent().unwrap().join("otro").to_str().unwrap()), 2).unwrap();
    let e = crate::flow::command(&w.s, &(Arc::new(NoModel) as crate::flow::Runner), "variant.set_audio", &json!({"variant": w.variant, "captions": false, "workspace": other}).to_string()).unwrap().unwrap_err();
    assert_eq!(e, "There is no such variant.");
    let photo = lock(&w.s).create_photo_template(w.ws, "Grid", "", &[], &json!({"html": "x", "count": 1, "folder": "", "width": 10, "height": 10}), 3).unwrap();
    let pv = lock(&w.s).add_variants(photo, &[("p".into(), json!({"text": "t"}))], 3).unwrap()[0];
    assert!(go(&w, "variant.set_audio", json!({"variant": pv, "music": {"file": "lofi/bed.mp3"}})).unwrap_err().contains("photo"));
    let account = linked(&w);
    schedule(&w, w.variant, account, crate::scheduler::unix_now() + 86_400).unwrap();
    let e = go(&w, "variant.set_audio", json!({"variant": w.variant, "music": {"file": "lofi/bed.mp3"}})).unwrap_err();
    assert!(e.contains("already scheduled") && e.contains("unschedule"), "{e}");
    assert_eq!(stored(&w), None);
    let _ = w.template;
}

#[test]
fn the_script_text_is_the_hook_then_the_beats_as_sentences() {
    assert_eq!(script_text(&json!({"hook": "Para de scrollear", "beats": ["Paso uno", " Paso dos. ", "¿Listo?", ""]})), "Para de scrollear. Paso uno. Paso dos. ¿Listo?");
    assert_eq!(script_text(&json!({"beats": ["Solo beats"]})), "Solo beats.");
    assert_eq!(script_text(&json!({})), "");
}

fn voice_routes() -> Vec<crate::fish::tests::Route> {
    vec![("GET /model?".to_owned(), 200, "application/json", list(vec![voice_item(ID_A, "Ana")])), tts_route(two_chunk_stream())]
}

#[test]
fn a_voiceover_is_made_with_fish_from_the_script_saved_in_voiceovers_and_attached() {
    let w = world();
    crate::fish::set_key(&w.data, KEY).unwrap();
    let f = fake(voice_routes());
    put(&w, "lofi/bed.mp3", b"x");
    go(&w, "variant.set_audio", json!({"variant": w.variant, "music": {"file": "lofi/bed.mp3"}})).unwrap();
    let r = voiceover(&w.s, &w.data, w.ws, json!({"variant": w.variant, "voice": "ana", "language": "es", "speed": 1.1}).as_object().unwrap()).unwrap();
    assert_eq!(r["audio"]["voice"], json!({"file": "voiceovers/para-de-scrollear-paso-uno-paso.mp3", "words_file": "voiceovers/para-de-scrollear-paso-uno-paso.words.json"}));
    assert_eq!(r["audio"]["music"]["file"], "lofi/bed.mp3", "the rest of the settings stays");
    assert_eq!((r["variant"].as_i64(), r["voice"]["title"].as_str(), r["duration"].as_f64().is_some()), (Some(w.variant), Some("Ana"), true));
    assert!(w.lib.join("voiceovers/para-de-scrollear-paso-uno-paso.mp3").is_file() && w.lib.join("voiceovers/para-de-scrollear-paso-uno-paso.words.json").is_file());
    assert_eq!(stored(&w).unwrap()["voice"]["file"], "voiceovers/para-de-scrollear-paso-uno-paso.mp3");
    let tts = f.requests().into_iter().find(|r| r.starts_with("POST /v1/tts")).unwrap();
    let body: Value = serde_json::from_str(tts.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!((body["text"].as_str(), body["reference_id"].as_str(), body["language"].as_str(), body["prosody"]["speed"].as_f64()), (Some("Para de scrollear. Paso uno. Paso dos."), Some(ID_A), Some("es"), Some(1.1)));
    // The owner's own text wins; a second voice replaces the first and the old file stays in the library.
    let r = voiceover(&w.s, &w.data, w.ws, json!({"variant": w.variant, "voice": ID_A, "text": "Hola mundo, adiós."}).as_object().unwrap()).unwrap();
    assert_eq!(r["audio"]["voice"]["file"], "voiceovers/hola-mundo-adios.mp3");
    let tts = f.requests().into_iter().filter(|r| r.starts_with("POST /v1/tts")).last().unwrap();
    assert!(tts.contains("Hola mundo, adi"), "{tts}");
    assert!(w.lib.join("voiceovers/para-de-scrollear-paso-uno-paso.mp3").is_file());
    drop(f);
    cleanup(&w.data);
}

#[test]
fn a_refused_voiceover_sends_nothing_to_fish_and_attaches_nothing() {
    let w = world();
    crate::fish::set_key(&w.data, KEY).unwrap();
    let f = fake(voice_routes());
    let before = stored(&w);
    let empty = lock(&w.s).add_variants(w.template, &[("Vacía".into(), json!({"media": []}))], 2).unwrap()[0];
    for (args, why) in [
        (json!({"variant": 99, "voice": "ana"}), "There is no such variant."),
        (json!({"variant": empty, "voice": "ana"}), "nothing to speak"),
        (json!({"variant": w.variant}), "voice must be a string"),
        (json!({"variant": w.variant, "voice": "ana", "speed": 3}), "The speed must be 0.5-2.0"),
        (json!({"variant": w.variant, "voice": "ana", "bogus": 1}), "unknown field"),
        (json!({"variant": w.variant, "voice": "ana", "speed": "fast"}), "speed must be a number"),
    ] {
        let e = voiceover(&w.s, &w.data, w.ws, args.as_object().unwrap()).unwrap_err();
        assert!(e.contains(why), "{args}: {e}");
    }
    assert!(f.requests().is_empty(), "{:?}", f.requests());
    assert_eq!(stored(&w), before);
    assert!(!w.lib.join("voiceovers").exists());
    // A scheduled variant is not touched either, and no key says where to add it.
    drop(f);
    crate::fish::clear_key(&w.data).unwrap();
    let e = voiceover(&w.s, &w.data, w.ws, json!({"variant": w.variant, "voice": "ana"}).as_object().unwrap()).unwrap_err();
    assert!(e.contains("No Fish Audio API key"), "{e}");
    assert_eq!(stored(&w), before);
    cleanup(&w.data);
}

#[test]
fn a_voice_too_long_for_a_post_is_saved_but_not_attached() {
    let w = world();
    crate::fish::set_key(&w.data, KEY).unwrap();
    let long = format!("event: audio\ndata: {}\n\ndata: [DONE]\n\n", json!({"audio_base64": "aGVsbG8=", "chunk_seq": 0, "chunk_audio_offset_sec": 0.0, "alignment": {"audio_duration": 70.0, "segments": [{"text": "Hola", "start": 0.0, "end": 70.0}]}}));
    let f = fake(vec![tts_route(long)]);
    let e = voiceover(&w.s, &w.data, w.ws, json!({"variant": w.variant, "voice": ID_A}).as_object().unwrap()).unwrap_err();
    assert!(e.contains("too long") && e.contains("voiceovers/") && e.contains("not attached"), "{e}");
    assert_eq!(stored(&w), None);
    drop(f);
    cleanup(&w.data);
}

// ---------------------------------------------------------------- render --

fn ffmpeg(args: &[&str], out: &Path) {
    let ok = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(out).status().unwrap().success();
    assert!(ok, "ffmpeg could not make {}", out.display());
}

fn schedule(w: &World, variant: i64, account: i64, at: i64) -> Result<Value, String> {
    crate::flow::schedule_variant(&w.s, w.ws, variant, account, at, (9 + variant) as u8, None, crate::scheduler::unix_now())
}

fn linked(w: &World) -> i64 {
    let a = lock(&w.s).add_account("@cuenta", "", 0, 1).unwrap();
    lock(&w.s).link_account(w.ws, a).unwrap();
    lock(&w.s).set_variant_status(w.variant, "approved").unwrap();
    a
}

#[test]
fn scheduling_builds_the_audio_plan_from_the_settings_and_a_variant_without_them_renders_as_before() {
    let w = world();
    let account = linked(&w);
    let at = crate::scheduler::unix_now() + 86_400;
    // No settings: the page is exactly what `build_project` writes.
    let done = schedule(&w, w.variant, account, at).unwrap();
    let slot = lock(&w.s).get_slot(done["slot_id"].as_i64().unwrap()).unwrap().unwrap();
    let page = std::fs::read_to_string(slot.project_dir.join("index.html")).unwrap();
    let scratch = std::env::temp_dir().join(format!("pusher-va-{}-{}", std::process::id(), w.variant));
    let (plain, _) = crate::compose::build_project(&scratch, w.variant, "Para de scrollear", &["Paso uno".into(), "Paso dos.".into()], &[w.lib.join("neon.png")], &crate::compose::probe).unwrap();
    assert_eq!(page, std::fs::read_to_string(plain.join("index.html")).unwrap());
    assert!(!page.contains("<audio"), "{page}");
    let _ = std::fs::remove_dir_all(&scratch);
    let second = lock(&w.s).add_variants(w.template, &[("Con voz".into(), json!({"hook": "Para de scrollear", "beats": ["Paso uno", "Paso dos."], "media": []}))], 1).unwrap()[0];
    lock(&w.s).set_variant_status(second, "approved").unwrap();

    // With settings: voice, music, effect and captions are in the page and the video follows the voice.
    ffmpeg(&["-f", "lavfi", "-i", "sine=f=330:d=2"], &w.lib.join("voz.mp3"));
    std::fs::write(w.lib.join("voz.words.json"), SIDECAR).unwrap();
    ffmpeg(&["-f", "lavfi", "-i", "sine=f=110:d=8"], &w.lib.join("bed.mp3"));
    ffmpeg(&["-f", "lavfi", "-i", "sine=f=880:d=0.4"], &w.lib.join("pop.wav"));
    go(&w, "variant.set_audio", json!({"variant": second, "voice": {"file": "voz.mp3"}, "music": {"file": "bed.mp3", "volume": 0.4}, "sfx": [{"file": "pop.wav", "at": 1}], "captions": true})).unwrap();
    let done = schedule(&w, second, account, at + 90_000).unwrap();
    let slot = lock(&w.s).get_slot(done["slot_id"].as_i64().unwrap()).unwrap().unwrap();
    let page = std::fs::read_to_string(slot.project_dir.join("index.html")).unwrap();
    for want in ["id=\"voice\"", "id=\"music\"", "id=\"sfx0\"", "data-volume=\"0.4\"", "data-automation='", "Hola mundo"] {
        assert!(page.contains(want), "{want} missing from {page}");
    }
    assert!(slot.project_dir.join("assets").read_dir().unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("voice.")));
    assert_eq!(done["seconds"].as_f64(), Some(3.0), "the template's 3 s already holds a 2 s voice plus its tail");
}

#[test]
fn a_missing_audio_file_stops_scheduling_with_the_reason_and_frees_the_variant() {
    let w = world();
    let account = linked(&w);
    put(&w, "bed.mp3", b"x");
    go(&w, "variant.set_audio", json!({"variant": w.variant, "music": {"file": "bed.mp3"}})).unwrap();
    std::fs::remove_file(w.lib.join("bed.mp3")).unwrap();
    let e = schedule(&w, w.variant, account, crate::scheduler::unix_now() + 86_400).unwrap_err();
    assert!(e.contains("bed.mp3") && e.contains("not found"), "{e}");
    let v = lock(&w.s).get_variant(w.variant).unwrap().unwrap();
    assert_eq!((v.status.as_str(), v.slot_id), ("approved", None));
}

#[test]
fn captions_over_the_word_cap_are_refused_when_set_and_nothing_changes() {
    let w = world();
    let words: Vec<String> = (0..2001).map(|i| format!(r#"{{"text":"a","start":{},"end":{}}}"#, i as f64 * 0.01, i as f64 * 0.01 + 0.005)).collect();
    put(&w, "voz/largo.mp3", b"x");
    put(&w, "voz/largo.words.json", format!(r#"{{"duration": 25.0, "words": [{}]}}"#, words.join(",")).as_bytes());
    // Without captions a long voice is fine.
    go(&w, "variant.set_audio", json!({"variant": w.variant, "voice": {"file": "voz/largo.mp3"}})).unwrap();
    let before = stored(&w);
    let e = go(&w, "variant.set_audio", json!({"variant": w.variant, "captions": true})).unwrap_err();
    assert_eq!(e, "Captions cover at most 2000 words, and this voiceover has 2001. Turn captions off or use a shorter script.");
    assert_eq!(stored(&w), before, "a refused request stores nothing");
    let e = go(&w, "variant.set_audio", json!({"variant": w.variant, "voice": {"file": "voz/largo.mp3"}, "captions": true})).unwrap_err();
    assert!(e.starts_with("Captions cover at most 2000 words"), "{e}");
}
