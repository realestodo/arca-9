# SPEC-012: Native Rendering and SDK Contract

Status: Accepted
Depends on: SPEC-006

## Shared versus native responsibilities

Shared runtime:

- document state;
- collaboration;
- transactions;
- undo;
- anchors;
- comments;
- component schemas;
- patches.

Native renderer:

- text layout;
- IME integration;
- accessibility;
- platform selection behavior;
- input gestures;
- viewport virtualization;
- component drawing.

## Official connector families

The SDK contract MUST support official connectors for:

- SwiftUI;
- TypeScript;
- React;
- WinUI 3.

These connectors adapt the shared runtime to host platform conventions. They
MUST preserve the separation between shared runtime behavior and native
rendering behavior.

Connector responsibilities:

- expose semantic commands, immutable snapshots, patches, comments, anchors and
  events in the host language;
- map runtime executor events onto the host platform scheduler or dispatcher;
- integrate native text input, selection, accessibility and viewport behavior
  where the host platform owns those concerns;
- consume shared conformance vectors for every supported runtime feature.

Connector non-responsibilities:

- defining merge behavior;
- generating low-level replicated operations directly from application code;
- changing canonical bytes, state hashes or protocol frames;
- hiding provider or relay failures behind fallback semantics.

### Supported client topologies

Official connectors support two deployment topologies over the shared `sync-protocol-frame` v4 contract:

1. **Thin clients.** `Arca9Client` (Foundation, CryptoKit and Observation on
   macOS 26.0 and iOS 26.0, Swift tools 6.2), `@arca9/collab/client` and
   `@arca9/react/client` run without WASM or `libcollab_ffi`. The Rust backend
   owns `DocumentRuntime`, room-assigned or device-slot-reused actor streams,
   per-session undo/redo stacks and sealed-document successor continuation.
   The client opens a session through `ClientOpen` (optional `device-id` and
   `ServiceWriter` options) and `ServerOpen`. It uses `CommandRequest`
   (including conditional tag `20` and `CreateUndoMark`/`UndoToMark`),
   `CommandResponse`, `UndoMarkResponse`, `ReadRequest` (read queries `1..=15`
   and `BudgetReport`), `ReadResponse`, `ReadStreamStart`, `ReadStreamChunk`,
   `BulkCommandStart`/`Chunk`/`Commit` and `PatchPush`. The sealing and
   continuation frames include `SealRequest`, `LineageRequest`, `ScopeLineage`,
   `PlanReapplyRequest`, `PlanReapplyResponse`, `SuccessorIdMapRequest` and
   `SuccessorIdMapResponse`.
2. **Embedded-runtime connectors.** `Arca9SwiftUI` links the static three-slice
   `CArca9FFI.xcframework` built by `tools/build_apple_xcframework.py` for macOS
   26.0 and iOS 26.0. It provides Swift 6 off-main-thread `ArcaEngineExecutor`
   and `ArcaDocumentActor`, per-block `@Observable` projections, AppKit and
   UIKit editors for all 14 official marks, 4 inline atom kinds and comment
   threads, and native `UndoManager` grouping. The package also includes
   `Arca9TestSupport`. `@arca9/collab` and `@arca9/react` use `collab-wasm`.
   Each connector hosts a local `DocumentRuntime` replica and synchronizes
   with `RelayRoom` through `collab-ws`. This includes delta and
   snapshot-plus-tail catch-up (tags `3, 4, 6, 7`), `ConditionalChangeBatch`,
   `ChangeGroup*`, quiescent `state_hash` verification, rule `B-5`
   resynchronization, device-level `ActorId` reuse under exclusive cross-tab
   or cross-process locks with catch-up before first commit and fail-closed
   rotation per [ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md),
   and sealed-scope lineage, `SuccessorIdMap` and anchor-safe
   `successor-reapply-plan` continuation per
   [ADR-0026](../adrs/0026-sealed-documents-and-successors.md).

Both topologies can share anchored selections through `PresenceUpdate` (frame
`10`). Thin clients capture and resolve anchors with read queries `14` and
`15` inside `ReadRequest` (frame `18`). Embedded clients can use their local
runtime. The renderer computes the caret and range geometry on each device.
See [SPEC-007](007-sync-protocol.md#collaborative-presence-profile-v1).

## ABI

The native ABI MUST use opaque handles, exact-width integer and fixed-byte types,
and move-only owned byte buffers with opaque allocation owners. No ABI call may
return pointers whose lifetime depends on a movable internal Rust allocation.

[ADR-0019](../adrs/0019-native-c-abi-v1-contract.md) and its amendments
define the **Native C ABI v1 (`1.3`)** contract. The
[ABI manifest](../schemas/native-abi-v1.json) lists 87 symbols, 17 structs,
28 status codes and 6 capability flags.

- **Exact-width scalars and fixed-byte wrappers**: `usize`, `isize`, `size_t`,
  `c_int`, `c_long`, Rust `bool`, and Rust `enum` types are forbidden across
  `extern "C"` signatures and `#[repr(C)]` struct layouts. Status codes use
  `arca_status_t` (`uint32_t`), boolean flags and batch dispositions use `uint8_t`
  (`0` or `1`; boolean values `> 1` fail closed with `ARCA_STATUS_INVALID_ARGUMENT`),
  artifact versions and state epochs use `uint16_t`, tags/subcodes/capability masks
  use `uint32_t`, and byte lengths, scalar indices, UTF-16 offsets, counts, actor
  sequences, projection revisions, and transaction handles use `uint64_t`. Fixed-width
  IDs, hashes, borrowed byte slices, and R0 cursors use `ArcaId16` (`[u8; 16]`),
  `ArcaHash32` (`[u8; 32]`), `ArcaByteSlice` (`{ ptr, len }`), and
  `ArcaProjectionCursor` (`{ instance_id, revision }`).
- **Integer status inputs and `ArcaErrorDetail`**: `arca_status_message(uint32_t)`
  and `arca_status_code_name(uint32_t)` accept any raw `uint32_t` value without
  discriminant Undefined Behavior. Structured failure parameters (`LimitExceeded`,
  `UnsupportedArtifactVersion`, `InvalidSnapshot`, `RevisionMismatch`, and
  `ComponentKernelError`) are exposed via `ArcaErrorDetail` (`arca_runtime_last_error`
  and `arca_last_thread_error`).
- **Move-only buffer and result ownership**: `ArcaByteBuffer { ptr, len, owner }`
  exposes no `Vec` capacity, does not implement `Copy` or `Clone` in Rust, frees
  memory solely through the opaque `ArcaBufferOwner *`, and is reclaimed by
  pointer-taking `arca_buffer_free(ArcaByteBuffer *)` (as well as
  `arca_commit_result_free`, `arca_apply_result_free`, and
  `arca_snapshot_artifact_free`), which idempotently zero the caller's struct in
  place. Failed calls zero-initialize output structs before returning.
- **Shared-read / exclusive-write concurrency and panic poisoning**: Distinct
  `ArcaRuntime *` handles may run concurrently on arbitrary threads. Within a single
  handle, `const ArcaRuntime *` read entry points acquire a non-blocking shared
  `RwLock` guard (`try_read`) so concurrent reads never contend with one another,
  while mutating `ArcaRuntime *` entry points and `arca_runtime_destroy` acquire an
  exclusive guard (`try_write`) and fail closed with thread-local
  `ARCA_STATUS_HANDLE_BUSY` (`27`) on read/write, write/write, or destroy contention
  without clobbering `handle.last_error`. Unwinding panics are caught at the
  boundary, return `ARCA_STATUS_PANIC` (`255`), and permanently poison the handle so
  subsequent operational calls return `ARCA_STATUS_HANDLE_POISONED` (`28`) until
  destroyed via `arca_runtime_destroy`.
- **Generic write, read, identity, batch, R0 projection, and session undo/redo surface**:
  writes arrive as canonical CBOR host commands in the closed `host-command` grammar
  of `schemas/wire-protocol.cddl` through `arca_runtime_transact_host_command`,
  `arca_runtime_transact_projected_host_command`, and
  `arca_runtime_execute_host_command`. Every `ArcaCommitResult` carries `created_cbor`,
  the canonical `created-identities` list of the change; `arca_runtime_document_id`,
  `arca_runtime_scope_id`, and `arca_runtime_actor_id` inspect runtime identity
  (including runtimes restored from snapshots); `arca_runtime_apply_changes` and
  `arca_runtime_apply_changes_projected` apply `ArcaByteSlice` change batches
  atomically; `arca_runtime_projection_cursor`, `arca_runtime_projection_snapshot`,
  and `arca_validate_patch_batch` expose the R0 instance-scoped cursor and
  `projection-patch-batch` v1 contract ([ADR-0015](../adrs/0015-projection-revisions-and-authoring-policy.md));
  `arca_runtime_can_undo`, `arca_runtime_can_redo`, `arca_runtime_close_undo_group`,
  `arca_runtime_undo`, and `arca_runtime_redo` expose the `SPEC-006` session
  undo/redo stacks (`RM7a`); `arca_runtime_state_profiles` returns the executed
  state-profile set; `arca_runtime_registry_keys` returns the registry keys from
  which a connector pins the definitions of `CreateComponent`; and
  `arca_runtime_read` answers canonical CBOR `read-query` requests (tags `1..=15`,
  including `ScopePolicy`, `SubtreeRead`, `DocumentRead`, `ReadBatch`,
  `PlacementDiagnostics`, `AnchorAt` and `ResolveAnchor`).
  `arca_runtime_transact_host_command` accepts `host-command` tag `20`
  (`host-conditional-transaction`). The anchor queries use the existing
  `arca_runtime_read` entry point and preserve the ABI layout. As described
  in [ADR-0032](../adrs/0032-collaborative-presence.md), an ABI version alone
  does not establish that a build supports these queries.
- **Additions since ABI 1.2.** ABI 1.3 adds deferred-hash and chunked commits,
  budget reports, undo marks and depths, `arca_runtime_last_error_message`,
  successor seeding with an ID map, and attribution accessors. See
  [ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md).
- **Versioning, honest capability discovery, and generated ABI artifacts**:
  `arca_abi_version`, `arca_abi_check_version` (accepting `1.0` through `1.3`),
  and `arca_abi_capabilities` expose `ArcaAbiVersion` (`{ 1, 3 }`), the single
  current artifact versions (ADR-0021) as defaults and one-bit masks
  (`change-body` `2`, `canonical-state` `4`, `snapshot-blob` `4`,
  `sync-protocol-frame` `4`), and honest `ARCA_CAP_*` flags
  (`ARCA_CAP_ALL == 0x000001E5u`, `6` flags, every bit backed by live C ABI
  symbols). `arca_abi_layout` reports `sizeof(ArcaCommand)` (`112`) and
  `sizeof(ArcaCommitResult)` (`144`). `tools/generate_native_abi.py`
  deterministically generates `runtime/crates/collab-ffi/include/arcanine_ffi.h`
  and its byte-identical Swift mirror `connectors/swiftui/include/arcanine_ffi.h`
  (staged with `connectors/swiftui/include/module.modulemap` into the static
  3-slice `CArca9FFI.xcframework` by `tools/build_apple_xcframework.py`) from
  `schemas/native-abi-v1.json`, enforced by `tools/validate_repo.py` (which also
  forbids reintroducing the retired `dlopen` loader).

`FFI0`, `RM6b`, and `RM7a` established the `native-abi` `1.2` baseline
(`58` symbols, `13` structs). The current `runtime/crates/collab-ffi`
implementation ships with the generated C11/C++17 header, machine-readable
manifest (`schemas/native-abi-v1.json`), static 3-slice Apple
`CArca9FFI.xcframework` (`macos-arm64`, `ios-arm64`, `ios-arm64-simulator` at
`minos 26.0`), and C11/C++17 consumer tests. SwiftUI (`macOS 26.0 / iOS 26.0`)
consumes `native-abi` `1.3` with executable conformance coverage, and WinUI 3
targets the same contract when a Windows build environment is available.

## WebAssembly runtime and Web Worker contract

[ADR-0020](../adrs/0020-wasm-runtime-and-worker-harness-contract.md) (`WASM0`, amended through `RM7a`)
defines the normative execution contract for `runtime/crates/collab-wasm` and
`connectors/typescript`:

- **Dual generated `wasm-bindgen` targets**: `tools/build_wasm_node_package.sh`
  produces both `--target nodejs` (`connectors/typescript/generated/`) and
  `--target web` (`connectors/typescript/generated/web/` with `"type": "module"`)
  from the same locked `wasm32-unknown-unknown` artifact.
- **WASM ABI `1.2`, read queries `1..=15`, and ADR-0029 ergonomics.**
  `collab-wasm` and `ArcaRuntime` expose `abiLayout`, `abiVersion` (`1.2`),
  `checkAbiVersion` (accepting `1.0`, `1.1`, and `1.2`), `abiCapabilities`
  (`0x000000e5`), runtime identity getters (`documentId`, `scopeId`, `actorId`),
  arbitrary canonical CBOR `setMark`, atomic batched `applyChanges`, R0
  projection methods (`projectionCursor`, `projectionSnapshot`,
  `transactProjectedHostCommand`, `applyChangesProjected`, and
  `validatePatchBatch`), session undo/redo and monotonic undo-mark methods
  (`canUndo`, `canRedo`, `closeUndoGroup`, `undo`, `redo`, `undoDepth`,
  `redoDepth`, `undoMark`, `undoToMark`), conditional host transactions
  (tag `20`), staged chunked commits (`commitTransactionChunked*`),
  `tombstoneSubtree`, budget telemetry (`budgetUsage`, `budgetReport`,
  `checkedBudgetReport`), canonical `SuccessorIdMap` encoding/decoding,
  structured sanitized refusal messages (`PreconditionFailed` subcode `(12, 1)`
  and `DocumentSealed` subcode `(12, 2)` matching the native status codes), and closed
  canonical CBOR decoders for read queries `1..=15` (including `resolveReference`,
  `effectiveRegistry`, `scopePolicy`, `subtreeRead`, `documentRead`, `readBatch`,
  `placementDiagnostics`, `anchorAt` and `resolveAnchor`).
- **Explicit browser and Web Worker initialization**: `--target web` supports
  synchronous `initSync({ module })` and asynchronous `init({ module_or_path })`
  (including `Response` with `Content-Type: application/wasm` for
  `WebAssembly.instantiateStreaming`) and fails closed with `WasmNotInitialized`
  if invoked before initialization.
- **Per-agent handle isolation, worker exit safety, and browser Web Worker support**:
  `ArcaRuntime` handles are bound to their hosting JavaScript execution agent
  (main thread or Worker) and reject `structuredClone` / `postMessage` transfer
  with `DataCloneError`. `runtime.free()` is idempotent, subsequent calls on a
  disposed handle fail closed with `RuntimeDisposed`, and all returned
  `Uint8Array` buffers are copied into standalone `ArrayBuffer` instances safe for
  `transferList` transfer. Both `ArcaWorkerRuntimeClient` (over `node:worker_threads`)
  and browser-clean `ArcaBrowserWorkerClient` + `attachBrowserWorkerHost` (over
  standard `WorkerLike` / `DedicatedWorkerGlobalScope` ports with zero `node:*`
  imports) share the FIFO-serialized worker message protocol and reject in-flight
  requests fail-closed with `WorkerTerminated` on unexpected worker exit or
  explicit termination.
- **Leak-free, clone-safe `ArcaError` normalization and CBOR bounds**: thrown
  `WasmError` handles are normalized at the TypeScript boundary into plain frozen
  objects with own enumerable `{ code, message }` properties plus structured
  numeric `{ status, subcode, primaryValue, secondaryValue }` diagnostics
  matching `ArcaErrorDetail`, immediately calling `.free()` on the underlying
  WASM error allocation. Pure-TypeScript `decodeCborRoot` enforces `64 MiB` input,
  nesting depth `64`, and `1,048,576` total values with structured
  `LimitExceeded` errors.

## Renderer lifecycle

A renderer subscribes to snapshot and patch streams. It MUST be able to rebuild from a snapshot when patches are lost or a schema version changes.

## Virtualization

The SDK SHOULD expose:

- component tree ranges;
- estimated block measurements;
- visible scope loading;
- placeholder components;
- asynchronous heavy component snapshots.

## Component renderer contract

A renderer declares supported `type_id` and version range, converts user input into semantic commands, and applies component-specific patches. It MUST NOT emit low-level replicated operations.

## R0 projection prerequisite

Connectors consume the instance-scoped cursor and `PatchBatchV1`
(`projection-patch-batch` v1) contract accepted in
[ADR-0015](../adrs/0015-projection-revisions-and-authoring-policy.md).
A gap, incompatible batch version, or different runtime instance requires a
`ProjectionSnapshot` resync (`arca_runtime_projection_snapshot` on the native C ABI,
`projectionSnapshot` on `collab-wasm`).
Indexed commands require the revision they read
(`arca_runtime_transact_projected_host_command` / `transactProjectedHostCommand`);
anchored commands may survive intervening edits. Hash attestation is explicit.
`R0` implements this contract in Rust, `RM6b` exposes `ArcaProjectionCursor`,
`arca_runtime_projection_cursor`, `arca_runtime_projection_snapshot`,
`arca_runtime_transact_projected_host_command`, `arca_runtime_apply_changes_projected`,
and `arca_validate_patch_batch` across `native-abi` `1.1`+ (currently `1.3`,
`ARCA_CAP_PROJECTION_REVISIONS_V1`), `RM6c` exposes the matching
`projectionCursor`, `projectionSnapshot`, `transactProjectedHostCommand`,
`applyChangesProjected`, and `validatePatchBatch` surface across `collab-wasm`
(`1.2` since `RM7a`), `ArcaRuntime`, `ArcaWorkerRuntimeClient`, and
`ArcaBrowserWorkerClient`, and `RM6d`/`RM7` expose the matching projection and
session undo/redo surface across `ArcaRuntimeHandle`, `ArcaEngineExecutor`,
`ArcaDocumentActor`, and `@Observable` per-block projections in
`connectors/swiftui`.

## K0–K2 component-kernel prerequisite

SPEC-003 and [ADR-0016](../adrs/0016-block-kernel-component-contract.md) pin
component identity and exact schema independently from renderer availability. A
renderer may expose an opaque placeholder for a registry-valid component using a
supported kernel state profile; it must preserve identity, state and references. An
unavailable definition is not equivalent to a missing renderer and cannot be
silently treated as mutable known-valid state. `K1` ([ADR-0017](../adrs/0017-block-kernel-state-and-snapshot-v3.md))
implements registry, envelope storage and capability queries, and `K2`
([ADR-0018](../adrs/0018-block-kernel-v2-placement-and-lifecycle.md)) implements
deterministic `RMoveList`/`RTree` placement and lifecycle semantics. Together
they form the Block Kernel, the only document model, persisted at
canonical-state epoch `4` (ADR-0021). With `ABI0`, `FFI0`, and `WASM0` complete,
full semantic binding adoption proceeds through `W1.3–W1.8`. Capability discovery
never grants authorization.
