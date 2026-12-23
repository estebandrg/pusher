"""MusicGen inference with local, owner-provided weights only."""
import os
import sys
import wave

os.environ.update(HF_HUB_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")
import torch
from transformers import AutoProcessor, MusicgenForConditionalGeneration

directory, prompt, seconds, output = sys.argv[1:]
torch.set_num_threads(3)
processor = AutoProcessor.from_pretrained(directory, local_files_only=True)
model = MusicgenForConditionalGeneration.from_pretrained(
    directory, local_files_only=True, use_safetensors=True
)
inputs = processor(text=[prompt], padding=True, return_tensors="pt")
with torch.inference_mode():
    audio = model.generate(**inputs, do_sample=True, max_new_tokens=int(seconds) * 50)
    pcm = audio[0, 0].cpu().clamp(-1, 1).mul(32767).numpy().astype("<i2")
with wave.open(output, "wb") as wav:
    wav.setparams((1, 2, model.config.audio_encoder.sampling_rate, 0, "NONE", ""))
    wav.writeframes(pcm.tobytes())
