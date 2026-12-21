# Campaigns (daemon)

A campaign is a standing instruction in a workspace ("post a new variant of this template every 2 days at 18:00 on these accounts") that the daemon keeps turning into slots over a rolling horizon. Daemon only; GUI notes go to `docs/ui-handoff.md`. Built on `feat/metrics` (2c4f0ca).

## Specs

S1 — User request: "perfecto, segui implementando mas de lo que habias planteado, sin tocar UI". From `docs/definition.md`: "Recurrence, rotation (\"rotate this every 2 days\") and variations are things the owner asks for in natural language; the AI turns them into slots." and "The calendar is planned ahead over a horizon and extended as time passes."

S2 — A campaign (scoped by workspace) has: `name`, `template_id` (of the workspace), `accounts` (ids linked to the workspace, 1-10), `times` (local `HH:MM`, 1-6), `every_days` (1-30) or `weekdays` (subset of mon..sun; exactly one of the two), `time_zone` (IANA), `starts_on` (local date, default today), optional `ends_on`, `horizon_days` (1-30, default 14), optional `auto_publish` (same shape and consent meaning as `variant.schedule`), `auto_generate` (bool, default false), `auto_approve` (bool, default false; only allowed with `auto_generate`). Validation errors are explicit and create nothing. `time_mode`: `each` (default: every time on every matching date) or `rotate` (one time per occurrence per account, cycling through `times`). The owner's posting rule (never the same hour twice in a row on one account) must be satisfiable: `campaign.create`/`update` refuse a campaign whose own consecutive occurrences on an account always share the hour (one distinct hour in `each`, fewer than two distinct hours in `rotate`), with a reason naming the fix.

S3 — Occurrences. Each (date matching the cadence) × (time) × (account) inside `[starts_on, ends_on]` and within `now + horizon_days` is one occurrence. The daemon extends every active campaign (on the existing maintenance loop, at most once per minute per campaign) by scheduling each occurrence not yet handled, through the same code as `variant.schedule` (video composed, rules checked, variant linked, auto-publish consent attached). An occurrence is handled once: scheduled, or skipped with a recorded reason (rule clash, no variant available, account no longer linked, time already past). Handled occurrences are never retried automatically and never duplicated, also across restarts.

S4 — Variant choice. A slot always gets a different variant (variants are single-use). Pick the oldest approved, unscheduled variant of the campaign's template. On the same local date, two accounts of one campaign never get variants with the same title (anti-duplicate across accounts).

S5 — Running out. `campaign.get` reports `needed` (occurrences inside the horizon still lacking a variant) and `available` (approved unscheduled variants). With `auto_generate`, when `available < needed`, the daemon starts one `variants.generate` job for the template (count = min(needed - available, 10)), at most one running job per campaign and at most one per 24 h per campaign; it uses the existing model role and records usage as usual. Generated variants are drafts the owner approves, unless `auto_approve`, in which case the daemon approves them when the job finishes. Only the drafts written by that job are approved: each variant records the AI job that generated it. Without a Variant writer assignment the campaign records why and does not retry in a loop.

S6 — Lifecycle: `campaign.create`, `campaign.list`, `campaign.get` (with recent occurrences and their outcome), `campaign.update` (name, times, cadence, accounts, horizon, ends_on, auto_* — applies to occurrences not yet handled only), `campaign.pause`, `campaign.resume`, `campaign.remove {id, cancel_future}`; `cancel_future: true` cancels the campaign's planned (not yet rendered) slots, otherwise they stay. `campaign.preview` (same fields as create, or `id`) returns the next occurrences with the variant that would be used and each rule verdict, storing nothing. A campaign of another workspace answers "There is no such campaign.".

S7 — Planner: the Planner prompt lists the workspace's active campaigns (name, cadence, accounts) so its proposals do not clash with them. No automatic campaign creation from chat in this slice.

## Tasks

T1 S2 S3 S4 — store (campaigns, campaign_occurrences with unique key campaign+date+time+account; idempotent migration) and the occurrence engine (pure functions taking `now`), extension on the maintenance loop, variant choice. Route: worker. Commit: 1a0a2a5.
T2 S5 — auto-generate / auto-approve with limits. Route: worker. Commit: 1a0a2a5.
T3 S6 S7 — protocol commands, planner prompt, docs (`docs/daemon-protocol.md` Campaigns section, `docs/ui-handoff.md` section 3). Route: worker. Commit: 1a0a2a5.
T4 S1-S7 — integrated checks and independent verification (item 3 contract, item 4 concurrency with the scheduler and plan.accept, item 1 new tables). Route: parent + gentle-ai-verify + worker (B1 fix). Commit: 5380bbf.

## Log

L1 (user): "perfecto, segui implementando mas de lo que habias planteado, sin tocar UI"
L2 (parent decisions): campaigns first (then A/B, caption writer, workspace brand kit). Variants stay single-use; rotation consumes approved unscheduled variants; auto-generation opt-in and drafts unless auto_approve; auto-publish consent can be given at campaign creation.
L3: Branch `feat/campaigns` from `feat/metrics` in worktree `/home/admin/projects/pusher-workspaces`.
L4 (worker, T1-T3): implemented in `crates/pusherd` (`campaigns.rs`, `store/campaigns.rs`, `flow.rs` `start_variants` + `campaign.*` arms, `tiktok.rs` maintain hook, planner prompt) and docs; nothing under `crates/pusher-core` (jiff is only a pusherd dependency). Decisions to review: with `auto_generate` an occurrence lacking a variant waits unhandled instead of being skipped (else generated variants could never be used by the occurrences that triggered them); one-time-per-day campaigns clash with the posting rule (documented, not changed).
L5 (parent decisions after T1-T3): accept worker deviations (auto_generate occurrences wait for a variant instead of skipping; 7-day look-back; DST gap/fold skipped with reason; preview capped at 100; campaign.get limit). Add `time_mode` each|rotate and refuse campaigns that always break the owner's hour rule. Variants record their generating job so auto_approve approves exactly that job's drafts.
L6 (worker, follow-up to L5): `time_mode` each|rotate and the one-hour refusal (`campaigns.rs`, column `campaigns.time_mode`), `variants.job_id` via `add_variants_from_job`, auto_approve by job (id-window `gen_after` dropped), docs updated. Existing single-time tests now use rotate with two hours.

L7 (verify): S1 S2 S5 S6 S7 met; blocker B1 (variant double-scheduled under concurrency) fixed by an atomic reservation before compose; maintenance survives a campaign panic; DST-gap rows sort by their local time.
