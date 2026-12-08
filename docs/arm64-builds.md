# ARM64 Target Codegen & Server Build Guide

This document defines the supported ARM64 code generation profiles for Arca-9's
Apple client libraries (`CArca9FFI.xcframework`) and Linux ARM64 relay server
(`arca9-relay`). Every profile preserves bit-for-bit canonical determinism
across architectures.

All target defaults below were verified against the workspace MSRV toolchain
(`rustc 1.95.0`; see [`docs/ci.md`](ci.md)).

## 1. Apple Silicon & iOS / iPadOS 26 (`CArca9FFI.xcframework`)

`tools/build_apple_xcframework.py` builds the 3-slice static
`CArca9FFI.xcframework` (`macos-arm64`, `ios-arm64`, `ios-arm64-simulator`)
at deployment target `26.0` (`MACOSX_DEPLOYMENT_TARGET=26.0`,
`IPHONEOS_DEPLOYMENT_TARGET=26.0`).

| Slice | Rust target triple | `rustc 1.95.0` default CPU | Effective build target CPU | Key ARM64 extensions |
| --- | --- | --- | --- | --- |
| `macos-arm64` | `aarch64-apple-darwin` | Apple Silicon baseline | Native target default | 28 features (`lse`, `sha2`, `sha3`, `crc`, `rcpc`, `rcpc2`, `neon`, `aes`, `dotprod`, ...) |
| `ios-arm64-simulator` | `aarch64-apple-ios-sim` | `apple-a12` | Native target default (`apple-a12`) | 18 features (`lse`, `sha2`, `crc`, `rcpc`, `neon`, `aes`, ...) |
| `ios-arm64` | `aarch64-apple-ios` | `apple-a7` (`aes`, `neon`, `pmuv3`, `sha2` only) | **`-C target-cpu=apple-a12`** (injected by `build_apple_xcframework.py`) | Matches `ios-arm64-simulator`: adds ARMv8.1 `lse`, `crc`, `rcpc`, `fp16`, `paca`, `pacg` |

### Why `apple-a12` (and not `apple-a13`)

`ios-arm64` with `IPHONEOS_DEPLOYMENT_TARGET=26.0` ships a single arm64 device
slice for both **iOS 26** (A13+ iPhones) and **iPadOS 26**, which continues to
support A12-class iPads (iPad 8th gen, iPad Air 3, iPad mini 5, iPad Pro 2018).

- Leaving `aarch64-apple-ios` at rustc's `apple-a7` default forces workspace
  atomic operations (`Arc`, `RwLock`, `AtomicBool`, `OnceLock`) to emit ARMv8.0
  LL/SC retry loops (`ldaxr`/`stlxr`) instead of single-instruction ARMv8.1 LSE
  atomics (`cas*`, `ldadd*`, `swp*`).
- Raising the slice to `apple-a13` would allow instructions unsupported on A12
  iPads and crash with `SIGILL` on iPadOS 26 A12 hardware.
- Targeting **`apple-a12`** is the universal iOS 26 / iPadOS 26 hardware floor:
  it unlocks ARMv8.1 LSE atomics, `crc`, and `rcpc` while staying safe on every
  supported iOS 26 and iPadOS 26 device and matching `aarch64-apple-ios-sim`.

`tools/build_apple_xcframework.py` appends `-C target-cpu=apple-a12` only for
`aarch64-apple-ios`, preserves any existing caller `RUSTFLAGS`, and respects an
explicit caller `-C target-cpu=...` override without duplicating flags.

### Release vs. development builds

`python3 tools/build_apple_xcframework.py` defaults to Cargo's `dev` profile
with `CARGO_PROFILE_DEV_DEBUG=0` for fast local iteration. Always pass
`--release` when producing shipping artifacts or release-grade libraries
(`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`):

```bash
# Shipping / optimized 3-slice static XCFramework
python3 tools/build_apple_xcframework.py --release

# Verify slice manifest, headers (`arcanine_ffi.h`), and minos 26.0 across all 3 slices
python3 tools/build_apple_xcframework.py --check

# Also verify workspace collab_* objects emit ARMv8.1 LSE atomics with zero LL/SC loops
python3 tools/build_apple_xcframework.py --check --check-lse
```

To inspect hardware SHA-256 (`sha256h`/`sha256h2`/`sha256su0`/`sha256su1`) and
LSE atomic instructions directly on macOS:

```bash
otool -tV connectors/swiftui/build/CArca9FFI.xcframework/ios-arm64/libcollab_ffi.a \
  | grep -E 'sha256(h|h2|su0|su1)' | head -n 20
```

## 2. Linux ARM64 Server (`arca9-relay` on `aarch64-unknown-linux-gnu`)

On `aarch64-unknown-linux-gnu`, `rustc 1.95.0` defaults to `target-cpu=generic`
with only `neon` enabled (`lse`, `sha2`, `crc`, and `rcpc` are off at compile
time). Choose one of the two profiles below according to your deployment model
(or build the containerized image with [`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay)).

### A. Portable Linux ARM64 binary (any ARMv8.0+ host)

Use this profile for distributable release binaries, multi-cloud container
images, or unknown ARM64 hardware:

```bash
RUSTFLAGS="-C target-feature=+outline-atomics" \
  cargo build --manifest-path runtime/Cargo.toml --locked --release \
  --target aarch64-unknown-linux-gnu -p collab-ws --bin arca9-relay
```

- `+outline-atomics` emits out-of-line atomic helpers that dispatch to ARMv8.1
  LSE instructions at runtime when supported by the host CPU and fall back to
  LL/SC on ARMv8.0 hardware.
- Workspace `sha2` (`0.11`) enables runtime-dispatched ARMv8 hardware SHA-256
  (`aarch64_sha2` via `cpufeatures`) by default on `aarch64`, so portable
  binaries automatically use `sha256h`/`h2`/`su0`/`su1` when the host exposes
  the `sha2` feature and fall back cleanly otherwise.

### B. Controlled cloud ARM64 container deployments

When the container fleet runs on known ARM64 server microarchitectures (AWS
Graviton, Ampere Altra / AmpereOne, OCI/Fly/Cloudflare ARM64 nodes), compile
directly for the fleet's guaranteed CPU floor to inline LSE atomics, `crc`,
`rcpc`, and microarchitectural scheduling:

| Deployment fleet | Recommended `RUSTFLAGS` |
| --- | --- |
| Portable cloud ARMv8.3-A server floor (Graviton2+, Altra+, Neoverse N1/N2/V1/V2, AmpereOne) | `RUSTFLAGS="-C target-feature=+lse,+sha2,+crc,+rcpc"` |
| AWS Graviton2 / Ampere Altra | `RUSTFLAGS="-C target-cpu=neoverse-n1"` |
| AWS Graviton3 | `RUSTFLAGS="-C target-cpu=neoverse-v1"` |
| AWS Graviton4 | `RUSTFLAGS="-C target-cpu=neoverse-v2"` |
| AmpereOne | `RUSTFLAGS="-C target-cpu=ampere1"` |

Example release build for a controlled Graviton3 container image:

```bash
RUSTFLAGS="-C target-cpu=neoverse-v1" \
  cargo build --manifest-path runtime/Cargo.toml --locked --release \
  --target aarch64-unknown-linux-gnu -p collab-ws --bin arca9-relay
```

To verify emitted hardware SHA-256 and LSE instructions in an ELF binary (using
`llvm-objdump`, or GNU `objdump -d` as an alternative):

```bash
llvm-objdump --disassemble --arch-name=aarch64 \
  runtime/target/aarch64-unknown-linux-gnu/release/arca9-relay \
  | grep -E '\b(sha256h|ldaddal|casal|swpal)\b' | head -n 30
```

## 3. Prohibited Flags & Safety Warnings

- **NEVER pass `--cfg sha2_256_backend="aarch64-sha2"` on `sha2 0.11.0`.**
  Upstream `sha2 0.11.0` has a compile-time signature defect (`[u64; 8]`) in
  that manual backend override branch. Always rely on `sha2 0.11`'s default
  runtime-dispatched `aarch64_sha2` backend.
- **NEVER set `-C target-cpu=native` for cross-machine release artifacts or
  published container images.** A binary built with `native` on a newer host
  (for example Apple M4 or AWS Graviton4 / `neoverse-v2`) can emit instructions
  that trap with `SIGILL` on older ARM64 CPUs in the same deployment fleet.

## 4. Bit-for-Bit Cross-Architecture Determinism Contract

Target CPU and feature flags affect only instruction selection and scheduling;
they MUST NEVER alter any canonical byte representation or digest. Every ARM64
build profile above is contractually required to produce bit-for-bit identical
outputs for:

- Deterministic CBOR encoding (`collab-codec`),
- Domain-separated `ChangeId`, `KernelStateHash`, `SnapshotBlobHash`, and
  `official_registry_sha256`,
- Canonical snapshots and replay outcomes across `aarch64-apple-darwin`,
  `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `aarch64-unknown-linux-gnu`,
  `x86_64-unknown-linux-gnu`, `wasm32-unknown-unknown`, and the independent
  Python golden oracle (`python3 tools/oracle/verify.py`).

Cross-architecture canonical hash identity across `x86_64` Linux, `aarch64`
Linux, and `aarch64` macOS is enforced in CI by the `Cross-architecture
identity` gate (see [`docs/ci.md`](ci.md)). Performance measurement and
benchmarking campaigns remain governed by the execution safety gate in
[`docs/performance.md`](performance.md).

## 5. PostgreSQL Provider, Connection Pooling & Supabase / PgBouncer Compatibility

### Verified `postgres 0.19.14` / `tokio-postgres 0.7.18` Wire Behavior

- `postgres::Client::query` / `query_one` / `query_opt` / `execute` with `&str`
  call `tokio_postgres::prepare::prepare()`, allocating an incrementing named
  prepared statement (`s0`, `s1`, ...) in **two round-trips**
  (`Parse("sN") + Describe('S', "sN") + Sync`, then `Bind + Execute + Sync`),
  followed by `Close('S', "sN") + Sync` on drop. Named session-scoped statements
  conflict with transaction-mode connection poolers when backends rotate between
  transactions.
- `postgres::Client::query_typed` / `query_typed_one` / `query_typed_opt` /
  `execute_typed` (and the matching `Transaction` / `GenericClient` methods)
  pipeline `Parse("", sql, param_oids) + Bind("", ...) + Describe('S', "") +
  Execute("", 0) + Sync` in a **single wire round-trip** using the unnamed
  extended-protocol statement `""`, emitting zero `Close` messages.
- `Transaction::start` / `commit` / `rollback` use simple-query `batch_execute`
  (`START TRANSACTION` / `COMMIT` / `ROLLBACK`), and scope serialization uses
  transaction-scoped `pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 0))`
  keyed on `"{schema}:{doc_hex}:{scope_hex}"` (or `"{doc_hex}:{scope_hex}"`
  when unqualified), never session-scoped advisory locks and never
  `SET search_path`.

### Explicit Schema Qualification & Supabase `public` Schema Isolation (`ADR-0031`)

- Configure an isolated schema via `--postgres-schema <SCHEMA>` or
  `ARCA9_POSTGRES_SCHEMA` (validated against `^[a-z_][a-z0-9_]{0,62}$`,
  rejecting `pg_*` and `information_schema`; recommended production value:
  `arca9`). Every DDL/DML statement across all nine tables (`arca_changes`,
  `arca_snapshots`, `arca_latest_snapshots`, `arca_scope_predecessors`,
  `arca_sealed_scopes`, `arca_purged_scopes`, `arca_scope_compaction`,
  `arca_room_leases`, `arca_checkpoints`) is statically pre-rendered as
  `"<schema>"."<table>"`.
- Generate schema-qualified DDL out-of-band without opening a database
  connection via:
  ```bash
  arca9-relay print-postgres-schema --postgres-schema arca9
  ```
  Neither `print-postgres-schema` nor `--postgres-install-schema` emits
  `CREATE SCHEMA IF NOT EXISTS`, so a privileged migration role creates the
  schema and runs DDL while the runtime role (`arca9_relay`) holds zero DDL
  privileges and may enforce `ALTER ROLE arca9_relay SET search_path = '';`.
- **Supabase & Supavisor guidance:**
  - Supavisor transaction pooling (port `6543`, `<role>.<project_ref>`
    usernames) is supported end-to-end across schema qualification, fenced room
    leases, scope purge, and change-log pruning (zero named `PREPARE`, zero
    `SET search_path`, zero session advisory locks).
  - For Supabase's custom project CA (`prod-ca-2021.crt`), configure
    `--postgres-tls verify-full --postgres-ca-cert <path>`.
  - With `--postgres-schema arca9`, `REVOKE USAGE ON SCHEMA public FROM PUBLIC`
    is no longer functionally required for table placement. If revoked for
    defense-in-depth, explicitly re-grant `USAGE ON SCHEMA public` to `anon`,
    `authenticated`, `service_role`, `postgres`, and any host application roles
    so PostgREST and Supabase services continue operating.

### Deployment Modes, Probes, Leases, Shutdown, Purge & Pruning (`ADR-0031`)

Because `PostgresProvider` executes all parameterized SQL via `query_typed*` /
`execute_typed` with built-in PostgreSQL parameter OIDs (`BYTEA`, `BYTEA_ARRAY`,
`TEXT`, `INT4`, `INT8`) and transaction-scoped advisory locks:

- **Direct PostgreSQL** and **Supabase Supavisor session mode (port 5432)** are
  supported with zero prepared-statement leaks and halved per-query round-trips.
- **PgBouncer and Supabase Supavisor transaction pooling mode (port 6543)** are
  supported out of the box with zero named prepared statements (`sN`), zero
  `SET search_path`, and zero session-level locks.
- **Fenced room ownership leases (`--room-lease-ttl-secs 15`, enabled by
  default on `--provider postgres`; opt out via `--no-room-leases`):**
  `arca_room_leases` computes all TTLs using PostgreSQL `now()`, renews all
  loaded rooms every `ttl/3` in one batched `UPDATE ... FROM UNNEST(...)`
  round-trip, folds write fencing into existing SQL transactions at zero extra
  RTTs (`ProviderError::LeaseLost`), and releases leases via
  `leased_until = '-infinity'` to preserve monotonic `fencing_generation`. Keep
  sticky routing by `(document_id, scope_id)` on multi-pod deployments.
- **Health probes, isolated ops/metrics & container `HEALTHCHECK`:** `--bind`
  demultiplexes WebSocket upgrades and non-WS `/healthz` (`200`, staying `200`
  during drain) / `/readyz` (`503` during drain else coalesced
  `provider.health_check()`, `1 s` TTL / `2 s` timeout) without exposing
  `/metrics`. Pass `--ops-bind <ADDR>` (with optional
  `--ops-bearer-token-env`) for tenant-free Prometheus `/metrics`.
  [`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay) runs
  `arca9-relay healthcheck --url http://127.0.0.1:8080/readyz` with zero `curl`
  or `wget` packages.
- **Graceful `SIGTERM`/`SIGINT` drain:** Configure `--shutdown-timeout-secs`
  (default `15`; optional `--shutdown-flush-snapshots`) strictly below your
  orchestrator's `terminationGracePeriodSeconds`.
- **Admin scope purge & opt-in change-log pruning:** Enable online purge on
  `--ops-bind` via `--admin-token-env <ENV>`
  (`DELETE /admin/v1/scopes/{doc_hex}/{scope_hex}[?mode=tombstone|hard-delete]`)
  or run offline `arca9-relay purge-scope`. Opt into snapshot-bounded
  `arca_changes` pruning with `--prune-changes-policy snapshot-age`
  (`--prune-changes-min-age-secs`, `--prune-changes-retain-tail`, default
  `1024`) or `arca9-relay prune-changes` (default policy is `never`).
- On multi-room deployments, size `--postgres-pool-size` (default `8`) alongside
  `--blocking-permits` (default `64`) and your database connection ceiling so
  concurrent room commits do not serialize on pool checkout:

```bash
arca9-relay --bind 0.0.0.0:8080 \
  --ops-bind 127.0.0.1:9090 \
  --ops-bearer-token-env ARCA9_OPS_TOKEN \
  --admin-token-env ARCA9_ADMIN_TOKEN \
  --multi-room --provider postgres \
  --postgres-schema arca9 \
  --database-url "$ARCANINE_DATABASE_URL" \
  --postgres-tls verify-full \
  --postgres-ca-cert /etc/arca9/prod-ca-2021.crt \
  --postgres-pool-size 32 \
  --blocking-permits 64 \
  --room-lease-ttl-secs 15 \
  --shutdown-timeout-secs 15 \
  --require-auth \
  --auth-keyring-file /etc/arca9/keyring.json
```

See [`adrs/0031-relay-and-provider-production-operations.md`](../adrs/0031-relay-and-provider-production-operations.md)
for the normative operational contract.
