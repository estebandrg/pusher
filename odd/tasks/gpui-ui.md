# Pusher — milestone 2: GPUI app (shell inspired by gentle-shell-gpui)

The GPUI window is a client of `pusherd` over the local Unix socket. This milestone builds the visual app first (Rosefall Pink look), then wires it to the daemon.

## Specs

- S1: "La GPUI debe contener un sistema de chat y calendarios, posts. cuentas vinculadas. Numero de seguidores en cada cuenta y visualizaciones alcanzadas esto ultimo no debe ser live, me conformo con un refresh cada vario tiempo."
- S2: "La GPUI la quiero asi de hermosa como gentle-shell-gpui, obviamente sin tanta costumozicaion y cosas no? pero con estilo este pink transparentes, fondos oscuros."
- S3: "necesito que este muy inspirada en la UI que tengo actual de gentle-shell-gpui"
- S4: "la App es solo el medio donde podre comunicarme" and "yo no quiero un sistema pensado en multiples usuarios, solo existe en mi PC cuando la enciendo" — single-user local client, no login.

- S5: "Es muy fea la UI, muy basica, sin animaciones.  Iconos. sin vida." — the first UI pass is rejected: it needs real icons, animations and visual life while keeping the Rosefall Pink style.
- S6: "Rediseño. la siderbar de la izquierda tiene sessiones de chat. al final hay otra sidebar con iconos de cambio de secciones. inclui tambien ese navegador de archivos. Cambie colores para que aprecies mejor, pero segui con la apariencia que viene. fuera de ello. En el top tambien hay opciones al final de notificaciones." — layout redesign: left sidebar lists chat sessions; a second, narrow icon rail at its end switches sections; a file browser is included; colors adjusted so the panes read better while keeping the Rosefall Pink look; the top bar gets options at its end, including notifications.

Reference observed 2026-12-15 (context, not extra requirements): active Gentle Shell theme is `Rosefall Pink`
(theme file `rosefall-pink.json`): bg `#1a101a`, text `#f7eaf0`, accent `#f4a1b5`, sky `#281622 -> #190f18 -> #100b12`,
veil 0.34, falling rose petals scene; app settings: transparency 1.0, blur 0.05, inputStyle "card",
panelBorders "neutral". The app is GPUI with translucent glass panes over the animated background.

## Tasks

- U1 (S2, S3) `pusher-gpui` crate: Rosefall Pink tokens, sky gradient backdrop, glass shell with sidebar nav (Chat, Calendar, Posts, Accounts, Workspace), top bar. Route: inline. Commit: -
- U2 (S1) Chat view: message list and card input (local echo until the agent exists). Route: inline. Commit: -
- U3 (S1) Calendar, Posts, Accounts (followers/views, periodic refresh label), Workspace views. Route: inline. Commit: -
- U4 (S4) Unix socket client: daemon connection status, enqueue render from UI, periodic status refresh. Route: inline. Commit: -

- [x] U5 (S2, S3, S5) Visual redesign pass: SVG icons, animated petal backdrop, page/hover/pulse/progress animations, richer Chat/Calendar/Posts/Accounts/Workspace layouts. Route: worker (context backstop). Commit: -. Status 2026-12-16: BUILT, NOT VISUALLY VERIFIED. cargo build 0 warnings, cargo test 21 passed (re-run by parent). The owner's lock screen covered the output during the worker run, so there are no captures of the new UI, no animation proof, no Render-sample end-to-end check and no valid idle-CPU numbers. Do not mark done until all five pages are looked at on the real session.
- [x] U6 (S6, S2, S3) Layout redesign: chat-sessions sidebar + narrow icon rail for section switching + file browser + higher-contrast Rosefall Pink panes + top-bar actions with notifications. Route: inline (worker launch refused by admission). Commit: -. Status 2026-12-16: BUILT, PARTLY VISUALLY VERIFIED. cargo build 0 warnings, cargo test 24 passed (visible_indices RED->GREEN). Captured on X11 in a ~600px-logical window: rail + top bar + bell popover + Chat/Calendar/Posts/Accounts/Workspace; sessions + file browser (incl. folder collapse) only with the pane threshold forced down. NOT verified: the real wide layout (>=900px, sessions pane + rail + wide top bar together) because the WM tiled the window narrow; one unexplained frozen frame seen once after Accounts, not reproduced.

## Log

- L1 (user): "La GPUI debe contener un sistema de chat y calendarios, posts. cuentas vinculadas. Numero de seguidores en cada cuenta y visualizaciones alcanzadas esto ultimo no debe ser live, me conformo con un refresh cada vario tiempo."
- L2 (user): "La GPUI la quiero asi de hermosa como gentle-shell-gpui, obviamente sin tanta costumozicaion y cosas no? pero con estilo este pink transparentes, fondos oscuros."
- L3 (user): "Y la UI? con GPUI? Si todavia no la comenzaste, necesito que este muy inspirada en la UI que tengo actual de gentle-shell-gpui"
- L4 (user): "Es muy fea la UI, muy basica, sin animaciones.  Iconos. sin vida."
- L5 (user): "Rediseño. la siderbar de la izquierda tiene sessiones de chat. al final hay otra sidebar con iconos de cambio de secciones. inclui tambien ese navegador de archivos. Cambie colores para que aprecies mejor, pero segui con la apariencia que viene. fuera de ello. En el top tambien hay opciones al final de notificaciones."
- L6 2026-12-26 (user): "Levantar la app y revisarla". Closes the U5/U6 visual checks. Rust 1.97.1 cannot build gpui-macros 0.3.0; pinned 1.101.0 in rust-toolchain.toml. Started on the real Hyprland session (calendar, moving petals), then walked chat, calendar (day, week, month), Posts, Metrics, Flow, Models, Accounts, Decisions, Media library and Settings on an isolated Xwayland at 1434 and 620 px, empty and with seeded accounts, media, templates and slots. Fixed: month weeks with blank days drifted off their columns; the calendar refresh button wrapped alone; the orbit artwork ran under "Add upload"; Posts asked to schedule a video with posts already scheduled (RED, then GREEN: an_empty_posts_page_counts_what_is_already_scheduled). Sample render through the daemon reached ready. Workspace: 776 passed, 0 failed, 12 ignored. Idle CPU rounded to 0% on the isolated display, where the window has no focus; not measured focused on the real session. The frozen frame after Accounts did not reappear. Risk: item 5 (toolchain pin); native assess medium, review not due. Independent verification pending: the verifier ran out of quota before reading anything.
