# SPEC-013: Security and Authorization

Status: Accepted (v1 Room Ticket JWT authentication, dual WebSocket upgrade carriers, tenant/scope isolation, and per-operation authorization implemented in collab-ws / arcanine-relay and official TypeScript/React/Swift connectors; optional actor signatures and component-specific policy hooks remain future extensions)
Depends on: SPEC-007, SPEC-008

> Implementation status: v1 Room Ticket JWT authentication and per-operation
> authorization are implemented in `runtime/crates/collab-ws` (`auth.rs`,
> `WebSocketRelay`, `MultiRoomWebSocketRelay`, and `arcanine-relay`) and across
> the official TypeScript, React, and Swift connectors (`ArcaRelaySyncSession`,
> `ArcaThinClient`, `ArcaThinReactStore`, `ArcaThinDocumentStore`). Credentials
> are carried on the WebSocket HTTP upgrade rather than inside `ClientHello` or
> `ClientOpen` CBOR payloads, leaving `sync-protocol-frame` v4 (`SPEC-007`)
> unchanged. TLS termination is handled by a reverse proxy or ingress in front
> of `arcanine-relay`; unauthenticated mode remains an explicit dev/trusted-network
> default only when neither `--require-auth` nor any verification key source is
> configured. See [`docs/auth-room-tickets.md`](../docs/auth-room-tickets.md)
> for deployment, key rotation, and SDK integration details.

## Trust model

Clients are untrusted. Host applications and identity providers own user
authentication and domain-level access control (for example workspace
membership or row-level security) and mint short-lived, scope-bound **Room
Ticket** JWTs for the relay. The relay verifies ticket signatures, claims, and
per-operation permissions without coupling to any specific identity provider or
database vendor.

Providers are trusted to satisfy their contract (`SPEC-009`) but MUST still be
isolated by credentials and document scope.

## Room Ticket JWT v1 Contract

Room Tickets are compact JWS tokens (`header.payload.signature`, RFC 7515 /
RFC 7519) using unpadded base64url encoding (`base64url` without `=`).

### Framing and size limits

- Total encoded token length MUST be `1..=8192` bytes (`MAX_TICKET_JWT_BYTES`).
- Tokens MUST consist of exactly three non-empty dot-separated segments.
- Tokens MUST NOT contain `=`, ASCII whitespace, or ASCII control characters.

### Protected header

| Field | Requirement | Rules |
|---|---|---|
| `alg` | Required | MUST be `"EdDSA"` (Ed25519) or `"HS256"` (HMAC-SHA256). All other algorithms (including `"none"` and RSA/ECDSA families) MUST be rejected (`UnsupportedAlgorithm`). |
| `typ` | Optional | When present, MUST be `"JWT"` or `"arcanine+jwt"` (`UnsupportedType` otherwise). |
| `kid` | Optional | When present, MUST be a non-empty string of at most `128` bytes (`MAX_TOKEN_ID_BYTES`). |

**Strict algorithm-pinned key selection:** Verification keys are typed by
algorithm (`EdDSA` requires a 32-byte raw Ed25519 public key; `HS256` requires a
secret of at least `32` bytes, `MIN_HS256_SECRET_BYTES`). A key configured for
`EdDSA` MUST NEVER be evaluated as an `HS256` secret and vice versa, preventing
algorithm-confusion attacks. When `kid` is present in the JWT header, only keys
matching both `alg` and `kid` are candidates (`UnknownKeyId` if none match).
When `kid` is absent, any configured key matching `alg` is evaluated.

### Payload claims

| Claim | Type | Requirement | Validation rules |
|---|---|---|---|
| `sub` | string | Required | Non-empty subject identifier, at most `256` bytes (`MAX_SUBJECT_BYTES`). |
| `doc` | string | Required | Exactly 32 lowercase hexadecimal characters (`[0-9a-f]{32}`) encoding the 16-byte `DocumentId`. |
| `scope` | string | Required | Exactly 32 lowercase hexadecimal characters (`[0-9a-f]{32}`) encoding the 16-byte `ScopeId`. |
| `perms` | array of strings | Required | Non-empty subset of `["read", "write", "comment", "seal", "presence"]`. Unknown permission strings or an empty array MUST be rejected (`InvalidClaim("perms")`). |
| `exp` | uint (Unix seconds) | Required | Expiration timestamp. A ticket is expired when `now > exp + clock_skew_secs` (`TokenExpired`). Default `clock_skew_secs` is `30` (`DEFAULT_CLOCK_SKEW_SECS`). |
| `nbf` | uint (Unix seconds) | Optional | Not-before timestamp. Rejected (`TokenNotYetValid`) when `now + clock_skew_secs < nbf`. |
| `iat` | uint (Unix seconds) | Optional | Issued-at timestamp; when present, MUST be a non-negative integer. |
| `iss` | string | Optional | Issuer. When the relay configures an expected issuer, `iss` MUST be present and equal to it (`InvalidIssuer`); otherwise, if present, it MUST be a string. |
| `aud` | string or array of strings | Optional | Audience. When the relay configures an expected audience, `aud` MUST equal it or be a non-empty array of strings containing it (`InvalidAudience`). |
| `jti` | string | Optional | Non-empty token identifier of at most `128` bytes (`MAX_TOKEN_ID_BYTES`). |

### Keyring JSON format

A relay MAY load multiple verification keys for zero-downtime key rotation via a
JSON keyring (`RoomTicketVerifier::from_keyring_json`, CLI `--auth-keyring-file`):

```json
{
  "issuer": "https://auth.example.com",
  "audience": "arcanine-relay",
  "clock_skew_secs": 30,
  "keys": [
    { "kid": "ed-2026-q4", "alg": "EdDSA", "key": "<unpadded-base64url-32-byte-pubkey>" },
    { "kid": "hs-2026-q4", "alg": "HS256", "key": "<unpadded-base64url-secret-min-32-bytes>" }
  ]
}
```

`keys` MUST be non-empty; each entry's `key` MUST be unpadded base64url without
whitespace; optional `kid` values MUST be non-empty, at most `128` bytes, and
free of ASCII control characters. `issuer`, `audience`, and `clock_skew_secs`
are optional top-level fields (overridable by CLI flags).

## WebSocket upgrade transport carriers

An authenticated relay accepts a Room Ticket via two standard WebSocket HTTP
upgrade carriers (and rejects all others):

1. **Native / server clients (`Authorization` header):**
   `Authorization: Bearer <jwt>` (case-insensitive `Bearer` scheme, exactly one
   `Authorization` header, single token). Official Swift connectors
   (`ArcaRoomTicket.makeWebSocketRequest`) use this carrier while also offering
   `Sec-WebSocket-Protocol: arcanine.v4`.
2. **Browser clients (`Sec-WebSocket-Protocol` subprotocol list):**
   `Sec-WebSocket-Protocol: arcanine.v4, arcanine.ticket.<jwt>` (where
   `ARCANINE_WS_SUBPROTOCOL = "arcanine.v4"` and
   `ARCANINE_TICKET_SUBPROTOCOL_PREFIX = "arcanine.ticket."`). Official
   TypeScript and React connectors (`buildArcaWebSocketProtocols`) use this
   carrier because browser `WebSocket` APIs cannot set custom HTTP headers.

Normative carrier rules:

- **Negotiated subprotocol echo:** When `arcanine.v4` is offered, the relay's
  HTTP `101 Switching Protocols` response MUST echo ONLY
  `Sec-WebSocket-Protocol: arcanine.v4`. It MUST NEVER echo any
  `arcanine.ticket.*` token back to the client.
- **Zero URL query tokens:** The relay MUST NOT read tickets from URL query
  parameters (`?token=...`), and official connectors MUST NOT place tickets in
  URLs, preventing leakage into proxy logs, browser history, and `Referer`
  headers.
- **Fail-closed on conflicting carriers:** Multiple `Authorization` headers,
  multiple `arcanine.ticket.*` subprotocol entries, or differing tokens across
  both carriers MUST fail closed (`ConflictingTickets`). Supplying the exact
  identical token in both carriers is permitted.
- **Upgrade failure response:** Missing, malformed, conflicting, or invalid
  tickets at upgrade time MUST be rejected with HTTP `401 Unauthorized` and a
  generic body (`"unauthorized"`) without echoing the raw token or exposing
  internal cryptographic verification details. If an authenticated relay receives
  an unauthenticated socket programmatically without a verified ticket, it MUST
  close the socket with RFC 6455 `1008 Policy`.

## Authorization

The relay authorizes:

- scope handshake and subscription (`ClientHello` / `ClientOpen`);
- document read (`VersionSummary`, `ReadRequest`, `LineageRequest`, `PlanReapplyRequest`);
- document write (`ChangeBatch`, full `CommandRequest` surface);
- comment-only actions (`CommandRequest::Execute` restricted to comment steps);
- scope sealing (`SealRequest`);
- ephemeral presence publication (`PresenceUpdate`);
- component-specific actions if policy requires (future extension);
- snapshot upload and agent actor permissions (future extensions).

Authorization results MUST be evaluated before durable append and, on
`MultiRoomWebSocketRelay`, handshake authorization MUST run **before room
materialization** (`acquire_or_recover_room`) so an unauthorized connection
cannot trigger cold-room provider recovery or occupy a `max_loaded_rooms` slot.

### Pre-room-materialization handshake check

On the first frame (`ClientHello` or `ClientOpen`), an authenticated relay MUST
evaluate in order:

1. Ticket expiration (`now > exp + clock_skew_secs`) -> `Nack("TokenExpired")`
   followed by `Close`.
2. Exact `(document_id, scope_id)` match against ticket `doc` and `scope`
   claims -> `Nack("Forbidden")` followed by `Close`.
3. `read` permission in `perms` -> `Nack("Forbidden")` followed by `Close`.

### Per-operation permission matrix

| Frame / Operation | Required permission | Mid-session `exp` check | Denial behavior |
|---|---|---|---|
| `ClientHello` / `ClientOpen` | Matching `doc` + `scope`, `read` | Yes (checked first) | `Nack("TokenExpired")` or `Nack("Forbidden")` + `Close` (before room recovery; single-room relays echo caller target IDs and never disclose configured room IDs) |
| `VersionSummary` (catch-up) | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `ReadRequest` (`Query`, `RegistryKeys`) | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `LineageRequest` | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `PlanReapplyRequest` | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `ChangeBatch` (embedded replica) | `write` | Yes (after permission check) | `Nack("Forbidden")` if lacking `write`; `Nack("TokenExpired")` if expired |
| `CommandRequest::Execute` (thin) | `write`, or `comment` if comment-only | Yes (after permission check) | `Nack("Forbidden")` if lacking permission; `Nack("TokenExpired")` if expired |
| `CommandRequest::{Undo, Redo, CloseUndoGroup, ExecuteReapplyPlan}` (thin) | `write` | Yes (after permission check) | `Nack("Forbidden")` if lacking `write`; `Nack("TokenExpired")` if expired |
| `SealRequest` (`ADR-0026`) | `seal` + `successor_document_id == ticket.document_id` | Yes (after permission check) | `Nack("Forbidden")` if lacking `seal` or targeting another document (before slot probe/seeding); `Nack("TokenExpired")` if expired |
| `PresenceUpdate` | `presence` or `write` (`allows_presence()`) | Yes | Silently dropped (ephemeral; not broadcast, no `Nack`) |

`seal` is a privileged administrative document-rotation permission and MUST NOT
be granted to untrusted end-user tickets. Even with `seal`, authenticated
`SealRequest` handling MUST enforce `successor_document_id == ticket.document_id`
before probing active multi-room slots or seeding a successor scope, preventing
cross-document liveness probing or cross-tenant state seeding.

### Active mid-session expiry eviction

Authenticated relay sessions MUST NOT remain subscribed indefinitely after their
ticket expires. In addition to per-frame `exp + clock_skew_secs` checks on reads
and mutations, the relay MUST arm an expiry deadline for `exp + clock_skew_secs`
on every authenticated session loop and, once elapsed, proactively remove the
session from fan-out/presence registries, send an unsolicited
`Nack("TokenExpired")` followed by `Close`, and close the WebSocket with RFC
6455 status `1008 Policy`.

### Comment-only thin command rule

When a ticket grants `comment` without `write`, `CommandRequest::Execute` is
permitted ONLY when the decoded `HostCommand` is either a single comment step or
a non-empty transaction consisting exclusively of:

- `CreateTextComment`
- `AppendComment`
- `SetCommentStatus`

Any non-comment step, mixed transaction, empty transaction, undecodable command,
`Undo`, `Redo`, `CloseUndoGroup`, or `ExecuteReapplyPlan` MUST be refused with
`Nack("Forbidden")`.

### Mid-session `TokenExpired` vs `Forbidden` semantics

Both `Forbidden` and `TokenExpired` are non-transient `Nack` codes (`SPEC-007`
Nack classes):

- **`Forbidden`** (and HTTP `401 Unauthorized` on upgrade) is terminal for
  automatic reconnection: the caller lacks the required scope binding,
  permission, or valid credential (evaluated before expiry on mutating frames so
  a read-only principal is never misclassified as expired). Clients MUST NOT
  enter an unbounded reconnect loop on `Forbidden` or HTTP `401 Unauthorized`.
- **`TokenExpired`** signals that an otherwise-authorized ticket's `exp` (plus
  `clock_skew_secs`) elapsed mid-session (either in response to a frame or via
  proactive expiry eviction). Clients configured with a dynamic async ticket
  provider (such as `ArcaRelaySyncSession` in TypeScript and Swift) MAY requeue
  in-flight outbound changes, fetch a fresh short-lived ticket, reconnect, and
  flush pending writes, bounded by a finite `maxTokenRefreshAttempts` limit
  (default `3`) that resets **only** upon receiving a durable `Ack` (or on
  explicit `connect()` / `disconnect()`), never merely on `ServerHello` or
  catch-up completion.

## Validation

The relay validates envelopes, identity, declared schema compatibility and
resource limits. Full semantic validation is performed by the room's headless
`DocumentRuntime` before durable append (`SPEC-008`).

## Cryptographic integrity

Change hashes MUST cover canonical bytes (`SPEC-002`). Optional actor signatures
MAY be added later without changing logical change identity rules; signature
fields must therefore be versioned separately.

## Secrets

Provider credentials MUST remain server-side. Client SDKs receive relay
endpoints and short-lived Room Ticket JWTs, never database service credentials.
On `arcanine-relay`, symmetric HS256 secrets MUST be supplied via environment
variables (`--auth-hs256-secret-env`) or a restricted keyring file
(`--auth-keyring-file`), never as raw command-line arguments, and raw ticket
strings MUST NOT be logged or echoed in error messages.

## Tenant isolation

Every provider query MUST include tenant/document scope `(document_id, scope_id)`.
Every Room Ticket is cryptographically bound to a single `(doc, scope)` pair and
verified on `ClientHello`/`ClientOpen` prior to room recovery and on every
session frame. Single-room authenticated relays MUST reject cross-tenant tickets
with `Nack("Forbidden")` + `Close` echoing only the caller's target IDs so the
configured `(document_id, scope_id)` is never disclosed, and authenticated
`SealRequest` frames MUST restrict `successor_document_id == ticket.document_id`.
Conformance tests MUST verify rejection of cross-document and cross-scope tickets.

## Data handling

Presence and custom metadata require strict size limits. Attachments use
content-addressed blob references and separate authorization.
