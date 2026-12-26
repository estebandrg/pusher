# Flow and media library usability
feat/consolidate · ask-on-risk · ~900 authored lines · cargo test --offline --locked -p pusher-gpui -- --test-threads=2
Inline per owner. RDD off. The tree was already dirty (19 files + media_preview.rs); no commit unless the hunks can be separated.

## Specs
S1 "Mejorame la UI de pusher. en especial ataca flow y media library, considera todos los casos y prepara una UI comoda para usarlos."
S2 "en especial flow, no es comoda e intuitiva para un usuario real."
S3 (assumption, design) Flow has two views, Templates and Review. A template opens as four steps (Brief, Analysis, Drafts, Release), starts on the step that needs work, and shows one primary action with the reason when it is blocked. No clipped script text. Empty, loading, failed and offline states say what to do next.
S4 (assumption, design) One media library: the side panel. Flow's duplicate Media tab goes away. A file has a detail view (large preview, play, attach, move, rename, delete) that "Recent videos" also opens. Sound files are readable by name. Delete goes to the existing recoverable trash, with undo, restore and a confirmed empty. A selection can start a new template.

## Tasks
T1 S4 inline · done, uncommitted · media library
T2 S2-S3 inline · done, uncommitted · Flow

## Log
L1 Mejorame la UI de pusher. en especial ataca flow y media library, considera todos los casos y prepara una UI comoda para usarlos. en especial flow, no es comoda e intuitiva para un usuario real.
L2 Screenshots: four Flow tabs with no next step; beats clipped on variant cards; Flow Media tab duplicates the drawer; audio tiles are blank squares with truncated names; files cannot be renamed or deleted. `pusher_core::library_trash` and `media_folders::rename_item` already exist. The daemon has no template edit or delete command: out of scope.
L3 cargo test -p pusher-gpui: 251 passed, 3 ignored. RED not observed (first debug build took 13 min; tests written with the code). Screenshots checked: template list, template page, review, library grid, file detail. Not exercised by clicking: delete, undo, restore, empty trash, rename, move, stepper clicks, New template from selection. Files stay uncommitted: they share hunks with earlier uncommitted work. Risk: item 1 (the UI now exposes file trash and permanent empty, through the existing tested core functions).

## Estado al subir (rama feat/flow-media-ux)
L4 "subime todo a remote lo que haya. si esta incompleto, subi a una rama con su feature y algo que indique lo qu falta y que se hizo"

`cargo test --offline --locked --workspace -- --test-threads=2`: exit 0 (2026-12-26).

### Hecho
- T1, biblioteca de medios: vista de detalle (preview, adjuntar, mover, renombrar, borrar), papelera con deshacer/restaurar/vaciar, nombres de audio legibles, plantilla nueva desde la selección, preview de audio/video.
- T2, Flow: vistas Templates y Review, plantilla en cuatro pasos, estados vacío/carga/error/offline.
- En el mismo commit va trabajo anterior sin commitear y sin documento propio (no se pudo separar, comparten hunks):
  reglas de capas y subtítulos automáticos en videos del chat, detección del Python de Kokoro, asignación de modelos `codex` por rol, selección de carpetas en la biblioteca (ver `docs/`).

### Falta
- Probar a mano (clics): borrar, deshacer, restaurar, vaciar papelera, renombrar, mover, clics en el stepper y "New template" desde la selección. Borrar/vaciar es riesgo de datos (item 1).
- TDD: no se observó RED en T1/T2.
- Editar y borrar plantillas: el daemon no tiene esos comandos (fuera de alcance).
- Revisar el trabajo anterior mezclado y mergear a `feat/consolidate`.
