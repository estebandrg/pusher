# UI handoff: what the GUI needs for the new daemon features

For the agent working on `crates/pusher-gpui`. The daemon side is done in the branches below; this lists what the GUI must do to use it. The full contract is `docs/daemon-protocol.md`; this file is the checklist.

| Feature | Daemon branch | Status |
|---|---|---|
| Workspaces | `feat/workspaces` (571d5ce) | done, verified |
| Metrics | `feat/metrics` (on top of `feat/workspaces`; protocol in 808c97e) | protocol final; daemon-side learning (planner prompt) in progress, no GUI impact |
| Campaigns | `feat/campaigns` (on top of `feat/metrics`) | daemon done; GUI is section 3 |
| Accounts on TikTok, YouTube, Instagram | `feat/consolidate` (27f9576) | daemon and GUI done in `feat/consolidate` (accounts_model.rs, accounts_ui.rs, publish_pages.rs); verified against local fakes only |
| Experiments | `feat/experiments` (on top of `feat/campaigns`) | daemon done; GUI is section 5 |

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
1. **Pass `workspace: <active id>` on every scoped command**: `template.*`, `variants.*`, `variant.*`, `ai.job`, `board.get`, `chat.plan`, `chat.agent`, `plan.get`, `plan.accept`, `slots.overview`, `slot.*`, `rules.check`, `publish.status`, `models.test`, `account.add`, `account.list`.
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

## 3. Campaigns

> **Variant status `scheduling`** (all variant lists): a transient state while a variant is being composed into a slot (manual schedule, plan accept or a campaign). Show it as "Scheduling…", disable its actions, and refresh; it becomes `scheduled` or goes back to `approved` within seconds. `variant.set_status` refuses it ("This variant is being scheduled; try again in a moment.").

Full contract: "Campaigns" section of `docs/daemon-protocol.md`. A campaign is a standing instruction ("every 2 days at 18:00 post a new variant of this template on these accounts"); the daemon turns it into slots by itself and the calendar shows them like any other slot. All commands are scoped: pass `workspace`.

### Commands
- `campaign.create {name, template_id, accounts, times, time_zone, time_mode?, every_days | weekdays, starts_on?, ends_on?, horizon_days?, auto_publish?, auto_generate?, auto_approve?}` → `{id}`
- `campaign.list {}` → `{campaigns:[campaign]}`; `campaign.get {id, limit?}` → the campaign plus `occurrences`
- `campaign.update {id, ...}`, `campaign.pause {id}`, `campaign.resume {id}`, `campaign.remove {id, cancel_future?}` → `{cancelled}`
- `campaign.preview {…create fields…}` or `{id}` → `{occurrences, total}`; stores nothing
- Campaign fields: `id, name, template_id, accounts, times, time_mode, every_days, weekdays, time_zone, starts_on, ends_on, horizon_days, auto_publish, auto_generate, auto_approve, state, created_at, needed, available, generation:{job, last_started_at, note}`.
- Occurrence fields (`get.occurrences`, oldest first): `local_date, local_time, account_id, account, at, local_hour, outcome (scheduled|skipped|pending), reason, slot_id, variant_id, variant_title, handled_at`.

### What the GUI must show and send
1. **Create form** (a "New campaign" action on the template or in a Campaigns page):
   - name (1-120 characters), template (picker of the workspace's templates), accounts (multi-select of `account.list {workspace}`, 1-10);
   - times: 1-6 local `HH:MM` entries; time zone (default the system's, as for `chat.plan`);
   - time mode, a choice: "Post at every time each day" (`each`, default) or "Rotate: one time per day, taking turns" (`rotate`; each day uses the next time, one post per account per day);
   - cadence, one of: "every N days" (1-30) or weekday chips Mon-Sun (send `weekdays` as `mon..sun`, lowercase); never both;
   - start date (default today), optional end date, horizon in days (1-30, default 14);
   - "Post automatically" toggle reusing the consent form of scheduling (`auto_publish`: privacy level, caption, flags, AI label); off = manual;
   - "Write new variants when they run out" (`auto_generate`) and, only when that is on, "Approve them automatically" (`auto_approve`).
   - Show the daemon's message as is for any refusal (`times must not repeat.`, `auto_approve needs auto_generate.`, `@x is not linked to this workspace.`, ...). Offer **Preview** before saving: send the same body to `campaign.preview`.
   - The daemon refuses a campaign whose times all fall in one hour (a single time, or 18:00 and 18:30), in both modes: `With one posting hour, every occurrence after the first breaks the rule "never post at the same hour twice in a row on the same account". Add a second time at another hour, or use time_mode "rotate" with two or more hours.` Show it as is next to the times field; validating on the form (fewer than two distinct hours) avoids the round trip. The same refusal applies to edit and preview.
2. **List**: `campaign.list`: name, cadence ("every 2 days" / "Mon, Wed"), times, accounts, state (active/paused) and a counter `available / needed`. When `needed > available` show "Needs N more variants"; if `auto_generate` is off offer to generate (`variants.generate`) or approve drafts; if `generation.note` is set show it (for example "No model is assigned to Variant writer…" with a link to Models); if `generation.job` is set show "Writing variants…".
3. **Detail** (`campaign.get`): the settings, `needed`/`available`, and the occurrences with their outcome: `scheduled` links to the slot (`slot_id`, in the calendar) and shows `variant_title`; `skipped` shows `reason` in plain words (rule clash, no variant available, account no longer linked, time already past, ...); `pending` is momentary. Use `limit` to show more. Refresh on demand or every minute; the daemon extends campaigns about once a minute.
4. **Edit** (`campaign.update`): name, accounts, times, time mode, cadence, end date, horizon, `auto_*`. Template, time zone and start date cannot change (the daemon refuses them). Tell the owner that changes apply to occurrences not handled yet: slots already made stay.
5. **Pause / resume**: toggle; resuming does not make up what passed (those occurrences show as skipped `time already past`).
6. **Remove**: confirm with a choice: "Keep the planned slots" (`cancel_future: false`) or "Also cancel its planned slots" (`cancel_future: true`, only slots not yet rendering are cancelled; show `cancelled`).
7. **Preview**: list `occurrences` with date/time, account, variant title and verdict; show `reason` for `skipped` rows. `total` can exceed the 100 rows returned.
8. **Calendar** needs nothing new: campaign slots appear in `slots.overview` with their variant and, if the campaign has consent, `auto_publish`.
9. **Chat**: the Planner knows the active campaigns, and the chat agent creates, pauses and resumes campaigns and creates experiments; the transcript shows each as a card (`chat_cards.rs`).

## 4. Accounts on TikTok, YouTube and Instagram

Full contract: "Accounts, linking and publishing" in `docs/daemon-protocol.md`. Daemon work is in `feat/consolidate` (`crates/pusherd`: `net.rs`, `youtube.rs`, `instagram.rs`). **YouTube and Instagram are verified only against local stand-in servers** until the owner creates the developer apps (Google Cloud Desktop OAuth client; Meta app with Instagram API with Instagram Login); tell the owner so where it matters (the readiness messages already do). Nothing breaks if the GUI does nothing: accounts default to TikTok.

### Commands and fields
- `account.add {handle, network?, note?, hue?}`: `network` is `tiktok` (default), `youtube` or `instagram`. An unknown network is refused with `Unknown network "x". Choose one of: tiktok, youtube, instagram.` and nothing is created. The same handle may exist once per network, so a list can hold `@clips` on TikTok and on YouTube: show the network next to the handle everywhere an account is picked.
- `network.list {}` → `{networks:[{id, label, link_mode, publish_scope, measure_scope, keys_hint, needs_redirect_uri, prerequisites:[text], limits:[text], verified_against}]}`. Use it to build the form instead of hardcoding: the picker, the key labels, the prerequisite checklist and the limits.
- `account.set_oauth {id, client_key, client_secret, redirect_uri?}`: the same two fields for every network (YouTube: the Google OAuth client ID and secret; Instagram: the Instagram app ID and secret). **Instagram also needs `redirect_uri`** (the https address registered in the Meta app); the other networks refuse it. Labels: TikTok "Client key / Client secret", YouTube "OAuth client ID / Client secret", Instagram "App ID / App secret / Redirect URI".
  - **Instagram public address** (optional fields of the same command): `public_base_url` (https, e.g. `https://clips.example.com`) and `public_port` (the local port the owner's tunnel/host forwards to); both or neither, `null` clears. Instagram downloads each Reel from a public URL (no Facebook upload is used), so it needs either these or `cloudflared` installed on this computer. Offer it as "Public address for videos (optional if cloudflared is installed)". It can be saved while linked: send only `{id, public_base_url, public_port}`.
- `account.link_start {id}` → `{url, mode, redirect_uri, scope, seconds, ...}`. Open `url` in the browser. Do not send `scopes` for YouTube or Instagram (TikTok only).
  - `mode: "loopback"` (TikTok, YouTube): poll `account.link_status {id}` every second or two until `linked` or `failed` (show `error`); `seconds` is the window.
  - `mode: "paste_url"` (Instagram): show `instructions` and a text box: "After approving, copy the full address from the browser's address bar and paste it here" → `account.link_finish {id, url}` → `{state: "linked"}`. Show the error as is (wrong redirect, wrong state, owner said no, code already used); after an error the owner starts again with `account.link_start`.
- `account.unlink`, `account.refresh_profile`, `account.link_cancel`, `account.remove`: unchanged, for every network. Show `warning` from `account.unlink` / `account.remove` (Instagram always returns one: where to remove the app on Instagram's side).
- `account.creator_info` is TikTok only (the others answer an error). For YouTube and Instagram the publish panel has no per-account options to load.
- `slot.publish {id, privacy_level, caption, ...}` and `auto_publish`: same fields on every network. TikTok flags (`disable_*`) are ignored elsewhere; **hide them and the AI-label toggle for Instagram** (the label has no Instagram field). Privacy: YouTube is public only for `PUBLIC_TO_EVERYONE` and private otherwise (offer "Public" / "Private" there); **Instagram is always public**: offer only "Everyone" (the daemon refuses anything else with a message).
- `publish.status`, `slots.overview` (`publish`), `metrics.*`: unchanged. `metrics.post` post ids are the network's own (a YouTube video id, an Instagram media id); YouTube and Instagram posts are `public` from the start (no `pending` wait) and YouTube shares are 0.

### `account.list` rows
New fields: `network` and `readiness`:
`{network, label, link_mode, linked, can_link, can_publish, can_measure, missing:[{code, message}], limits:[text]}`.
`metrics_scope` now means "this account's permission for numbers" on every network.

### What the GUI must change
1. **Add form**: a network picker (TikTok / YouTube / Instagram, default TikTok) next to the handle. Replace "Only TikTok connections are supported right now." with the real flow below.
2. **Account card per network**, driven by `readiness`:
   - `missing` empty: show it ready (profile, followers, can publish / can measure).
   - Otherwise show the `message` of each missing item in order, with the action that fixes it: `keys` / `redirect_uri` → the keys form (with the network's prerequisite list from `network.list`); `link` → "Link" (`account.link_start`); `relink` → "Link again" (also when `link_error` says why); `publish_permission` / `measure_permission` → "Link again, allowing every permission"; `public_url` → "Install cloudflared, or set a public address for videos" with the fields above; `professional_account` → plain text (switch the Instagram account to Business or Creator in the Instagram app, then `account.refresh_profile` clears it).
   - `limits`: show once, collapsed, under the card (YouTube: private until Google audits the app, 7-day authorization while in Testing, 6 uploads a day; Instagram: only app testers until App Review, Reels always public; TikTok: private until audited).
3. **Publish panel**: by the account's network as above; refuse to open it while `can_publish` is false and show `missing` instead.
4. **Readiness for scheduling pickers**: offer an account for publishing only when `can_publish`; an account that cannot publish can still be scheduled for manual posting, but say so.
5. **Wording**: never say "TikTok" for a YouTube or Instagram account; use `readiness.label`.

## 5. Experiments

Full contract: "Experiments" section of `docs/daemon-protocol.md`. Compare 2-4 groups (arms) of approved variants posted under balanced conditions. All commands are scoped: pass `workspace`.

### Commands
- `experiment.preview {name, arms:[{label, variant_ids}], accounts, times, time_zone, starts_on?, metric?, auto_publish?}` → `{posts, total, ok, arms}`; stores nothing
- `experiment.create {…same…}` → `{id, posts}`
- `experiment.list {}` → `{experiments:[summary]}`; `experiment.get {id}`; `experiment.cancel {id}` → `{cancelled}`; `experiment.promote {id, count}` → `{job}`

### What the GUI must show and send
1. **Create form**: name, 2-4 arms (label + pick 1-6 approved variants each), accounts, at least two times in different hours, time zone, optional start date, metric (Views / Engagement), optional auto-publish consent. Always offer **Preview** first (`ok` false means some post is `refused`; show each `reason`). Show refusals as is.
2. **List**: name, `status` (running / finished), `measured / posts`, and the verdict (`leader`, `lift` as %, `confidence`).
3. **Detail** (`experiment.get`): per arm the means (`mean_views`, `mean_engagement`) and its posts with state and numbers; unmeasured posts show "not measured yet" (never zero). Show the verdict: when `leader` is null show `verdict.reason`. Say "likely" vs "clear" plainly; there is no statistical significance claim. Refresh on demand; numbers arrive at 24 h after posting.
4. **Cancel**: confirm; planned slots are cancelled and variants go back to approved; posts already made and their numbers stay.
5. **Promote** (only when `status` is `finished` and `verdict.leader` is set): ask for `count` 1-10, call `experiment.promote`, then follow the returned job like `variants.generate` (`ai.job`).
6. **Calendar** needs nothing new: experiment posts appear as ordinary slots. **Chat**: no change.
