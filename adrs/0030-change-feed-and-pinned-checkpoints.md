# ADR-0030: Per-Scope Protocol Change Feed, Named Pinned Checkpoints, As-Of Reads, and Checkpoint-Seeded Restore

Status: Accepted
Accepted: 2026-12-05 (owner approval of Wave 4 Group 2B capabilities)
Date: 2026-12-05
Owners: Wave 4 Change Feed and Named Pinned Checkpoints (Group 2B: Items 5, 9 + Addition A)
Amends: [ADR-0021](./0021-single-current-contract-before-first-release.md) (single current contract, in place), [ADR-0026](./0026-sealed-documents-and-successors.md) (checkpoint-seeded restore sealing, `SealReason::CheckpointRestore`, `arcanine.checkpoint-restore.v1` genesis metadata, and `PolicyRefused` reapply gating), [ADR-0029](./0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md) (reusing `ReadStreamStart`/`ReadStreamChunk`, `SuccessorIdMap`, and `ScopeLineage` inline delivery), [ADR-0031](./0031-relay-and-provider-production-operations.md) (`arca_checkpoints` schema qualification, `purge_scope` FK delete order, `KeepLatest(N)` pinned-snapshot exclusion, and `pruned_through_cursor` coordination), [SPEC-007](../specs/007-sync-protocol.md), [SPEC-008](../specs/008-sync-relay.md), [SPEC-009](../specs/009-storage-provider-contract.md), [SPEC-011](../specs/011-snapshots-compaction.md), [SPEC-013](../specs/013-security-authz.md).

## Context

Production hosts building search indexers, audit pipelines, webhooks, version histories, point-in-time previews, and safe document restores over ArcaNine face two distinct architectural gaps that cannot be bridged safely through direct database inspection or ordinary CRDT writes:

1. **Host change observation and replayable cursor feeds (Item 5):**
   - Previously, `sync-protocol-frame@4` carried no server-side cursor subscription frame, thin sessions (`SPEC-007`) could not resume durable commit streams across socket reconnects, and `load_after_cursor` existed only as an internal recovery helper on `DurableDocumentStore` (`SPEC-009`).
   - Documenting PostgreSQL's internal `arca_changes` table as a public host SQL contract is explicitly **rejected** for five independent correctness and security reasons:
     1. **Violates provider-agnosticism ([ADR-0002](./0002-provider-agnostic-storage.md), [SPEC-009](../specs/009-storage-provider-contract.md)):** Hosts must remain decoupled from internal storage layouts across `MemoryProvider`, `FileSystemProvider`, and `PostgresProvider`.
     2. **Collides with Item 14d schema isolation ([ADR-0031](./0031-relay-and-provider-production-operations.md)) and database credential boundaries ([SPEC-013](../specs/013-security-authz.md)):** Production deployments isolate provider tables inside an explicit `--postgres-schema` under a dedicated least-privilege relay database role; host services must interact through authenticated relay endpoints, never shared provider credentials.
     3. **Collides with Item 14e snapshot-bounded `arca_changes` pruning ([ADR-0031](./0031-relay-and-provider-production-operations.md)):** Snapshot-bounded pruning deletes rows at or below `arca_scope_compaction.pruned_through_cursor`; raw SQL readers silently skip pruned prefixes with no typed expiration signal.
     4. **PostgreSQL `BIGSERIAL` cross-scope commit visibility trap:** `ingest_cursor` is serialized strictly per `(document_id, scope_id)` via `pg_advisory_xact_lock`, never globally across scopes. Concurrent transactions on distinct scopes allocate `BIGSERIAL` values before commit and commit out of order; a global `WHERE ingest_cursor > $cursor` SQL poller advances past a faster higher-numbered commit and **permanently skips** slower lower-numbered commits that become visible immediately afterward.
     5. **Bypasses `SPEC-013` Room Ticket authorization and exposes opaque internal bytes:** `arca_changes.canonical_bytes` is opaque `change-body@2` CBOR, and direct SQL polling bypasses Room Ticket JWT verification, scope binding, and per-operation `read` permission checks.

2. **Named pinned checkpoints, as-of reads, and offline-safe document restore (Item 9):**
   - Previously, `DurableDocumentStore` exposed only `read_latest_snapshot` and `latest_snapshot_generation`, `SnapshotRetention::KeepLatest(2)` pruned older snapshot generations unconditionally, and no mechanism existed to name/pin historical snapshots or evaluate `read-query` requests against a historical snapshot without mutating live room state.
   - Restoring a collaborative document to an earlier version by issuing ordinary overwrite commands inside the same `(document_id, scope_id)` is unsafe in a CRDT: any offline device that authored edits prior to the restore will reconnect later and **merge its pre-restore edits on top of the restored document**.
   - [ADR-0026](./0026-sealed-documents-and-successors.md)'s `seed_successor_from_snapshot` already accepts any validated canonical `Snapshot` and seals the predecessor scope cleanly, while [ADR-0029](./0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md) Addition A already persists and serves canonical `SuccessorIdMap` (`components`, `texts`, `comments`, `seed_text_runs`) on `ScopeLineage` and `SuccessorIdMapRequest`/`SuccessorIdMapResponse` (`43..=44`). Extending this mechanism to pinned checkpoints yields offline-safe, auditable restores with zero changes to canonical state or snapshot formats.

Both capabilities complete the contiguous `sync-protocol-frame@4` tag space (`1..=44`, activating reserved tags `27..=30` and `39..=41` plus `ReadRequest` kind `[3]`) **without modifying any frozen durable or ABI contract**: `change-body@2`, `canonical-state@4`, `snapshot-blob@4`, `schemas/component-registry-official.json` (currently pinned at SHA-256 `3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282` following [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 2; unchanged by this ADR), `hash_domains`, and `native-abi` `1.2` (`arcanine_ffi.h`) remain 100% unchanged by this ADR.

## Decision

The single pre-1.0 contract is extended additively in place per [ADR-0021](./0021-single-current-contract-before-first-release.md) decision 5. All wire rules are registered in [`schemas/wire-protocol.cddl`](../schemas/wire-protocol.cddl) and [`schemas/contract-versions.json`](../schemas/contract-versions.json) (and its byte-identical vendored mirror [`runtime/crates/collab-snapshot/schemas/contract-versions.json`](../runtime/crates/collab-snapshot/schemas/contract-versions.json)).

---

### 1. Per-Scope Protocol Change Feed (Item 5 — `sync-protocol-frame@4` tags `27..=30`)

#### 1.1 Wire grammar (`schemas/wire-protocol.cddl`)

```cddl
; 0 = Changes (includes canonical change-body@2 CBOR bytes), 1 = MetadataOnly (canonical-bytes is null).
feed-mode = 0 / 1
feed-entry = [
  ingest-cursor: uint,
  change-id,
  actor-id,
  actor-sequence,
  transaction-id,
  canonical-bytes: (bstr / null)
]
feed-subscribe-frame = frame-envelope<27, [
  after-cursor: (uint / null),
  mode: feed-mode,
  max-batch-changes: 1..1024
]>
feed-batch-frame = frame-envelope<28, [
  entries: [* feed-entry],
  next-cursor: uint,
  caught-up: bool,
  kernel-state-hash
]>
feed-cursor-expired-frame = frame-envelope<29, [
  pruned-through-cursor: uint,
  latest-cursor: uint,
  kernel-state-hash
]>
feed-unsubscribe-frame = frame-envelope<30, null>
```

#### 1.2 Authorization, session compatibility, and framing rules

1. **Session compatibility & permissions:** `FeedSubscribe` (`27`) and `FeedUnsubscribe` (`30`) are valid on BOTH joined embedded (`ClientHello`) and thin (`ClientOpen`) sessions with matching `(session_id, document_id, scope_id)`, a non-null `request_id`, and `SPEC-013` `read` permission (checked with mid-session `exp` validation).
   - Null `request_id` on `FeedSubscribe` or `FeedUnsubscribe`, or client-sent `FeedBatch` (`28`) / `FeedCursorExpired` (`29`), receives non-closing `Nack("UnexpectedFrame")`.
   - `max_batch_changes == 0` or `> 1024` receives non-closing `Nack("InvalidFrame", "reason=invalid_feed_batch_size;")` (and is also rejected by the closed-world CDDL grammar `1..1024`).
   - `FeedMode::Changes` (`0`) populates `feed-entry.canonical-bytes` with the exact canonical `change-body@2` bytes of each accepted change; `FeedMode::MetadataOnly` (`1`) sets `canonical-bytes` to `null` while still delivering `(ingest-cursor, change-id, actor-id, actor-sequence, transaction-id)`.
2. **Pruning watermark and ahead-of-tip coordination (`ADR-0031` Item 14e):**
   - When `after_cursor` is `Some(c)` (including `0`), the relay queries `provider.pruned_through_cursor(doc, scope)`.
   - If `pruned_through_cursor > 0 && c < pruned_through_cursor`, OR if `c > latest_cursor` (re-checked under the room read lock when `c > live_from` so concurrent commits never trigger a false expiration), the relay MUST NOT leave a dangling subscription or return a misleading empty `caught_up = true` batch at `c`; it removes the subscription and replies immediately with `FeedCursorExpired` (`29`, echoing `request_id`, carrying `[pruned_through_cursor, latest_cursor, kernel_state_hash]`) so the host resynchronizes cleanly via [ADR-0029](./0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md) Item 6 `DocumentRead` and restarts its feed from `latest_cursor` (or `null`). Subscribing with `after_cursor = Some(0)` on an empty scope (`latest_cursor = 0`) remains valid and returns `FeedBatch { entries: [], next_cursor: 0, caught_up: true }`.
   - If `ProviderError::CursorPruned` occurs mid-replay (e.g., due to concurrent pruning), the relay removes the subscription and emits `FeedCursorExpired` (`request_id` echoed).
3. **Race-free replay-to-live handoff:**
   - **Live-only start (`after_cursor = null`):** The relay registers the session's feed subscription at `live_from = room.recovered_cursor()`, emits an immediate `FeedBatch` (`28`, echoing `request_id`, `entries = []`, `next_cursor = live_from`, `caught_up = true`, current `kernel_state_hash`), and pushes live `FeedBatch` frames (`request_id: null`, `caught_up = true`) for every subsequent durable append.
   - **Historical replay + live handoff (`after_cursor = Some(c)`):**
     1. Register the session's feed subscription (recording `mode`, `max_batch_changes`, and live buffer/deduplication state `last_sent_cursor`) BEFORE capturing `live_from = room.recovered_cursor()` so commits arriving during replay can never fall into a gap between replay and live fan-out.
     2. Stream historical pages from `provider.load_after_cursor` up to `live_from` in strictly ascending `ingest_cursor` order, splitting batches so every `FeedBatch` frame carries at most `max_batch_changes` entries and stays strictly `<= effective_peer_max` bytes (emitting `Nack("LimitExceeded")` if an individual entry exceeds `effective_peer_max`). Intermediate historical pages carry `request_id` echoed and `caught_up = false`.
     3. Once replay reaches `live_from` (including when no entries exist after `c`), emit a `FeedBatch` carrying `caught_up = true` (echoing `request_id`, `next_cursor = max(c, last_replayed_cursor)` or `live_from` when already current) and drain any buffered live entries strictly satisfying `entry.ingest_cursor > last_sent_cursor`.
     4. For every subsequent durable commit in the room (`ChangeBatch`, `ConditionalChangeBatch`, `ChangeGroupCommit`, `CommandRequest`, `BulkCommandCommit`, `Undo`, `Redo`, `UndoToMark`), push live `FeedBatch` frames (`request_id: null`, `caught_up = true`, `next_cursor = last_entry.ingest_cursor`, post-commit `kernel_state_hash`) strictly deduplicated by `ingest_cursor > last_sent_cursor`.
   - Sending a new `FeedSubscribe` on a socket that already holds an active feed subscription cleanly replaces the prior subscription.
4. **`FeedUnsubscribe` (`30`) acknowledgement barrier:**
   - Sending `FeedUnsubscribe` (`30`, `payload = null`, non-null `request_id`) removes the socket's active feed subscription (idempotent when no subscription is active) without closing the socket and replies with `FeedUnsubscribe` (`30`, `payload = null`, echoing `request_id`).
   - Because WebSocket delivery is FIFO-ordered, receiving the echoed `FeedUnsubscribe` guarantees that no subsequent `FeedBatch` frames for the ended subscription will arrive on that socket.
5. **Backpressure and scope-lineage continuity:**
   - `FeedBatch` belongs to the durable backpressure class (`SPEC-007`): if a feed subscriber's bounded outbound queue overflows, the relay evicts the session with `Nack("SlowConsumer")` + `Close`, and the host reconnects from its last durably persisted `(document_id, scope_id, last_ingest_cursor)` (processing entries idempotently by `change_id`).
   - When a scope seals (`SealRequest` `21` or `SealFromCheckpointRequest` `41`), unsolicited `ScopeLineage` (`23`) pushes continue reaching feed-subscribed sockets so hosts observe `active_scope_id` transitions and subscribe to the successor scope cleanly. When a subscriber connects via `FeedSubscribe` (`after_cursor = null` or `Some(c)`) to a scope that is ALREADY sealed, immediately after historical replay drains (`caught_up = true`) the relay emits an unsolicited `ScopeLineage` (`23`, `request_id: null`, attaching inline `successor_id_map` whenever the encoded frame fits within `effective_peer_max`) so reconnecting feed consumers observe the seal and successor target without an extra round-trip.

---

### 2. Named Pinned Checkpoints, As-Of Reads, and Checkpoint-Seeded Restore (Item 9 — tags `39..=41` + `ReadRequest [3]`)

#### 2.1 Wire grammar (`schemas/wire-protocol.cddl`)

```cddl
checkpoint-id = id16

; Added to read-request-payload (frame tag 18):
;   / [3, checkpoint-id, query-bytes: bstr]   ; AsOfRead

checkpoint-metadata = [
  checkpoint-id,
  snapshot-generation: uint,
  kernel-state-hash,
  ingest-cursor: uint,
  label: tstr,
  created-by: (tstr / null),
  created-at-unix-secs: uint
]

; 0 = CreateCheckpoint, 1 = ListCheckpoints, 2 = DeleteCheckpoint
checkpoint-request-payload =
    [0, label: tstr]
  / [1]
  / [2, checkpoint-id]
checkpoint-request-frame = frame-envelope<39, checkpoint-request-payload>

checkpoint-response-payload =
    [0, checkpoint-metadata]
  / [1, [* checkpoint-metadata]]
  / [2, checkpoint-id, deleted: bool]
checkpoint-response-frame = frame-envelope<40, checkpoint-response-payload>

seal-from-checkpoint-request-frame = frame-envelope<41, [
  checkpoint-id,
  successor-document-id: document-id,
  successor-scope-id: scope-id
]>
```

#### 2.2 Durable provider contract (`SPEC-009` & `ADR-0031`)

1. **Data model:**
   - `CheckpointId([u8; 16])` (random non-zero 16-byte identifier assigned on creation).
   - `CheckpointRecord { document_id, scope_id, checkpoint_id, snapshot_generation, state_hash, ingest_cursor, label, created_by, created_at_unix_secs }`.
   - `SealReason`:
     - `LimitOrCompaction` (default; existing `ADR-0026` seals);
     - `CheckpointRestore { checkpoint_id: CheckpointId, restored_state_hash: KernelStateHash }`.
   - `ScopeSealRecord` gains `seal_reason: SealReason` (defaulting to `LimitOrCompaction` for legacy records).
   - `ProviderError` gains `CheckpointNotFound { document_id, scope_id, checkpoint_id }`.
2. **PostgreSQL schema-qualified DDL (`ADR-0031` Item 14d):**
   - Add the ninth provider table `arca_checkpoints` statically qualified as `"<schema>"."arca_checkpoints"` when `PostgresSchema` is configured:
     ```sql
     CREATE TABLE IF NOT EXISTS <t_checkpoints> (
         document_id BYTEA NOT NULL,
         scope_id BYTEA NOT NULL,
         checkpoint_id BYTEA NOT NULL,
         snapshot_generation BIGINT NOT NULL,
         state_hash BYTEA NOT NULL,
         ingest_cursor BIGINT NOT NULL,
         label TEXT NOT NULL,
         created_by TEXT,
         created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
         PRIMARY KEY (document_id, scope_id, checkpoint_id),
         FOREIGN KEY (document_id, scope_id, snapshot_generation)
             REFERENCES <t_snapshots> (document_id, scope_id, generation)
             ON DELETE RESTRICT
     );
     ```
   - Extend `arca_sealed_scopes` with nullable `restored_checkpoint_id BYTEA` and `restored_state_hash BYTEA` columns (including idempotent `ALTER TABLE <t_sealed_scopes> ADD COLUMN IF NOT EXISTS ...` statements in `schema_sql_for` so existing installations migrate cleanly without destructive DDL).
   - `MemoryProvider` and `FileSystemProvider` persist deterministic equivalents (`checkpoints/<checkpoint_id>.meta` with domain-separated checksums and `seal.meta` extending `ScopeSealRecord` cleanly).
3. **Retention pinning & `purge_scope` foreign-key order (critical `ADR-0031` invariants):**
   - **Pinned-snapshot preservation:** `SnapshotRetention::KeepLatest(N)` pruning across `MemoryProvider`, `FileSystemProvider`, and `PostgresProvider` MUST exclude any snapshot generation referenced by at least one row/record in `arca_checkpoints` (in PostgreSQL: `AND NOT EXISTS (SELECT 1 FROM <t_checkpoints> c WHERE c.document_id = s.document_id AND c.scope_id = s.scope_id AND c.snapshot_generation = s.generation)`). Deleting a checkpoint unpins its generation so subsequent snapshot CAS pruning may reclaim unreferenced old generations.
   - **Atomic `purge_scope` FK order:** `PostgresProvider::purge_scope` MUST delete rows from `<t_checkpoints>` **strictly before** deleting rows from `<t_snapshots>` inside its single atomic purge transaction (with matching cleanup in `FileSystemProvider` and `MemoryProvider`) so `ON DELETE RESTRICT` never blocks administrative scope purge (`ADR-0031` Item 14c).
4. **`DurableDocumentStore` interface additions (fenced for `ADR-0031` Item 14f):**
   - `create_checkpoint` / `create_checkpoint_fenced(record, lease?) -> ProviderResult<CheckpointRecord>` (rejects `ScopePurged`, `LeaseLost`, or missing target `snapshot_generation`);
   - `list_checkpoints(doc, scope) -> ProviderResult<Vec<CheckpointRecord>>` (ordered ascending by `snapshot_generation`, then `checkpoint_id` bytes);
   - `read_checkpoint(doc, scope, checkpoint_id) -> ProviderResult<Option<CheckpointRecord>>`;
   - `delete_checkpoint` / `delete_checkpoint_fenced(doc, scope, checkpoint_id, lease?) -> ProviderResult<bool>` (idempotent `false` when absent);
   - `read_snapshot_by_generation(doc, scope, generation) -> ProviderResult<Option<SnapshotRecord>>` (verifies `SnapshotBlobHash` identically to `read_latest_snapshot`);
   - `pruned_through_cursor(doc, scope) -> ProviderResult<u64>`.

#### 2.3 Checkpoint CRUD (`CheckpointRequest` `39` / `CheckpointResponse` `40`)

`CheckpointRequest` (`39`) is accepted on BOTH joined embedded (`ClientHello`) and thin (`ClientOpen`) sessions with matching `(session_id, document_id, scope_id)` and a non-null `request_id` (null `request_id` or client-sent `CheckpointResponse` receives `UnexpectedFrame`):

1. **`[0, label: tstr]` (`CreateCheckpoint`):**
   - Requires `SPEC-013` `seal` permission (plus mid-session `exp` check).
   - Validates `label.len() <= 256` UTF-8 bytes (`> 256` bytes rejected with non-closing `Nack("InvalidFrame", "reason=checkpoint_label_too_long;")`).
   - Runs under `room.write_owned()` with active room lease fencing (rejecting purged scopes with `Nack("Forbidden")`): if the latest persisted snapshot already covers `room.recovered_cursor` with matching `state_hash`, pins that `snapshot_generation`; otherwise persists a fresh CAS `SnapshotRecord` fenced by `active_lease` and pins its generation via `create_checkpoint_fenced`. Records `created_by = ticket.sub` when authenticated (`None` when unauthenticated). Replies `CheckpointResponse [0, checkpoint-metadata]`.
2. **`[1]` (`ListCheckpoints`):**
   - Requires `SPEC-013` `read` permission (plus mid-session `exp` check).
   - Runs off-lock on a bounded blocking worker via `provider.list_checkpoints(doc, scope)` and replies `CheckpointResponse [1, [* checkpoint-metadata]]` ordered ascending by `(snapshot_generation, checkpoint_id)`. Remains available on sealed scopes.
3. **`[2, checkpoint-id]` (`DeleteCheckpoint`):**
   - Requires `SPEC-013` `seal` permission (plus mid-session `exp` check).
   - Runs under `room.write_owned()` with active lease fencing via `provider.delete_checkpoint_fenced` and replies `CheckpointResponse [2, checkpoint-id, deleted: bool]`.

#### 2.4 Off-room As-Of Reads (`ReadRequest [3, checkpoint-id, query-bytes]`)

- `read-request-payload` (frame `18`) adds variant `[3, checkpoint-id, query-bytes: bstr]`.
- Requires `SPEC-013` `read` permission (plus mid-session `exp` check) and a non-null `request_id`. Remains available on sealed scopes.
- Executes `read_as_of_checkpoint(provider, doc, scope, checkpoint_id, query_bytes)` **completely off-room** on a bounded blocking worker — it MUST NEVER acquire the room write lock or mutate live room state, sequences, or undo stacks:
  1. Loads `CheckpointRecord` via `read_checkpoint` (returning non-closing `Nack("CheckpointNotFound", "reason=checkpoint_not_found;checkpoint_id=<32-hex>")` if absent).
  2. Loads `SnapshotRecord` via `read_snapshot_by_generation`, verifies `SnapshotBlobHash` and `Snapshot::decode_canonical`, and confirms its `KernelStateHash` matches `checkpoint.state_hash`.
  3. Instantiates an ephemeral `DocumentRuntime::from_snapshot` and evaluates any canonical `read-query` tag `1..=13` (`Component`, `Children`, `Text`, `CommentIds`, `Comment`, `RootTexts`, `ReferenceResolution`, `EffectiveRegistry`, `ScopePolicy`, `SubtreeRead`, `DocumentRead`, `ReadBatch`, `PlacementDiagnostics`).
- Replies with `ReadResponse` (`19`, echoing `request_id`, carrying the checkpoint's `kernel_state_hash` and `view_bytes`) when the encoded frame fits within `effective_peer_max`, or streams `ReadStreamStart` / `ReadStreamChunk` (`31..=32`, up to `64 MiB`, echoing `request_id`) identically to live `ReadRequest` (`ADR-0029` Item 6).

#### 2.5 Checkpoint-Seeded Restore Sealing (`SealFromCheckpointRequest`, tag `41` — amends `ADR-0026`)

`SealFromCheckpointRequest` (`41`, `[checkpoint-id, successor-document-id, successor-scope-id]`) is accepted on BOTH joined embedded (`ClientHello`) and thin (`ClientOpen`) sessions with matching `(session_id, document_id, scope_id)` and a non-null `request_id`:

1. **Authorization & target invariants:**
   - Requires `SPEC-013` `seal` permission (plus mid-session `exp` check).
   - When authentication is enabled, MUST enforce `successor_document_id == ticket.document_id` before probing multi-room slots or seeding, returning `Nack("Forbidden")` on cross-document targets (`SPEC-013`).
   - MUST reject self-sealing (`successor_scope_id == current scope_id` when `successor_document_id == current document_id`) with `Nack("Rejected")`.
   - **Bypasses `SealPolicy::TriggeredByLimit`:** Unlike budget-triggered `SealRequest` (`21`), `SealFromCheckpointRequest` (`41`) is permitted regardless of `RelayRoomConfig::seal_policy` (`TriggeredByLimit` or `Anytime`) because restoring to a named checkpoint is an explicit host history action rather than a budget ceiling event.
   - Unknown `checkpoint_id` returns non-closing `Nack("CheckpointNotFound", "reason=checkpoint_not_found;checkpoint_id=<32-hex>")`.
   - Already-sealed scope returns `DocumentSealed` (or idempotent `ScopeLineage` if repeating the identical target and checkpoint). Non-empty or active successor scopes return `Rejected`.
2. **Crash-safe restore sequence (reusing `ADR-0026` + `ADR-0029` Addition A):**
   1. Verify active `RoomLease` (`ADR-0031` Item 14f) and load + canonically verify the pinned checkpoint's `SnapshotRecord` (`S_ckpt`).
   2. Reserve a `Loading` room slot on `MultiRoomWebSocketRelay` and record `ScopePredecessorRecord` on `(successor_document_id, successor_scope_id)` pointing to the sealed predecessor's current frontier `(pred_doc, pred_scope, sealed_state_hash, sealed_heads)`.
   3. Call `seed_successor_from_snapshot_with_restore_metadata(S_ckpt, succ_doc, succ_scope, actor, Some(CheckpointRestoreExtension { checkpoint_id, restored_state_hash }))`:
      - Deterministically derives clean-genesis seed changes from `S_ckpt`, preserving `S_ckpt`'s canonical `scope_policy` via genesis operation `132` (`ADR-0027`) before any `ScopeRoot` placement and computing the canonical `SuccessorIdMap` (`components`, `texts`, `comments`, `seed_text_runs`).
      - **Genesis `ChangeMetadata.extension` (`key 255`) attestation:** Embeds the canonical checkpoint-restore map:
        ```text
        {
          "kind": "arcanine.checkpoint-restore.v1",
          "checkpoint_id": bstr .size 16,
          "restored_state_hash": bstr .size 32
        }
        ```
        as the optional `"checkpoint_restore"` entry inside sequence `1`'s `"arcanine.successor-seed.v1"` map (`ChangeMetadata.extension`, `key 255`). Standard `ADR-0026` seals (`restore_meta = None`) omit `"checkpoint_restore"` and remain 100% byte-identical 5-field maps; checkpoint-restored successors carry both `predecessor` lineage (`decode_lineage_extension` / `DocumentRuntime::genesis_predecessor_link()`) and `arcanine.checkpoint-restore.v1` restore provenance (`decode_checkpoint_restore_extension`).
   4. Append successor genesis changes and publish generation-1 `SnapshotRecord` on the successor scope.
   5. Seal the predecessor scope via `seal_scope_fenced` with `ScopeSealRecord { ..., successor_id_map: Some(map_bytes), seal_reason: SealReason::CheckpointRestore { checkpoint_id, restored_state_hash } }`.
   6. Reply with `ScopeLineage` (`23`, echoing `request_id`, carrying inline `successor-id-map` in the optional 3rd element whenever fitting `effective_peer_max`) and broadcast unsolicited `ScopeLineage` (`request_id: null`, durable backpressure class) to every other joined embedded, thin, and feed-subscribed session in the room. Offline hosts reconnecting later retrieve the stored `SuccessorIdMap` via `SuccessorIdMapRequest` / `SuccessorIdMapResponse` (`43..=44`, or streamed `31..=32`).
3. **Offline merge immunity and `PlanReapplyRequest` refusal:**
   - Every offline device attempting to push pre-restore changes to the old sealed scope receives terminal `Nack("DocumentSealed", "successor_document_id=<hex>;successor_scope_id=<hex>;sealed_state_hash=<hex>")`; attempting to push old-scope changes directly to the successor scope fails with `DocumentScopeMismatch`.
   - When `PlanReapplyRequest` (`24`) targets a scope whose `ScopeSealRecord.seal_reason` is `SealReason::CheckpointRestore`, the relay MUST refuse the request with non-closing:
     ```text
     Nack("PolicyRefused", "reason=checkpoint_restore_blocks_reapply")
     ```
     so offline clients can NEVER silently merge discarded pre-restore edits back over a restored document version.

## Alternatives Considered

1. **Document `arca_changes` as a public PostgreSQL polling contract for hosts:** Rejected. Violates `ADR-0002` provider-agnosticism, collides with Item 14d schema isolation and Item 14e log pruning, suffers from the PostgreSQL `BIGSERIAL` cross-scope out-of-order commit visibility trap (permanently skipping slower transactions), and bypasses `SPEC-013` Room Ticket authorization.
2. **Restore by authoring overwrite commands inside the live scope:** Rejected. In a CRDT, any offline device with pre-restore local edits will reconnect and merge those edits on top of the restored document. Checkpoint-seeded `ADR-0026` sealing guarantees mathematical immunity to pre-restore offline merges while preserving the old scope as an auditable read-only archive.
3. **Allow `PlanReapplyRequest` automatically across `CheckpointRestore` seals:** Rejected. Reapplying unacknowledged pre-restore outbox changes onto a restored successor reintroduces the exact edits the host intentionally rolled back. Refusing with `Nack("PolicyRefused", "reason=checkpoint_restore_blocks_reapply")` makes rollback boundaries explicit and fail-closed.
4. **Add a new `FeedUnsubscribeResponse` frame tag instead of echoing `FeedUnsubscribe` (`30`):** Rejected. Tags `1..=44` form the complete contiguous `sync-protocol-frame@4` space; echoing `FeedUnsubscribe` (`30`, `payload = null`, echoing `request_id`) works uniformly across embedded and thin sessions without consuming an extra tag or misusing embedded `Ack` (`8`).
5. **Store checkpoint snapshots as separate blobs outside `arca_snapshots`:** Rejected. Pinning existing `arca_snapshots` generations via `FOREIGN KEY ... ON DELETE RESTRICT` avoids duplicating multi-MiB snapshot blobs, reuses `SnapshotBlobHash` integrity checks, and composes cleanly with `SnapshotRetention::KeepLatest(N)` and `purge_scope`.

## Consequences

- **Unchanged frozen contracts:**
  - `change-body@2` (all 14 operation tags), `canonical-state@4`, and `snapshot-blob@4` are unchanged.
  - `schemas/component-registry-official.json` is unchanged by this ADR (active pre-`0.1.0-alpha.4` pin: SHA-256 `3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282` per [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 2).
  - `hash_domains` in `schemas/contract-versions.json` is unchanged.
  - `native-abi` `1.2` (`runtime/crates/collab-ffi/include/arcanine_ffi.h`, 58 symbols, 13 structs, 28 status codes) is unchanged.
- **Updated contract artifacts:**
  - [`schemas/wire-protocol.cddl`](../schemas/wire-protocol.cddl) activates frame tags `27..=30` (`FeedSubscribe`, `FeedBatch`, `FeedCursorExpired`, `FeedUnsubscribe`) and `39..=41` (`CheckpointRequest`, `CheckpointResponse`, `SealFromCheckpointRequest`), adds `checkpoint-id = id16`, `feed-mode`, `feed-entry`, `checkpoint-metadata`, and `ReadRequest` variant `[3, checkpoint-id, query-bytes: bstr]`, making `sync-protocol-frame@4` contiguous across all 44 tags `1..=44`.
  - [`schemas/contract-versions.json`](../schemas/contract-versions.json) (and its byte-identical vendored mirror [`runtime/crates/collab-snapshot/schemas/contract-versions.json`](../runtime/crates/collab-snapshot/schemas/contract-versions.json)) registers tags `27..=30` and `39..=41` (contiguous `1..=44`) and capabilities `"change-feed"` and `"checkpoints-and-restore"`.
  - [`tools/oracle/grammar.py`](../tools/oracle/grammar.py) and [`tools/oracle/verify.py`](../tools/oracle/verify.py) validate all 44 frame tags and ADR-0030 CDDL rules without altering any canonical vector check.
- **Amended specifications:**
  - [SPEC-007](../specs/007-sync-protocol.md): registers tags `27..=30` and `39..=41`, `ReadRequest` variant `[3]`, `CheckpointNotFound` / `PolicyRefused` Nack semantics, change-feed replay/handoff/unsubscribe rules, and checkpoint/restore framing.
  - [SPEC-008](../specs/008-sync-relay.md): documents relay execution of the per-scope change feed, off-room `read_as_of_checkpoint`, checkpoint CRUD, `SealFromCheckpointRequest` bypassing `TriggeredByLimit`, and `PolicyRefused` reapply gating.
  - [SPEC-009](../specs/009-storage-provider-contract.md): documents `arca_checkpoints` (9th schema-qualified table with `ON DELETE RESTRICT`), `KeepLatest(N)` pinned exclusion, `purge_scope` FK delete order, `ScopeSealRecord.seal_reason` (`restored_checkpoint_id`, `restored_state_hash`), and new `DurableDocumentStore` checkpoint/snapshot/watermark methods.
  - [SPEC-011](../specs/011-snapshots-compaction.md): documents pinned checkpoint snapshot retention, off-room as-of snapshot restoration, checkpoint-seeded clean-genesis restoration, and `FeedCursorExpired` coordination with `arca_scope_compaction`.
  - [SPEC-013](../specs/013-security-authz.md): updates the per-operation permission matrix for `FeedSubscribe`/`FeedUnsubscribe` (`read`), `CheckpointRequest` (`seal` for create/delete; `read` for list), `ReadRequest [3]` (`read`), and `SealFromCheckpointRequest` (`seal` + same-document constraint), and records the rejection of direct SQL access to `arca_changes`.

## Revisit When

- A tenant-wide cross-document change-data-capture (CDC) outbox stream across multiple `(document_id, scope_id)` rooms is commissioned above the per-scope protocol feed.
- Native C ABI `1.3` (`ADR-0019` Amendment 1, Wave 5) exposes `SuccessorIdMap` and checkpoint-restore metadata helpers to native host runtimes.
