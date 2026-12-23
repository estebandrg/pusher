"""Offline ONNX narration. No hub access, downloads, or hosted fallback."""
import json
import re
import sys
import wave
from pathlib import Path

from kokoro_onnx import Kokoro

model, bank, speaker, speed, lang, folder = sys.argv[1:]
root = Path(folder)
engine = Kokoro(model, bank)
text = (root / "script.txt").read_text(encoding="utf-8")
words = []
frames = 0
with wave.open(str(root / "voice.wav"), "wb") as out:
    out.setnchannels(1)
    out.setsampwidth(2)
    for phrase in re.split(r"(?<=[.!?…])\s+|\n+", text):
        tokens = phrase.split()
        if not tokens:
            continue
        samples, rate = engine.create(phrase, voice=speaker, speed=float(speed), lang=lang)
        if not frames:
            out.setframerate(rate)
        if not len(samples) or rate != out.getframerate():
            raise ValueError("Invalid Kokoro output")
        out.writeframes((samples.clip(-1, 1) * 32767).astype("<i2").tobytes())
        # Sentence bounds are measured; the distribution inside is approximate.
        total = sum(map(len, tokens))
        offset = 0
        for token in tokens:
            start = (frames + len(samples) * offset / total) / rate
            offset += len(token)
            end = (frames + len(samples) * offset / total) / rate
            words.append(dict(text=token, start=start, end=end))
        frames += len(samples)
if not words:
    raise ValueError("Empty narration")
(root / "timing.json").write_text(json.dumps(dict(duration=frames/rate, words=words, timing="estimated")), encoding="utf-8")
