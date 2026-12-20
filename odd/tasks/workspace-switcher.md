# Workspace switcher
Native GPUI on feat/workspace-ui · ask-on-risk (~480 lines) · cargo test --offline -p pusher-gpui
Use feat/workspaces daemon contract. Preserve Rosefall and shell geometry.

## Specs
S1 “arriba a la izquierda donde dice pusher, deberia hacerse el cambio de Workspaces.” Create and select in the brand control.
S2 “Por ejemplo en un workspace tengo todo para el marketing de una app,en el otro tengo marketing de otra y asi.” Isolate local state, media and daemon requests. Global models and linkable accounts.
S3 “la idea de engram era memoria local persistente parael marketing del workspace actual no deberia mostrar lo memorias sobre la construccion de pusher.” Use marketing-only workspace memory, never the developer project.

## Tasks
T1 S1–S2 inline Astra (one connected activation lifecycle), implemented a947834, 3 focused tests passed. Risk: item 4 (async isolation).
T2 S3 inline Astra (depends on workspace identity), implemented, see marketing memory commit.
T3 S1–S3 verify scoped commands, switch and persistence, verified by suite and independent probes.

## Log
L1 Dale, implementa workspaces
L2 Explorer verified daemon branch 3655c5a is two commits ahead without UI changes. Existing UI edits uncommitted; preserve them. No merge authorized.
L3 Branched from feat/workspaces without merging. The first slice exceeds 400 lines because scoped requests and replacing the window entity must ship together. RED missing workspace_body and for_workspace; scoped RPC tests now green.
L4 Marketing memory namespace test failed before implementation and passed afterward. Memory is added to a draft only by explicit selection. RDD disabled for clone.
L5 Both binaries built offline. Full suite: 255 passed, 4 ignored. Independent verifier confirmed S1–S3, including delayed workspace clients and mixed-project responses. Both probes added as regression tests. No live desktop interaction or production data migration. Risk: item 4 (async isolation). RDD disabled/unmanaged. T2 and T3 share the feat(gpui) marketing memory commit.
