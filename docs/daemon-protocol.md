# pusherd control protocol

A Unix socket (`$PUSHER_DATA_DIR/pusherd.sock`, mode 600). One request per line, one reply per line. Requests over 16 KiB are refused.

## Quick path

1. `ping` answers `pong`.
2. `slot.add {json}` plans a video at an exact time for an account. The owner's rules run first.
3. The daemon renders it ahead of time (30 min lead), one render at a time, and the slot becomes `ready`.
4. The owner publishes a ready slot (`slot.publish`), or opted in to automatic publishing for it when scheduling (see below). `slot.mark_published` stays as a manual confirmation.

## Legacy commands (unchanged)

`ping`, `enqueue <project_dir> <output>`, `status <id>`. Paths cannot contain spaces here.

## Slot commands

The argument is one JSON object on the same line, so paths may contain spaces. Unknown fields are errors. Replies are `ok <json>` or `error: <reason>`.

| Command | Fields | Reply |
|---------|--------|-------|
| `slot.add` | `account`, `at` (unix s, UTC), `local_hour` (0-23, the wall-clock hour the owner meant), `title`, `project_dir`, `output` (absolute) | `{"id"}` |
| `rules.check` | same as `slot.add` | `{"accepted":true}`, nothing stored |
| `slot.list` | optional `from`, `to` (unix s, `to` exclusive) | `{"slots":[...]}` |
| `slot.get` | `id` | the slot |
| `slot.cancel` / `slot.discard` | `id` | `{}` |
| `slot.reschedule` / `slot.run_now` | `id`, `at`, `local_hour` | `{}`; a missed or failed slot returns to `planned` |
| `slot.mark_published` | `id` | `{}`; only from `ready`; **manual confirmation only** |

A slot: `id, account, at, local_hour, title, project_dir, output, state, reason, job_id`.

## States

`planned -> creating -> ready -> published`, plus `failed`, `missed`, `cancelled`. Only these moves are legal; anything else is refused with the reason.

| Rule | Behaviour |
|------|-----------|
| Never the same hour twice in a row on one account | Checked on add and reschedule, against the neighbour before and after. Missed, failed and cancelled slots never went out, so they do not count. The reply names the hour and the slot it clashes with. |
| Missed slots | A slot more than 5 min past its time becomes `missed`, including on startup, unless it has a publish attempt that is running or complete. A missed slot is **never** rendered or published on its own; the owner reschedules or cancels it. |

## Boundaries

- Nothing is published. `published` is a confirmation the owner makes.
- Time zones: the client sends the UTC instant and the local hour; the daemon does no zone arithmetic.
- Verified by `scripts/check-daemon-slots.sh` against a real, isolated `pusherd`.

## Accounts, linking and publishing (TikTok)

Same line protocol: `<command> <json>` and `ok <json>` or `error: <reason>`.

| Command | Fields | Reply |
|---------|--------|-------|
| `account.add` / `account.update` / `account.remove` | `handle`, `note`, `hue` / `id` | registry; an account with planned slots cannot be removed |
| `account.set_oauth` / `account.clear_oauth` | `id`, `client_key`, `client_secret` | stored in `oauth/<id>.json` (mode 600), **never returned** |
| `account.link_start` | `id`, `scopes` (subset of `user.info.stats`, `user.info.profile`, `video.publish`, `video.upload`) | `{url, redirect_uri, register_redirect}`; opens a one-shot loopback listener for 5 minutes |
| `account.link_status` / `account.link_cancel` | `id` | `idle`, `waiting`, `exchanging`, `linked`, `failed` |
| `account.unlink` | `id` | revokes on TikTok, forgets tokens and profile |
| `account.refresh_profile` | `id` | followers, following, likes, videos |
| `account.creator_info` | `id` | what TikTok lets this account post: `privacy_options`, interaction limits, longest video |
| `variant.schedule` | `id`, `account_id`, `at` (unix s), `local_hour`, optional `auto_publish` | `{slot_id, seconds, account}`; composes the video, takes a slot (owner rules apply) |
| `variant.unschedule` | `id` | cancels the slot; the variant is approved again |
| `slot.publish` | `id`, `privacy_level`, `caption`, `disable_comment`, `disable_duet`, `disable_stitch`, `ai_label` | `{publish}`; only a rendered (`ready`) slot of a linked account |
| `publish.status` | `slot_id` | latest attempt: `preparing`, `uploading`, `processing`, `complete`, `failed` |

Publishing is **opt-in per slot**: the owner chooses the privacy level (among those TikTok offers that account), the caption and the AI label for each post. Videos up to 64 MiB go in one request, larger ones in 32 MiB chunks. A restart fails an attempt that had not finished uploading (nothing was posted) and resumes one TikTok is already processing.

Tokens: access tokens last about 2 hours and are renewed ahead of time; refresh tokens rotate on every renewal and the new one is saved immediately.

Verified by `scripts/check-tiktok-link.sh` and `scripts/check-publish-flow.sh` (`PUSHER_REAL_RENDER=1` uses the real HyperFrames) against a local stand-in for TikTok. **Not verified against TikTok itself**, which needs the owner's developer app.

## Automatic publishing (opt-in per slot)

`auto_publish` is `{"privacy_level", "caption", "disable_comment", "disable_duet", "disable_stitch", "ai_label"}`: `privacy_level` is required and one of `PUBLIC_TO_EVERYONE`, `MUTUAL_FOLLOW_FRIENDS`, `FOLLOWER_OF_CREATOR`, `SELF_ONLY`; `caption` is at most 2200 UTF-16 units (default empty); the flags default to `false`, and `ai_label` to `true`. It is the owner's consent, given when scheduling, and is stored with the slot. Unknown fields and bad values are errors and store nothing.

| Command | Fields | Reply |
|---------|--------|-------|
| `variant.schedule` | as above, with `"auto_publish": {...}` (absent or `null` = manual) | `{slot_id, seconds, account}` |
| `slot.set_auto_publish` | `id`, `auto_publish` (an object, or `null` to clear; `null` must be written) | `{}`; only while the slot is `planned` or `ready`. Setting it again re-arms the single attempt. |

The scheduler (every second) starts `publish` for a **ready** slot with consent once `now >= at`, if it has no running or complete attempt. Rules:

- One automatic attempt per consent. If it fails, or cannot start (the account is not linked, the file is missing), it is **not** retried by itself; the reason is put in the slot's `reason` or `publish.error`, and the owner decides (retry with `slot.publish`, reschedule, cancel). Rescheduling a slot re-arms it.
- A slot is not marked `missed` while it has a running or complete attempt. A ready slot with no attempt (or only failed ones) still becomes `missed` after the 5 min grace, and a missed slot never publishes.
- Past the grace the slot is missed, not posted: nothing goes out out of schedule.

## Calendar overview

`slots.overview {from?, to?}` (unix s, `to` exclusive) returns `{"slots":[...]}` ordered by `at`; each item: `id, account, at, local_hour, title, state, reason, output, output_exists, variant_id, variant_title, template_name, auto_publish, publish`. `variant_*`, `template_name` are `null` for a slot not made from a variant; `auto_publish` is the stored object or `null`; `publish` is `{status, error, retry, privacy}` of the latest attempt, or `null`.

## Planner (chat)

| Command | Fields | Reply |
|---------|--------|-------|
| `chat.plan` | `message` (1-4000 chars), `time_zone` (IANA name, e.g. `Europe/Madrid`) | `{job}`; follow with `ai.job`. Refused before any job exists when no model is assigned to Planner or the zone is unknown. |
| `plan.get` | `job` | `{reply, proposals:[{variant_id, variant_title, account_id, account, at, local_hour, local, ok, reason}]}`; `local` is `YYYY-MM-DD HH:MM` in the request's zone; `at`/`local_hour` are `null` when the time could not be resolved. Errors: the plan is not ready yet, the plan failed (with the reason), no such plan. |
| `plan.accept` | `job`, `indexes` (at most 20 non-negative integers) | `{results:[{index, ok, slot_id, reason}]}`, one per index |

The Planner is given the current local date and time, the linked accounts, the approved variants (id, title, template), the existing planned/creating/ready slots in local time, the owner's rule text and the message, and answers `{reply, proposals:[{variant_id, account_id, date: "YYYY-MM-DD", time: "HH:MM"}]}` (at most 20; invalid answers fail the job). Each proposal is then checked in order: the variant exists and is approved (and is not used twice in the plan), the account exists, the local time exists exactly once in the zone (a daylight-saving gap or repeated hour is refused), it is in the future, and the owner's rules hold against the existing slots **plus the proposals accepted before it**. Each gets `ok` and, if not, a `reason`. If any proposal was rejected by an owner rule, the model is shown the reasons once and asked for a corrected plan (one correction round only; both calls are recorded in usage; if the correction call fails, the first verdicts stand and `reply` says so).

`plan.accept` schedules each chosen `ok` proposal with the same code as `variant.schedule` (video composed, rules checked again now, variant linked), without automatic publishing. A rejected proposal, an index out of range, a proposal already scheduled (`ok:false`, with its `slot_id`) or a change made since the plan (rule clash, variant no longer approved) is reported per item and creates nothing. Accepting the same index twice never creates two slots. Plans are stored in the `plans` table, keyed by the job.
