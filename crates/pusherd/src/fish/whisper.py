"""Refine a local Kokoro take without replacing its script with ASR output."""
import json
import os
import sys
import unicodedata
from difflib import SequenceMatcher
from pathlib import Path

os.environ["HF_HUB_OFFLINE"] = "1"
os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
from faster_whisper import WhisperModel


def key(text):
    return "".join(c for c in unicodedata.normalize("NFKD", text.casefold()) if c.isalnum())


model_path, language, folder = sys.argv[1:]
root = Path(folder)
side = root / "timing.json"
take = json.loads(side.read_text(encoding="utf-8"))
model = WhisperModel(model_path, device="cpu", compute_type="int8", local_files_only=True, cpu_threads=3)
segments, _ = model.transcribe(
    str(root / "voice.wav"), language=language[:2], word_timestamps=True,
    beam_size=3, condition_on_previous_text=False,
)
heard = [word for segment in segments for word in segment.words if key(word.word)]
script = take["words"]
# Match text first. Never shift every subsequent cut because ASR skipped a word.
matches = SequenceMatcher(None, [key(w["text"]) for w in script],
                          [key(w.word) for w in heard], autojunk=False)
anchors = {}
for a, b, count in matches.get_matching_blocks():
    for i in range(count):
        word = heard[b+i]
        start = max(0, word.start)
        end = min(take["duration"], word.end)
        if end > start:
            anchors[a+i] = (start, end)
if len(anchors) < 0.65 * len(script):
    raise ValueError("Whisper could not align enough words; choose estimated timing or retry.")
cursor, previous = 0, 0.0
for i, (start, end) in list(anchors.items()) + [(len(script), (take["duration"], take["duration"]))]:
    start = max(previous, start)
    if i > cursor:
        if start <= previous:
            raise ValueError("No room for missing words between Whisper anchors.")
        for j in range(cursor, i):
            script[j].update(start=previous+(start-previous)*(j-cursor)/(i-cursor),
                             end=previous+(start-previous)*(j+1-cursor)/(i-cursor))
    if i < len(script):
        if end <= start:
            raise ValueError("Whisper returned overlapping word timings.")
        script[i].update(start=start, end=end)
    cursor, previous = i+1, end
take["timing"] = "whisper" if len(anchors) == len(script) else "whisper+estimated"
take["aligned_words"] = len(anchors)
side.write_text(json.dumps(take, allow_nan=False), encoding="utf-8")
