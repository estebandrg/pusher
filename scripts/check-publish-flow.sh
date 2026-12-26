#!/usr/bin/env bash
# End-to-end: approved variant -> scheduled (video composed) -> rendered -> published,
# through a real pusherd and its socket, against a local stand-in for TikTok.
# By default the renderer is a fake CLI that emits a real 1080x1920 MP4 (fast, no Chrome).
# PUSHER_REAL_RENDER=1 uses the pinned HyperFrames CLI and Chrome (needs ~2 GB of free RAM).
# Needs target/debug/pusherd (not built here), ffmpeg/ffprobe, curl, python3.
set -eu
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
exec python3 -I -S - "$repo" "${PUSHER_REAL_RENDER:-0}" <<'PY'
import hashlib, json, os, socket, sqlite3, subprocess, sys, tempfile, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
repo, real = Path(sys.argv[1]), sys.argv[2] == '1'
binary = repo / 'target/debug/pusherd'
if not binary.is_file(): sys.exit(f'Expected {binary}')

S = {'challenge': '', 'redirect': '', 'access': '', 'refresh': '', 'n': 0, 'init': None, 'uploads': [], 'sha': hashlib.sha256(), 'status_calls': 0}
def tokens():
    S['n'] += 1; S['access'], S['refresh'] = f"act.{S['n']}", f"rft.{S['n']}"
    return {'access_token': S['access'], 'expires_in': 7200, 'open_id': 'open-1', 'refresh_expires_in': 15552000, 'refresh_token': S['refresh'], 'scope': 'user.info.basic,user.info.stats,video.publish', 'token_type': 'Bearer'}
class H(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def send(self, code, obj=None, raw=None):
        b = raw if raw is not None else json.dumps(obj).encode()
        self.send_response(code); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def authed(self): return self.headers.get('Authorization') == f"Bearer {S['access']}" and S['access']
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        if self.path.startswith('/v2/oauth/token'):
            f = dict(urllib.parse.parse_qsl(body.decode()))
            if f.get('grant_type') == 'authorization_code':
                ok = hashlib.sha256(f.get('code_verifier', '').encode()).hexdigest() == S['challenge'] and f.get('code') == 'GOOD' and f.get('redirect_uri') == S['redirect']
                return self.send(200, tokens() if ok else {'error': 'invalid_grant', 'error_description': 'bad'})
            return self.send(200, tokens() if f.get('refresh_token') == S['refresh'] else {'error': 'invalid_grant', 'error_description': 'old'})
        if self.path.startswith('/v2/oauth/revoke'): return self.send(200, {})
        if not self.authed(): return self.send(200, {'data': {}, 'error': {'code': 'access_token_invalid', 'message': 'x'}})
        if self.path.startswith('/v2/post/publish/creator_info'):
            return self.send(200, {'data': {'creator_username': 'cuenta', 'creator_nickname': 'Cuenta', 'privacy_level_options': ['SELF_ONLY', 'MUTUAL_FOLLOW_FRIENDS'], 'comment_disabled': False, 'duet_disabled': False, 'stitch_disabled': False, 'max_video_post_duration_sec': 300}, 'error': {'code': 'ok', 'message': ''}})
        if self.path.startswith('/v2/post/publish/video/init'):
            S['init'] = json.loads(body)
            return self.send(200, {'data': {'publish_id': 'v_pub_file~v2-1.7', 'upload_url': f'http://127.0.0.1:{self.server.server_port}/upload/?upload_id=1'}, 'error': {'code': 'ok', 'message': ''}})
        if self.path.startswith('/v2/post/publish/status'):
            S['status_calls'] += 1
            st = 'PUBLISH_COMPLETE' if S['status_calls'] >= 2 else 'PROCESSING_UPLOAD'
            return self.send(200, {'data': {'status': st}, 'error': {'code': 'ok', 'message': ''}})
        self.send(404, {'error': 'not_found'})
    def do_PUT(self):
        n = int(self.headers.get('Content-Length', 0)); data = self.rfile.read(n)
        a, b, total = [int(x) for x in self.headers['Content-Range'].replace('bytes ', '').replace('/', '-').split('-')]
        S['uploads'].append((a, b, total, self.headers.get('Content-Type'))); S['sha'].update(data)
        self.send(201 if b + 1 == total else 206, raw=b'')
    def do_GET(self):
        if self.authed():
            return self.send(200, {'data': {'user': {'open_id': 'open-1', 'display_name': 'Cuenta Uno', 'avatar_url': '', 'follower_count': 10, 'following_count': 1, 'likes_count': 5, 'video_count': 2}}, 'error': {'code': 'ok', 'message': ''}})
        self.send(200, {'data': {}, 'error': {'code': 'access_token_invalid', 'message': 'x'}})
fake = ThreadingHTTPServer(('127.0.0.1', 0), H); threading.Thread(target=fake.serve_forever, daemon=True).start()

temporary = tempfile.TemporaryDirectory(prefix='pusher-pub-', dir='/tmp')
scratch = Path(temporary.name)
data = scratch / 'data'
media = scratch / 'media files'; media.mkdir()
def ff(args, out): subprocess.run(['ffmpeg', '-v', 'error', '-y', *args, str(out)], check=True, timeout=60)
ff(['-f', 'lavfi', '-i', 'testsrc=s=640x360:d=1', '-frames:v', '1'], media / 'neon street.png')
ff(['-f', 'lavfi', '-i', 'color=c=0xf65e9f:s=360x640:d=2:r=15', '-pix_fmt', 'yuv420p'], media / 'night walk.mp4')
ff(['-f', 'lavfi', '-i', 'anullsrc=r=44100:cl=mono:d=6'], media / 'lofi beat.mp3')
fixture = scratch / 'fixture.mp4'
ff(['-f', 'lavfi', '-i', 'color=c=0xf65e9f:s=1080x1920:d=4:r=30', '-pix_fmt', 'yuv420p'], fixture)
cli = os.environ.get('PUSHER_HF_CLI') or str(repo / 'tools/hyperframes/node_modules/.bin/hyperframes')
if not real:
    fake_cli = scratch / 'fake-hf'
    fake_cli.write_text(f'#!/bin/sh\ncase "$1" in check) echo \'{{"ok":true}}\' ;; render) cp "{fixture}" "$5" ;; *) exit 2 ;; esac\n'); fake_cli.chmod(0o700); cli = str(fake_cli)
env = dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(data), PUSHER_TIKTOK_TEST_BASE=f'http://127.0.0.1:{fake.server_port}', PUSHER_HF_CLI=cli)
daemon = subprocess.Popen([str(binary)], env=env, cwd=str(repo), stdout=(scratch / 'daemon.log').open('w'), stderr=subprocess.STDOUT)
sock = data / 'pusherd.sock'
def ask(line, t=30):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(t); s.connect(str(sock)); s.sendall(line.encode() + b'\n'); return s.makefile().readline().rstrip('\n')
def cmd(name, body=None):
    r = ask(f'{name} {json.dumps(body or {})}')
    if not r.startswith('ok '): raise AssertionError(f'{name}: {r}')
    return json.loads(r[3:])
def err(name, body): r = ask(f'{name} {json.dumps(body)}'); assert r.startswith('error: '), r; return r[7:]
def until(fn, secs, what):
    end = time.time() + secs; last = None
    while time.time() < end:
        last = fn()
        if last: return last
        time.sleep(0.5)
    raise AssertionError(f'timed out waiting for {what}: {last}')
try:
    for _ in range(100):
        if sock.exists():
            try:
                if ask('ping') == 'pong': break
            except OSError: pass
        time.sleep(0.05)
    acc = cmd('account.add', {'handle': 'cuenta.uno'})['id']
    cmd('account.set_oauth', {'id': acc, 'client_key': 'APP', 'client_secret': 'PASS'})
    st = cmd('account.link_start', {'id': acc, 'scopes': ['user.info.stats', 'video.publish']})
    q = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(st['url']).query)); S['challenge'], S['redirect'] = q['code_challenge'], q['redirect_uri']
    port = int(q['redirect_uri'].split(':')[2].split('/')[0])
    with socket.create_connection(('127.0.0.1', port), timeout=5) as s: s.sendall(f"GET /callback/?code=GOOD&state={q['state']} HTTP/1.1\r\nHost: x\r\n\r\n".encode()); s.makefile().readline()
    until(lambda: cmd('account.link_status', {'id': acc})['state'] == 'linked', 20, 'link')
    print('1 account linked (stand-in TikTok)')

    media_paths = [str(media / 'neon street.png'), str(media / 'night walk.mp4'), str(media / 'lofi beat.mp3')]
    tid = cmd('template.create', {'name': 'Night walk', 'notes': 'fast', 'media': media_paths})['id']
    db = sqlite3.connect(str(data / 'pusher.db'))
    brief = {'title': 'Neon Cold Open', 'hook': 'Stop scrolling: night walk', 'beats': ['Neon street', 'City sounds'], 'caption': 'Night walk #pusher', 'media': media_paths}
    db.execute("INSERT INTO variants (template_id, title, brief, status, created_at) VALUES (?,?,?,?,?)", (tid, brief['title'], json.dumps(brief), 'draft', int(time.time()))); db.commit(); db.close()
    vid = cmd('variants.list', {'template_id': tid})['variants'][0]['id']
    assert 'Approve' in err('variant.schedule', {'id': vid, 'account_id': acc, 'at': int(time.time()) + 120, 'local_hour': 15})
    cmd('variant.set_status', {'id': vid, 'status': 'approved'})
    at = int(time.time()) + 120
    sch = cmd('variant.schedule', {'id': vid, 'account_id': acc, 'at': at, 'local_hour': 15})
    print(f"2 variant scheduled: slot {sch['slot_id']}, video {sch['seconds']} s composed from 3 media files")
    duplicate = err('variant.schedule', {'id': vid, 'account_id': acc, 'at': at + 90000, 'local_hour': 15})
    assert 'only an approved one' in duplicate, duplicate
    assert len(cmd('slot.list')['slots']) == 1

    slot = sch['slot_id']
    got = until(lambda: (lambda s: s if s['state'] in ('ready', 'failed') else None)(cmd('slot.get', {'id': slot})), 600 if real else 60, 'render')
    assert got['state'] == 'ready', got
    out = Path(got['output'])
    probe = subprocess.run(['ffprobe', '-v', 'error', '-show_entries', 'stream=width,height:format=duration', '-of', 'json', str(out)], capture_output=True, text=True, check=True)
    info = json.loads(probe.stdout); w, h = info['streams'][0]['width'], info['streams'][0]['height']; dur = float(info['format']['duration'])
    assert (w, h) == (1080, 1920), (w, h)
    print(f"3 rendered {'with real HyperFrames' if real else '(fake renderer)'}: {out.name} {w}x{h}, {dur:.1f} s")
    assert cmd('variants.list', {'template_id': tid})['variants'][0]['status'] == 'ready'

    assert 'Choose who' in err('slot.publish', {'id': slot, 'privacy_level': 'EVERYONE'})
    info2 = cmd('account.creator_info', {'id': acc}); assert 'SELF_ONLY' in info2['privacy_options']
    cmd('slot.publish', {'id': slot, 'privacy_level': 'SELF_ONLY', 'caption': brief['caption']})
    until(lambda: cmd('publish.status', {'slot_id': slot})['status'] == 'complete', 60, 'publish')
    assert cmd('slot.get', {'id': slot})['state'] == 'published'
    sent = hashlib.sha256(out.read_bytes()).hexdigest()
    assert S['sha'].hexdigest() == sent, 'TikTok received exactly the rendered file'
    assert S['init']['post_info']['privacy_level'] == 'SELF_ONLY' and S['init']['post_info']['title'] == 'Night walk #pusher' and S['init']['post_info']['is_aigc'] is True
    assert S['uploads'] and S['uploads'][-1][1] + 1 == S['uploads'][-1][2] and S['uploads'][0][3] == 'video/mp4'
    time.sleep(3.5)  # the scheduler syncs the variant on its next pass
    assert cmd('variants.list', {'template_id': tid})['variants'][0]['status'] == 'published'
    assert 'already' in err('slot.publish', {'id': slot, 'privacy_level': 'SELF_ONLY'}) or 'rendered video' in err('slot.publish', {'id': slot, 'privacy_level': 'SELF_ONLY'})
    print('4 published through the stand-in: exact bytes received, private post, AI label on, variant and slot marked published')

    # 5. Opt-in automatic publishing: scheduled 90 s ahead with consent, it renders and posts by itself at that time.
    db = sqlite3.connect(str(data / 'pusher.db'))
    b2 = dict(brief, title='Auto one', caption='Auto #pusher')
    db.execute("INSERT INTO variants (template_id, title, brief, status, created_at) VALUES (?,?,?,?,?)", (tid, 'Auto one', json.dumps(b2), 'approved', int(time.time()))); db.commit(); db.close()
    auto_vid = max(v['id'] for v in cmd('variants.list', {'template_id': tid})['variants'])
    assert 'who can see' in err('variant.schedule', {'id': auto_vid, 'account_id': acc, 'at': int(time.time()) + 90, 'local_hour': 16, 'auto_publish': {'privacy_level': 'EVERYONE', 'caption': 'x'}}).lower()
    inits_before = S['init']
    at2 = int(time.time()) + 90
    s2 = cmd('variant.schedule', {'id': auto_vid, 'account_id': acc, 'at': at2, 'local_hour': 16, 'auto_publish': {'privacy_level': 'SELF_ONLY', 'caption': 'Auto #pusher', 'ai_label': True}})['slot_id']
    ov = {x['id']: x for x in cmd('slots.overview')['slots']}[s2]
    assert ov['auto_publish'] and ov['auto_publish']['privacy_level'] == 'SELF_ONLY', ov
    until(lambda: cmd('slot.get', {'id': s2})['state'] == 'ready', 600 if real else 60, 'auto render')
    assert cmd('publish.status', {'slot_id': s2})['status'] == 'none', 'nothing is posted before its time'
    st2 = until(lambda: (lambda x: x if x['state'] == 'published' else None)(cmd('slot.get', {'id': s2})), 240, 'automatic publish at the slot time')
    assert time.time() >= at2, 'it posted at, not before, its time'
    assert S['init'] is not inits_before and S['init']['post_info']['title'] == 'Auto #pusher' and S['init']['post_info']['privacy_level'] == 'SELF_ONLY'
    print(f"5 automatic publishing: rendered ahead, posted by itself at its time ({int(time.time() - at2)} s after), with the consent given when scheduling")
    print('ALL PASS')
    if os.environ.get('PUSHER_KEEP') == '1':
        print('DATA_DIR=' + str(data), flush=True)
        time.sleep(1500)  # keep the daemon and the stand-in alive for looking at the UI
finally:
    daemon.terminate()
    try: daemon.wait(timeout=5)
    except subprocess.TimeoutExpired: daemon.kill(); daemon.wait()
PY
