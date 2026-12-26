#!/usr/bin/env bash
# End-to-end check of TikTok linking through pusherd's real socket, against a
# local stand-in for TikTok (never the real service). The "browser" is this script.
# Needs target/debug/pusherd (not built here), curl and python3.
# PUSHER_KEEP=1 leaves the daemon and its data directory running for inspection.
set -eu
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
exec python3 -I -S - "$repo" "${PUSHER_KEEP:-0}" <<'PY'
import hashlib, json, os, socket, subprocess, sys, tempfile, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
repo, keep = Path(sys.argv[1]), sys.argv[2] == '1'
binary = repo / 'target/debug/pusherd'
if not binary.is_file():
    sys.exit(f'Expected {binary}')

state = {'challenge': '', 'redirect': '', 'access': '', 'refresh': '', 'n': 0, 'revoked': [], 'followers': 4321, 'pkce': False}
def tokens():
    state['n'] += 1
    state['access'], state['refresh'] = f"act.{state['n']}", f"rft.{state['n']}"
    return {'access_token': state['access'], 'expires_in': 7200, 'open_id': 'open-xyz', 'refresh_expires_in': 15552000,
            'refresh_token': state['refresh'], 'scope': 'user.info.basic,user.info.stats,video.publish', 'token_type': 'Bearer'}
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def reply(self, obj):
        b = json.dumps(obj).encode(); self.send_response(200); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        f = dict(urllib.parse.parse_qsl(self.rfile.read(int(self.headers.get('Content-Length', 0))).decode()))
        if self.path.startswith('/v2/oauth/token'):
            if f.get('grant_type') == 'authorization_code':
                state['pkce'] = hashlib.sha256(f.get('code_verifier', '').encode()).hexdigest() == state['challenge']
                ok = state['pkce'] and f.get('code') == 'GOOD' and f.get('redirect_uri') == state['redirect'] and f.get('client_secret') == 'S3CRET'
                return self.reply(tokens() if ok else {'error': 'invalid_grant', 'error_description': 'bad code or verifier'})
            ok = f.get('refresh_token') == state['refresh']
            return self.reply(tokens() if ok else {'error': 'invalid_grant', 'error_description': 'replaced'})
        if self.path.startswith('/v2/oauth/revoke'):
            state['revoked'].append(f.get('token')); return self.reply({})
        self.reply({'error': 'not_found'})
    def do_GET(self):
        if self.headers.get('Authorization') == f"Bearer {state['access']}" and state['access']:
            return self.reply({'data': {'user': {'open_id': 'open-xyz', 'display_name': 'Cuenta Real', 'avatar_url': 'https://x/a.jpg', 'follower_count': state['followers'], 'following_count': 12, 'likes_count': 99000, 'video_count': 42}}, 'error': {'code': 'ok', 'message': ''}})
        self.reply({'data': {}, 'error': {'code': 'access_token_invalid', 'message': 'bad token'}})
fake = ThreadingHTTPServer(('127.0.0.1', 0), H); threading.Thread(target=fake.serve_forever, daemon=True).start()
base = f'http://127.0.0.1:{fake.server_port}'

if keep:
    scratch = Path(tempfile.mkdtemp(prefix='pusher-tt-', dir='/tmp'))
else:
    temporary = tempfile.TemporaryDirectory(prefix='pusher-tt-', dir='/tmp')
    scratch = Path(temporary.name)
data = scratch / 'data'
env = dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(data), PUSHER_TIKTOK_TEST_BASE=base)
daemon = subprocess.Popen([str(binary)], env=env, stdout=(scratch / 'daemon.log').open('w'), stderr=subprocess.STDOUT, start_new_session=keep)
sock = data / 'pusherd.sock'
def ask(line):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(30); s.connect(str(sock)); s.sendall(line.encode() + b'\n'); return s.makefile().readline().rstrip('\n')
def cmd(name, body=None):
    r = ask(f'{name} {json.dumps(body or {})}')
    if not r.startswith('ok '): raise AssertionError(f'{name}: {r}')
    return json.loads(r[3:])
def err(name, body):
    r = ask(f'{name} {json.dumps(body)}'); assert r.startswith('error: '), r; return r[7:]
def wait(id, want, secs=30):
    end = time.time() + secs
    while time.time() < end:
        st = cmd('account.link_status', {'id': id})
        if st['state'] == want: return st
        time.sleep(0.2)
    raise AssertionError(f'never {want}: {st}')
try:
    for _ in range(100):
        if sock.exists():
            try:
                if ask('ping') == 'pong': break
            except OSError: pass
        time.sleep(0.05)
    a = cmd('account.add', {'handle': 'cuenta.real', 'note': 'canal principal', 'hue': 1})['id']
    b = cmd('account.add', {'handle': 'segunda', 'hue': 3})['id']
    assert 'client key' in err('account.link_start', {'id': a}), 'linking without keys is refused'
    cmd('account.set_oauth', {'id': a, 'client_key': 'APPKEY', 'client_secret': 'S3CRET'})
    cmd('account.set_oauth', {'id': b, 'client_key': 'APPKEY', 'client_secret': 'S3CRET'})
    print('1 two accounts registered, keys saved privately')

    started = cmd('account.link_start', {'id': a, 'scopes': ['user.info.stats', 'video.publish']})
    q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(started['url']).query))
    assert q['client_key'] == 'APPKEY' and q['code_challenge_method'] == 'S256' and len(q['code_challenge']) == 64
    assert q['scope'] == 'user.info.basic,user.info.stats,video.publish', q['scope']
    state['challenge'], state['redirect'] = q['code_challenge'], q['redirect_uri']
    assert cmd('account.link_status', {'id': a})['state'] == 'waiting'
    port = int(q['redirect_uri'].split(':')[2].split('/')[0])
    def browser(query):
        with socket.create_connection(('127.0.0.1', port), timeout=5) as s:
            s.sendall(f'GET /callback/?{query} HTTP/1.1\r\nHost: x\r\n\r\n'.encode()); return s.makefile().readline().strip()
    assert '400' in browser(f'code=GOOD&state=forged'), 'forged state refused'
    assert cmd('account.link_status', {'id': a})['state'] == 'waiting'
    assert '200' in browser(f"code=GOOD&state={q['state']}")
    wait(a, 'linked')
    assert state['pkce'], 'the daemon sent a verifier matching the challenge'
    print('2 linked through the loopback callback; forged callback refused; PKCE verified by the fake TikTok')

    acc = {x['handle']: x for x in cmd('account.list')['accounts']}['@cuenta.real']
    assert (acc['auth_state'], acc['display_name'], acc['followers'], acc['likes'], acc['videos']) == ('linked', 'Cuenta Real', 4321, 99000, 42), acc
    blob = json.dumps(acc)
    assert 'S3CRET' not in blob and 'act.' not in blob and 'rft.' not in blob, 'no secret or token in the account list'
    tokens_file = data / 'oauth' / f'{a}.tokens.json'
    assert oct(tokens_file.stat().st_mode & 0o777) == '0o600' and oct((data / 'oauth').stat().st_mode & 0o777) == '0o700'
    print('3 profile numbers are real; tokens in a mode-600 file; nothing secret in the list')

    state['followers'] = 5000
    cmd('account.refresh_profile', {'id': a})
    assert {x['handle']: x for x in cmd('account.list')['accounts']}['@cuenta.real']['followers'] == 5000
    # The same TikTok user cannot also be linked as the second account.
    s2 = cmd('account.link_start', {'id': b}); q2 = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(s2['url']).query))
    state['challenge'], state['redirect'] = q2['code_challenge'], q2['redirect_uri']
    port = int(q2['redirect_uri'].split(':')[2].split('/')[0]); browser(f"code=GOOD&state={q2['state']}")
    assert 'already linked as @cuenta.real' in wait(b, 'failed')['error']
    assert 'Unlink it before' in err('account.set_oauth', {'id': a, 'client_key': 'X', 'client_secret': 'Y'})
    print('4 numbers refresh; the same TikTok user cannot be linked twice; keys of a linked account are locked')

    assert cmd('account.unlink', {'id': a})['warning'] is None and state['revoked'], 'TikTok was told to revoke'
    acc = {x['handle']: x for x in cmd('account.list')['accounts']}['@cuenta.real']
    assert acc['auth_state'] == 'configured' and acc['followers'] is None and not tokens_file.exists()
    print('5 unlinked: revoked on TikTok, profile and tokens forgotten, keys kept for linking again')

    # Leave a linked account behind for looking at the UI when asked to.
    s3 = cmd('account.link_start', {'id': a, 'scopes': ['user.info.stats']}); q3 = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(s3['url']).query))
    state['challenge'], state['redirect'] = q3['code_challenge'], q3['redirect_uri']
    port = int(q3['redirect_uri'].split(':')[2].split('/')[0]); browser(f"code=GOOD&state={q3['state']}"); wait(a, 'linked')
    print('6 linked again after unlinking')
    print('ALL PASS')
    if keep: print('DATA_DIR=' + str(data)); print('DAEMON_PID=' + str(daemon.pid)); print('FAKE_BASE=' + base)
finally:
    if not keep:
        daemon.terminate()
        try: daemon.wait(timeout=3)
        except subprocess.TimeoutExpired: daemon.kill(); daemon.wait()
PY
