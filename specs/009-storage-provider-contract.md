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
load_actor_range(document_id, scope_id, actor_id, start_sequence, end_sequence) -> ChangePage
load_by_ids(document_id, scope_id, change_ids) -> ChangeBatch
load_after_cursor(document_id, scope_id, cursor, limit) -> ChangePage
read_latest_snapshot(document_id, scope_id) -> SnapshotRecord?
latest_snapshot_generation(document_id, scope_id) -> u64?
compare_and_swap_snapshot(document_id, scope_id, expected_generation, snapshot) -> CasResult
read_scope_lineage(document_id, scope_id) -> ScopeLineage
record_scope_predecessor(predecessor_record) -> ()
seal_scope(seal_record) -> ()
list_scopes(document_id) -> ScopePage
health_check() -> ProviderHealth
```

`load_after_cursor` is an ingestion/recovery convenience. Synchronization correctness is based on actor ranges and versions, not cursors.

Read paths (`load_actor_range`, `load_by_ids`, `load_after_cursor`, `read_latest_snapshot`, `latest_snapshot_generation`, `read_scope_lineage`, `list_scopes`), empty append batches, rejected append batches, failed lineage/seal preconditions (`InvalidLineageTarget`, `SealCursorMismatch`), and unwinnable snapshot CAS calls (`expected_generation != 0` on an absent scope) MUST NOT materialize phantom scope entries or directories.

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

Any mismatch between the computed hash and `snapshot_blob_hash` MUST fail with `SnapshotChecksumMismatch` both before CAS persistence and on `read_latest_snapshot`.

`compare_and_swap_snapshot` MUST require `snapshot.generation == expected_generation + 1` and atomically advance the latest generation only when the stored latest generation equals `expected_generation`. `latest_snapshot_generation` reads the current generation metadata without decoding or re-validating the snapshot blob so a corrupted snapshot blob never prevents publishing generation `g + 1` to heal the store.

Durable providers (`FileSystemProvider`, `PostgresProvider`) support configurable `SnapshotRetention`:

- `KeepLatest(NonZeroUsize)` (default `KeepLatest(2)`): prunes older `<generation>.bin` files or `arca_snapshots` rows below `generation - (keep - 1)` once `compare_and_swap_snapshot` publishes a new latest generation.
- `KeepAll`: retains all historical snapshot generations.

If `RelayRoom::recover` encounters a corrupted or unreadable snapshot (`SnapshotChecksumMismatch`, `CorruptStore`, local `Io`, or canonical snapshot CBOR admission failure other than `RegistryMismatch`), it MUST fall back to replaying the full accepted change log from `cursor = None` while preserving the known `snapshot_generation` so the next cadence snapshot heals the durable store.

## Scope lineage and sealing (ADR-0026)

Providers persist two optional immutable lineage records per `(document_id, scope_id)` without depending on `collab-snapshot`:

- `ScopePredecessorRecord`: `(document_id, scope_id, predecessor_document_id, predecessor_scope_id, predecessor_state_hash, predecessor_heads)`. `record_scope_predecessor` rejects self-links with `InvalidLineageTarget`, succeeds idempotently when the stored record is byte-identical, rejects conflicting predecessors with `PredecessorAlreadyRecorded`, and rejects scopes that already hold accepted changes (`next_cursor > 0`), a snapshot, or a seal with `NonEmptySuccessorScope`.
- `ScopeSealRecord`: `(document_id, scope_id, sealed_state_hash, sealed_heads, sealed_ingest_cursor, successor_document_id, successor_scope_id)`. `seal_scope` rejects self-links with `InvalidLineageTarget`, succeeds idempotently when the stored record is byte-identical, rejects conflicting seals with `ScopeAlreadySealed`, and requires the scope's current `next_cursor` to equal `sealed_ingest_cursor` (returning `SealCursorMismatch` otherwise).

Write enforcement under the per-scope mutex or PostgreSQL `pg_advisory_xact_lock`:

- Once sealed, every `append_batch` and `append_validated_batch` call (including empty or duplicate batches) MUST fail immediately with `ScopeSealed(seal_record)` without advancing cursors or inserting changes.
- Once sealed, `compare_and_swap_snapshot` MUST allow `snapshot.ingest_cursor <= sealed_ingest_cursor` (so an in-flight cadence snapshot captured at or before sealing can complete) and reject `snapshot.ingest_cursor > sealed_ingest_cursor` with `ScopeSealed(seal_record)`.

`FileSystemProvider` stores `predecessor.meta` and `seal.meta` as canonical CBOR plus a 32-byte domain-separated SHA-256 checksum (`collab-provider/scope-predecessor/v1` and `collab-provider/scope-seal/v1`) written atomically via temp file fsync, rename, and `sync_dir(scope_dir)`, rejecting any tampered or corrupted metadata with `CorruptStore`. `PostgresProvider` stores `arca_scope_predecessors` and `arca_sealed_scopes` in `POSTGRES_SCHEMA`, includes both tables in `list_scopes` `UNION`, and serializes lineage/seal writes with appends and snapshot CAS under `acquire_scope_lock`.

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
- Runtime sum type (`AnyProvider`): dynamic dispatch across `Memory`, `FileSystem`, and `Postgres` for CLI/host binaries such as `arcanine-relay`.

The filesystem provider acquires a single-owner exclusive advisory lock on `<root>/.arca9-provider.lock` (failing concurrent opens with `ProviderError::StoreInUse`), writes staged files through unique `create_new` temporary paths, and uses `accepted.log` (`{cursor}\t{change_id}\t{actor_id}\t{actor_sequence}\n`, with multi-change batches framed by `BATCH_BEGIN\t<count>\n` ... `BATCH_COMMIT\t<count>\n`) as its atomic visibility and crash-recovery boundary so loose change files or truncated multi-change batches are never treated as durable accepted history. Scope hydration reads only `accepted.log` into lightweight in-memory metadata (`StoredChangeMeta`, retaining zero change payload bytes in memory) and reads `changes/<change_id>.bin` files on demand only for requested cursors, IDs, or actor sequences. Snapshot publication writes and fsyncs `<generation>.bin`, renames it, fsyncs the `snapshots/` directory, and only then writes, fsyncs, and renames `latest.meta` followed by a final directory fsync.

The PostgreSQL-compatible provider lives in `runtime/crates/collab-provider`. It negotiates pure-Rust TLS via `rustls` (`PostgresTlsMode`: `Disable`, `Prefer`, `Require`, and `VerifyFull { root_certs_pem }`) across all pooled connections, refuses cleartext downgrades under `Require` / `VerifyFull` before sending startup credentials, and does NOT execute DDL automatically during `connect*`. Schema bootstrap SQL (`POSTGRES_SCHEMA`) is installed explicitly via `PostgresProvider::install_schema()` (or `arcanine-relay --postgres-install-schema`).

Supabase is an installation target for the PostgreSQL provider, not a source of collaboration semantics.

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
- TLS verification, downgrade refusal, and explicit schema installation.
