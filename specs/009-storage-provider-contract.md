# SPEC-009: Storage Provider Contract

Status: Accepted
Depends on: SPEC-002, SPEC-011

## Provider role

A durable provider stores opaque canonical changes, versions, snapshots and provider metadata. It MUST NOT interpret component or text operations, and it MUST NOT decode snapshot CBOR or hardcode runtime snapshot format versions or canonical state epochs.

The relay/runtime validates semantic operations before marking them accepted, and validates snapshot semantics on recovery.

## Required interface

```text
append_batch(document_id, scope_id, accepted_changes) -> AppendReceipt
append_validated_batch(document_id, scope_id, validated_records) -> AppendReceipt
append_validated_batch_fenced(document_id, scope_id, validated_records, lease?) -> AppendReceipt
load_actor_range(document_id, scope_id, actor_id, start_sequence, end_sequence) -> ChangePage
load_by_ids(document_id, scope_id, change_ids) -> ChangeBatch
load_after_cursor(document_id, scope_id, cursor, limit) -> ChangePage
read_latest_snapshot(document_id, scope_id) -> SnapshotRecord?
read_snapshot_by_generation(document_id, scope_id, generation) -> SnapshotRecord?
latest_snapshot_generation(document_id, scope_id) -> u64?
compare_and_swap_snapshot(document_id, scope_id, expected_generation, snapshot) -> CasResult
compare_and_swap_snapshot_fenced(document_id, scope_id, expected_generation, snapshot, lease?) -> CasResult
create_checkpoint(checkpoint_record) -> CheckpointRecord
create_checkpoint_fenced(checkpoint_record, lease?) -> CheckpointRecord
list_checkpoints(document_id, scope_id) -> [CheckpointRecord]
read_checkpoint(document_id, scope_id, checkpoint_id) -> CheckpointRecord?
delete_checkpoint(document_id, scope_id, checkpoint_id) -> bool
delete_checkpoint_fenced(document_id, scope_id, checkpoint_id, lease?) -> bool
read_scope_lineage(document_id, scope_id) -> ScopeLineage
read_successor_id_map(document_id, scope_id) -> bytes?
record_scope_predecessor(predecessor_record) -> ()
record_scope_predecessor_fenced(predecessor_record, lease?) -> ()
seal_scope(seal_record) -> ()
seal_scope_fenced(seal_record, lease?) -> ()
list_scopes(document_id) -> ScopePage
acquire_room_lease(document_id, scope_id, owner_id, ttl_secs) -> RoomLease
renew_room_leases(owner_id, leases, ttl_secs) -> [(document_id, scope_id)]
release_room_lease(document_id, scope_id, owner_id, generation) -> bool
has_active_room_lease(document_id, scope_id) -> bool
is_scope_purged(document_id, scope_id) -> bool
purge_scope(document_id, scope_id, mode) -> PurgeScopeOutcome
compaction_state(document_id, scope_id) -> ScopeCompactionState
pruned_through_cursor(document_id, scope_id) -> u64
prune_changes(document_id, scope_id, policy, chunk_size) -> PruneChangesReport
health_check() -> ProviderHealth
```

`load_after_cursor` is an ingestion/recovery convenience. Synchronization correctness is based on actor ranges and versions, not cursors. When snapshot-bounded change-log pruning (`ADR-0031`) has advanced `pruned_through_cursor > 0`, calling `load_after_cursor` with `after_cursor < pruned_through_cursor` MUST return `ProviderError::CursorPruned { requested_cursor, pruned_through_cursor }`.

Read paths (`load_actor_range`, `load_by_ids`, `load_after_cursor`, `read_latest_snapshot`, `read_snapshot_by_generation`, `latest_snapshot_generation`, `list_checkpoints`, `read_checkpoint`, `read_scope_lineage`, `read_successor_id_map`, `list_scopes`, `has_active_room_lease`, `is_scope_purged`, `compaction_state`, `pruned_through_cursor`), empty append batches, rejected append batches, failed lineage/seal preconditions (`InvalidLineageTarget`, `SealCursorMismatch`), and unwinnable snapshot CAS calls (`expected_generation != 0` on an absent scope) MUST NOT materialize phantom scope entries or directories.

## Append semantics

`append_batch` and `append_validated_batch` MUST be:

- atomic within one document/scope batch;
- idempotent by `ChangeId`;
- unique by `(document_id, scope_id, actor_id, actor_sequence)`;
- able to distinguish exact duplicate from `ChangeId` byte collision and from actor fork;
- durable before returning success.

A conflicting actor clock MUST return both known and attempted `ChangeId` values to the relay.

The provider MAY assign a monotonic `ingest_cursor` for pagination. This cursor MUST NOT participate in collaboration semantics.

## Stored change record

```text
StoredChange {
  document_id
  scope_id
  change_id
  actor_id
  actor_sequence
  canonical_bytes
  ingest_cursor
}
```

Dependencies and operation payloads remain inside opaque `canonical_bytes`; duplicated indexed columns or log fields are provider optimizations and MUST be verified against decoded canonical bytes before append and when reading stored change files from disk.

## Snapshot semantics

```text
SnapshotRecord {
  generation
  actor_max
  heads
  snapshot_format_version
  canonical_state_epoch
  snapshot_bytes
  snapshot_blob_hash
  ingest_cursor
}
```

Providers treat `snapshot_bytes` as opaque bytes and validate snapshot integrity strictly via the domain-separated SHA-256 checksum:

```text
SHA-256("collab-runtime/snapshot-blob/v{snapshot_format_version}" || 0x00 || snapshot_bytes) == snapshot_blob_hash
```

Any mismatch between the computed hash and `snapshot_blob_hash` MUST fail with `SnapshotChecksumMismatch` both before CAS persistence and on `read_latest_snapshot` or `read_snapshot_by_generation`.

`compare_and_swap_snapshot` MUST require `snapshot.generation == expected_generation + 1` and atomically advance the latest generation only when the stored latest generation equals `expected_generation`. `latest_snapshot_generation` reads the current generation metadata without decoding or re-validating the snapshot blob so a corrupted snapshot blob never prevents publishing generation `g + 1` to heal the store.

Durable providers (`FileSystemProvider`, `PostgresProvider`) and `MemoryProvider` support configurable `SnapshotRetention`:

- `KeepLatest(NonZeroUsize)` (default `KeepLatest(2)`): prunes older `<generation>.bin` files or `arca_snapshots` rows below `generation - (keep - 1)` once `compare_and_swap_snapshot` publishes a new latest generation, **excluding** any snapshot generation currently pinned by a checkpoint in `arca_checkpoints` ([ADR-0030](../adrs/0030-change-feed-and-pinned-checkpoints.md)).
- `KeepAll`: retains all historical snapshot generations.

If `RelayRoom::recover` encounters a corrupted or unreadable snapshot (`SnapshotChecksumMismatch`, `CorruptStore`, local `Io`, or canonical snapshot CBOR admission failure other than `RegistryMismatch`), it MUST fall back to replaying the full accepted change log from `cursor = None` while preserving the known `snapshot_generation` so the next cadence snapshot heals the durable store.

## Scope lineage and sealing (ADR-0026, ADR-0029, ADR-0030)

Providers persist two optional immutable lineage records per `(document_id, scope_id)` without depending on `collab-snapshot`:

- `ScopePredecessorRecord`: `(document_id, scope_id, predecessor_document_id, predecessor_scope_id, predecessor_state_hash, predecessor_heads)`. `record_scope_predecessor` rejects self-links with `InvalidLineageTarget`, succeeds idempotently when the stored record is byte-identical, rejects conflicting predecessors with `PredecessorAlreadyRecorded`, and rejects scopes that already hold accepted changes (`next_cursor > 0`), a snapshot, or a seal with `NonEmptySuccessorScope`.
- `ScopeSealRecord`: `(document_id, scope_id, sealed_state_hash, sealed_heads, sealed_ingest_cursor, successor_document_id, successor_scope_id, successor_id_map?, seal_reason)`. `successor_id_map` ([ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md) Addition A) carries opaque canonical `successor-id-map` CBOR bytes (`None` for legacy records or callers omitting it) and is queryable via `read_successor_id_map(document_id, scope_id) -> ProviderResult<Option<Vec<u8>>>` without decoding the payload in the provider. `seal_reason` ([ADR-0030](../adrs/0030-change-feed-and-pinned-checkpoints.md)) defaults to `SealReason::LimitOrCompaction` and records `SealReason::CheckpointRestore { checkpoint_id, restored_state_hash }` when created via `SealFromCheckpointRequest`, enabling the relay to refuse silent `PlanReapplyRequest` calls over restored versions. `seal_scope` rejects self-links with `InvalidLineageTarget`, succeeds idempotently when the stored record is byte-identical, rejects conflicting seals with `ScopeAlreadySealed`, and requires the scope's current `next_cursor` to equal `sealed_ingest_cursor` (returning `SealCursorMismatch` otherwise).

Write enforcement under the per-scope mutex or PostgreSQL `pg_advisory_xact_lock`:

- Once sealed, every `append_batch` and `append_validated_batch` call (including empty or duplicate batches) MUST fail immediately with `ScopeSealed(seal_record)` without advancing cursors or inserting changes.
- Once sealed, `compare_and_swap_snapshot` MUST allow `snapshot.ingest_cursor <= sealed_ingest_cursor` (so an in-flight cadence snapshot captured at or before sealing can complete) and reject `snapshot.ingest_cursor > sealed_ingest_cursor` with `ScopeSealed(seal_record)`.

`FileSystemProvider` stores `predecessor.meta` and `seal.meta` (including optional `successor_id_map` and `seal_reason`) as canonical CBOR plus a 32-byte domain-separated SHA-256 checksum (`collab-provider/scope-predecessor/v1` and `collab-provider/scope-seal/v1`) written atomically via temp file fsync, rename, and `sync_dir(scope_dir)`, rejecting any tampered or corrupted metadata with `CorruptStore`. `PostgresProvider` stores `arca_scope_predecessors` and `arca_sealed_scopes` (with nullable `successor_id_map BYTEA`, `restored_checkpoint_id BYTEA`, and `restored_state_hash BYTEA`, plus idempotent `ALTER TABLE <t_sealed_scopes> ADD COLUMN IF NOT EXISTS ...` statements in `schema_sql_for` so existing installations upgrade cleanly), includes both tables in `list_scopes` `UNION`, and serializes lineage/seal writes with appends and snapshot CAS under `acquire_scope_lock`.

## Minimum consistency

After a successful durable append acknowledgement:

- `load_by_ids` MUST return the change;
- actor-range reads MUST include it;
- recovery through the documented primary read path MUST see it after relay restart.

A provider using asynchronous replicas MUST route recovery and immediate reads to a path satisfying this contract.

## Initial providers

- In-memory (`MemoryProvider`): tests and demos.
- Filesystem (`FileSystemProvider`): local relay and deterministic crash-recovery deployments.
- PostgreSQL-compatible (`PostgresProvider`): hosted baseline, including Supabase projects.
- Runtime sum type (`AnyProvider`): dynamic dispatch across `Memory`, `FileSystem`, and `Postgres` for CLI/host binaries such as `arca9-relay`.

The filesystem provider acquires a single-owner exclusive advisory lock on `<root>/.arca9-provider.lock` (failing concurrent opens with `ProviderError::StoreInUse`), writes staged files through unique `create_new` temporary paths, and uses `accepted.log` (`{cursor}\t{change_id}\t{actor_id}\t{actor_sequence}\n`, with multi-change batches framed by `BATCH_BEGIN\t<count>\n` ... `BATCH_COMMIT\t<count>\n`) as its atomic visibility and crash-recovery boundary so loose change files or truncated multi-change batches are never treated as durable accepted history. Scope hydration reads only `accepted.log` into lightweight in-memory metadata (`StoredChangeMeta`, retaining zero change payload bytes in memory) and reads `changes/<change_id>.bin` files on demand only for requested cursors, IDs, or actor sequences. Snapshot publication writes and fsyncs `<generation>.bin`, renames it, fsyncs the `snapshots/` directory, and only then writes, fsyncs, and renames `latest.meta` followed by a final directory fsync.

The PostgreSQL-compatible provider lives in `runtime/crates/collab-provider`. It negotiates pure-Rust TLS via `rustls` (`PostgresTlsMode`: `Disable`, `Prefer`, `Require`, and `VerifyFull { root_certs_pem }`) across all pooled connections, refuses cleartext downgrades under `Require` / `VerifyFull` before sending startup credentials, and does NOT execute DDL automatically during `connect*`. Schema bootstrap SQL (`PostgresProvider::schema_sql(schema)`) is installed explicitly via `PostgresProvider::install_schema()` (or `arca9-relay --postgres-install-schema`) or applied out-of-band by a migration role using `arca9-relay print-postgres-schema [--postgres-schema <SCHEMA>]`.

Supabase is an installation target for the PostgreSQL provider, not a source of collaboration semantics.

## Explicit PostgreSQL schema qualification and least-privilege DDL (ADR-0031)

- **Validated schema identifier (`PostgresSchema`):** `PostgresProviderConfig::schema` accepts an optional `PostgresSchema` validated against `^[a-z_][a-z0-9_]{0,62}$` while rejecting reserved `pg_*` prefixes and `information_schema` (`None` preserves unqualified back-compat; production deployments SHOULD set `--postgres-schema arca9` or `ARCA9_POSTGRES_SCHEMA=arca9`).
- **Static SQL qualification:** At initialization, `PostgresProvider` pre-renders all DDL and DML statements across all nine tables (`arca_changes`, `arca_snapshots`, `arca_latest_snapshots`, `arca_checkpoints`, `arca_scope_predecessors`, `arca_sealed_scopes`, `arca_purged_scopes`, `arca_scope_compaction`, `arca_room_leases`) using static `"<schema>"."<table>"` identifiers when a schema is configured. Transaction-scoped scope locking calls `pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 0))` keyed on `"{schema}:{doc_hex}:{scope_hex}"` (or `"{doc_hex}:{scope_hex}"` when unqualified).
- **Zero session state:** `PostgresProvider` MUST NEVER execute `SET search_path`, named `PREPARE` statements, temporary tables, `LISTEN`/`NOTIFY`, or session advisory locks, preserving 100% compatibility with PgBouncer and Supabase Supavisor transaction pooling (port `6543`) even when `ALTER ROLE arca9_relay SET search_path = '';` is enforced.
- **Least-privilege DDL:** `install_schema()` and `schema_sql()` MUST NOT emit `CREATE SCHEMA IF NOT EXISTS` (which fails under least-privilege roles lacking database-level `CREATE`). Provision the target schema and apply `arca9-relay print-postgres-schema --postgres-schema <SCHEMA>` under a migration role, granting the runtime role only schema `USAGE`, table DML, and sequence privileges.
- **Supabase `public` schema guidance:** With explicit schema qualification, revoking `USAGE ON SCHEMA public FROM PUBLIC` is not functionally required for table placement; if revoked for defense-in-depth, operators MUST explicitly re-grant `USAGE ON SCHEMA public` to `anon`, `authenticated`, `service_role`, `postgres`, and host application roles.

## Fenced room ownership leases (ADR-0031)

Providers implement row-based, monotonically fenced room ownership leases (`arca_room_leases (document_id, scope_id, owner_id, fencing_generation, leased_until, updated_at, PRIMARY KEY (document_id, scope_id))` in PostgreSQL, with deterministic equivalents in `MemoryProvider` and `FileSystemProvider`):

- **Clock authority:** PostgreSQL performs all TTL checks and extensions strictly via database `now()`, with zero session-scoped advisory locks.
- **`acquire_room_lease(doc, scope, owner_id, ttl_secs)`:** Under the per-scope lock, atomically inserts generation `1` or increments `fencing_generation` monotonically when `leased_until <= now()` (or re-acquiring for the same `owner_id`), returning `ProviderError::LeaseHeld { document_id, scope_id }` if another owner holds an active lease (`leased_until > now()`).
- **`renew_room_leases(owner_id, leases, ttl_secs)`:** Renews all specified `(document_id, scope_id, fencing_generation)` pairs in a single batched `UPDATE ... FROM ROWS FROM (pg_catalog.unnest(...), pg_catalog.unnest(...), pg_catalog.unnest(...)) WHERE ... AND leased_until > pg_catalog.now() RETURNING document_id, scope_id` round-trip.
- **Zero-extra-RTT write fencing:** Fenced write methods (`append_validated_batch_fenced`, `compare_and_swap_snapshot_fenced`, `seal_scope_fenced`, `record_scope_predecessor_fenced`, `create_checkpoint_fenced`, `delete_checkpoint_fenced`) verify `owner_id`, `fencing_generation`, and `leased_until > now()` inside the write transaction (`LEFT JOIN arca_room_leases` folded directly into `postgres_read_scope_write_state` on append and into the single SQL transaction on snapshot/seal/predecessor/checkpoint writes), rolling back with `ProviderError::LeaseLost { document_id, scope_id, expected_generation }` when the lease is missing, expired, or superseded. Unfenced methods delegate with `lease = None`.
- **`release_room_lease(doc, scope, owner_id, generation)`:** Sets `leased_until = '-infinity'` without deleting the row so `fencing_generation` remains strictly monotonic across handoffs.

## Supported scope purge (ADR-0031)

Providers implement atomic per-scope deletion with resurrection defense across `MemoryProvider`, `FileSystemProvider`, and `PostgresProvider` (`arca_purged_scopes (document_id, scope_id, purged_at, PRIMARY KEY (document_id, scope_id))`):

- **`purge_scope(doc, scope, mode) -> PurgeScopeOutcome`:** Executes in one atomic transaction (or locked filesystem purge), deleting only rows/files keyed by `(document_id, scope_id)` across `arca_checkpoints` (**deleted strictly before `arca_snapshots` to satisfy `ON DELETE RESTRICT`**, `ADR-0030`), `arca_changes`, `arca_snapshots`, `arca_latest_snapshots`, `arca_scope_predecessors`, `arca_sealed_scopes`, `arca_scope_compaction`, and `arca_room_leases`. Sealed successor scopes (distinct `scope_id` values) MUST remain intact; callers use `list_scopes(document_id)` (which excludes tombstone-only scopes) to enumerate a full document lineage.
- **`PurgeMode::Tombstone` (default):** Upserts a zero-PII `(document_id, scope_id, purged_at)` tombstone row (idempotent if already purged). Every write, lease, and recovery path (`append_validated_batch*`, `compare_and_swap_snapshot*`, `seal_scope*`, `record_scope_predecessor*`, `acquire_room_lease`, `RelayRoom::recover*`) MUST fail closed with `ProviderError::ScopePurged { document_id, scope_id }` (folded into `postgres_read_scope_write_state` at zero extra round-trips on PostgreSQL).
- **`PurgeMode::HardDelete`:** Removes all scope rows/files AND any `arca_purged_scopes` tombstone, permitting deterministic test cleanup or explicit ID reuse.

## Snapshot-bounded change-log pruning (ADR-0031)

Providers track durable pruning watermarks per `(document_id, scope_id)` in `arca_scope_compaction (document_id, scope_id, pruned_through_cursor, high_water_cursor, pruned_actor_max, pruned_at, PRIMARY KEY (document_id, scope_id))` (and FS/Memory equivalents):

- **Policy (`PruneChangesPolicy`):** Defaults to `Never`. Opt-in `SnapshotAge { min_age_secs, retain_tail }` deletes rows with `ingest_cursor <= min(verified_snapshot.ingest_cursor, age_eligible_max_cursor, high_water_cursor.saturating_sub(retain_tail))` in bounded chunks (default `1,000` rows per chunk).
- **Verified-snapshot precondition:** Before advancing `pruned_through_cursor` or deleting rows, `prune_changes` MUST verify the covering snapshot's `SnapshotBlobHash`, full `Snapshot::decode_canonical` admission, and canonical state hash; if the snapshot is corrupt, `prune_changes` MUST fail loudly and prune zero rows.
- **Non-regressing high-water cursor:** `latest_ingest_cursor` and `postgres_read_scope_write_state` MUST compute `GREATEST(COALESCE(MAX(ingest_cursor), 0), COALESCE(compaction.high_water_cursor, 0))` so recovery and `seal_scope` never observe cursor regression.
- **Duplicate suppression guard:** `append_decoded` enforces `pruned_actor_max` so sequences `<= pruned_actor_max[actor_id]` are never re-inserted into `arca_changes` after pruning (paired with `RelayRoom`'s live `actor_clock` duplicate classification and `ActorFork` detection).
- **Explicit cursor expiration:** `load_after_cursor` returns `ProviderError::CursorPruned { requested_cursor, pruned_through_cursor }` whenever `pruned_through_cursor > 0 && after_cursor < pruned_through_cursor`, signaling snapshot fallback and feeding [`ADR-0030`](../adrs/0030-change-feed-and-pinned-checkpoints.md) `FeedCursorExpired`.

## Named pinned checkpoints and change-feed cursor contract (ADR-0030)

Providers persist named checkpoint records pinning existing snapshot generations without duplicating snapshot blobs:

- **PostgreSQL schema (`arca_checkpoints`):** Statically qualified under `PostgresSchema` (`ADR-0031` Item 14d), keyed by `PRIMARY KEY (document_id, scope_id, checkpoint_id)` with `FOREIGN KEY (document_id, scope_id, snapshot_generation) REFERENCES <t_snapshots> (document_id, scope_id, generation) ON DELETE RESTRICT`, storing `(snapshot_generation, state_hash, ingest_cursor, label, created_by, created_at)`. `MemoryProvider` and `FileSystemProvider` persist deterministic equivalents (`checkpoints/<checkpoint_id>.meta` with checksum verification on filesystem).
- **Retention & purge invariants:** `SnapshotRetention::KeepLatest(N)` pruning MUST skip any snapshot generation pinned by a checkpoint. `purge_scope` MUST delete `arca_checkpoints` rows strictly before deleting `arca_snapshots` rows inside its atomic transaction so `ON DELETE RESTRICT` never blocks administrative purge.
- **Checkpoint & snapshot queries:** `create_checkpoint[_fenced]` rejects `ScopePurged`, `LeaseLost`, and missing target snapshot generations; `list_checkpoints` returns records sorted ascending by `(snapshot_generation, checkpoint_id)`; `delete_checkpoint[_fenced]` returns `bool` idempotently (`false` when absent); `read_snapshot_by_generation` verifies `SnapshotBlobHash` identically to `read_latest_snapshot`; `pruned_through_cursor` exposes `arca_scope_compaction.pruned_through_cursor` (`0` when unpruned).
- **`arca_changes` is NOT a public SQL contract:** Direct host SQL polling of `arca_changes` is explicitly unsupported (`ADR-0030`): it breaks provider-agnosticism, schema isolation (`ADR-0031` Item 14d), log pruning (`ADR-0031` Item 14e), and Room Ticket authorization (`SPEC-013`), and suffers from PostgreSQL's cross-scope `BIGSERIAL` out-of-order commit visibility trap. Hosts MUST observe durable commits through the authenticated protocol change feed (`FeedSubscribe` / `FeedBatch` / `FeedCursorExpired` / `FeedUnsubscribe`, `SPEC-007`).

## Media blob storage (ADR-0023 decision 5)

Media binaries are not canonical state. Canonical component state carries only a closed `blob-reference-schema` record (`adrs/0023-predefined-catalog-plate-parity.md` decision 5 and `schemas/component-registry-official.json`):

```cddl
blob-reference-schema = { type: "record", fields: {
  sha256: { schema: { type: "bytes", exact_size: 32 }, optional: false },
  byte_length: { schema: { type: "int", min: 0 }, optional: false },
  media_type: { schema: { type: "text", max_bytes: 255 }, optional: false },
  external_url: { schema: { type: "text", max_bytes: 2048 }, optional: true }
} }
```

Field bounds:

- `sha256`: required `bytes` (`exact_size` `32`).
- `byte_length`: required `int` (`min` `0`, signed 64-bit integer `0..=i64::MAX`).
- `media_type`: required `text` (`max_bytes` `255`, `0..=255` UTF-8 bytes).
- `external_url`: optional `text` (`max_bytes` `2048`, `0..=2048` UTF-8 bytes).

Rules `B1` to `B5` (in `ADR-0023` decision 5 order):

- **B1:** `sha256` is the SHA-256 digest of the stored bytes; `byte_length` and `media_type` are part of the reference; a blob provider MUST verify `sha256` before returning bytes.
- **B2:** Providers store media bytes outside canonical document state under the provider contract; canonical state, `ChangeBody`, and `SnapshotRecord` carry only the reference.
- **B3:** A reference whose bytes are not loaded resolves to the derived state `blob_not_loaded`, never an admission or validation failure (following the soft-reference rule in `specs/003-document-component-model.md` section 5).
- **B4:** Upload drafts, upload progress, and preview data are ephemeral local state and never canonical.
- **B5:** `core.image@1`, `core.video@1`, `core.audio@1`, and `core.file@1` carry `blob` as an optional `profile_state` field of this schema, `core.excalidraw@1` carries `files` as a `profile_map` from file identifier (`text`, `max_bytes` `512`) to this schema, and `core.media-embed@1` has no blob field (`url`, `provider`, and `source_url` identify the embed).

## Provider manifest schema

Machine-readable provider capability and provisioning manifests conform to the
JSON Schema Draft 2020-12 contract at
[schemas/provider-manifest.schema.json](../schemas/provider-manifest.schema.json)
(enforced structurally by `tools/validate_repo.py`). Every manifest declares:

- `provider_id` (`string`) and `version` (`string`);
- `capabilities`: required `atomic_append: true`, `idempotent_append: true`,
  and `snapshot_cas: true`, plus optional boolean flags for `identity`,
  `blob_storage`, and `change_notifications` (no undeclared capability keys);
- optional `configuration_schema` (`object`), `migration_bundle` (`string`),
  and `conformance_version` (`string`).

## Provider conformance

A provider is shippable only after passing `tests/conformance/provider.md` against:

- duplicate changes;
- actor-clock conflicts;
- atomic batch failure;
- crash after commit before response;
- snapshot CAS races and retention pruning;
- cursor pagination and cursor-only change file reads;
- actor-range pagination;
- tenant isolation and zero phantom scope creation;
- opaque snapshot payloads, corrupted bytes, checksum handling, and full-log recovery fallback;
- TLS verification, downgrade refusal, explicit schema qualification (`PostgresSchema`), and least-privilege DDL (`schema_sql` without `CREATE SCHEMA` or `SET search_path`);
- fenced room ownership leases (`LeaseHeld`, batched `UNNEST` renewal, expiry/takeover monotonic generation, `LeaseLost` write rollback, and `-infinity` release);
- atomic scope purge (`PurgeMode::Tombstone` resurrection blocking via `ScopePurged`, `list_scopes` lineage isolation, and `PurgeMode::HardDelete`);
- snapshot-bounded change-log pruning (`Never` vs `SnapshotAge`, corrupt-snapshot refusal, non-regressing `high_water_cursor`, `pruned_actor_max` duplicate suppression, and `CursorPruned` below watermark);
- named pinned checkpoints (`arca_checkpoints` schema qualification and `ON DELETE RESTRICT`, `KeepLatest(N)` pinned snapshot survival, `purge_scope` checkpoint-before-snapshot FK delete order, `read_snapshot_by_generation`, `pruned_through_cursor`, and `ScopeSealRecord.seal_reason` persistence).
