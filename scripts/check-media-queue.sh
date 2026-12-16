#!/usr/bin/env bash
# Headless smoke: use the existing daemon binary and stop at a controlled render error.
# Run with bash; requires Python 3 and rustc, not Cargo or a renderer.
set -eu
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
exec python3 -I -S - "$repo" <<'PY'
import os
from pathlib import Path
import signal
import struct
import subprocess
import sys
import tempfile
import zlib

repo = Path(sys.argv[1])
binary = repo / 'target/debug/pusherd'
if not binary.is_file() or not os.access(binary, os.X_OK):
    sys.exit(f'Expected an existing executable: {binary} (this check does not build it)')


def interrupted(signum, _frame):
    raise SystemExit(128 + signum)


signal.signal(signal.SIGTERM, interrupted)
signal.signal(signal.SIGINT, interrupted)

def png_chunk(kind, data):
    return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))


# Short whitespace-free root for Unix socket length and the line-based protocol.
with tempfile.TemporaryDirectory(prefix='pusher-smoke-', dir='/tmp') as scratch:
    root = Path(scratch)
    source = root / 'photo fixture.png'
    source.write_bytes(b'\x89PNG\r\n\x1a\n'
                       + png_chunk(b'IHDR', struct.pack('>2I5B', 1, 1, 8, 2, 0, 0, 0))
                       + png_chunk(b'IDAT', zlib.compress(b'\x00\xff\x00\x00'))
                       + png_chunk(b'IEND', b''))
    actual_output = root / 'render outputs'
    actual_output.mkdir()
    cli = root / 'fake hyperframes'
    cli.write_text('''#!/bin/sh
set -eu
# Require the daemon to enter the prepared project for both invocations.
[ -f index.html ] && [ -f assets/asset-1.png ] || exit 1
case "$*" in
    'check --json')
        [ "$#" -eq 2 ] && [ "$1" = check ] && [ "$2" = --json ] || exit 1
        printf '%s\\n' '{"ok":true}' ;;
    *)
        [ "$#" -eq 5 ] && [ "$1" = render ] && [ "$2" = --quality ] &&
        [ "$3" = looks ] && [ "$4" = -o ] &&
        [ "${5##*/}" = result.mp4 ] &&
        [ "${5%/*}" -ef "$SMOKE_ROOT/render outputs" ] || exit 1
        if [ -f "$SMOKE_ROOT/replay" ]; then cp "$SMOKE_ROOT/replay" "$5"; exit 0; fi
        echo 'smoke: intentional fake HyperFrames render failure' >&2
        exit 23 ;;
esac
''')
    cli.chmod(0o700)

    for module in ('client.rs', 'media.rs', 'render_paths.rs'):
        (root / module).symlink_to(repo / 'crates/pusher-gpui/src' / module)
    (root / 'smoke.rs').write_text(r'''
#![allow(dead_code)] // Standalone harness only uses part of each real module.
mod client;
mod media;
mod render_paths;

use std::{env, fs, path::PathBuf, thread, time::{Duration, Instant}};

fn main() {
    let root = PathBuf::from(env::var_os("SMOKE_ROOT").unwrap());
    let source = root.join("photo fixture.png");
    let library = media::library_dir();
    let imported = media::import(&library, &source).expect("import image fixture");
    assert_eq!(imported, library.join("photo fixture.png"));
    let png = fs::read(source).unwrap();
    assert_eq!(fs::read(&imported).unwrap(), png);
    let project = media::prepare(&library, &[imported]).expect("prepare media project");
    assert_eq!(fs::read(project.join("assets/asset-1.png")).unwrap(), png);
    let html = fs::read_to_string(project.join("index.html")).unwrap();
    assert!(html.contains(r#"data-width="1080" data-height="1920""#));
    assert!(html.contains(r#"src="assets/asset-1.png" data-start="0" data-duration="2""#));
    assert!(project.to_str().unwrap().contains(' '));

    let paths = render_paths::RenderPaths::new(project.clone(), root.join("render outputs"), "result.mp4".into(), true).unwrap();
    assert_eq!(paths.project.canonicalize().unwrap(), project.canonicalize().unwrap());
    let client = client::DaemonClient::from_env();
    let delay = Duration::from_millis(50);
    let start = Instant::now();
    while !client.ping() {
        assert!(start.elapsed() < Duration::from_secs(3), "daemon never answered ping");
        thread::sleep(delay);
    }
    let reply = client.enqueue(paths.project.to_str().unwrap(), paths.output.to_str().unwrap())
        .expect("enqueue over Unix socket");
    let id = reply.strip_prefix("ok ").and_then(|id| id.parse::<i64>().ok())
        .filter(|&id| id > 0).unwrap_or_else(|| panic!("unexpected enqueue reply: {reply}"));
    let start = Instant::now();
    loop {
        let status = client.status(id).expect("poll job status over Unix socket");
        match status.as_str() {
            "failed: render failed: smoke: intentional fake HyperFrames render failure" => break,
            "queued" | "rendering" if start.elapsed() < Duration::from_secs(5) => thread::sleep(delay),
            _ => panic!("unexpected job {id} status: {status}"),
        }
    }
    assert!(!paths.actual_output.exists());
    if let Some(fixture) = env::var_os("PUSHER_SMOKE_MP4") {
        fs::copy(fixture, root.join("replay")).unwrap();
        let reply = client.enqueue(paths.project.to_str().unwrap(), paths.output.to_str().unwrap()).unwrap();
        let id = reply.strip_prefix("ok ").unwrap().parse().unwrap();
        let start = Instant::now();
        loop {
            let status = client.status(id).unwrap();
            if status == "ready" { break; }
            assert!(matches!(status.as_str(), "queued" | "rendering") && start.elapsed() < Duration::from_secs(5), "{status}");
            thread::sleep(delay);
        }
        let imported = media::import(&library, &paths.actual_output).unwrap();
        assert_eq!(fs::read(imported).unwrap(), fs::read(root.join("replay")).unwrap());
        println!("PASS: fixture MP4 verified by daemon and reimported into library (no encoding).");
    }
    paths.cleanup();
    assert!(!paths.project.exists());
}
''')
    env = dict(os.environ, PUSHER_DATA_DIR=str(root / 'isolated data'),
               PUSHER_HF_CLI=str(cli), SMOKE_ROOT=str(root), TMPDIR=str(root))
    subprocess.run(['rustc', '--edition=2021', 'smoke.rs', '-o', 'smoke'],
                   cwd=root, env=env, check=True, timeout=8)
    with (root / 'daemon.log').open('w+') as log:
        daemon = subprocess.Popen([binary], cwd=root, env=env, stdout=log, stderr=log)
        try:
            subprocess.run([root / 'smoke'], cwd=root, env=env, check=True, timeout=9)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            log.seek(0)
            print(log.read(), file=sys.stderr, end='')
            raise
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=2)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()

print('PASS: image import/preparation and daemon enqueue/status with spaces via aliases; expected render failure propagated. No MP4 was rendered.')
PY
