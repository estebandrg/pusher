# Chat identity, references, local sound design and Flow
feat/consolidate · ask-on-risk · ~1,250 authored lines · timeout 600 cargo test --offline --locked --workspace -- --test-threads=2
Inline only per owner. Keep pre-existing work separate. RDD disabled locally.
## Specs
S1 “Mejora calidad del logo en el chat. arranca con un mejor efecto y mejores brillos, el fondo de aire que tiene tambien arranca con efecto. Antes de mostrar logo y todo ello, Se arranca con la frase "Push anything" con un efecto hermoso y ahi arranca el otro.” Verify sequence and reduced motion.
S2 “Las referencias estan mal, el diseño no va [Image #1]. el signo de chat en los tabs lo veo muy innecesario quitalo hace que la transparencia tambien influya en las dos sidebars.” Verify direct search, keyboard navigation and surface opacity.
S3 “Considera de donde puedo sacar. Implementa integracion con esto https://github.com/Leonxlnx/earshot.” Local sound effects for the media library, chat and video. Check WAV output without external inference.
S4 “y hace redesign entero de flow sin inspiracion de la UI actual. creala desde 0 muy linda.” New workbench, existing creation, review, scheduling and media actions intact. Test grouping and routing.
## Tasks
T1 S1–S2 inline · 146fd0e + e8ad60c verified · chat identity and chrome
T2 S3 inline · 888fddb verified · Earshot
T3 S4 inline · acadabe verified · Flow
## Log
L1 Mejora calidad del logo en el chat. arranca con un mejor efecto y mejores brillos, el fondo de aire que tiene tambien arranca con efecto. Antes de mostrar logo y todo ello, Se arranca con la frase "Push anything" con un efecto hermoso y ahi arranca el otro. Las referencias estan mal, el diseño no va [Image #1]. el signo de chat en los tabs lo veo muy innecesario quitalo hace que la transparencia tambien influya en las dos sidebars. Considera de donde puedo sacar. Implementa integracion con esto https://github.com/Leonxlnx/earshot. y hace redesign entero de flow sin inspiracion de la UI actual. creala desde 0 muy linda.
L2 The mark is a 240×72 pixel mask. Reference results require a hidden media/ prefix. The navigation rail adds Chat separately. Earshot is not on PATH; the upstream make CLI synthesizes locally.
L3 T1 RED missing phase/alpha, GREEN 25 focused tests. Rendered and inspected the vector wordmark locally. The reference panel now anchors above the composer, supports direct results and pages through matches. Risk: none.
L4 T2 RED unknown command; GREEN real Earshot 1.0.0 WAV through a scripted chat + ffprobe, invalid inputs, nine client and command checks. Isolated target/earshot install. Socket check repeated outside sandbox. Risk: items 3/5 (new optional command and local environment). No external audio service.
L5 T3 RED Queue missing; GREEN 53 focused tests. Replaced role board and split-pane templates with a next-step overview, template gallery, brief editor, progressive analysis, review queues and filtered media. Scheduling and publish consent stay in the existing panel. The connected page replacement is one unit to avoid leaving broken tab routes. Risk: none.
L6 History loading no longer consumes the opening phrase or flashes the haze. Both debug binaries built offline. Workspace suite: 731 passed, 0 failed, 9 ignored by default (real Earshot check also passed separately). Owner handles desktop visuals; no restart, publication or paid model calls. RDD disabled/unmanaged.
L7 Local work units: 282 + 281 + 7 + 1,057 changed lines including task updates. No push or PR. The pre-existing 17-file diff and media_preview.rs remain unstaged.
