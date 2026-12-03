# Parallel Workstreams

## A. Replication kernel

Deliverables:

- actor/change IDs;
- change DAG;
- deterministic application;
- canonical hashing;
- snapshots.

First gate: two replicas exchange opaque changes and converge on a register/map toy model.

## B. Text engine

Deliverables:

- run storage;
- origin resolution;
- insertion ordering;
- interval deletion;
- index conversion;
- marks;
- text anchors.

First gate: offline concurrent words converge without character interleaving.

## C. Component runtime

Deliverables:

- component tree;
- schema registry;
- RRegister/RMap/RMoveList/RReference;
- paragraph, dataset, table view and chart view.

First gate: one dataset edits both a table and chart projection.

Current proof: `schemas/component-registry-official.json` ships the 24-definition
Plate-parity catalog across `core.generic.v1`, `core.dataset.v3`, and
`core.derived-view.v1`, plus dynamic manifest-only definitions via operation
`131`, causal antichain `profile_state`/`profile_map` registers (`129`, `130`),
`RMoveList`/`RTree` placement with nested slots and `cell:<column_id>` slot
families (`128`), and canonical tree/component/text/comment reads via
`DocumentRuntime::read`, `arca_runtime_read`, WASM `read`, and relay
`ReadRequest`.

## D. Protocol and relay

Deliverables:

- frame codec;
- handshake;
- sync session;
- durable acknowledgement;
- rooms;
- presence.

First gate: relay restart does not lose an acknowledged change.

Current proof: `collab-relay` and `collab-ws` implement `sync-protocol-frame` v4
(tags `1..=25`), including official-registry and state-profile handshake
negotiation, delta and multi-chunk snapshot-plus-tail catch-up (tags `3, 4, 6,
7`), quiescent `state_hash` verification, rule `B-5` recovery, ephemeral
presence, `ADR-0026` sealed-scope/lineage/reapply-plan frames (tags `21..=25`),
and the thin-client backend API (tags `14..=25` with room-assigned actors,
isolated per-session undo/redo stacks, canonical reads, and `PatchPush`).
`arcanine-relay` supports both single-room and `--multi-room`
(`MultiRoomWebSocketRelay`) modes and exposes `--provider
memory|filesystem|postgres`, snapshot cadence/retention, and catch-up threshold
flags.

## E. Provider kit

Deliverables:

- memory provider;
- filesystem provider;
- PostgreSQL provider;
- provisioning manifest;
- conformance harness.

First gate: all three pass the same provider suite.

Current proof: `MemoryProvider`, `FileSystemProvider` (fsynced `accepted.log`
metadata hydration and on-demand change reads), `PostgresProvider` (pure-Rust
`rustls` TLS negotiation, explicit schema installation, and pooled connections),
and `AnyProvider` pass the shared provider and snapshot-retention contract, with
corrupted-snapshot full-log recovery fallback in `RelayRoom::recover`.
PostgreSQL provider and relay recovery tests run against
`ARCANINE_TEST_DATABASE_URL`.

## F. Native editor

Deliverables:

- snapshot renderer;
- incremental patches;
- native input bridge;
- block virtualization;
- comments UI;
- dataset/table/chart demo.

First gate: no full-document rerender during normal typing.

Current proof: `connectors/swiftui` (`RM7` `tested`) provides AppKit (`macOS 26.0`)
and UIKit (`iOS 26.0`) native text editors rendering all 14 official marks, 4
inline atom kinds, and real comment threads with incremental `patch-list` v1
UTF-16 patch application (without per-batch full-text fallback replacement,
`RM2`), Swift 6 off-main-thread `ArcaEngineExecutor`/`ArcaDocumentActor`,
`@Observable` per-block projections, and native `UndoManager` grouping.
`apps/ArcaNineDemo` contains a native SwiftUI replay cockpit over the real Rust
protocol debugger and a two-replica collaborative editor studio over
`connectors/swiftui` and `arcanine-relay`. Component trees, text marks, inline
atoms, and complete comment threads (status and Kahn-ordered messages) are
readable across `arca_runtime_read`, WASM `read`, and `ReadRequest`. Full
multi-block virtualization and the native dataset/table/chart studio views in
the demo app remain open.

## G. Developer experience

Deliverables:

- CLI project initialization;
- provider connection flow;
- protocol inspector;
- example app;
- schema validator.

First gate: generated project files validate without network access.

## H. Official connectors

Deliverables:

- SwiftUI connector;
- TypeScript connector;
- React connector built on the TypeScript runtime surface;
- WinUI 3 connector;
- shared connector conformance runner;
- packaging metadata that preserves the repository SPDX license expression.

First gate: one non-Rust connector consumes the same snapshot, command, patch
and text vectors as the reference runtime without changing canonical bytes or
state hashes.

Current proof: `collab-ffi` (`58` exports, `native-abi` `1.2`, `13` structs) is
the native C ABI base and `collab-wasm` the WebAssembly base (with full v1.2
parity), while `collab-ws` / `arcanine-relay` expose the `sync-protocol-frame`
v4 thin-client backend API alongside embedded replica sync, catch-up, and
sealed-scope lineage/reapply continuation. `connectors/swiftui`
(`swift-tools-version: 6.2`, `macOS 26.0 / iOS 26.0`) ships pure-Swift
`ArcaNineClient` (zero FFI linkage), `ArcaNineSwiftUI` statically linked
against the 3-slice `CArcaNineFFI.xcframework` (no `dlopen` loader), and
`ArcaNineTestSupport`; `connectors/typescript` ships both WASM-free
`@arcanine/collab/client` (with the Plate.js v53 bridge) and embedded
`@arcanine/collab` (Node, browser ESM, Web Worker, `ArcaBrowserWorkerClient`);
and `connectors/react` ships both WASM-free `@arcanine/react/client` and
embedded `@arcanine/react`. `tools/run_conformance_vectors.py` drives all three
conformance vector suites (`29` F1 vectors, `54` `block-kernel-v4` items, and
`49` `catalog-parity-v1` families / `618` permutations) across all six surfaces
with identical digests, and live `arcanine-relay` suites exercise both thin and
embedded clients. WinUI 3 and release packaging metadata remain open.
