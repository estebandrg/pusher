# Agent cost and cancellation
feat/consolidate · ask-on-risk · forecast 1,200 authored lines · timeout 600 cargo test --offline --locked --workspace -- --test-threads=2
Local only; inline per owner ("Hace todo vos aca, sin sub agentes"). No real paid inference. Preserve pending uncommitted changes.
## Specs
S1 “un stop en chat para cortar todo.” Stop the active request and its outstanding work, not unrelated jobs or already completed effects. Test ownership, late completions and child termination.
S2 “Caché de voz” and “Correcciones incrementales”: reuse identical voice requests within a run; repair the failed composition without rewriting it. Test changed inputs and ambiguous edits.
S3 “Contexto inteligente”, “Tools”, “Finalización automática” and “enrutamiento inteligente de modelos como opción configurable”: reduce repeated context/lookups, finish only proven results, leave routing optional. Test controls and fallbacks.
S4 “Métricas: mostrar el consumo por petición, herramienta, reintento y video generado.” Report known usage and distinguish unavailable costs from zero. Test snapshots.
## Tasks
T1 S1 inline · d9af2bc verified · request-scoped Stop
T2 S2 inline · d085636 verified · voice reuse and targeted repairs
T3 S3 inline · 3be8c5c verified · smaller planner rounds and configurable routing
T4 S4 inline · a04ffba verified · request and action usage
## Log
L1 “Perfecto implementa. ademas de ello me gustaria un stop en chat para cortar todo.”
L2 Existing agent.cancel only dismisses a confirmation. Renderer and model processes outlive UI polling. The planner currently repeats the entire catalog, history and results, and Fish runs before a composition check. Clone-local RDD off.
L3 2026-12-22 “Sesgui.” T1 RED unknown command; GREEN six daemon and 22 client/model tests. No live providers. Risk: item 4 (stop ordering); owner requested inline only.
L4 T2 RED full retry and ambiguous edits; GREEN 18 video/cache tests with simulated Fish. Repair hints stay out of UI errors. Risk: none.
L5 2026-12-23 “Segui.” Cumulative 540 authored lines. Local review mode disabled.
L6 T3 RED absent routing/lookup/finish support; GREEN 66 agent tests and one UI preference test, one ignored integration. Smart routing is workspace-local and opt-in. Risk: item 3 (shared prompt and protocol). No subagents per owner.
L7 T4 RED missing per-step usage and summary; GREEN receipt, retry and snapshot tests. Kept the exact text-only response assertion with the optional meter. One receipt per call, shared planning linked, no inferred vendor pricing. Risk: item 3 (additive step metadata); inline per owner.
L8 Full offline locked workspace suite: 726 passed, 8 ignored, 0 failed. Offline locked build of pusher-gpui and pusherd passed. 84 command rows shrank from 8,899 to 3,628 characters (not a billing estimate). No paid, remote or visual checks; no independent agent or native review. Pre-existing workspace edits excluded from commits.
L9 Local work units: 376 + 164 + 300 + 203 = 1,043 authored lines before this closeout; no push or PR.
