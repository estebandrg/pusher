# Work in the Pusher studio

## Switch campaigns

Pusher starts the local daemon automatically if it is not already running. Startup failures appear in notifications. Click the workspace name by the Pusher mark at the top left. Enter a name and press **Create**, then select the new row. Pusher remembers the selected workspace. Finish unsent drafts before switching.

**Default** keeps existing chats and files. Each new workspace has its own chat history, media, variants, calendar and [marketing memory](engram-integration.md). In **Accounts**, choose **Add to workspace** to reuse a TikTok account. **Remove from workspace** only detaches it; disconnecting TikTok affects every linked workspace. Model assignments and appearance are shared.

## Chat

Use the plus beside **Chats** to start a new chat. The vector Pusher signature stays on the empty stage while you draft and disappears when you send the first prompt. Use the paperclip to choose local media. Paste with **Ctrl+V** or **Cmd+V**, use **Shift+Enter** for another line, and press **Enter** to send. Long drafts wrap and scroll; **Escape** does not erase them. The mode control describes the local session; sending a note does not publish a video.

## Arrange the workspace

- Drag the divider beside **Chats** or the media library. Pusher reserves room for the composer instead of letting the panels squeeze it away.
- With the keyboard, **Tab** to a divider. **Left** and **Right** move it horizontally; **Home** restores that panel’s default width.
- At narrow widths, open chats or media as a single panel instead of dragging a divider. Changing the layout does not clear the draft or selected media.
- Dragged widths apply to the current app session. Restarting restores the width of each saved density preset.

## Customize the desktop

Open the **gear**. Changes apply immediately across workspaces on this computer. **Reset section** restores only the current section. **Escape** closes Settings.

- **Appearance** previews Rose, Iris, Lagoon and Amber lighting. Transparency affects the window and both sidebars, not their text. Blur depends on compositor support. Background light and animations can be switched off separately.
- **Layout** sets the opening page, toolbar activity and default density. **Compact** fits more rows; **Standard** keeps regular spacing; **Expanded** gives content more room.
- **Chat** adjusts the conversation and composer independently. Turn off the opening animation to skip the intro. Turn off **Enter to send** to type multiple lines and send with **Ctrl+Enter** or **Cmd+Enter**.
- **Sidebars** controls the chat list, navigation rail, library, timestamps and recent videos. Search in **Chats** filters conversations by title. The list/gallery button in the library also updates its density.
- **Studio** overrides the density of Flow, Models, Calendar, Posts, Metrics, Accounts and Decisions. Choose **Default** in any area to follow Layout again.

The window can temporarily stack panes or switch the weekly calendar to an agenda without replacing your saved choices. Settings use the existing `appearance.conf` and a separate `desktop.json` in the app data directory.

## Plan a channel upload

Open the upload plan beneath the composer and add a channel, video title, local date (`YYYY-MM-DD`) and time (`HH:MM`). The graph places entries in chronological order on channel lanes. These are plans stored on this computer, not messages sent to a social platform.

**Studio Pulse**, next to the Pusher logo, shows two counts. Pink means uploads you manually confirmed **today**, using the computer’s local date. Amber means planned slots with no confirmation, including overdue ones. Open the counters to see the first waiting slot, its channel and its time. **Mark as uploaded** records a local confirmation; **Undo upload confirmation** puts that slot back in the queue. Neither action contacts a platform. A dash means the plan is unavailable, not that the count is zero.

If Pusher reports a pending save after a crash, close **all** Pusher instances first. In the app data directory (or `PUSHER_DATA_DIR` if set), move `.channel-schedule.json.pending` aside to a uniquely named backup. **Leave `channel-schedule.json` untouched**: it contains the last committed plan. Reopen Pusher and check the plan before re-entering the interrupted change. Never move the pending file while a writer is active.

## Reduce chat motion

Set `PUSHER_REDUCED_MOTION=1` when starting the app to show the chat mark in its final position and keep the caret and typing indicator still. System reduced motion takes priority over the animation switch.

The [chat stage artboard](../design/chat-stage/01-stage.html) shows an earlier pixel signature and bottom composer. The [Framecut study](../design/studio-identity/01-framecut.html) documents the earlier app-icon direction.

## Plan posts by chatting

Write what you want in the chat, for example “post both approved variants tomorrow on @cuenta.uno, one at 10:00 and one at 18:00”. The model assigned to **Planner** in Models answers with a **proposed schedule**: one line per post with the variant, the account and the local time. Pusher checks every line before you see it (the variant is approved, the account exists, the time is in the future and exists in your time zone, and your rules hold). If a rule rejects a line, the model gets one chance to correct the plan. Lines that still fail show the reason and cannot be selected. Nothing is scheduled until you press **Schedule selected**.

## Calendar and Posts

**Calendar** shows the week in your local time, per account. Slots that passed while Pusher was not running appear at the top as **missed**, with three choices: run now, reschedule, or discard. A missed slot is never rendered or posted by itself. **Posts** lists rendered and published videos with a frame from each one and its publishing status.

## Publishing on schedule

A variant can be published by hand (**Publish…** on its card, once rendered) or automatically at its time. Automatic publishing is off unless you turn it on for that slot, choosing who can see it and the caption at that moment; it then posts once at the scheduled time. A failed automatic attempt is not retried by itself.
