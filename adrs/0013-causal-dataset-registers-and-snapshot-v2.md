# ADR-0013: Adopt Causal Dataset Registers and Snapshot v2

Status: Accepted

Superseded in part by: ADR-0021 (the snapshot-v1 replay with
`SnapshotReplayRequired` and `SnapshotHistoryIncomplete`; change-body 1,
canonical-state epoch 2, snapshot format 2 and protocol v2 are removed; the
causal dataset registers continue in canonical-state epoch 4); ADR-0022 decisions 1, 3, 4, and 5
and ADR-0023 decision 1 (typed dataset operations `112` and `113` and profile `core.dataset.v2`
are removed; causal antichain registers generalize to all `profile_state` and `profile_map`
fields through operations `129` and `130`, with datasets running on `core.dataset.v3`).

Date: 2026-07-13

Decision maker: Repository owner

Consulted: Dataset/runtime, artifact-versioning, and conformance/performance read-only audits

## Context

`DatasetSetCell` currently overwrites a projected cell value in promoted delivery
order. Two replicas that accept the same concurrent cell writes can therefore
produce different dataset rows, table/chart projections, canonical bytes, and
`KernelStateHash` values. The independent batch oracle does not currently
materialize datasets or views, so the existing green permutation suite cannot
detect this divergence.

A scalar register that remembers only one `(OperationId, value)` winner does
not repair the problem. `CausalThenOperationId` is not a transitive total
comparator. For writes `A`, `B`, and `C`, where `A` happens before `B`, `C` is
concurrent with both, and the operation identities sort `B < C < A`, folding
one current winner can produce either `B` or `C` depending on delivery order.
The logical register must preserve every causally maximal concurrent write,
then derive one visible value from that set.

D0 made snapshot admission structurally trustworthy, but snapshot v1 stores
only projected dataset values and actor-clock identities. It does not retain
the writing operations, overwritten concurrent values, or exact dependencies
between compacted changes. Those omissions make two operations unsafe:

- a populated v1 dataset snapshot cannot be upgraded without fabricating lost
  causal identity; and
- a restored graph cannot distinguish an offline tail concurrent with a
  compacted cell candidate from a tail descending that candidate.

ADR-0012 already requires D1 to introduce canonical-state epoch 2, snapshot
format 2, and new state/snapshot hash domains together. It also requires v1
bytes and goldens to remain immutable and forbids fabricated migration data.

## Decision drivers

- Prove `same accepted change set => same canonical logical state` for dataset
  cells, table projections, and chart projections.
- Preserve all change-body-v1 bytes and `ChangeId` values.
- Make snapshot-v2 plus an offline tail equivalent to full replay.
- Keep canonical logical state independently versioned from the restorable
  snapshot container.
- Preserve literal snapshot-v1 decoding, re-encoding, hashes, and goldens.
- Fail closed when old durable state lacks identity required by epoch 2.
- Bound hostile encoded input under existing operation, dependency, frontier,
  and snapshot ceilings without introducing a delivery-order-dependent logical
  register cap.
- Prevent epoch-1 and epoch-2 mutable peers from silently collaborating under
  incompatible dataset reducers.
- Keep D1 attributable under the existing H1/H2/H3/H8 performance gates.

## Considered options

1. Continue promoted-delivery-order overwrite.
2. Resolve every cell by the greatest `OperationId`, ignoring causality.
3. Retain one winner and compare it pairwise with each incoming write.
4. Retain a per-cell causal-maxima antichain and persist a causal vector beside
   every register candidate.
5. Retain a per-cell causal-maxima antichain and persist the exact compacted
   dependency DAG once in snapshot v2.

## Decision

Choose option 5: retain a per-cell causal-maxima antichain and persist the exact
compacted dependency DAG once in snapshot v2.

### Dataset cell register

The invariant-bearing logical type is:

```text
DatasetCellRegister {
  candidates: sorted map<OperationId, DatasetCellValue>
}
```

The map contains every causally maximal write to one `(row_id, field_id)` and
is never empty when the cell exists. D1 does not cap or truncate the logical
candidate set: a merge barrier may collapse the graph frontier while an exact
cell antichain continues to grow, so a state-dependent per-cell rejection would
make accepted state depend on delivery order. S0 owns whole-document live-state
quotas. The 64 MiB encoded snapshot admission ceiling remains mandatory.

Applying incoming write `W` uses the exact causal relation:

1. If the same `OperationId` exists with the same value, return an idempotent
   no-op.
2. If the same `OperationId` exists with a different value, reject the state as
   structurally invalid.
3. If `W` happens before any existing candidate, discard `W`.
4. Otherwise remove every candidate that happens before `W`.
5. Insert `W`.

The visible cell value is the value attached to the greatest surviving
`OperationId`. Table and chart views derive only this visible projection. The
complete candidate antichain remains canonical durable state because losing
visible candidates can affect future causal writes.

Operations in one change use their `operation_index`: an earlier write in the
same change happens before a later write. Wall-clock metadata, delivery order,
storage order, and replay order are never conflict evidence.

### Change-body v1 remains unchanged

`DatasetSetCell` opcode 113 continues to mean “write this typed value to this
dataset row and field.” Its tag, payload fields, field meanings, canonical
bytes, operation identity, and command intent do not change. D1 freezes the
previously draft replicated-register merge policy and changes canonical state
membership; it does not reinterpret the durable operation payload.

Therefore change-body v1 remains readable and writable, while applying its
dataset writes produces canonical-state epoch 2. Any future change to opcode
113 payload or command intent still requires a change-body bump under
ADR-0012.

### Canonical-state epoch 2

New runtimes write canonical-state epoch 2 under:

```text
KernelStateHash = SHA-256(
  UTF8("collab-runtime/state/v2") || 0x00 || canonical_state_v2_bytes
)
```

`canonical_state_v2_bytes` is a deterministic CBOR map containing:

- `canonical_state_epoch: 2`;
- document and scope identity;
- `Version.actor_max` and `Version.heads`;
- text, comment, text-block, dataset-register, table-view, and chart-view
  logical state;
- quarantined change identities relevant to future behavior.

It excludes the full actor-clock identity/dependency coverage, caches, indexes,
patches, provider metadata, and storage cursors. Dataset cells encode candidate
pairs sorted by `OperationId`; projected values are not redundantly encoded.

View and frontier hash profiles remain v1 because their preimage grammars and
meanings do not change.

### Snapshot format v2

New runtimes write snapshot format 2 under:

```text
SnapshotBlobHash = SHA-256(
  UTF8("collab-runtime/snapshot-blob/v2") || 0x00 || snapshot_v2_bytes
)
```

The deterministic snapshot-v2 map contains:

```text
snapshot-v2 = {
  snapshot_format_version: 2,
  canonical_state_epoch: 2,
  canonical_state: bstr .cbor canonical-state-v2,
  actor_clock: [* actor-clock-v2-entry]
}

actor-clock-v2-entry = [
  actor-id,
  actor-sequence,
  change-id,
  dependencies: [* change-id]
]
```

The nested state byte string must decode under the canonical-state-v2 profile,
re-encode byte-identically, and carry the same epoch declared by the wrapper.
Actor-clock entries sort by `(ActorId, ActorSequence)`; each dependency list is
internally unique and sorted by `ChangeId`. One dependency may legitimately be
referenced by multiple descendant changes.

Snapshot validation must prove:

- actor streams are contiguous from sequence 1 through `actor_max`;
- every actor-clock key and `ChangeId` is globally unique, every dependency
  list is internally unique, and every referenced dependency is covered;
- every sequence after 1 directly depends on the preceding same-actor change;
- the dependency graph is acyclic and causally closed;
- recomputing graph heads exactly matches `Version.heads`;
- quarantined identities are disjoint from accepted coverage;
- every identity-creating `OperationId` in text runs and marks, component
  `created_by` fields, and dataset candidates is globally unique and covered by
  the accepted actor clock; anchors may reference those identities repeatedly
  but do not create new operation identities;
- candidates in one cell are pairwise causally concurrent;
- candidate values match the declared field type; and
- all structural and 64 MiB snapshot limits pass before runtime admission.

`ChangeGraph` retains direct dependencies for compacted actor-clock entries and
uses them during exact `happens_before` traversal. The current shortcut that
treats arbitrary compacted identities as causally related is removed. A v2
snapshot generated after a prior v2 restore re-emits both old compacted edges
and accepted tail edges, preserving the same causal proof across generations.

### Snapshot-v1 compatibility and replay

> Superseded by ADR-0021: snapshot v1 and this replay were removed without a
> compatibility reader.

Snapshot-v1 decoding, canonical re-encoding, `state/v1` hashing,
`snapshot-blob/v1` hashing, and every immutable v1 golden remain supported for
conformance and inspection.

Snapshot v1 is not admitted into a mutable epoch-2 runtime. It lacks exact
compacted dependencies for future offline-tail comparison, and populated
dataset cells additionally lack writer/candidate identity. Runtime restore
returns a typed `SnapshotReplayRequired` incompatibility without mutation.

Migration is full replay of the complete causally closed, canonical
change-body-v1 history whose actor-clock identities match the v1 snapshot.
Replay preserves every existing `ChangeId`, materializes epoch 2, and emits a
new snapshot-v2 blob. No synthetic change, actor, operation, dependency, or
candidate may be created. Providers may continue storing v1 blobs, but an
epoch-2 runtime requires retained history to replace them.

The replay operation is executable, two-stage, and fail-closed:

1. Decode and validate the v1 snapshot without admitting it into mutable state.
2. Decode every supplied canonical change-body-v1 byte string, recompute its
   `ChangeId`, and require the exact document and scope.
3. Require the replay set to match the snapshot actor-clock identities,
   `actor_max`, heads, actor sequence rules, and complete causal closure. Missing
   history returns typed `SnapshotHistoryIncomplete`.
4. Reconstruct only the delivery-order-invariant v1 state from those bodies and
   compare text, comments, blocks, dataset identities and schemas, view
   definitions, document/scope identity, and component membership with the
   validated v1 snapshot. For every historical dataset cell, derive the set of
   causally maximal compatible writes from the supplied DAG and require the v1
   projected value to equal at least one member; require the snapshot cell-key
   set to equal the history-derived written cell-key set. This predicate accepts
   every possible valid topological-delivery winner without claiming the lost
   order can be reconstructed. Any mismatch returns a typed incompatibility and
   emits no v2 artifact.
5. Independently replay the same identity-exact bodies under epoch-2 semantics.
   Its corrected dataset projection may legitimately differ from the historical
   v1 delivery-order winner.
6. Only then emit the epoch-2 result as canonical-state-v2 bytes and a
   snapshot-v2 blob.

### Protocol v2 compatibility handshake

> Superseded by ADR-0021: protocol v2 was removed; SPEC-007 defines the single
> protocol, frame version 4.

Change-body v1 cannot advertise the canonical-state epoch that interprets it,
and protocol v1 has no artifact negotiation. An epoch-2 mutable relay therefore
requires sync protocol v2 and rejects protocol-v1 mutable collaboration before
any change exchange. Protocol-v1 bytes, decoder behavior, and goldens remain
supported for conformance and inspection; there is no mutable downgrade path.

Protocol v2 preserves the closed-world envelope, message tags, and all
post-Hello payloads except `Nack`. It sets `protocol_version` to 2 and replaces
the Hello and Nack payloads with:

```text
client-hello-v2 = [
  max-frame-bytes,
  presence,
  supported-change-body-versions: [+ uint16],
  supported-canonical-state-epochs: [+ uint16],
  supported-snapshot-format-versions: [+ uint16]
]

server-hello-v2 = [
  max-frame-bytes,
  presence,
  selected-change-body-version: uint16,
  selected-canonical-state-epoch: uint16,
  selected-snapshot-format-version: uint16,
  kernel-state-hash: bytes .size 32
]

nack-v2 = [
  code: text,
  diagnostic: text,
  artifact: artifact-kind / null,
  offered-versions: [* uint16],
  supported-versions: [* uint16]
]

artifact-kind = 1 / 2 / 3
; 1 = change-body, 2 = canonical-state, 3 = snapshot-blob
```

Lists are canonical sorted sets without duplicates. The D1 server accepts only
the exact tuple `(change-body 1, canonical-state 2, snapshot-format 2)`. If no
exact intersection exists, it sends the structured unsupported-artifact
failure allowed by the v2 contract and closes before accepting changes. The
ServerHello hash is computed with the selected canonical-state epoch. Protocol
v2 must never label a state/v1 hash as epoch 2 or negotiate axes independently
into a tuple the runtime cannot execute.

For `UnsupportedArtifactVersion`, `artifact` is one closed-world artifact kind
and both version lists are non-empty canonical sorted sets: `offered-versions`
is the rejected peer set and `supported-versions` is the receiver's executable
set. For every other Nack code, `artifact` is null and both lists are empty.
Unknown artifact kinds, unsorted or duplicate sets, empty version sets for the
unsupported-version code, and non-null/version-list combinations for other
codes are structurally invalid. Literal negative vectors cover every case.

The client performs the symmetric gate before sending `ChangeBatch`: it rejects
and closes on a selected value it did not advertise, any tuple other than exact
`(1, 2, 2)`, or a ServerHello hash whose declared epoch it cannot execute. A
malicious or stale server therefore cannot force downgrade or mixed-epoch
exchange. Negative vectors cover both client and server rejection paths.

### Snapshot and provider API separation

The Rust snapshot surface distinguishes the two artifacts explicitly:

- `canonical_state_bytes()` returns only the canonical-state-v2 inner bytes;
- `snapshot_blob_bytes()` returns the restorable snapshot-v2 wrapper;
- `state_hash()` uses `collab-runtime/state/v2`;
- `snapshot_blob_hash()` uses `collab-runtime/snapshot-blob/v2`; and
- format/epoch getters and decoded version variants prevent callers from
  confusing legacy inspection with mutable restoration.

Existing FFI, WASM, and TypeScript operations named snapshot continue to carry
the restorable snapshot blob, never the inner canonical state, and expose the
snapshot format plus canonical-state epoch in the boundary result. Restore
consumes a blob and consistently returns replay-required for v1. Provider
records distinguish `snapshot_format_version`, `canonical_state_epoch`,
`snapshot_bytes`, and `snapshot_blob_hash`; checksum dispatch follows the
declared format rather than always using the v1 domain. Provider compare-and-set
and read paths decode enough of the blob to require external record format ==
wrapper format and external record epoch == wrapper epoch == nested canonical
state epoch before persistence or return. Either metadata mismatch is a typed,
atomic rejection and has a negative integration vector.

### Patch behavior

Applying a write that changes the register antichain but leaves the visible
value unchanged changes canonical state and its hash. It does not emit dataset,
table, or chart projection patches because the observable projection did not
change. A visible winner change emits the same projection-local patches as the
existing runtime. Patch diffing therefore compares the visible `Dataset::rows`
projection, not complete register equality.

### Resource and performance contract

- Maximum direct dependencies per compacted entry: 256.
- Snapshot-v2 decode uses the existing 64 MiB snapshot ceiling and bounded
  canonical-CBOR profile.
- Candidate reduction must not scan unrelated cells.
- Exact causal traversal may use indexes/caches that do not enter canonical
  state.
- Whole-document live-state quotas, including candidate growth, remain S0
  scope and must preserve convergence when introduced.
- D1 ships only if H1, H2, H3, H8 and focused register/snapshot rows pass the
  existing gates: throughput at least 95 percent of same-host baseline,
  p50/p95 no more than 105 percent, p99 no more than 110 percent, and SPEC-005
  108k-scalar p50 below 2 ms and p99 below 8 ms.
- Intentional v2 bytes and hashes compare against reviewed v2 goldens and
  repeat identically across candidate runs. All v1 bytes and hashes compare
  literally against their existing goldens.

The attributable comparison uses the D1 parent
`01931f49eabe8339150c7b084e44d20766481ed9` as the same-host baseline; B0 at
`5986ee8` remains historical context. Build locked release binaries in isolated
target directories, discard one warm-up per binary, and retain the ABBA order
`A1 B1 B2 A2 A3 B3 B4 A4 A5 B5` with five seconds between processes and twenty
seconds between scenarios. No agent or unrelated build runs during measurement.
The required commands are:

```text
arcanine-contract-bench --rounds 1000 --seed 42 --snapshot-samples 16
arcanine-contract-bench --rounds 300 --seed 42 --snapshot-samples 16 --hash-inclusive
arcanine-stress snapshot --changes 1000 --seed 42 --snapshot-samples 16
arcanine-stress text --changes 3000 --seed 42 --snapshot-samples 16 --hash-inclusive
```

The gated latency families are commit/apply/rollback/replay/snapshot for H1 and
H2, snapshot for H3, and commit/apply for H8; H8 additionally retains the
absolute p50/p99 text limits. Every family present in both A and B is reported,
even when it is not a shipment gate.

The additive focused harness is a new `arcanine-d1-bench` binary whose source is
copied byte-identically into a clean export of both revisions and recorded by
SHA-256. Snapshot v1 did not expose a separately named blob-byte accessor because
its state and blob bytes were identical. The isolated baseline export therefore
receives one recorded benchmark-only compatibility method that returns its
unchanged canonical bytes; the candidate uses the real v2 blob accessor. This
shim changes neither measured semantics nor the baseline commit. Build the
otherwise byte-identical harness locked in each isolated target and run:

```text
arcanine-d1-bench --seed 42 --warmup 10 --samples 100 \
  --candidate-widths 2,8,32 --unique-cell-counts 1000,10000 \
  --snapshot-cell-counts 1000,10000
```

Run one discarded process warm-up followed by the same five-run ABBA order and
median aggregation as H1/H2/H3/H8. Rows cover concurrent writes at widths 2,
8, and 32; causal pruning; 1,000 and 10,000 unique cells; and version-appropriate
snapshot encode/decode/validate at 1,000 and 10,000 cells. Candidate snapshot
rows exercise format 2 and baseline rows exercise format 1. A test-only reducer probe must
equal the addressed cell's candidate count and visit zero unrelated cells.
Normalized per-cell time at 10,000 unique cells must be no more than 120 percent
of the 1,000-cell row, and each 10,000-cell snapshot phase must take no more than
12 times its 1,000-cell phase. Focused A/B throughput and latency use the same
95/105/110 percent gates as the historical scenarios.

## Non-goals

- Change-body v2 or new dataset operation payloads.
- Dataset deletion, cell deletion, formulas, floats, aggregations, or schema
  mutation.
- Actor lifecycle/outbox work owned by A0.
- Projection revision/hash policy owned by R0.
- Block Kernel schema/lifecycle work owned by K0-K2.
- Provider scale/compaction work owned by S0/W2.
- Stable FFI, WASM, TypeScript, React, SwiftUI, or WinUI connector expansion.
- Mutable sync-protocol-v1 support in the epoch-2 runtime.

## Consequences

- Dataset replicas converge for every valid delivery permutation.
- Canonical state retains conflicts that can affect later writes instead of
  retaining only the current projection.
- Snapshot-v2 plus a concurrent offline tail can match full replay exactly.
- Snapshot bytes grow because exact compacted dependencies are retained.
- Hash and snapshot APIs become explicitly version-dispatched instead of using
  one byte buffer for two identities.
- Existing v1 snapshots remain inspectable but require retained history before
  editing under epoch 2.
- Providers and bindings must expose or dispatch the snapshot version they
  carry; package SemVer does not substitute for artifact versions.
- Epoch-2 collaboration fails closed against protocol-v1 peers before change
  exchange instead of risking silent semantic divergence.
- The independent oracle becomes larger because it must model datasets and
  views without calling the production reducer.

## Rejected options

### Promoted-delivery-order overwrite

It is simple and fast, but directly violates convergence.

### Greatest OperationId only

It is deterministic and needs one candidate, but discards the required causal
last-writer behavior and allows a concurrent high identity to permanently mask
a causally later low identity.

### Pairwise winner-only CausalThenOperationId

It looks causal but is delivery-order dependent because the comparator is not
transitive over mixed causal/concurrent triples.

### Per-candidate causal vectors

It can make register candidates self-contained, but repeats causal metadata in
every touched cell and still needs an exact way to derive the causal vector of
an offline tail whose dependencies are compacted. Persisting the compacted DAG
once is more general and avoids cell-proportional duplication.

## Implementation plan

1. Update `specs/002-replication-model.md`,
   `specs/003-document-component-model.md`,
   `specs/004-replicated-primitives.md`, `specs/011-snapshots-compaction.md`, and
   `specs/014-conformance-testing.md` with the accepted register, v1 replay,
   v2 split, and permutation contracts. Update `specs/007-sync-protocol.md`
   with the protocol-v2 negotiation and protocol-v1 fail-closed rule.
2. Extend `schemas/contract-versions.json` with canonical-state epoch 2,
   snapshot format 2, their write/read sets, domains, and v1 read-only
   lifecycle and protocol v2. Extend `schemas/wire-protocol.cddl` with named
   `canonical-state-v2`, `snapshot-v2`, and protocol-v2 Hello rules without
   editing any v1 rule or literal golden.
3. Add private `DatasetCellRegister` state, validated construction, canonical
   candidate ordering, visible projection, cache invalidation, and typed limits
   in `runtime/crates/collab-types/src/lib.rs`.
4. Retain exact compacted dependency edges and remove coarse compacted causal
   inference in `runtime/crates/collab-history/src/lib.rs`.
5. Pass exact causal context into dataset application and preserve register
   candidates across transaction overlays, rollback, rebuild, patch diffing,
   and snapshot restoration in `runtime/crates/collab-runtime/src/lib.rs`.
6. Split canonical-state and snapshot-blob codecs, hashes, validators, decoded
   version types, and v1 replay-required behavior in
   `runtime/crates/collab-snapshot/src/lib.rs`.
7. Update `runtime/crates/collab-provider/src/lib.rs`, `api/provider.idl`, and
   `api/core.idl`, including distinct state/blob artifact fields and typed
   `SnapshotReplayRequired` and `SnapshotHistoryIncomplete` failures;
   debugger/benchmark consumers, FFI/WASM snapshot boundaries, and
   TypeScript/React tests only as required to consume the separated versioned
   snapshot API; do not add connector semantics.
8. Add protocol-v2 Hello negotiation and fail-closed tuple selection in
   `runtime/crates/collab-ws/src/lib.rs` and `api/relay.idl`, preserving every
   protocol-v1 literal vector for conformance.
9. Extend `runtime/crates/collab-conformance/src/lib.rs` with an independent
   dataset/register/view oracle. It must not call the production register
   reducer.
10. Preserve `tests/conformance/vectors/binary-v1-goldens.json` and
   `tests/conformance/vectors/contract-v1-goldens.json` literally, and preserve
   `tests/conformance/vectors/contract-v1-rejections.json` behavior. Add
   reviewed v2 empty, populated-conflict, replay, rejection, and snapshot-tail
   vectors in separately named files.
11. Add focused Criterion/CLI register rows and run isolated same-host ABBA for
    H1, H2, H3, H8 plus focused dataset-register and v2 snapshot rows. Record
    exact commits, binary/source/lockfile checksums, protocol, raw outputs,
    semantic digests, sizes, hashes, and noisy/failed diagnostics.

No dependency is added and no environment variable or feature flag controls
the semantics.

## Verification

- [ ] The non-transitive `A happens-before B`, `C concurrent` regression
      produces the same candidate set and visible value in every delivery
      permutation.
- [ ] Concurrent, causally dominated, same-change, different-cell, duplicate,
      and snapshot-plus-tail cases match the independent oracle.
- [ ] Exhaust all 6 permutations of the three-change base plus two concurrent
      writes, all 24 permutations of the four-change `A happens-before B` with
      concurrent `C` non-transitive shape, and all 120 permutations of the
      five-change base/concurrent/causal-merge-write shape. Run 100 independent
      seed-42 randomized traces of 32 changes each without calling the
      production reducer.
- [ ] Full replay and snapshot-v2 plus an offline concurrent tail produce
      identical candidate antichains, projections, canonical-state-v2 bytes,
      and `KernelStateHash`.
- [ ] Snapshot-v2 validation rejects missing/duplicate dependencies, cycles,
      stale heads, uncovered candidate identities, comparable candidates,
      global operation-identity reuse, type mismatches, version mismatch,
      and over-limit inputs atomically. Exact boundaries accept 256 internally
      unique direct dependencies and 64 MiB total snapshot bytes, reject 257
      dependencies and 64 MiB plus one byte, and accept one dependency reused
      by multiple descendants while rejecting a duplicate inside one list.
- [ ] Every existing snapshot-v1 canonical byte and v1 state/snapshot hash is
      unchanged and still decoded/re-encoded by conformance tests.
- [ ] Mutable restoration of snapshot v1 returns typed
      `SnapshotReplayRequired`; replaying its complete v1 history produces the
      reviewed epoch-2 state and snapshot-v2 golden.
- [ ] A valid v1 snapshot whose concurrent dataset winner differs from a
      canonical topological replay order passes the order-independent history
      predicate and migrates to the same deterministic v2 antichain.
- [ ] Change-body-v1 bytes, operation tags, payload assertions, `ChangeId`
      values, protocol-v1 frames, patch bytes, anchor bytes, view hashes, and
      frontier hashes remain unchanged.
- [ ] Protocol v2 accepts only `(change-body 1, state 2, snapshot 2)`, labels
      its hash correctly, and rejects protocol-v1 or unsupported artifact
      tuples before any change exchange on both client and server paths.
- [ ] Provider memory, filesystem, and PostgreSQL paths reject external
      format/wrapper mismatch and external/wrapper/nested epoch mismatch before
      persistence and on read.
- [ ] A hidden candidate changes canonical state/hash while emitting zero
      dataset/table/chart patches; a visible winner change emits the existing
      projection-local patches.
- [ ] Rust, FFI, WASM, TypeScript, and React snapshot paths dispatch v2 and
      reject replay-required v1 restoration consistently.
- [ ] Stable and exact Rust 1.95.0 workspace tests/doctests, all-target Clippy,
      rustfmt, both wasm32 builds, connector tests, repository validation,
      agent-document synchronization, and `git diff --check` pass.
- [ ] Independent invariant, version/migration, and performance reviewers pass
      the final diff.
- [ ] H1/H2/H3/H8 and focused ABBA evidence pass every relative and absolute
      performance gate with stable v2 semantic identities.

## Revisit conditions

Revisit this decision only through a new versioning ADR if register deletion,
dataset schema mutation, a different public conflict policy, causal-history
pruning, or snapshot dependency compression changes canonical semantics or the
snapshot-v2 grammar.
