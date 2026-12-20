# Workspace switcher
Native GPUI on feat/workspace-ui · ask-on-risk (~480 lines) · cargo test --offline -p pusher-gpui
Use feat/workspaces daemon contract. Preserve Rosefall and shell geometry.

## Specs
S1 “arriba a la izquierda donde dice pusher, deberia hacerse el cambio de Workspaces.” Create and select in the brand control.
S2 “Por ejemplo en un workspace tengo todo para el marketing de una app,en el otro tengo marketing de otra y asi.” Isolate local state, media and daemon requests. Global models and linkable accounts.
S3 “la idea de engram era memoria local persistente parael marketing del workspace actual no deberia mostrar lo memorias sobre la construccion de pusher.” Use marketing-only workspace memory, never the developer project.

## Tasks
T1 S1–S2 inline Astra (one connected activation lifecycle), implemented, checking. Risk: item 4 (async isolation).
T2 S3 inline Astra (depends on workspace identity), pending.
T3 S1–S3 verify scoped commands, switch and persistence, pending.

## Log
L1 Dale, implementa workspaces
L2 Explorer verified daemon branch 3655c5a is two commits ahead without UI changes. Existing UI edits uncommitted; preserve them. No merge authorized.
L3 Branched from feat/workspaces without merging. The first slice exceeds 400 lines because scoped requests and replacing the window entity must ship together. RED missing workspace_body and for_workspace; scoped RPC tests now green.
