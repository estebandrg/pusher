# Local stable-release readiness
feat/consolidate · ask-on-risk · ~550 authored lines · cargo test --offline --locked --workspace -- --test-threads=2
Inline per owner, local fixtures only. RDD off. Baseline 3b1fbf2; preserve the existing 19 modified files and untracked media preview.
## Specs
S1 “escanea errores y features a implementar necesarias para la version estable. implementa todo.” Scope assumption: protect running jobs on startup, exercise real IPC limits and verify the offline desktop-to-publishing path. No remote services or release publication.
## Tasks
T1 S1 inline verified 709117c · isolate daemon startup and recovery; test competing processes and restart
T2 S1 inline verified fceb40b · exercise long chat requests and calendar errors through the socket
T3 S1 inline verified · add local readiness diagnostics and verify renderer discovery
T4 S1 inline active · repair media smoke and run a repeatable offline release check
## Log
L1 escanea errores y features a implementar necesarias para la version estable. implementa todo.
L2 Initial checks: slots and TikTok loopback passed. Media smoke cannot compile after module moves. Publishing smoke needs more than the initial 85s harness deadline (90s schedule). Startup performs job recovery before checking socket ownership. Chat can serialize 20 × 2000 characters over a 16 KiB transport.
L3 T1 RED: launching a second binary changed a running AI row to failed. GREEN: scripts/check-service.py passed after offline build, including socket loss, real restart and preserving regular files. Risk: item 4 (exclusive daemon startup); RDD off.
L4 T2 RED: 20 full Unicode entries broke the socket and invalid dates silently listed all slots. GREEN: invalid_calendar_bounds and check-service.py verify both endpoints, exact limits and long chat validation without model calls. Risk: item 3 (shared local protocol). RDD off.
L5 T3 RED: --help started the daemon and wrote data. GREEN: check-doctor.py and shared path test passed, including old desktop data, XDG, explicit overrides, missing dependencies and exit codes. Ran --doctor outside the repo: all tools found and no data created. Risk: item 3 (shared app data discovery); RDD off.
