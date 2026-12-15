# Pusher — milestone 1: daemon core + HyperFrames render

Personal single-user daemon that creates vertical videos and publishes them on a schedule.
Milestone 1 = a render job works end to end, headless, from the daemon. No GUI, no publisher yet.

## Specs

- S1: "un proceso que este corriendo siempre que se encargue de subir veideos, y cuando yo se lo delegue, creacion de los mismos" — daemon process, not a web backend.
- S2: "yo no quiero un sistema pensado en multiples usuarios, solo existe en mi PC cuando la enciendo" — single user, local only, launched manually.
- S3: "mi programa no toca temas de creacion de video neto, si no mas de cordinacion" — rendering goes through HyperFrames behind a `Renderer` trait; the daemon never edits video itself.
- S4: "verticales" — output is a vertical video (1080x1920), verified with ffprobe.
- S5: "la App es solo el medio donde podre comunicarme" — the GUI is a client; the daemon must run without it (GUI is a later milestone).
- S6: Rust for the daemon (agreed default, shares message types with the GPUI app).

## Tasks

- [x] T1 (S3, S4) Spike: render a sample vertical video with HyperFrames by hand; record time, RAM, JSON output shape. Route: inline. Commit: - (no git repo yet). Evidence: spike/sample/out.mp4, ffprobe 1080x1920 h264 yuv420p 30fps 6.000s; decoded frames 0s and 3s inspected.
- [x] T2 (S1, S6) Cargo workspace: `pusher-core` (types), `pusherd` (daemon bin). Route: inline. Commit: 25ea0c1 (T1 spike and docs: e9fec30). Evidence: `cargo test --workspace` passes, `cargo run -p pusherd` prints `pusherd 0.1.0`.
- [x] T3 (S3, S4) `Renderer` trait + `HyperFramesRenderer` adapter: lint, check --json, render, ffprobe verify. Route: inline. Commit: 2830475. Evidence: 5 unit tests + 2 e2e (`cargo test -p pusherd -- --ignored --test-threads=1`) pass against pinned CLI 0.10.46; user chose pinned install in tools/hyperframes (b874776).
- [x] T4 (S1, S2) Job store on disk (SQLite) with job states and restart-safe recovery. Route: inline. Commit: 9352d5f. Evidence: 5 store tests incl. kill-mid-render + reopen recovery; WAL + synchronous=FULL. Known gap: unreadable quality/state values in the DB fall back to looks/failed instead of erroring.
- [x] T5 (S1, S5) Daemon loop that takes a render job from the store and runs it; local control channel stub. Route: inline. Commit: 2a44a24. Evidence: 20 unit tests; real smoke of the binary: ping, duplicate instance refused, relative paths rejected, kill -9 mid-render then restart requeues and finishes (ready, 1080x1920 6s), socket mode 600. Smoke found and fixed a bug: relative CLI path broke because commands run with cwd=project_dir.

## Log

- L1 (user): "Tengo pensado crear un sistema propio exclusivamente para mi. Funcionaria algo similar a gentle-shell. Tiene su serve, que mantiene vivo el proceso, no es una app. la App es solo el medio donde podre comunicarme. La idea es crear un workspace donde suba media, un agente cordine que contenido debe crearse en base a esa media. y sea automaticamente subida a redes sociales a traves de diversas cuentas, en diferentes horarios."
- L2 (user): "yo no te estoy dicienedo armame un backend con APIs. simplemente quiero un proceso que este corriendo siempre que se encargue de subir veideos, y cuando yo se lo delegue, creacion de los mismos."
- L3 (user): "Perfecto, podes plantear empezara construirlo?"
- L5 (T1 findings): CLI runs through `node ~/.agents/skills/hyperframes/scripts/plugin-cli.mjs <cmd>`; `check --json` has top-level `ok` and saves a report path; `render` prints an `@hf-result` line. 6 s vertical clip: render 8.7 s (12.1 s wall incl. CLI startup), 348 KB. Memory: peak 1915 MB summed over ALL chrome/node/ffmpeg processes vs 477 MB baseline with no render, so roughly 1.4 GB attributable (approximate: the filter also catches unrelated processes); machine had ~1.3 GB available beforehand, so renders must run strictly one at a time. Render reported `screenshot capture` (slower path, BeginFrame did not run) even with hardware gpu. The scaffold loads GSAP from a CDN (jsdelivr): the daemon must vendor GSAP under assets/ so renders do not depend on the network (not yet verified offline). `check` warned `first_frame_empty` (frame 0 is the TikTok thumbnail): templates must show the hook at 0 s. /usr/bin/time is not installed on this machine.
- L4 (decision): defaults taken by the parent: Rust, first milestone = end-to-end render. Full definition in docs/definition.md.
