# Pusher studio identity
Native GPUI chat entrance and adaptive, resizable workspace. Existing local tools and palette stay intact.

## Specs
S1 “Reizable. responsive. con varias funconalidades. nuevas features.”
S2 “Arte visual, animaciones. Cuando abra un chat de Pusher sea como abrir un chat de agente en gentle-shell. me sale una animacion con el logo identidad de gentle-shell.”
S3 “creame la identidad de psuher.”

## Tasks
T1 S2-S3 — Native Framecut mark, welcome, returning header and one-shot transition implemented; SVG checks passed, native build passed. Brand assets and visual directions: ce5b0df.
T2 S1-S2 — Native side-panel splitters, keyboard adjustment, focus mode, responsive geometry and chat-open trigger implemented. Six geometry tests passed; workspace integration compiled. Pure layout and controls guide: 5733ffd.
T3 S1-S3 — Integration build passed in 15.47 s with Cargo defaults; suite: 35 passed, 1 unrelated render test ignored. Artboards and guides complete. Independent review found no blocker; the welcome action now participates in keyboard traversal and shows focus. Live desktop behavior deliberately not exercised.

## Log
L1 en Tema UI/UX. me gustaria que este al nivel de gentle-shell-gpui. Reizable. responsive. con varias funconalidades. nuevas features. Arte visual, animaciones. Cuando abra un chat de Pusher sea como abrir un chat de agente en gentle-shell. me sale una animacion con el logo identidad de gentle-shell. creame la identidad de psuher.
L2 Direction: Framecut. A vertical video frame cut into the letter P with a play counter; registration corners and a single cut-to-focus gesture. Preserve the existing pink, dark surfaces and compact scale. No copied Gentle Shell assets, fake agent connection, forced splash delays, or infinite brand animation.
L3 Design: design/studio-identity/01-framecut.html mirrors the implemented identity. 02-cue-track.html and 03-contact-sheet.html are alternative studies. Manifest and all three scripts validated; no windows opened.
L4 User selected default Cargo build (no app launch). Native binary: target/debug/pusher-gpui. docs/studio-controls.md covers keyboard and reduced-motion options.
L5 Verified the actual SVG rasterizes at 16, 24 and 48 px. No graphical windows, rendering jobs or native UI input sent. The pre-existing desktop sources (including main.rs/pages.rs) were already untracked and remain in the worktree rather than staging the whole unrelated baseline.
