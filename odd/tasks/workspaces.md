# Workspaces (daemon)

Pusher works on several projects at once. Each workspace has its own media, variants, plans and calendar; accounts are global and linked to the workspaces that use them. This slice is the daemon only (`pusherd`); the GUI is out of scope for this session and keeps working unchanged through defaults.

## Specs

S1 — Workspaces, inspired by Gentle Shell: "Necesitamos que Pusher este fuertemente inspirado en workspaces. Al igual que funciona gentle-shell-gpui. Podemos tener varios proyectos a la vez y cada uno tendria diferentes medias. diferentes variaciones, diferentes cuentas conectadas."
- `workspace.list`, `workspace.create {name, root?}`, `workspace.get {id}`, `workspace.rename {id, name}`, `workspace.remove {id}`.
- Each workspace has a `root` folder holding `media/`, `projects/` and `renders/`; `workspace.get` returns `root` and `media_dir`. Without `root`, a new workspace lives in `<data_dir>/workspaces/<id>`. `root` must be absolute. `create` makes the folders.
- `workspace.remove` never deletes data: it is refused while the workspace still has templates, variants, slots or plans, and the default workspace cannot be removed. Files on disk are never deleted.

S2 — Storage: "1. Workspace_id". One SQLite database; every workspace-owned row carries `workspace_id` (templates, ai_jobs, slots). Variants follow their template, plans their ai_job, publishes their slot. A command never reads or changes a row of another workspace: an id from another workspace answers as unknown.

S3 — Accounts: "2. cuentas globales vinculables a workspace que se elige." Accounts stay global (one row, one OAuth token per account). `workspace.link_account {workspace, account}` and `workspace.unlink_account {workspace, account}`. Slots, scheduling and planning in a workspace only accept accounts linked to it. Unlinking is refused while the workspace has unfinished slots for that account. Posting rules per account still see the account's slots in every workspace. `account.list {workspace}` lists the accounts linked to it; `account.list {}` lists all, each with its `workspaces`.

S4 — Models: "3. Por ahora gloal." Model assignments and usage stay global, unchanged.

S5 — Scope of this session: "4. no toquemos UI por ahora en esta sesion. Solo te encargo todo el daemon." Every scoped command takes an optional `workspace`; when omitted it means the default workspace, so the current GUI keeps working untouched. `account.add` without `workspace` links the new account to the default workspace.

S6 — Migration: an existing `pusher.db` opens with every row in a default workspace named "Default" whose `root` is the data dir (so `media/`, `projects/`, `renders/` keep their current paths), and every existing account linked to it. Opening twice is a no-op. Nothing is lost.

## Tasks

T1 S2 S6 — Store: `workspaces` and `workspace_accounts` tables, `workspace_id` columns, idempotent migration from the current schema; tested on a database created with the old schema. Route: inline (parent). Commit: 571d5ce (single slice; store signature changes do not compile split).
T2 S1 S3 — Protocol: `workspace.*` commands, account linking, `account.list` scoping. Route: parent (flow.rs) + gentle-ai-worker (control.rs, tests). Commit: 571d5ce.
T3 S2 S3 S5 — Scope every existing command (template, variants, ai.job, board, slots, plans, publish) by `workspace`, linked-account checks, per-workspace project/render paths. Route: parent + gentle-ai-worker. Commit: 571d5ce.
T4 S1-S6 — Docs (`docs/daemon-protocol.md`), integrated checks, independent verification of the migration (risk item 1) and the contract (item 3). Route: worker (docs) + gentle-ai-verify. Commit: 571d5ce.

## Log

L1 (user, 2026-12-20): "Necesitamos que Pusher este fuertemente inspirado en workspaces. Al igual que funciona gentle-shell-gpui. Podemos tener varios proyectos a la vez y cada uno tendria diferentes medias. diferentes variaciones, diferentes cuentas conectadas."
L2 (user decisions): "1. Workspace_id, 2. cuentas globales vinculables a workspace que se elige. 3. Por ahora gloal. 4. no toquemos UI por ahora en esta sesion. Solo te encargo todo el daemon."
L3: Work happens in worktree `/home/admin/projects/pusher-workspaces` on branch `feat/workspaces` (from `c83cc78`) because another session edits the GUI in the main checkout.
L4: `publish.status` for a slot id that does not exist keeps answering `{"status":"none"}` (existing contract and test); a slot of another workspace answers "There is no such slot.".
L5 (verify): S1-S6 pass. Migration probed against a c83cc78 database: no row lost, all in Default, reopen no-op, failure part-way rolls back. GUI commands without `workspace` reply byte-identically except `account.list` rows gain `workspaces` and `account.add` links to Default. Defect fixed: `scripts/check-daemon-slots.sh` registers `@a` before `slot.add`. Advisories (not changed): the planner prompt shows the same account's slots from other workspaces (needed by the per-account rule); `workspace.create` accepts any absolute root, including one shared with another workspace.
L6: `cargo test -p pusherd`: 108 passed, 0 failed, 2 ignored (adds the atomic-migration test).
