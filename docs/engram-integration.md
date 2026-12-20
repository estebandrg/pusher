# Marketing memory by workspace

Open **Decisions** in the right rail to keep campaign positioning, brand voice and audience notes locally. Pusher never uses the development repository as the marketing project.

## Quick path

1. Run Engram locally (`engram run -d`). Pusher uses `ENGRAM_URL`, then `127.0.0.1:$ENGRAM_PORT`, then `127.0.0.1:7437`. Only loopback HTTP is accepted.
2. Choose **Record decision**. Reusing the title updates that workspace’s note.
3. Select a note and choose **Add to chat draft** to review it before sending. Switching workspaces does not copy notes or chat history.

## Storage and privacy

- Each data directory and workspace ID gets a separate `pusher-marketing-<store>-<id>` project, including Default. Renaming a workspace keeps its history. The legacy `PUSHER_ENGRAM_PROJECT` override is not used.
- Recent and search results must identify the active project and have type `decision`. Unscoped records are hidden. Writes open a session on demand and use a stable topic key. No automatic transcript upload.
- Pending writes stay in `marketing-outbox.jsonl` in the workspace’s UI directory and retry while it is active. The old development outbox is not imported.
- If configured, `ENGRAM_HTTP_TOKEN` is sent as a bearer token to the local endpoint.

## What is out of scope

- Editing or deleting existing memories from Pusher (use Engram).
- Multi-machine and WSL port discovery (Gentle Shell needs it; Pusher is single-machine).
- Semantic search. Pusher uses Engram's search as is.

## Checklist

- [ ] Marketing memory lists only the active campaign’s notes and says clearly when Engram is not running.
- [ ] Search, detail pane and **Load more** work from the keyboard.
- [ ] Recording a decision creates one memory; recording the same title again updates it.
- [ ] A decision recorded while Engram is down appears after it comes back, exactly once.
- [ ] Tests run against an isolated Engram instance (`ENGRAM_DATA_DIR` in a temporary directory), never the owner's real store.

## Reference

Layout and behavior follow Gentle Shell's Memory view (`crates/app/src/features/memory`, upstream revision `5b942d8b`): scope row, search, list with a detail pane. Its multi-machine and WSL parts are not reproduced.
