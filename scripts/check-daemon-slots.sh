#!/usr/bin/env bash
# Headless check of the slot calendar against a REAL pusherd, isolated in a temp dir.
# Needs: an existing target/debug/pusherd (this does not build it), python3, ffmpeg.
# The renderer is a fake CLI that emits a real 1080x1920 MP4, so no Chrome is used.
set -eu
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
exec python3 -I -S - "$repo" <<'PY'
import json, os, signal, socket, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path

repo = Path(sys.argv[1])
binary = repo / 'target/debug/pusherd'
if not binary.is_file():
    sys.exit(f'Expected an existing executable: {binary}')

def interrupted(signum, _f):
    raise SystemExit(128 + signum)
signal.signal(signal.SIGTERM, interrupted)

with tempfile.TemporaryDirectory(prefix='pusher-slots-', dir='/tmp') as scratch:
    root = Path(scratch)
    data = root / 'data dir'
    project = root / 'my project'
    project.mkdir()
    out_dir = root / 'out dir'
    out_dir.mkdir()
    fixture = root / 'fixture.mp4'
    subprocess.run(['ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'color=c=0xf65e9f:s=1080x1920:d=1:r=30',
                    '-pix_fmt', 'yuv420p', str(fixture)], check=True, timeout=30)
    cli = root / 'fake-hf'
    cli.write_text(f'''#!/bin/sh
case "$1" in
  check) echo '{{"ok":true}}' ;;
  render) cp "{fixture}" "$5" ;;
  *) exit 2 ;;
esac
''')
    cli.chmod(0o700)
    env = dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(data), PUSHER_HF_CLI=str(cli))
    sock_path = data / 'pusherd.sock'

    def start():
        p = subprocess.Popen([str(binary)], env=env, stdout=(root / 'daemon.log').open('a'), stderr=subprocess.STDOUT)
        for _ in range(100):
            if sock_path.exists():
                try:
                    if ask('ping') == 'pong':
                        return p
                except OSError:
                    pass
            time.sleep(0.05)
        raise SystemExit('daemon did not start:\n' + (root / 'daemon.log').read_text())

    def ask(line):
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(5)
            s.connect(str(sock_path))
            s.sendall(line.encode() + b'\n')
            return s.makefile().readline().rstrip('\n')

    def cmd(name, body):
        reply = ask(f'{name} {json.dumps(body)}')
        return reply

    def ok(reply):
        assert reply.startswith('ok '), reply
        return json.loads(reply[3:])

    def stop(p):
        p.terminate()
        try:
            p.wait(timeout=3)
        except subprocess.TimeoutExpired:
            p.kill(); p.wait()

    def wait_state(slot_id, want, secs=20):
        end = time.time() + secs
        while time.time() < end:
            got = ok(cmd('slot.get', {'id': slot_id}))
            if got['state'] == want:
                return got
            time.sleep(0.2)
        raise AssertionError(f'slot {slot_id} never became {want}: {got}')

    now = int(time.time())
    def slot(at, hour, account='@a', title='Night cut', name='a'):
        return {'account': account, 'at': at, 'local_hour': hour, 'title': title,
                'project_dir': str(project), 'output': str(out_dir / f'{name}.mp4')}

    daemon = start()
    try:
        # Slots need a registered account linked to the workspace (the default one here).
        ok(cmd('account.add', {'handle': '@a'}))
        # 1. A slot inside its lead time is accepted, rendered by the real worker, and becomes ready.
        first = ok(cmd('slot.add', slot(now + 600, 18, name='first')))['id']
        got = wait_state(first, 'ready')
        assert got['job_id'] and (out_dir / 'first.mp4').stat().st_size > 1000, got
        print('PASS 1: planned slot rendered by the worker and became ready (paths with spaces)')

        # 2. The owner rule rejects the same hour twice in a row, with a reason, and stores nothing.
        verdict = cmd('slot.add', slot(now + 90000, 18, title='Same hour again', name='again'))
        assert verdict.startswith('error: rule never_same_hour_twice_in_row'), verdict
        assert '18:00' in verdict, verdict
        assert len(ok(cmd('slot.list', {}))['slots']) == 1
        assert ok(cmd('rules.check', slot(now + 90000, 19)))['accepted'] is True
        print('PASS 2: same-hour rule rejected with a reason; dry run stores nothing')

        # 3. A slot far ahead is only planned; cancelling it works; cancelled is final.
        far = ok(cmd('slot.add', slot(now + 5 * 86400, 7, title='Far', name='far')))['id']
        assert ok(cmd('slot.get', {'id': far}))['state'] == 'planned'
        ok(cmd('slot.cancel', {'id': far}))
        assert 'cannot be rescheduled' in cmd('slot.reschedule', {'id': far, 'at': now + 6 * 86400, 'local_hour': 7})
        print('PASS 3: far slot stays planned, cancel is final')

        # 4. Only a ready slot can be confirmed as published, and only by the owner.
        assert 'cannot become published' in cmd('slot.mark_published', {'id': far})
        ok(cmd('slot.mark_published', {'id': first}))
        assert ok(cmd('slot.get', {'id': first}))['state'] == 'published'
        print('PASS 4: manual publish confirmation only from ready')
    finally:
        stop(daemon)

    # 5. A slot whose time passed while the daemon was OFF becomes missed on the next start,
    #    is never rendered, and the owner can then reschedule it.
    db = sqlite3.connect(str(data / 'pusher.db'))
    db.execute("INSERT INTO slots (account, at, local_hour, title, project_dir, output, state) VALUES (?,?,?,?,?,?, 'planned')",
               ('@b', now - 3 * 3600, 8, 'Slept through', str(project), str(out_dir / 'late.mp4')))
    db.commit(); db.close()
    jobs_before = sqlite3.connect(str(data / 'pusher.db')).execute('select count(*) from jobs').fetchone()[0]
    daemon = start()
    try:
        late = next(s for s in ok(cmd('slot.list', {}))['slots'] if s['title'] == 'Slept through')
        got = wait_state(late['id'], 'missed')
        assert 'out of schedule' in got['reason'], got
        time.sleep(1.5)
        jobs_after = sqlite3.connect(str(data / 'pusher.db')).execute('select count(*) from jobs').fetchone()[0]
        assert jobs_after == jobs_before, 'a missed slot must not be rendered'
        assert not (out_dir / 'late.mp4').exists()
        ok(cmd('slot.reschedule', {'id': late['id'], 'at': now + 300, 'local_hour': 9}))
        wait_state(late['id'], 'ready')
        # Everything from before the restart survived.
        states = {s['title']: s['state'] for s in ok(cmd('slot.list', {}))['slots']}
        assert states['Night cut'] == 'published' and states['Far'] == 'cancelled', states
        print('PASS 5: missed on restart, never rendered, rescheduled by the owner, earlier state persisted')
    finally:
        stop(daemon)

    # 6. The original protocol still answers exactly as before.
    daemon = start()
    try:
        assert ask('ping') == 'pong'
        # The legacy line protocol cannot carry spaces (documented), so use plain paths.
        plain = root / 'plain'
        plain.mkdir()
        assert 'usage' in ask(f'enqueue {project} {out_dir}/x.mp4'), 'legacy still rejects spaces as before'
        enq = ask(f'enqueue {plain} {plain}/legacy.mp4')
        assert enq.startswith('ok '), enq
        end = time.time() + 15
        while ask('status ' + enq[3:]) != 'ready' and time.time() < end:
            time.sleep(0.2)
        assert ask('status ' + enq[3:]) == 'ready'
        print('PASS 6: legacy ping/enqueue/status unchanged')
    finally:
        stop(daemon)
print('ALL PASS')
PY
