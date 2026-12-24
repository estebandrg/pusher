# Local stable-release readiness
feat/consolidate · ask-on-risk · ~550 authored lines · cargo test --offline --locked --workspace -- --test-threads=2
Inline per owner, local fixtures only. RDD off. Baseline 3b1fbf2; preserve the existing 19 modified files and untracked media preview.
## Specs
S1 “escanea errores y features a implementar necesarias para la version estable. implementa todo.” Scope assumption: protect running jobs on startup, exercise real IPC limits and verify the offline desktop-to-publishing path. No remote services or release publication.
## Tasks
T1 S1 inline verified 709117c · isolate daemon startup and recovery; test competing processes and restart
T2 S1 inline verified fceb40b · exercise long chat requests and calendar errors through the socket
T3 S1 inline verified 56a7c31 · add local readiness diagnostics and verify renderer discovery
T4 S1 inline verified · repair media smoke and run a repeatable offline release check
T5 S1 inline verified f8157e1 · keep the scheduler ticking and bound render tools before T4
## Log
L1 escanea errores y features a implementar necesarias para la version estable. implementa todo.
L2 Initial checks: slots and TikTok loopback passed. Media smoke cannot compile after module moves. Publishing smoke needs more than the initial 85s harness deadline (90s schedule). Startup performs job recovery before checking socket ownership. Chat can serialize 20 × 2000 characters over a 16 KiB transport.
L3 T1 RED: launching a second binary changed a running AI row to failed. GREEN: scripts/check-service.py passed after offline build, including socket loss, real restart and preserving regular files. Risk: item 4 (exclusive daemon startup); RDD off.
L4 T2 RED: 20 full Unicode entries broke the socket and invalid dates silently listed all slots. GREEN: invalid_calendar_bounds and check-service.py verify both endpoints, exact limits and long chat validation without model calls. Risk: item 3 (shared local protocol). RDD off.
L5 T3 RED: --help started the daemon and wrote data. GREEN: check-doctor.py and shared path test passed, including old desktop data, XDG, explicit overrides, missing dependencies and exit codes. Ran --doctor outside the repo: all tools found and no data created. Risk: item 3 (shared app data discovery); RDD off.
L6 Audit addition: scheduler::tick and run_next run serially. An unbounded renderer can stall scheduled work and a failed check may be accepted on JSON alone. Test before the release pass.
L7 T5 RED: a blocked check froze the scheduler for the full test window. GREEN: check-service.py observed an overdue slot transition before releasing the renderer and a contradictory check result blocked the render. Both stop:: tests passed (cancellation, deadline, subsequent command). Risk: item 4 (one serial worker, separate scheduler clock). RDD off.
L8 T4 RED: the standalone media probe failed with three missing modules after the GPUI reorganization. GREEN: moved it into the application test binary. The new scripts/check-stable.sh passed all steps: 783 workspace tests, zero failures, fixture import and reimport, daemon recovery, local account linking and manual + automatic publishing to a loopback stand-in. Automatic publishing was observed six seconds after the target, not before. Risk: none (test harness only); RDD off.
L9 Release build and Clippy correctness checks passed (nonfatal warnings remain). Verified the optimized daemon separately with check-doctor.py and check-service.py. Two of 12 opt-in tests ran separately: the media queue test above and a real local HyperFrames MP4 with reversed cuts. Ten unrelated opt-in checks, live platforms, paid providers and visual desktop acceptance were not run. No service restart or publication. Local gate documentation: docs/stability.md.
