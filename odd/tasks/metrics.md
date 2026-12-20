# Metrics (daemon)

Pusher learns how its posts perform: it keeps each published video's TikTok numbers over time and each account's growth, reports them per workspace, and tells the Planner and the Variant writer what worked. Daemon only (`pusherd`, `pusher-core`); the GUI is out of scope for this slice. Built on `feat/workspaces` (571d5ce).

## Specs

S1 — Goal: "Que features consideras para seguir con pusher? maximizarlo" / "Vamos con metricas." Per-video metrics feed back into planning so Pusher posts more of what works.

S2 — Post ids. TikTok's post status returns `publicaly_available_post_id` (list<int64>) only once the post is public and has passed moderation, possibly after `PUBLISH_COMPLETE`. The daemon stores every post id of a publish. After `complete` without ids it keeps asking with a bounded back-off (at most 72 h); a post that never becomes public is recorded as `private` (no per-video metrics) and is never an error. Survives restarts. A `SELF_ONLY` publish is private at once.

S3 — Video metrics. Scope `video.list`; `POST /v2/video/query/` with `filters.video_ids` (at most 20 per request) and fields `id,view_count,like_count,comment_count,share_count,create_time`. Snapshots are stored over time (never overwritten) on a decaying cadence after posting: about 1 h, 6 h, 24 h, 48 h, 7 d, then daily until 30 d, then stop. Each refresh uses the account's token through the existing access/refresh path; a failure for one account never blocks the others and is reported, not retried in a tight loop.

S4 — Scope. `video.list` joins the default link scopes. An account linked without it reports `metrics_scope: false` (relink to enable); nothing is forced into `needs_relink`.

S5 — Account growth. Each existing profile refresh (`user.info.stats`) also appends a snapshot (followers, likes, videos) so growth can be reported over time.

S6 — Protocol (scoped by `workspace`, default when omitted, per `docs/daemon-protocol.md`): `metrics.post {slot_id}` → post ids, visibility, snapshots; `metrics.overview {since?}` → per account, per template, per variant and per local posting hour: posts, views, likes, comments, shares, plus account growth. `slots.overview` and `variants.list` rows gain `metrics` (latest snapshot or null). A slot of another workspace answers "There is no such slot.".

S7 — Learning. The Planner prompt and the Variant writer prompt get a short "what worked" block for the workspace, built only from stored numbers: best and worst variants by views at 24 h, best local hours per account; only once there are at least 3 measured posts, otherwise nothing is added. Bounded size. No invented numbers.

## Tasks

T1 S2 S3 S4 — pusher-core: parse video query response and status post ids; `video.list` in known/default scopes; tests on captured-shape JSON. Route: worker. Commit: 808c97e.
T2 S2 S3 S5 — pusherd store + workers: post ids, post visibility, video and account snapshot tables (migrations idempotent), post-id follow-up, metrics refresh loop with the cadence; fake-TikTok tests. Route: worker. Commit: 808c97e.
T3 S4 S6 — Protocol: `metrics.post`, `metrics.overview`, `metrics` on rows, `metrics_scope` on accounts; docs. Route: worker. Commit: 808c97e.
T4 S7 — Planner and Variant writer "what worked" block; tests. Route: worker. Commit: cefc841.
T5 S1-S7 — Integrated checks and independent verification (contract item 3, data item 1, credentials path item 2). Route: parent + gentle-ai-verify + worker (advisory fixes). Commit: 15c18c4.

## Log

L1 (user): "Que features consideras para seguir con pusher? maximizarlo"
L2 (user): "Vamos con metricas."
L3 (user): "Ok, sigue entonces."
L4 (research, developers.tiktok.com): video query = `POST https://open.tiktokapis.com/v2/video/query/`, scope `video.list`, up to 20 video ids, fields include like_count, comment_count, share_count, view_count. Post status `publicaly_available_post_id` "Returned only after the post is published for public viewing and has passed TikTok's moderation." Scope `video.list` = "Read a user's public videos on TikTok". So private (unaudited) posts have no per-video metrics.
L5: Branch `feat/metrics` from `feat/workspaces` in worktree `/home/admin/projects/pusher-workspaces`. GUI out of scope, as for workspaces.
L6 (parent decision): SELF_ONLY publishes are private at once; no 72 h follow-up.
L7 (verify): S1-S7 pass, no blockers. Fixed advisories: untracked visibility, follow_posts error cleared on success, retry_at clamped after clock rewind, error text bounded to 300 chars. Kept by spec: a post with no answer during 72 h stays private.
