# pusherd control protocol

A Unix socket (`$PUSHER_DATA_DIR/pusherd.sock`, mode 600). One request per line, one reply per line. The UTF-8 request limit is 16 KiB excluding LF or CRLF. Only `chat.agent` accepts up to 384 KiB to fit the full conversation window, escaped text and attachment paths. Oversized requests close the connection.

## Quick path

1. `ping` answers `pong`.
2. `slot.add {json}` plans a video at an exact time for an account. The owner's rules run first.
3. The daemon renders it ahead of time (30 min lead), one render at a time, and the slot becomes `ready`.
4. The owner publishes a ready slot (`slot.publish`), or opted in to automatic publishing for it when scheduling (see below). `slot.mark_published` stays as a manual confirmation.

## Legacy commands (unchanged)

`ping`, `enqueue <project_dir> <output>`, `status <id>`. Paths cannot contain spaces here.

## Workspaces

A workspace is one project: its own media, templates, variants, plans and calendar. Accounts are global (one row, one OAuth token) and are linked to the workspaces that use them. Models and usage stay global.

| Command | Fields | Reply |
|---------|--------|-------|
| `workspace.list` | none | `{"workspaces":[...]}` |
| `workspace.get` | `id` | the workspace |
| `workspace.create` | `name`, optional `root` (absolute) | the workspace; makes `media/`, `projects/` and `renders/` under its root |
| `workspace.rename` | `id`, `name` | `{}` |
| `workspace.remove` | `id` | `{}`; refused while it has templates, variants, slots or plans, and for the default workspace. Files on disk are never deleted |
| `workspace.link_account` | `workspace`, `account` (id) | `{}`; linking twice is a no-op |
| `workspace.unlink_account` | `workspace`, `account` (id) | `{}`; refused while the workspace has planned, creating or ready slots for that account |

A workspace: `id, name, root, media_dir, default, accounts (ids linked to it), created_at`. Without `root`, a new workspace lives in `<data_dir>/workspaces/<id>`; a relative `root` is refused with `root must be an absolute path.`. An unknown workspace answers `There is no such workspace.`.

**The `workspace` field.** Every command that works on workspace-owned rows takes an optional integer `workspace`; when omitted it means the default workspace (id 1), so clients that know nothing about workspaces keep working. These are: `template.*`, `variants.*`, `variant.*`, `ai.job`, `board.get`, `chat.plan`, `chat.agent`, `agent.get`, `agent.confirm`, `agent.cancel`, `plan.get`, `plan.accept`, `slots.overview`, `slot.*` (including `slot.add`, `slot.list` and `slot.publish`), `rules.check`, `publish.status`, `metrics.post`, `metrics.overview`, `metrics.export`, `campaign.*`, `voice.*`, `models.test`, `account.add` and `account.list`. Every other command (`models.get`, `models.set`, `usage.*`, `account.update`, `account.remove`, `account.link_*`, ...) is global and refuses `workspace` as an unknown field.

**Isolation.** A command never reads or changes a row of another workspace. A template, variant, AI job, plan or slot id from another workspace answers exactly like one that does not exist (`There is no such template.`, `...variant.`, `...job.`, `...plan.`, `...slot.`, `There is no such campaign.`), and lists only show the workspace's own rows. A refused request changes nothing. Variants follow their template, plans their AI job and publishes their slot.

**Accounts.**
- `account.add` links the new account to `workspace` (the default one when omitted).
- `account.list {"workspace"}` lists the accounts linked to that workspace; `account.list {}` lists every account. Each row carries `workspaces`, the ids it is linked to.
- Slots, scheduling (`variant.schedule`, `slot.add`, `rules.check`) and planning only accept accounts linked to the workspace; otherwise `<handle> is not linked to this workspace.` and nothing is created. `slot.add` and `rules.check` identify the account by `account` (its handle), which must be registered.
- The posting rule is per account, not per workspace: it checks the account's slots in every workspace.
- `account.remove` also removes the account's links.

**`chat.agent` attachments.** Besides `message`, `time_zone`, `history` and `renders_dir`, the request takes two optional lists, each at most 20 entries (a repeated entry counts once):
- `media`: absolute paths of existing files; they are listed in the agent prompt as attached media. Otherwise `media must be absolute paths of existing files: <path>.` or `media has at most 20 files.`.
- `accounts`: the accounts the owner mentioned with `@`, `[{"id", "handle", "network"}]`. Only `id` is trusted; the daemon reads handle and network from its own store and lists them in the prompt (`Accounts the owner mentioned with @ ...`) so the agent uses those accounts. Each id must exist (`There is no such account: <id>.`) and be linked to the workspace (`<handle> is not linked to this workspace.`); a malformed list answers `accounts must be a list of {id, handle, network}.` and more than 20 `accounts has at most 20 entries.`. A refused request creates no job.

**Folders.** A workspace keeps `media/`, `projects/` and `renders/` under its `root`. `variant.schedule` builds the variant's project and render in the workspace's own `projects/` and `renders/`.

**Migration.** A `pusher.db` from before workspaces opens with all templates, AI jobs and slots in a default workspace named `Default` whose root is the data directory (so `media/`, `projects/` and `renders/` keep their paths), and every existing account linked to it. Opening it again changes nothing.

## Slot commands

The argument is one JSON object on the same line, so paths may contain spaces. Unknown fields are errors. Each command also takes an optional `workspace` (default workspace when omitted); a slot of another workspace answers `There is no such slot.`. `slot.add` and `rules.check` need `account` to be a registered account linked to the workspace; the rules still look at the account's slots in every workspace. `slot.list` lists the workspace's slots. Replies are `ok <json>` or `error: <reason>`.

| Command | Fields | Reply |
|---------|--------|-------|
| `slot.add` | `account`, `at` (unix s, UTC), `local_hour` (0-23, the wall-clock hour the owner meant), `title`, `project_dir`, `output` (absolute) | `{"id"}` |
| `rules.check` | same as `slot.add` | `{"accepted":true}`, nothing stored |
| `slot.list` | optional integer `from`, `to` (unix s, `to` exclusive; invalid types are rejected here and by `slots.overview`) | `{"slots":[...]}` |
| `slot.get` | `id` | the slot |
| `slot.cancel` / `slot.discard` | `id` | `{}` |
| `slot.reschedule` / `slot.run_now` | `id`, `at`, `local_hour` | `{}`; a missed or failed slot returns to `planned` |
| `slot.mark_published` | `id` | `{}`; only from `ready`; **manual confirmation only** |

A slot: `id, account, at, local_hour, title, project_dir, output, state, reason, job_id`.

**The same video is not scheduled twice on one account.** `variant.schedule` (also from plans, campaigns and experiments), `slot.add`, `rules.check`, and `slot.reschedule` / `slot.run_now` of a `missed` or `failed` slot are refused with `This video is already scheduled on <handle> for <YYYY-MM-DD HH:MM>.` or `This video already went out on <handle> on <date>.` (the daemon's time zone). "Same video" is the same variant, the same output path, or an output file with identical bytes. It counts while the other slot is `planned`, `creating`, `ready`, `sent_to_inbox` or `published`; cancelled, missed and failed slots block nothing. Another account may post the same video.

## States

`planned -> creating -> ready -> published`, plus `failed`, `missed`, `cancelled`, and `sent_to_inbox` (`ready -> sent_to_inbox -> published | cancelled`, see TikTok drafts; additive: older clients show it as an unknown state). Only these moves are legal; anything else is refused with the reason.

| Rule | Behaviour |
|------|-----------|
| Never the same hour twice in a row on one account | Checked on add and reschedule, against the neighbour before and after. Missed, failed and cancelled slots never went out, so they do not count. The reply names the hour and the slot it clashes with. |
| Missed slots | A slot more than 5 min past its time becomes `missed`, including on startup, unless it has a publish attempt that is running or complete. A missed slot is **never** rendered or published on its own; the owner reschedules or cancels it. |

## Boundaries

- Nothing is published. `published` is a confirmation the owner makes.
- Time zones: the client sends the UTC instant and the local hour; the daemon does no zone arithmetic.
- Verified by `scripts/check-daemon-slots.sh` against a real, isolated `pusherd`.

## Accounts, linking and publishing (TikTok, YouTube, Instagram)

Same line protocol: `<command> <json>` and `ok <json>` or `error: <reason>`. An account lives on one **network** (`tiktok`, `youtube` or `instagram`); the same handle may exist once per network. Everything below works the same way on the three, except where a table cell says otherwise.

> **What is verified.** TikTok has been exercised against a local stand-in (`scripts/check-tiktok-link.sh`, `scripts/check-publish-flow.sh`), never against TikTok itself. **YouTube and Instagram are verified only against local stand-in servers** (`cargo test -p pusherd`, `networks_tests`): the real services have not been called, because the developer apps below do not exist yet. Their request shapes follow the providers' public documentation as of the time of writing; expect small corrections on the first real link. Meta retires Graph API versions about two years after release: the version Pusher calls is `GRAPH_VERSION` in `crates/pusher-core/src/instagram.rs`.

| Command | Fields | Reply |
|---------|--------|-------|
| `account.add` | `handle`, `network` (optional, `tiktok` default), `note`, `hue` | `{id}`. An unknown network is refused (`Unknown network "x". Choose one of: tiktok, youtube, instagram.`) and nothing is stored. A handle is unique per network, ignoring case: `@x is already registered.` (TikTok) or `@x is already registered on youtube.` |
| `account.update` / `account.remove` | `id`, `note`, `hue` / `id` | registry; an account with planned slots, or a draft waiting in its TikTok inbox (`sent_to_inbox`, which can be sent again), cannot be removed (slots remember the account they were made for, so another network's account with the same handle does not block it) |
| `account.set_oauth` / `account.clear_oauth` | `id`, `client_key`, `client_secret`, and for Instagram `redirect_uri` (https, no query) and optionally `public_base_url` + `public_port` | stored in `oauth/<id>.json` (mode 600), **never returned**. `client_key` is TikTok's client key, Google's OAuth client ID, or Instagram's app ID. `redirect_uri` is required for Instagram and refused for the others. Instagram's **`public_base_url`** (https origin, optional path, no query) and **`public_port`** (the local port the owner's tunnel or host forwards to) go together, may be `null` to clear, are kept when the keys are saved again, and **can be saved while the account is linked** by sending them without keys (`{id, public_base_url, public_port}`). Other networks refuse them. For **TikTok photo posts**, **`photo_base_url`** (an https domain or URL prefix verified in TikTok for Developers, no query) and **`photo_port`** (the local port it forwards to) go together the same way: `null` clears, kept when the keys are saved again, and saved alone while linked (`{id, photo_base_url, photo_port}`); other networks refuse them. Without them `readiness.photo.missing` carries `photo_domain` |
| `network.list` | none | per network: `id, label, link_mode, publish_scope, measure_scope, keys_hint, needs_redirect_uri, prerequisites[], limits[], verified_against` |
| `account.link_start` | `id`; TikTok only: `scopes` (subset of `user.info.stats`, `user.info.profile`, `video.list`, `video.publish`, `video.upload`; default `user.info.stats`, `video.list`, `video.publish`) | `{url, mode, redirect_uri, scope, seconds, ...}`. `mode` is `loopback` (TikTok, YouTube: Pusher listens on `http://127.0.0.1:<port>/callback/` for 5 minutes) or `paste_url` (Instagram: the reply also has `instructions`). `scopes` for YouTube/Instagram is refused: their permissions are fixed |
| `account.link_finish` | `id`, `url` | **Instagram only.** Meta accepts only a registered HTTPS redirect, so the owner opens `url`, approves, and pastes the final address the browser ends on (`https://…?code=…&state=…#_`). Reply `{state: "linked"}`; errors say what is wrong with the address (wrong redirect, wrong `state`, no code, owner said no). A code is used once. TikTok and YouTube answer `nothing to paste` |
| `account.link_status` / `account.link_cancel` | `id` | `idle`, `waiting`, `exchanging`, `linked`, `failed` (with `error`) |
| `account.unlink` | `id` | TikTok and YouTube revoke the grant; Instagram has no revoke call, so the reply `warning` tells the owner where to remove the app. Tokens and profile are forgotten |
| `account.refresh_profile` | `id` | followers, following, likes, videos (YouTube: subscribers, `videos`); appends an account snapshot (see Metrics). Instagram also re-reads `account_type` |
| `account.creator_info` | `id` | **TikTok only**: what TikTok lets this account post (`privacy_options`, interaction limits, longest video) |
| `variant.schedule` | `id`, `account_id`, `at` (unix s), `local_hour`, optional `auto_publish` | `{slot_id, seconds, account}`; composes the video, takes a slot (owner rules apply). The slot remembers `account_id` |
| `variant.unschedule` | `id` | cancels the slot; the variant is approved again |
| `slot.publish` | `id`, `privacy_level`, `caption`, and TikTok's `disable_comment`, `disable_duet`, `disable_stitch`, `ai_label`, optional `mode` (`"direct"` default, or `"draft"`; see TikTok drafts) | `{publish}`; only a rendered slot of a linked account: `ready`, or `sent_to_inbox` (a draft can be sent again, or the video published directly; a `published` slot cannot be sent again). `privacy_level` is required for `direct` and optional (ignored) for `draft`; any other `mode` is refused with `mode must be "direct" or "draft".` before anything is sent |
| `publish.status` | `slot_id` | latest attempt: `preparing`, `uploading`, `processing`, `complete`, `failed` (with `error` and `retry`), plus `mode` (`direct` or `draft`); a completed draft also carries `message` |

`account.list` rows carry, besides the fields they always had, `network` and **`readiness`**:

```json
{"network": "instagram", "label": "Instagram", "link_mode": "paste_url", "linked": false,
 "can_link": false, "can_publish": false, "can_measure": false,
 "missing": [{"code": "keys", "message": "Save the Instagram app ID and app secret of your Meta app …"}],
 "limits": ["…"]}
```

`missing` is empty exactly when the account can be linked, published to and measured. Codes: `keys` (no client key/secret), `redirect_uri` (Instagram), `link` (keys saved, not linked), `relink` (the grant ended: link again), `publish_permission` and `measure_permission` (linked without that permission), `professional_account` (Instagram personal account), `public_url` (Instagram, once linked: neither a public base URL nor `cloudflared` is available). `can_link` means the keys are complete; `can_publish` means linked, permitted and eligible. `metrics_scope` is the same as `can_measure` while linked.

### What the owner has to create

| Network | Needed before an account can work |
|---------|-----------------------------------|
| **TikTok** | A TikTok developer app (developers.tiktok.com) with Login Kit and Content Posting API; register `http://127.0.0.1:*/callback/` as a redirect URI; give its client key and secret to the account. |
| **YouTube** | A Google account with a YouTube channel. A Google Cloud project with **YouTube Data API v3** enabled and an **OAuth client of type “Desktop app”** (APIs & Services → Credentials), plus the OAuth consent screen with your Google account as a test user. Give the client ID and secret to the account; a Desktop client needs no redirect registered (Pusher uses a loopback address and PKCE). Scopes: `youtube.upload`, `youtube.readonly`. |
| **Instagram** | An Instagram **Business or Creator** account (a personal account links but cannot publish). A Meta developer app with **Instagram API with Instagram Login** added; the account added as an Instagram tester (or the app live); permissions `instagram_business_basic`, `instagram_business_content_publish`, `instagram_business_manage_insights`. A **valid HTTPS redirect URI** registered in the app's Instagram login settings (any page you control; Pusher never needs it to load). Give the app ID, app secret and that redirect URI to the account. **A public address for the videos**: Instagram Login has no local-file upload (that exists only with Facebook Login for Business, which Pusher does not use), so Instagram downloads each Reel from a public https URL. Either install **`cloudflared`** (Pusher opens a free quick tunnel for each publish and closes it after), or point your own tunnel/host at a local port and save `public_base_url` + `public_port` on the account. Nothing Facebook-related is needed. |

### Limits to expect (not bugs)

- **TikTok**: until the app passes TikTok's Content Posting audit, posts can only be private (“Only me”). Per-video numbers need `video.list` and a public post.
- **YouTube**: videos uploaded through an API project that Google has not audited are **locked private** until it passes YouTube's API compliance audit. Quota: 10,000 units a day by default and one upload costs 1,600 (about six uploads a day); a refused upload says so. While the consent screen is in “Testing”, Google ends the authorization after 7 days (the account asks to be linked again). Shorts are not a separate call: a vertical video of up to 3 minutes is a Short.
- **Instagram**: until Meta approves the app (App Review), only accounts with a role on the app can be linked. A Reel is always public: `slot.publish` and automatic publishing refuse any `privacy_level` other than `PUBLIC_TO_EVERYONE` with `Instagram publishes Reels to everyone; it has no private option…`, before anything is sent. 100 API-published posts per account per 24 hours. The access token lasts 60 days and is renewed when a week is left; one that ends first cannot be renewed and the account asks to be linked again. The AI label has no Instagram API field and is ignored there.

### How each network publishes

- **TikTok**: Content Posting API (Direct Post). The owner chooses the privacy level (among those TikTok offers that account), the caption and the AI label per post. Videos up to 64 MiB go in one request, larger ones in 32 MiB chunks. A restart fails an attempt that had not finished uploading (nothing was posted) and resumes one TikTok is already processing.
- **YouTube**: resumable upload (`upload/youtube/v3/videos?uploadType=resumable&part=snippet,status`): the slot's title is the video title, the caption its description, `selfDeclaredMadeForKids` is `false`, `containsSyntheticMedia` follows the AI label. Privacy: **public only when the owner chose `PUBLIC_TO_EVERYONE`, private for every other choice**. The attempt is `processing` until YouTube says the video is processed; a rejected or failed video (duplicate, codec…) fails the attempt with the reason. The upload address Google returns must be a `googleapis.com` host or the video is not sent.
- **Instagram**: Pusher serves the rendered file read-only from `127.0.0.1` (the account's `public_port`, or any free port with `cloudflared`) under an unguessable one-time path `/v/<random>.mp4` that supports HEAD and Range requests with correct `Content-Type`/`Content-Length`; nothing else is ever served, and the port closes when the publish ends (after `FINISHED`, `ERROR`, or the wait ran out). It then creates a Reels container with that public `video_url` (`media_type=REELS`, `caption`, `share_to_feed`), polls the container's `status_code` until `FINISHED` (`ERROR` and `EXPIRED` fail the attempt with Instagram's reason), then `media_publish`. The public address is `public_base_url` (+ the path) when saved, else a `cloudflared tunnel --url http://127.0.0.1:<port>` started for that publish (its `trycloudflare.com` address is read from its output, 30 s at most, and the process is stopped afterwards). With neither, `slot.publish` is refused before any request (`Instagram has to download the video from a public https address… Install cloudflared… or save a public base URL…`), automatic publishing records the same reason in the slot, and `readiness.missing` has `public_url`. The attempt is `processing` while Instagram works.

On every network a refused attempt leaves the slot `ready` and nothing posted; `retry` says whether trying again can help. When the answer to the end of an upload is lost, or the service restarts there, the network is asked before anything is offered again: TikTok by its `uploaded_bytes`, YouTube by its upload session, Instagram by its container. The attempt stays `processing` meanwhile. If nobody can say whether the video arrived, it fails with `retry: false` and asks the owner to check the account. Publishing is **opt-in per slot** (see below): nothing posts without the owner's consent for that slot.

### Tokens

TikTok access tokens last about 2 hours and are renewed ahead of time; its refresh tokens rotate on every renewal and the new one is saved immediately. YouTube access tokens last about 1 hour and are renewed with the refresh token Google gave once (it stays the same). Instagram has one long-lived token: renewed when a week is left (Instagram refuses a renewal for a token under 24 hours old; that is not an error while the token works). All tokens live in `oauth/<id>.tokens.json` (mode 600) and are never returned or logged.

### Numbers

Posts feed the same metrics tables as TikTok's (see Metrics): YouTube's `viewCount`, `likeCount`, `commentCount` (shares are 0), Instagram's insights `views`, `likes`, `comments`, `shares`. Post ids are the network's own (`metrics.post` shows the YouTube video id or Instagram media id). YouTube and Instagram posts are tracked as public as soon as they are published (there is no waiting for ids).

### Environment overrides (tests)

`PUSHER_TIKTOK_TEST_BASE`, `PUSHER_YOUTUBE_TEST_BASE` and `PUSHER_INSTAGRAM_TEST_BASE` point the daemon at a local stand-in (`http://127.0.0.1:<port>` or `http://localhost:<port>` only; anything else is ignored so keys can never be sent elsewhere). The stand-in serves: YouTube `/o/oauth2/v2/auth`, `/token`, `/revoke`, `/youtube/v3/channels`, `/youtube/v3/videos`, `/upload/youtube/v3/videos`; Instagram `/oauth/authorize`, `/oauth/access_token`, `/access_token`, `/refresh_access_token`, `/v23.0/…`; the stand-in downloads the container's `video_url` itself (so tests need a loopback port behind the public address).

Verified by `scripts/check-tiktok-link.sh` and `scripts/check-publish-flow.sh` (`PUSHER_REAL_RENDER=1` uses the real HyperFrames) for TikTok, and by the `networks_tests` suite for the three networks, against local stand-ins. **Not verified against the real services**, which need the owner's developer apps.

## Automatic publishing (opt-in per slot)

`auto_publish` is `{"privacy_level", "caption", "disable_comment", "disable_duet", "disable_stitch", "ai_label", "mode"}` (`mode` is `"direct"`, the default and left out of what is stored, or `"draft"`, see TikTok drafts; a draft needs no `privacy_level`): `privacy_level` is required and one of `PUBLIC_TO_EVERYONE`, `MUTUAL_FOLLOW_FRIENDS`, `FOLLOWER_OF_CREATOR`, `SELF_ONLY`; `caption` is at most 2200 UTF-16 units (default empty); the flags default to `false`, and `ai_label` to `true`. It is the owner's consent, given when scheduling, and is stored with the slot. Unknown fields and bad values are errors and store nothing.

| Command | Fields | Reply |
|---------|--------|-------|
| `variant.schedule` | as above, with `"auto_publish": {...}` (absent or `null` = manual) | `{slot_id, seconds, account}` |
| `slot.set_auto_publish` | `id`, `auto_publish` (an object, or `null` to clear; `null` must be written) | `{}`; only while the slot is `planned` or `ready`. Setting it again re-arms the single attempt. |

**Variant statuses.** `draft`, `approved`, `discarded` (set by the owner with `variant.set_status`), then `scheduling`, `scheduled`, `rendering`, `ready`, `sent_to_inbox` (a TikTok draft is in the owner's inbox; not a post), `published` (set by the daemon). `scheduling` is transient: the variant is held by one `variant.schedule`, `plan.accept` or campaign call while its video is composed, so two callers can never give one variant two slots; a second caller is refused with `This variant is already being scheduled.`. It becomes `scheduled` when the slot is taken, or goes back to `approved` if composing or the rules fail. `variants.list` shows it; `variant.set_status` refuses it (`The owner can set draft, approved or discarded.`) and refuses to change a variant while it is held (`This variant is being scheduled; try again in a moment.`). A variant left in `scheduling` by a daemon that stopped is `approved` again when pusherd starts.

The scheduler (every second) starts `publish` for a **ready** slot with consent once `now >= at`, if it has no running or complete attempt. Rules:

### TikTok drafts (`mode: "draft"`)

TikTok's API cannot add a trending sound to a video. With `mode: "draft"` (in `slot.publish`, or inside `auto_publish` so the scheduled slot does it) the rendered video is sent to the owner's TikTok **inbox** instead of being posted: `POST /v2/post/publish/inbox/video/init/` (scope `video.upload`, no `post_info`; the caption, privacy and interaction flags are chosen in the app), the same chunked `FILE_UPLOAD` and the same status follow-up as a direct post. The attempt is `complete` when TikTok reports `SEND_TO_USER_INBOX` (TikTok has notified the owner; it is not a post); `publish.status` then has `mode: "draft"` and `message`: `Sent to your TikTok inbox as a draft. Open TikTok, add a trending sound and post it.` The owner finishes in the app. The slot becomes **`sent_to_inbox`** (a state of its own, not `published`) with that same sentence as its `reason`, and its variant follows (`variant.status` `sent_to_inbox`). **A draft is never an experiment's post**: `slot.publish` with `mode: "draft"`, `slot.set_auto_publish` with a draft consent, and `experiment.create` with a draft `auto_publish` are refused with `Experiment posts must be published directly so they can be measured.` (nothing is stored or sent; a direct consent or post is unchanged). A draft is not a post anywhere: no post is tracked or measured (`metrics.post` says `none`, experiments and campaigns see no post and no numbers), it does not occupy its hour for the owner's rules, and the scheduler never marks it `missed`. The slot can still be cancelled (`variant.unschedule`) or confirmed by the owner with `slot.mark_published`.

**After the draft.** The video can be sent again as a draft (a second attempt, still `sent_to_inbox`) or published directly with `mode: "direct"` (the slot becomes `published` when TikTok confirms). A real direct post is never repeated (`This video was already published.`, and a `published` slot is not sendable). If TikTok already reports `PUBLISH_COMPLETE` while the attempt is still being followed (the owner posted it from the app within the follow-up), the attempt is tracked like a direct post and the slot becomes `published`. Otherwise **the owner's in-app posting is not tracked**: Pusher stops asking once the draft reached the inbox, and the owner can say it was posted with `slot.mark_published` (the draft is then still not measured, since no post id is known). The only limit TikTok documents is 5 unposted drafts in 24 hours: past it the init answers 403 `spam_risk_too_many_pending_share` and the attempt fails with `TikTok allows at most 5 unposted drafts in 24 hours. Post or delete some drafts in the TikTok app, then try again.` (nothing is uploaded or marked, no automatic retry).

**Where the mode shows.** `variants.list` rows, `variant.get`, `slots.overview` and `publish.status` carry `publish.mode` (`direct` or `draft`); the Flow card shows `in TikTok inbox` for a `sent_to_inbox` variant (`publish failed` when its latest attempt, a resend or direct post, failed) and offers `Publish or send again…`. Only TikTok has drafts (`Sending as a draft exists only for TikTok.` otherwise). An account linked without `video.upload` fails the attempt before anything is sent with `This account was linked without the “Upload videos” permission (video.upload), which sending a video as a draft needs. Unlink it and link it again with that permission on.`; `account.list` rows of TikTok accounts carry `readiness.draft` (`{can_publish, missing}`, code `upload_permission`) next to `readiness.photo`. The app's **Send as draft** button needs only `video.upload` (an account without `video.publish` gets a drafts-only panel; the direct *Publish now* needs `video.publish` as before). Agent: `slot.publish` with `mode: "draft"` still waits for the owner's confirmation card (it sends the video to TikTok), which says it is a draft; so does `slot.set_auto_publish` with `mode: "draft"` (`Send slot #N to its TikTok account's inbox as a draft when it is due (nothing is posted; …)`), while a direct consent still says the slot will `post by itself`.

- One automatic attempt per consent. An attempt that cannot start (the account is not linked, the file is missing) is **not** retried by itself; the reason is put in the slot's `reason` or `publish.error`, and the owner decides (retry with `slot.publish`, reschedule, cancel). Rescheduling a slot or setting the consent again re-arms it.
- **Automatic retry.** A failed automatic attempt is repeated by itself only when nothing was ever sent: it has `retry: true`, and no attempt of that slot has a `publish_id` or began sending the file (YouTube sends it before there is an id). At most **2 retries**, at least **3 minutes** apart, no later than **1 hour** after the slot's time, and only while the consent is still set and the account is linked to its network and to the slot's workspace. Manual publishes (`slot.publish`) are never retried, and a manual attempt ends the automatic ones.
- A slot is not marked `missed` while it has a running or complete attempt, or is still owed an automatic retry. Otherwise a ready slot with no attempt (or only failed ones) still becomes `missed` after the 5 min grace (one whose failure offers no retry stays `ready` for the owner), and a missed slot never publishes.
- Past the grace the slot is missed, not posted: nothing goes out out of schedule.

### Pausing automatic publishing

`automation.get` returns `{"paused": bool}`; `automation.set {"paused": bool}` sets it and returns the same. Both are global (they refuse `workspace`), and the switch survives restarts. While paused no automatic publish or automatic retry starts; rendering and manual `slot.publish` work as before. A slot with consent whose time passes during the pause is `missed` at that moment (on `automation.set {"paused": false}` at the latest), with the reason `Automatic publishing was paused at its time; …`, so resuming never sends it late; reschedule it to send it. The chat agent pauses at once, while resuming only prepares a confirmation card.

### The day-before warning

Once per slot, within 24 hours before an automatic post, the service sends a desktop notification when the post cannot go out: the account is not linked, its app keys are not saved, or the rendered file is gone.

## Calendar overview

`slots.overview {from?, to?}` (unix s, `to` exclusive) returns `{"slots":[...]}` ordered by `at`; each item: `id, account, at, local_hour, title, state, reason, output, output_exists, variant_id, variant_title, template_name, auto_publish, publish, metrics`. `variant_*`, `template_name` are `null` for a slot not made from a variant; `auto_publish` is the stored object or `null`; `publish` is `{status, error, retry, privacy, mode}` of the latest attempt, or `null`; `metrics` is the latest numbers of its post (see Metrics) or `null`.

## Planner (chat)

| Command | Fields | Reply |
|---------|--------|-------|
| `chat.plan` | `message` (1-4000 chars), `time_zone` (IANA name, e.g. `Europe/Madrid`) | `{job}`; follow with `ai.job`. Refused before any job exists when no model is assigned to Planner or the zone is unknown. |
| `plan.get` | `job` | `{reply, proposals:[{variant_id, variant_title, account_id, account, at, local_hour, local, ok, reason}]}`; `local` is `YYYY-MM-DD HH:MM` in the request's zone; `at`/`local_hour` are `null` when the time could not be resolved. Errors: the plan is not ready yet, the plan failed (with the reason), no such plan. |
| `plan.accept` | `job`, `indexes` (at most 20 non-negative integers) | `{results:[{index, ok, slot_id, reason}]}`, one per index |

The Planner is given the current local date and time, the linked accounts, the approved variants (id, title, template), the existing planned/creating/ready slots in local time, the owner's rule text and the message, and answers `{reply, proposals:[{variant_id, account_id, date: "YYYY-MM-DD", time: "HH:MM"}]}` (at most 20; invalid answers fail the job). Each proposal is then checked in order: the variant exists and is approved (and is not used twice in the plan), the account exists, the local time exists exactly once in the zone (a daylight-saving gap or repeated hour is refused), it is in the future, and the owner's rules hold against the existing slots **plus the proposals accepted before it**. Each gets `ok` and, if not, a `reason`. If any proposal was rejected by an owner rule, the model is shown the reasons once and asked for a corrected plan (one correction round only; both calls are recorded in usage; if the correction call fails, the first verdicts stand and `reply` says so).

`plan.accept` schedules each chosen `ok` proposal with the same code as `variant.schedule` (video composed, rules checked again now, variant linked), without automatic publishing. A rejected proposal, an index out of range, a proposal already scheduled (`ok:false`, with its `slot_id`) or a change made since the plan (rule clash, variant no longer approved) is reported per item and creates nothing. Accepting the same index twice never creates two slots. Plans are stored in the `plans` table, keyed by the job.

## Metrics

Pusher keeps what TikTok reports about each published video over time, and each account's growth. Needs the `video.list` permission (a new link asks for it by default). Account rows carry `metrics_scope` (`true` when the account was linked with `video.list`); an account linked without it is not an error and is not forced to `needs_relink`: it simply has no per-video numbers until it is linked again. Account growth (`user.info.stats`) does not need `video.list`.

**Post ids.** When a publish completes, the daemon stores every `publicaly_available_post_id` TikTok returns. TikTok only returns them once the post is public and has passed moderation, which can be after `PUBLISH_COMPLETE`, so the daemon keeps asking (after 1 min, 5 min, 15 min, 30 min, 1 h, then every 2 h, never past 72 h after completion). A post with ids is `public`; one without any after 72 h is recorded as `private` (no per-video numbers; never an error); until then it is `pending`. A `SELF_ONLY` publish never becomes public, so one that completes without ids is `private` at once (no 72 h wait). It resumes after a restart.

**Video numbers.** For public posts the daemon calls `POST /v2/video/query/` (at most 20 videos per request) and appends a snapshot `{at, views, likes, comments, shares}`; earlier snapshots are never changed. A post is measured about 1 h, 6 h, 24 h, 48 h and 7 d after its publish completed, then daily until day 30, then never again; after a pause only one snapshot is taken, not one per missed step. Each account uses its own token (renewed as usual). If one account fails (token, TikTok, network) the reason is recorded, the others go on, and that account waits 15 min before it is tried again. A video TikTok does not return is skipped.

**What worked.** Once a workspace has at least 3 posts measured at 24 h (the snapshot nearest to and at or after 24 h past the publish completing), the Planner prompt and the Variant writer prompt get a short "What worked so far" block built only from those stored numbers: the 3 best and 3 worst variants by views at 24 h and each account's 3 best local hours (whole-number mean of views per post), at most about 1200 characters. Below 3 posts nothing is added. Only the workspace's own posts count.

**Account growth.** Every profile refresh (about every 30 min, or `account.refresh_profile`) appends a snapshot of followers, likes and videos for the account (nothing when TikTok sent none of them).

| Command | Fields | Reply |
|---------|--------|-------|
| `metrics.post` | `slot_id`, optional `workspace` | `{slot_id, visibility, post_ids, snapshots}` |
| `metrics.overview` | optional `since` (unix s), optional `workspace` | `{since, accounts, templates, variants, hours}` |
| `metrics.export` | optional `workspace` | `{path, relative, rows}` |

Both are scoped by `workspace` (default workspace when omitted); a slot of another workspace answers `There is no such slot.`, like an unknown one.

- `metrics.post`: `visibility` is `none` (no completed publish), `untracked` (the publish completed but was never tracked, e.g. it predates metrics: no numbers), `pending`, `public` or `private`. `post_ids` are **strings** (TikTok's ids are int64 and exceed what a JSON number holds in many clients). `snapshots` is `[{post_id, at, views, likes, comments, shares}]`, oldest first.
- `metrics.overview`: adds up the **latest** snapshot of every measured post of the workspace whose publish completed at or after `since` (all when omitted). Posts not measured yet are not counted. Every row has `posts, views, likes, comments, shares`. `accounts`: one per account linked to the workspace, with `account_id, account, metrics_scope, last_refresh` (unix s of the last metrics refresh that worked, or `null`), `error` (why the last refresh or post-id follow-up failed, at most 300 characters, or `null`; a later success clears it) and `growth`: `null` or `{from, to, samples, followers, likes, videos}` where each of the three is `{start, end, delta}` from the first to the last account snapshot at or after `since` (`null` fields when TikTok did not send that number; growth belongs to the account, so it is the same in every workspace the account is linked to). `templates`: `template_id, template`. `variants`: `variant_id, variant, template_id`. `hours`: `local_hour` (the slot's wall-clock hour), ascending. Posts of slots not made from a variant appear in `accounts` and `hours` only.
- `slots.overview` and `variants.list` rows carry `metrics`: `{at, views, likes, comments, shares}` of the latest snapshot of the slot's post (several posts of one publish are added up), or `null`.
- `metrics.export`: writes a new file `exports/metrics-<YYYYMMDD-HHMMSSZ>[-n].csv` in the workspace's media library (an existing file is never overwritten; an `exports` that is a link or not a folder is refused). `path` is absolute, `relative` is library-relative, `rows` counts data lines. One row per post id of each completed publish (a publish without ids yet, and a slot marked published by hand, have one row), with the latest snapshot: `slot_id, account, network, title, template, variant, scheduled_at, published_at, privacy, visibility, post_id, measured_at, views, likes, comments, shares`. UTF-8, CRLF, RFC 4180 quoting; times are UTC RFC 3339; what is unknown or unmeasured is an empty cell, never 0. A text cell that a spreadsheet would read as a formula starts with `'` (so handles export as `'@name`). CSV files do not appear in `library.list`, which lists media only.

## Campaigns

A campaign is a standing instruction in a workspace ("post a new variant of this template every 2 days at 18:00 on these accounts"). The daemon keeps turning it into slots over a rolling horizon. All `campaign.*` commands are scoped by `workspace` (default workspace when omitted); a campaign of another workspace answers `There is no such campaign.`, like an unknown one. Replies are `ok <json>` or `error: <reason>`; unknown fields are errors; a refused request changes nothing.

| Command | Fields | Reply |
|---------|--------|-------|
| `campaign.create` | `name`, `template_id`, `accounts`, `times`, `time_zone`, one of `every_days` / `weekdays`, optional `time_mode`, `starts_on`, `ends_on`, `horizon_days`, `auto_publish`, `auto_generate`, `auto_approve` | `{"id"}` |
| `campaign.list` | none | `{"campaigns":[campaign]}` |
| `campaign.get` | `id`, optional `limit` (1-500, default 50) | the campaign plus `occurrences` |
| `campaign.update` | `id` and any of `name`, `accounts`, `times`, `time_mode`, `every_days` or `weekdays`, `ends_on`, `horizon_days`, `auto_publish`, `auto_generate`, `auto_approve` | `{}` |
| `campaign.pause` / `campaign.resume` | `id` | `{}`; idempotent |
| `campaign.remove` | `id`, optional `cancel_future` (bool, default `false`) | `{"cancelled": n, "disarmed": m}`: posts not rendered yet are cancelled; rendered ones stay but no longer post by themselves |
| `campaign.preview` | the fields of `campaign.create`, **or** only `id` | `{"occurrences":[...], "total"}`; stores nothing |

**Fields.**
- `name`: 1-120 characters on one line. `template_id`: a template of the workspace (`There is no such template.`).
- `accounts`: 1-10 distinct account ids, each linked to the workspace (`<handle> is not linked to this workspace.`, `There is no such account.`).
- `times`: 1-6 distinct local times `HH:MM` (24 h); stored ascending. `time_zone`: IANA name. All dates and times are local to it.
- `time_mode`: `each` (default: every time on every matching date) or `rotate` (one time per matching date, cycling through `times` in ascending order; the n-th matching date since `starts_on` takes time n mod count, so the place in the cycle survives restarts and the look-back; one date gives one occurrence per account). Anything else: `time_mode must be "each" or "rotate".`
- **The hour rule must be satisfiable.** `create`, `update` and `preview` refuse, creating or changing nothing, a campaign whose times all fall in one hour (fewer than two distinct hours in `times`; a single time is one hour), in either mode, because every occurrence after the first would break the rule "never the same hour twice in a row on one account". Reason: `With one posting hour, every occurrence after the first breaks the rule "never post at the same hour twice in a row on the same account". Add a second time at another hour, or use time_mode "rotate" with two or more hours.`
- Cadence, exactly one: `every_days` (1-30; the start date is day 0, then every N days) or `weekdays` (non-empty subset of `mon tue wed thu fri sat sun`).
- `starts_on` (`YYYY-MM-DD`, default today in `time_zone`), `ends_on` (optional, not before `starts_on`), `horizon_days` (1-30, default 14).
- `auto_publish`: same shape and consent meaning as in `variant.schedule` (see Automatic publishing); it is stored with the campaign and attached to every slot the campaign makes. Absent or `null` = manual.
- `auto_generate` (default `false`), `auto_approve` (default `false`; only allowed together with `auto_generate`: `auto_approve needs auto_generate.`).
- In `campaign.update`, `template_id`, `time_zone` and `starts_on` cannot change (unknown field). Giving `every_days` switches to that cadence and `weekdays` to the other; giving both is an error. `ends_on: null` and `auto_publish: null` clear them. The result is checked as a whole, so a refused update changes nothing.

**A campaign** (in `list`, `get`): `id, name, template_id, accounts, times, time_mode, every_days, weekdays, time_zone, starts_on, ends_on, horizon_days, auto_publish, auto_generate, auto_approve, state (active | paused), created_at, needed, available, generation: {job, last_started_at, note}`. `weekdays` is `null` when `every_days` is set.

**Occurrences.** Each date matching the cadence x each time (in `rotate`, the one time of that date) x each account, from `starts_on` (at most 7 days back) to `ends_on` or `now + horizon_days`, is one occurrence. The maintenance loop extends every active campaign at most once a minute: each occurrence not yet handled is **handled once** (scheduled, or skipped with a reason) through the same code as `variant.schedule` (video composed, owner rules checked, variant linked, auto-publish consent attached). A handled occurrence is never retried and never duplicated, also across restarts: its row is unique by campaign, local date, local time and account. Skip reasons: the rule's own message (`rule never_same_hour_twice_in_row: ...`), `no variant available`, `account no longer linked`, `time already past`, the reason a local time cannot be resolved (a daylight-saving gap or repeated hour: `... does not exist exactly once in ...`), `interrupted before it finished` (the daemon died mid-way and no slot had been made), or the error of the compose step (e.g. a missing media file). Times are resolved in the campaign's zone, so a daylight-saving change moves the UTC instant and not the wall clock. `get.occurrences` are ordered by local date and time; a skipped daylight-saving-gap time reports its nominal instant (the wall clock read as UTC) as `at`. A panic in the extension step is logged and does not stop the maintenance loop.

`get.occurrences` (oldest first, the last `limit`): `id, local_date, local_time, account_id, account, at, local_hour, outcome (scheduled | skipped | pending), reason, slot_id, variant_id, variant_title, handled_at`. `pending` is an occurrence being worked on at that moment.

**Variant choice.** A slot always gets a different variant (single use): the oldest approved variant of the campaign's template that no slot uses. On one local date, two accounts of a campaign never get variants with the same title (compared ignoring case and surrounding spaces); the second account takes the next one.

**Running out.** `needed` = occurrences inside the horizon, still to come, that lack a variant (not handled yet, or skipped as `no variant available`); `available` = approved variants of the template no slot uses. With `auto_generate`, when `available < needed`, the daemon starts one `variants.generate` job for the template (count = `min(needed - available, 10)`; the Variant writer role, usage recorded as usual), at most one running job per campaign and at most one per 24 h per campaign. The drafts it writes wait for the owner, unless `auto_approve`, in which case the daemon approves them when the job finishes (exactly the drafts that job wrote: every variant records the AI job that generated it in `variants.job_id`; drafts from a manual `variants.generate` or written by hand are never approved by a campaign). While a campaign has `auto_generate`, an occurrence with no variant is **not** given up: it stays unhandled and takes a variant once one exists, until its time passes (then `time already past`). Without `auto_generate` it is skipped at once as `no variant available`. Without a Variant writer (or with an unanalysed template) nothing starts and the reason is kept in `generation.note` (for example `No model is assigned to Variant writer. Choose one in Models.`); it is checked again each minute without writing anything, and the job starts once the cause is fixed. A failed job leaves `The last generation failed: ...` in the note.

**Pause, update, remove.** A paused campaign is not extended; on resume it carries on from now: occurrences whose time passed while it was paused (within the 7-day look-back) are recorded as skipped `time already past`, not made up. `update` applies to occurrences not handled yet; slots already made stay as they are, so after changing the times the old slots remain next to the new ones. `remove` deletes the campaign and its occurrence rows. With `cancel_future: true` it first cancels the campaign's slots that are still `planned` (not yet rendering) and frees their variants; otherwise every slot stays. `cancelled` is how many were cancelled.

**Preview.** `occurrences` lists, in order, what the next extension would do for the occurrences not handled yet (a past one is not listed): `local_date, local_time, account_id, account, at, local_hour, variant_id, variant_title, verdict (ok | skipped), reason`. Variants and slots are simulated in order, against the real calendar (the posting rule looks at every workspace), so a clash shows as `skipped` with the rule's reason; the variant it would have used stays free for the next row. At most 100 rows; `total` counts all.

**Planner.** The Planner prompt lists the workspace's active campaigns (name, cadence, times, zone, accounts) so its proposals do not clash with them. The chat agent (`chat.agent`) can create, pause and resume campaigns and create an experiment (preview first, then create) or read its status, through the tools `create_campaign`, `pause_campaign`, `resume_campaign`, `create_experiment` and `experiment_status`; each runs the same checks as the `campaign.*` / `experiment.*` commands.

**Posting rule.** The existing rule (never the same hour twice in a row on one account) also applies to campaign slots, and still skips an occurrence that clashes with another slot. Campaigns that could only ever clash with themselves are refused at creation (see `time_mode`). A daily `rotate` campaign at 18:00 and 21:00 alternates the hours and is never skipped by its own rule.

**Storage.** Tables `campaigns` (with `time_mode`) and `campaign_occurrences` (outcome `scheduled` / `skipped`, plus `claimed` while an occurrence is being worked on). An older `pusher.db` gains them, the `time_mode` column (older campaigns read as `each`) and `variants.job_id` when opened; opening again changes nothing.

## Experiments

A controlled comparison: 2-4 **arms**, each a group of approved variants (one post per variant), posted under balanced conditions, measured with the stored metrics (24 h snapshot, the same rule as the learning block), with an honest verdict. All `experiment.*` commands are scoped by `workspace` (default workspace when omitted). An experiment of another workspace answers `There is no such experiment.`, like an unknown one. Replies are `ok <json>` or `error: <reason>`; unknown fields are errors; a refused request changes nothing.

| Command | Fields | Reply |
|---------|--------|-------|
| `experiment.preview` | the fields of `experiment.create` | `{posts, total, ok, arms}`; stores nothing |
| `experiment.create` | `name`, `arms`, `accounts`, `times`, `time_zone`, optional `starts_on`, `metric`, `auto_publish` | `{"id", "posts"}` |
| `experiment.list` | none | `{"experiments":[summary]}` (id, name, metric, status, arms, posts, measured, verdict `{leader, lift, confidence}`) |
| `experiment.get` | `id` | the experiment with `status`, per-arm results and `verdict` |
| `experiment.cancel` | `id` | `{"cancelled": n, "disarmed": m}`, as for `campaign.remove` with `cancel_future` |
| `experiment.promote` | `id`, `count` (1-10) | `{"job"}` |

**Fields.** `name`: 1-120 chars on one line. `arms`: 2-4 objects `{label, variant_ids}`; labels 1-60 chars, distinct (case-insensitive); 1-6 variant ids each, all of the workspace, `approved` and unscheduled, none in two arms. `accounts`: 1-6 distinct accounts linked to the workspace. `times`: 2-6 distinct local `HH:MM` in different hours (one hour would break "never the same hour twice in a row"). `time_zone`: IANA name. `starts_on`: local date `YYYY-MM-DD`, not in the past, default tomorrow. `metric`: `views` (default) or `engagement` = (likes+comments+shares)/views. `auto_publish`: same shape and consent as `variant.schedule`. Errors are explicit, for example `arms must list 2-4 arms.`, `arm labels must not repeat.`, `Variant 7 is listed twice; a variant can be in only one arm, once.`, `Variant "X" is draft; only an approved variant that is not scheduled can be in an experiment.`, `@x is not linked to this workspace.`, `metric must be "views" or "engagement".`.

**Plan.** Deterministic: posts fill consecutive dates, each date offering every account every time; arms are assigned to cells so each arm gets, as evenly as the numbers allow (within one post), the same accounts and the same hours. Never two posts on one account at the same date and time; the posting rule is checked against the calendar and the plan itself. `experiment.preview` rows: `arm`, `label`, `variant_id`, `variant_title`, `account_id`, `account`, `local_date`, `local_time`, `at`, `local_hour`, `verdict` (`ok`/`refused`), `reason`; `arms` shows posts per account and per time for each arm.

**Create** schedules every post through the same code as `variant.schedule` (atomic reservation, compose, rules). If any post fails, all slots made are cancelled, the variants return to `approved`, no experiment is stored, and the error is `<account> on <date> <time>: <reason>`.

**Results** (`experiment.get`). Per arm: `posts` (not cancelled), `measured` (posts with a 24 h snapshot), `mean_views`, `mean_engagement`, and `results` (each post: slot, variant, account, date/time, `state`, `visibility`, `measured`, `views`, `likes`, `comments`, `shares`, `engagement`). `status`: `running` until every non-cancelled post has a 24 h snapshot or is private, untracked, failed or missed; then `finished`. A cancelled experiment reports `cancelled` and is left out of the learning block.

**Verdict** on the chosen metric: `{metric, leader, lift, confidence, reason}`. `leader` (arm label) and `lift` (leader mean / runner-up mean − 1) only when every arm has at least 2 measured posts (and the top two are not tied and the runner-up mean is above 0). `confidence`: `inconclusive` (lift < 20% or no leader), `likely` (lift ≥ 20%, every arm ≥ 2), `clear` (lift ≥ 50%, every arm ≥ 3). No p-values; `reason` says why there is no leader.

**Cancel** cancels the planned, not yet rendered slots and returns their variants to `approved`; rendering or published posts and their numbers stay. Repeating it cancels 0.

**Promote** needs a `finished` experiment with a leader (`The experiment was cancelled; there is nothing to promote.`, `The experiment is still running: ...`, `There is no leader to promote: ...`). It starts a `variants.generate` job on the template of the leader's first variant, giving the Variant writer a bounded block (at most 6 briefs, 300 characters per line, 1500 in all) "write new variants in the spirit of these winners". The job id is returned and kept in `promote_jobs`; usage is recorded as usual.

**Learning block.** "What worked so far" adds up to 3 finished experiments with `likely`/`clear` verdicts: `- "name": arm "A" led by +100% in views (clear)`.

**Storage.** Tables `experiments` and `experiment_posts`, created in place when an older `pusher.db` is opened; opening again changes nothing.

## Stills and photo templates

Any HTML page can be rendered as a still image, and a **photo template** (a page with photo slots, filled from library photos) renders its variants as photos in the media library. Replies are `ok <json>` or `error: <reason>`; unknown fields are errors; a refused request creates and renders nothing. All commands take an optional `workspace` (default workspace when omitted); a template or variant of another workspace answers `There is no such template.` / `There is no such variant.`. Every path is **library-relative** (the workspace's `media/`): no leading `/`, no `..`, no dot folders, never through a symlink.

| Command | Fields | Reply |
|---------|--------|-------|
| `still.render` | exactly one of `html` / `template_id` / `variant_id`; `folder` (output folder, `""` = library root, created if missing); optional `size` (`"1080x1920"`) **or** `width` + `height`, `format` (`jpeg` default, `png`, `webp`), `name`, `text`, `photos` | `{path, width, height, format}` |
| `still.render_variants` | `template_id`, `folder`, optional `variant_ids` (default: every variant not discarded), `size` / `width`+`height`, `format` | `{photos: [{variant_id, path, width, height, format}]}` |
| `photo_template.create` | `name`, one of `folder` (first `count` photos by name) / `photos` (exactly `count`, in order), `count` (1-36; defaults to the list length), optional `notes`, `html`, `gap`, `background`, `text_position` (`top` / `center` / `bottom` / `none`), `width`, `height` (the canvas the grid is laid out for, default 1080x1920) | `{id, photos, count}` |
| `photo_variant.add` | `template_id` and `text` (+ optional `title`), or `variants: [{title, text}]` (1-10) | `{ids}` |
| `photo_variants.generate` | `template_id`, `count` (1-10), optional `guidance` (what the text should be like, e.g. `"motivational fitness"`) | `{job}`; poll with `ai.job` |

**Size and type.** Default 1080x1920 JPEG. Any size from 64 to 4096 pixels per side (`The size must be between 64 and 4096 pixels per side.`); `png` and `webp` are the other types (`The file type must be jpeg, png or webp.`). The page is captured by the pinned HyperFrames CLI (`hyperframes snapshot <project> --at 0 --no-end --keep -o <dir>`, needs Chrome; at most 150 s, one render at a time) and ffmpeg scales it to cover the size, crops to it exactly and encodes it. A page written for another aspect ratio is cropped, so write it for the size you ask for: `{{width}}` and `{{height}}` carry it.

**Page placeholders.** `{{photo1}}`…`{{photoN}}` (the photo slots, `assets/photo-N.<ext>`), `{{text}}` (escaped), `{{width}}`, `{{height}}`, and a section `{{#text}}…{{/text}}` that is dropped when there is no text. Without `html`, `photo_template.create` lays the photos out in the grid whose cells are closest to square (6 photos on 1080x1920: 2 columns x 3 rows) with a dark text band. A custom `html` must contain every `{{photoN}}` (`The HTML has no {{photo2}} slot.`).

**Photos.** png, jpeg or webp files of the library. A folder gives its first `count` photos by name (`“fit” has 4 photos; the template needs 6.`); the paths are stored with the template and checked again at every render. A variant may carry its own `photos` list in its brief; `still.render` `photos` overrides both.

**Output.** The file is named from `name`, else the variant's title, else the template's name (lowercase words joined by dashes), with the library suffix rule when taken (`day-one.jpg`, `day-one-2.jpg`); an existing file is never overwritten. `still.render_variants` checks everything before the first render; if one fails midway, earlier photos stay and the error says how many were saved.

**Storage.** `templates.kind` (`video` default, or `photo`) and `templates.layout` (JSON `{html, count, folder, width, height}`; `null` for video templates) are added to an older `pusher.db` when it is opened (idempotent; existing rows read as `video`). A photo template keeps its library-relative photos in `templates.media`. A photo variant's `brief` is `{kind: "photo", title, text}` (and optional `photos`). `template.get` / `template.list` rows carry `kind` and `photo` (`{count, folder, width, height}` or `null`). Photo variants appear in `variants.list` like any variant (`approved` / `discarded` through `variant.set_status`).

**Writing the texts.** `photo_variants.generate` uses the Variant writer role like `variants.generate` (no analysis needed; usage recorded; job kind `generate_photo_variants`); blank texts are dropped. `template.analyze`, `variants.generate` and `variant.schedule` refuse a photo template or its variants with a pointer to the photo commands: photo variants are images, published as photos, not scheduled as videos.

## Media library, photos and TikTok carousels

All take an optional `workspace` (default workspace when omitted) and use that workspace's `media/` folder. Paths are library-relative (no leading `/`, no `..`); unknown fields are errors.

| Command | Fields | Reply |
|---------|--------|-------|
| `library.list` | none | `{folders: [{path, name}], media: [{path, name, kind, size}]}` |
| `library.create_folder` | `name`, optional `parent` | `{path}` |
| `library.rename` | `path`, `name` | `{path, renamed}` |
| `library.move` | `path`, `to` (`""` = library root) | `{path}` |
| `library.delete` | `path` (file or folder) | `{trashed: {id, original, deleted_at, kind}}`: the whole item, a folder with everything inside, goes to the recoverable trash |
| `library.trash_list` | none | `{items: [{id, original, deleted_at, kind}]}` |
| `library.restore` | `id` | `{path}` |
| `library.empty_trash` | none | `{removed}`; deletes for good |
| `photos.create` | `description`, optional `count` (1-10, default 1), `folder` (default root, created), `size` (`1024x1536` default, any `WxH` with each side 64-4096, e.g. `1080x1920`), `format` (`png` default, `jpeg`, `webp`); `quality` is still accepted (a string) and ignored | `{photos: [library paths], paths: [files], folder, model, size, format, requested}`, plus `note` (`Codex made N of the M photos asked for.`) when Codex made fewer than `count`. Runs the owner's **Codex CLI** (`codex exec`, ChatGPT plan, no API key) with the model assigned to the **photos-creator** role: the prompt asks for `count` separate images and a JSON reply `{"paths": [...]}`. Codex saves its images under `$CODEX_HOME/generated_images` (default `~/.codex`); Pusher takes the listed paths that exist there, are images and are newer than the run's start (else the new image files there), converts each with ffmpeg (cover-crop) to `size` and `format`, and saves them in the folder with the suffix rule. Files in Codex's home are never changed or deleted. Refused with `No model is assigned to Photos creator. Choose a Codex model in Models.` (an old `openai` assignment counts as unassigned) before anything runs; errors say when Codex is missing, timed out (120 s per image + 120 s), failed, or made no new images (nothing is saved) |
| `publish.photos` | `account_id` (linked to the workspace), `photos` (library JPEG/WebP paths, 1-35, in order), `privacy_level` (a string), optional `title`, `description` (strings), `cover_index` (a non-negative integer), `disable_comment`, `auto_add_music`, `brand_content_toggle`, `brand_organic_toggle`, `ai_label` (default true) (true/false). A field of the wrong type is an error naming it (`disable_comment must be true or false`, `title must be a string`) and nothing is sent; the same typing applies to `slot.publish`, `variants.generate` `count`, `template.create` `media`, `photo_variant.add` titles and the sizes of `photo_template.create` | `{job}`. Everything that can be refused is refused at once (account not TikTok / not linked / no `video.publish`, a photo that is not JPEG/WebP or breaks a limit, **no verified photo address**: the `photo_domain` message of the readiness), then the post runs on a thread |
| `publish.photos_status` | `job` | `{job, state: running / done / failed, error, publish_id, post_ids}` (the job is also an `ai.job` of kind `publish_photos`) |
| `fish.set_key` | `key` (one line, ASCII, no spaces, at most 400 characters) | `{has_key: true}`. Saves the Fish Audio API key in `<data dir>/fish/key` (file `0600`, folder `0700`); the key is never returned, logged or put in an error. Global (refuses `workspace`) and meant for the app only: it is not an agent command |
| `fish.clear_key` | none | `{has_key: false}`; clearing when none is saved is fine |
| `fish.set_model` | `model` (lowercase letters, digits, `-` and `.`, at most 40; the app offers `s3-pro`, `s3-pro-free`, `s2.1-pro`, `drama-3`) | `{model}`. The default Fish model for `voice.create` (stored in `<data dir>/fish/model`; `s3-pro` until chosen) |
| `fish.status` | none | `{has_key, model, models: [offered names]}`. `models.get` also carries `fish: {has_key, model}` |
| `music.create` | `duration` (1–60 seconds), optional `mood` (orbit, lift, dusk), `bpm` (integer 50–180) | `{file, duration, source, mood, bpm, beat_seconds}`; procedural WAV in the selected workspace |
| `music.generate` | `provider` (musicgen or lyria), `prompt`, integer `duration` (1–30 s) | Requires the matching workspace music engine. Chat asks for confirmation; a direct call executes and may bill Lyria. Returns WAV `file`, `source`, `duration`. |
| `catalog.search` | `query`, optional boolean `online` | Up to ten cached HyperFrames matches, or search the public remote index by name when enabled. |
| `catalog.fetch` | `kind` (component or block), `name`, optional `offset` | Online only: inert HTML reference, source URL and `next_offset`. |
| `openverse.search` | `query` | Online only: Freesound MP3 previews with attribution (CC0 or CC BY). |
| `openverse.import` | `id` (audio UUID) | Online only: verified preview WAV, duration and credit. Chat asks before download. |
| `voice.search` | optional `query` (title, fuzzy), `language` (BCP-47, e.g. `es`), `mine` (true = only the owner's own voices, default false), `page` (from 1, default 1; 20 per page) | `{voices: [{id, title, description, languages, tags, author}], page, has_more, total}` (Fish `GET /model`; `description` is `""` when the voice has none, like `voice.get`) |
| `voice.get` | `id` (32 hex characters) | `{id, title, languages, tags, author, description}`; an unknown id says `Fish Audio has no voice with that id.` |
| `voice.create` | `text` (1-20000 characters), `voice` (a title or a 32-hex id), optional `model` (default: `fish.set_model`'s choice, else `s3-pro`), `format` (`mp3` default, `wav`, `opus`), `speed` (0.5-2.0), `language` (BCP-47, e.g. `es`, `es-MX`), `folder` (library folder, default root, created), `name` (file name words; default the first words of `text`) | `{audio, words_file, duration, voice: {id, title}, model}`. A title is matched exactly, ignoring case, among the owner's own voices and then the public ones; no match is an error naming up to 5 close titles (an id passes as it is, with an empty `title`). Calls Fish `POST /v1/tts/stream/with-timestamp` (SSE) and saves `<folder>/<slug>.<ext>` with the library suffix rule (`-2`, `-3`…) plus the sidecar `<same stem>.words.json` = `{duration, words: [{text, start, end}]}` (seconds, global times: each chunk's segment times plus its `chunk_audio_offset_sec`). Audio chunks are joined in `chunk_seq` order, the latest event of a `chunk_seq` winning: mp3 and opus chunks are appended as they are, wav chunks are merged under one header. Errors: `401` the key was rejected, `402` no API credit, `400 Reference not found` the voice was not found, `429` busy, `503` high load, no word timings is an error and nothing is saved. Scoped to a workspace (its library) |
| `variant.get` | `id` | One variant, like a `variants.list` row (`id, template_id, title, brief, status, slot_id, slot, publish, metrics, audio`) |
| `variant.set_audio` | `variant`, and any of `voice` (`{file, words_file?}` or `null`), `music` (`{file, volume?}` (0-3.98, default 0.35) or `null`), `sfx` (`[{file, at, volume?}]`, at most 20, `[]` clears; `at` is a second of the video, 0 up to under 60; `volume` 0-3.98, default 1), `captions` (`true`/`false`) | `{variant, audio}`: the settings after the change, or `audio: null` when nothing is left. A partial update: only the named fields change, and each of `voice`, `music` and `sfx` is replaced whole. Files are library paths of sound files (mp3, wav, m4a, aac, ogg, opus, flac); a path outside the library, a link, a missing file or a non-sound file is refused (`“x” must be a name inside the media library…`, `…was not found in the media library.`, `…is not a sound file…`). The voice's `words_file` defaults to `<same stem>.words.json` and must parse (`Word timings…`); a voice without timings is refused (`The voiceover … has no word timings`). Captions need a voice (`Captions need a voiceover with word timings.`); a voice over 59.4 s is refused (`too long for a 60 s post`). Refused for another workspace's variant (`There is no such variant.`), a photo variant, and a variant that is already scheduled (`unschedule it (variant.unschedule) to change its audio`); nothing changes when it is refused |
| `variant.voiceover` | `variant`, `voice` (a Fish voice title or 32-hex id), optional `text`, `model`, `speed` (0.5-2.0), `language` | `{variant, audio, voice: {id, title}, model, duration, spoken}`. Speaks `text` (default: the variant's script, see below) with Fish Audio (`voice.create`, mp3) into the library folder `voiceovers/` (file name from the first words, `-2`, `-3`… when taken) and attaches the voice and its `words_file` to the variant, keeping its music, effects and captions. The checks of `voice.create` and the variant run before anything is sent to Fish (a refused request spends nothing). If the voice cannot be attached (too long for a post) the files stay in the library and the error says so (`… The voice was saved as voiceovers/x.mp3 in the library but not attached.`). Takes minutes; the agent runs it on a thread |

**Model assignments.** Agent (`planner`), Template analyst and Variant writer accept `claude`, `opencode` or `codex`. Photos creator requires `codex`. All four roles use local CLIs; no OpenAI API key is needed. Legacy `photos-creator|openai|…` rows read as unassigned.

- `models.get` returns roles, provider installation status, assignments and Fish Audio status (`has_key` and `model`, never the key). When configured, the key input stays hidden until **Change key**.
- `models.suggest` for Claude offers automatic aliases (`haiku`, `sonnet`, `opus`) and pinned IDs such as `claude-sonnet-5-5` and `claude-opus-5-6`. The picker shows readable versions; `models.set` stores the exact ID passed to the CLI. Availability depends on the signed-in account.
- `models.suggest` for Codex reads `models[].slug` from `$CODEX_HOME/models_cache.json` (empty if missing or unreadable). `models.test` checks a provider and model without changing the assignment.


**Variant audio.** `variants.audio` (JSON, `NULL` = no audio settings) is added to an older `pusher.db` when it is opened (idempotent; existing rows read as `audio: null` and render exactly as before). The shape is `{voice: {file, words_file} | null, music: {file, volume} | null, sfx: [{file, at, volume}], captions: bool}` with library-relative paths. `variant.schedule` (and plan, campaign and experiment scheduling, which share it) reads the settings, builds the audio plan (`docs/audio.md`) and composes the video with it; a missing or unusable audio file stops the scheduling with its name and gives the variant back. A variant without settings builds the same page as before. What a variant says out loud by default (`variant.voiceover` without `text`) is its `brief`: the hook, then each beat, each trimmed and ended with a full stop when it has no `. ! ? … : ;`, joined by spaces (`Para de scrollear. Paso uno. Paso dos.`); a variant with neither needs `text`. The words on screen (hook and beats) are unchanged.

**Voice.** [Workspace narration](creative-engine.md) routes search, get, creation and variants. For Kokoro, pass a local speaker ID or `default` for synthesis; omit the Fish model. No remote fallback. The following Fish-specific fields apply only in Fish mode. The default provider is the Fish Audio HTTP API with the owner's own key (pay-as-you-go; app plan credits do not pay for the API). Unlike the CLI models it has a key, kept owner-only and sent to `curl` on stdin; `models.get`/`fish.status` report only `has_key`. A test server on this machine can stand in for Fish through `PUSHER_FISH_TEST_BASE` (`http://127.0.0.1:<port>` or `http://localhost:<port>` only; anything else is ignored).

**Deleting a folder: GUI and chat differ on purpose.** In the app's Media library, deleting a folder keeps what is inside: its contents move up to the parent folder and only the empty folder goes. From the chat (`library.delete`), the whole tree (the folder and everything inside it) goes to the library's recoverable trash as one item, and `library.restore` puts it back where it was. `library.empty_trash` is the only command that deletes for good.

**Private files.** Credentials and keys are written owner-only (file `0600`); their folder is created `0700`, and a folder that already existed wider is tightened to `0700` the next time something is saved in it.

## Confirmations (`agent.confirm`, `agent.cancel`)

Irreversible actions are never run by the chat agent on its own word. When the agent calls one of these commands through `pusher`, the daemon validates the arguments as far as it can without running them (ownership, accounts, types, what the account is ready for), keeps a **pending action** (workspace, command, arguments, a human summary, an unguessable 128-bit id, an expiry of 30 minutes) and answers the model `waiting for the owner's confirmation`; the model never sees the id. The step in the chat card carries `data.pending = {id, summary, state, expires_at}` (`state`: `waiting`, `confirmed`, `cancelled`, `expired`), and the card shows the summary with a **Confirmar** / **Cancelar** pair. The agent's final reply lists what is waiting.

| Command | Fields | Reply |
|---------|--------|-------|
| `agent.confirm` | `id`, optional `workspace` | `{state: "confirmed", result}`: runs the stored command once and returns its result (or its error) |
| `agent.cancel` | `id`, optional `workspace` | `{state: "cancelled"}`: drops it, nothing runs |

Both exist only on the client socket: `agent.confirm` and `agent.cancel` are on the agent's deny list, so no model can approve its own action. An id that is unknown, belongs to another workspace, has expired (`That confirmation expired.`) or was already decided (`That action was already confirmed.` / `cancelled.`) is refused, so an action runs at most once. A daemon restart forgets pending actions (they read as unknown/expired).

Actions that wait: `publish.photos`, `slot.publish`, `slot.set_auto_publish`, any command given a non-empty `auto_publish`, `variant.unschedule`, `slot.cancel`, `slot.mark_published`, `campaign.remove`, `experiment.cancel`, `library.empty_trash`, `storage.cleanup` with `dry_run: false`, `automation.set` with `paused: false`, `account.remove`, `account.update`, `account.set_oauth`, `account.clear_oauth`, `account.link_start`, `account.link_finish`, `account.unlink`, `workspace.link_account`, `workspace.unlink_account`, `models.set`, `models.test`. Everything else (photos, templates, folders, delete to trash, restore) runs without intervention. The dedicated tools `schedule`, `create_campaign` and `create_experiment` refuse `auto_publish` and point to `pusher` (`variant.schedule`, `campaign.create`, `experiment.create`), where it waits for the owner.

## The chat agent's tools

`agent.stop {job, workspace?}` stops the active chat turn in that workspace. The composer shows **Stop** (Esc) until the daemon acknowledges the end of the turn. The command stops further actions, active local model and rendering processes, and outstanding confirmations from that turn. It does not undo completed effects or guarantee a refund for a request already sent to a provider. `agent.cancel` still dismisses a single confirmation.

`chat.agent` runs the Planner model in a loop (6 rounds, 8 actions per round). Its dedicated tools are `create_video`, `create_template`, `analyze_template`, `generate_variants`, `set_variant_status`, `schedule`, `unschedule`, `add_account`, `create_campaign`, `pause_campaign`, `resume_campaign`, `create_experiment` and `experiment_status`, plus the generic tool **`pusher {command, args}`**, which runs any daemon command the app can run through the same in-process path as the socket (`flow::command`; the slot commands through `control::handle`), so everything above is reachable from the chat, in the size, aspect and file type the owner asks for.

**Video source.** `chat.agent` accepts optional `visual_mode`: `auto` (default), `footage`, `motion` or `hybrid`. It applies to this turn, not the entire workspace.

**Chat usage.** Expand activity to see the measured steps, including failed attempts. The optional `meter` on each `agent.get` step carries model calls (provider, model, input, output, cache read/write, duration and reported USD), tool elapsed milliseconds and links to the planning step and repaired video. The request counts each model receipt once. A planning call covering several tools is shared, not charged once per tool. Fish narration shows generated characters or reuse, not an inferred price. CLI amounts are estimates, not invoices; missing prices are unavailable or partial. Saved chat cards retain these details.

**Lower-cost turns.** Models → Agent → Smart routing can save a second selection for simple list/status requests in the current workspace. This is off by default; `chat.agent` accepts an optional `quick_model: {provider, model}`. The short route supports only lookups. Invalid responses, attempted writes or model errors fall back to the assigned Agent. Attachments, mentions and creative requests stay with the Agent.

The planner sees a compact catalog. `tool_help {commands: [name, ...]}` expands up to six allowed signatures without running them. Identical successful lookups can be reused within a turn until a possible write. A single final `create_video` action can include `finish_reply` next to `args`: only a ready file with matching measured duration, dimensions, audio and nonzero size skips the summary call. A queue entry is not proof of completion.

**`create_video` is the general composition primitive** (the chat's own video, no template or variant involved): `{title, duration (0.5-60), html, css?, script?, assets?: [library paths], audio?: {voice?, music?, sfx?, captions?}}`. `assets` are library files (images, clips, sounds; same path checks as `variant.set_audio`: inside the library, no links, no dot folders) copied into the project as `assets/<safe-name>`; the result lists `{library, name}` and the page may read only those, `data:` and https (a `file:`, absolute or `..` reference, or an `assets/<name>` that was not copied, is refused). `audio.voice` is `{text, voice, speed?, language?, model?}` (made with Fish into `voiceovers/` of the library; refused before any call if another path is wrong; a Fish failure comes back as the tool's error and nothing is rendered) or `{file, words_file?}`; `music {file, volume?}`, `sfx [{file, at, volume?}]` and `captions` are the variant's. The length is `max(duration, voice + 0.6 s)`, at most 60 s, and `data-duration`/the timeline use it; the page carries `data-pusher-audio-plan` so the render must have an audio stream. The tool waits for its render (up to 300 s; `Ctx.render_wait`) and answers with measured facts (`measured: {duration, width, height, has_audio, size_bytes}` by ffprobe, plus `voice {title, id, file, duration}`, `requested_duration`, `assets`); a failed render is the tool's error; after the wait it says "still rendering" and the card shows the end state. The prompt tells the agent: one request for a video = one mp4 with its sound, no templates/variants/approval/scheduling/posting unless asked, script sized to the length (about 2.3 words per second in Spanish), `voice.search` for a described voice, captions only when asked, music/sfx only from the library, and check the measured result against the request.

* **One table.** `crates/pusherd/src/agent_commands.rs` (`COMMANDS`) lists every allowed command with its arguments and result; the agent's prompt is generated from it, and a test fails when a daemon command is neither allowed there nor in `DENIED`.
* **Workspace forced.** The chat's workspace replaces any `workspace` the model writes; commands without a workspace drop it; `workspace.get` / `workspace.rename` mean this workspace.
* **Voices and audio.** `voice.search`, `voice.get`, `voice.create`, `fish.status`, `variant.get`, `variant.set_audio` and `variant.voiceover` run without a click: they may spend the owner's Fish Audio credit but publish nothing. `fish.set_key`, `fish.clear_key` and `fish.set_model` are denied (the key and the default model are the owner's, set in Models). The prompt says the voice is chosen per request by name or id (search first when unsure), captions only when the owner asks, and music and effects come from library sound files.
* **Deny list.** `fish.set_key`, `fish.clear_key`, `fish.set_model`, `chat.agent`, `chat.plan`, `plan.get`, `plan.accept`, `agent.get`, `agent.confirm`, `agent.cancel`, `workspace.create`, `workspace.remove`, `slot.add`, `slot.discard`, `slot.run_now`, `rules.check`, and daemon control (`ping`, `enqueue`, `status`, `shutdown`). A refusal tells the model why.
* **Confirmations.** Deleting always goes to the trash (`library.delete`). The commands listed under *Confirmations* only prepare an action; the owner's click on the card (`agent.confirm`) runs it. There is no keyword reading of the owner's message. Posting keeps the TikTok consent rules: `privacy_level` is required.
* **Accounts.** Account commands (`account.*`, `workspace.unlink_account`) only take accounts linked to the chat's workspace: another account answers `<handle> is not linked to this workspace.`. `account.list` lists this workspace's accounts. `workspace.link_account` (adding another account to this workspace) is a confirmed action.
* **Files.** `template.create` `media` and `create_template` `media` take files of the workspace library, files the owner attached to the message, or this run's own renders; any other path (or a link out of the library) is refused with `<path> is not in the media library and not attached to this message by the owner.`. A page given to `still.render` `html` or `photo_template.create` `html` cannot name `file:` URLs, absolute paths outside the library or `..`; library photos come in through the `{{photo1}}` placeholders.
* **Long commands** (`photos.create`, `still.render`, `still.render_variants`) run on a thread; the step stays `running` with `detail` `Working… N s` and the loop waits at most 15 minutes, then reports the step as still going. `publish.photos` returns at once; the agent follows `publish.photos_status`.
* **Steps.** A `pusher` step has `data: {command, paths: [absolute media files the result names], result}`; the chat card shows the command and the files as clickable media.

### Source-based edits

- `footage.analyze {file, from?, length?}` samples up to 90 seconds of a workspace video, starting at `from` seconds. Returns up to five suggested in-points for windows of `length` (0.25–30 s). Scores are visual, not identity recognition.
- Chat tool `create_video` accepts `footage: [{file, in?}]` (1–16 ordered library clips), `duration`, `title`, optional `grade` (natural, dark, mono) and the regular `audio` plan. Each cut uses its source offset in seconds, or selects one automatically. Source sound is muted. Music onsets within 240 ms of an evenly spaced boundary can move the cut. `cuts` reports the resulting start, in-point, duration and beat match. Footage mode builds the picture without markup; Hybrid requires an overlay. Motion does not accept a footage plan.

### Optional YouTube footage

- Workspace `creative.json`: `youtube` is `disabled` by default. Only `anonymous` enables public searches and approved downloads.
- `youtube.search {query}`: up to six public metadata entries (id, url, title, channel, duration). Names and titles are untrusted data. No cookies or publishing credentials.
- `youtube.import {id, start?, duration}`: a chat action only. Use an 11-character video ID, integer start (0–14400 s) and duration (1–60 s). Raw daemon calls cannot download. Only `agent.confirm` with the matching pending ID in the same workspace can consume the approval. It rechecks settings, saves a muted MP4 and its source record, and returns file, duration and source. The caller can continue the original edit in the next turn.

## Storage

`storage.cleanup {older_than_days, dry_run}` (global, refuses `workspace`) returns `{files, bytes}` and, with `dry_run: false`, deletes those files for good. Both fields are required and `older_than_days` is at least 7. It takes only the rendered output of `published` slots whose publish completed more than that many days ago (a post the owner marked published by hand has no completion and is kept), and only a plain file inside a workspace's `renders/`, reached without any link. A file is kept when any other slot (including a newer published one), a template, a variant or a queued render names it. Projects, the media library and outputs saved elsewhere are never touched, and nothing runs by itself. The chat agent may run the dry run; with `dry_run: false` it only prepares a confirmation card.

`storage.summary` (global, refuses `workspace`) returns bytes on disk: `{renders, projects, library, trash, backups, total, unreadable}`. It covers every workspace's `renders/`, `projects/` (plus `<data dir>/agent-videos`), `media/` without its `.trash` (`library`), `media/.trash` (`trash`) and `<data dir>/backups`. Sizes are file lengths. Links are never followed (a workspace whose `media` is a link counts no library or trash), each file counts once, and `unreadable` counts entries that could not be read. The database, chat history and slot outputs saved outside these folders are not included. The store is not locked while the disk is walked.
