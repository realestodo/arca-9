# SPEC-015: Hackathon MVP

Status: Accepted

## Demo claim

A native-first collaborative document runtime with an owned merge algorithm, provider-independent persistence and typed components.

## In scope

### Runtime

- actor and change identity;
- causal change graph;
- text runs;
- stable anchors;
- fixed and expanding marks;
- paragraphs and headings;
- comments on text ranges;
- basic component tree;
- dataset with text and signed-integer number fields;
- table view;
- simple chart view referencing the same dataset;
- transactions, patches and local undo;
- snapshots;
- binary protocol.

### Relay

- WebSocket handshake;
- document rooms;
- durable append and acknowledgement;
- change fan-out;
- presence;
- memory and PostgreSQL providers.

### Demo clients

- one polished native client;
- one minimal second client or protocol debugger;
- optional AI actor issuing attributable transactions.

## Demo sequence

1. Open a large document instantly from a snapshot.
2. Edit locally with no network wait.
3. Show a second replica receiving incremental changes.
4. Disconnect both replicas and edit the same position.
5. Reconnect and converge without interleaving words.
6. Add a comment, edit before it and show its anchor moving correctly.
7. Edit dataset cells and show a table and chart updating from shared data.
8. Switch durable storage between memory and PostgreSQL without changing the client.
9. Let an AI actor edit one block and undo only that actor transaction.

## Explicitly deferred

- arbitrary third-party components;
- complete movable-tree CRDT semantics for every structural edge case;
- spreadsheets and formula engine;
- floating-point numeric semantics;
- millions of table rows;
- production multi-region routing;
- end-to-end encryption;
- complete cross-platform UI parity.

## Completion gate

The MVP is complete when all demo actions are backed by repeatable tests rather than hard-coded presentation behavior.

## Current executable replay

`runtime/crates/collab-debugger` provides a deterministic replay/debugger seed
for the nine demo actions above. The replay exercises real runtime commands,
snapshot loading, local no-wait edits, relay fan-out, offline convergence,
comment anchor movement, dataset table/chart projections, memory/filesystem
provider recovery parity and AI insert undo. When `ARCANINE_TEST_DATABASE_URL`
points to a PostgreSQL test database, the replay also verifies PostgreSQL
provider recovery parity through the same relay path.

This replay does not complete the full MVP by itself. A full editor-grade
native client and official connectors remain separate deliverables.

`runtime/crates/collab-ws` now covers the first WebSocket framing and ephemeral
presence layer for one configured room. `runtime/crates/collab-provider` now
includes a PostgreSQL-compatible provider with schema bootstrap and relay
recovery tests. `apps/ArcaNineDemo` provides a first macOS SwiftUI replay
cockpit that packages and runs the real replay binary. `runtime/crates/collab-ffi`
and `runtime/crates/collab-wasm` provide the first native and web binding bases.
A full editor-grade native client and official connectors remain separate
deliverables.
