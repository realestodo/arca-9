# Milestones

## M0 — Contracts frozen enough to code

Status: complete for the pre-release single contract (`ADR-0021`)

- [x] Stable core ID hierarchy: actor clock, operation ID, run ID, atom ID, and `OperationId`-derived `ComponentId`, `TextId`, and `CommentId` (`ADR-0022`).
- [x] Deterministic CBOR profile.
- [x] SHA-256 canonical hashing rules.
- [x] Change DAG and version summary.
- [x] RText insertion ordering, deletion, inline void atoms, closed mark catalog, and anchor semantics (`ADR-0024`).
- [x] Initial abstract conformance vectors and independent Python golden oracle (`tools/oracle/verify.py`).
- [x] Repository license intent recorded as SPDX `MIT`.
- [x] Official connector families recorded: SwiftUI, TypeScript, React and WinUI 3.
- [x] Freeze initial `RRegister`, `RMap`, and `RMoveList` operation payloads (`ADR-0018`, `ADR-0022`, `ADR-0023`: opcodes `128..=131`, causal antichain `profile_state`/`profile_map` registers, and placement reducer).
- [x] Choose reference native demo platform: SwiftUI on macOS, followed by WinUI 3.

## M1 — Local runtime

Status: complete (`tested`)

- One-process document runtime.
- Strict deterministic CBOR codec.
- Change creation, validation and canonical hashing.
- Transactions and patches.
- Run-oriented RText storage.
- Paragraphs, headings and comments.
- Snapshot round-trip.

Gate: all single-replica abstract text vectors pass and canonical snapshots are byte stable.

Current proof: `collab-codec`, `collab-types`, `collab-history`, `collab-text`,
`collab-snapshot`, and `collab-runtime` pass every workspace test, adversarial
fuzz seed, and independent Python golden oracle check (`tools/oracle/verify.py`),
with byte-stable canonical snapshots (`change-body` 2, `canonical-state` 4,
`snapshot-blob` 4) and `120` seeded RText differential histories.

## M2 — Two-replica collaboration

Status: complete (`tested`)

- Change exchange over loopback.
- Offline and reordered delivery.
- Non-interleaving text vectors.
- Anchor mapping.
- Actor-fork recovery test.

Gate: every delivery permutation produces the same canonical state hash.

Current proof: `collab-conformance` and all six surfaces driven by
`tools/run_conformance_vectors.py` converge with identical `KernelStateHash`
digests across all `29` F1 vectors (`connector-digests-v1.json`), all `54`
`block-kernel-v4` items (`block-kernel-v4-goldens.json`), and all `49`
`catalog-parity-v1` multi-actor families (`618` `N!` delivery permutations),
including actor-fork quarantine and recovery.

## M3 — Relay and providers

Status: in progress

- WebSocket relay.
- Durable acknowledgements.
- Memory, filesystem and PostgreSQL providers.
- Restart recovery.

Gate: a relay restart never loses a durably acknowledged change.

Current proof: `collab-relay` provides the transport-independent durable room
(with delta and snapshot-plus-tail catch-up plus thin-session host-command,
read, per-session undo/redo, and `ADR-0026` sealed-scope/lineage/reapply
handling), `collab-ws` wraps it with `sync-protocol-frame` v4 WebSocket frames
(tags `1..=25`) in both single-room and `--multi-room` (`MultiRoomWebSocketRelay`)
modes, and `arcanine-relay` exposes `--provider memory|filesystem|postgres`
(`rustls` TLS, snapshot cadence and retention, and catch-up thresholds). Memory,
filesystem, and PostgreSQL-compatible providers are implemented and tested;
PostgreSQL integration tests run against `ARCANINE_TEST_DATABASE_URL`.
Authentication and authorization (`SPEC-008`/`SPEC-013`) remain open.

## M4 — Typed components

Status: complete (`tested`)

- Dataset.
- Table view.
- Chart view.
- Shared source references.
- Component comments.

Gate: one dataset edit updates table and chart projections on two replicas.

Current proof: the 24-definition Plate-parity official registry
(`schemas/component-registry-official.json`, `ADR-0023`) ships `core.dataset@1`
(`core.dataset.v3`), `core.table-view@1`, and `core.chart-view@1`
(`core.derived-view.v1`) alongside generic blocks and dynamic operation `131`
appends (`ADR-0022`), with `TableProjection v1`, `ChartProjection v1`, shared
`strong_local` references, and multi-actor comment threads verified across all
49 `catalog-parity-v1` families (`618` permutations) on all six surfaces and in
`tools/oracle/verify.py`.

## M5 — Hackathon demo

Status: in progress

- Polished native client.
- Second replica/protocol debugger.
- Provider switch.
- AI actor transaction and selective undo.
- Recorded deterministic test replay behind every demo step.

Current proof: `collab-debugger` runs a deterministic protocol-debugger replay
for every SPEC-015 demo action over the real runtime, relay, memory provider and
filesystem provider, and it can include PostgreSQL parity when
`ARCANINE_TEST_DATABASE_URL` is set. `collab-ws` and `arcanine-relay` provide
`sync-protocol-frame` v4 WebSocket sync, late-joiner and reconnect catch-up,
ephemeral presence, durable providers, and the thin-client backend API.
`collab-ffi` exposes the `58`-export Native C ABI v1.2 (`13` structs, `5`
capability flags, including generic host commands, `arca_runtime_read`, R0
projection patch batches, non-exclusive reads, and session undo/redo).
`arcanine-stress` and `arcanine-contract-bench` provide deterministic
runtime/snapshot/relay and contract-cost harnesses. `apps/ArcaNineDemo` adds a
SwiftUI replay cockpit and a two-replica collaborative editor studio over
`connectors/swiftui` and `arcanine-relay`. Full 24-block rendering in the demo
UI remains open before this milestone is complete.

## M6 — Post-hackathon hardening

- Full tree move semantics.
- Cross-container text split/merge design.
- Scope-level partial sync.
- Retention and causal stability.
- Security review.
- SDK generation and stable wire version.
- Official connector preview for SwiftUI, TypeScript, React and WinUI 3.

Current proof: `58`-export Native C ABI v1.2 (`13` structs) is implemented and
tested through `collab-ffi` and C11/C++17 consumers under ASan/UBSan;
`collab-wasm` has full v1.2 parity on Node, browser ESM, and Web Worker targets
(`ArcaWorkerRuntimeClient`, `ArcaBrowserWorkerClient`); the 24-definition
Plate-parity component catalog and `RMoveList`/`RTree` placement (`ADR-0018`,
`ADR-0022`, `ADR-0023`) are live across all bindings; static 3-slice
`CArcaNineFFI.xcframework` packaging (`RM7`, `macOS 26.0 / iOS 26.0`, AppKit +
UIKit editors, Swift 6 off-main actor, `@Observable` per-block projections,
`UndoManager`, and `ArcaNineTestSupport`) is `tested`; and both client
topologies ship with live `arcanine-relay` tests: WASM-free
`@arcanine/collab/client` + `@arcanine/react/client` and pure-Swift
`ArcaNineClient` (`macOS 26.0 / iOS 26.0`, zero FFI linkage) alongside embedded
`@arcanine/collab`, `@arcanine/react`, and `ArcaNineSwiftUI` (all six surfaces
passing all three conformance suites: `29` F1 vectors, `54` `block-kernel-v4`
items, and `49` `catalog-parity-v1` families / `618` permutations, plus
automatic catch-up and `B-5` resynchronization). Relay
authentication/authorization and WinUI 3 (awaiting a Windows runner) remain
open.
