# Safe unattended operation
feat/consolidate · autonomous per owner · cargo test --locked --workspace -- --test-threads=2
Inline: the configured subagent model had no quota (explore ×3 and verify failed before reading anything). Fakes and loopback only; no platform, model or paid calls; no push.
## Specs
S1 "lanzame una auditoria sobre cambios a implementar para seguir mejorando pusher y trabajalos de forma autonoma sin supervisacion."
S2 A lost answer or a restart at the end of an upload must never report "Nothing was posted" or offer a retry while the network may already have the video. TikTok: `uploaded_bytes`; YouTube: `Content-Range: bytes */SIZE`; Instagram: container `PUBLISHED`.
S3 The database is copied before a new version opens it and at most once a day; the last 7 copies are kept; a failed copy never stops the service.
S4 With the window closed, the owner learns on the desktop that a post failed, was missed or went out automatically. `PUSHER_NOTIFICATIONS=0` turns it off.
S5 Campaigns created from the chat are visible in Calendar and can be paused and resumed there.
## Tasks
T1 S2 inline verified b45ebb1 (plus the unknown-size follow-up) · publishing certainty after lost answers and restarts
T2 S3 inline verified 94266d9 · database copies and restore steps
T3 S4 inline verified c575949 · desktop notifications from the service
T4 S5 inline verified · campaigns strip in Calendar
## Log
L1 Segui trabajando, lanzame una auditoria sobre cambios a implementar para seguir mejorando pusher y trabajalos de forma autonoma sin supervisacion.
L2 Audit (inline, reading). Confirmed double-publish paths: instagram.rs follow() fails with retry when the media_publish answer is lost; publish.rs run() fails with retry when the last chunk's answer is lost; store/publish.rs marks every `uploading` attempt "Nothing was posted" on restart; youtube.rs run() fails with retry when the final answer is lost. No database backup exists. The service has no way to reach the owner with the window closed. The app never calls campaign.* although the chat creates campaigns.
L3 Not taken: disk growth of renders and projects has no cleanup (needs the owner's retention choice); trash, account removal and workspace rename are reachable only from the chat.
L4 T1 RED: 6 tests failed for the expected reason (three networks and the restart). GREEN: 781 workspace tests, 0 failed. Status codes rate_limit_exceeded and internal_error no longer end a followed post either. A YouTube session address is not stored, so a restart mid-upload is reported as uncertain without a retry. Risk: item 1 (irreversible public posts); independent verification pending (quota).
L5 T2/T3: new modules, tests written with the code (no separate RED). Observed with the real service: copy on start, no second copy on a same-day restart, one missed-post notice with markup escaped (fake notify-send). Every daemon check script now sets PUSHER_NOTIFICATIONS=0. Risk: item 1 (copies and rotation touch only backups/pusher-*.db).
L6 scripts/check-stable.sh passed after T1-T3 and the first T4 build (offline, loopback TikTok; automatic post 5 s after its time).
L7 T4: seen on an isolated Xwayland at 1434 and 620 px, closed and open; Pause changed the daemon's state from active to paused. An overview answer that arrives after switching workspace is now dropped. Risk: none.
L8 T1 follow-up from self-review: when TikTok does not report uploaded_bytes for two hours, the attempt ends as uncertain without a retry, instead of claiming nothing was posted.
