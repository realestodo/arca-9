# SPEC-013: Security and Authorization

Status: Accepted (v1 Room Ticket JWT authentication, dual WebSocket upgrade carriers, tenant/scope isolation, per-operation authorization, and ADR-0027 `"structural"` scope-policy authorization; optional actor signatures remain a future extension)
Depends on: SPEC-007, SPEC-008

> Implementation status: v1 Room Ticket JWT authentication and per-operation
> authorization are implemented in `runtime/crates/collab-ws` (`auth.rs`,
> `WebSocketRelay`, `MultiRoomWebSocketRelay`, and `arca9-relay`) and across
> the official TypeScript, React, and Swift connectors (`ArcaRelaySyncSession`,
> `ArcaThinClient`, `ArcaThinReactStore`, `ArcaThinDocumentStore`). Credentials
> are carried on the WebSocket HTTP upgrade rather than inside `ClientHello` or
> `ClientOpen` CBOR payloads, leaving `sync-protocol-frame` v4 (`SPEC-007`)
> unchanged. TLS termination is handled by a reverse proxy or ingress in front
> of `arca9-relay`; unauthenticated mode remains an explicit dev/trusted-network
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
| `perms` | array of strings | Required | Non-empty subset of `["read", "write", "comment", "seal", "presence", "structural"]`. Unknown permission strings or an empty array MUST be rejected (`InvalidClaim("perms")`). `"write"` does NOT imply `"structural"`. |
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
  "audience": "arca9-relay",
  "clock_skew_secs": 30,
  "keys": [
    { "kid": "ed-2026-q4", "alg": "EdDSA", "key": "<unpadded-base64url-32-byte-pubkey>" },
    { "kid": "hs-2026-q4", "alg": "HS256", "key": "<unpadded-base64url-secret-min-32-bytes>" }
  ]
}
```

`keys` MUST be non-empty; each entry's `key` MUST be unpadded base64url without
whitespace; optional `kid` values MUST be non-empty, at most `128` bytes, and
free of ASCII control characters. `issuer`, `audience` (an arbitrary deployment-chosen string matching `--auth-audience`, for example `"arca9-relay"`), and `clock_skew_secs`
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
- document read (`VersionSummary`, `ReadRequest` including `Query` `1..=15`, `RegistryKeys`, `BudgetReport`, and `AsOfRead` `[3]`, `FeedSubscribe` / `FeedUnsubscribe`, `CheckpointRequest [1]` `ListCheckpoints`, `LineageRequest`, `SuccessorIdMapRequest`, `PlanReapplyRequest`);
- document write (`ChangeBatch`, `ConditionalChangeBatch`, `ChangeGroupStart`/`Chunk`/`Commit`, `BulkCommandStart`/`Chunk`/`Commit`, full `CommandRequest` surface including conditional tag `20` and `CreateUndoMark`/`UndoToMark`);
- comment-only actions (`CommandRequest::Execute` and `BulkCommand*` restricted to comment steps, inspecting `host-command` tag `20` inner commands identically to tag `14`);
- scope sealing and checkpoint lifecycle (`SealRequest`, `SealFromCheckpointRequest`, `CheckpointRequest [0]` `CreateCheckpoint`, and `CheckpointRequest [2]` `DeleteCheckpoint`);
- ephemeral presence publication (`PresenceUpdate`);
- structural scope-policy, custom registry, and protected-definition actions (`ADR-0027`: operation `131` `RegistryAppend`, operation `132` `ScopePolicySet`, and `scope_policy.protected_definitions` — including `protected_fields` on `CreateComponent` `initial_fields` and `SetField` — on both embedded batches and thin `CommandRequest`/`BulkCommand*`);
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
| `ReadRequest` (`Query` `1..=15`, `RegistryKeys`, `BudgetReport` `[2]`, `AsOfRead` `[3]`, including `ReadStreamStart`/`ReadStreamChunk` responses) | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `FeedSubscribe` (tag `27`), `FeedUnsubscribe` (tag `30`, `ADR-0030`) | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `CheckpointRequest [1]` (`ListCheckpoints`, tag `39`, `ADR-0030`) | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `CheckpointRequest [0, label]` / `[2, checkpoint_id]` (`CreateCheckpoint` / `DeleteCheckpoint`, tag `39`, `ADR-0030`) | `seal` | Yes (after permission check) | `Nack("Forbidden")` if lacking `seal`; `Nack("TokenExpired")` if expired |
| `LineageRequest` | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `SuccessorIdMapRequest` (tag `43`, `ADR-0029`) | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `PlanReapplyRequest` | `read` | Yes (after permission check) | `Nack("Forbidden")` if lacking `read`; `Nack("TokenExpired")` if expired |
| `ChangeBatch`, `ConditionalChangeBatch` (tag `26`), `ChangeGroupStart`/`Chunk`/`Commit` (tags `36..=38`) (embedded replica) | `write` (+ `structural` if any op is `131` `RegistryAppend`, `132` `ScopePolicySet`, or hits `scope_policy.protected_definitions` including `protected_fields` on `ComponentCreate` `initial_fields`) + `ChangeMetadata.principal_id == ticket.sub` (fail-closed by default) | Yes (after permission check) | `Nack("Forbidden")` if lacking `write`, required `structural`, or valid `principal_id` (`reason=principal_mismatch;` always, `reason=principal_required;` unless dev-only `--allow-unattributed-embedded`); `Nack("TokenExpired")` if expired |
| `CommandRequest::Execute` (including tag `20` conditional transactions) and `BulkCommandStart`/`Chunk`/`Commit` (tags `33..=35`) (thin) | `write` (+ `structural` if command includes `AppendRegistryDefinitions` / op `131`, tag `19` `SetScopePolicy` / op `132`, or hits `scope_policy.protected_definitions` including `protected_fields` on `CreateComponent` `initial_fields`), or `comment` if comment-only | Yes (after permission check) | `Nack("Forbidden")` if lacking permission; `Nack("TokenExpired")` if expired |
| `CommandRequest::{Undo, Redo, CloseUndoGroup, ExecuteReapplyPlan, CreateUndoMark, UndoToMark}` (thin) | `write` (+ `structural` if resulting operations include op `131`/`132` or hit `scope_policy.protected_definitions`) | Yes (after permission check) | `Nack("Forbidden")` if lacking permission; `Nack("TokenExpired")` if expired |
| `SealRequest` (`ADR-0026`), `SealFromCheckpointRequest` (tag `41`, `ADR-0030`) | `seal` + `successor_document_id == ticket.document_id` | Yes (after permission check) | `Nack("Forbidden")` if lacking `seal` or targeting another document (before slot probe/seeding); `Nack("TokenExpired")` if expired |
| `PresenceUpdate` | `presence` or `write` (`allows_presence()`) | Yes | Silently dropped (ephemeral; not broadcast, no `Nack`) |

`seal` is a privileged administrative document-rotation permission and MUST NOT
be granted to untrusted end-user tickets. Even with `seal`, authenticated
`SealRequest` and `SealFromCheckpointRequest` handling MUST enforce
`successor_document_id == ticket.document_id`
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

When a ticket grants `comment` without `write`, `CommandRequest::Execute` (and
`BulkCommandStart`/`Chunk`/`Commit`) is permitted ONLY when the decoded
`HostCommand` is a single comment step, a non-empty `host-transaction` (tag
`14`), or a non-empty `host-conditional-transaction` (tag `20`, [ADR-0029](../adrs/0029-host-command-read-ergonomics-actor-reuse-and-large-writes.md))
whose step commands consist exclusively of:

- `CreateTextComment`
- `AppendComment`
- `SetCommentStatus`

Any non-comment step, mixed transaction, empty transaction, undecodable command,
`Undo`, `Redo`, `CloseUndoGroup`, `ExecuteReapplyPlan`, `CreateUndoMark`, or
`UndoToMark` MUST be refused with `Nack("Forbidden")`.

### Actor reuse and verified principal attribution (ADR-0029)

Optional `ClientOpen` `options` (`0 => device-id`, `1 => actor-mode`) MUST NOT
weaken scope binding, per-operation permission checks, or principal attribution:

- Per-device slot reuse (`actor_mode = 0` with `device-id`) MUST namespace slot
  allocation strictly by `(document_id, scope_id, ticket.sub, device_id)` so two
  distinct principals supplying the same `device_id` never share or contend on
  each other's actor slot.
- `ServiceWriter` (`actor_mode = 1`) shares a single room-managed `ActorId`
  across stateless writers strictly for `actor_clock` compaction; every frame is
  still authorized against the calling socket's verified Room Ticket, and
  attribution to a person or service principal MUST always read the verified
  ticket `sub` (and `ChangeMetadata.principal_id`), never `ActorId`.
- **Thin writes (relay-stamped):** For every authenticated thin mutation
  (`CommandRequest::Execute`, `BulkCommandCommit`, `ExecuteReapplyPlan`, `Undo`,
  `Redo`, and `UndoToMark`) under both `SessionActor` and `ServiceWriter`, the
  relay MUST stamp `ChangeMetadata.principal_id = MetadataValue::Text(ticket.sub)`
  before persistence (and `origin = "service-writer"` or `"thin"` for execute,
  bulk, and reapply commits; `"undo"` / `"redo"` for undo/redo replay).
- **Embedded writes (client-stamped, relay-enforced fail-closed):** Because
  `ChangeId` commits cryptographically to `ChangeMetadata`, the relay CANNOT
  mutate `principal_id` post-hoc. Authenticated embedded replicas stamp
  `principal_id` locally (`DocumentRuntime::set_principal_id` /
  `WasmRuntime.setPrincipalId`, auto-populated from ticket `sub` by
  `ArcaRelaySyncSession`), and BEFORE persistence on every incoming `ChangeBatch`,
  `ConditionalChangeBatch`, and `ChangeGroupCommit`, an authenticated relay MUST
  inspect every `ChangeRecord`:
  1. **Anti-spoofing (ALWAYS ON):** If `record.metadata.principal_id` is
     `Some(value)` and `value != MetadataValue::Text(ticket.sub)`, the relay
     MUST reject the entire batch with `Nack("Forbidden", "reason=principal_mismatch;")`
     regardless of server flags.
  2. **Fail-closed missing principal (default):** If `record.metadata.principal_id`
     is `None`, the relay MUST reject the entire batch with
     `Nack("Forbidden", "reason=principal_required;")` unless the dev-only
     `--allow-unattributed-embedded` opt-out (`allow_unattributed_embedded = true`,
     NEVER for production) is explicitly enabled.

### Structural permission rule (ADR-0027)

`structural` is an elevated document-structure permission (`allows_structural() == true`
ONLY when `"structural"` is explicitly present in `perms`; `"write"` NEVER implies
`"structural"`). Ordinary collaborators and automated content agents SHOULD receive
`["read", "write"]`, reserving `"structural"` for backend seeders and administrative
principals.

Before durable append on both embedded `ChangeBatch`/`ConditionalChangeBatch`/`ChangeGroupCommit`
and thin `CommandRequest`/`BulkCommand*` (`Execute`, `BulkCommandCommit`, `Undo`,
`Redo`, `ExecuteReapplyPlan`, `UndoToMark`), an authenticated relay MUST verify
`allows_structural()` whenever the batch or command:

1. contains operation `131` (`RegistryAppend` / `AppendRegistryDefinitions`,
   enforced unconditionally on the relay even before `scope_policy` is established,
   and locally on `DocumentRuntime` whenever an effective `scope_policy` is set)
   or operation `132` (`ScopePolicySet` / `host-set-scope-policy` tag `19`); or
2. performs a protected action (`create`, `attach`, `move`, `detach`, `tombstone`,
   `restore`) listed in `protected_actions`, or writes a protected field via
   either `CreateComponent` (`129` `initial_fields`) or `SetField` (`130`)
   targeting a field listed in `protected_fields` (or any field when
   `protected_fields` is omitted and `set_field` is in `protected_actions`), on a
   component whose pinned definition matches a rule in the room's effective
   `scope_policy.protected_definitions`.

Additionally, `RelayRoomConfig::default().refuse_conflicting_definitions` defaults
to `true` (fail-closed), refusing any `RegistryAppend` (even from a `structural`
writer) that would introduce a `DefinitionKeyConflict` under an existing
`(type_id, schema_version)` key unless explicitly opted out via
`--allow-conflicting-definitions`.

Unauthorized structural writes MUST be refused before persistence with non-transient
`Nack("Forbidden")`. Local `DocumentRuntime` sessions mirror this rule via session
`AuthoringPrivileges { structural }` (default `false`).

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
  (default `3`). The limit counts refreshes that did not produce a working
  connection. It resets upon receiving a durable `Ack` (or an authenticated
  response on a thin or feed session), on explicit `connect()` /
  `disconnect()`, and when the connection being lost had stayed connected for
  at least 10 seconds, because its ticket had worked and its expiry is routine.
  It never resets merely on `ServerHello` or catch-up completion, so a relay
  that admits a session and then refuses its frames still ends the loop.

## Validation

The relay validates envelopes, identity, declared schema compatibility and
resource limits. Full semantic validation is performed by the room's headless
`DocumentRuntime` before durable append (`SPEC-008`).

## Cryptographic integrity

Change hashes MUST cover canonical bytes (`SPEC-002`). Optional actor signatures
MAY be added later without changing logical change identity rules; signature
fields must therefore be versioned separately.

## Secrets

Provider credentials MUST remain server-side. Client SDKs and host change-feed consumers receive relay
endpoints and short-lived Room Ticket JWTs, never database service credentials; direct SQL polling of `arca_changes` is explicitly rejected ([ADR-0030](../adrs/0030-change-feed-and-pinned-checkpoints.md)).
On `arca9-relay`, symmetric HS256 secrets MUST be supplied via environment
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
`SealRequest` and `SealFromCheckpointRequest` frames MUST restrict `successor_document_id == ticket.document_id`.
Conformance tests MUST verify rejection of cross-document and cross-scope tickets.

## Data handling

Presence and custom metadata require strict size limits. Attachments use
content-addressed blob references and separate authorization.
