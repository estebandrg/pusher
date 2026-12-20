# UI handoff: what the GUI needs for the new daemon features

For the agent working on `crates/pusher-gpui`. The daemon side is done in the branches below; this lists what the GUI must do to use it. The full contract is `docs/daemon-protocol.md`; this file is the checklist.

| Feature | Daemon branch | Status |
|---|---|---|
| Workspaces | `feat/workspaces` (571d5ce) | done, verified |
| Metrics | `feat/metrics` (on top of `feat/workspaces`) | in progress; section below is filled when it lands |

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

_Pending: filled in when `feat/metrics` lands (commands `metrics.post`, `metrics.overview`, `metrics` on slot and variant rows, `metrics_scope` on accounts)._
