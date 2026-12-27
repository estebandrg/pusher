//! Lets Instagram download one rendered video. Instagram Login has no local
//! upload: Meta fetches a public `video_url` itself, with HEAD and ranged GET
//! requests. So for the length of one publish the daemon serves exactly one
//! file, read-only, on a loopback port under an unguessable path, and (when the
//! owner has no public address of their own) can start a `cloudflared` quick
//! tunnel to it. Nothing else is ever served; the path is a random token, not
//! derived from any file name, so no traversal is possible; the token is never
//! logged. Dropping the guard closes the port.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

pub struct Served {
    port: u16,
    paths: Vec<String>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join(); // the listener closes when the loop sees the flag
        }
    }
}

impl Served {
    /// Serve `file` on `127.0.0.1:port` (0 = any free port).
    pub fn start(file: &Path, port: u16) -> Result<Self, String> {
        Self::start_many(&[file.to_path_buf()], port)
    }

    /// Serve several files on one port, each under its own unguessable path (see `paths`, in the same order).
    /// A JPEG or WebP is served under `/p/<token>.jpg|.webp`, anything else as a video under `/v/<token>.mp4`.
    pub fn start_many(files: &[PathBuf], port: u16) -> Result<Self, String> {
        if files.is_empty() {
            return Err("There is nothing to serve.".into());
        }
        for file in files {
            let meta = std::fs::metadata(file).map_err(|e| format!("Cannot read the file: {e}"))?;
            if !meta.is_file() || meta.len() == 0 {
                return Err("The file to serve is missing or empty.".into());
            }
        }
        // A fixed port may still be held for a moment by the previous publish's server: wait for it briefly.
        let mut tries = 0;
        let listener = loop {
            match TcpListener::bind(("127.0.0.1", port)) {
                Ok(l) => break l,
                Err(_) if port != 0 && tries < 30 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(format!("Pusher cannot listen on 127.0.0.1:{port} to hand the file over ({e}). Is another program using that port?")),
            }
        };
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let mut routes: Vec<(String, PathBuf)> = Vec::new();
        for file in files {
            let token = pusher_core::tiktok::hex(&crate::tiktok::random_bytes(24)?);
            let path = match photo_extension(file) {
                Some(ext) => format!("/p/{token}.{ext}"),
                None => format!("/v/{token}.mp4"),
            };
            routes.push((path, file.clone()));
        }
        let paths = routes.iter().map(|(p, _)| p.clone()).collect();
        let routes = Arc::new(routes);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            // The port is reachable from the internet through the tunnel: bound what outsiders can hold.
            let open = Arc::new(());
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if Arc::strong_count(&open) > MAX_CONNECTIONS {
                            let _ = stream.set_nonblocking(false);
                            reply(&mut stream, "503 Service Unavailable", &[("Content-Length", "0".into())]);
                            continue;
                        }
                        let (routes, flag, held) = (routes.clone(), flag.clone(), open.clone());
                        std::thread::spawn(move || {
                            handle(stream, &routes, &flag);
                            drop(held);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        });
        Ok(Self { port, paths, stop, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The path under the public address, e.g. `/v/<token>.mp4`.
    pub fn path(&self) -> &str {
        &self.paths[0]
    }

    /// Every served path, in the order the files were given.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }
}

const MAX_CONNECTIONS: usize = 16;

/// `jpg` or `webp` for a photo (`jpeg` is served as `jpg`), `None` for anything else.
fn photo_extension(path: &Path) -> Option<&'static str> {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("jpg" | "jpeg") => Some("jpg"),
        Some("webp") => Some("webp"),
        _ => None,
    }
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        _ => "video/mp4",
    }
}

fn reply(stream: &mut TcpStream, status: &str, headers: &[(&str, String)]) {
    let mut out = format!("HTTP/1.1 {status}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n");
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    let _ = stream.write_all(out.as_bytes());
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n` against a file of `len` bytes: the inclusive range, or `Err` for 416.
/// `None` when there is no (single) range header to honour.
fn parse_range(value: &str, len: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = value.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None; // several ranges: answer the whole file, which is always allowed
    }
    let (a, b) = spec.split_once('-')?;
    let range = match (a.trim(), b.trim()) {
        ("", n) => n.parse::<u64>().ok().filter(|n| *n > 0).map(|n| (len.saturating_sub(n), len - 1)),
        (a, "") => a.parse::<u64>().ok().map(|a| (a, len - 1)),
        (a, b) => a.parse::<u64>().ok().zip(b.parse::<u64>().ok()).map(|(a, b)| (a, b.min(len - 1))),
    };
    Some(match range {
        Some((a, b)) if a <= b && a < len => Ok((a, b)),
        _ => Err(()),
    })
}

fn handle(mut stream: TcpStream, routes: &[(String, PathBuf)], stop: &AtomicBool) {
    let _ = stream.set_nonblocking(false);
    let Some(head) = crate::tiktok::read_head(&mut stream) else { return };
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let range = lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("range")).map(|(_, v)| v.to_owned()));
    if method != "GET" && method != "HEAD" {
        return reply(&mut stream, "405 Method Not Allowed", &[("Allow", "GET, HEAD".into()), ("Content-Length", "0".into())]);
    }
    // Exactly the token path (a query string is ignored); anything else is not there.
    let Some(file) = routes.iter().find(|(route, _)| target.split('?').next() == Some(route.as_str())).map(|(_, f)| f) else {
        return reply(&mut stream, "404 Not Found", &[("Content-Length", "0".into())]);
    };
    let Ok(mut f) = std::fs::File::open(file.as_path()) else {
        return reply(&mut stream, "404 Not Found", &[("Content-Length", "0".into())]);
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else { return };
    let ctype = ("Content-Type", content_type(file.as_path()).to_owned());
    let (status, from, to, mut headers) = match range.as_deref().and_then(|r| parse_range(r, len)) {
        None => ("200 OK", 0, len - 1, vec![]),
        Some(Ok((a, b))) => ("206 Partial Content", a, b, vec![("Content-Range", format!("bytes {a}-{b}/{len}"))]),
        Some(Err(())) => return reply(&mut stream, "416 Range Not Satisfiable", &[("Content-Range", format!("bytes */{len}")), ("Content-Length", "0".into())]),
    };
    headers.extend([ctype, ("Accept-Ranges", "bytes".into()), ("Content-Length", (to - from + 1).to_string())]);
    reply(&mut stream, status, &headers);
    if method == "HEAD" || f.seek(SeekFrom::Start(from)).is_err() {
        return;
    }
    let mut left = to - from + 1;
    let mut buf = vec![0u8; 64 * 1024];
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    while left > 0 && !stop.load(Ordering::SeqCst) {
        let want = (left as usize).min(buf.len());
        let Ok(n) = f.read(&mut buf[..want]) else { return };
        if n == 0 || stream.write_all(&buf[..n]).is_err() {
            return;
        }
        left -= n as u64;
    }
}

// ----------------------------------------------------------- the tunnel --

/// Where `cloudflared` is, if the owner installed it.
pub fn find_cloudflared() -> Option<PathBuf> {
    #[cfg(test)]
    if FORCE_NO_TUNNEL.load(Ordering::SeqCst) {
        return None;
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("cloudflared")).find(|p| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

#[cfg(test)]
pub static FORCE_NO_TUNNEL: AtomicBool = AtomicBool::new(false);

/// A `cloudflared` quick tunnel to a local port; stopped when dropped.
pub struct Tunnel {
    child: Child,
    pub url: String,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `https://….trycloudflare.com` address in a line of cloudflared's output.
pub fn quick_tunnel_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let url: String = line[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '/')).collect();
    let host = url.strip_prefix("https://")?.split('/').next()?;
    (host.ends_with(".trycloudflare.com") && host.len() > ".trycloudflare.com".len() && host != "api.trycloudflare.com").then(|| format!("https://{host}"))
}

impl Tunnel {
    pub fn start(binary: &Path, port: u16, wait: Duration) -> Result<Self, String> {
        let mut child = Command::new(binary)
            .args(["tunnel", "--no-autoupdate", "--url", &format!("http://127.0.0.1:{port}")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cloudflared could not start ({e})."))?;
        let (tx, rx) = mpsc::channel();
        // Its address appears in the log; keep draining so it never blocks on a full pipe.
        let mut readers = Vec::new();
        if let Some(o) = child.stdout.take() {
            readers.push(Box::new(o) as Box<dyn Read + Send>);
        }
        if let Some(e) = child.stderr.take() {
            readers.push(Box::new(e) as Box<dyn Read + Send>);
        }
        for r in readers {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(r).lines().map_while(Result::ok) {
                    if let Some(u) = quick_tunnel_url(&line) {
                        let _ = tx.send(u);
                    }
                }
            });
        }
        drop(tx); // only the readers keep the channel open
        let deadline = Instant::now() + wait;
        let mut tunnel = Self { child, url: String::new() };
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(u) => {
                    tunnel.url = u;
                    return Ok(tunnel);
                }
                Err(_) if Instant::now() >= deadline => return Err("cloudflared did not give a public address in time.".into()),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("cloudflared stopped without giving a public address.".into()),
                Err(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, method: &str, path: &str, extra: &str) -> (String, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: x\r\n{extra}Connection: close\r\n\r\n").as_bytes()).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        let i = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        (String::from_utf8_lossy(&out[..i]).into_owned(), out[i + 4..].to_vec())
    }

    #[test]
    fn only_the_token_path_is_served_with_head_ranges_and_correct_lengths_and_it_closes() {
        let dir = std::env::temp_dir().join(format!("pusher-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("secret-name.mp4");
        let bytes: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&file, &bytes).unwrap();
        std::fs::write(dir.join("other.txt"), b"private").unwrap();
        let served = Served::start(&file, 0).unwrap();
        let (port, path) = (served.port(), served.path().to_owned());
        assert!(path.starts_with("/v/") && path.ends_with(".mp4") && !path.contains("secret-name") && path.len() > 40);
        let (h, body) = get(port, "GET", &path, "");
        assert!(h.starts_with("HTTP/1.1 200") && h.contains("Content-Length: 100000") && h.contains("Content-Type: video/mp4") && h.contains("Accept-Ranges: bytes"), "{h}");
        assert_eq!(body, bytes);
        let (h, body) = get(port, "HEAD", &path, "");
        assert!(h.starts_with("HTTP/1.1 200") && h.contains("Content-Length: 100000") && body.is_empty());
        let (h, body) = get(port, "GET", &path, "Range: bytes=10-19\r\n");
        assert!(h.starts_with("HTTP/1.1 206") && h.contains("Content-Range: bytes 10-19/100000") && h.contains("Content-Length: 10"), "{h}");
        assert_eq!(body, &bytes[10..20]);
        assert_eq!(get(port, "GET", &path, "Range: bytes=99990-\r\n").1, &bytes[99_990..]);
        assert_eq!(get(port, "GET", &path, "Range: bytes=-5\r\n").1, &bytes[99_995..]);
        assert_eq!(get(port, "GET", &path, "Range: bytes=99000-999999\r\n").1.len(), 1000, "an end past the file is cut to it");
        assert!(get(port, "GET", &path, "Range: bytes=200000-\r\n").0.starts_with("HTTP/1.1 416"));
        // Nothing else: other paths, traversal, other files, other methods.
        for bad in ["/", "/v/", "/other.txt", "/v/../other.txt", "/v/%2e%2e/other.txt", "/secret-name.mp4", &format!("{path}x"), &format!("{}/", path), &format!("/{path}"), &path.replacen("/v/", "/v//", 1), &path.replacen("/v/", "/v%2f", 1), &path.replacen("/v/", "%2fv%2f", 1)] {
            assert!(get(port, "GET", bad, "").0.starts_with("HTTP/1.1 404"), "{bad}");
        }
        assert!(get(port, "POST", &path, "").0.starts_with("HTTP/1.1 405"));
        drop(served);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "closed with the publish");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_photos_are_served_each_under_its_own_token_with_their_type_and_it_closes() {
        let dir = std::env::temp_dir().join(format!("pusher-media-many-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("one.JPEG"), dir.join("two.webp"));
        std::fs::write(&a, b"jpeg bytes").unwrap();
        std::fs::write(&b, b"webp bytes!").unwrap();
        let served = Served::start_many(&[a, b], 0).unwrap();
        let (port, paths) = (served.port(), served.paths().to_vec());
        assert!(paths[0].starts_with("/p/") && paths[0].ends_with(".jpg") && paths[1].starts_with("/p/") && paths[1].ends_with(".webp") && paths[0] != paths[1]);
        let (h, body) = get(port, "GET", &paths[0], "");
        assert!(h.starts_with("HTTP/1.1 200") && h.contains("Content-Type: image/jpeg") && h.contains("Content-Length: 10"), "{h}");
        assert_eq!(body, b"jpeg bytes");
        let (h, body) = get(port, "GET", &paths[1], "");
        assert!(h.contains("Content-Type: image/webp"), "{h}");
        assert_eq!(body, b"webp bytes!");
        assert!(get(port, "GET", &paths[0].replace(".jpg", ".png"), "").0.starts_with("HTTP/1.1 404"));
        assert!(Served::start_many(&[], 0).is_err());
        drop(served);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_clients_are_capped_and_dropped_after_the_head_deadline() {
        let file = std::env::temp_dir().join(format!("pusher-media-cap-{}.mp4", std::process::id()));
        std::fs::write(&file, b"video").unwrap();
        let served = Served::start(&file, 0).unwrap();
        let idle: Vec<TcpStream> = (0..MAX_CONNECTIONS).map(|_| TcpStream::connect(("127.0.0.1", served.port())).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(200));
        let mut extra = TcpStream::connect(("127.0.0.1", served.port())).unwrap();
        let mut answer = String::new();
        let _ = extra.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        std::thread::sleep(Duration::from_millis(3500));
        assert!(get(served.port(), "GET", served.path(), "").0.starts_with("HTTP/1.1 200"));
        drop(idle);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_missing_or_empty_file_is_refused_and_tunnel_addresses_are_read_only_when_they_are_cloudflares() {
        assert!(Served::start(Path::new("/nonexistent/x.mp4"), 0).is_err());
        assert_eq!(quick_tunnel_url("2024 INF |  https://fun-name-1.trycloudflare.com  |").as_deref(), Some("https://fun-name-1.trycloudflare.com"));
        assert_eq!(quick_tunnel_url("Post \"https://api.trycloudflare.com/tunnel\": failed"), None, "cloudflare's own API is not the tunnel");
        for no in ["https://evil.example/x.trycloudflare.com", "http://a.trycloudflare.com", "https://trycloudflare.com", "nothing"] {
            assert_eq!(quick_tunnel_url(no), None, "{no}");
        }
    }
}
