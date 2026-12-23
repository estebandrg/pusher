# Pusher desktop

Start with the user action. `src/main.rs` builds the native window and composes application state. The feature that owns a behavior also owns its views, input handlers and tests.

| To change… | Start in `src/` |
| --- | --- |
| Preferences, density inheritance or reset | `settings/` — `preferences.rs` for rules, `view.rs` for controls, `mod.rs` for storage |
| Window layout, workspace switching or navigation | `workspace/` — `surface.rs` routes pages, `layout.rs` budgets widths, `chrome.rs` draws the toolbar and rail |
| Drafts, references, conversations or agent activity | `chat/` — `conversation.rs`, `input.rs`, `mentions.rs`, `chat_agent.rs` |
| Local files, thumbnails or render jobs | `library/` |
| Templates, models and connected accounts | `studio/flow/`, `studio/models/`, `studio/accounts/` |
| Review previews or confirm a variant for publication | `studio/previews/`, `studio/publish/` |
| Calendar, upload plans or posts | `publishing/` |
| Performance reports and workspace summaries | `insights/` |
| Decisions and Engram | `knowledge/` |

Keep reusable visual primitives in `design/` and local sockets, process startup and storage helpers in `infrastructure/`. Use the owning feature for product-specific cards and rules. A density override belongs to an area, not to a window size: derive the visible layout from the available pane width without writing the fallback back to disk.

See [studio controls](../../docs/studio-controls.md) for the user-facing behavior. Run `cargo test --offline --locked -p pusher-gpui` from the repository root.
