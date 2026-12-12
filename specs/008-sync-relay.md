# SPEC-008: Sync Relay

Status: Accepted (core relay, durable rooms, catch-up, thin-client API, and SPEC-013 v1 Room Ticket authentication & per-operation authorization implemented in `collab-ws` / `arca9-relay`)
Depends on: SPEC-007, SPEC-009, SPEC-013

> Implementation status: `collab-ws` and `arca9-relay` implement core room
> durability, catch-up, thin-client APIs, `SPEC-013` v1 Room Ticket JWT
> authentication (dual WebSocket upgrade carriers), pre-room-materialization
> scope binding, per-operation authorization (`read`, `write`, `comment`,
> `seal`, `presence`, `structural`), `ADR-0029` host ergonomics (conditional
> writes, bulk/streamed reads, chunked large writes, monotonic `UndoMark`,
> budget telemetry, `SuccessorIdMap`, and actor reuse/`ServiceWriter`),
> `ADR-0030` per-scope cursor change feeds, named pinned checkpoints, off-room
> as-of reads, and checkpoint-seeded restore sealing, and
> `ADR-0031` production operations (health/readiness probes, isolated
> `--ops-bind` Prometheus metrics, graceful `SIGTERM`/`SIGINT` drain, fenced
> room ownership leases, and admin scope purge). Unauthenticated mode remains
> an opt-in local/dev default only when neither `--require-auth` nor any auth
> verification key source is configured; TLS termination is handled by a
> reverse proxy or ingress. See [`specs/013-security-authz.md`](013-security-authz.md),
> [`adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md`](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md),
> [`adrs/0030-change-feed-and-pinned-checkpoints.md`](../adrs/0030-change-feed-and-pinned-checkpoints.md),
> [`adrs/0031-relay-and-provider-production-operations.md`](../adrs/0031-relay-and-provider-production-operations.md),
> [`docs/auth-room-tickets.md`](../docs/auth-room-tickets.md), and the README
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

## Sealed documents and clean-genesis successors (ADR-0026, ADR-0030)

`RelayRoomConfig::seal_policy` (`arca9-relay --seal-policy triggered|anytime`,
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
3. Persist `ScopeSealRecord` at `sealed_ingest_cursor` on the predecessor scope,
   including the canonical CBOR `successor_id_map` (`components`, `texts`,
   `comments`, `seed_text_runs`, [ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md)
   Addition A).
4. Seal the in-memory `DocumentRuntime` and install `lineage.seal`, refusing all
   subsequent mutations (`submit_changes*`, `submit_conditional_changes*`,
   `submit_change_group*`, `execute_thin_command*`, `execute_thin_bulk_command*`,
   `execute_thin_reapply_plan*`, `thin_undo*`, `thin_redo*`, `thin_undo_mark*`,
   `thin_undo_to_mark*`, `thin_close_undo_group*`) with `DocumentSealed` while
   keeping catch-up, thin reads, lineage queries (optionally carrying
   `successor_id_map` when fitting `effective_peer_max`),
   `SuccessorIdMapRequest` (`43`) -> `SuccessorIdMapResponse` (`44`) / streamed
   fallback, and outside-lock `spawn_blocking` reapply planning
   (`capture_sealed_reapply_context`) active.

On the successor room, thin sessions execute `CommandRequest::ExecuteReapplyPlan`
(`execute_thin_reapply_plan_deferred`) under `BudgetLimit::Hard`, staging multi-chunk
plans all-or-nothing on a candidate runtime clone and persisting the complete batch of
committed `ChangeRecord`s atomically via `append_validated_batch` before installing
staged state and aggregating `fanout_changes`, `patches`, `created`, final `change_id`,
and `UndoStack` state.
On `RelayRoom::recover`, durable `read_scope_lineage` is loaded (falling back to
`genesis_predecessor_link()` when recovering raw genesis seed changes) and any
stored `ScopeSealRecord` is verified and re-installed on the runtime.

Under [`ADR-0030`](../adrs/0030-change-feed-and-pinned-checkpoints.md),
`SealFromCheckpointRequest` (tag `41`, executed via
`RelayRoom::seal_from_checkpoint_outcome`) extends this exact crash-safe flow to
named pinned checkpoints:

- Permitted regardless of `RelayRoomConfig::seal_policy` (`TriggeredByLimit`
  does not block checkpoint-seeded restore); requires `SPEC-013` `seal`
  permission, `successor_document_id == ticket.document_id`, and
  `successor_scope_id != current scope_id`.
- Loads and verifies the pinned checkpoint's `SnapshotRecord`, seeds the empty
  successor scope via `seed_successor_from_snapshot_with_restore_metadata`
  (carrying forward `scope_policy` op `132` and embedding
  `arcanine.checkpoint-restore.v1` in genesis `ChangeMetadata.extension`),
  persists `ScopeSealRecord` with `successor_id_map` and
  `seal_reason = SealReason::CheckpointRestore { checkpoint_id, restored_state_hash }`
  fenced by the room's active lease, replies with `ScopeLineage`, and broadcasts
  `ScopeLineage` to all connected embedded, thin, and feed-subscribed sessions.
- Any subsequent `PlanReapplyRequest` (`24`) targeting a scope whose
  `ScopeSealRecord.seal_reason` is `SealReason::CheckpointRestore` MUST be
  refused with `Nack("PolicyRefused", "reason=checkpoint_restore_blocks_reapply")`
  so offline pre-restore changes never silently merge over a restored version.

## Room model

A room is an ephemeral coordination object keyed by `(document_id, scope_id)` or a document containing several scope actors.

Room loss MUST be recoverable from the durable provider. In-memory presence may be lost.

`collab-ws` exposes both a single-room service (`WebSocketRelay`, pinned to one
`(document_id, scope_id)` recovered at startup) and a single-process multi-room
router (`MultiRoomWebSocketRelay`, exposed on the CLI as
`arca9-relay --multi-room [--max-rooms <N>]` with default `max_loaded_rooms = 256`).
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

## Thin-client command, undo, and read path (ADR-0029)

When a client opens a thin session (`ClientOpen` / `ServerOpen` in SPEC-007),
the room assigns the session's `ActorId` according to optional `client-open-options`:

- **Default ephemeral `SessionActor` (`options` absent or `device_id` omitted, `actor_mode = 0`):**
  allocates a fresh non-zero `ActorId` distinct from the relay's own recovery
  actor, every actor recorded in the document's accepted causal clock, and every
  other active thin session, paired with an isolated in-memory `UndoStack`.
- **Device-slot reuse (`device_id` present, `actor_mode = 0`):** under exclusive
  room serialization and `ADR-0031` single-room leases, assigns the lowest
  unused concurrent slot `k = 0, 1, ...` for `(ticket.sub, device_id)` (deriving
  a deterministic per-scope `ActorId`), holds slot `k` exclusively for the
  socket lifetime with an isolated `UndoStack`, and releases slot `k` on
  disconnect so subsequent sessions reuse slot `0` with zero `ActorFork`.
- **Room-managed `ServiceWriter` (`actor_mode = 1`):** routes stateless
  non-undoable commands through a single deterministic room-managed
  `ServiceWriter` `ActorId` serialized under `room.write_owned()`, avoiding
  per-write actor growth while refusing `Undo`, `Redo`, `CloseUndoGroup`,
  `CreateUndoMark`, and `UndoToMark` with `Nack("Rejected")`.

Disconnecting or being dropped as a `SlowConsumer` removes the thin session,
releases any held `device_id` slot, and discards its `UndoStack` without
affecting durable document state or other sessions.

Thin commands (`execute_thin_command`, `execute_thin_bulk_command`,
`thin_undo`, `thin_redo`, `thin_undo_to_mark`) run against the room's headless
`DocumentRuntime` under the session's assigned `ActorId` and isolated
`UndoStack` using `BudgetLimit::Hard` (100% of the room budgets, rather than
the 99% `LocalReserve` of offline replicas) and the room's
`refuse_conflicting_definitions` policy:

- **Conditional writes (Item 4):** `host-command` tag `20` on thin
  `CommandRequest` (and `ConditionalChangeBatch` tag `26` on embedded sessions)
  evaluates all `1..=64` preconditions atomically under `room.write_owned()`
  before lowering or provider append, returning non-terminal
  `Nack("PreconditionFailed", "<sanitized reason>")` with zero state mutation on
  mismatch.
- **Staged large writes (Item 7):** `BulkCommandStart`/`Chunk`/`Commit`
  (tags `33..=35`) verifies `total_bytes` and `sha256` and commits through
  `transact_chunked_gated` in one atomic provider batch (`append_validated_batch_fenced`),
  emitting one `CommandResponse`, one `PatchPush` (all chunk `change_ids`), and
  chunked `ChangeBatch` fan-out. Embedded `ChangeGroupStart`/`Chunk`/`Commit`
  (tags `36..=38`) similarly persists all validated changes atomically in one
  provider batch.
- **Monotonic undo marks (Item 10):** `CommandRequest [5]` (`CreateUndoMark`)
  and `[6, mark_id]` (`UndoToMark`) operate on the session's `UndoStack` and
  answer with `UndoMarkResponse` (tag `42`), returning `Nack("Rejected")` with
  sanitized `reason=undo_mark_evicted` / `reason=undo_mark_stale` on invalid
  marks.
- **Off-lock bulk, streamed, and as-of reads (Items 6, 8 & 9):** Thin reads (`thin_read`
  for `read-query` tags `1..=15`, `thin_registry_keys` for `[1]`, and
  `thin_budget_report` for `[2]`) capture an `O(1)` immutable `Snapshot` handle
  under a brief shared room lock and evaluate/encode canonical views off-lock on
  a bounded blocking worker, while `ReadRequest [3, checkpoint_id, query_bytes]`
  (`read_as_of_checkpoint`, `ADR-0030`) loads and verifies the pinned checkpoint
  snapshot completely off-room on a blocking worker without acquiring the room
  write lock or mutating live state. Both reply with `ReadResponse` (tag `19`)
  when `<= effective_peer_max` or stream `ReadStreamStart`/`ReadStreamChunk`
  (tags `31..=32`) up to `64 MiB`.

Persistence runs inside the staged commit hook before the staged overlay, actor
sequence, or undo-stack mutation is installed: if validation, preconditions,
budget enforcement, or provider append fails, the room's materialized state,
actor clock, cursor, and per-session `UndoStack` remain untouched.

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

## Per-scope change feed and named checkpoints (ADR-0030)

Active rooms serve the authenticated per-scope cursor change feed (`FeedSubscribe`
`27`, `FeedBatch` `28`, `FeedCursorExpired` `29`, `FeedUnsubscribe` `30`) and
named pinned checkpoints (`CheckpointRequest` `39`, `CheckpointResponse` `40`,
`SealFromCheckpointRequest` `41`, `ReadRequest [3]`):

- **Change feed handoff & pruning coordination:** On `FeedSubscribe` (`read`
  permission, `max_batch_changes` in `1..=1024`), the relay checks
  `provider.pruned_through_cursor(doc, scope)` and immediately emits
  `FeedCursorExpired` without registering a subscription if
  `after_cursor < pruned_through_cursor`. Otherwise it registers the subscriber
  before capturing `live_from = room.recovered_cursor()`, streams historical
  pages from `provider.load_after_cursor` off-lock (`<= effective_peer_max` per
  `FeedBatch`, handling mid-replay `CursorPruned` via `FeedCursorExpired`),
  emits the `caught_up = true` boundary, and pushes live `FeedBatch` frames on
  every durable commit strictly deduplicated by `ingest_cursor > last_sent_cursor`.
  `FeedBatch` uses durable-class backpressure (`SlowConsumer` + `Close`), and
  `FeedUnsubscribe` (`30`) removes the subscription idempotently and echoes
  `FeedUnsubscribe` (`30`) without closing the socket. When a scope is already
  sealed at `FeedSubscribe` time, the relay emits an unsolicited `ScopeLineage`
  (`request_id: null`, with inline `successor_id_map` when fitting
  `effective_peer_max`) immediately after replay drains (`caught_up = true`).
- **Named checkpoints:** `CreateCheckpoint` (`[0, label]`, `label <= 256` UTF-8
  bytes, `seal` perm) runs under `room.write_owned()` with active
  lease fencing, reusing the latest snapshot generation if it already covers
  `recovered_cursor` with matching `state_hash` or persisting a fresh CAS
  snapshot and pinning it via `create_checkpoint_fenced`. `ListCheckpoints`
  (`[1]`, `read` perm) executes off-lock; `DeleteCheckpoint` (`[2,
  checkpoint_id]`, `seal` perm) unpins via `delete_checkpoint_fenced`.
- **Off-room as-of reads:** `ReadRequest [3, checkpoint_id, query_bytes]`
  executes `collab_relay::read_as_of_checkpoint` off-room in `spawn_blocking`,
  evaluating any canonical `read-query` (`1..=15`) on an ephemeral
  `DocumentRuntime::from_snapshot` and mapping missing checkpoints to
  non-closing `Nack("CheckpointNotFound", ...)`.

## Scaling and fenced room ownership leases (ADR-0031)

The initial implementation MAY use sticky routing by `(document_id, scope_id)`. The protocol MUST not require all documents to share a global sequencer.

Two relay instances MUST NOT independently accept conflicting changes or publish stale snapshots for the same active `(document_id, scope_id)` room. Under [`ADR-0031`](../adrs/0031-relay-and-provider-production-operations.md) (Item 14f), hosted multi-instance and rolling-deploy deployments enforce single-writer ownership through provider-backed fenced room leases (`arca_room_leases`, see [`SPEC-009`](009-storage-provider-contract.md)):

- **Process identity & clock authority:** Each relay boot generates a fresh random 16-byte `RoomLeaseOwnerId`. On PostgreSQL, all TTL expiration and renewal calculations use database `now()` with zero session-scoped advisory locks, preserving full compatibility with Supavisor and PgBouncer transaction pooling (port `6543`).
- **Pre-recovery acquisition & rolling-deploy handoff:** Before `RelayRoom::recover` runs, the relay calls `acquire_room_lease(doc, scope, owner_id, ttl_secs)` (default `--room-lease-ttl-secs 15`). If `ProviderError::LeaseHeld` is returned because another pod currently holds the lease, the relay retries briefly for up to `2 s` to absorb a rolling-deploy peer releasing its lease during graceful drain; if still held, the handshake fails with transient `Nack("BlockingCapacityExhausted")` + `Close` so the client reconnects to the owning pod.
- **Batched renewal & self-fencing:** A background renewal loop renews all loaded rooms every `ttl / 3` (`5 s` by default) in a single batched `renew_room_leases` round-trip (`UPDATE ... FROM UNNEST(...) RETURNING`). Any loaded room absent from `RETURNING` is immediately self-fenced: active sessions receive protocol `Close` + WebSocket `1001` (`Going Away`), and the room is evicted from memory.
- **Zero-extra-RTT write fencing:** Every room mutation (`append_validated_batch_fenced`, `compare_and_swap_snapshot_fenced`, `seal_scope_fenced`, `record_scope_predecessor_fenced`, `create_checkpoint_fenced`, `delete_checkpoint_fenced`) passes the room's active `RoomLease`. If the provider rolls back with `ProviderError::LeaseLost`, the relay sends `Nack("ProviderUnavailable")` + `Close` and immediately evicts the room.
- **Release & defaults:** Idle room eviction and graceful shutdown call `release_room_lease`, setting `leased_until = '-infinity'` so `fencing_generation` remains strictly monotonic across handoffs. Room leases are enabled by default on `--provider postgres`, with `--no-room-leases` available as an explicit opt-out. Multi-pod deployments still require sticky routing by `(document_id, scope_id)` for active traffic (leases guarantee safety during rolling deploys and routing blips, not multi-master pub/sub).

## Health probes, isolated ops/metrics, and container healthcheck (ADR-0031)

- **HTTP/WebSocket demux on `--bind`:** Incoming TCP connections peek/read at most `16 KiB` of HTTP/1.1 headers (bounded by `handshake_timeout`) before invoking WebSocket upgrade handling:
  - Requests carrying `Upgrade: websocket` are wrapped with their buffered prefix (`PrefixedStream`) and forwarded unmodified to `accept_ws_with_auth`.
  - Non-WebSocket `GET`/`HEAD /healthz` returns `200 OK` (`{"status":"ok"}`) and stays `200 OK` while draining so orchestrators do not send early `SIGKILL`.
  - Non-WebSocket `GET`/`HEAD /readyz` returns `503 Service Unavailable` (`{"status":"draining"}`) while draining; otherwise it executes a single-flight coalesced `provider.health_check()` with a `1 s` TTL cache and `2 s` timeout, returning `200 OK` (`{"status":"ok"}`) or `503 Service Unavailable` (`{"status":"unhealthy"}`) with zero raw SQL errors, OS errors, or tenant data.
  - All other non-WebSocket paths on `--bind` return `404 Not Found`. `/metrics` and `/admin/*` MUST NEVER be served on `--bind`.
- **Isolated `--ops-bind <ADDR>` (default disabled):** Serves `/healthz`, `/readyz`, and tenant-free, low-cardinality Prometheus text `/metrics` (`arca9_relay_up`, `arca9_relay_draining`, `arca9_relay_rooms_loaded`, `arca9_relay_sessions_active{mode}`, `arca9_relay_blocking_permits_available`, `arca9_relay_provider_health_ok`, `arca9_relay_ws_upgrades_total{outcome}`, `arca9_relay_commits_total{kind,outcome}`, `arca9_relay_nacks_total{code}`, `arca9_relay_snapshots_total{outcome}`, `arca9_relay_lease_renewals_total{outcome}`). Optional `--ops-bearer-token-env <ENV>` enforces constant-time bearer authentication and fails closed on startup if the variable is unset or empty.
- **Built-in `healthcheck` subcommand:** `arca9-relay healthcheck --url <HTTP_URL>` performs a stdlib TCP HTTP/1.1 probe (exit `0` on `2xx`, non-zero otherwise), powering [`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay)'s `HEALTHCHECK` without installing `curl` or `wget`.

## Graceful shutdown on `SIGTERM` / `SIGINT` (ADR-0031)

`arca9-relay` handles `SIGTERM` (Unix) and `SIGINT` bounded by `--shutdown-timeout-secs` (default `15`) and `--shutdown-flush-snapshots` (default `false`):

1. Flip `draining = true`: `/readyz` returns `503 {"status":"draining"}`, new WebSocket upgrades on `--bind` return HTTP `503` with `Retry-After: 1`, and `/healthz` continues returning `200 OK`.
2. Evict idle quiescent rooms immediately and release their room leases.
3. Stop reading new frames on active sessions and await already-spawned non-cancellable `commit_task`s so in-flight durable `Ack` and `CommandResponse` frames complete.
4. Send protocol `Close` (`FrameType::Close`, tag `13`) and WebSocket close code `1001` (`Going Away`) so clients with `autoReconnect` reconnect cleanly.
5. Await all tracked `spawn_background_snapshot` tasks (and optional dirty-room snapshot flushes when `--shutdown-flush-snapshots` is enabled, bounded by the shutdown deadline).
6. Release all remaining room leases (`leased_until = '-infinity'`).
7. Drop the provider handle (releasing filesystem locks or closing the PostgreSQL pool) and exit `0` on clean drain or `1` if `--shutdown-timeout-secs` expires.

## Administrative scope purge coordination (ADR-0031)

Scope purge is strictly an administrative lifecycle operation and MUST NEVER be exposed as a `sync-protocol-frame` message or authorized by Room Tickets:

- **Online admin route (on `--ops-bind` ONLY):** `DELETE /admin/v1/scopes/{doc_hex}/{scope_hex}[?mode=tombstone|hard-delete]` (default `tombstone`). Requires explicit `--admin-token-env <ENV>` verified with constant-time bearer token comparison and fails closed when unset.
- **Offline CLI:** `arca9-relay purge-scope --document-id <HEX> --scope-id <HEX> [--mode tombstone|hard-delete] [--force]`, refusing to purge while `provider.has_active_room_lease(doc, scope)` is `true` unless `--force` is supplied.
- **Live-room coordination:** On a live relay, purge reserves `(document_id, scope_id)` in a `Purging` room-table state, awaits all in-flight `commit_task` and `spawn_background_snapshot` tasks so nothing can re-insert rows after deletion, evicts connected sessions with terminal `Nack("Forbidden", "scope has been purged")` + `Close` + WebSocket `1008` (`Policy Violation`), and then invokes `provider.purge_scope(doc, scope, mode)`. Subsequent recovery or write attempts against a tombstoned scope fail with `ProviderError::ScopePurged`, which the relay maps to terminal `Nack("Forbidden")`.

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
