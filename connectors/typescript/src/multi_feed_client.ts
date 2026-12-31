import {
  createArcaError,
  hexToFixedBytes,
  isArcaError,
  randomNonZeroId16Hex,
  wasStableConnection,
} from "./core_types";
import {
  buildArcaWebSocketProtocols,
  createCloseFrame,
  createMultiFeedSubscribeFrame,
  createMultiFeedUnsubscribeFrame,
  createPingFrame,
  createPongFrame,
  createRelayNackError,
  decodeWireFrame,
  defaultWebSocketFactory,
  encodeWireFrame,
  extractBinaryFrameData,
  isTransientNackCode,
  type ArcaFeedMode,
  type ArcaMultiFeedBatch,
  type ArcaMultiFeedCursorExpired,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRetryScheduler,
  type ArcaRoomTicketProvider,
  type ArcaWireFrame,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
} from "./wire_frames";

const MF_DEFAULT_RECONNECT_BASE_DELAY_MS = 250;
const MF_DEFAULT_RECONNECT_MAX_DELAY_MS = 10_000;
const MF_DEFAULT_MAX_RECONNECT_ATTEMPTS = Number.POSITIVE_INFINITY;
const MF_DEFAULT_MAX_TOKEN_REFRESH_ATTEMPTS = 3;
const MF_DEFAULT_PING_TIMEOUT_MS = 5000;
const MF_ZERO_DOC_ID = "0".repeat(32);

function mfDefaultRetryScheduler(retry: () => void, delayMs: number): () => void {
  const handle = setTimeout(retry, delayMs);
  return () => clearTimeout(handle);
}

function mfNormalizePositiveMs(value: number | undefined, fallback: number): number {
  if (value === undefined || !Number.isFinite(value) || value < 0) {
    return fallback;
  }
  return value;
}

export interface ArcaMultiFeedSilentEvent {
  readonly silentForMs: number;
  readonly lastInboundFrameAtMs: number;
}

export interface ArcaMultiFeedClientOptions {
  readonly webSocketFactory?: WebSocketFactory;
  /** Optional JWT ticket with `feed_scope` claim (`"*"` or document IDs), static or provider function. */
  readonly ticket?: ArcaRoomTicketProvider;
  /** Optional stable non-zero 32-hex session ID; defaults to a fresh random 16-byte ID. */
  readonly sessionIdHex?: string;
  /** Automatically reconnect and re-subscribe from `lastCursor` on unexpected drops (default: false). */
  readonly autoReconnect?: boolean;
  /** Base reconnect backoff delay in ms (default: 250). */
  readonly reconnectBaseDelayMs?: number;
  /** Maximum reconnect backoff delay in ms (default: 10000). */
  readonly reconnectMaxDelayMs?: number;
  /** Maximum consecutive reconnect attempts before `"failed"` (default: Infinity). */
  readonly maxReconnectAttempts?: number;
  /** Maximum consecutive `TokenExpired` refreshes without a connection that lasts 10 s, when `ticket` is a function (default: 3). */
  readonly maxTokenRefreshAttempts?: number;
  /** Schedules reconnect delays; defaults to `setTimeout`. */
  readonly retryScheduler?: ArcaRetryScheduler;
  /** Optional periodic Ping interval in ms once subscribed (`0.1.0-alpha.5` Item 7). */
  readonly heartbeatIntervalMs?: number;
  /** Optional silence threshold in ms that fires `onConnectionSilent` (`0.1.0-alpha.5` Item 7). */
  readonly silentTimeoutMs?: number;
  /** Invoked when no inbound frame has been observed for at least `silentTimeoutMs`. */
  readonly onConnectionSilent?: (event: ArcaMultiFeedSilentEvent) => void;
}

export interface ArcaMultiFeedConnectOptions {
  readonly ticket?: ArcaRoomTicketProvider;
}

export interface ArcaMultiFeedSubscribeOptions {
  /** Global feed cursor after which to replay (`0` from start; `null`/omitted for live tip). */
  readonly afterCursor?: number | bigint | null;
  /** `"changes"` (default, includes canonical `change-body@2` bytes) or `"metadata-only"`. */
  readonly mode?: ArcaFeedMode;
  /** Maximum events per `MultiFeedBatch` frame (`1..=1024`, default `256`). */
  readonly maxBatchEvents?: number;
  /** Expected 32-hex provider log ID; mismatch is rejected with `FeedLogMismatch`. */
  readonly expectedLogIdHex?: string | null;
  /** Optional subset of document IDs to filter (must lie within the ticket's `feed_scope`). */
  readonly documentFilter?: readonly string[] | null;
  /** Invoked in strict delivery order for every historical and live `MultiFeedBatch`. */
  readonly onBatch: (batch: ArcaMultiFeedBatch) => void;
  /** Optional callback invoked when the requested cursor was pruned (`MultiFeedCursorExpired`). */
  readonly onCursorExpired?: (expired: ArcaMultiFeedCursorExpired) => void;
  /** Optional callback invoked on terminal/reconnect errors outside an awaited `subscribe()` call. */
  readonly onError?: (error: unknown) => void;
}

export type ArcaMultiFeedSubscribeResult =
  | {
      readonly status: "caughtUp";
      readonly batch: ArcaMultiFeedBatch;
      readonly nextCursor: number;
      readonly logIdHex: string;
    }
  | {
      readonly status: "cursorExpired";
      readonly expired: ArcaMultiFeedCursorExpired;
      readonly prunedThroughCursor: number;
      readonly latestCursor: number;
      readonly logIdHex: string;
    };

export interface ArcaMultiFeedClientSnapshot {
  readonly status: ArcaRelayConnectionStatus;
  readonly sessionIdHex: string;
  readonly lastCursor: number | null;
  readonly logIdHex: string | null;
  readonly lastInboundFrameAtMs: number | null;
  readonly lastError: string | null;
  readonly reconnectCount: number;
  readonly isReconnecting: boolean;
}

interface MfPendingSubscribe {
  readonly requestId: number;
  readonly resolve: (result: ArcaMultiFeedSubscribeResult) => void;
  readonly reject: (error: unknown) => void;
}

interface MfPendingUnsubscribe {
  readonly requestId: number;
  readonly resolve: () => void;
  readonly reject: (error: unknown) => void;
}

interface MfPendingPing {
  readonly sentAtMs: number;
  readonly timer: ReturnType<typeof setTimeout> | null;
  readonly resolve: (outcome: { readonly rttMs: number }) => void;
  readonly reject: (error: unknown) => void;
}

/**
 * Pure TypeScript, zero-WASM, zero-Node client for the multi-document global change feed
 * (`sync-protocol-frame@4` tags `45..=48`, `0.1.0-alpha.5` Item 4).
 */
export class ArcaMultiFeedClient {
  public readonly sessionIdHex: string;

  private readonly webSocketFactory: WebSocketFactory;
  private readonly defaultTicketProvider?: ArcaRoomTicketProvider;
  private readonly autoReconnect: boolean;
  private readonly reconnectBaseDelayMs: number;
  private readonly reconnectMaxDelayMs: number;
  private readonly maxReconnectAttempts: number;
  private readonly maxTokenRefreshAttempts: number;
  private readonly retryScheduler: ArcaRetryScheduler;
  private readonly heartbeatIntervalMs: number | null;
  private readonly silentTimeoutMs: number | null;
  private readonly onConnectionSilent?: (event: ArcaMultiFeedSilentEvent) => void;

  private readonly listeners = new Set<() => void>();
  private readonly pendingPings = new Map<number, MfPendingPing>();

  private socket: WebSocketLike | null = null;
  private detachSocketListeners: (() => void) | null = null;
  private connectUrl: string | null = null;
  private activeTicketProvider?: ArcaRoomTicketProvider;
  private connectGeneration = 0;
  private nextRequestId = 1;
  private status: ArcaRelayConnectionStatus = "disconnected";
  private lastCursor: number | null = null;
  private logIdHex: string | null = null;
  private lastInboundFrameAtMs: number | null = null;
  private lastError: string | null = null;
  private reconnectCount = 0;
  private isReconnecting = false;
  private reconnectAttempt = 0;
  private tokenRefreshAttempts = 0;
  /** When the current connection was established; `null` once its loss has been handled. */
  private connectedAtMs: number | null = null;
  private isRefreshingToken = false;
  private hasActiveSubscription = false;
  private activeSubOptions: ArcaMultiFeedSubscribeOptions | null = null;
  private activeSubCaughtUp = false;
  private pendingSubscribe: MfPendingSubscribe | null = null;
  private pendingUnsubscribe: MfPendingUnsubscribe | null = null;
  private cancelReconnectTimer: (() => void) | null = null;
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  private silenceNotifiedForLastInboundAt: number | null = null;
  private currentSnapshot: ArcaMultiFeedClientSnapshot;

  constructor(options: ArcaMultiFeedClientOptions = {}) {
    if (options.sessionIdHex !== undefined) {
      const bytes = hexToFixedBytes(options.sessionIdHex, 16, "sessionIdHex");
      if (bytes.every((b) => b === 0)) {
        throw createArcaError(
          "InvalidCbor",
          "ArcaMultiFeedClient sessionIdHex must be non-zero",
        );
      }
      this.sessionIdHex = options.sessionIdHex.toLowerCase();
    } else {
      this.sessionIdHex = randomNonZeroId16Hex();
    }
    this.webSocketFactory = options.webSocketFactory ?? defaultWebSocketFactory;
    this.defaultTicketProvider = options.ticket;
    this.autoReconnect = options.autoReconnect ?? false;
    this.reconnectBaseDelayMs = mfNormalizePositiveMs(
      options.reconnectBaseDelayMs,
      MF_DEFAULT_RECONNECT_BASE_DELAY_MS,
    );
    this.reconnectMaxDelayMs = Math.max(
      this.reconnectBaseDelayMs,
      mfNormalizePositiveMs(
        options.reconnectMaxDelayMs,
        MF_DEFAULT_RECONNECT_MAX_DELAY_MS,
      ),
    );
    this.maxReconnectAttempts =
      options.maxReconnectAttempts === Number.POSITIVE_INFINITY
        ? Number.POSITIVE_INFINITY
        : options.maxReconnectAttempts !== undefined &&
            Number.isFinite(options.maxReconnectAttempts) &&
            options.maxReconnectAttempts >= 0
          ? Math.trunc(options.maxReconnectAttempts)
          : MF_DEFAULT_MAX_RECONNECT_ATTEMPTS;
    this.maxTokenRefreshAttempts =
      options.maxTokenRefreshAttempts !== undefined &&
      Number.isFinite(options.maxTokenRefreshAttempts) &&
      options.maxTokenRefreshAttempts >= 0
        ? Math.trunc(options.maxTokenRefreshAttempts)
        : MF_DEFAULT_MAX_TOKEN_REFRESH_ATTEMPTS;
    this.retryScheduler = options.retryScheduler ?? mfDefaultRetryScheduler;
    this.heartbeatIntervalMs =
      options.heartbeatIntervalMs !== undefined &&
      Number.isFinite(options.heartbeatIntervalMs) &&
      options.heartbeatIntervalMs > 0
        ? Math.trunc(options.heartbeatIntervalMs)
        : null;
    this.silentTimeoutMs =
      options.silentTimeoutMs !== undefined &&
      Number.isFinite(options.silentTimeoutMs) &&
      options.silentTimeoutMs > 0
        ? Math.trunc(options.silentTimeoutMs)
        : null;
    this.onConnectionSilent = options.onConnectionSilent;
    this.currentSnapshot = this.buildSnapshot();
  }

  subscribeStatus = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (): ArcaMultiFeedClientSnapshot => this.currentSnapshot;

  async connect(
    url: string,
    options?: ArcaMultiFeedConnectOptions,
  ): Promise<ArcaMultiFeedClientSnapshot> {
    this.disconnect();
    const generation = (this.connectGeneration += 1);
    this.connectUrl = url;
    this.activeTicketProvider =
      options?.ticket !== undefined ? options.ticket : this.defaultTicketProvider;
    this.status = "connecting";
    this.lastError = null;
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
    this.tokenRefreshAttempts = 0;
    this.isRefreshingToken = false;
    this.publish();
    await this.openRawSocket(url, this.activeTicketProvider, generation, false);
    return this.currentSnapshot;
  }

  /** Convenience helper combining `connect(url)` and `subscribe(options)`. */
  async connectAndSubscribe(
    url: string,
    options: ArcaMultiFeedSubscribeOptions & ArcaMultiFeedConnectOptions,
  ): Promise<ArcaMultiFeedSubscribeResult> {
    await this.connect(url, { ticket: options.ticket });
    return this.subscribe(options);
  }

  async subscribe(
    options: ArcaMultiFeedSubscribeOptions,
  ): Promise<ArcaMultiFeedSubscribeResult> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "ArcaMultiFeedClient must be connected before calling subscribe()",
      );
    }
    const requestId = this.allocateRequestId();
    const frame = createMultiFeedSubscribeFrame({
      sessionIdHex: this.sessionIdHex,
      requestId,
      afterCursor: options.afterCursor ?? null,
      mode: options.mode ?? "changes",
      maxBatchEvents: options.maxBatchEvents ?? 256,
      expectedLogIdHex: options.expectedLogIdHex ?? null,
      documentFilter: options.documentFilter ?? null,
    });
    const encoded = encodeWireFrame(frame);
    if (this.pendingSubscribe !== null) {
      const prev = this.pendingSubscribe;
      this.pendingSubscribe = null;
      prev.reject(
        createArcaError(
          "Superseded",
          "Multi-feed subscription was replaced by a newer subscribe() call",
        ),
      );
    }
    this.activeSubOptions = options;
    this.activeSubCaughtUp = false;
    this.hasActiveSubscription = true;
    const ws = this.socket;
    return new Promise<ArcaMultiFeedSubscribeResult>((resolve, reject) => {
      this.pendingSubscribe = { requestId, resolve, reject };
      try {
        ws.send(encoded);
      } catch (error) {
        if (this.pendingSubscribe?.requestId === requestId) {
          this.pendingSubscribe = null;
        }
        this.hasActiveSubscription = false;
        reject(error);
      }
    });
  }

  async unsubscribe(): Promise<void> {
    if (this.status !== "connected" || !this.socket) {
      throw createArcaError(
        "Disconnected",
        "ArcaMultiFeedClient must be connected before calling unsubscribe()",
      );
    }
    const requestId = this.allocateRequestId();
    const frame = createMultiFeedUnsubscribeFrame({
      sessionIdHex: this.sessionIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket;
    return new Promise<void>((resolve, reject) => {
      this.pendingUnsubscribe = { requestId, resolve, reject };
      try {
        ws.send(encoded);
      } catch (error) {
        if (this.pendingUnsubscribe?.requestId === requestId) {
          this.pendingUnsubscribe = null;
        }
        reject(error);
      }
    });
  }

  ping(): void {
    if (this.status !== "connected" || !this.socket || !this.hasActiveSubscription) {
      return;
    }
    const frame = createPingFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: MF_ZERO_DOC_ID,
      scopeIdHex: null,
      requestId: this.allocateRequestId(),
    });
    this.socket.send(encodeWireFrame(frame));
  }

  async pingAndWait(
    timeoutMs = MF_DEFAULT_PING_TIMEOUT_MS,
  ): Promise<{ readonly rttMs: number }> {
    if (this.status !== "connected" || !this.socket || !this.hasActiveSubscription) {
      throw createArcaError(
        "Disconnected",
        "ArcaMultiFeedClient must be connected and subscribed before calling pingAndWait()",
      );
    }
    const requestId = this.allocateRequestId();
    const sentAtMs = Date.now();
    const frame = createPingFrame({
      sessionIdHex: this.sessionIdHex,
      documentIdHex: MF_ZERO_DOC_ID,
      scopeIdHex: null,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket;
    return new Promise<{ readonly rttMs: number }>((resolve, reject) => {
      const effectiveTimeout =
        Number.isFinite(timeoutMs) && timeoutMs > 0
          ? Math.trunc(timeoutMs)
          : MF_DEFAULT_PING_TIMEOUT_MS;
      const timer = setTimeout(() => {
        const pending = this.pendingPings.get(requestId);
        if (pending) {
          this.pendingPings.delete(requestId);
          pending.reject(
            createArcaError(
              "Timeout",
              `Multi-feed Ping request ${requestId} timed out after ${effectiveTimeout}ms`,
            ),
          );
        }
      }, effectiveTimeout);
      this.pendingPings.set(requestId, { sentAtMs, timer, resolve, reject });
      try {
        ws.send(encoded);
      } catch (error) {
        clearTimeout(timer);
        this.pendingPings.delete(requestId);
        reject(error);
      }
    });
  }

  disconnect(): void {
    this.connectGeneration += 1;
    this.stopHeartbeatTimer();
    if (this.cancelReconnectTimer !== null) {
      const cancel = this.cancelReconnectTimer;
      this.cancelReconnectTimer = null;
      cancel();
    }
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
    this.tokenRefreshAttempts = 0;
    this.isRefreshingToken = false;
    this.hasActiveSubscription = false;
    this.activeSubOptions = null;
    this.activeSubCaughtUp = false;
    const err = createArcaError(
      "Disconnected",
      "ArcaMultiFeedClient disconnected",
    );
    this.teardownSocket(true, 1000, "client disconnect", err);
    this.status = "disconnected";
    this.publish();
  }

  dispose(): void {
    this.disconnect();
    this.listeners.clear();
  }

  [Symbol.dispose](): void {
    this.dispose();
  }

  private allocateRequestId(): number {
    const id = this.nextRequestId;
    this.nextRequestId += 1;
    return id;
  }

  private async resolveProtocols(
    ticketProvider?: ArcaRoomTicketProvider,
  ): Promise<string[]> {
    if (ticketProvider === undefined) {
      return buildArcaWebSocketProtocols();
    }
    if (typeof ticketProvider === "string") {
      return buildArcaWebSocketProtocols(ticketProvider);
    }
    const resolved = await ticketProvider();
    return buildArcaWebSocketProtocols(resolved);
  }

  private async openRawSocket(
    url: string,
    ticketProvider: ArcaRoomTicketProvider | undefined,
    generation: number,
    isReconnect: boolean,
  ): Promise<void> {
    const protocols = await this.resolveProtocols(ticketProvider);
    if (this.connectGeneration !== generation) {
      throw createArcaError("Disconnected", "ArcaMultiFeedClient disconnected");
    }
    const ws = this.webSocketFactory(url, protocols);
    ws.binaryType = "arraybuffer";
    this.socket = ws;
    return new Promise<void>((resolve, reject) => {
      let opened = false;
      let inboundChain: Promise<void> = Promise.resolve();

      const onOpen = () => {
        if (this.socket !== ws || this.connectGeneration !== generation) {
          return;
        }
        opened = true;
        this.status = "connected";
        this.connectedAtMs = Date.now();
        this.isReconnecting = false;
        this.reconnectAttempt = 0;
        if (isReconnect) {
          this.reconnectCount += 1;
        }
        this.lastInboundFrameAtMs = Date.now();
        this.silenceNotifiedForLastInboundAt = null;
        this.lastError = null;
        this.publish();
        resolve();
      };

      const onMessage = (rawEvent: unknown) => {
        if (this.socket !== ws) {
          return;
        }
        const event = rawEvent as WebSocketMessageEventLike;
        inboundChain = inboundChain
          .then(() => extractBinaryFrameData(event.data))
          .then((bytes) => {
            if (this.socket !== ws || !bytes) {
              return;
            }
            const frame = decodeWireFrame(bytes);
            this.lastInboundFrameAtMs = Date.now();
            this.silenceNotifiedForLastInboundAt = null;
            this.handleInboundFrame(frame);
          })
          .catch((error: unknown) => {
            if (this.socket !== ws) {
              return;
            }
            this.failSession(error);
          });
      };

      const onError = () => {
        if (this.socket !== ws) {
          return;
        }
        const err = createArcaError(
          "Disconnected",
          "Multi-feed WebSocket transport error",
        );
        if (!opened) {
          this.teardownSocket(false, 1000, "connect error", err);
          if (!isReconnect) {
            this.status = "failed";
            this.lastError = err.message;
            this.publish();
          }
          reject(err);
        } else {
          this.handleSocketDrop(ws, err);
        }
      };

      const onClose = () => {
        if (this.socket !== ws) {
          return;
        }
        const err = createArcaError(
          "Disconnected",
          "Multi-feed WebSocket closed",
        );
        if (!opened) {
          this.teardownSocket(false, 1000, "closed before open", err);
          if (!isReconnect) {
            this.status = "failed";
            this.lastError = err.message;
            this.publish();
          }
          reject(err);
        } else {
          this.handleSocketDrop(ws, err);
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

  private handleInboundFrame(frame: ArcaWireFrame): void {
    switch (frame.payload.kind) {
      case "multiFeedBatch": {
        const batch: ArcaMultiFeedBatch = Object.freeze({
          events: frame.payload.events,
          nextCursor: frame.payload.nextCursor,
          caughtUp: frame.payload.caughtUp,
          logIdHex: frame.payload.logIdHex,
        });
        this.lastCursor = batch.nextCursor;
        this.logIdHex = batch.logIdHex;
        this.tokenRefreshAttempts = 0;
        this.isRefreshingToken = false;
        this.startHeartbeatTimerIfConfigured();
        if (
          this.pendingSubscribe !== null &&
          frame.requestId === this.pendingSubscribe.requestId
        ) {
          const pending = this.pendingSubscribe;
          const opts = this.activeSubOptions;
          try {
            opts?.onBatch(batch);
          } catch (error) {
            this.pendingSubscribe = null;
            this.hasActiveSubscription = false;
            pending.reject(error);
            return;
          }
          if (batch.caughtUp) {
            this.pendingSubscribe = null;
            this.activeSubCaughtUp = true;
            this.publish();
            pending.resolve(
              Object.freeze({
                status: "caughtUp" as const,
                batch,
                nextCursor: batch.nextCursor,
                logIdHex: batch.logIdHex,
              }),
            );
          } else {
            this.publish();
          }
        } else if (this.activeSubCaughtUp && this.activeSubOptions !== null) {
          this.publish();
          try {
            this.activeSubOptions.onBatch(batch);
          } catch (error) {
            this.lastError = this.formatError(error);
            this.publish();
            this.activeSubOptions.onError?.(error);
          }
        }
        break;
      }
      case "multiFeedCursorExpired": {
        const expired: ArcaMultiFeedCursorExpired = Object.freeze({
          prunedThroughCursor: frame.payload.prunedThroughCursor,
          latestCursor: frame.payload.latestCursor,
          logIdHex: frame.payload.logIdHex,
        });
        this.logIdHex = expired.logIdHex;
        this.tokenRefreshAttempts = 0;
        this.isRefreshingToken = false;
        this.hasActiveSubscription = false;
        this.activeSubCaughtUp = false;
        const pending =
          this.pendingSubscribe !== null &&
          frame.requestId === this.pendingSubscribe.requestId
            ? this.pendingSubscribe
            : null;
        if (pending !== null) {
          this.pendingSubscribe = null;
        }
        this.publish();
        try {
          this.activeSubOptions?.onCursorExpired?.(expired);
        } catch (error) {
          if (pending !== null) {
            pending.reject(error);
            return;
          }
          this.activeSubOptions?.onError?.(error);
          return;
        }
        if (pending !== null) {
          pending.resolve(
            Object.freeze({
              status: "cursorExpired" as const,
              expired,
              prunedThroughCursor: expired.prunedThroughCursor,
              latestCursor: expired.latestCursor,
              logIdHex: expired.logIdHex,
            }),
          );
        }
        break;
      }
      case "multiFeedUnsubscribe": {
        this.hasActiveSubscription = false;
        this.activeSubCaughtUp = false;
        this.stopHeartbeatTimer();
        if (
          this.pendingUnsubscribe !== null &&
          frame.requestId === this.pendingUnsubscribe.requestId
        ) {
          const pending = this.pendingUnsubscribe;
          this.pendingUnsubscribe = null;
          this.publish();
          pending.resolve();
        }
        break;
      }
      case "nack": {
        const err: ArcaRelayNackError = createRelayNackError(frame.payload);
        this.lastError = err.message;
        if (frame.payload.code === "TokenExpired") {
          this.handleTokenExpiredNack(err);
          return;
        }
        if (
          this.pendingSubscribe !== null &&
          (frame.requestId === null ||
            frame.requestId === this.pendingSubscribe.requestId)
        ) {
          const pending = this.pendingSubscribe;
          this.pendingSubscribe = null;
          this.hasActiveSubscription = false;
          this.activeSubCaughtUp = false;
          this.publish();
          pending.reject(err);
          return;
        }
        if (
          this.pendingUnsubscribe !== null &&
          frame.requestId === this.pendingUnsubscribe.requestId
        ) {
          const pending = this.pendingUnsubscribe;
          this.pendingUnsubscribe = null;
          this.publish();
          pending.reject(err);
          return;
        }
        if (
          this.autoReconnect &&
          (isTransientNackCode(frame.payload.code) ||
            frame.payload.code === "SlowConsumer") &&
          this.socket
        ) {
          this.handleSocketDrop(this.socket, err);
          return;
        }
        this.failSession(err);
        break;
      }
      case "ping": {
        if (this.status === "connected" && this.socket) {
          const pong = createPongFrame({
            sessionIdHex: this.sessionIdHex,
            documentIdHex: MF_ZERO_DOC_ID,
            scopeIdHex: null,
            requestId: frame.requestId,
          });
          this.socket.send(encodeWireFrame(pong));
        }
        break;
      }
      case "pong": {
        if (frame.requestId !== null) {
          const pending = this.pendingPings.get(frame.requestId);
          if (pending) {
            this.pendingPings.delete(frame.requestId);
            if (pending.timer !== null) {
              clearTimeout(pending.timer);
            }
            pending.resolve(
              Object.freeze({ rttMs: Math.max(0, Date.now() - pending.sentAtMs) }),
            );
          }
        }
        break;
      }
      case "close": {
        if (this.socket) {
          this.handleSocketDrop(
            this.socket,
            createArcaError("Disconnected", "Relay closed multi-feed session"),
          );
        }
        break;
      }
      default:
        break;
    }
  }

  private startHeartbeatTimerIfConfigured(): void {
    if (
      this.heartbeatTimer !== null ||
      (this.heartbeatIntervalMs === null && this.silentTimeoutMs === null)
    ) {
      return;
    }
    const tickMs = Math.max(
      25,
      Math.min(
        this.heartbeatIntervalMs ?? Number.POSITIVE_INFINITY,
        this.silentTimeoutMs !== null
          ? Math.max(25, Math.floor(this.silentTimeoutMs / 2))
          : Number.POSITIVE_INFINITY,
      ),
    );
    let lastPingSentAt = Date.now();
    this.heartbeatTimer = setInterval(() => {
      if (this.status !== "connected" || !this.socket || !this.hasActiveSubscription) {
        return;
      }
      const now = Date.now();
      if (
        this.heartbeatIntervalMs !== null &&
        now - lastPingSentAt >= this.heartbeatIntervalMs
      ) {
        lastPingSentAt = now;
        try {
          this.ping();
        } catch {
          // Ignore send errors; socket drop handler will trigger.
        }
      }
      if (
        this.silentTimeoutMs !== null &&
        this.lastInboundFrameAtMs !== null &&
        now - this.lastInboundFrameAtMs >= this.silentTimeoutMs &&
        this.silenceNotifiedForLastInboundAt !== this.lastInboundFrameAtMs
      ) {
        this.silenceNotifiedForLastInboundAt = this.lastInboundFrameAtMs;
        try {
          this.onConnectionSilent?.(
            Object.freeze({
              silentForMs: now - this.lastInboundFrameAtMs,
              lastInboundFrameAtMs: this.lastInboundFrameAtMs,
            }),
          );
        } catch {
          // Ignore listener errors.
        }
      }
    }, tickMs);
  }

  private stopHeartbeatTimer(): void {
    if (this.heartbeatTimer !== null) {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }

  /** Starts a new ticket-renewal budget when the connection being lost had been stable. */
  private renewTicketBudgetAfterStableConnection(): void {
    if (wasStableConnection(this.connectedAtMs)) {
      this.tokenRefreshAttempts = 0;
    }
    this.connectedAtMs = null;
  }

  private handleSocketDrop(ws: WebSocketLike, error: unknown): void {
    this.stopHeartbeatTimer();
    this.renewTicketBudgetAfterStableConnection();
    this.teardownSocket(false, 1000, "dropped", error);
    const subOpts = this.activeSubOptions;
    if (
      !this.autoReconnect ||
      this.connectUrl === null ||
      this.status === "disconnected"
    ) {
      this.hasActiveSubscription = false;
      this.activeSubCaughtUp = false;
      this.status = "disconnected";
      this.lastError = this.formatError(error);
      this.publish();
      subOpts?.onError?.(error);
      return;
    }
    this.scheduleReconnect(this.formatError(error));
  }

  private scheduleReconnect(reason: string): void {
    if (this.connectUrl === null || this.cancelReconnectTimer !== null) {
      return;
    }
    const nextAttempt = this.reconnectAttempt + 1;
    if (nextAttempt > this.maxReconnectAttempts) {
      this.isReconnecting = false;
      this.status = "failed";
      this.lastError = reason;
      this.publish();
      this.activeSubOptions?.onError?.(
        createArcaError("Disconnected", reason),
      );
      return;
    }
    const delayMs = Math.min(
      this.reconnectBaseDelayMs * 2 ** (nextAttempt - 1),
      this.reconnectMaxDelayMs,
    );
    const scheduledGen = this.connectGeneration;
    this.reconnectAttempt = nextAttempt;
    this.isReconnecting = true;
    this.status = "connecting";
    this.lastError = reason;
    this.publish();
    const cancel = this.retryScheduler(() => {
      this.cancelReconnectTimer = null;
      if (this.connectGeneration !== scheduledGen || this.connectUrl === null) {
        return;
      }
      const attemptGen = (this.connectGeneration += 1);
      const url = this.connectUrl;
      void this.openRawSocket(url, this.activeTicketProvider, attemptGen, true)
        .then(async () => {
          if (this.connectGeneration !== attemptGen) {
            return;
          }
          if (this.activeSubOptions !== null) {
            const sub = this.activeSubOptions;
            await this.subscribe({
              ...sub,
              afterCursor: this.lastCursor ?? sub.afterCursor ?? null,
              expectedLogIdHex: this.logIdHex ?? sub.expectedLogIdHex ?? null,
            });
          }
        })
        .catch((err: unknown) => {
          if (this.connectGeneration !== attemptGen) {
            return;
          }
          if (
            typeof err === "object" &&
            err !== null &&
            "nack" in err &&
            !isTransientNackCode((err as ArcaRelayNackError).nack.code) &&
            !((err as ArcaRelayNackError).nack.code === "TokenExpired" &&
              typeof this.activeTicketProvider === "function")
          ) {
            this.isReconnecting = false;
            this.status = "failed";
            this.lastError = this.formatError(err);
            this.publish();
            this.activeSubOptions?.onError?.(err);
            return;
          }
          this.scheduleReconnect(this.formatError(err));
        });
    }, delayMs);
    this.cancelReconnectTimer = cancel;
  }

  private handleTokenExpiredNack(err: ArcaRelayNackError): void {
    this.renewTicketBudgetAfterStableConnection();
    const canRefresh =
      typeof this.activeTicketProvider === "function" &&
      this.connectUrl !== null &&
      !this.isRefreshingToken &&
      this.tokenRefreshAttempts < this.maxTokenRefreshAttempts;

    if (!canRefresh) {
      this.failSession(err);
      return;
    }

    this.tokenRefreshAttempts += 1;
    this.isRefreshingToken = true;
    this.stopHeartbeatTimer();
    if (this.cancelReconnectTimer !== null) {
      const cancel = this.cancelReconnectTimer;
      this.cancelReconnectTimer = null;
      cancel();
    }

    const generation = (this.connectGeneration += 1);
    const reconnectUrl = this.connectUrl!;
    const ticketProvider = this.activeTicketProvider!;
    const reconnectErr = createArcaError(
      "Disconnected",
      "Multi-feed client reconnecting after TokenExpired",
    );
    this.teardownSocket(false, 1000, "token refresh", reconnectErr);
    this.isReconnecting = true;
    this.reconnectAttempt = this.tokenRefreshAttempts;
    this.status = "connecting";
    this.lastError = this.formatError(err);
    this.publish();

    void this.openRawSocket(reconnectUrl, ticketProvider, generation, true)
      .then(async () => {
        if (this.connectGeneration !== generation) {
          return;
        }
        this.isRefreshingToken = false;
        if (this.activeSubOptions !== null) {
          const sub = this.activeSubOptions;
          await this.subscribe({
            ...sub,
            afterCursor: this.lastCursor ?? sub.afterCursor ?? null,
            expectedLogIdHex: this.logIdHex ?? sub.expectedLogIdHex ?? null,
          });
        }
      })
      .catch((refreshErr: unknown) => {
        if (this.connectGeneration !== generation) {
          return;
        }
        this.isRefreshingToken = false;
        const isRefreshableTokenErr =
          typeof refreshErr === "object" &&
          refreshErr !== null &&
          "nack" in refreshErr &&
          (refreshErr as ArcaRelayNackError).nack.code === "TokenExpired" &&
          typeof this.activeTicketProvider === "function" &&
          this.tokenRefreshAttempts < this.maxTokenRefreshAttempts;
        const isTerminalNack =
          typeof refreshErr === "object" &&
          refreshErr !== null &&
          "nack" in refreshErr &&
          !isTransientNackCode((refreshErr as ArcaRelayNackError).nack.code) &&
          !isRefreshableTokenErr;
        if (this.autoReconnect && !isTerminalNack) {
          this.scheduleReconnect(this.formatError(refreshErr));
          return;
        }
        this.failSession(refreshErr);
      });
  }

  private failSession(error: unknown): void {
    this.connectGeneration += 1;
    this.stopHeartbeatTimer();
    if (this.cancelReconnectTimer !== null) {
      const cancel = this.cancelReconnectTimer;
      this.cancelReconnectTimer = null;
      cancel();
    }
    this.teardownSocket(false, 1002, "protocol error", error);
    this.hasActiveSubscription = false;
    this.activeSubCaughtUp = false;
    this.isReconnecting = false;
    this.isRefreshingToken = false;
    this.status = "failed";
    this.lastError = this.formatError(error);
    this.publish();
    this.activeSubOptions?.onError?.(error);
  }

  private teardownSocket(
    sendClose: boolean,
    closeCode: number,
    closeReason: string,
    rejectErr: unknown,
  ): void {
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    if (this.pendingSubscribe !== null) {
      const p = this.pendingSubscribe;
      this.pendingSubscribe = null;
      p.reject(rejectErr);
    }
    if (this.pendingUnsubscribe !== null) {
      const p = this.pendingUnsubscribe;
      this.pendingUnsubscribe = null;
      p.reject(rejectErr);
    }
    for (const pending of this.pendingPings.values()) {
      if (pending.timer !== null) {
        clearTimeout(pending.timer);
      }
      pending.reject(rejectErr);
    }
    this.pendingPings.clear();
    if (ws) {
      if (sendClose && this.status === "connected" && this.hasActiveSubscription) {
        try {
          ws.send(
            encodeWireFrame(
              createCloseFrame({
                sessionIdHex: this.sessionIdHex,
                documentIdHex: MF_ZERO_DOC_ID,
                scopeIdHex: null,
              }),
            ),
          );
        } catch {
          // Ignore send errors during disconnect.
        }
      }
      try {
        ws.close(closeCode, closeReason);
      } catch {
        // Ignore close errors.
      }
    }
  }

  private formatError(error: unknown): string {
    if (isArcaError(error)) {
      return `${error.code}: ${error.message}`;
    }
    return error instanceof Error ? error.message : String(error);
  }

  private buildSnapshot(): ArcaMultiFeedClientSnapshot {
    return Object.freeze({
      status: this.status,
      sessionIdHex: this.sessionIdHex,
      lastCursor: this.lastCursor,
      logIdHex: this.logIdHex,
      lastInboundFrameAtMs: this.lastInboundFrameAtMs,
      lastError: this.lastError,
      reconnectCount: this.reconnectCount,
      isReconnecting: this.isReconnecting,
    });
  }

  private publish(): void {
    this.currentSnapshot = this.buildSnapshot();
    for (const listener of this.listeners) {
      listener();
    }
  }
}
