# ADR-0026: Sealed Documents, Clean-Genesis Successors, and Re-Application Plans

Status: Accepted
Accepted: 2026-11-13 (owner decision), 2026-11-23 (design)
Date: 2026-11-23
Owners: RM10 pre-SwiftUI library remediation slice
Amends: ADR-0021 (single current contract, in place), ADR-0022 (decision 8.5 lifetime-cap continuation).

## Context

`ADR-0022` decision `8.5` bounds each document scope by five hard snapshot budgets (`MAX_LIVE_COMPONENTS = 65,536`, `MAX_TOMBSTONED_COMPONENTS = 65,536`, `MAX_DEFINITIONS = 1,024`, `CANONICAL_STATE_MAX_VALUES = 1,048,576`, and `SNAPSHOT_MAX_BYTES = 64 MiB`) plus `MAX_FRONTIER_HEADS_V1 = 256`, with local authoring reserving 99% / `63 MiB` (`Rule B-2`) and the sync relay refusing changes past 100% (`Rule B-3`).

When a long-lived collaborative document reaches a hard budget — for example through accumulated tombstoned components, deleted text runs, unused appended definitions, or placement log growth — authors need a deterministic, auditable continuation path (`owner decision 13-11-2026`, `RM10`):

1. Seal the full scope as a read-only archive without corrupting or overflowing its canonical state.
2. Seed a clean-genesis successor scope linked bi-directionally to the sealed predecessor, reclaiming tombstoned/orphaned history while preserving all live logical document state.
3. Preserve local changes or commands that were refused at the seal or budget boundary, resolve them against concurrent edits in the sealed state via the CRDT rules, and offer an inspectable re-application plan for the successor scope that remains immune to concurrent peer edits in the successor before re-application.

## Decision

The single pre-release contract is amended in place per `ADR-0021` decision `5`, keeping `change-body` version `2` (all 13 operation tags unchanged), `canonical-state` epoch `4`, `snapshot-blob` version `4`, `text-anchor` version `1`, `patch-list` version `1`, `host-command` tags `1..=18`, `read-query` tags `1..=6`, and `arcanine_ffi.h` (`28` status codes, `44` symbols) unchanged.

### 1. Sealing without mutating archived canonical state

- Sealing an archived scope MUST NOT append a `ChangeRecord` to that scope. At 100% of any hard budget (`TombstonedComponents`, `LiveComponents`, `ComponentDefinitions`, `FrontierHeads`, `SnapshotValues`, or `SnapshotBytes`), appending even a single seal change would violate `ADR-0022` decision `8.5` Rules `B-3` and `B-4`. Sealing therefore never alters `KernelStateHash` or `SnapshotBlobHash` of the archived scope.
- **In-process runtime (`DocumentRuntime`):**
  - `DocumentRuntime::seal(successor_document_id, successor_scope_id)` records local `DocumentSeal { successor_document_id, successor_scope_id, sealed_state_hash, sealed_heads }`.
  - Self-sealing `(successor_document_id, successor_scope_id) == (document_id, scope_id)` is rejected with `InvalidRange`; sealing while a live local transaction is open is rejected with `StaleTransaction`; sealing again with the identical target is idempotent; sealing with a different target fails with `CollabError::DocumentSealed { successor_document_id, successor_scope_id }`.
  - `CollabError::DocumentSealed` has `code() == "DocumentSealed"` and `is_retryable() == false` (mapped to `ARCA_STATUS_STALE_TRANSACTION` across the frozen 28-code C ABI v1 surface).
  - Once sealed, every local mutating path (`begin_transaction*`, `transact*`, `transact_gated*`, `undo*`, `redo*`, `undo_change*`, `prepare_projected`, and `install_prepared_projection`) fails closed with `DocumentSealed` before mutating state, sequences, revisions, or undo/redo stacks. Read queries (`read*`), `current_snapshot`, `state_hash`, and `seed_successor` remain available.
- **Durable providers (`SPEC-009`):**
  - Providers persist immutable out-of-band identity/cursor records: `ScopeSealRecord { sealed_state_hash, sealed_heads, sealed_ingest_cursor, successor_document_id, successor_scope_id }` on the archived scope and `ScopePredecessorRecord { predecessor_document_id, predecessor_scope_id, predecessor_state_hash, predecessor_heads }` on the successor scope, guarded by compare-and-swap on the archived scope's ingest cursor and empty-target checks on the successor before seed append.
- **Genesis lineage attestation:**
  - Sequence `1` of the successor's deterministic seed actor carries `origin = "successor-seed"`, `intent_label = "seed-from-sealed-predecessor"`, and `ChangeMetadata.extension` (`key 255`) set to the canonical map:
    ```text
    {
      "kind": "arcanine.successor-seed.v1",
      "predecessor_document_id": bstr .size 16,
      "predecessor_scope_id": bstr .size 16,
      "predecessor_state_hash": bstr .size 32,
      "predecessor_heads": [* bstr .size 32]   ; strictly ascending, unique
    }
    ```
  - `DocumentRuntime::genesis_predecessor_link()` recovers `PredecessorLink` from uncompacted genesis sequence `1`; compacted snapshots rely on the provider's `ScopePredecessorRecord` and `ScopeLineage` frames.

### 2. Deterministic clean-genesis successor seeding

`DocumentRuntime::seed_successor` and `seed_successor_from_snapshot` construct a clean genesis history for `(successor_document_id, successor_scope_id)` from an archived state `(pred_doc, pred_scope, pred_state_hash, pred_heads)`:

1. **Deterministic seed actor:**
   ```text
   seed_actor_id = SHA-256(
     "collab-runtime/successor-seed-actor/v1" || 0x00
     || pred_doc || pred_scope || pred_state_hash || succ_doc || succ_scope
   )[..16]
   ```
   If all 16 bytes are `0x00`, byte `15` is clamped to `0x01`.
2. **Garbage collection vs. preservation:**
   - **Collected:** unreferenced `Tombstoned` components, unreferenced `Detached` components (including cascade-detached orphans), deleted RText runs and deletion intervals, superseded register and mark candidates, and historical placement log entries and conflict diagnostics. (Unused appended `131` definitions are preserved by default so custom block libraries and container slot allowlists remain intact across seals and checkpoint restores; explicit opt-in `SeedSuccessorOptions { prune_unused_definitions: true }` prunes definitions outside the transitive closure of seeded component pins and carried `scope_policy` keys across `slot.allowed_definitions ∪ slot.family.key_definition`.)
   - **Preserved:** every `Attached` component reachable from `ScopeRoot`, plus transitively every `StrongLocal` `ComponentReference` target (`Detached` or `Tombstoned`) referenced by a seeded component. Seeded components are ordered topologically so every `StrongLocal` target is created before its referrer (tie-breaking by `old_component_id` ascending). If a preserved `StrongLocal` target was `Tombstoned` in the predecessor, seeding records its owned `RText`s in `id_map.texts` and populates its pre-tombstone fields, owned texts, marks, and comments before emitting `ComponentPlacement::Tombstone` (`128`), so its lifecycle in the successor remains `Tombstoned` while keeping `StrongLocal` reference integrity valid and preserving pre-tombstone owned state if later `Restore`d.
3. **Emission order and chunking:**
   - **Definitions (`131`):** all non-official appended `ComponentDefinition`s from the predecessor's effective registry by default (or the transitive slot-dependency closure of seeded component pins and carried `scope_policy` keys when `SeedSuccessorOptions::prune_unused_definitions` is enabled), ordered deterministically via **Tarjan SCC + Kahn topological sort** over custom dependencies declared in `slot.allowed_definitions ∪ slot.family.key_definition`, tie-breaking both ready topological levels and members within each SCC by `definition_hash` ascending. Each SCC is emitted as one `Operation::RegistryAppend`: acyclic singletons remain 1-manifest-per-op (preserving multi-chunk `> 1 MiB` splitting across seed changes), while mutually recursive custom containers are admitted atomically in a single `RegistryAppend`.
   - **Root texts (`36`):** created in ascending `old_root_text_id` order, recording `old_text_id -> new_text_id`.
   - **Components (`129`, `130`):** created in topological order with `references` remapped (`target_scope = successor_scope_id`; `StrongLocal` targets mapped through `id_map.components`; `SoftLoadable` targets mapped if seeded, otherwise kept opaque). Required/immutable and fitting optional `profile_state` fields populate `initial_fields` while keeping `ComponentCreate` `<= 256 KiB`, spilling remaining optional `profile_state` fields and all visible `profile_map` entries into `ComponentSetField` (`130`). For `core.table-row` `"cell_attributes"`, 32-hex column keys are remapped through `id_map.components`, and keys naming unseeded/deleted columns are dropped.
   - **Top-down placements (`128 Attach`):** `ScopeRoot` children attach in `0..n` order (`before = prev_or_start, after = End`), followed breadth-first parent-before-children across populated slots. On any parent whose definition declares a `slot_family` (`prefix = "cell"`), its `key_slot` (`"columns"`) is attached before `cell:<new_col_hex>` family members, remapping `<old_col_hex>` to `<new_col_hex>`.
   - **Texts (`32`, `35`, `34`):** for every seeded root text and owned text of seeded components, visible scalars are emitted in order: ordinary text spans between visible `inline_atoms` are chunked on UTF-8 scalar boundaries at `<= 262,144` bytes (`MAX_INSERT_RUN_BYTES_V1`) via `TextInsertRun` (`32`) (preserving literal `U+FFFC` scalars that are not inline atoms as ordinary text), and visible inline atoms are emitted via `TextInsertInline` (`35`), recording `SeedTextRunSpan { start_scalar, scalar_len, operation_id }` in `SuccessorIdMap::seed_text_runs`. Active projected mark winners are emitted via `TextMarkSpan` (`34`) preserving each span's effective `(start_association, end_association)` (`Fixed` for `(AfterConcurrent, BeforeConcurrent)`, `Expanding` for `(BeforeConcurrent, AfterConcurrent)`, and `Explicit` otherwise).
   - **Comments (`80`, `81`) and preserved tombstones (`128 Tombstone`):** every comment thread on a seeded text is emitted in ascending `old_comment_id` order at its resolved `[start, end)` range anchored via `seed_anchor_at` (`Fixed` associations), preserving `status`, `quoted_context`, `created_by` (even when distinct from `messages[0].author`), `messages[0]`, and `messages[1..]` in rule `K6` display order, followed by `ComponentPlacement::Tombstone` (`128`) on preserved tombstoned `StrongLocal` targets.
   - **Change packing:** operations are packed under `seed_actor_id` (`actor_sequence = 1, 2, ...`), flushing before exceeding `512` operations or `524,288` (`512 KiB`) canonical bytes per `ChangeRecord`. An empty predecessor emits a single `Operation::MergeBarrier` in sequence `1` so sequence `1` always exists and carries the lineage extension.

### 3. Inspectable CRDT-resolved re-application (`successor-reapply-plan` v1)

When local changes (`ChangeRecord`s, e.g. from `SPEC-016` outboxes) or `HostCommand` batches are refused because the predecessor sealed or hit a budget:

1. **Shadow CRDT compilation (`plan_refused_changes_reapplication` / `plan_refused_commands_reapplication`):**
   - Deterministic `seed_successor_from_snapshot` establishes `SuccessorIdMap` and `seed_text_runs` against `sealed_snapshot`.
   - An `O(1)`-cloned shadow `DocumentRuntime` at `sealed_snapshot` replays the refused inputs under `Rule B-1` (no snapshot budget refusal on replicated shadow merge; unbounded budget for shadow command execution):
     - Already-accepted changes (`actor_clock_contains`) are skipped idempotently with `ReapplySkipReason::NoOp` (`0`) so partial prefixes already committed before sealing are never duplicated.
     - Malformed/wrong-scope inputs record `InvalidInput` (`5`), unresolved dependencies record `UnresolvedDependencies` (`3`), quarantined fork losers record `QuarantinedFork` (`4`), missing targets record `TargetMissing` (`2`), and edits targeting components tombstoned in the predecessor before sealing record `TargetTombstoned` (`1`) without aborting sibling live edits in the same batch.
   - The compiler diffs only the entities, fields, placements, texts, marks, comments, and definitions touched by accepted shadow operations $(S_{\text{sealed}} \to S_{\text{after}})$:
     - Multi-keystroke insertions, inline insertions, and backspaces on a seeded text coalesce into minimal delete/insert/inline steps anchored to `seed_actor_id`'s atoms via canonical `text-anchor` v1 (`ReapplyTextPos::SeedAnchor { intra_gap_offset, anchor_cbor }`), where `intra_gap_offset` is the stateless 0-based scalar offset relative to `BeforeConcurrent(seed_gap)` (`0` on surviving seed-atom anchors) and intra-gap mark/comment endpoints never use `AfterConcurrent`, preventing scalar offset drift, intra-gap mark clobbering, and cross-peer spill when other peers edit the successor before the plan is applied.
     - Newly created components, owned texts, root texts, and comments — as well as unreferenced `Detached` predecessor components newly attached/referenced or `Tombstoned` predecessor components explicitly `Restore`d by the refused batch — are reconstructed via `ReapplyStep`s and addressed intra-plan via forward-only symbolic references `ReapplyIdRef::Created { step_index, slot }`.
     - If a newly created component pins a predecessor appended `131` definition that had zero live instances in `seeded`, `AppendRegistryDefinitions` (`tag 8`) is prepended automatically.
2. **Canonical `successor-reapply-plan` v1 CBOR (`schemas/wire-protocol.cddl`, `schemas/contract-versions.json`):**
   - Registered under `supporting_profiles["successor-reapply-plan"]` (`version = 1`), validated under `DecodeLimits::snapshot` with strict forward-only symbolic reference checking, `before != after` placement guards, mark/inline catalog validation, and `SeedAnchor` `text_id` binding verification.
3. **Atomic execution (`DocumentRuntime::apply_reapply_plan*`, `AuthoringSession::apply_reapply_plan`):**
   - Executes against `(successor_document_id, successor_scope_id)` in all-or-nothing transactions of at most `512` steps (`< 512` steps commit as one atomic undoable transaction; multi-chunk plans stage across all chunks before durable batch persistence and state installation), resolving `SeedAnchor`s statelessly as `(resolved_anchor_base + intra_gap_offset).min(len)` against the live successor text state.
   - `AuthoringSession` exposes `unacknowledged_outbox_changes` (`DurabilityState::LocallyDurable` entries in ascending `actor_sequence`), `plan_successor_reapplication`, and `apply_reapply_plan` (committing through the `SPEC-016` reserve-then-install durable journal path on a fresh successor session).

### 4. Wire protocol extensions (`sync-protocol-frame` v4, `RM10b`–`RM10d`)

`sync-protocol-frame` version `4` is extended additively (preserving tags `1..=20` and all existing frame goldens) with:

- `SealRequest` (`21`), `LineageRequest` (`22`), `ScopeLineage` (`23`, request-response and live push broadcast on seal), `PlanReapplyRequest` (`24`, `[0, changes]` / `[1, commands]`), and `PlanReapplyResponse` (`25`);
- `CommandRequest::ExecuteReapplyPlan` (`[4, plan_bytes, undoable, undo_group]`);
- Terminal `Nack` code `"DocumentSealed"` (`"successor_document_id=<hex>;successor_scope_id=<hex>;sealed_state_hash=<hex>"`), governed by `RelayRoomConfig::seal_policy` (`TriggeredByLimit` default, `Anytime`) and `MultiRoomWebSocketRelay` `RoomSlot::Loading` reservation to prevent split-brain successor creation.

## Alternatives considered

1. **Append a special `DocumentSeal` operation to the archived scope's `ChangeGraph`.** Rejected: a scope at 100% of `TombstonedComponents`, `LiveComponents`, `ComponentDefinitions`, `FrontierHeads`, `SnapshotValues`, or `SnapshotBytes` cannot admit another `ChangeRecord` without violating `ADR-0022` Rules `B-3`/`B-4` and changing the archived `KernelStateHash`.
2. **Carry `ComponentId` / `TextId` / `CommentId` values verbatim into the successor snapshot without creating operations.** Rejected: `ADR-0022` decision `2.1` and `SPEC-011` require every component, owned text, root text, and comment identity in canonical state to equal the SHA-256 derivation of a creating operation covered by `actor_clock`. Deterministic `seed_actor_id` operations satisfy every existing snapshot admission invariant with zero special cases.
3. **Re-apply refused edits using raw scalar offsets from the predecessor.** Rejected: any concurrent peer edit either in the predecessor before sealing or in the successor before re-application shifts scalar indices and corrupts user text. Shadow CRDT merge plus `seed_actor_id` `text-anchor` v1 anchoring eliminates offset drift on both sides.

## Consequences

- `collab-types` adds `CollabError::DocumentSealed`, `PredecessorLink`, and `DocumentSeal`; `collab-ffi` maps `DocumentSealed` to `ARCA_STATUS_STALE_TRANSACTION` without altering `arcanine_ffi.h`.
- `collab-history` implements the canonical `successor-reapply-plan` v1 codec and `arcanine.successor-seed.v1` genesis lineage extension helpers; `schemas/wire-protocol.cddl` and `schemas/contract-versions.json` register the grammar and supporting profile.
- `collab-text` exposes read-only projected mark span edge-association inspection without changing canonical text bytes.
- `collab-runtime` implements local runtime sealing, `seed_successor` / `seed_successor_from_snapshot`, `plan_refused_changes_reapplication`, `plan_refused_commands_reapplication`, and `apply_reapply_plan*`.
- `collab-authoring` adds `unacknowledged_outbox_changes`, `plan_successor_reapplication`, and `apply_reapply_plan`.
- Subsequent slices (`RM10b`–`RM10d`) wire durable provider records, `RelayRoom` / `MultiRoomWebSocketRelay` frames `21..=25`, Python oracle checks, and TypeScript/React/Swift connectors.
- Amendments to existing specifications:
  - [SPEC-002](../specs/002-replication-model.md): documents scope sealing without canonical-state mutation and genesis predecessor lineage metadata.
  - [SPEC-006](../specs/006-transactions-commands-patches.md): documents `DocumentSealed` transaction refusal and `successor-reapply-plan` v1 compilation/execution.
  - [SPEC-011](../specs/011-snapshots-compaction.md): documents clean-genesis successor seeding as the cross-document compaction boundary at hard snapshot budgets.
  - [SPEC-016](../specs/016-authoring-sessions.md): documents durable outbox extraction and re-application into a fresh successor `AuthoringSession`.

## Revisit when

- `SPEC-011` level 4 in-place causal-stability history compaction prunes ancient `ChangeId` prefixes and tombstoned RText runs within a single unsealed scope.
- Cross-scope live transclusion queries automatically follow `ScopeSealRecord` / `ScopePredecessorRecord` chains across multi-hop document archives.
