use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Mutex, MutexGuard};

/// `PUSHER_OPENAI_TEST_BASE` is process-wide: tests that set it run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

const KEY: &str = "sk-test-SECRET-123";
// "hello" / "world" as base64 stand in for image bytes.
const B64_A: &str = "aGVsbG8=";
const B64_B: &str = "d29ybGQ=";

struct Fake {
    _g: MutexGuard<'static, ()>,
    seen: std::sync::Arc<Mutex<Vec<String>>>,
}

fn set_base(v: &str) {
    // Tests that touch it hold SERIAL, so no other thread reads the environment meanwhile.
    unsafe { std::env::set_var("PUSHER_OPENAI_TEST_BASE", v) };
}

fn fake(status: u16, reply: String) -> Fake {
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        if let Ok((mut s, _)) = l.accept() {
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
            log.lock().unwrap().push(String::from_utf8_lossy(&buf).to_string());
            let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    set_base(&format!("http://127.0.0.1:{port}"));
    Fake { _g: g, seen }
}

fn dirs() -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("pusher-openai-{}-{}", std::process::id(), crate::scheduler::unix_now() * 1000 + rand_tail()));
    let (data, lib) = (root.join("data"), root.join("media"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&lib).unwrap();
    (data, lib)
}

fn rand_tail() -> i64 {
    use std::sync::atomic::{AtomicI64, Ordering};
    static N: AtomicI64 = AtomicI64::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

fn cleanup(data: &Path) {
    let _ = std::fs::remove_dir_all(data.parent().unwrap());
}

fn ok_reply(items: &[&str]) -> String {
    json!({"data": items.iter().map(|b| json!({"b64_json": b})).collect::<Vec<_>>()}).to_string()
}

#[allow(clippy::type_complexity)]
fn make(data: &Path, lib: &Path, n: u32, size: &str, format: &str, folder: &str) -> Result<Vec<PathBuf>, String> {
    generate_photos(data, "gpt-image-2.6-flare", "Dark fitness person facing a mirror, from behind!", n, size, "auto", format, lib, folder)
}

#[test]
fn photos_are_decoded_written_into_the_folder_named_from_the_prompt_and_the_key_stays_off_argv() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let f = fake(200, ok_reply(&[B64_A, B64_B]));
    let files = make(&data, &lib, 2, "1024x1536", "png", "fitness-img").unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0], lib.join("fitness-img/dark-fitness-person-facing-a-mirror.png"));
    assert_eq!(files[1], lib.join("fitness-img/dark-fitness-person-facing-a-mirror-2.png"));
    assert_eq!(std::fs::read(&files[0]).unwrap(), b"hello");
    assert_eq!(std::fs::read(&files[1]).unwrap(), b"world");
    let sent = f.seen.lock().unwrap()[0].clone();
    assert!(sent.starts_with("POST /v1/images/generations"), "{sent}");
    assert!(sent.contains(&format!("Bearer {KEY}")));
    for needle in ["\"model\":\"gpt-image-2.6-flare\"", "\"n\":2", "\"size\":\"1024x1536\"", "\"output_format\":\"png\""] {
        assert!(sent.contains(needle), "{needle} in {sent}");
    }
    drop(f);
    // A second batch with the same words takes the next free suffixes.
    let f = fake(200, ok_reply(&[B64_A]));
    let again = make(&data, &lib, 1, "1024x1536", "png", "fitness-img").unwrap();
    assert_eq!(again[0], lib.join("fitness-img/dark-fitness-person-facing-a-mirror-3.png"));
    drop(f);
    cleanup(&data);
}

#[test]
fn n_size_format_quality_folder_and_model_are_checked_before_calling_openai() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    // No server: any call would fail with "Could not reach", so these must be refused earlier.
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for n in [0, 11] {
        assert!(make(&data, &lib, n, "1024x1536", "png", "f").unwrap_err().contains("1-10"), "{n}");
    }
    for size in ["1000x1536", "1024", "axb", "1024x1536x2", "0x16", "16x99999", "-16x16", "1024 x1536"] {
        assert!(make(&data, &lib, 1, size, "png", "f").unwrap_err().contains("multiples of 16"), "{size}");
    }
    assert!(make(&data, &lib, 1, "1024x1536", "gif", "f").unwrap_err().contains("png, jpeg or webp"));
    assert!(generate_photos(&data, "gpt-image-2.6-flare", "x", 1, "1024x1536", "ultra", "png", &lib, "f").unwrap_err().contains("quality"));
    assert!(generate_photos(&data, "gpt-4o", "x", 1, "1024x1536", "auto", "png", &lib, "f").unwrap_err().contains("image model"));
    assert!(generate_photos(&data, "gpt-image-2.6-flare", "  ", 1, "1024x1536", "auto", "png", &lib, "f").is_err());
    for folder in ["../out", ".trash", "a/../b", "/etc"] {
        assert!(make(&data, &lib, 1, "1024x1536", "png", folder).is_err(), "{folder}");
    }
    assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0, "a refused request creates nothing");
    drop(_g);
    cleanup(&data);
}

#[test]
fn a_folder_that_is_a_symlink_is_refused() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let outside = data.parent().unwrap().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, lib.join("link")).unwrap();
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    assert!(make(&data, &lib, 1, "1024x1536", "png", "link").unwrap_err().contains("not a plain folder"));
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    drop(_g);
    cleanup(&data);
}

#[test]
fn a_missing_key_says_where_to_add_it() {
    let (data, lib) = dirs();
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    assert!(make(&data, &lib, 1, "1024x1536", "png", "f").unwrap_err().contains("No OpenAI API key"));
    drop(_g);
    cleanup(&data);
}

#[test]
fn openai_errors_are_explained_without_the_key() {
    let cases = [
        (401, r#"{"error":{"message":"Incorrect API key provided: sk-test-SECRET-123.","code":"invalid_api_key"}}"#, "rejected the API key"),
        (429, r#"{"error":{"message":"Rate limit reached","code":"rate_limit_exceeded"}}"#, "rate limit"),
        (429, r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#, "credit or quota"),
        (400, r#"{"error":{"message":"Your request was rejected by the safety system.","code":"moderation_blocked"}}"#, "content policy"),
        (500, "oops", "problem on its side"),
    ];
    for (status, body, want) in cases {
        let (data, lib) = dirs();
        set_key(&data, KEY).unwrap();
        let f = fake(status, body.to_owned());
        let err = make(&data, &lib, 1, "1024x1536", "png", "f").unwrap_err();
        assert!(err.contains(want), "{status}: {err}");
        assert!(!err.contains(KEY) && !err.contains("SECRET"), "{err}");
        assert!(std::fs::read_dir(lib.join("f")).unwrap().next().is_none(), "nothing saved on error");
        drop(f);
        cleanup(&data);
    }
}

#[test]
fn an_unreachable_server_error_has_no_key() {
    let (data, lib) = dirs();
    set_key(&data, KEY).unwrap();
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    set_base("http://127.0.0.1:1"); // a closed port
    let err = make(&data, &lib, 1, "1024x1536", "png", "f").unwrap_err();
    assert!(err.starts_with("Could not reach OpenAI") && !err.contains(KEY), "{err}");
    drop(_g);
    cleanup(&data);
}

#[test]
fn the_key_file_is_owner_only_never_listed_and_can_be_cleared() {
    let (data, _lib) = dirs();
    assert!(!has_key(&data));
    assert!(set_key(&data, "  ").is_err() && set_key(&data, "a b").is_err() && set_key(&data, "k\nj").is_err());
    assert!(!has_key(&data), "a refused key saves nothing");
    set_key(&data, KEY).unwrap();
    assert!(has_key(&data));
    let file = data.join("openai/key");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(data.join("openai")).unwrap().permissions().mode() & 0o777, 0o700);
    let err = set_key(&data, &"k".repeat(500)).unwrap_err();
    assert!(!err.contains("kkkk"));
    clear_key(&data).unwrap();
    assert!(!has_key(&data));
    clear_key(&data).unwrap();
    cleanup(&data);
}

#[test]
fn only_a_loopback_test_base_is_honoured() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    set_base("https://evil.example");
    assert_eq!(base(), (API_BASE.to_owned(), false));
    set_base("http://127.0.0.1:99/");
    assert_eq!(base(), ("http://127.0.0.1:99".to_owned(), true));
    unsafe { std::env::remove_var("PUSHER_OPENAI_TEST_BASE") };
    assert_eq!(base(), (API_BASE.to_owned(), false));
}
