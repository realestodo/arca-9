import {
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  type CborValue,
} from "./cbor_codec";
import {
  MAX_SCALAR_INDEX,
  assertValidScalarIndex,
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  isArcaError,
  normalizeArcaError,
  type AnchorAssociation,
  type ArcaError,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type DatasetFieldTypeName,
  type MarkBoundaryMode,
  type MarkValueSpec,
  type Patch,
  type PatchFieldPath,
  type PatchKind,
  type PatchPlacement,
  type RuntimeIds,
  type ScalarRange,
  type Utf16Range,
} from "./core_types";
import {
  HOST_COMMAND_TRANSACTION_TAG,
  INLINE_KINDS,
  appendCommentStep,
  attachToScopeRootStep,
  blockNeighbors,
  createChartViewStep,
  createDatasetStep,
  createHeadingStep,
  createParagraphStep,
  createRootTextStep,
  createTableViewStep,
  datasetCellKey,
  dateValue,
  decodeCreatedIdentities,
  decodeHostCommand,
  decodeRegistryKeys,
  encodeHostStep,
  encodeHostTransaction,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  footnoteReferenceValue,
  inlineEquationValue,
  insertInlineStep,
  mentionValue,
  resolveDefinition,
  scopeIdHexOfSnapshot,
  setCommentStatusStep,
  setDatasetCellStep,
  type BlockRef,
  type CommentStatus,
  type ComponentReferenceSpec,
  type CreatedIdentity,
  type FieldValueSpec,
  type HostCommand,
  type HostStepCommand,
  type InlineKind,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type RegistryKey,
  type SnapshotCoverage,
  type SnapshotMetadata,
} from "./host_command";
import {
  PATCH_LIST_FORMAT_VERSION,
  PROJECTION_PATCH_BATCH_VERSION,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  type PatchBatchDisposition,
  type PatchBatchValidationResult,
  type ProjectionCursor,
  type ProjectionDiagnostic,
  type ProjectionPatchBatch,
} from "./patch_codec";
import {
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeEffectiveRegistryView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeTextView,
  encodeReadQuery,
  type CommentMessageView,
  type CommentView,
  type ComponentLifecycleView,
  type ComponentView,
  type EffectiveRegistryEntryView,
  type FieldView,
  type InlineView,
  type MarkRangeView,
  type OperationIdView,
  type ReadQuery,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type SlotView,
  type TextView,
} from "./read_surface";
import {
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  decodeDocumentSeal,
  decodeDocumentSealValue,
  decodePredecessorLink,
  decodePredecessorLinkValue,
  decodeSuccessorReapplyPlan,
  encodeDocumentSeal,
  encodeDocumentSealValue,
  encodePredecessorLink,
  encodePredecessorLinkValue,
  encodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  type ArcaDocumentSeal,
  type ArcaDocumentSealedDiagnostic,
  type ArcaPredecessorLink,
  type ArcaReapplyBlockRef,
  type ArcaReapplyFieldKey,
  type ArcaReapplyIdRef,
  type ArcaReapplyPlacementTarget,
  type ArcaReapplyReference,
  type ArcaReapplySkipReason,
  type ArcaReapplySkippedItem,
  type ArcaReapplyStep,
  type ArcaReapplyTextPos,
  type ArcaReapplyTextSpan,
  type ArcaScopeLineage,
  type ArcaSuccessorReapplyPlan,
} from "./reapply_plan";
import {
  ArcaArtifactKind,
  ArcaWireFrameType,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createLineageRequestFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  encodeWireFrame,
  extractBinaryFrameData,
  isStateProfileIdentifier,
  isTransientNackCode,
  validateServerHello,
  type ArcaActorMaxEntry,
  type ArcaCatchUpMode,
  type ArcaCommandRequest,
  type ArcaPlanReapplyRequest,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRetryScheduler,
  type ArcaRoomTicketProvider,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
} from "./wire_frames";

export {
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  type CborValue,
  MAX_SCALAR_INDEX,
  assertValidScalarIndex,
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  isArcaError,
  normalizeArcaError,
  type AnchorAssociation,
  type ArcaError,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type DatasetFieldTypeName,
  type MarkBoundaryMode,
  type MarkValueSpec,
  type Patch,
  type PatchFieldPath,
  type PatchKind,
  type PatchPlacement,
  type RuntimeIds,
  type ScalarRange,
  type Utf16Range,
  HOST_COMMAND_TRANSACTION_TAG,
  INLINE_KINDS,
  appendCommentStep,
  attachToScopeRootStep,
  blockNeighbors,
  createChartViewStep,
  createDatasetStep,
  createHeadingStep,
  createParagraphStep,
  createRootTextStep,
  createTableViewStep,
  datasetCellKey,
  dateValue,
  decodeCreatedIdentities,
  decodeHostCommand,
  decodeRegistryKeys,
  encodeHostStep,
  encodeHostTransaction,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  footnoteReferenceValue,
  inlineEquationValue,
  insertInlineStep,
  mentionValue,
  resolveDefinition,
  scopeIdHexOfSnapshot,
  setCommentStatusStep,
  setDatasetCellStep,
  type BlockRef,
  type CommentStatus,
  type ComponentReferenceSpec,
  type CreatedIdentity,
  type FieldValueSpec,
  type HostCommand,
  type HostStepCommand,
  type InlineKind,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type RegistryKey,
  type SnapshotCoverage,
  type SnapshotMetadata,
  PATCH_LIST_FORMAT_VERSION,
  PROJECTION_PATCH_BATCH_VERSION,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  type PatchBatchDisposition,
  type PatchBatchValidationResult,
  type ProjectionCursor,
  type ProjectionDiagnostic,
  type ProjectionPatchBatch,
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeEffectiveRegistryView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeTextView,
  encodeReadQuery,
  type CommentMessageView,
  type CommentView,
  type ComponentLifecycleView,
  type ComponentView,
  type EffectiveRegistryEntryView,
  type FieldView,
  type InlineView,
  type MarkRangeView,
  type OperationIdView,
  type ReadQuery,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type SlotView,
  type TextView,
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  decodeDocumentSeal,
  decodeDocumentSealValue,
  decodePredecessorLink,
  decodePredecessorLinkValue,
  decodeSuccessorReapplyPlan,
  encodeDocumentSeal,
  encodeDocumentSealValue,
  encodePredecessorLink,
  encodePredecessorLinkValue,
  encodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  type ArcaDocumentSeal,
  type ArcaDocumentSealedDiagnostic,
  type ArcaPredecessorLink,
  type ArcaReapplyBlockRef,
  type ArcaReapplyFieldKey,
  type ArcaReapplyIdRef,
  type ArcaReapplyPlacementTarget,
  type ArcaReapplyReference,
  type ArcaReapplySkipReason,
  type ArcaReapplySkippedItem,
  type ArcaReapplyStep,
  type ArcaReapplyTextPos,
  type ArcaReapplyTextSpan,
  type ArcaScopeLineage,
  type ArcaSuccessorReapplyPlan,
  ArcaArtifactKind,
  ArcaWireFrameType,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createLineageRequestFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  encodeWireFrame,
  extractBinaryFrameData,
  isStateProfileIdentifier,
  isTransientNackCode,
  validateServerHello,
  type ArcaActorMaxEntry,
  type ArcaCatchUpMode,
  type ArcaCommandRequest,
  type ArcaPlanReapplyRequest,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRetryScheduler,
  type ArcaRoomTicketProvider,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
};

const DEFAULT_THIN_RECONNECT_BASE_DELAY_MS = 100;
const DEFAULT_THIN_RECONNECT_MAX_DELAY_MS = 5000;
const DEFAULT_THIN_MAX_RECONNECT_ATTEMPTS = Number.POSITIVE_INFINITY;
const DEFAULT_THIN_MAX_TOKEN_REFRESH_ATTEMPTS = 3;

const TERMINAL_THIN_RECONNECT_ERROR_CODES: ReadonlySet<string> = new Set([
  "Forbidden",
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

function defaultThinRetryScheduler(retry: () => void, delayMs: number): () => void {
  const handle = setTimeout(retry, delayMs);
  return () => clearTimeout(handle);
}

function normalizeThinDelayMs(value: number | undefined, fallback: number): number {
  if (value === undefined || !Number.isFinite(value) || value < 0) {
    return fallback;
  }
  return value;
}

function normalizeThinMaxReconnectAttempts(
  value: number | undefined,
  fallback: number,
): number {
  if (value === undefined) {
    return fallback;
  }
  if (value === Number.POSITIVE_INFINITY) {
    return Number.POSITIVE_INFINITY;
  }
  if (!Number.isFinite(value) || value < 0) {
    return fallback;
  }
  return Math.trunc(value);
}

function normalizeThinMaxTokenRefreshAttempts(
  value: number | undefined,
  fallback: number,
): number {
  if (value === undefined || !Number.isFinite(value) || value < 0) {
    return fallback;
  }
  return Math.trunc(value);
}

export interface ArcaThinRefreshOptions {
  /** Optional replacement JWT room ticket (static string or sync/async provider). */
  readonly ticket?: ArcaRoomTicketProvider;
}

export interface ArcaThinConnectOptions {
  /** Optional per-connect JWT room ticket override (static string or sync/async provider). */
  readonly ticket?: ArcaRoomTicketProvider;
  /** Optional per-connect override enabling automatic exponential-backoff reconnection (default: false). */
  readonly autoReconnect?: boolean;
  /** Base backoff delay in ms for automatic reconnection (default: 100). */
  readonly reconnectBaseDelayMs?: number;
  /** Maximum backoff delay in ms for automatic reconnection (default: 5000). */
  readonly reconnectMaxDelayMs?: number;
  /** Maximum consecutive reconnect attempts before transitioning to `"failed"` (default: Infinity). */
  readonly maxReconnectAttempts?: number;
  /** Maximum consecutive mid-session `TokenExpired` refresh-reconnect attempts when `ticket` is a function (default: 3). */
  readonly maxTokenRefreshAttempts?: number;
  /** Schedules reconnect backoff delays; defaults to `setTimeout`. */
  readonly retryScheduler?: ArcaRetryScheduler;
}

export interface ArcaThinClientOptions {
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly webSocketFactory?: WebSocketFactory;
  /** Optional JWT room ticket (static string or sync/async provider called on each connect/reconnect). */
  readonly ticket?: ArcaRoomTicketProvider;
  readonly maxFrameBytes?: number;
  readonly presence?: boolean;
  /** Automatically reconnect with exponential backoff on unexpected socket drops (default: false). */
  readonly autoReconnect?: boolean;
  /** Base backoff delay in ms for automatic reconnection (default: 100). */
  readonly reconnectBaseDelayMs?: number;
  /** Maximum backoff delay in ms for automatic reconnection (default: 5000). */
  readonly reconnectMaxDelayMs?: number;
  /** Maximum consecutive reconnect attempts before transitioning to `"failed"` (default: Infinity). */
  readonly maxReconnectAttempts?: number;
  /** Maximum consecutive mid-session `TokenExpired` refresh-reconnect attempts when `ticket` is a function (default: 3). */
  readonly maxTokenRefreshAttempts?: number;
  /** Schedules reconnect backoff delays; defaults to `setTimeout`. */
  readonly retryScheduler?: ArcaRetryScheduler;
}

export interface ArcaThinClientSnapshot {
  readonly status: ArcaRelayConnectionStatus;
  readonly actorIdHex: string | null;
  readonly sessionIdHex: string | null;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly stateHashHex: string | null;
  readonly registryKeys: readonly RegistryKey[];
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly inFlightRequestCount: number;
  readonly peerPresence: Readonly<Record<string, Uint8Array>>;
  readonly lastError: string | null;
  readonly lineage: ArcaScopeLineage | null;
  readonly refusedCommands: readonly Uint8Array[];
  readonly reconnectCount: number;
  readonly isReconnecting: boolean;
  readonly reconnectAttempt: number;
}

export interface ArcaThinCommandOptions {
  readonly undoable?: boolean;
  readonly undoGroup?: string | null;
}

export interface ArcaThinCommandOutcome {
  readonly changeIdHex: string | null;
  readonly stateHashHex: string;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  readonly createdBytes: Uint8Array;
  readonly created: readonly CreatedIdentity[];
  readonly canUndo: boolean;
  readonly canRedo: boolean;
}

export interface ArcaThinReadOutcome {
  readonly stateHashHex: string;
  readonly viewBytes: Uint8Array;
}

export type ArcaThinPatchEventSource = "local" | "undo" | "redo" | "remote";

export interface ArcaThinPatchEvent {
  readonly source: ArcaThinPatchEventSource;
  readonly originActorIdHex: string;
  readonly changeIdsHex: readonly string[];
  readonly stateHashHex: string;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
}

type ThinPendingRequest =
  | {
      readonly kind: "command";
      readonly commandSource: "local" | "undo" | "redo" | "closeUndoGroup";
      readonly refusedCommandCandidate: Uint8Array | null;
      readonly resolve: (outcome: ArcaThinCommandOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "read";
      readonly isRegistryKeys: boolean;
      readonly resolve: (outcome: ArcaThinReadOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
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
    };

/**
 * Pure TypeScript thin client session speaking `sync-protocol-frame@4` tags `14..=20`
 * (`ClientOpen`, `ServerOpen`, `CommandRequest`, `CommandResponse`, `ReadRequest`,
 * `ReadResponse`, `PatchPush`) with zero WASM dependency.
 */
export class ArcaThinClient {
  public readonly documentIdHex: string;
  public readonly scopeIdHex: string;

  private readonly webSocketFactory: WebSocketFactory;
  private readonly defaultTicketProvider?: ArcaRoomTicketProvider;
  private readonly defaultAutoReconnect: boolean;
  private readonly defaultReconnectBaseDelayMs: number;
  private readonly defaultReconnectMaxDelayMs: number;
  private readonly defaultMaxReconnectAttempts: number;
  private readonly defaultMaxTokenRefreshAttempts: number;
  private readonly defaultRetryScheduler: ArcaRetryScheduler;
  private readonly maxFrameBytes: number;
  private readonly presenceEnabled: boolean;
  private readonly listeners = new Set<() => void>();
  private readonly patchListeners = new Set<
    (event: ArcaThinPatchEvent) => void
  >();
  private readonly pendingRequests = new Map<number, ThinPendingRequest>();
  private readonly peerPresenceMap = new Map<string, Uint8Array>();
  private readonly peerPresenceSequences = new Map<string, number>();

  private lastConnectUrl: string | null = null;
  private activeTicketProvider?: ArcaRoomTicketProvider;
  private activeAutoReconnect: boolean;
  private activeReconnectBaseDelayMs: number;
  private activeReconnectMaxDelayMs: number;
  private activeMaxReconnectAttempts: number;
  private activeMaxTokenRefreshAttempts: number;
  private activeRetryScheduler: ArcaRetryScheduler;

  private socket: WebSocketLike | null = null;
  private detachSocketListeners: (() => void) | null = null;
  private pendingConnectReject: ((error: unknown) => void) | null = null;
  private cancelReconnectTimer: (() => void) | null = null;
  private connectGeneration = 0;
  private status: ArcaRelayConnectionStatus = "disconnected";
  private actorIdHex: string | null = null;
  private stateHashHex: string | null = null;
  private registryKeys: readonly RegistryKey[] = Object.freeze([]);
  private canUndo = false;
  private canRedo = false;
  private lastError: string | null = null;
  private lineage: ArcaScopeLineage | null = null;
  private readonly refusedCommandList: Uint8Array[] = [];
  private reconnectCount = 0;
  private isReconnecting = false;
  private reconnectAttempt = 0;
  private tokenRefreshAttempts = 0;
  private isRefreshingToken = false;
  private nextRequestId = 1;
  private nextPresenceSequence = 1;
  private currentSnapshot: ArcaThinClientSnapshot;

  constructor(options: ArcaThinClientOptions) {
    hexToFixedBytes(options.documentIdHex, 16, "documentIdHex");
    hexToFixedBytes(options.scopeIdHex, 16, "scopeIdHex");

    this.documentIdHex = options.documentIdHex.toLowerCase();
    this.scopeIdHex = options.scopeIdHex.toLowerCase();
    this.webSocketFactory = options.webSocketFactory ?? defaultWebSocketFactory;
    this.defaultTicketProvider = options.ticket;
    this.defaultAutoReconnect = options.autoReconnect ?? false;
    this.defaultReconnectBaseDelayMs = normalizeThinDelayMs(
      options.reconnectBaseDelayMs,
      DEFAULT_THIN_RECONNECT_BASE_DELAY_MS,
    );
    this.defaultReconnectMaxDelayMs = Math.max(
      this.defaultReconnectBaseDelayMs,
      normalizeThinDelayMs(
        options.reconnectMaxDelayMs,
        DEFAULT_THIN_RECONNECT_MAX_DELAY_MS,
      ),
    );
    this.defaultMaxReconnectAttempts = normalizeThinMaxReconnectAttempts(
      options.maxReconnectAttempts,
      DEFAULT_THIN_MAX_RECONNECT_ATTEMPTS,
    );
    this.defaultMaxTokenRefreshAttempts = normalizeThinMaxTokenRefreshAttempts(
      options.maxTokenRefreshAttempts,
      DEFAULT_THIN_MAX_TOKEN_REFRESH_ATTEMPTS,
    );
    this.defaultRetryScheduler =
      options.retryScheduler ?? defaultThinRetryScheduler;

    this.activeTicketProvider = this.defaultTicketProvider;
    this.activeAutoReconnect = this.defaultAutoReconnect;
    this.activeReconnectBaseDelayMs = this.defaultReconnectBaseDelayMs;
    this.activeReconnectMaxDelayMs = this.defaultReconnectMaxDelayMs;
    this.activeMaxReconnectAttempts = this.defaultMaxReconnectAttempts;
    this.activeMaxTokenRefreshAttempts = this.defaultMaxTokenRefreshAttempts;
    this.activeRetryScheduler = this.defaultRetryScheduler;

    this.maxFrameBytes = options.maxFrameBytes ?? DEFAULT_MAX_FRAME_BYTES;
    this.presenceEnabled = options.presence ?? true;
    this.currentSnapshot = this.buildSnapshot();
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  subscribePatches = (
    listener: (event: ArcaThinPatchEvent) => void,
  ): (() => void) => {
    this.patchListeners.add(listener);
    return () => {
      this.patchListeners.delete(listener);
    };
  };

  getSnapshot = (): ArcaThinClientSnapshot => this.currentSnapshot;

  private resolveWebSocketProtocolsSyncOrAsync(
    ticketProvider?: ArcaRoomTicketProvider,
  ): string[] | Promise<string[]> {
    if (ticketProvider === undefined) {
      return buildArcaWebSocketProtocols();
    }
    if (typeof ticketProvider === "string") {
      return buildArcaWebSocketProtocols(ticketProvider);
    }
    const result = ticketProvider();
    if (
      typeof result === "object" &&
      result !== null &&
      "then" in result &&
      typeof result.then === "function"
    ) {
      return result.then((resolved) => buildArcaWebSocketProtocols(resolved));
    }
    return buildArcaWebSocketProtocols(result as string);
  }

  connect(
    url: string,
    options?: ArcaThinConnectOptions,
  ): Promise<ArcaThinClientSnapshot> {
    this.disconnect();
    const generation = (this.connectGeneration += 1);
    const effectiveTicket =
      options?.ticket !== undefined
        ? options.ticket
        : this.defaultTicketProvider;
    const effectiveBaseDelay = normalizeThinDelayMs(
      options?.reconnectBaseDelayMs,
      this.defaultReconnectBaseDelayMs,
    );
    const effectiveMaxDelay = Math.max(
      effectiveBaseDelay,
      normalizeThinDelayMs(
        options?.reconnectMaxDelayMs,
        this.defaultReconnectMaxDelayMs,
      ),
    );

    this.lastConnectUrl = url;
    this.activeTicketProvider = effectiveTicket;
    this.activeAutoReconnect =
      options?.autoReconnect !== undefined
        ? options.autoReconnect
        : this.defaultAutoReconnect;
    this.activeReconnectBaseDelayMs = effectiveBaseDelay;
    this.activeReconnectMaxDelayMs = effectiveMaxDelay;
    this.activeMaxReconnectAttempts = normalizeThinMaxReconnectAttempts(
      options?.maxReconnectAttempts,
      this.defaultMaxReconnectAttempts,
    );
    this.activeMaxTokenRefreshAttempts = normalizeThinMaxTokenRefreshAttempts(
      options?.maxTokenRefreshAttempts,
      this.defaultMaxTokenRefreshAttempts,
    );
    this.activeRetryScheduler =
      options?.retryScheduler ?? this.defaultRetryScheduler;

    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
    this.tokenRefreshAttempts = 0;
    this.isRefreshingToken = false;
    this.status = "connecting";
    this.lastError = null;
    this.actorIdHex = null;
    this.canUndo = false;
    this.canRedo = false;
    this.lineage = null;
    this.publish();

    return this.attemptOpenAndHandshake(url, effectiveTicket, generation, {
      isReconnect: false,
      suppressFailPublish: false,
    });
  }

  /**
   * Proactively rotates the room ticket and reconnects before TTL expiry.
   * Cleanly tears down the current socket, rejects any in-flight requests with
   * a structured `"Disconnected"` error so non-idempotent commands are never
   * silently double-applied, invokes the ticket provider freshly, completes
   * `ClientOpen`/`ServerOpen`, and increments `reconnectCount`.
   */
  refreshAndReconnect(
    options?: ArcaThinRefreshOptions,
  ): Promise<ArcaThinClientSnapshot> {
    if (this.lastConnectUrl === null) {
      return Promise.reject(
        createArcaError(
          "InvalidState",
          "Cannot call refreshAndReconnect() before connect(url)",
        ),
      );
    }
    const url = this.lastConnectUrl;
    if (options?.ticket !== undefined) {
      this.activeTicketProvider = options.ticket;
    }
    const effectiveTicket = this.activeTicketProvider;
    const generation = (this.connectGeneration += 1);
    this.cancelPendingReconnectTimer();

    const reconnectErr = createArcaError(
      "Disconnected",
      "Thin client reconnecting with refreshed room ticket",
    );
    this.teardownCurrentSocket(true, 1000, "ticket refresh", reconnectErr);

    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.status = "connecting";
    this.isReconnecting = true;
    this.reconnectAttempt = 1;
    this.isRefreshingToken = true;
    this.tokenRefreshAttempts = 0;
    this.lastError = null;
    this.actorIdHex = null;
    this.canUndo = false;
    this.canRedo = false;
    this.publish();

    if (this.connectGeneration !== generation) {
      return Promise.reject(
        createArcaError(
          "Disconnected",
          "Thin client disconnected before opening refreshed WebSocket",
        ),
      );
    }

    return this.attemptOpenAndHandshake(url, effectiveTicket, generation, {
      isReconnect: true,
      suppressFailPublish: false,
    });
  }

  private attemptOpenAndHandshake(
    url: string,
    ticketProvider: ArcaRoomTicketProvider | undefined,
    generation: number,
    opts: {
      readonly isReconnect: boolean;
      readonly suppressFailPublish: boolean;
    },
  ): Promise<ArcaThinClientSnapshot> {
    let protocolsOrPromise: string[] | Promise<string[]>;
    try {
      protocolsOrPromise =
        this.resolveWebSocketProtocolsSyncOrAsync(ticketProvider);
    } catch (error) {
      if (!opts.suppressFailPublish && this.connectGeneration === generation) {
        this.isReconnecting = false;
        this.isRefreshingToken = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
      }
      return Promise.reject(error);
    }

    if (Array.isArray(protocolsOrPromise)) {
      return this.openSocketAndHandshake(
        url,
        protocolsOrPromise,
        generation,
        opts,
      );
    }

    return protocolsOrPromise.then(
      (protocols) => {
        if (this.connectGeneration !== generation) {
          throw createArcaError(
            "Disconnected",
            "Thin client disconnected before opening WebSocket",
          );
        }
        return this.openSocketAndHandshake(url, protocols, generation, opts);
      },
      (error: unknown) => {
        if (this.connectGeneration !== generation) {
          throw createArcaError(
            "Disconnected",
            "Thin client disconnected while resolving room ticket",
          );
        }
        if (!opts.suppressFailPublish) {
          this.isReconnecting = false;
          this.isRefreshingToken = false;
          this.reconnectAttempt = 0;
          this.status = "failed";
          this.lastError = this.formatErrorMessage(error);
          this.publish();
        }
        throw error;
      },
    );
  }

  private openSocketAndHandshake(
    url: string,
    protocols: readonly string[],
    generation: number,
    opts: {
      readonly isReconnect: boolean;
      readonly suppressFailPublish: boolean;
    },
  ): Promise<ArcaThinClientSnapshot> {
    let ws: WebSocketLike;
    try {
      ws = this.webSocketFactory(url, protocols);
    } catch (error) {
      if (!opts.suppressFailPublish && this.connectGeneration === generation) {
        this.isReconnecting = false;
        this.isRefreshingToken = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
      }
      return Promise.reject(error);
    }
    ws.binaryType = "arraybuffer";
    this.socket = ws;

    return new Promise<ArcaThinClientSnapshot>((resolve, reject) => {
      let handshakeCompleted = false;
      let connectSettled = false;
      let inboundChain: Promise<void> = Promise.resolve();
      this.pendingConnectReject = (error: unknown) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        reject(error);
      };
      const openRequestId = this.allocateRequestId();
      const clientOpen = createClientOpenFrame({
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId: openRequestId,
        maxFrameBytes: this.maxFrameBytes,
        presence: this.presenceEnabled,
      });

      const failHandshake = (
        reason: string,
        err?: unknown,
        protocolTerminal = false,
      ) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        this.pendingConnectReject = null;
        if (this.socket === ws) {
          this.socket = null;
          if (this.detachSocketListeners) {
            this.detachSocketListeners();
            this.detachSocketListeners = null;
          }
          try {
            ws.close(protocolTerminal ? 1002 : 1000, "handshake failed");
          } catch {
            // Ignore close errors.
          }
        }
        const finalError =
          err ??
          createArcaError(
            protocolTerminal ? "ProtocolError" : "RelayHandshakeFailed",
            reason,
          );
        if (!opts.suppressFailPublish && this.connectGeneration === generation) {
          this.isReconnecting = false;
          this.isRefreshingToken = false;
          this.reconnectAttempt = 0;
          this.status = "failed";
          this.lastError = reason;
          this.publish();
        }
        reject(finalError);
      };

      const onOpen = () => {
        if (this.socket !== ws) {
          return;
        }
        try {
          ws.send(encodeWireFrame(clientOpen));
        } catch (error) {
          failHandshake("Failed to encode/send ClientOpen", error, false);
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
                  undefined,
                  true,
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
                  "Relay rejected ClientOpen",
                );
                failHandshake(error.message, error, false);
                return;
              }
              if (frame.payload.kind !== "serverOpen") {
                failHandshake("Expected ServerOpen payload", undefined, true);
                return;
              }
              if (
                frame.documentIdHex !== this.documentIdHex ||
                frame.scopeIdHex !== this.scopeIdHex ||
                frame.requestId !== openRequestId ||
                frame.sessionIdHex === "0".repeat(32)
              ) {
                failHandshake(
                  "ServerOpen headers do not match ClientOpen request",
                  undefined,
                  true,
                );
                return;
              }
              const decodedKeys = decodeRegistryKeys(
                frame.payload.registryKeysBytes,
              );
              handshakeCompleted = true;
              connectSettled = true;
              this.pendingConnectReject = null;
              this.status = "connected";
              this.isReconnecting = false;
              this.reconnectAttempt = 0;
              this.isRefreshingToken = false;
              if (opts.isReconnect) {
                this.reconnectCount += 1;
              }
              this.lastError = null;
              this.actorIdHex = frame.sessionIdHex;
              this.stateHashHex = frame.payload.stateHashHex;
              this.registryKeys = decodedKeys;
              this.canUndo = false;
              this.canRedo = false;
              this.publish();
              resolve(this.currentSnapshot);
              return;
            }
            this.handleInboundFrame(frame);
          })
          .catch((error: unknown) => {
            if (this.socket !== ws) {
              return;
            }
            const msg = this.formatErrorMessage(error);
            if (!handshakeCompleted) {
              failHandshake(msg, error, true);
            } else {
              this.failSession(error, msg);
            }
          });
      };

      const onError = () => {
        if (this.socket !== ws) {
          return;
        }
        const transportErr = createArcaError(
          "Disconnected",
          "WebSocket transport error before receiving response",
        );
        if (!handshakeCompleted) {
          this.rejectAllPendingRequests(transportErr);
          failHandshake(
            "WebSocket transport error during handshake",
            undefined,
            false,
          );
        } else if (this.activeAutoReconnect && this.status === "connected") {
          this.handleUnexpectedDrop(
            ws,
            transportErr,
            "WebSocket transport error",
          );
        } else {
          this.failSession(transportErr, "WebSocket transport error");
        }
      };

      const onClose = () => {
        if (this.socket !== ws) {
          return;
        }
        const closeErr = createArcaError(
          "Disconnected",
          "WebSocket closed before receiving response",
        );
        if (!handshakeCompleted) {
          this.socket = null;
          this.detachSocketListeners = null;
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          this.rejectAllPendingRequests(closeErr);
          failHandshake(
            "WebSocket closed before ServerOpen handshake",
            undefined,
            false,
          );
        } else if (this.activeAutoReconnect && this.status === "connected") {
          this.handleUnexpectedDrop(
            ws,
            closeErr,
            "WebSocket closed unexpectedly",
          );
        } else {
          this.socket = null;
          this.detachSocketListeners = null;
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          this.rejectAllPendingRequests(closeErr);
          if (this.status === "connected") {
            this.status = "disconnected";
            this.canUndo = false;
            this.canRedo = false;
            this.publish();
          }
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

  disconnect(): void {
    this.connectGeneration += 1;
    this.cancelPendingReconnectTimer();
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
    this.isRefreshingToken = false;
    this.tokenRefreshAttempts = 0;
    this.teardownCurrentSocket(
      true,
      1000,
      "client disconnect",
      createArcaError(
        "Disconnected",
        "Thin client disconnected before receiving response",
      ),
      createArcaError(
        "Disconnected",
        "Thin client disconnected before ServerOpen handshake",
      ),
    );
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.status = "disconnected";
    this.canUndo = false;
    this.canRedo = false;
    this.publish();
  }

  dispose(): void {
    this.disconnect();
    this.listeners.clear();
    this.patchListeners.clear();
  }

  [Symbol.dispose](): void {
    this.dispose();
  }

  async executeHostCommandBytes(
    commandBytes: Uint8Array,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandExecuteFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      commandBytes,
      undoable: options?.undoable ?? true,
      undoGroup: options?.undoGroup ?? null,
    });
    return this.sendCommandFrame(
      requestId,
      frame,
      "local",
      new Uint8Array(commandBytes),
    );
  }

  async executeStep(
    step: HostStepCommand,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.executeHostCommandBytes(encodeHostStep(step), options);
  }

  async executeTransaction(
    steps: readonly HostStepCommand[],
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.executeHostCommandBytes(encodeHostTransaction(steps), options);
  }

  async undo(): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandUndoFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendCommandFrame(requestId, frame, "undo");
  }

  async redo(): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandRedoFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendCommandFrame(requestId, frame, "redo");
  }

  async closeUndoGroup(): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandCloseUndoGroupFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendCommandFrame(requestId, frame, "closeUndoGroup");
  }

  clearRefusedCommands(): void {
    if (this.refusedCommandList.length === 0) {
      return;
    }
    this.refusedCommandList.length = 0;
    this.publish();
  }

  async sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
  ): Promise<ArcaScopeLineage> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createSealRequestFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      successorDocumentIdHex,
      successorScopeIdHex,
    });
    return this.sendLineageFrame(requestId, frame);
  }

  async queryLineage(): Promise<ArcaScopeLineage> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createLineageRequestFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendLineageFrame(requestId, frame);
  }

  async planRefusedCommandsReapplication(
    commands?: readonly Uint8Array[],
  ): Promise<{
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  }> {
    const sessionIdHex = this.ensureConnectedSession();
    const sourceCommands = commands ?? this.refusedCommandList;
    const requestId = this.allocateRequestId();
    const frame = createPlanReapplyCommandsFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      commands: sourceCommands,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<{
      readonly plan: ArcaSuccessorReapplyPlan;
      readonly planBytes: Uint8Array;
    }>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "planReapply",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  async executeReapplyPlan(
    planOrBytes: ArcaSuccessorReapplyPlan | Uint8Array,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const planBytes =
      planOrBytes instanceof Uint8Array
        ? planOrBytes
        : encodeSuccessorReapplyPlan(planOrBytes);
    const requestId = this.allocateRequestId();
    const frame = createCommandExecuteReapplyPlanFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      planBytes,
      undoable: options?.undoable ?? true,
      undoGroup: options?.undoGroup ?? null,
    });
    return this.sendCommandFrame(requestId, frame, "local");
  }

  async readBytes(queryBytes: Uint8Array): Promise<ArcaThinReadOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createReadQueryFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      queryBytes,
    });
    return this.sendReadFrame(requestId, frame, false);
  }

  async readQuery(query: ReadQuery): Promise<ArcaThinReadOutcome> {
    return this.readBytes(encodeReadQuery(query));
  }

  async readComponent(componentIdHex: string): Promise<ComponentView> {
    const res = await this.readQuery({ kind: "component", componentIdHex });
    return decodeComponentView(res.viewBytes);
  }

  async readChildren(target: PlacementTarget): Promise<readonly string[]> {
    const res = await this.readQuery({ kind: "children", target });
    return decodeComponentChildren(res.viewBytes);
  }

  async rootChildren(): Promise<readonly string[]> {
    return this.readChildren({ kind: "scopeRoot" });
  }

  async readText(textIdHex: string): Promise<TextView> {
    const res = await this.readQuery({ kind: "text", textIdHex });
    return decodeTextView(res.viewBytes);
  }

  async readCommentIds(): Promise<readonly string[]> {
    const res = await this.readQuery({ kind: "commentIds" });
    return decodeCommentIds(res.viewBytes);
  }

  async readComment(commentIdHex: string): Promise<CommentView> {
    const res = await this.readQuery({ kind: "comment", commentIdHex });
    return decodeCommentView(res.viewBytes);
  }

  async readRootTexts(): Promise<readonly string[]> {
    const res = await this.readQuery({ kind: "rootTexts" });
    return decodeRootTexts(res.viewBytes);
  }

  async resolveReference(
    componentIdHex: string,
    field: string,
  ): Promise<ReferenceResolutionView> {
    const res = await this.readQuery({
      kind: "resolveReference",
      componentIdHex,
      field,
    });
    return decodeReferenceResolutionView(res.viewBytes);
  }

  async effectiveRegistry(): Promise<readonly EffectiveRegistryEntryView[]> {
    const res = await this.readQuery({ kind: "effectiveRegistry" });
    return decodeEffectiveRegistryView(res.viewBytes);
  }

  async readRegistryKeys(): Promise<readonly RegistryKey[]> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createReadRegistryKeysFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const res = await this.sendReadFrame(requestId, frame, true);
    return decodeRegistryKeys(res.viewBytes);
  }

  publishPresence(body: Uint8Array): void {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.actorIdHex === null
    ) {
      return;
    }
    const sequence = this.nextPresenceSequence;
    this.nextPresenceSequence += 1;
    const frame = createPresenceUpdateFrame({
      sessionIdHex: this.actorIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      sequence,
      body,
    });
    this.socket.send(encodeWireFrame(frame));
  }

  ping(): void {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.actorIdHex === null
    ) {
      return;
    }
    const frame = createPingFrame({
      sessionIdHex: this.actorIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId: this.allocateRequestId(),
    });
    this.socket.send(encodeWireFrame(frame));
  }

  private ensureConnectedSession(): string {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.actorIdHex === null
    ) {
      throw createArcaError("Disconnected", "Thin client is not connected");
    }
    return this.actorIdHex;
  }

  private sendCommandFrame(
    requestId: number,
    frame: ArcaWireFrame,
    commandSource: "local" | "undo" | "redo" | "closeUndoGroup",
    refusedCommandCandidate: Uint8Array | null = null,
  ): Promise<ArcaThinCommandOutcome> {
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaThinCommandOutcome>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "command",
        commandSource,
        refusedCommandCandidate,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  private sendLineageFrame(
    requestId: number,
    frame: ArcaWireFrame,
  ): Promise<ArcaScopeLineage> {
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaScopeLineage>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "lineage",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  private sendReadFrame(
    requestId: number,
    frame: ArcaWireFrame,
    isRegistryKeys: boolean,
  ): Promise<ArcaThinReadOutcome> {
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaThinReadOutcome>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "read",
        isRegistryKeys,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  private handleInboundFrame(frame: ArcaWireFrame): void {
    if (
      frame.documentIdHex !== this.documentIdHex ||
      frame.scopeIdHex !== this.scopeIdHex
    ) {
      const err = createArcaError(
        "DocumentScopeMismatch",
        "Inbound frame document_id or scope_id mismatch",
      );
      this.failSession(err);
      return;
    }

    switch (frame.payload.kind) {
      case "commandResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound CommandResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "command") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        let patches: readonly Patch[];
        let created: readonly CreatedIdentity[];
        try {
          patches = decodePatchListV1(frame.payload.patchesBytes);
          created = decodeCreatedIdentities(frame.payload.createdBytes);
        } catch (error) {
          pending.reject(error);
          this.failSession(error);
          return;
        }
        this.tokenRefreshAttempts = 0;
        this.stateHashHex = frame.payload.stateHashHex;
        this.canUndo = frame.payload.canUndo;
        this.canRedo = frame.payload.canRedo;
        if (patches.some((p) => p.kindTag === 11)) {
          this.refreshRegistryKeysInBackground();
        }
        const outcome: ArcaThinCommandOutcome = Object.freeze({
          changeIdHex: frame.payload.changeIdHex,
          stateHashHex: frame.payload.stateHashHex,
          patchesBytes: frame.payload.patchesBytes,
          patches,
          createdBytes: frame.payload.createdBytes,
          created,
          canUndo: frame.payload.canUndo,
          canRedo: frame.payload.canRedo,
        });
        this.publish();
        if (
          frame.payload.changeIdHex !== null &&
          pending.commandSource !== "closeUndoGroup" &&
          this.actorIdHex !== null
        ) {
          this.emitPatchEvent({
            source: pending.commandSource,
            originActorIdHex: this.actorIdHex,
            changeIdsHex: Object.freeze([frame.payload.changeIdHex]),
            stateHashHex: frame.payload.stateHashHex,
            patchesBytes: frame.payload.patchesBytes,
            patches,
          });
        }
        pending.resolve(outcome);
        break;
      }
      case "readResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound ReadResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "read") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        if (pending.isRegistryKeys) {
          try {
            this.registryKeys = decodeRegistryKeys(frame.payload.viewBytes);
          } catch (error) {
            pending.reject(error);
            this.failSession(error);
            return;
          }
        }
        this.tokenRefreshAttempts = 0;
        this.stateHashHex = frame.payload.stateHashHex;
        const outcome: ArcaThinReadOutcome = Object.freeze({
          stateHashHex: frame.payload.stateHashHex,
          viewBytes: frame.payload.viewBytes,
        });
        this.publish();
        pending.resolve(outcome);
        break;
      }
      case "patchPush": {
        let patches: readonly Patch[];
        try {
          patches = decodePatchListV1(frame.payload.patchesBytes);
        } catch (error) {
          this.failSession(error);
          return;
        }
        this.stateHashHex = frame.payload.stateHashHex;
        if (patches.some((p) => p.kindTag === 11)) {
          this.refreshRegistryKeysInBackground();
        }
        this.publish();
        this.emitPatchEvent({
          source: "remote",
          originActorIdHex: frame.sessionIdHex,
          changeIdsHex: frame.payload.changeIdsHex,
          stateHashHex: frame.payload.stateHashHex,
          patchesBytes: frame.payload.patchesBytes,
          patches,
        });
        break;
      }
      case "scopeLineage": {
        const nextLineage: ArcaScopeLineage = Object.freeze({
          predecessor: frame.payload.predecessor,
          seal: frame.payload.seal,
        });
        if (frame.requestId === null) {
          this.lineage = nextLineage;
          this.publish();
          break;
        }
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound ScopeLineage response session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "lineage") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        this.tokenRefreshAttempts = 0;
        this.lineage = nextLineage;
        this.publish();
        pending.resolve(nextLineage);
        break;
      }
      case "planReapplyResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound PlanReapplyResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "planReapply") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        let plan: ArcaSuccessorReapplyPlan;
        try {
          plan = decodeSuccessorReapplyPlan(frame.payload.planBytes);
        } catch (error) {
          pending.reject(error);
          this.failSession(error);
          return;
        }
        this.tokenRefreshAttempts = 0;
        this.publish();
        pending.resolve(
          Object.freeze({
            plan,
            planBytes: frame.payload.planBytes,
          }),
        );
        break;
      }
      case "nack": {
        const error = createRelayNackError(frame.payload);
        const diag = `${frame.payload.code}: ${frame.payload.diagnostic}`;
        if (frame.payload.code === "DocumentSealed") {
          this.applyDocumentSealedDiagnostic(frame.payload.diagnostic);
        }
        const matchingPending =
          frame.requestId !== null && this.pendingRequests.has(frame.requestId)
            ? this.pendingRequests.get(frame.requestId)!
            : null;
        if (matchingPending !== null && frame.requestId !== null) {
          this.pendingRequests.delete(frame.requestId);
          if (
            matchingPending.kind === "command" &&
            matchingPending.refusedCommandCandidate !== null &&
            (frame.payload.code === "LimitExceeded" ||
              frame.payload.code === "DocumentSealed")
          ) {
            this.refusedCommandList.push(
              new Uint8Array(matchingPending.refusedCommandCandidate),
            );
          }
        }
        if (frame.payload.code === "TokenExpired") {
          this.handleTokenExpiredNack(error, diag, matchingPending);
          return;
        }
        if (matchingPending !== null) {
          this.lastError = diag;
          this.publish();
          matchingPending.reject(error);
          return;
        }
        // Unsolicited terminal Nack (e.g. SlowConsumer, Forbidden).
        this.failSession(error, diag);
        break;
      }
      case "presenceUpdate": {
        const prevSeq = this.peerPresenceSequences.get(frame.sessionIdHex) ?? 0;
        if (frame.payload.sequence > prevSeq) {
          this.peerPresenceSequences.set(
            frame.sessionIdHex,
            frame.payload.sequence,
          );
          this.peerPresenceMap.set(
            frame.sessionIdHex,
            new Uint8Array(frame.payload.body),
          );
          this.publish();
        }
        break;
      }
      case "ping": {
        if (
          this.status === "connected" &&
          this.socket &&
          this.actorIdHex !== null
        ) {
          const pong = createPongFrame({
            sessionIdHex: this.actorIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
            requestId: frame.requestId,
          });
          this.socket.send(encodeWireFrame(pong));
        }
        break;
      }
      case "close":
        this.teardownCloseFromServer();
        break;
      default:
        break;
    }
  }

  private refreshRegistryKeysInBackground(): void {
    void this.readRegistryKeys().catch((err: unknown) => {
      if (
        this.status !== "connected" ||
        (isArcaError(err) && err.code === "Disconnected")
      ) {
        return;
      }
      this.lastError = this.formatErrorMessage(err);
      this.publish();
    });
  }

  private cancelPendingReconnectTimer(): void {
    if (this.cancelReconnectTimer !== null) {
      const cancel = this.cancelReconnectTimer;
      this.cancelReconnectTimer = null;
      cancel();
    }
  }

  private teardownCurrentSocket(
    sendCloseFrame: boolean,
    closeCode: number,
    closeReason: string,
    pendingRequestError: unknown,
    pendingConnectError?: unknown,
  ): void {
    const ws = this.socket;
    const sessionIdHex = this.actorIdHex;
    const wasConnected = this.status === "connected";
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    if (this.pendingConnectReject) {
      const rejectConnect = this.pendingConnectReject;
      this.pendingConnectReject = null;
      rejectConnect(pendingConnectError ?? pendingRequestError);
    }
    this.rejectAllPendingRequests(pendingRequestError);
    if (ws) {
      if (sendCloseFrame && wasConnected && sessionIdHex !== null) {
        try {
          const closeFrame = createCloseFrame({
            sessionIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
          });
          ws.send(encodeWireFrame(closeFrame));
        } catch {
          // Ignore send errors during teardown.
        }
      }
      try {
        ws.close(closeCode, closeReason);
      } catch {
        // Ignore close errors.
      }
    }
  }

  private handleUnexpectedDrop(
    ws: WebSocketLike,
    requestError: unknown,
    reason: string,
  ): void {
    if (this.socket === ws) {
      this.socket = null;
      if (this.detachSocketListeners) {
        this.detachSocketListeners();
        this.detachSocketListeners = null;
      }
      try {
        ws.close(1000, "reconnecting");
      } catch {
        // Ignore close errors.
      }
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.canUndo = false;
    this.canRedo = false;
    this.actorIdHex = null;
    this.rejectAllPendingRequests(requestError);
    this.scheduleAutoReconnect(reason);
  }

  private scheduleAutoReconnect(reason: string): void {
    if (this.lastConnectUrl === null) {
      this.isReconnecting = false;
      this.isRefreshingToken = false;
      this.reconnectAttempt = 0;
      this.status = "failed";
      this.lastError = reason;
      this.publish();
      return;
    }
    if (this.cancelReconnectTimer !== null) {
      return;
    }
    const nextAttempt = this.reconnectAttempt + 1;
    if (nextAttempt > this.activeMaxReconnectAttempts) {
      this.isReconnecting = false;
      this.isRefreshingToken = false;
      this.reconnectAttempt = 0;
      this.status = "failed";
      this.lastError = reason;
      this.publish();
      return;
    }
    const delayMs = Math.min(
      this.activeReconnectBaseDelayMs * 2 ** (nextAttempt - 1),
      this.activeReconnectMaxDelayMs,
    );
    const scheduledGen = this.connectGeneration;
    this.reconnectAttempt = nextAttempt;
    this.isReconnecting = true;
    this.status = "connecting";
    this.actorIdHex = null;
    this.lastError = reason;
    this.publish();
    if (this.connectGeneration !== scheduledGen) {
      return;
    }
    let firedSynchronously = false;
    const cancelHandle = this.activeRetryScheduler(() => {
      firedSynchronously = true;
      this.cancelReconnectTimer = null;
      if (this.connectGeneration !== scheduledGen) {
        return;
      }
      this.executeScheduledReconnect(scheduledGen);
    }, delayMs);
    if (!firedSynchronously && this.connectGeneration === scheduledGen) {
      this.cancelReconnectTimer = cancelHandle;
    }
  }

  private executeScheduledReconnect(scheduledGen: number): void {
    if (
      this.connectGeneration !== scheduledGen ||
      this.lastConnectUrl === null
    ) {
      return;
    }
    const url = this.lastConnectUrl;
    const attemptGen = (this.connectGeneration += 1);
    void this.attemptOpenAndHandshake(url, this.activeTicketProvider, attemptGen, {
      isReconnect: true,
      suppressFailPublish: true,
    }).catch((error: unknown) => {
      if (this.connectGeneration !== attemptGen) {
        return;
      }
      const disposition = this.consumeReconnectFailureDisposition(error);
      if (disposition === "retry") {
        this.scheduleAutoReconnect(this.formatErrorMessage(error));
      } else {
        this.isReconnecting = false;
        this.isRefreshingToken = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
      }
    });
  }

  private consumeReconnectFailureDisposition(
    error: unknown,
  ): "retry" | "terminal" {
    if (
      typeof error === "object" &&
      error !== null &&
      "nack" in error &&
      typeof (error as { nack?: { code?: unknown } }).nack?.code === "string"
    ) {
      const code = (error as ArcaRelayNackError).nack.code;
      if (isTransientNackCode(code)) {
        return "retry";
      }
      if (
        code === "TokenExpired" &&
        typeof this.activeTicketProvider === "function" &&
        this.tokenRefreshAttempts < this.activeMaxTokenRefreshAttempts
      ) {
        this.tokenRefreshAttempts += 1;
        return "retry";
      }
      return "terminal";
    }
    if (isArcaError(error)) {
      if (TERMINAL_THIN_RECONNECT_ERROR_CODES.has(error.code)) {
        return "terminal";
      }
      if (error.code === "TokenExpired") {
        if (
          typeof this.activeTicketProvider === "function" &&
          this.tokenRefreshAttempts < this.activeMaxTokenRefreshAttempts
        ) {
          this.tokenRefreshAttempts += 1;
          return "retry";
        }
        return "terminal";
      }
      return "retry";
    }
    return "retry";
  }

  private handleTokenExpiredNack(
    error: ArcaRelayNackError,
    diag: string,
    matchingPending: ThinPendingRequest | null,
  ): void {
    const canRefresh =
      typeof this.activeTicketProvider === "function" &&
      this.lastConnectUrl !== null &&
      !this.isRefreshingToken &&
      this.tokenRefreshAttempts < this.activeMaxTokenRefreshAttempts;

    if (!canRefresh) {
      this.failSession(error, diag);
      if (matchingPending !== null) {
        matchingPending.reject(error);
      }
      return;
    }

    this.tokenRefreshAttempts += 1;
    this.isRefreshingToken = true;
    this.isReconnecting = true;
    this.reconnectAttempt = this.tokenRefreshAttempts;
    this.cancelPendingReconnectTimer();

    const reconnectUrl = this.lastConnectUrl!;
    const ticketProvider = this.activeTicketProvider!;
    const generation = (this.connectGeneration += 1);

    const reconnectErr = createArcaError(
      "Disconnected",
      "Thin client reconnecting after TokenExpired",
    );
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.canUndo = false;
    this.canRedo = false;
    this.actorIdHex = null;
    this.status = "connecting";
    this.lastError = diag;
    const remainingPending = [...this.pendingRequests.values()];
    this.pendingRequests.clear();
    if (ws) {
      try {
        ws.close(1000, "token refresh");
      } catch {
        // Ignore close errors.
      }
    }
    this.publish();
    if (matchingPending !== null) {
      matchingPending.reject(error);
    }
    for (const pending of remainingPending) {
      pending.reject(reconnectErr);
    }

    if (this.connectGeneration !== generation) {
      return;
    }

    void this.attemptOpenAndHandshake(reconnectUrl, ticketProvider, generation, {
      isReconnect: true,
      suppressFailPublish: true,
    }).catch((refreshErr: unknown) => {
      if (this.connectGeneration !== generation) {
        return;
      }
      this.isRefreshingToken = false;
      if (
        this.activeAutoReconnect &&
        this.consumeReconnectFailureDisposition(refreshErr) === "retry"
      ) {
        this.reconnectAttempt = 0;
        this.scheduleAutoReconnect(this.formatErrorMessage(refreshErr));
      } else {
        this.isReconnecting = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(refreshErr);
        this.publish();
      }
    });
  }

  private teardownCloseFromServer(): void {
    const closeErr = createArcaError(
      "Disconnected",
      "Relay closed thin client session before receiving response",
    );
    if (this.activeAutoReconnect && this.status === "connected" && this.socket) {
      this.handleUnexpectedDrop(
        this.socket,
        closeErr,
        "Relay closed thin client session",
      );
      return;
    }
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.canUndo = false;
    this.canRedo = false;
    this.rejectAllPendingRequests(closeErr);
    if (ws) {
      try {
        ws.close(1000, "server close");
      } catch {
        // Ignore close errors.
      }
    }
    if (this.status === "connected") {
      this.status = "disconnected";
    }
    this.publish();
  }

  private failSession(error: unknown, fallbackReason?: string): void {
    this.cancelPendingReconnectTimer();
    this.isReconnecting = false;
    this.isRefreshingToken = false;
    this.reconnectAttempt = 0;
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.status = "failed";
    this.canUndo = false;
    this.canRedo = false;
    this.lastError = fallbackReason ?? this.formatErrorMessage(error);
    this.rejectAllPendingRequests(error);
    if (ws) {
      try {
        ws.close(1002, "protocol error");
      } catch {
        // Ignore close errors.
      }
    }
    this.publish();
  }

  private formatErrorMessage(error: unknown): string {
    return error instanceof Error
      ? error.message
      : typeof error === "object" && error !== null && "message" in error
        ? String((error as { message: unknown }).message)
        : String(error);
  }

  private rejectAllPendingRequests(error: unknown): void {
    if (this.pendingRequests.size === 0) {
      return;
    }
    const entries = [...this.pendingRequests.values()];
    this.pendingRequests.clear();
    for (const pending of entries) {
      pending.reject(error);
    }
  }

  private emitPatchEvent(event: ArcaThinPatchEvent): void {
    const frozen = Object.freeze(event);
    for (const listener of this.patchListeners) {
      listener(frozen);
    }
  }

  private allocateRequestId(): number {
    const id = this.nextRequestId;
    this.nextRequestId += 1;
    return id;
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
        parsed.sealedStateHashHex ?? this.stateHashHex ?? "0".repeat(64),
      sealedHeadsHex: this.lineage?.seal?.sealedHeadsHex ?? Object.freeze([]),
    });
    this.lineage = Object.freeze({
      predecessor: this.lineage?.predecessor ?? null,
      seal,
    });
  }

  private publish(): void {
    this.currentSnapshot = this.buildSnapshot();
    for (const listener of this.listeners) {
      listener();
    }
  }

  private buildSnapshot(): ArcaThinClientSnapshot {
    const peerPresence: Record<string, Uint8Array> = {};
    for (const [k, v] of this.peerPresenceMap.entries()) {
      peerPresence[k] = v;
    }
    return Object.freeze({
      status: this.status,
      actorIdHex: this.actorIdHex,
      sessionIdHex: this.actorIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      stateHashHex: this.stateHashHex,
      registryKeys: this.registryKeys,
      canUndo: this.canUndo,
      canRedo: this.canRedo,
      inFlightRequestCount: this.pendingRequests.size,
      peerPresence: Object.freeze(peerPresence),
      lastError: this.lastError,
      lineage: this.lineage,
      refusedCommands: Object.freeze(
        this.refusedCommandList.map((c) => new Uint8Array(c)),
      ),
      reconnectCount: this.reconnectCount,
      isReconnecting: this.isReconnecting,
      reconnectAttempt: this.reconnectAttempt,
    });
  }
}

export {
  exportThinClientToPlateDocument,
  flattenClassicPlateLists,
  importPlateDocumentToThinClient,
  manifestJsonToCborValue,
  nestClassicPlateLists,
  type CustomPlateBlockAdapter,
  type CustomPlateBlockImportPlan,
  type PlateDescendant,
  type PlateElement,
  type PlateExportOptions,
  type PlateImportOptions,
  type PlateImportResult,
  type PlateJsonPrimitive,
  type PlateJsonValue,
  type PlateListExportFormat,
  type PlateTextLeaf,
} from "./plate_bridge";
