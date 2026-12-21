# Consolidate Pusher into one real version
Branch feat/consolidate (from feat/studio-dashboard 96e8e62) · daemon branches feat/campaigns + feat/experiments (worktree /home/admin/projects/pusher-workspaces) · cargo test --offline --workspace
One branch that holds every finished feature, multi-network accounts that really work, and a GUI that never freezes on launch or on the first tab click.

## Specs
S1 Finish experiments (odd/tasks/experiments.md S1-S6, daemon): "Perfecto, y luego de eso" — after the order proposed by the parent: 1) finish feat/experiments, 2) chat agent leftovers, 3) join the branches.
S2 Chat agent leftovers (odd/tasks/chat-agent.md T4/L6): pages.rs copy (placeholder, LocalMode status, Decisions subtitle); attaching media through the GTK picker checked on screen.
S3 "necesito que consolides todo lo actual" — one branch with feat/studio-dashboard (GUI) + feat/workspaces/metrics/campaigns/experiments (daemon), every test passing, launched and seen working against the real daemon.
S4 "Ni si quiera funciona la integracion real con cuentas, supuestamente hay cuentas de diferentes redes y solo puedo crear cuentas de tiktok. Agarra todo y hace que funcione realmente." Accounts of every network the UI shows (TikTok, YouTube, Instagram) can be created, linked and published to for real; where an external prerequisite is missing the app says exactly what is missing. Owner decisions (L6): YouTube and Instagram through their APIs (not export); developer app keys entered per account, as today for TikTok; no developer apps exist yet, so verification is against local fake servers (like PUSHER_TIKTOK_TEST_BASE) and real-world testing waits for the owner's apps.
S5 "cuando lanzas la app, suele haber crash de espera apenas lo abris o cuando clickeo un tab por primera vez" — no blocking work on the UI thread at launch or on first tab click; no "not responding" dialog.
S6 "Agarra todo y hace que funcione realmente." Daemon features without a GUI (campaigns, experiments) reachable from the app (agent tools and/or pages), no preview-only paths.

## Tasks
T1 S1 — finish experiments: tests, docs, verify; commit on feat/experiments. route: parent/worker — commit: -
T2 S3 — merge feat/experiments into feat/consolidate, resolve conflicts, full workspace tests. route: parent — commit: -
T3 S5 — move blocking work off the UI thread, loading states, RPC timeouts. route: per exploration — commit: -
T4 S4 — multi-network accounts: daemon model, linking and publishing per network, GUI add/link flow. route: per exploration + owner decision on credentials — commit: -
T5 S2 — chat agent leftovers. route: inline — commit: -
T6 S6 — campaigns and experiments reachable in the app. route: worker — commit: -
T7 S3 — end-to-end launch against the real daemon, on screen; docs. route: parent — commit: -

## Log
L1 (user) "Como seguimos con pusher?" → parent proposed: 1) finish feat/experiments, 2) chat-agent leftovers, 3) integrate branches.
L2 (user) "Perfecto, y luego de eso necesito que consolides todo lo actual. Ni si quiera funciona la integracion real con cuentas, supuestamente hay cuentas de diferentes redes y solo puedo crear cuentas de tiktok. Agarra todo y hace que funcione realmente. Por otra parte cuando lanzas la app, suele haber crash de espera apenas lo abris o cuando clickeo un tab por primera vez"
L3 studio-dashboard S3 had said "No new provider integrations" for accounts: that is why only TikTok can be created; L2 now asks for real integrations.
L5 Accounts map (explore): `account.add` never writes `network` (default 'tiktok'), unique index on lower(handle) only, GUI form hardcodes TikTok (crew_pages.rs:169-225), non-TikTok cards say "Only TikTok connections are supported right now." (crew_pages.rs:308). TikTok link = real OAuth PKCE loopback + Content Posting API via system curl; keys per account in $DATA_DIR/oauth/<id>.json.
L6 (owner answers) "YouTube e Instagram por API"; "Por cuenta, como hoy"; apps: "Ninguna todavía".
L4 feat/experiments WIP (uncommitted, last touched 2026-12-20 21:30, no live owner seen): experiments.rs 630 lines, store/experiments.rs 211, flow/metrics/campaigns wired; tests/docs not yet.
