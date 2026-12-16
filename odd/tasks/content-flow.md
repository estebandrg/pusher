# Content flow: Media, Templates, Variants, driven by CLI models
Three content types and a repeating loop, with the owner's `claude` and `opencode` CLIs as model providers (no Pi in between, non-negotiable CLIs).

## Specs
S1 “Tenemos 3 tipos de contenidos. 1. Variante ... 2. Plantilla ... 3. Media (Imagenes, Videos, Sonidos). La idea es que la IA pueda generarme las 3.”
S2 “Creacion de plantilla. Generacion de variantes en base a ella. Publicacion de videos. Creacion de plantilla. ... Como ves el flujo se repite. La UI actual no me permite trabajar ello.”
S3 “Falta configuracion de modelos.”
S4 “puedo configurar los modelos a usar dentro de pusher tratando a los cli como provedores de modelos y simplemente asignar modelos a cada job que tenga? ... tambien observar su consumo?”
S5 “vamos a hacer la integracion nosotros manualmente. sin PI de por medio.”

## Tasks
T1 S3-S5 — pusher-core: Provider/Role/Assignment, argv builders, output parsers (claude JSON, opencode JSON lines), JSON-shape validator, Usage; tested on real captured outputs.
T2 S3-S5 — pusherd: CLI runner (timeout, kill group, output cap, one AI job at a time), tables for assignments, usage, templates, variants, ai_jobs.
T3 S1-S2 — pusherd protocol: models.*, template.*, variants.*, ai.job, usage.summary; async jobs.
T4 S1-S4 — GUI: Library (Media / Templates / Variants), flow view, Models settings with usage.
T5 S2 — Variant -> render project -> slot -> publish (manual confirmation), then loop.

## Log
L1 Dale metele. (after: “Si, vamos a hacer la integracion nosotros manualmente. sin PI de por medio.”)
L2 Spike (mem 291): claude -p --output-format json --json-schema returns structured_output + usage/cost; opencode run --format json returns JSON lines with text and step_finish tokens; no schema flag. Neither shows remaining subscription quota.
L3 Known limit to keep honest: template analysis starts from names, notes and file metadata; real frame/audio analysis (ffmpeg frames + a vision-capable model) is a later slice. Variants are text briefs until T5 renders them.
