# Creative Engine

## Narration

Choose **Models → Voiceover** in each workspace. Fish Audio keeps its existing key, model and credit billing. Kokoro never calls Fish, downloads weights or needs that key. Chat, variant voiceovers and the voice commands follow the same setting. Changing a request's model cannot switch providers. Existing recordings stay in the library.

For local synthesis install Python with `kokoro-onnx`, eSpeak NG and FFmpeg. Set `PUSHER_KOKORO_PYTHON` to the absolute interpreter path if not using python3. Place the Kokoro v1.0 ONNX file and matching voice bank under `PUSHER_KOKORO_DIR` (default `~/.cache/hyperframes/tts`):

- `models/kokoro-v1.0.onnx`
- `voices/voices-v1.0.bin`

Restart the daemon after changing environment variables. Select a speaker, then use `voice.create` with `{"voice":"default","text":"Hola mundo.","language":"es"}`. Use `voice.search` to list supported speakers. The local catalog does not imply the weights are installed. Each sentence has measured sample boundaries; individual word timings are estimated, not forced alignment. Fish continues to supply its own timings.
