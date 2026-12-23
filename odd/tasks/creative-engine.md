# Creative Engine and user-selected narration
feat/consolidate · ask-on-risk · ~3000 authored lines · cargo test --offline --locked --workspace -- --test-threads=2
Direct inline per owner after unavailable delegated model. RDD disabled locally. Preserve existing diff. No real provider charges, downloads, publishing or remote execution.
## Specs
S1 "aun asi, que fish audio no sea descartado, generar con kokoro o fish audio son opciones de configuracion del usuario." Preserve Fish as default; local Kokoro and Fish in Models, direct voice, variants and chat. No implicit fallback. Test isolation and failure.
S2 "Dale implementa todo eso." Intelligence: creative direction, contextual skills, reusable components, brand memory, roles, cost and production settings.
S3 "Dale implementa todo eso." Production: storyboard, modular scenes, formats, FPS, audio cues, music, timing and editing.
S4 "Dale implementa todo eso." Quality: snapshots, visual and audio inspection, repairs, previews and version history.
S5 "ok, preparame los mega cambios para aplicar a pusher sobre todo lo que viste que nos puede mejorar las cosas." Evolution: local media tools, reusable assets and feedback from workspace metrics. Keep third-party services opt-in.
S6 "si" — "Whisper para sincronización precisa de palabras." Check alignment, explicit missing-model failure, estimated and Fish defaults.
S7 "si" — "MusicGen/Lyria para música generativa avanzada." Preserve procedural music. Check provider selection and explicit consent for paid music.
S8 "si" — "Openverse y catálogo remoto de componentes." Search/import audio with attribution and browse registry components; check the cached catalog and network opt-in.
S9 "si" — "Validación visual completa de la interfaz." Verify local desktop flows with isolated data before normal launch.
## Tasks
T1 S1 inline verified fd8a88c · voice providers
T2 S2 inline verified 8264405 · controls, routing and direction
T3 S3 inline verified f7a1b92 · scene composition and audio
T4 S4 inline verified 82d7cda · review and revisions
T5 S5 inline verified fcf3970 · library and learning
T6 S6 inline verified ea9e1e8 · Whisper timing
T7 S7 inline verified ffd6478 · local and remote music
T8 S8 inline verified f65d971 · Openverse and registry
T9 S9 inline checked (native smoke; extended states unverified) · visual check and launch
## Log
L1 ok, preparame los mega cambios para aplicar a pusher sobre todo lo que viste que nos puede mejorar las cosas. aun asi, que fish audio no sea descartado, generar con kokoro o fish audio son opciones de configuracion del usuario. bajo esto. hace todo vos.
L2 Earlier accepted proposal: "Dale implementa todo eso." Existing 17-file patch and media_preview.rs excluded. Kokoro dependencies and weights absent; implement without implicit downloads and verify via fixtures.
L3 T1 fd8a88c · RED missing Profile and an attempted Fish lookup before routing. GREEN 4 tests including simulated Fish, local catalog, MP3 fixture and workspace isolation. Both binaries built. No real inference; local runtime still required. RDD off.
L4 T2 8264405 · RED absent budgets and dimensions. GREEN planner brief, queue job and generated 16:9/24fps/delivery page, default composition, contextual direction and validated options. RDD off.
L5 T3 f7a1b92 · RED missing scene compiler. GREEN 5 focused tests including scripted chat → project → queue, timed cuts, transient detection and legacy prompt. RDD off.
L6 T4 82d7cda · RED missing review and revisions; real HyperFrames rejected manual visibility tweens on clip nodes. Removed those tweens. GREEN pinned CLI check + 6 real samples across a two-shot cut; 5 focused tests including silent MP4, UI stage and direct export without another planner request. RDD off.
L7 T5 RED missing music.create, scene lookup and median. GREEN procedural WAV in chat, reuse and workspace isolation, account baseline. Fixed a String match in the new media refresh. Offline suite 763 passed, 10 ignored, 0 failed; debug builds passed. Ran one ignored integration separately: two GSAP shots, six snapshots and a three-second 1920×1080 MP4 with an audible generated score at 24 fps (ffprobe). Kokoro adapter additionally exercised with simulated samples. No paid synthesis, desktop relaunch or screen inspection. Scope: local music and scene reuse, not MusicGen/Lyria, Whisper, Openverse or a remote block registry. RDD off.
L8 T5 fcf3970. Five local work units; 2,044 changed lines net diff before closeout. Existing 17-file diff retained (439 additions / 82 deletions), plus prior untracked media_preview.rs. git diff --check clean on feature and working tree. Remaining external step: authorize and install local Kokoro runtime and weights to run a real speech sample.
L9 2026-12-23 "si" in response to "¿Querés que complete lo pendiente antes de lanzarlo?" Earlier Kokoro installation and Spanish smoke test succeeded, preserving those uncommitted edits. Inline per owner. Additional forecast ~1100 lines. No live external transfers, service credentials or paid calls without separate explicit authorization. Verify locally with fixtures, offline catalog and real isolated UI.
L10 T6 ea9e1e8. RED fixture lacked alignment, GREEN 4 voice tests. Runtime requires local model files; no external download authorized. No changes to Fish or interpreter precedence.
L11 T7 ffd6478. RED unknown command, GREEN 4 focused tests and GPUI check. Metadata and consent tested without model weights or paid calls. Risk: item 2 (dedicated private Lyria key); live provider access not authorized. RDD disabled.
L12 T8 f65d971. RED unknown command, GREEN 4 focused tests. Isolated socket: real cached Text State Swap match; mock curl/model endpoints verified HTML retrieval, credited Openverse WAV and 1s Lyria/MusicGen WAVs. Workspace 770 passed, 10 ignored; build OK. Risk: item 2 (network opt-in and URL restrictions). RDD disabled.
L13 T9: 12 isolated native GPUI captures inspected at 908×513: chat, compact, settings, Kokoro, Fish, calendar, Flow, media, accounts, decisions, posts and metrics. Hyprland resize declined; checked compact using desktop.json. No claim of every viewport, populated state or paid workflow. Replaced only the verified idle stale process and opened the normal UI: dev.pusher.app mapped and visible, new executable served ping and offline catalog.search. No external model downloads or paid requests. Older 19-file diff (475 additions / 84 deletions) and media_preview.rs preserved. RDD disabled.
