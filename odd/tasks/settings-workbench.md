# Settings workbench and feature-first GPUI
feat/consolidate · ask-on-risk · ~1,100 authored lines plus mechanical moves · timeout 600 cargo test --offline --locked --workspace -- --test-threads=2
Inline only per owner; local commits, RDD disabled in this clone. Preserve unrelated changes.
## Specs
S1 “Haceme toda la UI de configuracioninclui secciones, hace mas customizable todo.” Replace the two-card view with a navigable settings surface, immediate controls and local preferences.
S2 “hacelo mas responsive tambien, hace modos compactos, no compactos, extendidos para cada cosa.” Compact, standard and expanded global and per-area choices, bounded by the available width. Test overrides, persistence and narrow layouts.
S3 “Y por ultimo aplica screaming architecture subre la gpui. ahora mismo esta todo disperso.” Group Rust code by product responsibility, split the monolithic entry point, keep existing behavior and test the workspace.
## Tasks
T1 S3 inline · 6107b7a verified · Move code and extract the shell by responsibility; no parallel edits on shared modules.
T2 S1–S2 inline · 69b14c4 + 79b7c18 verified · Settings navigation, preference rules, controls and reset.
T3 S2 inline · 3198bc5 verified · Connect preferences to layouts and interactions across features.
## Log
L1 Haceme toda la UI de configuracioninclui secciones, hace mas customizable todo. hacelo mas responsive tambien, hace modos compactos, no compactos, extendidos para cada cosa. Y por ultimo aplica screaming architecture subre la gpui. ahora mismo esta todo disperso.
L2 Existing appearance.conf supports v1 and v2. Keep those records intact; use an independent preference file for new controls. The working tree has 17 modified files and an untracked media_preview.rs before work.
L3 Mechanical restructure: no new behavior to drive RED. Compiler caught prior flat paths; fixed shared imports and moved the notification comment. Ten focused tests passed. main.rs now composes features (334 lines, down from 1,700+). One rename unit preserves coherent module resolution. Risk: none; no public interface change.
L4 6107b7a moved the entry point and grouped feature modules. The original 439+/82− and untracked media preview remain outside the commit. T2 starts with per-feature override and fallback tests.
L5 69b14c4 preferences: missing type RED → 7 tests GREEN. Integrated navigation, local settings, startup, shortcuts and independent panel sizing: RED missing shortcut/preset rules → 19 focused checks GREEN. Settings share one live view and saver lifecycle, so the connected screen is kept together. Existing appearance records remain readable. Risk: none; no persisted format changed.
L6 79b7c18 settings desk and live preference binding. T3 extends density controls across domain pages and adapts calendar and grids to the actual pane width.
L7 Grid sizing and palettes RED (missing controls) → 89 focused checks, then 20 isolated checks without the earlier edits. Density applies to 12 areas; calendar switches to an agenda, small screens stack panels and keep the rail scrollable. Four ambient palettes. Risk: none. First full suite reused the clean copy’s older core in the shared Cargo target (two Codex failures); rebuilt local core without source changes, both regressions passed, full suite 741 passed / 9 ignored / 0 failed. Built the local desktop and daemon. Settings rustfmt and diff checks passed. Owner handles visual testing; no relaunch or remote operations.
L8 Local units: 2,944 changed lines including the mechanical extraction, then 341 + 888 + 425. RDD disabled/unmanaged. The original 17-file diff and untracked library/media_preview.rs remain outside these commits.
