# Chat caret, @ mentions, media folders and UI worktree
Branch feat/consolidate (after odd/tasks/consolidate.md closes) · UI worktree /home/admin/projects/pusher-vectors (feat/studio-vectors, uncommitted) · cargo test --offline --workspace · no on-screen testing by the agent (consolidate L10)

## Specs
S1 "Cuando escribo en el chat no me sigue la barrita de texto donde escribo" — "la barra queda atras, nunca sigue al fin del texto": the chat input caret is always drawn at the real insertion point, at the end of the text while typing.
S2 "añadi soporte a poner un @ para seleccionar media, cuentas conectadas" — "referencia a agente @media/ para adjuntar media en base a busqueda semantica por nombre": typing @ in the chat input offers media and connected accounts; `@media/<query>` finds media by name (closest matches first) and attaching the pick gives the agent a real reference to that media; picking an account gives the agent that account.
S3 "Necesito que en media library pueda crear carpetas para organizar media." — owner choice: "Anidadas + arrastrar": nested folders; create, rename, delete, move media between folders through a menu and by dragging media onto a folder.
S4 "Y integracion con un worktree existe de cambio de UI." — owner choice: "Sí, integrarlo tal cual": commit the pusher-vectors work on feat/studio-vectors and merge it into feat/consolidate, every test passing.

## Tasks
T1 S4 — commit pusher-vectors WIP on feat/studio-vectors, merge into feat/consolidate, resolve conflicts, full tests. route: parent — clean merge — commit: e10dbc5 (merged)
T2 S1 — chat input caret follows the text. route: inline — caret drawn as the last glyph (logic::draft_with_caret), 172 GUI tests — commit: see fix(gpui) caret
T3 S3 — media folders: storage, API, library UI with nested folders, menu and drag. route: worker (writer rule: 2 independent heavy units with T4) — commit: -
T4 S2 — @ mentions: picker for media and accounts, @media/ name search, reference passed to the agent. route: worker (parallel with T3) — commit: -

## Log
L1 (user) "Cuando escribo en el chat no me sigue la barrita de texto donde escribo, añadi soporte a poner un @ para seleccionar media, cuentas conectadas. Necesito que en media library pueda crear carpetas para organizar media. Y integracion con un worktree existe de cambio de UI."
L3 (explore) S1: caret div is a sibling rendered BEFORE the text (pages.rs:71-72) so it sits at the left; insertion is append-only (main.rs:674-700). S2: attachments are absolute paths in chat.agent `media` (chat_agent.rs:96-125, agent.rs:798-815 parse_media, prompt agent.rs:639-646); no media RPC, library = directory client.root/media listed by media::list (media.rs:45, flat, files only), matches_query substring (media.rs:30); account.list RPC exists (flow.rs:809); popover pattern main.rs:1349-1402; no autocomplete. S3: drawer.rs MediaDrawer uniform_list flat rows; no on_drop anywhere; on_drag only for splitter (main.rs:927).
L4 (parent design) Folders are real subdirectories of the library dir (move = fs::rename, rename/delete on disk, delete of a non-empty folder asks and moves its media to the parent, never deletes media silently); no daemon change. "busqueda semantica por nombre" = ranked name matching on file and folder names with no embedding backend: word/token overlap, prefix, subsequence and small-typo tolerance, separators (_ - . /) as spaces, closest first. Accounts mentioned with @ go to chat.agent as `accounts: [{id, handle, network}]` and are listed in the agent prompt next to attached media.
L2 (owner answers) caret: "la barra queda atras, nunca sigue al fin del texto"; worktree: "Sí, integrarlo tal cual" (pusher-vectors, last touched 14:56, idle); @: "referencia a agente @media/ para adjuntar media en base a busqueda semantica por nombre"; folders: "Anidadas + arrastrar".
