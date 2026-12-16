# Pusher chat stage
Turn the chat workspace into a native art-led surface, following the supplied Gentle Shell agent-chat reference. Preserve the local media/render workflow.

## Specs
S1 “ese tipo de arte en el logo y que sea en el medio, desaparece al enviar un prompt ya.”
S2 “UI de chat identica en componentes y layout a gentle-shell-gpui. podes ver su codigo para ello.”
S3 “En opciones. Ajustes de transparencia y blur.”
S4 “abajo del chat UI tipo rams de github con horarios de subida de videos a distintos canales similar a la UI que tiene gitflow.”
S5 “Innova y haceme todo hermoso, muy estilizado. no me refiero a decoracion en cards. si no arte de UI.  Barra busqueda de chats. Que todo se sienta vivo y sin partes huecas.”

S6 “Agrega un TODO mas de innovacion, mira que cosas lindas podes agregar a la UI. tipo inventate cosas para rellenar. no se. arriba del todo al lado del logo poneme un punto rosado que referencie cantidad de videos subidos hoy y en punto amarillo en espera.”

## Tasks
T1 S1-S2,S5 — Original pixel stage and native composer built. SVG/HTML parity, 1,722 pixel runs, compact layout and parsing checked. New assets/module and artboard: 17f6f4f. Narrow full-pane navigation preserves stage state when switching back to chat.
T2 S3,S5 — Live opacity, compositor blur, session search and draft preservation integrated. Five helper tests passed. Helpers: 8b18887.
T3 S4,S5 — Channel branch graph, local date/time planning, keyboard navigation and snapshot-checked persistence implemented. Four focused tests passed; 4b50f40.
T4 S1-S6 — Native build + 47 passing GPUI tests / 1 unrelated render ignored after T5. Independent S4/S6 review at 18ca3e0 passed for product behavior; one flaky parallel fixture was fixed, 5 standalone model tests pass with 8 test threads (44675b6). Final clipboard/multiline polish in progress.
T5 S6 — Studio Pulse beside the wordmark: counts for local confirmations uploaded today and pending upload slots, with a next-slot cue. Compatibility, duplicate entries, durable confirm/undo and empty/unavailable plans checked. 18ca3e0 (model, control and tests); top-strip mount lives in main.rs.

## Log
L1 asi se ve gentle-shell-gpui al abrir un agente. ese tipo de arte en el logo y que sea en el medio, desaparece al enviar un prompt ya. UI de chat identica en componentes y layout a gentle-shell-gpui. podes ver su codigo para ello. [Image #1]  En opciones. Ajustes de transparencia y blur. abajo del chat UI tipo rams de github con horarios de subida de videos a distintos canales similar a la UI que tiene gitflow. Innova y haceme todo hermoso, muy estilizado. no me refiero a decoracion en cards. si no arte de UI.  Barra busqueda de chats. Que todo se sienta vivo y sin partes huecas.
L2 Reference: large original mark + pixel wordmark on open space, centered on the chat axis; wide bottom composer with attachments, mode/status and send. S4 is a local plan of upload times, not a network publisher. Never present a sample slot as a real upload.
L3 Reference source inspected: Gentleman-Programming/gentle-shell-gpui @ 5b942d8b59a065e85a1e6c15d9cc023acf9a72a0, crates/app/src/shared/banner.rs (shaded dot illustration and two-tone pixel lettering), crates/app/src/features/session/view.rs:1099 (empty stage), features/session/view/composer.rs:747–783 (attachment/text/control/action composition). Use original art; do not copy the rose or its brand lettering.
L4 Agrega un TODO mas de innovacion, mira que cosas lindas podes agregar a la UI. tipo inventate cosas para rellenar. no se. arriba del todo al lado del logo poneme un punto rosado que referencie cantidad de videos subidos hoy y en punto amarillo en espera. es solo un ejemplo. podes implementarlo tranquilamente. pero fijate que podes agregar.
