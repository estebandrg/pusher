# UI handoff: what the GUI needs for the new daemon features

For the agent working on `crates/pusher-gpui`. The daemon side is done in the branches below; this lists what the GUI must do to use it. The full contract is `docs/daemon-protocol.md`; this file is the checklist.

| Feature | Daemon branch | Status |
|---|---|---|
| Workspaces | `feat/workspaces` (571d5ce) | done, verified |
| Metrics | `feat/metrics` (on top of `feat/workspaces`; protocol in 808c97e) | protocol final; daemon-side learning (planner prompt) in progress, no GUI impact |

Get the daemon with `git merge feat/workspaces` (later `feat/metrics`) into the GUI branch. Branch `feat/workspaces` started at `c83cc78`; it only touches `crates/pusherd`, docs, `scripts/check-daemon-slots.sh` and `odd/tasks/`, so it should merge cleanly with GUI work.

Nothing breaks if the GUI does nothing: every command without `workspace` means the default workspace. The only visible change is that `account.list` rows gain `workspaces` and `account.add` links the new account to the default workspace.

## 1. Workspaces

Model it on Gentle Shell: a workspace switcher (sidebar or top of the rail), one active workspace, everything below it scoped to that workspace.

### Commands
- `workspace.list {}` → `{"workspaces":[{id, name, root, media_dir, default, accounts:[ids], created_at}]}`
- `workspace.create {name, root?}` → the workspace (the daemon makes `media/`, `projects/`, `renders/`). Errors: `The workspace name must be 1-80 characters on one line.`, `A workspace named "x" already exists.`, `root must be an absolute path.`
- `workspace.rename {id, name}`, `workspace.remove {id}`. Remove is refused for the default workspace and for a non-empty one. Show the daemon's message as is, and never delete files.
- `workspace.link_account {workspace, account}` / `workspace.unlink_account {workspace, account}`. Unlink is refused while that workspace has planned slots for the account; show the message.

### What the GUI must change
1. **Pass `workspace: <active id>` on every scoped command**: `template.*`, `variants.*`, `variant.*`, `ai.job`, `board.get`, `chat.plan`, `plan.get`, `plan.accept`, `slots.overview`, `slot.*`, `rules.check`, `publish.status`, `models.test`, `account.add`, `account.list`.
2. **Do not send `workspace` to global commands**: `models.get/set/suggest`, `usage.*`, `account.update/remove/set_oauth/clear_oauth/link_*/unlink/refresh_profile/creator_info`. The daemon refuses it there as `unknown field "workspace"`.
3. **Media library per workspace.** Today `media::library_dir()` is `<data_dir>/media` (`crates/pusher-gpui/src/media.rs:10`). Use the active workspace's `media_dir` from `workspace.get`/`list` instead, for listing, import and thumbnails. The default workspace's `media_dir` is still `<data_dir>/media`, so nothing moves.
4. **Accounts page**:
   - Global list: `account.list {}`; each row's `workspaces` says where it is linked.
   - Per workspace: `account.list {workspace}`.
   - Add a "use in this workspace" toggle (link/unlink).
   - Scheduling pickers (variant schedule, planner proposals) must only offer accounts linked to the active workspace. The daemon refuses others with `@x is not linked to this workspace.`
5. **Chat sessions per workspace.** `ui-sessions.json` is global today (`main.rs:218`). Store sessions per workspace, or tag them with the workspace id, so switching workspace switches the chat list.
6. **Remember the active workspace** across launches (a GUI-side state file, like Gentle Shell's `workspaces.json` `current`). If the remembered id no longer exists, fall back to the default workspace (`default: true`).
7. **Switching workspace** reloads templates, variants, calendar (`slots.overview`), posts, board and media for the new id. Ids from one workspace answer as missing in another (`There is no such slot.` etc.), so drop any cached selection on switch.
8. **Calendar**: `slots.overview {workspace}` shows only that workspace's slots. The posting rule is still per account across all workspaces, so a rule rejection can come from another workspace's slot; show the daemon's reason.

### Nice to have
- Workspace badge/colour, like Gentle Shell (GUI-side only; the daemon stores name and root).
- "New workspace" dialog with an optional folder picker for `root`.

## 2. Metrics

Full contract: "Metrics" section of `docs/daemon-protocol.md`. The daemon collects everything by itself (post ids after publishing, video numbers on a 1 h…30 d cadence, account growth on every profile refresh); the GUI only reads.

### Commands and fields (all scoped: pass `workspace`)
- `metrics.post {slot_id}` → `{slot_id, visibility, post_ids, snapshots:[{post_id, at, views, likes, comments, shares}]}`. `visibility`: `none` (not published), `untracked` (published before metrics existed: no numbers), `pending` (waiting for TikTok to make it public, up to 72 h), `public`, `private` (no per-video numbers, never an error).
- `metrics.overview {since?}` → `{since, accounts, templates, variants, hours}`; each row has `posts, views, likes, comments, shares` (sum of each measured post's latest snapshot). `accounts` rows add `account_id, account, metrics_scope, last_refresh, error, growth` where `growth` is `null` or `{from, to, samples, followers, likes, videos}` and each of the three is `{start, end, delta}`.
- `slots.overview` and `variants.list` rows gain `metrics`: `{at, views, likes, comments, shares}` or `null`.
- `account.list` rows gain `metrics_scope` (bool).

**Ids are strings.** `post_ids` and `post_id` are strings (int64). Never parse them as numbers.

### What the GUI must change
1. **Link scopes.** The daemon's default link scopes now include `video.list`, but the GUI sends its own list: add `video.list` to `flow_model.rs` scopes (row near line 386, e.g. "Video numbers — Reads views, likes, comments and shares of your public videos.", on by default) and update the test at `flow_model.rs:805` (`chosen_scopes(&defaults)` becomes `["user.info.stats", "video.list", "video.publish"]` — check the order `normalize_scopes` uses).
2. **Accounts page.** When `metrics_scope` is false on a linked account, show "Link again to see video numbers" with the relink action. Show `growth` (followers/likes/videos with delta over the period) and `error`/`last_refresh` from `metrics.overview.accounts`.
3. **Posts page and variant cards.** Show `metrics` (views, likes, comments, shares) on each row; `null` = not measured yet. On detail, `metrics.post` gives the time series for a small chart (views over time) and the visibility: `pending` → "Waiting for TikTok to make it public", `private` → "Private post: TikTok gives no numbers for it", `untracked` → "Published before metrics existed: no numbers".
4. **Overview/insights view** (new, or inside Calendar/Posts): `metrics.overview` with a period picker (`since` = now − 7/30/90 days): totals per account, ranking of templates and variants by views, and a views-by-local-hour bar chart. Refresh on demand; numbers change at most hourly, so no fast polling (every few minutes is plenty).
5. **Audit notice.** Until the TikTok app is audited, posts are private and have no per-video numbers; surface this once (e.g. on the overview when every post is `private`).

### No GUI work needed
- The planner and variant writer get a "what worked so far" block from these numbers inside the daemon (after 3+ measured posts). Nothing to send.
