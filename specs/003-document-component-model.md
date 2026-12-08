# SPEC-003: Document and Component Model

Status: Accepted Block Kernel contract, implemented in Rust (K1 and K2) as the only document model
Depends on: SPEC-002, SPEC-004, SPEC-006, SPEC-011
Related ADRs: ADR-0003, ADR-0012, ADR-0013, ADR-0016, ADR-0017, ADR-0018, ADR-0021, ADR-0022, ADR-0023, ADR-0027, ADR-0028

## 1. Scope and current implementation

A document contains scopes, a pinned component-definition registry and a
component placement relation. The initial implementation keeps all mutable MVP
state in one root scope; a change targets exactly one scope. Multi-scope atomic
changes remain deferred.

The Block Kernel is the only document model (ADR-0021). Every
`DocumentRuntime` constructor and snapshot restore uses it, and there is no
runtime-profile selection. Change-body 2, canonical-state epoch 4 and
snapshot-blob 4 carry it: ADR-0017 defines the persisted registry, envelopes
and root bindings, and ADR-0018 defines the `component_placement` log,
explicit lifecycle states (`Attached`, `Detached`, `Tombstoned`), named parent
component slots, and conflict diagnostics.

## 2. Component envelope

```text
ComponentEnvelopeV1 {
  component_id: ComponentId       // 16 bytes, derived from created_by (ADR-0022 rule I1)
  type_id: TypeId                 // qualified ASCII identifier
  schema_version: u32             // exact, positive version
  state_scope_id: ScopeId         // immutable owning scope
  created_by: OperationId         // the operation 129 that created the component
  definition_hash: [u8; 32]       // pinned content address (ADR-0022 rule R-c)
  durable_state: FieldName -> Register | (Key -> Register)
                                  // one causal register per profile_state field and per
                                  // profile_map key (ADR-0022 decision 4); durable fields only
  owned_resources: FieldName -> ResourceIdentity   // derived OwnedTextId per owned field (rule I3)
  references: FieldName -> ComponentReference
  extensions: NamespacedKey -> CanonicalValue
}
```

Every component is created by operation 129 and has one of three state profiles
(ADR-0022 decision 5): `core.generic.v1`, `core.dataset.v3`, or
`core.derived-view.v1`. No component has a typed payload outside this envelope, and no
author chooses an identity. The `ComponentId` is the first 16 bytes of the
domain-separated SHA-256 of the canonical `OperationId` of the creating operation 129,
and each owned text identity (`OwnedTextId`) is derived from that `OperationId` and the
field name (rules I1 and I3). A host therefore learns the identity of a new component
from the commit or step result of the command that created it and never supplies it.
The envelope's `created_by` equals the operation's own `OperationId` (rule C6).

Component identity MUST survive movement, renderer replacement and any future
supported schema migration. A ComponentId MUST NOT be reused for a different
component family, even after tombstoning, and a derived value that equals an existing
identity of the same kind is structurally invalid (rule I2). Type and state scope are
immutable; schema version changes only through a supported explicit migration. Creation
provenance must be covered by accepted actor-clock identity. Compaction does not
authorize inventing provenance.

The envelope has no parent pointer, mutable numeric index or duplicated child
list. Parent/slot placement is a separate kernel relation owned by K2. An
ownership/resource reference is not a placement edge. Renderer state never
rewrites either one.

`durable_state` holds only the replicated register fields of the definition. A
`profile_state` field has one register (a non-empty antichain of candidates
`[operation-id, mark-value]`), and a `profile_map` field has one register per key. Owned,
reference and local fields never appear in it (rule P2), an immutable `profile_state`
field holds the one `Set` of the creating operation (rule P4), and every candidate
validates against the value schema of its field when a snapshot is admitted (rule R4).
`extensions` uses the existing bounded CanonicalValue grammar. Unknown extension values
MUST survive canonical round-trip exactly. Extensions cannot add hidden ownership,
references, commands or executable reducers; those semantics require declared
kernel-visible fields and a supported definition. Unknown top-level envelope fields require
a new envelope contract, not silent ignore behavior. The binary envelope encoding is the
`component-envelope-v1` rule of `schemas/wire-protocol.cddl`, carried by canonical-state
epoch 4.

## 3. Definition registry and manifests

The document registry is the official definition set O plus every definition
introduced by an admitted operation 131 (ADR-0022 rules R-a and R-d). O is the
set in `schemas/component-registry-official.json`. Its SHA-256 is pinned in
`schemas/contract-versions.json`, and the build fails on a mismatch. Operation
131 (`registry-append`) introduces definitions; its admission rules, provenance,
and conflicts are stated below.

The registry is content-addressed. Each definition has
`definition_hash = SHA-256("collab-runtime/component-definition/v1" || 0x00 ||
canonical CBOR of the manifest)` (rule R-b). The registry state is `component-registry-state = [official, entries, diagnostics]` (rule R-i
as amended by RR1). `official` is the SHA-256 of the official file and stands for every
definition of O. Each entry is `[definition_hash, definition, introduced-by]`, entries are sorted
by definition hash, and they hold only the definitions that operations 131 appended. The set only
grows: an entry is never removed or rewritten. `introduced-by` is the sorted set of distinct
operation identities that introduced the hash (rule R-p). A definition of O has no entry and no
provenance, and a 131 that carries one adds nothing for it. Every entry requires a non-empty list,
and snapshot admission refuses an entry without one and an entry whose hash is a hash of O (rule
R-i). Two different definitions
may share one `(type_id, schema_version)`. Each keeps its own hash and gets a
`DefinitionKeyConflict` diagnostic (rule R-e). Diagnostics are recomputed from the effective
registry (O plus the entries) at admission. `ComponentDefinitionConflict` remains for duplicate
keys inside the single official file, and for a key-only lookup of a key that
two entries share.

Operation 131 has the wire form `[131, [definitions: [+ component-definition-v1]]]`
(`schemas/wire-protocol.cddl`, operation tag 131 in `schemas/contract-versions.json`).
Its admission is all or nothing. A change that carries an operation 131 with any
refused definition is rejected whole (ADR-0022 rule O3), and a refused operation
leaves the registry unchanged.

- Each definition passes rule R-f: manifest format 1 rules, the closed value
  schemas, the state profile of the implemented set, the `type_id` grammar and
  its 128-byte limit, the rule that a `core.` identifier is admitted only when
  its hash is in O, and the generic commands and capabilities of the profile.
  The `state_profile` field is an identifier of the type-id grammar on the wire
  (ADR-0022 decision 6); the implemented set is enforced here, at admission, so
  a grammatical profile outside it is refused with `UnsupportedStateProfile`.
  Count budgets are not change-admission rules (rule B-1).
- A hash may appear once in one operation 131. A repeated hash is refused.
- Rule R-f step 5: a definition whose hash is already present is an idempotent
  no-op for the definition, and its provenance is recorded (rule R-p); for a hash of O nothing is recorded (amendment RR1). The
  operation that carries it is still subject to the visibility rule below.
- Provenance (rule R-p): every admitted 131 adds its OperationId to the
  `introduced-by` list of each hash it carries that is not a hash of O, including a hash that is
  already present. The definition bytes do not change. The list is a set of distinct
  OperationIds, sorted by actor identity bytes, then actor sequence, then operation
  index. A hash of O has no list: a 131 that carries a definition of O adds nothing for it (amendment RR1).
- Visibility (rule R-h): a hash of O is always valid. Any other entry is valid for
  a later operation only when one of its introducers is that operation or causally
  precedes it. An introducer earlier in the same change precedes a later operation
  of that change. A concurrent introducer is not valid.
- A definition names keys in two places: the target definitions of a reference
  field and the allowed definitions of a slot. Each key must be visible to the
  operation that carries the definition, by the same rule R-h applied to the
  entries of that key. The check applies to every definition the operation
  carries, whether its hash is fresh or already present (RM4.4 run 8). A reference
  target must also be a dataset definition. A key that is visible only through a
  concurrent operation is refused with `InvalidComponentReference` for a target
  and `InvalidComponentDefinition` for a slot. The decision reads only the causal
  past of the operation under judgment, so every replica reaches the same decision
  for the same operation whatever the arrival order, and every admitted state
  stays snapshot-admissible. A re-carried hash is therefore a no-op for the
  definition, but the operation can still be refused by visibility. ADR-0022 rule
  R-f does not state this reading; the owner ratifies it.
- Operation 131 has no undo. The registry only grows (rule R-d).

Snapshot admission (rule R-i) recomputes every diagnostic and requires the
decoded list to equal the recomputed list exactly. Every introduced-by member
must be covered by the snapshot actor clock, and a member that is not covered is
refused with the operation identity invariant.

Every envelope pins `[type_id, schema_version, definition_hash]` (rule R-c).
Resolution compares the exact content hash. A component never resolves to the
newest installed definition of its key. An envelope whose pin has no matching
entry is refused with `UnsupportedComponentVersion`. A document pins the exact
canonical definition content for every used key. Resolution MUST NOT choose
the newest installed version, infer a version from a package number, or load a
remote schema URL. The offline catalog's raw-file SHA-256 checksums protect its
distributed files. They are not replacements for the document's canonical
registry state.

Manifests declare their own format version, exact type/schema version, kernel
state profile, fields, slots, semantic command bindings, anchor families,
capabilities and explicit-only migration policy. Fields distinguish:

- `owned_resource`: an exclusively owned primitive such as RText;
- `profile_state`: durable data governed by the registered built-in state profile;
- `profile_map`: a keyed map of causal registers governed by the state profile (ADR-0022 decision 4);
- `reference`: a declared non-owning component reference;
- `local`: derived, user-scoped or presence data, excluded from canonical state.

All official and app-defined components execute on the three generic state profiles
(`core.generic.v1`, `core.dataset.v3`, and `core.derived-view.v1`). Declaring RMoveList, RTree,
filters, custom reducers or arbitrary commands does not make them supported.
Only actually implemented/profile-validated semantics may be reported as
available. The accepted identifier grammar and structural limits are enforced
by `schemas/component-manifest.schema.json`; semantic catalog checks supplement
JSON Schema, including unique command names and reference target definitions.

Each immutable catalog definition records exact field descriptors,
including required ownership, references and local-state exclusions, closed slot
contracts, anchor families and capabilities. A manifest must match that contract;
a field-name allowlist is insufficient. Definition contracts are separate from
reusable profiles: new exact type/version definitions may use an existing profile
when independently reviewed as compatible with its semantics. Changed kernel
payload/command semantics require a new profile identity; changed per-definition
constraints require a new definition version. Command bindings must be within
the profile and present in both Rust and IDL. The initial anchor
declarations include only implemented text points/ranges; component, field and
cell anchors remain deferred. Profiles are reviewed contract data, not automatic
proof that a future runtime implementation conforms to them.

Manifest format 1 is amended in place by ADR-0022 (decisions 4 and 6), ADR-0027,
and ADR-0028: the closed `value_schema` grammar, the `profile_map` kind, and the
optional `root_placeable` key replace the Draft 2020-12 schemas of the earlier format.
`root_placeable` is a boolean that defaults to true (ADR-0022 decision 8.2, row 1).
`component-definition-v1.commands` is declarative metadata only and does not gate
runtime mutations; action protection uses `scope_policy.protected_definitions` (ADR-0027).
A `profile_state` field may declare optional `unique_among_siblings: bool` (default
`false`, ADR-0027), which is valid ONLY when `required: true` AND `immutable: true`.
An `owned_resource` field with `text_policy: "rich"` may declare optional
`allowed_marks` (subset of the 14 active formatting mark keys) and `allowed_inlines`
(subset of the 4 inline kinds); both keys are forbidden when `text_policy` is `"plain"`
(ADR-0027).
A `slots` entry declares `allowed_definitions` (`0..=64` exact definition keys) and
optional `allowed_capabilities` (`1..=64` unique `capability-id` strings using the
`type-id` grammar, ADR-0028); at least one of `allowed_definitions` or
`allowed_capabilities` MUST be non-empty. In the official set O, the six FLOW container
slots (`core.blockquote.content`, `core.callout.content`, `core.column.content`,
`core.details.content`, `core.footnote-definition.content`, and `core.table-row.cell`)
declare `"allowed_capabilities": ["core.flow-block"]`, all 20 official FLOW definitions
declare `"core.flow-block"` in `capabilities`, and structural slots
(`core.details.summary`, `core.column-group.columns`, `core.table.columns`,
`core.table.rows`) remain strictly closed.
A `slots` entry may carry the optional key `slot_family` (ADR-0023 decision 2), a
closed object `{prefix, key_slot, key_definition}`. The entry that carries it
declares the family and no static slot (rule F1): its name equals the `prefix`, its
`min` is 0 and its `max` is null, its `allowed_definitions` and `allowed_capabilities`
apply to every member,
the `prefix` is the text `cell` (ADR-0023 decision 2 fixes it, and a definition that
names another prefix is an invalid definition), `key_slot` follows the plain slot
grammar (`[a-z][a-z0-9_]*`, at most 64 bytes), and `key_definition` is a definition
key, which rule R-h treats as a name like an allowed definition. A static slot name
never contains a colon. The members of a family are the placement-target slots
`cell:<32 lowercase hexadecimal digits>`, where the digits are the ComponentId of the
key component (rule F2); the wire grammar of a target slot stays an unconstrained
non-empty text.
Official media definitions (`core.image@1`, `core.video@1`, `core.audio@1`,
`core.file@1`, `core.media-embed@1`) include optional `alt` (`text <= 2048`) and
`asset_ref` (`text <= 512`) fields, `core.excalidraw@1.files` includes optional
`asset_ref` (`text <= 512`), and `width` on `core.image@1`, `core.video@1`,
`core.file@1`, and `core.media-embed@1` accepts `one_of[positive_decimal (<= 32B),
decimal_percent (<= 32B)]` (ADR-0023 Amendment 1).
No frozen format-1 clause remains. `value_schema` values use the closed grammar
of ADR-0022 decision 4 and nothing else; the Draft 2020-12 vocabulary (for
example `integer`, `minimum`, and `maximum`) is refused.

## 4. Ownership

Each durable primitive object has exactly one owner:

```text
ResourceOwner = ScopeRoot(ScopeId) | ComponentField(ComponentId, FieldName)
ResourceIdentity = Text(TextId)    // typed namespace, distinct from ComponentId
ScopeResourcesV1 {
  root_owned_resources: Set<RootOwnedResource>
}
RootOwnedResource = [0, text_id: TextId, created_by: OperationId]   // sorted by text_id
```

The scope's `root_owned_resources` set and each envelope's `owned_resources`
bindings are authoritative canonical state. After validating all definitions and
envelopes, they MUST form an exact disjoint partition of the scope's durable
primitive resources: no missing resource, orphan, duplicate owner or cross-scope
binding is admitted. An unregistered envelope fails mutable admission before
ownership is interpreted; its resources never fall back to root ownership.

Standalone RText is legal. A root text is created by operation 36
(`RootTextCreate`, ADR-0022 decision 2.3), which adds an explicit root binding that
records the creating `OperationId`. No operation creates a root text by naming it,
and no host chooses its identity: the `TextId` is the `RootTextId` that the creating
operation derives, so admission checks that each binding names the derivation of its
`created_by`, that `created_by` is covered by the actor clock of the snapshot, and
that every run and mark recorded in the text happens after its creator (rules T7 and
O1a). A component never adopts an existing text: operation 129 creates one fresh RText for each
`owned_resource` field of the definition, under an identity derived from the creating
`OperationId` and the field name (ADR-0022 rules I1 and I3), and adds its component field
binding. A resource already owned by another component cannot be silently shared. Any
`core.generic.v1` definition declares 0 to 64 `owned_resource` RText fields (each with
`text_policy: "rich"` or `"plain"`), while `core.dataset.v3` and `core.derived-view.v1`
definitions own none.
Ownership indexes are derived from these authoritative root/envelope bindings,
validated on admission/restore and rebuilt deterministically, not separately
replicated competing state. No import derives bindings from another state
representation; no component or creation provenance is invented.

Moving a component does not move or duplicate its state ownership. Tombstoning
keeps ownership/provenance required by anchors, references, undo and retention.
Deleting a view MUST NOT delete its dataset. Sharing uses references (a derived view
names its dataset through a `strong_local` `source` reference); no implicit cascading
delete or ownership transfer exists.

## 5. References

```text
ComponentReference { target_scope: ScopeId, target_component: ComponentId }
```

Document identity is the enclosing document; cross-document component references
are not admitted. Definitions state exact `(type_id, schema_version)` target
constraints in `target_definitions`, scope policy
and integrity. Initial table/chart `source` references are `strong_local`, target
`core.dataset@1`, and require the same loaded scope. Missing `strong_local`
targets or wrong target definitions (`!= core.dataset@1`) MUST fail admission
with `InvalidComponentReference` (no placeholder dataset is synthesized),
whereas chart `label_field` / `value_field` column-type matching is a
projection-time check per section 8 rule `V2` (ADR-0023 decision 1) rather than
an admission failure.

Slots likewise use exact `allowed_definitions` keys. Appending another version
of a type never implicitly expands existing reference/slot compatibility.
Admission and any future migration must check incoming constraints against the
target's resulting definition; retaining identity alone is insufficient. An
incompatible incoming constraint rejects migration without changing state.

Soft/loadable references may preserve an unavailable target identifier, but
capability discovery must report the actual resolver support. Resolution is
derived: `resolved`, `missing_loadable`, `tombstoned`, `inaccessible`, or
`invalid_type`. RM4.5 R2 implements this for generic references: a
soft_loadable reference admits any target identifier in its scope at creation
and at admission, and `ComponentState::resolve_reference` derives
`missing_loadable`, `tombstoned`, `invalid_type`, or `resolved` from the
current state. `inaccessible` is not derived, because no access model exists
yet. A strong_local reference requires the operation 129 that created its
target in the causal past of the 129 that holds the reference, or earlier in the
same change at a lower operation index (ADR-0022 rules O1 and O4), and requires
a target definition among the field's `target_definitions`; it is refused
otherwise. A target that the receiver does not hold, a target that the receiver
holds but that was created concurrently with the referencing 129, and a target
of another definition are each refused with `InvalidComponentReference`, and the
refusal rejects the whole change. The causal past is fixed by the change, so
every receiver gives one answer in every delivery order. A change whose declared
dependencies have not arrived is pending until they do (SPEC-002 section 5), and
the same rule governs every operation that names a component (operations 128
and 130) and operations 32 to 35 on an owned text (rules O4 and T3). Snapshot admission applies the same rule to the
recorded state (RM4.5 review fix F2), through the actor clock of the snapshot: every register
candidate of a component is the creating operation itself or happens after its 129, and every
placement-log entry happens after the 129 of the component that it places and of each component
that its action names (the parent of a slot and the block anchors) that the snapshot holds; a
register violation is `InvalidComponentEnvelope` and a placement violation is
`InvalidComponentPlacement`. Access-aware and
cross-scope loading are not implemented by K0;
K1 must not claim them without the relevant host/service contracts. No resolver
performs implicit network I/O, deletes a reference on lookup failure, or grants
access merely because an identifier is known. General reference cycles do not
imply ownership or placement cycles.

## 6. Availability and unknown state

A capability query distinguishes the exact definition's declarations from
`can_validate`, `can_preserve`, `can_mutate`, and local renderer availability.
These are support facts, never authorization grants. The query result must
explain unavailable schema/profile/renderer support without guessing.

For a registered definition using a supported kernel state profile, missing
renderer code MUST NOT prevent validation, synchronization, canonical hashing
or round-trip preservation of state, ownership and references. Hosts expose an
opaque rendering placeholder with the real component identity. K2 placement
must also survive renderer absence when implemented.

An unregistered type/version or unsupported state profile is not known-valid.
Inspection may preserve its bounded bytes read-only, but mutable admission MUST
return `UnsupportedComponentVersion` or `UnsupportedStateProfile`; it must not
substitute a built-in type or pretend reference validation succeeded. Unknown
required operations continue to fail artifact-version/capability negotiation.
A plugin installation is not permission to reinterpret already pinned bytes.

Every `owned_resource` RText field declares `text_policy` as `"rich"` or `"plain"`
(ADR-0022 decision 4, ADR-0023 Consequences, ADR-0024 rules I4 and M3, ADR-0027;
root texts created by operation `36` are always `"rich"` under rule T5). `"rich"`
admits `InsertText`, `DeleteText`, inline void atoms (`InsertInline`, operation `35`),
formatting marks (`SetMark` and `ClearMark`, operation `34`) from the closed mark
catalog of ADR-0024 decision 3, and comments; a `"rich"` field MAY further narrow
admitted marks and inline kinds via manifest `allowed_marks` (subset of the 14 active
formatting keys) and `allowed_inlines` (subset of the 4 inline kinds), enforced as a
pure causal-past Tier 1 rule at command lowering, change materialization, and snapshot
admission, and documents MAY narrow official or custom definitions at local authoring
and relay boundaries via `scope_policy.text_policy_overrides` (Tier 2). `"plain"`
(used by `core.code-block@1` and `core.equation@1`) forbids `allowed_marks` and
`allowed_inlines`, admits `InsertText`, `DeleteText`, and comments, and uniformly
rejects ALL `TextMarkSpan` (operation `34`) and `InsertInline` (operation `35`)
operations with `CollabError::Structural` at operation application and
`CollabError::InvalidSnapshot` (`TextOwnership`) at snapshot admission while
ADR-0024 decision 6 suggestions remain deferred.

## 7. Schema migration

Migration MUST be requested explicitly. Open, decode, snapshot restore, renderer
selection and registry lookup MUST NOT migrate state. The initial catalog has
no executable migration edges. A missing/unavailable edge returns
`MigrationUnavailable` and preserves all source identity/state bytes.

An executable edge is immutable, directed, exact-versioned, strictly increasing
in schema version (`from_version < to_version`) and scoped to one
component plus its owned durable resources in one scope. It must preserve
component/type/scope identity and incoming reference identity; it does not
implicitly change K2 placement. It requires a deterministic pure transform,
validated exact source and destination, bounded work, atomic failure, old/new
vectors, and an accepted concurrent-edit/mixed-version policy before activation.
No custom code from a manifest is executed. Type changes, multi-scope migration
and online migration conflict rules are not implicitly provided by K1 or K2.
Downgrades are outside this contract; interpreting new state with an older
definition requires a separately accepted compatibility/export policy.

Component schema migration is not an artifact transition, and no artifact
transition exists. Before the first release, a change to the envelope encoding
or another canonical artifact amends the single current contract in place
through an accepted ADR, with regenerated and independently verified goldens
(ADR-0021). Executable schema migration edges follow ADR-0016's migration
boundary.

## 8. Initial built-in state profiles

Three state profiles are executed (ADR-0022 decision 5, renamed by ADR-0023 decision 1):
`core.generic.v1`, `core.dataset.v3` and `core.derived-view.v1`. The retired typed
profiles `core.text-block.v1`, `core.dataset.v2`, `core.table-view.v1` and
`core.chart-view.v1` are no longer named by any definition, and a definition that names one
is refused with `UnsupportedStateProfile`. The official set O
(`schemas/component-registry-official.json`, ADR-0022 rule R-a) defines the 24 components of
ADR-0023 decision 1. This table lists the two text blocks and the dataset family; ADR-0023
decision 1 lists the fields and the slots of every other definition:

| Type/version | State profile | Fields |
| --- | --- | --- |
| core.paragraph/1 | core.generic.v1 | One rich owned text `text`, the block styles, and the list fields (ADR-0023 decisions 3 and 4) |
| core.heading/1 | core.generic.v1 | One rich owned text `text`, a required mutable `level` register of 1 to 6, the block styles, and the list fields |
| core.dataset/1 | core.dataset.v3 | Immutable required `columns` register and the `cells` profile map (rules D1 to D5 below) |
| core.table-view/1 | core.derived-view.v1 | Immutable `source` reference to `core.dataset@1` and a derived local `projection` |
| core.chart-view/1 | core.derived-view.v1 | The table view's fields, and immutable required text registers `label_field` and `value_field` |

Core envelope fields, ownership/resource IDs and reference targets are not stored twice
inside the registers. Envelopes carry `created_by`, owned TextIds and the dataset source
reference of a view; a dataset preserves every cell candidate, and view rows and points
remain derived. Paragraph and heading blocks enter `ScopeRoot` through an explicit
`128` `Attach` placement, in the same change as their `129` or in a later one (section 10;
ADR-0022 decision 8.1); a creation seeds no placement. No root/document ComponentId or
replacement creator is fabricated.

**Dataset (ADR-0023 decision 1, rules D1 to D5).**

- D1. `columns` is an immutable required `profile_state` register that holds an array of
  at most 256 records `{field_id, type}`, where `field_id` is text of 1 to 64 bytes, `type`
  is `"text"` or `"int"`, and the `field_id` values are unique. Operation 129 writes it from
  the creation fields, so a dataset has its columns from its creation, and no later
  operation changes them.
- D2. `cells` is a `profile_map`. A key is the lowercase hexadecimal encoding of the canonical
  CBOR of the two-element array `[row-id, field-id]`, where both elements are text of 1 to 64
  bytes, so a key is at most 266 bytes. A key that is not exactly this encoding is invalid. The
  `field-id` names a column of the dataset.
- D3. A cell value has the type of its column: text (at most 65,536 bytes) for `"text"`, and a
  signed 64-bit integer for `"int"`. The value schema of `cells` is a `one_of` of the text and
  the bounded integer, and the type of the column is checked when a write or a snapshot is
  admitted.
- D4. A cell is never cleared: Clear is rejected for `cells` keys (ADR-0022 rule P6). Dataset
  deletion, row deletion and formulas are not part of the contract.
- D5. Rows are implicit. A row exists in a projection when it has at least one visible cell,
  and there is no row record.

Every cell is one causal register (ADR-0022 decision 4, SPEC-004 "Generic causal registers
(ADR-0022 decision 4)"). Concurrent writes to one cell stay as candidates, the visible value is the value of the
candidate with the greatest `OperationId`, and a write that leaves the visible value unchanged
changes canonical state without a visible patch.

**Derived views (rules V1 to V3).**

- V1. A `core.derived-view.v1` definition has exactly one `source` reference to
  `core.dataset@1`, with integrity `strong_local`, scope policy `same_scope`, and `immutable`
  true. The reference is created by operation 129 and is checked when the component is created
  and when a snapshot is admitted: the target exists in the scope and has the definition
  `core.dataset@1` (ADR-0022 rules C5 and O4).
- V2. A chart's `label_field` names a `"text"` column of its source, and its `value_field` names
  an `"int"` column. Both are immutable text registers. Their match with the column types is
  checked when the chart is projected, not when it is admitted: a mismatch is an invalid
  projection of that chart and does not reject a change or a snapshot.
- V3. Table and chart projections are derived and never canonical. A projection changes only
  when its visible rows or points change, and the runtime reports the change as a
  `DerivedChanged` patch (ADR-0022 decision 9, rule P-D), together with the `ComponentChanged`
  patch of the dataset cell that changed (rule P-C).

There are no typed host commands for a dataset, a cell, or a view (RM4.5 R5, remediation
decision D2). A host creates a dataset or a view with the generic `CreateComponent` command
of its pinned definition (operation 129) and writes a cell with the generic `SetField` command
on the `cells` field (operation 130); a host library offers `createDataset`,
`setDatasetCell`, `createTableView`, and `createChartView` as sugar that builds exactly those
generic commands. No command produces the retired typed operations 112 to 115. A host reads
the identity of a created dataset or view from the created identities of the commit or step
result (ADR-0022 decision 2.1), and pins the definition from the registry keys of the runtime
(`ARCA_CAP_GENERIC_HOST_COMMANDS`).

All 24 official definitions of ADR-0023 decision 1 live in
`schemas/component-registry-official.json` with all slot minimums set to `0` (owner decision
`16-11-2026`), including nested container slots and `cell:<column_id>` slot families, while
component attach, move, detach, tombstone, and restore execute through operation `128`.
Dataset field/row moves, filters, sorts, formulas, chart-type changes, and measure editing
remain outside the initial contract. Future types may compose additional official primitives
only after their contracts are accepted.

## 9. Resource profile and errors

Initial kernel admission ceilings (host limits may only tighten):

| Resource | Maximum |
| --- | ---: |
| Type, capability, state-profile or namespaced extension identifier | 128 ASCII bytes |
| Field, slot or command name | 64 ASCII bytes |
| Manifest, as canonical CBOR (the bytes its hash covers, ADR-0022 decision 10) | 64 KiB |
| Offline catalog source file (build input only, never document state) | 1 MiB |
| Definitions per registry (document registry state) | 1,024, each at most 64 KiB canonical (ADR-0022 decision 10) |
| Fields / slots / commands / capabilities per definition | 256 / 32 / 64 / 64 |
| Components in state `Attached` or `Detached` per scope (live) | 65,536 (budget, ADR-0022 decision 8.5) |
| Components in state `Tombstoned` per scope | 65,536 (budget, ADR-0022 decision 8.5) |
| Values of the canonical state of a snapshot | 1,048,576 (SPEC-002 decode profile; budget, ADR-0022 decision 8.5) |
| Owned resources / declared references per component | 64 / 256 |
| Manifest/catalog JSON value depth, including root at depth 1 | 32 |
| Placement log entries | No cap: the log is bounded by the snapshot bytes and values only |
| Component state plus all owned state | Remaining 64 MiB snapshot admission budget |
| Document registry state (all definitions, provenance, diagnostics) | Counted against the 64 MiB snapshot admission budget; the 1 MiB offline catalog limit does not bound it |

Budgets (ADR-0022 decision 8.5, rules B-1 to B-4). A snapshot must respect five
budgets: the live components of a scope (65,536), the tombstoned components of a
scope (65,536), the definitions of the effective registry (1,024, the hashes of O
included), the values of the canonical state (1,048,576, the total-values limit of
SPEC-002), and the bytes of the encoded blob (64 MiB). The budgets are accounting,
never canonical state: no budget enters a snapshot, a hash, or a change. A component
with no placement state is `Detached` and counts as live, and a component that an
accepted Tombstone took counts as tombstoned.

- B-1. Change admission never refuses a valid, causally ready change because a
  budget is reached, on any path that applies a change: a remote apply, a silent
  batch, recovery, and a promotion all admit it. A remote change may carry the 1,025th
  definition or create the 65,537th live component, and a state past a budget still
  hashes, encodes, and serves reads. A count-based refusal would make acceptance
  depend on delivery order (ADR-0013).
- B-2. Local authoring keeps a reserve and refuses a local command with
  `LimitExceeded` when the state that the command stages is past it. The reserve is
  99% of a count and of the values, rounded up (1,014 definitions, 64,881 live
  components, 64,881 tombstoned components, 1,038,091 values), and 1 MiB short of the
  bytes budget (63 MiB). The counts of the staged state are exact, and the values and
  the bytes are the exact measure of the staged state, which the runtime reaches only
  when a running upper bound crosses a threshold (the bound is reset to the exact
  measure whenever a snapshot is encoded and grows by a sound bound of each installed
  change), so a document far below its budgets is checked without an encode. A
  command inside a transaction sees the commands before it, a refused command leaves
  the state, the patches, and the outbound changes as they were, and the
  limit kinds are `live-components`, `tombstoned-components`,
  `component-definitions`, `snapshot-values`, and `max_snapshot_bytes`.
- B-3. The relay refuses a batch whose staged state would exceed one of the five
  snapshot budgets or `max_frontier_heads` (`256`, SPEC-002 section 15) with the
  terminal Nack `LimitExceeded` before anything is persisted (SPEC-007, SPEC-008). It
  applies the same refusal to an appended definition that conflicts under rule R-e
  only when its policy is configured to. The refusal is relay policy and not a merge
  rule.
- B-4. Snapshot admission refuses a state past a budget with `LimitExceeded`: the
  resource `live components per scope`, `tombstoned components per scope`, or
  `component definitions` for the counts, and the limit kinds `cbor_total_values` and
  `max_snapshot_bytes` for the values and the bytes, which the decode profile
  enforces. The values of a snapshot are counted by two decodes, the nested state
  and the wrapper (nine values and five per actor-clock change besides its
  dependencies), so a document of about 175,000 changes reaches the wrapper limit
  before the byte budget.

Existing CBOR depth, total-value, string/payload, ChangeBody and snapshot limits
also apply cumulatively. A component limit does not multiply the scope budget.
The catalog cannot loosen runtime limits or allocate unbounded migration work.
Until executable migration has a proven resource profile, it remains unavailable.
A valid old snapshot outside a future profile is rejected for migration with
its original artifact intact, never truncated into the new model.

K1 typed failures include `ComponentDefinitionConflict`,
`UnsupportedComponentVersion`, `UnsupportedStateProfile`, `InvalidComponentDefinition`,
`InvalidComponentEnvelope`, `OwnershipConflict`, `InvalidComponentReference`,
`MigrationUnavailable` and existing structured limit/allocation errors. K1 and K2 implement
these through the typed `CollabError::ComponentKernel` family. Native C ABI v1.2
(ADR-0019) maps `CollabError::ComponentKernel` to `ARCA_STATUS_COMPONENT_KERNEL_ERROR` with
typed `ARCA_SUBCODE_KERNEL_*` subcodes.

A snapshot or a change whose component state breaks a register or dataset rule is refused with
`InvalidComponentEnvelope`: an identity that is not the derivation of `created_by`, a register
whose candidates are unsorted, repeated, causally ordered or not covered by the accepted actor
clock, a value that does not match its value schema, a missing required register, an immutable
field that is not the one `Set` of the creating operation, and every dataset rule of section 8
(repeated or empty column identifiers, a cell key that is not the canonical key encoding, a cell
that names no column, a value of the wrong type, and a Clear). A reference that is not a reference
field, a missing required reference, and a `strong_local` target that is absent, in another scope
or of another definition are refused with `InvalidComponentReference`.

## 10. Component placement and lifecycle (K2)

ADR-0018 defines the placement relation of the Block Kernel, amended in place by
ADR-0022 decision 8, ADR-0023 decision 2, ADR-0027, and ADR-0028.
Every component in a scope has one derived `ComponentLifecycleState`:

- `Attached { target: PlacementTarget, index: u32 }`: placed in `ScopeRoot` or
  `ComponentSlot { parent, slot }` at zero-based position `index`.
- `Detached`: unparented within the scope; its envelope, owned resources and
  incoming references remain live.
- `Tombstoned`: logically deleted; omitted from visible slot orders, while its
  envelope, owned resources and creation provenance are retained for anchors,
  references (`ReferenceResolutionState::Tombstoned`), audit and `Restore`.

Change-body 2 carries `Operation::ComponentPlacement` (opcode `128`), whose
`Attach`, `Move`, `Detach`, `Tombstone` or `Restore` action uses sibling
`(before, after)` `BlockRef` anchors where it names a target. Every component creation (operation
`129`) starts `Detached`; initial placement is an explicit `128` `Attach` in the same change or a
later one (ADR-0022 decision 8.1), and no creation seeds a placement entry. Rule O1 makes the 129
of every component that a 128 names (the placed component, the parent of its slot, and its block
anchors) a causal predecessor of that 128.

Canonical state persists `component_placement = [log, states, diagnostics]`.

**Ordering (causality only).** The reducer replays `log` in one total order: Kahn's algorithm
with minimum-OperationId tie-breaking over the causal order of the entries, and over nothing else.
An entry precedes another when the OperationId of the first happens before the second (one actor is
a chain by sequence and operation index; two actors are related through the dependencies of their
changes, including compacted coverage). The ADR-0018 edge from the creation of a component to its
later references is not an ordering rule: after rule O1 and decision 8.1 every such pair is already
causal, because the creation is a 129 and the log holds 128 entries only. Two replicas that hold
the same log therefore hold the same total order, and an entry that arrives after its causal
predecessors never changes the relative order of the entries held, so the runtime inserts it into
a maintained order by finding its position among the entries concurrent with it (the incremental
reducer of ADR-0022 decision 8.6). A snapshot recomputes `(states, diagnostics)` from `log`
and rejects any mismatch with `InvalidPlacement`; it builds the order the same way, from the
dependencies of its actor clock.

**Rules.** Tombstone wins over concurrent `Move`, `Attach` or `Detach` (which are skipped
and recorded as `InvalidLifecycleTransition` diagnostics), and local authoring
commands that mutate a tombstoned component or its owned resources are rejected
with `ComponentTombstoned`. For `Attach`, `Move` and `Restore` the rules apply in this order. The
lifecycle check (a `Restore` needs a component that is tombstoned now or was tombstoned by an
accepted `Tombstone`). The target: a `ScopeRoot` target of a definition whose `root_placeable` is
false is `SlotConstraintViolation`; a slot target checks the parent chain (the component is its own
parent or an ancestor of the parent: `CycleDetected`), then parent existence, non-tombstoned
state and `ScopeRoot` reachability (`TargetUnavailable`), then that the slot is a declared static
slot or a member of a slot family of the parent and that either `allowed_definitions`
contains the child's definition key or `allowed_capabilities` intersects the child
definition's `capabilities` (ADR-0028; otherwise `SlotConstraintViolation`), then for a
family member rule F2 (`TargetUnavailable` unless the key
component exists, has the key definition, has its 129 in the causal past of the entry, and is
attached in the key slot of the parent of the owner), then sibling key uniqueness
(ADR-0027: if any `unique_among_siblings: true` field on the child's pinned definition
matches the canonical CBOR value of an `Attached` sibling of the same definition key
in the target slot, skip and record `PlacementConflictReason::DuplicateSiblingKey` `5`),
and then the `max` of a static slot (`SlotConstraintViolation`). For `ScopeRoot`, an
effective `scope_policy.scope_root` additionally enforces Layer 1 placement constraints
(`allowed_definitions`, `allowed_capabilities`, `max`, `leading.max`, and `field_equals`
on `immutable: true` fields; violations record `SlotConstraintViolation`) and
`unique_among_siblings` (`DuplicateSiblingKey`), while local authoring and the relay
durability gate additionally enforce Layer 2 live `field_equals` and `empty_texts`
predicates on both `ScopeRoot` placements and subsequent `SetField`/`InsertText`/`InsertInline`
mutations targeting components attached in the leading prefix (ADR-0027). Leaving a slot
below its `min` is `SlotConstraintViolation`. The
anchors then follow the table of ADR-0022 decision 8.2: `End` before `Start` and the same component
on both sides are `InvalidAnchorOrder`, so are an anchor that names the placed component and an
anchor that was never placed in the target, and every other pair is placed: both anchors present
and in order inserts immediately before the second; otherwise the first, if present, decides and
inserts immediately after it (a positionally inverted pair is not an error: it inserts after
`before`); otherwise the second inserts immediately before it; otherwise the component is
appended.

**Restore cascade.** A `Tombstone` detaches every attached descendant of the component, through
every slot, including the members of slot families, and the reducer keeps, as derived state, the
cascade set of that tombstone in pre-order with the slot and sibling order of each descendant. A
`Restore` places the component by its own action and then re-attaches that set top-down in prior
order (ADR-0022 decision 8.3). A descendant is skipped silently when it is no longer `Detached`; it
stays `Detached` when any placement-log entry for it lies between the tombstone and the restore in the
total order (the owner decision); it stays `Detached` with `TargetUnavailable` when its prior
parent is not `Attached`; and it stays `Detached` with `SlotConstraintViolation` when the slot no
longer allows it. A `Detach` cascade is not reversed. The diagnostic of a descendant names the
restore as its operation and the descendant as its component. The last case (rule 2.4 of ADR-0022
decision 8.3) is unreachable in a valid log: after a `Tombstone`, nothing can fill a cascaded slot
except the cascade itself. The rule is kept as a defensive rule.

**Dependency cycles.** A dependency cycle in the actor clock of a snapshot is always
`InvalidSnapshot` with the invariant `ActorClock`, raised by the wrapper clock validation before
any kernel reduction, whether or not the placement log is empty.

`Restore` transitions a tombstoned component back to `Attached`. Snapshot admission applies rule O1
to every placement entry and recomputes `(states, diagnostics)` from `log` under the
effective `scope_policy`.

**Document scope policy (ADR-0027).** Operation `132` (`scope-policy-set`, lowered from
`host-set-scope-policy` tag `19`, queried via `read-query` tag `9` `scope-policy-view`)
establishes an immutable genesis scope policy when well-formed and neither a prior
operation `132` nor any `ScopeRoot` placement (`128` targeting `[0]`) exists in its
causal past. Canonical state omits `scope_policy` when empty; otherwise `scope_policy =
[entries]` stores every admitted genesis `[operation-id, scope-policy-v1]` pair sorted
ascending by `OperationId`, with `entries[0]` as the deterministic effective policy.
`protected_definitions` and operation `132` are authorized via `SPEC-013` `"structural"`
on the relay and local `AuthoringPrivileges { structural }`. During `ADR-0026` successor
seeding (`seed_successor_from_snapshot`), an active effective policy is carried forward
via genesis operation `132` before any `ScopeRoot` placement, and `reapply-step` skips
operation `132`.

## 11. Required proofs

K0: schema-valid exact catalog, duplicate-key/version rejection, bounded source,
unique field/command/capability declarations, exact definition invariants,
schema-reference rejection and
negative cases. K1: owner/reference integrity, registered renderer-unknown
round-trips, unknown-definition fail-closed behavior, capability honesty and
byte/hash vectors for canonical state and snapshot blobs
(`block-kernel-v4-goldens.json`). K2: placement identity,
concurrent moves, cycle resolution, tombstone/restore, slot constraints and
every relevant delivery permutation. Migration activation has its own proof gate
from section 7.
