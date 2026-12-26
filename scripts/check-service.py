"""Exercise startup and crash recovery with disposable local state only."""
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time

BINARY = Path(__file__).resolve().parents[1] / "target/debug/pusherd"


def request(root, line):
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(3)
        conn.connect(str(root / "pusherd.sock"))
        conn.sendall(line.encode() + b"\n")
        return conn.makefile().readline().rstrip("\n")


def check_protocol(root):
    # Deliberately invalid renders_dir: reach the final input check without
    # creating a model job, even on a machine with providers configured.
    history = [{"role": "user", "text": "🎬" * 2000}] * 20
    body = dict(message="Continue", history=history, time_zone="UTC", renders_dir="relative")
    reply = request(root, "chat.agent " + json.dumps(body, ensure_ascii=False))
    assert reply == "error: renders_dir must be an absolute path.", reply
    for command in ("slot.list", "slots.overview"):
        for key in ("from", "to"):
            reply = request(root, command + " " + json.dumps({key: "yesterday"}))
            assert reply == f"error: {key} must be an integer", reply
        assert request(root, command + ' {"from":0,"to":1}').startswith("ok ")
    for command, limit in [("workspace.list", 16384), ("chat.agent", 384 * 1024)]:
        line = (command + " {}").ljust(limit)
        assert "too large" not in request(root, line)
        assert request(root, line + " ") == "error: request too large"
    print("PASS long chat, exact frame limits and calendar filters")


def check_slow_render(root, db):
    cli = root / "fixture"
    cli.write_text("""#!/bin/sh
if [ "$1" = check ]; then
    touch checking
    for i in $(seq 1 100); do
        [ -e release ] && break
        sleep .1
    done
    echo '{"ok":true}'
    exit 23
fi
touch should-not-render
exit 1
""")
    cli.chmod(0o700)
    reply = request(root, f"enqueue {root} {root}/clip.mp4")
    assert reply.startswith("ok "), reply
    job = int(reply[3:])
    try:
        for _ in range(80):
            if (root / "checking").exists():
                break
            time.sleep(.05)
        assert (root / "checking").exists()
        db.execute("INSERT INTO slots (account,at,local_hour,title,project_dir,output,state) "
                   "VALUES ('@fixture',1,1,'overdue','/unused','/unused','planned')")
        db.commit()
        for _ in range(60):
            if db.execute("SELECT state FROM slots").fetchone() == ("missed",):
                break
            time.sleep(.05)
        else:
            raise AssertionError("scheduler froze during a render")
        assert request(root, f"status {job}") == "rendering"
    finally:
        (root / "release").touch()
    for _ in range(60):
        status = request(root, f"status {job}")
        if status.startswith("failed:"):
            break
        time.sleep(.05)
    assert "check" in status and not (root / "should-not-render").exists(), status
    print("PASS scheduler advances while a render is busy; nonzero check blocks render")


def start(root):
    daemon = subprocess.Popen([BINARY], env=dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(root),
                                                    PUSHER_HF_CLI=str(root / "fixture")),
                              stdout=subprocess.DEVNULL)
    try:
        for _ in range(100):
            if daemon.poll() is not None:
                raise AssertionError("daemon exited during startup")
            try:
                if request(root, "ping") == "pong":
                    return daemon
            except (FileNotFoundError, ConnectionRefusedError):
                time.sleep(.05)
        raise AssertionError("daemon did not become ready")
    except BaseException:
        stop(daemon)
        raise


def stop(daemon):
    daemon.kill()
    daemon.wait(timeout=5)


def refused(root):
    result = subprocess.run([BINARY], env=dict(os.environ, PUSHER_NOTIFICATIONS='0', PUSHER_DATA_DIR=str(root)),
                            capture_output=True, timeout=5)
    assert result.returncode != 0, "second instance accepted"
    return result.stderr


with tempfile.TemporaryDirectory(prefix="pusher-check-") as scratch:
    root = Path(scratch)
    daemon = start(root)
    try:
        check_protocol(root)
        db = sqlite3.connect(root / "pusher.db")
        check_slow_render(root, db)
        db.execute("INSERT INTO ai_jobs (kind,state,created_at,updated_at,workspace_id) "
                   "VALUES ('chat','running',1,1,1)")
        db.commit()
        assert b"already running" in refused(root)
        assert db.execute("SELECT state,error FROM ai_jobs").fetchone() == ("running", None), \
            "duplicate startup interrupted a live job"
        assert request(root, "ping") == "pong"
        (root / "pusherd.sock").unlink()
        assert b"already running" in refused(root), "missing socket allowed a second worker"
    finally:
        stop(daemon)

    daemon = start(root)
    try:
        state, reason = db.execute("SELECT state,error FROM ai_jobs").fetchone()
        assert state == "failed" and "Interrupted" in reason
        db.close()
        print("PASS duplicate startup leaves live jobs alone; restart recovers them")
    finally:
        stop(daemon)

    endpoint = root / "pusherd.sock"
    endpoint.unlink()
    endpoint.write_text("not a socket")
    refused(root)
    assert endpoint.read_text() == "not a socket"
    print("PASS startup preserves unrelated files")
