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
  decodeDocumentSealValue,
  decodePredecessorLinkValue,
  encodeDocumentSealValue,
  encodePredecessorLinkValue,
  type ArcaDocumentSeal,
  type ArcaPredecessorLink,
  type ArcaScopeLineage,
} from "./reapply_plan";

export type {
  ArcaDocumentSeal,
  ArcaPredecessorLink,
  ArcaScopeLineage,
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
}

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
const MAX_ROOM_TICKET_JWT_BYTES = 8192;
const COMPACT_JWT_PATTERN =
  /^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/;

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
    };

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
  | { readonly kind: "registryKeys" };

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
    };

/**
 * A relay Nack received over the wire (SPEC-007 Nack fields; ADR-0022
 * decision 7). Its `code` is the Nack code, and `nack` carries the structured
 * fields, including `requiredOfficialRegistrySha256Hex` for a
 * `ComponentRegistryMismatch` and `requiredStateProfiles` for an
 * `UnsupportedStateProfile`.
 */
export interface ArcaRelayNackError extends ArcaError {
  readonly nack: Extract<ArcaWireFramePayload, { kind: "nack" }>;
}

export function createRelayNackError(
  nack: Extract<ArcaWireFramePayload, { kind: "nack" }>,
  prefix = "Relay rejected request",
): ArcaRelayNackError {
  return Object.freeze({
    code: nack.code,
    message: `${prefix}: ${nack.code}: ${nack.diagnostic}`,
    nack,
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
}): ArcaWireFrame {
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
}): ArcaWireFrame {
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
  readonly scopeIdHex: string;
  readonly requestId?: number | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.Ping,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId ?? null,
    payload: Object.freeze({ kind: "ping" }),
    checksum: null,
  });
}

export function createPongFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId?: number | null;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.Pong,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId ?? null,
    payload: Object.freeze({ kind: "pong" }),
    checksum: null,
  });
}

export function createCloseFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.Close,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: null,
    payload: Object.freeze({ kind: "close" }),
    checksum: null,
  });
}

export function createClientOpenFrame(params: {
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly maxFrameBytes?: number;
  readonly presence?: boolean;
}): ArcaWireFrame {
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

export function createSealRequestFrame(params: {
  readonly sessionIdHex: string;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly requestId: number;
  readonly successorDocumentIdHex: string;
  readonly successorScopeIdHex: string;
}): ArcaWireFrame {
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
}): ArcaWireFrame {
  return Object.freeze({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ScopeLineage,
    sessionIdHex: params.sessionIdHex.toLowerCase(),
    documentIdHex: params.documentIdHex.toLowerCase(),
    scopeIdHex: params.scopeIdHex.toLowerCase(),
    requestId: params.requestId ?? null,
    payload: Object.freeze({
      kind: "scopeLineage",
      predecessor:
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
            }),
      seal:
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
            }),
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
    case "clientHello":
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
      return Cbor.array([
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
      ]);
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
      return Cbor.array([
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
      ]);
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
    case "clientOpen":
      return Cbor.array([
        Cbor.uint(payload.maxFrameBytes),
        Cbor.bool(payload.presence),
      ]);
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
      }
    case "readResponse":
      return Cbor.array([
        Cbor.bytes(hexToFixedBytes(payload.stateHashHex, 32, "state_hash")),
        Cbor.bytes(payload.viewBytes),
      ]);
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
    case "sealRequest":
      return Cbor.array([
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
      ]);
    case "lineageRequest":
      return Cbor.null();
    case "scopeLineage":
      return Cbor.array([
        payload.predecessor !== null
          ? encodePredecessorLinkValue(payload.predecessor)
          : Cbor.null(),
        payload.seal !== null
          ? encodeDocumentSealValue(payload.seal)
          : Cbor.null(),
      ]);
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
    value === ArcaWireFrameType.PlanReapplyResponse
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
      if (value.kind !== "array" || value.value.length !== 7) {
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
      ] = value.value;
      if (presVal?.kind !== "bool") {
        throw createArcaError("InvalidCbor", "Invalid ClientHello header");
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
      });
    }
    case ArcaWireFrameType.ServerHello: {
      if (value.kind !== "array" || value.value.length !== 8) {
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
      if (value.kind !== "array") {
        throw createArcaError("InvalidCbor", "Invalid ChangeBatch payload");
      }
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
      if (value.kind !== "array" || value.value.length !== 2) {
        throw createArcaError("InvalidCbor", "Invalid ClientOpen payload");
      }
      const [maxBytesVal, presVal] = value.value;
      if (presVal?.kind !== "bool") {
        throw createArcaError("InvalidCbor", "Invalid ClientOpen presence");
      }
      return Object.freeze({
        kind: "clientOpen",
        maxFrameBytes: wireExpectSafeNumber(
          maxBytesVal!,
          "ClientOpen.maxFrameBytes",
        ),
        presence: presVal.value,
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
      throw createArcaError("InvalidCbor", "Invalid ReadRequest variant");
    }
    case ArcaWireFrameType.ReadResponse: {
      if (value.kind !== "array" || value.value.length !== 2) {
        throw createArcaError("InvalidCbor", "Invalid ReadResponse payload");
      }
      const [hashVal, viewVal] = value.value;
      if (
        hashVal?.kind !== "bytes" ||
        hashVal.value.byteLength !== 32 ||
        viewVal?.kind !== "bytes"
      ) {
        throw createArcaError("InvalidCbor", "Invalid ReadResponse fields");
      }
      return Object.freeze({
        kind: "readResponse",
        stateHashHex: bytesToLowerHex(hashVal.value),
        viewBytes: new Uint8Array(viewVal.value),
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
      if (value.kind !== "array" || value.value.length !== 2) {
        throw createArcaError("InvalidCbor", "Invalid SealRequest payload");
      }
      const [succDocVal, succScopeVal] = value.value;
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
      return Object.freeze({
        kind: "sealRequest",
        successorDocumentIdHex: bytesToLowerHex(succDocVal.value),
        successorScopeIdHex: bytesToLowerHex(succScopeVal.value),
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
      if (value.kind !== "array" || value.value.length !== 2) {
        throw createArcaError("InvalidCbor", "Invalid ScopeLineage payload");
      }
      const [predVal, sealVal] = value.value;
      try {
        const predecessor =
          predVal?.kind === "null"
            ? null
            : decodePredecessorLinkValue(predVal!);
        const seal =
          sealVal?.kind === "null" ? null : decodeDocumentSealValue(sealVal!);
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
  }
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
