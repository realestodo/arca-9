# SPEC-002: Replication Model

Status: Accepted for the single current contract (ADR-0021)
Depends on: SPEC-000, SPEC-001
Related ADRs: ADR-0004, ADR-0007, ADR-0009, ADR-0021, ADR-0026, ADR-0027, ADR-0029

## 1. Scope

This specification defines the causal history shared by every replicated primitive. It defines change identity, operation identity, causality, validation, deterministic replay and version summaries.

It does **not** define how text, maps, sets or component trees merge their operations; those rules live in the corresponding primitive specifications.

The central invariant is:

```text
same accepted set of changes => same canonical logical state
```

Transport order, database row order and wall-clock time MUST NOT affect the result.

## 2. Fixed-width identities

The logical identity types are:

```text
DocumentId    = 16 opaque bytes
ScopeId       = 16 opaque bytes
ActorId       = 16 opaque bytes
TransactionId = 16 opaque bytes
ChangeId      = 32 bytes
ActorSequence = unsigned 64-bit integer
OperationIndex= unsigned 32-bit integer
```

IDs are compared by unsigned lexicographic byte order. Integers are compared numerically.

An actor stream is scoped to one document scope:

```text
ActorStream = (document_id, scope_id, actor_id)
ActorClock  = (actor_id, actor_sequence)
OperationId = (actor_id, actor_sequence, operation_index)
```

`actor_sequence` starts at `1`. Sequence `0` is reserved.

## 3. Actor lifecycle

An `ActorId` identifies one persistent authoring stream, not a user account.

A conforming authoring runtime MUST:

- persist the next sequence before reusing the actor after restart;
- emit sequences without gaps within a scope;
- never reuse an actor after restoring an older device backup or cloning local storage;
- allocate a new actor when it cannot prove the previous counter is current.

A human, service or AI agent is identified separately by `principal_id` in metadata. One principal MAY own many actors.

Persistent local authoring follows SPEC-016. Counter reservation and the exact
canonical outbound change are one durable journal transaction; a counter found
behind accepted actor history fails closed and requires a new actor.

### 3.1 Device-level actor reuse and room-managed service writers (ADR-0029)

To prevent unbounded per-session actor proliferation (which inflates `actor_max`
and `snapshot-blob@4` `actor_clock` values), runtimes and relays support two
fail-closed reuse mechanisms that never weaken `ActorFork` prevention:

- **Embedded device-local reuse:** An embedded connector MAY persist one
  device-local `ActorId` per `(document_id, scope_id)` and reuse it across
  sessions ONLY when (1) the session holds an exclusive cross-tab/cross-process
  device lock (such as browser Web Locks API with `ifAvailable: true` or native
  `flock`), (2) no dirty/ambiguous-send marker exists from an unacknowledged
  disconnect or timeout, and (3) initial relay catch-up (`sync_next_sequence`)
  has completed before the session's first local commit. Whenever any of those
  three conditions does not hold (lock contention, offline edit before catch-up,
  ambiguous send, or cleared/unavailable storage), the connector MUST allocate a
  fresh `ActorId`.
- **Relay thin-client slot reuse and `ServiceWriter`:** Under exclusive room
  serialization (`room.write_owned()`) and fenced single-room ownership leases
  ([ADR-0031](../adrs/0031-relay-and-provider-production-operations.md)), a
  relay MAY map a thin client's `(ticket.sub, device_id)` to the lowest unused
  concurrent slot `k = 0, 1, ...` (releasing slot `k` on disconnect) or execute
  stateless non-undoable writes under a single room-managed `ServiceWriter`
  `ActorId` (see SPEC-007 and SPEC-008). Principal attribution MUST continue to
  rely on verified credentials (`principal_id` / Room Ticket `sub`), never on
  `ActorId`.

## 4. Change body

A change targets exactly one scope. Multi-scope atomic changes are deferred; the initial implementation keeps all MVP state in the root scope.

```text
ChangeBody {
  format_version: u16
  document_id: DocumentId
  scope_id: ScopeId
  actor_id: ActorId
  actor_sequence: u64
  dependencies: sorted set<ChangeId>
  transaction_id: TransactionId
  metadata: ChangeMetadata
  operations: ordered list<Operation>
}
```

`format_version` is `2`, the single change-body version (ADR-0021). A change
body with any other version is rejected with `UnsupportedArtifactVersion`;
there is no reader for another change-body format.

The `ChangeId` is not encoded inside `ChangeBody`; it is derived from its canonical bytes.

Operations are ordered. The zero-based position of an operation in `operations` is its `operation_index` and therefore part of every `OperationId` derived from the change.

A change MUST contain at least one operation. A no-op causal merge is represented by the dedicated `MergeBarrier` operation.

## 5. Dependencies and causality

`dependencies` declares the exact causal version against which the author created the change.

A conforming authoring runtime MUST populate it with:

1. every head in its current scope frontier; and
2. for `actor_sequence > 1`, the immediately preceding change from the same actor stream.

The resulting set is deduplicated and sorted by `ChangeId` bytes.

Definitions:

```text
A happens-before B
  iff A is a dependency of B or an ancestor of a dependency of B

A concurrent-with B
  iff neither A happens-before B nor B happens-before A
```

A change is **ready** when all canonical dependencies are accepted, or are proven included in an accepted snapshot.

The causal past of a ready change is the set of changes reachable through its
declared dependencies. A rule that requires an operation in the causal past of
another (ADR-0022 rule O4, and the text creator rule T3 of decision 2.3) is
judged on that set only, once the change is ready, so every replica reaches the
same verdict for the same change in every delivery order. A creator that has not
arrived yet is awaited through the dependency that names it, and a ready change
whose required creator is not in its causal past is structurally invalid.

A receiver MAY store a well-formed non-ready change as pending. It MUST NOT apply any of its operations before the change is ready.

Wall-clock timestamps, relay arrival order and storage cursors are not causal evidence.

## 6. Version and frontier

A scope version contains two complementary summaries:

```text
Version {
  actor_max: Map<ActorId, ActorSequence>
  heads: sorted set<ChangeId>
}
```

`actor_max` is exact because a valid actor stream is a contiguous prefix from sequence `1` through its maximum accepted sequence.

`heads` is the causal frontier: accepted changes that are not ancestors of another accepted change.

Uses:

- `actor_max` efficiently answers which actor prefixes are present and powers missing-change sync;
- `heads` is used when authoring a new change and when reconstructing graph topology;
- snapshots MUST persist both.

A protocol implementation MAY encode a compressed version summary, but decoding it MUST reconstruct the same logical `Version`.

### 6.1 Frontier growth

Normal interactive histories have small frontiers. If a frontier exceeds an implementation limit, a runtime MAY author a `MergeBarrier` depending on up to the `maximum direct dependencies` ceiling (`256` heads per change, always retaining the same-actor predecessor when `actor_sequence > 1`) until the frontier collapses to one head. Replicated `ChangeGraph` ingestion (`B-1`) MUST NOT reject incoming changes on `maximum frontier heads` so replicas converge identically across every delivery permutation; `maximum frontier heads` is enforced at relay admission (`B-3`) and canonical snapshot admission (`B-4`).

## 7. Canonical encoding and change hash

Changes use the deterministic CBOR profile defined in ADR-0009 and `schemas/wire-protocol.cddl`.

The canonical change identifier is:

```text
ChangeId = SHA-256(
  UTF8("collab-runtime/change/v2") || 0x00 || canonical_cbor(ChangeBody)
)
```

The closed operation-tag set is registered in `schemas/contract-versions.json`:
`0` (`MergeBarrier`), `32` to `35` (text; `35` is the inline atom of ADR-0024
decision 1), `36` (`RootTextCreate`, ADR-0022 decision 2.3), `80` to `82` (comment
creation, reply, and status write, ADR-0024 decision 5),
`128` (`ComponentPlacement`, ADR-0018), `129` (`ComponentCreate`, ADR-0022
decision 2), `130` (`ComponentSetField`, ADR-0022 decision 3), `131`
(`AppendRegistryDefinitions`, ADR-0022 decision 6), and `132` (`ScopePolicySet`,
ADR-0027). Tag `83` is unassigned, and
tags `84` to `86` (suggestions, ADR-0024 decision 6) are deferred beyond the
first release and rejected as unknown operation tags.

Operations `96` (text block), `112` and `113` (dataset creation and cell
writes) and `114` and `115` (table and chart views) are removed without a
reader (ADR-0022 decision 1): text blocks, datasets, tables, and charts are
generic components created by `129` and written by `130`. A change that carries
a removed tag is a schema-layer refusal like any other unknown operation tag,
and `tests/conformance/vectors/contract-rejections.json` holds one rejection
for each removed tag.

No operation that creates an identity carries one. The `ComponentId` and the
owned `TextId` of a `129`, the `CommentId` of an `80`, and the `RootTextId` of a
`36` are the first 16 bytes of a domain-separated SHA-256 of the `OperationId`
of the creating operation (ADR-0022 decisions 2.1 and 2.3), so no author chooses
an identity and a replica derives the same value. The `comment-id` and
`root-text-id` domains are registered next to `component-id` and `owned-text-id`
in `schemas/contract-versions.json`. The payload of a `36` is the empty array
(`[36, []]`); a `36` with any other payload is structurally invalid.

The hash covers metadata and operation order. It excludes transport envelopes, acknowledgements, database cursors and signatures.

A conforming implementation MUST reject a non-canonical encoded change even if it decodes to a valid logical value. This guarantees one byte representation per hashed change.

## 8. Metadata

```text
ChangeMetadata {
  principal_id?: bytes or UTF-8 text
  origin?: UTF-8 text
  agent_run_id?: bytes or UTF-8 text
  undo_group?: bytes or UTF-8 text
  intent_label?: UTF-8 text
  timestamp_hint_ms?: signed 64-bit integer
  extension?: canonical value
}
```

Metadata is immutable, size-limited and included in the change hash.
The extension value may be null, a boolean, integer, byte/text string, array,
or map recursively composed from the same canonical values. This is a closed
accepted language, not an open-ended operation or protocol extension point.

Metadata MAY affect authorization, history display and undo grouping. It MUST NOT be used to resolve replicated conflicts unless a later specification explicitly elevates a field into the semantic operation payload.

Two standardized `ChangeMetadata.extension` (`key 255`) envelopes are defined:

- `arcanine.successor-seed.v1` ([ADR-0026](../adrs/0026-sealed-documents-and-successors.md)): genesis predecessor lineage attestation on sequence `1` of a clean-genesis successor scope.
- `arcanine.atomic-group.v1` ([ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md)): advisory multi-change chunking marker `{ "kind": "arcanine.atomic-group.v1", "group_id": bstr .size 16, "index": uint, "count": uint }` attached to chunks of a large transaction committed via `commit_transaction_chunked` (`count >= 2`). It is purely advisory: CRDT admission and convergence are identical whether chunks arrive together or individually, while embedded clients MAY buffer incomplete groups (`0..count-1`) before rendering patches.

`timestamp_hint_ms` is informational and untrusted.

## 9. Ingestion state machine

A received change progresses through these states:

```text
bytes
  -> decoded
  -> canonical
  -> structurally valid
  -> stored pending
  -> ready
  -> semantically accepted
  -> applied
```

A runtime MUST perform, in order:

1. frame and decompression limits;
2. deterministic CBOR validation;
3. `ChangeId` recomputation;
4. document and scope checks;
5. actor-clock fork checks;
6. dependency and sequence checks;
7. operation shape and resource-limit checks;
8. primitive-specific semantic validation once dependencies are ready;
9. atomic application of every operation in the change.

A failure before semantic acceptance MUST NOT partially mutate the materialized document.

## 10. Duplicate and fork handling

### 10.1 Duplicate change

Receiving an already accepted `ChangeId` is an idempotent no-op.

### 10.2 Duplicate actor clock

Two different change IDs with the same `(scope_id, actor_id, actor_sequence)` form an actor fork.

A conforming runtime MUST NOT use first-seen order to resolve this because first-seen order differs across replicas.

The deterministic recovery rule is:

```text
canonical branch at a conflicting actor clock = lower ChangeId
```

The higher `ChangeId` and every change depending exclusively on it are quarantined. A replica that previously applied the losing branch MUST rebuild the affected scope from a snapshot or earlier accepted state.

Actor forks are protocol violations and MUST surface a diagnostic. The deterministic rule exists for convergence and recovery, not as a normal editing mechanism.

### 10.3 Sequence gap

A change at sequence `n > 1` remains pending until sequence `n - 1` from the same actor stream is accepted. A missing sequence MUST NOT be inferred from a later change.

## 11. Deterministic materialization

Each replicated primitive is a deterministic pure function of its accepted operations and their causal relation.

Implementations MAY apply ready changes in different arrival orders. Primitive rules MUST make the final logical state independent of that order.

For debugging, golden vectors and canonical snapshot generation, the reference replay order is:

1. begin with all ready changes whose dependencies are already replayed;
2. choose the lowest `ChangeId`;
3. apply it atomically;
4. repeat.

This reference order is not a conflict-resolution rule. It only removes nondeterminism from test traces and diagnostics.

## 12. Transactions

One committed transaction produces one change.

All operations in a change:

- share one causal version;
- are visible atomically;
- receive consecutive `operation_index` values;
- are applied in encoded order when operation order matters locally;
- MUST merge according to primitive semantics when concurrent with another change.

A receiver MUST NOT emit renderer patches for a partial change.

`transaction_id` is useful for history, retries and future multi-scope grouping. It is not the change identity.

When a single logical authoring transaction exceeds single-change soft ceilings (`2,048` operations or `512 KiB` canonical bytes), a runtime MAY commit it via `commit_transaction_chunked` ([ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md)) as a chained sequence of valid `change-body@2` records sharing one `transaction_id`, consecutive `actor_sequence` numbers, linear direct-dependency chaining (`chunk[i]` depends on `chunk[i - 1]`), and advisory `arcanine.atomic-group.v1` metadata, staged all-or-nothing without raising the hard `1 MiB` / `4,096`-operation `change-body@2` limits.

## 13. Conflict ordering utility

Primitives that declare `CausalThenOperationId` use this total rule:

```text
compare(A, B):
  if A happens-before B: B is later
  else if B happens-before A: A is later
  else: lexicographically greater OperationId is later
```

This utility MUST NOT be silently reused for text sequence ordering; RText has its own ordering in SPEC-005.

The rule is pairwise. A set winner (for example, the winning mark span of a visible scalar among every span that covers it) is chosen without folding the pairwise rule over the set, which is delivery-order dependent when the set mixes causally ordered and concurrent members (ADR-0013). The winner of a set uses the causal antichain: the members that no other member follows are the causally maximal ones, and the greatest OperationId among them wins (ADR-0024 decision 4).

## 14. Canonical state hash

The runtime MUST expose a deterministic canonical state hash (also carried on sync-protocol handshake, catch-up, command, read, and patch-push frames):

```text
StateHash = SHA-256(
  UTF8("collab-runtime/state/v4") || 0x00 || canonical_state_bytes
)
```

Canonical state bytes MUST:

- sort unordered maps and sets by canonical key bytes;
- include unresolved conflicts;
- include tombstones and redirects that can affect future operations or anchors;
- include the accepted version and frontier;
- exclude indexes, caches, patches, presence and storage cursors;
- remain stable across Rust, C ABI and WASM bindings.

## 15. Resource ceilings

Implementations MAY configure lower limits. A protocol that negotiates resource
capabilities MUST advertise them during handshake. The sync protocol (SPEC-007)
advertises only frame size; any other lower local limit is reported through a
structured rejection and cannot be inferred as peer capability.

```text
maximum canonical change size       1 MiB
maximum operations per change       4096
maximum direct dependencies          256
maximum metadata size               16 KiB
maximum pending changes per scope   4096
maximum pending canonical bytes     64 MiB
maximum pending dependency fanout   4096
maximum frontier heads               256
maximum canonical snapshot size     64 MiB
maximum actor sequence               2^64 - 1
```

Every canonical-CBOR ingress MUST apply a structural decode profile before it
allocates or recursively materializes values. The profiles are:

| Profile | Input | Depth | Total values | Array entries | Map entries | Individual byte/text payload | Total copied payload |
|---|---:|---:|---:|---:|---:|---:|---:|
| Change | 1 MiB | 64 | 131072 | 16384 | 16384 | input limit | input limit |
| Protocol frame | negotiated local maximum, 1 MiB default | 64 | 131072 | 16384 | 16384 | input limit | input limit |
| VersionSummary frame (ADR-0029) | negotiated local maximum, 1 MiB default | 16 | 1048576 | 262144 | 16384 | input limit | input limit |
| Canonical state | 64 MiB | 64 | 1048576 | 262144 | 65536 | byte string: input limit; text string: 16 MiB | input limit |
| Snapshot wrapper | 64 MiB | 64 | 1048576 | 262144 | 65536 | byte string: input limit; text string: 16 MiB | input limit |
| Text anchor | 4 KiB | 8 | 32 | 8 | 8 | 4 KiB | 4 KiB |

The root value has depth 1 and counts toward `total values`. Every array item,
map key, and map value counts as one value. Byte and text payload accounting is
cumulative across the complete decoded tree. A declared length is checked
before allocation. Allocation reservation failure and every exceeded limit are
recoverable structured errors; neither may panic or partially mutate document,
graph, provider, or relay state.

Both the snapshot wrapper and its nested canonical state admit individual byte
strings up to the total input limit (`64 MiB` ceiling, ADR-0025) so the outer
`canonical_state` payload and packed columnar byte strings inside canonical
state are bounded by the snapshot byte budget rather than a narrower internal
cap, while individual text strings retain the `16 MiB` ceiling in both
profiles.

Crossing an authoring limit SHOULD split work into multiple transactions. A received over-limit change is rejected before application, except that `maximum frontier heads` is enforced at relay admission (`B-3`, evaluating the net post-batch head count so a `MergeBarrier` in the same batch can collapse an over-limit frontier) and snapshot admission (`B-4`) rather than order-dependently during replicated `ChangeGraph` ingestion (`B-1`).

When a scope reaches any hard admission ceiling (`ADR-0022` decision `8.5` or `maximum frontier heads`), sealing it (`ADR-0026`) freezes the scope as a read-only archive without appending a `ChangeRecord` or altering its `StateHash`, and seeds a clean-genesis successor scope whose sequence-`1` genesis change under deterministic `seed_actor_id` records `arcanine.successor-seed.v1` lineage metadata in `ChangeMetadata.extension` (`key 255`).

## 16. Required conformance cases

A replication implementation is not conforming until tests cover:

- duplicate delivery;
- every permutation of three concurrent changes;
- dependency arriving after its child;
- actor sequence gap and later completion;
- actor fork with opposite arrival orders;
- transaction atomicity under validation failure;
- canonical hash agreement across bindings;
- snapshot version plus tail yielding the same state as full replay;
- frontier collapse through `MergeBarrier`;
- relay restart after durable append but before acknowledgement.

## 17. Rationale and references

The change graph deliberately separates replication of an event set from materialization of document state. Event-graph formulations make versions and causal parents explicit and allow future storage optimizations without changing public operations.

Primary references are listed in `REFERENCES.md`.

## Exact compacted causality

Canonical state requires exact causal traversal through compacted changes. The
snapshot blob persists every included change identity and its direct
dependency set (SPEC-011). A runtime MUST NOT infer that two arbitrary compacted
identities are causally related merely because both are covered. Dataset
register candidates are logical state and have no delivery-dependent per-cell
cap; S0 owns later whole-document live-state quotas.
