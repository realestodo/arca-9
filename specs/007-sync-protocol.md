# SPEC-007: Sync Protocol

Status: Accepted
Depends on: SPEC-002, SPEC-011, ADR-0012, ADR-0021, ADR-0026, ADR-0029, ADR-0030

## Scope

The sync protocol is the byte-preserving preview protocol implemented by
`runtime/crates/collab-ws`. Sync-protocol frame version 4 is its single version
(ADR-0021). It is a closed-world deterministic CBOR grammar. Its complete byte
shape is `frame` in `schemas/wire-protocol.cddl`; its version, tag set,
lifecycle, and exposure are registered in `schemas/contract-versions.json`.

The protocol negotiates the executable artifact tuple and the exact component
registry identity before any change exchange, and supports threshold-selected
delta and chunked snapshot-plus-tail catch-up synchronization. It does not
authenticate principals, authorize scopes, compress frames, resume logical
sessions across sockets, or expose a general extension point. Those are future
protocol requirements and must not be inferred from the Hello payloads.

## Transport and envelope

The current transport is WebSocket binary messages. The logical frame grammar
is transport-independent, but another transport claiming support for this
protocol MUST carry the identical canonical frame bytes.

Every frame is an exact eight-key CBOR map:

```text
{
  "protocol_version": 4,
  "frame_type": uint,
  "session_id": bstr .size 16,
  "document_id": bstr .size 16,
  "scope_id": bstr .size 16 / null,
  "request_id": uint / null,
  "payload": frame-specific value,
  "checksum": bstr / null
}
```

All keys are required even when their values are `null`. Unknown or missing
keys, unknown tags, wrong payload shapes, and non-canonical CBOR are rejected.
A frame whose `protocol_version` is not 4 is rejected with a canonical v4
`UnsupportedArtifactVersion` `Nack` (`artifact = 4`, `offered_versions`,
`supported_versions = [4]`), a canonical v4 `Close` frame, and an RFC 6455
WebSocket `CloseFrame` (`1002 Protocol`) carrying a sanitized ASCII/UTF-8 reason;
there is no reader for earlier frame versions. Oversized frames and malformed
CBOR or unknown frame tags likewise close the WebSocket with RFC 6455 `1008
Policy` (`LimitExceeded`) or `1002 Protocol`. The checksum field is reserved:
a producer SHOULD emit `null`; a non-null byte string has no standardized
verification meaning and MUST NOT be presented as authenticated integrity.
Giving it meaning changes this contract and requires an accepted ADR.

## Frame registry

| Tag | Frame | Payload |
|---:|---|---|
| 1 | `ClientHello` | `[max_frame_bytes: uint, presence: bool, change_body_versions: [+ uint16], canonical_state_epochs: [+ uint16], snapshot_blob_versions: [+ uint16], official_registry_sha256: bstr .size 32, state_profiles: [+ state-profile-id]] / [..., options: { ? 0 => client-device-id }]` |
| 2 | `ServerHello` | `[max_frame_bytes: uint, presence: bool, change_body_version: uint16, canonical_state_epoch: uint16, snapshot_blob_version: uint16, state_hash: bstr .size 32, official_registry_sha256: bstr .size 32, state_profiles: [+ state-profile-id]] / [..., assigned_actor_id: bstr .size 16]` |
| 3 | `VersionSummary` | `[mode: (0 / 1), actor_max: [* [actor_id: bstr .size 16, actor_sequence: uint .gt 0]], heads: [* bstr .size 32]]` |
| 4 | `CatchUpBatch` | `[changes: [* bstr], done: bool, state_hash: bstr .size 32]` |
| 5 | `ChangeBatch` | `[* canonical-change-body-bytes: bstr]` |
| 6 | `SnapshotStart` | `[generation: uint, snapshot_blob_hash: bstr .size 32, total_bytes: uint .gt 0, state_hash: bstr .size 32]` |
| 7 | `SnapshotChunk` | `[offset: uint, data: bstr .size (1..16777216), done: bool]` |
| 8 | `Ack` | `[[* durable_change_id], [* existing_change_id]]` |
| 9 | `Nack` | `[code: tstr, diagnostic: tstr, artifact: (1 / 2 / 3 / 4 / null), offered_versions: [* uint16], supported_versions: [* uint16], required_state_profiles: [* state-profile-id], required_official_registry: (bstr .size 32 / null)]` |
| 10 | `PresenceUpdate` | `[sequence: uint, body: bstr]` |
| 11 | `Ping` | `null` |
| 12 | `Pong` | `null` |
| 13 | `Close` | `null` |
| 14 | `ClientOpen` | `[max_frame_bytes: uint, presence: bool] / [max_frame_bytes: uint, presence: bool, options: { ? 0 => client-device-id, ? 1 => (0 / 1) }]` |
| 15 | `ServerOpen` | `[max_frame_bytes: uint, presence: bool, state_hash: bstr .size 32, registry_keys: bstr]` |
| 16 | `CommandRequest` | `[0, command_bytes: bstr, undoable: bool, undo_group: (tstr / null)] / [1] / [2] / [3] / [4, plan_bytes: bstr, undoable: bool, undo_group: (tstr / null)] / [5] / [6, mark_id: uint]` |
| 17 | `CommandResponse` | `[change_id: (bstr .size 32 / null), state_hash: bstr .size 32, patches: bstr, created: bstr, can_undo: bool, can_redo: bool]` |
| 18 | `ReadRequest` | `[0, query_bytes: bstr] / [1] / [2] / [3, checkpoint_id: bstr .size 16, query_bytes: bstr]` |
| 19 | `ReadResponse` | `[state_hash: bstr .size 32, view_bytes: bstr]` |
| 20 | `PatchPush` | `[change_ids: [+ bstr .size 32], state_hash: bstr .size 32, patches: bstr]` |
| 21 | `SealRequest` | `[successor_document_id: bstr .size 16, successor_scope_id: bstr .size 16]` |
| 22 | `LineageRequest` | `null` |
| 23 | `ScopeLineage` | `[predecessor: (predecessor-link / null), seal: (seal-link / null)] / [predecessor: (predecessor-link / null), seal: (seal-link / null), successor_id_map: (bstr / null)]` |
| 24 | `PlanReapplyRequest` | `[0, changes: [* bstr]] / [1, commands: [* bstr]]` |
| 25 | `PlanReapplyResponse` | `[plan_bytes: bstr]` |
| 26 | `ConditionalChangeBatch` | `[changes: [+ bstr], preconditions: [+ host-precondition]]` |
| 27 | `FeedSubscribe` | `[after_cursor: (uint / null), mode: (0 / 1), max_batch_changes: 1..1024]` |
| 28 | `FeedBatch` | `[entries: [* feed-entry], next_cursor: uint, caught_up: bool, state_hash: bstr .size 32]` |
| 29 | `FeedCursorExpired` | `[pruned_through_cursor: uint, latest_cursor: uint, state_hash: bstr .size 32]` |
| 30 | `FeedUnsubscribe` | `null` |
| 31 | `ReadStreamStart` | `[state_hash: bstr .size 32, total_bytes: uint .gt 0, view_sha256: bstr .size 32]` |
| 32 | `ReadStreamChunk` | `[offset: uint, data: bstr .size (1..16777216), done: bool]` |
| 33 | `BulkCommandStart` | `[upload_id: uint, total_bytes: uint .gt 0, sha256: bstr .size 32, undoable: bool, undo_group: (tstr / null)]` |
| 34 | `BulkCommandChunk` | `[upload_id: uint, offset: uint, data: bstr .size (1..16777216), done: bool]` |
| 35 | `BulkCommandCommit` | `[upload_id: uint]` |
| 36 | `ChangeGroupStart` | `[group_id: bstr .size 16, total_changes: uint .gt 0, total_bytes: uint .gt 0] / [group_id: bstr .size 16, total_changes: uint .gt 0, total_bytes: uint .gt 0, preconditions: [+ host-precondition]]` |
| 37 | `ChangeGroupChunk` | `[group_id: bstr .size 16, index: uint, changes: [+ bstr], done: bool]` |
| 38 | `ChangeGroupCommit` | `[group_id: bstr .size 16]` |
| 39 | `CheckpointRequest` | `[0, label: tstr] / [1] / [2, checkpoint_id: bstr .size 16]` |
| 40 | `CheckpointResponse` | `[0, checkpoint-metadata] / [1, [* checkpoint-metadata]] / [2, checkpoint_id: bstr .size 16, deleted: bool]` |
| 41 | `SealFromCheckpointRequest` | `[checkpoint_id: bstr .size 16, successor_document_id: bstr .size 16, successor_scope_id: bstr .size 16]` |
| 42 | `UndoMarkResponse` | `[mark_id: uint, undo_depth: uint, redo_depth: uint, change_ids: [* bstr .size 32], state_hash: bstr .size 32, patches: bstr, can_undo: bool, can_redo: bool]` |
| 43 | `SuccessorIdMapRequest` | `null` |
| 44 | `SuccessorIdMapResponse` | `[sealed_state_hash: bstr .size 32, successor_document_id: bstr .size 16, successor_scope_id: bstr .size 16, map_bytes: bstr]` |
| 45 | `MultiFeedSubscribe` | `[after_cursor: (uint / null), mode: feed-mode, max_batch_events: 1..1024, expected_log_id: (log-id / null), document_filter: ([* document-id] / null)]` |
| 46 | `MultiFeedBatch` | `[events: [* multi-feed-event], next_cursor: uint, caught_up: bool, log_id: log-id]` |
| 47 | `MultiFeedCursorExpired` | `[pruned_through_cursor: uint, latest_cursor: uint, log_id: log-id]` |
| 48 | `MultiFeedUnsubscribe` | `null` |

Frame tags `1..=48` form the complete contiguous `sync-protocol-frame` version 4 tag space ([ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md), [ADR-0030](../adrs/0030-change-feed-and-pinned-checkpoints.md)); any tag outside `1..=48` is rejected as an unknown frame tag.

`official_registry_sha256` is the full 32-byte SHA-256 of the official
definition file `schemas/component-registry-official.json` (ADR-0022 rule R-a).
There is no registry epoch. `state_profiles` is a sorted, unique set of
state-profile identifiers. Each member matches the identifier grammar of
ADR-0022 decision 6 (the type-id grammar: lowercase ASCII segments joined by
dots, at least two segments, at most 128 bytes). The wire does not enumerate
the profiles. The set that a build executes is `core.dataset.v3`,
`core.derived-view.v1`, and `core.generic.v1` (ADR-0022 decision 5 as renamed by
ADR-0023 decision 1), and it is enforced at admission, not by the codec (rules
H3, H5, and H6). The Nack `artifact` field uses `1 = change-body`,
`2 = canonical-state`, `3 = snapshot-blob`, and `4 = sync-protocol-frame`.
Every `Nack.diagnostic` string on the wire MUST be sanitized structured text or
fixed prose; raw internal Rust `Debug` formatting, filesystem paths, and SQL or
driver error strings MUST NEVER be emitted.

## Handshake

A client opens a session with `ClientHello`. The payload advertises its
maximum frame size, whether it can consume presence, three non-empty canonical
sorted sets (supported change-body versions, canonical-state epochs, and
snapshot-blob versions), and the component registry identity it has pinned.
Both sides are already configured for one document and one scope; the protocol
does not negotiate those identities.

The server admits the session only when the offered sets contain the
executable tuple `(change-body 2, canonical-state 4, snapshot-blob 4)`, the
offered `official_registry_sha256` equals the room's exactly (rule H2), and every
state profile that the room uses is in the client's `state_profiles` (rule H3).
It answers with `ServerHello`, which selects that tuple and advertises its
maximum frame size, its presence support, the current `KernelStateHash` (domain
`collab-runtime/state/v4`), the room's official SHA-256, and the state profiles
that the room uses (rule H5). A difference in appended definitions is never a
handshake failure (rule H4); missing operation 131 changes arrive through change
exchange and catch-up. There is no version-range selection, automatic registry
merge, epoch selection, or downgrade.

A decoded first frame that the server rejects receives a `Nack` followed by
`Close`, and the session does not join:

- `UnsupportedArtifactVersion` names the first artifact, in change-body,
  canonical-state, snapshot-blob order, whose offered set lacks the executable
  version, echoes the offered set, and lists the single supported version;
- `ComponentRegistryMismatch` carries the room's official SHA-256 in
  `required_official_registry` and an empty `required_state_profiles`;
- `UnsupportedStateProfile` carries the profiles that the room uses and the
  client lacks in `required_state_profiles`, and a null
  `required_official_registry` (rule H3);
- `InvalidHello` covers every other rejection, such as a first frame that is
  not `ClientHello` or a Hello for a different document or scope.

The client performs the symmetric check before sending any `ChangeBatch`. The
`ServerHello` must repeat the `ClientHello` session, document, scope, and
request identity, select exactly the executable tuple that the client offered,
and carry the official SHA-256 that the client offered (rule H5). A different
official SHA-256 is a `ComponentRegistryMismatch` failure. A server profile
that is not in the client's `state_profiles` is an `UnsupportedStateProfile`
failure. Any other difference rejects the selection.

A client that receives a change whose operation 131 names a state profile that
it does not execute cannot validate that change, so it MUST NOT admit the
change as mutable (rule H6, ADR-0016 decision 5). The client closes the session
with `UnsupportedStateProfile` as a terminal failure and sends no further
`ChangeBatch`. The refusal comes from admission (ADR-0022 rule R-f step 2), so
the frame codec accepts that identifier when it is grammatical.

Every later frame must repeat that configured document and scope. A mismatch
receives `DocumentScopeMismatch` and is not applied or fanned out. A frame whose
`session_id` differs from the session's receives `SessionMismatch`, and a frame
type that is not valid after the handshake receives `UnexpectedFrame`. Only one
live socket may own a `session_id`; a duplicate live Hello is rejected.

The receiver applies SPEC-002's protocol-frame structural decode profile before
materializing the frame, and pre-buffers WebSocket messages using the same
configured `max_frame_bytes` ceiling (`max_message_size` and `max_frame_size`).
The inbound limit is the receiver's local configured maximum; the current server
default is 1 MiB. A peer's `ClientHello` or `ClientOpen` `max_frame_bytes`
advertisement MUST be at least `512` bytes (`MIN_PEER_MAX_FRAME_BYTES`; smaller
values are rejected with `InvalidHello` `Nack` plus `Close`), describes what
that peer can receive (`effective_peer_max = min(server_max_frame_bytes,
offered_max_frame_bytes)`), and never raises the local inbound limit. On
outbound delivery, multi-change `ChangeBatch` fan-out is chunked into multiple
`ChangeBatch` frames each `<= effective_peer_max` whenever individual changes
fit; `ReadRequest` responses whose canonical `view_bytes` exceed
`effective_peer_max` (up to `64 MiB`) stream over `ReadStreamStart` (tag `31`)
and `ReadStreamChunk` (tag `32`) instead of failing with `LimitExceeded`
([ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md));
when an already-committed `CommandResponse`, `UndoMarkResponse`, or `PatchPush`
would exceed `effective_peer_max`, the relay collapses its `patches` field to the
compact 4-byte rule `P-U` resync patch (`[[12, []]]`) rather than replacing a
durable commit with `LimitExceeded` or disconnecting thin observers; if an
unchunkable single-change `ChangeBatch` exceeds `effective_peer_max`, the relay
emits a structured `LimitExceeded` `Nack` instead of exceeding the peer's
declared frame ceiling. Declared container and string lengths are rejected before
allocation. `LimitExceeded` reports the stable limit name plus actual and maximum
values. Besides the decode and change limits it answers a budget refusal of the
relay (ADR-0022 decision 8.5, rule B-3), whose diagnostic is
`limit=<name>;actual=<n>;maximum=<n>` with the name `live-components`,
`tombstoned-components`, `component-definitions`, `snapshot-values`,
`max_snapshot_bytes`, or `max_frontier_heads` (`frontier-heads` budget).

## Nack correlations

For `UnsupportedArtifactVersion`, `artifact` is non-null and both version lists
are non-empty, sorted, and unique. For every other code, `artifact` is null and
both lists are empty. `ComponentRegistryMismatch` requires a non-null
`required_official_registry` and an empty `required_state_profiles`.
`UnsupportedStateProfile` requires a non-empty, sorted, unique
`required_state_profiles` and a null `required_official_registry`. Every other
code requires both fields to be null or empty. Invalid correlations, unknown
artifact kinds, duplicate or unsorted version and profile lists, profile
identifiers outside the state-profile-id grammar, wrong hash widths, and wrong
payload lengths are rejected by the codec. A grammatical profile identifier
that this build does not execute is not a codec error.

## Change batches and durability

A `ChangeBatch` contains complete canonical ChangeBody byte strings. An empty
batch is a legal no-op and receives an acknowledgement with empty ID lists.
Non-empty changes may be duplicated and reordered; the receiving runtime uses
SPEC-002 readiness rules. A change body whose format version is not 2 is
rejected with an `UnsupportedArtifactVersion` Nack that names artifact `1`, the
offered version, and the supported set `[2]`.

The relay validates and durably appends accepted changes before it sends `Ack`
or fans bytes out to peers. `Ack.durable_ids` identifies newly committed
changes; `Ack.existing_ids` identifies idempotent duplicates already present.
`Nack` reports rejection. The protocol does not have a separate received-only
acknowledgement level or provider receipt in the frame grammar.

Embedded (`ClientHello`) sessions also support two additive write frames ([ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md)):

- **`ConditionalChangeBatch` (tag `26`):** `[changes: [+ bstr], preconditions: [+ host-precondition]]` (`1..=64` preconditions, non-null `request_id`). The relay evaluates all preconditions atomically under the room write lock before validating or persisting `changes`. On mismatch, nothing is persisted or mutated and the relay replies with `Nack("PreconditionFailed", "<sanitized reason>")` while keeping the session open; because the embedded client already committed locally, it MUST resync from the room snapshot (and rotate `ActorId` if leaked) before authoring further writes.
- **`ChangeGroupStart` / `ChangeGroupChunk` / `ChangeGroupCommit` (tags `36..=38`):** Streams a pre-chunked sequence of canonical `change-body@2` records (`<= 16 MiB` total bytes, each change `<= 1 MiB` and `<= 4,096` ops) with non-null `request_id`. `ChangeGroupStart` accepts a backward-compatible optional 4th element `preconditions: [+ host-precondition]` (`1..=64` preconditions, validated upfront before buffering chunks). On `ChangeGroupCommit`, the relay validates `total_changes` and `total_bytes`, evaluates any attached `preconditions` atomically under the room write lock (returning non-closing `Nack("PreconditionFailed", "<sanitized reason>")` with zero persisted changes on mismatch), and persists all changes atomically in one provider batch, returning one `Ack` covering all group `ChangeId`s or rolling back the entire group on `Nack`.

A client may discard an outbound retry copy only after the durable `Ack` or
after writing that copy to its own durable local outbox. Local semantic commit
does not wait for this network acknowledgement.

The reference local outbox and its `local` → `locally-durable` →
`remotely-durable` state machine are defined by SPEC-016. Fan-out and socket
delivery are not durability evidence.

## Nack classes

Every change from one actor depends on that actor's previous change, so a
client MUST NOT drop an outbound batch while later batches that depend on it
remain queued or in flight. A `Nack` answering a `ChangeBatch` belongs to one
of two classes.

Transient: the batch itself is valid and may succeed unchanged later.

| Code | Cause |
|---|---|
| `BlockingCapacityExhausted` | The relay's bounded submit capacity is in use. |
| `PendingDependencies` | Some changes depend on changes the relay has not persisted; the diagnostic is `unresolved=` followed by their comma-separated hex IDs. |
| `ProviderUnavailable` | The relay could not persist the batch; the diagnostic carries no provider detail. |
| `AllocationFailed` | The relay could not reserve memory for the batch. |

On a transient Nack the client MUST keep the rejected batch and every later
in-flight batch, put them back in their original order ahead of any newer
outbound change, and resubmit them after a delay that grows on repeated
transient rejections and resets on the next `Ack`. A Nack whose request is no
longer in flight is ignored, because its batch was already put back.

Terminal: resubmitting the same bytes cannot succeed. The codes are
`UnsupportedArtifactVersion`, `LimitExceeded`, `DocumentSealed`, `SealNotAllowed`,
`PreconditionFailed`, `UndoMarkEvicted`, `UndoMarkStale`, `CheckpointNotFound`,
`PolicyRefused`, `InvalidFrame`, and `Rejected`, plus the
session-level `SessionMismatch`, `DocumentScopeMismatch` and `UnexpectedFrame`,
which indicate a client defect. On a terminal Nack for an embedded `ChangeBatch` the client MUST keep the
rejected batch and everything after it, stop sending, and report a failed
session with the code and diagnostic. It MUST NOT resubmit the batch without
an external decision, such as a new document state. On thin `CommandRequest`,
embedded `ConditionalChangeBatch`, checkpoint requests, `ReadRequest [3]`,
`SealFromCheckpointRequest`, and `PlanReapplyRequest`, `PreconditionFailed`,
`UndoMarkEvicted`, `UndoMarkStale`, `CheckpointNotFound`, `PolicyRefused`, and
`InvalidFrame` leave the socket open
so the caller can re-read state, inspect lineage, or rebase/retry.

When a room is sealed (`ADR-0026`, `ADR-0030`), every mutating request (`ChangeBatch` or
`CommandRequest`) receives `DocumentSealed` with the structured diagnostic
`successor_document_id=<hex>;successor_scope_id=<hex>;sealed_state_hash=<hex>`.
The room continues serving `VersionSummary` catch-up, `ReadRequest` (including
`AsOfRead` `[3]`), `FeedSubscribe`, `CheckpointRequest [1]` (`ListCheckpoints`),
`LineageRequest`, `SuccessorIdMapRequest`, and `PlanReapplyRequest` (except that
`PlanReapplyRequest` over a `CheckpointRestore` seal returns
`Nack("PolicyRefused", "reason=checkpoint_restore_blocks_reapply")`).

A `LimitExceeded` that answers a budget refusal is terminal: the relay refused a
batch whose staged state would be past a budget (ADR-0022 decision 8.5, rule B-3), the
refusal is relay policy and not a merge rule, and the same bytes cannot succeed until
the room changes. The relay policy for an appended definition that conflicts under
rule R-e (`refuse_conflicting_definitions`, off by default) refuses with the terminal
code `DefinitionKeyConflict`. The client path for a terminal refusal belongs to RM5
(rule B-5): the refused change and its local dependents are reported to the host as
rejected, and the client resynchronizes from the room.

A code the client does not know is terminal. `SlowConsumer`, `InvalidHello`,
`ComponentRegistryMismatch`, and `UnsupportedStateProfile` are followed by `Close`; after `SlowConsumer` a
reconnecting client resubmits every unacknowledged batch in order.

## Room registry and recovery

A relay room persists snapshot-blob 4. Its normal recovery restores the latest
stored snapshot and adopts the registry state inside it (ADR-0022 rule H8). The
snapshot's official base must be the set whose SHA-256 is pinned in
`schemas/contract-versions.json`; a snapshot whose base is not that set is refused
with the component-kernel error `ComponentRegistryMismatch`. A separate recovery
API additionally requires a supplied registry and rejects a stored snapshot
pinned to a different registry with the same error. A scope without a stored snapshot
starts from the official component registry, or from the supplied registry.
No recovery replaces a pinned registry with the current catalog.

## Catch-up synchronization

After `ServerHello`, an embedded (`ClientHello`) session MAY request durable
catch-up at any time by sending `VersionSummary` (tag 3) with a non-null
`request_id`, `mode` (`0 = Auto`, `1 = Snapshot`), strictly ascending unique
`actor_max` pairs (`actor_sequence >= 1`), and strictly ascending unique
`heads`. To prevent scopes exceeding `16,384` distinct actors from bricking
embedded catch-up, `VersionSummary` frames are decoded using
`DecodeLimits::version_summary` (`max_array_entries = 262,144`,
`max_values = 1,048,576`, `max_depth = 16`, codec ceiling up to `64 MiB`, with the
`16 MiB` wire/transport cap enforced by `collab-ws` via
`MAX_VERSION_SUMMARY_BYTES`, [ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md))
while all other protocol frames retain `DecodeLimits::frame`. Sending
`VersionSummary` on a thin session or with `request_id: null` is rejected with
`UnexpectedFrame`.

The relay answers `VersionSummary` with every response frame echoing
`request_id`:

- **Already caught up (`mode = Auto`)**: when the client's `actor_max` and
  `heads` already match the room's accepted version, the relay emits a single
  empty `CatchUpBatch` (tag 4, `changes = []`, `done = true`, `state_hash`).
- **Delta catch-up (`mode = Auto` at or below threshold)**: when every missing
  actor sequence range is present in the durable provider, the total missing
  change byte count is at most `catch_up_snapshot_threshold_bytes` (default
  `256 KiB`), the client has no divergent unknown head at `<= room_actor_max`,
  and every missing change fits within `effective_peer_max`, the relay emits one
  or more `CatchUpBatch` frames ordered by provider `ingest_cursor`, each
  `<= effective_peer_max`, with `done = true` only on the final frame.
- **Snapshot-plus-tail catch-up (`mode = Snapshot`, divergent client head, pruned
  provider delta, or delta above threshold)**: the relay emits `SnapshotStart`
  (tag 6: `generation`, `snapshot_blob_hash`, `total_bytes >= 1`, snapshot
  `state_hash`), followed by one or more contiguous non-empty `SnapshotChunk`
  frames (tag 7: `offset`, `data`, `done = true` only on the final chunk, each
  frame `<= effective_peer_max`), followed by one or more trailing
  `CatchUpBatch` frames carrying any post-snapshot tail changes (or one empty
  `CatchUpBatch` with `done = true` when the tail is empty) and the final post-tail
  `state_hash`. A receiving replica MUST verify `total_bytes` and
  `snapshot_blob_hash`, admit the reassembled bytes through
  `Snapshot::decode_canonical`, verify `SnapshotStart.state_hash`, apply the
  trailing `CatchUpBatch` changes, and verify the final `CatchUpBatch.state_hash`
  before installing the state.

## Backpressure

Each session has an outbound queue bounded in both frame count (default `256`)
and total queued bytes (default `8 MiB`, tracked via RAII byte leases freed when
the socket writer flushes or drops each item). Presence may be dropped under
pressure. A durable fan-out frame is never silently dropped: an overflowing queue
causes a `SlowConsumer` Nack followed by Close over a dedicated terminal bypass
channel, and the peer reconnects and catches up via `VersionSummary`. Catch-up
streams (`SnapshotStart`, `SnapshotChunk`, `CatchUpBatch`) use backpressure-aware
delivery bounded by the session idle timeout so an actively reading peer is not
evicted while streaming a multi-chunk snapshot.

The relay bounds the concurrent `ChangeBatch`, `CommandRequest`, and
`VersionSummary` operations that may occupy blocking worker threads. When that
capacity is exhausted it rejects the request with a `BlockingCapacityExhausted`
Nack without touching the room or provider; the rejection is transient and may
be retried unchanged after in-flight work drains.

## Presence

Presence is replaceable per `(session_id, sequence)` and rate-limited per
session by a token bucket (default burst `16`, refill `20/s`); updates arriving
when no token is available are silently dropped without disconnecting the
session. A sequence not greater than the last accepted sequence for that session
is ignored and not fanned out. Sessions whose `ClientHello` or `ClientOpen`
advertises `presence = false` are excluded from presence fan-out. Presence
expires when the WebSocket session disconnects; it has no wire TTL. Presence is
never durable and never participates in canonical state or change identity.

### Collaborative presence profile v1

As defined by [ADR-0032](../adrs/0032-collaborative-presence.md), applications
can opt into `collaborative-presence-v1` inside the opaque body of frame 10.
The relay forwards opaque bytes exactly as before. Each update replaces the
entire profile for its sending session. The envelope identifies the session.
The display metadata is untrusted and conveys no permissions or authorship.

The body is a single deterministic CBOR array of at most 768 bytes.

```text
["arca9.presence", 1, kind, name, color, status, selection]
kind       = 0 (human) | 1 (agent)
status     = 0 (active) | 1 (idle) | 2 (leave)
selection  = null | [text-id, start-anchor-bytes, end-anchor-bytes]
```

The name contains 1–64 UTF-8 bytes. Reject C0, DEL, C1 and bidi controls
U+061C, U+200E–200F, U+202A–202E and U+2066–2069. Color is an ASCII
`#` followed by six hexadecimal digits. Leave requires a null selection.
Each anchor is 1–256 bytes containing exactly one canonical `text-anchor-v1`
matching the 16-byte text ID. Capture the ordered start with AfterConcurrent
and the end with BeforeConcurrent. A caret uses the same AfterConcurrent
anchor twice. A range belongs to one text. Hosts can send the moving caret
for a selection that crosses blocks. Never transmit layout coordinates.

Receivers ignore malformed and unrelated bodies. If an edit has not arrived
yet, hide the unresolved range and resolve again as the document changes.
An explicit leave immediately removes the participant. The connector defaults
coalesce motion to at most 15 updates per second, repeat presence every 5
seconds, signal idle after 15 seconds and expire a peer after 20 seconds
without a valid refresh. These are local policies. There is no new wire TTL.
Clear remote state on disconnect and announce the local profile on reconnect.
Presence and any reads it triggers must never block local command commit.

The relay compares incoming sequences within a live registration. A new
registration may reuse the same session ID. For an observer that stayed
connected, a valid typed leave or the 20-second local expiry ends that
profile's sequence history. An ensuing valid typed update with a positive
sequence can start a new history. Active profiles and opaque bodies keep
strict sequence ordering. If a leave was lost, a restarted low sequence may
take until expiry and the next heartbeat to become visible.

### Anchor read queries

The existing `ReadRequest` query bytes may include two additional forms.
Both are available inside a single non-nesting `ReadBatch` of up to 256
entries. A thin host can capture the endpoints together with a text read
and discard results that disagree with the displayed revision or text.

| Query | Result |
| --- | --- |
| `[14, text-id, scalar-index, association]` | A CBOR byte string holding one text-anchor-v1. The unsigned 32-bit index counts Unicode scalars. Association 0 means BeforeConcurrent and 1 means AfterConcurrent. An unknown text or out-of-bounds gap is InvalidRange. |
| `[15, anchor-bytes]` | A CBOR unsigned scalar offset or null when the origins cannot resolve in this snapshot, including an unknown text. Malformed or non-canonical anchor bytes fail the query. |

Only opt in when the reader supports these query tags. Earlier readers can
reject them. Neither the protocol version nor the ABI version alone implies
anchor query support.

## Thin-client sessions

Instead of `ClientHello`, a client without a local replica may open a
room-managed thin session with `ClientOpen` (tag 14). `ClientOpen` MUST carry an
all-zero `session_id` (`16` zero bytes) and a non-null `scope_id` matching the
room's `(document_id, scope_id)`; any violation is rejected with an
`InvalidHello` `Nack` followed by `Close`. An optional third element
`options: { ? 0 => client-device-id, ? 1 => actor-mode }` ([ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md))
keeps 2-element `ClientOpen` frames 100% valid while enabling:

- `0 => device_id` (`1..=128` UTF-8 bytes) under `actor_mode = 0` (`SessionActor`, default): the relay assigns the lowest unused concurrent slot `k = 0, 1, ...` for `(ticket.sub, device_id)` (deriving a deterministic per-scope `ActorId`) and releases slot `k` on disconnect so future reconnects reuse slot `0` without `ActorFork`;
- `1 => actor_mode = 1` (`ServiceWriter`): the session shares the room-managed reusable stateless service-writer `ActorId` (serialized under the room write lock; per-session undo/redo/mark operations are refused with `Nack("Rejected")`).

Without `device_id` or `ServiceWriter`, the relay allocates a fresh non-colliding
`ActorId` under the room lock, opens an isolated per-session undo stack, and
replies with `ServerOpen` (tag 15) carrying the assigned `session_id`, echoed
`request_id`, advertised `max_frame_bytes` and `presence`, current
`KernelStateHash`, and canonical `registry-keys` CBOR bytes, before any
`PatchPush` can be enqueued for that session.

After `ServerOpen`, every `CommandRequest` (tag 16), `ReadRequest` (tag 18), and
`BulkCommand*` (tags `33..=35`) MUST carry the assigned `session_id` and a
non-null `request_id` (a null `request_id` receives `UnexpectedFrame`):

- `CommandRequest` executes canonical `host-command` bytes (`[0, command_bytes,
  undoable, undo_group]`, including conditional transactions tag `20`), `undo`
  (`[1]`), `redo` (`[2]`), `close_undo_group` (`[3]`), a canonical
  `successor-reapply-plan` (`[4, plan_bytes, undoable, undo_group]`,
  `ADR-0026`), `CreateUndoMark` (`[5]`), or `UndoToMark` (`[6, mark_id]`,
  `ADR-0029`). Kinds `0..=4` are answered by `CommandResponse` (tag 17) echoing
  `request_id` with `change_id` (`null` on `close_undo_group`, an empty reapply
  plan, or a no-op `undo`/`redo`), `state_hash`, canonical `patch-list` v1
  `patches`, canonical `created-identities` `created`, `can_undo`, and
  `can_redo`, or by a typed `Nack` that leaves the session open. Kinds `5` and
  `6` are answered by `UndoMarkResponse` (tag `42`) echoing `request_id` with
  `mark_id`, `undo_depth`, `redo_depth`, all rollback `change_ids`,
  `state_hash`, `patches`, `can_undo`, and `can_redo` (or non-closing
  `Nack("UndoMarkEvicted", "reason=undo_mark_evicted;")` /
  `Nack("UndoMarkStale", "reason=undo_mark_stale;")`).
- `BulkCommandStart` / `BulkCommandChunk` / `BulkCommandCommit` (tags `33..=35`,
  `ADR-0029`) stream an oversized canonical `host-command` payload (up to
  `16 MiB` / `65,536` ops), verify `total_bytes` and `sha256` on commit,
  execute atomically in one chunked provider transaction, and answer with one
  `CommandResponse` (or `Nack`).
- `ReadRequest` executes a canonical `read-query` (`[0, query_bytes]`, tags
  `1..=15` including `SubtreeRead`, `DocumentRead`, `ReadBatch`,
  `PlacementDiagnostics`, `AnchorAt` and `ResolveAnchor`), reads `registry-keys` (`[1]`), reads
  `BudgetReport` (`[2]`, returning canonical `budget-report-view`, `ADR-0029`),
  or evaluates an off-room historical `AsOfRead` against a named pinned
  checkpoint (`[3, checkpoint_id, query_bytes]`, `ADR-0030`, returning
  `CheckpointNotFound` when the checkpoint does not exist).
  When the canonical `view_bytes` fit within `effective_peer_max`, the relay
  answers with `ReadResponse` (tag 19) echoing `request_id`; when larger (up to
  `64 MiB`), it streams `ReadStreamStart` (tag `31`, `[state_hash, total_bytes,
  view_sha256]`) followed by contiguous backpressure-aware `ReadStreamChunk`
  frames (tag `32`, `[offset, data, done]`), and receivers MUST verify
  `total_bytes` and `SHA-256(reassembled) == view_sha256` before CBOR decode.
- `PatchPush` (tag 20) is an unsolicited server push (`request_id: null`,
  `session_id` naming the originating peer) carrying one or more committed
  `change_ids`, the post-commit `state_hash`, and canonical `patch-list` v1
  `patches`. `PatchPush` belongs to the durable backpressure class: an
  overflowing thin-session outbound queue emits `SlowConsumer` `Nack` plus
  `Close` and drops the room's thin session state immediately.

Session modes do not mix: `ChangeBatch`, `ConditionalChangeBatch`, and
`ChangeGroup*` on a thin session and `CommandRequest`, `ReadRequest`, or
`BulkCommand*` on an embedded (`ClientHello`) session are rejected with
`UnexpectedFrame` while keeping the session open. Commits fan out
bidirectionally across modes: a commit from a thin session fans out `PatchPush`
to other thin sessions and `ChangeBatch` to embedded sessions, and an accepted
`ChangeBatch` or `ChangeGroup` from an embedded session fans out `ChangeBatch`
to other embedded sessions and `PatchPush` to thin sessions.

## Sealed documents, lineage, and successor re-application (ADR-0026, ADR-0029)

Both joined embedded (`ClientHello`) and thin (`ClientOpen`) sessions MAY send
`SealRequest` (tag 21), `LineageRequest` (tag 22), `PlanReapplyRequest`
(tag 24), and `SuccessorIdMapRequest` (tag 43) with a non-null `request_id` and
matching `(session_id, document_id, scope_id)`. Inbound `ScopeLineage` (tag 23),
`PlanReapplyResponse` (tag 25), or `SuccessorIdMapResponse` (tag 44) from a
client, or a null `request_id` on `SealRequest` / `LineageRequest` /
`PlanReapplyRequest` / `SuccessorIdMapRequest`, receives `UnexpectedFrame`:

- `SealRequest` (`[successor_document_id, successor_scope_id]`) requests that the
  room durably seed the empty successor scope from the current room snapshot,
  record its predecessor link, and seal the current scope at its accepted
  frontier (persisting canonical `successor-id-map` bytes on `ScopeSealRecord`).
  On success, the server replies with `ScopeLineage` (`request_id` echoed) and
  pushes an unsolicited `ScopeLineage` (`request_id: null`, durable backpressure
  class) to every other joined embedded and thin session in the room. Repeating
  `SealRequest` with the same successor target on an already sealed room returns
  the stored `ScopeLineage` idempotently without re-pushing; naming a different
  target returns `DocumentSealed`, premature sealing under `TriggeredByLimit`
  returns `SealNotAllowed`, and targeting a non-empty or already active
  successor room returns `Rejected`.
- `LineageRequest` (`null`) queries the room's durable lineage and is answered by
  `ScopeLineage` (`[predecessor_link / null, seal_link / null]` or
  `[predecessor_link / null, seal_link / null, successor_id_map: (bstr / null)]`),
  where `predecessor_heads` and `sealed_heads` are strictly ascending and unique
  by 32-byte `ChangeId`. The optional third element carries canonical
  `successor-id-map` CBOR bytes when stored and fitting within
  `effective_peer_max`, while preserving 100% compatibility with 2-element
  `ScopeLineage` frames.
- `SuccessorIdMapRequest` (`null`, `ADR-0029` Addition A) queries the durable
  canonical `successor-id-map` (`components`, `texts`, `comments`,
  `seed_text_runs`) of a sealed scope so offline hosts can reconstruct the exact
  old-to-new mapping after reconnecting. Answered by `SuccessorIdMapResponse`
  (tag `44`, `[sealed_state_hash, successor_document_id, successor_scope_id,
  map_bytes]`) when fitting `effective_peer_max`, by `ReadStreamStart` /
  `ReadStreamChunk` (tags `31..=32`) when larger, or by `Nack("Rejected")` when
  the scope is not sealed or has no stored `successor_id_map`.
- `PlanReapplyRequest` (`[0, [* change_bytes]]` or `[1, [* command_bytes]]`)
  translates refused `ChangeBody` records or canonical `host-command` payloads
  against the sealed room's snapshot into a canonical `successor-reapply-plan`
  returned in `PlanReapplyResponse` (`[plan_bytes]`), or `Rejected` when the room
  is not sealed, or `PolicyRefused` (`reason=checkpoint_restore_blocks_reapply`)
  when the scope was sealed by `SealFromCheckpointRequest` (`ADR-0030`), or
  `LimitExceeded` if the unchunkable response exceeds `effective_peer_max`.

## Per-scope protocol change feed (ADR-0030)

Both joined embedded (`ClientHello`) and thin (`ClientOpen`) sessions MAY open a
per-scope cursor-indexed durable change feed using `FeedSubscribe` (tag `27`)
and `FeedUnsubscribe` (tag `30`) with matching `(session_id, document_id,
scope_id)` and a non-null `request_id`. Null `request_id` on `FeedSubscribe` or
`FeedUnsubscribe`, or client-sent `FeedBatch` (tag `28`) / `FeedCursorExpired`
(tag `29`), receives `UnexpectedFrame`; `max_batch_changes` outside `1..=1024`
receives `InvalidFrame`:

- `FeedSubscribe` (`[after_cursor: (uint / null), mode: (0 / 1),
  max_batch_changes: 1..1024]`): `mode = 0` (`Changes`) includes canonical
  `change-body@2` bytes in each `feed-entry`, while `mode = 1` (`MetadataOnly`)
  sets `canonical_bytes` to `null`. When `after_cursor` is `null`, the relay
  registers a live-only subscription at the room's current cursor and answers
  with an empty `FeedBatch` (`caught_up = true`, `request_id` echoed). When
  `after_cursor` is `Some(c)` and `pruned_through_cursor > 0 && c <
  pruned_through_cursor` (from `ADR-0031` log pruning), the relay replies with
  `FeedCursorExpired` (`[pruned_through_cursor, latest_cursor, state_hash]`,
  `request_id` echoed) without leaving a dangling subscription. Otherwise the
  relay registers the subscription before capturing `live_from`, streams
  historical `FeedBatch` pages (`caught_up = false` while catching up,
  `caught_up = true` at the boundary, every frame `<= effective_peer_max`), and
  then pushes live `FeedBatch` frames (`request_id: null`, `caught_up = true`)
  on every durable commit strictly deduplicated by `ingest_cursor >
  last_sent_cursor`.
- `FeedUnsubscribe` (`null`): removes the session's active feed subscription
  idempotently without closing the socket and replies with `FeedUnsubscribe`
  (tag `30`, `payload = null`, `request_id` echoed) as an ordered stream barrier.
- `FeedBatch` belongs to the durable backpressure class (`SlowConsumer` `Nack` +
  `Close` on queue overflow so hosts reconnect from their persisted
  `ingest_cursor`). Feed-subscribed sessions also continue receiving unsolicited
  `ScopeLineage` pushes on live seal and checkpoint-restore; when subscribing to
  an already-sealed scope (`after_cursor = null` or `Some(c)`), the relay emits
  an unsolicited `ScopeLineage` (`request_id: null`, carrying inline
  `successor_id_map` when fitting `effective_peer_max`) immediately after the
  replay buffer drains (`caught_up = true`).

## Named pinned checkpoints, as-of reads, and checkpoint-seeded restore (ADR-0030)

Both joined embedded (`ClientHello`) and thin (`ClientOpen`) sessions MAY send
`CheckpointRequest` (tag `39`) and `SealFromCheckpointRequest` (tag `41`) with
matching `(session_id, document_id, scope_id)` and a non-null `request_id`.
Client-sent `CheckpointResponse` (tag `40`) or a null `request_id` receives
`UnexpectedFrame`:

- `CheckpointRequest` (`[0, label: tstr]` `CreateCheckpoint`, `[1]`
  `ListCheckpoints`, `[2, checkpoint_id]` `DeleteCheckpoint`) is answered by
  `CheckpointResponse` (`[0, checkpoint-metadata]`, `[1, [*
  checkpoint-metadata]]`, or `[2, checkpoint_id, deleted: bool]`) echoing
  `request_id`. `label` MUST be at most `256` UTF-8 bytes (`InvalidFrame`
  otherwise). `CreateCheckpoint` pins the latest snapshot if it already matches
  the room's current cursor and state hash, or persists a fresh CAS snapshot and
  pins it.
- `ReadRequest [3, checkpoint_id, query_bytes]` (`AsOfRead`) evaluates any
  canonical `read-query` (`1..=15`) against the pinned checkpoint's snapshot
  off-room without mutating live room state, answering with `ReadResponse` (`19`)
  or streamed `ReadStreamStart`/`ReadStreamChunk` (`31..=32`) up to `64 MiB`, or
  non-closing `Nack("CheckpointNotFound",
  "reason=checkpoint_not_found;checkpoint_id=<hex>")` when absent.
- `SealFromCheckpointRequest` (`[checkpoint_id, successor_document_id,
  successor_scope_id]`) seals the current scope regardless of
  `SealPolicy::TriggeredByLimit` and seeds an empty successor scope from the
  pinned checkpoint's snapshot via `ADR-0026` clean-genesis seeding (recording
  `arcanine.checkpoint-restore.v1` in successor genesis `ChangeMetadata.extension`,
  preserving `scope_policy` op `132`, persisting `SuccessorIdMap` and
  `SealReason::CheckpointRestore`, and refusing subsequent `PlanReapplyRequest`
  calls with `Nack("PolicyRefused", "reason=checkpoint_restore_blocks_reapply")`).
  Replies with `ScopeLineage` (`23`, carrying inline `successor_id_map` when
  fitting `effective_peer_max`) and broadcasts unsolicited `ScopeLineage` to all
  other connected sessions.

## Ping, Pong, and Close

Ping, Pong, and Close require a literal `null` payload. A non-null payload is a
shape error. WebSocket transport control messages (`Message::Ping`,
`Message::Pong`, and `Message::Close`) remain transport control and are handled
without disconnecting the session: inbound WebSocket `Ping` frames (payload at
most `125` bytes) receive a WebSocket `Pong`, and inbound WebSocket `Pong` as
well as protocol `Pong` (tag 12) frames refresh session liveness.

The server enforces a bounded handshake deadline (default `10s`) on both the
WebSocket upgrade and the initial `ClientHello` / `ClientOpen` frame, emits
periodic protocol `Ping` heartbeats (default every `20s`), and evicts silent
sessions after `idle_timeout` (default `60s`) with a `Close` frame and WebSocket
`CloseFrame`.

## Future protocol requirements

A future change may add authentication and authorization, multi-scope
subscription, compression, resume tokens, and receive windows. Before the first
release, such a change amends this single protocol contract in place through an
accepted ADR; it adds no protocol version and keeps no older reader (ADR-0021).
The change must:

- update the complete schema and its registry entry together;
- negotiate exact supported sets rather than numeric ranges;
- select only from a non-empty intersection or return
  `UnsupportedArtifactVersion`;
- authenticate a complete compressed or chunked payload before semantic apply;
- keep provider cursors separate from document versions.

The ADR that ADR-0021 requires before the first release decides how protocol
versions coexist after it.
