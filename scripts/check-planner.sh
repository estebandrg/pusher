#!/usr/bin/env bash
# The Planner with a REAL model CLI (default: opencode's free model), through an isolated
# pusherd and its socket. The account is linked to a local stand-in for TikTok.
# Spends one or two small model requests. Needs target/debug/pusherd, curl, python3, opencode.
# PUSHER_PLANNER_PROVIDER / PUSHER_PLANNER_MODEL pick another model.
set -eu
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
exec python3 -I -S - "$repo" "${PUSHER_PLANNER_PROVIDER:-opencode}" "${PUSHER_PLANNER_MODEL:-opencode/deepseek-v4.1-flash-free}" <<'PY'
import hashlib, json, os, socket, sqlite3, subprocess, sys, tempfile, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
repo, provider, model = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
binary = repo / 'target/debug/pusherd'
S = {'challenge': '', 'redirect': '', 'access': ''}
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, obj):
        b = json.dumps(obj).encode(); self.send_response(200); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        f = dict(urllib.parse.parse_qsl(self.rfile.read(int(self.headers.get('Content-Length', 0))).decode()))
        if hashlib.sha256(f.get('code_verifier', '').encode()).hexdigest() == S['challenge']:
            S['access'] = 'act.1'
            return self.send({'access_token': 'act.1', 'expires_in': 7200, 'open_id': 'o1', 'refresh_expires_in': 9999999, 'refresh_token': 'r1', 'scope': 'user.info.basic,video.publish', 'token_type': 'Bearer'})
        self.send({'error': 'invalid_grant', 'error_description': 'x'})
    def do_GET(self):
        self.send({'data': {'user': {'open_id': 'o1', 'display_name': 'Cuenta Uno', 'avatar_url': ''}}, 'error': {'code': 'ok', 'message': ''}})
fake = ThreadingHTTPServer(('127.0.0.1', 0), H); threading.Thread(target=fake.serve_forever, daemon=True).start()
scratch = Path(tempfile.mkdtemp(prefix='pusher-plan-', dir='/tmp')); data = scratch / 'data'
media = scratch / 'media'; media.mkdir()
subprocess.run(['ffmpeg', '-v', 'error', '-y', '-f', 'lavfi', '-i', 'testsrc=s=640x360:d=1', '-frames:v', '1', str(media / 'neon.png')], check=True)
env = dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(data), PUSHER_TIKTOK_TEST_BASE=f'http://127.0.0.1:{fake.server_port}')
daemon = subprocess.Popen([str(binary)], env=env, stdout=(scratch / 'daemon.log').open('w'), stderr=subprocess.STDOUT)
sock = data / 'pusherd.sock'
def ask(line, t=30):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(t); s.connect(str(sock)); s.sendall(line.encode() + b'\n'); return s.makefile().readline().rstrip('\n')
def cmd(n, b=None):
    r = ask(f'{n} {json.dumps(b or {})}')
    if not r.startswith('ok '): raise AssertionError(f'{n}: {r}')
    return json.loads(r[3:])
try:
    for _ in range(100):
        if sock.exists():
            try:
                if ask('ping') == 'pong': break
            except OSError: pass
        time.sleep(0.05)
    acc = cmd('account.add', {'handle': 'cuenta.uno'})['id']
    cmd('account.set_oauth', {'id': acc, 'client_key': 'K', 'client_secret': 'S'})
    st = cmd('account.link_start', {'id': acc, 'scopes': ['video.publish']}); q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(st['url']).query))
    S['challenge'] = q['code_challenge']; port = int(q['redirect_uri'].split(':')[2].split('/')[0])
    with socket.create_connection(('127.0.0.1', port), timeout=5) as s: s.sendall(f"GET /callback/?code=C&state={q['state']} HTTP/1.1\r\nHost: x\r\n\r\n".encode()); s.makefile().readline()
    for _ in range(60):
        if cmd('account.link_status', {'id': acc})['state'] == 'linked': break
        time.sleep(0.3)
    tid = cmd('template.create', {'name': 'Night walk', 'media': [str(media / 'neon.png')]})['id']
    db = sqlite3.connect(str(data / 'pusher.db'))
    for title in ('Neon Cold Open', 'Reflection Flip'):
        db.execute("INSERT INTO variants (template_id,title,brief,status,created_at) VALUES (?,?,?,?,?)", (tid, title, json.dumps({'hook': title, 'beats': ['a'], 'media': [str(media / 'neon.png')]}), 'approved', int(time.time())))
    db.commit(); db.close()
    print(f'1 linked @cuenta.uno (stand-in), 2 approved variants; planner = {provider}/{model}')
    assert 'Planner' in ask('chat.plan ' + json.dumps({'message': 'x', 'time_zone': 'UTC'})), 'no model assigned yet is refused'
    assert ask('chat.plan ' + json.dumps({'message': 'x', 'time_zone': 'Mars/Olympus'})).startswith('error: ')
    cmd('models.set', {'role': 'planner', 'provider': provider, 'model': model})
    t0 = time.time()
    msg = 'Post both approved variants tomorrow on @cuenta.uno: one at 10:00 and the other at 18:00.'
    job = cmd('chat.plan', {'message': msg, 'time_zone': 'America/Argentina/Buenos_Aires'})['job']
    for _ in range(400):
        j = cmd('ai.job', {'id': job})
        if j['state'] not in ('queued', 'running'): break
        time.sleep(1)
    assert j['state'] == 'done', j
    plan = cmd('plan.get', {'job': job})
    print(f"2 planner answered in {time.time()-t0:.0f}s: {plan['reply'][:120]!r}")
    for p in plan['proposals']:
        print(f"   - {p['variant_title']} · {p['account']} · {p['local']} · {'ok' if p['ok'] else 'REJECTED: ' + str(p['reason'])}")
    oks = [i for i, p in enumerate(plan['proposals']) if p['ok']]
    assert oks, 'at least one proposal passed the checks'
    res = cmd('plan.accept', {'job': job, 'indexes': oks})['results']
    assert all(r['ok'] for r in res), res
    again = cmd('plan.accept', {'job': job, 'indexes': oks})['results']
    slots = cmd('slots.overview')['slots']
    assert len(slots) == len(oks), f'accepting twice created no duplicates: {len(slots)} slots'
    assert all(s['state'] == 'planned' and s['variant_id'] for s in slots), slots
    print(f'3 accepted {len(oks)} proposal(s): planned slots in the calendar; accepting again created none')
    usage = cmd('usage.summary', {'since': 0})['rows']
    print('4 usage recorded:', [(u['role'], u['provider'], u['calls']) for u in usage])
    print('ALL PASS')
finally:
    daemon.terminate()
    try: daemon.wait(timeout=5)
    except subprocess.TimeoutExpired: daemon.kill()
PY
