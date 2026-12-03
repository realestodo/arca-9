# ADR-0016: Pin Component Definitions and Preserve Kernel-Owned Identity

Status: Accepted
Superseded in part by: ADR-0021 (the versioned legacy import in decision 3 and
the planned canonical-state 3, snapshot 3 and protocol-v3 transitions; the Block
Kernel is the only document model and no import transition exists); ADR-0022 decisions 2, 6, and 10
and ADR-0023 decision 1 (author-chosen `ComponentId`, `TextId`, and `CommentId` are replaced by
`OperationId`-derived identities; the five initial typed definitions, contract-only profiles, and
frozen format-1 clause are replaced by the content-addressed official registry
`schemas/component-registry-official.json` — 24 definitions across `core.generic.v1`,
`core.dataset.v3`, and `core.derived-view.v1` — and `DefinitionKeyConflict` diagnostics for
duplicate `(type_id, schema_version)` keys appended by operation `131`).
Date: 2026-09-20
Owners: K0 pre-connector hardening slice

## Context

The runtime implements concrete text-block, dataset, table-view and chart-view
maps. It has no generic component envelope, schema registry, ownership index,
capability query or unknown-component store. The old manifest examples describe
future features which their corresponding runtime types do not implement.
Freezing them as executable definitions would create a false compatibility
promise. SPEC-003 now defines the Block Kernel v1 semantic contract and the
bounded manifest/catalog schemas make its initial definitions reviewable.

## Decision

1. Component identity, exact type/version, state scope and creation provenance
   belong to a kernel envelope. Placement is a separate K2 relation, never an
   identity field or renderer-owned parent pointer.
2. Every `(type_id, schema_version)` names one immutable definition. Registry
   epochs identify append-only semantic catalogs (distribution paths are
   nonsemantic); they never reinterpret a component's
   stored version. The document pins exact definition content, not a machine's
   latest plugin installation. Source-file SHA-256 values in the offline catalog
   are distribution integrity checks, not new canonical or causal identities.
3. Primitive ownership is exclusive. References share data without ownership.
   The canonical scope-root binding set and envelope field bindings partition
   all durable resources exactly; missing bindings are rejected, never inferred.
   The versioned legacy import derives root bindings only after D0 validation.
   Existing free text remains explicitly owned by the scope root; migration
   must not invent components, OperationIds or ChangeIds to explain it.
4. Only durable replicated state enters the envelope's canonical state. Derived,
   personal and presence declarations remain outside snapshots and state hashes.
5. A missing renderer does not imply an unknown schema. Registry-valid types with
   supported kernel state profiles can be validated and preserved independently
   of rendering. Unregistered definitions or unsupported semantic profiles are
   read-only/inspection data, never silently accepted as mutable known-valid
   components. Unknown properties within a registered preservation extension
   are retained as bounded CanonicalValue data, not interpreted as commands.
6. Schema migration is explicit and unavailable unless a proven executable edge
   exists. Initial catalog epoch 1 has no executable migration edges. Decoding,
   opening, rendering and recovery never upgrade a component automatically.
   Missing/unsupported migration leaves the original identity and bytes intact.
7. Capability declarations, kernel support and renderer availability are
   distinct. Capability discovery is not authorization. K0 does not add authz
   to the currently unauthenticated relay.

## Initial definitions

The catalog contains `core.paragraph`, `core.heading`, `core.dataset`,
`core.table-view` and `core.chart-view`, all schema version 1. Their named state
profiles refer to the current typed Rust invariants, not to an invented generic
RMap or RMoveList implementation. Manifests bind actual semantic Command names;
they are offline contract definitions until K1 consumes them. There are no
custom reducers, executable schema code, remote schema URLs or implicit defaults.
Immutable per-definition contracts enforce exact ownership, fields, references,
slots, anchors and capabilities separately from reusable kernel profiles. New
definitions may reuse an unchanged profile after review. Only text point/range
anchors are advertised;
component/field/cell anchor resolution remains deferred. Reference and slot
constraints pin exact type/version keys, so a new dataset version does not
silently become compatible with an old view definition.

Format-1 manifest/catalog schemas and their interpretation are frozen. Baseline
validation retains their source bytes; future formats require new schema IDs,
files and validators while preserving the old ones. Embedded value schemas
forbid all references, including local fragments. Offline source hashes remain
integrity pins, not canonical state hashes.

## Migration boundary

A future executable component-schema migration is a deterministic, bounded,
explicit operation over one component and its exclusively owned durable state
inside one scope. It preserves component/type/scope identity and incoming
references; placement remains K2-owned. Both exact source and target definitions,
old/new canonical vectors, failure atomicity and a concurrent-edit policy must
be accepted before the edge becomes executable. Type changes, multi-scope
migration and automatic version selection are not part of this contract.
Edges only upgrade to a strictly higher version; downgrades require a separate
compatibility/export policy. Incoming reference/slot constraints must accept the
new exact definition or the migration fails atomically.
K0 defines this admission gate; K1 and K2 do not silently inherit an online
migration implementation. Snapshot artifact migration is a separate concern.

## Compatibility consequences

> Superseded in part by ADR-0021: the epoch-3, snapshot-3 and protocol-v3
> transitions planned here were removed with every import transition.

K0 changes no runtime bytes, opcode, hash domain or protocol version. The seven
current artifact read/write sets remain unchanged; new profiles are explicitly
contract-only in the registry.

K1 persistence of the envelope/catalog changes canonical component state and
therefore requires canonical-state epoch 3 and snapshot format 3, new state and
snapshot hash domains, old decoders/goldens and a separately reviewed transition
ADR with exact mappings. Existing built-in ChangeBody-v1 histories can be replayed
without rewriting their bytes or identities if that mapping is proven; a
renderer-facing derived view alone is not an unknown-state persistence solution.

Protocol v2 executes only `(1, 2, 2)`, so mutable transport of the new state needs
an explicit protocol-v3 transition. New generic creation, migration and K2
lifecycle operations require ChangeBody v2 and a new ChangeId domain because
v1's opcode set is closed. None of these future versions is enabled by K0.
Older snapshots that exceed future kernel limits must fail migration explicitly,
never be trimmed or rewritten in place.

## Verification and milestone ownership

K0 validates the five manifest definitions, the exact catalog, references and
migration declarations, canonical-JSON restrictions, resource bounds and
negative cases using the standard JSON Schema validator plus domain checks.
K1 owns executable envelope/registry/ownership/reference/capability and opaque
round-trip vectors. K2 owns move/lifecycle and cycle/permutation oracles.
No green document/schema check proves runtime support, performance or shipment.
