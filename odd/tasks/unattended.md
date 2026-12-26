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
T1 S2 inline · publishing certainty after lost answers and restarts
T2 S3 inline · database copies and restore steps
T3 S4 inline · desktop notifications from the service
T4 S5 inline · campaigns strip in Calendar
## Log
L1 Segui trabajando, lanzame una auditoria sobre cambios a implementar para seguir mejorando pusher y trabajalos de forma autonoma sin supervisacion.
L2 Audit (inline, reading). Confirmed double-publish paths: instagram.rs follow() fails with retry when the media_publish answer is lost; publish.rs run() fails with retry when the last chunk's answer is lost; store/publish.rs marks every `uploading` attempt "Nothing was posted" on restart; youtube.rs run() fails with retry when the final answer is lost. No database backup exists. The service has no way to reach the owner with the window closed. The app never calls campaign.* although the chat creates campaigns.
L3 Not taken: disk growth of renders and projects has no cleanup (needs the owner's retention choice); trash, account removal and workspace rename are reachable only from the chat.
L4 T1 RED: 6 tests failed for the expected reason (three networks and the restart). GREEN: 781 workspace tests, 0 failed. Status codes rate_limit_exceeded and internal_error no longer end a followed post either. A YouTube session address is not stored, so a restart mid-upload is reported as uncertain without a retry. Risk: item 1 (irreversible public posts); independent verification pending (quota).
