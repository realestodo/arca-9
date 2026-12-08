# ADR-0029: Host Command and Read Ergonomics, Budget Telemetry, SuccessorIdMap, Actor Reuse, and Atomic Large Writes

Status: Accepted
Accepted: 2026-12-05 (owner approval of Wave 3 Group 2A capabilities)
Date: 2026-12-05
Owners: Wave 3 Host Ergonomics, Actor Reuse, and Large Writes (Group 2A: Items 4, 6, 7, 8 + Addition A, 10, Q(a) + Addition C)
Amends: [ADR-0021](./0021-single-current-contract-before-first-release.md) (single current contract, in place), [ADR-0022](./0022-generic-component-contract.md) (host-command and read-query grammars, budget telemetry), [ADR-0026](./0026-sealed-documents-and-successors.md) (`SuccessorIdMap` canonical encoding, provider persistence, and wire exposure), [SPEC-002](../specs/002-replication-model.md), [SPEC-006](../specs/006-transactions-commands-patches.md), [SPEC-007](../specs/007-sync-protocol.md), [SPEC-008](../specs/008-sync-relay.md), [SPEC-009](../specs/009-storage-provider-contract.md), [SPEC-012](../specs/012-native-rendering-sdk.md), [SPEC-013](../specs/013-security-authz.md).

## Context

Production hosts integrating ArcaNine across server gateways, thin clients, browser editors, and native clients encounter six concrete capability gaps above the canonical replication layer:

1. **Multi-round-trip reads and the 1 MiB `ReadResponse` cliff (Item 6):** Before this ADR, `read-query` exposed nine single-entity queries (`1..=9`), requiring hundreds of round-trips to read a section subtree or whole document over a thin connection. Moreover, `collab-ws` rejects any single `ReadResponse` exceeding `effective_peer_max` (default `1 MiB`) with `LimitExceeded`, preventing single-request whole-document reads on large documents without chunked response framing.
2. **Conditional writes without protocol-wide compare-and-swap (Item 4):** `TransactionPrecondition` (`FrontierEquals`, `TextEquals`, `ComponentLifecycle`, `FieldValueEquals`) existed only in local Rust APIs and could not travel in canonical `host-command` payloads, WASM/C ABI calls, thin `CommandRequest`, or embedded `ChangeBatch` submissions. Server and section writers also lacked a 32-byte subtree-scoped compare-and-swap predicate (`SubtreeHashEquals`) so concurrent edits to Section B never reject conditional writes to Section A.
3. **Undo checkpointing, refusal detail loss, and unexposed `PlacementDiagnostic` (Item 10):**
   - `UndoStack` (capped at `1,000` entries) exposed only `can_undo`/`can_redo`/`undo`/`redo`/`close_undo_group`. Raw depth counts are unsafe for mid-session rollback checkpoints due to ring-buffer eviction, `continues()` transaction merging, empty-entry pruning, and manual undo-plus-branching.
   - Local authoring ALREADY refuses disallowed slot placements at command time via `kernel.placement_would_skip` with `InvalidComponentPlacement` (status `24`, subcode `8`), mutating nothing; skipping to `Detached` and recording a `PlacementDiagnostic` occurs only during remote replicated replay for CRDT convergence ([ADR-0018](./0018-block-kernel-v2-placement-and-lifecycle.md)). The real gaps were that unit `ComponentKernelError` variants stripped field, slot, component, and `PlacementConflictReason` detail from host/relay diagnostics, `collab-wasm` collapsed `PreconditionFailed` and `DocumentSealed` into `(12, 0)` instead of matching C ABI `(12, 1)` and `(12, 2)`, and `PlacementDiagnostic` was unexposed on `read-query`, WASM, and C ABI.
4. **Budget telemetry, subtree reclamation, and `SuccessorIdMap` exposure (Item 8 + Addition A):**
   - `MAX_LIVE_COMPONENTS = 65,536` counts `Attached + Detached`, while `MAX_TOMBSTONED_COMPONENTS = 65,536` is a separate lifetime cap; tombstoning a parent cascades descendants to `Detached` so concurrent remote rescues remain CRDT-valid. Budget usage and warning tiers (`Ok`, `SoftWarning70`, `Critical90`, `HardLimit`) existed internally in `collab-runtime` but were not exposed on thin `ReadRequest`, WASM, or C ABI.
   - When a scope seals into a clean-genesis successor ([ADR-0026](./0026-sealed-documents-and-successors.md)), every `ComponentId`, `TextId`, and `CommentId` rotates deterministically via `seed_actor_id`. `seed_successor_from_snapshot` already computed `SuccessorIdMap` (`components`, `texts`, `comments`, `seed_text_runs`), but it was neither encoded canonically, persisted in `arca_sealed_scopes`, delivered on `ScopeLineage`, nor queryable by offline hosts reconnecting later.
5. **Actor growth cliffs and per-write `ActorId` churn (Q(a) + Addition C):**
   - `DecodeLimits::frame` capped `max_array_entries` at `16,384`, so a scope that accumulated `16,385` distinct actors failed `VersionSummary` decoding with `LimitExceeded(cbor_array_entries)`, permanently breaking embedded catch-up.
   - Allocating a fresh `ActorId` per write or per ephemeral thin session adds `15+` CBOR values per write in `snapshot-blob@4`, exhausting `SnapshotValues` (`1,048,576`) near `~86,500` writes, whereas one stable actor stream occupies `7` CBOR values total and sustains `>1.5M` changes.
6. **Large atomic writes hitting four 256 KiB–1 MiB ceilings (Item 7):** Large imports and multi-thousand-operation section replacements hit four separate ceilings: `MAX_INSERT_RUN_BYTES_V1 = 256 KiB`, `DecodeLimits::change` (`1 MiB` CBOR input on `decode_host_command`), `DEFAULT_MAX_FRAME_BYTES = 1 MiB`, and `MAX_CHANGE_BYTES_V1 = 1 MiB` / `MAX_OPERATIONS_PER_CHANGE_V1 = 4,096`.

All six gaps can be solved cleanly in `sync-protocol-frame` version `4`, `host-command`, `read-query`, runtime/relay APIs, and provider seal metadata **without modifying any durable canonical format or frozen ABI header**: `change-body@2`, `canonical-state@4`, `snapshot-blob@4`, `schemas/component-registry-official.json` (currently pinned at SHA-256 `3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282` following [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 2; unchanged by this ADR), `hash_domains`, and `native-abi` `1.2` (`arcanine_ffi.h`) remain 100% unchanged by this ADR.

## Decision

The single pre-1.0 contract is extended additively in place per [ADR-0021](./0021-single-current-contract-before-first-release.md) decision 5. All additions are registered in [`schemas/wire-protocol.cddl`](../schemas/wire-protocol.cddl) and [`schemas/contract-versions.json`](../schemas/contract-versions.json) (and its vendored mirror [`runtime/crates/collab-snapshot/schemas/contract-versions.json`](../runtime/crates/collab-snapshot/schemas/contract-versions.json)). Frame tags `27..=30` and `39..=41` remain reserved for Wave 4 (`ADR-0030`: per-scope change feed and named checkpoints).

---

### 1. Bulk and Batched Read Queries with Snapshot-Anchored Chunked Streaming (Item 6)

#### 1.1 `read-query` tags `10`, `11`, `12` (`schemas/wire-protocol.cddl`)

`read-query` is factored into `read-query-single` and non-nesting `read-batch-query` so nested batches are rejected by the CDDL grammar as well as the codec:

```cddl
read-query = read-query-single
           / read-batch-query
read-query-single =
             [1, component-id]
           / [2, placement-target]
           / [3, text-id]
           / [4]
           / [5, comment-id]
           / [6]
           / [7, component-id, field-name]
           / [8]
           / [9]
           / [10, component-id, include-texts: bool, include-comments: bool, max-depth: (uint / null)]
           / [11, include-texts: bool, include-comments: bool, include-detached: bool, include-registry: bool]
           / [13]
read-batch-query = [12, queries: [+ read-query-single]]

subtree-view = [
  root: component-id,
  components: [* component-view],
  texts: [* text-view],
  comments: [* comment-view]
]
document-view = [
  root-children: [* component-id],
  root-texts: [* text-id],
  components: [* component-view],
  texts: [* text-view],
  comments: [* comment-view],
  registry: (effective-registry-view / null)
]
read-batch-view = [* bstr]
```

Normative semantics (pure functions of canonical state):

1. **`SubtreeRead` (tag `10`):** Performs an iterative breadth-first or depth-first traversal starting from `component-id` respecting `max-depth` (`null` = unlimited, `0` = `root` only, `d` = `root` plus attached descendants up to depth `d`). Returns `UnknownComponent` if `component-id` does not exist. Collects `root` plus every visited attached descendant `component-view`, optionally all owned `text-view`s of those visited components (`include-texts = true`), and optionally all `comment-view`s anchored on those owned texts (`include-comments = true`). `components`, `texts`, and `comments` are strictly sorted ascending by their 16-byte IDs.
   - **Canonical subtree hash:** `subtree_hash(component_id, include_texts, include_comments, max_depth)` is defined as raw `SHA-256(canonical_cbor(subtree-view))`. Item 4's `SubtreeHashEquals` precondition uses this exact function.
2. **`DocumentRead` (tag `11`):** Returns `root-children` (current `ScopeRoot` child order), `root-texts` (sorted ascending by `text-id`), `components` (every `Attached` component, plus `Detached` components when `include-detached = true`; `Tombstoned` components are excluded), `texts` (when `include-texts = true`: `root-texts` plus owned texts of all included components), `comments` (when `include-comments = true`: all comments anchored on included texts), and `registry` (`effective-registry-view` when `include-registry = true`, else `null`). `components`, `texts`, and `comments` are strictly sorted ascending by their 16-byte IDs.
3. **`ReadBatch` (tag `12`):** Evaluates `1..=256` non-nesting `read-query-single` entries against a single immutable state snapshot and returns `[* bstr]` containing the canonical CBOR view bytes for each query in request order. Empty batches, batches exceeding `256` queries, and nested tag `12` queries are rejected before evaluation.

Existing `arca_runtime_read` (`native-abi` `1.2`) and `WasmRuntime.read` accept tags `10..=13` with zero ABI symbol changes.

#### 1.2 Snapshot-anchored chunked streaming (`ReadStreamStart` tag `31`, `ReadStreamChunk` tag `32`)

```cddl
read-stream-start-frame = frame-envelope<31, [
  kernel-state-hash,
  total-bytes: uint .gt 0,
  view-sha256: id32
]>
read-stream-chunk-frame = frame-envelope<32, [
  offset: uint,
  data: bstr .size (1..16777216),
  done: bool
]>
```

- When answering `ReadRequest` (tag `18`), the relay acquires an `O(1)` immutable `Snapshot` handle under a brief shared room lock and builds the canonical `view_bytes` (and `kernel_state_hash`) off-lock on a bounded blocking worker.
- If the encoded `ReadResponse` (tag `19`) fits within `effective_peer_max`, the relay emits `ReadResponse` (100% backwards-compatible).
- If `ReadResponse` would exceed `effective_peer_max` and `view_bytes.len() <= 64 MiB` (`DecodeLimits::snapshot` ceiling), the relay emits `ReadStreamStart` (tag `31`, echoing `request_id`, carrying `kernel_state_hash`, `total_bytes`, and `view_sha256 = SHA-256(view_bytes)`), followed by contiguous non-empty `ReadStreamChunk` frames (tag `32`, echoing `request_id`, each frame `<= effective_peer_max`, `done = true` only on the final chunk) using backpressure-aware delivery bounded by the session idle timeout.
- Receivers MUST enforce `total_bytes <= 64 MiB`, contiguous offsets summing to `total_bytes`, and exact `SHA-256(reassembled) == view_sha256` before decoding `view_bytes` with `DecodeLimits::snapshot`. If `view_bytes` exceeds `64 MiB`, the relay returns `LimitExceeded`.

---

### 2. Conditional Atomic Writes (Item 4)

#### 2.1 Hard CRDT invariant

Preconditions are **commit/acceptance-time guards only**. They MUST NEVER be persisted inside `change-body@2`, `canonical-state@4`, or `snapshot-blob@4`, so replicated CRDT replay remains 100% arrival-order independent.

#### 2.2 `host-command` tag `20` and `host-precondition` tags `0..=7`

```cddl
host-command = host-step-command / host-transaction / host-conditional-transaction
host-conditional-transaction = [20, [
  preconditions: [+ host-precondition],
  commands: [+ host-step-command]
]]
component-lifecycle-expected = 0 / 1 / 2
host-precondition =
    [0, [* change-id]]                                                                           ; FrontierEquals
  / [1, kernel-state-hash]                                                                       ; StateHashEquals
  / [2, text-id, expected: tstr]                                                                 ; TextEquals
  / [3, text-id, expected-sha256: id32]                                                          ; TextHashEquals
  / [4, component-id, expected: component-lifecycle-expected]                                    ; ComponentLifecycle
  / [5, component-id, field: field-name, key: (tstr / null), expected: mark-value]               ; FieldValueEquals
  / [6, placement-target, expected: [* component-id]]                                            ; SlotChildrenEquals
  / [7, component-id, include-texts: bool, include-comments: bool, max-depth: (uint / null), expected-subtree-sha256: id32] ; SubtreeHashEquals
```

- `host-conditional-transaction` (tag `20`) requires `1..=64` preconditions and `1..` non-nesting `host-step-command` entries. Empty preconditions, `> 64` preconditions, empty commands, or nested tag `14`/`20` commands are rejected at decode/admission.
- Precondition semantics:
  - `0` (`FrontierEquals`): current scope frontier heads (sorted ascending, unique) equal the given list.
  - `1` (`StateHashEquals`): current canonical `KernelStateHash` equals the given 32-byte hash.
  - `2` (`TextEquals`): visible UTF-8 text of `text-id` equals `expected` (missing text fails precondition).
  - `3` (`TextHashEquals`): `SHA-256(canonical_cbor(text-view))` of `text-id` equals `expected-sha256` (covering visible text, marks, and inline atoms; missing text fails precondition).
  - `4` (`ComponentLifecycle`): lifecycle of `component-id` equals `0` (`Attached`), `1` (`Detached`), or `2` (`Tombstoned`) (missing component fails precondition).
  - `5` (`FieldValueEquals`): visible field register (`key = null`) or map entry (`key = Some(k)`) of `component-id` equals `expected` (`[0]` = absent/cleared, `[1, value]` = visible canonical value).
  - `6` (`SlotChildrenEquals`): ordered attached children of `placement-target` equal `expected` exactly.
  - `7` (`SubtreeHashEquals`): `subtree_hash(component-id, include-texts, include-comments, max-depth)` equals `expected-subtree-sha256` (missing component fails precondition). Concurrent edits outside that subtree leave the hash unchanged so independent sections never block each other.
- Execution surfaces:
  - Existing `arca_runtime_transact_host_command` (`native-abi` `1.2`), `WasmRuntime.transactHostCommand*`, and thin `CommandRequest::Execute` accept tag `20` automatically with zero new C ABI symbols or thin wire frames.
  - Under the exclusive room lock on the relay (`room.write_owned()`), all preconditions are evaluated atomically against the live state before lowering or provider append. Any failed precondition leaves document state, actor sequences, and undo stacks untouched and returns non-terminal `Nack("PreconditionFailed", "<sanitized reason>")` while keeping the thin session open.
  - `SPEC-013` `comment`-only and `structural` authorization inspect `host-conditional-transaction`'s inner `commands` identically to `host-transaction` (tag `14`).
  - `collab-wasm` aligns error subcodes with C ABI `1.2`: `PreconditionFailed` reports `(status = 12, subcode = 1)` and `DocumentSealed` reports `(status = 12, subcode = 2)`.

#### 2.3 Optional embedded `ConditionalChangeBatch` (frame tag `26`)

```cddl
conditional-change-batch-frame = frame-envelope<26, [
  changes: [+ bstr],
  preconditions: [+ host-precondition]
]>
```

- Accepted on embedded (`ClientHello`) sessions with a non-null `request_id` (`1..=64` preconditions; non-empty `changes`). Requires `SPEC-013` `write` (plus `structural` if any change contains operation `132` or hits `scope_policy.protected_definitions`).
- Under `room.write_owned()`, the relay evaluates all preconditions BEFORE validating or appending `changes`. On mismatch, the relay mutates nothing and answers with `Nack("PreconditionFailed", "<sanitized reason>")`.
- Because an embedded client has already committed locally and advanced `actor_sequence`, a rejected `ConditionalChangeBatch` requires the client to resync from the room snapshot and rotate `ActorId` if the local change could otherwise collide. Thin `CommandRequest::Execute` with `host-command` tag `20` is therefore the recommended primary surface for conditional server and section writes.

---

### 3. Monotonic `UndoMark`, Structured Refusal Details, and `PlacementDiagnostics` (Item 10)

#### 3.1 Monotonic `UndoMark` and stack depths

- Every entry pushed onto `UndoStack` receives a strictly monotonic session-scoped `id: u64` starting at `1`. When the `1,000`-entry ring buffer evicts an oldest entry, `max_evicted_id` advances to that entry's `id`.
- `undo_depth() -> usize` and `redo_depth() -> usize` report current stack sizes without mutating state.
- `undo_mark() -> u64` calls `close_undo_group()` (so subsequent edits can never coalesce into the entry at or below the mark via `continues()`) and returns the top undo entry's `id`, or `0` if the undo stack is empty.
- `undo_to_mark(mark_id: u64) -> Result<UndoToMarkResult>` (plus `_deferred_hash` and gated relay twins):
  - Returns `Err(CollabError::UndoMarkEvicted)` when `(mark_id > 0 && mark_id <= max_evicted_id)` or `(mark_id == 0 && max_evicted_id > 0)`.
  - Returns `Err(CollabError::UndoMarkStale)` when `mark_id > 0` and no entry currently in the undo stack has `entry.id == mark_id` (for example, after manual undo past the mark followed by new branching edits).
  - Returns an empty no-op `UndoToMarkResult` (zero changes) when the top entry already has `id == mark_id` (or `mark_id == 0` and the undo stack is empty).
  - Otherwise pops and replays undo entries strictly above `mark_id` until the top entry equals `mark_id` (or empty when `mark_id == 0`), returning all produced `change_ids`, `changes`, aggregated `patches`, final `state_hash` (optional in deferred mode), `can_undo`, `can_redo`, `undo_depth`, and `redo_depth`.
- Thin wire framing (`CommandRequest` kinds `5` and `6`, `UndoMarkResponse` tag `42`):

```cddl
; Added to command-request-payload:
;   / [5]                 ; CreateUndoMark
;   / [6, mark-id: uint]  ; UndoToMark

undo-mark-response-frame = frame-envelope<42, [
  mark-id: uint,
  undo-depth: uint,
  redo-depth: uint,
  change-ids: [* change-id],
  kernel-state-hash,
  patches: bstr,
  can-undo: bool,
  can-redo: bool
]>
```

- `CommandRequest [5]` and `[6, mark-id]` require `SPEC-013` `write` (and `structural` if rollback operations touch `scope_policy.protected_definitions`). `UndoMarkEvicted` and `UndoMarkStale` return non-terminal `Nack("UndoMarkEvicted", "reason=undo_mark_evicted;")` / `Nack("UndoMarkStale", "reason=undo_mark_stale;")` without closing the thin session. On `ServiceWriter` sessions (Section 5), undo/redo/mark requests are rejected with `Nack("Rejected")` because a shared service writer has no per-session undo stack.

#### 3.2 Structured sanitized refusal details and `read-query` tag `13` (`PlacementDiagnostics`)

- `DocumentRuntime` retains structured sanitized refusal metadata (`last_error_detail()` / `last_error_message()`) whenever a local command, transaction, or placement fails:
  - Placement refusals record `reason` (`PlacementConflictReason`, mapped to `ArcaErrorDetail.primary_value = 1..=6` where `6 = DuplicateSiblingKey`), `component_id`, `parent_id`, `slot`, and `child_type_id`.
  - Envelope and reference refusals record `component_id`, `field`, `map_key`, and `reason`.
  - Formatted diagnostics use sanitized `key=value;` ASCII/UTF-8 pairs (for example `reason=slot_constraint_violation;component=<hex>;parent=<hex>;slot=<slot>;child_type=<type_id>`) surfaced in `WasmError.message`, relay `Nack.diagnostic`, and future `native-abi` `1.3` `arca_runtime_last_error_message`. Diagnostics MUST NEVER include document text content, raw filesystem paths, SQL strings, or Rust `Debug` dumps.
- `read-query` tag `13` exposes `DocumentRuntime::placement_diagnostics()` in `O(1)` across Rust, C ABI `1.2`, WASM, and thin clients:

```cddl
; Added to read-query-single:
;   / [13]   ; answered by placement-diagnostics-view

placement-diagnostic-view = [
  operation-id,
  component-id,
  reason: placement-conflict-reason,
  target: (placement-target / null)
]
placement-diagnostics-view = [* placement-diagnostic-view]
```

---

### 4. Budget Telemetry, `tombstone_subtree`, and Canonical `SuccessorIdMap` (Item 8 + Addition A)

#### 4.1 Retaining ADR-0026 sealing for canonical component reclamation

In-place component deletion within `canonical-state@4` is intentionally NOT adopted:
- Cascading tombstoned parents' descendants to `Detached` is required by [ADR-0018](./0018-block-kernel-v2-placement-and-lifecycle.md) so concurrent peer moves can rescue descendants and `Restore` remains exact.
- `Snapshot::decode_canonical` replays `component_placement.log` and rejects missing component envelopes; dropping envelopes in place without a causal-stability horizon causes divergence against offline peers, while a causal-stability horizon forces the same offline-reapply UX as [ADR-0026](./0026-sealed-documents-and-successors.md) sealing plus a breaking `canonical-state@5` epoch bump.

Instead, hosts combine three capabilities:
1. **Full budget telemetry (`ReadRequest [2]` -> `budget-report-view`):**

```cddl
; Added to read-request-payload:
;   / [2]   ; BudgetReport -> answered by ReadResponse carrying budget-report-view

; 0 = Ok, 1 = SoftWarning70, 2 = Critical90, 3 = HardLimit
budget-tier = 0 / 1 / 2 / 3
budget-dimension-view = [
  name: tstr,
  used: uint,
  hard-limit: uint,
  reserve-limit: uint,
  tier: budget-tier
]
budget-report-view = [
  version: 1,
  highest-tier: budget-tier,
  dimensions: [+ budget-dimension-view]
]
```

   - Exposed via `DocumentRuntime::budget_report_cbor()`, `collab-wasm` (`budgetUsage`, `budgetReport`, `checkedBudgetReport`), thin `ReadRequest [2]` (authorized by `SPEC-013` `read`, answered by `ReadResponse` carrying canonical `budget-report-view`), and planned for `native-abi` `1.3` (`arca_runtime_budget_report`) in Wave 5.
2. **Atomic `tombstone_subtree` helper:** `DocumentRuntime::tombstone_subtree(root, undoable)` (and `collect_tombstone_subtree_commands(root)` for WASM/TS/thin callers) walks attached descendants bottom-up (post-order) and emits `Command::TombstoneComponent` for every attached descendant followed by `root` in one atomic transaction (respecting `scope_policy.protected_definitions` and `AuthoringPrivileges`), freeing `live_components` headroom when concurrent descendant rescue is unwanted.
3. **Proactive ADR-0026 seal rotation** when `Critical90` fires, paired with `SuccessorIdMap` below so hosts remap external references seamlessly.

#### 4.2 Canonical `SuccessorIdMap` and durable/wire exposure (Addition A)

```cddl
seed-text-run-span = [
  start-scalar: uint,
  scalar-len: uint,
  operation-id
]
successor-id-map = [
  version: 1,
  components: [* [component-id, component-id]],
  texts: [* [text-id, text-id]],
  comments: [* [comment-id, comment-id]],
  seed-text-runs: [* [text-id, [* seed-text-run-span]]]
]

; Backward-compatible optional 3rd element on ScopeLineage (tag 23):
scope-lineage-payload =
    [predecessor: (predecessor-link / null), seal: (seal-link / null)]
  / [predecessor: (predecessor-link / null), seal: (seal-link / null), successor-id-map: (bstr / null)]

; Queryable for any sealed scope (tags 43..44):
successor-id-map-request-frame = frame-envelope<43, null>
successor-id-map-response-frame = frame-envelope<44, [
  sealed-state-hash: kernel-state-hash,
  successor-document-id: document-id,
  successor-scope-id: scope-id,
  map-bytes: bstr
]>
```

- **Canonical ordering:** `components`, `texts`, and `comments` are `[old_id, new_id]` pairs sorted strictly ascending by `old_id` bytes; `seed-text-runs` is sorted strictly ascending by successor `text-id` bytes with each inner span list strictly ascending and non-overlapping by `start-scalar` (`scalar-len > 0`). Registered in `schemas/contract-versions.json` under `supporting_profiles["successor-id-map"]` (`version: 1`).
- **Provider persistence (`SPEC-009`):** `ScopeSealRecord` gains optional `successor_id_map: Option<Vec<u8>>` (`None` when omitted for legacy records). `PostgresProvider` adds nullable `successor_id_map BYTEA` to `arca_sealed_scopes` alongside an idempotent `ALTER TABLE <t_sealed_scopes> ADD COLUMN IF NOT EXISTS successor_id_map BYTEA;` migration statement in `schema_sql_for`; `FileSystemProvider` stores it inside `seal.meta`; `MemoryProvider` stores it in memory. `DurableDocumentStore` exposes `read_successor_id_map(doc, scope) -> ProviderResult<Option<Vec<u8>>>`.
- **Wire delivery:**
  - `ScopeLineage` (tag `23`) preserves 100% compatibility with existing 2-element frames `[predecessor, seal]`; when a seal carries a `successor_id_map` that fits within `effective_peer_max`, the relay MAY attach it in the optional 3rd element `[predecessor, seal, map_bytes]` (and omits or sets `null` when absent or when attaching it would exceed `effective_peer_max`, allowing the client to fetch it explicitly).
  - Connected or reconnecting offline hosts query `SuccessorIdMapRequest` (tag `43`, `request_id` non-null, requires `SPEC-013` `read`) on a sealed scope. The relay responds with `SuccessorIdMapResponse` (tag `44`, echoing `request_id`, carrying `[sealed-state-hash, successor-document-id, successor-scope-id, map-bytes]`) when the response fits within `effective_peer_max`, falls back to `ReadStreamStart`/`ReadStreamChunk` (tags `31..=32`, carrying the canonical `successor-id-map` bytes) when `SuccessorIdMapResponse` would exceed `effective_peer_max`, or returns `Nack("Rejected")` when the scope is not sealed or has no stored `successor_id_map`.
  - Exposed in `collab-wasm` and `@arca9/collab` in Wave 3, reused by Wave 4 checkpoint-seeded restore (`ADR-0030`), and exposed in `native-abi` `1.3` in Wave 5.

---

### 5. `VersionSummary` Actor Scaling, Device `ActorId` Reuse, and `ServiceWriter` (Q(a) + Addition C)

#### 5.1 `VersionSummary` scaling decode profile

- `collab-codec` defines `DecodeLimits::version_summary(max_cbor_bytes)` with `max_array_entries = 262,144`, `max_values = 1,048,576`, `max_depth = 16`, and an internal codec ceiling of up to `64 MiB`, used exclusively when decoding `VersionSummary` (tag `3`) frames. The WebSocket transport and relay wire cap of `16 MiB` is enforced in `collab-ws` via `MAX_VERSION_SUMMARY_BYTES` (`16 * 1024 * 1024`).
- `DecodeLimits::frame` (`max_array_entries = 16,384`, `max_values = 131,072`) and `DecodeLimits::change` remain unchanged, preserving every existing DoS bound and limit-rejection golden vector while preventing scopes with `> 16,384` actors from bricking embedded catch-up.

#### 5.2 Backward-compatible `ClientOpen` options (`device-id` slot reuse & `ServiceWriter`)

```cddl
client-device-id = tstr .size (1..128)
; 0 = SessionActor (default), 1 = ServiceWriter (room-managed reusable stateless writer)
client-open-actor-mode = 0 / 1
client-open-options = {
  ? 0 => client-device-id,
  ? 1 => client-open-actor-mode
}
client-open-payload =
    [max-frame-bytes: uint, presence: bool]
  / [max-frame-bytes: uint, presence: bool, options: client-open-options]
client-open-frame = frame-envelope<14, client-open-payload>
```

- Existing 2-element `ClientOpen` frames remain 100% valid and default to `device_id = None, actor_mode = SessionActor (0)`.
- **Thin per-`(sub, device_id)` lowest-unused-slot reuse (`actor_mode = 0` with `device_id` present):**
  - Safe under `RelayRoom`'s exclusive `room.write_owned()` and [ADR-0031](./0031-relay-and-provider-production-operations.md) single-room fenced leases.
  - The relay finds the lowest non-negative slot `k = 0, 1, ...` not currently held by another open thin session for the same `(principal_namespace, device_id)` (where `principal_namespace` is the verified Room Ticket `sub` when authenticated, or an unauthenticated local namespace in dev mode), derives a deterministic non-zero 16-byte `ActorId` for `(document_id, scope_id, principal_namespace, device_id, k)`, syncs its sequence from `actor_max[actor_id] + 1`, holds slot `k` exclusively until the socket closes, and releases slot `k` on disconnect so future reconnects reuse slot `0` with zero `ActorFork`.
  - Principal attribution ALWAYS comes from the verified Room Ticket `sub` (and `ChangeMetadata.principal_id`), never from `ActorId`:
    - On every authenticated thin mutation (`Execute`, `BulkCommandCommit`, `ExecuteReapplyPlan`, `Undo`, `Redo`, `UndoToMark`) under both `SessionActor` and `ServiceWriter`, the relay stamps `ChangeMetadata.principal_id = MetadataValue::Text(ticket.sub)` (and `origin = "service-writer"` or `"thin"` for execute/bulk/reapply; `"undo"` / `"redo"` for replay) into the authored `ChangeRecord` before persistence.
    - On authenticated embedded writes (`ChangeBatch`, `ConditionalChangeBatch`, `ChangeGroupCommit`), the client stamps `principal_id` locally via `DocumentRuntime::set_principal_id` / `WasmRuntime.setPrincipalId` (auto-populated from ticket `sub` in `ArcaRelaySyncSession`), and the relay enforces BEFORE persistence: mismatched `principal_id != ticket.sub` is ALWAYS refused (`Nack("Forbidden", "reason=principal_mismatch;")`), and missing `principal_id` fails closed (`Nack("Forbidden", "reason=principal_required;")`) unless dev-only `--allow-unattributed-embedded` (NEVER for production) is enabled.
- **Room-managed reusable `ServiceWriter` (`actor_mode = 1`):**
  - Opt-in mode for stateless backend gateways and automated writers.
  - All `ServiceWriter` writes in a room execute sequentially under `room.write_owned()` using a single deterministic room-managed non-zero `ServiceWriter` `ActorId` derived for `(document_id, scope_id)` (synchronized via `actor_max[service_writer_actor] + 1`).
  - `1,000,000` stateless gateway writes produce **one** actor stream (`7` CBOR values in `snapshot-blob@4`) with zero `ActorFork`.
  - Because the writer actor is shared across stateless callers, `ServiceWriter` sessions maintain no per-session `UndoStack`: `CommandRequest` `Execute`/`ExecuteReapplyPlan` MUST pass `undoable = false` (or ignore undo recording), and `Undo`/`Redo`/`CloseUndoGroup`/`CreateUndoMark`/`UndoToMark` are refused with `Nack("Rejected")`.

#### 5.3 Embedded client device-level `ActorId` reuse (Addition C)

Embedded connectors (`@arca9/collab`, `@arca9/react` in Wave 3; `Arca9SwiftUI` in Wave 5) reuse a persisted device-local `ActorId` per `(document_id, scope_id)` under a strict fail-closed `ActorFork`-prevention protocol:

1. **Exclusive device lock:** Acquire a non-blocking exclusive cross-tab/cross-process lock scoped to `(document_id, scope_id)` (Web Locks API `navigator.locks.request(..., { ifAvailable: true })` in browsers; `flock` / lockfile in native and Node runtimes).
2. **Three-part reuse invariant:** Reuse the persisted `ActorId` ONLY when ALL three conditions hold:
   - the exclusive lock is currently held by this session;
   - no dirty / ambiguous-send marker exists from a previous unacknowledged disconnect or timeout; and
   - initial relay catch-up (`VersionSummary` → `CatchUpBatch(done=true)` / `SnapshotEnd`, advancing `sync_next_sequence`) has completed BEFORE the session's first local commit.
3. **Fail-closed rotation:** If another tab holds the lock, an edit is authored offline before catch-up completes, an outbound batch encounters an ambiguous transport failure/timeout before `Ack`, or local storage is cleared or unavailable, the connector MUST allocate a fresh random `ActorId` and mark the prior actor retired for that device slot.

---

### 6. Atomic Large Writes Without Raising `change-body@2` Ceilings (Item 7)

#### 6.1 Unchanged `change-body@2` ceilings

`MAX_CHANGE_BYTES_V1 = 1 MiB`, `MAX_OPERATIONS_PER_CHANGE_V1 = 4,096`, `MAX_INSERT_RUN_BYTES_V1 = 256 KiB`, `DEFAULT_MAX_FRAME_BYTES = 1 MiB`, `DecodeLimits::change`, and every existing limit-rejection golden vector stay **100% unchanged**.

#### 6.2 Automatic `InsertText > 256 KiB` splitting and staged chunked commits

1. **UTF-8 scalar-boundary splitting (`lower.rs`):** When `Command::InsertText` carries UTF-8 bytes exceeding `MAX_INSERT_RUN_BYTES_V1` (`262,144` bytes), command lowering splits the payload along valid UTF-8 scalar boundaries into consecutive `TextInsertRun` (`32`) operations of at most `256 KiB` each, chaining each chunk's `left_origin` onto the last atom of the preceding chunk while preserving exact visible text and canonical determinism.
2. **Staged multi-change chunked commit (`commit_transaction_chunked*`, `transact_chunked_gated`):**
   - Lowered operations that fit within a single change (`<= CHUNK_MAX_OPS` and `<= CHUNK_MAX_BYTES`) commit as one change.
   - Larger transactions are partitioned into chained `ChangeRecord`s bounded by soft ceilings `CHUNK_MAX_OPS = 2,048` operations and `CHUNK_MAX_BYTES = 524,288` (`512 KiB`) canonical bytes per chunk, sharing one `transaction_id`, carrying consecutive `actor_sequence` values, and with each chunk `i > 0` depending directly on chunk `i - 1`'s `ChangeId`.
   - Every chunk is staged atomically under ONE `SilentRecordBatch` rollback savepoint, ONE budget check, and ONE provider `append_validated_batch` SQL transaction (rolling back every chunk on any validation, budget, or persistence failure), and records ONE session undo group.
3. **Advisory `arcanine.atomic-group.v1` metadata (`ChangeMetadata.extension`, key `255`):**
   - When a chunked commit emits `count > 1` chunks, each chunk's `ChangeMetadata.extension` (`key 255`) carries:
     ```text
     {
       "kind": "arcanine.atomic-group.v1",
       "group_id": bstr .size 16,
       "index": uint,     ; 0..count-1
       "count": uint      ; >= 2
     }
     ```
   - This metadata is strictly advisory: CRDT admission and canonical state convergence are identical whether chunks arrive together or individually. Embedded replicas MAY buffer chunks belonging to an incomplete group (`0..count-1`) before emitting UI patches so renderers never flash partially applied bodies, with a bounded timeout/size fallback.

#### 6.3 Streamed wire upload frames (`BulkCommand*` tags `33..=35`, `ChangeGroup*` tags `36..=38`)

```cddl
bulk-command-start-frame = frame-envelope<33, [
  upload-id: uint,
  total-bytes: uint .gt 0,
  sha256: id32,
  undoable: bool,
  undo-group: (tstr / null)
]>
bulk-command-chunk-frame = frame-envelope<34, [
  upload-id: uint,
  offset: uint,
  data: bstr .size (1..16777216),
  done: bool
]>
bulk-command-commit-frame = frame-envelope<35, [
  upload-id: uint
]>
change-group-start-frame = frame-envelope<36, [
  group-id: id16,
  total-changes: uint .gt 0,
  total-bytes: uint .gt 0
]>
change-group-chunk-frame = frame-envelope<37, [
  group-id: id16,
  index: uint,
  changes: [+ bstr],
  done: bool
]>
change-group-commit-frame = frame-envelope<38, [
  group-id: id16
]>
```

- **Upfront ceilings & >16,384 created identities:**
  - Open local transactions (`beginTransaction` -> `execute*` -> `commitTransactionChunked`) are bounded upfront by canonical document budgets (`live_components = 65,536`, `snapshot_values = 1,048,576`, `snapshot_bytes = 64 MiB`), refusing atomically under `SilentRecordBatch` with zero local state mutation on overflow.
  - `transactHostCommandChunked` and thin `BulkCommand*` uploads are bounded upfront by `MAX_BULK_HOST_COMMAND_OPS = 65,536` step commands and `MAX_BULK_HOST_COMMAND_BYTES = 16 MiB`.
  - `collab-wasm` constructs structured patch and created-identity views directly from in-memory Rust slices without re-decoding canonical CBOR post-commit, and `collab_history::decode_created_identities` decodes under `DecodeLimits::snapshot(64 MiB)` (`262,144` array entries / `1,048,576` values, matching `Patch::decode_list_v1`) so chunked commits creating more than `16,384` identities (for example, `9,000` paragraphs = `18,000` identities) never fail post-commit.
- **Thin bulk upload (`33..=35`):** Valid only on thin (`ClientOpen`) sessions with non-null `request_id`. Each session holds at most one active bounded upload (default ceilings: `16 MiB` total bytes, `65,536` lowered operations; idle-evicted on disconnect). `BulkCommandStart` reserves the upload slot; `BulkCommandChunk` appends contiguous non-empty slices (`<= effective_peer_max`); `BulkCommandCommit` verifies `reassembled.len() == total_bytes` and `SHA-256(reassembled) == sha256`, decodes the `host-command` under a bounded bulk decode profile, enforces `SPEC-013` (`write`, `comment`-only, `structural`), executes atomically via `transact_chunked_gated` in ONE provider SQL transaction, replies with ONE `CommandResponse` (carrying the final chunk's `change_id`, post-commit `state_hash`, aggregated `patches`, aggregated `created`, `can_undo`, `can_redo`), fans out ONE `PatchPush` (carrying all chunk `change_ids`) to thin peers, and fans out chunked `ChangeBatch` frames to embedded peers.
- **Embedded change-group upload (`36..=38`):** Valid only on embedded (`ClientHello`) sessions with non-null `request_id`. Streams a pre-chunked sequence of canonical `change-body@2` records (`<= 16 MiB` total bytes, each individual change `<= 1 MiB` / `4,096` ops) across `ChangeGroupStart`, `ChangeGroupChunk` (`index = 0, 1, ...`), and `ChangeGroupCommit`. On commit, the relay verifies `total_changes` and `total_bytes`, enforces `SPEC-013` (`write` + `structural`), validates and persists ALL changes atomically in ONE `append_validated_batch` SQL transaction, replies with ONE `Ack` (all group `ChangeId`s) or rolls back every change on `Nack`, and fans out ONE `PatchPush` to thin peers and chunked `ChangeBatch` frames to embedded peers.

## Alternatives Considered

1. **Raise `MAX_CHANGE_BYTES_V1` and `MAX_OPERATIONS_PER_CHANGE_V1` in `change-body@2`:** Rejected. Raising per-change limits invalidates `SPEC-002` §15 and existing conformance rejection goldens, breaks 1 MiB peers on oversized frames, widens pre-validation DoS memory exposure, and still hits a fixed wall on multi-MiB document imports.
2. **In-place component garbage collection inside `canonical-state@4`:** Rejected. Deleting component envelopes in place violates [ADR-0018](./0018-block-kernel-v2-placement-and-lifecycle.md) concurrent rescue semantics and `Snapshot::decode_canonical` placement-log replay invariants, and requires a causal-stability horizon with the same offline-reapply complexity as [ADR-0026](./0026-sealed-documents-and-successors.md) sealing plus a breaking `canonical-state@5` epoch bump.
3. **Use raw `undo_depth()` counts for mid-session host checkpoints:** Rejected. Ring-buffer eviction at `1,000` entries, `continues()` typing coalescing, empty-entry pruning, and manual undo-plus-branching cause depth counts to drift silently and revert the wrong edits. Monotonic `UndoMark` IDs with explicit `UndoMarkEvicted` and `UndoMarkStale` errors make checkpoints exact.
4. **Embed preconditions inside `change-body@2`:** Rejected. Evaluating state-dependent preconditions during replicated `apply_change` breaks arrival-order independence (`SPEC-002` §1). Keeping preconditions strictly in `host-command` tag `20` and `ConditionalChangeBatch` tag `26` preserves pure CRDT replay.
5. **Raise `DEFAULT_MAX_FRAME_BYTES` instead of adding `ReadStreamStart`/`ReadStreamChunk`:** Rejected. Unbounded single-frame responses increase head-of-line blocking and memory spikes across WebSocket stacks; snapshot-anchored streaming reuses the proven `SnapshotStart`/`SnapshotChunk` backpressure pattern while keeping `ReadResponse` backwards-compatible for views `<= effective_peer_max`.

## Consequences

- **Unchanged frozen contracts:**
  - `change-body@2` (all 14 operation tags `0, 32..36, 80..82, 128..132`, `1 MiB` / `4,096` op / `256 KiB` insert limits) is unchanged.
  - `canonical-state@4` and `snapshot-blob@4` are unchanged.
  - `schemas/component-registry-official.json` is unchanged by this ADR (active pre-`0.1.0-alpha.4` pin: SHA-256 `3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282` per [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 2).
  - `hash_domains` in `schemas/contract-versions.json` is unchanged.
  - `native-abi` `1.2` (`runtime/crates/collab-ffi/include/arcanine_ffi.h`, 58 symbols, 13 structs, 28 status codes) is unchanged; additive C symbols (`arca_runtime_commit_transaction_chunked`, `arca_runtime_budget_report`, `arca_runtime_undo_depth`, `arca_runtime_undo_mark`, `arca_runtime_undo_to_mark`, `arca_runtime_last_error_message`, and `SuccessorIdMap` helpers) land in Wave 5 (`native-abi` `1.3`).
- **Updated contract artifacts:**
  - [`schemas/wire-protocol.cddl`](../schemas/wire-protocol.cddl) adds frame tags `26, 31..=38, 42..=44`, optional `ClientOpen` options map, `CommandRequest` kinds `5..=6`, `ReadRequest` kind `2`, optional 3rd `ScopeLineage` element, `host-command` tag `20` (`host-conditional-transaction` + `host-precondition` `0..=7`), `read-query` tags `10..=13`, `subtree-view`, `document-view`, `read-batch-view`, `placement-diagnostics-view`, `budget-report-view`, and `successor-id-map`.
  - [`schemas/contract-versions.json`](../schemas/contract-versions.json) (and its byte-identical vendored mirror [`runtime/crates/collab-snapshot/schemas/contract-versions.json`](../runtime/crates/collab-snapshot/schemas/contract-versions.json)) registers the new frame tags, six `sync-protocol-frame@4` capabilities, `host_command` tag `20`, `generic-reads` tags `10..=13` and view schemas, and supporting profiles `successor-id-map` and `budget-report-view`.
- **Amended specifications:**
  - [SPEC-002](../specs/002-replication-model.md): documents `DecodeLimits::version_summary` (`262,144` array entries), device-level `ActorId` reuse and `ServiceWriter` invariants, and advisory `arcanine.atomic-group.v1` chunked transactions.
  - [SPEC-006](../specs/006-transactions-commands-patches.md): documents `host-command` tag `20` and all eight `TransactionPrecondition` variants, monotonic `UndoMark` (`undo_mark`, `undo_to_mark`, `undo_depth`, `redo_depth`), structured sanitized refusal details, `tombstone_subtree`, automatic `InsertText > 256 KiB` splitting, and atomic chunked commits.
  - [SPEC-007](../specs/007-sync-protocol.md): documents frame tags `26, 31..=38, 42..=44`, `ClientOpen` optional options, `CommandRequest` kinds `5..=6`, `ReadRequest` kind `2`, `ScopeLineage` optional `successor-id-map`, `VersionSummary` scaling decode profile, `PreconditionFailed` Nack semantics, and chunked read/write streaming rules.
  - [SPEC-008](../specs/008-sync-relay.md): documents relay execution of conditional writes, off-lock streamed reads, thin `device_id` slot reuse and `ServiceWriter` actor mode, monotonic thin `UndoMark`, budget reports, `SuccessorIdMap` persistence/serving, and atomic `BulkCommand*`/`ChangeGroup*` persistence.
  - [SPEC-009](../specs/009-storage-provider-contract.md): documents `ScopeSealRecord.successor_id_map`, `arca_sealed_scopes.successor_id_map BYTEA` (with idempotent `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`), and `read_successor_id_map`.
  - [SPEC-012](../specs/012-native-rendering-sdk.md): documents read queries `10..=13`, WASM subcode parity (`(12, 1)` / `(12, 2)`), budget/diagnostics/undo-mark/chunked-commit/SuccessorIdMap exposure, and embedded device-level `ActorId` reuse rules.
  - [SPEC-013](../specs/013-security-authz.md): updates the per-operation permission matrix for tags `26, 31..=38, 42..=44`, `CommandRequest` kinds `5..=6`, `ReadRequest` kind `2`, `host-command` tag `20`, and `ServiceWriter` / `device_id` principal attribution rules.

## Revisit When

- Wave 4 (`ADR-0030`) activates reserved frame tags `27..=30` (per-scope cursor change feed) and `39..=41` (named pinned checkpoints and checkpoint-seeded restore reusing `ScopeSealRecord.successor_id_map` and tags `43..=44`).
- Wave 5 ([ADR-0019](./0019-native-c-abi-v1-contract.md) Amendment 1) adds `native-abi` `1.3` C symbols for chunked commits, budget reports, undo marks/depths, `last_error_message`, and `SuccessorIdMap` decoding.
