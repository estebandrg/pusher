"""Verify diagnostics without a running daemon, credentials or external tools."""
import os
from pathlib import Path
import subprocess
import tempfile

binary = Path(__file__).resolve().parents[1] / "target/debug/pusherd"
with tempfile.TemporaryDirectory(prefix="pusher-diagnostics-") as temp:
    root = Path(temp)
    data = root / "data"
    tools = root / "tools"
    tools.mkdir()
    env = dict(HOME=temp, XDG_DATA_HOME=str(data), PATH=str(tools),
               PUSHER_HF_CLI=str(tools / "hyperframes"))

    def invoke(flag, code):
        result = subprocess.run([binary, flag], cwd=root, env=env, capture_output=True,
                                timeout=4, text=True)
        assert not data.exists(), "diagnostics started or modified a workspace"
        assert result.returncode == code, (result.returncode, result.stdout, result.stderr)
        return result.stdout + result.stderr

    assert "--doctor" in invoke("--help", 0)
    assert "pusherd " in invoke("--version", 0)
    assert "Usage" in invoke("--bogus", 2)
    required = ["node", "ffmpeg", "ffprobe", "hyperframes"]
    report = invoke("--doctor", 1)
    for tool in required:
        assert f"MISSING {tool}" in report, report
        path = tools / tool
        path.write_text("#!/bin/sh\\nexit 99\\n")
        path.chmod(0o700)
    report = invoke("--doctor", 0)
    assert "OPTIONAL yt-dlp" in report and str(data / "pusher") in report, report
    (tools / "ffmpeg").chmod(0o600)
    assert "MISSING ffmpeg" in invoke("--doctor", 1)
    (tools / "ffmpeg").chmod(0o700)
    env["PUSHER_DATA_DIR"] = str(root / "long" / ("x" * 120))
    assert "socket" in invoke("--doctor", 1)
    print("PASS diagnostic exit codes, required vs optional tools, no workspace writes")
