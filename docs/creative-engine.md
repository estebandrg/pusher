# Creative Engine

## Choose a video source

Use the selector next to **Agent** in the composer. Each conversation remembers its choice. A new or older chat starts in **Auto**.

- **Auto** follows the brief. Ask for a real performance or an edit of a person to use video, not a drawn substitute.
- **Footage** uses actual clips as the picture. Cuts, grading and music still apply.
- **Motion** builds graphics and type without stock footage.
- **Hybrid** combines real clips and graphic overlays.

This is separate from **Settings → Studio → Motion**, which controls how much things move.

## Narration

Choose **Models → Voiceover** in each workspace. Fish Audio keeps its existing key, model and credit billing. Kokoro never calls Fish, downloads weights or needs that key. Chat, variant voiceovers and the voice commands follow the same setting. Changing a request's model cannot switch providers. Existing recordings stay in the library.

For local synthesis use FFmpeg and a Python environment with `kokoro-onnx` (tested with Python 3.12 and `kokoro-onnx==0.6.1`, which includes the eSpeak NG loader). Pusher uses `PUSHER_KOKORO_PYTHON` if set, then `~/.local/share/pusher-kokoro/venv/bin/python` if installed, otherwise `python3`. No shell activation is needed.

Place the Kokoro v1.0 ONNX file and matching voice bank under `PUSHER_KOKORO_DIR` (default `~/.cache/hyperframes/tts`):

- `models/kokoro-v1.0.onnx`
- `voices/voices-v1.0.bin`

Restart the daemon after changing environment variables. Select a speaker, then use `voice.create` with `{"voice":"default","text":"Hola mundo.","language":"es"}`. Use `voice.search` to list supported speakers. The local catalog does not imply the weights are installed. Each sentence has measured sample boundaries; individual word timings are estimated, not forced alignment. Fish continues to supply its own timings.

## Directing chat videos

Open **Settings → Studio → Creative Engine**. The canvas, frame rate and render quality apply to new chat renders, not imported templates or scheduled variants. Fast, professional and cinematic select HyperFrames draft, looks and delivery. Economy caps the planner at three rounds; standard allows six. Neither is a currency limit. Adaptive routing can use the configured quick model for simple lookups. Repairs count consecutive attempts after a failed video check.

Freedom, motion, sound and reuse guide a single planning pass; they do not start extra paid agents. Brand palette and type guide art direction. Put optional plain-text references, tone and exclusions in `brand.txt` alongside `creative.json` in the private app data directory (workspace 1) or its `workspace-ui/<id>/` subdirectory. With brand memory on, up to 1,200 characters from a file no larger than 8 KiB go to the configured planner. Do not include secrets. Turning brand memory off omits these references. The learning switch controls the chat planner's workspace performance brief, not metric collection or the separate variant writer.

## Modular videos

Ask chat to build a storyboard. A scene has a stable ID, its own markup and CSS, and a local GSAP timeline. The compiler places the shots in order and holds the last shot through any longer narration. Legacy single-page videos still work.

```json
{"title":"Orbit","scenes":[
  {"id":"open","title":"Launch","duration":2,"html":"<h1>Launch</h1>"},
  {"id":"end","title":"Orbit","duration":3,"html":"<h1>Orbit</h1>","script":"tl.to('h1',{x:100,duration:1})"}
]}
```

A cut after the first shot can use `word: 4` to start at narration word four or `beat: 3` for the third strong transient in the music. These are one-based. The detector looks at mono energy changes in the first minute, not musical meter. Untagged starts remain at their nominal times. Missing or conflicting cues are errors. Repair edits can include `scene` to limit a unique find/replace to that shot.

## Review and revisions

**Automatic** checks then queues the export. **Interactive** stops on the storyboard card. Click a shot to add its revision and scene ID to the composer; describe the change and send. **Render** sends `/render <revision>` directly to the daemon without another planner call. Finish or clear a draft and remove attachments first. To revisit a previous cut, render that revision again. **Restore previous** puts a request to restore the parent in the composer. New revisions never overwrite old ones.

A revision stores editable source and references to workspace media, including the generated voice file, in `creative-revisions/` alongside the profile. It is not a backup of the media. Keep those files available. Re-rendering repeats validation with current production settings. The normal project and render files remain separate.

**Smart** samples the opening, ending and scene midpoints. **Deep** adds both sides of cuts and requires all samples. Both flag uniform frames and unchanged shots using low-resolution luminance samples. Only an entirely uniform sequence blocks the export. This is a heuristic, not a semantic or accessibility review. **Off** skips snapshots, never the HyperFrames validation gate. When a finished MP4 is measured during the turn, FFmpeg reports mean and peak levels and flags near silence or insufficient headroom.

## Reuse, music and feedback

- **Media → Create sound** offers three 15-second instrumental presets alongside Earshot effects. Chat can call `music.create` with `{"duration":12,"mood":"lift","bpm":120}`. This is a procedural synthesizer with programmed chords, bass, plucks and percussion, not a hosted model or a song generator. The result includes `beat_seconds` for exact grid timing.
- Chat can use `creative_library` with an optional query to search the latest 100 workspace revisions (up to eight matches). Provide a revision and scene ID to inspect a shot. Reuse one in a new storyboard as `{"id":"closer","reuse":{"revision":"17-1","scene":"intro"},"duration":3}`. Local styles and referenced project assets carry over, not the previous soundtrack, beat/word cues or global CSS.
- When chat learning is enabled, the planner receives a per-account median for accounts with at least three posts measured at 24 hours, alongside the existing variant, posting-hour and experiment summary. These are observations, not proof of causation.

### Optional offline word alignment

In **Models → Voiceover → Kokoro**, choose **Whisper · Local** to align the original narration to the synthesized WAV. Install `faster-whisper` in the Kokoro environment or set `PUSHER_WHISPER_PYTHON` to its Python executable. Supply a complete local CTranslate2 directory (including tokenizer and `model.bin`) at `~/.local/share/pusher-whisper/model` or set `PUSHER_WHISPER_MODEL`. No weights download at runtime. Missing words between matched anchors are interpolated and reported as `whisper+estimated`; alignment below 65% fails instead of silently reverting or using Fish. The default remains **Estimated**. Fish uses provider timestamps.

### Music generation

Choose **Settings → Studio → Music engine**. Procedural stays the default; the Media presets always work offline. For model-generated music, describe an instrumental and duration in chat. Review the provider, prompt and duration before confirming. Use the finished WAV from Media; a pending request is not an audio file.

- **MusicGen · Local:** set `PUSHER_MUSICGEN_PYTHON` to a Python environment with PyTorch, Transformers and SentencePiece. Set `PUSHER_MUSICGEN_DIR` to an absolute path containing an entire local MusicGen checkpoint (safetensors, processor and tokenizer). No automatic downloads. Check the [model license](https://huggingface.co/facebook/musicgen-small): Meta's weights are non-commercial.
- **Lyria · Google:** store a dedicated API key in `lyria.key` in the Pusher data directory, readable only by its owner (0600). Never paste it into chat. The [Google Lyria 3 Clip API](https://ai.google.dev/gemini-api/docs/music-generation) receives the text and may charge for the entire 30-second clip, even if Pusher trims the result. No automatic retries or fallbacks.

### Discover references and sound

**Settings → Studio → External catalogs** starts in **Cache only**. Ask chat for a transition or title: it can search the HyperFrames manifests in `~/.cache/hyperframes/registry` by name, tags and description. **Allow online lookup** enables the public GitHub index and HTML references, and sends sound search terms to Openverse. Only use public keywords. Reference markup is data, never installed or executed by the catalog.

For stock sound, ask for a Freesound preview via Openverse. Confirm the import in chat. Pusher checks the ID and license again, converts up to 60 seconds to WAV and saves a `.wav.credit.json` sidecar. Keep it with the WAV when moving or renaming files. Include title, creator, source, license link and changes when publishing CC BY audio. Check the original license before use.

### Edit a real performance

Put the authorized clip in Media. In chat, choose **Footage** and specify the subject, duration and soundtrack. For example: “Cut seven seconds of the posing routine from my stage clip. Dark grade, bass-heavy music.” For a graphic overlay choose **Hybrid** instead. A missing shot is not permission to draw the person.

Pusher samples brightness, contrast and motion. Those cues help avoid pauses, black frames and abrupt transitions; they cannot verify a person's identity or the meaning of a gesture. Identify the right source and give exact in-points when they matter. For multi-shot edits Pusher snaps nearby cuts to measured musical attacks, otherwise it keeps even spacing.

### Use an authorized YouTube source

**Settings → Studio → YouTube footage → Public search · No login** lets the agent send public search keywords to YouTube. This switch is off by default and separate from the audio and graphics catalogs. The daemon needs `yt-dlp`, `ffmpeg` and `ffprobe` on PATH.

1. Choose **Footage** or **Hybrid** and describe the person and action, or supply a YouTube link and a time range.
2. Check the proposed source and interval. Confirm only if you have permission to download and reuse that material. Cancel to skip the import. Pusher does not use your publishing login or browser cookies.
3. After the muted MP4 appears in Media, send **Continue** in that conversation. Pusher can select in-points and cut the footage to a separate soundtrack. The library keeps a `.source.json` record next to the MP4.

Search metadata does not establish permission or identity. If a source requires authentication, is restricted or cannot be retrieved, add an authorized local file instead. Motion mode does not search for or download videos.
