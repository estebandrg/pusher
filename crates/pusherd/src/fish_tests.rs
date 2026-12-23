use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex, MutexGuard};

/// The test base is process-wide: tests that point the client at a fake run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

pub(crate) const KEY: &str = "fish-test-SECRET-123";
pub(crate) const ID_A: &str = "0123456789abcdef0123456789abcdef";
const ID_B: &str = "fedcba9876543210fedcba9876543210";
// "hello" / "world" as base64 stand in for audio bytes.
const B64_HELLO: &str = "aGVsbG8=";
const B64_WORLD: &str = "d29ybGQ=";

pub(crate) type Route = (String, u16, &'static str, String);

pub(crate) struct Fake {
    _g: MutexGuard<'static, ()>,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    port: u16,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        *TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// A loopback server: each request gets the first route whose text is inside its request line.
pub(crate) fn fake(routes: Vec<Route>) -> Fake {
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (log, halt) = (seen.clone(), stop.clone());
    std::thread::spawn(move || {
        while let Ok((mut s, _)) = l.accept() {
            if halt.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let want = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                    if body.len() >= want || n == 0 {
                        break;
                    }
                } else if n == 0 {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&buf).to_string();
            let line = request.lines().next().unwrap_or("").to_owned();
            log.lock().unwrap().push(request);
            let (status, ctype, body) = routes.iter().find(|(m, ..)| line.contains(m.as_str())).map(|(_, s, c, b)| (*s, *c, b.clone())).unwrap_or((404, "application/json", r#"{"status":404,"message":"no route"}"#.into()));
            let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    *TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("http://127.0.0.1:{port}"));
    Fake { _g: g, seen, stop, port }
}

impl Fake {
    pub(crate) fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

pub(crate) fn dirs() -> (PathBuf, PathBuf) {
    use std::sync::atomic::{AtomicI64, Ordering};
    static N: AtomicI64 = AtomicI64::new(0);
    let root = std::env::temp_dir().join(format!("pusher-fish-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let (data, lib) = (root.join("data"), root.join("media"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&lib).unwrap();
    (data, lib)
}

pub(crate) fn cleanup(data: &Path) {
    let _ = std::fs::remove_dir_all(data.parent().unwrap());
}

pub(crate) fn voice_item(id: &str, title: &str) -> Value {
    json!({"_id": id, "title": title, "description": "d", "tags": ["calm"], "languages": ["es"], "author": {"nickname": "ana"}, "samples": []})
}

pub(crate) fn list(items: Vec<Value>) -> String {
    json!({"total": items.len(), "has_more": false, "items": items}).to_string()
}

fn event(seq: u64, offset: f64, audio: &str, duration: f64, words: &[(&str, f64, f64)]) -> String {
    let segments: Vec<Value> = words.iter().map(|(t, s, e)| json!({"text": t, "start": s, "end": e})).collect();
    let data = json!({"audio_base64": audio, "chunk_seq": seq, "chunk_audio_offset_sec": offset, "alignment": {"audio_duration": duration, "segments": segments}});
    format!("event: audio\ndata: {data}\n\n")
}

pub(crate) fn two_chunk_stream() -> String {
    // As the real API does (seen 2026-12-22: keeping one event per seq saved 0.08 s of a 5.5 s voice),
    // a chunk's audio comes in pieces over several events; its alignment is a snapshot, the latest wins.
    let mut s = event(0, 0.0, "eHh4", 0.5, &[("Hola", 0.0, 0.4)]);
    s += &event(0, 0.0, B64_HELLO, 1.0, &[("Hola", 0.0, 0.4), ("mundo", 0.5, 0.9)]);
    s += &event(1, 1.0, B64_WORLD, 0.7, &[("adiós", 0.1, 0.6)]);
    s += "data: [DONE]\n\n";
    s
}

pub(crate) fn tts_route(body: String) -> Route {
    ("POST /v1/tts/stream/with-timestamp".to_owned(), 200, "text/event-stream", body)
}

fn request(voice: &str) -> CreateRequest {
    CreateRequest { text: "Hola mundo, adiós.".into(), voice: voice.into(), model: None, format: "mp3".into(), speed: None, language: String::new(), folder: "voz".into(), name: String::new() }
}

fn body_of(req: &str) -> Value {
    serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap()
}

// ------------------------------------------------------------------- key --

#[test]
fn the_key_file_is_owner_only_never_returned_and_cleared_on_request() {
    let (data, _lib) = dirs();
    assert!(!has_key(&data));
    set_key(&data, &format!("  {KEY}\n")).unwrap();
    assert!(has_key(&data));
    let file = data.join("fish").join("key");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(file.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), KEY);
    assert_eq!(redact(&data, &format!("bad {KEY} here")), "bad [key] here");
    for bad in ["", "two words", "bad\nkey", "ключ", &"k".repeat(401)] {
        assert!(set_key(&data, bad).unwrap_err().contains("does not look like an API key"), "{bad:?}");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), KEY, "a refused key replaces nothing");
    clear_key(&data).unwrap();
    clear_key(&data).unwrap();
    assert!(!has_key(&data));
    cleanup(&data);
}

#[test]
fn the_default_model_is_s3_pro_until_one_is_chosen_and_the_name_is_checked() {
    let (data, _lib) = dirs();
    assert_eq!(default_model(&data), "s3-pro");
    set_model(&data, "s3-pro-free").unwrap();
    assert_eq!(default_model(&data), "s3-pro-free");
    for bad in ["", "S3 Pro", "a/b", "-x", "x;y", &"m".repeat(41)] {
        assert!(set_model(&data, bad).unwrap_err().contains("model"), "{bad:?}");
    }
    assert_eq!(default_model(&data), "s3-pro-free", "a refused name keeps the saved choice");
    cleanup(&data);
}

#[test]
fn a_missing_key_says_where_to_add_it_and_nothing_is_sent() {
    let (data, lib) = dirs();
    let f = fake(vec![]);
    let e = create(&data, &lib, &request(ID_A)).unwrap_err();
    assert!(e.contains("No Fish Audio API key") && e.contains("Models"), "{e}");
    assert!(search(&data, "x", "", false, 1).unwrap_err().contains("No Fish Audio API key"));
    assert!(f.requests().is_empty());
    drop(f);
    cleanup(&data);
}

// -------------------------------------------------------------- endpoint --

#[test]
fn only_a_loopback_test_base_is_accepted() {
    for ok in ["http://127.0.0.1:8080", "http://localhost:9/", "http://127.0.0.1:1/"] {
        let (b, http) = base_from(Some(ok.into()));
        assert!(http && !b.ends_with('/') && b.starts_with("http://"), "{ok}");
    }
    for bad in ["http://evil.example:80", "https://127.0.0.1:1", "http://127.0.0.1:1@evil.example", "http://127.0.0.1.evil.example:1", "ftp://x"] {
        assert_eq!(base_from(Some(bad.into())), ("https://api.fish.audio".to_owned(), false), "{bad}");
    }
    assert_eq!(base_from(None), ("https://api.fish.audio".to_owned(), false));
}

// ---------------------------------------------------------------- search --

#[test]
fn search_sends_the_filters_with_the_key_in_a_header_and_lists_voices() {
    let (data, _lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(vec![("GET /model?".to_owned(), 200, "application/json", list(vec![voice_item(ID_A, "Ana cálida"), voice_item(ID_B, "Beto")]))]);
    let got = search(&data, "Ana & co", "es", true, 3).unwrap();
    assert_eq!(got["voices"], json!([
        {"id": ID_A, "title": "Ana cálida", "description": "d", "languages": ["es"], "tags": ["calm"], "author": "ana"},
        {"id": ID_B, "title": "Beto", "description": "d", "languages": ["es"], "tags": ["calm"], "author": "ana"},
    ]));
    assert_eq!((got["page"].as_u64(), got["has_more"].as_bool(), got["total"].as_u64()), (Some(3), Some(false), Some(2)));
    let sent = f.requests()[0].clone();
    let line = sent.lines().next().unwrap();
    for needle in ["title=Ana%20%26%20co", "language=es", "self=true", "page_size=20", "page_number=3"] {
        assert!(line.contains(needle), "{needle} in {line}");
    }
    assert!(sent.contains(&format!("Bearer {KEY}")));
    assert!(!got.to_string().contains(KEY));
    drop(f);
    // Without filters only the paging goes out.
    let f = fake(vec![("GET /model?".to_owned(), 200, "application/json", list(vec![]))]);
    let got = search(&data, "", "", false, 1).unwrap();
    assert_eq!(got["voices"], json!([]));
    let line = f.requests()[0].lines().next().unwrap().to_owned();
    assert!(!line.contains("title=") && !line.contains("language=") && !line.contains("self="), "{line}");
    assert!(search(&data, "x", "not a language!", false, 1).is_err());
    assert!(search(&data, "x", "", false, 0).is_err());
    drop(f);
    cleanup(&data);
}

#[test]
fn get_returns_one_voice_and_a_404_says_there_is_no_such_voice() {
    let (data, _lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(vec![(format!("GET /model/{ID_A}"), 200, "application/json", voice_item(ID_A, "Ana").to_string())]);
    let got = get(&data, ID_A).unwrap();
    assert_eq!((got["id"].as_str(), got["title"].as_str()), (Some(ID_A), Some("Ana")));
    assert!(get(&data, ID_B).unwrap_err().contains("no voice with that id"));
    assert!(get(&data, "../x").unwrap_err().contains("32"));
    assert_eq!(f.requests().len(), 2, "a malformed id sends nothing");
    drop(f);
    cleanup(&data);
}

// ---------------------------------------------------------------- create --

#[test]
fn a_voice_id_goes_straight_to_the_tts_call_and_the_stream_is_assembled_with_offsets_and_a_sidecar() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(vec![tts_route(two_chunk_stream())]);
    let mut r = request(ID_A);
    r.speed = Some(1.25);
    r.language = "es-MX".into();
    r.model = Some("s3-pro-free".into());
    let got = create(&data, &lib, &r).unwrap();
    assert_eq!(f.requests().len(), 1, "an id is not searched");
    assert_eq!(got["audio"], "voz/hola-mundo-adios.mp3");
    assert_eq!(got["words_file"], "voz/hola-mundo-adios.words.json");
    assert_eq!((got["model"].as_str(), got["voice"]["id"].as_str()), (Some("s3-pro-free"), Some(ID_A)));
    assert!((got["duration"].as_f64().unwrap() - 1.7).abs() < 1e-6, "{got}");
    assert_eq!(std::fs::read(lib.join("voz/hola-mundo-adios.mp3")).unwrap(), b"xxxhelloworld");
    let side: Value = serde_json::from_str(&std::fs::read_to_string(lib.join("voz/hola-mundo-adios.words.json")).unwrap()).unwrap();
    assert!((side["duration"].as_f64().unwrap() - 1.7).abs() < 1e-6);
    let words: Vec<(String, f64, f64)> = side["words"].as_array().unwrap().iter().map(|w| (w["text"].as_str().unwrap().to_owned(), w["start"].as_f64().unwrap(), w["end"].as_f64().unwrap())).collect();
    let want = [("Hola", 0.0, 0.4), ("mundo", 0.5, 0.9), ("adiós", 1.1, 1.6)];
    assert_eq!(words.len(), 3);
    for (g, w) in words.iter().zip(want) {
        assert!(g.0 == w.0 && (g.1 - w.1).abs() < 1e-6 && (g.2 - w.2).abs() < 1e-6, "{g:?} vs {w:?}");
    }
    let sent = f.requests()[0].clone();
    assert!(sent.starts_with("POST /v1/tts/stream/with-timestamp"), "{sent}");
    assert!(sent.contains(&format!("Bearer {KEY}")));
    assert!(sent.to_lowercase().contains("\r\nmodel: s3-pro-free\r\n"), "{sent}");
    let b = body_of(&sent);
    assert_eq!((b["text"].as_str(), b["reference_id"].as_str(), b["format"].as_str(), b["language"].as_str()), (Some("Hola mundo, adiós."), Some(ID_A), Some("mp3"), Some("es-MX")));
    assert_eq!(b["prosody"]["speed"].as_f64(), Some(1.25));
    assert!(!got.to_string().contains(KEY));
    drop(f);
    cleanup(&data);
}

#[test]
fn the_default_model_comes_from_the_saved_choice_and_a_second_voice_takes_the_next_suffix_in_a_created_folder() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    set_model(&data, "drama-3").unwrap();
    let f = fake(vec![tts_route(two_chunk_stream())]);
    let mut r = request(ID_A);
    r.name = "Intro: Hola!".into();
    r.folder = "voz/en off".into();
    let first = create(&data, &lib, &r).unwrap();
    let second = create(&data, &lib, &r).unwrap();
    assert_eq!((first["audio"].as_str(), second["audio"].as_str()), (Some("voz/en off/intro-hola.mp3"), Some("voz/en off/intro-hola-2.mp3")));
    assert_eq!(second["words_file"], "voz/en off/intro-hola-2.words.json");
    assert!(lib.join("voz/en off/intro-hola-2.words.json").is_file());
    assert_eq!(second["model"], "drama-3");
    assert!(f.requests()[0].to_lowercase().contains("\r\nmodel: drama-3\r\n"));
    drop(f);
    cleanup(&data);
}

#[test]
fn a_title_is_matched_exactly_ignoring_case_among_the_searched_voices() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(vec![
        ("GET /model?".to_owned(), 200, "application/json", list(vec![voice_item(ID_B, "Ana cálida suave"), voice_item(ID_A, "ANA Cálida")])),
        tts_route(two_chunk_stream()),
    ]);
    let got = create(&data, &lib, &request("ana cálida")).unwrap();
    assert_eq!((got["voice"]["id"].as_str(), got["voice"]["title"].as_str()), (Some(ID_A), Some("ANA Cálida")));
    let reqs = f.requests();
    assert!(reqs[0].lines().next().unwrap().contains("title=ana%20c%C3%A1lida"), "{}", reqs[0]);
    assert_eq!(body_of(reqs.last().unwrap())["reference_id"], ID_A);
    drop(f);
    cleanup(&data);
}

#[test]
fn a_title_without_an_exact_match_names_up_to_five_close_titles_and_creates_nothing() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let many: Vec<Value> = (0..7).map(|i| voice_item(&format!("{i:032x}"), &format!("Ana {i}"))).collect();
    let f = fake(vec![("GET /model?".to_owned(), 200, "application/json", list(many))]);
    let e = create(&data, &lib, &request("Ana")).unwrap_err();
    assert!(e.contains("No voice is titled “Ana”"), "{e}");
    for i in 0..5 {
        assert!(e.contains(&format!("Ana {i}")), "{e}");
    }
    assert!(!e.contains("Ana 5") && !e.contains("Ana 6"), "{e}");
    assert!(f.requests().iter().all(|r| !r.starts_with("POST")), "no audio is requested");
    assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0);
    drop(f);
    let f = fake(vec![("GET /model?".to_owned(), 200, "application/json", list(vec![]))]);
    assert!(create(&data, &lib, &request("Nadie")).unwrap_err().contains("No voice is titled “Nadie”"));
    drop(f);
    cleanup(&data);
}

#[test]
fn the_request_is_checked_before_anything_is_sent() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(vec![tts_route(two_chunk_stream())]);
    let with = |edit: &dyn Fn(&mut CreateRequest)| {
        let mut r = request(ID_A);
        edit(&mut r);
        create(&data, &lib, &r).unwrap_err()
    };
    assert!(with(&|r| r.text = "   ".into()).contains("1-20000"));
    assert!(with(&|r| r.text = "a".repeat(20001)).contains("1-20000"));
    assert!(with(&|r| r.format = "flac".into()).contains("mp3, wav or opus"));
    assert!(with(&|r| r.speed = Some(0.4)).contains("0.5-2.0"));
    assert!(with(&|r| r.speed = Some(2.1)).contains("0.5-2.0"));
    assert!(with(&|r| r.language = "es_MX!".into()).contains("language"));
    assert!(with(&|r| r.model = Some("S3 Pro".into())).contains("model"));
    assert!(with(&|r| r.folder = "../out".into()).contains("folder"));
    assert!(with(&|r| r.voice = " ".into()).contains("voice"));
    assert!(f.requests().is_empty());
    assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0);
    drop(f);
    cleanup(&data);
}

#[test]
fn wav_chunks_become_one_file_with_a_single_header() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let wav = |payload: &[u8]| {
        let mut v = b"RIFF".to_vec();
        v.extend_from_slice(&(36 + payload.len() as u32).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&[16, 0, 0, 0, 1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0]);
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        v.extend_from_slice(payload);
        v
    };
    let enc = |bytes: &[u8]| {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        bytes.chunks(3).map(|c| {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            let mut s = String::new();
            for i in 0..4 {
                if i <= c.len() { s.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char) } else { s.push('=') }
            }
            s
        }).collect::<String>()
    };
    let body = event(0, 0.0, &enc(&wav(&[1, 2, 3, 4])), 0.5, &[("a", 0.0, 0.4)]) + &event(1, 0.5, &enc(&wav(&[5, 6])), 0.5, &[("b", 0.0, 0.4)]);
    let f = fake(vec![tts_route(body)]);
    let mut r = request(ID_A);
    r.format = "wav".into();
    let got = create(&data, &lib, &r).unwrap();
    let bytes = std::fs::read(lib.join(got["audio"].as_str().unwrap())).unwrap();
    assert_eq!(bytes, wav(&[1, 2, 3, 4, 5, 6]));
    drop(f);
    cleanup(&data);
}

#[test]
fn a_stream_without_audio_or_without_timings_is_an_error_and_saves_nothing() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(vec![tts_route("data: [DONE]\n\n".into())]);
    assert!(create(&data, &lib, &request(ID_A)).unwrap_err().contains("no audio"));
    drop(f);
    let f = fake(vec![tts_route(event(0, 0.0, B64_HELLO, 1.0, &[]))]);
    assert!(create(&data, &lib, &request(ID_A)).unwrap_err().contains("word timings"));
    drop(f);
    assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0);
    cleanup(&data);
}

#[test]
fn each_failure_is_explained_in_plain_words_without_the_key() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let cases: [(u16, String, &str); 7] = [
        (401, r#"{"status":401,"message":"Invalid Token"}"#.into(), "rejected the API key"),
        (402, r#"{"status":402,"message":"Payment Required"}"#.into(), "no API credit"),
        (400, r#"{"status":400,"message":"Reference not found"}"#.into(), "voice was not found"),
        (400, r#"{"status":400,"message":"text is bad"}"#.into(), "did not accept the request: text is bad"),
        (429, r#"{"status":429,"message":"concurrency_exceeded"}"#.into(), "busy"),
        (503, r#"{"status":503,"message":"high load"}"#.into(), "high load"),
        (500, format!(r#"{{"message":"boom {KEY}"}}"#), "status 500"),
    ];
    for (status, body, expect) in cases {
        let f = fake(vec![("POST /v1/tts".to_owned(), status, "application/json", body)]);
        let e = create(&data, &lib, &request(ID_A)).unwrap_err();
        assert!(e.contains(expect), "{status}: {e}");
        assert!(!e.contains(KEY), "{status}: {e}");
        drop(f);
    }
    // The same mapping serves the voice search.
    let f = fake(vec![("GET /model?".to_owned(), 401, "application/json", r#"{"status":401,"message":"Invalid Token"}"#.into())]);
    assert!(search(&data, "x", "", false, 1).unwrap_err().contains("rejected the API key"));
    drop(f);
    assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0, "a failure saves nothing");
    cleanup(&data);
}

// -------------------------------------------------------------- commands --

fn shared() -> crate::flow::Shared {
    Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()))
}

fn run(s: &crate::flow::Shared, data: &Path, name: &str, body: Value) -> Result<Value, String> {
    command_in(s, data, name, &body.to_string())
}

#[test]
fn the_commands_save_and_clear_the_key_report_only_has_key_and_refuse_unknown_fields() {
    let (data, _lib) = dirs();
    let s = shared();
    assert!(command(&s, "library.list", "{}").is_none());
    assert_eq!(run(&s, &data, "fish.set_key", json!({"key": KEY})).unwrap(), json!({"has_key": true}));
    assert!(has_key(&data));
    assert_eq!(run(&s, &data, "fish.status", json!({})).unwrap(), json!({"has_key": true, "model": "s3-pro", "models": ["s3-pro", "s3-pro-free", "s2.1-pro", "drama-3"]}));
    assert_eq!(run(&s, &data, "fish.set_model", json!({"model": "s3-pro-free"})).unwrap(), json!({"model": "s3-pro-free"}));
    assert!(!run(&s, &data, "fish.status", json!({})).unwrap().to_string().contains(KEY));
    assert!(run(&s, &data, "fish.set_key", json!({"key": "a b"})).unwrap_err().contains("API key"));
    assert!(run(&s, &data, "fish.set_key", json!({"key": KEY, "extra": 1})).unwrap_err().contains("unknown field"));
    assert!(run(&s, &data, "fish.set_key", json!({})).unwrap_err().contains("key must be a string"));
    assert!(run(&s, &data, "fish.clear_key", json!({"workspace": 1})).unwrap_err().contains("unknown field"));
    assert_eq!(run(&s, &data, "fish.clear_key", json!({})).unwrap(), json!({"has_key": false}));
    assert!(!has_key(&data));
    cleanup(&data);
}

#[test]
fn voice_commands_search_get_and_create_into_the_workspace_library() {
    let (data, _lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(vec![
        (format!("GET /model/{ID_A}"), 200, "application/json", voice_item(ID_A, "Ana").to_string()),
        ("GET /model?".to_owned(), 200, "application/json", list(vec![voice_item(ID_A, "Ana")])),
        tts_route(two_chunk_stream()),
    ]);
    let s = shared();
    let ws = s.lock().unwrap().create_workspace("Voz", Some(data.parent().unwrap().to_str().unwrap()), 1).unwrap();
    assert_eq!(run(&s, &data, "voice.search", json!({"query": "Ana", "language": "es", "mine": true, "page": 2, "workspace": ws})).unwrap()["voices"][0]["id"], ID_A);
    assert!(f.requests()[0].contains("self=true") && f.requests()[0].contains("page_number=2"));
    assert_eq!(run(&s, &data, "voice.get", json!({"id": ID_A})).unwrap()["title"], "Ana");
    let made = run(&s, &data, "voice.create", json!({"text": "Hola mundo, adiós.", "voice": "ana", "format": "mp3", "folder": "voz", "speed": 1.1, "language": "es", "workspace": ws})).unwrap();
    assert_eq!(made["audio"], "voz/hola-mundo-adios.mp3");
    assert_eq!(made["voice"], json!({"id": ID_A, "title": "Ana"}));
    assert!(data.parent().unwrap().join("media/voz/hola-mundo-adios.words.json").is_file(), "the workspace keeps its library under its root");
    assert!(run(&s, &data, "voice.create", json!({"text": "x", "voice": ID_A, "bogus": 1})).unwrap_err().contains("unknown field"));
    assert!(run(&s, &data, "voice.create", json!({"text": "x", "voice": ID_A, "speed": "fast"})).unwrap_err().contains("speed must be a number"));
    assert!(run(&s, &data, "voice.create", json!({"text": "x", "voice": ID_A, "workspace": 99})).is_err());
    assert!(run(&s, &data, "voice.search", json!({"mine": "yes"})).unwrap_err().contains("mine must be true or false"));
    drop(f);
    cleanup(&data);
}

#[test]
fn kokoro_commands_are_local_and_models_cannot_switch_providers() {
    let (data, _) = dirs();
    let s = shared();
    let ws = s.lock().unwrap().create_workspace("Local", Some(data.parent().unwrap().to_str().unwrap()), 1).unwrap();
    let path = Profile::path(&data, ws);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, r#"{"voice":"kokoro"}"#).unwrap();
    let found = run(&s, &data, "voice.search", json!({"workspace":ws,"language":"es","query":"dora"})).unwrap();
    assert_eq!(found["voices"][0]["id"], "ef_dora");
    assert_eq!(run(&s, &data, "voice.get", json!({"workspace":ws,"id":"ef_dora"})).unwrap()["languages"], json!(["es"]));
    let error = run(&s, &data, "voice.create", json!({"workspace":ws,"text":"Hola", "voice":"default","model":"s3-pro"})).unwrap_err();
    assert!(error.contains("Kokoro"), "{error}");
    cleanup(&data);
}
