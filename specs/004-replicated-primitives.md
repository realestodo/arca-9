# SPEC-004: Replicated Primitives

Status: Accepted (for the implemented replicated primitives: RText v1, causal register antichains, profile maps, RMoveList/RTree placement, and component references; unimplemented future primitives remain draft)
Depends on: SPEC-002

Components compose the following official primitives. Their wire representation is private to the runtime; their observable behavior is normative.

## Shared identity and ordering

Every low-level mutation has an `OperationId` from SPEC-002.

Unless a primitive defines another order, a declared causal last-writer policy uses `CausalThenOperationId`:

- a causally later operation wins;
- concurrent operations are ordered by `OperationId`;
- wall-clock timestamps never resolve a conflict.

RText explicitly does **not** use this utility for sequence placement.

## RRegister<T>

Stores scalar or structured canonical values and retains the causal antichain of concurrent candidates for deterministic resolution.

Policies:

- `CausalThenOperationId` (implemented across all generic `profile_state` and `profile_map` registers; see `## Generic causal registers (ADR-0022 decision 4)` below);
- `MultiValue`;
- component-defined validated reducer, only when deterministic, versioned and built into the runtime.

## RMap<K,V>

Replicated map of stable keys to primitive values. Deletion policy MUST be declared as:

- `delete_wins`;
- `update_wins`; or
- `tombstone_visible`.

Keys and values MUST have canonical encodings. Map iteration in canonical state is sorted by canonical key bytes.

## RSet<T>

Replicated set with declared add/remove policy. Values MUST have canonical encodings.

Candidate policies are `add_wins` and `remove_wins`; exact operation payloads remain draft.

## RMoveList<T>

Ordered list supporting insert, move and delete by stable element identity.

Required properties:

- one visible occurrence per element identity;
- deterministic concurrent moves;
- no mutable indexes in durable operations;
- tombstone-aware restoration;
- stable anchors before and after elements;
- cycle prevention when used for hierarchy edges.

ADR-0018 accepts the Kleppmann-style total-order causal+`OperationId` reducer
for component placement lists (`ScopeRoot` and named `ComponentSlot`s). Each
placement entry is replayed in deterministic topological order with
lexicographic `OperationId` tie-breaking, resolving sibling `(before, after)`
`BlockRef` anchors against previously placed elements in the target slot so the
latest valid placement wins.

## RTree

Replicated parent/slot relation for components. Invalid concurrent moves that would create a cycle MUST be rejected deterministically from the materialized view while remaining represented in conflict diagnostics.

ADR-0018 implements full offline-capable `RTree` placement in the Block Kernel,
the only document model (ADR-0021). Replaying the placement log in canonical
`(causal, OperationId)` order checks ancestor chains, target existence,
tombstone status and declared slot constraints (`allowed_definitions` and
`max` capacity) before each reparenting step. Moves that would form a cycle or
violate lifecycle/slot constraints are skipped from the materialized tree and
recorded as `PlacementDiagnostic` entries with a typed
`PlacementConflictReason`.

## RReference<T>

Stable reference to a component or entity. Resolution states:

- resolved;
- missing but potentially loadable;
- tombstoned;
- inaccessible;
- invalid type.

## RBlobRef

Immutable content-addressed blob metadata. Mutable attachment properties are stored separately.

## RText

RText v1 is accepted and defined normatively in SPEC-005.

## Primitive contract

Every primitive MUST define:

1. command surface;
2. low-level operations;
3. merge semantics;
4. canonical form;
5. anchor behavior;
6. compaction requirements;
7. fuzz model;
8. maximum sizes and validation limits;
9. migration behavior across schema versions;
10. abstract and binary conformance vectors.

## Generic causal registers (ADR-0022 decision 4)

Every replicated component field of kind `profile_state` or `profile_map` is backed by causal antichain registers:

- A `profile_state` field holds one register for the field, seeded by operation `129` (`ComponentCreate`) when present in `initial_fields` and updated by operation `130` (`ComponentSetField` with `key = null`).
- A `profile_map` field holds one register per map key (`tstr` bounded by `key_schema.max_bytes`, up to 512 bytes), written by operation `130` (`ComponentSetField` with `key = tstr`). Empty maps are omitted from `durable_state`.

The logical and canonical state of each register follows rules `R1` to `R6` of ADR-0022 decision 4:

- **R1 (Antichain invariant):** A register is a non-empty array of candidates `[operation-id, mark-value]`, where `mark-value` is `[1, canonical-value]` (`Set(v)`) or `[0]` (`Clear`). Candidates are strictly ascending by `OperationId`, have unique `OperationId`s covered by the accepted actor clock, and are pairwise causally concurrent (at most one candidate per actor stream, and no candidate happens before another).
- **R2 (Write transition):** Applying a write `W` with `OperationId` `w` is an idempotent no-op if `[w, W]` is already present (while the same `w` with a different value is structurally invalid); discards `W` if `w` causally precedes any existing candidate; and otherwise removes every candidate that causally precedes `w` and inserts `[w, W]`. Same-change `operation_index` values define causal order.
- **R3 (Visible winner):** The visible candidate of a register is the candidate with the greatest surviving `OperationId`. If the winner is `Set(v)`, `v` is the visible value; if the winner is `Clear` (`[0]`), the optional `profile_state` field or `profile_map` key reads as unset (`Clear` is rejected on required `profile_state` fields under rule `P6` and on immutable fields under rule `P4`).
- **R4 & R5 (Schema validation and unbounded antichain):** Every `Set(v)` candidate is validated against the field's closed `value_schema` (and every `profile_map` key against `key_schema`) both when a write is applied and when a snapshot is admitted (`InvalidComponentEnvelope` on violation). Candidate sets are not truncated by a per-register count, which would depend on delivery order; encoded-input and lifetime snapshot budgets (`SPEC-003` section 9) bound total state instead.
- **R6 (Hidden candidates and patch emission):** A write that mutates a register's candidate set without changing its visible value updates canonical state and `KernelStateHash` while emitting no `ComponentChanged` (or `DerivedChanged`) patch.

**Dataset specialization (`core.dataset.v3`, ADR-0023 decision 1, rules `D1`–`D5`):** A dataset (`core.dataset@1`) specializes `profile_state` and `profile_map` without separate opcodes: `columns` is an immutable required `profile_state` register (`D1`), and `cells` is a `profile_map` whose key is the lowercase hexadecimal encoding of canonical CBOR `[row-id, field-id]` (at most 266 bytes, `D2`), whose `Set(v)` value matches the named column's `"text"` or signed 64-bit `"int"` type (`D3`), where `Clear` is rejected (`D4`), and where rows exist implicitly in table/chart projections whenever at least one cell in the row is visible (`D5`).

## Block Kernel ownership, reference and placement integration

SPEC-003, ADR-0016, ADR-0017 and ADR-0018 assign durable primitive state to one
component field or an explicit scope-root owner, while component hierarchy and
slot ordering live in the separate `component_placement` relation. Sharing uses
non-owning references. Strong local dataset references retain their validation
failures on creation and resolve to `ReferenceResolutionState::Tombstoned` when
a referenced dataset is tombstoned without deleting dependent views. Capability
queries separate support from rendering and authorization.
