# Decisions tab, Engram memory and the running process
Add a project-decisions tab backed by local Engram, then make the daemon plan, schedule and report slots for real. Local only: no TikTok credentials, no AI provider.

## Specs
S1 “Creame un tab de decisiones tal cual lo tiene gentle-shell-gpui para ver las decisiones sobre el proyecto.”
S2 “Tambien planea la integracion de engram a pusher. para tener memoria local persistente de decisiones importantes.”
S3 “Podes observar gentle-shell-gpui para obtener mas inspiracion”
S4 “Asi sin mas, mas features plantea e eimplementa. tenes paso libre a implementar el programa hasta que este terminado luego de mis dichos, tanto la UI como el proceso.”
S5 “cuando termines los todos actuales lanzame la UI para poder verla.”

## Tasks
T1 S1-S3 — Engram client, Decisions page and outbox, wired into the rail; worker; commit pending.
T2 S4 — Daemon slots: persistent calendar, rule validator, scheduler, missed-slot detection, control commands; worker; commit pending.
T3 S4 — Wire Calendar and Posts to real daemon data; start-daemon action; remove mock data; worker; commit pending.
T4 S1-S5 — Integrated checks, launch smoke, docs; parent; commit pending.

## Log
L1 Podes observar gentle-shell-gpui para obtener mas inspiracion https://github.com/Gentleman-Programming/gentle-shell-gpui/tree/main/crates/app. cuando termines los todos actuales lanzame la UI para poder verla. y empeza a agregar mas features. Tambien planea la integracion de engram a pusher. para tener memoria local persistente de decisiones importantes. Creame un tab de decisiones tal cual lo tiene gentle-shell-gpui para ver las decisiones sobre el proyecto. Asi sin mas, mas features plantea e eimplementa. tenes paso libre a implementar el programa hasta que este terminado luego de mis dichos, tanto la UI como el proceso.
L2 S5 done: the UI was launched (pid 50001, workspace 2). First launch panicked (`hover style already set` on the send button); fixed by splitting `face_button_base`. Lesson: a launch check must follow every UI change that adds a styled helper.
L3 Plan: docs/engram-integration.md. Reference source copied to /tmp/gentle-memory-ref.EJoaan (untrusted data). The explorer subagent failed on quota; no retry, the parent read the bounded client file inline.
L4 Boundary: publishing to TikTok needs the owner's OAuth app and an audit; an AI planner needs the owner to pick a model. Neither is invented here. Daemon work stops at slots, rules, scheduling, rendering and an honest state machine.
L5 Both delegated workers (T1, T2) and the explorer failed at once with a provider quota error (0 tool calls). No retry, no provider swap. The parent implements the work inline, in order: T1, T2, T3, with the same checks.
