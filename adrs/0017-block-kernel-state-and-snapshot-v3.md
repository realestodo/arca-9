# ADR-0017: Persist the Block Kernel in Explicit State and Snapshot v3

Status: Accepted
Superseded in part by: ADR-0021 (the opt-in `block-kernel-v1` runtime profile
`(1, 3, 3)` with canonical-state epoch 3, snapshot format 3 and protocol v3,
the `producer_profiles` registry entries, the explicit v2 import and the
retained legacy reader; the registry, envelope, ownership, admission and
capability rules continue in canonical-state epoch 4); ADR-0022 decisions 1 to 7 and amendment RR1
and ADR-0023 decision 1 (typed text-block, dataset, table-view, and chart-view payloads, the
epoch-1 registry seed, and whole-registry Hello identity are replaced by generic register
`durable_state`, pinned `definition_hash` on `ComponentEnvelopeV1`, canonical registry state
`[official_sha256, appended_entries, diagnostics]`, and Hello official-SHA-256 + state-profile
negotiation).
Date: 2026-09-20

## Scope and rollout

> Superseded in part by ADR-0021: the Block Kernel is the only document model;
> no runtime profile, protocol v3 or producer profile remains.

K1 implements ADR-0016 through an explicit BlockKernelV1 runtime profile.
`DocumentRuntime::new` and existing ABI/WASM/connector constructors retain
legacy `(change-body, state, snapshot) = (1, 2, 2)`. An explicit kernel constructor
or explicit import of a validated v2 snapshot selects `(1, 3, 3)`. Restoring a
v3 snapshot retains that profile. A snapshot decoder never migrates its input.
The v1 replay rule remains unchanged. No historical change bytes or identities
are rewritten. This opt-in boundary precedes the independent ABI/connector gates
required before changing public producer defaults by ADR-0012.

Protocol v3 executes only `(1, 3, 3)`. Its ClientHelloV3/ServerHelloV3 payloads additionally
carry the exact registry epoch and ComponentRegistryHash; other frame payloads
retain the v2 shape with frame version 3. It is selected explicitly with the
kernel runtime. Peers must agree on tuple, registry epoch and registry hash
before accepting changes or snapshots. NackV3 reports the typed
`ComponentRegistryMismatch` code and offered/required epoch/hash pairs, before
joining the session. Those pairs are u64 plus a 32-byte nominal
ComponentRegistryHash, not the u16 artifact-version arrays used by NackV2. Protocol v2 remains exact
`(1, 2, 2)`; neither side silently downgrades or crosses runtime profiles. New
component creation/migration/lifecycle operations remain outside ChangeBody v1.
K1 does not add them or activate component-schema migration.

The machine-readable contract registry advances to schema version 2 and adds
named `producer_profiles`:
`legacy-default` writes `(1,2,2)` over protocol 2 and `block-kernel-v1` writes
`(1,3,3)` over protocol 3. Existing artifact `write` fields retain their default
meaning; explicit read sets and lifecycle entries include implemented v3.
Package version and protocol maximum never select a producer profile implicitly.
Its binding profile separately records the existing FFI/WASM v1/v2 decode and
v2 direct-restore boundary; those surfaces reject v3 until their owning gates.

## Canonical bytes

State epoch 3 is a canonical text-keyed map. It retains v2 `document_id`,
`scope_id`, `actor_max`, `heads`, `texts`, `comments` and `quarantined` grammars.
It carries `canonical_state_epoch: 3` and replaces the four specialized component
arrays with `component_registry`, `components`, `root_owned_resources` and
`text_block_placement`. No identity, ownership or source reference is duplicated
in the profile payload. CDDL and literal vectors pin these new grammars.

The registry is `[registry_epoch, definitions]`. Definitions are the full
manifest-format-1 semantic values, converted to CanonicalValue and sorted by
ASCII type ID then schema version. Source file paths and SHA-256 integrity pins
are not registry state. A registry is fixed for the lifetime of a mutable runtime;
new registry operations require a future ChangeBody contract. New runtimes start
with the official catalog; a restored registry must include its exact immutable
built-in definitions and may additionally pin supported-profile definitions.
Epoch 1 is exactly the frozen `schemas/component-registry-epoch-1.json` artifact.
That artifact remains the retained minimum even when the current catalog advances. Additional definitions require an epoch
greater than 1, preserve all earlier definitions byte-for-byte and cannot reuse
a previously pinned epoch with different content or hash.

Each envelope is:

```text
[1, component_id, type_id, schema_version, state_scope_id, created_by,
 durable_state, owned_resources, references, extensions]
```

Components sort by ComponentId. `created_by` uses the existing OperationId array.
The last four values are canonical text-keyed maps. Owned resource values are
`[0, TextId]`; reference values are `[target_scope, target_component]`.
`root_owned_resources` is a sorted unique array of `[0, TextId]` values.
All resources are covered exactly once across that set and component bindings.

Implemented profile payloads are closed:

- Text block: paragraph has `{}`; heading has `{"level": 1..6}`. `text` is an
  owned resource binding. Placement is separate.
- Dataset: `fields` uses v2 field schema entries and `registers` uses v2 causal
  row/register/candidate entries, preserving every candidate. Creator and ID
  appear only in the envelope.
- Table view: `{}` with a declared `source` component reference.
- Chart view: `label_field` and `value_field` strings with a declared `source`
  component reference. No derived table rows or chart points are persisted.

The temporary pre-K2 placement relation is a ComponentId-sorted array of
`[component_id, before, after]`, with the exact existing BlockRef grammar. It
covers every text-block-profile component exactly once and no other component.
Origins must be Start/End or another component in that same set, never self.
The existing D0 ordering oracle must resolve the complete set without cycles
or inverted intervals. K1 preserves
its old ordering semantics; it does not introduce generic slots or moves.

Snapshot v3 retains v2's four-field wrapper shape and actor-clock/dependency
entries, but both embedded versions are 3 and its nested canonical state is v3.
The state domain is `collab-runtime/state/v3` and blob domain is
`collab-runtime/snapshot-blob/v3`, each followed by the existing zero separator.
Registry negotiation uses the supporting `component-registry-hash-profile@1`:
`collab-runtime/component-registry/v1`, zero separator, then the canonical
`[registry_epoch, definitions]` bytes, using the full 32-byte SHA-256 digest. All other existing domains and artifact
versions remain unchanged. V1/v2 decoders and
literal goldens remain byte-exact; no v3 writer masquerades as an older version.

## Admission, materialization and preservation

The persisted registry, envelopes, root bindings and placement are authoritative.
Existing typed maps are operational materialization of the four implemented
profiles. Decoding selects the adapter by the exact registered state profile,
never by an unknown type ID. Unknown renderers do not affect semantic validation.
Exact definition/type/version and extensions survive restore, mutation of known
profile state, snapshot, compaction and replay of an accepted tail.

A new registered type may reuse an implemented profile only with its supported
field, ownership, reference, anchor and command contract. No manifest supplies
executable code or new kernel behavior. Unsupported profiles or unregistered
versions cannot create mutable runtimes. `SnapshotInspection` validates canonical CBOR, wrapper/nested version agreement
and resource limits and retains the original blob byte-for-byte. It exposes a
separate mutable-admission result; unsupported definition/profile inspection
never constructs a runtime or a partially validated component. Semantic snapshot
decode remains strict and returns its typed admission error.

Admission validates format/resource bounds, immutable built-ins, registry keys,
profile payloads, envelope identity/provenance, exact ownership partition,
version-constrained references and placement, then existing D0 actor-clock,
operation identity, text, comment and dataset causal invariants. The re-encoded
state must equal the input bytes exactly. Root bindings are not inferred during
v3 admission. All limits share the existing bounded snapshot budget.

Explicit v2 import first requires ValidatedSnapshot/D0 admission. It derives
built-in envelopes from specialized maps, carries creators and all dataset
candidates unchanged, maps each unowned legacy TextId to a root binding, preserves
text-block placement, and installs the official pinned registry. It fabricates
no ComponentId, OperationId, ChangeId or history. V1 still requires full replay
before this import. Inputs exceeding kernel limits fail with the source intact.

Existing accepted operations update the same profile state and its kernel
ownership semantics atomically. Any failure before commit preserves runtime,
projection revision, authoring counter/outbox and prepared-session binding.
Registry/extension state is copied with runtime candidates and retained by
compacted rebuild bases. Legacy operations cannot rewrite those pinned values.

Capability queries return the exact declarations, implemented command support,
`can_validate`, `can_preserve`, `can_mutate`, renderer availability and typed
unavailability reasons. They grant no authorization. Creation support for a new
type is not inferred from its profile; v1 creation commands create their existing
built-in types only. Migration queries remain explicitly unavailable.

## Verification and release boundaries

Required focused evidence includes literal empty/populated/custom-renderer v3
bytes and hashes; v1/v2 decode/re-encode preservation; v2 import equivalence with
v3 replay; malformed registry/envelope/ownership/reference/placement rejection;
custom registered type/extensions surviving an accepted tail and compaction;
opaque unsupported-definition inspection with strict mutable rejection;
truthful command/capability discovery; same-profile transport convergence and
cross-profile rejection; A0 recovery/reservation/session-binding regressions.

No benchmark, heavy matrix, ABI expansion, push or publication is part of this
local implementation. Runtime support and local correctness do not close W2.6,
S0 or the independent cross-platform and release validation gates.


### Retained reader and room profiles

> Superseded in part by ADR-0021: one reader admits only snapshot format 4 and no
> legacy reader, room profile or v2 import remains; registry adoption still holds.

The core's general snapshot reader accepts v1/v2/v3. The retained legacy reader
accepts only v1/v2, preserving historical unknown-version diagnostics; current
preview FFI/WASM restore uses it. Neither reader rewrites source artifacts.
Kernel relay recovery adopts an existing v3 snapshot's exact pinned registry;
only an explicitly expected-registry recovery call requires a supplied identity.
New scopes and explicit v2 imports use the current official registry. A new
catalog epoch cannot make an older valid v3 document unloadable.
