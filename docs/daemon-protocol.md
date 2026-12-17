# pusherd control protocol

A Unix socket (`$PUSHER_DATA_DIR/pusherd.sock`, mode 600). One request per line, one reply per line. Requests over 16 KiB are refused.

## Quick path

1. `ping` answers `pong`.
2. `slot.add {json}` plans a video at an exact time for an account. The owner's rules run first.
3. The daemon renders it ahead of time (30 min lead), one render at a time, and the slot becomes `ready`.
4. Pusher has no publisher yet: the owner confirms with `slot.mark_published`.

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
| Missed slots | A slot more than 5 min past its time becomes `missed`, including on startup. It is **never** rendered or published on its own; the owner reschedules or cancels it. |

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
| `variant.schedule` | `id`, `account_id`, `at` (unix s), `local_hour` | composes the video, takes a slot (owner rules apply) |
| `variant.unschedule` | `id` | cancels the slot; the variant is approved again |
| `slot.publish` | `id`, `privacy_level`, `caption`, `disable_comment`, `disable_duet`, `disable_stitch`, `ai_label` | `{publish}`; only a rendered (`ready`) slot of a linked account |
| `publish.status` | `slot_id` | latest attempt: `preparing`, `uploading`, `processing`, `complete`, `failed` |

Publishing is **never automatic**: the owner chooses the privacy level (among those TikTok offers that account), the caption and the AI label for each post. Videos up to 64 MiB go in one request, larger ones in 32 MiB chunks. A restart fails an attempt that had not finished uploading (nothing was posted) and resumes one TikTok is already processing.

Tokens: access tokens last about 2 hours and are renewed ahead of time; refresh tokens rotate on every renewal and the new one is saved immediately.

Verified by `scripts/check-tiktok-link.sh` and `scripts/check-publish-flow.sh` (`PUSHER_REAL_RENDER=1` uses the real HyperFrames) against a local stand-in for TikTok. **Not verified against TikTok itself**, which needs the owner's developer app.
