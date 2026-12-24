# Footage-first chat edits
feat/consolidate · ask-on-risk · ~1100 authored lines · cargo test --offline --locked --workspace -- --test-threads=2
Inline per owner (prior delegated model unavailable); RDD disabled. Preserve prior dirty files. Local fixtures only; no live YouTube calls or credentials.
## Specs
S1 "Deberia haber una opcion en el chat que especifique que trabaje creando representando todo en motions?" — "dale" to Auto / Footage / Motion / Hybrid next to the agent and persistence per conversation. Check old history, round-trip and request validation.
S2 "Pedi un edit de mike mentzer posando y me lo hizo todo en animaciones." — "Prohibición de sustituir metraje solicitado por ilustraciones sin consultarte." Require a validated local video for footage edits; test the reported request and Motion separately.
S3 "Análisis y selección de fragmentos relevantes." "Cortes sincronizados con música." Inspect local video, select useful segments and time real clips against detected transients. Test with synthetic media.
S4 "cuando deberia haber decididio descargar videos de internet de youtube para hacerlo." — "Búsqueda y descarga de material autorizado de YouTube." Test opt-in, approval, constrained public source, import and follow-up via fixtures.
## Tasks
T1 S1 inline verified c9d46ee · chat selector, persistence and request
T2 S2,S3 inline verified b5b1e5d · source policy, analysis and beat-aware edit
T3 S4 inline verified d63a57c · optional anonymous YouTube search and authorized import
T4 S1-S4 inline verified · GREEN 780 workspace tests, local MP4 round-trip and desktop + daemon build
## Log
L1 Parece que la unica manera que conoce para generar un video es creando un html y css para representar el mismo, cuando eso es el medio de edicion y creacion de escenas o videos uqe no puede sacar de internet. Pedi un edit de mike mentzer posando y me lo hizo todo en animaciones. cuando deberia haber decididio descargar videos de internet de youtube para hacerlo.
L2 Deberia haber una opcion en el chat que especifique que trabaje creando representando todo en motions? de esa manera le ahorraria decidir como carajos debe entregar las cosas.
L3 dale
L4 Confirmed job 21 searched the media and scene libraries, then rendered five inline SVGs and zero video elements. Local yt-dlp present but not exposed. Baseline 1c4f8e8 with 19 modified files plus one untracked file.
L5 T1 c9d46ee. RED parser accepted invalid source values; GREEN 4 focused tests, including per-chat reload and legacy history. Risk: item 1 (optional history field); RDD off.
L6 T2 b5b1e5d. RED 3 source/beat regressions; GREEN 7 focused checks. A scripted planner offering a drawn substitute for the original brief now fails before writing or queueing. Synthetic real video: ignored black lead-in, placed two shots with a 0.9s transient, accepted Hybrid. Kept the 501-line edit compiler/checks together. Risk: item 3 (shared create_video handling). RDD off.
L7 T3 d63a57c. RED missing YouTube commands; GREEN 4 focused checks. CLI extractor selection and age/live filter verified locally, synthetic approved-section fixture probed with FFmpeg. No live YouTube access. Risk: item 2 (no credentials, separate opt-in and consumed confirmation). RDD off.
L8 2026-12-24 Segui
L9 T4 RED: Auto accepted graphics on “Continue” after an approved import. GREEN: require the imported clip on a short continuation, without granting any new download. Replaced the obsolete “NEVER refuse” prompt assertion with a check for the missing-material policy. Risk: item 3 (shared video source handling). RDD off.
L10 Built pusher-gpui and pusherd offline. Workspace: 780 passed, 0 failed, 11 ignored. Ran one ignored integration separately: local HyperFrames rendered a 2s MP4 using source offsets 2.5s then 0.5s; decoded frames were blue then red. Ten other opt-in checks not run. No live YouTube requests, publishing or app restart.
