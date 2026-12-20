# Pusher — Product Definition

Status: draft v1 (definition only, no implementation yet)

## What it is

A personal, single-user marketing automation system that runs on the owner's PC.
It creates vertical videos and publishes them to multiple social accounts
(TikTok first) on schedules the owner describes in natural language.

- Single user. No accounts, no login, no network exposure.
- Launched manually by the owner; runs only while the PC is on.
- The GUI is just a window to talk to the process. Closing it does not stop the process.

## Components

1. **Core process (daemon)** — long-running local process. Owns the calendar,
   the AI agents, the render jobs and the publisher. Persists state on disk.
2. **GUI (Rust + GPUI)** — client of the daemon over a local channel
   (e.g. Unix socket). Not a public API.
3. **AI agents** — one chat/orchestrator model plus worker models. The owner
   chooses the model for each role.
4. **Renderer** — HyperFrames (HTML to vertical mp4). The daemon does not do
   video editing itself; it requests a render and receives a file.
5. **Publisher** — uploads finished videos to social accounts. Each account is
   a generic "destination" so new networks can be added later.

## Core concept: Slots and the calendar

The AI plans from what the owner says and manages the calendar. Everything it
decides becomes concrete **slots**:

`account + exact datetime + content + state`
(planned, creating, ready, published, failed, missed)

- Recurrence, rotation ("rotate this every 2 days") and variations are things
  the owner asks for in natural language; the AI turns them into slots.
- The calendar is planned ahead over a horizon and extended as time passes.
- Content creation is triggered before the slot time with enough margin to render.
- Constraints the owner states explicitly (e.g. "never post at the same hour
  twice in a row on the same account") are checked by the system before a plan
  is accepted. The AI is told why a plan was rejected and corrects it.
- Slots missed because the process was not running are shown on launch; the
  owner decides to run now, reschedule or discard. Nothing is published
  out of schedule automatically.

## Task examples

- "Create a video at 18:00 from this media and post it to accounts A, B, C."
- "Create variations of this media and post them to these accounts."
- "Post at these hours on these accounts, and the other hours on the others."
- "Rotate this every 2 days."
- "Never post at the same hour twice in a row on the same account."

Variations per account matter: identical content across accounts risks being
flagged as duplicate by the platform.

## GUI

Look: dark backgrounds, translucent pink accents, polished like gentle-shell-gpui
but with minimal customization.

Views:

- **Chat** — talk to the orchestrator model; assign tasks, adjust the calendar.
- **Calendar** — planned and past slots, per account; preview of proposed changes.
- **Posts** — videos created, their state and destination.
- **Accounts** — linked accounts, followers count and views reached.
  Metrics are refreshed periodically (not live).
- **Workspace** — media upload area and model/worker configuration.

## Known constraints and risks

- **TikTok audit:** the Content Posting API only allows public posting for
  audited apps; unaudited apps publish privately only. Start the audit early.
- Use official OAuth per account; no browser automation (ban risk).
- AI-generated content must be labeled per platform rules.
- Account metrics (followers, views) depend on what the platform API exposes
  and its scopes; to be verified per platform. On TikTok, account numbers come
  from `user.info.stats` and per-video numbers (views, likes, comments, shares)
  from the `video.list` scope, which an account must be linked with. TikTok only
  reports a post's id once the post is public and moderated, so posts made by an
  unaudited app (private only) have no per-video metrics. Not verified against
  TikTok itself.
- HyperFrames needs Node 22.19+, FFmpeg and headless Chrome; rendering speed
  on this machine has to be measured.

## Out of scope

Multi-user, cloud hosting, a public API, built-in video editing, live metrics.

## Open items

- Server language: Rust proposed (shared types with the GUI).
- First milestone: end-to-end render with HyperFrames vs TikTok publisher.
- Exact rule vocabulary for owner constraints.
