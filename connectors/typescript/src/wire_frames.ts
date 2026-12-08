import {
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  type CborValue,
} from "./cbor_codec";
import {
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  isArcaError,
  sha256DomainSeparatedBytes,
  type ArcaError,
} from "./core_types";
import {
  MAX_HOST_PRECONDITIONS,
  decodeHostPreconditionValue,
  encodeHostPreconditionValue,
  type HostPrecondition,
} from "./host_command";
import {
  decodeDocumentSealValue,
  decodePredecessorLinkValue,
  decodeSuccessorIdMap,
  encodeDocumentSealValue,
  encodePredecessorLinkValue,
  type ArcaDocumentSeal,
  type ArcaPredecessorLink,
  type ArcaScopeLineage,
  type ArcaSuccessorIdMap,
} from "./reapply_plan";

export type {
  ArcaDocumentSeal,
  ArcaPredecessorLink,
  ArcaScopeLineage,
  ArcaSuccessorIdMap,
} from "./reapply_plan";

/**
 * SPEC-007 wire frame type tags (`specs/007-sync-protocol.md`, `schemas/wire-protocol.cddl`).
 */
export enum ArcaWireFrameType {
  ClientHello = 1,
  ServerHello = 2,
  VersionSummary = 3,
  CatchUpBatch = 4,
  ChangeBatch = 5,
  SnapshotStart = 6,
  SnapshotChunk = 7,
  Ack = 8,
  Nack = 9,
  PresenceUpdate = 10,
  Ping = 11,
  Pong = 12,
  Close = 13,
  ClientOpen = 14,
  ServerOpen = 15,
  CommandRequest = 16,
  CommandResponse = 17,
  ReadRequest = 18,
  ReadResponse = 19,
  PatchPush = 20,
  SealRequest = 21,
  LineageRequest = 22,
  ScopeLineage = 23,
  PlanReapplyRequest = 24,
  PlanReapplyResponse = 25,
  ConditionalChangeBatch = 26,
  FeedSubscribe = 27,
  FeedBatch = 28,
  FeedCursorExpired = 29,
  FeedUnsubscribe = 30,
  ReadStreamStart = 31,
  ReadStreamChunk = 32,
  BulkCommandStart = 33,
  BulkCommandChunk = 34,
  BulkCommandCommit = 35,
  ChangeGroupStart = 36,
  ChangeGroupChunk = 37,
  ChangeGroupCommit = 38,
  CheckpointRequest = 39,
  CheckpointResponse = 40,
  SealFromCheckpointRequest = 41,
  UndoMarkResponse = 42,
  SuccessorIdMapRequest = 43,
  SuccessorIdMapResponse = 44,
  MultiFeedSubscribe = 45,
  MultiFeedBatch = 46,
  MultiFeedCursorExpired = 47,
  MultiFeedUnsubscribe = 48,
}

/** Complete contiguous `sync-protocol-frame@4` frame type tag list (`1..=48`, `ADR-0030` + `0.1.0-alpha.5`). */
export const WIRE_PROTOCOL_FRAME_TAGS: readonly ArcaWireFrameType[] =
  Object.freeze([
    ArcaWireFrameType.ClientHello,
    ArcaWireFrameType.ServerHello,
    ArcaWireFrameType.VersionSummary,
    ArcaWireFrameType.CatchUpBatch,
    ArcaWireFrameType.ChangeBatch,
    ArcaWireFrameType.SnapshotStart,
    ArcaWireFrameType.SnapshotChunk,
    ArcaWireFrameType.Ack,
    ArcaWireFrameType.Nack,
    ArcaWireFrameType.PresenceUpdate,
    ArcaWireFrameType.Ping,
    ArcaWireFrameType.Pong,
    ArcaWireFrameType.Close,
    ArcaWireFrameType.ClientOpen,
    ArcaWireFrameType.ServerOpen,
    ArcaWireFrameType.CommandRequest,
    ArcaWireFrameType.CommandResponse,
    ArcaWireFrameType.ReadRequest,
    ArcaWireFrameType.ReadResponse,
    ArcaWireFrameType.PatchPush,
    ArcaWireFrameType.SealRequest,
    ArcaWireFrameType.LineageRequest,
    ArcaWireFrameType.ScopeLineage,
    ArcaWireFrameType.PlanReapplyRequest,
    ArcaWireFrameType.PlanReapplyResponse,
    ArcaWireFrameType.ConditionalChangeBatch,
    ArcaWireFrameType.FeedSubscribe,
    ArcaWireFrameType.FeedBatch,
    ArcaWireFrameType.FeedCursorExpired,
    ArcaWireFrameType.FeedUnsubscribe,
    ArcaWireFrameType.ReadStreamStart,
    ArcaWireFrameType.ReadStreamChunk,
    ArcaWireFrameType.BulkCommandStart,
    ArcaWireFrameType.BulkCommandChunk,
    ArcaWireFrameType.BulkCommandCommit,
    ArcaWireFrameType.ChangeGroupStart,
    ArcaWireFrameType.ChangeGroupChunk,
    ArcaWireFrameType.ChangeGroupCommit,
    ArcaWireFrameType.CheckpointRequest,
    ArcaWireFrameType.CheckpointResponse,
    ArcaWireFrameType.SealFromCheckpointRequest,
    ArcaWireFrameType.UndoMarkResponse,
    ArcaWireFrameType.SuccessorIdMapRequest,
    ArcaWireFrameType.SuccessorIdMapResponse,
    ArcaWireFrameType.MultiFeedSubscribe,
    ArcaWireFrameType.MultiFeedBatch,
    ArcaWireFrameType.MultiFeedCursorExpired,
    ArcaWireFrameType.MultiFeedUnsubscribe,
  ]);

/** Thin-session actor allocation mode carried in `ClientOpen` options (`ADR-0029` Q(a) + Addition C). */
export type ArcaThinActorMode = "session" | "service-writer";

/** Maximum reassembled byte size for `ReadStreamStart`/`ReadStreamChunk` (`64 MiB`). */
export const MAX_READ_STREAM_BYTES = 64 * 1024 * 1024;
/** Maximum UTF-8 byte length of a thin `ClientOpen` `deviceId` (`1..=128`). */
export const MAX_CLIENT_DEVICE_ID_BYTES = 128;
/** Maximum entries requested per `FeedBatch` in `FeedSubscribe` (`1..=1024`, `ADR-0030` Item 5). */
export const MAX_FEED_BATCH_CHANGES = 1024;
/** Maximum UTF-8 byte length of a named checkpoint label (`0..=256`, `ADR-0030` Item 9). */
export const MAX_CHECKPOINT_LABEL_BYTES = 256;
/** Maximum UTF-8 byte length of a `clientOperationId` (`1..=128`, `0.1.0-alpha.5` Item 8). */
export const MAX_CLIENT_OPERATION_ID_BYTES = 128;
/** Maximum document IDs in a `MultiFeedSubscribe` filter (`0.1.0-alpha.5` Item 4). */
export const MAX_MULTI_FEED_DOCUMENT_FILTER = 4096;

/**
 * Negotiable artifact kinds carried by a Nack (`artifact-kind` in
 * `schemas/wire-protocol.cddl`).
 */
export enum ArcaArtifactKind {
  ChangeBody = 1,
  CanonicalState = 2,
  SnapshotBlob = 3,
  SyncProtocolFrame = 4,
}

/** Sync protocol frame version of the single current contract (ADR-0021). */
export const WIRE_PROTOCOL_VERSION = 4;
/** Change-body version of the executable artifact tuple. */
export const CHANGE_BODY_VERSION = 2;
/** Canonical-state epoch of the executable artifact tuple. */
export const CANONICAL_STATE_EPOCH = 4;
/** Snapshot-blob version of the executable artifact tuple. */
export const SNAPSHOT_BLOB_VERSION = 4;
export const DEFAULT_MAX_FRAME_BYTES = 4 * 1024 * 1024;
export const MAX_SNAPSHOT_CHUNK_DATA_BYTES = 16 * 1024 * 1024;
/** Canonical WebSocket subprotocol identifier negotiated with `collab-ws` (SPEC-013). */
export const ARCANINE_WS_SUBPROTOCOL = "arcanine.v4";
/** Browser WebSocket `Sec-WebSocket-Protocol` carrier prefix for room tickets (SPEC-013). */
export const ARCANINE_TICKET_SUBPROTOCOL_PREFIX = "arcanine.ticket.";
/** Closed set of SPEC-013 / ADR-0027 Room Ticket JWT permission strings (`perms`). */
export const ARCANINE_ROOM_TICKET_PERMISSIONS = [
  "read",
  "write",
  "comment",
  "seal",
  "presence",
  "structural",
] as const;
/** One SPEC-013 / ADR-0027 Room Ticket permission string. `"write"` never implies `"structural"`. */
export type ArcaRoomTicketPermission =
  (typeof ARCANINE_ROOM_TICKET_PERMISSIONS)[number];

/** SPEC-013 v1 Room Ticket JWT payload claims. */
export interface ArcaRoomTicketClaims {
  readonly sub: string;
  readonly doc: string;
  readonly scope: string;
  readonly perms: readonly ArcaRoomTicketPermission[];
  readonly exp: number;
  readonly nbf?: number;
  readonly iat?: number;
  readonly iss?: string;
  readonly aud?: string | readonly string[];
  readonly jti?: string;
  readonly acting_for?: string;
  readonly origin?: string;
  readonly allowed_origins?: readonly string[];
  readonly feed_scope?: "*" | readonly string[];
}

const wireRoomTicketPermissionSet: ReadonlySet<string> = new Set(
  ARCANINE_ROOM_TICKET_PERMISSIONS,
);

/** Returns `true` iff `value` is a canonical SPEC-013 Room Ticket permission string. */
export function isArcaRoomTicketPermission(
  value: string,
): value is ArcaRoomTicketPermission {
  return wireRoomTicketPermissionSet.has(value);
}

/**
 * Validates a non-empty Room Ticket `perms` list against the closed SPEC-013 permission set
 * (`["read", "write", "comment", "seal", "presence", "structural"]`). Rejects empty lists
 * or unknown permission strings with `InvalidRoomTicket`.
 */
export function validateArcaRoomTicketPermissions(
  perms: readonly string[],
): readonly ArcaRoomTicketPermission[] {
  if (!Array.isArray(perms) || perms.length === 0) {
    throw createArcaError(
      "InvalidRoomTicket",
      "Room ticket perms must be a non-empty array of valid SPEC-013 permissions",
    );
  }
  const seen = new Set<ArcaRoomTicketPermission>();
  const validated: ArcaRoomTicketPermission[] = [];
  for (const perm of perms) {
    if (typeof perm !== "string" || !isArcaRoomTicketPermission(perm)) {
      throw createArcaError(
        "InvalidRoomTicket",
        `Unknown room ticket permission: ${String(perm)}`,
      );
    }
    if (!seen.has(perm)) {
      seen.add(perm);
      validated.push(perm);
    }
  }
  return Object.freeze(validated);
}

const MAX_ROOM_TICKET_JWT_BYTES = 8192;
const COMPACT_JWT_PATTERN =
  /^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/;

const BASE64URL_DECODE_TABLE = (() => {
  const table = new Int8Array(128);
  table.fill(-1);
  for (let i = 0; i < 26; i += 1) {
    table[65 + i] = i; // A-Z
    table[97 + i] = 26 + i; // a-z
  }
  for (let i = 0; i < 10; i += 1) {
    table[48 + i] = 52 + i; // 0-9
  }
  table[45] = 62; // '-'
  table[95] = 63; // '_'
  return table;
})();

const WIRE_UTF8_FATAL_DECODER = new TextDecoder("utf-8", { fatal: true });

function decodeBase64UrlToBytes(segment: string): Uint8Array | null {
  const len = segment.length;
  const rem = len & 3;
  if (len === 0 || rem === 1) {
    return null;
  }
  const outLen = ((len >> 2) * 3) + (rem === 2 ? 1 : rem === 3 ? 2 : 0);
  const out = new Uint8Array(outLen);
  let outPos = 0;
  let i = 0;
  while (i + 3 < len) {
    const c0 = segment.charCodeAt(i);
    const c1 = segment.charCodeAt(i + 1);
    const c2 = segment.charCodeAt(i + 2);
    const c3 = segment.charCodeAt(i + 3);
    if ((c0 | c1 | c2 | c3) >= 128) {
      return null;
    }
    const v0 = BASE64URL_DECODE_TABLE[c0]!;
    const v1 = BASE64URL_DECODE_TABLE[c1]!;
    const v2 = BASE64URL_DECODE_TABLE[c2]!;
    const v3 = BASE64URL_DECODE_TABLE[c3]!;
    if ((v0 | v1 | v2 | v3) < 0) {
      return null;
    }
    const triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
    out[outPos] = (triple >>> 16) & 0xff;
    out[outPos + 1] = (triple >>> 8) & 0xff;
    out[outPos + 2] = triple & 0xff;
    outPos += 3;
    i += 4;
  }
  if (rem === 2) {
    const c0 = segment.charCodeAt(i);
    const c1 = segment.charCodeAt(i + 1);
    if ((c0 | c1) >= 128) {
      return null;
    }
    const v0 = BASE64URL_DECODE_TABLE[c0]!;
    const v1 = BASE64URL_DECODE_TABLE[c1]!;
    if ((v0 | v1) < 0) {
      return null;
    }
    out[outPos] = ((v0 << 2) | (v1 >>> 4)) & 0xff;
  } else if (rem === 3) {
    const c0 = segment.charCodeAt(i);
    const c1 = segment.charCodeAt(i + 1);
    const c2 = segment.charCodeAt(i + 2);
    if ((c0 | c1 | c2) >= 128) {
      return null;
    }
    const v0 = BASE64URL_DECODE_TABLE[c0]!;
    const v1 = BASE64URL_DECODE_TABLE[c1]!;
    const v2 = BASE64URL_DECODE_TABLE[c2]!;
    if ((v0 | v1 | v2) < 0) {
      return null;
    }
    out[outPos] = ((v0 << 2) | (v1 >>> 4)) & 0xff;
    out[outPos + 1] = (((v1 & 0x0f) << 4) | (v2 >>> 2)) & 0xff;
  }
  return out;
}

/**
 * Pure, zero-Node, zero-WASM parser that extracts the unverified string `sub` claim from a
 * compact 3-segment base64url JWT Room Ticket (`header.payload.signature`).
 *
 * Used by `ArcaRelaySyncSession` to auto-populate `ArcaDocumentSession.setPrincipalId(...)`
 * locally so embedded changes pass the relay's cryptographically verified `principal_id` check
 * (`SPEC-013`, `ADR-0029` §5.2). Returns `null` if the string is not a compact JWT or lacks a
 * non-empty string `sub` claim; never verifies the signature (the relay verifies signatures).
 */
export function extractTicketSubject(ticket: string): string | null {
  if (
    typeof ticket !== "string" ||
    ticket.length === 0 ||
    ticket.length > MAX_ROOM_TICKET_JWT_BYTES ||
    !COMPACT_JWT_PATTERN.test(ticket)
  ) {
    return null;
  }
  const firstDot = ticket.indexOf(".");
  const secondDot = ticket.indexOf(".", firstDot + 1);
  if (firstDot <= 0 || secondDot <= firstDot + 1) {
    return null;
  }
  const payloadSegment = ticket.slice(firstDot + 1, secondDot);
  const payloadBytes = decodeBase64UrlToBytes(payloadSegment);
  if (payloadBytes === null) {
    return null;
  }
  try {
    const jsonText = WIRE_UTF8_FATAL_DECODER.decode(payloadBytes);
    const parsed: unknown = JSON.parse(jsonText);
    if (
      typeof parsed !== "object" ||
      parsed === null ||
      Array.isArray(parsed)
    ) {
      return null;
    }
    const sub = (parsed as Record<string, unknown>).sub;
    return typeof sub === "string" && sub.length > 0 ? sub : null;
  } catch {
    return null;
  }
}

/**
 * Unverified attribution fields extracted from a compact Room Ticket JWT (`sub`, `origin`,
 * `acting_for`) so `ArcaRelaySyncSession` can auto-stamp local changes before sending.
 * Never verifies signatures (the relay verifies cryptographically).
 */
export interface ArcaTicketAttribution {
  readonly sub: string | null;
  readonly origin: string | null;
  readonly actingFor: string | null;
}

export function extractTicketAttribution(ticket: string): ArcaTicketAttribution | null {
  if (
    typeof ticket !== "string" ||
    ticket.length === 0 ||
    ticket.length > MAX_ROOM_TICKET_JWT_BYTES ||
    !COMPACT_JWT_PATTERN.test(ticket)
  ) {
    return null;
  }
  const firstDot = ticket.indexOf(".");
  const secondDot = ticket.indexOf(".", firstDot + 1);
  if (firstDot <= 0 || secondDot <= firstDot + 1) {
    return null;
  }
  const payloadBytes = decodeBase64UrlToBytes(ticket.slice(firstDot + 1, secondDot));
  if (payloadBytes === null) {
    return null;
  }
  try {
    const parsed: unknown = JSON.parse(WIRE_UTF8_FATAL_DECODER.decode(payloadBytes));
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return null;
    }
    const obj = parsed as Record<string, unknown>;
    const sub = typeof obj.sub === "string" && obj.sub.length > 0 ? obj.sub : null;
    const origin =
      typeof obj.origin === "string" && obj.origin.length > 0 ? obj.origin : null;
    const actingFor =
      typeof obj.acting_for === "string" && obj.acting_for.length > 0
        ? obj.acting_for
        : null;
    return Object.freeze({ sub, origin, actingFor });
  } catch {
    return null;
  }
}

/** Static JWT room ticket or sync/async provider invoked on each connect/reconnect attempt. */
export type ArcaRoomTicketProvider =
  | string
  | (() => string | Promise<string>);

/** Schedules `retry` after `delayMs`; returns a function that cancels it. */
export type ArcaRetryScheduler = (
  retry: () => void,
  delayMs: number,
) => () => void;

/**
 * Builds the `Sec-WebSocket-Protocol` offer list for connecting to an ArcaNine relay
 * (`SPEC-013`). When `ticket` is supplied, validates that it is a compact 3-segment
 * base64url JWT without whitespace, padding, or control characters; never echoes the
 * raw ticket value in errors.
 */
export function buildArcaWebSocketProtocols(ticket?: string): string[] {
  if (ticket === undefined) {
    return [ARCANINE_WS_SUBPROTOCOL];
  }
  if (
    typeof ticket !== "string" ||
    ticket.length === 0 ||
    ticket.length > MAX_ROOM_TICKET_JWT_BYTES ||
    !COMPACT_JWT_PATTERN.test(ticket)
  ) {
    throw createArcaError(
      "InvalidRoomTicket",
      "Room ticket must be a compact 3-segment base64url JWT (1..8192 bytes, no whitespace or control characters)",
    );
  }
  return [
    ARCANINE_WS_SUBPROTOCOL,
    `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}${ticket}`,
  ];
}

export type ArcaCatchUpMode = "auto" | "snapshot";

export interface ArcaActorMaxEntry {
  readonly actorIdHex: string;
  readonly sequence: number;
}

const wireStateProfileIdentifier = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const wireOfficialRegistrySha256Hex = /^[0-9a-fA-F]{64}$/;

/**
 * The state-profile-id grammar of the wire (ADR-0022 decision 6): an identifier of the type-id
 * grammar, at most 128 ASCII bytes. The codec does not check the executed set; admission does
 * (rules H3, H5, and H6).
 */
export function isStateProfileIdentifier(value: string): boolean {
  return value.length <= 128 && wireStateProfileIdentifier.test(value);
}

/**
 * Nack codes whose batch is valid and may succeed unchanged later
 * (`specs/007-sync-protocol.md`, "Nack classes"). Every other code, including
 * an unknown one, is terminal.
 */
export const TRANSIENT_NACK_CODES: ReadonlySet<string> = new Set([
  "BlockingCapacityExhausted",
  "PendingDependencies",
  "ProviderUnavailable",
  "AllocationFailed",
]);

export function isTransientNackCode(code: string): boolean {
  return TRANSIENT_NACK_CODES.has(code);
}

export type ArcaCommandRequest =
  | {
      readonly kind: "execute";
      readonly commandBytes: Uint8Array;
      readonly undoable: boolean;
      readonly undoGroup: string | null;
    }
  | { readonly kind: "undo" }
  | { readonly kind: "redo" }
  | { readonly kind: "closeUndoGroup" }
  | {
      readonly kind: "executeReapplyPlan";
      readonly planBytes: Uint8Array;
      readonly undoable: boolean;
      readonly undoGroup: string | null;
    }
  | { readonly kind: "createUndoMark" }
  | { readonly kind: "undoToMark"; readonly markId: bigint };

export type ArcaPlanReapplyRequest =
  | {
      readonly kind: "changes";
      readonly changes: readonly Uint8Array[];
    }
  | {
      readonly kind: "commands";
      readonly commands: readonly Uint8Array[];
    };

export type ArcaReadRequest =
  | {
      readonly kind: "query";
      readonly queryBytes: Uint8Array;
    }
  | { readonly kind: "registryKeys" }
  | { readonly kind: "budgetReport" }
  | {
      readonly kind: "asOfCheckpoint";
      readonly checkpointIdHex: string;
      readonly queryBytes: Uint8Array;
    };

/** Change-feed payload mode carried in `FeedSubscribe` (`0 = "changes"`, `1 = "metadata-only"`, `ADR-0030` Item 5). */
export type ArcaFeedMode = "changes" | "metadata-only";

/** Change attribution metadata carried in feed entries (`0.1.0-alpha.5` Item 9). */
export interface ArcaChangeAttribution {
  readonly principalId: string | null;
  readonly origin: string | null;
  readonly actingFor: string | null;
}

/** Structured refusal detail parsed from a `PreconditionFailed` Nack (`0.1.0-alpha.5` Item 10). */
export interface ArcaPreconditionFailureDetail {
  readonly index: number;
  readonly kind: string;
  readonly componentIdHex?: string;
  readonly field?: string;
  readonly slot?: string;
  readonly expected?: string;
  readonly actual?: string;
  readonly detail?: string;
}

/** Parses `reason=precondition_failed; index=<i>; kind=<k>; ...` Nack diagnostics (`0.1.0-alpha.5` Item 10). */
export function parsePreconditionFailedDiagnostic(
  diagnostic: string,
): ArcaPreconditionFailureDetail | null {
  if (typeof diagnostic !== "string" || !diagnostic.includes("reason=precondition_failed;")) {
    return null;
  }
  const kv = new Map<string, string>();
  for (const part of diagnostic.split(";")) {
    const trimmed = part.trim();
    if (trimmed.length === 0) {
      continue;
    }
    const eq = trimmed.indexOf("=");
    if (eq <= 0) {
      continue;
    }
    kv.set(trimmed.slice(0, eq).trim(), trimmed.slice(eq + 1).trim());
  }
  const indexStr = kv.get("index");
  const kind = kv.get("kind");
  if (indexStr === undefined || kind === undefined) {
    return null;
  }
  const index = Number(indexStr);
  if (!Number.isSafeInteger(index) || index < 0) {
    return null;
  }
  const componentIdHex = kv.get("component_id");
  const field = kv.get("field");
  const slot = kv.get("slot");
  const expected = kv.get("expected");
  const actual = kv.get("actual");
  const detail = kv.get("detail");
  return Object.freeze({
    index,
    kind,
    ...(componentIdHex !== undefined ? { componentIdHex } : {}),
    ...(field !== undefined ? { field } : {}),
    ...(slot !== undefined ? { slot } : {}),
    ...(expected !== undefined ? { expected } : {}),
    ...(actual !== undefined ? { actual } : {}),
    ...(detail !== undefined ? { detail } : {}),
  });
}

/** Parses `reason=room_lease_held; retry_after_ms=<ms>;` Nack diagnostics (`0.1.0-alpha.5` Item 2). */
export function parseRoomLeaseHeldDiagnostic(
  diagnostic: string,
): { readonly retryAfterMs: number } | null {
  if (typeof diagnostic !== "string" || !diagnostic.includes("reason=room_lease_held;")) {
    return null;
  }
  const match = /retry_after_ms=(\d+)/.exec(diagnostic);
  if (!match) {
    return null;
  }
  const retryAfterMs = Number(match[1]);
  if (!Number.isSafeInteger(retryAfterMs) || retryAfterMs < 0) {
    return null;
  }
  return Object.freeze({ retryAfterMs });
}

/** Scope purge mode reported in multi-feed purge events (`0.1.0-alpha.5` Items 4 & 14). */
export type ArcaPurgeMode = "tombstone" | "hard-delete";

/** One committed change entry delivered in a `FeedBatch` frame (`ADR-0030` Item 5 + `0.1.0-alpha.5` Item 9). */
export interface ArcaFeedEntry {
  readonly ingestCursor: number;
  readonly changeIdHex: string;
  readonly actorIdHex: string;
  readonly actorSequence: number;
  readonly transactionIdHex: string;
  readonly canonicalBytes: Uint8Array | null;
  readonly attribution?: ArcaChangeAttribution;
}

/** One page or live commit push delivered by `FeedBatch` (`sync-protocol-frame@4` tag `28`). */
export interface ArcaFeedBatch {
  readonly entries: readonly ArcaFeedEntry[];
  readonly nextCursor: number;
  readonly caughtUp: boolean;
  readonly stateHashHex: string;
  readonly logIdHex?: string;
}

/** Cursor-expiration notification delivered by `FeedCursorExpired` (`sync-protocol-frame@4` tag `29`). */
export interface ArcaFeedCursorExpired {
  readonly prunedThroughCursor: number;
  readonly latestCursor: number;
  readonly stateHashHex: string;
  readonly logIdHex?: string;
}

/** Options for subscribing to a per-scope protocol change feed (`ADR-0030` Item 5 + `0.1.0-alpha.5` Item 6). */
export interface ArcaFeedSubscribeOptions {
  /** Cursor after which to replay changes (`0` replays from start; `null` or omitted starts at live tip). */
  readonly afterCursor?: number | bigint | null;
  /** `"changes"` (default, includes canonical `change-body@2` bytes) or `"metadata-only"`. */
  readonly mode?: ArcaFeedMode;
  /** Maximum entries per `FeedBatch` frame (`1..=1024`, default `256`). */
  readonly maxBatchChanges?: number;
  /** Optional expected 32-hex scope log ID (`FeedLogMismatch` if stale). */
  readonly expectedLogIdHex?: string | null;
  /** Invoked in strict delivery order for every historical and live `FeedBatch`. */
  readonly onBatch: (batch: ArcaFeedBatch) => void;
  /** Optional callback invoked when the requested cursor was pruned (`FeedCursorExpired`). */
  readonly onCursorExpired?: (expired: ArcaFeedCursorExpired) => void;
  /**
   * Optional callback invoked whenever an unsolicited `ScopeLineage` (frame `23`) arrives while
   * this feed subscription is active (including immediately after replay drains on an already-sealed
   * scope, `ADR-0030` §1.2.5).
   */
  readonly onLineage?: (lineage: ArcaScopeLineage) => void;
}

/** Initial settlement outcome of `subscribeFeed(...)`: either caught up to live or expired by pruning. */
export type ArcaFeedSubscribeResult =
  | {
      readonly status: "caughtUp";
      readonly batch: ArcaFeedBatch;
      readonly nextCursor: number;
      readonly stateHashHex: string;
      readonly logIdHex?: string;
    }
  | {
      readonly status: "cursorExpired";
      readonly expired: ArcaFeedCursorExpired;
      readonly prunedThroughCursor: number;
      readonly latestCursor: number;
      readonly stateHashHex: string;
      readonly logIdHex?: string;
    };

/** One ordered event in a multi-document feed batch (`0.1.0-alpha.5` Item 4, tag `46`). */
export type ArcaMultiFeedEvent =
  | {
      readonly kind: "change";
      readonly globalCursor: number;
      readonly documentIdHex: string;
      readonly scopeIdHex: string;
      readonly ingestCursor: number;
      readonly changeIdHex: string;
      readonly actorIdHex: string;
      readonly actorSequence: number;
      readonly transactionIdHex: string;
      readonly canonicalBytes: Uint8Array | null;
      readonly attribution?: ArcaChangeAttribution;
    }
  | {
      readonly kind: "scopeSealed";
      readonly globalCursor: number;
      readonly documentIdHex: string;
      readonly scopeIdHex: string;
      readonly sealedIngestCursor: number;
      readonly successorDocumentIdHex: string;
      readonly successorScopeIdHex: string;
      readonly sealedStateHashHex: string | null;
      readonly isCheckpointRestore: boolean;
    }
  | {
      readonly kind: "scopePurged";
      readonly globalCursor: number;
      readonly documentIdHex: string;
      readonly scopeIdHex: string;
      readonly mode: ArcaPurgeMode;
    };

/** One page or live push delivered by `MultiFeedBatch` (`sync-protocol-frame@4` tag `46`). */
export interface ArcaMultiFeedBatch {
  readonly events: readonly ArcaMultiFeedEvent[];
  readonly nextCursor: number;
  readonly caughtUp: boolean;
  readonly logIdHex: string;
}

/** Cursor-expiration notification delivered by `MultiFeedCursorExpired` (`sync-protocol-frame@4` tag `47`). */
export interface ArcaMultiFeedCursorExpired {
  readonly prunedThroughCursor: number;
  readonly latestCursor: number;
  readonly logIdHex: string;
}

/** Optional compare-and-swap preconditions on `sealDocument` / `sealFromCheckpoint` (`0.1.0-alpha.5` Item 13). */
export interface ArcaSealPreconditions {
  readonly expectedStateHashHex?: string | null;
  readonly expectedCursor?: number | bigint | null;
}

/** Optional preconditions and predecessor source scope hint for `sealFromCheckpoint` (`0.1.0-alpha.5` Items 12 & 13). */
export interface ArcaSealFromCheckpointOptions extends ArcaSealPreconditions {
  readonly sourceScopeIdHex?: string | null;
}

/** Metadata describing one named pinned checkpoint (`ADR-0030` Item 9). */
export interface ArcaCheckpointMetadata {
  readonly checkpointIdHex: string;
  readonly snapshotGeneration: number;
  readonly stateHashHex: string;
  readonly ingestCursor: number;
  readonly label: string;
  readonly createdBy: string | null;
  readonly createdAtUnixSecs: number;
}

/** Result of `deleteCheckpoint(checkpointIdHex)` (`CheckpointResponse [2]`, `ADR-0030` Item 9). */
export interface ArcaCheckpointDeleteResult {
  readonly checkpointIdHex: string;
  readonly deleted: boolean;
}

export type ArcaCheckpointRequest =
  | { readonly kind: "create"; readonly label: string }
  | { readonly kind: "list" }
  | { readonly kind: "delete"; readonly checkpointIdHex: string };

export type ArcaCheckpointResponse =
  | { readonly kind: "created"; readonly checkpoint: ArcaCheckpointMetadata }
  | {
      readonly kind: "listed";
      readonly checkpoints: readonly ArcaCheckpointMetadata[];
    }
  | {
      readonly kind: "deleted";
      readonly checkpointIdHex: string;
      readonly deleted: boolean;
    };

/** Raw state-hash + CBOR view bytes returned by `ReadResponse` / `ReadStreamStart`..`ReadStreamChunk`. */
export interface ArcaReadOutcome {
  readonly stateHashHex: string;
  readonly viewBytes: Uint8Array;
  readonly ingestCursor?: number;
  readonly logIdHex?: string;
  readonly globalFeedCursor?: number;
}

export type ArcaWireFramePayload =
  | {
      readonly kind: "clientHello";
      readonly maxFrameBytes: number;
      readonly presence: boolean;
      readonly changeBodyVersions: readonly number[];
      readonly canonicalStateEpochs: readonly number[];
      readonly snapshotBlobVersions: readonly number[];
      /** SHA-256 of the official definition file (rule H1), lowercase hex. */
      readonly officialRegistrySha256Hex: string;
      /** The state profiles the client executes, sorted and unique (rule H1). */
      readonly stateProfiles: readonly string[];
      /**
       * Optional client device identifier (`1..=128` UTF-8 bytes) carried in the backward-compatible
       * 8th options map (`{ 0: deviceId }`) to request a relay-managed exclusive embedded actor slot.
       */
      readonly deviceId?: string | null;
    }
  | {
      readonly kind: "serverHello";
      readonly maxFrameBytes: number;
      readonly presence: boolean;
      readonly changeBodyVersion: number;
      readonly canonicalStateEpoch: number;
      readonly snapshotBlobVersion: number;
      readonly stateHashHex: string;
      /** The room's official SHA-256 (rule H5), lowercase hex. */
      readonly officialRegistrySha256Hex: string;
      /** The state profiles the room uses, sorted and unique (rule H5). */
      readonly stateProfiles: readonly string[];
      /**
       * Optional 9th element returning the relay-assigned exclusive embedded actor slot (lowercase
       * 32-hex) when `ClientHello` supplied `options[0] = deviceId`.
       */
      readonly assignedActorIdHex?: string;
    }
  | {
      readonly kind: "versionSummary";
      readonly mode: ArcaCatchUpMode;
      readonly actorMax: readonly ArcaActorMaxEntry[];
      readonly headsHex: readonly string[];
    }
  | {
      readonly kind: "catchUpBatch";
      readonly changes: readonly Uint8Array[];
      readonly done: boolean;
      readonly stateHashHex: string;
    }
  | {
      readonly kind: "changeBatch";
      readonly changes: readonly Uint8Array[];
      readonly clientOperationId?: string;
    }
  | {
      readonly kind: "snapshotStart";
      readonly generation: number;
      readonly snapshotBlobHashHex: string;
      readonly totalBytes: number;
      readonly stateHashHex: string;
    }
  | {
      readonly kind: "snapshotChunk";
      readonly offset: number;
      readonly data: Uint8Array;
      readonly done: boolean;
    }
  | {
      readonly kind: "ack";
      readonly durableIdsHex: readonly string[];
      readonly existingIdsHex: readonly string[];
    }
  | {
      readonly kind: "nack";
      readonly code: string;
      readonly diagnostic: string;
      readonly artifact: ArcaArtifactKind | null;
      readonly offeredVersions: readonly number[];
      readonly supportedVersions: readonly number[];
      /** Profiles the room uses and the client lacks (rule H3). */
      readonly requiredStateProfiles: readonly string[];
      /** The room's official SHA-256 (rule H2). */
      readonly requiredOfficialRegistrySha256Hex: string | null;
    }
  | {
      readonly kind: "presenceUpdate";
      readonly sequence: number;
      readonly body: Uint8Array;
    }
  | { readonly kind: "ping" }
  | { readonly kind: "pong" }
  | { readonly kind: "close" }
  | {
      readonly kind: "clientOpen";
      readonly maxFrameBytes: number;
      readonly presence: boolean;
      readonly deviceId?: string | null;
      readonly actorMode?: ArcaThinActorMode;
    }
  | {
      readonly kind: "serverOpen";
      readonly maxFrameBytes: number;
      readonly presence: boolean;
      readonly stateHashHex: string;
      readonly registryKeysBytes: Uint8Array;
    }
  | {
      readonly kind: "commandRequest";
      readonly request: ArcaCommandRequest;
    }
  | {
      readonly kind: "commandResponse";
      readonly changeIdHex: string | null;
      readonly stateHashHex: string;
      readonly patchesBytes: Uint8Array;
      readonly createdBytes: Uint8Array;
      readonly canUndo: boolean;
      readonly canRedo: boolean;
    }
  | {
      readonly kind: "readRequest";
      readonly request: ArcaReadRequest;
    }
  | {
      readonly kind: "readResponse";
      readonly stateHashHex: string;
      readonly viewBytes: Uint8Array;
      readonly ingestCursor?: number | null;
      readonly logIdHex?: string | null;
      readonly globalFeedCursor?: number | null;
    }
  | {
      readonly kind: "patchPush";
      readonly changeIdsHex: readonly string[];
      readonly stateHashHex: string;
      readonly patchesBytes: Uint8Array;
    }
  | {
      readonly kind: "sealRequest";
      readonly successorDocumentIdHex: string;
      readonly successorScopeIdHex: string;
      readonly expectedStateHashHex?: string | null;
      readonly expectedCursor?: number | null;
    }
  | { readonly kind: "lineageRequest" }
  | ({ readonly kind: "scopeLineage" } & ArcaScopeLineage)
  | {
      readonly kind: "planReapplyRequest";
      readonly request: ArcaPlanReapplyRequest;
    }
  | {
      readonly kind: "planReapplyResponse";
      readonly planBytes: Uint8Array;
    }
  | {
      readonly kind: "conditionalChangeBatch";
      readonly changes: readonly Uint8Array[];
      readonly preconditions: readonly HostPrecondition[];
      readonly clientOperationId?: string;
    }
  | {
      readonly kind: "feedSubscribe";
      readonly afterCursor: number | bigint | null;
      readonly mode: ArcaFeedMode;
      readonly maxBatchChanges: number;
      readonly expectedLogIdHex?: string | null;
    }
  | ({ readonly kind: "feedBatch" } & ArcaFeedBatch)
  | ({ readonly kind: "feedCursorExpired" } & ArcaFeedCursorExpired)
  | { readonly kind: "feedUnsubscribe" }
  | {
      readonly kind: "readStreamStart";
      readonly stateHashHex: string;
      readonly totalBytes: number;
      readonly viewSha256Hex: string;
      readonly ingestCursor?: number | null;
      readonly logIdHex?: string | null;
      readonly globalFeedCursor?: number | null;
    }
  | {
      readonly kind: "readStreamChunk";
      readonly offset: number;
      readonly data: Uint8Array;
      readonly done: boolean;
    }
  | {
      readonly kind: "bulkCommandStart";
      readonly uploadId: number;
      readonly totalBytes: number;
      readonly sha256Hex: string;
      readonly undoable: boolean;
      readonly undoGroup: string | null;
    }
  | {
      readonly kind: "bulkCommandChunk";
      readonly uploadId: number;
      readonly offset: number;
      readonly data: Uint8Array;
      readonly done: boolean;
    }
  | {
      readonly kind: "bulkCommandCommit";
      readonly uploadId: number;
    }
  | {
      readonly kind: "changeGroupStart";
      readonly groupIdHex: string;
      readonly totalChanges: number;
      readonly totalBytes: number;
      /**
       * Optional 4th element carrying `1..=64` atomic host preconditions evaluated under the room
       * write lock at `ChangeGroupCommit` before persisting any change in the group.
       */
      readonly preconditions?: readonly HostPrecondition[];
      /** Optional 5th element carrying a client idempotency operation ID (`0.1.0-alpha.5` Item 8). */
      readonly clientOperationId?: string;
    }
  | {
      readonly kind: "changeGroupChunk";
      readonly groupIdHex: string;
      readonly index: number;
      readonly changes: readonly Uint8Array[];
      readonly done: boolean;
    }
  | {
      readonly kind: "changeGroupCommit";
      readonly groupIdHex: string;
    }
  | {
      readonly kind: "checkpointRequest";
      readonly request: ArcaCheckpointRequest;
    }
  | {
      readonly kind: "checkpointResponse";
      readonly response: ArcaCheckpointResponse;
    }
  | {
      readonly kind: "sealFromCheckpointRequest";
      readonly checkpointIdHex: string;
      readonly successorDocumentIdHex: string;
      readonly successorScopeIdHex: string;
      readonly expectedStateHashHex?: string | null;
      readonly expectedCursor?: number | null;
      readonly sourceScopeIdHex?: string | null;
    }
  | {
      readonly kind: "undoMarkResponse";
      readonly markId: bigint;
      readonly undoDepth: number;
      readonly redoDepth: number;
      readonly changeIdsHex: readonly string[];
      readonly stateHashHex: string;
      readonly patchesBytes: Uint8Array;
      readonly canUndo: boolean;
      readonly canRedo: boolean;
    }
  | { readonly kind: "successorIdMapRequest" }
  | {
      readonly kind: "successorIdMapResponse";
      readonly sealedStateHashHex: string;
      readonly successorDocumentIdHex: string;
      readonly successorScopeIdHex: string;
      readonly mapBytes: Uint8Array;
    }
  | {
      readonly kind: "multiFeedSubscribe";
      readonly afterCursor: number | bigint | null;
      readonly mode: ArcaFeedMode;
      readonly maxBatchEvents: number;
      readonly expectedLogIdHex: string | null;
      readonly documentFilter: readonly string[] | null;
    }
  | ({ readonly kind: "multiFeedBatch" } & ArcaMultiFeedBatch)
  | ({ readonly kind: "multiFeedCursorExpired" } & ArcaMultiFeedCursorExpired)
  | { readonly kind: "multiFeedUnsubscribe" };

/**
 * A relay Nack received over the wire (SPEC-007 Nack fields; ADR-0022
 * decision 7). Its `code` is the Nack code, and `nack` carries the structured
 * fields, including `requiredOfficialRegistrySha256Hex` for a
 * `ComponentRegistryMismatch` and `requiredStateProfiles` for an
 * `UnsupportedStateProfile`.
 */
export interface ArcaRelayNackError extends ArcaError {
  readonly nack: Extract<ArcaWireFramePayload, { kind: "nack" }>;
  /** Parsed structured failure detail when `code === "PreconditionFailed"` (`0.1.0-alpha.5` Item 10). */
  readonly preconditionFailure?: ArcaPreconditionFailureDetail | null;
  /** Parsed server lease retry hint in ms when `reason=room_lease_held;` (`0.1.0-alpha.5` Item 2). */
  readonly retryAfterMs?: number | null;
}

export function createRelayNackError(
  nack: Extract<ArcaWireFramePayload, { kind: "nack" }>,
  prefix = "Relay rejected request",
): ArcaRelayNackError {
  const preconditionFailure =
    nack.code === "PreconditionFailed"
      ? parsePreconditionFailedDiagnostic(nack.diagnostic)
      : null;
  const leaseHint = parseRoomLeaseHeldDiagnostic(nack.diagnostic);
  return Object.freeze({
    code: nack.code,
    message: `${prefix}: ${nack.code}: ${nack.diagnostic}`,
    nack,
    ...(preconditionFailure !== null ? { preconditionFailure } : {}),
    ...(leaseHint !== null ? { retryAfterMs: leaseHint.retryAfterMs } : {}),
  });
}

export interface ArcaWireFrame {
  readonly protocolVersion: number;
  readonly frameType: ArcaWireFrameType;
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string | null;
  readonly requestId: number | null;
  readonly payload: ArcaWireFramePayload;
  readonly checksum: Uint8Array | null;
}

export interface WebSocketMessageEventLike {
  readonly data: unknown;
}

export interface WebSocketLike {
  binaryType: string;
  readonly readyState: number;
  send(data: Uint8Array | ArrayBuffer): void;
  close(code?: number, reason?: string): void;
  addEventListener(
    type: "open" | "message" | "error" | "close",
    listener: (event: unknown) => void,
  ): void;
  removeEventListener(
    type: "open" | "message" | "error" | "close",
    listener: (event: unknown) => void,
  ): void;
}

export type WebSocketFactory = (
  url: string,
  protocols?: readonly string[],
) => WebSocketLike;

export type ArcaRelayConnectionStatus =
  | "disconnected"
  | "connecting"
  | "connected"
  | "failed"
  | "diverged";

export function defaultWebSocketFactory(
  url: string,
  protocols?: readonly string[],
): WebSocketLike {
  const WsClass = (
    globalThis as unknown as {
      WebSocket?: new (
        u: string,
        p?: string | string[],
      ) => WebSocketLike;
    }
  ).WebSocket;
  if (typeof WsClass !== "function") {
    throw createArcaError(
      "WebSocketUnavailable",
      "globalThis.WebSocket is not available; pass a custom webSocketFactory",
    );
  }
  return protocols && protocols.length > 0
    ? new WsClass(url, [...protocols])
    : new WsClass(url);
}

export async function extractBinaryFrameData(
  data: unknown,
): Promise<Uint8Array | null> {
  if (data instanceof Uint8Array) {
    return data;
  }
  if (data instanceof ArrayBuffer) {
    return new Uint8Array(data);
  }
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  if (
    typeof Blob !== "undefined" &&
    data instanceof Blob &&
    typeof data.arrayBuffer === "function"
  ) {
    const ab = await data.arrayBuffer();
    return new Uint8Array(ab);
  }
  return null;
}

function wireFrameTypeForPayload(
  payload: ArcaWireFramePayload,
): ArcaWireFrameType {
  switch (payload.kind) {
    case "clientHello":
      return ArcaWireFrameType.ClientHello;
    case "serverHello":
      return ArcaWireFrameType.ServerHello;
    case "versionSummary":
      return ArcaWireFrameType.VersionSummary;
    case "catchUpBatch":
      return ArcaWireFrameType.CatchUpBatch;
    case "changeBatch":
      return ArcaWireFrameType.ChangeBatch;
    case "snapshotStart":
      return ArcaWireFrameType.SnapshotStart;
    case "snapshotChunk":
      return ArcaWireFrameType.SnapshotChunk;
    case "ack":
      return ArcaWireFrameType.Ack;
    case "nack":
      return ArcaWireFrameType.Nack;
    case "presenceUpdate":
      return ArcaWireFrameType.PresenceUpdate;
    case "ping":
      return ArcaWireFrameType.Ping;
    case "pong":
      return ArcaWireFrameType.Pong;
    case "close":
      return ArcaWireFrameType.Close;
    case "clientOpen":
      return ArcaWireFrameType.ClientOpen;
    case "serverOpen":
      return ArcaWireFrameType.ServerOpen;
    case "commandRequest":
      return ArcaWireFrameType.CommandRequest;
    case "commandResponse":
      return ArcaWireFrameType.CommandResponse;
    case "readRequest":
      return ArcaWireFrameType.ReadRequest;
    case "readResponse":
      return ArcaWireFrameType.ReadResponse;
    case "patchPush":
      return ArcaWireFrameType.PatchPush;
    case "sealRequest":
      return ArcaWireFrameType.SealRequest;
    case "lineageRequest":
      return ArcaWireFrameType.LineageRequest;
    case "scopeLineage":
      return ArcaWireFrameType.ScopeLineage;
    case "planReapplyRequest":
      return ArcaWireFrameType.PlanReapplyRequest;
    case "planReapplyResponse":
      return ArcaWireFrameType.PlanReapplyResponse;
    case "conditionalChangeBatch":
      return ArcaWireFrameType.ConditionalChangeBatch;
    case "feedSubscribe":
      return ArcaWireFrameType.FeedSubscribe;
    case "feedBatch":
      return ArcaWireFrameType.FeedBatch;
    case "feedCursorExpired":
      return ArcaWireFrameType.FeedCursorExpired;
    case "feedUnsubscribe":
      return ArcaWireFrameType.FeedUnsubscribe;
    case "readStreamStart":
      return ArcaWireFrameType.ReadStreamStart;
    case "readStreamChunk":
      return ArcaWireFrameType.ReadStreamChunk;
    case "bulkCommandStart":
      return ArcaWireFrameType.BulkCommandStart;
    case "bulkCommandChunk":
      return ArcaWireFrameType.BulkCommandChunk;
    case "bulkCommandCommit":
      return ArcaWireFrameType.BulkCommandCommit;
    case "changeGroupStart":
      return ArcaWireFrameType.ChangeGroupStart;
    case "changeGroupChunk":
      return ArcaWireFrameType.ChangeGroupChunk;
    case "changeGroupCommit":
      return ArcaWireFrameType.ChangeGroupCommit;
    case "checkpointRequest":
      return ArcaWireFrameType.CheckpointRequest;
    case "checkpointResponse":
      return ArcaWireFrameType.CheckpointResponse;
    case "sealFromCheckpointRequest":
      return ArcaWireFrameType.SealFromCheckpointRequest;
    case "undoMarkResponse":
      return ArcaWireFrameType.UndoMarkResponse;
    case "successorIdMapRequest":
      return ArcaWireFrameType.SuccessorIdMapRequest;
    case "successorIdMapResponse":
      return ArcaWireFrameType.SuccessorIdMapResponse;
    case "multiFeedSubscribe":
      return ArcaWireFrameType.MultiFeedSubscribe;
    case "multiFeedBatch":
      return ArcaWireFrameType.MultiFeedBatch;
    case "multiFeedCursorExpired":
      return ArcaWireFrameType.MultiFeedCursorExpired;
    case "multiFeedUnsubscribe":
      return ArcaWireFrameType.MultiFeedUnsubscribe;
  }
}

function wireUnsupportedProtocolVersion(requested: number): never {
  throw createArcaError(
    "UnsupportedArtifactVersion",
    `unsupported sync-protocol-frame version ${requested}; supported versions: [${WIRE_PROTOCOL_VERSION}]`,
  );
}

function wireValidateCanonicalVersions(
  versions: readonly number[],
  allowEmpty: boolean,
  label: string,
): void {
  if (!allowEmpty && versions.length === 0) {
    throw createArcaError("InvalidCbor", `${label} must not be empty`);
  }
  for (let i = 0; i < versions.length; i += 1) {
    const v = versions[i]!;
    if (!Number.isInteger(v) || v < 0 || v > 0xffff) {
      throw createArcaError(
        "InvalidCbor",
        `${label} contains invalid uint16 version ${String(v)}`,
      );
    }
    if (i > 0 && versions[i - 1]! >= v) {
      throw createArcaError(
        "InvalidCbor",
        `${label} must be strictly sorted without duplicates`,
      );
    }
  }
}

function wireNormalizeOfficialRegistrySha256Hex(
  value: string,
  label: string,
): string {
  if (!wireOfficialRegistrySha256Hex.test(value)) {
    throw createArcaError(
      "InvalidCbor",
      `${label} must be 64 hex characters (a SHA-256 digest)`,
    );
  }
  return value.toLowerCase();
}

function wireNormalizeStateProfiles(
  profiles: readonly string[],
  allowEmpty: boolean,
  label: string,
): readonly string[] {
  if (!allowEmpty && profiles.length === 0) {
    throw createArcaError("InvalidCbor", `${label} must not be empty`);
  }
  for (let i = 0; i < profiles.length; i += 1) {
    const profile = profiles[i]!;
    if (!isStateProfileIdentifier(profile)) {
      throw createArcaError(
        "InvalidCbor",
        `${label} contains a state profile identifier outside its grammar: ${profile}`,
      );
    }
    if (i > 0 && profiles[i - 1]! >= profile) {
      throw createArcaError(
        "InvalidCbor",
        `${label} must be strictly sorted without duplicates`,
      );
    }
  }
  return Object.freeze([...profiles]);
}

function wireEncodeStateProfiles(
  profiles: readonly string[],
  allowEmpty: boolean,
  label: string,
): CborValue {
  return Cbor.array(
    wireNormalizeStateProfiles(profiles, allowEmpty, label).map((profile) =>
      Cbor.text(profile),
    ),
  );
}

function wireDecodeStateProfiles(
  value: CborValue,
  allowEmpty: boolean,
  label: string,
): readonly string[] {
  if (value.kind !== "array") {
    throw createArcaError("InvalidCbor", `Expected array for ${label}`);
  }
  const profiles = value.value.map((item) => {
    if (item.kind !== "text") {
      throw createArcaError("InvalidCbor", `Expected text in ${label}`);
    }
    return item.value;
  });
  return wireNormalizeStateProfiles(profiles, allowEmpty, label);
}

function wireEncodeOfficialRegistrySha256(
  value: string,
  label: string,
): CborValue {
  return Cbor.bytes(
    hexToFixedBytes(
      wireNormalizeOfficialRegistrySha256Hex(value, label),
      32,
      label,
    ),
  );
}

function wireEncodeOptionalOfficialRegistrySha256(
  value: string | null,
  label: string,
): CborValue {
  return value === null
    ? Cbor.null()
    : wireEncodeOfficialRegistrySha256(value, label);
}

function wireDecodeOfficialRegistrySha256(
  value: CborValue,
  label: string,
): string {
  if (value.kind !== "bytes" || value.value.byteLength !== 32) {
    throw createArcaError(
      "InvalidCbor",
      `${label} must be a 32-byte official-registry-sha256`,
    );
  }
  return bytesToLowerHex(value.value);
}

function wireDecodeOptionalOfficialRegistrySha256(
  value: CborValue,
  label: string,
): string | null {
  return value.kind === "null"
    ? null
    : wireDecodeOfficialRegistrySha256(value, label);
}

export function createClientHelloFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly officialRegistrySha256Hex: string;
  readonly stateProfiles: readonly string[];
  readonly requestId?: number | null;
  readonly maxFrameBytes?: number;
  readonly presence?: boolean;
  readonly deviceId?: string | null;
}): ArcaWireFrame {
  const normalizedDeviceId =
    params.deviceId !== undefined && params.deviceId !== null
      ? wireValidateClientDeviceId(params.deviceId, "ClientHello")
      : null;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ClientHello,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId === undefined ? 1 : params.requestId,
    payload: Object.freeze({
      kind: "clientHello",
      maxFrameBytes: params.maxFrameBytes ?? DEFAULT_MAX_FRAME_BYTES,
      presence: params.presence ?? true,
      changeBodyVersions: Object.freeze([CHANGE_BODY_VERSION]),
      canonicalStateEpochs: Object.freeze([CANONICAL_STATE_EPOCH]),
      snapshotBlobVersions: Object.freeze([SNAPSHOT_BLOB_VERSION]),
      officialRegistrySha256Hex: wireNormalizeOfficialRegistrySha256Hex(
        params.officialRegistrySha256Hex,
        "official-registry-sha256",
      ),
      stateProfiles: wireNormalizeStateProfiles(
        params.stateProfiles,
        false,
        "state-profiles",
      ),
      ...(normalizedDeviceId !== null ? { deviceId: normalizedDeviceId } : {}),
    }),
    checksum: null,
  });
}

const SNAPSHOT_BLOB_HASH_DOMAIN = new TextEncoder().encode(
  "collab-runtime/snapshot-blob/v4\0",
);

const CHANGE_ID_HASH_DOMAIN = new TextEncoder().encode(
  "collab-runtime/change/v2\0",
);

const SERVICE_WRITER_ACTOR_DOMAIN = new TextEncoder().encode(
  "arca9/service-writer-actor/v1\0",
);

function sha256DomainSeparatedHex(
  domainPrefix: Uint8Array,
  payloadBytes: Uint8Array,
): string {
  return bytesToLowerHex(sha256DomainSeparatedBytes(domainPrefix, payloadBytes));
}

/**
 * Pure TypeScript FIPS 180-4 SHA-256 over `"collab-runtime/snapshot-blob/v4\0" || snapshotBytes`.
 */
export function computeSnapshotBlobHashHex(snapshotBytes: Uint8Array): string {
  return sha256DomainSeparatedHex(SNAPSHOT_BLOB_HASH_DOMAIN, snapshotBytes);
}

/**
 * Pure TypeScript FIPS 180-4 SHA-256 over `"collab-runtime/change/v2\0" || changeBytes`.
 */
export function computeChangeIdHex(changeBytes: Uint8Array): string {
  return sha256DomainSeparatedHex(CHANGE_ID_HASH_DOMAIN, changeBytes);
}

/**
 * Pure TypeScript deterministic derivation of the room-wide `ServiceWriter` `ActorId`
 * (lowercase 32-hex / 16 bytes) for `(documentIdHex, scopeIdHex)` (`ADR-0029` Q(a) / Addition C):
 * `SHA-256("arca9/service-writer-actor/v1" || 0x00 || doc_id_16b || scope_id_16b)[..16]`
 * (setting byte 15 to `1` if all 16 prefix bytes are zero). Zero Node or WASM dependencies.
 */
export function deriveServiceWriterActorId(
  documentIdHex: string,
  scopeIdHex: string,
): string {
  const docBytes = hexToFixedBytes(documentIdHex, 16, "documentIdHex");
  const scopeBytes = hexToFixedBytes(scopeIdHex, 16, "scopeIdHex");
  const payload = new Uint8Array(32);
  payload.set(docBytes, 0);
  payload.set(scopeBytes, 16);
  const digest = sha256DomainSeparatedBytes(
    SERVICE_WRITER_ACTOR_DOMAIN,
    payload,
  );
  const actorBytes = digest.slice(0, 16);
  let allZero = true;
  for (let i = 0; i < 16; i += 1) {
    if (actorBytes[i] !== 0) {
      allZero = false;
      break;
    }
  }
  if (allZero) {
    actorBytes[15] = 1;
  }
  return bytesToLowerHex(actorBytes);
}

export function createVersionSummaryFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly mode: ArcaCatchUpMode;
  readonly actorMax: readonly ArcaActorMaxEntry[];
  readonly headsHex: readonly string[];
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.VersionSummary,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "versionSummary",
      mode: params.mode,
      actorMax: Object.freeze(
        params.actorMax.map((entry) =>
          Object.freeze({
            actorIdHex: entry.actorIdHex.toLowerCase(),
            sequence: entry.sequence,
          }),
        ),
      ),
      headsHex: Object.freeze(params.headsHex.map((h) => h.toLowerCase())),
    }),
    checksum: null,
  });
}

export function createCatchUpBatchFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly changes: readonly Uint8Array[];
  readonly done: boolean;
  readonly stateHashHex: string;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CatchUpBatch,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "catchUpBatch",
      changes: Object.freeze(params.changes.map((c) => new Uint8Array(c))),
      done: params.done,
      stateHashHex: params.stateHashHex.toLowerCase(),
    }),
    checksum: null,
  });
}

export function createSnapshotStartFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly generation: number;
  readonly snapshotBlobHashHex: string;
  readonly totalBytes: number;
  readonly stateHashHex: string;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.SnapshotStart,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "snapshotStart",
      generation: params.generation,
      snapshotBlobHashHex: params.snapshotBlobHashHex.toLowerCase(),
      totalBytes: params.totalBytes,
      stateHashHex: params.stateHashHex.toLowerCase(),
    }),
    checksum: null,
  });
}

export function createSnapshotChunkFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly offset: number;
  readonly data: Uint8Array;
  readonly done: boolean;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.SnapshotChunk,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "snapshotChunk",
      offset: params.offset,
      data: new Uint8Array(params.data),
      done: params.done,
    }),
    checksum: null,
  });
}

export function createChangeBatchFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly changes: readonly Uint8Array[];
  readonly clientOperationId?: string | null;
}): ArcaWireFrame {
  const clientOperationId =
    params.clientOperationId !== undefined && params.clientOperationId !== null
      ? wireValidateClientOperationId(params.clientOperationId)
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ChangeBatch,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "changeBatch",
      changes: Object.freeze(params.changes.map((c) => new Uint8Array(c))),
      ...(clientOperationId !== undefined ? { clientOperationId } : {}),
    }),
    checksum: null,
  });
}

export function createPresenceUpdateFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly sequence: number;
  readonly body: Uint8Array;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.PresenceUpdate,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: null,
    payload: Object.freeze({
      kind: "presenceUpdate",
      sequence: params.sequence,
      body: new Uint8Array(params.body),
    }),
    checksum: null,
  });
}

export function createPingFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string | null;
  readonly requestId?: number | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.Ping,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex !== null ? params.scopeIdHex.toLowerCase() : null,
    requestId: params.requestId ?? null,
    payload: Object.freeze({ kind: "ping" }),
    checksum: null,
  });
}

export function createPongFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string | null;
  readonly requestId?: number | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.Pong,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex !== null ? params.scopeIdHex.toLowerCase() : null,
    requestId: params.requestId ?? null,
    payload: Object.freeze({ kind: "pong" }),
    checksum: null,
  });
}

export function createCloseFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.Close,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex !== null ? params.scopeIdHex.toLowerCase() : null,
    requestId: null,
    payload: Object.freeze({ kind: "close" }),
    checksum: null,
  });
}

const wire_textEncoder = new TextEncoder();

function wireValidateClientOperationId(opId: string): string {
  if (typeof opId !== "string") {
    throw createArcaError("InvalidCbor", "clientOperationId must be a string");
  }
  const bytes = wire_textEncoder.encode(opId);
  if (bytes.byteLength < 1 || bytes.byteLength > MAX_CLIENT_OPERATION_ID_BYTES) {
    throw createArcaError(
      "InvalidCbor",
      `clientOperationId must be 1..=${MAX_CLIENT_OPERATION_ID_BYTES} UTF-8 bytes`,
    );
  }
  return opId;
}

function wireValidateClientDeviceId(
  deviceId: string,
  frameLabel: "ClientHello" | "ClientOpen" = "ClientOpen",
): string {
  const bytes = wire_textEncoder.encode(deviceId);
  if (bytes.byteLength < 1 || bytes.byteLength > MAX_CLIENT_DEVICE_ID_BYTES) {
    throw createArcaError(
      "InvalidCbor",
      `${frameLabel} deviceId must be 1..=${MAX_CLIENT_DEVICE_ID_BYTES} UTF-8 bytes`,
    );
  }
  return deviceId;
}

export function createClientOpenFrame(params: {
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly maxFrameBytes?: number;
  readonly presence?: boolean;
  readonly deviceId?: string | null;
  readonly actorMode?: ArcaThinActorMode;
}): ArcaWireFrame {
  const normalizedDeviceId =
    params.deviceId !== undefined && params.deviceId !== null
      ? wireValidateClientDeviceId(params.deviceId)
      : null;
  const actorMode: ArcaThinActorMode = params.actorMode ?? "session";
  if (actorMode !== "session" && actorMode !== "service-writer") {
    throw createArcaError(
      "InvalidCbor",
      `ClientOpen actorMode must be "session" or "service-writer"`,
    );
  }
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ClientOpen,
    sessionIdHex: "0".repeat(32),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "clientOpen",
      maxFrameBytes: params.maxFrameBytes ?? DEFAULT_MAX_FRAME_BYTES,
      presence: params.presence ?? true,
      ...(normalizedDeviceId !== null ? { deviceId: normalizedDeviceId } : {}),
      ...(actorMode !== "session" ? { actorMode } : {}),
    }),
    checksum: null,
  });
}

export function createCommandExecuteFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly commandBytes: Uint8Array;
  readonly undoable: boolean;
  readonly undoGroup?: string | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CommandRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "commandRequest",
      request: Object.freeze({
        kind: "execute",
        commandBytes: new Uint8Array(params.commandBytes),
        undoable: params.undoable,
        undoGroup: params.undoGroup ?? null,
      }),
    }),
    checksum: null,
  });
}

export function createCommandUndoFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CommandRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "commandRequest",
      request: Object.freeze({ kind: "undo" }),
    }),
    checksum: null,
  });
}

export function createCommandRedoFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CommandRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "commandRequest",
      request: Object.freeze({ kind: "redo" }),
    }),
    checksum: null,
  });
}

export function createCommandCloseUndoGroupFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CommandRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "commandRequest",
      request: Object.freeze({ kind: "closeUndoGroup" }),
    }),
    checksum: null,
  });
}

export function createCommandExecuteReapplyPlanFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly planBytes: Uint8Array;
  readonly undoable: boolean;
  readonly undoGroup?: string | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CommandRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "commandRequest",
      request: Object.freeze({
        kind: "executeReapplyPlan",
        planBytes: new Uint8Array(params.planBytes),
        undoable: params.undoable,
        undoGroup: params.undoGroup ?? null,
      }),
    }),
    checksum: null,
  });
}

export function createCommandCreateUndoMarkFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CommandRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "commandRequest",
      request: Object.freeze({ kind: "createUndoMark" }),
    }),
    checksum: null,
  });
}

export function createCommandUndoToMarkFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly markId: number | bigint;
}): ArcaWireFrame {
  const markId = BigInt(params.markId);
  if (markId < 0n || markId > 0xffff_ffff_ffff_ffffn) {
    throw createArcaError("InvalidCbor", "CommandRequest UndoToMark markId must be u64");
  }
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CommandRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "commandRequest",
      request: Object.freeze({ kind: "undoToMark", markId }),
    }),
    checksum: null,
  });
}

export function createSealRequestFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly successorDocumentIdHex: string;
  readonly successorScopeIdHex: string;
  readonly expectedStateHashHex?: string | null;
  readonly expectedCursor?: number | bigint | null;
}): ArcaWireFrame {
  const expectedStateHashHex =
    params.expectedStateHashHex !== undefined && params.expectedStateHashHex !== null
      ? bytesToLowerHex(hexToFixedBytes(params.expectedStateHashHex, 32, "expected_state_hash"))
      : undefined;
  const expectedCursor =
    params.expectedCursor !== undefined && params.expectedCursor !== null
      ? Number(wireValidateFeedAfterCursor(params.expectedCursor))
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.SealRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "sealRequest",
      successorDocumentIdHex: params.successorDocumentIdHex.toLowerCase(),
      successorScopeIdHex: params.successorScopeIdHex.toLowerCase(),
      ...(expectedStateHashHex !== undefined ? { expectedStateHashHex } : {}),
      ...(expectedCursor !== undefined ? { expectedCursor } : {}),
    }),
    checksum: null,
  });
}

export function createLineageRequestFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.LineageRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({ kind: "lineageRequest" }),
    checksum: null,
  });
}

export function createScopeLineageFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId?: number | null;
  readonly predecessor: ArcaPredecessorLink | null;
  readonly seal: ArcaDocumentSeal | null;
  readonly successorIdMapBytes?: Uint8Array | null;
}): ArcaWireFrame {
  const mapBytes =
    params.successorIdMapBytes !== undefined && params.successorIdMapBytes !== null
      ? new Uint8Array(params.successorIdMapBytes)
      : null;
  const parsedMap = mapBytes !== null ? decodeSuccessorIdMap(mapBytes) : null;
  const predecessor =
    params.predecessor === null
      ? null
      : Object.freeze({
          predecessorDocumentIdHex:
            params.predecessor.predecessorDocumentIdHex.toLowerCase(),
          predecessorScopeIdHex:
            params.predecessor.predecessorScopeIdHex.toLowerCase(),
          predecessorStateHashHex:
            params.predecessor.predecessorStateHashHex.toLowerCase(),
          predecessorHeadsHex: Object.freeze(
            params.predecessor.predecessorHeadsHex.map((h) => h.toLowerCase()),
          ),
        });
  const seal =
    params.seal === null
      ? null
      : Object.freeze({
          successorDocumentIdHex:
            params.seal.successorDocumentIdHex.toLowerCase(),
          successorScopeIdHex: params.seal.successorScopeIdHex.toLowerCase(),
          sealedStateHashHex: params.seal.sealedStateHashHex.toLowerCase(),
          sealedHeadsHex: Object.freeze(
            params.seal.sealedHeadsHex.map((h) => h.toLowerCase()),
          ),
        });
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ScopeLineage,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId ?? null,
    payload:
      mapBytes !== null && parsedMap !== null
        ? Object.freeze({
            kind: "scopeLineage",
            predecessor,
            seal,
            successorIdMapBytes: mapBytes,
            successorIdMap: parsedMap,
          })
        : Object.freeze({
            kind: "scopeLineage",
            predecessor,
            seal,
          }),
    checksum: null,
  });
}

export function createPlanReapplyChangesFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly changes: readonly Uint8Array[];
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.PlanReapplyRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "planReapplyRequest",
      request: Object.freeze({
        kind: "changes",
        changes: Object.freeze(params.changes.map((c) => new Uint8Array(c))),
      }),
    }),
    checksum: null,
  });
}

export function createPlanReapplyCommandsFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly commands: readonly Uint8Array[];
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.PlanReapplyRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "planReapplyRequest",
      request: Object.freeze({
        kind: "commands",
        commands: Object.freeze(params.commands.map((c) => new Uint8Array(c))),
      }),
    }),
    checksum: null,
  });
}

export function createPlanReapplyResponseFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly planBytes: Uint8Array;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.PlanReapplyResponse,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "planReapplyResponse",
      planBytes: new Uint8Array(params.planBytes),
    }),
    checksum: null,
  });
}

export function createReadQueryFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly queryBytes: Uint8Array;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ReadRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "readRequest",
      request: Object.freeze({
        kind: "query",
        queryBytes: new Uint8Array(params.queryBytes),
      }),
    }),
    checksum: null,
  });
}

export function createReadRegistryKeysFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ReadRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "readRequest",
      request: Object.freeze({ kind: "registryKeys" }),
    }),
    checksum: null,
  });
}

export function createReadBudgetReportFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ReadRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "readRequest",
      request: Object.freeze({ kind: "budgetReport" }),
    }),
    checksum: null,
  });
}

export function createReadAsOfCheckpointFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly checkpointIdHex: string;
  readonly queryBytes: Uint8Array;
}): ArcaWireFrame {
  const normalizedCheckpointIdHex = bytesToLowerHex(
    hexToFixedBytes(params.checkpointIdHex, 16, "checkpoint_id"),
  );
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ReadRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "readRequest",
      request: Object.freeze({
        kind: "asOfCheckpoint",
        checkpointIdHex: normalizedCheckpointIdHex,
        queryBytes: new Uint8Array(params.queryBytes),
      }),
    }),
    checksum: null,
  });
}

function wireValidateFeedAfterCursor(
  afterCursor: number | bigint | null | undefined,
): number | bigint | null {
  if (afterCursor === undefined || afterCursor === null) {
    return null;
  }
  if (typeof afterCursor === "bigint") {
    if (afterCursor < 0n || afterCursor > 0xffff_ffff_ffff_ffffn) {
      throw createArcaError(
        "InvalidCbor",
        "FeedSubscribe afterCursor must be a u64 (0..=2^64-1)",
      );
    }
    return afterCursor;
  }
  if (!Number.isSafeInteger(afterCursor) || afterCursor < 0) {
    throw createArcaError(
      "InvalidCbor",
      `FeedSubscribe afterCursor must be a non-negative safe integer or bigint, got ${String(afterCursor)}`,
    );
  }
  return afterCursor;
}

function wireValidateFeedMode(mode: ArcaFeedMode): ArcaFeedMode {
  if (mode !== "changes" && mode !== "metadata-only") {
    throw createArcaError(
      "InvalidCbor",
      `FeedSubscribe mode must be "changes" or "metadata-only", got ${String(mode)}`,
    );
  }
  return mode;
}

function wireValidateFeedBatchSize(maxBatchChanges: number): number {
  if (
    !Number.isSafeInteger(maxBatchChanges) ||
    maxBatchChanges < 1 ||
    maxBatchChanges > MAX_FEED_BATCH_CHANGES
  ) {
    throw createArcaError(
      "InvalidCbor",
      `FeedSubscribe maxBatchChanges must be an integer in 1..=${MAX_FEED_BATCH_CHANGES}, got ${String(maxBatchChanges)}`,
    );
  }
  return maxBatchChanges;
}

function wireValidateCheckpointLabel(label: string): string {
  if (typeof label !== "string") {
    throw createArcaError("InvalidCbor", "Checkpoint label must be a string");
  }
  const bytes = wire_textEncoder.encode(label);
  if (bytes.byteLength > MAX_CHECKPOINT_LABEL_BYTES) {
    throw createArcaError(
      "InvalidCbor",
      `Checkpoint label must be <= ${MAX_CHECKPOINT_LABEL_BYTES} UTF-8 bytes (got ${bytes.byteLength})`,
    );
  }
  return label;
}

export function createFeedSubscribeFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly afterCursor?: number | bigint | null;
  readonly mode?: ArcaFeedMode;
  readonly maxBatchChanges?: number;
  readonly expectedLogIdHex?: string | null;
}): ArcaWireFrame {
  const afterCursor = wireValidateFeedAfterCursor(params.afterCursor);
  const mode = wireValidateFeedMode(params.mode ?? "changes");
  const maxBatchChanges = wireValidateFeedBatchSize(
    params.maxBatchChanges ?? 256,
  );
  const expectedLogIdHex =
    params.expectedLogIdHex !== undefined && params.expectedLogIdHex !== null
      ? bytesToLowerHex(hexToFixedBytes(params.expectedLogIdHex, 16, "expected_log_id"))
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.FeedSubscribe,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "feedSubscribe",
      afterCursor,
      mode,
      maxBatchChanges,
      ...(expectedLogIdHex !== undefined ? { expectedLogIdHex } : {}),
    }),
    checksum: null,
  });
}

export function createFeedBatchFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId?: number | null;
  readonly entries: readonly ArcaFeedEntry[];
  readonly nextCursor: number;
  readonly caughtUp: boolean;
  readonly stateHashHex: string;
  readonly logIdHex?: string | null;
}): ArcaWireFrame {
  const normalizedEntries = params.entries.map((entry) => {
    const attr = entry.attribution;
    const hasAttr =
      attr !== undefined &&
      (attr.principalId !== null || attr.origin !== null || attr.actingFor !== null);
    return Object.freeze({
      ingestCursor: entry.ingestCursor,
      changeIdHex: entry.changeIdHex.toLowerCase(),
      actorIdHex: entry.actorIdHex.toLowerCase(),
      actorSequence: entry.actorSequence,
      transactionIdHex: entry.transactionIdHex.toLowerCase(),
      canonicalBytes:
        entry.canonicalBytes !== null
          ? new Uint8Array(entry.canonicalBytes)
          : null,
      ...(hasAttr
        ? {
            attribution: Object.freeze({
              principalId: attr!.principalId,
              origin: attr!.origin,
              actingFor: attr!.actingFor,
            }),
          }
        : {}),
    });
  });
  const logIdHex =
    params.logIdHex !== undefined && params.logIdHex !== null
      ? bytesToLowerHex(hexToFixedBytes(params.logIdHex, 16, "log_id"))
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.FeedBatch,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId ?? null,
    payload: Object.freeze({
      kind: "feedBatch",
      entries: Object.freeze(normalizedEntries),
      nextCursor: params.nextCursor,
      caughtUp: params.caughtUp,
      stateHashHex: params.stateHashHex.toLowerCase(),
      ...(logIdHex !== undefined ? { logIdHex } : {}),
    }),
    checksum: null,
  });
}

export function createFeedCursorExpiredFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly prunedThroughCursor: number;
  readonly latestCursor: number;
  readonly stateHashHex: string;
  readonly logIdHex?: string | null;
}): ArcaWireFrame {
  const logIdHex =
    params.logIdHex !== undefined && params.logIdHex !== null
      ? bytesToLowerHex(hexToFixedBytes(params.logIdHex, 16, "log_id"))
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.FeedCursorExpired,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "feedCursorExpired",
      prunedThroughCursor: params.prunedThroughCursor,
      latestCursor: params.latestCursor,
      stateHashHex: params.stateHashHex.toLowerCase(),
      ...(logIdHex !== undefined ? { logIdHex } : {}),
    }),
    checksum: null,
  });
}

export function createFeedUnsubscribeFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.FeedUnsubscribe,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({ kind: "feedUnsubscribe" }),
    checksum: null,
  });
}

export function createCheckpointCreateFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly label: string;
}): ArcaWireFrame {
  const label = wireValidateCheckpointLabel(params.label);
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CheckpointRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "checkpointRequest",
      request: Object.freeze({ kind: "create", label }),
    }),
    checksum: null,
  });
}

export function createCheckpointListFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CheckpointRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "checkpointRequest",
      request: Object.freeze({ kind: "list" }),
    }),
    checksum: null,
  });
}

export function createCheckpointDeleteFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly checkpointIdHex: string;
}): ArcaWireFrame {
  const checkpointIdHex = bytesToLowerHex(
    hexToFixedBytes(params.checkpointIdHex, 16, "checkpoint_id"),
  );
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CheckpointRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "checkpointRequest",
      request: Object.freeze({ kind: "delete", checkpointIdHex }),
    }),
    checksum: null,
  });
}

export function createCheckpointResponseFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly response: ArcaCheckpointResponse;
}): ArcaWireFrame {
  const normalizeMeta = (meta: ArcaCheckpointMetadata): ArcaCheckpointMetadata =>
    Object.freeze({
      checkpointIdHex: bytesToLowerHex(
        hexToFixedBytes(meta.checkpointIdHex, 16, "checkpoint_id"),
      ),
      snapshotGeneration: meta.snapshotGeneration,
      stateHashHex: meta.stateHashHex.toLowerCase(),
      ingestCursor: meta.ingestCursor,
      label: wireValidateCheckpointLabel(meta.label),
      createdBy: meta.createdBy,
      createdAtUnixSecs: meta.createdAtUnixSecs,
    });
  let normalized: ArcaCheckpointResponse;
  switch (params.response.kind) {
    case "created":
      normalized = Object.freeze({
        kind: "created",
        checkpoint: normalizeMeta(params.response.checkpoint),
      });
      break;
    case "listed":
      normalized = Object.freeze({
        kind: "listed",
        checkpoints: Object.freeze(params.response.checkpoints.map(normalizeMeta)),
      });
      break;
    case "deleted":
      normalized = Object.freeze({
        kind: "deleted",
        checkpointIdHex: bytesToLowerHex(
          hexToFixedBytes(params.response.checkpointIdHex, 16, "checkpoint_id"),
        ),
        deleted: params.response.deleted,
      });
      break;
  }
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.CheckpointResponse,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "checkpointResponse",
      response: normalized,
    }),
    checksum: null,
  });
}

export function createSealFromCheckpointRequestFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly checkpointIdHex: string;
  readonly successorDocumentIdHex: string;
  readonly successorScopeIdHex: string;
  readonly expectedStateHashHex?: string | null;
  readonly expectedCursor?: number | bigint | null;
  readonly sourceScopeIdHex?: string | null;
}): ArcaWireFrame {
  const checkpointIdHex = bytesToLowerHex(
    hexToFixedBytes(params.checkpointIdHex, 16, "checkpoint_id"),
  );
  const successorDocumentIdHex = bytesToLowerHex(
    hexToFixedBytes(params.successorDocumentIdHex, 16, "successor_document_id"),
  );
  const successorScopeIdHex = bytesToLowerHex(
    hexToFixedBytes(params.successorScopeIdHex, 16, "successor_scope_id"),
  );
  const expectedStateHashHex =
    params.expectedStateHashHex !== undefined && params.expectedStateHashHex !== null
      ? bytesToLowerHex(hexToFixedBytes(params.expectedStateHashHex, 32, "expected_state_hash"))
      : undefined;
  const expectedCursor =
    params.expectedCursor !== undefined && params.expectedCursor !== null
      ? Number(wireValidateFeedAfterCursor(params.expectedCursor))
      : undefined;
  const sourceScopeIdHex =
    params.sourceScopeIdHex !== undefined && params.sourceScopeIdHex !== null
      ? bytesToLowerHex(hexToFixedBytes(params.sourceScopeIdHex, 16, "source_scope_id"))
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.SealFromCheckpointRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "sealFromCheckpointRequest",
      checkpointIdHex,
      successorDocumentIdHex,
      successorScopeIdHex,
      ...(expectedStateHashHex !== undefined ? { expectedStateHashHex } : {}),
      ...(expectedCursor !== undefined ? { expectedCursor } : {}),
      ...(sourceScopeIdHex !== undefined ? { sourceScopeIdHex } : {}),
    }),
    checksum: null,
  });
}

export function createConditionalChangeBatchFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly changes: readonly Uint8Array[];
  readonly preconditions: readonly HostPrecondition[];
  readonly clientOperationId?: string | null;
}): ArcaWireFrame {
  const clientOperationId =
    params.clientOperationId !== undefined && params.clientOperationId !== null
      ? wireValidateClientOperationId(params.clientOperationId)
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ConditionalChangeBatch,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "conditionalChangeBatch",
      changes: Object.freeze(params.changes.map((c) => new Uint8Array(c))),
      preconditions: Object.freeze([...params.preconditions]),
      ...(clientOperationId !== undefined ? { clientOperationId } : {}),
    }),
    checksum: null,
  });
}

export function createReadStreamStartFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly stateHashHex: string;
  readonly totalBytes: number;
  readonly viewSha256Hex: string;
  readonly ingestCursor?: number | null;
  readonly logIdHex?: string | null;
  readonly globalFeedCursor?: number | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ReadStreamStart,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "readStreamStart",
      stateHashHex: params.stateHashHex.toLowerCase(),
      totalBytes: params.totalBytes,
      viewSha256Hex: params.viewSha256Hex.toLowerCase(),
      ...(params.ingestCursor !== undefined ? { ingestCursor: params.ingestCursor } : {}),
      ...(params.logIdHex !== undefined
        ? { logIdHex: params.logIdHex !== null ? params.logIdHex.toLowerCase() : null }
        : {}),
      ...(params.globalFeedCursor !== undefined
        ? { globalFeedCursor: params.globalFeedCursor }
        : {}),
    }),
    checksum: null,
  });
}

export function createReadStreamChunkFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly offset: number;
  readonly data: Uint8Array;
  readonly done: boolean;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ReadStreamChunk,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "readStreamChunk",
      offset: params.offset,
      data: new Uint8Array(params.data),
      done: params.done,
    }),
    checksum: null,
  });
}

export function createBulkCommandStartFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly uploadId: number;
  readonly totalBytes: number;
  readonly sha256Hex: string;
  readonly undoable: boolean;
  readonly undoGroup?: string | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.BulkCommandStart,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "bulkCommandStart",
      uploadId: params.uploadId,
      totalBytes: params.totalBytes,
      sha256Hex: params.sha256Hex.toLowerCase(),
      undoable: params.undoable,
      undoGroup: params.undoGroup ?? null,
    }),
    checksum: null,
  });
}

export function createBulkCommandChunkFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly uploadId: number;
  readonly offset: number;
  readonly data: Uint8Array;
  readonly done: boolean;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.BulkCommandChunk,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "bulkCommandChunk",
      uploadId: params.uploadId,
      offset: params.offset,
      data: new Uint8Array(params.data),
      done: params.done,
    }),
    checksum: null,
  });
}

export function createBulkCommandCommitFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly uploadId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.BulkCommandCommit,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "bulkCommandCommit",
      uploadId: params.uploadId,
    }),
    checksum: null,
  });
}

export function createChangeGroupStartFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly groupIdHex: string;
  readonly totalChanges: number;
  readonly totalBytes: number;
  readonly preconditions?: readonly HostPrecondition[];
  readonly clientOperationId?: string | null;
}): ArcaWireFrame {
  const clientOperationId =
    params.clientOperationId !== undefined && params.clientOperationId !== null
      ? wireValidateClientOperationId(params.clientOperationId)
      : undefined;
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ChangeGroupStart,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "changeGroupStart",
      groupIdHex: params.groupIdHex.toLowerCase(),
      totalChanges: params.totalChanges,
      totalBytes: params.totalBytes,
      ...(params.preconditions !== undefined
        ? { preconditions: Object.freeze([...params.preconditions]) }
        : {}),
      ...(clientOperationId !== undefined ? { clientOperationId } : {}),
    }),
    checksum: null,
  });
}

export function createChangeGroupChunkFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly groupIdHex: string;
  readonly index: number;
  readonly changes: readonly Uint8Array[];
  readonly done: boolean;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ChangeGroupChunk,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "changeGroupChunk",
      groupIdHex: params.groupIdHex.toLowerCase(),
      index: params.index,
      changes: Object.freeze(params.changes.map((c) => new Uint8Array(c))),
      done: params.done,
    }),
    checksum: null,
  });
}

export function createChangeGroupCommitFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly groupIdHex: string;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ChangeGroupCommit,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "changeGroupCommit",
      groupIdHex: params.groupIdHex.toLowerCase(),
    }),
    checksum: null,
  });
}

export function createUndoMarkResponseFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly markId: number | bigint;
  readonly undoDepth: number;
  readonly redoDepth: number;
  readonly changeIdsHex: readonly string[];
  readonly stateHashHex: string;
  readonly patchesBytes: Uint8Array;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.UndoMarkResponse,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "undoMarkResponse",
      markId: BigInt(params.markId),
      undoDepth: params.undoDepth,
      redoDepth: params.redoDepth,
      changeIdsHex: Object.freeze(params.changeIdsHex.map((id) => id.toLowerCase())),
      stateHashHex: params.stateHashHex.toLowerCase(),
      patchesBytes: new Uint8Array(params.patchesBytes),
      canUndo: params.canUndo,
      canRedo: params.canRedo,
    }),
    checksum: null,
  });
}

export function createSuccessorIdMapRequestFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.SuccessorIdMapRequest,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({ kind: "successorIdMapRequest" }),
    checksum: null,
  });
}

export function createSuccessorIdMapResponseFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly sealedStateHashHex: string;
  readonly successorDocumentIdHex: string;
  readonly successorScopeIdHex: string;
  readonly mapBytes: Uint8Array;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.SuccessorIdMapResponse,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "successorIdMapResponse",
      sealedStateHashHex: params.sealedStateHashHex.toLowerCase(),
      successorDocumentIdHex: params.successorDocumentIdHex.toLowerCase(),
      successorScopeIdHex: params.successorScopeIdHex.toLowerCase(),
      mapBytes: new Uint8Array(params.mapBytes),
    }),
    checksum: null,
  });
}

export function createMultiFeedSubscribeFrame(params: {
  readonly sessionIdHex: string;
  readonly requestId: number;
  readonly afterCursor?: number | bigint | null;
  readonly mode?: ArcaFeedMode;
  readonly maxBatchEvents?: number;
  readonly expectedLogIdHex?: string | null;
  readonly documentFilter?: readonly string[] | null;
}): ArcaWireFrame {
  const afterCursor = wireValidateFeedAfterCursor(params.afterCursor);
  const mode = wireValidateFeedMode(params.mode ?? "changes");
  const maxBatchEvents = wireValidateFeedBatchSize(params.maxBatchEvents ?? 256);
  const expectedLogIdHex =
    params.expectedLogIdHex !== undefined && params.expectedLogIdHex !== null
      ? bytesToLowerHex(hexToFixedBytes(params.expectedLogIdHex, 16, "expected_log_id"))
      : null;
  let documentFilter: readonly string[] | null = null;
  if (params.documentFilter !== undefined && params.documentFilter !== null) {
    if (params.documentFilter.length > MAX_MULTI_FEED_DOCUMENT_FILTER) {
      throw createArcaError(
        "InvalidCbor",
        `MultiFeedSubscribe documentFilter exceeds ${MAX_MULTI_FEED_DOCUMENT_FILTER} entries`,
      );
    }
    documentFilter = Object.freeze(
      params.documentFilter.map((doc) =>
        bytesToLowerHex(hexToFixedBytes(doc, 16, "document_id")),
      ),
    );
  }
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.MultiFeedSubscribe,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: "0".repeat(32),
    scopeIdHex: null,
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "multiFeedSubscribe",
      afterCursor,
      mode,
      maxBatchEvents,
      expectedLogIdHex,
      documentFilter,
    }),
    checksum: null,
  });
}

export function createMultiFeedBatchFrame(params: {
  readonly sessionIdHex: string;
  readonly requestId?: number | null;
  readonly events: readonly ArcaMultiFeedEvent[];
  readonly nextCursor: number;
  readonly caughtUp: boolean;
  readonly logIdHex: string;
}): ArcaWireFrame {
  const logIdHex = bytesToLowerHex(hexToFixedBytes(params.logIdHex, 16, "log_id"));
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.MultiFeedBatch,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: "0".repeat(32),
    scopeIdHex: null,
    requestId: params.requestId ?? null,
    payload: Object.freeze({
      kind: "multiFeedBatch",
      events: Object.freeze([...params.events]),
      nextCursor: params.nextCursor,
      caughtUp: params.caughtUp,
      logIdHex,
    }),
    checksum: null,
  });
}

export function createMultiFeedCursorExpiredFrame(params: {
  readonly sessionIdHex: string;
  readonly requestId: number;
  readonly prunedThroughCursor: number;
  readonly latestCursor: number;
  readonly logIdHex: string;
}): ArcaWireFrame {
  const logIdHex = bytesToLowerHex(hexToFixedBytes(params.logIdHex, 16, "log_id"));
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.MultiFeedCursorExpired,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: "0".repeat(32),
    scopeIdHex: null,
    requestId: params.requestId,
    payload: Object.freeze({
      kind: "multiFeedCursorExpired",
      prunedThroughCursor: params.prunedThroughCursor,
      latestCursor: params.latestCursor,
      logIdHex,
    }),
    checksum: null,
  });
}

export function createMultiFeedUnsubscribeFrame(params: {
  readonly sessionIdHex: string;
  readonly requestId: number;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.MultiFeedUnsubscribe,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: "0".repeat(32),
    scopeIdHex: null,
    requestId: params.requestId,
    payload: Object.freeze({ kind: "multiFeedUnsubscribe" }),
    checksum: null,
  });
}

/**
 * Validates a ServerHello against the ClientHello it answers: identical
 * headers, the executable artifact tuple offered by the client, the same
 * official registry SHA-256 (rule H5), and a room profile set that is a subset
 * of the client's. A registry difference fails with `ComponentRegistryMismatch`,
 * and an unexecuted profile with `UnsupportedStateProfile`.
 */
export function validateServerHello(
  serverHello: ArcaWireFrame,
  clientHello: ArcaWireFrame,
): void {
  if (clientHello.payload.kind !== "clientHello") {
    throw createArcaError("InvalidCbor", "ClientHello required");
  }
  if (serverHello.payload.kind !== "serverHello") {
    throw createArcaError("InvalidCbor", "ServerHello required");
  }
  const offered = clientHello.payload;
  const selected = serverHello.payload;
  const ok =
    clientHello.protocolVersion === WIRE_PROTOCOL_VERSION &&
    clientHello.frameType === ArcaWireFrameType.ClientHello &&
    serverHello.protocolVersion === WIRE_PROTOCOL_VERSION &&
    serverHello.frameType === ArcaWireFrameType.ServerHello &&
    serverHello.sessionIdHex === clientHello.sessionIdHex &&
    serverHello.documentIdHex === clientHello.documentIdHex &&
    serverHello.scopeIdHex === clientHello.scopeIdHex &&
    serverHello.requestId === clientHello.requestId &&
    selected.changeBodyVersion === CHANGE_BODY_VERSION &&
    selected.canonicalStateEpoch === CANONICAL_STATE_EPOCH &&
    selected.snapshotBlobVersion === SNAPSHOT_BLOB_VERSION &&
    offered.changeBodyVersions.includes(CHANGE_BODY_VERSION) &&
    offered.canonicalStateEpochs.includes(CANONICAL_STATE_EPOCH) &&
    offered.snapshotBlobVersions.includes(SNAPSHOT_BLOB_VERSION);
  if (!ok) {
    throw createArcaError(
      "InvalidCbor",
      "server selected an unoffered or non-executable artifact tuple",
    );
  }
  if (selected.officialRegistrySha256Hex !== offered.officialRegistrySha256Hex) {
    throw createArcaError(
      "ComponentRegistryMismatch",
      `official registry mismatch: offered ${offered.officialRegistrySha256Hex}, required ${selected.officialRegistrySha256Hex}`,
    );
  }
  const missing = selected.stateProfiles.filter(
    (profile) => !offered.stateProfiles.includes(profile),
  );
  if (missing.length > 0) {
    throw createArcaError(
      "UnsupportedStateProfile",
      `room state profiles the client does not execute: ${missing.join(", ")}`,
    );
  }
}

export function encodeWireFrame(frame: ArcaWireFrame): Uint8Array {
  if (frame.protocolVersion !== WIRE_PROTOCOL_VERSION) {
    wireUnsupportedProtocolVersion(frame.protocolVersion);
  }
  const expectedType = wireFrameTypeForPayload(frame.payload);
  if (frame.frameType !== expectedType) {
    throw createArcaError(
      "InvalidCbor",
      `Frame type ${frame.frameType} does not match payload ${frame.payload.kind}`,
    );
  }
  const sessionBytes = hexToFixedBytes(frame.sessionIdHex, 16, "session_id");
  const documentBytes = hexToFixedBytes(frame.documentIdHex, 16, "document_id");
  const scopeValue: CborValue =
    frame.scopeIdHex !== null
      ? Cbor.bytes(hexToFixedBytes(frame.scopeIdHex, 16, "scope_id"))
      : Cbor.null();
  const requestValue: CborValue =
    frame.requestId !== null ? Cbor.uint(frame.requestId) : Cbor.null();
  const checksumValue: CborValue =
    frame.checksum !== null ? Cbor.bytes(frame.checksum) : Cbor.null();
  const payloadValue = wireEncodePayloadValue(frame.payload);

  return encodeCborValue(
    Cbor.map([
      [Cbor.text("protocol_version"), Cbor.uint(frame.protocolVersion)],
      [Cbor.text("frame_type"), Cbor.uint(frame.frameType)],
      [Cbor.text("session_id"), Cbor.bytes(sessionBytes)],
      [Cbor.text("document_id"), Cbor.bytes(documentBytes)],
      [Cbor.text("scope_id"), scopeValue],
      [Cbor.text("request_id"), requestValue],
      [Cbor.text("payload"), payloadValue],
      [Cbor.text("checksum"), checksumValue],
    ]),
  );
}

function wireValidateUint16Version(value: number, label: string): void {
  if (!Number.isInteger(value) || value < 0 || value > 0xffff) {
    throw createArcaError(
      "InvalidCbor",
      `${label} must be a uint16 version (0..65535), got ${String(value)}`,
    );
  }
}

function wireValidateNackFields(payload: {
  readonly code: string;
  readonly artifact: number | null;
  readonly offeredVersions: readonly number[];
  readonly supportedVersions: readonly number[];
  readonly requiredStateProfiles: readonly string[];
  readonly requiredOfficialRegistrySha256Hex: string | null;
}): void {
  if (
    payload.artifact !== null &&
    payload.artifact !== ArcaArtifactKind.ChangeBody &&
    payload.artifact !== ArcaArtifactKind.CanonicalState &&
    payload.artifact !== ArcaArtifactKind.SnapshotBlob &&
    payload.artifact !== ArcaArtifactKind.SyncProtocolFrame
  ) {
    throw createArcaError(
      "InvalidCbor",
      `Nack artifact must be 1, 2, 3, or 4 when non-null, got ${String(payload.artifact)}`,
    );
  }
  const unsupported = payload.code === "UnsupportedArtifactVersion";
  if (
    unsupported !== (payload.artifact !== null) ||
    unsupported === (payload.offeredVersions.length === 0) ||
    unsupported === (payload.supportedVersions.length === 0)
  ) {
    throw createArcaError(
      "InvalidCbor",
      `Nack artifact fields do not match its code ${payload.code}`,
    );
  }
  wireValidateCanonicalVersions(
    payload.offeredVersions,
    !unsupported,
    "offered-versions",
  );
  wireValidateCanonicalVersions(
    payload.supportedVersions,
    !unsupported,
    "supported-versions",
  );
  wireNormalizeStateProfiles(
    payload.requiredStateProfiles,
    true,
    "required-state-profiles",
  );
  const pairingValid =
    payload.code === "ComponentRegistryMismatch"
      ? payload.requiredOfficialRegistrySha256Hex !== null &&
        payload.requiredStateProfiles.length === 0
      : payload.code === "UnsupportedStateProfile"
        ? payload.requiredOfficialRegistrySha256Hex === null &&
          payload.requiredStateProfiles.length > 0
        : payload.requiredOfficialRegistrySha256Hex === null &&
          payload.requiredStateProfiles.length === 0;
  if (!pairingValid) {
    throw createArcaError(
      "InvalidCbor",
      `Nack registry and profile fields do not match its code ${payload.code}`,
    );
  }
}

function wireEncodePayloadValue(payload: ArcaWireFramePayload): CborValue {
  switch (payload.kind) {
    case "clientHello": {
      wireValidateCanonicalVersions(
        payload.changeBodyVersions,
        false,
        "change-body-versions",
      );
      wireValidateCanonicalVersions(
        payload.canonicalStateEpochs,
        false,
        "canonical-state-epochs",
      );
      wireValidateCanonicalVersions(
        payload.snapshotBlobVersions,
        false,
        "snapshot-blob-versions",
      );
      const items: CborValue[] = [
        Cbor.uint(payload.maxFrameBytes),
        Cbor.bool(payload.presence),
        Cbor.array(payload.changeBodyVersions.map((v) => Cbor.uint(v))),
        Cbor.array(payload.canonicalStateEpochs.map((v) => Cbor.uint(v))),
        Cbor.array(payload.snapshotBlobVersions.map((v) => Cbor.uint(v))),
        wireEncodeOfficialRegistrySha256(
          payload.officialRegistrySha256Hex,
          "official-registry-sha256",
        ),
        wireEncodeStateProfiles(payload.stateProfiles, false, "state-profiles"),
      ];
      if (payload.deviceId !== undefined && payload.deviceId !== null) {
        items.push(
          Cbor.map([
            [
              Cbor.uint(0),
              Cbor.text(
                wireValidateClientDeviceId(payload.deviceId, "ClientHello"),
              ),
            ],
          ]),
        );
      }
      return Cbor.array(items);
    }
    case "serverHello": {
      wireValidateUint16Version(payload.changeBodyVersion, "changeBodyVersion");
      wireValidateUint16Version(
        payload.canonicalStateEpoch,
        "canonicalStateEpoch",
      );
      wireValidateUint16Version(
        payload.snapshotBlobVersion,
        "snapshotBlobVersion",
      );
      const stateHashBytes = hexToFixedBytes(
        payload.stateHashHex,
        32,
        "state_hash",
      );
      const items: CborValue[] = [
        Cbor.uint(payload.maxFrameBytes),
        Cbor.bool(payload.presence),
        Cbor.uint(payload.changeBodyVersion),
        Cbor.uint(payload.canonicalStateEpoch),
        Cbor.uint(payload.snapshotBlobVersion),
        Cbor.bytes(stateHashBytes),
        wireEncodeOfficialRegistrySha256(
          payload.officialRegistrySha256Hex,
          "official-registry-sha256",
        ),
        wireEncodeStateProfiles(payload.stateProfiles, false, "state-profiles"),
      ];
      if (payload.assignedActorIdHex !== undefined) {
        const assignedBytes = hexToFixedBytes(
          payload.assignedActorIdHex,
          16,
          "assigned_actor_id",
        );
        if (assignedBytes.every((b) => b === 0)) {
          throw createArcaError(
            "InvalidCbor",
            "ServerHello assignedActorIdHex must be non-zero",
          );
        }
        items.push(Cbor.bytes(assignedBytes));
      }
      return Cbor.array(items);
    }
    case "versionSummary": {
      if (payload.mode !== "auto" && payload.mode !== "snapshot") {
        throw createArcaError(
          "InvalidCbor",
          `Invalid VersionSummary mode ${String(payload.mode)}`,
        );
      }
      const encodedActorMax: CborValue[] = [];
      let prevActorHex: string | null = null;
      for (const entry of payload.actorMax) {
        const actorBytes = hexToFixedBytes(entry.actorIdHex, 16, "actor_id");
        const actorHex = bytesToLowerHex(actorBytes);
        if (
          !Number.isSafeInteger(entry.sequence) ||
          entry.sequence < 1
        ) {
          throw createArcaError(
            "InvalidCbor",
            `VersionSummary actor_sequence must be >= 1, got ${String(entry.sequence)}`,
          );
        }
        if (prevActorHex !== null && actorHex <= prevActorHex) {
          throw createArcaError(
            "InvalidCbor",
            "VersionSummary actorMax must be strictly ascending and unique by actor_id",
          );
        }
        prevActorHex = actorHex;
        encodedActorMax.push(
          Cbor.array([Cbor.bytes(actorBytes), Cbor.uint(entry.sequence)]),
        );
      }
      const encodedHeads: CborValue[] = [];
      let prevHeadHex: string | null = null;
      for (const head of payload.headsHex) {
        const headBytes = hexToFixedBytes(head, 32, "head_change_id");
        const headHex = bytesToLowerHex(headBytes);
        if (prevHeadHex !== null && headHex <= prevHeadHex) {
          throw createArcaError(
            "InvalidCbor",
            "VersionSummary headsHex must be strictly ascending and unique by change_id",
          );
        }
        prevHeadHex = headHex;
        encodedHeads.push(Cbor.bytes(headBytes));
      }
      return Cbor.array([
        Cbor.uint(payload.mode === "auto" ? 0 : 1),
        Cbor.array(encodedActorMax),
        Cbor.array(encodedHeads),
      ]);
    }
    case "catchUpBatch":
      return Cbor.array([
        Cbor.array(payload.changes.map((c) => Cbor.bytes(c))),
        Cbor.bool(payload.done),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
      ]);
    case "changeBatch":
      if (payload.clientOperationId !== undefined) {
        return Cbor.map([
          [Cbor.uint(0), Cbor.array(payload.changes.map((c) => Cbor.bytes(c)))],
          [
            Cbor.uint(1),
            Cbor.text(wireValidateClientOperationId(payload.clientOperationId)),
          ],
        ]);
      }
      return Cbor.array(payload.changes.map((c) => Cbor.bytes(c)));
    case "snapshotStart": {
      if (!Number.isSafeInteger(payload.generation) || payload.generation < 0) {
        throw createArcaError(
          "InvalidCbor",
          "SnapshotStart generation must be a non-negative safe integer",
        );
      }
      if (!Number.isSafeInteger(payload.totalBytes) || payload.totalBytes < 1) {
        throw createArcaError(
          "InvalidCbor",
          "SnapshotStart totalBytes must be >= 1",
        );
      }
      return Cbor.array([
        Cbor.uint(payload.generation),
        Cbor.bytes(
          hexToFixedBytes(
            payload.snapshotBlobHashHex,
            32,
            "snapshot_blob_hash",
          ),
        ),
        Cbor.uint(payload.totalBytes),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
      ]);
    }
    case "snapshotChunk": {
      if (!Number.isSafeInteger(payload.offset) || payload.offset < 0) {
        throw createArcaError(
          "InvalidCbor",
          "SnapshotChunk offset must be a non-negative safe integer",
        );
      }
      if (
        payload.data.byteLength === 0 ||
        payload.data.byteLength > MAX_SNAPSHOT_CHUNK_DATA_BYTES
      ) {
        throw createArcaError(
          "InvalidCbor",
          `SnapshotChunk data length must be in 1..=${MAX_SNAPSHOT_CHUNK_DATA_BYTES}`,
        );
      }
      return Cbor.array([
        Cbor.uint(payload.offset),
        Cbor.bytes(payload.data),
        Cbor.bool(payload.done),
      ]);
    }
    case "ack":
      return Cbor.array([
        Cbor.array(
          payload.durableIdsHex.map((id) =>
            Cbor.bytes(hexToFixedBytes(id, 32, "durable_id")),
          ),
        ),
        Cbor.array(
          payload.existingIdsHex.map((id) =>
            Cbor.bytes(hexToFixedBytes(id, 32, "existing_id")),
          ),
        ),
      ]);
    case "nack":
      wireValidateNackFields(payload);
      return Cbor.array([
        Cbor.text(payload.code),
        Cbor.text(payload.diagnostic),
        payload.artifact !== null ? Cbor.uint(payload.artifact) : Cbor.null(),
        Cbor.array(payload.offeredVersions.map((v) => Cbor.uint(v))),
        Cbor.array(payload.supportedVersions.map((v) => Cbor.uint(v))),
        wireEncodeStateProfiles(
          payload.requiredStateProfiles,
          true,
          "required-state-profiles",
        ),
        wireEncodeOptionalOfficialRegistrySha256(
          payload.requiredOfficialRegistrySha256Hex,
          "required-official-registry",
        ),
      ]);
    case "presenceUpdate":
      return Cbor.array([
        Cbor.uint(payload.sequence),
        Cbor.bytes(payload.body),
      ]);
    case "ping":
    case "pong":
    case "close":
      return Cbor.null();
    case "clientOpen": {
      const hasDeviceId =
        payload.deviceId !== undefined && payload.deviceId !== null;
      const actorMode = payload.actorMode ?? "session";
      if (!hasDeviceId && actorMode === "session") {
        return Cbor.array([
          Cbor.uint(payload.maxFrameBytes),
          Cbor.bool(payload.presence),
        ]);
      }
      const optionEntries: Array<readonly [CborValue, CborValue]> = [];
      if (hasDeviceId) {
        optionEntries.push([
          Cbor.uint(0),
          Cbor.text(wireValidateClientDeviceId(payload.deviceId!)),
        ]);
      }
      if (actorMode === "service-writer") {
        optionEntries.push([Cbor.uint(1), Cbor.uint(1)]);
      } else if (actorMode !== "session") {
        throw createArcaError(
          "InvalidCbor",
          `ClientOpen actorMode must be "session" or "service-writer"`,
        );
      }
      return Cbor.array([
        Cbor.uint(payload.maxFrameBytes),
        Cbor.bool(payload.presence),
        Cbor.map(optionEntries),
      ]);
    }
    case "serverOpen":
      return Cbor.array([
        Cbor.uint(payload.maxFrameBytes),
        Cbor.bool(payload.presence),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
        Cbor.bytes(payload.registryKeysBytes),
      ]);
    case "commandRequest":
      switch (payload.request.kind) {
        case "execute":
          return Cbor.array([
            Cbor.uint(0),
            Cbor.bytes(payload.request.commandBytes),
            Cbor.bool(payload.request.undoable),
            payload.request.undoGroup !== null
              ? Cbor.text(payload.request.undoGroup)
              : Cbor.null(),
          ]);
        case "undo":
          return Cbor.array([Cbor.uint(1)]);
        case "redo":
          return Cbor.array([Cbor.uint(2)]);
        case "closeUndoGroup":
          return Cbor.array([Cbor.uint(3)]);
        case "executeReapplyPlan":
          return Cbor.array([
            Cbor.uint(4),
            Cbor.bytes(payload.request.planBytes),
            Cbor.bool(payload.request.undoable),
            payload.request.undoGroup !== null
              ? Cbor.text(payload.request.undoGroup)
              : Cbor.null(),
          ]);
        case "createUndoMark":
          return Cbor.array([Cbor.uint(5)]);
        case "undoToMark":
          return Cbor.array([Cbor.uint(6), Cbor.uint(payload.request.markId)]);
      }
    case "commandResponse":
      return Cbor.array([
        payload.changeIdHex !== null
          ? Cbor.bytes(hexToFixedBytes(payload.changeIdHex, 32, "change_id"))
          : Cbor.null(),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
        Cbor.bytes(payload.patchesBytes),
        Cbor.bytes(payload.createdBytes),
        Cbor.bool(payload.canUndo),
        Cbor.bool(payload.canRedo),
      ]);
    case "readRequest":
      switch (payload.request.kind) {
        case "query":
          return Cbor.array([
            Cbor.uint(0),
            Cbor.bytes(payload.request.queryBytes),
          ]);
        case "registryKeys":
          return Cbor.array([Cbor.uint(1)]);
        case "budgetReport":
          return Cbor.array([Cbor.uint(2)]);
        case "asOfCheckpoint":
          return Cbor.array([
            Cbor.uint(3),
            Cbor.bytes(
              hexToFixedBytes(
                payload.request.checkpointIdHex,
                16,
                "checkpoint_id",
              ),
            ),
            Cbor.bytes(payload.request.queryBytes),
          ]);
      }
    case "readResponse": {
      const hasCursorMeta =
        (payload.ingestCursor !== undefined && payload.ingestCursor !== null) ||
        (payload.logIdHex !== undefined && payload.logIdHex !== null) ||
        (payload.globalFeedCursor !== undefined && payload.globalFeedCursor !== null);
      if (!hasCursorMeta) {
        return Cbor.array([
          Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
          Cbor.bytes(payload.viewBytes),
        ]);
      }
      return Cbor.array([
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
        Cbor.bytes(payload.viewBytes),
        payload.ingestCursor !== undefined && payload.ingestCursor !== null
          ? Cbor.uint(payload.ingestCursor)
          : Cbor.null(),
        payload.logIdHex !== undefined && payload.logIdHex !== null
          ? Cbor.bytes(hexToFixedBytes(payload.logIdHex, 16, "log_id"))
          : Cbor.null(),
        payload.globalFeedCursor !== undefined && payload.globalFeedCursor !== null
          ? Cbor.uint(payload.globalFeedCursor)
          : Cbor.null(),
      ]);
    }
    case "patchPush":
      if (payload.changeIdsHex.length === 0) {
        throw createArcaError(
          "InvalidCbor",
          "PatchPush changeIdsHex must not be empty",
        );
      }
      return Cbor.array([
        Cbor.array(
          payload.changeIdsHex.map((id) =>
            Cbor.bytes(hexToFixedBytes(id, 32, "change_id")),
          ),
        ),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
        Cbor.bytes(payload.patchesBytes),
      ]);
    case "sealRequest": {
      const items: CborValue[] = [
        Cbor.bytes(
          hexToFixedBytes(
            payload.successorDocumentIdHex,
            16,
            "successor_document_id",
          ),
        ),
        Cbor.bytes(
          hexToFixedBytes(
            payload.successorScopeIdHex,
            16,
            "successor_scope_id",
          ),
        ),
      ];
      const optEntries: Array<readonly [CborValue, CborValue]> = [];
      if (
        payload.expectedStateHashHex !== undefined &&
        payload.expectedStateHashHex !== null
      ) {
        optEntries.push([
          Cbor.uint(0),
          Cbor.bytes(
            hexToFixedBytes(
              payload.expectedStateHashHex,
              32,
              "expected_state_hash",
            ),
          ),
        ]);
      }
      if (
        payload.expectedCursor !== undefined &&
        payload.expectedCursor !== null
      ) {
        optEntries.push([Cbor.uint(1), Cbor.uint(payload.expectedCursor)]);
      }
      if (optEntries.length > 0) {
        items.push(Cbor.map(optEntries));
      }
      return Cbor.array(items);
    }
    case "lineageRequest":
      return Cbor.null();
    case "scopeLineage": {
      const base: CborValue[] = [
        payload.predecessor !== null
          ? encodePredecessorLinkValue(payload.predecessor)
          : Cbor.null(),
        payload.seal !== null
          ? encodeDocumentSealValue(payload.seal)
          : Cbor.null(),
      ];
      if (
        payload.successorIdMapBytes !== undefined &&
        payload.successorIdMapBytes !== null
      ) {
        base.push(Cbor.bytes(payload.successorIdMapBytes));
      }
      return Cbor.array(base);
    }
    case "planReapplyRequest":
      switch (payload.request.kind) {
        case "changes":
          return Cbor.array([
            Cbor.uint(0),
            Cbor.array(payload.request.changes.map((c) => Cbor.bytes(c))),
          ]);
        case "commands":
          return Cbor.array([
            Cbor.uint(1),
            Cbor.array(payload.request.commands.map((c) => Cbor.bytes(c))),
          ]);
      }
    case "planReapplyResponse":
      return Cbor.array([Cbor.bytes(payload.planBytes)]);
    case "conditionalChangeBatch": {
      if (payload.changes.length === 0) {
        throw createArcaError(
          "InvalidCbor",
          "ConditionalChangeBatch changes must not be empty",
        );
      }
      if (
        payload.preconditions.length === 0 ||
        payload.preconditions.length > MAX_HOST_PRECONDITIONS
      ) {
        throw createArcaError(
          "InvalidCbor",
          `ConditionalChangeBatch preconditions must have 1..=${MAX_HOST_PRECONDITIONS} items`,
        );
      }
      const items: CborValue[] = [
        Cbor.array(payload.changes.map((c) => Cbor.bytes(c))),
        Cbor.array(
          payload.preconditions.map((p) => encodeHostPreconditionValue(p)),
        ),
      ];
      if (payload.clientOperationId !== undefined) {
        items.push(
          Cbor.text(wireValidateClientOperationId(payload.clientOperationId)),
        );
      }
      return Cbor.array(items);
    }
    case "feedSubscribe": {
      const afterCursor = wireValidateFeedAfterCursor(payload.afterCursor);
      const mode = wireValidateFeedMode(payload.mode);
      const maxBatchChanges = wireValidateFeedBatchSize(
        payload.maxBatchChanges,
      );
      const items: CborValue[] = [
        afterCursor !== null ? Cbor.uint(afterCursor) : Cbor.null(),
        Cbor.uint(mode === "changes" ? 0 : 1),
        Cbor.uint(maxBatchChanges),
      ];
      if (
        payload.expectedLogIdHex !== undefined &&
        payload.expectedLogIdHex !== null
      ) {
        items.push(
          Cbor.bytes(
            hexToFixedBytes(payload.expectedLogIdHex, 16, "expected_log_id"),
          ),
        );
      }
      return Cbor.array(items);
    }
    case "feedBatch": {
      if (!Number.isSafeInteger(payload.nextCursor) || payload.nextCursor < 0) {
        throw createArcaError(
          "InvalidCbor",
          "FeedBatch nextCursor must be a non-negative safe integer",
        );
      }
      const encodedEntries = payload.entries.map((entry) => {
        if (
          !Number.isSafeInteger(entry.ingestCursor) ||
          entry.ingestCursor < 0
        ) {
          throw createArcaError(
            "InvalidCbor",
            "FeedEntry ingestCursor must be a non-negative safe integer",
          );
        }
        if (
          !Number.isSafeInteger(entry.actorSequence) ||
          entry.actorSequence < 1
        ) {
          throw createArcaError(
            "InvalidCbor",
            "FeedEntry actorSequence must be >= 1",
          );
        }
        const entryItems: CborValue[] = [
          Cbor.uint(entry.ingestCursor),
          Cbor.bytes(hexToFixedBytes(entry.changeIdHex, 32, "change_id")),
          Cbor.bytes(hexToFixedBytes(entry.actorIdHex, 16, "actor_id")),
          Cbor.uint(entry.actorSequence),
          Cbor.bytes(
            hexToFixedBytes(entry.transactionIdHex, 16, "transaction_id"),
          ),
          entry.canonicalBytes !== null
            ? Cbor.bytes(entry.canonicalBytes)
            : Cbor.null(),
        ];
        if (
          entry.attribution !== undefined &&
          (entry.attribution.principalId !== null ||
            entry.attribution.origin !== null ||
            entry.attribution.actingFor !== null)
        ) {
          entryItems.push(wireEncodeAttribution(entry.attribution));
        }
        return Cbor.array(entryItems);
      });
      const batchItems: CborValue[] = [
        Cbor.array(encodedEntries),
        Cbor.uint(payload.nextCursor),
        Cbor.bool(payload.caughtUp),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
      ];
      if (payload.logIdHex !== undefined) {
        batchItems.push(
          Cbor.bytes(hexToFixedBytes(payload.logIdHex, 16, "log_id")),
        );
      }
      return Cbor.array(batchItems);
    }
    case "feedCursorExpired": {
      if (
        !Number.isSafeInteger(payload.prunedThroughCursor) ||
        payload.prunedThroughCursor < 0
      ) {
        throw createArcaError(
          "InvalidCbor",
          "FeedCursorExpired prunedThroughCursor must be a non-negative safe integer",
        );
      }
      if (
        !Number.isSafeInteger(payload.latestCursor) ||
        payload.latestCursor < 0
      ) {
        throw createArcaError(
          "InvalidCbor",
          "FeedCursorExpired latestCursor must be a non-negative safe integer",
        );
      }
      const expItems: CborValue[] = [
        Cbor.uint(payload.prunedThroughCursor),
        Cbor.uint(payload.latestCursor),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
      ];
      if (payload.logIdHex !== undefined) {
        expItems.push(
          Cbor.bytes(hexToFixedBytes(payload.logIdHex, 16, "log_id")),
        );
      }
      return Cbor.array(expItems);
    }
    case "feedUnsubscribe":
      return Cbor.null();
    case "readStreamStart": {
      if (
        !Number.isSafeInteger(payload.totalBytes) ||
        payload.totalBytes < 1 ||
        payload.totalBytes > MAX_READ_STREAM_BYTES
      ) {
        throw createArcaError(
          "InvalidCbor",
          `ReadStreamStart totalBytes must be in 1..=${MAX_READ_STREAM_BYTES}`,
        );
      }
      const hasCursorMeta =
        (payload.ingestCursor !== undefined && payload.ingestCursor !== null) ||
        (payload.logIdHex !== undefined && payload.logIdHex !== null) ||
        (payload.globalFeedCursor !== undefined && payload.globalFeedCursor !== null);
      if (!hasCursorMeta) {
        return Cbor.array([
          Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
          Cbor.uint(payload.totalBytes),
          Cbor.bytes(hexToFixedBytes(payload.viewSha256Hex, 32, "view_sha256")),
        ]);
      }
      return Cbor.array([
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
        Cbor.uint(payload.totalBytes),
        Cbor.bytes(hexToFixedBytes(payload.viewSha256Hex, 32, "view_sha256")),
        payload.ingestCursor !== undefined && payload.ingestCursor !== null
          ? Cbor.uint(payload.ingestCursor)
          : Cbor.null(),
        payload.logIdHex !== undefined && payload.logIdHex !== null
          ? Cbor.bytes(hexToFixedBytes(payload.logIdHex, 16, "log_id"))
          : Cbor.null(),
        payload.globalFeedCursor !== undefined && payload.globalFeedCursor !== null
          ? Cbor.uint(payload.globalFeedCursor)
          : Cbor.null(),
      ]);
    }
    case "readStreamChunk":
      if (!Number.isSafeInteger(payload.offset) || payload.offset < 0) {
        throw createArcaError(
          "InvalidCbor",
          "ReadStreamChunk offset must be a non-negative safe integer",
        );
      }
      if (
        payload.data.byteLength === 0 ||
        payload.data.byteLength > MAX_SNAPSHOT_CHUNK_DATA_BYTES
      ) {
        throw createArcaError(
          "InvalidCbor",
          `ReadStreamChunk data length must be in 1..=${MAX_SNAPSHOT_CHUNK_DATA_BYTES}`,
        );
      }
      return Cbor.array([
        Cbor.uint(payload.offset),
        Cbor.bytes(payload.data),
        Cbor.bool(payload.done),
      ]);
    case "bulkCommandStart":
      if (!Number.isSafeInteger(payload.uploadId) || payload.uploadId < 0) {
        throw createArcaError("InvalidCbor", "BulkCommandStart uploadId must be uint");
      }
      if (!Number.isSafeInteger(payload.totalBytes) || payload.totalBytes < 1) {
        throw createArcaError("InvalidCbor", "BulkCommandStart totalBytes must be >= 1");
      }
      return Cbor.array([
        Cbor.uint(payload.uploadId),
        Cbor.uint(payload.totalBytes),
        Cbor.bytes(hexToFixedBytes(payload.sha256Hex, 32, "sha256")),
        Cbor.bool(payload.undoable),
        payload.undoGroup !== null ? Cbor.text(payload.undoGroup) : Cbor.null(),
      ]);
    case "bulkCommandChunk":
      if (!Number.isSafeInteger(payload.uploadId) || payload.uploadId < 0) {
        throw createArcaError("InvalidCbor", "BulkCommandChunk uploadId must be uint");
      }
      if (!Number.isSafeInteger(payload.offset) || payload.offset < 0) {
        throw createArcaError("InvalidCbor", "BulkCommandChunk offset must be uint");
      }
      if (
        payload.data.byteLength === 0 ||
        payload.data.byteLength > MAX_SNAPSHOT_CHUNK_DATA_BYTES
      ) {
        throw createArcaError(
          "InvalidCbor",
          `BulkCommandChunk data length must be in 1..=${MAX_SNAPSHOT_CHUNK_DATA_BYTES}`,
        );
      }
      return Cbor.array([
        Cbor.uint(payload.uploadId),
        Cbor.uint(payload.offset),
        Cbor.bytes(payload.data),
        Cbor.bool(payload.done),
      ]);
    case "bulkCommandCommit":
      if (!Number.isSafeInteger(payload.uploadId) || payload.uploadId < 0) {
        throw createArcaError("InvalidCbor", "BulkCommandCommit uploadId must be uint");
      }
      return Cbor.array([Cbor.uint(payload.uploadId)]);
    case "changeGroupStart": {
      if (!Number.isSafeInteger(payload.totalChanges) || payload.totalChanges < 1) {
        throw createArcaError("InvalidCbor", "ChangeGroupStart totalChanges must be >= 1");
      }
      if (!Number.isSafeInteger(payload.totalBytes) || payload.totalBytes < 1) {
        throw createArcaError("InvalidCbor", "ChangeGroupStart totalBytes must be >= 1");
      }
      const items: CborValue[] = [
        Cbor.bytes(hexToFixedBytes(payload.groupIdHex, 16, "group_id")),
        Cbor.uint(payload.totalChanges),
        Cbor.uint(payload.totalBytes),
      ];
      if (payload.clientOperationId !== undefined) {
        if (payload.preconditions !== undefined) {
          if (
            payload.preconditions.length === 0 ||
            payload.preconditions.length > MAX_HOST_PRECONDITIONS
          ) {
            throw createArcaError(
              "InvalidCbor",
              `ChangeGroupStart preconditions must have 1..=${MAX_HOST_PRECONDITIONS} items`,
            );
          }
          items.push(
            Cbor.array(
              payload.preconditions.map((p) => encodeHostPreconditionValue(p)),
            ),
          );
        } else {
          items.push(Cbor.null());
        }
        items.push(
          Cbor.text(wireValidateClientOperationId(payload.clientOperationId)),
        );
      } else if (payload.preconditions !== undefined) {
        if (
          payload.preconditions.length === 0 ||
          payload.preconditions.length > MAX_HOST_PRECONDITIONS
        ) {
          throw createArcaError(
            "InvalidCbor",
            `ChangeGroupStart preconditions must have 1..=${MAX_HOST_PRECONDITIONS} items`,
          );
        }
        items.push(
          Cbor.array(
            payload.preconditions.map((p) => encodeHostPreconditionValue(p)),
          ),
        );
      }
      return Cbor.array(items);
    }
    case "changeGroupChunk":
      if (!Number.isSafeInteger(payload.index) || payload.index < 0) {
        throw createArcaError("InvalidCbor", "ChangeGroupChunk index must be uint");
      }
      if (payload.changes.length === 0) {
        throw createArcaError("InvalidCbor", "ChangeGroupChunk changes must not be empty");
      }
      return Cbor.array([
        Cbor.bytes(hexToFixedBytes(payload.groupIdHex, 16, "group_id")),
        Cbor.uint(payload.index),
        Cbor.array(payload.changes.map((c) => Cbor.bytes(c))),
        Cbor.bool(payload.done),
      ]);
    case "changeGroupCommit":
      return Cbor.array([
        Cbor.bytes(hexToFixedBytes(payload.groupIdHex, 16, "group_id")),
      ]);
    case "checkpointRequest":
      switch (payload.request.kind) {
        case "create":
          return Cbor.array([
            Cbor.uint(0),
            Cbor.text(wireValidateCheckpointLabel(payload.request.label)),
          ]);
        case "list":
          return Cbor.array([Cbor.uint(1)]);
        case "delete":
          return Cbor.array([
            Cbor.uint(2),
            Cbor.bytes(
              hexToFixedBytes(
                payload.request.checkpointIdHex,
                16,
                "checkpoint_id",
              ),
            ),
          ]);
      }
    case "checkpointResponse":
      switch (payload.response.kind) {
        case "created":
          return Cbor.array([
            Cbor.uint(0),
            wireEncodeCheckpointMetadata(payload.response.checkpoint),
          ]);
        case "listed":
          return Cbor.array([
            Cbor.uint(1),
            Cbor.array(
              payload.response.checkpoints.map((meta) =>
                wireEncodeCheckpointMetadata(meta),
              ),
            ),
          ]);
        case "deleted":
          return Cbor.array([
            Cbor.uint(2),
            Cbor.bytes(
              hexToFixedBytes(
                payload.response.checkpointIdHex,
                16,
                "checkpoint_id",
              ),
            ),
            Cbor.bool(payload.response.deleted),
          ]);
      }
    case "sealFromCheckpointRequest": {
      const items: CborValue[] = [
        Cbor.bytes(
          hexToFixedBytes(payload.checkpointIdHex, 16, "checkpoint_id"),
        ),
        Cbor.bytes(
          hexToFixedBytes(
            payload.successorDocumentIdHex,
            16,
            "successor_document_id",
          ),
        ),
        Cbor.bytes(
          hexToFixedBytes(
            payload.successorScopeIdHex,
            16,
            "successor_scope_id",
          ),
        ),
      ];
      const optEntries: Array<readonly [CborValue, CborValue]> = [];
      if (
        payload.expectedStateHashHex !== undefined &&
        payload.expectedStateHashHex !== null
      ) {
        optEntries.push([
          Cbor.uint(0),
          Cbor.bytes(
            hexToFixedBytes(
              payload.expectedStateHashHex,
              32,
              "expected_state_hash",
            ),
          ),
        ]);
      }
      if (
        payload.expectedCursor !== undefined &&
        payload.expectedCursor !== null
      ) {
        optEntries.push([Cbor.uint(1), Cbor.uint(payload.expectedCursor)]);
      }
      if (
        payload.sourceScopeIdHex !== undefined &&
        payload.sourceScopeIdHex !== null
      ) {
        optEntries.push([
          Cbor.uint(2),
          Cbor.bytes(
            hexToFixedBytes(payload.sourceScopeIdHex, 16, "source_scope_id"),
          ),
        ]);
      }
      if (optEntries.length > 0) {
        items.push(Cbor.map(optEntries));
      }
      return Cbor.array(items);
    }
    case "undoMarkResponse":
      return Cbor.array([
        Cbor.uint(payload.markId),
        Cbor.uint(payload.undoDepth),
        Cbor.uint(payload.redoDepth),
        Cbor.array(
          payload.changeIdsHex.map((id) =>
            Cbor.bytes(hexToFixedBytes(id, 32, "change_id")),
          ),
        ),
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
        Cbor.bytes(payload.patchesBytes),
        Cbor.bool(payload.canUndo),
        Cbor.bool(payload.canRedo),
      ]);
    case "successorIdMapRequest":
      return Cbor.null();
    case "successorIdMapResponse":
      return Cbor.array([
        Cbor.bytes(
          hexToFixedBytes(payload.sealedStateHashHex, 32, "sealed_state_hash"),
        ),
        Cbor.bytes(
          hexToFixedBytes(
            payload.successorDocumentIdHex,
            16,
            "successor_document_id",
          ),
        ),
        Cbor.bytes(
          hexToFixedBytes(payload.successorScopeIdHex, 16, "successor_scope_id"),
        ),
        Cbor.bytes(payload.mapBytes),
      ]);
    case "multiFeedSubscribe": {
      const afterCursor = wireValidateFeedAfterCursor(payload.afterCursor);
      const mode = wireValidateFeedMode(payload.mode);
      const maxBatchEvents = wireValidateFeedBatchSize(payload.maxBatchEvents);
      const expectedLogId =
        payload.expectedLogIdHex !== null
          ? Cbor.bytes(
              hexToFixedBytes(payload.expectedLogIdHex, 16, "expected_log_id"),
            )
          : Cbor.null();
      let filterVal: CborValue = Cbor.null();
      if (payload.documentFilter !== null) {
        if (payload.documentFilter.length > MAX_MULTI_FEED_DOCUMENT_FILTER) {
          throw createArcaError(
            "InvalidCbor",
            `MultiFeedSubscribe documentFilter exceeds ${MAX_MULTI_FEED_DOCUMENT_FILTER} entries`,
          );
        }
        filterVal = Cbor.array(
          payload.documentFilter.map((doc) =>
            Cbor.bytes(hexToFixedBytes(doc, 16, "document_id")),
          ),
        );
      }
      return Cbor.array([
        afterCursor !== null ? Cbor.uint(afterCursor) : Cbor.null(),
        Cbor.uint(mode === "changes" ? 0 : 1),
        Cbor.uint(maxBatchEvents),
        expectedLogId,
        filterVal,
      ]);
    }
    case "multiFeedBatch": {
      if (!Number.isSafeInteger(payload.nextCursor) || payload.nextCursor < 0) {
        throw createArcaError(
          "InvalidCbor",
          "MultiFeedBatch nextCursor must be a non-negative safe integer",
        );
      }
      return Cbor.array([
        Cbor.array(payload.events.map(wireEncodeMultiFeedEvent)),
        Cbor.uint(payload.nextCursor),
        Cbor.bool(payload.caughtUp),
        Cbor.bytes(hexToFixedBytes(payload.logIdHex, 16, "log_id")),
      ]);
    }
    case "multiFeedCursorExpired": {
      if (
        !Number.isSafeInteger(payload.prunedThroughCursor) ||
        payload.prunedThroughCursor < 0 ||
        !Number.isSafeInteger(payload.latestCursor) ||
        payload.latestCursor < 0
      ) {
        throw createArcaError(
          "InvalidCbor",
          "MultiFeedCursorExpired cursors must be non-negative safe integers",
        );
      }
      return Cbor.array([
        Cbor.uint(payload.prunedThroughCursor),
        Cbor.uint(payload.latestCursor),
        Cbor.bytes(hexToFixedBytes(payload.logIdHex, 16, "log_id")),
      ]);
    }
    case "multiFeedUnsubscribe":
      return Cbor.null();
  }
}

export function decodeWireFrame(bytes: Uint8Array): ArcaWireFrame {
  const root = decodeCborRoot(bytes);
  if (root.kind !== "map") {
    throw createArcaError("InvalidCbor", "WireFrame root must be a CBOR map");
  }
  const fields = new Map<string, CborValue>();
  for (const [k, v] of root.value) {
    if (k.kind !== "text") {
      throw createArcaError("InvalidCbor", "WireFrame map key must be text");
    }
    if (fields.has(k.value)) {
      throw createArcaError(
        "InvalidCbor",
        `Duplicate WireFrame field ${k.value}`,
      );
    }
    fields.set(k.value, v);
  }
  if (fields.size !== 8) {
    throw createArcaError(
      "InvalidCbor",
      `WireFrame must contain exactly 8 fields, got ${fields.size}`,
    );
  }

  const protoRaw = wireRequireUint(fields, "protocol_version");
  if (protoRaw !== WIRE_PROTOCOL_VERSION) {
    wireUnsupportedProtocolVersion(protoRaw);
  }
  const typeRaw = wireRequireUint(fields, "frame_type");
  if (!wireIsWireFrameType(typeRaw)) {
    throw createArcaError("InvalidCbor", `Unknown wire frame_type ${typeRaw}`);
  }

  const sessionBytes = wireRequireFixedBytes(fields, "session_id", 16);
  const documentBytes = wireRequireFixedBytes(fields, "document_id", 16);

  const scopeField = wireRequireField(fields, "scope_id");
  let scopeIdHex: string | null = null;
  if (scopeField.kind === "bytes") {
    if (scopeField.value.byteLength !== 16) {
      throw createArcaError("InvalidCbor", "scope_id must be 16 bytes");
    }
    scopeIdHex = bytesToLowerHex(scopeField.value);
  } else if (scopeField.kind !== "null") {
    throw createArcaError("InvalidCbor", "Invalid scope_id field");
  }

  const reqField = wireRequireField(fields, "request_id");
  let requestId: number | null = null;
  if (reqField.kind === "uint") {
    if (reqField.value > BigInt(Number.MAX_SAFE_INTEGER)) {
      throw createArcaError("InvalidCbor", "request_id exceeds safe integer");
    }
    requestId = Number(reqField.value);
  } else if (reqField.kind !== "null") {
    throw createArcaError("InvalidCbor", "Invalid request_id field");
  }

  const checksumField = wireRequireField(fields, "checksum");
  let checksum: Uint8Array | null = null;
  if (checksumField.kind === "bytes") {
    checksum = new Uint8Array(checksumField.value);
  } else if (checksumField.kind !== "null") {
    throw createArcaError("InvalidCbor", "Invalid checksum field");
  }

  const payload = wireDecodePayloadValue(
    typeRaw,
    wireRequireField(fields, "payload"),
  );

  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: typeRaw,
    sessionIdHex: bytesToLowerHex(sessionBytes),
    documentIdHex: bytesToLowerHex(documentBytes),
    scopeIdHex,
    requestId,
    payload,
    checksum,
  });
}

function wireIsWireFrameType(value: number): value is ArcaWireFrameType {
  return (
    value === ArcaWireFrameType.ClientHello ||
    value === ArcaWireFrameType.ServerHello ||
    value === ArcaWireFrameType.VersionSummary ||
    value === ArcaWireFrameType.CatchUpBatch ||
    value === ArcaWireFrameType.ChangeBatch ||
    value === ArcaWireFrameType.SnapshotStart ||
    value === ArcaWireFrameType.SnapshotChunk ||
    value === ArcaWireFrameType.Ack ||
    value === ArcaWireFrameType.Nack ||
    value === ArcaWireFrameType.PresenceUpdate ||
    value === ArcaWireFrameType.Ping ||
    value === ArcaWireFrameType.Pong ||
    value === ArcaWireFrameType.Close ||
    value === ArcaWireFrameType.ClientOpen ||
    value === ArcaWireFrameType.ServerOpen ||
    value === ArcaWireFrameType.CommandRequest ||
    value === ArcaWireFrameType.CommandResponse ||
    value === ArcaWireFrameType.ReadRequest ||
    value === ArcaWireFrameType.ReadResponse ||
    value === ArcaWireFrameType.PatchPush ||
    value === ArcaWireFrameType.SealRequest ||
    value === ArcaWireFrameType.LineageRequest ||
    value === ArcaWireFrameType.ScopeLineage ||
    value === ArcaWireFrameType.PlanReapplyRequest ||
    value === ArcaWireFrameType.PlanReapplyResponse ||
    value === ArcaWireFrameType.ConditionalChangeBatch ||
    value === ArcaWireFrameType.FeedSubscribe ||
    value === ArcaWireFrameType.FeedBatch ||
    value === ArcaWireFrameType.FeedCursorExpired ||
    value === ArcaWireFrameType.FeedUnsubscribe ||
    value === ArcaWireFrameType.ReadStreamStart ||
    value === ArcaWireFrameType.ReadStreamChunk ||
    value === ArcaWireFrameType.BulkCommandStart ||
    value === ArcaWireFrameType.BulkCommandChunk ||
    value === ArcaWireFrameType.BulkCommandCommit ||
    value === ArcaWireFrameType.ChangeGroupStart ||
    value === ArcaWireFrameType.ChangeGroupChunk ||
    value === ArcaWireFrameType.ChangeGroupCommit ||
    value === ArcaWireFrameType.CheckpointRequest ||
    value === ArcaWireFrameType.CheckpointResponse ||
    value === ArcaWireFrameType.SealFromCheckpointRequest ||
    value === ArcaWireFrameType.UndoMarkResponse ||
    value === ArcaWireFrameType.SuccessorIdMapRequest ||
    value === ArcaWireFrameType.SuccessorIdMapResponse ||
    value === ArcaWireFrameType.MultiFeedSubscribe ||
    value === ArcaWireFrameType.MultiFeedBatch ||
    value === ArcaWireFrameType.MultiFeedCursorExpired ||
    value === ArcaWireFrameType.MultiFeedUnsubscribe
  );
}

function wireExpectSafeNumber(value: CborValue, label: string): number {
  if (value.kind !== "uint" || value.value > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw createArcaError("InvalidCbor", `Expected safe uint for ${label}`);
  }
  return Number(value.value);
}

function wireDecodePayloadValue(
  frameType: ArcaWireFrameType,
  value: CborValue,
): ArcaWireFramePayload {
  switch (frameType) {
    case ArcaWireFrameType.ClientHello: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 7 && value.value.length !== 8)
      ) {
        throw createArcaError("InvalidCbor", "Invalid ClientHello payload");
      }
      const [
        maxBytesVal,
        presVal,
        cbvVal,
        cseVal,
        sbvVal,
        officialVal,
        profilesVal,
        optsVal,
      ] = value.value;
      if (presVal?.kind !== "bool") {
        throw createArcaError("InvalidCbor", "Invalid ClientHello header");
      }
      let deviceId: string | null = null;
      if (optsVal !== undefined) {
        if (optsVal.kind !== "map") {
          throw createArcaError("InvalidCbor", "ClientHello options must be a map");
        }
        const seenKeys = new Set<number>();
        for (const [k, v] of optsVal.value) {
          if (k.kind !== "uint" || k.value !== 0n) {
            throw createArcaError(
              "InvalidCbor",
              "ClientHello options map accepts only key 0",
            );
          }
          const keyNum = Number(k.value);
          if (seenKeys.has(keyNum)) {
            throw createArcaError("InvalidCbor", "Duplicate ClientHello options key");
          }
          seenKeys.add(keyNum);
          if (v.kind !== "text") {
            throw createArcaError("InvalidCbor", "ClientHello deviceId must be text");
          }
          deviceId = wireValidateClientDeviceId(v.value, "ClientHello");
        }
      }
      return Object.freeze({
        kind: "clientHello",
        maxFrameBytes: wireExpectSafeNumber(
          maxBytesVal!,
          "ClientHello.maxFrameBytes",
        ),
        presence: presVal.value,
        changeBodyVersions: wireDecodeVersionArray(
          cbvVal!,
          false,
          "change-body-versions",
        ),
        canonicalStateEpochs: wireDecodeVersionArray(
          cseVal!,
          false,
          "canonical-state-epochs",
        ),
        snapshotBlobVersions: wireDecodeVersionArray(
          sbvVal!,
          false,
          "snapshot-blob-versions",
        ),
        officialRegistrySha256Hex: wireDecodeOfficialRegistrySha256(
          officialVal!,
          "official-registry-sha256",
        ),
        stateProfiles: wireDecodeStateProfiles(
          profilesVal!,
          false,
          "state-profiles",
        ),
        ...(deviceId !== null ? { deviceId } : {}),
      });
    }
    case ArcaWireFrameType.ServerHello: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 8 && value.value.length !== 9)
      ) {
        throw createArcaError("InvalidCbor", "Invalid ServerHello payload");
      }
      const [
        maxBytesVal,
        presVal,
        cbvVal,
        cseVal,
        sbvVal,
        hashVal,
        officialVal,
        profilesVal,
        assignedActorVal,
      ] = value.value;
      if (
        presVal?.kind !== "bool" ||
        cbvVal?.kind !== "uint" ||
        cbvVal.value > 0xffffn ||
        cseVal?.kind !== "uint" ||
        cseVal.value > 0xffffn ||
        sbvVal?.kind !== "uint" ||
        sbvVal.value > 0xffffn ||
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32
      ) {
        throw createArcaError("InvalidCbor", "Invalid ServerHello fields");
      }
      let assignedActorIdHex: string | undefined;
      if (assignedActorVal !== undefined) {
        if (
          assignedActorVal.kind !== "bytes" ||
          assignedActorVal.value.byteLength !== 16 ||
          assignedActorVal.value.every((b) => b === 0)
        ) {
          throw createArcaError(
            "InvalidCbor",
            "ServerHello assigned_actor_id must be a non-zero 16-byte actor id",
          );
        }
        assignedActorIdHex = bytesToLowerHex(assignedActorVal.value);
      }
      return Object.freeze({
        kind: "serverHello",
        maxFrameBytes: wireExpectSafeNumber(
          maxBytesVal!,
          "ServerHello.maxFrameBytes",
        ),
        presence: presVal.value,
        changeBodyVersion: Number(cbvVal.value),
        canonicalStateEpoch: Number(cseVal.value),
        snapshotBlobVersion: Number(sbvVal.value),
        stateHashHex: bytesToLowerHex(hashVal.value),
        officialRegistrySha256Hex: wireDecodeOfficialRegistrySha256(
          officialVal!,
          "official-registry-sha256",
        ),
        stateProfiles: wireDecodeStateProfiles(
          profilesVal!,
          false,
          "state-profiles",
        ),
        ...(assignedActorIdHex !== undefined ? { assignedActorIdHex } : {}),
      });
    }
    case ArcaWireFrameType.VersionSummary: {
      if (value.kind !== "array" || value.value.length !== 3) {
        throw createArcaError("InvalidCbor", "Invalid VersionSummary payload");
      }
      const [modeVal, actorMaxVal, headsVal] = value.value;
      const modeCode = wireExpectSafeNumber(modeVal!, "VersionSummary.mode");
      if (modeCode !== 0 && modeCode !== 1) {
        throw createArcaError(
          "InvalidCbor",
          `Invalid VersionSummary mode ${modeCode}`,
        );
      }
      if (actorMaxVal?.kind !== "array" || headsVal?.kind !== "array") {
        throw createArcaError("InvalidCbor", "Invalid VersionSummary arrays");
      }
      const actorMax: ArcaActorMaxEntry[] = [];
      let prevActorHex: string | null = null;
      for (const item of actorMaxVal.value) {
        if (item.kind !== "array" || item.value.length !== 2) {
          throw createArcaError(
            "InvalidCbor",
            "Expected [actor_id, sequence] in VersionSummary.actorMax",
          );
        }
        const [actorVal, seqVal] = item.value;
        if (actorVal?.kind !== "bytes" || actorVal.value.byteLength !== 16) {
          throw createArcaError(
            "InvalidCbor",
            "Expected 16-byte actor_id in VersionSummary.actorMax",
          );
        }
        const seq = wireExpectSafeNumber(
          seqVal!,
          "VersionSummary.actorMax.sequence",
        );
        if (seq < 1) {
          throw createArcaError(
            "InvalidCbor",
            "VersionSummary actor_sequence must be >= 1",
          );
        }
        const actorIdHex = bytesToLowerHex(actorVal.value);
        if (prevActorHex !== null && actorIdHex <= prevActorHex) {
          throw createArcaError(
            "InvalidCbor",
            "VersionSummary actorMax must be strictly ascending and unique",
          );
        }
        prevActorHex = actorIdHex;
        actorMax.push(Object.freeze({ actorIdHex, sequence: seq }));
      }
      const headsHex: string[] = [];
      let prevHeadHex: string | null = null;
      for (const item of headsVal.value) {
        if (item.kind !== "bytes" || item.value.byteLength !== 32) {
          throw createArcaError(
            "InvalidCbor",
            "Expected 32-byte ChangeId in VersionSummary.heads",
          );
        }
        const headHex = bytesToLowerHex(item.value);
        if (prevHeadHex !== null && headHex <= prevHeadHex) {
          throw createArcaError(
            "InvalidCbor",
            "VersionSummary heads must be strictly ascending and unique",
          );
        }
        prevHeadHex = headHex;
        headsHex.push(headHex);
      }
      return Object.freeze({
        kind: "versionSummary",
        mode: modeCode === 0 ? "auto" : "snapshot",
        actorMax: Object.freeze(actorMax),
        headsHex: Object.freeze(headsHex),
      });
    }
    case ArcaWireFrameType.CatchUpBatch: {
      if (value.kind !== "array" || value.value.length !== 3) {
        throw createArcaError("InvalidCbor", "Invalid CatchUpBatch payload");
      }
      const [changesVal, doneVal, hashVal] = value.value;
      if (
        changesVal?.kind !== "array" ||
        doneVal?.kind !== "bool" ||
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32
      ) {
        throw createArcaError("InvalidCbor", "Invalid CatchUpBatch fields");
      }
      const changes = changesVal.value.map((item) => {
        if (item.kind !== "bytes") {
          throw createArcaError(
            "InvalidCbor",
            "Expected byte string in CatchUpBatch.changes",
          );
        }
        return new Uint8Array(item.value);
      });
      return Object.freeze({
        kind: "catchUpBatch",
        changes: Object.freeze(changes),
        done: doneVal.value,
        stateHashHex: bytesToLowerHex(hashVal.value),
      });
    }
    case ArcaWireFrameType.ChangeBatch: {
      if (value.kind === "array") {
        const changes = value.value.map((item) => {
          if (item.kind !== "bytes") {
            throw createArcaError(
              "InvalidCbor",
              "Expected byte string in ChangeBatch",
            );
          }
          return new Uint8Array(item.value);
        });
        return Object.freeze({
          kind: "changeBatch",
          changes: Object.freeze(changes),
        });
      }
      if (value.kind === "map") {
        let changes: Uint8Array[] | undefined;
        let clientOperationId: string | undefined;
        const seen = new Set<number>();
        for (const [k, v] of value.value) {
          if (k.kind !== "uint" || (k.value !== 0n && k.value !== 1n)) {
            throw createArcaError("InvalidCbor", "Invalid ChangeBatch map key");
          }
          const keyNum = Number(k.value);
          if (seen.has(keyNum)) {
            throw createArcaError("InvalidCbor", "Duplicate ChangeBatch map key");
          }
          seen.add(keyNum);
          if (keyNum === 0) {
            if (v.kind !== "array") {
              throw createArcaError("InvalidCbor", "ChangeBatch[0] must be array");
            }
            changes = v.value.map((item) => {
              if (item.kind !== "bytes") {
                throw createArcaError("InvalidCbor", "Expected byte string in ChangeBatch");
              }
              return new Uint8Array(item.value);
            });
          } else {
            if (v.kind !== "text") {
              throw createArcaError("InvalidCbor", "ChangeBatch[1] clientOperationId must be text");
            }
            clientOperationId = wireValidateClientOperationId(v.value);
          }
        }
        if (changes === undefined || clientOperationId === undefined) {
          throw createArcaError(
            "InvalidCbor",
            "ChangeBatch map form requires keys 0 (changes) and 1 (clientOperationId)",
          );
        }
        return Object.freeze({
          kind: "changeBatch",
          changes: Object.freeze(changes),
          clientOperationId,
        });
      }
      throw createArcaError("InvalidCbor", "Invalid ChangeBatch payload");
    }
    case ArcaWireFrameType.SnapshotStart: {
      if (value.kind !== "array" || value.value.length !== 4) {
        throw createArcaError("InvalidCbor", "Invalid SnapshotStart payload");
      }
      const [genVal, blobHashVal, totalVal, stateHashVal] = value.value;
      const generation = wireExpectSafeNumber(
        genVal!,
        "SnapshotStart.generation",
      );
      const totalBytes = wireExpectSafeNumber(
        totalVal!,
        "SnapshotStart.totalBytes",
      );
      if (
        totalBytes < 1 ||
        blobHashVal?.kind !== "bytes" ||
        blobHashVal.value.byteLength !== 32 ||
        stateHashVal?.kind !== "bytes" ||
        stateHashVal.value.byteLength !== 32
      ) {
        throw createArcaError("InvalidCbor", "Invalid SnapshotStart fields");
      }
      return Object.freeze({
        kind: "snapshotStart",
        generation,
        snapshotBlobHashHex: bytesToLowerHex(blobHashVal.value),
        totalBytes,
        stateHashHex: bytesToLowerHex(stateHashVal.value),
      });
    }
    case ArcaWireFrameType.SnapshotChunk: {
      if (value.kind !== "array" || value.value.length !== 3) {
        throw createArcaError("InvalidCbor", "Invalid SnapshotChunk payload");
      }
      const [offsetVal, dataVal, doneVal] = value.value;
      const offset = wireExpectSafeNumber(offsetVal!, "SnapshotChunk.offset");
      if (
        dataVal?.kind !== "bytes" ||
        dataVal.value.byteLength === 0 ||
        dataVal.value.byteLength > MAX_SNAPSHOT_CHUNK_DATA_BYTES ||
        doneVal?.kind !== "bool"
      ) {
        throw createArcaError("InvalidCbor", "Invalid SnapshotChunk fields");
      }
      return Object.freeze({
        kind: "snapshotChunk",
        offset,
        data: new Uint8Array(dataVal.value),
        done: doneVal.value,
      });
    }
    case ArcaWireFrameType.Ack: {
      if (value.kind !== "array" || value.value.length !== 2) {
        throw createArcaError("InvalidCbor", "Invalid Ack payload");
      }
      const [durableArr, existingArr] = value.value;
      if (durableArr?.kind !== "array" || existingArr?.kind !== "array") {
        throw createArcaError("InvalidCbor", "Invalid Ack arrays");
      }
      const durableIdsHex = durableArr.value.map((item) => {
        if (item.kind !== "bytes" || item.value.byteLength !== 32) {
          throw createArcaError(
            "InvalidCbor",
            "Expected 32-byte ChangeId in Ack.durableIds",
          );
        }
        return bytesToLowerHex(item.value);
      });
      const existingIdsHex = existingArr.value.map((item) => {
        if (item.kind !== "bytes" || item.value.byteLength !== 32) {
          throw createArcaError(
            "InvalidCbor",
            "Expected 32-byte ChangeId in Ack.existingIds",
          );
        }
        return bytesToLowerHex(item.value);
      });
      return Object.freeze({
        kind: "ack",
        durableIdsHex: Object.freeze(durableIdsHex),
        existingIdsHex: Object.freeze(existingIdsHex),
      });
    }
    case ArcaWireFrameType.Nack: {
      if (value.kind !== "array" || value.value.length !== 7) {
        throw createArcaError("InvalidCbor", "Invalid Nack payload");
      }
      const [
        codeVal,
        diagVal,
        artVal,
        offeredVal,
        supportedVal,
        requiredProfilesVal,
        requiredOfficialVal,
      ] = value.value;
      if (codeVal?.kind !== "text" || diagVal?.kind !== "text") {
        throw createArcaError("InvalidCbor", "Invalid Nack text fields");
      }
      let artifact: number | null = null;
      if (artVal?.kind === "uint") {
        artifact = wireExpectSafeNumber(artVal, "Nack.artifact");
      } else if (artVal?.kind !== "null") {
        throw createArcaError("InvalidCbor", "Invalid Nack artifact field");
      }
      const nackPayload = Object.freeze({
        kind: "nack" as const,
        code: codeVal.value,
        diagnostic: diagVal.value,
        artifact: artifact as ArcaArtifactKind | null,
        offeredVersions: wireDecodeVersionArray(
          offeredVal!,
          true,
          "offered-versions",
        ),
        supportedVersions: wireDecodeVersionArray(
          supportedVal!,
          true,
          "supported-versions",
        ),
        requiredStateProfiles: wireDecodeStateProfiles(
          requiredProfilesVal!,
          true,
          "required-state-profiles",
        ),
        requiredOfficialRegistrySha256Hex:
          wireDecodeOptionalOfficialRegistrySha256(
            requiredOfficialVal!,
            "required-official-registry",
          ),
      });
      wireValidateNackFields(nackPayload);
      return nackPayload;
    }
    case ArcaWireFrameType.PresenceUpdate: {
      if (value.kind !== "array" || value.value.length !== 2) {
        throw createArcaError("InvalidCbor", "Invalid PresenceUpdate payload");
      }
      const [seqVal, bodyVal] = value.value;
      if (bodyVal?.kind !== "bytes") {
        throw createArcaError("InvalidCbor", "Invalid PresenceUpdate fields");
      }
      return Object.freeze({
        kind: "presenceUpdate",
        sequence: wireExpectSafeNumber(seqVal!, "PresenceUpdate.sequence"),
        body: new Uint8Array(bodyVal.value),
      });
    }
    case ArcaWireFrameType.Ping:
      if (value.kind !== "null") {
        throw createArcaError("InvalidCbor", "Ping payload must be null");
      }
      return Object.freeze({ kind: "ping" });
    case ArcaWireFrameType.Pong:
      if (value.kind !== "null") {
        throw createArcaError("InvalidCbor", "Pong payload must be null");
      }
      return Object.freeze({ kind: "pong" });
    case ArcaWireFrameType.Close:
      if (value.kind !== "null") {
        throw createArcaError("InvalidCbor", "Close payload must be null");
      }
      return Object.freeze({ kind: "close" });
    case ArcaWireFrameType.ClientOpen: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 2 && value.value.length !== 3)
      ) {
        throw createArcaError("InvalidCbor", "Invalid ClientOpen payload");
      }
      const [maxBytesVal, presVal, optsVal] = value.value;
      if (presVal?.kind !== "bool") {
        throw createArcaError("InvalidCbor", "Invalid ClientOpen presence");
      }
      let deviceId: string | null = null;
      let actorMode: ArcaThinActorMode = "session";
      if (optsVal !== undefined) {
        if (optsVal.kind !== "map") {
          throw createArcaError("InvalidCbor", "ClientOpen options must be a map");
        }
        const seenKeys = new Set<number>();
        for (const [k, v] of optsVal.value) {
          if (k.kind !== "uint" || (k.value !== 0n && k.value !== 1n)) {
            throw createArcaError(
              "InvalidCbor",
              "ClientOpen options map accepts only keys 0 and 1",
            );
          }
          const keyNum = Number(k.value);
          if (seenKeys.has(keyNum)) {
            throw createArcaError("InvalidCbor", "Duplicate ClientOpen options key");
          }
          seenKeys.add(keyNum);
          if (keyNum === 0) {
            if (v.kind !== "text") {
              throw createArcaError("InvalidCbor", "ClientOpen deviceId must be text");
            }
            deviceId = wireValidateClientDeviceId(v.value);
          } else {
            if (v.kind !== "uint" || (v.value !== 0n && v.value !== 1n)) {
              throw createArcaError(
                "InvalidCbor",
                "ClientOpen actorMode must be 0 or 1",
              );
            }
            actorMode = v.value === 1n ? "service-writer" : "session";
          }
        }
      }
      return Object.freeze({
        kind: "clientOpen",
        maxFrameBytes: wireExpectSafeNumber(
          maxBytesVal!,
          "ClientOpen.maxFrameBytes",
        ),
        presence: presVal.value,
        ...(deviceId !== null ? { deviceId } : {}),
        ...(actorMode !== "session" ? { actorMode } : {}),
      });
    }
    case ArcaWireFrameType.ServerOpen: {
      if (value.kind !== "array" || value.value.length !== 4) {
        throw createArcaError("InvalidCbor", "Invalid ServerOpen payload");
      }
      const [maxBytesVal, presVal, hashVal, keysVal] = value.value;
      if (
        presVal?.kind !== "bool" ||
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32 ||
        keysVal?.kind !== "bytes"
      ) {
        throw createArcaError("InvalidCbor", "Invalid ServerOpen fields");
      }
      return Object.freeze({
        kind: "serverOpen",
        maxFrameBytes: wireExpectSafeNumber(
          maxBytesVal!,
          "ServerOpen.maxFrameBytes",
        ),
        presence: presVal.value,
        stateHashHex: bytesToLowerHex(hashVal.value),
        registryKeysBytes: new Uint8Array(keysVal.value),
      });
    }
    case ArcaWireFrameType.CommandRequest: {
      if (value.kind !== "array" || value.value.length < 1) {
        throw createArcaError("InvalidCbor", "Invalid CommandRequest payload");
      }
      const tag = wireExpectSafeNumber(value.value[0]!, "CommandRequest.tag");
      if (tag === 0 && value.value.length === 4) {
        const [, cmdVal, undoableVal, groupVal] = value.value;
        if (cmdVal?.kind !== "bytes" || undoableVal?.kind !== "bool") {
          throw createArcaError(
            "InvalidCbor",
            "Invalid CommandRequest.Execute fields",
          );
        }
        let undoGroup: string | null = null;
        if (groupVal?.kind === "text") {
          undoGroup = groupVal.value;
        } else if (groupVal?.kind !== "null") {
          throw createArcaError(
            "InvalidCbor",
            "Invalid CommandRequest.Execute undoGroup",
          );
        }
        return Object.freeze({
          kind: "commandRequest",
          request: Object.freeze({
            kind: "execute",
            commandBytes: new Uint8Array(cmdVal.value),
            undoable: undoableVal.value,
            undoGroup,
          }),
        });
      }
      if (tag === 1 && value.value.length === 1) {
        return Object.freeze({
          kind: "commandRequest",
          request: Object.freeze({ kind: "undo" }),
        });
      }
      if (tag === 2 && value.value.length === 1) {
        return Object.freeze({
          kind: "commandRequest",
          request: Object.freeze({ kind: "redo" }),
        });
      }
      if (tag === 3 && value.value.length === 1) {
        return Object.freeze({
          kind: "commandRequest",
          request: Object.freeze({ kind: "closeUndoGroup" }),
        });
      }
      if (tag === 4 && value.value.length === 4) {
        const [, planVal, undoableVal, groupVal] = value.value;
        if (planVal?.kind !== "bytes" || undoableVal?.kind !== "bool") {
          throw createArcaError(
            "InvalidCbor",
            "Invalid CommandRequest.ExecuteReapplyPlan fields",
          );
        }
        let undoGroup: string | null = null;
        if (groupVal?.kind === "text") {
          undoGroup = groupVal.value;
        } else if (groupVal?.kind !== "null") {
          throw createArcaError(
            "InvalidCbor",
            "Invalid CommandRequest.ExecuteReapplyPlan undoGroup",
          );
        }
        return Object.freeze({
          kind: "commandRequest",
          request: Object.freeze({
            kind: "executeReapplyPlan",
            planBytes: new Uint8Array(planVal.value),
            undoable: undoableVal.value,
            undoGroup,
          }),
        });
      }
      if (tag === 5 && value.value.length === 1) {
        return Object.freeze({
          kind: "commandRequest",
          request: Object.freeze({ kind: "createUndoMark" }),
        });
      }
      if (tag === 6 && value.value.length === 2) {
        const markVal = value.value[1]!;
        if (markVal.kind !== "uint" || markVal.value > 0xffff_ffff_ffff_ffffn) {
          throw createArcaError("InvalidCbor", "Invalid CommandRequest.UndoToMark markId");
        }
        return Object.freeze({
          kind: "commandRequest",
          request: Object.freeze({ kind: "undoToMark", markId: markVal.value }),
        });
      }
      throw createArcaError("InvalidCbor", "Invalid CommandRequest variant");
    }
    case ArcaWireFrameType.CommandResponse: {
      if (value.kind !== "array" || value.value.length !== 6) {
        throw createArcaError("InvalidCbor", "Invalid CommandResponse payload");
      }
      const [cidVal, hashVal, patchesVal, createdVal, canUndoVal, canRedoVal] =
        value.value;
      let changeIdHex: string | null = null;
      if (cidVal?.kind === "bytes") {
        if (cidVal.value.byteLength !== 32) {
          throw createArcaError(
            "InvalidCbor",
            "CommandResponse.changeId must be 32 bytes",
          );
        }
        changeIdHex = bytesToLowerHex(cidVal.value);
      } else if (cidVal?.kind !== "null") {
        throw createArcaError(
          "InvalidCbor",
          "Invalid CommandResponse.changeId",
        );
      }
      if (
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32 ||
        patchesVal?.kind !== "bytes" ||
        createdVal?.kind !== "bytes" ||
        canUndoVal?.kind !== "bool" ||
        canRedoVal?.kind !== "bool"
      ) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid CommandResponse fields",
        );
      }
      return Object.freeze({
        kind: "commandResponse",
        changeIdHex,
        stateHashHex: bytesToLowerHex(hashVal.value),
        patchesBytes: new Uint8Array(patchesVal.value),
        createdBytes: new Uint8Array(createdVal.value),
        canUndo: canUndoVal.value,
        canRedo: canRedoVal.value,
      });
    }
    case ArcaWireFrameType.ReadRequest: {
      if (value.kind !== "array" || value.value.length < 1) {
        throw createArcaError("InvalidCbor", "Invalid ReadRequest payload");
      }
      const tag = wireExpectSafeNumber(value.value[0]!, "ReadRequest.tag");
      if (tag === 0 && value.value.length === 2) {
        const queryVal = value.value[1]!;
        if (queryVal.kind !== "bytes") {
          throw createArcaError(
            "InvalidCbor",
            "Invalid ReadRequest.Query bytes",
          );
        }
        return Object.freeze({
          kind: "readRequest",
          request: Object.freeze({
            kind: "query",
            queryBytes: new Uint8Array(queryVal.value),
          }),
        });
      }
      if (tag === 1 && value.value.length === 1) {
        return Object.freeze({
          kind: "readRequest",
          request: Object.freeze({ kind: "registryKeys" }),
        });
      }
      if (tag === 2 && value.value.length === 1) {
        return Object.freeze({
          kind: "readRequest",
          request: Object.freeze({ kind: "budgetReport" }),
        });
      }
      if (tag === 3 && value.value.length === 3) {
        const [, checkpointVal, queryVal] = value.value;
        if (
          checkpointVal?.kind !== "bytes" ||
          checkpointVal.value.byteLength !== 16 ||
          queryVal?.kind !== "bytes"
        ) {
          throw createArcaError(
            "InvalidCbor",
            "Invalid ReadRequest.AsOfCheckpoint fields",
          );
        }
        return Object.freeze({
          kind: "readRequest",
          request: Object.freeze({
            kind: "asOfCheckpoint",
            checkpointIdHex: bytesToLowerHex(checkpointVal.value),
            queryBytes: new Uint8Array(queryVal.value),
          }),
        });
      }
      throw createArcaError("InvalidCbor", "Invalid ReadRequest variant");
    }
    case ArcaWireFrameType.ReadResponse: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 2 && value.value.length !== 5)
      ) {
        throw createArcaError("InvalidCbor", "Invalid ReadResponse payload");
      }
      const [hashVal, viewVal, cursorVal, logIdVal, globalCursorVal] = value.value;
      if (
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32 ||
        viewVal?.kind !== "bytes"
      ) {
        throw createArcaError("InvalidCbor", "Invalid ReadResponse fields");
      }
      if (value.value.length === 2) {
        return Object.freeze({
          kind: "readResponse",
          stateHashHex: bytesToLowerHex(hashVal.value),
          viewBytes: new Uint8Array(viewVal.value),
        });
      }
      const ingestCursor =
        cursorVal?.kind === "null"
          ? null
          : wireExpectSafeNumber(cursorVal!, "ReadResponse.ingestCursor");
      let logIdHex: string | null = null;
      if (logIdVal?.kind === "bytes") {
        if (logIdVal.value.byteLength !== 16) {
          throw createArcaError("InvalidCbor", "ReadResponse.logId must be 16 bytes");
        }
        logIdHex = bytesToLowerHex(logIdVal.value);
      } else if (logIdVal?.kind !== "null") {
        throw createArcaError("InvalidCbor", "Invalid ReadResponse.logId");
      }
      const globalFeedCursor =
        globalCursorVal?.kind === "null"
          ? null
          : wireExpectSafeNumber(globalCursorVal!, "ReadResponse.globalFeedCursor");
      return Object.freeze({
        kind: "readResponse",
        stateHashHex: bytesToLowerHex(hashVal.value),
        viewBytes: new Uint8Array(viewVal.value),
        ingestCursor,
        logIdHex,
        globalFeedCursor,
      });
    }
    case ArcaWireFrameType.PatchPush: {
      if (value.kind !== "array" || value.value.length !== 3) {
        throw createArcaError("InvalidCbor", "Invalid PatchPush payload");
      }
      const [idsVal, hashVal, patchesVal] = value.value;
      if (
        idsVal?.kind !== "array" ||
        idsVal.value.length === 0 ||
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32 ||
        patchesVal?.kind !== "bytes"
      ) {
        throw createArcaError("InvalidCbor", "Invalid PatchPush fields");
      }
      const changeIdsHex = idsVal.value.map((item) => {
        if (item.kind !== "bytes" || item.value.byteLength !== 32) {
          throw createArcaError(
            "InvalidCbor",
            "Expected 32-byte ChangeId in PatchPush.changeIds",
          );
        }
        return bytesToLowerHex(item.value);
      });
      return Object.freeze({
        kind: "patchPush",
        changeIdsHex: Object.freeze(changeIdsHex),
        stateHashHex: bytesToLowerHex(hashVal.value),
        patchesBytes: new Uint8Array(patchesVal.value),
      });
    }
    case ArcaWireFrameType.SealRequest: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 2 && value.value.length !== 3)
      ) {
        throw createArcaError("InvalidCbor", "Invalid SealRequest payload");
      }
      const [succDocVal, succScopeVal, optsVal] = value.value;
      if (
        succDocVal?.kind !== "bytes" ||
        succDocVal.value.byteLength !== 16 ||
        succScopeVal?.kind !== "bytes" ||
        succScopeVal.value.byteLength !== 16
      ) {
        throw createArcaError(
          "InvalidCbor",
          "SealRequest requires 16-byte successor_document_id and successor_scope_id",
        );
      }
      let expectedStateHashHex: string | undefined;
      let expectedCursor: number | undefined;
      if (optsVal !== undefined) {
        if (optsVal.kind !== "map" || optsVal.value.length === 0) {
          throw createArcaError("InvalidCbor", "SealRequest options must be a non-empty map");
        }
        const seen = new Set<number>();
        for (const [k, v] of optsVal.value) {
          if (k.kind !== "uint" || (k.value !== 0n && k.value !== 1n)) {
            throw createArcaError("InvalidCbor", "SealRequest options accepts only keys 0 and 1");
          }
          const keyNum = Number(k.value);
          if (seen.has(keyNum)) {
            throw createArcaError("InvalidCbor", "Duplicate SealRequest options key");
          }
          seen.add(keyNum);
          if (keyNum === 0) {
            if (v.kind !== "bytes" || v.value.byteLength !== 32) {
              throw createArcaError("InvalidCbor", "SealRequest expectedStateHash must be 32 bytes");
            }
            expectedStateHashHex = bytesToLowerHex(v.value);
          } else {
            expectedCursor = wireExpectSafeNumber(v, "SealRequest.expectedCursor");
          }
        }
      }
      return Object.freeze({
        kind: "sealRequest",
        successorDocumentIdHex: bytesToLowerHex(succDocVal.value),
        successorScopeIdHex: bytesToLowerHex(succScopeVal.value),
        ...(expectedStateHashHex !== undefined ? { expectedStateHashHex } : {}),
        ...(expectedCursor !== undefined ? { expectedCursor } : {}),
      });
    }
    case ArcaWireFrameType.LineageRequest: {
      if (value.kind !== "null") {
        throw createArcaError(
          "InvalidCbor",
          "LineageRequest payload must be null",
        );
      }
      return Object.freeze({ kind: "lineageRequest" });
    }
    case ArcaWireFrameType.ScopeLineage: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 2 && value.value.length !== 3)
      ) {
        throw createArcaError("InvalidCbor", "Invalid ScopeLineage payload");
      }
      const [predVal, sealVal, mapVal] = value.value;
      try {
        const predecessor =
          predVal?.kind === "null"
            ? null
            : decodePredecessorLinkValue(predVal!);
        const seal =
          sealVal?.kind === "null" ? null : decodeDocumentSealValue(sealVal!);
        let successorIdMapBytes: Uint8Array | null = null;
        let successorIdMap: ArcaSuccessorIdMap | null = null;
        if (mapVal !== undefined && mapVal.kind !== "null") {
          if (mapVal.kind !== "bytes") {
            throw createArcaError(
              "InvalidCbor",
              "ScopeLineage successor-id-map must be bytes or null",
            );
          }
          successorIdMapBytes = new Uint8Array(mapVal.value);
          successorIdMap = decodeSuccessorIdMap(successorIdMapBytes);
        }
        if (successorIdMapBytes !== null && successorIdMap !== null) {
          return Object.freeze({
            kind: "scopeLineage",
            predecessor,
            seal,
            successorIdMapBytes,
            successorIdMap,
          });
        }
        return Object.freeze({
          kind: "scopeLineage",
          predecessor,
          seal,
        });
      } catch (err) {
        throw createArcaError(
          "InvalidCbor",
          isArcaError(err) ? err.message : "Invalid ScopeLineage fields",
        );
      }
    }
    case ArcaWireFrameType.PlanReapplyRequest: {
      if (value.kind !== "array" || value.value.length !== 2) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid PlanReapplyRequest payload",
        );
      }
      const [tagVal, itemsVal] = value.value;
      const tag = wireExpectSafeNumber(tagVal!, "PlanReapplyRequest.tag");
      if ((tag !== 0 && tag !== 1) || itemsVal?.kind !== "array") {
        throw createArcaError(
          "InvalidCbor",
          "Invalid PlanReapplyRequest variant",
        );
      }
      const items = itemsVal.value.map((item) => {
        if (item.kind !== "bytes") {
          throw createArcaError(
            "InvalidCbor",
            "Expected byte string in PlanReapplyRequest list",
          );
        }
        return new Uint8Array(item.value);
      });
      return Object.freeze({
        kind: "planReapplyRequest",
        request:
          tag === 0
            ? Object.freeze({
                kind: "changes",
                changes: Object.freeze(items),
              })
            : Object.freeze({
                kind: "commands",
                commands: Object.freeze(items),
              }),
      });
    }
    case ArcaWireFrameType.PlanReapplyResponse: {
      if (
        value.kind !== "array" ||
        value.value.length !== 1 ||
        value.value[0]?.kind !== "bytes"
      ) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid PlanReapplyResponse payload",
        );
      }
      return Object.freeze({
        kind: "planReapplyResponse",
        planBytes: new Uint8Array(value.value[0].value),
      });
    }
    case ArcaWireFrameType.ConditionalChangeBatch: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 2 && value.value.length !== 3)
      ) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid ConditionalChangeBatch payload",
        );
      }
      const [changesVal, precondsVal, opIdVal] = value.value;
      if (
        changesVal?.kind !== "array" ||
        changesVal.value.length === 0 ||
        precondsVal?.kind !== "array" ||
        precondsVal.value.length === 0 ||
        precondsVal.value.length > MAX_HOST_PRECONDITIONS
      ) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid ConditionalChangeBatch fields",
        );
      }
      let clientOperationId: string | undefined;
      if (opIdVal !== undefined) {
        if (opIdVal.kind !== "text") {
          throw createArcaError(
            "InvalidCbor",
            "ConditionalChangeBatch clientOperationId must be non-null text",
          );
        }
        clientOperationId = wireValidateClientOperationId(opIdVal.value);
      }
      const changes = changesVal.value.map((item) => {
        if (item.kind !== "bytes") {
          throw createArcaError(
            "InvalidCbor",
            "Expected byte string in ConditionalChangeBatch.changes",
          );
        }
        return new Uint8Array(item.value);
      });
      const preconditions = precondsVal.value.map((item) => {
        try {
          return decodeHostPreconditionValue(item);
        } catch (err) {
          throw createArcaError(
            "InvalidCbor",
            isArcaError(err) ? err.message : "Invalid precondition in ConditionalChangeBatch",
          );
        }
      });
      return Object.freeze({
        kind: "conditionalChangeBatch",
        changes: Object.freeze(changes),
        preconditions: Object.freeze(preconditions),
        ...(clientOperationId !== undefined ? { clientOperationId } : {}),
      });
    }
    case ArcaWireFrameType.FeedSubscribe: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 3 && value.value.length !== 4)
      ) {
        throw createArcaError("InvalidCbor", "Invalid FeedSubscribe payload");
      }
      const [afterVal, modeVal, maxVal, expectedLogIdVal] = value.value;
      let afterCursor: number | bigint | null = null;
      if (afterVal?.kind === "null") {
        afterCursor = null;
      } else if (afterVal?.kind === "uint") {
        if (afterVal.value <= BigInt(Number.MAX_SAFE_INTEGER)) {
          afterCursor = Number(afterVal.value);
        } else if (afterVal.value <= 0xffff_ffff_ffff_ffffn) {
          afterCursor = afterVal.value;
        } else {
          throw createArcaError(
            "InvalidCbor",
            "FeedSubscribe.afterCursor exceeds u64",
          );
        }
      } else {
        throw createArcaError(
          "InvalidCbor",
          "Invalid FeedSubscribe.afterCursor",
        );
      }
      const modeCode = wireExpectSafeNumber(modeVal!, "FeedSubscribe.mode");
      if (modeCode !== 0 && modeCode !== 1) {
        throw createArcaError(
          "InvalidCbor",
          `Invalid FeedSubscribe.mode ${modeCode}`,
        );
      }
      const maxBatchChanges = wireValidateFeedBatchSize(
        wireExpectSafeNumber(maxVal!, "FeedSubscribe.maxBatchChanges"),
      );
      let expectedLogIdHex: string | undefined;
      if (expectedLogIdVal !== undefined) {
        if (
          expectedLogIdVal.kind !== "bytes" ||
          expectedLogIdVal.value.byteLength !== 16
        ) {
          throw createArcaError(
            "InvalidCbor",
            "FeedSubscribe.expectedLogId must be 16 bytes",
          );
        }
        expectedLogIdHex = bytesToLowerHex(expectedLogIdVal.value);
      }
      return Object.freeze({
        kind: "feedSubscribe",
        afterCursor,
        mode: modeCode === 0 ? "changes" : "metadata-only",
        maxBatchChanges,
        ...(expectedLogIdHex !== undefined ? { expectedLogIdHex } : {}),
      });
    }
    case ArcaWireFrameType.FeedBatch: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 4 && value.value.length !== 5)
      ) {
        throw createArcaError("InvalidCbor", "Invalid FeedBatch payload");
      }
      const [entriesVal, nextCursorVal, caughtUpVal, hashVal, logIdVal] = value.value;
      if (
        entriesVal?.kind !== "array" ||
        caughtUpVal?.kind !== "bool" ||
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32
      ) {
        throw createArcaError("InvalidCbor", "Invalid FeedBatch fields");
      }
      let logIdHex: string | undefined;
      if (logIdVal !== undefined) {
        if (logIdVal.kind !== "bytes" || logIdVal.value.byteLength !== 16) {
          throw createArcaError("InvalidCbor", "FeedBatch.logId must be 16 bytes");
        }
        logIdHex = bytesToLowerHex(logIdVal.value);
      }
      const nextCursor = wireExpectSafeNumber(
        nextCursorVal!,
        "FeedBatch.nextCursor",
      );
      const entries = entriesVal.value.map((item) => {
        if (
          item.kind !== "array" ||
          (item.value.length !== 6 && item.value.length !== 7)
        ) {
          throw createArcaError("InvalidCbor", "Invalid FeedEntry tuple");
        }
        const [cursorVal, changeVal, actorVal, seqVal, txVal, bytesVal, attrVal] =
          item.value;
        const ingestCursor = wireExpectSafeNumber(
          cursorVal!,
          "FeedEntry.ingestCursor",
        );
        const actorSequence = wireExpectSafeNumber(
          seqVal!,
          "FeedEntry.actorSequence",
        );
        if (
          actorSequence < 1 ||
          changeVal?.kind !== "bytes" ||
          changeVal.value.byteLength !== 32 ||
          actorVal?.kind !== "bytes" ||
          actorVal.value.byteLength !== 16 ||
          txVal?.kind !== "bytes" ||
          txVal.value.byteLength !== 16
        ) {
          throw createArcaError("InvalidCbor", "Invalid FeedEntry fields");
        }
        let canonicalBytes: Uint8Array | null = null;
        if (bytesVal?.kind === "bytes") {
          canonicalBytes = new Uint8Array(bytesVal.value);
        } else if (bytesVal?.kind !== "null") {
          throw createArcaError(
            "InvalidCbor",
            "FeedEntry.canonicalBytes must be bytes or null",
          );
        }
        const attribution =
          attrVal !== undefined ? wireDecodeAttribution(attrVal) : undefined;
        return Object.freeze({
          ingestCursor,
          changeIdHex: bytesToLowerHex(changeVal.value),
          actorIdHex: bytesToLowerHex(actorVal.value),
          actorSequence,
          transactionIdHex: bytesToLowerHex(txVal.value),
          canonicalBytes,
          ...(attribution !== undefined ? { attribution } : {}),
        });
      });
      return Object.freeze({
        kind: "feedBatch",
        entries: Object.freeze(entries),
        nextCursor,
        caughtUp: caughtUpVal.value,
        stateHashHex: bytesToLowerHex(hashVal.value),
        ...(logIdHex !== undefined ? { logIdHex } : {}),
      });
    }
    case ArcaWireFrameType.FeedCursorExpired: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 3 && value.value.length !== 4)
      ) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid FeedCursorExpired payload",
        );
      }
      const [prunedVal, latestVal, hashVal, logIdVal] = value.value;
      if (hashVal?.kind !== "bytes" || hashVal.value.byteLength !== 32) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid FeedCursorExpired.stateHash",
        );
      }
      let logIdHex: string | undefined;
      if (logIdVal !== undefined) {
        if (logIdVal.kind !== "bytes" || logIdVal.value.byteLength !== 16) {
          throw createArcaError(
            "InvalidCbor",
            "FeedCursorExpired.logId must be 16 bytes",
          );
        }
        logIdHex = bytesToLowerHex(logIdVal.value);
      }
      return Object.freeze({
        kind: "feedCursorExpired",
        prunedThroughCursor: wireExpectSafeNumber(
          prunedVal!,
          "FeedCursorExpired.prunedThroughCursor",
        ),
        latestCursor: wireExpectSafeNumber(
          latestVal!,
          "FeedCursorExpired.latestCursor",
        ),
        stateHashHex: bytesToLowerHex(hashVal.value),
        ...(logIdHex !== undefined ? { logIdHex } : {}),
      });
    }
    case ArcaWireFrameType.FeedUnsubscribe: {
      if (value.kind !== "null") {
        throw createArcaError(
          "InvalidCbor",
          "FeedUnsubscribe payload must be null",
        );
      }
      return Object.freeze({ kind: "feedUnsubscribe" });
    }
    case ArcaWireFrameType.ReadStreamStart: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 3 && value.value.length !== 6)
      ) {
        throw createArcaError("InvalidCbor", "Invalid ReadStreamStart payload");
      }
      const [hashVal, totalVal, shaVal, cursorVal, logIdVal, globalCursorVal] =
        value.value;
      const totalBytes = wireExpectSafeNumber(totalVal!, "ReadStreamStart.totalBytes");
      if (
        totalBytes < 1 ||
        totalBytes > MAX_READ_STREAM_BYTES ||
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32 ||
        shaVal?.kind !== "bytes" ||
        shaVal.value.byteLength !== 32
      ) {
        throw createArcaError("InvalidCbor", "Invalid ReadStreamStart fields");
      }
      if (value.value.length === 3) {
        return Object.freeze({
          kind: "readStreamStart",
          stateHashHex: bytesToLowerHex(hashVal.value),
          totalBytes,
          viewSha256Hex: bytesToLowerHex(shaVal.value),
        });
      }
      const ingestCursor =
        cursorVal?.kind === "null"
          ? null
          : wireExpectSafeNumber(cursorVal!, "ReadStreamStart.ingestCursor");
      let logIdHex: string | null = null;
      if (logIdVal?.kind === "bytes") {
        if (logIdVal.value.byteLength !== 16) {
          throw createArcaError("InvalidCbor", "ReadStreamStart.logId must be 16 bytes");
        }
        logIdHex = bytesToLowerHex(logIdVal.value);
      } else if (logIdVal?.kind !== "null") {
        throw createArcaError("InvalidCbor", "Invalid ReadStreamStart.logId");
      }
      const globalFeedCursor =
        globalCursorVal?.kind === "null"
          ? null
          : wireExpectSafeNumber(
              globalCursorVal!,
              "ReadStreamStart.globalFeedCursor",
            );
      return Object.freeze({
        kind: "readStreamStart",
        stateHashHex: bytesToLowerHex(hashVal.value),
        totalBytes,
        viewSha256Hex: bytesToLowerHex(shaVal.value),
        ingestCursor,
        logIdHex,
        globalFeedCursor,
      });
    }
    case ArcaWireFrameType.ReadStreamChunk: {
      if (value.kind !== "array" || value.value.length !== 3) {
        throw createArcaError("InvalidCbor", "Invalid ReadStreamChunk payload");
      }
      const [offsetVal, dataVal, doneVal] = value.value;
      const offset = wireExpectSafeNumber(offsetVal!, "ReadStreamChunk.offset");
      if (
        dataVal?.kind !== "bytes" ||
        dataVal.value.byteLength === 0 ||
        dataVal.value.byteLength > MAX_SNAPSHOT_CHUNK_DATA_BYTES ||
        doneVal?.kind !== "bool"
      ) {
        throw createArcaError("InvalidCbor", "Invalid ReadStreamChunk fields");
      }
      return Object.freeze({
        kind: "readStreamChunk",
        offset,
        data: new Uint8Array(dataVal.value),
        done: doneVal.value,
      });
    }
    case ArcaWireFrameType.BulkCommandStart: {
      if (value.kind !== "array" || value.value.length !== 5) {
        throw createArcaError("InvalidCbor", "Invalid BulkCommandStart payload");
      }
      const [uploadIdVal, totalVal, shaVal, undoableVal, groupVal] = value.value;
      const uploadId = wireExpectSafeNumber(uploadIdVal!, "BulkCommandStart.uploadId");
      const totalBytes = wireExpectSafeNumber(totalVal!, "BulkCommandStart.totalBytes");
      if (
        totalBytes < 1 ||
        shaVal?.kind !== "bytes" ||
        shaVal.value.byteLength !== 32 ||
        undoableVal?.kind !== "bool"
      ) {
        throw createArcaError("InvalidCbor", "Invalid BulkCommandStart fields");
      }
      let undoGroup: string | null = null;
      if (groupVal?.kind === "text") {
        undoGroup = groupVal.value;
      } else if (groupVal?.kind !== "null") {
        throw createArcaError("InvalidCbor", "Invalid BulkCommandStart.undoGroup");
      }
      return Object.freeze({
        kind: "bulkCommandStart",
        uploadId,
        totalBytes,
        sha256Hex: bytesToLowerHex(shaVal.value),
        undoable: undoableVal.value,
        undoGroup,
      });
    }
    case ArcaWireFrameType.BulkCommandChunk: {
      if (value.kind !== "array" || value.value.length !== 4) {
        throw createArcaError("InvalidCbor", "Invalid BulkCommandChunk payload");
      }
      const [uploadIdVal, offsetVal, dataVal, doneVal] = value.value;
      const uploadId = wireExpectSafeNumber(uploadIdVal!, "BulkCommandChunk.uploadId");
      const offset = wireExpectSafeNumber(offsetVal!, "BulkCommandChunk.offset");
      if (
        dataVal?.kind !== "bytes" ||
        dataVal.value.byteLength === 0 ||
        dataVal.value.byteLength > MAX_SNAPSHOT_CHUNK_DATA_BYTES ||
        doneVal?.kind !== "bool"
      ) {
        throw createArcaError("InvalidCbor", "Invalid BulkCommandChunk fields");
      }
      return Object.freeze({
        kind: "bulkCommandChunk",
        uploadId,
        offset,
        data: new Uint8Array(dataVal.value),
        done: doneVal.value,
      });
    }
    case ArcaWireFrameType.BulkCommandCommit: {
      if (value.kind !== "array" || value.value.length !== 1) {
        throw createArcaError("InvalidCbor", "Invalid BulkCommandCommit payload");
      }
      return Object.freeze({
        kind: "bulkCommandCommit",
        uploadId: wireExpectSafeNumber(value.value[0]!, "BulkCommandCommit.uploadId"),
      });
    }
    case ArcaWireFrameType.ChangeGroupStart: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 3 &&
          value.value.length !== 4 &&
          value.value.length !== 5)
      ) {
        throw createArcaError("InvalidCbor", "Invalid ChangeGroupStart payload");
      }
      const [groupVal, totalChangesVal, totalBytesVal, precondsVal, opIdVal] =
        value.value;
      const totalChanges = wireExpectSafeNumber(
        totalChangesVal!,
        "ChangeGroupStart.totalChanges",
      );
      const totalBytes = wireExpectSafeNumber(
        totalBytesVal!,
        "ChangeGroupStart.totalBytes",
      );
      if (
        groupVal?.kind !== "bytes" ||
        groupVal.value.byteLength !== 16 ||
        totalChanges < 1 ||
        totalBytes < 1
      ) {
        throw createArcaError("InvalidCbor", "Invalid ChangeGroupStart fields");
      }
      let preconditions: readonly HostPrecondition[] | undefined;
      if (precondsVal !== undefined) {
        if (value.value.length === 5 && precondsVal.kind === "null") {
          preconditions = undefined;
        } else {
          if (
            precondsVal.kind !== "array" ||
            precondsVal.value.length === 0 ||
            precondsVal.value.length > MAX_HOST_PRECONDITIONS
          ) {
            throw createArcaError(
              "InvalidCbor",
              `Invalid ChangeGroupStart.preconditions (must have 1..=${MAX_HOST_PRECONDITIONS} items)`,
            );
          }
          preconditions = Object.freeze(
            precondsVal.value.map((item) => {
              try {
                return decodeHostPreconditionValue(item);
              } catch (err) {
                throw createArcaError(
                  "InvalidCbor",
                  isArcaError(err)
                    ? err.message
                    : "Invalid precondition in ChangeGroupStart",
                );
              }
            }),
          );
        }
      }
      let clientOperationId: string | undefined;
      if (opIdVal !== undefined) {
        if (opIdVal.kind !== "text") {
          throw createArcaError(
            "InvalidCbor",
            "ChangeGroupStart.clientOperationId must be non-null text",
          );
        }
        clientOperationId = wireValidateClientOperationId(opIdVal.value);
      }
      return Object.freeze({
        kind: "changeGroupStart",
        groupIdHex: bytesToLowerHex(groupVal.value),
        totalChanges,
        totalBytes,
        ...(preconditions !== undefined ? { preconditions } : {}),
        ...(clientOperationId !== undefined ? { clientOperationId } : {}),
      });
    }
    case ArcaWireFrameType.ChangeGroupChunk: {
      if (value.kind !== "array" || value.value.length !== 4) {
        throw createArcaError("InvalidCbor", "Invalid ChangeGroupChunk payload");
      }
      const [groupVal, indexVal, changesVal, doneVal] = value.value;
      const index = wireExpectSafeNumber(indexVal!, "ChangeGroupChunk.index");
      if (
        groupVal?.kind !== "bytes" ||
        groupVal.value.byteLength !== 16 ||
        changesVal?.kind !== "array" ||
        changesVal.value.length === 0 ||
        doneVal?.kind !== "bool"
      ) {
        throw createArcaError("InvalidCbor", "Invalid ChangeGroupChunk fields");
      }
      const changes = changesVal.value.map((item) => {
        if (item.kind !== "bytes") {
          throw createArcaError(
            "InvalidCbor",
            "Expected byte string in ChangeGroupChunk.changes",
          );
        }
        return new Uint8Array(item.value);
      });
      return Object.freeze({
        kind: "changeGroupChunk",
        groupIdHex: bytesToLowerHex(groupVal.value),
        index,
        changes: Object.freeze(changes),
        done: doneVal.value,
      });
    }
    case ArcaWireFrameType.ChangeGroupCommit: {
      if (
        value.kind !== "array" ||
        value.value.length !== 1 ||
        value.value[0]?.kind !== "bytes" ||
        value.value[0].value.byteLength !== 16
      ) {
        throw createArcaError("InvalidCbor", "Invalid ChangeGroupCommit payload");
      }
      return Object.freeze({
        kind: "changeGroupCommit",
        groupIdHex: bytesToLowerHex(value.value[0].value),
      });
    }
    case ArcaWireFrameType.CheckpointRequest: {
      if (value.kind !== "array" || value.value.length < 1) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid CheckpointRequest payload",
        );
      }
      const tag = wireExpectSafeNumber(
        value.value[0]!,
        "CheckpointRequest.tag",
      );
      if (tag === 0 && value.value.length === 2) {
        const labelVal = value.value[1]!;
        if (labelVal.kind !== "text") {
          throw createArcaError(
            "InvalidCbor",
            "CheckpointRequest.Create label must be text",
          );
        }
        return Object.freeze({
          kind: "checkpointRequest",
          request: Object.freeze({
            kind: "create",
            label: wireValidateCheckpointLabel(labelVal.value),
          }),
        });
      }
      if (tag === 1 && value.value.length === 1) {
        return Object.freeze({
          kind: "checkpointRequest",
          request: Object.freeze({ kind: "list" }),
        });
      }
      if (tag === 2 && value.value.length === 2) {
        const idVal = value.value[1]!;
        if (idVal.kind !== "bytes" || idVal.value.byteLength !== 16) {
          throw createArcaError(
            "InvalidCbor",
            "CheckpointRequest.Delete checkpoint_id must be 16 bytes",
          );
        }
        return Object.freeze({
          kind: "checkpointRequest",
          request: Object.freeze({
            kind: "delete",
            checkpointIdHex: bytesToLowerHex(idVal.value),
          }),
        });
      }
      throw createArcaError("InvalidCbor", "Invalid CheckpointRequest variant");
    }
    case ArcaWireFrameType.CheckpointResponse: {
      if (value.kind !== "array" || value.value.length < 2) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid CheckpointResponse payload",
        );
      }
      const tag = wireExpectSafeNumber(
        value.value[0]!,
        "CheckpointResponse.tag",
      );
      if (tag === 0 && value.value.length === 2) {
        return Object.freeze({
          kind: "checkpointResponse",
          response: Object.freeze({
            kind: "created",
            checkpoint: wireDecodeCheckpointMetadata(value.value[1]!),
          }),
        });
      }
      if (tag === 1 && value.value.length === 2) {
        const listVal = value.value[1]!;
        if (listVal.kind !== "array") {
          throw createArcaError(
            "InvalidCbor",
            "CheckpointResponse.Listed payload must be an array",
          );
        }
        return Object.freeze({
          kind: "checkpointResponse",
          response: Object.freeze({
            kind: "listed",
            checkpoints: Object.freeze(
              listVal.value.map((item) => wireDecodeCheckpointMetadata(item)),
            ),
          }),
        });
      }
      if (tag === 2 && value.value.length === 3) {
        const [, idVal, deletedVal] = value.value;
        if (
          idVal?.kind !== "bytes" ||
          idVal.value.byteLength !== 16 ||
          deletedVal?.kind !== "bool"
        ) {
          throw createArcaError(
            "InvalidCbor",
            "Invalid CheckpointResponse.Deleted fields",
          );
        }
        return Object.freeze({
          kind: "checkpointResponse",
          response: Object.freeze({
            kind: "deleted",
            checkpointIdHex: bytesToLowerHex(idVal.value),
            deleted: deletedVal.value,
          }),
        });
      }
      throw createArcaError("InvalidCbor", "Invalid CheckpointResponse variant");
    }
    case ArcaWireFrameType.SealFromCheckpointRequest: {
      if (
        value.kind !== "array" ||
        (value.value.length !== 3 && value.value.length !== 4)
      ) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid SealFromCheckpointRequest payload",
        );
      }
      const [ckptVal, succDocVal, succScopeVal, optsVal] = value.value;
      if (
        ckptVal?.kind !== "bytes" ||
        ckptVal.value.byteLength !== 16 ||
        succDocVal?.kind !== "bytes" ||
        succDocVal.value.byteLength !== 16 ||
        succScopeVal?.kind !== "bytes" ||
        succScopeVal.value.byteLength !== 16
      ) {
        throw createArcaError(
          "InvalidCbor",
          "SealFromCheckpointRequest requires 16-byte checkpoint_id, successor_document_id, and successor_scope_id",
        );
      }
      let expectedStateHashHex: string | undefined;
      let expectedCursor: number | undefined;
      let sourceScopeIdHex: string | undefined;
      if (optsVal !== undefined) {
        if (optsVal.kind !== "map" || optsVal.value.length === 0) {
          throw createArcaError(
            "InvalidCbor",
            "SealFromCheckpointRequest options must be a non-empty map",
          );
        }
        const seen = new Set<number>();
        for (const [k, v] of optsVal.value) {
          if (k.kind !== "uint" || k.value > 2n) {
            throw createArcaError(
              "InvalidCbor",
              "SealFromCheckpointRequest options accepts only keys 0, 1, 2",
            );
          }
          const keyNum = Number(k.value);
          if (seen.has(keyNum)) {
            throw createArcaError(
              "InvalidCbor",
              "Duplicate SealFromCheckpointRequest options key",
            );
          }
          seen.add(keyNum);
          if (keyNum === 0) {
            if (v.kind !== "bytes" || v.value.byteLength !== 32) {
              throw createArcaError(
                "InvalidCbor",
                "SealFromCheckpointRequest expectedStateHash must be 32 bytes",
              );
            }
            expectedStateHashHex = bytesToLowerHex(v.value);
          } else if (keyNum === 1) {
            expectedCursor = wireExpectSafeNumber(
              v,
              "SealFromCheckpointRequest.expectedCursor",
            );
          } else {
            if (v.kind !== "bytes" || v.value.byteLength !== 16) {
              throw createArcaError(
                "InvalidCbor",
                "SealFromCheckpointRequest sourceScopeId must be 16 bytes",
              );
            }
            sourceScopeIdHex = bytesToLowerHex(v.value);
          }
        }
      }
      return Object.freeze({
        kind: "sealFromCheckpointRequest",
        checkpointIdHex: bytesToLowerHex(ckptVal.value),
        successorDocumentIdHex: bytesToLowerHex(succDocVal.value),
        successorScopeIdHex: bytesToLowerHex(succScopeVal.value),
        ...(expectedStateHashHex !== undefined ? { expectedStateHashHex } : {}),
        ...(expectedCursor !== undefined ? { expectedCursor } : {}),
        ...(sourceScopeIdHex !== undefined ? { sourceScopeIdHex } : {}),
      });
    }
    case ArcaWireFrameType.UndoMarkResponse: {
      if (value.kind !== "array" || value.value.length !== 8) {
        throw createArcaError("InvalidCbor", "Invalid UndoMarkResponse payload");
      }
      const [
        markIdVal,
        undoDepthVal,
        redoDepthVal,
        changeIdsVal,
        stateHashVal,
        patchesVal,
        canUndoVal,
        canRedoVal,
      ] = value.value;
      if (
        markIdVal?.kind !== "uint" ||
        markIdVal.value > 0xffff_ffff_ffff_ffffn ||
        changeIdsVal?.kind !== "array" ||
        stateHashVal?.kind !== "bytes" ||
        stateHashVal.value.byteLength !== 32 ||
        patchesVal?.kind !== "bytes" ||
        canUndoVal?.kind !== "bool" ||
        canRedoVal?.kind !== "bool"
      ) {
        throw createArcaError("InvalidCbor", "Invalid UndoMarkResponse fields");
      }
      const undoDepth = wireExpectSafeNumber(undoDepthVal!, "UndoMarkResponse.undoDepth");
      const redoDepth = wireExpectSafeNumber(redoDepthVal!, "UndoMarkResponse.redoDepth");
      const changeIdsHex = changeIdsVal.value.map((item) => {
        if (item.kind !== "bytes" || item.value.byteLength !== 32) {
          throw createArcaError(
            "InvalidCbor",
            "Expected 32-byte ChangeId in UndoMarkResponse.changeIds",
          );
        }
        return bytesToLowerHex(item.value);
      });
      return Object.freeze({
        kind: "undoMarkResponse",
        markId: markIdVal.value,
        undoDepth,
        redoDepth,
        changeIdsHex: Object.freeze(changeIdsHex),
        stateHashHex: bytesToLowerHex(stateHashVal.value),
        patchesBytes: new Uint8Array(patchesVal.value),
        canUndo: canUndoVal.value,
        canRedo: canRedoVal.value,
      });
    }
    case ArcaWireFrameType.SuccessorIdMapRequest: {
      if (value.kind !== "null") {
        throw createArcaError(
          "InvalidCbor",
          "SuccessorIdMapRequest payload must be null",
        );
      }
      return Object.freeze({ kind: "successorIdMapRequest" });
    }
    case ArcaWireFrameType.SuccessorIdMapResponse: {
      if (value.kind !== "array" || value.value.length !== 4) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid SuccessorIdMapResponse payload",
        );
      }
      const [hashVal, succDocVal, succScopeVal, mapVal] = value.value;
      if (
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32 ||
        succDocVal?.kind !== "bytes" ||
        succDocVal.value.byteLength !== 16 ||
        succScopeVal?.kind !== "bytes" ||
        succScopeVal.value.byteLength !== 16 ||
        mapVal?.kind !== "bytes"
      ) {
        throw createArcaError(
          "InvalidCbor",
          "Invalid SuccessorIdMapResponse fields",
        );
      }
      return Object.freeze({
        kind: "successorIdMapResponse",
        sealedStateHashHex: bytesToLowerHex(hashVal.value),
        successorDocumentIdHex: bytesToLowerHex(succDocVal.value),
        successorScopeIdHex: bytesToLowerHex(succScopeVal.value),
        mapBytes: new Uint8Array(mapVal.value),
      });
    }
    case ArcaWireFrameType.MultiFeedSubscribe: {
      if (value.kind !== "array" || value.value.length !== 5) {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedSubscribe payload");
      }
      const [afterVal, modeVal, maxVal, expectedLogIdVal, filterVal] = value.value;
      let afterCursor: number | bigint | null = null;
      if (afterVal?.kind === "null") {
        afterCursor = null;
      } else if (afterVal?.kind === "uint") {
        if (afterVal.value <= BigInt(Number.MAX_SAFE_INTEGER)) {
          afterCursor = Number(afterVal.value);
        } else if (afterVal.value <= 0xffff_ffff_ffff_ffffn) {
          afterCursor = afterVal.value;
        } else {
          throw createArcaError("InvalidCbor", "MultiFeedSubscribe.afterCursor exceeds u64");
        }
      } else {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedSubscribe.afterCursor");
      }
      const modeCode = wireExpectSafeNumber(modeVal!, "MultiFeedSubscribe.mode");
      if (modeCode !== 0 && modeCode !== 1) {
        throw createArcaError("InvalidCbor", `Invalid MultiFeedSubscribe.mode ${modeCode}`);
      }
      const maxBatchEvents = wireValidateFeedBatchSize(
        wireExpectSafeNumber(maxVal!, "MultiFeedSubscribe.maxBatchEvents"),
      );
      let expectedLogIdHex: string | null = null;
      if (expectedLogIdVal?.kind === "bytes") {
        if (expectedLogIdVal.value.byteLength !== 16) {
          throw createArcaError("InvalidCbor", "MultiFeedSubscribe.expectedLogId must be 16 bytes");
        }
        expectedLogIdHex = bytesToLowerHex(expectedLogIdVal.value);
      } else if (expectedLogIdVal?.kind !== "null") {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedSubscribe.expectedLogId");
      }
      let documentFilter: readonly string[] | null = null;
      if (filterVal?.kind === "array") {
        if (filterVal.value.length > MAX_MULTI_FEED_DOCUMENT_FILTER) {
          throw createArcaError(
            "InvalidCbor",
            `MultiFeedSubscribe.documentFilter exceeds ${MAX_MULTI_FEED_DOCUMENT_FILTER}`,
          );
        }
        documentFilter = Object.freeze(
          filterVal.value.map((item) => {
            if (item.kind !== "bytes" || item.value.byteLength !== 16) {
              throw createArcaError(
                "InvalidCbor",
                "MultiFeedSubscribe.documentFilter entries must be 16-byte DocumentId",
              );
            }
            return bytesToLowerHex(item.value);
          }),
        );
      } else if (filterVal?.kind !== "null") {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedSubscribe.documentFilter");
      }
      return Object.freeze({
        kind: "multiFeedSubscribe",
        afterCursor,
        mode: modeCode === 0 ? "changes" : "metadata-only",
        maxBatchEvents,
        expectedLogIdHex,
        documentFilter,
      });
    }
    case ArcaWireFrameType.MultiFeedBatch: {
      if (value.kind !== "array" || value.value.length !== 4) {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedBatch payload");
      }
      const [eventsVal, nextCursorVal, caughtUpVal, logIdVal] = value.value;
      if (
        eventsVal?.kind !== "array" ||
        caughtUpVal?.kind !== "bool" ||
        logIdVal?.kind !== "bytes" ||
        logIdVal.value.byteLength !== 16
      ) {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedBatch fields");
      }
      return Object.freeze({
        kind: "multiFeedBatch",
        events: Object.freeze(eventsVal.value.map(wireDecodeMultiFeedEvent)),
        nextCursor: wireExpectSafeNumber(nextCursorVal!, "MultiFeedBatch.nextCursor"),
        caughtUp: caughtUpVal.value,
        logIdHex: bytesToLowerHex(logIdVal.value),
      });
    }
    case ArcaWireFrameType.MultiFeedCursorExpired: {
      if (value.kind !== "array" || value.value.length !== 3) {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedCursorExpired payload");
      }
      const [prunedVal, latestVal, logIdVal] = value.value;
      if (logIdVal?.kind !== "bytes" || logIdVal.value.byteLength !== 16) {
        throw createArcaError("InvalidCbor", "MultiFeedCursorExpired.logId must be 16 bytes");
      }
      return Object.freeze({
        kind: "multiFeedCursorExpired",
        prunedThroughCursor: wireExpectSafeNumber(
          prunedVal!,
          "MultiFeedCursorExpired.prunedThroughCursor",
        ),
        latestCursor: wireExpectSafeNumber(
          latestVal!,
          "MultiFeedCursorExpired.latestCursor",
        ),
        logIdHex: bytesToLowerHex(logIdVal.value),
      });
    }
    case ArcaWireFrameType.MultiFeedUnsubscribe: {
      if (value.kind !== "null") {
        throw createArcaError("InvalidCbor", "MultiFeedUnsubscribe payload must be null");
      }
      return Object.freeze({ kind: "multiFeedUnsubscribe" });
    }
  }
}

function wireEncodeAttribution(attr: ArcaChangeAttribution): CborValue {
  return Cbor.array([
    attr.principalId !== null ? Cbor.text(attr.principalId) : Cbor.null(),
    attr.origin !== null ? Cbor.text(attr.origin) : Cbor.null(),
    attr.actingFor !== null ? Cbor.text(attr.actingFor) : Cbor.null(),
  ]);
}

function wireDecodeAttribution(value: CborValue): ArcaChangeAttribution {
  if (value.kind !== "array" || value.value.length !== 3) {
    throw createArcaError("InvalidCbor", "Invalid ChangeAttribution tuple");
  }
  const [pVal, oVal, aVal] = value.value;
  const parseOptText = (v: CborValue, name: string): string | null => {
    if (v.kind === "null") return null;
    if (v.kind === "text") return v.value;
    throw createArcaError("InvalidCbor", `Invalid ChangeAttribution.${name}`);
  };
  return Object.freeze({
    principalId: parseOptText(pVal!, "principalId"),
    origin: parseOptText(oVal!, "origin"),
    actingFor: parseOptText(aVal!, "actingFor"),
  });
}

function wireEncodeMultiFeedEvent(ev: ArcaMultiFeedEvent): CborValue {
  if (!Number.isSafeInteger(ev.globalCursor) || ev.globalCursor < 0) {
    throw createArcaError("InvalidCbor", "MultiFeedEvent globalCursor must be non-negative safe integer");
  }
  const docBytes = Cbor.bytes(hexToFixedBytes(ev.documentIdHex, 16, "document_id"));
  const scopeBytes = Cbor.bytes(hexToFixedBytes(ev.scopeIdHex, 16, "scope_id"));
  switch (ev.kind) {
    case "change":
      if (!Number.isSafeInteger(ev.actorSequence) || ev.actorSequence < 1) {
        throw createArcaError("InvalidCbor", "MultiFeedEvent.change actorSequence must be >= 1");
      }
      return Cbor.array([
        Cbor.uint(0),
        Cbor.uint(ev.globalCursor),
        docBytes,
        scopeBytes,
        Cbor.uint(ev.ingestCursor),
        Cbor.bytes(hexToFixedBytes(ev.changeIdHex, 32, "change_id")),
        Cbor.bytes(hexToFixedBytes(ev.actorIdHex, 16, "actor_id")),
        Cbor.uint(ev.actorSequence),
        Cbor.bytes(hexToFixedBytes(ev.transactionIdHex, 16, "transaction_id")),
        ev.canonicalBytes !== null ? Cbor.bytes(ev.canonicalBytes) : Cbor.null(),
        wireEncodeAttribution(
          ev.attribution ?? { principalId: null, origin: null, actingFor: null },
        ),
      ]);
    case "scopeSealed":
      return Cbor.array([
        Cbor.uint(1),
        Cbor.uint(ev.globalCursor),
        docBytes,
        scopeBytes,
        Cbor.uint(ev.sealedIngestCursor),
        Cbor.bytes(hexToFixedBytes(ev.successorDocumentIdHex, 16, "successor_document_id")),
        Cbor.bytes(hexToFixedBytes(ev.successorScopeIdHex, 16, "successor_scope_id")),
        ev.sealedStateHashHex !== null
          ? Cbor.bytes(hexToFixedBytes(ev.sealedStateHashHex, 32, "sealed_state_hash"))
          : Cbor.null(),
        Cbor.bool(ev.isCheckpointRestore),
      ]);
    case "scopePurged":
      return Cbor.array([
        Cbor.uint(2),
        Cbor.uint(ev.globalCursor),
        docBytes,
        scopeBytes,
        Cbor.uint(ev.mode === "tombstone" ? 0 : 1),
      ]);
  }
}

function wireDecodeMultiFeedEvent(value: CborValue): ArcaMultiFeedEvent {
  if (value.kind !== "array" || value.value.length < 5) {
    throw createArcaError("InvalidCbor", "Invalid MultiFeedEvent tuple");
  }
  const tag = wireExpectSafeNumber(value.value[0]!, "MultiFeedEvent.tag");
  const globalCursor = wireExpectSafeNumber(value.value[1]!, "MultiFeedEvent.globalCursor");
  const docVal = value.value[2]!;
  const scopeVal = value.value[3]!;
  if (
    docVal.kind !== "bytes" ||
    docVal.value.byteLength !== 16 ||
    scopeVal.kind !== "bytes" ||
    scopeVal.value.byteLength !== 16
  ) {
    throw createArcaError("InvalidCbor", "Invalid MultiFeedEvent document/scope ids");
  }
  const documentIdHex = bytesToLowerHex(docVal.value);
  const scopeIdHex = bytesToLowerHex(scopeVal.value);
  if (tag === 0 && value.value.length === 11) {
    const [, , , , ingestVal, changeVal, actorVal, seqVal, txVal, bytesVal, attrVal] =
      value.value;
    const ingestCursor = wireExpectSafeNumber(ingestVal!, "MultiFeedEvent.ingestCursor");
    const actorSequence = wireExpectSafeNumber(seqVal!, "MultiFeedEvent.actorSequence");
    if (
      actorSequence < 1 ||
      changeVal?.kind !== "bytes" ||
      changeVal.value.byteLength !== 32 ||
      actorVal?.kind !== "bytes" ||
      actorVal.value.byteLength !== 16 ||
      txVal?.kind !== "bytes" ||
      txVal.value.byteLength !== 16
    ) {
      throw createArcaError("InvalidCbor", "Invalid MultiFeedEvent.Change fields");
    }
    let canonicalBytes: Uint8Array | null = null;
    if (bytesVal?.kind === "bytes") {
      canonicalBytes = new Uint8Array(bytesVal.value);
    } else if (bytesVal?.kind !== "null") {
      throw createArcaError("InvalidCbor", "Invalid MultiFeedEvent.Change canonicalBytes");
    }
    const attribution = wireDecodeAttribution(attrVal!);
    const hasAttr =
      attribution.principalId !== null ||
      attribution.origin !== null ||
      attribution.actingFor !== null;
    return Object.freeze({
      kind: "change" as const,
      globalCursor,
      documentIdHex,
      scopeIdHex,
      ingestCursor,
      changeIdHex: bytesToLowerHex(changeVal.value),
      actorIdHex: bytesToLowerHex(actorVal.value),
      actorSequence,
      transactionIdHex: bytesToLowerHex(txVal.value),
      canonicalBytes,
      ...(hasAttr ? { attribution } : {}),
    });
  }
  if (tag === 1 && value.value.length === 9) {
    const [, , , , sealedCurVal, succDocVal, succScopeVal, sealedHashVal, isRestoreVal] =
      value.value;
    if (
      succDocVal?.kind !== "bytes" ||
      succDocVal.value.byteLength !== 16 ||
      succScopeVal?.kind !== "bytes" ||
      succScopeVal.value.byteLength !== 16 ||
      isRestoreVal?.kind !== "bool"
    ) {
      throw createArcaError("InvalidCbor", "Invalid MultiFeedEvent.ScopeSealed fields");
    }
    let sealedStateHashHex: string | null = null;
    if (sealedHashVal?.kind === "bytes") {
      if (sealedHashVal.value.byteLength !== 32) {
        throw createArcaError("InvalidCbor", "Invalid MultiFeedEvent.ScopeSealed hash");
      }
      sealedStateHashHex = bytesToLowerHex(sealedHashVal.value);
    } else if (sealedHashVal?.kind !== "null") {
      throw createArcaError("InvalidCbor", "Invalid MultiFeedEvent.ScopeSealed hash");
    }
    return Object.freeze({
      kind: "scopeSealed" as const,
      globalCursor,
      documentIdHex,
      scopeIdHex,
      sealedIngestCursor: wireExpectSafeNumber(
        sealedCurVal!,
        "MultiFeedEvent.sealedIngestCursor",
      ),
      successorDocumentIdHex: bytesToLowerHex(succDocVal.value),
      successorScopeIdHex: bytesToLowerHex(succScopeVal.value),
      sealedStateHashHex,
      isCheckpointRestore: isRestoreVal.value,
    });
  }
  if (tag === 2 && value.value.length === 5) {
    const modeCode = wireExpectSafeNumber(value.value[4]!, "MultiFeedEvent.purgeMode");
    if (modeCode !== 0 && modeCode !== 1) {
      throw createArcaError("InvalidCbor", `Invalid MultiFeedEvent.purgeMode ${modeCode}`);
    }
    return Object.freeze({
      kind: "scopePurged" as const,
      globalCursor,
      documentIdHex,
      scopeIdHex,
      mode: modeCode === 0 ? "tombstone" : "hard-delete",
    });
  }
  throw createArcaError("InvalidCbor", `Invalid MultiFeedEvent variant ${tag}`);
}

function wireEncodeCheckpointMetadata(meta: ArcaCheckpointMetadata): CborValue {
  if (
    !Number.isSafeInteger(meta.snapshotGeneration) ||
    meta.snapshotGeneration < 0
  ) {
    throw createArcaError(
      "InvalidCbor",
      "CheckpointMetadata snapshotGeneration must be a non-negative safe integer",
    );
  }
  if (!Number.isSafeInteger(meta.ingestCursor) || meta.ingestCursor < 0) {
    throw createArcaError(
      "InvalidCbor",
      "CheckpointMetadata ingestCursor must be a non-negative safe integer",
    );
  }
  if (
    !Number.isSafeInteger(meta.createdAtUnixSecs) ||
    meta.createdAtUnixSecs < 0
  ) {
    throw createArcaError(
      "InvalidCbor",
      "CheckpointMetadata createdAtUnixSecs must be a non-negative safe integer",
    );
  }
  return Cbor.array([
    Cbor.bytes(hexToFixedBytes(meta.checkpointIdHex, 16, "checkpoint_id")),
    Cbor.uint(meta.snapshotGeneration),
    Cbor.bytes(hexToFixedBytes(meta.stateHashHex, 32, "state_hash")),
    Cbor.uint(meta.ingestCursor),
    Cbor.text(wireValidateCheckpointLabel(meta.label)),
    meta.createdBy !== null ? Cbor.text(meta.createdBy) : Cbor.null(),
    Cbor.uint(meta.createdAtUnixSecs),
  ]);
}

function wireDecodeCheckpointMetadata(value: CborValue): ArcaCheckpointMetadata {
  if (value.kind !== "array" || value.value.length !== 7) {
    throw createArcaError("InvalidCbor", "Invalid CheckpointMetadata tuple");
  }
  const [
    idVal,
    genVal,
    hashVal,
    cursorVal,
    labelVal,
    createdByVal,
    createdAtVal,
  ] = value.value;
  if (
    idVal?.kind !== "bytes" ||
    idVal.value.byteLength !== 16 ||
    hashVal?.kind !== "bytes" ||
    hashVal.value.byteLength !== 32 ||
    labelVal?.kind !== "text"
  ) {
    throw createArcaError("InvalidCbor", "Invalid CheckpointMetadata fields");
  }
  let createdBy: string | null = null;
  if (createdByVal?.kind === "text") {
    createdBy = createdByVal.value;
  } else if (createdByVal?.kind !== "null") {
    throw createArcaError(
      "InvalidCbor",
      "CheckpointMetadata.createdBy must be text or null",
    );
  }
  return Object.freeze({
    checkpointIdHex: bytesToLowerHex(idVal.value),
    snapshotGeneration: wireExpectSafeNumber(
      genVal!,
      "CheckpointMetadata.snapshotGeneration",
    ),
    stateHashHex: bytesToLowerHex(hashVal.value),
    ingestCursor: wireExpectSafeNumber(
      cursorVal!,
      "CheckpointMetadata.ingestCursor",
    ),
    label: wireValidateCheckpointLabel(labelVal.value),
    createdBy,
    createdAtUnixSecs: wireExpectSafeNumber(
      createdAtVal!,
      "CheckpointMetadata.createdAtUnixSecs",
    ),
  });
}

function wireDecodeVersionArray(
  value: CborValue,
  allowEmpty: boolean,
  label: string,
): readonly number[] {
  if (value.kind !== "array") {
    throw createArcaError("InvalidCbor", `Expected array for ${label}`);
  }
  const versions = value.value.map((item) => {
    if (item.kind !== "uint" || item.value > 0xffffn) {
      throw createArcaError("InvalidCbor", `Expected uint16 in ${label}`);
    }
    return Number(item.value);
  });
  wireValidateCanonicalVersions(versions, allowEmpty, label);
  return Object.freeze(versions);
}

function wireRequireField(
  fields: ReadonlyMap<string, CborValue>,
  key: string,
): CborValue {
  const v = fields.get(key);
  if (!v) {
    throw createArcaError("InvalidCbor", `Missing WireFrame field ${key}`);
  }
  return v;
}

function wireRequireUint(
  fields: ReadonlyMap<string, CborValue>,
  key: string,
): number {
  const v = wireRequireField(fields, key);
  if (v.kind !== "uint" || v.value > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw createArcaError("InvalidCbor", `Expected uint for WireFrame.${key}`);
  }
  return Number(v.value);
}

function wireRequireFixedBytes(
  fields: ReadonlyMap<string, CborValue>,
  key: string,
  expectedLength: number,
): Uint8Array {
  const v = wireRequireField(fields, key);
  if (v.kind !== "bytes" || v.value.byteLength !== expectedLength) {
    throw createArcaError(
      "InvalidCbor",
      `Expected ${expectedLength}-byte string for WireFrame.${key}`,
    );
  }
  return v.value;
}
