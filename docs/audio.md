# Audio in videos

A video can carry a voiceover, background music that gives way to the voice, sound effects at chosen moments and word-synced captions. The plan lives in `pusher_core::audio::AudioPlan`; `pusherd::compose::build_project_with_audio` turns it into a HyperFrames project (pinned 0.10.46). Without a plan nothing changes: `build_project` still plays the template's first sound file at full volume.

## The plan

| Part | Fields | Notes |
|---|---|---|
| `voice` | `file`, `words [{text,start,end}]`, `duration` | A library audio file plus its timings. |
| `music` | `file`, `volume` (0.35), `duck_to` (0.14) | Starts with the video, fades in 0.5 s and out 1 s; never longer than the video. |
| `sfx[]` | `file`, `at` (s), `volume` (1) | Plays once from `at`. |
| `captions` | bool | Needs a voice with word timings. |

If a voice is given but no `music`, the template's own soundtrack is ducked the same way (0.35 / 0.14).

### Word timings sidecar

The voiceover `<folder>/<slug>.<mp3|wav|opus>` has a sidecar `<same stem>.words.json`:

```json
{"duration": 7.2, "words": [{"text": "Hola", "start": 0.12, "end": 0.48}]}
```

Times are seconds from the start of the file. `pusher_core::audio::parse_sidecar` rejects invalid JSON, a missing or non-positive `duration`, words without `text`/`start`/`end`, negative times, `end < start`, words out of order and words ending after `duration` (50 ms slack), naming the word number.

## Length

The video lasts `max(template length, voice length + 0.6 s)`. The last picture is held and the beats are spread over the new length. The voice length is read from the audio file itself (ffprobe). A post made here is at most 60 s, so a voice over 59.4 s is refused.

## Ducking

Words closer than 0.5 s are merged into one speech span. For each span the music goes from full level to `duck_to` in 0.25 s ending when the span starts, stays there, and returns in 0.25 s after the span ends. It is written as a HyperFrames `data-automation` volume lane on the music clip: `data-volume` is the music `volume`, lane values multiply it (1 = full, `duck_to / volume` = ducked); the lane has at most 512 points.

## Captions

Only when `captions` is true. Words are grouped into lines of at most 4 words and 22 characters; a pause of 0.6 s or more starts a new line. A line shows from its first word and stays 0.15 s after its last (never into the next line). Style: white 68 px extra-bold text with a pink/violet glow on a translucent dark backing, 520 px above the bottom edge so the TikTok interface does not cover it. Hook and beat text are unchanged.

In chat videos, Pusher adds automatic captions above the artwork at `z-index: 10000`.
Keep scene layers below that value. Target artwork by its own IDs, not `.clip`:
the class includes automatic captions. Pusher reserves `.pusher-caption` and IDs
starting with `pusher-caption-`. Track numbers control timing lanes, not paint order.

## Validation and limits

Music volume, duck level and effect volumes must be within 0 to 3.98 (HyperFrames' +12 dB cap). Effects must start at 0 or later and before the video ends; the voice must fit the video; captions need a voice with words, and cover at most 2000 words (`MAX_CAPTION_WORDS`; a 60 s voice has about 200): a voice with more is refused with `Captions cover at most 2000 words, and this voiceover has N. Turn captions off or use a shorter script.` when the settings are saved (`variant.set_audio`, `variant.voiceover`) and again when the video is composed; without captions the number of words does not matter. Every audio file must be a sound file ffprobe can read.

**The audio stream check.** `compose` writes the attribute `data-pusher-audio-plan="true"` on the page's root `<div>` when the video was composed with an audio plan that has sound (a voice, music or at least one effect). The render check (`hyperframes::expects_audio`) requires an audio stream (`a:0`) in the mp4 only for such pages; a page without the marker (every video made before audio existed, including those with the template's own soundtrack `<audio id="music">`) keeps the baseline check of the video stream only, byte-for-byte as before. A plan with nothing to play does not get the marker.

## How to use it

Choose the [workspace voice provider](creative-engine.md) in Models → Voiceover. Fish Audio uses its own API key and provider timings. Kokoro uses local weights and estimates word times within each measured sentence. The same provider applies to direct voice commands, chat and variants. Create local instrumental WAVs with `music.create` or the media drawer, and individual effects with `sound.create`.

Each variant has its own audio settings (`variant.set_audio`, shown by `variant.get` and `variants.list` as `audio`; the Flow page's variant card shows them as one line). They are applied when the variant is scheduled, so they must be set before (`variant.unschedule` to change a scheduled one). A variant with no settings renders as it always did.

1. **Voice.** `variant.voiceover {variant, voice, text?, model?, speed?, language?}` speaks the variant's hook and beats (or `text`) with the selected provider, using the voice named in the request (a title, or the 32-hex id; `voice.search` finds them), saves `voiceovers/<words>.mp3` and its `.words.json` in the media library and attaches both. It spends Fish credit (needs the key saved in Models).
2. **Music, effects, captions.** `variant.set_audio {variant, music?: {file, volume?}, sfx?: [{file, at, volume?}], captions?}` with sound files of the library. Only the named fields change. Captions are off unless asked.
3. **Schedule.** `variant.schedule` builds the video with the voice, ducked music, effects at their seconds and, if asked, captions.

From the chat, the owner can say it in plain words and the agent runs the commands:

> hacé la voz con la voz Ana, música de la carpeta lofi, un whoosh al segundo 2 y subtítulos

The agent looks the voice up if it is unsure (`voice.search`), runs `variant.voiceover {variant, voice: "Ana"}`, picks a track in `lofi/` with `library.list` and calls `variant.set_audio {variant, music: {file: "lofi/<track>.mp3"}, sfx: [{file: "<folder>/whoosh.wav", at: 2}], captions: true}`. Another request can use another voice: nothing fixes one.

## Videos from the chat

The chat agent's own video tool, `create_video`, takes the same plan, so one request makes one mp4 with picture and sound, with no template, variant or schedule in between:

```json
{"title": "Stickmans neon", "duration": 7, "html": "...", "script": "...",
 "assets": ["photos/neon-stickman.png"],
 "audio": {"voice": {"text": "Hola, hoy empieza todo.", "voice": "Ana", "language": "es"},
           "music": {"file": "lofi/bed.mp3", "volume": 0.35},
           "sfx": [{"file": "fx/whoosh.wav", "at": 2}],
           "captions": false}}
```

- `audio.voice` is `{text, voice, speed?, language?, model?}` (the configured provider speaks `text` with a Fish title or ID, or a Kokoro speaker or `default` and saves `voiceovers/<words>.mp3` plus its `.words.json` in the library) or `{file, words_file?}` (a library voice). `music`, `sfx` and `captions` are as in the table above and take library sound files only; library paths are checked like `variant.set_audio` (inside the library, no links, no dot folders), and every path is checked before Fish is called so a typo spends no credit.
- `assets` lists any library files (images, clips, sounds) to copy into the project as `assets/<name>` (file name in lower case with dashes, `-2` for a repeat); the answer returns the mapping and the page may use only those files.
- The length is `max(duration, voice length + 0.6 s)`, at most 60 s; the page's timeline and `data-duration` use it, so the animation has to fill it. The answer reports `duration`, `requested_duration` (when different), the voice (`title`, `id`, `file`, `duration`) and, once the render is done, the facts measured on the mp4: `duration`, `width`x`height`, `has_audio`, `size_bytes`.
- A voice error (no key, no credit, an unknown voice with its close titles, a script over 59.4 s) comes back as the tool's error; nothing is written or rendered. A Fish voice that was made stays in `voiceovers/`.
- Visual elements should use `data-track-index` 30-99 when there is audio: the daemon writes the sound at 5-29 and captions at 100+.

The agent is told to search voices with `voice.search` when the owner describes one, to size the script (about 2.3 Spanish words per second) to the length asked, to add captions only when asked, to take music and effects only from library files, and to check the measured result against the request.

## Trending TikTok sounds

TikTok's API cannot add a trending sound. There are two ways to a video with music, and Pusher never mixes commercial music into the mp4:

1. **Royalty-free music mixed in.** Put music you may use in the media library and set it with `variant.set_audio {music}`. It is part of the mp4, ducked under the voice, and the video is posted as it is.
2. **Draft plus a sound in the app.** Send the video to the owner's TikTok inbox with `slot.publish {id, mode: "draft"}` (or `mode: "draft"` inside `auto_publish`). TikTok notifies the owner, who opens the app, adds a trending sound, writes the caption and posts. In the app's publish panel this is the "Send as draft" button; the chat agent does it when the owner asks for a trending sound, after the usual confirmation card. It needs the `video.upload` permission (link the account again if it lacks it); the button also appears for an account that has `video.upload` but not `video.publish` (the panel then offers drafts only). A draft is **not a post**: the slot and the variant become `sent_to_inbox` ("In TikTok inbox"), nothing is measured, and it can be sent again or published directly. A draft is never an experiment's post: experiment slots refuse draft mode (`Experiment posts must be published directly so they can be measured.`) so they can be measured. While a draft waits in the inbox its account cannot be removed. TikTok allows at most 5 unposted drafts in 24 hours. Pusher is not told when the owner posts the draft in the app (see `daemon-protocol.md`). Details: `daemon-protocol.md`, TikTok drafts.

## Not done here

Loudness normalization (target -16..-14 LUFS), looping music shorter than the video, trimming long effects, a screen to edit the settings in the app (the Flow page only shows them).

### Chat retries

Within a single chat request, an identical Fish narration (script, voice,
language, model, speed and format) can reuse the validated audio file.
A missing or invalid file requires a new synthesis. A new request starts
with an empty cache. The agent can repair the latest failed composition via
`create_video` with `repair_step` and `append_css` or unique find/replace
`edits` in html, css or script. The normal checks run again on the new source.

### Earshot · local effects

Open **Media library → Create sound**. Pick a starter or type a short English
description such as “a soft airy whoosh”, then **Create WAV**. The drawer
filters to the new file; clear the search to see other sounds. In chat,
ask for a sound effect or describe where to put it in a video. The agent
can reuse the returned library path in `audio.sfx`. Narration still uses Fish.

Pusher uses [Earshot](https://github.com/Leonxlnx/earshot) 1.0's local
`make` CLI. It doesn't enable listening models, MCP, uploads or cloud APIs.
To set up an isolated development environment from the repository root:

```sh
uv venv --no-project target/earshot
uv pip install --python target/earshot/bin/python https://github.com/Leonxlnx/earshot/archive/refs/heads/main.zip
```

For installed builds, put the executable on the daemon's PATH or set
`PUSHER_EARSHOT` to its absolute path before starting the daemon.
`sound.create {workspace?, description, duration?}` accepts 1–240 characters
and optionally 0.1–30 seconds. It returns the verified WAV's relative
`file`, measured `duration` and `source`. Caller-defined commands and
output paths are not accepted.
