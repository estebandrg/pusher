# Engram in Pusher: local, persistent decisions

Pusher reads and writes **important project decisions** in the owner's local [Engram](https://github.com/Gentleman-Programming/engram), so they survive restarts, sessions and tools. The new **Decisions** tab shows them. Pusher does not copy Engram's database and never talks to a remote service.

## Quick path

1. Keep Engram running (`engram run -d`). Pusher finds it at `ENGRAM_URL`, else `127.0.0.1:$ENGRAM_PORT`, else `127.0.0.1:7437`.
2. Open **Decisions** in the right rail. Pusher lists the project's memories, newest first.
3. Search by words, or filter by type (`decision`, `architecture`, `preference`, `config`, `bugfix`, `discovery`, `pattern`).
4. Select a memory to read its What / Why / Where / Learned sections.
5. **Record a decision** with a title, what was decided and why. If Engram is down, Pusher keeps it in a local outbox and sends it when Engram answers again.

## Decisions at a glance

| Question | Decision |
|----------|----------|
| Project name | `pusher` (override with `PUSHER_ENGRAM_PROJECT`). Never `all_projects`. |
| Transport | Loopback HTTP, no proxy. `ENGRAM_HTTP_TOKEN` is sent as a bearer token when set. |
| Reads | `GET /observations/recent`, `GET /search`, `GET /observations/{id}`, `GET /project/current` is not used. |
| Writes | `POST /sessions` once per app run, then `POST /observations` with `type`, `scope=project` and a stable `topic_key` (`decision/<slug>`). The same topic updates, it never duplicates. |
| Offline | Writes go to `decisions-outbox.jsonl` in the Pusher data directory first, are removed only after Engram confirms, and replay is idempotent (`operation_id`). |
| Privacy | Pusher saves only what the owner types in the form (or a decision Pusher itself makes, shown first). No chat transcripts, no media paths, no credentials. |
| Dependencies | None added. A small std-only HTTP/1.1 client over `TcpStream`, JSON by `serde_json`. |

## What is out of scope

- Editing or deleting existing memories from Pusher (use Engram).
- Multi-machine and WSL port discovery (Gentle Shell needs it; Pusher is single-machine).
- Semantic search. Pusher uses Engram's search as is.

## Checklist

- [ ] Decisions tab lists real memories of the `pusher` project and says clearly when Engram is not running.
- [ ] Search, type filter, detail pane and **Load more** work from the keyboard.
- [ ] Recording a decision creates one memory; recording the same title again updates it.
- [ ] A decision recorded while Engram is down appears after it comes back, exactly once.
- [ ] Tests run against an isolated Engram instance (`ENGRAM_DATA_DIR` in a temporary directory), never the owner's real store.

## Reference

Layout and behavior follow Gentle Shell's Memory view (`crates/app/src/features/memory`, upstream revision `5b942d8b`): scope row, search, list with a detail pane, per-type colors. Its multi-machine and WSL parts are not reproduced.
