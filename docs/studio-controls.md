# Work in the Pusher studio

Start typing in a new chat. The pixel-art Pusher signature stays on the empty stage while you draft and disappears when you send the first prompt. Use the paperclip to choose local media. Paste with **Ctrl+V** or **Cmd+V**, use **Shift+Enter** for another line, and press **Enter** to send. Long drafts wrap and scroll; **Escape** does not erase them. The mode control describes the local session; sending a note does not publish a video.

## Arrange the workspace

- Drag the divider beside **Chats** or the media library. Pusher reserves room for the composer instead of letting the panels squeeze it away.
- With the keyboard, **Tab** to a divider. **Left** and **Right** move it horizontally; **Home** restores that panel’s default width.
- Use **Focus** to hide the side panels temporarily. At narrow widths, open chats or media as a single panel instead of dragging a divider. Changing the layout does not clear the draft or selected media.
- Panel widths apply to the current app session. Restarting restores the defaults.

## Find a chat and tune the surface

Search by session title in **Chats**, or paste a title into the search field. Clearing the query restores the full list without sending a message. Open the gear for **Appearance**: transparency affects the window surface rather than dimming text, and blur requests a native compositor effect. Blur is a switch, not an adjustable radius; whether it appears depends on the desktop compositor.

## Plan a channel upload

Open the upload plan beneath the composer and add a channel, video title, local date (`YYYY-MM-DD`) and time (`HH:MM`). The graph places entries in chronological order on channel lanes. These are plans stored on this computer, not messages sent to a social platform.

**Studio Pulse**, next to the Pusher logo, shows two counts. Pink means uploads you manually confirmed **today**, using the computer’s local date. Amber means planned slots with no confirmation, including overdue ones. Open the counters to see the first waiting slot, its channel and its time. **Mark as uploaded** records a local confirmation; **Undo upload confirmation** puts that slot back in the queue. Neither action contacts a platform. A dash means the plan is unavailable, not that the count is zero.

If Pusher reports a pending save after a crash, close **all** Pusher instances first. In the app data directory (or `PUSHER_DATA_DIR` if set), move `.channel-schedule.json.pending` aside to a uniquely named backup. **Leave `channel-schedule.json` untouched**: it contains the last committed plan. Reopen Pusher and check the plan before re-entering the interrupted change. Never move the pending file while a writer is active.

## Reduce chat motion

Set `PUSHER_REDUCED_MOTION=1` when starting the app to show the chat mark in its final position and keep the caret and typing indicator still. This option applies to chat, not to every animation in Pusher.

The [chat stage artboard](../design/chat-stage/01-stage.html) shows the new pixel signature and bottom composer. The [Framecut study](../design/studio-identity/01-framecut.html) documents the earlier app-icon direction.
