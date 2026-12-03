# Reference Implementation Plan

This plan turns the accepted replication and RText contracts into the smallest testable vertical slice. It deliberately postpones relay, providers and UI until two in-process replicas converge.

## 0. Repository shape

Recommended workspace:

```text
/runtime
  /crates
    /collab-types       fixed-width IDs, errors, limits
    /collab-codec       strict deterministic CBOR
    /collab-history     change DAG, version, pending queue
    /collab-text        RText logical model and run index
    /collab-snapshot    canonical state and snapshot codec
    /collab-runtime     transactions, commands, patches
    /collab-conformance vector runner and property generators
    /collab-ffi         C ABI
    /collab-wasm        WASM binding
  Cargo.toml

/relay
/providers
/connectors
  /swiftui
  /typescript
  /react
  /winui3
/apps
```

`collab-text` MUST NOT depend on networking, database drivers or UI frameworks.
Connector packages MUST NOT exist as placeholders. Add each connector only when
the runtime API it consumes is specified enough for conformance tests.

Current implementation note: `collab-ffi` implements Native C ABI v1.2
(`58` exports, `13` structs, `5` capability flags; ADR-0019) over the Block
Kernel `DocumentRuntime`, covering opaque handles, owned buffers, structured
status codes, ABI layout verification, identity getters, official registry
SHA-256, state profiles and registry keys, generic CBOR host commands
(`arca_runtime_transact_host_command`, `arca_runtime_execute_host_command`),
typed text commands, transactions, batched `arca_runtime_apply_changes`, R0
projection cursors, snapshots, and revisioned patch batches, non-exclusive
`RwLock` read concurrency, session undo/redo (`arca_runtime_can_undo`,
`arca_runtime_can_redo`, `arca_runtime_close_undo_group`, `arca_runtime_undo`,
`arca_runtime_redo`), anchors, `patch-list` v1 UTF-16 patches, canonical CBOR
reads (`arca_runtime_read`), projections, change apply, and snapshot
export/restore.

Current implementation note: `collab-wasm` exposes full Native C ABI v1.2
parity (`abiVersion`/`checkAbiVersion`/`abiCapabilities`/`abiLayout`, identity
getters, batched `applyChanges`, R0 projection cursors/snapshots/patch batches,
session `canUndo`/`canRedo`/`closeUndoGroup`/`undo`/`redo`, generic host
commands, typed text commands, transactions, anchors, `patch-list` v1,
canonical `read`, projections, and offline sealed-document / clean-genesis
successor / `successor-reapply-plan` (`ADR-0026`) APIs) over the Block Kernel
runtime using canonical hex identifiers and owned byte outputs, consumed by
Node CJS, browser ESM, `ArcaWorkerRuntimeClient`, and `ArcaBrowserWorkerClient`.
ADR-0021 makes the Block Kernel the only document model for every binding.

Current implementation note: `connectors/typescript` (`@arcanine/collab`) ships
both WASM-free `@arcanine/collab/client` (`ArcaThinClient`, canonical
`successor-reapply-plan` v1 codec and successor continuation, the Plate.js v53
JSON `<->` ArcaNine bridge `importPlateDocumentToThinClient` /
`exportThinClientToPlateDocument` / `flattenClassicPlateLists` /
`nestClassicPlateLists` / `manifestJsonToCborValue`, and `dist/client.bundle.mjs`
over `sync-protocol-frame` v4 tags `14..=25`) and the
embedded WASM runtime facade (`ArcaRuntime`, `ArcaWebRuntimeHost`,
`ArcaWorkerRuntimeClient`, `ArcaDocumentSession`, `ArcaTextBridge`,
`IMECompositionState`, offline sealing/successor seeding/reapply execution,
incremental `patch-list` v1 stream, anchored selection remapping,
`sync-protocol-frame` v4 `ArcaRelaySyncSession` with catch-up tags `3, 4, 6, 7`,
`resynchronizeFromRoom`, and sealed-scope lineage/reapply continuation, and
`dist/browser.bundle.mjs`).

Current implementation note: `connectors/react` (`@arcanine/react`) ships both
WASM-free `@arcanine/react/client` (`ArcaThinReactStore` with live `lineage` and
`refusedCommands` state plus successor sealing/reapply helpers,
`ArcaThinDocumentProvider`, `useArcaThinStore`, `useArcaThinSnapshot`,
`useArcaThinChildren`, `useArcaThinComponent`, `useArcaThinText`, and the
re-exported Plate.js v53 bridge over `@arcanine/collab/client`) and embedded
`@arcanine/react` (`ArcaReactStore`, `ArcaRuntimeProvider`, reactive hooks,
renderer helpers, `runReactConnectorConformanceSuite`, and `dist/browser.mjs`).
Publication remains open.

Current implementation note: `connectors/swiftui` (`swift-tools-version: 6.2`,
targeting `macOS 26.0 / iOS 26.0`) declares three library products: pure-Swift
`ArcaNineClient` (zero `CArcaNineFFI` linkage, providing `ArcaThinClient` with
`snapshotEvents()` / `patchEvents()`, `ArcaReapplyPlanCodec`, and `@Observable`
`ArcaThinDocumentStore` with sealed-scope lineage and successor reapply
continuation over `sync-protocol-frame` v4 tags `1..=25` against
`arcanine-relay`), `ArcaNineSwiftUI` (statically linked against the 3-slice
`CArcaNineFFI.xcframework` built by `tools/build_apple_xcframework.py` over
`native-abi` `1.2`, with Swift 6 off-main-thread
`ArcaEngineExecutor`/`ArcaDocumentActor`, `@Observable` per-block projections,
`ArcaObservableDocument`, anchor-safe `applyReapplyPlan`, AppKit and UIKit/iOS
`ArcaNativeTextEditor` rendering 14 marks + 4 inlines + real comment threads
with `UndoManager` grouping, and `ArcaRelaySyncSession` with catch-up,
`resynchronizeFromRoom` rejected-change retention, and sealed-scope
lineage/reapply continuation), and `ArcaNineTestSupport`. Static XCFramework
distribution (`RM7`) is `tested`; see
`briefs/21-10-2026-pre-swiftui-library-remediation.md`.

## 1. Slice A — IDs and canonical values

Deliver:

- `DocumentId`, `ScopeId`, `ActorId`, `TransactionId`, `ChangeId`;
- `ActorClock`, `OperationId`, `AtomId`;
- lexicographic ordering and fixed-width parsing;
- canonical component value enum without floats;
- resource-limit configuration.

Tests:

- exact ordering of IDs;
- rejected wrong lengths;
- operation ID derivation from operation array index;
- actor sequence overflow.

Gate: types compile on native and WASM targets with identical test fixtures.

## 2. Slice B — strict deterministic CBOR

Implement only the schema subset needed by `ChangeBody` and RText operations.

Required decoder behavior:

- reject indefinite lengths;
- reject non-shortest integers;
- reject duplicate map keys;
- reject incorrectly ordered map keys;
- reject floats;
- reject invalid UTF-8 text strings;
- preserve byte strings exactly;
- enforce nesting and allocation limits before allocation.

Gate: encode → decode → encode is byte-identical, and malformed canonicality fixtures fail.

## 3. Slice C — change construction and graph

Deliver:

- actor counter reservation;
- change builder;
- SHA-256 domain-separated `ChangeId`;
- dependency validation;
- pending queue keyed by missing dependencies;
- actor-prefix version map;
- frontier maintenance;
- duplicate and fork handling;
- deterministic reference replay iterator.

Initial in-memory structures:

```text
changes_by_id
change_by_actor_clock
children_by_dependency
pending_missing_count
waiting_by_dependency
actor_max
heads
```

Gate: every case in `replication-v1-cases.json` passes.

## 4. Slice D — RText reference model

Implement a deliberately simple logical model first, even if it is not yet memory efficient:

```text
LogicalNode {
  AtomId
  origins
  parent
  side
  deleted
}
```

Use this model to validate FugueMax ordering and semantic vectors.

Do **not** optimize until the reference model passes every delivery permutation.

Gate: text vectors pass with the same visible text and canonical state hash.

## 5. Slice E — run-compressed RText index

Build the production physical model behind the same trait:

```rust
trait TextState {
    fn apply_insert_run(...);
    fn apply_delete_atoms(...);
    fn anchor_at(...);
    fn resolve_anchor(...);
    fn visible_text(...);
    fn canonical_model(...);
}
```

Recommended structures:

- immutable run table keyed by `OperationId`;
- origin-child indexes;
- B-tree or rope of visible/tombstoned segments;
- subtree caches for UTF-8, UTF-16 and scalar lengths;
- atom-to-segment lookup;
- redirect table for future compaction.

Run the reference and optimized models side by side under randomized traces.

Gate:

```text
reference canonical state == optimized canonical state
```

for every generated trace.

## 6. Slice F — anchors and marks

Deliver:

- gap anchors;
- before/after-concurrent resolution;
- fixed and expanding mark spans;
- single-cardinality mark projection;
- incremental affected-range calculation.

Gate: anchor and mark vectors pass under reordered delivery.

## 7. Slice G — transactions and patches

Deliver:

- command validation;
- atomic lowering to operations;
- local commit without network wait;
- immutable snapshots;
- UTF-16 renderer patches;
- no patches on failed transactions.

Gate: a 100k-scalar scope receives a normal local insertion without full text reconstruction or full renderer replacement.

## 8. Slice H — snapshot and recovery

Deliver:

- canonical snapshot encoder;
- actor version plus heads;
- RText runs, deletion intervals, marks and anchor metadata;
- checksum verification;
- snapshot plus tail loading;
- compare-and-swap generation metadata.

Gate: full replay and snapshot-plus-tail yield identical canonical state hashes.

## 9. Only then: relay and providers

The relay can begin once the in-process model is correct.

First relay path:

```text
WebSocket frame
  -> canonical change validation
  -> authorization
  -> durable append
  -> Durable ack
  -> fan-out
```

First providers:

1. memory;
2. append-only filesystem;
3. PostgreSQL.

All providers run the same conformance suite.

Current implementation note: `MemoryProvider`, `FileSystemProvider`, and
`PostgresProvider` (with pure-Rust `rustls` TLS negotiation and explicit schema
installation) implement `DurableDocumentStore` alongside `AnyProvider`.
`arcanine-relay` exposes all three via `--provider memory|filesystem|postgres`
and supports `sync-protocol-frame` v4 delta and snapshot-plus-tail catch-up
(tags `3, 4, 6, 7`) plus the thin-client backend API and scope
sealing/lineage/reapply-plan continuation (tags `14..=25`).
PostgreSQL tests run against `ARCANINE_TEST_DATABASE_URL` so hosted storage is
verified with a real database without changing relay semantics.

## 10. First native editor integration

The editor consumes:

- immutable snapshots;
- text anchors;
- UTF-16 patches;
- selection remapping;
- transaction metadata.

The native surface owns:

- IME composition;
- shaping and layout;
- accessibility;
- grapheme navigation;
- virtualization;
- platform selection behavior.

Current implementation note: `apps/ArcaNineDemo` is the first native macOS
surface. It contains a SwiftUI replay cockpit over the real Rust protocol
debugger and a two-replica collaborative editor studio built on
`connectors/swiftui`, with IME composition, grapheme navigation, anchored
selection remapping and incremental UTF-16 patch rendering over a live
`arcanine-relay`. Block-tree rendering in the demo UI, virtualization, and
accessibility review remain open.

## 11. Official connectors

Official connectors are distribution surfaces over the runtime and relay
contracts; they do not own document semantics, merge behavior or low-level
replicated operations.

Supported topologies and connector families:

- Swift (`swift-tools-version: 6.2`, `macOS 26.0 / iOS 26.0`): pure-Swift
  `ArcaNineClient` (`ArcaThinClient` with `snapshotEvents()`,
  `ArcaReapplyPlanCodec`, and `@Observable` `ArcaThinDocumentStore` over
  `sync-protocol-frame` v4 tags `14..=25`), `ArcaNineSwiftUI` (over `native-abi`
  `1.2` static 3-slice `CArcaNineFFI.xcframework` and tags `1..=13` plus
  `21..=25`, with Swift 6 off-main-thread `ArcaEngineExecutor`/`ArcaDocumentActor`,
  `@Observable` per-block state adapters, anchor-safe successor reapply
  execution, AppKit + UIKit text/input editors, and `UndoManager` grouping), and
  `ArcaNineTestSupport`.
- TypeScript: WASM-free `@arcanine/collab/client` (`ArcaThinClient` over tags
  `14..=25`) and embedded `@arcanine/collab` over `collab-wasm` and tags
  `1..=13` plus `21..=25`.
- React: WASM-free `@arcanine/react/client` (`ArcaThinReactStore`,
  `ArcaThinDocumentProvider`, and thin hooks) and embedded `@arcanine/react`
  (`ArcaReactStore`, `ArcaRuntimeProvider`, hooks, and renderer helpers) built
  on `@arcanine/collab`.
- WinUI 3: Windows native connector over the C ABI, with dispatcher-safe
  bindings for snapshots, patches, commands and input integration.

Each embedded connector MUST consume the same conformance vectors as Rust, C ABI
and WASM where applicable, and thin clients consume the canonical wire, host
command, read-view, and patch-list contracts. A connector MUST NOT expose APIs
that let application code emit low-level replicated operations directly.

## Recommended first issues

```text
CORE-001 fixed-width IDs
CORE-002 strict CBOR reader
CORE-003 strict CBOR writer
CORE-004 ChangeBody hash
CORE-005 actor counter store
HIST-001 pending DAG
HIST-002 frontier/version
HIST-003 actor fork recovery
TEXT-001 logical atom tree
TEXT-002 InsertRun placement
TEXT-003 FugueMax sibling order
TEXT-004 DeleteAtoms
TEXT-005 gap anchors
TEXT-006 UTF index caches
TEST-001 abstract vector runner
TEST-002 delivery permutation runner
TEST-003 reference-vs-optimized differential harness
```

## Anti-goals for the first coding pass

- WebSocket transport;
- PostgreSQL schemas;
- component plugins;
- charts;
- native rendering polish;
- official SwiftUI, TypeScript, React or WinUI 3 connector packages;
- range relocation between text objects;
- compaction that destroys history;
- clever memory optimization before the reference model is correct.
