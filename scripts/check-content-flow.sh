#!/usr/bin/env bash
# Real end-to-end check of the content flow: an isolated pusherd runs the owner's
# REAL `claude` and `opencode` CLIs. It spends a few small requests of their quota.
# Needs target/debug/pusherd (not built here), both CLIs logged in, python3.
set -eu
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
exec python3 -I -S - "$repo" "${PUSHER_CLAUDE_MODEL:-haiku}" "${PUSHER_OPENCODE_MODEL:-opencode/deepseek-v4.1-flash-free}" <<'PY'
import json, os, signal, socket, subprocess, sys, tempfile, time
from pathlib import Path
repo, claude_model, opencode_model = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
binary = repo / 'target/debug/pusherd'
if not binary.is_file():
    sys.exit(f'Expected {binary}')
signal.signal(signal.SIGTERM, lambda s, f: (_ for _ in ()).throw(SystemExit(143)))
with tempfile.TemporaryDirectory(prefix='pusher-flow-', dir='/tmp') as scratch:
    data = Path(scratch) / 'data'
    env = dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(data))
    sock = data / 'pusherd.sock'
    log = (Path(scratch) / 'daemon.log').open('w')
    daemon = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=subprocess.STDOUT)
    def ask(line, timeout=10):
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(timeout); s.connect(str(sock)); s.sendall(line.encode() + b'\n')
            return s.makefile().readline().rstrip('\n')
    def cmd(name, body=None, timeout=10):
        r = ask(f'{name} {json.dumps(body or {})}', timeout)
        assert r.startswith('ok '), f'{name}: {r}'
        return json.loads(r[3:])
    def job(jid, secs=240):
        end = time.time() + secs
        while time.time() < end:
            j = cmd('ai.job', {'id': jid})
            if j['state'] not in ('queued', 'running'):
                return j
            time.sleep(1)
        raise AssertionError(f'job {jid} did not finish in {secs}s')
    try:
        for _ in range(100):
            if sock.exists():
                try:
                    if ask('ping') == 'pong': break
                except OSError: pass
            time.sleep(0.05)
        info = cmd('models.get')
        installed = {p['provider']: p['installed'] for p in info['providers']}
        assert installed == {'claude': True, 'opencode': True}, installed
        print('1 providers installed:', installed)

        for provider, model in (('claude', claude_model), ('opencode', opencode_model)):
            j = job(cmd('models.test', {'provider': provider, 'model': model})['job'])
            assert j['state'] == 'done', f'{provider} test failed: {j}'
            print(f'2 connection test OK: {provider} {model}')

        cmd('models.set', {'role': 'template_analyst', 'provider': 'claude', 'model': claude_model})
        cmd('models.set', {'role': 'variant_writer', 'provider': 'opencode', 'model': opencode_model})
        media = ['/media/night walk 01.mp4', '/media/neon street.png', '/media/lofi beat.mp3']
        tid = cmd('template.create', {'name': 'Night walk reel', 'notes': 'Fast cuts, neon city mood, no voice-over, 15 seconds, lo-fi beat.', 'media': media})['id']
        t0 = time.time()
        j = job(cmd('template.analyze', {'id': tid})['job'])
        assert j['state'] == 'done', j
        t = cmd('template.get', {'id': tid})
        a = t['analysis']
        assert t['status'] == 'analyzed' and a['structure'] and a['assumptions'], t
        print(f'3 analysed by claude in {time.time()-t0:.0f}s: "{a["summary"][:70]}" | {len(a["structure"])} beats | {len(a["assumptions"])} assumptions')

        t0 = time.time()
        j = job(cmd('variants.generate', {'template_id': tid, 'count': 2})['job'])
        assert j['state'] == 'done', j
        vs = cmd('variants.list', {'template_id': tid})['variants']
        assert len(vs) == 2 and all(v['status'] == 'draft' for v in vs), vs
        for v in vs:
            assert set(v['brief']['media']) <= set(media), v['brief']['media']
        print(f'4 two variants by opencode in {time.time()-t0:.0f}s:', [v['title'] for v in vs])

        rows = cmd('usage.summary')['rows']
        by = {(r['role'], r['provider']): r for r in rows}
        assert by[('template_analyst', 'claude')]['input_tokens'] + by[('template_analyst', 'claude')]['cache_write_tokens'] > 0
        assert by[('variant_writer', 'opencode')]['input_tokens'] > 0
        for r in rows:
            print(f"5 usage {r['role']:<16} {r['provider']:<8} calls={r['calls']} fail={r['failures']} in={r['input_tokens']} out={r['output_tokens']} cost={r['cost_usd']}")
        print('ALL PASS')
    finally:
        daemon.terminate()
        try: daemon.wait(timeout=3)
        except subprocess.TimeoutExpired: daemon.kill()
PY
