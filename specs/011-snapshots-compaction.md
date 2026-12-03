# SPEC-011: Snapshots and Compaction

Status: Accepted
Depends on: SPEC-002, SPEC-004

## Snapshot purpose

Snapshots accelerate loading. They do not replace the causal identity of included history.

A snapshot MUST include:

- document and scope identity;
- snapshot format and schema versions;
- accepted `Version.actor_max` and `Version.heads` from SPEC-002;
- actor-clock identity for every included accepted actor sequence;
- materialized primitive state;
- unresolved conflicts and quarantines relevant to future behavior;
- anchor-relevant tombstones or redirect metadata;
- canonical checksum.

## Loading

A replica loads:

```text
latest compatible snapshot + changes not covered by snapshot actor_max
```

It MUST verify checksum, canonical encoding, schema compatibility and version consistency before acceptance.

A tail change whose dependency is represented by a snapshot head or included actor prefix is eligible for readiness checks without replaying compacted ancestors.

Actor-prefix inclusion MUST be proven by recorded actor-clock identity, not by
`actor_max` alone. For every `(actor_id, sequence)` included in the snapshot
prefix, the snapshot stores the corresponding `ChangeId`. The actor-clock
identity set MUST be contiguous for every actor from sequence `1` through
`Version.actor_max[actor_id]`, and every snapshot head MUST appear in that set.
A receiver MUST reject a tail or duplicate actor-clock change whose identity
conflicts with the compacted identity carried by the snapshot.

## Compaction levels

1. Physical run coalescing and index rebuilding without logical change.
2. Snapshot creation without history deletion.
3. Change packing or actor-segment packing without semantic deletion.
4. History pruning after causal stability and retention policy.
5. Blob, redirect and orphan cleanup after retention expiry.

## Safety

History or tombstone metadata MUST NOT be pruned while it is still required to:

- resolve a supported anchor;
- distinguish an actor clock or fork;
- validate a future offline change within retention policy;
- perform configured undo or audit;
- prove snapshot version inclusion;
- reconstruct the relative order of RText origins.

## Causal stability

The initial hosted relay MAY use server-known replica leases and a retention window to approximate stability. Pruning policy MUST be explicit and MUST support a `never_prune_automatically` development mode.

A client returning after the advertised offline-retention window MAY be required to discard unsent local state or perform a recovery import. The production promise remains an open question.

## Anchor redirects

RText compaction MAY replace old tombstone detail with redirects. A redirect MUST preserve the before/after resolution of every anchor covered by the active retention promise.

Redirect chains SHOULD be flattened during snapshot creation and MUST be bounded during resolution.

## Crash recovery

Snapshot publication and version metadata MUST use compare-and-swap.

A crash during generation MUST leave the previous snapshot usable. A new snapshot becomes visible only after its complete payload, checksum and version metadata are durable.

## Snapshot blob and canonical state

Snapshot-blob format 4 and canonical-state epoch 4 are the single versions of
their artifacts (ADR-0021). The CDDL rules `snapshot`, `canonical-state` and
`component-envelope-v1` in `schemas/wire-protocol.cddl` define their bytes;
SPEC-003 and the implemented state-profile adapters define admission
invariants.

The snapshot blob is a wrapper distinct from the canonical state it carries.
The wrapper contains `snapshot_format_version = 4`,
`canonical_state_epoch = 4`, the canonical-state byte string, and actor-grouped
`actor_clock` streams `[actor_id, spans, dep_overrides]` sorted strictly
ascending and unique by `actor_id` (ADR-0025). For each actor stream, `spans` is
a non-empty list of non-overlapping, non-adjacent `[start_seq, change_ids]`
pairs in strictly ascending sequence order (`prev_end + 1 < start_seq`;
overlapping spans or duplicate `(actor_id, seq)` / `ChangeId` are `Structural`,
while adjacent spans or duplicate stream actors are `InvalidSnapshot` with
`canonical_cache`), where `change_ids` is a non-empty byte string of length
`32 * count` concatenating the 32-byte `ChangeId`s for `start_seq ..= start_seq + count - 1`
(so every valid contiguous `1..=max_seq` snapshot encodes `spans` as `[[1, change_ids]]`);
each sequence in a span defaults to empty direct dependencies at `seq == start_seq`
and `{ change_id(actor_id, seq - 1) }` at `seq > start_seq`; and `dep_overrides`
lists strictly ascending overrides `[seq, include_prev, extra_deps]` within the
stream's spans only where direct dependencies differ from that default
(`include_prev == false` required at `seq == start_seq`, `extra_deps` unique and
strictly ascending, `prev_in_span` forbidden in `extra_deps` as `Structural`
when `include_prev == true` and as `canonical_cache` when `include_prev == false`,
and no redundant default override permitted).
Reconstructed direct dependency sets have size `<= 256`, may be reused by
multiple descendants, are causally closed, and form an acyclic graph whose
recomputed heads exactly equal the nested state frontier. Snapshot CBOR value
budgets are measured directly over the canonical encoded bytes via
`cbor_value_count` with input, payload, and container ceilings lifted so staged
snapshots exceeding `64 MiB` or `1,048,576` values classify cleanly as snapshot
budget refusals.

`KernelStateHash` uses domain `collab-runtime/state/v4` over only the nested
canonical state. `SnapshotBlobHash` uses domain
`collab-runtime/snapshot-blob/v4` over the complete wrapper. Provider metadata,
the wrapper, and the nested epoch MUST agree before persistence or return.

A reader rejects every other snapshot format with `UnsupportedArtifactVersion`
before it decodes the nested state, whatever that state's size. A wrapper epoch
that differs from the format version or from the nested state's epoch is
rejected. There is no compatibility reader, replay-required restore or import
for any earlier snapshot format or canonical-state epoch, and no snapshot is
rewritten in place.

## Block Kernel state

The nested canonical state carries document and scope identity, causal
coverage, texts, comments and quarantined changes together with the exact
pinned `component_registry`, the component envelopes, explicit
`root_owned_resources` and `component_placement = [log, states, diagnostics]`.
Each `root_owned_resources` entry is `[0, text_id, created_by]`, sorted by
`text_id`: it records the `OperationId` of the operation 36 that created the root
text (ADR-0022 decision 2.3). Admission checks that `text_id` is the derivation of
`created_by` and that root and owned texts form an exact disjoint partition
(`OwnershipConflict`), that `created_by` is covered by the `actor_clock`
(`InvalidSnapshot` with `operation_identity`), and that every run and mark of a
text happens after its creator (`InvalidSnapshot` with `text_ownership`, rule O1a).
Each entry of `texts` is a self-contained columnar map
`{ text_id, actors, runs: [count, meta, utf8], deletions: [count, intervals], marks, inlines }`
sorted by `text_id` (ADR-0025): `actors` is the strictly ascending, duplicate-free
list of `ActorId`s referenced by `runs` or `deletions` (every listed actor MUST be
used at least once), `meta` and `intervals` pack `count` run records and maximally
coalesced deletion intervals using canonical shortest-form 7-bit `uvarint`s with
zero trailing bytes, and `utf8` concatenates the UTF-8 payloads of all `count` runs.
Each entry of `comments` is
`[comment-id, anchor, status, messages, quoted-context, created-by]` (ADR-0024
decision 5): `status` is the antichain of the status register as
`[operation-id, status]` pairs, and `messages` is a list of
`[operation-id, [author, body]]` pairs, both ascending by `OperationId`. SPEC-010
states the admission rules of a thread. The `component_registry` names the official registry
by its SHA-256 and carries only the definitions that operation 131 appended (ADR-0022 rule R-i,
amendment RR1), so its size does not depend on the size of the official catalog.

In `component_placement = [log, states, diagnostics]`, `log` is packed as
`[actors, slots, count, entries]` and `diagnostics` as `[actors, count, entries]`
using strictly ascending, fully referenced local `actors` and `slots` tables and
canonical `uvarint` fields inside `entries`, while `states` remains
`[* [component-id, lifecycle]]` (ADR-0025). Admission validates that every
`OperationId` in `log` is covered by the snapshot's `actor_clock`, replays `log`
through the deterministic Kleppmann-style `(causal, OperationId)` reducer against
the pinned `component_registry` and component envelopes, and verifies that the
recomputed lifecycle `states` and conflict `diagnostics` match the decoded records
exactly.

The registry seed is the official definition set O of `schemas/component-registry-official.json`,
pinned by its SHA-256 in `schemas/contract-versions.json` (ADR-0022 rule R-a). Canonical state carries the registry as `component-registry-state = [official, entries,
diagnostics]` (ADR-0022 rule R-i as amended by RR1). `official` is the SHA-256 of the official
file. `entries` holds only the definitions that admitted operations 131 appended, sorted by
definition hash, each `[definition_hash, definition, introduced-by]`. The state only grows, and
each entry's provenance is recorded by operation 131 (rules R-d and R-p). An admitted registry is
O plus the entries. A snapshot whose `official` value is not the SHA-256 of the reader's official
file is refused as `ComponentRegistryMismatch`. An entry without provenance, and an entry whose
hash is a hash of O, are refused as `InvalidComponentDefinition`. No registry epoch exists. Each envelope
pins `[type_id, schema_version, definition_hash]` (rule R-c), and a pin without a matching entry
is refused as `UnsupportedComponentVersion`.
Renderer absence has no effect on supported-profile preservation, hashing,
compaction or accepted-tail replay. Unsupported schemas/profiles are never
returned as mutable state.

`SnapshotInspection` separately checks bounded canonical bytes and version
agreement, retains those exact bytes with fallible allocation, and exposes a
typed admission failure. Its host byte limit can only tighten the 64 MiB ceiling.
Inspection does not establish semantic validity and cannot be passed directly
to runtime restoration. Literal state, blob and registry hashes in
`block-kernel-v4-goldens.json` and the negative vectors in
`snapshot-rejections.json` pin admission.

## Clean-genesis successor seeding (`ADR-0026`)

When an archived scope reaches a hard snapshot or frontier ceiling (`ADR-0022` decision `8.5`), cross-document compaction seals the archived scope without appending to its history and seeds a fresh `(successor_document_id, successor_scope_id)` scope from the archived snapshot via deterministic `seed_actor_id` (`SHA-256("collab-runtime/successor-seed-actor/v1" || 0x00 || ...)[..16]`, clamped non-zero). Seeding emits bounded `change-body` v2 `ChangeRecord`s (`<= 512` operations and `<= 512 KiB` per change, with sequence `1` carrying `arcanine.successor-seed.v1` lineage metadata) that reclaim unreferenced tombstoned and cascade-detached components, unused appended `131` definitions, deleted RText runs and intervals, superseded register/mark candidates, and compacted placement logs while preserving all `Attached` components, transitively `StrongLocal`-referenced `Detached`/`Tombstoned` targets in topological order, live-referenced `131` definitions, `profile_state` and `profile_map` fields (remapping `core.table-row.cell_attributes` column hex keys), `key_slot`-first top-down placements (remapping `cell:<col_hex>` slot-family names), `<= 256 KiB` RText chunks distinguishing inline atoms from literal `U+FFFC`, `Fixed`/`Expanding`/`Explicit` mark edge associations, and `open`/`resolved` multi-message comments. Every resulting successor snapshot passes full `Snapshot::decode_canonical` admission under standard hard budgets.
