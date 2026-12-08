# ADR-0020: WebAssembly Runtime, Target Initialization, Ownership, and Worker Execution Contract

Status: Accepted
Superseded in part by: ADR-0021 (the section 5 harness checks of snapshot v2
encode/restore and `SnapshotReplayRequired` on `populated-v1`; snapshot formats
1 to 3 and the replay-required restore were removed)
Amended in place by: ADR-0021 decision 5 (RM4.5 R4): decision 6 adds the generic write
surface; ADR-0026 (`RM10c`): decision 7 adds sealed-document, clean-genesis successor, and
reapply-plan bindings; `RM6c`: decision 4 adds structured numeric `ArcaError` diagnostics and
decision 8 adds Native ABI v1.1 parity, read queries `7..=8`, CBOR codec limits, worker exit
fail-closed handling, and browser Web Worker support; `RM7a`: decision 9 adds Native ABI v1.2 parity (`minor = 2`, session
`canUndo`/`canRedo`/`closeUndoGroup`/`undo`/`redo`); Amendment 1 (2026-12-05,
Wave 0 Items 11 and 13): adds deferred `state_hash` WASM/session APIs and the
size-optimized single-binary `dist/collab_wasm_bg.wasm` release packaging layout.
Date: 2026-10-15
Depends on: ADR-0001, ADR-0009, ADR-0011, ADR-0012, ADR-0015, ADR-0019, ADR-0026

## Context

`runtime/crates/collab-wasm` compiles the Rust collaborative runtime to
`wasm32-unknown-unknown` and uses `wasm-bindgen` (pinned to the exact version in
`runtime/Cargo.lock`) to generate JavaScript and TypeScript bindings.

Prior to `WASM0` (`WebAssembly Runtime & Worker Harness` in
`briefs/10-07-2026-pre-connector-hardening.md`), three execution gaps existed
at the WebAssembly boundary:

1. **Node-only generated artifact**: `tools/build_wasm_node_package.sh` emitted
   only `--target nodejs` (`connectors/typescript/generated/collab_wasm.js`),
   which uses CommonJS `require("fs").readFileSync(...)` at module load time and
   cannot execute in a browser ES module context or Web Worker.
2. **Heap-backed `WasmError` handle leaks and `structuredClone` loss**:
   `collab-wasm` returns errors as `#[wasm_bindgen(js_name = ArcaError)] pub struct WasmError`,
   which crosses the boundary as a heap-allocated `wasm-bindgen` class wrapper
   (`__wbg_ptr`) whose `code` and `message` are prototype getters backed by
   WASM linear memory. If a caller catches the thrown `ArcaError` without calling
   `.free()`, the Rust allocation leaks in WASM linear memory; if the caught
   object is sent across `structuredClone` or `Worker.postMessage`, prototype
   getters are stripped and `code` and `message` become `undefined`.
3. **Unspecified disposal and Worker transfer semantics**: calling `.free()`
   repeatedly or invoking methods after `.free()` on `ArcaRuntime` had no
   connector-level structured guard, and no automated harness verified that
   browser ES module (`--target web`) and Web Worker (`Worker` + `postMessage`
   with `transferList`) environments converge byte-for-byte with Node.js
   (`--target nodejs`).

`WASM0` freezes the generated target layout, initialization lifecycle, memory
ownership, structured error normalization, and Node/browser/Worker acceptance
harness before `W1.7–W1.8` expand the semantic WASM surface.

## Decision

### 1. Dual Generated `wasm-bindgen` Targets (`nodejs` and `web`)

From a single locked `wasm32-unknown-unknown` build of `collab-wasm` using one
coherent `RUST_TOOLCHAIN` and the exact `wasm-bindgen` CLI version recorded in
`runtime/Cargo.lock`, `tools/build_wasm_node_package.sh` MUST generate two
verified target directories from the same `collab_wasm.wasm` binary:

1. **Node.js CJS target (`connectors/typescript/generated/`)**:
   - Produced with `wasm-bindgen --target nodejs --out-dir connectors/typescript/generated`.
   - Emits `collab_wasm.js`, `collab_wasm.d.ts`, `collab_wasm_bg.wasm`, and
     `collab_wasm_bg.wasm.d.ts`.
   - Synchronously loads and instantiates `collab_wasm_bg.wasm` on `require()`.
2. **Browser and Web Worker ESM target (`connectors/typescript/generated/web/`)**:
   - Produced with `wasm-bindgen --target web --out-dir connectors/typescript/generated/web`.
   - Emits standard ES module glue (`collab_wasm.js`, `collab_wasm.d.ts`,
     `collab_wasm_bg.wasm`, and `collab_wasm_bg.wasm.d.ts`) with zero Node.js
     built-in imports (`fs`, `path`, `process`, `Buffer`).
   - Exports the default asynchronous initializer `init(module_or_path)`,
     synchronous `initSync({ module })`, and the generated binding classes
     (`ArcaRuntime`, `ArcaError`, `CommitResult`, `ApplyResult`,
     `SnapshotArtifact`).

The build script MUST verify that all four generated files exist in both output
directories before succeeding.

### 2. Browser and Web Worker Initialization Contract

1. **Node.js (`--target nodejs`)**: initializes synchronously when imported by
   the default Node entry point (`connectors/typescript/src/index.ts`).
2. **Browser and Web Worker (`--target web`)**: requires explicit initialization
   before constructing or restoring an `ArcaRuntime` instance:
   - **Asynchronous initialization**: accepts a `Response` or
     `Promise<Response>` (using `WebAssembly.instantiateStreaming` when served
     with `Content-Type: application/wasm`), a `URL` / `Request` / string URL, a
     precompiled `WebAssembly.Module`, or a `BufferSource` (`ArrayBuffer` /
     `Uint8Array`).
   - **Synchronous initialization (`initSync({ module })`)**: accepts a
     `WebAssembly.Module` or `BufferSource` (`ArrayBuffer` / `Uint8Array`),
     allowing a Web Worker to initialize synchronously upon receiving `.wasm`
     bytes or a compiled `WebAssembly.Module` in its bootstrap message.
3. **Fail-closed uninitialized guard**: invoking `create` or `fromSnapshot` on a
   browser/worker runtime adapter before WASM initialization completes MUST
   fail closed by throwing a structured `ArcaError` with
   `code: "WasmNotInitialized"`.

### 3. Single-Threaded Instance Isolation and Handle Lifecycle

1. **Per-agent `WebAssembly.Instance` ownership**:
   - `wasm32-unknown-unknown` linear memory is single-threaded per
     `WebAssembly.Instance`.
   - Every `wasm-bindgen` handle (`ArcaRuntime`, `CommitResult`, `ApplyResult`,
     `SnapshotArtifact`, and future `W1.7` transaction handles) holds a raw
     pointer (`__wbg_ptr`) valid only within the JavaScript execution agent
     (main thread or Worker) that instantiated its `WebAssembly.Instance`.
   - Live handles MUST NOT be passed across `Worker.postMessage` or
     `structuredClone`. Cross-thread and cross-worker communication MUST exchange
     only plain structured-cloneable values (`Uint8Array` / `ArrayBuffer`
     canonical changes and snapshots, hex strings, numbers, booleans, and plain
     objects).
2. **Idempotent `ArcaRuntime.free()` and use-after-free protection**:
   - `ArcaRuntime.free()` releases the underlying Rust `WasmRuntime` allocation
     on its first call and marks the TypeScript wrapper as disposed.
   - Subsequent calls to `runtime.free()` MUST be idempotent no-ops.
   - Calling any operational method (`insertText`, `applyChange`, `snapshot`,
     `stateHashHex`, `visibleText`, or future `W1.7` methods) on a disposed
     `ArcaRuntime` MUST fail closed before entering WASM by throwing a
     structured `ArcaError` with `code: "RuntimeDisposed"` (`isDisposed()`
     returns `true`).
3. **Detached `Uint8Array` outputs and `transferList` safety**:
   - Every transient `wasm-bindgen` result handle (`CommitResult`,
     `ApplyResult`, `SnapshotArtifact`) MUST be freed in a `try / finally`
     block immediately after extracting its fields.
   - Every byte buffer (`outboundChange`, `snapshotBlobBytes`,
     `canonicalStateBytes`) MUST be copied into a standalone `Uint8Array`
     (`new Uint8Array(bytes)`) backed by its own `ArrayBuffer` before `.free()`
     is called.
   - Because returned `Uint8Array` buffers never alias `wasm.memory.buffer`:
     - WASM linear memory growth (`memory.grow`) and `runtime.free()` never
       invalidate previously returned `Uint8Array` instances;
     - Callers and Web Workers MAY transfer `outboundChange.buffer` or
       `snapshotBlobBytes.buffer` via `postMessage(msg, [buffer])`
       (`transferList`) for zero-copy cross-thread delivery.

### 4. Structured, Leak-Free, Clone-Safe `ArcaError` Normalization

1. When `collab-wasm` returns `Err(WasmError { code, message, status, subcode, primary_value, secondary_value }.into())`, the
   thrown JS value is a `wasm-bindgen` `ArcaError` handle owning a Rust heap
   allocation (`__wbg_ptr`).
2. The TypeScript binding boundary MUST intercept every thrown WASM error inside
   a normalization wrapper (`normalizeArcaError` / `invokeWasm`):
   - Read `error.code` and `error.message`, plus structured numeric diagnostics
     `error.status` (`u32`), `error.subcode` (`u32`), `error.primaryValue` (`u64` / `bigint`),
     and `error.secondaryValue` (`u64` / `bigint`) matching C ABI `ArcaErrorDetail`,
     while the WASM handle is still valid;
   - Call `error.free()` in a `finally` block whenever `typeof error.free === "function"`
     to reclaim the Rust `WasmError` allocation immediately;
   - Throw a plain frozen structured-cloneable `ArcaError` object with **own enumerable**
     `{ code, message }` properties and, when present (`status !== 0` or explicitly provided),
     own enumerable `{ status, subcode, primaryValue, secondaryValue }` diagnostics.
3. Every `ArcaError` thrown by `ArcaRuntime` therefore:
   - leaks zero bytes in WASM linear memory when caught;
   - satisfies `isArcaError(error) === true`;
   - survives `structuredClone(error)` and `Worker.postMessage` with
     `error.code`, `error.message`, and structured `LimitKind` / `ArtifactKind` /
     `SnapshotInvariant` / `ResyncReason` / `ComponentKernelError` subcodes intact.

### 5. Three-Environment Acceptance Harness (`Node`, `Browser ESM`, `Web Worker`)

> Superseded in part by ADR-0021: the snapshot-v2 and `SnapshotReplayRequired`
> checks were removed with those formats.

`npm test --prefix connectors/typescript` MUST execute and pass three
verification suites against the generated artifacts:

1. **Node.js CJS Harness (`--target nodejs`)**:
   - Exercises `ArcaRuntime` over `connectors/typescript/generated/collab_wasm.js`.
   - Verifies local commits, snapshot v2 encode/restore, cross-replica change
     application, `SnapshotReplayRequired` on `populated-v1`, `InvalidHexLength`
     rejection, `structuredClone` preservation of `ArcaError`, detached
     `ArrayBuffer` survival after `runtime.free()` and transfer, idempotent
     `runtime.free()`, and `RuntimeDisposed` rejection on use-after-free.
2. **Browser ESM Harness (`--target web`)**:
   - Imports `connectors/typescript/generated/web/collab_wasm.js` as a standard
     ES module with zero Node.js built-ins inside the generated glue.
   - Verifies fail-closed `WasmNotInitialized` before initialization, synchronous
     `initSync({ module })` initialization, asynchronous `init(Response)`
     streaming initialization (`Content-Type: application/wasm`), and exact
     byte-for-byte parity (`outboundChange`, `snapshotBlobBytes`,
     `canonicalStateBytes`, and `stateHashHex`) with the `--target nodejs`
     runtime.
3. **Web Worker Harness (`--target web` in isolated Worker threads)**:
   - Spawns isolated Worker threads (`node:worker_threads` `Worker` running an
     ES module worker script that loads `generated/web/collab_wasm.js` and
     instantiates `collab_wasm_bg.wasm` inside the Worker's independent V8
     isolate).
   - Verifies asynchronous command dispatch over `postMessage`, zero-copy
     `ArrayBuffer` transfer via `transferList` for `outboundChange` and
     `snapshotBlobBytes`, deterministic convergence (`stateHashHex` and
     `visibleText`) between two independent Worker replicas and a Node
     main-thread replica, structured `ArcaError` propagation (`InvalidHexLength`,
     `SnapshotReplayRequired`, `RuntimeDisposed`) across `postMessage`, and
     clean `.free()` teardown before worker exit.

### 6. Generic write surface and registry keys (RM4.5 R4 and R5)

The WASM surface is bytes, not command objects: a host command is canonical CBOR in the closed
`host-command` grammar of `schemas/wire-protocol.cddl`, the same bytes that the C ABI takes
(ADR-0019 decision 8). `ArcaRuntime` gains:

- `transactHostCommand(undoable, command: Uint8Array): CommitResult` (one step as a
  one-command change, or an atomic batch as one change);
- `executeHostCommand(txHandle, command: Uint8Array): CommandResult` (one step inside an open
  transaction; a batch is refused with `Structural`);
- `stateProfiles(): string[]` (the sorted executed state-profile set);
- `registryKeys(): Uint8Array` (the canonical `registry-keys` list,
  `[* [definition-hash, type_id, schema_version]]` sorted by hash, which a host library uses to
  pin definitions for `CreateComponent`; ADR-0019 decision 8).
- `read(query: Uint8Array): Uint8Array` (one canonical CBOR read query, `read-query` in
  wire-protocol.cddl, answered by the canonical CBOR of its view; roadmap step 2).

RM4.5 R5 removed the typed `Command` constructors and `ArcaRuntime` methods for a block, a
dataset, a cell, and a view; the `Command` constructors for the five text commands remain.

`CommitResult` and `CommandResult` gain `createdBytes()` (the canonical `created-identities`
list), `createdCount`, `createdKindAt(index)` (0 component, 1 owned text, 2 comment), and
`createdIdHexAt(index)`. Error codes are those of the typed surface: `Codec` for bytes that are
not one canonical CBOR item, `LimitExceeded` above 1 MiB, `Structural` for a grammar violation,
and the runtime code for a runtime refusal (`InvalidRange`, `UnknownTransaction`, and so on).

`createTextComment` takes no comment identifier (ADR-0019 decision 8): the runtime derives the
thread identity and the host reads it from `createdBytes()`.

Layout guard (RM4.5 review fix F2). The WASM surface passes bytes and has no struct layout of its
own, so the module exports `abiLayout()`, which returns `{ major, minor, commandSize,
commitResultSize }`: the native ABI generation that this binding belongs to, with the sizes of
`ArcaCommand` and `ArcaCommitResult` that `arca_abi_layout` reports (ADR-0019 section 6) and that
`schemas/native-abi-v1.json` records. The TypeScript runtime verifies the record against the
generation that it was written against on first use and throws a typed `UnsupportedArtifactVersion`
error that names both records when they differ, so a stale `generated/` package fails with a
version error and not with a missing method. Layout changes before the first release are amended in
place and guarded this way.

The TypeScript wrapper decodes `createdBytes` with a closed decoder (`decodeCreatedIdentities`:
kinds 0 to 2, 16-byte identifiers, a definite array of pairs, no trailing bytes) and does not read
the per-index accessors; the accessors stay on the WASM objects for the Rust tests.

Harness parity (decision 5 applies unchanged): the TypeScript wrapper copies `createdBytes`
into a standalone `Uint8Array` before freeing the result handle, the worker harness carries the
five calls as plain structured-cloneable messages (`transact_host_command`,
`execute_host_command`, `state_profiles`, `registry_keys`, `read`), and the Node, browser ESM, and Web Worker
environments return identical bytes, hashes, and created lists for the same command.

### 7. Sealed documents, clean-genesis successors, and reapply plans (RM10c / ADR-0026)

`ArcaRuntime` (`WasmRuntime`) exposes the offline sealed-document and clean-genesis successor
lifecycle specified in [ADR-0026](0026-sealed-documents-and-successors.md):

- `seal(successorDocumentIdHex, successorScopeIdHex): Uint8Array` (seals the runtime in place and
  returns the canonical `seal-link` CBOR bytes);
- `isSealed(): boolean` and `sealInfo(): Uint8Array | undefined`;
- `genesisPredecessorLink(): Uint8Array | undefined` (extracts any `predecessor-link` carried in
  genesis change metadata);
- `seedSuccessor(successorDocumentIdHex, successorScopeIdHex, localActorIdHex): SeededSuccessor`
  (materializes a clean-genesis successor runtime garbage-collecting tombstoned blocks, text runs,
  and orphaned definitions while deterministically deriving new clean-genesis identities and
  `seedActorIdHex` RText `AtomId`s; `SeededSuccessor`
  yields `runtime()`, `seedActorIdHex`, `seedChangeCount`, `seedChangeAt(index)`, and
  `predecessorBytes()`);
- `planRefusedChangesReapply(successorDocumentIdHex, successorScopeIdHex, changesCbor): Uint8Array`
  and `planRefusedCommandsReapply(successorDocumentIdHex, successorScopeIdHex, commandsCbor): Uint8Array`
  (compile canonical `[* bstr]` lists into canonical `successor-reapply-plan` v1 bytes with
  `SeedAnchor` text positions);
- `applyReapplyPlan(planBytes, undoable, undoGroup?): ReapplyPlanResult` (resolves `SeedAnchor`
  positions against the live successor text and commits host steps as atomic changes;
  `ReapplyPlanResult` yields `commitCount`, `commitAt(index)`, and `stateHashHex`).

Transient `SeededSuccessor` and `ReapplyPlanResult` handles follow decision 3.3: TypeScript copies
all byte slices into standalone `Uint8Array` buffers and calls `.free()` in `finally` blocks, while
wrapping the extracted successor `WasmRuntime` in an independent tracked `ArcaRuntime` instance.

### 8. Native ABI v1.1 Parity, Read Queries `7..=8`, CBOR Bounds, and Browser Web Worker Support (`RM6c`)

`collab-wasm` and `connectors/typescript` align with Native C ABI `1.1` ([ADR-0019](0019-native-c-abi-v1-contract.md))
and [ADR-0015](0015-projection-revisions-and-authoring-policy.md):

1. **ABI `1.1` version and capability discovery**: `abiLayout()` reports `major = 1, minor = 1,
   commandSize = 112, commitResultSize = 144`. Free functions `abiVersion()`,
   `checkAbiVersion(expectedMajor, minimumMinor)` (accepting `1.0` and `1.1`, rejecting higher
   minor or mismatched major versions with structured `UnsupportedArtifactVersion`), and
   `abiCapabilities()` (`capabilityFlags = 0x000000e5`) match `collab-ffi` bit-for-bit.
2. **Runtime identity getters and `wasm32`-safe projection instance seeding**: `WasmRuntime` and
   `ArcaRuntime` expose `documentIdHex` (`documentId()`), `scopeIdHex` (`scopeId()`), and
   `actorIdHex` (`actorId()`) directly from `DocumentRuntime` on both fresh and snapshot-restored
   handles. `ProjectionInstance` avoids `SystemTime` / `std::process::id()` on `wasm32` and mixes
   per-actor entropy via `ProjectionInstance::mix_agent_entropy` during runtime construction,
   snapshot restore, and successor seeding.
3. **Arbitrary CBOR marks, atomic change batches, and R0 projections**:
   - `WasmRuntime.setMark` and `Command.setMark` accept arbitrary canonical CBOR mark values
     (maps, arrays, bytes, null, booleans, integers, and text).
   - `applyChanges(changesCbor)` applies canonical CBOR `[* bstr]` change batches atomically with
     all-or-nothing rollback.
   - `projectionCursor()`, `projectionSnapshot()`,
     `transactProjectedHostCommand(expectedInstanceIdHex, expectedRevision, undoable, commandCbor)`,
     `applyChangesProjected(changesCbor)`, and free function
     `validatePatchBatch(currentInstanceIdHex, currentRevision, patchBatchCbor)` implement the R0
     projection cursor and `projection-patch-batch` v1 contract alongside pure-TypeScript
     `decodeProjectionPatchBatch` and `encodeProjectionPatchBatch`.
4. **Read queries `7..=8` and connector hardening (`WB1`–`WB5`)**:
   - Read queries `7` (`resolveReference`) and `8` (`effectiveRegistry`), plus `rootChildren()`,
     are exposed across `ArcaRuntime`, `ArcaDocumentSession`, `ArcaThinClient`,
     `ArcaWorkerRuntimeClient`, `ArcaBrowserWorkerClient`, `ArcaReactStore`
     (`useArcaRootChildren`), and `ArcaThinReactStore`.
   - `ArcaDocumentSession` caches `lastStateHashHex` from `CommitResult` / `ApplyResult` so local
     commits, remote applies, and `drainOutboundChanges()` perform zero redundant WASM
     `stateHashHex()` crossings; `ArcaRelaySyncSession` applies multi-change `ChangeBatch` and
     `CatchUpBatch` frames via batched `applyChanges` and caches frozen `ackedChangeIdsHex` across
     unrelated publishes; React projection hooks memoize by `(revision, stateHashHex)` (plus
     selection revision for `useArcaSelectionAnchors`).
   - `cbor_codec.ts` encodes via a growable `Uint8Array` writer with single-pass map-entry range
     sorting and enforces `CBOR_MAX_INPUT_BYTES` (`64 MiB`), `CBOR_MAX_NESTING_DEPTH` (`64`), and
     `CBOR_MAX_TOTAL_VALUES` (`1,048,576`) with structured `LimitExceeded` diagnostics.
   - `ArcaWorkerRuntimeClient` listens to Node `Worker` `"exit"` events and `terminate()`,
     rejecting any in-flight requests fail-closed with `ArcaError("WorkerTerminated", ...)`.
   - `web_worker_client.ts` provides browser-clean `ArcaBrowserWorkerClient`,
     `attachBrowserWorkerHost`, and `createWorkerRequestDispatcher` over standard `WorkerLike` /
     `DedicatedWorkerScopeLike` ports with zero `node:*` imports. `build_browser_bundle.mjs`
     concatenates `15` browser-clean modules (`BROWSER_MODULES`) into `dist/browser.bundle.mjs`,
     while `dist/client.bundle.mjs` (`CLIENT_MODULES`, `9` modules) and `@arcanine/react/client`
     remain 100% free of WebAssembly and Node.js built-ins.

### 9. Native ABI v1.2 Session Undo/Redo Parity (`RM7a`)

`collab-wasm` and `connectors/typescript` match Native C ABI `1.2`
([ADR-0019](0019-native-c-abi-v1-contract.md) decision 10):

- `abiVersion()` and `abiLayout()` report `major = 1, minor = 2` (`commandSize = 112`,
  `commitResultSize = 144`), and `checkAbiVersion(expectedMajor, minimumMinor)` accepts
  `1.0`, `1.1`, and `1.2` while failing closed on higher minor or mismatched major versions.
- `WasmRuntime` and `ArcaRuntime` (including `ArcaWorkerRuntimeClient` and
  `ArcaBrowserWorkerClient`) expose the session undo/redo stack methods `canUndo()`,
  `canRedo()`, `closeUndoGroup()`, `undo()`, and `redo()`, matching `SPEC-006` and
  `collab-ffi`'s `arca_runtime_can_undo`, `arca_runtime_can_redo`,
  `arca_runtime_close_undo_group`, `arca_runtime_undo`, and `arca_runtime_redo`.

## Consequences

- `W1.7` and `W1.8` in `briefs/07-07-2026-bindings-semantic-surface-and-core-scaleout.md`
  inherit a verified dual-target (`nodejs` and `web`) build pipeline and a
  three-environment (Node, browser ESM, Web Worker) test harness without
  mixing semantic binding implementation into `briefs/10-07-2026-pre-connector-hardening.md`.
- Catching `ArcaError` exceptions in TypeScript, React, or Web Workers no longer
  leaks `WasmError` allocations in WASM linear memory and preserves `{ code, message }`
  across `structuredClone` and `postMessage`.
- Browser and Web Worker consumers can initialize `collab-wasm` from `Response`,
  `ArrayBuffer`, `Uint8Array`, or `WebAssembly.Module` without Node.js filesystem
  APIs.

## Amendment 1: Deferred State Hashing and Single-Binary Release WASM Packaging (2026-12-05)

Accepted: 2026-12-05 (Wave 0 Items 11 and 13 — pure performance and release packaging; zero canonical, wire, schema, C ABI, or conformance-vector changes).

### Context for Amendment 1

Two production bottlenecks remained at the WebAssembly and TypeScript packaging boundary:

1. **Eager full-document `KernelStateHash` per edit (Item 11):** Every mutating
   method on `WasmRuntime` computed canonical `KernelStateHash` eagerly, and
   both `ArcaDocumentSession` and `ArcaRelaySyncSession` invoked
   `stateHashHex()` on every local edit even though session snapshots, React
   hooks, and embedded block data sources key on monotonic `revision` and
   incremental patches. On large documents, interactive typing therefore scaled
   as `O(N)` in document size.
2. **Debug WASM builds and 4x binary duplication (Item 13):**
   `tools/build_wasm_node_package.sh` built `collab-wasm` in the Rust dev
   profile without `wasm-opt`, and `connectors/typescript/package.json` shipped
   both `dist/` and `generated/`, producing four identical copies of
   `collab_wasm_bg.wasm` (`dist/`, `dist/esm/`, `generated/`, and
   `generated/web/`) while `connectors/react/package.json` carried a
   repo-relative `"@arca9/collab": "file:../typescript"` runtime dependency that
   blocked clean external tarball installation via `npm ci`.

### Decision (Amendment 1)

#### 10. Additive Deferred-Hash WASM and Session Contract (Wave 0 Item 11)

Canonical CBOR bytes, `ChangeId`, `KernelStateHash`, `snapshot-blob@4`, and all
conformance vectors remain **100% byte-identical**. All existing eager
`WasmRuntime` methods and `CommitResult` / `ApplyResult` handles stay intact and
backwards-compatible.

1. **Additive `WasmRuntime` deferred-hash methods (`collab-wasm`):**
   - `collab-wasm` introduces `WasmDeferredCommitResult` and
     `WasmDeferredApplyResult` exposing the exact same accessors and
     decision 3.3 detached-`Uint8Array` + `.free()` ownership rules as
     `WasmCommitResult` and `WasmApplyResult`, minus `stateHashHex`.
   - `WasmRuntime` exposes ten additive deferred-hash methods (backed by
     `DocumentRuntime`'s deferred-hash methods, including
     `undo_deferred_hash()` and `redo_deferred_hash()`):
     - `commitTransactionDeferredHash`
     - `transactHostCommandDeferredHash`
     - `transactDeferredHash`
     - `applyChangeDeferredHash`
     - `applyChangesDeferredHash`
     - `undoDeferredHash`
     - `redoDeferredHash`
     - `undoChangeDeferredHash`
     - `transactProjectedHostCommandDeferredHash` (delegating to
       `runtime.transact_projected` without hashing)
     - `applyChangesProjectedDeferredHash` (delegating to
       `runtime.apply_changes_projected` without hashing)
   - `ArcaRuntime` in `@arca9/collab` exposes matching `*DeferredHash` methods
     returning plain `DeferredCommitResult` / `DeferredApplyResult` objects.
2. **`ArcaDocumentSession` and `ArcaReactStore` `hashMode` option:**
   - `ArcaDocumentSession` (and `ArcaReactStore`) accepts
     `hashMode?: "deferred" | "eager"` (default **`"deferred"`**).
   - In `"deferred"` mode:
     - Internal local commits, remote applies, undo/redo, and projected
       mutations route through `*DeferredHash` methods; constructor and
       transaction-drain drift checks use `O(1)` `projectionCursor().revision`
       rather than `stateHashHex()`.
     - `stateHashHex` on `ArcaDocumentSessionSnapshot` and
       `ArcaPatchStreamEvent` is typed `string | null` and stays `null` in
       `"deferred"` mode (never a side-effecting JavaScript getter, and never
       mutated out-of-band by read calls).
     - Calling `session.stateHashHex()` (or `store.stateHashHex()`) is purely
       read-only with respect to `getSnapshot()` (`Object.is(before, after)`
       remains `true` and zero store listeners fire, preventing React
       `useSyncExternalStore` mid-render tearing): it computes and caches the
       exact canonical `KernelStateHash` hex string privately on demand, hits
       that private cache on repeated reads, and resets/refreshes it on every
       state mutation, `replaceFromSnapshot()`, or rollback.
   - Opting into `hashMode: "eager"` preserves legacy per-edit `stateHashHex`
     population.
3. **`ArcaRelaySyncSession` revision-based tracking:**
   - `ArcaRelaySyncSession` tracks document changes using
     `document.getSnapshot().revision` rather than calling
     `document.stateHashHex()` on every edit.
   - `ArcaRelaySyncSnapshot.localStateHashHex` is typed `string | null`, and
     `ArcaRelaySyncSession` computes `document.stateHashHex()` only at protocol
     sync boundaries (`ServerHello`, `SnapshotEnd`, `CatchUpBatch(done = true)`,
     and explicit resync).

#### 11. Size-Optimized Release WASM Pipeline and Single-Binary Package Layout (Wave 0 Item 13)

Amends the distributed package layout of decision 1 while keeping the dual
`wasm-bindgen` (`nodejs` and `web`) build generation contract:

1. **Release profile and `wasm-opt` pipeline:**
   - `runtime/Cargo.toml` defines `[profile.wasm-release]` with
     `inherits = "release"`, `opt-level = "z"`, `lto = "fat"`,
     `codegen-units = 1`, `panic = "abort"`, and `strip = "debuginfo"`.
   - `tools/build_wasm_node_package.sh` builds `--profile wasm-release` by
     default (`ARCA9_WASM_PROFILE=dev` remains available for fast local
     iteration) and optimizes the post-`wasm-bindgen` `.wasm` output with
     Binaryen `wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-reference-types`.
   - Setting `ARCA9_REQUIRE_WASM_OPT=1` (enforced in CI and release packaging)
     fails closed if `wasm-opt` is absent; local development warns and proceeds
     without `wasm-opt`.
2. **Single canonical `dist/collab_wasm_bg.wasm` and `"./wasm"` export:**
   - `connectors/typescript/generated/` (both `--target nodejs` and
     `--target web` outputs) is **build-time only** and excluded from the
     packaged `@arca9/collab` tarball (`"files": ["dist", "README.md"]`).
   - `connectors/typescript` emits **one** canonical WASM binary at
     `dist/collab_wasm_bg.wasm` and exports it in `package.json` as
     `"./wasm": "./dist/collab_wasm_bg.wasm"`:
     - Node.js CJS glue (`dist/collab_wasm_node.js` + `.d.ts`) reads
       `path.join(__dirname, "collab_wasm_bg.wasm")` and is imported by
       `dist/index.js` without reaching into `../generated/`.
     - Web ESM glue (`dist/esm/collab_wasm.mjs` + `.d.ts`) resolves
       `new URL("../collab_wasm_bg.wasm", import.meta.url)` and serves as the
       default `webModulePath` for `ArcaWorkerRuntimeClient`.
     - The self-contained browser bundle (`dist/browser.bundle.mjs`) resolves
       `new URL("./collab_wasm_bg.wasm", import.meta.url)` in
       `initArcaBrowserBundle()`.
   - `dist/client.bundle.mjs`, `dist/esm/thin_client.mjs`,
     `@arca9/react/client`, and `@arca9/react/blocks` remain 100% free of
     WebAssembly and Node.js built-ins.
3. **External tarball installation (`peerDependencies` and `SHA256SUMS.txt`):**
   - `connectors/react/package.json` declares `@arca9/collab` in
     `peerDependencies` (keeping `"file:../typescript"` strictly in
     `devDependencies` for in-repo builds), so packed `@arca9/react` tarballs
     carry zero `file:` runtime dependencies and share one `@arca9/collab`
     instance in external repositories.
   - `tools/pack_js_connectors.mjs` packs `@arca9/collab` and `@arca9/react`,
     verifies the single-binary layout and zero `generated/` or `file:` leaks,
     writes `SHA256SUMS.txt`, and supports isolated offline `npm ci`
     verification (`--verify-install`).

### Consequences (Amendment 1)

- Interactive typing and relay-connected editing avoid `O(N)` per-keystroke
  hashing while preserving identical on-demand and sync-boundary
  `KernelStateHash` digests.
- Packed `@arca9/collab` tarballs contain exactly one size-optimized
  `dist/collab_wasm_bg.wasm` binary and zero `generated/` artifacts, and both
  `@arca9/collab` and `@arca9/react` tarballs install cleanly via offline
  `npm ci` in external projects.
