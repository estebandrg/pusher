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
T1 S1 worker done
T2 S2 worker done
T3 S3 worker done
T4 S4 worker done
T5 S5 worker done
T6 S6 worker done
## Log
L1 "Continua, sigue autonomamente sin nada de supervicion mia, solo no audites, difini ya mucho trabajo y ponete a implementar, y luego volve a considerar que mejorar. sin parar."
L2 The verification of improvements.md died on the session quota; no more audits by owner request (L1). The suite passed (102+261+448) on 89a-series commits.

## Batch 2
S7 An automatic post that failed before anything was sent (retry offered, no publish id) is tried again by itself at most twice, a few minutes apart and only within an hour of its time.
S8 The owner can free disk by deleting the rendered files of posts published more than N days ago (N ≥ 7), after seeing how many files and bytes; nothing else is touched and nothing is automatic. Protocol: storage.cleanup {older_than_days, dry_run} → {files, bytes}.
S9 Once a week the owner gets a notice with the posts published and their views in the last 7 days (nothing when there were none).
S10 Scheduling the same video again on the same account is refused with the date it already goes out or went out.
S11 The campaign and experiment forms suggest posting hours from the workspace's measured results, only when there is enough data, and never invent them.
T7 S7 S8(daemon) S9 S10 worker done
T8 S8(app) S11 worker done
L3 Batch 2 defined by the agent under L1.

## Batch 3
S12 One switch pauses every automatic publish (and retry) until resumed, survives restarts, is shown in the app, and a post whose time passes meanwhile is marked missed, never posted late.
S13 The day before an automatic post the owner is told once when it cannot go out: account not linked, keys missing, or the rendered file gone.
S14 `pusherd restore <backup>` restores a database copy while the service is stopped, keeping the current database aside first; it refuses while the service runs or the file is not a Pusher database.
S15 `pusherd autostart enable|disable|status` manages a systemd user unit for the service, so scheduled posts go out after a reboot; nothing is enabled without that command.
T9 S12 S13 S14 S15 worker done (restore also pauses automatic publishing)
T10 S12(app) worker done
L4 Batch 3 defined by the agent under L1.

## Batch 4
S16 One "needs attention" list: accounts to relink, failed or uncertain posts, missed posts of the last 7 days, campaigns without approved variants, automatic publishing paused, disk low. Shown in the app and by `pusherd status`. Protocol: attention.list → {items:[{kind, severity: "high"|"low", text, slot_id?, account_id?, campaign_id?}]}, workspace-scoped (global items always included).
S17 Missed posts can be moved to new times in one go: missed.plan → {moves:[{slot_id, title, account, at}]} proposes the next free times that keep the posting rules (same hour of day when possible), missed.apply {moves} applies exactly those; nothing moves without it, and automatic publishing consent is cleared on moved posts unless apply asks to keep it.
S18 The campaign form offers auto-generate and auto-approve, off by default, each saying what it does.
T11 S16 S17 worker (daemon)
T12 S16(app) S17(app) S18 worker
L5 Batch 4 defined by the agent under L1.
