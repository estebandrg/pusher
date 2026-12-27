# Feature backlog
feat/consolidate · autonomous per owner · cargo test --locked --workspace -- --test-threads=2 · no visual tests, fakes only
## Specs
S1 The app creates and edits campaigns, showing the daemon's preview before saving. Automatic publishing needs its own explicit choice.
S2 The app creates experiments (arms of approved variants, accounts, times), showing the preview before creating.
S3 With the window closed, the owner is told once when: an account needs relinking, an active campaign runs out of approved variants, an experiment finishes with its verdict, or the disk is nearly full.
S4 The owner can export the workspace's post metrics as CSV into the media library.
S5 The app shows how much disk renders, projects, library, trash and backups take.
S6 The app removes a workspace with a two-step confirmation that says what happens to its media.
## Tasks
T1 S1 worker
T2 S2 worker
T3 S3 worker
T4 S4
T5 S5
T6 S6
## Log
L1 "Continua, sigue autonomamente sin nada de supervicion mia, solo no audites, difini ya mucho trabajo y ponete a implementar, y luego volve a considerar que mejorar. sin parar."
L2 The verification of improvements.md died on the session quota; no more audits by owner request (L1). The suite passed (102+261+448) on 89a-series commits.
