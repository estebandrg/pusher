# Experiments / A/B (daemon)

Controlled comparisons: post two to four groups of variants under balanced conditions (same accounts, comparable hours), measure them with the stored metrics, name a leader honestly, and turn the winner into more content. Daemon only; GUI notes in `docs/ui-handoff.md`. Built on `feat/campaigns` (f08a09d).

## Specs

S1 — User request: "perfecto, segui implementando mas de lo que habias planteado, sin tocar UI". Proposed earlier: "Publicar dos variantes en horarios comparables, medir a las 24–48 h y darle más espacio en el calendario a la que ganó."

S2 — An experiment (scoped by workspace) has `name`, `arms` (2-4; each arm `{label, variant_ids}` with 1-6 approved, unscheduled variants of the workspace, no variant in two arms), `accounts` (1-6 linked to the workspace), `times` (local `HH:MM`, at least two distinct hours), `starts_on` (local date, default tomorrow), `time_zone`, `metric` (`views` default, or `engagement` = (likes+comments+shares)/views), optional `auto_publish` (same shape/consent as `variant.schedule`). Validation errors are explicit and create nothing.

S3 — Balanced plan. The daemon builds the plan deterministically: posts are spread over consecutive dates, accounts and times so that every arm gets, as evenly as possible, the same accounts and the same hours (rotate arm order per date and per account, Latin-square style), never two posts of the experiment on one account at the same date+time, and the owner's posting rule respected (use `time_mode`-like rotation of hours per account). `experiment.preview` (same fields) returns the plan with each rule verdict and stores nothing. `experiment.create` schedules every post through the same code as `variant.schedule` (atomic reservation, compose, rules); if any post cannot be scheduled, nothing of the experiment is kept (its slots are cancelled, its variants released) and the reason is returned.

S4 — Results. `experiment.get` reports per arm: posts, measured posts (with a 24 h snapshot, same rule as the learning block), mean views at 24 h, mean engagement at 24 h, and the arm's posts with their numbers. Status: `running` until every non-cancelled post has a 24 h snapshot or is private/failed/missed; then `finished`. Verdict on the chosen metric: `leader` (arm label) and `lift` (leader mean / runner-up mean − 1) only when every arm has at least 2 measured posts; `confidence`: `inconclusive` (lift < 20% or an arm below 2 measured posts), `likely` (lift ≥ 20% and every arm ≥ 2), `clear` (lift ≥ 50% and every arm ≥ 3). No p-values, no invented numbers.

S5 — Promote. `experiment.promote {id, count}` (finished experiments with a leader only) starts a `variants.generate` job on the leader's template (the template of the leader's first variant) with the leader's variants' briefs given to the Variant writer as "write new variants in the spirit of these winners" (bounded size); `count` 1-10. The job is recorded on the experiment. Usage is recorded as usual.

S6 — Lifecycle: `experiment.list`, `experiment.get`, `experiment.cancel {id}` (cancels its planned, not yet rendered slots and releases those variants back to `approved`; keeps finished posts and their numbers). An experiment of another workspace answers "There is no such experiment.". The learning block (what worked) mentions finished experiments with `likely`/`clear` verdicts (leader label, lift, metric), bounded.

## Tasks

T1 S2 S3 — store (experiments, experiment_posts; idempotent migration), validation, balanced planner (pure, tested), preview and all-or-nothing create. Route: worker. Commit: e489543.
T2 S4 S6 — results, status, verdict, cancel, list/get, learning-block mention. Route: worker. Commit: e489543.
T3 S5 — promote with winner briefs in the writer prompt. Route: worker. Commit: e489543.
T4 — docs (`docs/daemon-protocol.md` Experiments, `docs/ui-handoff.md` section 4), integrated checks, independent verification (item 4 concurrency with campaigns/schedule, item 1 new tables, item 3 contract). Route: worker + gentle-ai-verify. Commit: 609546b (docs, tests in e489543); independent verification pending.

## Log

L1 (user): "perfecto, segui implementando mas de lo que habias planteado, sin tocar UI"
L2 (parent decisions): variants are single-use, so an arm is a group of variants (one post each). Verdict thresholds: 2 measured posts per arm minimum, lift 20% likely, 50% and 3 per arm clear; no statistical significance claims at these sample sizes. Create is all-or-nothing.
L3: Branch `feat/experiments` from `feat/campaigns` in worktree `/home/admin/projects/pusher-workspaces`.
