# Safe unattended operation
feat/consolidate · autonomous per owner · cargo test --locked --workspace -- --test-threads=2
Inline: the configured subagent model had no quota (explore ×3 and verify failed before reading anything). Fakes and loopback only; no platform, model or paid calls; no push.
## Specs
S1 "lanzame una auditoria sobre cambios a implementar para seguir mejorando pusher y trabajalos de forma autonoma sin supervisacion."
S2 A lost answer or a restart at the end of an upload must never report "Nothing was posted" or offer a retry while the network may already have the video. TikTok: `uploaded_bytes`; YouTube: `Content-Range: bytes */SIZE`; Instagram: container `PUBLISHED`.
S3 The database is copied before a new version opens it and at most once a day; the last 7 copies are kept; a failed copy never stops the service.
S4 With the window closed, the owner learns on the desktop that a post failed, was missed or went out automatically. `PUSHER_NOTIFICATIONS=0` turns it off.
S6 "segui nomas" · "no gastes tokens en confirmaciones visuales y segui implementando codigo." Moving or changing something that already posts by itself waits for the owner. The app can trash and restore files, delete an account, rename a workspace, show experiments and report failed posts.
S5 Campaigns created from the chat are visible in Calendar and can be paused and resumed there.
## Tasks
T1 S2 inline verified b45ebb1 (plus the unknown-size follow-up) · publishing certainty after lost answers and restarts
T2 S3 inline verified 94266d9 · database copies and restore steps
T3 S4 inline verified c575949 · desktop notifications from the service
T4 S5 inline verified · campaigns strip in Calendar
T5 S6 inline verified · owner confirmation for agent changes to automatic posts
T6 S6 inline verified · trash, account deletion, workspace rename
T7 S6 inline verified · experiments in Metrics, failed-post notices
## Log
L1 Segui trabajando, lanzame una auditoria sobre cambios a implementar para seguir mejorando pusher y trabajalos de forma autonoma sin supervisacion.
L2 Audit (inline, reading). Confirmed double-publish paths: instagram.rs follow() fails with retry when the media_publish answer is lost; publish.rs run() fails with retry when the last chunk's answer is lost; store/publish.rs marks every `uploading` attempt "Nothing was posted" on restart; youtube.rs run() fails with retry when the final answer is lost. No database backup exists. The service has no way to reach the owner with the window closed. The app never calls campaign.* although the chat creates campaigns.
L3 (T6 later covered trash, account removal and rename) Not taken: disk growth of renders and projects has no cleanup (needs the owner's retention choice); trash, account removal and workspace rename are reachable only from the chat.
L4 T1 RED: 6 tests failed for the expected reason (three networks and the restart). GREEN: 781 workspace tests, 0 failed. Status codes rate_limit_exceeded and internal_error no longer end a followed post either. A YouTube session address is not stored, so a restart mid-upload is reported as uncertain without a retry. Risk: item 1 (irreversible public posts); independent verification pending (quota).
L5 T2/T3: new modules, tests written with the code (no separate RED). Observed with the real service: copy on start, no second copy on a same-day restart, one missed-post notice with markup escaped (fake notify-send). Every daemon check script now sets PUSHER_NOTIFICATIONS=0. Risk: item 1 (copies and rotation touch only backups/pusher-*.db).
L6 scripts/check-stable.sh passed after T1-T3 and the first T4 build (offline, loopback TikTok; automatic post 5 s after its time).
L7 T4: seen on an isolated Xwayland at 1434 and 620 px, closed and open; Pause changed the daemon's state from active to paused. An overview answer that arrives after switching workspace is now dropped. Risk: none.
L8 T1 follow-up from self-review: when TikTok does not report uploaded_bytes for two hours, the attempt ends as uncertain without a retry, instead of claiming nothing was posted.
L9 T5: with the gate off, both new tests failed (an automatic slot moved to two minutes ahead and an automatic campaign changed its times without a card); on, 442 service tests passed. campaign.resume stays unconfirmed: it restores a consent the owner already gave. Risk: item 2 (guard on public posting).
L10 T6: used on the isolated display before the owner asked for no more visual checks: rename, trash, restore, two-step empty and two-step account deletion worked. The wrapped warning, the "1 item" label and the opaque workspace menu came after and were only compiled. Risk: none.
L11 T7: model tests only (253 desktop tests), never seen on screen. Not taken: automatic removal of old renders and projects, still waiting for the owner's retention choice.
L12 Owner (autonomous run): "Termina lo actual si hay algo antes de iniciar." Independent verification of 11fa957..47abd38 found S2 and S6 unmet. Fixed: a failed attempt without retry is never marked missed; YouTube offers a retry only after a 308; TikTok's partial-upload check applies only after a lost or cut upload; restart failures are notified; an agent resume of an automatic campaign waits for the owner (supersedes the L9 choice). Kept: Instagram retry when the container still says it is unpublished; pause stays unconfirmed (it only stops posting). Risk: items 1 and 2. The native review asked for owner consent that could not arrive; it was not answered.
