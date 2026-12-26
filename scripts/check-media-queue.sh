#!/usr/bin/env bash
# Headless smoke: use the existing daemon binary and stop at a controlled render error.
# Run with bash; requires Python 3 and the offline Cargo workspace, not a renderer.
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

    env = dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(root / 'isolated data'),
               PUSHER_HF_CLI=str(cli), SMOKE_ROOT=str(root), TMPDIR=str(root))
    with (root / 'daemon.log').open('w+') as log:
        daemon = subprocess.Popen([binary], cwd=root, env=env, stdout=log, stderr=log)
        try:
            check = subprocess.run(
                ['cargo', 'test', '--offline', '--locked', '-p', 'pusher-gpui',
                 'library::queue_smoke::media_queue_round_trip', '--', '--ignored', '--exact', '--nocapture'],
                cwd=repo, env=env, check=True, timeout=600, stdout=subprocess.PIPE, text=True)
            print(check.stdout, end='')
            if '1 passed; 0 failed' not in check.stdout:
                raise RuntimeError('the media integration test did not run')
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

print('PASS: image import/preparation and daemon enqueue/status with spaces via aliases; expected render failure propagated.')
PY
