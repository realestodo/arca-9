# ADR-0031: Relay and Provider Production Operations

Status: Accepted
Accepted: 2026-12-05 (owner approval of Wave 2 relay and provider production operations)
Date: 2026-12-05
Owners: Wave 2 Production Operations (Group 4, Items 14a–14f)
Amends: [SPEC-008](../specs/008-sync-relay.md), [SPEC-009](../specs/009-storage-provider-contract.md), [SPEC-011](../specs/011-snapshots-compaction.md). Resolves [OPEN_QUESTIONS.md](../OPEN_QUESTIONS.md) production retention items 1, 2, 3, and 5.

## Context

Hosting `arca9-relay` and `PostgresProvider` in production container platforms and managed PostgreSQL environments (including Supabase behind Supavisor transaction pooling on port `6543`) requires six operational capabilities that sit strictly above canonical document semantics:

1. **Explicit PostgreSQL schema isolation (Item 14d):** Previously, `PostgresProvider` emitted bare table names (`arca_changes`, `arca_snapshots`, `arca_latest_snapshots`, `arca_scope_predecessors`, `arca_sealed_scopes`), relied implicitly on session `search_path`, and keyed `pg_advisory_xact_lock` only on `"{doc_hex}:{scope_hex}"`. Running under a dedicated least-privilege database role (such as `ALTER ROLE arca9_relay SET search_path = '';`) or alongside host application tables in a shared database requires static schema qualification and out-of-band DDL generation.
2. **Health probes, isolated ops/metrics, and slim container `HEALTHCHECK` (Item 14a):** Previously, `arca9-relay` passed every incoming TCP stream straight to `tokio-tungstenite`, which rejects non-WebSocket HTTP requests with `400` before `AuthUpgradeCallback::on_request`. `provider.health_check()` was never called on a readiness route, zero Prometheus metrics existed (`SPEC-008`), and [`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay) (built on `debian:bookworm-slim` without `curl` or `wget`) declared no `HEALTHCHECK`.
3. **Graceful shutdown on `SIGTERM`/`SIGINT` (Item 14b):** Previously, `collab-ws` did not enable `tokio/signal`, `arca9-relay` ran an unbounded accept loop, and background snapshot tasks (`spawn_background_snapshot`) were fire-and-forget. Container restarts and rolling deploys could interrupt in-flight commits, abandon snapshot writes, or fail to release room ownership promptly.
4. **Rolling-deploy safety and fenced room ownership leases (Item 14f):** Previously, single live room per `(document_id, scope_id)` was an unenforced deployment contract (`SPEC-008`). During rolling deploys or transient sticky-routing blips, two relay processes could briefly load the same scope concurrently and risk stale snapshot publication or hidden updates. Lease coordination MUST NOT use PostgreSQL session-scoped advisory locks, which break under transaction-mode poolers such as Supavisor and PgBouncer.
5. **Supported scope purge (Item 14c):** Previously, `DurableDocumentStore` and `arca9-relay` had no supported mechanism to delete one `(document_id, scope_id)` across all provider tables (five base tables plus the operational tables introduced here) while coordinating live rooms, preserving sealed successor scopes, and preventing resurrection by in-flight tickets or offline devices.
6. **Snapshot-bounded `arca_changes` pruning (Item 14e):** Previously, `arca_changes` rows (and filesystem `changes/*.bin` files) grew without bound. Naive row deletion introduces three concrete correctness hazards:
   - **Hazard 1 (Duplicate re-insertion):** `RelayRoom::submit_changes_inner` relied on the `arca_changes` primary key to classify already-accepted changes as `existing_ids`; deleting rows allows resubmitted historical changes to be re-inserted and re-fanned-out.
   - **Hazard 2 (Cursor regression breaking recovery and sealing):** `latest_ingest_cursor` and `postgres_read_seal_and_max_cursor` computed `COALESCE(MAX(ingest_cursor), 0) FROM arca_changes`; pruning up to `snapshot.ingest_cursor` can drop `MAX(ingest_cursor)` to `0 < snapshot.ingest_cursor`, causing `RelayRoom::recover` to reject a valid snapshot and corrupting `seal_scope` cursor checks.
   - **Hazard 3 (Silent cursor skip):** `load_after_cursor` silently skipped over deleted rows without notifying cursor-based consumers (including the future per-scope change feed).

None of these operational capabilities alter canonical CBOR encoding, `ChangeId`, `KernelStateHash`, `SnapshotBlobHash`, `change-body@2`, `canonical-state@4`, `snapshot-blob@4`, `sync-protocol-frame@4` tags `1..=25`, `arcanine_ffi.h`, or frozen wire/environment tokens (`arcanine.v4`, `arcanine.ticket.<jwt>`, `arcanine+jwt`, `ARCANINE_DATABASE_URL`, `ARCANINE_RELAY_BIN`, `ARCANINE_TEST_DATABASE_URL`, `ARCANINE_RELAY_LISTENING`).

## Decision

The six operational capabilities are adopted as a cohesive production operations contract across `collab-provider`, `collab-relay`, `collab-ws`, `arca9-relay`, and [`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay).

### 1. Explicit PostgreSQL Schema Qualification (Item 14d)

1. **Validated `PostgresSchema` newtype:**
   - `collab-provider` defines `PostgresSchema`, validating every schema identifier strictly against `^[a-z_][a-z0-9_]{0,62}$` (1 to 63 lowercase ASCII characters) and rejecting reserved system namespaces (`pg_*` and `information_schema`).
   - `PostgresProviderConfig` accepts `schema: Option<PostgresSchema>` (default `None` for backwards-compatible unqualified access; production deployments SHOULD configure `--postgres-schema arca9` or `ARCA9_POSTGRES_SCHEMA=arca9`).
   - `arca9-relay` exposes `--postgres-schema <SCHEMA>` (falling back to environment variable `ARCA9_POSTGRES_SCHEMA` when the flag is omitted; CLI flag takes precedence). Invalid schema names fail closed at startup with exit code `2`.
2. **Static pre-rendered SQL (`PostgresSql`) — zero `SET search_path`:**
   - At `PostgresProvider` initialization, all DDL and DML statements across all nine provider tables (`arca_changes`, `arca_snapshots`, `arca_latest_snapshots`, `arca_scope_predecessors`, `arca_sealed_scopes`, `arca_purged_scopes`, `arca_scope_compaction`, `arca_room_leases`, `arca_checkpoints`) are pre-rendered into an immutable `PostgresSql` struct.
   - When `schema = Some(s)`, every table, index, and foreign key is statically qualified as `"<s>"."<table>"`, and per-scope transaction locking calls `pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 0))` with lock key `"{s}:{doc_hex}:{scope_hex}"`.
   - When `schema = None`, table references remain unqualified (preserving existing behavior) and `pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 0))` locks `"{doc_hex}:{scope_hex}"`.
   - `PostgresProvider` MUST NEVER execute `SET search_path`, `SET LOCAL search_path`, named `PREPARE` statements, `LISTEN`/`NOTIFY`, temporary tables, or session-scoped advisory locks. All parameterized statements continue to use unnamed extended-protocol `query_typed*` / `execute_typed`, keeping the provider 100% compatible with direct PostgreSQL, PgBouncer, and Supabase Supavisor transaction pooling (port `6543`) even when `ALTER ROLE arca9_relay SET search_path = '';` is enforced.
   - Connection pool hardening: `PostgresProviderConfig` bounds connection establishment and pool checkout timeouts and MAY perform a bounded pre-transaction reconnect retry when a pooled idle TCP connection has been closed cleanly by a pooler before any statement begins.
3. **Least-privilege DDL and `print-postgres-schema`:**
   - `PostgresProvider::install_schema()` and `PostgresProvider::schema_sql(schema: Option<&PostgresSchema>)` (or `schema_sql_for`) MUST NOT emit `CREATE SCHEMA IF NOT EXISTS`. PostgreSQL evaluates database-level `CREATE` privileges on `CREATE SCHEMA IF NOT EXISTS` even when the target schema already exists, which fails under least-privilege application roles.
   - `arca9-relay print-postgres-schema [--postgres-schema <SCHEMA>]` prints the exact schema-qualified DDL to stdout and exits `0` without opening a database connection, enabling out-of-band migrations under a privileged migration role while the runtime role holds only `USAGE` on the schema plus DML and sequence privileges (`SELECT`, `INSERT`, `UPDATE`, `DELETE`, `USAGE`/`SELECT` on `arca_changes_ingest_cursor_seq`) and zero DDL privileges.
4. **Supabase `public` schema isolation guidance:**
   - With Item 14d static schema qualification, `REVOKE USAGE ON SCHEMA public FROM PUBLIC` is **no longer functionally required** for Arca-9 table placement because `PostgresProvider` never consults `search_path`.
   - Operators who additionally revoke `PUBLIC` usage on `public` for defense-in-depth MUST pair that revocation with explicit `GRANT USAGE ON SCHEMA public TO anon, authenticated, service_role, postgres` (plus any host application roles) so Supabase and PostgREST remain operational, alongside `ALTER ROLE arca9_relay SET search_path = '';`.
   - Because `PostgresTlsMode::Require` (default) verifies both CA and hostname via `rustls`, Supabase instances using a custom project CA certificate (`prod-ca-2021.crt`) SHOULD be configured with `--postgres-tls verify-full --postgres-ca-cert <path>`.

### 2. Health Probes, Isolated Ops/Metrics, and Slim `HEALTHCHECK` (Item 14a)

1. **HTTP/WebSocket demux on `--bind`:**
   - Before handing a TCP connection to `tokio-tungstenite`, `collab-ws` peeks/reads at most `16 KiB` of HTTP/1.1 request headers (bounded by `handshake_timeout`) and parses them with `httparse` (already present in `runtime/Cargo.lock`, adding zero external crates).
   - If the request carries a WebSocket upgrade (`Upgrade: websocket`), the already-read prefix bytes plus underlying `TcpStream` are wrapped in `PrefixedStream` and forwarded unmodified to `accept_ws_with_auth` (preserving SPEC-013 dual ticket carriers, subprotocol negotiation, and pre-room-materialization validation).
   - For non-WebSocket `GET` or `HEAD` requests on `--bind`:
     - `/healthz` returns `200 OK` with `application/json` body `{"status":"ok"}`. `/healthz` MUST remain `200 OK` while the relay is draining so orchestrators do not send an early `SIGKILL` during graceful shutdown.
     - `/readyz` returns `503 Service Unavailable` with `{"status":"draining"}` when the relay is draining (Item 14b). Otherwise, it evaluates a **single-flight coalesced `provider.health_check()`** with a `1 s` TTL cache and a `2 s` bounded timeout, returning `200 OK` (`{"status":"ok"}`) when healthy or `503 Service Unavailable` (`{"status":"unhealthy"}`) when unhealthy or timed out. Responses MUST NEVER leak raw SQL errors, file paths, OS errors, or tenant identifiers.
     - Any other non-WebSocket path on `--bind` returns `404 Not Found`. `/metrics` and `/admin/*` MUST NEVER be exposed on `--bind`.
2. **Dedicated `--ops-bind <ADDR>` listener (default disabled):**
   - When `--ops-bind <ADDR>` is configured, `arca9-relay` opens a separate internal HTTP listener serving:
     - `GET`/`HEAD /healthz` and `/readyz` (identical semantics to `--bind`);
     - `GET /metrics` in Prometheus text exposition format (`text/plain; version=0.0.4; charset=utf-8`);
     - Admin scope purge endpoint (`DELETE /admin/v1/scopes/...`, Item 14c) when `--admin-token-env` is also configured.
   - Optional `--ops-bearer-token-env <ENV>` protects `/metrics` (and ops routes as configured) using constant-time bearer token verification; if the flag is set and the environment variable is unset or empty, startup fails closed with exit code `2`.
   - **Strict low-cardinality, tenant-free metrics contract:** `/metrics` MUST emit only bounded, tenant-free gauges and counters with zero `document_id`, `scope_id`, `actor_id`, JWT `sub`, or raw error-message labels:
     - `arca9_relay_up` (gauge)
     - `arca9_relay_draining` (gauge: `0` or `1`)
     - `arca9_relay_rooms_loaded` (gauge)
     - `arca9_relay_sessions_active{mode="embedded"|"thin"}` (gauge)
     - `arca9_relay_blocking_permits_available` (gauge)
     - `arca9_relay_provider_health_ok` (gauge: `0` or `1`)
     - `arca9_relay_ws_upgrades_total{outcome}` (counter)
     - `arca9_relay_commits_total{kind,outcome}` (counter)
     - `arca9_relay_nacks_total{code}` (counter)
     - `arca9_relay_snapshots_total{outcome}` (counter)
     - `arca9_relay_lease_renewals_total{outcome}` (counter)
3. **Built-in `healthcheck` subcommand and slim `Dockerfile.relay` `HEALTHCHECK`:**
   - `arca9-relay healthcheck --url <HTTP_URL> [--timeout-secs <SECS>]` performs a minimal stdlib `TcpStream` HTTP/1.1 `GET` request (no `curl`, `wget`, or TLS client bloat in the slim runtime container), exiting `0` on `2xx` and non-zero otherwise.
   - [`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay) wires:
     ```dockerfile
     HEALTHCHECK --interval=15s --timeout=3s --start-period=5s --retries=3 \
       CMD ["/usr/local/bin/arca9-relay", "healthcheck", "--url", "http://127.0.0.1:8080/readyz"]
     ```

### 3. Graceful Shutdown on `SIGTERM` / `SIGINT` (Item 14b)

1. **Configuration and signal handling:**
   - `collab-ws` enables Tokio's `signal` feature so `arca9-relay` handles `SIGTERM` (Unix) and `SIGINT` (all platforms).
   - CLI flags: `--shutdown-timeout-secs <SECS>` (default `15`) and `--shutdown-flush-snapshots` (default `false`).
2. **Deterministic drain sequence:**
   Upon receiving `SIGTERM` or `SIGINT`, `arca9-relay` executes the following sequence bounded by `--shutdown-timeout-secs`:
   1. Flip `draining = true`: `/readyz` immediately returns `503 {"status":"draining"}`, new WebSocket upgrade attempts on `--bind` are rejected with HTTP `503 Service Unavailable` and `Retry-After: 1`, while `/healthz` continues returning `200 OK`.
   2. Immediately evict idle quiescent rooms and release their Item 14f leases so replacement pods in a rolling deploy can take ownership immediately.
   3. Stop reading new frames from active client sessions and await already-spawned non-cancellable `commit_task`s so durable `Ack` and `CommandResponse` frames complete cleanly without split persistence.
   4. Send protocol `Close` (`FrameType::Close`, tag `13`) followed by WebSocket close code `1001` (`Going Away`) to all active sessions so connectors with `autoReconnect` reconnect seamlessly to a healthy pod.
   5. Await all tracked `spawn_background_snapshot` tasks (and, when `--shutdown-flush-snapshots` is enabled, flush dirty rooms within the remaining deadline).
   6. Release all remaining Item 14f leases (`leased_until = '-infinity'`).
   7. Drop the provider handle (releasing `FileSystemProvider`'s `.arca9-provider.lock` or closing the `PostgresProvider` pool) and exit `0` if drain completed within `--shutdown-timeout-secs`, or `1` if the timeout expired.
   - Orchestrators SHOULD set `terminationGracePeriodSeconds` strictly greater than `--shutdown-timeout-secs` (for example `25`–`30 s` for a `15 s` drain budget).

### 4. Supavisor-Safe Fenced Room Ownership Leases (Item 14f)

1. **Schema and clock authority:**
   - Add table `arca_room_leases` (statically schema-qualified per Item 14d):
     ```sql
     CREATE TABLE IF NOT EXISTS <t_room_leases> (
         document_id BYTEA NOT NULL,
         scope_id BYTEA NOT NULL,
         owner_id BYTEA NOT NULL,
         fencing_generation BIGINT NOT NULL,
         leased_until TIMESTAMPTZ NOT NULL,
         updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
         PRIMARY KEY (document_id, scope_id)
     );
     ```
   - Every relay process generates a fresh random 16-byte `RoomLeaseOwnerId` on boot.
   - In `PostgresProvider`, **all TTL expiration and renewal arithmetic MUST execute using PostgreSQL `now()`** (never relay wall clocks), with **zero session-scoped advisory locks** so leases remain 100% safe behind Supavisor and PgBouncer transaction pooling.
   - `MemoryProvider` and `FileSystemProvider` implement the full lease and write-fencing contract using local clocks so `collab-relay` and `collab-ws` can test contention, expiration, takeover, and fencing deterministically without PostgreSQL.
2. **Acquisition and rolling-deploy handoff:**
   - Before `RelayRoom::recover` runs, the relay acquires `RoomLease { owner_id, fencing_generation, ttl_secs }` via `acquire_room_lease(doc, scope, owner_id, ttl_secs)`.
   - Under `lock_postgres_scope`, `acquire_room_lease` performs an atomic conditional upsert that inserts generation `1` if absent or increments `fencing_generation` monotonically when `leased_until <= now()` (or re-acquiring for the same `owner_id`), rejecting with `ProviderError::LeaseHeld { document_id, scope_id }` whenever another owner holds `leased_until > now()`.
   - When `acquire_room_lease` returns `LeaseHeld`, the relay retries with short backoff for at most `2 s` to absorb a concurrent rolling-deploy pod releasing its lease during Item 14b drain. If still held after `2 s`, the relay rejects the handshake with transient `Nack("BlockingCapacityExhausted")` + `Close` so the client reconnects cleanly to the owning pod.
3. **Batched renewal and self-fencing:**
   - Default lease TTL is `--room-lease-ttl-secs 15`, renewed every `ttl / 3` (`5 s` by default).
   - `renew_room_leases(owner_id, &[(doc, scope, fencing_generation)], ttl_secs)` renews all loaded rooms in **one single SQL round-trip** via:
     ```sql
     UPDATE <t_room_leases> AS t
     SET leased_until = pg_catalog.now() + ($5::bigint * INTERVAL '1 second'),
         updated_at = pg_catalog.now()
     FROM ROWS FROM (
       pg_catalog.unnest($1::bytea[]),
       pg_catalog.unnest($2::bytea[]),
       pg_catalog.unnest($3::bigint[])
     ) AS v(document_id, scope_id, fencing_generation)
     WHERE t.document_id = v.document_id
       AND t.scope_id = v.scope_id
       AND t.owner_id = $4
       AND t.fencing_generation = v.fencing_generation
       AND t.leased_until > pg_catalog.now()
     RETURNING t.document_id, t.scope_id;
     ```
   - Any loaded room absent from `RETURNING` (or whose renewal fails past lease expiry) is immediately self-fenced: its sessions receive `Close` + WS `1001` and the room is evicted from memory.
4. **Zero-extra-RTT database write fencing:**
   - `DurableDocumentStore` adds fenced write variants (`append_validated_batch_fenced`, `compare_and_swap_snapshot_fenced`, `seal_scope_fenced`, `record_scope_predecessor_fenced`, each taking `lease: Option<&RoomLease>`); existing unfenced methods delegate with `None` for backwards compatibility.
   - In `PostgresProvider`, when `lease = Some(l)`, the write transaction folds a `LEFT JOIN <t_room_leases>` predicate (`owner_id = l.owner_id AND fencing_generation = l.fencing_generation AND leased_until > now()`) directly into `postgres_read_scope_write_state` inside `append_decoded` (adding **zero extra network round-trips**) and into the single transaction of `compare_and_swap_snapshot`, `seal_scope`, and `record_scope_predecessor`. If the lease is absent, expired, or superseded by a higher `fencing_generation`, the transaction rolls back with `ProviderError::LeaseLost { document_id, scope_id, expected_generation }`.
   - Upon `LeaseLost`, the relay sends `Nack("ProviderUnavailable")` + `Close` to affected sessions and immediately evicts the room from memory.
5. **Release, defaults, and multi-pod routing boundary:**
   - On idle room eviction or Item 14b shutdown, `release_room_lease` sets `leased_until = '-infinity'` (matching `owner_id` and `fencing_generation`), **never deleting the row**, so `fencing_generation` remains strictly monotonic across handoffs.
   - Leases are **enabled by default** whenever `--provider postgres` is selected; `--no-room-leases` provides an explicit opt-out for controlled single-instance or diagnostic setups.
   - Leases guarantee single-writer safety during rolling deploys and transient routing blips; scaling beyond one active relay pod still requires sticky routing by `(document_id, scope_id)` (leases do not turn the relay into multi-master pub/sub).

### 5. Supported Scope Purge (Item 14c)

1. **Admin-only surfaces (never a client WebSocket wire frame):**
   - Scope purge MUST NOT be exposed as a `sync-protocol-frame` message or authorized by Room Tickets.
   - **Online HTTP admin endpoint (on `--ops-bind` ONLY):** `DELETE /admin/v1/scopes/{doc_hex}/{scope_hex}[?mode=tombstone|hard-delete]` (default `mode=tombstone`). Requires explicit `--admin-token-env <ENV>` verified with constant-time comparison against `Authorization: Bearer <token>`. If `--admin-token-env` is unset, admin purge routes fail closed (`403`/`503` disabled).
   - **Offline CLI subcommand:** `arca9-relay purge-scope --document-id <HEX> --scope-id <HEX> [--mode tombstone|hard-delete] [--force]` (using standard `--provider`, `--data-dir` / `--database-url` / `--postgres-schema` flags). Refuses to purge if `provider.has_active_room_lease(doc, scope)` is `true` unless `--force` is explicitly supplied.
2. **Live-room coordination:**
   - Before invoking `provider.purge_scope` on a live relay, the relay reserves `(doc, scope)` in its room table in a `Purging` state (blocking new joins with terminal `Nack("Forbidden", "scope has been purged")`).
   - If the room is loaded, the relay stops new frame ingestion, awaits every in-flight `commit_task` **and** every in-flight `spawn_background_snapshot` task (preventing post-delete ghost re-insertion), evicts active sessions with terminal `Nack("Forbidden", "scope has been purged")` + `Close` + WebSocket close code `1008` (`Policy Violation`), releases/removes the room slot, and then executes `provider.purge_scope(doc, scope, mode)`.
3. **Atomic deletion, lineage scope boundary, and resurrection defense:**
   - Add table `arca_purged_scopes` (schema-qualified per Item 14d):
     ```sql
     CREATE TABLE IF NOT EXISTS <t_purged_scopes> (
         document_id BYTEA NOT NULL,
         scope_id BYTEA NOT NULL,
         purged_at TIMESTAMPTZ NOT NULL DEFAULT now(),
         PRIMARY KEY (document_id, scope_id)
     );
     ```
   - `provider.purge_scope(doc, scope, mode) -> PurgeScopeOutcome { deleted_changes, deleted_snapshots, tombstoned, already_purged }` executes in one atomic provider transaction (or exclusive lock + atomic filesystem removal) deleting **only** rows keyed by `(document_id, scope_id)` across `arca_changes`, `arca_snapshots`, `arca_latest_snapshots`, `arca_scope_predecessors`, `arca_sealed_scopes`, `arca_scope_compaction`, and `arca_room_leases`. Sealed successor scopes (which hold distinct `scope_id` values) remain untouched; hosts performing full-lineage erasure enumerate active scopes via `provider.list_scopes(document_id)` (which excludes tombstone-only scopes) and purge each scope explicitly.
   - **`PurgeMode::Tombstone` (default):** Upserts a zero-PII `(document_id, scope_id, purged_at)` row in `arca_purged_scopes` (idempotent when already purged). Every write, lease, and recovery path (`append_validated_batch*`, `compare_and_swap_snapshot*`, `seal_scope*`, `record_scope_predecessor*`, `acquire_room_lease`, `RelayRoom::recover*`) MUST fail closed with `ProviderError::ScopePurged { document_id, scope_id }`, mapped by the relay to terminal `Nack("Forbidden", "scope has been purged")`. In `PostgresProvider`, the tombstone check (`EXISTS(SELECT 1 FROM <t_purged_scopes> ...)`) is folded into `postgres_read_scope_write_state` at zero extra round-trips.
   - **`PurgeMode::HardDelete`:** Deletes all scope rows **and** removes any `arca_purged_scopes` row, enabling deterministic test cleanup and explicit ID reuse when the host guarantees no stale tickets or offline replicas remain.
   - **Anchors, comments, and references:** Because comments and text anchors live inside canonical scope state (`SPEC-010`), they are erased atomically with the scope. Cross-document `SoftLoadable` references pointing to a purged scope resolve cleanly as unresolved (`SPEC-003` section 5). Offline devices attempting to reconnect with cached history or in-flight tickets are rejected with `Forbidden` under `Tombstone` mode and cannot silently resurrect deleted content.

### 6. Snapshot-Bounded `arca_changes` Pruning (Item 14e)

1. **Durable compaction watermark table (`arca_scope_compaction`):**
   - Add table `arca_scope_compaction` (schema-qualified per Item 14d, with deterministic FS and Memory equivalents):
     ```sql
     CREATE TABLE IF NOT EXISTS <t_scope_compaction> (
         document_id BYTEA NOT NULL,
         scope_id BYTEA NOT NULL,
         pruned_through_cursor BIGINT NOT NULL DEFAULT 0,
         high_water_cursor BIGINT NOT NULL DEFAULT 0,
         pruned_actor_max BYTEA NOT NULL,
         pruned_at TIMESTAMPTZ NOT NULL DEFAULT now(),
         PRIMARY KEY (document_id, scope_id)
     );
     ```
   - `pruned_actor_max` stores the deterministic mapping `ActorId -> u64` of the highest `actor_sequence` pruned per actor for `(document_id, scope_id)`.
   - `DurableDocumentStore` exposes `compaction_state(doc, scope) -> ScopeCompactionState` and `prune_changes(doc, scope, policy, chunk_size) -> PruneChangesReport`.
2. **Resolution of all three pruning hazards:**
   - **Hazard 1 (Duplicate re-insertion and fork integrity):**
     - `RelayRoom::submit_changes_inner` classifies incoming changes whose `(actor_id, actor_sequence)` is already satisfied by the live runtime's `actor_clock` with an identical `ChangeId` as `existing_ids` before invoking `provider.append_validated_batch*` (never re-inserting or re-fanning-out historical duplicates), while still detecting and rejecting any differing `ChangeId` at the same `(actor_id, actor_sequence)` as an `ActorFork`.
     - Inside `MemoryProvider`, `FileSystemProvider`, and `PostgresProvider`, `append_decoded` enforces the `pruned_actor_max` guard: any incoming change whose `actor_sequence <= pruned_actor_max[actor_id]` MUST NOT be re-inserted into `arca_changes`, preserving sequence monotonicity and preventing duplicate log resurrection even if called outside a hydrated room.
   - **Hazard 2 (Non-regressing high-water cursor and verified covering snapshot):**
     - `latest_ingest_cursor` and `postgres_read_scope_write_state` MUST compute:
       ```sql
       GREATEST(COALESCE(MAX(ingest_cursor), 0), COALESCE(compaction.high_water_cursor, 0))
       ```
       (and the identical max invariant in `MemoryProvider` and `FileSystemProvider`) so `RelayRoom::recover` and `seal_scope` never observe cursor regression after pruning.
     - Before advancing `pruned_through_cursor` or deleting any change rows, `prune_changes` MUST load the latest covering `SnapshotRecord`, verify its `SnapshotBlobHash`, run full `Snapshot::decode_canonical(&snapshot.snapshot_bytes)` admission, and verify its recomputed canonical state hash matches. If no snapshot exists, `prune_changes` prunes zero rows cleanly; if the latest snapshot is corrupt or fails canonical decode, `prune_changes` MUST fail loudly and prune zero rows rather than truncating the change log behind an unrecoverable snapshot.
   - **Hazard 3 (Explicit cursor expiration instead of silent skip):**
     - `load_after_cursor(doc, scope, after_cursor, limit)` MUST fail with typed `ProviderError::CursorPruned { requested_cursor, pruned_through_cursor }` whenever `pruned_through_cursor > 0 && after_cursor < pruned_through_cursor`.
     - During `RelayRoom::recover`, a valid snapshot at `snap.ingest_cursor >= pruned_through_cursor` loads tail changes starting at `snap.ingest_cursor` cleanly. Any catch-up path or cursor feed (Wave 4 Item 5) requesting a cursor strictly below `pruned_through_cursor` observes `CursorPruned` and falls back cleanly to snapshot transfer (`SnapshotStart` / `SnapshotChunk` + post-snapshot tail) or emits `FeedCursorExpired`.
3. **Pruning policy, retention bounds, and chunked deletion:**
   - **Default policy:** `PruneChangesPolicy::Never` (`--prune-changes-policy never`). Automatic log pruning is strictly opt-in (`SPEC-011`).
   - **Opt-in policy:** `PruneChangesPolicy::SnapshotAge { min_age_secs, retain_tail }` configured via `--prune-changes-policy snapshot-age`, `--prune-changes-min-age-secs <SECS>`, and `--prune-changes-retain-tail <ROWS>` (default `1024`), plus offline/on-demand CLI `arca9-relay prune-changes`.
   - Every prune pass computes the safe cutoff:
     ```text
     cutoff_cursor = min(
       verified_snapshot.ingest_cursor,
       age_eligible_max_cursor,
       high_water_cursor.saturating_sub(retain_tail)
     )
     ```
     advances `pruned_through_cursor = max(old, cutoff_cursor)` and `high_water_cursor = max(old, current_high_water)`, merges `actor_id -> max(actor_sequence)` of pruned rows into `pruned_actor_max`, and deletes rows with `ingest_cursor <= cutoff_cursor` in vacuum-friendly chunks (default `1,000` rows per chunk in PostgreSQL).
   - **Offline replica retention contract:** Because `snapshot-blob@4` preserves complete `actor_clock` identity and direct dependencies for every included actor sequence (`SPEC-011`, `ADR-0025`), pruning `arca_changes` rows covered by a verified snapshot does **not** impose an offline merge cliff on embedded replicas: a replica reconnecting after log pruning receives `SnapshotStart` + `SnapshotChunk` + post-snapshot tail and still merges unsent offline changes cleanly against canonical state while preserving exact `ActorFork` detection. Only cursor-indexed delta readers below `pruned_through_cursor` must resync from the latest snapshot or a full read.

## Alternatives considered

1. **Using `SET search_path` or `CREATE SCHEMA IF NOT EXISTS` in `PostgresProvider`.** Rejected: `SET search_path` leaks session state across PgBouncer / Supavisor transaction pooling backends, and `CREATE SCHEMA IF NOT EXISTS` triggers a database-level `CREATE` privilege check even when the schema exists, breaking least-privilege runtime database roles.
2. **Exposing `/metrics` on `--bind` or installing `curl`/`wget` in `deploy/Dockerfile.relay`.** Rejected: exposing `/metrics` or `/admin/*` on the public WebSocket port widens reconnaissance and DoS surfaces; installing `curl` or `wget` adds unnecessary packages and CVE surface to the slim non-root container when a minimal stdlib `arca9-relay healthcheck` subcommand works directly against `/readyz`.
3. **PostgreSQL session-scoped advisory locks (`pg_advisory_lock`) for room ownership leases.** Rejected: session locks break immediately under Supavisor and PgBouncer transaction pooling (port `6543`), where backend connections rotate between transactions, and lack monotonic fencing generations to prevent delayed writes after a network partition.
4. **Exposing scope purge as a `sync-protocol-frame` message or defaulting to hard delete.** Rejected: destructive deletion is an administrative lifecycle operation, not a collaborative client frame; defaulting to `HardDelete` would allow in-flight Room Tickets or reconnecting offline replicas to silently resurrect a deleted document.
5. **Deleting `arca_changes` rows directly with SQL (`DELETE FROM arca_changes WHERE ...`) without `arca_scope_compaction`.** Rejected: breaks duplicate suppression (`Hazard 1`), drops `MAX(ingest_cursor)` below `snapshot.ingest_cursor` breaking recovery and sealing (`Hazard 2`), risks truncating history behind a corrupt snapshot, and silently skips rows for cursor consumers (`Hazard 3`).
6. **Multi-master active-active room writes across multiple relay pods without sticky routing.** Rejected for this milestone: requires cross-pod pub/sub, distributed presence fan-out, and cross-pod thin-session coordination; fenced leases already provide complete safety for rolling deploys and routing blips at zero extra DB RTTs per write.

## Consequences

- **Zero canonical / wire / C ABI churn:** `change-body@2`, `canonical-state@4`, `snapshot-blob@4`, `sync-protocol-frame@4`, `arcanine_ffi.h`, and all frozen wire/environment tokens remain 100% unchanged and byte-identical.
- **`collab-provider`:** Adds `PostgresSchema`, static `PostgresSql` qualification across all 9 tables (including `arca_checkpoints`), `PostgresProvider::schema_sql`, `RoomLeaseOwnerId`, `RoomLease`, `PurgeMode`, `PurgeScopeOutcome`, `PruneChangesPolicy`, `ScopeCompactionState`, `PruneChangesReport`, new `ProviderError` variants (`LeaseHeld`, `LeaseLost`, `ScopePurged`, `CursorPruned`), and full `MemoryProvider` / `FileSystemProvider` / `PostgresProvider` implementations.
- **`collab-relay`:** Threads active `RoomLease` through fenced room writes, maps `LeaseLost` / `ScopePurged` / `CursorPruned` cleanly, and splits known `actor_clock` duplicates before provider append.
- **`collab-ws` & `arca9-relay`:** Adds HTTP/WS demux on `--bind` (`/healthz`, `/readyz`), dedicated `--ops-bind` (`/healthz`, `/readyz`, `/metrics`, `DELETE /admin/v1/scopes/...`), `tokio/signal` `SIGTERM`/`SIGINT` drain, batched lease renewal + self-fencing, live-room `Purging` coordination, and subcommands `healthcheck`, `print-postgres-schema`, `purge-scope`, and `prune-changes`.
- **[`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay):** Adds built-in `HEALTHCHECK` invoking `/usr/local/bin/arca9-relay healthcheck --url http://127.0.0.1:8080/readyz` with zero added OS packages.
- **Specification & documentation updates:**
  - [SPEC-008](../specs/008-sync-relay.md): documents health/ops probes, graceful drain, fenced room leases, and admin purge coordination.
  - [SPEC-009](../specs/009-storage-provider-contract.md): documents explicit schema qualification, least-privilege DDL, room leases, scope purge, and change-log pruning contracts.
  - [SPEC-011](../specs/011-snapshots-compaction.md): documents snapshot-bounded `arca_changes` pruning and verified-snapshot watermark invariants.
  - [OPEN_QUESTIONS.md](../OPEN_QUESTIONS.md): resolves production retention items 1, 2, 3, and 5.
  - [docs/getting-started.md](../docs/getting-started.md) and [docs/arm64-builds.md](../docs/arm64-builds.md): document production flags, schema isolation, Supabase/Supavisor setup, probes, leases, purge, and pruning.

## Revisit when

- Wave 4 introduces `FeedSubscribe` / `FeedCursorExpired` (consuming `ProviderError::CursorPruned`) and pinned named checkpoints (`arca_checkpoints` referencing `arca_snapshots ON DELETE RESTRICT`, coordinated with `purge_scope` and `SnapshotRetention`).
- Multi-pod horizontal scaling beyond sticky-routed single-room ownership requires cross-pod pub/sub fan-out or automatic room migration handoff protocols.
- `SPEC-011` Level 4/5 in-place canonical-state history or tombstone GC (beyond `ADR-0026` clean-genesis successor sealing) is commissioned as a future canonical-state epoch.
