# Arca-9

**Arca-9** (`v0.1.0-alpha.11`) is a deterministic, provider-agnostic,
native-first collaborative backoffice engine paired with lightweight native and
web clients so humans and AI agents collaborate over one canonical document
graph.

The product is not "an editor with realtime added". It is a collaboration
kernel with official native and web integrators. Text is the most optimized
primitive; tables, charts, media, callouts, custom app-defined blocks, and
future components compose from typed replicated primitives and
component-specific semantics.

- **Start here:** [`docs/getting-started.md`](docs/getting-started.md) —
  complete end-to-end guide for `arca9-relay`, Docker deployment, Swift
  (`Arca9SwiftUI` / `Arca9Client`), TypeScript & React (`@arca9/collab` /
  `@arca9/react` / `@arca9/react/blocks`), custom `131` blocks, and AI agents.
- **Release notes:** [`CHANGELOG.md`](CHANGELOG.md)
- **Container deployment:** [`deploy/Dockerfile.relay`](deploy/Dockerfile.relay)
- **Authentication:** [`docs/auth-room-tickets.md`](docs/auth-room-tickets.md)
- **ARM64 builds & PostgreSQL poolers:** [`docs/arm64-builds.md`](docs/arm64-builds.md)
- **CI & local verification:** [`docs/ci.md`](docs/ci.md)

## Project status

Arca-9 `0.1.0-alpha.11` is built on a single current contract (`ADR-0021`):
`change-body` `2`, `canonical-state` `4`, `snapshot-blob` `4`,
`sync-protocol-frame` `4`, and `native-abi` `1.3` (`87` exports, `17` structs,
`6` capability flags, including `arca_runtime_transact_host_command`,
`arca_runtime_read`, deferred-hash chunked commits and tombstones, principal
attribution, exact budget reports, non-exclusive `RwLock` reads, R0 projection
patch batches, and session undo/redo). Post-release `ADR-0012` contract
compatibility policy is reinstated (`ADR-0021` §7).

Implemented today:

- **Collaborative presence.** Share anchored carets and selections across
  web and Apple clients. React and SwiftUI render peer labels, ranges,
  human and agent profiles, and follow controls. Presence is opt-in and
  stays out of snapshots and undo. See the
  [integration guide](docs/getting-started.md#collaborative-presence).
- **Word-level typing delivery.** Embedded web and Apple sessions send typed
  text word by word by default, and hosts can opt into per-keystroke delivery.
  See [Typing delivery](docs/getting-started.md#typing-delivery).
- **24-definition Plate-parity catalog and manifest-only extensibility.** The
  official registry (`schemas/component-registry-official.json`, `ADR-0023`)
  ships 24 definitions across `core.generic.v1`, `core.dataset.v3`, and
  `core.derived-view.v1`, and apps introduce new profile-compatible block types
  dynamically via operation `131` (`AppendRegistryDefinitions`, `ADR-0022`)
  without core code or artifact-version changes.
- **Two supported client topologies over `arca9-relay`:**
  1. **Backend API + thin clients:**
     `arca9-relay` hosts `DocumentRuntime` rooms over `memory`, `filesystem`,
     or `postgres` providers and exposes room-assigned actors, isolated
     per-session undo/redo stacks, canonical read views (`ReadRequest` /
     `ReadResponse`), host-command and reapply-plan execution (`CommandRequest` /
     `CommandResponse`), sealed-document and clean-genesis successor continuation
     (`SealRequest`, `LineageRequest`, `ScopeLineage`, `PlanReapplyRequest`,
     `PlanReapplyResponse`, `ADR-0026`), and incremental `PatchPush` fan-out to
     WASM-free `@arca9/collab/client` + `@arca9/react/client` +
     `@arca9/react/blocks` and pure-Swift `Arca9Client` (`macOS 26.0 /
     iOS 26.0`, `swift-tools-version: 6.2`, zero `CArca9FFI` linkage).
  2. **Embedded runtime connectors:**
     `@arca9/collab` and `@arca9/react` over `collab-wasm`, and `Arca9SwiftUI`
     over the static 3-slice `CArca9FFI.xcframework` (`macOS 26.0 / iOS 26.0`,
     `apple-a12` LSE codegen), with automatic delta and snapshot-plus-tail
     catch-up (tags `3, 4, 6, 7`), quiescent `state_hash` verification, rule
     `B-5` `resynchronizeFromRoom` recovery, full 24-block SwiftUI & React view
     libraries (`ArcaDocumentView`), and sealed-scope lineage plus anchor-safe
     `successor-reapply-plan` continuation (`ADR-0026`), all verified across all
     6 surfaces against all three conformance suites (`29` F1 digests in
     `connector-digests-v1.json`, `54` `block-kernel-v4` items, and `51`
     `catalog-parity-v1` multi-actor families / `648` permutations).
- **Provider-agnostic Room Ticket authentication and authorization (`SPEC-013` v1):**
  `collab-ws` and `arca9-relay` verify compact `EdDSA` (Ed25519) and `HS256`
  JWT Room Tickets over dual WebSocket upgrade carriers (`Authorization: Bearer`
  for native/server clients; `Sec-WebSocket-Protocol: arcanine.v4,
  arcanine.ticket.<jwt>` for browsers, echoing only `arcanine.v4`), enforce
  `(document_id, scope_id)` binding before room materialization, and authorize
  `read`, `write`, comment-only (`comment`), `seal`, and `presence` operations
  across all official TypeScript, React, and Swift connectors. See
  [`docs/auth-room-tickets.md`](docs/auth-room-tickets.md).
- **Reference utilities:** `apps/Arca9Utility` (`Arca-9 Utility.app`, macOS 26
  SwiftUI app with Liquid Glass `AppIcon.icon`, `arca9-replay` cockpit, and
  two-replica collaborative studio) and `apps/Arca9WebUtility` (`Arca-9 Web
  Utility`, zero-bundler Node ESM React 24-block studio).

Explicitly reserved or open items:

- **Single-node relay only and no multicore relay claim.**
  `arca9-relay` supports single-room mode and single-process `--multi-room`
  routing (`MultiRoomWebSocketRelay`), while distributed multi-node writer leases
  remain future work and published benchmarks are single-threaded and single-room
  (`docs/performance.md`).
- **No cross-architecture performance claim.** Correctness and canonical hash
  identity run across x86_64 Linux, ARM64 Linux, and ARM64 macOS in CI; paired
  cross-ISA benchmark campaigns have not been run.
- **Off the current release critical path:** the WinUI 3 connector (`F5`, open
  contribution opportunity awaiting a Windows runner).
- **Future security extensions (`SPEC-013`):** optional actor signatures on
  changes and component-specific authorization policy hooks remain future work.
- **Wire-stable alpha identifiers:** Internal wire and header identifiers
  (`arcanine.v4`, `arcanine.ticket.`, `arcanine+jwt`, `arcanine_ffi.h`,
  `arcanine-stress`, `arcanine-contract-bench`, `ARCANINE_DATABASE_URL`,
  `ARCANINE_RELAY_BIN`, `ARCANINE_TEST_DATABASE_URL`, and
  `ARCANINE_RELAY_LISTENING`) remain stable in `0.1.0-alpha.*` to preserve
  frozen canonical contracts and golden vectors.

## Security

`collab-ws` and `arca9-relay` implement **`SPEC-013` v1 Room Ticket JWT
authentication and per-operation authorization** (Ed25519 `EdDSA` and `HS256`,
dual WebSocket upgrade carriers, keyring `kid` rotation, pre-room-materialization
`(document_id, scope_id)` verification, and per-frame `read` / `write` /
`comment` / `seal` / `presence` enforcement). Because credentials travel on the
WebSocket HTTP upgrade rather than inside `ClientHello` / `ClientOpen` CBOR
payloads, `sync-protocol-frame` v4 (`SPEC-007`) stays unchanged.

Deployment posture:

- **Production:** Always run `arca9-relay` with `--require-auth` and a
  verification key source (`--auth-keyring-file`, `--auth-ed25519-pubkey-env`,
  `--auth-ed25519-pubkey`, or `--auth-hs256-secret-env`), and terminate TLS
  (`wss://`) at a reverse proxy or ingress in front of `arca9-relay`
  (`arca9-relay` itself speaks plain `ws://`). See
  [`docs/auth-room-tickets.md`](docs/auth-room-tickets.md) and
  [`specs/013-security-authz.md`](specs/013-security-authz.md).
- **Local / dev default:** When neither `--require-auth` nor any auth key
  source is configured, `arca9-relay` runs in unauthenticated mode; do not
  expose an unauthenticated relay outside loopback or a trusted, isolated
  development network.

## License

Arca-9 is licensed under the MIT License (`SPDX: MIT`), Copyright (c) 2026
Francisco Ávila. See [`LICENSE`](LICENSE) for the full text.

The root `LICENSE` file and the Cargo and npm package manifests use the `MIT`
SPDX identifier. There is no standard SPDX identifier named `MIT-2.0` or
"MIT 2.0"; any move to Apache License 2.0 MUST be recorded explicitly as
`Apache-2.0`.

## Core thesis

```text
Embedded Client (SwiftUI / TS / React)     Thin Client (Arca9Client / @arca9/*/client)
  ↓ commands / patches / reads               ↓ sync-protocol-frame v4
Local Collaborative Document Runtime        │
  ↓ sync-protocol-frame v4                   │
  └──────────────────────┬──────────────────┘
                         ↓
          Sync Relay (arca9-relay / collab-ws)
                         ↓ narrow provider contracts
   Postgres / Supavisor / filesystem / memory / custom provider
```

Providers store bytes and identity records. They do not define merge behavior, anchors, comments, transactions or component semantics.

## Accepted v1 baseline

The following decisions are frozen enough to begin the reference implementation:

- Per-scope immutable change DAG.
- Contiguous actor sequences and operation IDs derived from actor clock.
- Version summaries containing actor-prefix maxima and frontier heads.
- Deterministic CBOR with strict canonical validation.
- SHA-256 domain-separated change and state IDs.
- RText implemented as run-compressed FugueMax-equivalent logical ordering.
- Exact observed-atom deletion semantics.
- Durable gap anchors with explicit before/after-concurrent association.
- Inline marks stored as external immutable spans.
- Layered contract authority with independent versions for change bodies,
  canonical state, snapshots, protocol frames, patch lists, standalone anchor
  blobs and the native ABI.
- Durable authoring sessions with atomic actor-counter/outbox reservation and
  explicit local, locally durable and remotely durable states.

See `specs/002-replication-model.md`, `specs/005-text-engine.md`,
`specs/016-authoring-sessions.md`, ADR-0007 through ADR-0009, ADR-0012 and
ADR-0014.

## Repository map

- `specs/`: normative behavior of the runtime.
- `api/`: language-neutral public API sketches.
- `runtime/`: Rust reference implementation crates (`0.1.0-alpha.11`) for codec,
  history, runtime, durable authoring, snapshots, text, conformance,
  memory/filesystem/PostgreSQL providers, transport-independent relay room,
  native C ABI, WebAssembly binding, deterministic replay debugger
  (`arca9-replay`), WebSocket relay transport, and the `arca9-relay` server
  binary.
- `deploy/`: container deployment files including
  [`deploy/Dockerfile.relay`](deploy/Dockerfile.relay) (multi-stage ARM64-ready
  `arca9-relay` image).
- `apps/Arca9Utility`: SwiftUI macOS 26 utility app (`Arca-9 Utility.app`) with
  the Liquid Glass `AppIcon.icon`, the replay cockpit running the real
  `arca9-replay` binary, and the two-replica collaborative editor studio syncing
  through a bundled `arca9-relay` over `Arca9SwiftUI`.
- `apps/Arca9WebUtility`: zero-bundler Node ESM web utility (`Arca-9 Web
  Utility`) rendering all 24 official blocks and custom `131` blocks over
  `@arca9/react/blocks` and `@arca9/collab`.
- `connectors/`: official language and UI-framework connectors:
  `connectors/swiftui` (`Arca9Client` pure-Swift thin client, `Arca9SwiftUI`
  over the static 3-slice `CArca9FFI.xcframework` with the 24-block SwiftUI
  library, and `Arca9TestSupport`, targeting `macOS 26.0 / iOS 26.0` under
  `swift-tools-version: 6.2`), `connectors/typescript` (`@arca9/collab/client`
  WASM-free thin client and `@arca9/collab` over the generated WebAssembly
  binding), and `connectors/react` (`@arca9/react/client` WASM-free React
  store/hooks, `@arca9/react/blocks` WASM-free 24-block library, and
  `@arca9/react` over the embedded runtime).
- `schemas/`: machine-readable wire, ABI, component, release-export, and
  provider schemas (`wire-protocol.cddl`, `contract-versions.json`,
  `native-abi-v1.json`, `component-registry-official.json`,
  `component-catalog.json`, `component-catalog.schema.json`,
  `component-manifest.schema.json`, `provider-manifest.schema.json`, and
  `release-export-manifest.json`).
- `adrs/`: architectural decisions and rationale.
- `tests/conformance/`: provider, replica and semantic vector requirements.
- `docs/getting-started.md`: complete Arca-9 `v0.1.0-alpha.11` usage guide
  covering relay setup, Docker, Swift, TypeScript/React, custom `131` blocks,
  and AI agents.
- `docs/auth-room-tickets.md`: provider-agnostic `SPEC-013` Room Ticket JWT v1
  integration guide covering relay flags, keyring rotation, WebCrypto minting,
  and TypeScript/React/Swift connector usage.
- `docs/ci.md`: required CI matrix, PostgreSQL positive-evidence gate,
  cross-connector conformance gate and retained failure diagnostics.
- `docs/arm64-builds.md`: Apple Silicon / iOS 26 (`apple-a12`) XCFramework
  codegen profiles, Linux ARM64 server `RUSTFLAGS` recipes, PostgreSQL pooler
  behavior, and cross-architecture determinism rules.
- `CHANGELOG.md`: release changelog starting at `v0.1.0-alpha.1`.
- `briefs/`: active plans with requirements, decisions, discoveries and
  timeline status (development repository only; excluded from release exports
  per `schemas/release-export-manifest.json`).
- `templates/`: templates for new specs and ADRs.
- `REFERENCES.md`: primary papers and standards informing decisions.
- `WORKSTREAMS.md`: parallel development plan.
- `MILESTONES.md`: implementation milestones and demo gates.
- `OPEN_QUESTIONS.md`: decisions intentionally not frozen yet.

## Recommended reading order

1. `docs/getting-started.md`
2. `VISION.md`
3. `specs/000-design-principles.md`
4. `specs/001-system-architecture.md`
5. `specs/002-replication-model.md`
6. `adrs/0007-change-dag-and-version-summary.md`
7. `adrs/0012-contract-artifact-authority-and-independent-versioning.md`
8. `specs/005-text-engine.md`
9. `adrs/0008-rtext-v1-fuguemax-runs.md`
10. `specs/003-document-component-model.md`
11. `specs/004-replicated-primitives.md`
12. `specs/006-transactions-commands-patches.md`
13. `specs/007-sync-protocol.md`
14. `specs/009-storage-provider-contract.md`
15. `specs/014-conformance-testing.md`
16. `specs/016-authoring-sessions.md`
17. `specs/015-hackathon-mvp.md`

## Normative language

The words **MUST**, **MUST NOT**, **SHOULD**, **SHOULD NOT** and **MAY** are normative.

## First implementation target

- Core: Rust.
- Native ABI: C-compatible handles and owned buffers.
- Web: WebAssembly binding.
- Official connectors: SwiftUI, TypeScript, React and WinUI 3 (planned).
- Relay: Rust service over WebSocket (`arca9-relay`).
- Initial storage providers: memory, filesystem and PostgreSQL-compatible.
- Reference clients: macOS utility (`apps/Arca9Utility`), web utility
  (`apps/Arca9WebUtility`), and deterministic protocol debugger
  (`arca9-replay`).

## First engineering slice

Implement only this vertical path before components:

```text
strict CBOR codec
  → ChangeBody + ChangeId
  → in-memory change graph
  → RText InsertRun/DeleteAtoms
  → canonical snapshot/hash
  → abstract conformance vectors
```

Do not build the relay until two in-process replicas converge under every vector permutation.

Do not add connector implementation packages until the ABI, WASM, command,
snapshot, patch and event contracts they consume are frozen enough to run
executable conformance coverage. Connector packages MUST be real tested
integrations, not placeholder scaffolds.

## Deterministic demo replay

The Rust workspace includes `collab-debugger`, a protocol-debugger seed that
executes the SPEC-015 demo sequence over the real runtime, relay, and provider
primitives. It is intentionally not a parallel demo engine.

Run it with:

```bash
cargo run --manifest-path runtime/Cargo.toml -p collab-debugger --bin arca9-replay -- /tmp/arca9-replay
```

The replay prints each demo step with state hashes, durable acknowledgement
counts, and fan-out counts. Current provider parity is proven for memory and
filesystem by default; when `ARCANINE_TEST_DATABASE_URL` points to a test
database, the same replay also proves PostgreSQL recovery parity.

## Headless stress harness

`collab-debugger` also includes `arcanine-stress`, a deterministic headless
stress CLI (binary name retained from pre-alpha benchmarks) for checking the
core runtime without a UI client. It drives `DocumentRuntime`, canonical
snapshots, remote apply, `RelayRoom`, and `MemoryProvider` directly, then
reports validation and performance evidence.

Run the text scenario with multiple actors and many committed insertions:

```bash
cargo run --manifest-path runtime/Cargo.toml -p collab-debugger --bin arcanine-stress -- text --actors 8 --changes 50000 --seed 42
```

Run snapshot and relay scenarios with the same seedable harness:

```bash
cargo run --manifest-path runtime/Cargo.toml -p collab-debugger --bin arcanine-stress -- snapshot --changes 2000 --chunk-bytes 128 --seed 42
cargo run --manifest-path runtime/Cargo.toml -p collab-debugger --bin arcanine-stress -- relay --actors 8 --changes 10000 --seed 42
```

Every scenario prints total changes/operations, elapsed milliseconds,
operations per second, commit/apply latency p50/p95/p99, snapshot bytes, visible
text size, and the final canonical state hash. The `relay` scenario adds relay
submit latency and verifies fan-out convergence through `RelayRoom` backed by
`MemoryProvider`.

## Contract benchmark harness

`collab-debugger` also includes `arcanine-contract-bench`, a separate benchmark
for Arca-9 framework contracts that are intentionally broader than raw text
insertion throughput. It runs mixed text, comment anchor, dataset, table/chart
projection, rollback, replay-order convergence, and snapshot restore checks
over the real `DocumentRuntime`.

```bash
cargo run --manifest-path runtime/Cargo.toml -p collab-debugger --bin arcanine-contract-bench -- --actors 8 --rounds 1000 --seed 42
```

The contract benchmark reports committed semantic operations, remote apply
deliveries, accepted and pending changes, rejected rollback probes, replay
permutation latency, snapshot bytes, visible text size, projection sizes, moved
comment range, and the final canonical state hash. Keep `arcanine-stress` for
Yjs-style raw text comparison (the `yjs-text` scenario drives the identical
deterministic trace through a real `yrs` document pair); use
`arcanine-contract-bench` to measure the cost of the runtime guarantees Arca-9
owns.

Published numbers, methodology, the frozen-hash invariant proof, and the
re-run recipe live in [docs/performance.md](docs/performance.md).

## Reference utility apps

Launch the macOS 26 **`Arca-9 Utility`** app (`apps/Arca9Utility`):

```bash
./script/build_and_run.sh --verify
```

The script builds the static 3-slice `CArca9FFI.xcframework` (via
`tools/build_apple_xcframework.py`, with no `libcollab_ffi.dylib` copy),
`arca9-relay`, and `arca9-replay`, compiles the Liquid Glass `AppIcon.icon`,
builds `apps/Arca9Utility`, stages `dist/Arca-9 Utility.app`, copies the replay
helper and relay binary into `Contents/Resources`, launches the app, and
verifies that the process starts.

Launch **`Arca-9 Web Utility`** (`apps/Arca9WebUtility`) after building
`@arca9/collab` and `@arca9/react`:

```bash
node apps/Arca9WebUtility/server.mjs
```

## WebSocket transport

The Rust workspace includes `collab-ws`, a WebSocket relay transport around
`RelayRoom` implementing `sync-protocol-frame` v4 (tags `1..=48`). For
embedded-runtime replicas, it handles
official-registry and state-profile handshake negotiation (`ClientHello`,
`ServerHello`, `Nack`), delta and multi-chunk snapshot-plus-tail catch-up
(`VersionSummary`, `CatchUpBatch`, `SnapshotStart`, `SnapshotChunk`), change
batches, durable acknowledgements, peer fan-out, ping/pong, close, ephemeral
presence, and scope sealing/lineage/reapply-plan compilation (`SealRequest`,
`LineageRequest`, `ScopeLineage`, `PlanReapplyRequest`, `PlanReapplyResponse`).
For thin clients, it exposes `ClientOpen`, `ServerOpen`,
`CommandRequest` (host commands, reapply-plan execution, plus per-session
undo/redo/group close), `CommandResponse`, `ReadRequest`, `ReadResponse`,
`PatchPush`, and the same sealing/lineage/reapply-plan frames. Both topologies
use `PresenceUpdate` (frame 10). Thin clients use read queries 14 and 15 to
capture and resolve text anchors through `ReadRequest` (frame 18).

The transport does not own merge behavior. Accepted changes and thin-client
commands pass through the shared `RelayRoom` runtime and durable provider before
fan-out. `collab-ws` provides both single-room `WebSocketRelay` and on-demand
`MultiRoomWebSocketRelay` (coalesced cold-room recovery, bounded
`max_loaded_rooms` with idle quiescent room eviction, shared blocking permits,
and `SPEC-013` v1 Room Ticket JWT authentication and per-operation authorization
over `Authorization: Bearer` and `Sec-WebSocket-Protocol`). Distributed
multi-node routing, compression, and metrics remain separate production work.

`arca9-relay` is the server binary over `collab-ws` and `AnyProvider`. It runs
either in single-room mode (`--bind`, `--document-id`, `--scope-id`, recovering
the room at startup) or in multi-room mode (`--multi-room [--max-rooms <N>]`,
recovering `(document_id, scope_id)` rooms on demand up to `max_loaded_rooms`),
supports durable providers via `--provider memory|filesystem|postgres`,
`--data-dir`, `--database-url` (or `ARCANINE_DATABASE_URL`), `--postgres-tls
verify-full|require|prefer|disable`, `--postgres-ca-cert`,
`--postgres-install-schema`, `--postgres-pool-size`, `--blocking-permits`,
`--snapshot-every`, `--snapshot-keep`, `--seal-policy`, and
`--catch-up-threshold-bytes`, supports `SPEC-013` v1 Room Ticket authentication
via `--require-auth`, `--auth-keyring-file`, `--auth-ed25519-pubkey-env`,
`--auth-ed25519-pubkey`, `--auth-hs256-secret-env`, `--auth-issuer`,
`--auth-audience`, and `--auth-clock-skew-secs`, and prints
`ARCANINE_RELAY_LISTENING ws://…` when ready. The connector live-relay tests
locate it through `ARCANINE_RELAY_BIN` or `runtime/target/{debug,release}`.
Build it with:

```bash
cargo build --manifest-path runtime/Cargo.toml --locked -p collab-ws --bin arca9-relay
```

## Native C ABI (v1.3, ADR-0019)

The Rust workspace includes `collab-ffi`, implementing the
[ADR-0019](adrs/0019-native-c-abi-v1-contract.md) **Native C ABI v1 (`1.3`)**
over `DocumentRuntime`, alongside the generated C11/C++17 header
(`runtime/crates/collab-ffi/include/arcanine_ffi.h`, filename kept stable in
alpha and kept synchronized by `tools/generate_native_abi.py`), machine-readable
symbol and layout manifest (`schemas/native-abi-v1.json`), and real C11/C++17
consumer tests under AddressSanitizer and UndefinedBehaviorSanitizer. Its `87`
exports (`17` `#[repr(C)]` structs, `6` capability flags) cover exact-width
scalars, fixed-byte IDs and hashes, move-only owned output buffers, structured
status codes and `ArcaErrorDetail` diagnostics, non-exclusive `RwLock` read
concurrency alongside non-blocking exclusive writes, panic poisoning,
version/capability/layout verification (`arca_abi_layout`), identity getters
(`arca_runtime_document_id`, `arca_runtime_scope_id`, `arca_runtime_actor_id`),
official registry SHA-256, state profiles and registry keys, generic CBOR host
commands (`arca_runtime_transact_host_command`,
`arca_runtime_execute_host_command`) alongside typed text commands, handle-based
and batch transactions, batched `arca_runtime_apply_changes`, R0 projection
patch batches (`arca_runtime_projection_cursor`,
`arca_runtime_projection_snapshot`,
`arca_runtime_transact_projected_host_command`,
`arca_runtime_apply_changes_projected`, `arca_validate_patch_batch`), session
undo/redo (`arca_runtime_can_undo`, `arca_runtime_can_redo`,
`arca_runtime_close_undo_group`, `arca_runtime_undo`, `arca_runtime_redo`)
alongside legacy per-change insertion undo, text anchors, `patch-list` v1 UTF-16
patches, canonical CBOR reads (`arca_runtime_read`), text-block order and
table/chart projections, canonical change apply, and snapshot export/restore.

The ABI preserves the semantic-command boundary and canonical byte contract.
`connectors/swiftui` consumes it through the static 3-slice
`CArca9FFI.xcframework`; its staged copy of the header
(`connectors/swiftui/include/arcanine_ffi.h`) must stay byte-identical to the
runtime header, which `tools/validate_repo.py` and
`tools/generate_native_abi.py --check` enforce. Block placement and generic
component commands arrive as host commands, and a host reads the block tree,
fields, texts with marks and inline atoms, and comments through
`arca_runtime_read` (one canonical CBOR read query in, the canonical CBOR of
its view out).

## WebAssembly Binding (ADR-0020 / WASM0)

The Rust workspace includes `collab-wasm`, a `wasm-bindgen` surface over
`DocumentRuntime`. The WASM binding reports ABI `1.2` and capability mask
`0x000000E5`. Both WASM and native ABI `1.3` builds in alpha.9 support the
new anchor read queries. The WASM binding exposes
`abiVersion` / `checkAbiVersion` / `abiCapabilities` / `abiLayout`, runtime
construction, snapshot restore, identity getters (`documentIdHex`, `scopeIdHex`,
`actorIdHex`), generic CBOR host commands (`transactHostCommand`,
`executeHostCommand`) alongside typed text commands, handle-based and batch
transactions, batched `applyChanges`, R0 projection cursors, snapshots, and
revisioned patch batches (`projectionCursor`, `projectionSnapshot`,
`transactProjectedHostCommand`, `applyChangesProjected`, `validatePatchBatch`),
session undo/redo (`canUndo`, `canRedo`, `closeUndoGroup`, `undo`, `redo`)
alongside legacy per-change insertion undo, text anchors, `patch-list` v1 UTF-16
patches, canonical CBOR reads (`read`, `registryKeys`, `stateProfiles`),
text-block order and table/chart projections, canonical change application,
snapshot export, offline scope sealing, clean-genesis successor seeding, and
`successor-reapply-plan` compilation and application (`ADR-0026`), plus state
hash and visible text reads using canonical hex IDs and owned byte outputs. Like
every binding, it constructs and restores the Block Kernel runtime, the only
document model (ADR-0021), and exposes the official registry SHA-256 used in the
sync handshake.

Per [ADR-0020](adrs/0020-wasm-runtime-and-worker-harness-contract.md) (`WASM0`),
`tools/build_wasm_node_package.sh` builds `collab-wasm` once for
`wasm32-unknown-unknown` and emits both `--target nodejs`
(`connectors/typescript/generated/`) and `--target web`
(`connectors/typescript/generated/web/`), consumed by Node CJS, browser ESM,
`ArcaWorkerRuntimeClient`, and `ArcaBrowserWorkerClient`.

## SwiftUI Connector

The repository includes `connectors/swiftui` (`swift-tools-version: 6.2`,
targeting `macOS 26.0` and `iOS 26.0`), a Swift package declaring three library
products:

- **`Arca9Client`** (`macOS 26.0` / `iOS 26.0`, Foundation + CryptoKit +
  Observation only, zero `CArca9FFI` linkage): pure-Swift `ArcaThinClient`
  (`snapshotEvents()`, `patchEvents()`, scope sealing, lineage queries,
  refused-command retention, and `successor-reapply-plan`
  compilation/execution), `@Observable` `@MainActor` `ArcaThinDocumentStore`,
  `ArcaWireFrame` (`sync-protocol-frame` v4 tags `1..=48`),
  `ArcaHostCommandCodec`, `ArcaReapplyPlanCodec`, `ArcaCborCodec`,
  `ArcaReadCodec`, `ArcaRoomTicket`, and typed read/patch models for speaking
  directly to `arca9-relay` without shipping a native Rust library.
- **`Arca9SwiftUI`** (`macOS 26.0` / `iOS 26.0`, statically linked against
  the 3-slice `CArca9FFI.xcframework` + `Arca9Client`, zero `dlopen` /
  `loader.c` / `ARCANINE_FFI_LIB_PATH`): typed C-ABI v1.3 wrappers
  (`ArcaRuntimeHandle`), Swift 6 off-main-thread `ArcaEngineExecutor` and
  `ArcaDocumentActor`, `@MainActor` `ArcaObservableDocument` and per-block
  `@Observable` projections with anchored selection, comment-range remapping,
  and anchor-safe `applyReapplyPlan` execution, UTF-16 and grapheme input
  bridges, AppKit and UIKit/iOS editors (`ArcaNativeTextEditor`) rendering all
  14 official marks, 4 inline atom kinds, and real comment threads with native
  `UndoManager` grouping, the 24-block SwiftUI library (`ArcaDocumentView`,
  `ArcaBlockNodeView`, `ArcaBlockRendererRegistry`), the `sync-protocol-frame`
  v4 WebSocket sync client (`ArcaRelaySyncSession` with automatic delta and
  snapshot-plus-tail catch-up, quiescent `stateHash` checks,
  `resynchronizeFromRoom` rejected-change retention, and live `sealDocument` /
  `queryLineage` / `planRejectedChangesReapplication`), and the conformance
  runner covering all three suites (`29` F1 + `54` `block-kernel-v4` + `51`
  `catalog-parity-v1` / `648` permutations).
- **`Arca9TestSupport`** (`macOS 26.0` / `iOS 26.0`): deterministic test
  fixtures and in-process harness helpers shared by connector and app test
  suites.

Test the pure-Swift thin client without building or linking FFI:

```bash
swift test --package-path connectors/swiftui --filter Arca9ClientTests
```

Build the static 3-slice `CArca9FFI.xcframework` (`macos-arm64`, `ios-arm64`,
and `ios-arm64-simulator` at `minos 26.0`) and `arca9-relay`, then run the
full package tests:

```bash
python3 tools/build_apple_xcframework.py
python3 tools/build_apple_xcframework.py --check --check-lse
cargo build --manifest-path runtime/Cargo.toml --locked -p collab-ws --bin arca9-relay
swift test --package-path connectors/swiftui
```

## TypeScript Connector

The repository includes `connectors/typescript` (`@arca9/collab`), providing
both topologies:

- **`@arca9/collab/client`** (`dist/thin_client.js` and self-contained
  `dist/client.bundle.mjs`, zero WASM dependency): `ArcaThinClient` (including
  scope sealing, lineage queries, refused-command retention, and
  `successor-reapply-plan` compilation/execution), canonical CBOR codec (`Cbor`,
  `encodeCborValue`, `decodeCborRoot`), `sync-protocol-frame` v4 frame codec
  (`encodeWireFrame`, `decodeWireFrame`), `host-command` and `reapply_plan`
  codecs (`encodeHostStep`, `encodeHostTransaction`,
  `encodeSuccessorReapplyPlan`, `decodeSuccessorReapplyPlan`), typed read/patch
  codecs (`encodeReadQuery`, `decodePatchListV1`), and the Plate.js v53 JSON
  `<->` Arca-9 bridge (`manifestJsonToCborValue`, `flattenClassicPlateLists`,
  `nestClassicPlateLists`, `importPlateDocumentToThinClient`,
  `exportThinClientToPlateDocument`, plus `CustomPlateBlockAdapter` manifest-131
  extensibility) over `sync-protocol-frame` v4.
- **`@arca9/collab`** (Node CJS, browser ESM, Web Worker, and
  `dist/browser.bundle.mjs` + `dist/collab_wasm_bg.wasm`): typed WASM runtime
  facade (`ArcaRuntime`, `ArcaWebRuntimeHost`, `ArcaWorkerRuntimeClient`,
  `ArcaBrowserWorkerClient`), reactive document session (`ArcaDocumentSession`,
  `ArcaTextBridge`, `IMECompositionState`, offline `sealDocument` /
  `seedSuccessor` / `applyReapplyPlan`), incremental `patch-list` v1 UTF-16
  stream, `text-anchor-v1` selection remapping, and `sync-protocol-frame` v4
  `ArcaRelaySyncSession` (automatic delta and snapshot-plus-tail catch-up,
  opt-in automatic reconnection with backoff, jitter and ticket refresh
  (`autoReconnect`, `refreshAndReconnect`), quiescent `stateHashHex`
  verification, `resynchronizeFromRoom` rejected-change retention, and live
  `sealDocument` / `queryLineage` /
  `planRejectedChangesReapplication`).

Run it with:

```bash
cd connectors/typescript
npm test
```

The test gate rebuilds `collab-wasm` for `wasm32-unknown-unknown`, generates both
the `nodejs` and `web` packages with `wasm-bindgen`, compiles TypeScript, emits
the embedded and WASM-free browser ESM bundles, and executes the Node CJS,
browser ESM (`initSync`, HTTP streaming `Response`, `browser.bundle.mjs`, and
`client.bundle.mjs`), isolated Web Worker (`postMessage` + `transferList`), and
live `arca9-relay` WebSocket sync and thin-client suites. Generated WASM and
compiled JavaScript are not checked in.

## React Connector

The repository includes `connectors/react` (`@arca9/react`), providing both
topologies and the 24-block UI library via `useSyncExternalStore`:

- **`@arca9/react/client`** (`dist/thin_client.js` / `dist/thin_client.mjs`,
  WASM-free over `@arca9/collab/client`): `ArcaThinReactStore`,
  `ArcaThinDocumentProvider`, and hooks (`useArcaThinStore`,
  `useArcaThinSnapshot`, `useArcaThinChildren`, `useArcaThinComponent`,
  `useArcaThinText`), plus their option/result types (`ArcaThinReactSnapshot`,
  `ArcaThinDocumentProviderProps`, `ArcaThinChildrenHookResult`,
  `ArcaThinComponentHookResult`, `ArcaThinTextHookResult`) and re-exports of
  `@arca9/collab/client` (including the Plate.js v53 JSON `<->` Arca-9 bridge).
- **`@arca9/react/blocks`** (`dist/blocks/index.js` / `dist/blocks.bundle.mjs`,
  WASM-free): `<ArcaDocumentView />`, per-block `<ArcaBlockNode />`,
  `ArcaBlockRendererRegistry` (all 24 official catalog blocks plus custom `131`
  blocks), `ArcaRichTextView`, `ArcaEmbeddedBlockDataSource` /
  `ArcaThinBlockDataSource`, `--arca-*` CSS custom property theming, and
  `unstyled` mode.
- **`@arca9/react`** (embedded runtime over `@arca9/collab`, plus
  `dist/browser.mjs`): `ArcaReactStore`, `ArcaRuntimeProvider`,
  `computeUtf16ReplacementDiff`, reactive hooks (`useArcaRuntime`,
  `useArcaSnapshot`, `useArcaText`, `useArcaPatchStream`,
  `useArcaSelectionAnchors`, `useArcaTextBlockOrder`, `useArcaCommentRange`,
  `useArcaTableProjection`, `useArcaChartProjection`, `useArcaRelaySync`),
  renderer helpers (`ArcaText`, `ArcaCollaborativeEditor`, `ArcaTableView`), the
  conformance runner (`runReactConnectorConformanceSuite` covering the `29` F1
  vectors, `54` `block-kernel-v4` items, and `51` `catalog-parity-v1`
  families), and re-exports of `@arca9/collab` and `@arca9/react/client`.

Run it with:

```bash
cd connectors/react
npm test
```

The test gate first builds the TypeScript connector and generated WebAssembly
package, then compiles the React connector, block library bundle
(`dist/blocks.bundle.mjs`), and browser ESM module (`dist/browser.mjs`), and
executes DOM-backed React tests and all three conformance suites (`29` F1
vectors, `54` `block-kernel-v4` items, and `51` `catalog-parity-v1` families).

## Definition of success

The goal this repository is built toward, stated as the target end state: two
replicas can edit offline, reconnect in arbitrary order, converge to the same
canonical state, preserve stable anchors and comments, and render incremental
patches. The same client and protocol work unchanged when the durable provider
is replaced. See `MILESTONES.md` for how much of this is proven today.
