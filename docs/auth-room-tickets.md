# Room Ticket Authentication (`SPEC-013`)

Arca-9's WebSocket relay (`collab-ws` / `arca9-relay`) implements
provider-agnostic **Room Ticket JWT v1** authentication and per-operation
authorization per [`specs/013-security-authz.md`](../specs/013-security-authz.md)
and [`specs/008-sync-relay.md`](../specs/008-sync-relay.md).

Authentication rides on the WebSocket HTTP upgrade handshake (`Authorization:
Bearer` for native/server clients or `Sec-WebSocket-Protocol` for browsers) and
uses existing `sync-protocol-frame` v4 `Nack` frames (`Forbidden`,
`TokenExpired`) for post-upgrade denials, so the CBOR wire grammar
(`SPEC-007`) remains unchanged.

> **Wire-stable tokens in `0.1.0-alpha.2`:** To preserve frozen canonical wire
> compatibility, the WebSocket subprotocol (`arcanine.v4`), browser ticket
> subprotocol prefix (`arcanine.ticket.`), optional JWT header `typ`
> (`"arcanine+jwt"`), and relay database environment variable fallback
> (`ARCANINE_DATABASE_URL`) intentionally keep their v1/v4 identifiers.

## 1. Architecture boundary

Arca-9 stays 100% vendor-agnostic: the relay never calls your identity provider
and never embeds application-specific role tables or database RLS logic.
Instead, your existing backend authenticates the user, enforces
document/workspace access control, and mints a short-lived, scope-bound JWT
Room Ticket:

```text
  Client (Browser / Native / AI Agent)
    │ 1. Authenticate principal & request ticket for (doc, scope)
    ▼
  Host Backend / Edge Function / Identity Provider
    │    - Evaluates workspace/document authorization (e.g., RBAC / SQL RLS)
    │    - Signs short-lived JWT Room Ticket (EdDSA Ed25519 or HS256, 2–5 min TTL)
    ▼
  Client opens WebSocket to TLS-terminating Ingress -> arca9-relay
    │ 2. Upgrade carrier:
    │      Native:  Authorization: Bearer <jwt> + Sec-WebSocket-Protocol: arcanine.v4
    │      Browser: Sec-WebSocket-Protocol: arcanine.v4, arcanine.ticket.<jwt>
    ▼
  arca9-relay (collab-ws)
    │ 3. Verifies signature, exp/nbf, iss/aud, algorithm-pinned key/kid
    │ 4. Echoes ONLY Sec-WebSocket-Protocol: arcanine.v4 (never echoes ticket)
    │ 5. Authorizes ClientHello/ClientOpen (doc, scope, read) BEFORE room recovery
    │ 6. Enforces read / write / comment / seal / presence per frame
    ▼
  Storage Provider (PostgreSQL / Filesystem / Memory)
```

> **TLS termination:** `arca9-relay` listens on plain WebSocket (`ws://`).
> Always terminate TLS (`wss://`) at a reverse proxy, load balancer, or ingress
> controller in front of `arca9-relay` in production so upgrade headers and
> JWT Room Tickets are encrypted in transit.

## 2. Room Ticket JWT claims and keyring schema

### JWT header

- `alg` (required): `"EdDSA"` (Ed25519) or `"HS256"` (HMAC-SHA256).
- `typ` (optional): `"JWT"` or `"arcanine+jwt"`.
- `kid` (optional): key identifier (`1..=128` bytes) for key rotation.

Tokens MUST use compact unpadded base64url JWS encoding (`header.payload.signature`),
be at most `8192` bytes, and contain no `=`, whitespace, or ASCII control bytes.

### JWT payload claims

```json
{
  "sub": "user-123",
  "doc": "0123456789abcdef0123456789abcdef",
  "scope": "fedcba9876543210fedcba9876543210",
  "perms": ["read", "write", "presence"],
  "exp": 1735689900,
  "nbf": 1735689600,
  "iat": 1735689600,
  "iss": "https://auth.example.com",
  "aud": "arca9-relay",
  "jti": "tkt-01J9Z..."
}
```

| Claim | Required | Rules |
|---|---|---|
| `sub` | Yes | Non-empty string, `<= 256` bytes. |
| `doc` | Yes | 32-char **lowercase** hex (16-byte `DocumentId`). |
| `scope` | Yes | 32-char **lowercase** hex (16-byte `ScopeId`). |
| `perms` | Yes | Non-empty subset of `["read", "write", "comment", "seal", "presence"]`. |
| `exp` | Yes | Unix timestamp in seconds (`now > exp + clock_skew_secs` -> `TokenExpired`; default skew `30s`). |
| `nbf` | No | Unix timestamp in seconds (`now + clock_skew_secs < nbf` -> rejected). |
| `iat` | No | Non-negative integer Unix timestamp in seconds. |
| `iss` | No | Required and exact-matched when `--auth-issuer` (or keyring `issuer`) is set. |
| `aud` | No | String or non-empty array of strings; required and matched when `--auth-audience` (or keyring `audience`) is set. |
| `jti` | No | Non-empty string, `<= 128` bytes. |

### Permission behavior summary

- `read`: required to open a session (`ClientHello`/`ClientOpen`) and run
  `VersionSummary`, `ReadRequest`, `LineageRequest`, and `PlanReapplyRequest`.
- `write`: permits `ChangeBatch` (embedded replicas), all `CommandRequest`
  variants (`Execute`, `Undo`, `Redo`, `CloseUndoGroup`, `ExecuteReapplyPlan`),
  and implicitly grants presence (`allows_presence()`).
- `comment`: when granted without `write`, permits thin-client
  `CommandRequest::Execute` ONLY when every step in the decoded command or
  transaction is one of `CreateTextComment`, `AppendComment`, or
  `SetCommentStatus`. All other commands, undo/redo, and `ChangeBatch` fail with
  `Forbidden`.
- `seal`: privileged administrative document-rotation permission for
  `SealRequest` (`ADR-0026` scope sealing). Never grant `seal` to untrusted
  end-user tickets; in authenticated mode, `SealRequest` is strictly bound to
  same-document successor rotation (`successor_document_id == ticket.document_id`)
  and rejects cross-document targets with `Forbidden` before probing active
  slots or seeding successor state.
- `presence`: permits `PresenceUpdate` broadcast (unauthorized or expired
  presence updates are silently dropped).

### Keyring JSON schema (`--auth-keyring-file`) and `kid` rotation

For production key rotation, configure a JSON keyring file with `0600`
permissions:

```json
{
  "issuer": "https://auth.example.com",
  "audience": "arca9-relay",
  "clock_skew_secs": 30,
  "keys": [
    {
      "kid": "ed-2026-q4",
      "alg": "EdDSA",
      "key": "<unpadded-base64url-32-byte-ed25519-public-key>"
    },
    {
      "kid": "ed-2026-q3",
      "alg": "EdDSA",
      "key": "<unpadded-base64url-32-byte-previous-public-key>"
    }
  ]
}
```

Keyring constraints:

- `keys` must be non-empty; each entry's `key` must be **unpadded** base64url
  (no `=` or whitespace).
- `EdDSA` keys must decode to exactly `32` bytes (raw Ed25519 public key).
- `HS256` keys must decode to at least `32` bytes.
- Keys are strictly pinned to their configured `alg` (an `EdDSA` key is never
  evaluated for `HS256`, and vice versa), and non-null `kid` values must be
  unique per algorithm.
- Unknown top-level or key-entry JSON fields, duplicate JSON object keys,
  `clock_skew_secs > 3600`, and keyring files larger than `256 KiB` fail closed.

**Zero-downtime rotation workflow:**

1. Generate a new key pair (e.g., `kid: "ed-2027-q1"`) and add its public key to
   the relay keyring alongside the current key (`kid: "ed-2026-q4"`).
2. Restart/roll `arca9-relay` instances so all relays accept both `kid`s.
3. Switch your ticket-minting backend to sign new tickets with `kid: "ed-2027-q1"`.
4. After the previous ticket TTL + `clock_skew_secs` window has elapsed, remove
   `ed-2026-q4` from the keyring and roll the relay.

## 3. Running `arca9-relay` in production

Configuring any verification key source automatically activates room ticket
enforcement. Always pass `--require-auth` in production manifests as a
fail-closed guardrail: `arca9-relay` exits with status code `2` if
`--require-auth` is set without a key source, if `--auth-issuer` /
`--auth-audience` / `--auth-clock-skew-secs` is passed without a key source, or
if any env var, key length, or keyring file is invalid.

### Ed25519 with keyring file (recommended for multi-tenant production)

```bash
export ARCANINE_DATABASE_URL="postgres://arca9_relay:***@db.internal:5432/arca9"

arca9-relay \
  --bind 0.0.0.0:8080 \
  --multi-room \
  --max-rooms 256 \
  --provider postgres \
  --postgres-tls verify-full \
  --postgres-ca-cert /etc/arca9/pg-ca.pem \
  --require-auth \
  --auth-keyring-file /etc/arca9/room-ticket-keyring.json \
  --auth-issuer "https://auth.example.com" \
  --auth-audience "arca9-relay" \
  --auth-clock-skew-secs 30
```

### Single Ed25519 public key from environment variable

`--auth-ed25519-pubkey-env` (and `--auth-ed25519-pubkey`) accepts either a
64-char hex or base64url 32-byte raw Ed25519 public key, and may be repeated:

```bash
export ARCA9_TICKET_ED25519_PUBKEY="<64-char-hex-or-base64url-32-byte-pubkey>"

arca9-relay \
  --bind 0.0.0.0:8080 \
  --multi-room \
  --provider postgres \
  --require-auth \
  --auth-ed25519-pubkey-env ARCA9_TICKET_ED25519_PUBKEY \
  --auth-issuer "https://auth.example.com" \
  --auth-audience "arca9-relay"
```

### HS256 shared secret from environment variable

HS256 secrets are read exclusively from environment variables (never raw CLI
flags) and must be at least 32 bytes. Prefix the env value with `base64url:` to
pass binary key material, or omit the prefix for raw UTF-8 bytes:

```bash
export ARCA9_TICKET_HS256_SECRET="base64url:$(openssl rand -base64 32 | tr '+/' '-_' | tr -d '=')"

arca9-relay \
  --bind 0.0.0.0:8080 \
  --multi-room \
  --provider postgres \
  --require-auth \
  --auth-hs256-secret-env ARCA9_TICKET_HS256_SECRET \
  --auth-issuer "https://auth.example.com" \
  --auth-audience "arca9-relay" \
  --auth-clock-skew-secs 30
```

### CLI authentication flag reference

| Flag | Default | Notes |
|---|---|---|
| `--require-auth` | off | Fail-closed guardrail; exits with code `2` if no key source is configured. |
| `--auth-keyring-file <PATH>` | none | Single-value (`<= 256 KiB`). JSON keyring (`EdDSA` / `HS256` keys + optional `issuer`, `audience`, `clock_skew_secs`). |
| `--auth-ed25519-pubkey-env <VAR>` | none | Repeatable. Reads 64-char hex or base64url 32-byte Ed25519 public key from env. |
| `--auth-ed25519-pubkey <KEY>` | none | Repeatable. Inline 64-char hex or base64url 32-byte Ed25519 public key. |
| `--auth-hs256-secret-env <VAR>` | none | Repeatable. Reads `>= 32`-byte secret from env (raw UTF-8 or `base64url:<value>`). |
| `--auth-issuer <ISS>` | none | Single-value. Expected `iss` claim (overrides keyring `issuer`). |
| `--auth-audience <AUD>` | none | Single-value. Expected `aud` claim (overrides keyring `audience`). |
| `--auth-clock-skew-secs <SECS>` | `30` | Single-value. Non-negative integer skew allowance `<= 3600` (overrides keyring `clock_skew_secs`). |

When neither `--require-auth` nor any key source is passed, `arca9-relay`
starts in unauthenticated development mode (intended only for loopback or
isolated development networks).

## 4. Minting tickets with standard WebCrypto (TypeScript)

The snippet below uses only the standard Web Crypto API (`crypto.subtle`) with
zero external dependencies, so it runs unmodified in Deno Edge Functions,
Cloudflare Workers, Bun, and Node.js 20+ backends:

```ts
export type ArcaTicketPerm = "read" | "write" | "comment" | "seal" | "presence";

export interface MintRoomTicketInput {
  sub: string;
  doc: string; // 32-char lowercase hex (16 bytes)
  scope: string; // 32-char lowercase hex (16 bytes)
  perms: ArcaTicketPerm[];
  ttlSeconds?: number; // recommended: 120..300
  iss?: string;
  aud?: string;
  jti?: string;
  kid?: string;
}

const textEncoder = new TextEncoder();

function base64UrlEncode(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]!);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function encodeJsonSegment(obj: Record<string, unknown>): string {
  return base64UrlEncode(textEncoder.encode(JSON.stringify(obj)));
}

function buildPayload(input: MintRoomTicketInput): Record<string, unknown> {
  const now = Math.floor(Date.now() / 1000);
  const ttl = input.ttlSeconds ?? 180;
  const payload: Record<string, unknown> = {
    sub: input.sub,
    doc: input.doc.toLowerCase(),
    scope: input.scope.toLowerCase(),
    perms: input.perms,
    iat: now,
    nbf: now,
    exp: now + Math.trunc(ttl),
  };
  if (input.iss) payload.iss = input.iss;
  if (input.aud) payload.aud = input.aud;
  if (input.jti) payload.jti = input.jti;
  return payload;
}

/** Mint an EdDSA (Ed25519) Room Ticket from a PKCS#8 private key (DER bytes). */
export async function mintRoomTicketEd25519(
  input: MintRoomTicketInput,
  pkcs8PrivateKeyDer: Uint8Array<ArrayBuffer>,
): Promise<string> {
  const key = await crypto.subtle.importKey(
    "pkcs8",
    pkcs8PrivateKeyDer,
    { name: "Ed25519" },
    false,
    ["sign"],
  );
  const header: Record<string, unknown> = { alg: "EdDSA", typ: "arcanine+jwt" };
  if (input.kid) header.kid = input.kid;

  const signingInput = `${encodeJsonSegment(header)}.${encodeJsonSegment(buildPayload(input))}`;
  const sig = new Uint8Array(
    await crypto.subtle.sign("Ed25519", key, textEncoder.encode(signingInput)),
  );
  return `${signingInput}.${base64UrlEncode(sig)}`;
}

/** Mint an HS256 Room Ticket from a >= 32-byte symmetric secret. */
export async function mintRoomTicketHs256(
  input: MintRoomTicketInput,
  secretBytes: Uint8Array<ArrayBuffer>,
): Promise<string> {
  if (secretBytes.byteLength < 32) {
    throw new Error("HS256 secret must be at least 32 bytes");
  }
  const key = await crypto.subtle.importKey(
    "raw",
    secretBytes,
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const header: Record<string, unknown> = { alg: "HS256", typ: "arcanine+jwt" };
  if (input.kid) header.kid = input.kid;

  const signingInput = `${encodeJsonSegment(header)}.${encodeJsonSegment(buildPayload(input))}`;
  const sig = new Uint8Array(
    await crypto.subtle.sign("HMAC", key, textEncoder.encode(signingInput)),
  );
  return `${signingInput}.${base64UrlEncode(sig)}`;
}
```

## 5. Client SDK integration

Always prefer passing an **async ticket provider function** instead of a static
string so reconnects and mid-session `TokenExpired` recoveries mint a fresh
short-lived ticket automatically.

### TypeScript — Embedded runtime (`ArcaRelaySyncSession`)

```ts
import {
  ArcaDocumentSession,
  ArcaRelaySyncSession,
  type ArcaRoomTicketProvider,
} from "@arca9/collab";

const fetchRoomTicket: ArcaRoomTicketProvider = async () => {
  const res = await fetch(`/api/docs/${documentIdHex}/ticket`, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ scopeIdHex }),
  });
  if (!res.ok) throw new Error(`Ticket mint failed (${res.status})`);
  const { ticket } = (await res.json()) as { ticket: string };
  return ticket;
};

const documentSession = ArcaDocumentSession.create({
  documentIdHex,
  scopeIdHex,
  actorIdHex,
});

const syncSession = new ArcaRelaySyncSession({
  sessionIdHex,
  document: documentSession,
  ticket: fetchRoomTicket,
  maxTokenRefreshAttempts: 3, // default: 3
});

await syncSession.connect("wss://relay.example.com");
```

On the wire, `ArcaRelaySyncSession` passes
`buildArcaWebSocketProtocols(ticket)` (`["arcanine.v4", "arcanine.ticket.<jwt>"]`)
to `WebSocket`. If a short-lived ticket expires mid-session and `arca9-relay`
responds with `Nack("TokenExpired")`, `ArcaRelaySyncSession` requeues in-flight
batches, invokes `fetchRoomTicket()`, reconnects, and flushes the queued writes.

### TypeScript — WASM-free thin client (`ArcaThinClient`)

```ts
import {
  ArcaThinClient,
  type ArcaRoomTicketProvider,
} from "@arca9/collab/client";

const fetchRoomTicket: ArcaRoomTicketProvider = async () => {
  const res = await fetch(`/api/docs/${documentIdHex}/ticket`, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ scopeIdHex }),
  });
  if (!res.ok) throw new Error(`Ticket mint failed (${res.status})`);
  return ((await res.json()) as { ticket: string }).ticket;
};

const client = new ArcaThinClient({
  documentIdHex,
  scopeIdHex,
  ticket: fetchRoomTicket,
});

await client.connect("wss://relay.example.com");
```

You can also override `ticket` per connection via
`client.connect("wss://relay.example.com", { ticket: fetchRoomTicket })`.

### React — WASM-free store (`ArcaThinReactStore`)

```tsx
import { useEffect, useMemo } from "react";
import {
  ArcaThinDocumentProvider,
  ArcaThinReactStore,
  useArcaThinSnapshot,
} from "@arca9/react/client";

export function CollaborativeDoc({
  documentIdHex,
  scopeIdHex,
}: {
  documentIdHex: string;
  scopeIdHex: string;
}) {
  const store = useMemo(
    () =>
      ArcaThinReactStore.create({
        documentIdHex,
        scopeIdHex,
        ticket: async () => {
          const res = await fetch(`/api/docs/${documentIdHex}/ticket`, {
            method: "POST",
            credentials: "include",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({ scopeIdHex }),
          });
          if (!res.ok) throw new Error(`Ticket mint failed (${res.status})`);
          return ((await res.json()) as { ticket: string }).ticket;
        },
      }),
    [documentIdHex, scopeIdHex],
  );

  useEffect(() => {
    void store.connect("wss://relay.example.com");
    return () => store.dispose();
  }, [store]);

  return (
    <ArcaThinDocumentProvider store={store}>
      <StatusBanner />
    </ArcaThinDocumentProvider>
  );
}

function StatusBanner() {
  const snap = useArcaThinSnapshot();
  return <div>Status: {snap.status}</div>;
}
```

### Swift — Native connectors (`ArcaRelaySyncSession`, `ArcaThinClient`, `ArcaThinDocumentStore`)

Native Apple platforms send `Authorization: Bearer <jwt>` and
`Sec-WebSocket-Protocol: arcanine.v4` via `ArcaRoomTicket.makeWebSocketRequest`.

#### Embedded SwiftUI replica (`ArcaRelaySyncSession` in `Arca9SwiftUI`)

```swift
import Arca9Client
import Arca9SwiftUI

let ticketProvider: ArcaRoomTicketProvider = {
    try await apiClient.mintRoomTicket(documentId: documentId, scopeId: scopeId)
}

let syncSession = ArcaRelaySyncSession(
    sessionId: sessionId,
    document: observableDocument,
    reconnectPolicy: .default,
    ticketProvider: ticketProvider
)

try await syncSession.connect(url: URL(string: "wss://relay.example.com")!)
```

When `ticketProvider` is supplied and `reconnectPolicy.enabled` is `true`, a
mid-session `TokenExpired` `Nack` requeues in-flight changes and triggers an
automatic reconnect that invokes `ticketProvider()` for a fresh JWT.

#### Pure-Swift thin client (`ArcaThinClient` and `ArcaThinDocumentStore` in `Arca9Client`)

```swift
import Arca9Client

let ticketProvider: ArcaRoomTicketProvider = {
    try await apiClient.mintRoomTicket(documentId: documentId, scopeId: scopeId)
}

// Low-level actor API:
let thinClient = ArcaThinClient(
    documentId: documentId,
    scopeId: scopeId,
    ticketProvider: ticketProvider
)
let snapshot = try await thinClient.connect(url: URL(string: "wss://relay.example.com")!)

// @Observable @MainActor SwiftUI store:
let thinStore = ArcaThinDocumentStore(
    documentId: documentId,
    scopeId: scopeId,
    ticketProvider: ticketProvider
)
_ = try await thinStore.connect(url: URL(string: "wss://relay.example.com")!)
```

## 6. Security invariants and error handling

- **No URL query tokens:** Never append `?token=...` or `?ticket=...` to relay
  URLs. `collab-ws` ignores query parameters and official SDKs validate tickets
  locally before sending them strictly via `Authorization` or
  `Sec-WebSocket-Protocol`.
- **No raw token logging or echo:** `arca9-relay` responds to invalid
  upgrades with a generic HTTP `401 Unauthorized` (`"unauthorized"`), echoes
  only `arcanine.v4` on `101 Switching Protocols`, and never logs raw JWTs.
  Client-side validation failures throw `InvalidRoomTicket` without including
  the token string.
- **Short TTLs (2–5 minutes) and active expiry eviction:** Keep `exp - iat`
  short (120–300 seconds). Once `exp + clock_skew_secs` elapses, `arca9-relay`
  rejects reads and mutations with `TokenExpired` and proactively evicts active
  sessions (`Nack("TokenExpired")` + `Close`), stopping live fan-out for revoked
  users while active editors refresh seamlessly via their async ticket provider.
- **Handling `Unauthorized`, `Forbidden`, and `TokenExpired`:**
  - `Unauthorized` (HTTP `401` on upgrade): missing, expired, malformed,
    wrong-issuer/audience, or invalid-signature ticket. Official SDKs abort
    automatic reconnect loops on HTTP `401`; fetch a fresh ticket or
    re-authenticate the user before reconnecting explicitly.
  - `Forbidden` (`Nack` on handshake or operation, or HTTP `403` from an
    upstream gateway): terminal authorization refusal (wrong `doc`/`scope`,
    missing `read`/`write`/`comment`/`seal` permission, or cross-document
    `SealRequest`). Do **not** retry in a tight loop; surface read-only or
    access-denied UI instead.
  - `TokenExpired` (`Nack` on handshake, mid-session read/write/seal, or
    proactive expiry eviction): the previously valid ticket expired. When
    configured with a dynamic ticket provider, TypeScript `ArcaRelaySyncSession`
    automatically refreshes on **mid-session** `TokenExpired` (not initial
    handshake `TokenExpired`), and Swift `ArcaRelaySyncSession` automatically
    refreshes on `TokenExpired` reconnects; both bound consecutive refresh
    attempts by `maxTokenRefreshAttempts` (default `3`), resetting the counter
    only upon receiving a durable `Ack` (or explicit `connect()`/`disconnect()`).
