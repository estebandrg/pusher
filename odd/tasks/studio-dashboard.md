# Studio dashboard
Native GPUI on feat/studio-dashboard · ask-on-risk (~850 authored lines) · cargo test --offline --workspace
Astra implements inline; shared GPUI root and workspace state. Preserve Rosefall. Baseline 28eac7e includes the daemon metrics handoff.

## Specs
S1 "Los nombres dechats n oson modificables. mejorame la parte esa, haceme cambios drasticos." Rename and persist session titles.
S2 "Me gustaria que hagas una screen para settings, neceisto activar o desactivar animaciones." Full settings screen, persistent motion preference.
S3 "en account aplica filtros y marca las cuentas de donde son, tiktok, youtube o instagram." Filter and label recorded networks. No new provider integrations.
S4 "Por otra parte haceme un split, en la sidebar del chat. mitad destinado a chat y otra mtiad destinado a Videos recientes. donde aparece una imagen preview del video, duracion y nombre."
S5 "quita el texto de arriba que dice que pantalla tengo abierta en elmomento, nome gusta."
S6 "Y implementa lo ultimo de metricas en UI." Follow docs/ui-handoff.md, section 2. No real account actions.

## Tasks
T1 S1 S4 S5 inline · 26312f5 · sidebar and chat titles. Risk 1/4: stored title, async previews.
T2 S2 inline · ddb22e5 · appearance and motion. Risk 1: backward-compatible preference.
T3 S3 S6 inline · 489917e · account cards and reported post numbers. Risk 2: consent scopes.
T4 S6 inline · 802138d · metrics overview and post history. Risk 4: stale results.
T5 S1–S6 verify · passed (802138d) · focused tests, build and suite.

## Log
L1 Los nombres dechats n oson modificables. mejorame la parte esa, haceme cambios drasticos. Me gustaria que hagas una screen para settings, neceisto activar o desactivar animaciones. tambien me gustaria. en account aplica filtros y marca las cuentas de donde son, tiktok, youtube o instagram. Por otra parte haceme un split, en la sidebar del chat. mitad destinado a chat y otra mtiad destinado a Videos recientes. donde aparece una imagen preview del video, duracion y nombre. quita el texto de arriba que dice que pantalla tengo abierta en elmomento, nome gusta.Y implementa lo ultimo de metricas en UI.
L2 Original edits preserved in 9e92b55. Integrated local feat/metrics commits. Clone RDD disabled.
L3 T1 missing rename and timing helpers RED; both tests passed. 7 socket tests sandbox-denied; retry with suite.
L4 T2 missing preference RED; all 3 appearance tests passed after adding v2 and v1 compatibility.
L5 T3 RED missing platform and row metrics, 18 flow model tests passed. Linked accounts cannot start OAuth until explicitly disconnected; relink opens guidance, never auto-disconnects.
L6 T4 missing summary, visibility and sorting RED; focused metrics test green. Limited background thumbnail work to recent clips outside library.
L7 Local build passed; cargo test --offline --workspace: 298 passed, 4 ignored, no failures including socket tests. Independent verifier found no blockers on S1–S6. git diff --check clean. Isolated GUI: Metrics, Accounts with preview and 0:03 duration, Settings with motion off (first two Settings captures too early). No live platform connection or publication. RDD disabled/unmanaged for all four commits. No push.
