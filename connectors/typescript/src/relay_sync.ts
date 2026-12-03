import { createArcaError, hexToFixedBytes, isArcaError } from "./core_types";
import { ArcaDocumentSession } from "./document_session";
import {
  decodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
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
  type ArcaDocumentSeal,
  type ArcaPlanReapplyRequest,
  type ArcaPredecessorLink,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRoomTicketProvider,
  type ArcaScopeLineage,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
} from "./wire_frames";

export {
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
  type ArcaDocumentSeal,
  type ArcaPlanReapplyRequest,
  type ArcaPredecessorLink,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRoomTicketProvider,
  type ArcaScopeLineage,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
};

/** Schedules `retry` after `delayMs`; returns a function that cancels it. */
export type ArcaRetryScheduler = (
  retry: () => void,
  delayMs: number,
) => () => void;

const DEFAULT_TRANSIENT_RETRY_BASE_DELAY_MS = 100;
const DEFAULT_TRANSIENT_RETRY_MAX_DELAY_MS = 5000;
const DEFAULT_MAX_ACKED_CHANGE_IDS = 1024;
const DEFAULT_MAX_TOKEN_REFRESH_ATTEMPTS = 3;

function defaultRetryScheduler(retry: () => void, delayMs: number): () => void {
  const handle = setTimeout(retry, delayMs);
  return () => clearTimeout(handle);
}

export interface ArcaRelaySyncSnapshot {
  readonly status: ArcaRelayConnectionStatus;
  readonly localStateHashHex: string;
  readonly serverStateHashHex: string | null;
  readonly ackedChangeIdsHex: readonly string[];
  readonly inFlightRequestCount: number;
  readonly receivedFanoutBatches: number;
  readonly peerPresence: Readonly<Record<string, Uint8Array>>;
  readonly lastError: string | null;
  readonly lastTerminalNack: ArcaRelayNackError | null;
  readonly lineage: ArcaScopeLineage | null;
  readonly lastRejectedChanges: readonly Uint8Array[];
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
    };

export interface ArcaResyncResult {
  readonly snapshot: ArcaRelaySyncSnapshot;
  readonly rejectedChanges: readonly Uint8Array[];
}

export interface ArcaRelayConnectOptions {
  /** Optional per-connect JWT room ticket override (static string or sync/async provider). */
  readonly ticket?: ArcaRoomTicketProvider;
}

export interface ArcaRelaySyncSessionOptions {
  readonly sessionIdHex: string;
  readonly documentIdHex?: string;
  readonly scopeIdHex?: string;
  readonly document: ArcaDocumentSession;
  readonly webSocketFactory?: WebSocketFactory;
  /** Optional JWT room ticket (static string or sync/async provider called on connect/reconnect). */
  readonly ticket?: ArcaRoomTicketProvider;
  /** Maximum consecutive mid-session `TokenExpired` refresh-reconnect attempts when `ticket` is a function (default: 3). */
  readonly maxTokenRefreshAttempts?: number;
  /** Schedules resubmission after a transient Nack; defaults to `setTimeout`. */
  readonly retryScheduler?: ArcaRetryScheduler;
  /** First resubmission delay after a transient Nack; it doubles per repeat. */
  readonly transientRetryBaseDelayMs?: number;
  /** Upper bound of the resubmission delay. */
  readonly transientRetryMaxDelayMs?: number;
  /** Maximum encoded WireFrame byte length advertised in ClientHello. */
  readonly maxFrameBytes?: number;
  /** Maximum retained durable/existing ChangeId entries in `ackedChangeIdsHex` (FIFO). */
  readonly maxAckedChangeIds?: number;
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
  private readonly listeners = new Set<() => void>();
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
  private receivedFanoutBatches = 0;
  private readonly peerPresenceMap = new Map<string, Uint8Array>();
  private readonly peerPresenceSequences = new Map<string, number>();
  private lastError: string | null = null;
  private lastTerminalNack: ArcaRelayNackError | null = null;
  private lineage: ArcaScopeLineage | null = null;
  private lastRejectedChanges: readonly Uint8Array[] = Object.freeze([]);
  private pendingQuiescentCheck = false;
  private nextRequestId = 1;
  private nextPresenceSequence = 1;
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
    this.currentSnapshot = this.buildSnapshot();

    this.unsubscribeDocument = this.document.subscribe(() => {
      const nextHash = this.document.isDisposed()
        ? ""
        : this.document.stateHashHex();
      if (nextHash !== this.currentSnapshot.localStateHashHex) {
        this.publish();
      }
    });

    this.unsubscribeOutbound = this.document.subscribeOutboundChanges(() => {
      if (this.status === "connected" && this.activeCatchUp === null) {
        this.flushOutboundChanges();
      }
    });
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
    return this.openSessionAndSync(url, {
      forceSnapshotResync: false,
      ticket: options?.ticket,
    });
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
    this.abortActiveCatchUp(
      createArcaError("Disconnected", "Session resynchronizing from room"),
    );
    this.teardownSocket(this.status === "connected");
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();

    const rejectedChanges = this.document
      .drainOutboundChanges()
      .map((c) => new Uint8Array(c));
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

  clearRejectedChanges(): void {
    this.lastRejectedChanges = Object.freeze([]);
    this.publish();
  }

  async sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
  ): Promise<ArcaScopeLineage> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling sealDocument()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateRequestId();
    const frame = createSealRequestFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      successorDocumentIdHex,
      successorScopeIdHex,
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

  async queryLineage(): Promise<ArcaScopeLineage> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "Relay sync session must be connected before calling queryLineage()",
      );
    }
    const ws = this.socket;
    const requestId = this.allocateRequestId();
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
    const requestId = this.allocateRequestId();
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
   * Drains any pending local outbound changes from `document` and transmits them
   * asynchronously in 1..=N SPEC-007 `ChangeBatch` frames honoring negotiated `maxFrameBytes`.
   */
  flushOutboundChanges(): number {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.cancelTransientRetry !== null ||
      this.activeCatchUp !== null
    ) {
      return 0;
    }
    const pending = this.document.drainOutboundChanges();
    if (pending.length === 0) {
      return 0;
    }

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
          encodeWireFrame(singleProbe).byteLength > this.negotiatedMaxFrameBytes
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

    const ws = this.socket;
    const prepared: Array<{
      readonly requestId: number;
      readonly chunk: readonly Uint8Array[];
      readonly encoded: Uint8Array;
    }> = [];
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
        encoded: encodeWireFrame(frame),
      });
    }
    for (const item of prepared) {
      this.inFlightRequests.set(item.requestId, item.chunk);
    }
    this.publish();
    for (const item of prepared) {
      ws.send(item.encoded);
    }
    return pending.length;
  }

  sendPresence(body: Uint8Array): void {
    if (this.status !== "connected" || !this.socket) {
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
    this.connectGeneration += 1;
    this.isRefreshingToken = false;
    this.tokenRefreshAttempts = 0;
    this.abortActiveCatchUp(
      createArcaError("Disconnected", "Relay sync session disconnected"),
    );
    this.teardownSocket(this.status === "connected");
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();
    this.status = "disconnected";
    this.publish();
  }

  dispose(): void {
    this.unsubscribeOutbound();
    this.unsubscribeDocument();
    this.disconnect();
    this.listeners.clear();
  }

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

    this.abortActiveCatchUp(
      createArcaError("Disconnected", "Relay sync session reconnecting"),
    );
    this.teardownSocket(this.status === "connected");
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.nextPresenceSequence = 1;
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();

    this.status = "connecting";
    this.lastError = null;
    this.lastTerminalNack = null;
    this.lineage = null;
    this.publish();

    let protocolsOrPromise: string[] | Promise<string[]>;
    try {
      protocolsOrPromise =
        this.resolveWebSocketProtocolsSyncOrAsync(effectiveTicket);
    } catch (error) {
      this.status = "failed";
      this.lastError = this.formatErrorMessage(error);
      this.publish();
      return Promise.reject(error);
    }

    if (Array.isArray(protocolsOrPromise)) {
      return this.openSocketAndHandshake(url, protocolsOrPromise, generation, {
        officialRegistrySha256Hex,
        stateProfiles,
        forceSnapshotResync: opts.forceSnapshotResync,
        onSnapshotReplaced: opts.onSnapshotReplaced,
      });
    }

    return protocolsOrPromise.then(
      (protocols) => {
        if (this.connectGeneration !== generation) {
          throw createArcaError(
            "Disconnected",
            "Relay sync session disconnected before opening WebSocket",
          );
        }
        return this.openSocketAndHandshake(url, protocols, generation, {
          officialRegistrySha256Hex,
          stateProfiles,
          forceSnapshotResync: opts.forceSnapshotResync,
          onSnapshotReplaced: opts.onSnapshotReplaced,
        });
      },
      (error: unknown) => {
        if (this.connectGeneration !== generation) {
          throw createArcaError(
            "Disconnected",
            "Relay sync session disconnected while resolving room ticket",
          );
        }
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
        throw error;
      },
    );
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
    let ws: WebSocketLike;
    try {
      ws = this.webSocketFactory(url, protocols);
    } catch (error) {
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
      const clientHello = createClientHelloFrame({
        sessionIdHex: this.sessionIdHex,
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId: helloRequestId,
        maxFrameBytes: this.localMaxFrameBytes,
        officialRegistrySha256Hex,
        stateProfiles,
      });

      const resolveConnect = (snap: ArcaRelaySyncSnapshot) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        resolve(snap);
      };

      const failHandshake = (reason: string, err?: unknown) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        this.teardownSocket(false);
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        this.status = "failed";
        this.lastError = reason;
        this.publish();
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
                if (!isTransientNackCode(frame.payload.code)) {
                  this.lastTerminalNack = error;
                }
                failHandshake(error.message, error);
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

              if (
                !opts.forceSnapshotResync &&
                frame.payload.stateHashHex === this.document.stateHashHex()
              ) {
                this.status = "connected";
                this.isRefreshingToken = false;
                this.lastTerminalNack = null;
                this.lastError = null;
                this.publish();
                this.flushOutboundChanges();
                resolveConnect(this.currentSnapshot);
                return;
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
              this.pendingQuiescentCheck = false;
              this.cancelPendingRetry();
              this.requeueInFlightChanges();
              this.teardownSocket(false);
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
        this.pendingQuiescentCheck = false;
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        if (!handshakeCompleted) {
          failHandshake("WebSocket transport error during handshake");
        } else if (this.activeCatchUp !== null) {
          this.failActiveCatchUpProtocol(
            "WebSocket transport error during catch-up",
            createArcaError(
              "Disconnected",
              "WebSocket transport error during catch-up",
            ),
          );
        } else {
          this.teardownSocket(false);
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          if (this.status !== "diverged") {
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
          failHandshake("WebSocket closed before ServerHello handshake");
        } else if (this.activeCatchUp !== null) {
          const active = this.activeCatchUp;
          this.activeCatchUp = null;
          if (this.status !== "failed" && this.status !== "diverged") {
            this.status = this.status === "connecting" ? "failed" : "disconnected";
            this.lastError = "WebSocket closed during catch-up";
          }
          this.publish();
          active.reject(
            createArcaError("Disconnected", "WebSocket closed during catch-up"),
          );
        } else if (this.status === "connected") {
          this.status = "disconnected";
          this.publish();
        } else {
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
        this.teardownSocket(false);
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
          this.cancelPendingRetry();
          this.requeueInFlightChanges();
          this.teardownSocket(false);
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          if (!isTransientNackCode(frame.payload.code)) {
            this.lastTerminalNack = nackErr;
          }
          this.lastError = `${frame.payload.code}: ${frame.payload.diagnostic}`;
          this.status = "failed";
          this.publish();
          active.reject(nackErr);
          return;
        }
        this.handleNack(frame.requestId, frame.payload);
        return;
      }
      case "close": {
        this.activeCatchUp = null;
        this.teardownSocket(false);
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        if (this.status !== "failed" && this.status !== "diverged") {
          this.status = this.status === "connecting" ? "failed" : "disconnected";
          this.lastError = "Relay closed session during catch-up";
        }
        this.publish();
        active.reject(
          createArcaError("Disconnected", "Relay closed session during catch-up"),
        );
        return;
      }
      case "snapshotStart": {
        if (
          frame.requestId !== active.requestId ||
          active.snapshotStart !== null ||
          active.catchUpBatchStarted
        ) {
          this.failActiveCatchUpProtocol(
            "Unexpected SnapshotStart frame during catch-up",
          );
          return;
        }
        active.snapshotStart = frame.payload;
        active.snapshotBuffer = new Uint8Array(frame.payload.totalBytes);
        active.snapshotOffset = 0;
        active.snapshotComplete = false;
        return;
      }
      case "snapshotChunk": {
        if (
          frame.requestId !== active.requestId ||
          active.snapshotStart === null ||
          active.snapshotBuffer === null ||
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

        this.activeCatchUp = null;
        this.serverStateHashHex = frame.payload.stateHashHex;

        if (active.snapshotStart !== null) {
          this.pendingQuiescentCheck = false;
          this.requeueInFlightChanges();
          const localToKeep = active.isResync
            ? []
            : this.document.drainOutboundChanges();
          try {
            this.document.replaceFromSnapshot(
              active.snapshotBuffer!,
              active.catchUpChanges,
              localToKeep,
              {
                expectedSnapshotStateHashHex: active.snapshotStart.stateHashHex,
                expectedTailStateHashHex: frame.payload.stateHashHex,
                requireNonDestructive: !active.isResync,
              },
            );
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
              this.cancelPendingRetry();
              this.teardownSocket(false);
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
            this.pendingQuiescentCheck = false;
            this.cancelPendingRetry();
            this.requeueInFlightChanges();
            this.teardownSocket(false);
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
              this.pendingQuiescentCheck = false;
              this.cancelPendingRetry();
              this.requeueInFlightChanges();
              this.teardownSocket(false);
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
                this.pendingQuiescentCheck = false;
                this.cancelPendingRetry();
                this.requeueInFlightChanges();
                this.teardownSocket(false);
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
            this.serverStateHashHex = this.document.stateHashHex();
          }
        }

        this.status = "connected";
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

  private failActiveCatchUpProtocol(reason: string, err?: unknown): void {
    const active = this.activeCatchUp;
    this.activeCatchUp = null;
    this.pendingQuiescentCheck = false;
    this.cancelPendingRetry();
    this.requeueInFlightChanges();
    this.teardownSocket(false);
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.status = "failed";
    this.lastError = reason;
    this.publish();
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
    this.cancelPendingRetry();
    this.requeueInFlightChanges();
    this.teardownSocket(false);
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
    this.requeueInFlightChanges();
    this.teardownSocket(true);
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.serverStateHashHex = serverHashHex;
    this.status = "diverged";
    this.lastError = `StateHashDiverged: local=${localHashHex} server=${serverHashHex}`;
    this.publish();
  }

  private teardownSocket(sendCloseFrame: boolean): void {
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
      const err = createRelayNackError(nackPayload);
      this.lastError = `${nackPayload.code}: ${nackPayload.diagnostic}`;
      this.publish();
      pending.reject(err);
      return;
    }
    if (requestId !== null && !this.inFlightRequests.has(requestId)) {
      return;
    }
    this.pendingQuiescentCheck = false;
    this.requeueInFlightChanges();
    if (isTransientNackCode(nackPayload.code)) {
      this.lastError = `${nackPayload.code}: ${nackPayload.diagnostic}`;
      this.scheduleTransientRetry();
      this.publish();
      return;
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
      this.cancelPendingRetry();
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
    this.lastTerminalNack = createRelayNackError(nackPayload);
    this.lastError = `${nackPayload.code}: ${nackPayload.diagnostic}`;
    this.teardownSocket(false);
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.status = "failed";
    this.publish();
  }

  private rejectAllControlRequests(error: unknown): void {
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
    this.lineage = Object.freeze({
      predecessor: this.lineage?.predecessor ?? null,
      seal,
    });
  }

  private recordScopeLineage(
    payload: Extract<ArcaWireFramePayload, { kind: "scopeLineage" }>,
    requestId: number | null,
  ): void {
    const nextLineage: ArcaScopeLineage = Object.freeze({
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
    }
    this.inFlightRequests.clear();
    if (allChanges.length > 0) {
      this.document.requeueOutboundChanges(allChanges);
    }
  }

  private recordAck(
    requestId: number | null,
    durableIdsHex: readonly string[],
    existingIdsHex: readonly string[],
  ): void {
    if (requestId !== null) {
      this.inFlightRequests.delete(requestId);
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
    this.publish();
  }

  private recordPresenceUpdate(
    peerSessionIdHex: string,
    sequence: number,
    body: Uint8Array,
  ): void {
    const prevSeq = this.peerPresenceSequences.get(peerSessionIdHex) ?? 0;
    if (sequence > prevSeq) {
      this.peerPresenceSequences.set(peerSessionIdHex, sequence);
      this.peerPresenceMap.set(peerSessionIdHex, new Uint8Array(body));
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
        this.pendingQuiescentCheck = false;
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
        this.teardownSocket(false);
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
          try {
            this.document.applyChanges(frame.payload.changes);
          } catch (error) {
            if (isArcaError(error) && error.code === "UnsupportedStateProfile") {
              this.failUnsupportedStateProfile(error.message);
              return;
            }
            throw error;
          }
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
        this.pendingQuiescentCheck = false;
        this.teardownSocket(false);
        this.peerPresenceMap.clear();
        this.peerPresenceSequences.clear();
        this.cancelPendingRetry();
        this.requeueInFlightChanges();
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
    this.teardownSocket(this.status === "connected");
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
    return Object.freeze({
      status: this.status,
      localStateHashHex: this.document.isDisposed()
        ? ""
        : this.document.stateHashHex(),
      serverStateHashHex: this.serverStateHashHex,
      ackedChangeIdsHex: this.cachedAckedChangeIdsHex,
      inFlightRequestCount: this.inFlightRequests.size,
      receivedFanoutBatches: this.receivedFanoutBatches,
      peerPresence: Object.freeze(peerPresence),
      lastError: this.lastError,
      lastTerminalNack: this.lastTerminalNack,
      lineage: this.lineage,
      lastRejectedChanges: this.lastRejectedChanges,
    });
  }
}
