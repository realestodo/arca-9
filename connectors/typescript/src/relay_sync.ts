import { recordPeerPresence } from "./presence";
import {
  createArcaError,
  hexToFixedBytes,
  isArcaError,
  randomNonZeroId16Hex,
  sha256Hex,
  wasStableConnection,
} from "./core_types";
import {
  ArcaDeviceActorLeaseManager,
  deviceActor_markAmbiguousBeforeSend,
  type ArcaDeviceActorLease,
  type ArcaDeviceActorOptions,
} from "./device_actor";
import { ArcaDocumentSession, type ArcaPatchStreamEvent } from "./document_session";
import {
  MAX_HOST_PRECONDITIONS,
  extractAtomicGroupExtension,
  type HostPrecondition,
} from "./host_command";
import {
  decodeDocumentView,
  decodeReadBatchView,
  decodeSubtreeView,
  encodeDocumentReadQuery,
  encodeReadBatchQuery,
  encodeReadQuery,
  encodeSubtreeReadQuery,
  type DocumentReadOptions,
  type DocumentView,
  type ReadQuery,
  type ReadQuerySingle,
  type SubtreeReadOptions,
  type SubtreeView,
} from "./read_surface";
import {
  decodeSuccessorIdMap,
  decodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  type ArcaSuccessorIdMap,
  type ArcaSuccessorReapplyPlan,
} from "./reapply_plan";
import {
  ArcaArtifactKind,
  ArcaWireFrameType,
  ARCANINE_ROOM_TICKET_PERMISSIONS,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_CHECKPOINT_LABEL_BYTES,
  MAX_CLIENT_DEVICE_ID_BYTES,
  MAX_CLIENT_OPERATION_ID_BYTES,
  MAX_FEED_BATCH_CHANGES,
  MAX_MULTI_FEED_DOCUMENT_FILTER,
  MAX_READ_STREAM_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_FRAME_TAGS,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createBulkCommandChunkFrame,
  createBulkCommandCommitFrame,
  createBulkCommandStartFrame,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createChangeGroupChunkFrame,
  createChangeGroupCommitFrame,
  createChangeGroupStartFrame,
  createCheckpointCreateFrame,
  createCheckpointDeleteFrame,
  createCheckpointListFrame,
  createCheckpointResponseFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandCreateUndoMarkFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createCommandUndoToMarkFrame,
  createConditionalChangeBatchFrame,
  createFeedBatchFrame,
  createFeedCursorExpiredFrame,
  createFeedSubscribeFrame,
  createFeedUnsubscribeFrame,
  createLineageRequestFrame,
  createMultiFeedBatchFrame,
  createMultiFeedCursorExpiredFrame,
  createMultiFeedSubscribeFrame,
  createMultiFeedUnsubscribeFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadAsOfCheckpointFrame,
  createReadBudgetReportFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createReadStreamChunkFrame,
  createReadStreamStartFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealFromCheckpointRequestFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createSuccessorIdMapRequestFrame,
  createSuccessorIdMapResponseFrame,
  createUndoMarkResponseFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  deriveServiceWriterActorId,
  encodeWireFrame,
  extractBinaryFrameData,
  extractTicketAttribution,
  extractTicketSubject,
  isArcaRoomTicketPermission,
  isStateProfileIdentifier,
  isTransientNackCode,
  parsePreconditionFailedDiagnostic,
  parseRoomLeaseHeldDiagnostic,
  validateArcaRoomTicketPermissions,
  validateServerHello,
  type ArcaActorMaxEntry,
  type ArcaCatchUpMode,
  type ArcaChangeAttribution,
  type ArcaCheckpointDeleteResult,
  type ArcaCheckpointMetadata,
  type ArcaCheckpointRequest,
  type ArcaCheckpointResponse,
  type ArcaCommandRequest,
  type ArcaDocumentSeal,
  type ArcaFeedBatch,
  type ArcaFeedCursorExpired,
  type ArcaFeedEntry,
  type ArcaFeedMode,
  type ArcaFeedSubscribeOptions,
  type ArcaFeedSubscribeResult,
  type ArcaMultiFeedBatch,
  type ArcaMultiFeedCursorExpired,
  type ArcaMultiFeedEvent,
  type ArcaPlanReapplyRequest,
  type ArcaPreconditionFailureDetail,
  type ArcaPredecessorLink,
  type ArcaPurgeMode,
  type ArcaReadOutcome,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRetryScheduler,
  type ArcaRoomTicketClaims,
  type ArcaRoomTicketPermission,
  type ArcaRoomTicketProvider,
  type ArcaScopeLineage,
  type ArcaSealFromCheckpointOptions,
  type ArcaSealPreconditions,
  type ArcaThinActorMode,
  type ArcaTicketAttribution,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
} from "./wire_frames";
import {
  classifyArcaReconnectNack,
  computeArcaReconnectDelayMs,
  normalizeArcaReconnectPolicy,
  type ArcaRelayReconnectPolicy,
  type ArcaResolvedReconnectPolicy,
} from "./relay_reconnect";

export {
  ArcaArtifactKind,
  ArcaWireFrameType,
  ARCANINE_ROOM_TICKET_PERMISSIONS,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_CHECKPOINT_LABEL_BYTES,
  MAX_CLIENT_DEVICE_ID_BYTES,
  MAX_CLIENT_OPERATION_ID_BYTES,
  MAX_FEED_BATCH_CHANGES,
  MAX_MULTI_FEED_DOCUMENT_FILTER,
  MAX_READ_STREAM_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_FRAME_TAGS,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createBulkCommandChunkFrame,
  createBulkCommandCommitFrame,
  createBulkCommandStartFrame,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createChangeGroupChunkFrame,
  createChangeGroupCommitFrame,
  createChangeGroupStartFrame,
  createCheckpointCreateFrame,
  createCheckpointDeleteFrame,
  createCheckpointListFrame,
  createCheckpointResponseFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandCreateUndoMarkFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createCommandUndoToMarkFrame,
  createConditionalChangeBatchFrame,
  createFeedBatchFrame,
  createFeedCursorExpiredFrame,
  createFeedSubscribeFrame,
  createFeedUnsubscribeFrame,
  createLineageRequestFrame,
  createMultiFeedBatchFrame,
  createMultiFeedCursorExpiredFrame,
  createMultiFeedSubscribeFrame,
  createMultiFeedUnsubscribeFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadAsOfCheckpointFrame,
  createReadBudgetReportFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createReadStreamChunkFrame,
  createReadStreamStartFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealFromCheckpointRequestFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createSuccessorIdMapRequestFrame,
  createSuccessorIdMapResponseFrame,
  createUndoMarkResponseFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  deriveServiceWriterActorId,
  encodeWireFrame,
  extractBinaryFrameData,
  extractTicketAttribution,
  extractTicketSubject,
  isArcaRoomTicketPermission,
  isStateProfileIdentifier,
  isTransientNackCode,
  parsePreconditionFailedDiagnostic,
  parseRoomLeaseHeldDiagnostic,
  validateArcaRoomTicketPermissions,
  validateServerHello,
  type ArcaActorMaxEntry,
  type ArcaCatchUpMode,
  type ArcaChangeAttribution,
  type ArcaCheckpointDeleteResult,
  type ArcaCheckpointMetadata,
  type ArcaCheckpointRequest,
  type ArcaCheckpointResponse,
  type ArcaCommandRequest,
  type ArcaDocumentSeal,
  type ArcaFeedBatch,
  type ArcaFeedCursorExpired,
  type ArcaFeedEntry,
  type ArcaFeedMode,
  type ArcaFeedSubscribeOptions,
  type ArcaFeedSubscribeResult,
  type ArcaMultiFeedBatch,
  type ArcaMultiFeedCursorExpired,
  type ArcaMultiFeedEvent,
  type ArcaPlanReapplyRequest,
  type ArcaPreconditionFailureDetail,
  type ArcaPredecessorLink,
  type ArcaPurgeMode,
  type ArcaReadOutcome,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRetryScheduler,
  type ArcaRoomTicketClaims,
  type ArcaRoomTicketPermission,
  type ArcaRoomTicketProvider,
  type ArcaScopeLineage,
  type ArcaSealFromCheckpointOptions,
  type ArcaSealPreconditions,
  type ArcaSuccessorIdMap,
  type ArcaThinActorMode,
  type ArcaTicketAttribution,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
  type ArcaRelayReconnectPolicy,
};

/** A pause this long while typing sends the unfinished word (`typingDelivery: "word"`). */
const TYPING_PAUSE_MS = 400;
/** Typed text never waits longer than this, even when no word ends. */
const TYPING_MAX_WAIT_MS = 1000;
const DEFAULT_TRANSIENT_RETRY_BASE_DELAY_MS = 100;
const DEFAULT_TRANSIENT_RETRY_MAX_DELAY_MS = 5000;
const DEFAULT_MAX_ACKED_CHANGE_IDS = 1024;
const DEFAULT_MAX_TOKEN_REFRESH_ATTEMPTS = 3;
const MAX_SNAPSHOT_BYTES = 64 * 1024 * 1024; // SPEC-002 §15
const RELAY_ATOMIC_GROUP_MAX_BYTES = 16 * 1024 * 1024;
const RELAY_ATOMIC_GROUP_MAX_CHANGES = 65_536;
const RELAY_ATOMIC_GROUP_MAX_CHUNKS = 256;
const RELAY_ATOMIC_GROUP_TIMEOUT_MS = 5000;
const MAX_INBOUND_ATOMIC_GROUPS = 32;
const MAX_INBOUND_ATOMIC_GROUP_TOTAL_BYTES = 32 * 1024 * 1024;
const RELAY_SYNC_TEXT_ENCODER = new TextEncoder();

function resolveGroupIdForChanges(changes: readonly Uint8Array[]): string {
  let sharedGroupId: string | null = null;
  for (const change of changes) {
    const ext = extractAtomicGroupExtension(change);
    if (ext === null) {
      return randomNonZeroId16Hex();
    }
    if (sharedGroupId === null) {
      sharedGroupId = ext.groupIdHex;
    } else if (sharedGroupId !== ext.groupIdHex) {
      return randomNonZeroId16Hex();
    }
  }
  return sharedGroupId ?? randomNonZeroId16Hex();
}

function validateRelayDeviceId(deviceId: string): string {
  const bytes = RELAY_SYNC_TEXT_ENCODER.encode(deviceId);
  if (bytes.byteLength < 1 || bytes.byteLength > MAX_CLIENT_DEVICE_ID_BYTES) {
    throw createArcaError(
      "InvalidCbor",
      `ArcaRelaySyncSession deviceId must be 1..=${MAX_CLIENT_DEVICE_ID_BYTES} UTF-8 bytes`,
    );
  }
  return deviceId;
}

export interface ArcaRelayAckResult {
  readonly durableIdsHex: readonly string[];
  readonly existingIdsHex: readonly string[];
}

export interface ArcaRelaySuccessorIdMapOutcome {
  readonly sealedStateHashHex: string;
  readonly successorDocumentIdHex: string | null;
  readonly successorScopeIdHex: string | null;
  readonly mapBytes: Uint8Array;
  readonly successorIdMap: ArcaSuccessorIdMap;
}

interface RelayActiveReadStream {
  readonly stateHashHex: string;
  readonly totalBytes: number;
  readonly viewSha256Hex: string;
  readonly ingestCursor?: number;
  readonly logIdHex?: string;
  readonly globalFeedCursor?: number;
  readonly buffer: Uint8Array;
  receivedBytes: number;
}

interface RelayInboundAtomicGroupBuffer {
  readonly key: string;
  readonly actorIdHex: string;
  readonly groupIdHex: string;
  readonly count: number;
  readonly chunksByIndex: Map<number, Uint8Array>;
  totalBytes: number;
  timer: ReturnType<typeof setTimeout> | null;
}

function defaultRetryScheduler(retry: () => void, delayMs: number): () => void {
  const handle = setTimeout(retry, delayMs);
  return () => clearTimeout(handle);
}

/**
 * Codes of an `ArcaError` thrown by a ticket function that end automatic reconnection: the set `ArcaThinClient`
 * treats as terminal (`thin_client.ts`, `TERMINAL_THIN_RECONNECT_ERROR_CODES`). Any other thrown value, including
 * an `ArcaError` with another code, is retried with the reconnect backoff. This set mirrors
 * `TERMINAL_THIN_RECONNECT_ERROR_CODES` in `thin_client.ts`; both must change together.
 */
const TERMINAL_TICKET_ERROR_CODES: ReadonlySet<string> = new Set([
  "Forbidden",
  "PermissionDenied",
  "PolicyRefused",
  "DocumentSealed",
  "InvalidRoomTicket",
  "UnsupportedVersion",
  "UnsupportedStateProfile",
  "RegistryMismatch",
  "InvalidFrame",
  "InvalidCbor",
  "DocumentScopeMismatch",
  "SessionMismatch",
  "SlowConsumer",
  "LimitExceeded",
  "Unauthorized",
  "UnexpectedFrame",
  "ProtocolError",
]);

export interface ArcaRelaySyncSnapshot {
  readonly status: ArcaRelayConnectionStatus;
  readonly localStateHashHex: string | null;
  readonly serverStateHashHex: string | null;
  readonly ackedChangeIdsHex: readonly string[];
  readonly inFlightRequestCount: number;
  readonly receivedFanoutBatches: number;
  readonly peerPresence: Readonly<Record<string, Uint8Array>>;
  readonly lastError: string | null;
  readonly lastTerminalNack: ArcaRelayNackError | null;
  readonly lineage: ArcaScopeLineage | null;
  readonly lastRejectedChanges: readonly Uint8Array[];
  /**
   * Number of times the session returned to "connected" after a lost connection, an automatic reconnect
   * attempt, `refreshAndReconnect()` or a mid-session `TokenExpired` ticket refresh. A host `connect()`
   * is not counted.
   */
  readonly reconnectCount: number;
  /** True while the status is "connecting" because of a reconnect (backoff wait or attempt in flight). */
  readonly isReconnecting: boolean;
  /** 1-based number of the reconnect attempt that is waiting or in flight; 0 when not reconnecting. */
  readonly reconnectAttempt: number;
  /**
   * Relay-assigned exclusive embedded actor slot (`ServerHello` optional 9th element) when the
   * session requested one via `deviceId`, or `null` when none is assigned.
   */
  readonly assignedActorIdHex: string | null;
}

interface RelayActiveFeedSubscription {
  readonly subscribeRequestId: number;
  readonly onBatch: (batch: ArcaFeedBatch) => void;
  readonly onCursorExpired?: (expired: ArcaFeedCursorExpired) => void;
  readonly onLineage?: (lineage: ArcaScopeLineage) => void;
  caughtUp: boolean;
}

type RelayPendingControlRequest =
  | {
      readonly kind: "lineage";
      readonly resolve: (lineage: ArcaScopeLineage) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "planReapply";
      readonly resolve: (result: {
        readonly plan: ArcaSuccessorReapplyPlan;
        readonly planBytes: Uint8Array;
      }) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "ack";
      readonly resolve: (result: ArcaRelayAckResult) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "successorIdMap";
      readonly resolve: (outcome: ArcaRelaySuccessorIdMapOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "read";
      readonly resolve: (outcome: ArcaReadOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "feedSubscribe";
      readonly subscription: RelayActiveFeedSubscription;
      readonly resolve: (result: ArcaFeedSubscribeResult) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "feedUnsubscribe";
      readonly unsubscribeRequestId: number;
      readonly resolve: () => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "checkpointCreate";
      readonly resolve: (checkpoint: ArcaCheckpointMetadata) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "checkpointList";
      readonly resolve: (checkpoints: ArcaCheckpointMetadata[]) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "checkpointDelete";
      readonly resolve: (result: ArcaCheckpointDeleteResult) => void;
      readonly reject: (error: unknown) => void;
    };

export interface ArcaResyncResult {
  readonly snapshot: ArcaRelaySyncSnapshot;
  readonly rejectedChanges: readonly Uint8Array[];
}

export interface ArcaRelayConnectOptions {
  /** Optional per-connect JWT room ticket override (static string or sync/async provider). */
  readonly ticket?: ArcaRoomTicketProvider;
  /**
   * Maximum time in ms to automatically retry initial `connect()` when the relay answers
   * `BlockingCapacityExhausted` with `reason=room_lease_held; retry_after_ms=...` (`0.1.0-alpha.5` Item 2).
   * Defaults to `30_000` ms (pass `0` to disable automatic room-lease retry).
   */
  readonly roomLeaseRetryDeadlineMs?: number;
}

export interface ArcaRelayRefreshOptions {
  /** Optional replacement JWT room ticket (static string or sync/async provider) used from now on. */
  readonly ticket?: ArcaRoomTicketProvider;
}

/**
 * When typed text leaves this replica. Local commits are immediate in both modes.
 *
 * - `"word"`: consecutive typing is sent together when a word ends (whitespace, punctuation or a
 *   symbol), after a 400 ms pause, or 1 s after the first unsent edit, whichever comes first.
 * - `"letter"`: every edit is sent as soon as it is committed. Peers see each letter, at the cost of
 *   one relay request and one provider transaction per keystroke.
 *
 * Any edit other than typing or deleting text is sent at once in both modes, after the text typed
 * before it.
 */
export type ArcaTypingDelivery = "word" | "letter";

export interface ArcaRelaySyncSessionOptions {
  readonly sessionIdHex: string;
  readonly documentIdHex?: string;
  readonly scopeIdHex?: string;
  readonly document: ArcaDocumentSession;
  readonly webSocketFactory?: WebSocketFactory;
  /** Optional JWT room ticket (static string or sync/async provider called on connect/reconnect). */
  readonly ticket?: ArcaRoomTicketProvider;
  /** Maximum consecutive `TokenExpired` refreshes without a connection that lasts 10 s, when `ticket` is a function (default: 3). */
  readonly maxTokenRefreshAttempts?: number;
  /** Schedules resubmission after a transient Nack and automatic reconnect attempts; defaults to `setTimeout`. */
  readonly retryScheduler?: ArcaRetryScheduler;
  /** First resubmission delay after a transient Nack; it doubles per repeat. */
  readonly transientRetryBaseDelayMs?: number;
  /** Upper bound of the resubmission delay. */
  readonly transientRetryMaxDelayMs?: number;
  /** Maximum encoded WireFrame byte length advertised in ClientHello. */
  readonly maxFrameBytes?: number;
  /** Maximum retained durable/existing ChangeId entries in `ackedChangeIdsHex` (FIFO). */
  readonly maxAckedChangeIds?: number;
  /**
   * Reconnect automatically, with exponential backoff and jitter, after the socket errors or closes, the relay
   * sends `Close` or `SlowConsumer`, or a reconnect attempt fails (default: false). Only a connect run that
   * reached "connected" at least once reconnects. `disconnect()`, `dispose()`, a status of "diverged" and
   * terminal refusals (`Forbidden`, `Unauthorized`, `DocumentSealed`, unsupported state profile or registry,
   * an `ArcaError` with a terminal code thrown by a ticket function, a static ticket refused with `TokenExpired`) stop it. When `ticket` is a
   * function it is called for every attempt.
   */
  readonly autoReconnect?: boolean;
  /** Backoff and jitter of automatic reconnection; ignored unless `autoReconnect` is true. */
  readonly reconnectPolicy?: ArcaRelayReconnectPolicy;
  /** Random source in [0, 1) used for jitter; defaults to `Math.random`. Tests inject a fixed function. */
  readonly random?: () => number;
  /**
   * Optional device-level `ActorId` reuse configuration (`ADR-0029` Addition C).
   * Enforces the fail-closed three-part zero-`ActorFork` invariant (exclusive device lock,
   * clean non-ambiguous persisted marker, and initial relay catch-up prior to first local edit).
   */
  readonly deviceActor?: ArcaDeviceActorOptions | ArcaDeviceActorLeaseManager;
  /**
   * Optional relay-managed embedded device identifier (`1..=128` UTF-8 bytes) sent in `ClientHello`
   * options (`{ 0: deviceId }`). When supplied (and no client-side exclusive `deviceActor` lock is
   * active), the relay assigns an exclusive per-`(doc, scope, ticket.sub, deviceId)` actor slot in
   * `ServerHello`, installed after catch-up completes with zero pending outbound changes so
   * non-browser / server-side embedded writers reuse actors across reconnects with zero `ActorFork`.
   */
  readonly deviceId?: string;
  /** Advisory inbound `arcanine.atomic-group.v1` flush timeout in ms (default: 5000). */
  readonly atomicGroupFlushTimeoutMs?: number;
  /** Optional initial connect retry budget in ms on `reason=room_lease_held;` (`0.1.0-alpha.5` Item 2). */
  readonly roomLeaseRetryDeadlineMs?: number;
  /** When typed text is sent to the relay (default: `"word"`). See {@link ArcaTypingDelivery}. */
  readonly typingDelivery?: ArcaTypingDelivery;
}

interface TypingHold {
  /** Time (ms since the epoch) at which the held text must be sent. */
  readonly deadline: number;
  timer: ReturnType<typeof setTimeout>;
  readonly stopWatchingPage: () => void;
  /** True once an asynchronous device-lease store has recorded that this text may have been sent. */
  leasePersisted: boolean;
}

const WORD_END = /[\s\p{P}\p{S}]/u;

/** True for a commit that only types or deletes text and does not end a word. */
function isUnfinishedTyping(event: ArcaPatchStreamEvent): boolean {
  if (event.source !== "local" && event.source !== "transaction") {
    return false;
  }
  let editsText = false;
  for (const patch of event.patches) {
    switch (patch.kind) {
      case "TextInserted":
        if (patch.text === undefined || WORD_END.test(patch.text)) {
          return false;
        }
        editsText = true;
        break;
      case "TextDeleted":
        editsText = true;
        break;
      case "MarksChanged":
        // Typing with an active mark also reports the marks of the new text.
        break;
      default:
        return false;
    }
  }
  return editsText;
}

/** Calls `listener` when a browser hides or closes the page; does nothing outside a browser page. */
function onPageHidden(listener: () => void): () => void {
  if (typeof document === "undefined" || typeof window === "undefined") {
    return () => {};
  }
  const onVisibilityChange = (): void => {
    if (document.visibilityState === "hidden") {
      listener();
    }
  };
  document.addEventListener("visibilitychange", onVisibilityChange);
  window.addEventListener("pagehide", listener);
  return () => {
    document.removeEventListener("visibilitychange", onVisibilityChange);
    window.removeEventListener("pagehide", listener);
  };
}

interface ActiveCatchUpState {
  readonly requestId: number;
  readonly mode: ArcaCatchUpMode;
  readonly isResync: boolean;
  snapshotStart: Extract<ArcaWireFramePayload, { kind: "snapshotStart" }> | null;
  snapshotBuffer: Uint8Array | null;
  snapshotOffset: number;
  snapshotComplete: boolean;
  catchUpBatchStarted: boolean;
  readonly catchUpChanges: Uint8Array[];
  readonly bufferedFanout: (readonly Uint8Array[])[];
  readonly onSnapshotReplaced?: () => void;
  readonly resolve: (snapshot: ArcaRelaySyncSnapshot) => void;
  readonly reject: (error: unknown) => void;
}

/**
 * Live WebSocket sync session connecting an `ArcaDocumentSession` replica to the
 * Rust `WebSocketRelay` (`collab-ws`, `specs/007-sync-protocol.md`).
 *
 * Invariant: Local command commits on `ArcaDocumentSession` never wait for network
 * durability or relay acknowledgement; outbound changes are queued synchronously on
 * commit and flushed asynchronously over the WebSocket session.
 */
export class ArcaRelaySyncSession {
  public readonly sessionIdHex: string;
  public readonly documentIdHex: string;
  public readonly scopeIdHex: string;
  public readonly document: ArcaDocumentSession;

  private readonly webSocketFactory: WebSocketFactory;
  private readonly defaultTicketProvider?: ArcaRoomTicketProvider;
  private activeTicketProvider?: ArcaRoomTicketProvider;
  private lastConnectUrl: string | null = null;
  private readonly maxTokenRefreshAttempts: number;
  private tokenRefreshAttempts = 0;
  /** When the current connection was established; `null` once its loss has been handled. */
  private connectedAtMs: number | null = null;
  private isRefreshingToken = false;
  private connectGeneration = 0;
  private readonly retryScheduler: ArcaRetryScheduler;
  private readonly transientRetryBaseDelayMs: number;
  private readonly transientRetryMaxDelayMs: number;
  private readonly localMaxFrameBytes: number;
  private readonly maxAckedChangeIds: number;
  private negotiatedMaxFrameBytes: number;
  private transientRejections = 0;
  private cancelTransientRetry: (() => void) | null = null;
  private readonly autoReconnect: boolean;
  private readonly reconnectPolicy: ArcaResolvedReconnectPolicy;
  private readonly reconnectRandom: () => number;
  private cancelReconnectTimer: (() => void) | null = null;
  /** True once this connect run reached "connected"; reset by `connect()`, `resynchronizeFromRoom()` and `disconnect()`. */
  private hasConnectedOnce = false;
  /** True from the loss that starts an outage (or a proactive refresh) until the next "connected"; that completion counts as a reconnect. */
  private reconnectPending = false;
  private isReconnecting = false;
  private reconnectAttempt = 0;
  private reconnectCount = 0;
  private readonly listeners = new Set<() => void>();
  /** When typed text is sent to the relay. */
  public readonly typingDelivery: ArcaTypingDelivery;
  /** Set while typed text waits to be sent as a word. */
  private typingHold: TypingHold | null = null;
  /** Latest presence body withheld until the text that its anchors may name has been sent. */
  private presenceAfterTyping: Uint8Array | null = null;
  private readonly unsubscribeOutbound: () => void;
  private readonly unsubscribeDocument: () => void;
  private socket: WebSocketLike | null = null;
  private detachSocketListeners: (() => void) | null = null;
  private activeCatchUp: ActiveCatchUpState | null = null;
  private status: ArcaRelayConnectionStatus = "disconnected";
  private serverStateHashHex: string | null = null;
  private readonly ackedChangeIds: string[] = [];
  private cachedAckedChangeIdsHex: readonly string[] = Object.freeze([]);
  private readonly inFlightRequests = new Map<number, readonly Uint8Array[]>();
  private readonly pendingControlRequests = new Map<
    number,
    RelayPendingControlRequest
  >();
  private readonly activeReadStreams = new Map<number, RelayActiveReadStream>();
  private activeFeedSubscription: RelayActiveFeedSubscription | null = null;
  private readonly inboundAtomicGroups = new Map<
    string,
    RelayInboundAtomicGroupBuffer
  >();
  private inboundAtomicGroupsTotalBytes = 0;
  private readonly atomicGroupFlushTimeoutMs: number;
  private readonly deviceActorManager: ArcaDeviceActorLeaseManager | null;
  private readonly relayDeviceId: string | null;
  private activeDeviceLease: ArcaDeviceActorLease | null = null;
  private installedDeviceActorIdHex: string | null = null;
  private pendingRelayAssignedActorIdHex: string | null = null;
  private installedRelayActorIdHex: string | null = null;
  private relayAssignedActorBlocked = false;
  private deferredRelayActorRotationTarget: string | null = null;
  private deviceLeaseCaughtUp = false;
  private localCommitBeforeCatchUp = false;
  private deviceLeaseAmbiguous = false;
  private deviceLeaseHasRejectedWrite = false;
  private outboundFlushHoldCount = 0;
  private pendingHeldAtomicFlush = false;
  private readonly inFlightHeldAtomicGroups = new Set<number>();
  private outboundSendChain: Promise<void> = Promise.resolve();
  private pendingAsyncOutboundSends = 0;
  private receivedFanoutBatches = 0;
  private readonly peerPresenceMap = new Map<string, Uint8Array>();
  private readonly peerPresenceSequences = new Map<string, number>();
  private lastError: string | null = null;
  private lastTerminalNack: ArcaRelayNackError | null = null;
  private lineage: ArcaScopeLineage | null = null;
  private lastRejectedChanges: readonly Uint8Array[] = Object.freeze([]);
  private pendingQuiescentCheck = false;
  private nextRequestId = 1;
  // The session id survives reconnects. Peers still connected retain its sequence watermark.
  private nextPresenceSequence = 1;
  private readonly defaultRoomLeaseRetryDeadlineMs?: number;
  private autoStampedPrincipalId: string | null = null;
  private autoStampedOrigin: string | null = null;
  private autoStampedActingFor: string | null = null;
  private lastDocumentRevision: number;
  private lastLocalStateHashHex: string | null;
  private currentSnapshot: ArcaRelaySyncSnapshot;

  constructor(options: ArcaRelaySyncSessionOptions) {
    const docId =
      options.documentIdHex ?? options.document.ids?.documentIdHex ?? "";
    const scopeId =
      options.scopeIdHex ?? options.document.ids?.scopeIdHex ?? "";
    hexToFixedBytes(options.sessionIdHex, 16, "sessionIdHex");
    hexToFixedBytes(docId, 16, "documentIdHex");
    hexToFixedBytes(scopeId, 16, "scopeIdHex");

    this.sessionIdHex = options.sessionIdHex.toLowerCase();
    this.documentIdHex = docId.toLowerCase();
    this.scopeIdHex = scopeId.toLowerCase();
    this.document = options.document;
    this.webSocketFactory = options.webSocketFactory ?? defaultWebSocketFactory;
    this.defaultTicketProvider = options.ticket;
    this.activeTicketProvider = options.ticket;
    if (typeof options.ticket === "string") {
      this.applyTicketPrincipalId(options.ticket);
    }
    this.typingDelivery = options.typingDelivery ?? "word";
    this.maxTokenRefreshAttempts = Math.max(
      1,
      Math.trunc(
        options.maxTokenRefreshAttempts ?? DEFAULT_MAX_TOKEN_REFRESH_ATTEMPTS,
      ),
    );
    this.retryScheduler = options.retryScheduler ?? defaultRetryScheduler;
    this.transientRetryBaseDelayMs =
      options.transientRetryBaseDelayMs ?? DEFAULT_TRANSIENT_RETRY_BASE_DELAY_MS;
    this.transientRetryMaxDelayMs =
      options.transientRetryMaxDelayMs ?? DEFAULT_TRANSIENT_RETRY_MAX_DELAY_MS;
    this.localMaxFrameBytes = options.maxFrameBytes ?? DEFAULT_MAX_FRAME_BYTES;
    this.negotiatedMaxFrameBytes = this.localMaxFrameBytes;
    this.maxAckedChangeIds = Math.max(
      1,
      Math.trunc(options.maxAckedChangeIds ?? DEFAULT_MAX_ACKED_CHANGE_IDS),
    );
    this.autoReconnect = options.autoReconnect ?? false;
    this.reconnectPolicy = normalizeArcaReconnectPolicy(options.reconnectPolicy);
    this.reconnectRandom = options.random ?? Math.random;
    this.atomicGroupFlushTimeoutMs =
      options.atomicGroupFlushTimeoutMs !== undefined &&
      Number.isFinite(options.atomicGroupFlushTimeoutMs) &&
      options.atomicGroupFlushTimeoutMs > 0
        ? options.atomicGroupFlushTimeoutMs
        : RELAY_ATOMIC_GROUP_TIMEOUT_MS;
    this.defaultRoomLeaseRetryDeadlineMs = options.roomLeaseRetryDeadlineMs;
    const deviceActorOptions =
      options.deviceActor !== undefined &&
      !(options.deviceActor instanceof ArcaDeviceActorLeaseManager)
        ? options.deviceActor
        : undefined;
    const rawRelayDeviceId = options.deviceId ?? deviceActorOptions?.deviceId;
    this.relayDeviceId =
      rawRelayDeviceId !== undefined
        ? validateRelayDeviceId(rawRelayDeviceId)
        : null;
    const isRelayDeviceIdOnlyOption =
      deviceActorOptions !== undefined &&
      deviceActorOptions.deviceId !== undefined &&
      deviceActorOptions.storage === undefined &&
      deviceActorOptions.lock === undefined &&
      deviceActorOptions.keyPrefix === undefined &&
      deviceActorOptions.allocateActorId === undefined;
    this.deviceActorManager =
      options.deviceActor === undefined || isRelayDeviceIdOnlyOption
        ? null
        : options.deviceActor instanceof ArcaDeviceActorLeaseManager
          ? options.deviceActor
          : new ArcaDeviceActorLeaseManager(options.deviceActor);
    this.lastDocumentRevision = this.document.getSnapshot().revision;
    this.lastLocalStateHashHex = this.document.isDisposed()
      ? null
      : this.document.getSnapshot().stateHashHex;
    this.currentSnapshot = this.buildSnapshot();

    this.unsubscribeDocument = this.document.subscribe(() => {
      this.flushDeferredRelayActorRotation();
      const nextSnapshot = this.document.getSnapshot();
      const nextRevision = nextSnapshot.revision;
      if (nextRevision !== this.lastDocumentRevision) {
        this.lastDocumentRevision = nextRevision;
        this.lastLocalStateHashHex = this.document.isDisposed()
          ? null
          : nextSnapshot.stateHashHex;
        this.publish();
      }
    });

    this.unsubscribeOutbound = this.document.subscribeOutboundChanges((_change, event) => {
      this.flushDeferredRelayActorRotation();
      if (this.activeDeviceLease !== null) {
        if (!this.deviceLeaseCaughtUp) {
          this.localCommitBeforeCatchUp = true;
          const prevLeaseActor = this.activeDeviceLease.actorIdHex;
          void this.activeDeviceLease.onLocalCommitBeforeCatchUp();
          if (
            !this.document.isDisposed() &&
            this.document.ids.actorIdHex === prevLeaseActor
          ) {
            try {
              this.document.setActor(this.activeDeviceLease.actorIdHex);
              this.installedDeviceActorIdHex =
                this.activeDeviceLease.actorIdHex;
            } catch {
              this.markDeviceLeaseAmbiguousForce(false);
            }
          }
        } else if (this.status !== "connected" || this.activeCatchUp !== null) {
          this.markDeviceLeaseAmbiguousForce(false);
        }
      }
      if (this.outboundFlushHoldCount > 0) {
        this.pendingHeldAtomicFlush = true;
        return;
      }
      if (this.status === "connected" && this.activeCatchUp === null) {
        if (this.typingDelivery === "word" && isUnfinishedTyping(event)) {
          this.holdTyping();
        } else {
          this.flushOutboundChanges();
        }
      }
    });
  }

  /** Returns the active device-actor reuse lease (`ADR-0029` Addition C), or `null` when inactive. */
  deviceActorLease(): ArcaDeviceActorLease | null {
    return this.activeDeviceLease;
  }

  /**
   * Acquires a ref-counted hold that pauses automatic outbound flushing so multiple local commits
   * (including multiple chunked commits) can be accumulated and shipped atomically once the final
   * hold is released. Returns an idempotent release function.
   */
  holdOutboundFlush(): () => void {
    // Text typed before the hold is not part of the atomic batch that the hold accumulates.
    this.sendHeldTyping();
    this.outboundFlushHoldCount += 1;
    let released = false;
    return () => {
      if (released) {
        return;
      }
      released = true;
      this.outboundFlushHoldCount = Math.max(0, this.outboundFlushHoldCount - 1);
      if (
        this.outboundFlushHoldCount === 0 &&
        this.status === "connected" &&
        this.activeCatchUp === null
      ) {
        this.flushOutboundChanges();
      }
    };
  }

  /**
   * Runs `fn` while holding automatic outbound flushing, always releasing the hold in `finally`
   * and flushing any accumulated outbound changes when the outermost hold ends.
   */
  async withOutboundFlushHeld<T>(fn: () => T | Promise<T>): Promise<T> {
    const release = this.holdOutboundFlush();
    try {
      return await fn();
    } finally {
      release();
    }
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (): ArcaRelaySyncSnapshot => this.currentSnapshot;

  /**
   * Connects to the WebSocket relay endpoint, completes the SPEC-007
   * `ClientHello` / `ServerHello` handshake, and automatically runs `VersionSummary`
   * catch-up whenever `ServerHello.stateHashHex !== document.stateHashHex()` before
   * resolving or flushing local outbound changes.
   */
  async connect(
    url: string,
    options?: ArcaRelayConnectOptions,
  ): Promise<ArcaRelaySyncSnapshot> {
    this.tokenRefreshAttempts = 0;
    this.isRefreshingToken = false;
    this.resetReconnectState();
    const rawLeaseBudget =
      options?.roomLeaseRetryDeadlineMs !== undefined
        ? options.roomLeaseRetryDeadlineMs
        : this.defaultRoomLeaseRetryDeadlineMs;
    const leaseDeadlineMs =
      rawLeaseBudget !== undefined && Number.isFinite(rawLeaseBudget)
        ? Math.max(0, rawLeaseBudget)
        : 30_000;
    const deadlineAt = leaseDeadlineMs > 0 ? Date.now() + leaseDeadlineMs : 0;
    while (true) {
      try {
        return await this.openSessionAndSync(url, {
          forceSnapshotResync: false,
          ticket: options?.ticket,
        });
      } catch (error) {
        const retryAfterMs =
          typeof error === "object" &&
          error !== null &&
          "nack" in error &&
          (error as ArcaRelayNackError).nack?.code === "BlockingCapacityExhausted"
            ? (error as ArcaRelayNackError).retryAfterMs ?? null
            : null;
        const remainingMs = deadlineAt > 0 ? deadlineAt - Date.now() : 0;
        if (retryAfterMs === null || remainingMs <= 0) {
          throw error;
        }
        const waitMs = Math.min(Math.max(100, retryAfterMs), Math.min(2000, remainingMs));
        const expectedGen = this.connectGeneration;
        await new Promise<void>((resolve, reject) => {
          const cancel = this.retryScheduler(() => {
            this.cancelReconnectTimer = null;
            if (this.connectGeneration !== expectedGen) {
              reject(
                createArcaError(
                  "Disconnected",
                  "Relay sync session disconnected while waiting for room lease handoff",
                ),
              );
              return;
            }
            resolve();
          }, waitMs);
          this.cancelReconnectTimer = () => {
            cancel();
            reject(
              createArcaError(
                "Disconnected",
                "Relay sync session disconnected while waiting for room lease handoff",
              ),
            );
          };
        });
      }
    }
  }

  /**
   * Runs an on-demand `VersionSummary` catch-up exchange over an already-connected
   * WebSocket session, temporarily pausing outbound flushes and buffering concurrent
   * fan-out `ChangeBatch` frames until catch-up completes.
   */
  async catchUp(mode: ArcaCatchUpMode = "auto"): Promise<ArcaRelaySyncSnapshot> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling catchUp()",
      );
    }
    if (this.activeCatchUp !== null) {
      throw createArcaError("InvalidState", "Catch-up is already in progress");
    }
    const ws = this.socket;
    return this.startCatchUpExchange(ws, {
      mode,
      isResync: false,
    });
  }

  /**
   * ADR-0022 rule B-5 recovery: drains all unaccepted in-flight and queued local
   * outbound changes without resubmitting them, reconnects to `url`, forces
   * `VersionSummary(mode = "snapshot")`, restores the room's canonical state + tail,
   * verifies `document.stateHashHex() === serverStateHashHex`, and returns the
   * drained `rejectedChanges` in causal order. If transport or catch-up fails before
   * `replaceFromSnapshot` succeeds, `rejectedChanges` are requeued onto `document`.
   */
  async resynchronizeFromRoom(
    url: string,
    options?: ArcaRelayConnectOptions,
  ): Promise<ArcaResyncResult> {
    this.tokenRefreshAttempts = 0;
    this.isRefreshingToken = false;
    this.resetReconnectState();
    this.markDeviceLeaseAmbiguousIfUnacked();
    this.clearInboundAtomicGroups();
    this.abortActiveCatchUp(
      createArcaError("Disconnected", "Session resynchronizing from room"),
    );
    this.teardownSocket(this.status === "connected");
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();

    const rejectedChanges = this.document
      .drainOutboundChanges()
      .map((c) => new Uint8Array(c));
    this.pendingHeldAtomicFlush = false;
    this.inFlightHeldAtomicGroups.clear();
    if (rejectedChanges.length > 0) {
      this.markDeviceLeaseAmbiguousForce(true);
    }
    let snapshotReplaced = false;

    try {
      await this.openSessionAndSync(url, {
        forceSnapshotResync: true,
        ticket: options?.ticket,
        onSnapshotReplaced: () => {
          snapshotReplaced = true;
        },
      });
      this.lastRejectedChanges = Object.freeze(
        rejectedChanges.map((c) => new Uint8Array(c)),
      );
      this.publish();
      return Object.freeze({
        snapshot: this.currentSnapshot,
        rejectedChanges: Object.freeze(rejectedChanges),
      });
    } catch (error) {
      if (!snapshotReplaced && rejectedChanges.length > 0) {
        this.document.requeueOutboundChanges(rejectedChanges);
      }
      throw error;
    }
  }

  /**
   * Proactively rotates the room ticket: tears the current socket down (sending `Close` when connected),
   * requeues in-flight changes, calls the ticket provider afresh, reconnects, and catches up. A successful
   * refresh increments `reconnectCount`. The returned promise reports this attempt only: when
   * `autoReconnect` is enabled and the attempt fails for a retryable reason, the session keeps retrying
   * with the configured backoff after the promise rejects. Rejects with `InvalidState` before `connect(url)`.
   * `options.ticket` replaces the provider for this and later reconnects.
   */
  async refreshAndReconnect(
    options?: ArcaRelayRefreshOptions,
  ): Promise<ArcaRelaySyncSnapshot> {
    const url = this.lastConnectUrl;
    if (url === null) {
      throw createArcaError(
        "InvalidState",
        "Cannot call refreshAndReconnect() before connect(url)",
      );
    }
    const ticket =
      options?.ticket !== undefined ? options.ticket : this.activeTicketProvider;
    const attemptGeneration = this.connectGeneration + 1;
    this.tokenRefreshAttempts = 0;
    this.isRefreshingToken = true;
    this.reconnectPending = true;
    this.isReconnecting = true;
    this.reconnectAttempt = 1;
    try {
      return await this.openSessionAndSync(url, {
        forceSnapshotResync: false,
        ticket,
      });
    } catch (error) {
      if (this.connectGeneration === attemptGeneration) {
        this.isRefreshingToken = false;
      }
      throw error;
    }
  }

  clearRejectedChanges(): void {
    this.lastRejectedChanges = Object.freeze([]);
    this.publish();
  }

  async sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    options?: ArcaSealPreconditions,
  ): Promise<ArcaScopeLineage> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling sealDocument()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createSealRequestFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      successorDocumentIdHex,
      successorScopeIdHex,
      expectedStateHashHex: options?.expectedStateHashHex ?? null,
      expectedCursor: options?.expectedCursor ?? null,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaScopeLineage>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "lineage",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /**
   * Seals the current scope and seeds a successor scope from a named pinned checkpoint
   * (`SealFromCheckpointRequest` 41 -> `ScopeLineage` 23, `ADR-0030` Item 9 + `0.1.0-alpha.5` Items 12 & 13).
   */
  async sealFromCheckpoint(
    checkpointIdHex: string,
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    options?: ArcaSealFromCheckpointOptions,
  ): Promise<ArcaScopeLineage> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling sealFromCheckpoint()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createSealFromCheckpointRequestFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      checkpointIdHex,
      successorDocumentIdHex,
      successorScopeIdHex,
      expectedStateHashHex: options?.expectedStateHashHex ?? null,
      expectedCursor: options?.expectedCursor ?? null,
      sourceScopeIdHex: options?.sourceScopeIdHex ?? null,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaScopeLineage>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "lineage",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /**
   * Subscribes to the per-scope protocol cursor change feed (`FeedSubscribe` 27 -> `FeedBatch` 28 /
   * `FeedCursorExpired` 29, `ADR-0030` Item 5 + `0.1.0-alpha.5` Item 6).
   */
  async subscribeFeed(
    options: ArcaFeedSubscribeOptions,
  ): Promise<ArcaFeedSubscribeResult> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling subscribeFeed()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createFeedSubscribeFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      afterCursor: options.afterCursor ?? null,
      mode: options.mode ?? "changes",
      maxBatchChanges: options.maxBatchChanges ?? 256,
      expectedLogIdHex: options.expectedLogIdHex ?? null,
    });
    const encoded = encodeWireFrame(frame);

    if (this.activeFeedSubscription !== null) {
      const prevReqId = this.activeFeedSubscription.subscribeRequestId;
      const prevPending = this.pendingControlRequests.get(prevReqId);
      if (prevPending && prevPending.kind === "feedSubscribe") {
        this.pendingControlRequests.delete(prevReqId);
        prevPending.reject(
          createArcaError(
            "Superseded",
            "Feed subscription was replaced by a newer subscribeFeed() call",
          ),
        );
      }
    }

    const subscription: RelayActiveFeedSubscription = {
      subscribeRequestId: requestId,
      onBatch: options.onBatch,
      onCursorExpired: options.onCursorExpired,
      onLineage: options.onLineage,
      caughtUp: false,
    };
    this.activeFeedSubscription = subscription;

    return new Promise<ArcaFeedSubscribeResult>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "feedSubscribe",
        subscription,
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        if (this.activeFeedSubscription === subscription) {
          this.activeFeedSubscription = null;
        }
        reject(error);
      }
    });
  }

  /**
   * Unsubscribes from the per-scope change feed (`FeedUnsubscribe` 30), awaits the echoed
   * barrier `30`, and clears the local handler without closing the WebSocket session.
   */
  async unsubscribeFeed(): Promise<void> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling unsubscribeFeed()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createFeedUnsubscribeFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<void>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "feedUnsubscribe",
        unsubscribeRequestId: requestId,
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /** Creates a named pinned checkpoint (`CheckpointRequest [0, label]`, `ADR-0030` Item 9). */
  async createCheckpoint(label: string): Promise<ArcaCheckpointMetadata> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling createCheckpoint()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createCheckpointCreateFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      label,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaCheckpointMetadata>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "checkpointCreate",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /** Lists all named pinned checkpoints (`CheckpointRequest [1]`, `ADR-0030` Item 9). */
  async listCheckpoints(): Promise<ArcaCheckpointMetadata[]> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling listCheckpoints()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createCheckpointListFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaCheckpointMetadata[]>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "checkpointList",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /** Deletes (unpins) a named checkpoint idempotently (`CheckpointRequest [2, checkpointId]`). */
  async deleteCheckpoint(
    checkpointIdHex: string,
  ): Promise<ArcaCheckpointDeleteResult> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling deleteCheckpoint()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createCheckpointDeleteFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      checkpointIdHex,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaCheckpointDeleteResult>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "checkpointDelete",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /**
   * Evaluates a canonical `read-query` CBOR payload off-room against a named pinned checkpoint
   * (`ReadRequest [3, checkpointId, queryBytes]`, `ADR-0030` Item 9), seamlessly handling both
   * inline `ReadResponse` (`19`) and streamed `ReadStreamStart`/`ReadStreamChunk` (`31..=32`).
   */
  async readAsOfCheckpoint(
    checkpointIdHex: string,
    queryBytes: Uint8Array,
  ): Promise<ArcaReadOutcome> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling readAsOfCheckpoint()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createReadAsOfCheckpointFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      checkpointIdHex,
      queryBytes,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaReadOutcome>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "read",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  async readQueryAsOfCheckpoint(
    checkpointIdHex: string,
    query: ReadQuery,
  ): Promise<ArcaReadOutcome> {
    return this.readAsOfCheckpoint(checkpointIdHex, encodeReadQuery(query));
  }

  /** Reads the full document snapshot view as of a pinned checkpoint (`ADR-0030` Item 9). */
  async readDocumentAsOfCheckpoint(
    checkpointIdHex: string,
    options?: DocumentReadOptions,
  ): Promise<DocumentView> {
    const res = await this.readAsOfCheckpoint(
      checkpointIdHex,
      encodeDocumentReadQuery(options),
    );
    return decodeDocumentView(res.viewBytes);
  }

  /** Reads a component subtree view as of a pinned checkpoint (`ADR-0030` Item 9). */
  async readSubtreeAsOfCheckpoint(
    checkpointIdHex: string,
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<SubtreeView> {
    const res = await this.readAsOfCheckpoint(
      checkpointIdHex,
      encodeSubtreeReadQuery(componentIdHex, options),
    );
    return decodeSubtreeView(res.viewBytes);
  }

  /** Evaluates `1..=256` single read queries against a pinned checkpoint (`ADR-0030` Item 9). */
  async readBatchAsOfCheckpoint(
    checkpointIdHex: string,
    queries: readonly ReadQuerySingle[],
  ): Promise<readonly Uint8Array[]> {
    const res = await this.readAsOfCheckpoint(
      checkpointIdHex,
      encodeReadBatchQuery(queries),
    );
    return decodeReadBatchView(res.viewBytes);
  }

  async queryLineage(): Promise<ArcaScopeLineage> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling queryLineage()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createLineageRequestFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaScopeLineage>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "lineage",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  async planRejectedChangesReapplication(
    changes?: readonly Uint8Array[],
  ): Promise<{
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  }> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling planRejectedChangesReapplication()",
      );
    }
    const ws = this.socket;
    const sourceChanges = changes ?? this.lastRejectedChanges;
    const requestId = this.allocateControlRequestId();
    const frame = createPlanReapplyChangesFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      changes: sourceChanges,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<{
      readonly plan: ArcaSuccessorReapplyPlan;
      readonly planBytes: Uint8Array;
    }>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "planReapply",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /**
   * Fetches the durable old-to-new `SuccessorIdMap` for a sealed scope (`SuccessorIdMapRequest` 43 ->
   * `SuccessorIdMapResponse` 44 or streamed `ReadStreamStart`/`ReadStreamChunk` 31..32, `ADR-0029` Addition A).
   */
  async readSuccessorIdMap(): Promise<ArcaRelaySuccessorIdMapOutcome> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling readSuccessorIdMap()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createSuccessorIdMapRequestFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    return new Promise<ArcaRelaySuccessorIdMapOutcome>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "successorIdMap",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        reject(error);
      }
    });
  }

  /**
   * Sends a `ChangeBatch` (frame `5`) directly and awaits its `Ack`, optionally attaching a
   * `clientOperationId` (`0.1.0-alpha.5` Item 8) for idempotent retry deduplication. Automatically
   * promotes to `sendChangeGroup` when the encoded `ChangeBatch` exceeds `negotiatedMaxFrameBytes`.
   */
  async sendChanges(
    changes: readonly Uint8Array[],
    options?: { readonly clientOperationId?: string | null },
  ): Promise<ArcaRelayAckResult> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling sendChanges()",
      );
    }
    if (changes.length === 0) {
      throw createArcaError("InvalidCbor", "sendChanges requires at least one change");
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createChangeBatchFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      changes,
      clientOperationId: options?.clientOperationId ?? null,
    });
    const encoded = encodeWireFrame(frame);
    if (encoded.byteLength > this.negotiatedMaxFrameBytes) {
      const groupIdHex = resolveGroupIdForChanges(changes);
      return this.sendChangeGroup(groupIdHex, changes, {
        clientOperationId: options?.clientOperationId ?? null,
      });
    }
    if (this.activeDeviceLease !== null) {
      this.deviceLeaseAmbiguous = true;
      await this.activeDeviceLease.markAmbiguous().catch(() => {});
      if (this.status !== "connected" || this.socket !== ws) {
        throw createArcaError(
          "Disconnected",
          "Relay sync session disconnected before sending ChangeBatch",
        );
      }
    }
    return new Promise<ArcaRelayAckResult>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "ack",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        this.markDeviceLeaseAmbiguousForce(true);
        this.rotateAwayFromRelayAssignedActor(false);
        reject(error);
      }
    });
  }

  /**
   * Sends a relay-checked `ConditionalChangeBatch` (frame `26`, `ADR-0029` Item 4), automatically
   * promoting to an atomic conditional `ChangeGroup` (`36..=38` with `preconditions` on
   * `ChangeGroupStart`) when the encoded `ConditionalChangeBatch` exceeds `negotiatedMaxFrameBytes`.
   * Optionally attaches `clientOperationId` (`0.1.0-alpha.5` Item 8) for idempotent retry deduplication.
   */
  async sendConditionalChanges(
    changes: readonly Uint8Array[],
    preconditions: readonly HostPrecondition[],
    options?: { readonly clientOperationId?: string | null },
  ): Promise<ArcaRelayAckResult> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling sendConditionalChanges()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const frame = createConditionalChangeBatchFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      changes,
      preconditions,
      clientOperationId: options?.clientOperationId ?? null,
    });
    const encoded = encodeWireFrame(frame);
    if (encoded.byteLength > this.negotiatedMaxFrameBytes) {
      const groupIdHex = resolveGroupIdForChanges(changes);
      return this.sendChangeGroup(groupIdHex, changes, {
        preconditions,
        clientOperationId: options?.clientOperationId ?? null,
      });
    }
    if (this.activeDeviceLease !== null) {
      this.deviceLeaseAmbiguous = true;
      await this.activeDeviceLease.markAmbiguous().catch(() => {});
      if (this.status !== "connected" || this.socket !== ws) {
        throw createArcaError(
          "Disconnected",
          "Relay sync session disconnected before sending ConditionalChangeBatch",
        );
      }
    }
    return new Promise<ArcaRelayAckResult>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "ack",
        resolve,
        reject,
      });
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        this.markDeviceLeaseAmbiguousForce(true);
        this.rotateAwayFromRelayAssignedActor(false);
        reject(error);
      }
    });
  }

  /**
   * Streams a multi-change atomic commit across `ChangeGroupStart` / `ChangeGroupChunk` /
   * `ChangeGroupCommit` (frames `36..=38`, `ADR-0029` Item 7) respecting negotiated `maxFrameBytes`,
   * optionally attaching `1..=64` atomic host preconditions and/or `clientOperationId` (`0.1.0-alpha.5` Item 8).
   */
  async sendChangeGroup(
    groupIdHex: string,
    changes: readonly Uint8Array[],
    options?: {
      readonly preconditions?: readonly HostPrecondition[];
      readonly clientOperationId?: string | null;
    },
  ): Promise<ArcaRelayAckResult> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling sendChangeGroup()",
      );
    }
    if (changes.length === 0) {
      throw createArcaError(
        "InvalidCbor",
        "sendChangeGroup requires at least one change",
      );
    }
    const preconditions = options?.preconditions;
    if (
      preconditions !== undefined &&
      (preconditions.length === 0 || preconditions.length > MAX_HOST_PRECONDITIONS)
    ) {
      throw createArcaError(
        "InvalidCbor",
        `sendChangeGroup preconditions must have 1..=${MAX_HOST_PRECONDITIONS} items`,
      );
    }
    hexToFixedBytes(groupIdHex, 16, "groupIdHex");
    const ws = this.socket;
    const requestId = this.allocateControlRequestId();
    const encodedFrames = this.buildChangeGroupFrames(
      requestId,
      groupIdHex,
      changes,
      preconditions,
      options?.clientOperationId ?? null,
    );
    if (encodedFrames === null) {
      this.markDeviceLeaseAmbiguousForce(true);
      throw createArcaError(
        "LimitExceeded",
        `ChangeGroup frame exceeds negotiated maxFrameBytes (${this.negotiatedMaxFrameBytes})`,
      );
    }

    if (this.activeDeviceLease !== null) {
      this.deviceLeaseAmbiguous = true;
      await this.activeDeviceLease.markAmbiguous().catch(() => {});
      if (this.status !== "connected" || this.socket !== ws) {
        throw createArcaError(
          "Disconnected",
          "Relay sync session disconnected before sending ChangeGroup",
        );
      }
    }

    return new Promise<ArcaRelayAckResult>((resolve, reject) => {
      this.pendingControlRequests.set(requestId, {
        kind: "ack",
        resolve,
        reject,
      });
      try {
        for (const frameBytes of encodedFrames) {
          ws.send(frameBytes);
        }
      } catch (error) {
        this.pendingControlRequests.delete(requestId);
        this.markDeviceLeaseAmbiguousForce(true);
        this.rotateAwayFromRelayAssignedActor(false);
        reject(error);
      }
    });
  }

  private buildChangeGroupFrames(
    requestId: number,
    groupIdHex: string,
    changes: readonly Uint8Array[],
    preconditions?: readonly HostPrecondition[],
    clientOperationId?: string | null,
  ): readonly Uint8Array[] | null {
    const totalBytes = changes.reduce((sum, c) => sum + c.byteLength, 0);
    const chunkBatches: Uint8Array[][] = [];
    let current: Uint8Array[] = [];
    for (let i = 0; i < changes.length; i += 1) {
      const change = changes[i]!;
      const candidate = [...current, change];
      const probe = encodeWireFrame(
        createChangeGroupChunkFrame({
          sessionIdHex: this.sessionIdHex,
          documentIdHex: this.documentIdHex,
          scopeIdHex: this.scopeIdHex,
          requestId,
          groupIdHex,
          index: chunkBatches.length,
          changes: candidate,
          done: i === changes.length - 1,
        }),
      );
      if (probe.byteLength <= this.negotiatedMaxFrameBytes) {
        current.push(change);
      } else if (current.length > 0) {
        chunkBatches.push(current);
        const singleProbe = encodeWireFrame(
          createChangeGroupChunkFrame({
            sessionIdHex: this.sessionIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
            requestId,
            groupIdHex,
            index: chunkBatches.length,
            changes: [change],
            done: i === changes.length - 1,
          }),
        );
        if (singleProbe.byteLength > this.negotiatedMaxFrameBytes) {
          return null;
        }
        current = [change];
      } else {
        return null;
      }
    }
    if (current.length > 0) {
      chunkBatches.push(current);
    }

    const startEncoded = encodeWireFrame(
      createChangeGroupStartFrame({
        sessionIdHex: this.sessionIdHex,
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId,
        groupIdHex,
        totalChanges: changes.length,
        totalBytes,
        ...(preconditions !== undefined ? { preconditions } : {}),
        ...(clientOperationId !== undefined && clientOperationId !== null
          ? { clientOperationId }
          : {}),
      }),
    );
    if (startEncoded.byteLength > this.negotiatedMaxFrameBytes) {
      return null;
    }
    const chunkEncoded = chunkBatches.map((batch, idx) =>
      encodeWireFrame(
        createChangeGroupChunkFrame({
          sessionIdHex: this.sessionIdHex,
          documentIdHex: this.documentIdHex,
          scopeIdHex: this.scopeIdHex,
          requestId,
          groupIdHex,
          index: idx,
          changes: batch,
          done: idx === chunkBatches.length - 1,
        }),
      ),
    );
    const commitEncoded = encodeWireFrame(
      createChangeGroupCommitFrame({
        sessionIdHex: this.sessionIdHex,
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId,
        groupIdHex,
      }),
    );
    if (commitEncoded.byteLength > this.negotiatedMaxFrameBytes) {
      return null;
    }
    return [startEncoded, ...chunkEncoded, commitEncoded];
  }

  /**
   * Drains any pending local outbound changes from `document` and transmits them
   * asynchronously, honoring negotiated `maxFrameBytes`. Multi-change atomic batches
   * (`arcanine.atomic-group.v1` or held batches exceeding a single `ChangeBatch` frame) are
   * automatically shipped as one atomic `ChangeGroup` (`36..=38`) instead of splitting into
   * separate `ChangeBatch` frames. Text held by `typingDelivery: "word"` is sent too.
   */
  flushOutboundChanges(): number {
    const leasePersisted = this.typingHold?.leasePersisted ?? false;
    this.endTypingHold();
    const sent = this.transmitOutboundChanges(leasePersisted);
    this.sendPresenceAfterTyping();
    return sent;
  }

  /** Starts or extends the wait for the end of the word being typed. */
  private holdTyping(): void {
    const now = Date.now();
    const hold = this.typingHold;
    if (hold !== null) {
      clearTimeout(hold.timer);
      const delay = Math.min(TYPING_PAUSE_MS, hold.deadline - now);
      if (delay <= 0) {
        this.flushOutboundChanges();
      } else {
        hold.timer = setTimeout(this.sendHeldTyping, delay);
      }
      return;
    }
    const started: TypingHold = {
      deadline: now + TYPING_MAX_WAIT_MS,
      timer: setTimeout(this.sendHeldTyping, TYPING_PAUSE_MS),
      stopWatchingPage: onPageHidden(this.sendHeldTyping),
      leasePersisted: false,
    };
    this.typingHold = started;
    // Persisting now lets a disconnect or a closing page send the text without waiting for the store.
    this.persistDeviceLeaseAmbiguousBeforeSend()?.then(
      () => {
        started.leasePersisted = true;
      },
      () => {},
    );
  }

  /** Sends the text held by `typingDelivery: "word"` now; does nothing when no text is held. */
  private readonly sendHeldTyping = (): void => {
    if (this.typingHold !== null) {
      this.flushOutboundChanges();
    }
  };

  private endTypingHold(): void {
    if (this.typingHold !== null) {
      clearTimeout(this.typingHold.timer);
      this.typingHold.stopWatchingPage();
      this.typingHold = null;
    }
  }

  private sendPresenceAfterTyping(): void {
    const body = this.presenceAfterTyping;
    this.presenceAfterTyping = null;
    if (body !== null) {
      this.sendPresence(body);
    }
  }

  private transmitOutboundChanges(leasePersisted: boolean): number {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.cancelTransientRetry !== null ||
      this.activeCatchUp !== null ||
      this.outboundFlushHoldCount > 0
    ) {
      return 0;
    }
    const pending = this.document.drainOutboundChanges();
    if (pending.length === 0) {
      this.pendingHeldAtomicFlush = false;
      return 0;
    }
    const fromHold = this.pendingHeldAtomicFlush;
    this.pendingHeldAtomicFlush = false;

    const ws = this.socket;
    const totalBytes = pending.reduce((sum, c) => sum + c.byteLength, 0);
    const hasAtomicGroup = pending.some(
      (c) => extractAtomicGroupExtension(c) !== null,
    );
    let singleBatchFits = false;
    if (
      totalBytes < this.negotiatedMaxFrameBytes &&
      (pending.length === 1 || fromHold || !hasAtomicGroup)
    ) {
      const singleProbe = encodeWireFrame(
        createChangeBatchFrame({
          sessionIdHex: this.sessionIdHex,
          documentIdHex: this.documentIdHex,
          scopeIdHex: this.scopeIdHex,
          requestId: this.nextRequestId,
          changes: pending,
        }),
      );
      singleBatchFits = singleProbe.byteLength <= this.negotiatedMaxFrameBytes;
    }
    const useChangeGroup =
      pending.length > 1 &&
      totalBytes <= RELAY_ATOMIC_GROUP_MAX_BYTES &&
      pending.length <= RELAY_ATOMIC_GROUP_MAX_CHANGES &&
      (hasAtomicGroup || (fromHold && !singleBatchFits));

    const prepared: Array<{
      readonly requestId: number;
      readonly chunk: readonly Uint8Array[];
      readonly frames: readonly Uint8Array[];
      readonly heldAtomicGroup: boolean;
    }> = [];

    if (useChangeGroup) {
      const requestId = this.allocateRequestId();
      const groupIdHex = resolveGroupIdForChanges(pending);
      const groupFrames = this.buildChangeGroupFrames(
        requestId,
        groupIdHex,
        pending,
      );
      if (groupFrames === null) {
        if (fromHold) {
          this.pendingHeldAtomicFlush = true;
        }
        this.failOutboundFrameLimit(pending);
        return 0;
      }
      prepared.push({
        requestId,
        chunk: Object.freeze([...pending]),
        frames: groupFrames,
        heldAtomicGroup: fromHold,
      });
    } else {
      const chunks: Uint8Array[][] = [];
      let currentChunk: Uint8Array[] = [];
      for (let i = 0; i < pending.length; i += 1) {
        const change = pending[i]!;
        const candidate = [...currentChunk, change];
        const probeFrame = createChangeBatchFrame({
          sessionIdHex: this.sessionIdHex,
          documentIdHex: this.documentIdHex,
          scopeIdHex: this.scopeIdHex,
          requestId: this.nextRequestId + chunks.length,
          changes: candidate,
        });
        const probeLen = encodeWireFrame(probeFrame).byteLength;
        if (probeLen <= this.negotiatedMaxFrameBytes) {
          currentChunk.push(change);
        } else if (currentChunk.length > 0) {
          chunks.push(currentChunk);
          const singleProbe = createChangeBatchFrame({
            sessionIdHex: this.sessionIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
            requestId: this.nextRequestId + chunks.length,
            changes: [change],
          });
          if (
            encodeWireFrame(singleProbe).byteLength >
            this.negotiatedMaxFrameBytes
          ) {
            this.failOutboundFrameLimit(pending);
            return 0;
          }
          currentChunk = [change];
        } else {
          this.failOutboundFrameLimit(pending);
          return 0;
        }
      }
      if (currentChunk.length > 0) {
        chunks.push(currentChunk);
      }
      for (const chunk of chunks) {
        const requestId = this.allocateRequestId();
        const frame = createChangeBatchFrame({
          sessionIdHex: this.sessionIdHex,
          documentIdHex: this.documentIdHex,
          scopeIdHex: this.scopeIdHex,
          requestId,
          changes: chunk,
        });
        prepared.push({
          requestId,
          chunk: Object.freeze(chunk),
          frames: [encodeWireFrame(frame)],
          heldAtomicGroup: fromHold && chunks.length === 1,
        });
      }
    }

    for (const item of prepared) {
      this.inFlightRequests.set(item.requestId, item.chunk);
      if (item.heldAtomicGroup) {
        this.inFlightHeldAtomicGroups.add(item.requestId);
      }
    }
    const pendingAmbiguousPersist = leasePersisted
      ? null
      : this.persistDeviceLeaseAmbiguousBeforeSend();
    this.publish();
    const failOutboundSend = (error: unknown) => {
      if (this.socket !== ws) {
        return;
      }
      this.markDeviceLeaseAmbiguousForce(false);
      this.clearInboundAtomicGroups();
      this.pendingQuiescentCheck = false;
      this.cancelPendingRetry();
      this.requeueInFlightChanges();
      this.teardownSocket(false);
      this.peerPresenceMap.clear();
      this.peerPresenceSequences.clear();
      const msg = this.formatErrorMessage(error);
      if (!this.scheduleAutoReconnect(msg)) {
        this.releaseDeviceLease();
        this.status = "failed";
        this.lastError = msg;
        this.publish();
      }
    };
    if (
      pendingAmbiguousPersist === null &&
      this.pendingAsyncOutboundSends === 0
    ) {
      try {
        for (const item of prepared) {
          for (const frameBytes of item.frames) {
            ws.send(frameBytes);
          }
        }
      } catch (error) {
        failOutboundSend(error);
        return 0;
      }
    } else {
      const waitPersist = pendingAmbiguousPersist ?? Promise.resolve();
      this.pendingAsyncOutboundSends += 1;
      this.outboundSendChain = this.outboundSendChain
        .then(() => waitPersist.catch(() => {}))
        .then(() => {
          this.pendingAsyncOutboundSends = Math.max(
            0,
            this.pendingAsyncOutboundSends - 1,
          );
          if (this.socket !== ws || this.status !== "connected") {
            return;
          }
          try {
            for (const item of prepared) {
              if (this.inFlightRequests.has(item.requestId)) {
                for (const frameBytes of item.frames) {
                  ws.send(frameBytes);
                }
              }
            }
          } catch (error) {
            failOutboundSend(error);
          }
        });
    }
    return pending.length;
  }

  sendPresence(body: Uint8Array): void {
    if (this.status !== "connected" || !this.socket) {
      return;
    }
    if (this.typingHold !== null) {
      this.presenceAfterTyping = body;
      return;
    }
    const sequence = this.nextPresenceSequence;
    this.nextPresenceSequence += 1;
    const frame = createPresenceUpdateFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      sequence,
      body,
    });
    this.socket.send(encodeWireFrame(frame));
  }

  ping(): void {
    if (this.status !== "connected" || !this.socket) {
      return;
    }
    const frame = createPingFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId: this.allocateRequestId(),
    });
    this.socket.send(encodeWireFrame(frame));
  }

  disconnect(): void {
    this.sendHeldTyping();
    this.connectGeneration += 1;
    this.isRefreshingToken = false;
    this.tokenRefreshAttempts = 0;
    this.resetReconnectState();
    this.markDeviceLeaseAmbiguousIfUnacked();
    this.clearInboundAtomicGroups();
    this.abortActiveCatchUp(
      createArcaError("Disconnected", "Relay sync session disconnected"),
    );
    this.teardownSocket(this.status === "connected");
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();
    this.releaseDeviceLease();
    this.status = "disconnected";
    this.publish();
  }

  dispose(): void {
    this.unsubscribeOutbound();
    this.unsubscribeDocument();
    this.disconnect();
    this.listeners.clear();
    if (
      this.deferredRelayActorRotationTarget !== null &&
      !this.document.isDisposed()
    ) {
      const target = this.deferredRelayActorRotationTarget;
      const unsub = this.document.subscribe(() => {
        if (this.document.isDisposed()) {
          this.deferredRelayActorRotationTarget = null;
          this.installedRelayActorIdHex = null;
          unsub();
          return;
        }
        try {
          this.document.setActor(target);
          this.deferredRelayActorRotationTarget = null;
          this.installedRelayActorIdHex = null;
          unsub();
        } catch {
          // Open interactive transaction still active; retry on next drain.
        }
      });
    }
  }

  /** Cancels the pending reconnect timer, if any. */
  private cancelAutoReconnectTimer(): void {
    if (this.cancelReconnectTimer !== null) {
      const cancel = this.cancelReconnectTimer;
      this.cancelReconnectTimer = null;
      cancel();
    }
  }

  /** Starts a new connect run: no timer, nothing connected yet, no reconnect pending. `reconnectCount` is kept. */
  private resetReconnectState(): void {
    this.cancelAutoReconnectTimer();
    this.hasConnectedOnce = false;
    this.reconnectPending = false;
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
  }

  /**
   * The single place where the status becomes "connected" (the caller publishes). Finishing a reconnect
   * (automatic attempt, `refreshAndReconnect()` or the `TokenExpired` refresh) counts once.
   */
  private markConnected(): void {
    this.completeDeviceLeaseOnCatchUp();
    this.status = "connected";
    // A catch-up on a live connection returns here without renewing the connection.
    this.connectedAtMs ??= Date.now();
    this.hasConnectedOnce = true;
    if (this.reconnectPending) {
      this.reconnectCount += 1;
    }
    this.reconnectPending = false;
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
    this.tryInstallRelayAssignedActor();
  }

  /**
   * Installs the relay-managed exclusive embedded actor slot (`ServerHello` optional 9th element)
   * ONLY AFTER catch-up completes and no outbound/in-flight edits remain, guaranteeing zero
   * `ActorFork` across reconnects and 14f failovers.
   */
  private tryInstallRelayAssignedActor(): void {
    if (!this.flushDeferredRelayActorRotation()) {
      return;
    }
    const assigned = this.pendingRelayAssignedActorIdHex;
    if (
      assigned === null ||
      this.relayAssignedActorBlocked ||
      this.installedRelayActorIdHex === assigned ||
      this.status !== "connected" ||
      this.activeCatchUp !== null ||
      this.pendingQuiescentCheck ||
      this.document.isDisposed() ||
      this.document.pendingOutboundChangeCount() > 0 ||
      this.inFlightRequests.size > 0 ||
      this.hasPendingAckControlRequests()
    ) {
      return;
    }
    try {
      this.document.setActor(assigned);
      this.installedRelayActorIdHex = assigned;
    } catch {
      // E.g. an open interactive transaction prevented immediate actor switch;
      // fail closed until the next quiescent point or reconnect.
    }
  }

  /**
   * Flushes any deferred rotation away from a previously installed relay-assigned actor once
   * `openTxCount === 0`. Returns `true` when no deferred rotation remains pending.
   */
  private flushDeferredRelayActorRotation(): boolean {
    const target = this.deferredRelayActorRotationTarget;
    if (target === null) {
      return true;
    }
    if (this.document.isDisposed()) {
      this.deferredRelayActorRotationTarget = null;
      this.installedRelayActorIdHex = null;
      return true;
    }
    this.deferredRelayActorRotationTarget = null;
    try {
      this.document.setActor(target);
      this.installedRelayActorIdHex = null;
      if (this.pendingRelayAssignedActorIdHex === null) {
        this.relayAssignedActorBlocked = false;
      }
      return true;
    } catch {
      this.deferredRelayActorRotationTarget = target;
      this.relayAssignedActorBlocked = true;
      return false;
    }
  }

  /**
   * Rotates the local document away from any relay-assigned actor slot back to a fresh random
   * ephemeral actor on disconnect, socket drop, or ambiguous/rejected write.
   * When an interactive transaction is open (`setActor` throws `PreconditionFailed`), keeps
   * assignment blocked and records `deferredRelayActorRotationTarget` so rotation executes the
   * moment `openTxCount` drops to `0`.
   */
  private rotateAwayFromRelayAssignedActor(clearAssignment = true): void {
    const installed = this.installedRelayActorIdHex;
    const assigned = this.pendingRelayAssignedActorIdHex;
    const target = installed ?? assigned;
    if (clearAssignment) {
      this.pendingRelayAssignedActorIdHex = null;
    }
    if (
      target !== null &&
      !this.document.isDisposed() &&
      this.document.ids.actorIdHex === target
    ) {
      let replacement =
        this.deferredRelayActorRotationTarget !== null &&
        this.deferredRelayActorRotationTarget !== target
          ? this.deferredRelayActorRotationTarget
          : randomNonZeroId16Hex();
      while (replacement === target) {
        replacement = randomNonZeroId16Hex();
      }
      try {
        this.document.setActor(replacement);
        this.installedRelayActorIdHex = null;
        this.deferredRelayActorRotationTarget = null;
        this.relayAssignedActorBlocked = !clearAssignment;
      } catch {
        // Open interactive transaction prevented immediate rotation; keep
        // assignment blocked and defer rotation until openTxCount === 0.
        this.installedRelayActorIdHex = target;
        this.deferredRelayActorRotationTarget = replacement;
        this.relayAssignedActorBlocked = true;
      }
      return;
    }
    if (this.deferredRelayActorRotationTarget !== null) {
      if (!this.flushDeferredRelayActorRotation()) {
        this.relayAssignedActorBlocked = true;
        return;
      }
    }
    this.installedRelayActorIdHex = null;
    this.relayAssignedActorBlocked = !clearAssignment;
  }

  private hasPendingAckControlRequests(): boolean {
    for (const pending of this.pendingControlRequests.values()) {
      if (pending.kind === "ack") {
        return true;
      }
    }
    return false;
  }

  private persistDeviceLeaseAmbiguousBeforeSend(): Promise<void> | null {
    if (this.activeDeviceLease === null) {
      return null;
    }
    this.deviceLeaseAmbiguous = true;
    return deviceActor_markAmbiguousBeforeSend(this.activeDeviceLease);
  }

  private markDeviceLeaseAmbiguousForce(rejectedWrite: boolean): void {
    if (this.activeDeviceLease === null) {
      return;
    }
    this.deviceLeaseAmbiguous = true;
    if (rejectedWrite) {
      this.deviceLeaseHasRejectedWrite = true;
    }
    void this.activeDeviceLease.markAmbiguous();
  }

  private markDeviceLeaseAmbiguousIfUnacked(): void {
    if (this.activeDeviceLease === null) {
      return;
    }
    if (
      this.deviceLeaseAmbiguous ||
      this.inFlightRequests.size > 0 ||
      this.hasPendingAckControlRequests() ||
      (!this.document.isDisposed() &&
        this.document.pendingOutboundChangeCount() > 0)
    ) {
      this.deviceLeaseAmbiguous = true;
      void this.activeDeviceLease.markAmbiguous();
    }
  }

  private completeDeviceLeaseOnCatchUp(): void {
    const lease = this.activeDeviceLease;
    if (lease === null || this.deviceLeaseCaughtUp || this.document.isDisposed()) {
      return;
    }
    if (
      !this.localCommitBeforeCatchUp &&
      !this.deviceLeaseAmbiguous &&
      !this.deviceLeaseHasRejectedWrite &&
      this.document.pendingOutboundChangeCount() === 0 &&
      this.inFlightRequests.size === 0 &&
      !this.hasPendingAckControlRequests()
    ) {
      this.document.setActor(lease.actorIdHex);
      this.installedDeviceActorIdHex = lease.actorIdHex;
      this.deviceLeaseCaughtUp = true;
      void lease.markCaughtUp();
    } else {
      this.localCommitBeforeCatchUp = true;
      this.deviceLeaseCaughtUp = true;
      void lease.onLocalCommitBeforeCatchUp();
      const freshActor = lease.actorIdHex;
      try {
        this.document.setActor(freshActor);
        this.installedDeviceActorIdHex = freshActor;
      } catch {
        this.deviceLeaseAmbiguous = true;
        void lease.markAmbiguous();
      }
    }
  }

  private releaseDeviceLease(): void {
    const lease = this.activeDeviceLease;
    const leasedActorIdHex =
      this.installedDeviceActorIdHex ?? lease?.actorIdHex ?? null;
    this.activeDeviceLease = null;
    this.installedDeviceActorIdHex = null;
    this.deviceLeaseCaughtUp = false;
    this.localCommitBeforeCatchUp = false;
    this.deviceLeaseAmbiguous = false;
    this.deviceLeaseHasRejectedWrite = false;
    if (
      lease !== null &&
      leasedActorIdHex !== null &&
      !this.document.isDisposed() &&
      (this.document.ids.actorIdHex === leasedActorIdHex ||
        this.document.ids.actorIdHex === lease.actorIdHex)
    ) {
      let replacement = randomNonZeroId16Hex();
      while (
        replacement === leasedActorIdHex ||
        replacement === lease.actorIdHex
      ) {
        replacement = randomNonZeroId16Hex();
      }
      try {
        this.document.setActor(replacement);
      } catch {
        // E.g. an open interactive transaction prevented immediate actor rotation:
        // fail closed by marking the persisted lease ambiguous BEFORE lock release.
        void lease.markAmbiguous();
      }
    }
    if (lease !== null) {
      void lease.release();
    }
  }

  /**
   * True when an error thrown by the ticket function should be retried with the reconnect backoff. A code in
   * `TERMINAL_TICKET_ERROR_CODES` ends reconnection. A `TokenExpired` error counts one refresh against
   * `maxTokenRefreshAttempts` and ends reconnection once that budget is spent. Any other thrown value is retried.
   */
  private shouldRetryTicketError(error: unknown): boolean {
    if (!isArcaError(error)) {
      return true;
    }
    if (TERMINAL_TICKET_ERROR_CODES.has(error.code)) {
      return false;
    }
    if (error.code === "TokenExpired") {
      if (this.tokenRefreshAttempts >= this.maxTokenRefreshAttempts) {
        return false;
      }
      this.tokenRefreshAttempts += 1;
    }
    return true;
  }

  /**
   * True when a Nack seen during the handshake or catch-up of an automatic reconnect should be retried
   * (counts one `TokenExpired` refresh). Always false when `autoReconnect` is off, this connect run never connected,
   * or `maxAttempts` is 0.
   */
  private shouldRetryNack(code: string): boolean {
    if (
      !this.autoReconnect ||
      !this.hasConnectedOnce ||
      this.reconnectPolicy.maxAttempts < 1
    ) {
      return false;
    }
    const disposition = classifyArcaReconnectNack({
      code,
      hasTicketFunction: typeof this.activeTicketProvider === "function",
      tokenRefreshAttempts: this.tokenRefreshAttempts,
      maxTokenRefreshAttempts: this.maxTokenRefreshAttempts,
    });
    if (disposition !== "retry") {
      return false;
    }
    if (code === "TokenExpired") {
      this.tokenRefreshAttempts += 1;
    }
    return true;
  }

  /** Starts a new ticket-renewal budget when the connection being lost had been stable. */
  private renewTicketBudgetAfterStableConnection(): void {
    if (wasStableConnection(this.connectedAtMs)) {
      this.tokenRefreshAttempts = 0;
    }
    this.connectedAtMs = null;
  }

  /**
   * Hands a lost connection to automatic reconnection. Returns true when the loss was taken over: a timer is
   * pending and the status is "connecting", or the attempts are exhausted and the status is "failed". Returns
   * false, changing nothing, when the caller must apply its own terminal status: reconnection is off, this
   * connect run never reached "connected", `maxAttempts` is 0, or the status is not "connected"/"connecting".
   */
  private scheduleAutoReconnect(reason: string): boolean {
    if (
      !this.autoReconnect ||
      !this.hasConnectedOnce ||
      this.lastConnectUrl === null ||
      this.reconnectPolicy.maxAttempts < 1 ||
      (this.status !== "connected" && this.status !== "connecting")
    ) {
      return false;
    }
    if (this.cancelReconnectTimer !== null) {
      return true;
    }
    this.renewTicketBudgetAfterStableConnection();
    const nextAttempt = this.reconnectAttempt + 1;
    if (nextAttempt > this.reconnectPolicy.maxAttempts) {
      this.reconnectPending = false;
      this.isReconnecting = false;
      this.reconnectAttempt = 0;
      this.releaseDeviceLease();
      this.status = "failed";
      this.lastError = reason;
      this.publish();
      return true;
    }
    const delayMs = computeArcaReconnectDelayMs(
      nextAttempt,
      this.reconnectPolicy,
      this.reconnectRandom,
    );
    const scheduledGeneration = this.connectGeneration;
    this.reconnectAttempt = nextAttempt;
    this.isReconnecting = true;
    this.reconnectPending = true;
    this.status = "connecting";
    this.lastError = reason;
    this.publish();
    if (this.connectGeneration !== scheduledGeneration) {
      return true;
    }
    let firedSynchronously = false;
    const cancel = this.retryScheduler(() => {
      firedSynchronously = true;
      this.cancelReconnectTimer = null;
      if (this.connectGeneration !== scheduledGeneration) {
        return;
      }
      this.runAutoReconnectAttempt();
    }, delayMs);
    if (firedSynchronously) {
      return true;
    }
    if (this.connectGeneration === scheduledGeneration) {
      this.cancelReconnectTimer = cancel;
    } else {
      cancel();
    }
    return true;
  }

  /**
   * Runs one reconnect attempt with the active ticket provider. A failure is handled where it happens
   * (`failHandshake`, `onError`, `onClose`, the catch-up and Nack paths), so the rejection is only swallowed here.
   */
  private runAutoReconnectAttempt(): void {
    const url = this.lastConnectUrl;
    if (url === null) {
      return;
    }
    try {
      void this.openSessionAndSync(url, {
        forceSnapshotResync: false,
        ticket: this.activeTicketProvider,
      }).catch(() => {
        // Retry or terminal status was decided at the failure site.
      });
    } catch (error) {
      // openSessionAndSync throws synchronously only for a disposed document.
      this.status = "failed";
      this.lastError = this.formatErrorMessage(error);
      this.publish();
    }
  }

  private applyTicketPrincipalId(ticket: string): void {
    if (this.document.isDisposed()) {
      return;
    }
    const attr = extractTicketAttribution(ticket);
    if (attr === null) {
      return;
    }
    if (attr.sub !== null) {
      const current = this.document.principalId();
      if (
        current === null ||
        (this.autoStampedPrincipalId !== null &&
          current === this.autoStampedPrincipalId)
      ) {
        this.document.setPrincipalId(attr.sub);
        this.autoStampedPrincipalId = attr.sub;
      }
    }
    if (attr.origin !== null) {
      const currentOrigin = this.document.origin();
      if (
        currentOrigin === null ||
        (this.autoStampedOrigin !== null &&
          currentOrigin === this.autoStampedOrigin)
      ) {
        this.document.setOrigin(attr.origin);
        this.autoStampedOrigin = attr.origin;
      }
    }
    if (attr.actingFor !== null) {
      const currentActingFor = this.document.actingFor();
      if (
        currentActingFor === null ||
        (this.autoStampedActingFor !== null &&
          currentActingFor === this.autoStampedActingFor)
      ) {
        this.document.setActingFor(attr.actingFor);
        this.autoStampedActingFor = attr.actingFor;
      }
    }
  }

  private resolveWebSocketProtocolsSyncOrAsync(
    ticketProvider?: ArcaRoomTicketProvider,
  ):
    | { readonly protocols: string[]; readonly ticket: string | null }
    | PromiseLike<{
        readonly protocols: string[];
        readonly ticket: string | null;
      }> {
    if (ticketProvider === undefined) {
      return { protocols: buildArcaWebSocketProtocols(), ticket: null };
    }
    if (typeof ticketProvider === "string") {
      return {
        protocols: buildArcaWebSocketProtocols(ticketProvider),
        ticket: ticketProvider,
      };
    }
    const result = ticketProvider();
    if (
      typeof result === "object" &&
      result !== null &&
      "then" in result &&
      typeof result.then === "function"
    ) {
      return result.then((resolved) => ({
        protocols: buildArcaWebSocketProtocols(resolved),
        ticket: resolved,
      }));
    }
    const resolved = result as string;
    return {
      protocols: buildArcaWebSocketProtocols(resolved),
      ticket: resolved,
    };
  }

  private openSessionAndSync(
    url: string,
    opts: {
      readonly forceSnapshotResync: boolean;
      readonly ticket?: ArcaRoomTicketProvider;
      readonly onSnapshotReplaced?: () => void;
    },
  ): Promise<ArcaRelaySyncSnapshot> {
    const officialRegistrySha256Hex = this.document.officialRegistrySha256Hex();
    const stateProfiles = this.document.stateProfiles();
    const generation = (this.connectGeneration += 1);
    const effectiveTicket =
      opts.ticket !== undefined ? opts.ticket : this.defaultTicketProvider;
    this.lastConnectUrl = url;
    this.activeTicketProvider = effectiveTicket;
    this.cancelAutoReconnectTimer();

    this.clearInboundAtomicGroups();
    this.abortActiveCatchUp(
      createArcaError("Disconnected", "Relay sync session reconnecting"),
    );
    this.teardownSocket(this.status === "connected");
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();

    this.status = "connecting";
    this.lastError = null;
    this.lastTerminalNack = null;
    this.lineage = null;
    this.publish();

    if (
      this.deviceActorManager !== null &&
      this.activeDeviceLease !== null &&
      (this.deviceLeaseAmbiguous ||
        this.localCommitBeforeCatchUp ||
        this.deviceLeaseHasRejectedWrite ||
        (!this.document.isDisposed() &&
          this.document.pendingOutboundChangeCount() > 0))
    ) {
      this.markDeviceLeaseAmbiguousForce(false);
      this.releaseDeviceLease();
    }

    const proceedAfterLease = (): Promise<ArcaRelaySyncSnapshot> => {
      if (this.connectGeneration !== generation) {
        return Promise.reject(
          createArcaError(
            "Disconnected",
            "Relay sync session disconnected before opening WebSocket",
          ),
        );
      }
      let resolvedOrPromise:
        | { readonly protocols: string[]; readonly ticket: string | null }
        | PromiseLike<{
            readonly protocols: string[];
            readonly ticket: string | null;
          }>;
      try {
        resolvedOrPromise =
          this.resolveWebSocketProtocolsSyncOrAsync(effectiveTicket);
      } catch (error) {
        if (this.connectGeneration !== generation) {
          return Promise.reject(
            createArcaError(
              "Disconnected",
              "Relay sync session disconnected while resolving room ticket",
            ),
          );
        }
        if (
          this.shouldRetryTicketError(error) &&
          this.scheduleAutoReconnect(this.formatErrorMessage(error))
        ) {
          return Promise.reject(error);
        }
        this.releaseDeviceLease();
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
        return Promise.reject(error);
      }

      if ("protocols" in resolvedOrPromise) {
        if (this.connectGeneration !== generation) {
          return Promise.reject(
            createArcaError(
              "Disconnected",
              "Relay sync session disconnected before opening WebSocket",
            ),
          );
        }
        if (resolvedOrPromise.ticket !== null) {
          this.applyTicketPrincipalId(resolvedOrPromise.ticket);
        }
        return this.openSocketAndHandshake(
          url,
          resolvedOrPromise.protocols,
          generation,
          {
            officialRegistrySha256Hex,
            stateProfiles,
            forceSnapshotResync: opts.forceSnapshotResync,
            onSnapshotReplaced: opts.onSnapshotReplaced,
          },
        );
      }

      return Promise.resolve(resolvedOrPromise).then(
        (resolved) => {
          if (this.connectGeneration !== generation) {
            throw createArcaError(
              "Disconnected",
              "Relay sync session disconnected before opening WebSocket",
            );
          }
          if (resolved.ticket !== null) {
            this.applyTicketPrincipalId(resolved.ticket);
          }
          return this.openSocketAndHandshake(
            url,
            resolved.protocols,
            generation,
            {
              officialRegistrySha256Hex,
              stateProfiles,
              forceSnapshotResync: opts.forceSnapshotResync,
              onSnapshotReplaced: opts.onSnapshotReplaced,
            },
          );
        },
        (error: unknown) => {
          if (this.connectGeneration !== generation) {
            throw createArcaError(
              "Disconnected",
              "Relay sync session disconnected while resolving room ticket",
            );
          }
          if (
            this.shouldRetryTicketError(error) &&
            this.scheduleAutoReconnect(this.formatErrorMessage(error))
          ) {
            throw error;
          }
          this.releaseDeviceLease();
          this.status = "failed";
          this.lastError = this.formatErrorMessage(error);
          this.publish();
          throw error;
        },
      );
    };

    if (this.deviceActorManager !== null && this.activeDeviceLease === null) {
      return this.deviceActorManager
        .acquire(this.documentIdHex, this.scopeIdHex)
        .then(async (lease) => {
          if (this.connectGeneration !== generation) {
            await lease.release();
            throw createArcaError(
              "Disconnected",
              "Relay sync session disconnected while acquiring device actor lease",
            );
          }
          this.activeDeviceLease = lease;
          this.installedDeviceActorIdHex = null;
          this.deviceLeaseCaughtUp = false;
          this.deviceLeaseAmbiguous = false;
          this.deviceLeaseHasRejectedWrite = false;
          this.localCommitBeforeCatchUp =
            !this.document.isDisposed() &&
            this.document.pendingOutboundChangeCount() > 0;
          if (this.localCommitBeforeCatchUp) {
            const prevLeaseActor = lease.actorIdHex;
            await lease.onLocalCommitBeforeCatchUp();
            if (
              !this.document.isDisposed() &&
              this.document.ids.actorIdHex === prevLeaseActor
            ) {
              try {
                this.document.setActor(lease.actorIdHex);
                this.installedDeviceActorIdHex = lease.actorIdHex;
              } catch {
                this.deviceLeaseAmbiguous = true;
                void lease.markAmbiguous();
              }
            }
          }
          return proceedAfterLease();
        });
    }

    return proceedAfterLease();
  }

  private openSocketAndHandshake(
    url: string,
    protocols: readonly string[],
    _generation: number,
    opts: {
      readonly officialRegistrySha256Hex: string;
      readonly stateProfiles: readonly string[];
      readonly forceSnapshotResync: boolean;
      readonly onSnapshotReplaced?: () => void;
    },
  ): Promise<ArcaRelaySyncSnapshot> {
    const { officialRegistrySha256Hex, stateProfiles } = opts;
    this.connectedAtMs = null;
    let ws: WebSocketLike;
    try {
      ws = this.webSocketFactory(url, protocols);
    } catch (error) {
      this.releaseDeviceLease();
      this.status = "failed";
      this.lastError = this.formatErrorMessage(error);
      this.publish();
      return Promise.reject(error);
    }
    ws.binaryType = "arraybuffer";
    this.socket = ws;

    return new Promise<ArcaRelaySyncSnapshot>((resolve, reject) => {
      let handshakeCompleted = false;
      let connectSettled = false;
      let inboundChain: Promise<void> = Promise.resolve();
      const helloRequestId = this.allocateRequestId();
      const sendRelayDeviceId =
        this.relayDeviceId !== null &&
        (this.activeDeviceLease === null ||
          !this.activeDeviceLease.holdsExclusiveLock);
      const clientHello = createClientHelloFrame({
        sessionIdHex: this.sessionIdHex,
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId: helloRequestId,
        maxFrameBytes: this.localMaxFrameBytes,
        officialRegistrySha256Hex,
        stateProfiles,
        ...(sendRelayDeviceId ? { deviceId: this.relayDeviceId } : {}),
      });

      const resolveConnect = (snap: ArcaRelaySyncSnapshot) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        resolve(snap);
      };

      const failHandshake = (
        reason: string,
        err?: unknown,
        retryable = false,
        terminalNack: ArcaRelayNackError | null = null,
      ) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        this.clearInboundAtomicGroups();
        this.teardownSocket(false);
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        if (!(retryable && this.scheduleAutoReconnect(reason))) {
          if (terminalNack !== null) {
            this.lastTerminalNack = terminalNack;
          }
          this.releaseDeviceLease();
          this.status = "failed";
          this.lastError = reason;
          this.publish();
        }
        reject(err ?? createArcaError("RelayHandshakeFailed", reason));
      };

      const onOpen = () => {
        if (this.socket !== ws) {
          return;
        }
        try {
          const encoded = encodeWireFrame(clientHello);
          ws.send(encoded);
        } catch (error) {
          failHandshake("Failed to encode/send ClientHello", error);
        }
      };

      const onMessage = (rawEvent: unknown) => {
        if (this.socket !== ws) {
          return;
        }
        const event = rawEvent as WebSocketMessageEventLike;
        inboundChain = inboundChain
          .then(() => extractBinaryFrameData(event.data))
          .then((bytes) => {
            if (this.socket !== ws) {
              return;
            }
            if (!bytes) {
              if (!handshakeCompleted) {
                failHandshake(
                  "Relay returned non-binary WebSocket message during handshake",
                );
              }
              return;
            }
            const frame = decodeWireFrame(bytes);
            if (!handshakeCompleted) {
              if (frame.payload.kind === "nack") {
                if (frame.payload.code === "DocumentSealed") {
                  this.applyDocumentSealedDiagnostic(frame.payload.diagnostic);
                }
                const error = createRelayNackError(
                  frame.payload,
                  "Relay rejected ClientHello",
                );
                const retryNack = this.shouldRetryNack(frame.payload.code);
                failHandshake(
                  error.message,
                  error,
                  retryNack,
                  isTransientNackCode(frame.payload.code) ? null : error,
                );
                return;
              }
              validateServerHello(frame, clientHello);
              if (frame.payload.kind !== "serverHello") {
                failHandshake("Expected ServerHello payload");
                return;
              }
              handshakeCompleted = true;
              this.negotiatedMaxFrameBytes = Math.min(
                this.localMaxFrameBytes,
                frame.payload.maxFrameBytes,
              );
              this.serverStateHashHex = frame.payload.stateHashHex;
              const deferredFlushed = this.flushDeferredRelayActorRotation();
              this.pendingRelayAssignedActorIdHex = sendRelayDeviceId
                ? (frame.payload.assignedActorIdHex ?? null)
                : null;
              if (deferredFlushed) {
                this.installedRelayActorIdHex = null;
                this.relayAssignedActorBlocked = false;
              } else {
                if (
                  this.pendingRelayAssignedActorIdHex !== null &&
                  this.deferredRelayActorRotationTarget ===
                    this.pendingRelayAssignedActorIdHex
                ) {
                  let replacement = randomNonZeroId16Hex();
                  while (
                    replacement === this.pendingRelayAssignedActorIdHex ||
                    replacement === this.installedRelayActorIdHex
                  ) {
                    replacement = randomNonZeroId16Hex();
                  }
                  this.deferredRelayActorRotationTarget = replacement;
                }
                this.relayAssignedActorBlocked = true;
              }
              if (
                deferredFlushed &&
                this.pendingRelayAssignedActorIdHex !== null &&
                !this.document.isDisposed() &&
                this.document.ids.actorIdHex ===
                  this.pendingRelayAssignedActorIdHex &&
                (opts.forceSnapshotResync ||
                  frame.payload.stateHashHex !== this.document.stateHashHex() ||
                  this.document.pendingOutboundChangeCount() > 0)
              ) {
                let replacement = randomNonZeroId16Hex();
                while (replacement === this.pendingRelayAssignedActorIdHex) {
                  replacement = randomNonZeroId16Hex();
                }
                try {
                  this.document.setActor(replacement);
                } catch {
                  this.installedRelayActorIdHex =
                    this.pendingRelayAssignedActorIdHex;
                  this.deferredRelayActorRotationTarget = replacement;
                  this.relayAssignedActorBlocked = true;
                }
              }

              if (!opts.forceSnapshotResync) {
                const localHash = this.document.stateHashHex();
                this.lastLocalStateHashHex = localHash;
                if (frame.payload.stateHashHex === localHash) {
                  this.markConnected();
                  this.isRefreshingToken = false;
                  this.lastTerminalNack = null;
                  this.lastError = null;
                  this.publish();
                  this.flushOutboundChanges();
                  resolveConnect(this.currentSnapshot);
                  return;
                }
              }

              void this.startCatchUpExchange(ws, {
                mode: opts.forceSnapshotResync ? "snapshot" : "auto",
                isResync: opts.forceSnapshotResync,
                onSnapshotReplaced: opts.onSnapshotReplaced,
              }).then(
                (snap) => {
                  this.isRefreshingToken = false;
                  resolveConnect(snap);
                },
                (catchUpErr: unknown) => {
                  if (!connectSettled) {
                    connectSettled = true;
                    reject(catchUpErr);
                  }
                },
              );
              return;
            }
            this.handleInboundFrame(ws, frame);
          })
          .catch((error: unknown) => {
            if (this.socket !== ws) {
              return;
            }
            const msg = this.formatErrorMessage(error);
            if (!handshakeCompleted) {
              failHandshake(msg, error);
            } else if (this.activeCatchUp !== null) {
              this.failActiveCatchUpProtocol(msg, error);
            } else {
              this.markDeviceLeaseAmbiguousIfUnacked();
              this.clearInboundAtomicGroups();
              this.pendingQuiescentCheck = false;
              this.cancelPendingRetry();
              this.requeueInFlightChanges();
              this.teardownSocket(false);
              this.releaseDeviceLease();
              this.peerPresenceMap.clear();
              this.peerPresenceSequences.clear();
              if (this.status !== "diverged") {
                this.status = "failed";
              }
              this.lastError = msg;
              this.publish();
            }
          });
      };

      const onError = () => {
        if (this.socket !== ws) {
          return;
        }
        this.markDeviceLeaseAmbiguousIfUnacked();
        this.clearInboundAtomicGroups();
        this.pendingQuiescentCheck = false;
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        if (!handshakeCompleted) {
          failHandshake(
            "WebSocket transport error during handshake",
            undefined,
            true,
          );
        } else if (this.activeCatchUp !== null) {
          this.failActiveCatchUpProtocol(
            "WebSocket transport error during catch-up",
            createArcaError(
              "Disconnected",
              "WebSocket transport error during catch-up",
            ),
            true,
          );
        } else {
          this.teardownSocket(false);
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          if (this.status !== "diverged") {
            if (this.scheduleAutoReconnect("WebSocket transport error")) {
              return;
            }
            this.releaseDeviceLease();
            this.status = "failed";
            this.lastError = "WebSocket transport error";
          }
          this.publish();
        }
      };

      const onClose = () => {
        if (this.socket !== ws) {
          return;
        }
        this.markDeviceLeaseAmbiguousIfUnacked();
        this.rotateAwayFromRelayAssignedActor(true);
        this.clearInboundAtomicGroups();
        this.socket = null;
        this.detachSocketListeners = null;
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        this.pendingQuiescentCheck = false;
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        this.rejectAllControlRequests(
          createArcaError(
            "Disconnected",
            "WebSocket closed before receiving response",
          ),
        );
        if (!handshakeCompleted) {
          failHandshake(
            "WebSocket closed before ServerHello handshake",
            undefined,
            true,
          );
        } else if (this.activeCatchUp !== null) {
          const active = this.activeCatchUp;
          this.activeCatchUp = null;
          if (!this.scheduleAutoReconnect("WebSocket closed during catch-up")) {
            this.releaseDeviceLease();
            if (this.status !== "failed" && this.status !== "diverged") {
              this.status = this.status === "connecting" ? "failed" : "disconnected";
              this.lastError = "WebSocket closed during catch-up";
            }
            this.publish();
          }
          active.reject(
            createArcaError("Disconnected", "WebSocket closed during catch-up"),
          );
        } else if (this.status === "connected") {
          if (this.scheduleAutoReconnect("WebSocket closed unexpectedly")) {
            return;
          }
          this.releaseDeviceLease();
          this.status = "disconnected";
          this.publish();
        } else {
          this.releaseDeviceLease();
          this.publish();
        }
      };

      ws.addEventListener("open", onOpen);
      ws.addEventListener("message", onMessage);
      ws.addEventListener("error", onError);
      ws.addEventListener("close", onClose);
      this.detachSocketListeners = () => {
        ws.removeEventListener("open", onOpen);
        ws.removeEventListener("message", onMessage);
        ws.removeEventListener("error", onError);
        ws.removeEventListener("close", onClose);
      };
    });
  }

  private startCatchUpExchange(
    ws: WebSocketLike,
    params: {
      readonly mode: ArcaCatchUpMode;
      readonly isResync: boolean;
      readonly onSnapshotReplaced?: () => void;
    },
  ): Promise<ArcaRelaySyncSnapshot> {
    const requestId = this.allocateRequestId();
    const summary =
      params.mode === "snapshot" && params.isResync
        ? { actorMax: [] as const, headsHex: [] as const }
        : this.document.versionSummary();
    const versionSummaryFrame = createVersionSummaryFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      mode: params.mode,
      actorMax: summary.actorMax,
      headsHex: summary.headsHex,
    });

    return new Promise<ArcaRelaySyncSnapshot>((resolve, reject) => {
      const state: ActiveCatchUpState = {
        requestId,
        mode: params.mode,
        isResync: params.isResync,
        snapshotStart: null,
        snapshotBuffer: null,
        snapshotOffset: 0,
        snapshotComplete: false,
        catchUpBatchStarted: false,
        catchUpChanges: [],
        bufferedFanout: [],
        onSnapshotReplaced: params.onSnapshotReplaced,
        resolve,
        reject,
      };
      this.activeCatchUp = state;
      try {
        ws.send(encodeWireFrame(versionSummaryFrame));
      } catch (error) {
        this.activeCatchUp = null;
        this.markDeviceLeaseAmbiguousIfUnacked();
        this.clearInboundAtomicGroups();
        this.teardownSocket(false);
        this.releaseDeviceLease();
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        this.status = "failed";
        this.lastError = "Failed to send VersionSummary";
        this.publish();
        reject(error);
      }
    });
  }

  private handleCatchUpFrame(ws: WebSocketLike, frame: ArcaWireFrame): void {
    const active = this.activeCatchUp;
    if (!active) {
      return;
    }
    switch (frame.payload.kind) {
      case "ping": {
        const pong = createPongFrame({
          sessionIdHex: this.sessionIdHex,
          documentIdHex: this.documentIdHex,
          scopeIdHex: this.scopeIdHex,
          requestId: frame.requestId,
        });
        ws.send(encodeWireFrame(pong));
        return;
      }
      case "pong":
        return;
      case "presenceUpdate":
        this.recordPresenceUpdate(
          frame.sessionIdHex,
          frame.payload.sequence,
          frame.payload.body,
        );
        return;
      case "ack":
        this.recordAck(
          frame.requestId,
          frame.payload.durableIdsHex,
          frame.payload.existingIdsHex,
        );
        return;
      case "changeBatch":
        active.bufferedFanout.push(frame.payload.changes);
        return;
      case "scopeLineage":
        this.recordScopeLineage(frame.payload, frame.requestId);
        return;
      case "successorIdMapResponse":
        this.handleSuccessorIdMapResponse(frame.payload, frame.requestId);
        return;
      case "readResponse":
        this.handleReadResponse(frame.payload, frame.requestId);
        return;
      case "feedBatch":
        this.handleFeedBatch(frame.payload, frame.requestId);
        return;
      case "feedCursorExpired":
        this.handleFeedCursorExpired(frame.payload, frame.requestId);
        return;
      case "feedUnsubscribe":
        this.handleFeedUnsubscribe(frame.requestId);
        return;
      case "checkpointResponse":
        this.handleCheckpointResponse(frame.payload, frame.requestId);
        return;
      case "readStreamStart":
        this.handleReadStreamStart(frame.payload, frame.requestId);
        return;
      case "readStreamChunk":
        this.handleReadStreamChunk(frame.payload, frame.requestId);
        return;
      case "planReapplyResponse": {
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingControlRequests.get(frame.requestId);
        if (!pending || pending.kind !== "planReapply") {
          return;
        }
        this.pendingControlRequests.delete(frame.requestId);
        let plan: ArcaSuccessorReapplyPlan;
        try {
          plan = decodeSuccessorReapplyPlan(frame.payload.planBytes);
        } catch (error) {
          pending.reject(error);
          this.failActiveCatchUpProtocol(
            error instanceof Error ? error.message : String(error),
          );
          return;
        }
        pending.resolve(
          Object.freeze({
            plan,
            planBytes: frame.payload.planBytes,
          }),
        );
        return;
      }
      case "nack": {
        if (
          frame.requestId !== null &&
          this.pendingControlRequests.has(frame.requestId)
        ) {
          this.handleNack(frame.requestId, frame.payload);
          return;
        }
        if (frame.requestId === active.requestId || frame.requestId === null) {
          const nackErr = createRelayNackError(
            frame.payload,
            "Relay rejected catch-up",
          );
          this.activeCatchUp = null;
          this.markDeviceLeaseAmbiguousIfUnacked();
          this.clearInboundAtomicGroups();
          this.cancelPendingRetry();
          this.requeueInFlightChanges();
          this.teardownSocket(false);
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          const retryNack = this.shouldRetryNack(frame.payload.code);
          const nackReason = `${frame.payload.code}: ${frame.payload.diagnostic}`;
          if (!(retryNack && this.scheduleAutoReconnect(nackReason))) {
            if (!isTransientNackCode(frame.payload.code)) {
              this.lastTerminalNack = nackErr;
            }
            this.releaseDeviceLease();
            this.lastError = nackReason;
            this.status = "failed";
            this.publish();
          }
          active.reject(nackErr);
          return;
        }
        this.handleNack(frame.requestId, frame.payload);
        return;
      }
      case "close": {
        this.activeCatchUp = null;
        this.markDeviceLeaseAmbiguousIfUnacked();
        this.clearInboundAtomicGroups();
        this.teardownSocket(false);
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        if (!this.scheduleAutoReconnect("Relay closed session during catch-up")) {
          this.releaseDeviceLease();
          if (this.status !== "failed" && this.status !== "diverged") {
            this.status = this.status === "connecting" ? "failed" : "disconnected";
            this.lastError = "Relay closed session during catch-up";
          }
          this.publish();
        }
        active.reject(
          createArcaError("Disconnected", "Relay closed session during catch-up"),
        );
        return;
      }
      case "snapshotStart": {
        this.clearInboundAtomicGroups();
        if (
          frame.requestId !== active.requestId ||
          active.snapshotStart !== null ||
          active.catchUpBatchStarted ||
          frame.payload.totalBytes < 1
        ) {
          this.failActiveCatchUpProtocol(
            "Unexpected SnapshotStart frame during catch-up",
          );
          return;
        }
        if (frame.payload.totalBytes > MAX_SNAPSHOT_BYTES) {
          const message = `SnapshotStart totalBytes exceeds the ${MAX_SNAPSHOT_BYTES}-byte snapshot limit`;
          this.failActiveCatchUpProtocol(
            message,
            createArcaError("LimitExceeded", message),
          );
          return;
        }
        active.snapshotStart = frame.payload;
        active.snapshotOffset = 0;
        active.snapshotComplete = false;
        return;
      }
      case "snapshotChunk": {
        if (
          frame.requestId !== active.requestId ||
          active.snapshotStart === null ||
          active.snapshotComplete
        ) {
          this.failActiveCatchUpProtocol(
            "Unexpected SnapshotChunk frame during catch-up",
          );
          return;
        }
        const chunk = frame.payload;
        if (
          chunk.offset !== active.snapshotOffset ||
          active.snapshotOffset + chunk.data.byteLength >
            active.snapshotStart.totalBytes
        ) {
          this.failActiveCatchUpProtocol(
            "SnapshotChunk offset or length out of bounds",
          );
          return;
        }
        // An announcement alone needs no buffer. Allocate only on the first valid chunk.
        active.snapshotBuffer ??= new Uint8Array(active.snapshotStart.totalBytes);
        active.snapshotBuffer.set(chunk.data, active.snapshotOffset);
        active.snapshotOffset += chunk.data.byteLength;
        if (chunk.done) {
          if (active.snapshotOffset !== active.snapshotStart.totalBytes) {
            this.failActiveCatchUpProtocol(
              "Final SnapshotChunk did not complete totalBytes",
            );
            return;
          }
          const actualBlobHashHex = computeSnapshotBlobHashHex(
            active.snapshotBuffer,
          );
          if (actualBlobHashHex !== active.snapshotStart.snapshotBlobHashHex) {
            this.failActiveCatchUpProtocol(
              `SnapshotBlobHash mismatch: expected=${active.snapshotStart.snapshotBlobHashHex} actual=${actualBlobHashHex}`,
            );
            return;
          }
          active.snapshotComplete = true;
        } else if (active.snapshotOffset >= active.snapshotStart.totalBytes) {
          this.failActiveCatchUpProtocol(
            "SnapshotChunk filled totalBytes without done=true",
          );
        }
        return;
      }
      case "catchUpBatch": {
        if (frame.requestId !== active.requestId) {
          this.failActiveCatchUpProtocol(
            "CatchUpBatch request_id mismatch during catch-up",
          );
          return;
        }
        if (active.snapshotStart !== null && !active.snapshotComplete) {
          this.failActiveCatchUpProtocol(
            "CatchUpBatch arrived before SnapshotChunk stream completed",
          );
          return;
        }
        active.catchUpBatchStarted = true;
        active.catchUpChanges.push(...frame.payload.changes);
        if (!frame.payload.done) {
          return;
        }

        if (active.snapshotStart !== null) {
          this.clearInboundAtomicGroups();
        } else {
          this.flushAllInboundAtomicGroups(true);
        }
        this.activeCatchUp = null;
        this.serverStateHashHex = frame.payload.stateHashHex;

        if (active.snapshotStart !== null) {
          this.pendingQuiescentCheck = false;
          this.requeueInFlightChanges();
          const localToKeep = active.isResync
            ? []
            : this.document.drainOutboundChanges();
          try {
            const replaced = this.document.replaceFromSnapshot(
              active.snapshotBuffer!,
              active.catchUpChanges,
              localToKeep,
              {
                expectedSnapshotStateHashHex: active.snapshotStart.stateHashHex,
                expectedTailStateHashHex: frame.payload.stateHashHex,
                requireNonDestructive: !active.isResync,
              },
            );
            this.lastLocalStateHashHex = replaced.finalStateHashHex;
          } catch (error) {
            if (!active.isResync && localToKeep.length > 0) {
              this.document.requeueOutboundChanges(localToKeep);
            }
            if (isArcaError(error) && error.code === "StateHashDiverged") {
              const divergedErr = error as typeof error & {
                readonly localStateHashHex?: unknown;
                readonly serverStateHashHex?: unknown;
              };
              const localHash =
                typeof divergedErr.localStateHashHex === "string"
                  ? divergedErr.localStateHashHex
                  : this.document.stateHashHex();
              const serverHash =
                typeof divergedErr.serverStateHashHex === "string"
                  ? divergedErr.serverStateHashHex
                  : frame.payload.stateHashHex;
              this.enterDivergedState(localHash, serverHash);
            } else if (
              isArcaError(error) &&
              error.code === "UnsupportedStateProfile"
            ) {
              this.failUnsupportedStateProfile(error.message);
            } else {
              this.markDeviceLeaseAmbiguousIfUnacked();
              this.clearInboundAtomicGroups();
              this.cancelPendingRetry();
              this.teardownSocket(false);
              this.releaseDeviceLease();
              this.peerPresenceMap.clear();
              this.peerPresenceSequences.clear();
              this.status = "failed";
              this.lastError = this.formatErrorMessage(error);
              this.publish();
            }
            active.reject(error);
            return;
          }
          active.onSnapshotReplaced?.();
        } else {
          if (active.isResync) {
            const err = createArcaError(
              "InvalidCbor",
              "Room resynchronization required SnapshotStart before CatchUpBatch",
            );
            this.markDeviceLeaseAmbiguousIfUnacked();
            this.clearInboundAtomicGroups();
            this.pendingQuiescentCheck = false;
            this.cancelPendingRetry();
            this.requeueInFlightChanges();
            this.teardownSocket(false);
            this.releaseDeviceLease();
            this.peerPresenceMap.clear();
            this.peerPresenceSequences.clear();
            this.status = "failed";
            this.lastError = err.message;
            this.publish();
            active.reject(err);
            return;
          }
          if (active.catchUpChanges.length > 0) {
            try {
              this.document.applyChanges(active.catchUpChanges);
            } catch (error) {
              if (
                isArcaError(error) &&
                error.code === "UnsupportedStateProfile"
              ) {
                this.failUnsupportedStateProfile(error.message);
                active.reject(error);
                return;
              }
              this.markDeviceLeaseAmbiguousIfUnacked();
              this.clearInboundAtomicGroups();
              this.pendingQuiescentCheck = false;
              this.cancelPendingRetry();
              this.requeueInFlightChanges();
              this.teardownSocket(false);
              this.releaseDeviceLease();
              this.peerPresenceMap.clear();
              this.peerPresenceSequences.clear();
              this.status = "failed";
              this.lastError = this.formatErrorMessage(error);
              this.publish();
              active.reject(error);
              return;
            }
          }
          if (
            this.document.pendingOutboundChangeCount() === 0 &&
            this.inFlightRequests.size === 0
          ) {
            this.pendingQuiescentCheck = false;
            const localHash = this.document.stateHashHex();
            this.lastLocalStateHashHex = localHash;
            if (localHash !== frame.payload.stateHashHex) {
              this.enterDivergedState(localHash, frame.payload.stateHashHex);
              active.reject(
                createArcaError(
                  "StateHashDiverged",
                  `CatchUpBatch state_hash mismatch: local=${localHash} server=${frame.payload.stateHashHex}`,
                ),
              );
              return;
            }
          } else {
            this.pendingQuiescentCheck = true;
          }
        }

        if (active.bufferedFanout.length > 0) {
          for (const fanoutBatch of active.bufferedFanout) {
            if (fanoutBatch.length > 0) {
              try {
                this.document.applyChanges(fanoutBatch);
              } catch (error) {
                if (
                  isArcaError(error) &&
                  error.code === "UnsupportedStateProfile"
                ) {
                  this.failUnsupportedStateProfile(error.message);
                  active.reject(error);
                  return;
                }
                this.markDeviceLeaseAmbiguousIfUnacked();
                this.clearInboundAtomicGroups();
                this.pendingQuiescentCheck = false;
                this.cancelPendingRetry();
                this.requeueInFlightChanges();
                this.teardownSocket(false);
                this.releaseDeviceLease();
                this.peerPresenceMap.clear();
                this.peerPresenceSequences.clear();
                this.status = "failed";
                this.lastError = this.formatErrorMessage(error);
                this.publish();
                active.reject(error);
                return;
              }
            }
            this.receivedFanoutBatches += 1;
          }
          if (
            this.document.pendingOutboundChangeCount() === 0 &&
            this.inFlightRequests.size === 0
          ) {
            const localHash = this.document.stateHashHex();
            this.lastLocalStateHashHex = localHash;
            this.serverStateHashHex = localHash;
          }
        }

        this.markConnected();
        this.lastTerminalNack = null;
        this.lastError = null;
        this.publish();
        this.flushOutboundChanges();
        active.resolve(this.currentSnapshot);
        return;
      }
      default:
        this.failActiveCatchUpProtocol(
          `Unexpected frame ${frame.payload.kind} during catch-up`,
        );
    }
  }

  private failActiveCatchUpProtocol(
    reason: string,
    err?: unknown,
    retryable = false,
  ): void {
    const active = this.activeCatchUp;
    this.activeCatchUp = null;
    this.markDeviceLeaseAmbiguousIfUnacked();
    this.clearInboundAtomicGroups();
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();
    this.teardownSocket(false);
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    if (!(retryable && this.scheduleAutoReconnect(reason))) {
      this.releaseDeviceLease();
      this.status = "failed";
      this.lastError = reason;
      this.publish();
    }
    if (active) {
      active.reject(err ?? createArcaError("InvalidCbor", reason));
    }
  }

  private abortActiveCatchUp(error: unknown): void {
    const active = this.activeCatchUp;
    if (!active) {
      return;
    }
    this.activeCatchUp = null;
    active.reject(error);
  }

  private failOutboundFrameLimit(pending: readonly Uint8Array[]): void {
    this.document.requeueOutboundChanges(pending);
    this.markDeviceLeaseAmbiguousIfUnacked();
    this.clearInboundAtomicGroups();
    this.cancelPendingRetry();
    this.requeueInFlightChanges();
    this.teardownSocket(false);
    this.releaseDeviceLease();
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.status = "failed";
    this.lastError =
      "LimitExceeded: outbound ChangeBatch exceeds negotiated max_frame_bytes";
    this.publish();
  }

  private enterDivergedState(
    localHashHex: string,
    serverHashHex: string,
  ): void {
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.markDeviceLeaseAmbiguousIfUnacked();
    this.clearInboundAtomicGroups();
    this.requeueInFlightChanges();
    this.teardownSocket(true);
    this.releaseDeviceLease();
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.lastLocalStateHashHex = localHashHex;
    this.serverStateHashHex = serverHashHex;
    this.status = "diverged";
    this.lastError = `StateHashDiverged: local=${localHashHex} server=${serverHashHex}`;
    this.publish();
  }

  private teardownSocket(sendCloseFrame: boolean): void {
    this.endTypingHold();
    this.presenceAfterTyping = null;
    this.rotateAwayFromRelayAssignedActor(true);
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    this.rejectAllControlRequests(
      createArcaError(
        "Disconnected",
        "Relay sync session closed before receiving response",
      ),
    );
    if (ws) {
      if (sendCloseFrame && ws.readyState === 1) {
        try {
          const closeFrame = createCloseFrame({
            sessionIdHex: this.sessionIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
          });
          ws.send(encodeWireFrame(closeFrame));
        } catch {
          // Ignore send errors during teardown.
        }
      }
      try {
        ws.close(1000, "client teardown");
      } catch {
        // Ignore close errors.
      }
    }
  }

  private handleNack(
    requestId: number | null,
    nackPayload: Extract<ArcaWireFramePayload, { kind: "nack" }>,
  ): void {
    if (nackPayload.code === "DocumentSealed") {
      this.applyDocumentSealedDiagnostic(nackPayload.diagnostic);
    }
    if (
      requestId !== null &&
      this.pendingControlRequests.has(requestId)
    ) {
      const pending = this.pendingControlRequests.get(requestId)!;
      this.pendingControlRequests.delete(requestId);
      this.activeReadStreams.delete(requestId);
      if (
        pending.kind === "feedSubscribe" &&
        this.activeFeedSubscription === pending.subscription
      ) {
        this.activeFeedSubscription = null;
      }
      if (pending.kind === "ack") {
        this.markDeviceLeaseAmbiguousForce(true);
        this.rotateAwayFromRelayAssignedActor(false);
      } else {
        this.markDeviceLeaseAmbiguousIfUnacked();
      }
      const err = createRelayNackError(nackPayload);
      this.lastError = `${nackPayload.code}: ${nackPayload.diagnostic}`;
      this.publish();
      pending.reject(err);
      return;
    }
    if (requestId !== null && !this.inFlightRequests.has(requestId)) {
      return;
    }
    this.markDeviceLeaseAmbiguousIfUnacked();
    this.pendingQuiescentCheck = false;
    this.requeueInFlightChanges();
    if (isTransientNackCode(nackPayload.code)) {
      this.rotateAwayFromRelayAssignedActor(false);
      this.lastError = `${nackPayload.code}: ${nackPayload.diagnostic}`;
      this.scheduleTransientRetry();
      this.publish();
      return;
    }
    if (nackPayload.code === "TokenExpired") {
      this.renewTicketBudgetAfterStableConnection();
    }
    if (
      nackPayload.code === "TokenExpired" &&
      typeof this.activeTicketProvider === "function" &&
      this.lastConnectUrl !== null &&
      !this.isRefreshingToken &&
      this.tokenRefreshAttempts < this.maxTokenRefreshAttempts
    ) {
      this.tokenRefreshAttempts += 1;
      this.isRefreshingToken = true;
      this.reconnectPending = true;
      this.isReconnecting = true;
      this.reconnectAttempt = 1;
      this.cancelPendingRetry();
      this.clearInboundAtomicGroups();
      const reconnectUrl = this.lastConnectUrl;
      const ticketProvider = this.activeTicketProvider;
      const expectedGen = this.connectGeneration;
      this.teardownSocket(false);
      this.peerPresenceMap.clear();
      this.peerPresenceSequences.clear();
      void this.openSessionAndSync(reconnectUrl, {
        forceSnapshotResync: false,
        ticket: ticketProvider,
      }).catch(() => {
        if (this.connectGeneration === expectedGen + 1) {
          this.isRefreshingToken = false;
        }
      });
      return;
    }
    this.cancelPendingRetry();
    this.clearInboundAtomicGroups();
    this.teardownSocket(false);
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    // SPEC-007: after SlowConsumer the relay closes and the peer reconnects and catches up.
    if (
      nackPayload.code === "SlowConsumer" &&
      this.scheduleAutoReconnect(`${nackPayload.code}: ${nackPayload.diagnostic}`)
    ) {
      return;
    }
    this.lastTerminalNack = createRelayNackError(nackPayload);
    this.lastError = `${nackPayload.code}: ${nackPayload.diagnostic}`;
    this.releaseDeviceLease();
    this.status = "failed";
    this.publish();
  }

  private rejectAllControlRequests(error: unknown): void {
    this.activeReadStreams.clear();
    this.activeFeedSubscription = null;
    if (this.pendingControlRequests.size === 0) {
      return;
    }
    const entries = [...this.pendingControlRequests.values()];
    this.pendingControlRequests.clear();
    for (const pending of entries) {
      pending.reject(error);
    }
  }

  private applyDocumentSealedDiagnostic(diagnostic: string): void {
    const parsed = parseDocumentSealedDiagnostic(diagnostic);
    if (parsed === null) {
      return;
    }
    if (
      this.lineage?.seal !== null &&
      this.lineage?.seal !== undefined &&
      this.lineage.seal.successorDocumentIdHex ===
        parsed.successorDocumentIdHex &&
      this.lineage.seal.successorScopeIdHex === parsed.successorScopeIdHex &&
      this.lineage.seal.sealedHeadsHex.length > 0
    ) {
      return;
    }
    const seal: ArcaDocumentSeal = Object.freeze({
      successorDocumentIdHex: parsed.successorDocumentIdHex,
      successorScopeIdHex: parsed.successorScopeIdHex,
      sealedStateHashHex:
        parsed.sealedStateHashHex ??
        this.serverStateHashHex ??
        "0".repeat(64),
      sealedHeadsHex: this.lineage?.seal?.sealedHeadsHex ?? Object.freeze([]),
    });
    this.lineage =
      this.lineage?.successorIdMapBytes != null &&
      this.lineage?.successorIdMap != null
        ? Object.freeze({
            predecessor: this.lineage?.predecessor ?? null,
            seal,
            successorIdMapBytes: this.lineage.successorIdMapBytes,
            successorIdMap: this.lineage.successorIdMap,
          })
        : Object.freeze({
            predecessor: this.lineage?.predecessor ?? null,
            seal,
          });
  }

  private recordScopeLineage(
    payload: Extract<ArcaWireFramePayload, { kind: "scopeLineage" }>,
    requestId: number | null,
  ): void {
    const nextLineage: ArcaScopeLineage =
      payload.successorIdMapBytes != null && payload.successorIdMap != null
        ? Object.freeze({
            predecessor: payload.predecessor,
            seal: payload.seal,
            successorIdMapBytes: payload.successorIdMapBytes,
            successorIdMap: payload.successorIdMap,
          })
        : Object.freeze({
            predecessor: payload.predecessor,
            seal: payload.seal,
          });
    this.lineage = nextLineage;
    if (requestId !== null) {
      const pending = this.pendingControlRequests.get(requestId);
      if (pending && pending.kind === "lineage") {
        this.pendingControlRequests.delete(requestId);
        this.publish();
        pending.resolve(nextLineage);
        return;
      }
    }
    this.publish();
    if (requestId === null) {
      const sub = this.activeFeedSubscription;
      if (sub?.onLineage !== undefined) {
        try {
          sub.onLineage(nextLineage);
        } catch (error) {
          this.lastError = this.formatErrorMessage(error);
          this.publish();
        }
      }
    }
  }

  private handleSuccessorIdMapResponse(
    payload: Extract<ArcaWireFramePayload, { kind: "successorIdMapResponse" }>,
    requestId: number | null,
  ): void {
    if (requestId === null) {
      return;
    }
    const pending = this.pendingControlRequests.get(requestId);
    if (!pending || pending.kind !== "successorIdMap") {
      return;
    }
    this.pendingControlRequests.delete(requestId);
    this.activeReadStreams.delete(requestId);
    let successorIdMap: ArcaSuccessorIdMap;
    try {
      successorIdMap = decodeSuccessorIdMap(payload.mapBytes);
    } catch (error) {
      pending.reject(error);
      return;
    }
    pending.resolve(
      Object.freeze({
        sealedStateHashHex: payload.sealedStateHashHex,
        successorDocumentIdHex: payload.successorDocumentIdHex,
        successorScopeIdHex: payload.successorScopeIdHex,
        mapBytes: payload.mapBytes,
        successorIdMap,
      }),
    );
  }

  private handleReadResponse(
    payload: Extract<ArcaWireFramePayload, { kind: "readResponse" }>,
    requestId: number | null,
  ): void {
    if (requestId === null) {
      return;
    }
    const pending = this.pendingControlRequests.get(requestId);
    if (!pending || pending.kind !== "read") {
      return;
    }
    this.pendingControlRequests.delete(requestId);
    this.activeReadStreams.delete(requestId);
    pending.resolve(
      Object.freeze({
        stateHashHex: payload.stateHashHex,
        viewBytes: payload.viewBytes,
        ...(payload.ingestCursor !== undefined && payload.ingestCursor !== null
          ? { ingestCursor: payload.ingestCursor }
          : {}),
        ...(payload.logIdHex !== undefined && payload.logIdHex !== null
          ? { logIdHex: payload.logIdHex }
          : {}),
        ...(payload.globalFeedCursor !== undefined &&
        payload.globalFeedCursor !== null
          ? { globalFeedCursor: payload.globalFeedCursor }
          : {}),
      }),
    );
  }

  private handleFeedBatch(
    payload: Extract<ArcaWireFramePayload, { kind: "feedBatch" }>,
    requestId: number | null,
  ): void {
    const batch: ArcaFeedBatch = Object.freeze({
      entries: payload.entries,
      nextCursor: payload.nextCursor,
      caughtUp: payload.caughtUp,
      stateHashHex: payload.stateHashHex,
      ...(payload.logIdHex !== undefined ? { logIdHex: payload.logIdHex } : {}),
    });
    if (requestId !== null) {
      const pending = this.pendingControlRequests.get(requestId);
      if (
        !pending ||
        pending.kind !== "feedSubscribe" ||
        this.activeFeedSubscription !== pending.subscription
      ) {
        return;
      }
      if (batch.caughtUp) {
        this.pendingControlRequests.delete(requestId);
        pending.subscription.caughtUp = true;
        try {
          pending.subscription.onBatch(batch);
        } catch (error) {
          if (this.activeFeedSubscription === pending.subscription) {
            this.activeFeedSubscription = null;
            if (this.status === "connected" && this.socket) {
              void this.unsubscribeFeed().catch(() => {});
            }
          }
          pending.reject(error);
          return;
        }
        pending.resolve(
          Object.freeze({
            status: "caughtUp" as const,
            batch,
            nextCursor: batch.nextCursor,
            stateHashHex: batch.stateHashHex,
            ...(batch.logIdHex !== undefined ? { logIdHex: batch.logIdHex } : {}),
          }),
        );
      } else {
        try {
          pending.subscription.onBatch(batch);
        } catch (error) {
          this.pendingControlRequests.delete(requestId);
          if (this.activeFeedSubscription === pending.subscription) {
            this.activeFeedSubscription = null;
            if (this.status === "connected" && this.socket) {
              void this.unsubscribeFeed().catch(() => {});
            }
          }
          pending.reject(error);
          return;
        }
      }
    } else {
      const sub = this.activeFeedSubscription;
      if (sub !== null && sub.caughtUp) {
        try {
          sub.onBatch(batch);
        } catch (error) {
          this.lastError = this.formatErrorMessage(error);
          this.publish();
        }
      }
    }
  }

  private handleFeedCursorExpired(
    payload: Extract<ArcaWireFramePayload, { kind: "feedCursorExpired" }>,
    requestId: number | null,
  ): void {
    if (requestId === null) {
      return;
    }
    const pending = this.pendingControlRequests.get(requestId);
    if (!pending || pending.kind !== "feedSubscribe") {
      return;
    }
    this.pendingControlRequests.delete(requestId);
    if (this.activeFeedSubscription === pending.subscription) {
      this.activeFeedSubscription = null;
    }
    const expired: ArcaFeedCursorExpired = Object.freeze({
      prunedThroughCursor: payload.prunedThroughCursor,
      latestCursor: payload.latestCursor,
      stateHashHex: payload.stateHashHex,
      ...(payload.logIdHex !== undefined ? { logIdHex: payload.logIdHex } : {}),
    });
    try {
      pending.subscription.onCursorExpired?.(expired);
    } catch (error) {
      pending.reject(error);
      return;
    }
    pending.resolve(
      Object.freeze({
        status: "cursorExpired" as const,
        expired,
        prunedThroughCursor: expired.prunedThroughCursor,
        latestCursor: expired.latestCursor,
        stateHashHex: expired.stateHashHex,
        ...(expired.logIdHex !== undefined ? { logIdHex: expired.logIdHex } : {}),
      }),
    );
  }

  private handleFeedUnsubscribe(requestId: number | null): void {
    if (requestId === null) {
      return;
    }
    const pending = this.pendingControlRequests.get(requestId);
    if (!pending || pending.kind !== "feedUnsubscribe") {
      return;
    }
    this.pendingControlRequests.delete(requestId);
    if (
      this.activeFeedSubscription !== null &&
      this.activeFeedSubscription.subscribeRequestId <
        pending.unsubscribeRequestId
    ) {
      const staleSubReqId = this.activeFeedSubscription.subscribeRequestId;
      this.activeFeedSubscription = null;
      const staleSubPending = this.pendingControlRequests.get(staleSubReqId);
      if (staleSubPending && staleSubPending.kind === "feedSubscribe") {
        this.pendingControlRequests.delete(staleSubReqId);
        staleSubPending.reject(
          createArcaError(
            "Disconnected",
            "Feed subscription unsubscribed before reaching caught-up state",
          ),
        );
      }
    }
    pending.resolve();
  }

  private handleCheckpointResponse(
    payload: Extract<ArcaWireFramePayload, { kind: "checkpointResponse" }>,
    requestId: number | null,
  ): void {
    if (requestId === null) {
      return;
    }
    const pending = this.pendingControlRequests.get(requestId);
    if (!pending) {
      return;
    }
    const resp = payload.response;
    if (pending.kind === "checkpointCreate" && resp.kind === "created") {
      this.pendingControlRequests.delete(requestId);
      pending.resolve(resp.checkpoint);
    } else if (pending.kind === "checkpointList" && resp.kind === "listed") {
      this.pendingControlRequests.delete(requestId);
      pending.resolve([...resp.checkpoints]);
    } else if (pending.kind === "checkpointDelete" && resp.kind === "deleted") {
      this.pendingControlRequests.delete(requestId);
      pending.resolve(
        Object.freeze({
          checkpointIdHex: resp.checkpointIdHex,
          deleted: resp.deleted,
        }),
      );
    } else if (
      pending.kind === "checkpointCreate" ||
      pending.kind === "checkpointList" ||
      pending.kind === "checkpointDelete"
    ) {
      this.pendingControlRequests.delete(requestId);
      pending.reject(
        createArcaError(
          "ProtocolError",
          `Mismatched CheckpointResponse variant ${resp.kind} for ${pending.kind}`,
        ),
      );
    }
  }

  private handleReadStreamStart(
    payload: Extract<ArcaWireFramePayload, { kind: "readStreamStart" }>,
    requestId: number | null,
  ): void {
    if (requestId === null) {
      return;
    }
    const pending = this.pendingControlRequests.get(requestId);
    if (
      !pending ||
      (pending.kind !== "successorIdMap" && pending.kind !== "read")
    ) {
      return;
    }
    if (
      payload.totalBytes < 1 ||
      payload.totalBytes > MAX_READ_STREAM_BYTES ||
      this.activeReadStreams.has(requestId)
    ) {
      this.pendingControlRequests.delete(requestId);
      this.activeReadStreams.delete(requestId);
      pending.reject(
        createArcaError("ProtocolError", "Invalid or duplicate ReadStreamStart"),
      );
      return;
    }
    this.activeReadStreams.set(requestId, {
      stateHashHex: payload.stateHashHex,
      totalBytes: payload.totalBytes,
      viewSha256Hex: payload.viewSha256Hex,
      ...(payload.ingestCursor !== undefined && payload.ingestCursor !== null
        ? { ingestCursor: payload.ingestCursor }
        : {}),
      ...(payload.logIdHex !== undefined && payload.logIdHex !== null
        ? { logIdHex: payload.logIdHex }
        : {}),
      ...(payload.globalFeedCursor !== undefined &&
      payload.globalFeedCursor !== null
        ? { globalFeedCursor: payload.globalFeedCursor }
        : {}),
      buffer: new Uint8Array(payload.totalBytes),
      receivedBytes: 0,
    });
  }

  private handleReadStreamChunk(
    payload: Extract<ArcaWireFramePayload, { kind: "readStreamChunk" }>,
    requestId: number | null,
  ): void {
    if (requestId === null) {
      return;
    }
    const stream = this.activeReadStreams.get(requestId);
    const pending = this.pendingControlRequests.get(requestId);
    if (!pending) {
      return;
    }
    if (!stream) {
      this.pendingControlRequests.delete(requestId);
      const err = createArcaError(
        "InvalidFrame",
        `Orphan ReadStreamChunk for request ${requestId} without preceding ReadStreamStart`,
      );
      this.lastError = err.message;
      this.publish();
      pending.reject(err);
      return;
    }
    if (pending.kind !== "successorIdMap" && pending.kind !== "read") {
      this.activeReadStreams.delete(requestId);
      this.pendingControlRequests.delete(requestId);
      const err = createArcaError(
        "InvalidFrame",
        `Unexpected ReadStreamChunk for non-stream request ${requestId}`,
      );
      this.lastError = err.message;
      this.publish();
      pending.reject(err);
      return;
    }
    if (
      payload.offset !== stream.receivedBytes ||
      payload.offset + payload.data.byteLength > stream.totalBytes
    ) {
      this.activeReadStreams.delete(requestId);
      this.pendingControlRequests.delete(requestId);
      pending.reject(
        createArcaError("ProtocolError", "ReadStreamChunk offset/length out of bounds"),
      );
      return;
    }
    stream.buffer.set(payload.data, payload.offset);
    stream.receivedBytes += payload.data.byteLength;
    if (!payload.done) {
      return;
    }
    this.activeReadStreams.delete(requestId);
    this.pendingControlRequests.delete(requestId);
    if (stream.receivedBytes !== stream.totalBytes) {
      pending.reject(
        createArcaError("ProtocolError", "ReadStream truncated before totalBytes"),
      );
      return;
    }
    const actualSha = sha256Hex(stream.buffer);
    if (actualSha !== stream.viewSha256Hex) {
      pending.reject(
        createArcaError(
          "ChecksumMismatch",
          `ReadStream SHA-256 mismatch: expected ${stream.viewSha256Hex}, got ${actualSha}`,
        ),
      );
      return;
    }
    if (pending.kind === "read") {
      pending.resolve(
        Object.freeze({
          stateHashHex: stream.stateHashHex,
          viewBytes: stream.buffer,
          ...(stream.ingestCursor !== undefined
            ? { ingestCursor: stream.ingestCursor }
            : {}),
          ...(stream.logIdHex !== undefined ? { logIdHex: stream.logIdHex } : {}),
          ...(stream.globalFeedCursor !== undefined
            ? { globalFeedCursor: stream.globalFeedCursor }
            : {}),
        }),
      );
      return;
    }
    let successorIdMap: ArcaSuccessorIdMap;
    try {
      successorIdMap = decodeSuccessorIdMap(stream.buffer);
    } catch (error) {
      pending.reject(error);
      return;
    }
    pending.resolve(
      Object.freeze({
        sealedStateHashHex: stream.stateHashHex,
        successorDocumentIdHex:
          this.lineage?.seal?.successorDocumentIdHex ?? null,
        successorScopeIdHex:
          this.lineage?.seal?.successorScopeIdHex ?? null,
        mapBytes: stream.buffer,
        successorIdMap,
      }),
    );
  }

  private applyChangesBatchSafely(changes: readonly Uint8Array[]): boolean {
    if (changes.length === 0 || this.document.isDisposed()) {
      return true;
    }
    try {
      this.document.applyChanges(changes);
      return true;
    } catch (error) {
      if (isArcaError(error) && error.code === "UnsupportedStateProfile") {
        this.failUnsupportedStateProfile(error.message);
        return false;
      }
      throw error;
    }
  }

  /**
   * Cancels every pending `arcanine.atomic-group.v1` flush timer and drops all
   * buffered inbound chunks without applying them.
   */
  private clearInboundAtomicGroups(): void {
    if (this.inboundAtomicGroups.size === 0) {
      this.inboundAtomicGroupsTotalBytes = 0;
      return;
    }
    for (const group of this.inboundAtomicGroups.values()) {
      if (group.timer !== null) {
        clearTimeout(group.timer);
        group.timer = null;
      }
    }
    this.inboundAtomicGroups.clear();
    this.inboundAtomicGroupsTotalBytes = 0;
  }

  private evictInboundAtomicGroupsForBudget(
    incomingBytes: number,
    addingNewGroup: boolean,
    protectKey?: string,
  ): boolean {
    const maxGroupsAllowed = addingNewGroup
      ? MAX_INBOUND_ATOMIC_GROUPS - 1
      : MAX_INBOUND_ATOMIC_GROUPS;
    while (
      this.inboundAtomicGroups.size > 0 &&
      (this.inboundAtomicGroups.size > maxGroupsAllowed ||
        this.inboundAtomicGroupsTotalBytes + incomingBytes >
          MAX_INBOUND_ATOMIC_GROUP_TOTAL_BYTES)
    ) {
      let oldestKey: string | null = null;
      for (const key of this.inboundAtomicGroups.keys()) {
        if (key !== protectKey) {
          oldestKey = key;
          break;
        }
      }
      if (oldestKey === null) {
        if (
          protectKey !== undefined &&
          this.inboundAtomicGroupsTotalBytes + incomingBytes >
            MAX_INBOUND_ATOMIC_GROUP_TOTAL_BYTES
        ) {
          if (!this.flushInboundAtomicGroupByKey(protectKey, true)) {
            return false;
          }
        }
        break;
      }
      if (!this.flushInboundAtomicGroupByKey(oldestKey, true)) {
        return false;
      }
    }
    return true;
  }

  private flushInboundAtomicGroupByKey(
    key: string,
    applyBuffered: boolean,
  ): boolean {
    const group = this.inboundAtomicGroups.get(key);
    if (!group) {
      return true;
    }
    this.inboundAtomicGroups.delete(key);
    this.inboundAtomicGroupsTotalBytes = Math.max(
      0,
      this.inboundAtomicGroupsTotalBytes - group.totalBytes,
    );
    if (group.timer !== null) {
      clearTimeout(group.timer);
      group.timer = null;
    }
    if (!applyBuffered || group.chunksByIndex.size === 0) {
      return true;
    }
    const ordered = [...group.chunksByIndex.entries()]
      .sort((a, b) => a[0] - b[0])
      .map((entry) => entry[1]);
    return this.applyChangesBatchSafely(ordered);
  }

  private flushAllInboundAtomicGroups(applyBuffered: boolean): boolean {
    if (this.inboundAtomicGroups.size === 0) {
      this.inboundAtomicGroupsTotalBytes = 0;
      return true;
    }
    const keys = [...this.inboundAtomicGroups.keys()];
    for (const key of keys) {
      if (!this.flushInboundAtomicGroupByKey(key, applyBuffered)) {
        return false;
      }
    }
    return true;
  }

  private flushActorInboundAtomicGroups(
    actorIdHex: string,
    exceptKey?: string,
  ): boolean {
    const matchingKeys: string[] = [];
    for (const [key, group] of this.inboundAtomicGroups.entries()) {
      if (group.actorIdHex === actorIdHex && key !== exceptKey) {
        matchingKeys.push(key);
      }
    }
    for (const key of matchingKeys) {
      if (!this.flushInboundAtomicGroupByKey(key, true)) {
        return false;
      }
    }
    return true;
  }

  private handleInboundChangeBatch(changes: readonly Uint8Array[]): void {
    const immediate: Uint8Array[] = [];
    const flushImmediate = (): boolean => {
      if (immediate.length === 0) {
        return true;
      }
      const batch = immediate.splice(0, immediate.length);
      return this.applyChangesBatchSafely(batch);
    };

    for (const change of changes) {
      const ext = extractAtomicGroupExtension(change);
      if (ext === null) {
        immediate.push(change);
        continue;
      }
      if (!flushImmediate()) {
        return;
      }
      const groupKey = `${ext.actorIdHex}:${ext.groupIdHex}`;
      if (!this.flushActorInboundAtomicGroups(ext.actorIdHex, groupKey)) {
        return;
      }
      const existing = this.inboundAtomicGroups.get(groupKey);
      if (existing === undefined) {
        if (
          ext.count > 1 &&
          ext.count <= RELAY_ATOMIC_GROUP_MAX_CHUNKS &&
          change.byteLength <= RELAY_ATOMIC_GROUP_MAX_BYTES &&
          change.byteLength <= MAX_INBOUND_ATOMIC_GROUP_TOTAL_BYTES
        ) {
          if (
            !this.evictInboundAtomicGroupsForBudget(change.byteLength, true)
          ) {
            return;
          }
          const chunksByIndex = new Map<number, Uint8Array>([
            [ext.index, new Uint8Array(change)],
          ]);
          const buf: RelayInboundAtomicGroupBuffer = {
            key: groupKey,
            actorIdHex: ext.actorIdHex,
            groupIdHex: ext.groupIdHex,
            count: ext.count,
            chunksByIndex,
            totalBytes: change.byteLength,
            timer: null,
          };
          const scheduledGeneration = this.connectGeneration;
          buf.timer = setTimeout(() => {
            buf.timer = null;
            if (
              this.connectGeneration !== scheduledGeneration ||
              this.inboundAtomicGroups.get(groupKey) !== buf
            ) {
              return;
            }
            this.flushInboundAtomicGroupByKey(groupKey, true);
            this.publish();
          }, this.atomicGroupFlushTimeoutMs);
          if (
            typeof buf.timer === "object" &&
            buf.timer !== null &&
            "unref" in buf.timer &&
            typeof (buf.timer as { unref?: () => void }).unref === "function"
          ) {
            (buf.timer as { unref: () => void }).unref();
          }
          this.inboundAtomicGroups.set(groupKey, buf);
          this.inboundAtomicGroupsTotalBytes += change.byteLength;
        } else {
          if (!this.applyChangesBatchSafely([change])) {
            return;
          }
        }
        continue;
      }

      if (
        existing.count === ext.count &&
        !existing.chunksByIndex.has(ext.index) &&
        existing.chunksByIndex.size + 1 <= RELAY_ATOMIC_GROUP_MAX_CHUNKS &&
        existing.totalBytes + change.byteLength <= RELAY_ATOMIC_GROUP_MAX_BYTES
      ) {
        if (existing.chunksByIndex.size + 1 < existing.count) {
          if (
            !this.evictInboundAtomicGroupsForBudget(
              change.byteLength,
              false,
              groupKey,
            )
          ) {
            return;
          }
        }
        if (this.inboundAtomicGroups.get(groupKey) !== existing) {
          if (!this.applyChangesBatchSafely([change])) {
            return;
          }
          continue;
        }
        existing.chunksByIndex.set(ext.index, new Uint8Array(change));
        existing.totalBytes += change.byteLength;
        this.inboundAtomicGroupsTotalBytes += change.byteLength;
        if (existing.chunksByIndex.size === existing.count) {
          if (!this.flushInboundAtomicGroupByKey(groupKey, true)) {
            return;
          }
        }
      } else {
        // Mismatch, duplicate index, or ceiling exceeded: flush safely so CRDT replication never stalls.
        if (!this.flushInboundAtomicGroupByKey(groupKey, true)) {
          return;
        }
        if (!this.applyChangesBatchSafely([change])) {
          return;
        }
      }
    }

    flushImmediate();
  }

  private scheduleTransientRetry(): void {
    if (this.cancelTransientRetry !== null) {
      return;
    }
    const delayMs = Math.min(
      this.transientRetryBaseDelayMs * 2 ** this.transientRejections,
      this.transientRetryMaxDelayMs,
    );
    this.transientRejections += 1;
    this.cancelTransientRetry = this.retryScheduler(() => {
      this.cancelTransientRetry = null;
      this.flushOutboundChanges();
    }, delayMs);
  }

  private cancelPendingRetry(): void {
    if (this.cancelTransientRetry !== null) {
      this.cancelTransientRetry();
      this.cancelTransientRetry = null;
    }
  }

  private requeueInFlightChanges(): void {
    if (this.inFlightRequests.size === 0) {
      return;
    }
    const orderedIds = [...this.inFlightRequests.keys()].sort((a, b) => a - b);
    const allChanges: Uint8Array[] = [];
    for (const reqId of orderedIds) {
      const batch = this.inFlightRequests.get(reqId);
      if (batch) {
        allChanges.push(...batch);
      }
      if (this.inFlightHeldAtomicGroups.has(reqId)) {
        this.pendingHeldAtomicFlush = true;
      }
    }
    this.inFlightRequests.clear();
    this.inFlightHeldAtomicGroups.clear();
    if (allChanges.length > 0) {
      this.document.requeueOutboundChanges(allChanges);
    }
  }

  private recordAck(
    requestId: number | null,
    durableIdsHex: readonly string[],
    existingIdsHex: readonly string[],
  ): void {
    let resolvedControlAck:
      | Extract<RelayPendingControlRequest, { kind: "ack" }>
      | undefined;
    if (requestId !== null) {
      this.inFlightRequests.delete(requestId);
      this.inFlightHeldAtomicGroups.delete(requestId);
      const pending = this.pendingControlRequests.get(requestId);
      if (pending && pending.kind === "ack") {
        this.pendingControlRequests.delete(requestId);
        resolvedControlAck = pending;
      }
    }
    this.transientRejections = 0;
    this.tokenRefreshAttempts = 0;
    if (durableIdsHex.length > 0 || existingIdsHex.length > 0) {
      this.ackedChangeIds.push(...durableIdsHex, ...existingIdsHex);
      if (this.ackedChangeIds.length > this.maxAckedChangeIds) {
        this.ackedChangeIds.splice(
          0,
          this.ackedChangeIds.length - this.maxAckedChangeIds,
        );
      }
      this.cachedAckedChangeIdsHex = Object.freeze([...this.ackedChangeIds]);
    }
    if (
      this.activeDeviceLease !== null &&
      this.deviceLeaseCaughtUp &&
      !this.deviceLeaseHasRejectedWrite &&
      this.inFlightRequests.size === 0 &&
      !this.hasPendingAckControlRequests() &&
      !this.document.isDisposed() &&
      this.document.pendingOutboundChangeCount() === 0
    ) {
      this.deviceLeaseAmbiguous = false;
      void this.activeDeviceLease.clearAmbiguous();
    }
    this.tryInstallRelayAssignedActor();
    this.publish();
    if (resolvedControlAck) {
      resolvedControlAck.resolve(
        Object.freeze({
          durableIdsHex: Object.freeze([...durableIdsHex]),
          existingIdsHex: Object.freeze([...existingIdsHex]),
        }),
      );
    }
  }

  private recordPresenceUpdate(
    peerSessionIdHex: string,
    sequence: number,
    body: Uint8Array,
  ): void {
    if (recordPeerPresence(
      this.peerPresenceMap, this.peerPresenceSequences, peerSessionIdHex, sequence, body,
    )) {
      this.publish();
    }
  }

  private handleInboundFrame(ws: WebSocketLike, frame: ArcaWireFrame): void {
    if (
      frame.documentIdHex !== this.documentIdHex ||
      frame.scopeIdHex !== this.scopeIdHex
    ) {
      if (this.activeCatchUp !== null) {
        this.failActiveCatchUpProtocol(
          "Inbound frame document_id or scope_id mismatch",
        );
      } else {
        this.markDeviceLeaseAmbiguousIfUnacked();
        this.clearInboundAtomicGroups();
        this.pendingQuiescentCheck = false;
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        this.teardownSocket(false);
        this.releaseDeviceLease();
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        if (this.status !== "diverged") {
          this.status = "failed";
        }
        this.lastError = "Inbound frame document_id or scope_id mismatch";
        this.publish();
      }
      return;
    }
    if (this.activeCatchUp !== null) {
      this.handleCatchUpFrame(ws, frame);
      return;
    }
    switch (frame.payload.kind) {
      case "ack":
        this.recordAck(
          frame.requestId,
          frame.payload.durableIdsHex,
          frame.payload.existingIdsHex,
        );
        if (
          this.pendingQuiescentCheck &&
          this.inFlightRequests.size === 0 &&
          this.document.pendingOutboundChangeCount() === 0 &&
          this.status === "connected" &&
          this.activeCatchUp === null
        ) {
          this.pendingQuiescentCheck = false;
          void this.catchUp("auto").catch(() => {});
        }
        break;
      case "changeBatch":
        if (frame.payload.changes.length > 0) {
          this.handleInboundChangeBatch(frame.payload.changes);
        }
        this.receivedFanoutBatches += 1;
        this.publish();
        break;
      case "presenceUpdate":
        this.recordPresenceUpdate(
          frame.sessionIdHex,
          frame.payload.sequence,
          frame.payload.body,
        );
        break;
      case "scopeLineage":
        this.recordScopeLineage(frame.payload, frame.requestId);
        break;
      case "successorIdMapResponse":
        this.handleSuccessorIdMapResponse(frame.payload, frame.requestId);
        break;
      case "readResponse":
        this.handleReadResponse(frame.payload, frame.requestId);
        break;
      case "feedBatch":
        this.handleFeedBatch(frame.payload, frame.requestId);
        break;
      case "feedCursorExpired":
        this.handleFeedCursorExpired(frame.payload, frame.requestId);
        break;
      case "feedUnsubscribe":
        this.handleFeedUnsubscribe(frame.requestId);
        break;
      case "checkpointResponse":
        this.handleCheckpointResponse(frame.payload, frame.requestId);
        break;
      case "readStreamStart":
        this.handleReadStreamStart(frame.payload, frame.requestId);
        break;
      case "readStreamChunk":
        this.handleReadStreamChunk(frame.payload, frame.requestId);
        break;
      case "planReapplyResponse": {
        if (frame.requestId === null) {
          break;
        }
        const pending = this.pendingControlRequests.get(frame.requestId);
        if (!pending || pending.kind !== "planReapply") {
          break;
        }
        this.pendingControlRequests.delete(frame.requestId);
        let plan: ArcaSuccessorReapplyPlan;
        try {
          plan = decodeSuccessorReapplyPlan(frame.payload.planBytes);
        } catch (error) {
          pending.reject(error);
          throw error;
        }
        pending.resolve(
          Object.freeze({
            plan,
            planBytes: frame.payload.planBytes,
          }),
        );
        break;
      }
      case "nack":
        this.handleNack(frame.requestId, frame.payload);
        break;
      case "ping":
        if (this.status === "connected" && this.socket === ws) {
          const pong = createPongFrame({
            sessionIdHex: this.sessionIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
            requestId: frame.requestId,
          });
          ws.send(encodeWireFrame(pong));
        }
        break;
      case "close":
        this.markDeviceLeaseAmbiguousIfUnacked();
        this.clearInboundAtomicGroups();
        this.pendingQuiescentCheck = false;
        this.teardownSocket(false);
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        if (this.scheduleAutoReconnect("Relay closed the session")) {
          break;
        }
        this.releaseDeviceLease();
        if (this.status === "connected") {
          this.status = "disconnected";
        }
        this.publish();
        break;
      default:
        break;
    }
  }

  private failUnsupportedStateProfile(message: string): void {
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.markDeviceLeaseAmbiguousIfUnacked();
    this.clearInboundAtomicGroups();
    this.teardownSocket(this.status === "connected");
    this.releaseDeviceLease();
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.requeueInFlightChanges();
    this.status = "failed";
    this.lastError = `UnsupportedStateProfile: ${message}`;
    this.publish();
  }

  private formatErrorMessage(error: unknown): string {
    return error instanceof Error
      ? error.message
      : typeof error === "object" && error !== null && "message" in error
        ? String((error as { message: unknown }).message)
        : String(error);
  }

  /** Allocates the id of a request that must reach the relay after the text typed before it. */
  private allocateControlRequestId(): number {
    this.sendHeldTyping();
    return this.allocateRequestId();
  }

  private allocateRequestId(): number {
    const id = this.nextRequestId;
    this.nextRequestId += 1;
    return id;
  }

  private publish(): void {
    this.currentSnapshot = this.buildSnapshot();
    for (const listener of this.listeners) {
      listener();
    }
  }

  private buildSnapshot(): ArcaRelaySyncSnapshot {
    const peerPresence: Record<string, Uint8Array> = {};
    for (const [k, v] of this.peerPresenceMap.entries()) {
      peerPresence[k] = v;
    }
    const reconnectingNow = this.isReconnecting && this.status === "connecting";
    return Object.freeze({
      status: this.status,
      localStateHashHex: this.document.isDisposed()
        ? null
        : this.lastLocalStateHashHex,
      serverStateHashHex: this.serverStateHashHex,
      ackedChangeIdsHex: this.cachedAckedChangeIdsHex,
      inFlightRequestCount: this.inFlightRequests.size,
      receivedFanoutBatches: this.receivedFanoutBatches,
      peerPresence: Object.freeze(peerPresence),
      lastError: this.lastError,
      lastTerminalNack: this.lastTerminalNack,
      lineage: this.lineage,
      lastRejectedChanges: this.lastRejectedChanges,
      reconnectCount: this.reconnectCount,
      isReconnecting: reconnectingNow,
      reconnectAttempt: reconnectingNow ? this.reconnectAttempt : 0,
      assignedActorIdHex: this.pendingRelayAssignedActorIdHex,
    });
  }
}
