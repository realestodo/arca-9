# Getting Started with Arca-9 (`v0.1.0-alpha.10`)

**Arca-9** is a deterministic, provider-agnostic, native-first collaborative
backoffice engine (`v0.1.0-alpha.10`, MIT License) paired with lightweight native
and web clients so humans and AI agents collaborate over the same canonical
document graph.

This guide walks through all four pillars of the release:

1. [What Arca-9 Is](#1-what-arca-9-is)
2. [Engine & Sync Relay (`arca9-relay`)](#2-engine--sync-relay-arca9-relay)
3. [Swift Integrator (`Arca9SwiftUI` & `Arca9Client` — macOS 26 / iOS 26)](#3-swift-integrator-arca9swiftui--arca9client--macos-26--ios-26)
4. [TypeScript & React Integrator (`@arca9/collab` & `@arca9/react`)](#4-typescript--react-integrator-arca9collab--arca9react)
5. [Declarable Extensions (`131` Custom Blocks) & AI Agents](#5-declarable-extensions-131-custom-blocks--ai-agents)
6. [Verification Commands](#6-verification-commands)

For named cursors and remote selections, see [Collaborative presence](#collaborative-presence).

---

## 1. What Arca-9 Is

Arca-9 separates collaborative document semantics from storage and identity:

- **One deterministic kernel:** A Rust core (`runtime/`) owns strict canonical
  CBOR encoding, domain-separated SHA-256 `ChangeId` / `KernelStateHash` /
  `SnapshotBlobHash` digests, causal change DAGs, run-compressed `RText` (14
  inline marks, 4 inline atom kinds, durable gap anchors, and first-class
  comment threads), a 24-definition Plate-parity component catalog, per-session
  undo/redo, and sealed-scope lineage (`ADR-0026`).
- **Two client topologies over one wire protocol (`sync-protocol-frame` v4):**
  1. **Embedded local-first clients** (`Arca9SwiftUI` over
     `CArca9FFI.xcframework`; `@arca9/collab` and `@arca9/react` over
     `collab-wasm`): instant offline local commits, automatic delta or
     snapshot-plus-tail catch-up, and quiescent state-hash verification.
  2. **Thin clients** (`Arca9Client` in pure Swift with zero FFI;
     `@arca9/collab/client` and `@arca9/react/client` with zero WASM): speak
     directly to `arca9-relay` using commands, canonical reads, per-session
     undo/redo, and incremental `PatchPush` fan-out.
- **Provider-agnostic persistence & authentication:** Storage providers
  (`memory`, `filesystem`, `postgres`) store canonical bytes and identity
  records only. Authentication uses provider-agnostic **`SPEC-013` v1 JWT Room
  Tickets** (`EdDSA` Ed25519 or `HS256`) minted by your own backend.

### Collaborative presence

Use one presence controller per room connection. Enable `presence` on the
session and grant the ticket `presence` to broadcast. Thin clients also need
`read` and a relay supporting [anchor queries 14 and 15](../specs/007-sync-protocol.md#anchor-read-queries).
Upgrade the relay first. A participant can share a selection without permission
to edit. Treat names, colors and human or agent labels as self-reported.

#### React

For a connected `ArcaThinReactStore`, pass the store's own client to the
controller. The example owns one controller for the lifetime of the connection.

```tsx
import { useEffect, useState } from "react";
import { ArcaPresenceController } from "@arca9/collab/client";
import type { ArcaThinReactStore } from "@arca9/react/client";
import { ArcaDocumentView, ArcaParticipantList } from "@arca9/react/blocks";

export function SharedEditor({ store }: { store: ArcaThinReactStore }) {
  const [presence, setPresence] = useState<ArcaPresenceController>();
  const [following, follow] = useState<string | null>(null);
  useEffect(() => {
    const session = new ArcaPresenceController(store.client, {
      kind: "human", name: "Zoë", color: "#3B82F6",
    });
    setPresence(session);
    return () => session.dispose();
  }, [store]);
  return <>
    {presence && <ArcaParticipantList presence={presence}
      followSessionIdHex={following} onFollowChange={follow} />}
    <ArcaDocumentView thinStore={store} isEditable presence={presence}
      followSessionIdHex={following} presenceOptions={{ labelTimeoutMs: 3500 }} />
  </>;
}
```

For embedded React, pass the document's `ArcaRelaySyncSession` to the
controller and the matching `store` to the view. For a custom editor, publish
the exact visible text and a scalar range via `presence.setSelection({ textIdHex,
startScalar, endScalar }, visibleText)`. Clear it with `setSelection(null)`.
The React block editor does this automatically. A cross-block selection
publishes its moving endpoint. Observe `useArcaPresence(presence).peers` for a
custom list. The view respects reduced motion. Use `animate: false` to disable
motion for everyone or `renderLabel` to supply your own label.

#### SwiftUI

Create the identity and session once on the main actor alongside the matching
sync session. Retain these objects across view updates.

```swift
import Arca9Client
import Arca9SwiftUI
import SwiftUI

@MainActor
func sharedEditor(document: ArcaObservableDocument, relay: ArcaRelaySyncSession) throws -> some View {
    let identity = try ArcaPresenceIdentity(name: "Zoë", color: "#3B82F6")
    let presence = ArcaPresenceSession(relay: relay, identity: identity)
    return VStack {
        ArcaParticipantList(session: presence)
        ArcaDocumentView(document: document)
    }
    .arcaPresence(presence)
}
```

For the thin reader, use `ArcaPresenceSession(client: thinStore.client, identity:
identity)` and `ArcaDocumentView(thinStore: thinStore)`. The modifier manages
the session across appearance and backgrounding. If multiple views share the
session, use `manageLifecycle: false` and call `start()` and `await stop()`
once from the owner. A custom editor can call
`setSelection(textId:scalarRange:visibleText:)` and `setSelection(nil)`.
Use the participant list's `onFollow` callback to reveal a block in a lazy
parent scroll view. Use `.agent` or `"agent"` for an automated participant.

#### Try the web utility

After building the React package, run `node apps/Arca9WebUtility/server.mjs`
and open [the local studio](http://127.0.0.1:4173/). Select text in one
pane, edit before it in the other and use **Follow**. The panes exchange
changes and ephemeral updates in process. To exercise the relay with four
live clients, run `node apps/Arca9WebUtility/presence.playwright.mjs` with
Chromium, Playwright and the debug relay installed.

### Typing delivery

An embedded session commits and draws every keystroke at once. `typingDelivery`
on `ArcaRelaySyncSession` chooses when that text is sent to the relay:

| Value | When typed text is sent | Use it when |
|---|---|---|
| `"word"` / `.word` (default) | The word ends (whitespace, punctuation or a symbol), typing pauses for 400 ms, or 1 s passes since the first unsent edit | You want fewer relay requests and provider transactions |
| `"letter"` / `.letter` | After every keystroke | Peers must see each letter and your relay and database can take one request per keystroke |

```ts
new ArcaRelaySyncSession({ sessionIdHex, document: store.session, typingDelivery: "letter" });
```

```swift
ArcaRelaySyncSession(sessionId: sessionId, document: document, typingDelivery: .letter)
```

Every other edit, such as a new block, formatting or undo, is sent at once after
the text typed before it. An unfinished word is also sent before `disconnect()`,
before a checkpoint or seal request, and when the browser hides or closes the
page. Call `flushOutboundChanges()` to send it at any other time.

The setting applies to embedded sessions. Thin clients draw a letter only when
the relay answers, so they keep sending each edit as it is made.

### Wire-stable tokens in `0.1.0-alpha.10`

To preserve bit-for-bit canonical wire and golden-vector compatibility across
alpha releases, a small set of internal protocol, header, benchmark, and
environment identifiers intentionally keep their frozen names:

| Surface | Frozen identifier |
|---|---|
| WebSocket subprotocol | `arcanine.v4` |
| Browser ticket subprotocol prefix | `arcanine.ticket.<jwt>` |
| Optional JWT header `typ` | `"arcanine+jwt"` (or `"JWT"`) |
| Native C ABI header filename | `arcanine_ffi.h` (`arca_*` symbols) |
| Relay environment variables & stdout | `ARCANINE_DATABASE_URL`, `ARCANINE_RELAY_BIN`, `ARCANINE_TEST_DATABASE_URL`, `ARCANINE_RELAY_LISTENING` |
| Benchmark harness binaries | `arcanine-stress`, `arcanine-contract-bench` |

---

## 2. Engine & Sync Relay (`arca9-relay`)

### Prerequisites

- **Rust `1.89+`** (workspace MSRV; `Rust 1.95+` is only needed for the optional `--features yjs-bench` benchmark baseline in `collab-debugger`) with `rustfmt` and `clippy`
- **Node.js `24+`** and the `wasm-bindgen` CLI version pinned in
  `runtime/Cargo.lock` (for TypeScript / React / WASM builds)
- **Xcode `26` / macOS `26`** plus Rust targets `aarch64-apple-darwin`,
  `aarch64-apple-ios`, and `aarch64-apple-ios-sim` (for Apple builds)
- **Python `3.10+`** (standard library only for validation, XCFramework build,
  and the golden oracle)

### Build `arca9-relay`

```bash
cargo build --manifest-path runtime/Cargo.toml --locked --release \
  -p collab-ws --bin arca9-relay
```

### Quick local run (memory or filesystem)

When neither `--require-auth` nor any verification key source is supplied,
`arca9-relay` runs in unauthenticated development mode. Keep unauthenticated
relays bound to `127.0.0.1` only.

```bash
# In-memory multi-room relay on loopback:
./runtime/target/release/arca9-relay \
  --bind 127.0.0.1:8080 \
  --multi-room \
  --provider memory

# Filesystem-backed multi-room relay (persists across restarts):
./runtime/target/release/arca9-relay \
  --bind 127.0.0.1:8080 \
  --multi-room \
  --provider filesystem \
  --data-dir ./arca9-data
```

On startup, `arca9-relay` prints a readiness line to stdout:

```text
ARCANINE_RELAY_LISTENING ws://127.0.0.1:8080 mode=multi-room max_rooms=256
```

### Production multi-room PostgreSQL / Supavisor run with `SPEC-013` auth

`PostgresProvider` executes every parameterized statement via unnamed
extended-protocol `query_typed*` / `execute_typed` queries, static
schema-qualified `"<schema>"."<table>"` SQL (zero `SET search_path`), and
transaction-scoped `pg_catalog.pg_advisory_xact_lock`, so it works out of the
box with direct PostgreSQL (port `5432`), PgBouncer, and Supabase Supavisor
transaction pooling (port `6543`).

For least-privilege production deployments (`ADR-0031`), provision a dedicated
schema (for example `arca9`) and apply DDL out-of-band under a migration role
using `arca9-relay print-postgres-schema` (which never emits
`CREATE SCHEMA IF NOT EXISTS`), then grant the runtime role only schema
`USAGE`, table DML, and sequence privileges with
`ALTER ROLE arca9_relay SET search_path = '';`:

```bash
# 1. Generate schema-qualified DDL under a migration role (no DB connection opened):
./runtime/target/release/arca9-relay print-postgres-schema \
  --postgres-schema arca9 > arca9-schema.sql
psql "$MIGRATION_DATABASE_URL" -v ON_ERROR_STOP=1 \
  -c "CREATE SCHEMA IF NOT EXISTS arca9;" \
  -f arca9-schema.sql
```

> **Supabase `public` schema & TLS note:** With `--postgres-schema arca9`,
> `PostgresProvider` never consults `search_path`, so revoking `USAGE ON SCHEMA
> public FROM PUBLIC` is not functionally required for table placement. If you
> revoke `PUBLIC` usage on `public` for defense-in-depth, explicitly re-grant
> `USAGE ON SCHEMA public` to `anon`, `authenticated`, `service_role`,
> `postgres`, and any host application roles so Supabase/PostgREST keep working.
> For Supabase's custom CA (`prod-ca-2021.crt`), use
> `--postgres-tls verify-full --postgres-ca-cert /etc/arca9/prod-ca-2021.crt`.

Always pass `--require-auth` in production so `arca9-relay` fails closed (exit
code `2`) if no key source is present, and terminate TLS (`wss://`) at a
reverse proxy or ingress in front of `arca9-relay` (which speaks plain `ws://`).

```bash
export ARCANINE_DATABASE_URL="postgres://arca9_relay:***@pooler.internal:6543/arca9"
export ARCA9_OPS_TOKEN="replace-with-random-ops-bearer-token"
export ARCA9_ADMIN_TOKEN="replace-with-random-admin-purge-token"

# Option A: Ed25519 keyring file with zero-downtime `kid` rotation (recommended)
./runtime/target/release/arca9-relay \
  --bind 0.0.0.0:8080 \
  --ops-bind 127.0.0.1:9090 \
  --ops-bearer-token-env ARCA9_OPS_TOKEN \
  --admin-token-env ARCA9_ADMIN_TOKEN \
  --multi-room \
  --max-rooms 256 \
  --provider postgres \
  --postgres-schema arca9 \
  --postgres-tls verify-full \
  --postgres-ca-cert /etc/arca9/pg-ca.pem \
  --postgres-pool-size 32 \
  --blocking-permits 64 \
  --room-lease-ttl-secs 15 \
  --shutdown-timeout-secs 15 \
  --require-auth \
  --auth-keyring-file /etc/arca9/room-ticket-keyring.json \
  --auth-issuer "https://auth.example.com" \
  --auth-audience "arca9-relay" \
  --auth-clock-skew-secs 30
```

For single-role local or staging bootstrap (where the database role already
owns the target schema), `--postgres-install-schema` installs the same
schema-qualified tables on startup without emitting `CREATE SCHEMA`.

You can also load single or multiple keys from environment variables instead of
(or in addition to) `--auth-keyring-file`:

```bash
# Ed25519 public key (64-char hex or base64url 32-byte raw key) from env:
--auth-ed25519-pubkey-env ARCA9_TICKET_ED25519_PUBKEY

# HS256 shared secret (>= 32 bytes; raw UTF-8 or `base64url:<value>`) from env:
--auth-hs256-secret-env ARCA9_TICKET_HS256_SECRET
```

Key CLI defaults:

| Flag | Default | Notes |
|---|---|---|
| `--bind <ADDR>` | `127.0.0.1:0` | Public WebSocket listener (also serves non-WS `/healthz` and `/readyz` only; never `/metrics` or `/admin/*`). |
| `--ops-bind <ADDR>` | disabled | Internal ops listener serving `/healthz`, `/readyz`, tenant-free Prometheus `/metrics`, and admin scope/document routes. |
| `--ops-bearer-token-env <ENV>` | unset | Constant-time bearer token protecting `--ops-bind` `/metrics`. Fails closed with `403 {"error":"ops_disabled"}` when unset unless `--allow-unauthenticated-metrics` is explicitly passed. |
| `--allow-unauthenticated-metrics` | off | **Dev-only opt-in.** Serves `/metrics` on `--ops-bind` without a bearer token and emits a startup `WARNING` on `stderr`. |
| `--admin-token-env <ENV>` | unset | Required constant-time bearer token enabling `/admin/v1/scopes/{doc_hex}/{scope_hex}` and `/admin/v1/documents/{doc_hex}[/scopes]` on `--ops-bind` (fail-closed `403` when unset). |
| `--multi-room` / `--max-rooms <N>` | off / `256` | On-demand `(document_id, scope_id)` rooms with idle eviction. |
| `--provider` | `memory` | `memory`, `filesystem` (requires `--data-dir`), or `postgres` (requires `--database-url` or `ARCANINE_DATABASE_URL`). |
| `--postgres-schema <SCHEMA>` | unqualified | Validated schema identifier (`^[a-z_][a-z0-9_]{0,62}$`, rejecting `pg_*` / `information_schema`); also reads `ARCA9_POSTGRES_SCHEMA`. |
| `--postgres-tls` | `require` | `verify-full` (with `--postgres-ca-cert`), `require`, `prefer`, or `disable`. |
| `--postgres-pool-size <N>` | `8` | Connection pool size for `--provider postgres`. |
| `--blocking-permits <N>` | `64` | Shared semaphore bounding concurrent blocking commits/recoveries. |
| `--room-lease-ttl-secs <SECS>` | `15` | Fenced room lease TTL (`arca_room_leases`, renewed every `ttl/3` via batched `UNNEST`; enabled by default on `--provider postgres`; opt out with `--no-room-leases`). |
| `--shutdown-timeout-secs <SECS>` | `15` | Graceful `SIGTERM`/`SIGINT` drain deadline (exits `0` on clean drain, `1` on timeout). Set orchestrator `terminationGracePeriodSeconds` strictly higher. |
| `--shutdown-flush-snapshots` | `false` | Optionally flush dirty room snapshots during graceful shutdown within the drain deadline. |
| `--prune-changes-policy <POLICY>` | `never` | `never` (default) or `snapshot-age` with `--prune-changes-min-age-secs <SECS>` and `--prune-changes-retain-tail <ROWS>` (default `1024`). On-demand `prune-changes` also accepts `--chunk-size <N>` (default `1000`). |
| `--snapshot-every <N>` / `--snapshot-keep <N\|all>` | `1024` / `2` | Background cadence snapshot interval (`1024` commits by default) and retained snapshot generations. |
| `--seal-policy <triggered\|anytime>` | `triggered` | `ADR-0026` scope sealing policy. |
| `--auth-clock-skew-secs <SECS>` | `30` | Allowed `exp`/`nbf` clock skew (max `3600`). |
| `--allow-conflicting-definitions` | off | Opt-out from default fail-closed `DefinitionKeyConflict` refusal on operation `131` (`RegistryAppend`). Keep off in production unless conflict diagnostics are explicitly desired. |
| `--allow-unattributed-embedded` | off | **Dev-only (NEVER for production).** Opt-out allowing ticketed embedded `ChangeBatch`/`ConditionalChangeBatch`/`ChangeGroupCommit` without `ChangeMetadata.principal_id` (emits a startup warning when auth is enabled). Spoofed `principal_id != ticket.sub` is ALWAYS refused regardless of this flag. |

> **PRODUCTION SECURITY WARNING (Authentication & Ops Metrics):**
> - **ALWAYS pass `--require-auth` together with a Room Ticket key source**
>   (`--auth-keyring-file`, `--auth-ed25519-pubkey-env`, or
>   `--auth-hs256-secret-env`) in production. When no key source is configured,
>   authentication is disabled and **every connected peer is granted `structural`
>   permissions** (the relay logs a startup `WARNING` on `stderr`).
> - **ALWAYS set `--ops-bearer-token-env <ENV>` whenever `--ops-bind` is enabled
>   in production.** Without it, `/metrics` fails closed (`403 {"error":"ops_disabled"}`)
>   unless dev-only `--allow-unauthenticated-metrics` is explicitly passed.
> - Keep `--allow-conflicting-definitions` off and **NEVER** enable dev-only
>   `--allow-unattributed-embedded` in production.

### Production operations & CLI subcommands (`ADR-0031`)

- **Health probes & container `healthcheck`:** On `--bind`, `GET /healthz`
  returns `200 {"status":"ok"}` (staying `200` while draining so orchestrators
  do not `SIGKILL` early) and `GET /readyz` returns `503 {"status":"draining"}`
  during shutdown or runs a single-flight coalesced `provider.health_check()`
  (`1 s` TTL cache, `2 s` timeout). Run the built-in zero-dependency probe
  directly:
  ```bash
  arca9-relay healthcheck --url http://127.0.0.1:8080/readyz
  ```
- The CLI admits up to 64 pending connections on `--bind`. A health probe on
  that port shares admission with WebSocket handshakes and can wait in the
  TCP backlog. For independent probes, enable `--ops-bind` on an internal
  address and point the probe there. That listener admits up to 16 concurrent
  handlers. Both listeners retry transient accept failures with capped backoff.
  A terminal listener failure makes the relay unready and triggers a bounded
  shutdown with a nonzero exit status.
- **Graceful shutdown (`SIGTERM`/`SIGINT`):** Strictly bounded by
  `--shutdown-timeout-secs` (exits `0` on clean drain, `1` on timeout, with
  zero panics including on `--provider postgres`). Flips `/readyz` to `503` and
  rejects new WS upgrades with `503 Retry-After: 1`, evicts idle rooms and
  releases their leases, awaits in-flight durable commits, delivers protocol
  `Close` + WS `1001` cleanly via TCP half-close (`FIN`) + bounded read drain
  so pipelined backlog never triggers TCP `RST`, awaits tracked background
  snapshots (and optional `--shutdown-flush-snapshots`), immediately releases
  remaining `arca_room_leases` so a replacement relay can take over without
  waiting for TTL expiry, and drops the provider cleanly outside the Tokio
  runtime context.
- **Fenced room ownership leases:** Enabled by default on `--provider postgres`
  via `arca_room_leases` using PostgreSQL `now()` (100% Supavisor transaction
  pooling safe, zero extra DB RTTs per write). Absorbs rolling-deploy handoffs
  for up to `2 s` before returning transient `BlockingCapacityExhausted`. Scale
  multi-pod fleets with sticky routing by `(document_id, scope_id)`.
- **Administrative scope listing & purge (never a client wire frame):** Stop
  minting Room Tickets for the deleted document or scope, then call the
  `--ops-bind` admin endpoints with `Authorization: Bearer <admin-token>`
  (fail-closed `403` when `--admin-token-env` is unset):
  - `GET /admin/v1/documents/{doc_hex}/scopes` — returns sorted deduplicated
    scopes (`{"document_id":"<32-hex>","scopes":["<32-hex>", ...]}`), unioning
    durable provider scopes with any loaded in-memory rooms.
  - `DELETE /admin/v1/documents/{doc_hex}[?mode=tombstone|hard-delete]` —
    enumerates and purges every scope of the document across live rooms and
    provider storage (`{"document_id":"...","purged_scopes":[...],"deleted_changes":N,"deleted_snapshots":M,"tombstoned":B}`).
  - `DELETE /admin/v1/scopes/{doc_hex}/{scope_hex}[?mode=tombstone|hard-delete]` —
    coordinates live-room eviction and atomic single-scope deletion.

  Or run the offline CLI subcommands (`purge-scope` and `purge-document` refuse
  active leases across all target scopes before deleting anything unless
  `--force` is passed):
  ```bash
  arca9-relay list-scopes \
    --provider postgres \
    --postgres-schema arca9 \
    --document-id <32-hex-doc-id>

  arca9-relay purge-document \
    --provider postgres \
    --postgres-schema arca9 \
    --document-id <32-hex-doc-id> \
    --mode tombstone

  arca9-relay purge-scope \
    --provider postgres \
    --postgres-schema arca9 \
    --document-id <32-hex-doc-id> \
    --scope-id <32-hex-scope-id> \
    --mode tombstone
  ```
  Default `tombstone` mode records a zero-PII row in `arca_purged_scopes` so
  in-flight tickets or restored devices fail closed with `Forbidden` without
  affecting sealed successor scopes; use `hard-delete` only for tests or
  explicit ID reuse.
- **Snapshot-bounded `arca_changes` pruning:** Opt in via
  `--prune-changes-policy snapshot-age --prune-changes-min-age-secs <SECS> --prune-changes-retain-tail 1024`
  (ensure `--snapshot-every > 0` and `--snapshot-keep >= 2`), or run on-demand
  pruning in configurable chunks (`--chunk-size`, default `1000` rows per batch):
  ```bash
  arca9-relay prune-changes \
    --provider postgres \
    --postgres-schema arca9 \
    --document-id <32-hex-doc-id> \
    --scope-id <32-hex-scope-id> \
    --prune-changes-min-age-secs 86400 \
    --prune-changes-retain-tail 1024 \
    --chunk-size 1000
  ```

See [`adrs/0031-relay-and-provider-production-operations.md`](../adrs/0031-relay-and-provider-production-operations.md)
for the complete operational contract and [`docs/auth-room-tickets.md`](auth-room-tickets.md)
for the complete JWT claims schema, keyring rotation workflow, and
zero-dependency WebCrypto minting helpers.

### Deploying via Docker (`deploy/Dockerfile.relay`)

[`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay) builds a minimal,
non-root (`USER arca9`) multi-stage image optimized for Linux ARM64 with a
built-in `HEALTHCHECK` running `/usr/local/bin/arca9-relay healthcheck --url http://127.0.0.1:8080/readyz`
(no `curl` or `wget` installed in the slim runtime image):

```bash
# Portable Linux ARM64 (default: `-C target-feature=+outline-atomics` + runtime ARMv8 SHA-256)
docker build --platform linux/arm64 \
  -f deploy/Dockerfile.relay \
  -t arca9-relay:0.1.0-alpha.10 .

# Controlled cloud fleet example (AWS Graviton3):
docker build --platform linux/arm64 \
  --build-arg RUSTFLAGS="-C target-cpu=neoverse-v1" \
  -f deploy/Dockerfile.relay \
  -t arca9-relay:0.1.0-alpha.10-graviton3 .

# Run with PostgreSQL, dedicated schema, ops listener, and mounted keyring:
docker run --rm -p 8080:8080 -p 127.0.0.1:9090:9090 \
  -e ARCANINE_DATABASE_URL="$ARCANINE_DATABASE_URL" \
  -e ARCA9_OPS_TOKEN="$ARCA9_OPS_TOKEN" \
  -e ARCA9_ADMIN_TOKEN="$ARCA9_ADMIN_TOKEN" \
  -v /etc/arca9/room-ticket-keyring.json:/etc/arca9/keyring.json:ro \
  arca9-relay:0.1.0-alpha.10 \
  --bind 0.0.0.0:8080 \
  --ops-bind 0.0.0.0:9090 \
  --ops-bearer-token-env ARCA9_OPS_TOKEN \
  --admin-token-env ARCA9_ADMIN_TOKEN \
  --multi-room \
  --provider postgres \
  --postgres-schema arca9 \
  --postgres-tls require \
  --postgres-pool-size 32 \
  --blocking-permits 64 \
  --room-lease-ttl-secs 15 \
  --shutdown-timeout-secs 15 \
  --require-auth \
  --auth-keyring-file /etc/arca9/keyring.json
```

See [`docs/arm64-builds.md`](arm64-builds.md) for all Graviton / Ampere
`RUSTFLAGS` profiles and determinism guarantees.

---

## 3. Swift Integrator (`Arca9SwiftUI` & `Arca9Client` — macOS 26 / iOS 26)

`connectors/swiftui` (`swift-tools-version: 6.2`, `.macOS(.v26)` and
`.iOS(.v26)`) exports three SwiftPM library products:

- **`Arca9SwiftUI`** — embedded local-first runtime statically linked against
  the 3-slice `CArca9FFI.xcframework` (`macos-arm64`, `ios-arm64`,
  `ios-arm64-simulator`), with off-main-thread `ArcaDocumentActor`,
  `@Observable` `ArcaObservableDocument`, native AppKit/UIKit rich-text editing
  (`ArcaNativeTextEditor`), `ArcaRelaySyncSession`, and the 24-block SwiftUI
  library (`ArcaDocumentView`, `ArcaBlockRendererRegistry`).
- **`Arca9Client`** — pure-Swift thin client (Foundation + CryptoKit +
  Observation only, **zero `CArca9FFI` linkage**) providing `ArcaThinClient`
  and `@Observable @MainActor ArcaThinDocumentStore`.
- **`Arca9TestSupport`** — deterministic fixtures and test helpers.

### Build and verify `CArca9FFI.xcframework`

For shipping Apple builds, pass `--release` (`opt-level = 3`, `lto = "thin"`,
`codegen-units = 1`, `apple-a12` iOS/iPadOS 26 floor with ARMv8.1 LSE atomics):

```bash
python3 tools/build_apple_xcframework.py --release
python3 tools/build_apple_xcframework.py --check --check-lse
```

`--check --check-lse` verifies all three `arm64` slices (`minos 26.0`),
byte-identical `arcanine_ffi.h` headers, and ARMv8.1 LSE atomic emission with
zero LL/SC loops across workspace `collab_*` objects.

### Add `connectors/swiftui` to `Package.swift`

```swift
// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "MyApp",
    platforms: [.macOS(.v26), .iOS(.v26)],
    dependencies: [
        .package(path: "../arca9/connectors/swiftui"),
    ],
    targets: [
        .executableTarget(
            name: "MyApp",
            dependencies: [
                // Embedded local-first SwiftUI + 24-block library:
                .product(name: "Arca9SwiftUI", package: "swiftui"),
                // Or for FFI-free thin clients only, depend solely on "Arca9Client".
            ]
        ),
    ]
)
```

### Open a document, sync with `ticketProvider`, and render 24+ blocks

```swift
import Arca9Client
import Arca9SwiftUI
import SwiftUI

struct CollaborativeDocumentScreen: View {
    @State private var document: ArcaObservableDocument?
    @State private var syncSession: ArcaRelaySyncSession?

    let documentId: ArcaId
    let scopeId: ArcaId
    let actorId: ArcaId
    let sessionId: ArcaId
    let relayURL: URL
    let fetchTicket: ArcaRoomTicketProvider

    private static let registry: ArcaBlockRendererRegistry =
        ArcaBlockRendererRegistry.standard.registering(
            typeId: "app.image-annotation",
            schemaVersion: 1
        ) { context in
            VStack(alignment: .leading, spacing: 6) {
                Text(context.block.stringField("caption") ?? "Annotated image")
                    .font(.headline)
                if let filter = context.block.stringField("filter") {
                    Text("Filter: \(filter)")
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                context.renderSlot("notes")
            }
            .padding(10)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 8))
        }

    var body: some View {
        Group {
            if let document {
                ScrollView {
                    ArcaDocumentView(
                        document: document,
                        registry: Self.registry,
                        isEditable: true
                    )
                }
            } else {
                ProgressView("Opening document…")
            }
        }
        .task {
            do {
                let doc = try await ArcaObservableDocument.open(
                    documentId: documentId,
                    scopeId: scopeId,
                    actorId: actorId,
                    primaryTextId: .zero
                )
                let session = ArcaRelaySyncSession(
                    sessionId: sessionId,
                    document: doc,
                    reconnectPolicy: .default,
                    ticketProvider: fetchTicket
                )
                document = doc
                syncSession = session
                try await session.connect(url: relayURL)
            } catch {
                // Surface connection or authentication error to UI.
            }
        }
        .onDisappear {
            syncSession?.disconnect()
            syncSession = nil
        }
    }
}
```

For an FFI-free thin Swift client (no `CArca9FFI.xcframework` required), use
`ArcaThinDocumentStore` from `Arca9Client`:

```swift
import Arca9Client

let thinStore = ArcaThinDocumentStore(
    documentId: documentId,
    scopeId: scopeId,
    ticketProvider: fetchTicket
)
_ = try await thinStore.connect(url: relayURL)
```

`ArcaDocumentView(thinStore: thinStore, registry: registry)` also renders a
connected `ArcaThinDocumentStore` directly when you link `Arca9SwiftUI`.

### Launch `Arca-9 Utility` (macOS 26 app)

Block Library and Collaborative Studio connect two real replicas to a local
relay. Select text as Alice and watch the selection track edits on Bob's
side. Use the participants button in either pane to follow a peer. In
Block Library, turn on **Replica B Editable** to type as Bob.

```bash
# Build XCFramework, arca9-relay, arca9-replay, compile Liquid Glass AppIcon.icon,
# assemble dist/Arca-9 Utility.app, and launch:
./script/build_and_run.sh

# Build, launch, and verify process startup:
./script/build_and_run.sh --verify
```

---

## 4. TypeScript & React Integrator (`@arca9/collab` & `@arca9/react`)

### Build the packages

```bash
cd connectors/typescript && npm ci && npm run build
cd ../react && npm ci && npm run build
```

Entrypoints:

- `@arca9/collab` / `@arca9/collab/browser` — embedded WASM runtime,
  `ArcaDocumentSession`, `ArcaRelaySyncSession`, Web Worker clients.
- `@arca9/collab/client` — **100% WASM-free** `ArcaThinClient`, CBOR/wire/host
  command codecs, and the Plate.js v53 JSON `<->` Arca-9 bridge.
- `@arca9/react` — `ArcaReactStore`, `ArcaRuntimeProvider`, and reactive hooks
  over the embedded runtime.
- `@arca9/react/client` — **100% WASM-free** `ArcaThinReactStore`,
  `ArcaThinDocumentProvider`, and thin-client hooks.
- `@arca9/react/blocks` — **100% WASM-free** 24-block React renderer library
  (`<ArcaDocumentView />`, `ArcaBlockRendererRegistry`, `--arca-*` theme tokens,
  and `unstyled` mode).

### Embedded WASM React editor with async ticket refresher & custom `131` block

In browsers, initialize the embedded WASM runtime once before mounting any
component that calls `ArcaReactStore.create(...)` (Node CJS loads the WASM
module automatically):

```tsx
import { createRoot } from "react-dom/client";
import { initArcaBrowserBundle } from "@arca9/collab/browser";

await initArcaBrowserBundle();
createRoot(document.getElementById("root")!).render(<App />);
```

> **Lifecycle note:** `ArcaReactStore` owns a WebAssembly runtime handle. Call
> `store.free()` when permanently tearing down a document store (for example on
> route exit or workspace switch) to release WASM linear memory cleanly.

```tsx
import { useEffect, useMemo } from "react";
import {
  ArcaReactStore,
  ArcaRelaySyncSession,
  type ArcaRoomTicketProvider,
} from "@arca9/react";
import {
  ArcaBlockRendererRegistry,
  ArcaDocumentView,
  readBlockStringField,
} from "@arca9/react/blocks";

export function EmbeddedDocumentView({
  documentIdHex,
  scopeIdHex,
  actorIdHex,
  sessionIdHex,
  relayUrl,
  fetchTicket,
}: {
  documentIdHex: string;
  scopeIdHex: string;
  actorIdHex: string;
  sessionIdHex: string;
  relayUrl: string;
  fetchTicket: ArcaRoomTicketProvider;
}) {
  const store = useMemo(
    () => ArcaReactStore.create({ documentIdHex, scopeIdHex, actorIdHex }),
    [documentIdHex, scopeIdHex, actorIdHex],
  );

  const registry = useMemo(
    () =>
      ArcaBlockRendererRegistry.standard.clone().register(
        "app.image-annotation",
        (context) => (
          <figure data-arca-block-type={context.block.typeId}>
            <figcaption>
              {readBlockStringField(context.block, "caption") ?? "Annotated image"}
              {" — "}
              <code>{readBlockStringField(context.block, "filter") ?? "none"}</code>
            </figcaption>
            {context.renderSlot("notes")}
          </figure>
        ),
        1,
      ),
    [],
  );

  useEffect(() => {
    const sync = new ArcaRelaySyncSession({
      sessionIdHex,
      document: store.session,
      ticket: fetchTicket,
      maxTokenRefreshAttempts: 3,
    });
    void sync.connect(relayUrl);
    return () => {
      sync.disconnect();
    };
  }, [store, sessionIdHex, relayUrl, fetchTicket]);

  return (
    <ArcaDocumentView
      store={store}
      registry={registry}
      isEditable
      theme={{ accent: "#0d9488", radius: "10px" }}
    />
  );
}
```

### WASM-free thin client & `unstyled` mode (Tailwind / custom design systems)

When shipping zero WebAssembly to the browser, use `@arca9/react/client` with
`@arca9/react/blocks`. Pass `unstyled` to suppress all inline aesthetic styles
while retaining semantic `data-arca-*` attributes for Tailwind or custom CSS, or
omit `unstyled` and override `--arca-*` CSS custom properties (`--arca-surface`,
`--arca-accent`, `--arca-border`, `--arca-font-sans`, `--arca-font-mono`, etc.):

```tsx
import { useEffect, useMemo } from "react";
import {
  ArcaThinReactStore,
  type ArcaRoomTicketProvider,
} from "@arca9/react/client";
import { ArcaDocumentView } from "@arca9/react/blocks";

export function ThinTailwindDocumentView({
  documentIdHex,
  scopeIdHex,
  relayUrl,
  fetchTicket,
}: {
  documentIdHex: string;
  scopeIdHex: string;
  relayUrl: string;
  fetchTicket: ArcaRoomTicketProvider;
}) {
  const thinStore = useMemo(
    () =>
      ArcaThinReactStore.create({
        documentIdHex,
        scopeIdHex,
        ticket: fetchTicket,
      }),
    [documentIdHex, scopeIdHex, fetchTicket],
  );

  useEffect(() => {
    void thinStore.connect(relayUrl);
    return () => thinStore.dispose();
  }, [thinStore, relayUrl]);

  return (
    <ArcaDocumentView
      thinStore={thinStore}
      unstyled
      className="flex flex-col gap-3 p-6 text-slate-900 dark:text-slate-100"
    />
  );
}
```

### Command guard, read-only blocks, duplicate and undo checkpoint

Wrap any `ArcaBlockDataSource` in a host policy so that every destructive or structural command is consulted before it
reaches the runtime, wherever it starts (keystrokes, toolbar buttons, controller helpers, direct calls):

```tsx
import { useMemo } from "react";
import {
  ArcaDocumentView,
  createArcaEmbeddedBlockDataSource,
  createArcaGuardedBlockDataSource,
  type ArcaBlockCommandIntent,
} from "@arca9/react/blocks";

const lockedSections = new Set<string>(); // block ids of sections people must not delete, move, convert or duplicate
const readOnlyBlocks = new Set<string>();

function GuardedEditor({ store }: { store: Parameters<typeof createArcaEmbeddedBlockDataSource>[0] }) {
  const dataSource = useMemo(
    () =>
      createArcaGuardedBlockDataSource(createArcaEmbeddedBlockDataSource(store), {
        canExecute: (intent: ArcaBlockCommandIntent) =>
          !(
            ["delete", "move", "convert", "duplicate"].includes(intent.kind) &&
            intent.blockId !== null &&
            lockedSections.has(intent.blockId)
          ),
        isBlockReadOnly: (blockId) => readOnlyBlocks.has(blockId),
      }),
    [store],
  );
  return (
    <ArcaDocumentView
      dataSource={dataSource}
      isEditable
      actions={{ onCommandRefused: (intent) => console.info("refused", intent.kind) }}
    />
  );
}
```

- A refused command rejects with `ArcaBlockCommandRefusedError` (`code: "CommandRefused"`, `intent`). The editor swallows it
  (it never reaches `actions.onError`) and tells `actions.onCommandRefused(intent)`. `actions.onBeforeBlockDelete` keeps working;
  with a guard both are consulted.
- `policy.isBlockReadOnly(blockId)` refuses `editText`, `setField`, `split`, `merge`, `convert`, `indent` and `delete` of that
  block and renders it non-editable (no inheritance to children). `policy.subscribe(listener)` lets the host change locks at runtime.
- Backspace never deletes the sole child of a slot. A slot emptied by other means is filled by the host through
  `context.renderSlot(name, { emptyFallback })` in its block renderer.
- `dataSource.duplicateBlock?.(blockId)` copies the attached subtree right after the block (one transaction on an embedded
  source, one undo group on a thin source). A block that owns more than one text is refused with `{ code: "Structural" }`.
- `const checkpoint = dataSource.createUndoCheckpoint?.()` and `await dataSource.undoToCheckpoint?.(checkpoint)` undo every local
  change made since the checkpoint and keep what other replicas wrote. The runtime does not expose its undo depth, so an
  embedded or thin source only accepts a checkpoint while the session undo stack is empty (right after the document is loaded);
  otherwise `createUndoCheckpoint()` throws `ArcaUndoCheckpointInvalidError` (`reason: "floor-not-empty"`). A session
  replacement or a lost connection invalidates the checkpoint (`reason: "stale-epoch"`). The runtime keeps at most the newest
  1000 undo entries; if more than 1000 entries were recorded since the checkpoint, the oldest local changes remain applied and
  `undoToCheckpoint` cannot detect it. Re-create the checkpoint (for example after saving and reloading the replica) in long sessions.

### Launch `Arca-9 Web Utility`

After building `@arca9/collab` and `@arca9/react`, start the zero-bundler Node
ESM server:

```bash
node apps/Arca9WebUtility/server.mjs
```

Open `http://127.0.0.1:4173/` (customize with `HOST` and `PORT`, and optionally
connect to a running `arca9-relay` via `?relay=ws://127.0.0.1:8080`).

---

## 5. Declarable Extensions (`131` Custom Blocks) & AI Agents

### App-defined custom blocks via operation `131` (no Rust changes)

Applications introduce domain-specific blocks (for example non-destructive image
filters, annotation cards, or approval panels) by declaring a manifest under the
`core.generic.v1` state profile and appending it once to the scope's effective
registry via `appendRegistryDefinitions` (operation `131`):

```ts
import {
  ArcaThinClient,
  Cbor,
  attachToScopeRootStep,
  blockNeighbors,
  manifestJsonToCborValue,
  resolveDefinition,
} from "@arca9/collab/client";

const IMAGE_ANNOTATION_MANIFEST = {
  manifest_format: 1,
  type_id: "app.image-annotation",
  schema_version: 1,
  state_profile: "core.generic.v1",
  fields: {
    caption: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 256 },
    },
    filter: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 64 },
    },
  },
  slots: {
    notes: {
      allowed_definitions: [{ type_id: "core.paragraph", schema_version: 1 }],
      min: 0,
      max: null,
    },
  },
  commands: [
    { name: "create", runtime_command: "CreateComponent", atomic: true },
    { name: "attach", runtime_command: "AttachComponent", atomic: true },
    { name: "move", runtime_command: "MoveComponent", atomic: true },
    { name: "detach", runtime_command: "DetachComponent", atomic: true },
    { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
    { name: "restore", runtime_command: "RestoreComponent", atomic: true },
    { name: "set_field", runtime_command: "SetField", atomic: true },
  ],
  anchors: [],
  capabilities: ["core.container"],
  migration_policy: "explicit_only",
};

export async function addImageAnnotationBlock(client: ArcaThinClient) {
  // 1. Register the custom manifest (idempotent once present in the scope registry):
  await client.executeStep({
    kind: "appendRegistryDefinitions",
    definitions: [manifestJsonToCborValue(IMAGE_ANNOTATION_MANIFEST)],
  });

  // 2. Resolve the content-addressed definition key and instantiate + attach:
  const keys = await client.readRegistryKeys();
  const definition = resolveDefinition(keys, "app.image-annotation", 1);

  const created = await client.executeStep({
    kind: "createComponent",
    definition,
    initialFields: [
      ["caption", Cbor.text("Product hero shot")],
      ["filter", Cbor.text("contrast(1.12) saturate(1.08)")],
    ],
    references: [],
  });
  const componentIdHex = created.created.find((c) => c.kind === "component")!.idHex;

  const roots = await client.rootChildren();
  const { before, after } = blockNeighbors(roots, roots.length);
  await client.executeStep(attachToScopeRootStep(componentIdHex, before, after));
}
```

Clients that have not registered a custom UI view for `app.image-annotation@1`
automatically render it safely through `ArcaUnknownBlockFallback` (React) or
`ArcaBlockRendererRegistry.defaultFallbackRenderer` (SwiftUI), including its
nested `notes` slot.

### Headless AI agents over `@arca9/collab/client`

AI agents connect as first-class attributable actors using the WASM-free
`ArcaThinClient` and a least-privilege SPEC-013 JWT Room Ticket minted by your
backend:

- Grant `perms: ["read", "comment"]` for review/critique agents that may only
  create or reply to anchored comment threads (all document mutations are
  rejected with `Forbidden` by `arca9-relay`).
- Grant `perms: ["read", "write"]` for authoring agents that edit text or
  structured blocks alongside humans.

```ts
import { ArcaThinClient } from "@arca9/collab/client";

export async function runReviewAgent(params: {
  relayUrl: string;
  documentIdHex: string;
  scopeIdHex: string;
  fetchAgentTicket: () => Promise<string>; // minted with perms: ["read", "comment"]
}) {
  const agent = new ArcaThinClient({
    documentIdHex: params.documentIdHex,
    scopeIdHex: params.scopeIdHex,
    ticket: params.fetchAgentTicket,
  });

  await agent.connect(params.relayUrl);
  try {
    const roots = await agent.rootChildren();
    for (const blockIdHex of roots) {
      const block = await agent.readComponent(blockIdHex);
      const textField = block.fields.get("text");
      if (textField?.kind !== "ownedText") continue;

      const text = await agent.readText(textField.textIdHex);
      const todoUtf16 = text.visible.indexOf("TBD");
      if (todoUtf16 >= 0) {
        const startScalar = [...text.visible.slice(0, todoUtf16)].length;
        await agent.executeStep({
          kind: "createComment",
          textIdHex: textField.textIdHex,
          startScalar,
          endScalar: startScalar + 3,
          body: "Replace placeholder with the verified release target.",
          createdBy: "agent:review-bot",
          quotedContext: "TBD",
        });
      }
    }
  } finally {
    agent.disconnect();
  }
}
```

---

## 6. Verification Commands

Run these sequentially from the repository root (avoid concurrent Cargo, Swift,
or npm builds):

```bash
# 1. Rust formatting, clippy, and full workspace tests
cargo fmt --manifest-path runtime/Cargo.toml --all --check
cargo clippy --manifest-path runtime/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo test --manifest-path runtime/Cargo.toml --locked --workspace

# 2. Repository validation, C ABI parity, independent Python golden oracle (1,656 checks), and release export test
python3 tools/validate_repo.py
python3 tools/generate_native_abi.py --check
python3 tools/oracle/verify.py
python3 tools/test_release_export.py

# 3. Build arca9-relay and 3-slice CArca9FFI.xcframework (with LSE verification)
cargo build --manifest-path runtime/Cargo.toml --locked -p collab-ws --bin arca9-relay
export ARCANINE_RELAY_BIN="$PWD/runtime/target/debug/arca9-relay"
python3 tools/build_apple_xcframework.py
python3 tools/build_apple_xcframework.py --check --check-lse

# 4. TypeScript, React, and Arca-9 Web Utility tests
npm test --prefix connectors/typescript
npm test --prefix connectors/react
node --test apps/Arca9WebUtility/demo.test.mjs

# 5. Swift tests (FFI-free Arca9Client, full macOS package, Arca-9 Utility, and live iOS Simulator)
swift test --package-path connectors/swiftui --filter Arca9ClientTests
swift test --package-path connectors/swiftui
swift test --package-path apps/Arca9Utility
(cd connectors/swiftui && xcodebuild test -scheme Arca9SwiftUI-Package \
  -destination "platform=iOS Simulator,name=iPhone 18 Pro" -quiet)

# 6. All 6 conformance surfaces (Rust, C ABI, Rust WASM, TypeScript, React, SwiftUI)
python3 tools/run_conformance_vectors.py
```

For full CI job definitions and PostgreSQL positive-evidence testing, see
[`docs/ci.md`](ci.md).
