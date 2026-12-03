# SPEC-008: Sync Relay

Status: Accepted (core relay, durable rooms, catch-up, thin-client API, and SPEC-013 v1 Room Ticket authentication & per-operation authorization implemented in `collab-ws` / `arcanine-relay`)
Depends on: SPEC-007, SPEC-009, SPEC-013

> Implementation status: `collab-ws` and `arcanine-relay` implement core room
> durability, catch-up, thin-client APIs, and `SPEC-013` v1 Room Ticket JWT
> authentication (dual WebSocket upgrade carriers), pre-room-materialization
> scope binding, and per-operation authorization (`read`, `write`, `comment`,
> `seal`, `presence`). Unauthenticated mode remains an opt-in local/dev default
> only when neither `--require-auth` nor any auth verification key source is
> configured; TLS termination is handled by a reverse proxy or ingress. See
> `specs/013-security-authz.md`, `docs/auth-room-tickets.md`, and the README
> Security section.

## Responsibilities

The relay MUST:

- authenticate connections;
- authorize document and scope access;
- enforce protocol, decompression and size limits;
- verify deterministic change encoding and recompute `ChangeId`;
- detect duplicate actor clocks and known actor forks;
- perform the configured semantic validation before accepting a change;
- persist accepted changes before durable acknowledgement;
- fan out durable changes to subscribed peers;
- provide snapshot-plus-tail synchronization;
- maintain ephemeral presence;
- expose metrics, diagnostics and audit events.

## Non-responsibilities

The relay MUST NOT:

- convert UI offsets into durable text positions;
- author operations on behalf of an embedded-replica (`ClientHello`) session;
- use database arrival order as conflict resolution;
- define component merge semantics outside the shared runtime;
- reconstruct a whole document from genesis for every keypress.

## Headless runtime cache

Semantic validation may require causal state, for example verifying RText origins or component schema rules.

An active room SHOULD maintain a headless runtime at its accepted frontier. On cold start it loads the latest snapshot plus tail. Every accepted change updates this cached state incrementally.

If the room cannot validate a ready change, it MUST reject or quarantine it; it MUST NOT durably append an operation that would make conforming replicas reject the document.

Pending changes with missing dependencies MAY be persisted in a separate unaccepted inbox, but a `Durable` document acknowledgement is issued only after semantic acceptance according to deployment policy.

The initial Rust relay room may be transport-independent: it receives complete
canonical changes from a loopback caller, validates them with the headless
runtime cache, appends accepted bytes to the configured provider, and returns
durable acknowledgements plus fan-out payloads. WebSocket framing, authentication,
authorization, presence, and metrics remain separate relay service layers.

`runtime/crates/collab-ws` is the first WebSocket service layer over that room.
It keeps durable document changes on the append path above and broadcasts
presence separately from runtime state.

## Budget refusal

A room is the durability point of its document (ADR-0022 decision 8.5, rule B-3). The
relay refuses with the terminal Nack `LimitExceeded` (SPEC-007) any batch whose staged
state would push the room past a budget of the table in decision 8.5 (the live
components, the tombstoned components, the definitions of the registry, the values of
the canonical state, or the bytes of the snapshot) or `max_frontier_heads` (`256`,
SPEC-002 section 15). The check runs after semantic
validation and the dependency check and before the provider append, over the exact
state that the batch staged, so a refused batch leaves the room, the provider cursor,
and the fan-out untouched, and a following batch that stays within the budgets is
accepted. The refusal is relay policy and not a merge rule: a replica that applies the
same changes admits them (rule B-1), and the room refuses so that it never reaches a
state whose snapshot the admission of rule B-4 would refuse. A room that recovery
brought past a budget (an older relay carried it there) refuses every batch until its
history is pruned (SPEC-011 level 4).

The relay applies the same refusal, with the terminal code `DefinitionKeyConflict`, to
an appended definition whose key another definition of the effective registry already
holds (rule R-e) only when `RelayRoomConfig::refuse_conflicting_definitions` is set. It
is off by default, because a conflict is a registry diagnostic and both definitions stay
admitted.

## Sealed documents and clean-genesis successors (ADR-0026)

`RelayRoomConfig::seal_policy` (`arcanine-relay --seal-policy triggered|anytime`,
default `TriggeredByLimit`) governs when `seal_and_seed_successor` is permitted:

- `TriggeredByLimit`: sealing is allowed only after a mutating submission or thin
  command in the room encountered a budget refusal (`had_budget_refusal`), when
  `checked_budget_report()` reaches at least `BudgetWarningLevel::Critical90`
  (`>= 90%`), or when `BudgetLimit::Hard` is already exceeded; otherwise the room
  returns `SealNotAllowed`.
- `Anytime`: explicit administrative or host-initiated sealing is permitted at any
  point.

`seal_and_seed_successor` executes in strict crash-safe order so a predecessor
scope is NEVER sealed before its successor is durably seeded and snapshotted:

1. Persist `ScopePredecessorRecord` on `(successor_document_id, successor_scope_id)`
   (failing with `Rejected` if the target scope already holds changes, snapshots,
   a conflicting predecessor, or a seal, or in `MultiRoomWebSocketRelay` if the
   successor room is already `Ready` or `Loading`, while reserving a `Loading`
   slot guard across the seal operation so concurrent cold joins wait cleanly).
2. Deterministically derive the clean-genesis seed changes via
   `seed_successor_from_snapshot`, append them via `append_validated_batch`, and
   publish a generation-1 `SnapshotRecord` on the successor scope when none
   exists so cold joins and catch-up run in `O(1)` without replaying seed logs.
3. Persist `ScopeSealRecord` at `sealed_ingest_cursor` on the predecessor scope.
4. Seal the in-memory `DocumentRuntime` and install `lineage.seal`, refusing all
   subsequent mutations (`submit_changes*`, `execute_thin_command*`,
   `execute_thin_reapply_plan*`, `thin_undo*`, `thin_redo*`,
   `thin_close_undo_group*`) with `DocumentSealed` while keeping catch-up,
   thin reads, lineage queries, and outside-lock `spawn_blocking` reapply
   planning (`capture_sealed_reapply_context`) active.

On the successor room, thin sessions execute `CommandRequest::ExecuteReapplyPlan`
(`execute_thin_reapply_plan_deferred`) under `BudgetLimit::Hard`, staging multi-chunk
plans all-or-nothing on a candidate runtime clone and persisting the complete batch of
committed `ChangeRecord`s atomically via `append_validated_batch` before installing
staged state and aggregating `fanout_changes`, `patches`, `created`, final `change_id`,
and `UndoStack` state.
On `RelayRoom::recover`, durable `read_scope_lineage` is loaded (falling back to
`genesis_predecessor_link()` when recovering raw genesis seed changes) and any
stored `ScopeSealRecord` is verified and re-installed on the runtime.

## Room model

A room is an ephemeral coordination object keyed by `(document_id, scope_id)` or a document containing several scope actors.

Room loss MUST be recoverable from the durable provider. In-memory presence may be lost.

`collab-ws` exposes both a single-room service (`WebSocketRelay`, pinned to one
`(document_id, scope_id)` recovered at startup) and a single-process multi-room
router (`MultiRoomWebSocketRelay`, exposed on the CLI as
`arcanine-relay --multi-room [--max-rooms <N>]` with default `max_loaded_rooms = 256`).
In multi-room mode:

- initial `ClientHello` and `ClientOpen` frames are validated before touching the
  provider or room map so malformed or mismatched handshakes materialize zero
  phantom scopes;
- concurrent cold joins for the same `(document_id, scope_id)` coalesce onto one
  bounded blocking `RelayRoom::recover` call, and every loaded room shares one
  process-wide blocking-permit semaphore;
- when `max_loaded_rooms` is reached, idle quiescent rooms (zero active
  connections, zero registered sessions, and no in-flight snapshot write) are
  evicted and later re-recovered from the durable provider on demand, whereas if
  all loaded slots remain active, loading, or snapshotting, new cold joins
  receive a transient `BlockingCapacityExhausted` `Nack` plus `Close`.

## Append path

```text
receive batch
  → authenticate and authorize
  → validate canonical bytes and hashes
  → deduplicate / fork-check
  → resolve or queue dependencies
  → semantic validation in headless runtime
  → atomic idempotent provider append
  → update room runtime
  → emit Durable ack
  → fan out
```

Fan-out before persistence is prohibited for durable document changes.

## Thin-client command, undo, and read path

When a client opens a thin session (`ClientOpen` / `ServerOpen` in SPEC-007),
the room allocates a non-zero `ActorId` distinct from the relay's own recovery
actor, every actor recorded in the document's accepted causal clock, and every
other active thin session, and associates that `ActorId` with an isolated
in-memory `UndoStack`. Disconnecting or being dropped as a `SlowConsumer`
removes the thin session and discards its `UndoStack` without affecting durable
document state or other sessions.

Thin commands (`execute_thin_command`, `thin_undo`, and `thin_redo`) run against
the room's headless `DocumentRuntime` under the session's assigned `ActorId` and
isolated `UndoStack` using `BudgetLimit::Hard` (100% of the room budgets, rather
than the 99% `LocalReserve` of offline replicas) and the room's
`refuse_conflicting_definitions` policy. Persistence runs inside the staged
commit hook before the staged overlay, actor sequence, or undo-stack mutation is
installed: if validation, budget enforcement, or provider append fails, the
room's materialized state, actor clock, cursor, and per-session `UndoStack`
remain untouched. Thin reads (`thin_read` and `thin_registry_keys`) evaluate
canonical `read-query` and `registry-keys` views directly against the room's
materialized state without mutating history or state hashes.

## Presence path

Presence is rate-limited per session via a token bucket (default burst `16`,
refill `20/s`), replaceable per `(session_id, sequence)`, and scoped to socket
lifetime. Excess updates are dropped without disconnecting the session, and
presence MAY be broadcast before durable operations and MAY be dropped under
backpressure.

Presence payloads are validated separately and MUST NOT be passed into the durable runtime as component state.

## Catch-up synchronization

An active room serves `VersionSummary` catch-up requests (SPEC-007) without
holding the room mutex across provider reads or snapshot encoding: the room lock
is held only to capture an `O(1)` immutable `Snapshot`, the accepted causal
version, the current provider cursor and snapshot generation, and whether the
client's heads diverge at or below `room_actor_max`. Provider range reads,
stored-snapshot verification, live-snapshot fallback encoding, chunking to the
peer's `max_frame_bytes`, and `KernelStateHash` / `SnapshotBlobHash` computation
run on bounded blocking workers outside the room lock.

## Scaling

The initial implementation MAY use sticky routing by document. The protocol MUST not require all documents to share a global sequencer.

Two relay instances MUST NOT independently accept conflicting changes for the same actor clock without the provider enforcing deterministic uniqueness. Hosted deployments SHOULD use one logical writer lease per active document room or database constraints plus fork recovery.

## Snapshots and deferred hashing

Embedded-only `ChangeBatch` submissions (`submit_changes_deferred` when no thin
sessions are open) skip projection patch diffing and `KernelStateHash` CBOR
serialization completely. When one or more thin sessions are open, the room
captures an `O(1)` immutable `Snapshot` inside the room lock and computes
`KernelStateHash` and `patch-list` v1 encoding outside the room lock before
fanning out `PatchPush`.

When `snapshot_every_changes` is reached and no snapshot write is already in
flight, the room captures a `PendingSnapshotWrite` (`O(1)` `Snapshot` plus
`RebuildBaseHandle`) inside the room lock and persists it asynchronously on a
background blocking task via provider compare-and-swap. Upon completion, the
room calls `complete_snapshot_write`, advancing `snapshot_generation` on a won
CAS and compacting only the snapshot-covered prefix of accepted history
(`compact_accepted_up_to` / `compact_history_up_to`) while preserving all changes
accepted concurrently while the snapshot write was in flight. A lost CAS or
failed snapshot write MUST NOT block or roll back normal change ingestion.

## Abuse controls

- pre-buffered WebSocket message/frame ceilings (`websocket_config`) and minimum
  peer `max_frame_bytes` (`512` bytes);
- handshake deadlines, periodic `Ping` heartbeats, and idle-session eviction;
- byte- and frame-bounded per-session outbound queues with RAII byte leases;
- sanitized wire `Nack` diagnostics with zero raw internal `Debug`, path, or SQL
  leakage;
- frame and batch size limits;
- dependency fan-out and frontier limits;
- operations per change limits;
- scope subscription limits;
- per-session presence token-bucket rate limits;
- decompression ratio limits;
- pending dependency quotas;
- malformed-change quarantine;
- repeated actor-fork suspension;
- schema and component nesting limits.
