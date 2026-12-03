# ADR-0018: Block Kernel v2 Placement, Lifecycle and RMoveList/RTree Reducer

Status: Accepted

Superseded in part by: ADR-0021 (the opt-in producer-profile framing and its
coexistence with `legacy-default` and `block-kernel-v1`, the acceptance of
change-body 1 records, and the section 4 `import_block_kernel_v2` transition;
the `(2, 4, 4)` tuple over protocol v4, `ComponentPlacement`, the lifecycle
model and the reducer are the single current contract); ADR-0022 decisions 1, 8, and 9 and
ADR-0023 decisions 1 and 2 (typed creation opcodes `96`, `114`, `115` and the creation-order
fallback are removed so every component starts `Detached` on `129` and enters the tree via
`128`; inverted-anchor `Move` inserts after `before`; `Restore` re-attaches its `Tombstone`
cascade excluding components touched in between; placement patches emit per cascaded
descendant; `cell:<column_id>` slot families and `root_placeable` are enforced; and
`MAX_PLACEMENT_LOG` is replaced by budget rules `B-1` to `B-5` of decision 8.5).

## Context

`K0` (ADR-0016) froze the component envelope, ownership and reference contracts,
and `K1` (ADR-0017) shipped the opt-in `block-kernel-v1` `(1, 3, 3)` profile over
protocol v3 with `text_block_placement` as a transitional root-only ordering
bridge. `K2` requires deterministic replicated attach, move, detach, tombstone
and restore semantics across root and named parent component slots, backed by an
accepted `RMoveList` and `RTree` concurrent move and cycle-resolution reducer.
Because placement mutations require a new replicated operation and canonical
state must persist the placement log, lifecycle states and conflict diagnostics,
ADR-0012 requires explicit version increments for the affected artifacts without
rewriting `legacy-default` `(1, 2, 2)` or `block-kernel-v1` `(1, 3, 3)` bytes.

## Decision

Introduce the opt-in `block-kernel-v2` producer profile selecting:

- `change-body` version `2` (`collab-runtime/change/v2`, rule `change-body-v2`);
- `canonical-state` epoch `4` (`collab-runtime/state/v4`, rule `canonical-state-v4`);
- `snapshot-blob` version `4` (`collab-runtime/snapshot-blob/v4`, rule `snapshot-v4`);
- `sync-protocol-frame` version `4` (rule `frame-v4`, executable tuple `(2, 4, 4)` plus exact `ComponentRegistryIdentity`).

`legacy-default` remains `(1, 2, 2)` over protocol v2 and `block-kernel-v1`
remains `(1, 3, 3)` over protocol v3. Existing decoders, FFI/WASM preview
boundaries and v1/v2/v3 golden vectors remain unchanged.

### 1. ChangeBody v2 and `ComponentPlacement` (opcode 128)

> Superseded in part by ADR-0021: change-body 2 is the only change-body version;
> change-body 1 records are not accepted.

`ChangeBody` v2 uses `format_version = 2` and domain `collab-runtime/change/v2`.
It admits the ten v1 opcodes plus opcode `128`:

```text
ComponentPlacement = [128, [component_id, placement_action]]
PlacementTarget    = [0]                                    // ScopeRoot
                   / [1, parent: ComponentId, slot: tstr]   // ComponentSlot
PlacementAction    = [0, target, before: BlockRef, after: BlockRef] // Attach
                   / [1, target, before: BlockRef, after: BlockRef] // Move
                   / [2]                                            // Detach
                   / [3]                                            // Tombstone
                   / [4, target, before: BlockRef, after: BlockRef] // Restore
```

A `block-kernel-v2` runtime authors `ChangeBody` v2 changes and also accepts
historical `ChangeBody` v1 changes (preserving their `collab-runtime/change/v1`
`ChangeId`s). Legacy `(1, 2, 2)` and `block-kernel-v1` `(1, 3, 3)` runtimes and
relays reject `ChangeBody` v2 with `UnsupportedArtifactVersion` and reject
opcode `128` during materialization with `ProfileMismatch`.

### 2. Lifecycle model and slot contracts

Every component in `canonical-state-v4` has an explicit lifecycle state:

- `Attached { target: PlacementTarget, index: u32 }`: materialized at `index` in
  `ScopeRoot` or a parent component's declared `slot`.
- `Detached`: unparented in its owning scope; envelope, owned resources and
  incoming references remain live.
- `Tombstoned`: logically deleted; omitted from visible slot orders, while its
  envelope, owned resources and provenance are retained for anchors, references,
  audit and `Restore`. Incoming references resolve with derived state
  `ReferenceResolutionState::Tombstoned`. Local authoring commands that mutate a
  tombstoned component or its owned resources (or attempt to tombstone an
  already-tombstoned component) are rejected with
  `ComponentKernelError::ComponentTombstoned`.

`TextBlockCreate` (opcode `96`) seeds an initial `Attach` entry at the block's
`created_by` `OperationId` targeting `ScopeRoot` with `(left, right)`. Non-text
component creation (`DatasetCreate`, `TableViewCreate`, `ChartViewCreate`)
initializes the component as `Detached` until explicitly attached. Registered
definitions at registry epoch `>= 2` may declare named `slots` with exact
`allowed_definitions` keys and `min`/`max` bounds; epoch-1 definitions remain
byte-frozen.

### 3. Kleppmann-style total-order `RMoveList` / `RTree` reducer

`canonical-state-v4` replaces `text_block_placement` with
`component_placement = [log, states, diagnostics]`, where `log` is the set of
accepted `PlacementLogEntry = [operation_id, component_id, placement_action]`
records sorted by `OperationId`.

Materialization evaluates `log` in a deterministic total order compatible with
causality:

1. Construct the causal DAG over `log` entries where $e_a \to e_b$ if
   `operation_happens_before(e_a.operation_id, e_b.operation_id)` in the
   accepted change graph (including compacted `actor_clock` dependency coverage),
   or if $e_a$ is the initial creation `Attach` of component $X$ and $e_b$
   references $X$ without reverse causal reachability.
2. Repeatedly pop the ready entry with the minimum `OperationId` (Kahn's
   algorithm with lexicographic `OperationId` tie-breaking).
3. Replay each entry from an initial state where all components are `Detached`
   and all slots are empty:
   - `Tombstone`: if already `Tombstoned`, skip and record
     `PlacementConflictReason::InvalidLifecycleTransition`; if removing from its
     current parent slot would violate `slot.min`, skip and record
     `SlotConstraintViolation`; otherwise remove from its current slot,
     recursively detach any descendants currently attached inside its own slots,
     and set its state to `Tombstoned`.
   - `Detach`: if `Tombstoned`, skip and record
     `PlacementConflictReason::InvalidLifecycleTransition` (tombstone wins over
     concurrent detach); if removing from its current parent slot would violate
     `slot.min`, skip and record `SlotConstraintViolation`; otherwise remove
     from its current slot, recursively detach any descendants currently
     attached inside its own slots, and set `Detached`.
   - `Attach` / `Move` / `Restore`:
     - For `Attach` and `Move`, if the component is currently `Tombstoned`, skip
       and record `InvalidLifecycleTransition` (tombstone wins over concurrent
       move/attach).
     - For `Restore`, the component must currently be `Tombstoned` or have been
       tombstoned earlier in the log (so concurrent `Restore` operations
       converge with the later `OperationId` winning); otherwise skip and record
       `InvalidLifecycleTransition`.
     - If `target` is `ComponentSlot { parent, slot }`:
       - if `parent == component_id` or `component_id` is an ancestor of
         `parent` in the current materialized tree, skip and record
         `CycleDetected`;
       - if `parent` does not exist, is `Tombstoned`, or is not currently rooted
         at `ScopeRoot`, skip and record `TargetUnavailable`;
       - if `parent`'s definition lacks `slot`, the child's definition key is
         not in `slot.allowed_definitions`, or `slot.max` would be exceeded,
         skip and record `SlotConstraintViolation`.
     - If leaving the previous parent slot for a different target would violate
       `prev_slot.min`, skip and record `SlotConstraintViolation`.
     - Remove `component_id` from its previous slot (if `Attached`) and resolve
       sibling anchors `(before, after)` within `target`:
       - every `BlockRef::Component(anchor)` in `(before, after)` must refer to
         a distinct component that has been placed into `target` at least once
         prior to this step, and `(before, after)` must not be inverted
         (`End` before `Start` or same component on both sides); otherwise
         leave the component at its prior placement and record
         `InvalidAnchorOrder`.
       - if both `before` and `after` are currently in `target` with
         `pos(before) < pos(after)`, insert immediately before `after`;
       - else if `before` is currently in `target`, insert immediately after
         `before`;
       - else if `after` is currently in `target`, insert immediately before
         `after`;
       - else append at the end of `target`.
4. After replay, assign each `Attached` component its zero-based `index` within
   its target slot. Snapshot admission recomputes `(states, diagnostics)` from
   `log` and rejects any mismatch or uncovered `OperationId` with
   `ComponentKernelError::InvalidPlacement`.

### 4. Artifact transition and protocol v4

> Superseded in part by ADR-0021: the import transition and the version-specific
> room recovery entry points were removed; protocol v4 is the single protocol.

`ValidatedSnapshot::import_block_kernel_v2` (and
`DocumentRuntime::import_block_kernel_v2`) performs an explicit transition from
a validated v3 snapshot (or v2 via `import_block_kernel` followed by
`import_block_kernel_v2`) into v4: each v3 `text_block_placement` entry becomes
the initial `ScopeRoot` `Attach` log entry at the text block's `created_by`, and
all non-text components start `Detached`. `RelayRoom::recover_block_kernel_v2`
and `recover_with_component_registry_v2` host `(2, 4, 4)` over protocol v4.

## Consequences

- Concurrent moves, cycle-forming reparents (`A -> B` concurrent with `B -> A`),
  concurrent move vs tombstone, and restore converge identically across all
  delivery permutations and match an independent batch oracle.
- Skipped cycle/constraint/lifecycle operations never corrupt the tree and are
  deterministically surfaced in `PlacementDiagnostic`.
- V1, v2 and v3 artifacts and golden vectors remain byte-identical.
