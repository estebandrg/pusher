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
