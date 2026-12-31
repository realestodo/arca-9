import CryptoKit
import Foundation
import Observation
import os
import CArca9FFI

/// Minimal bidirectional binary WebSocket transport used by `ArcaRelaySyncSession`.
/// Production connections wrap `URLSessionWebSocketTask`; tests can inject a deterministic
/// mock transport via `connect(transportFactory:)` or `connect(transport:)`.
public protocol ArcaRelayTransport: AnyObject, Sendable {
    func send(_ data: Data) async throws
    func receive() async throws -> Data
    func close()
}

private final class URLSessionRelayTransport: ArcaRelayTransport, @unchecked Sendable {
    private let session: URLSession
    private let task: URLSessionWebSocketTask

    init(request: URLRequest, maximumMessageSize: Int) {
        let session = URLSession(configuration: .default)
        let task = session.webSocketTask(with: request)
        task.maximumMessageSize = maximumMessageSize
        self.session = session
        self.task = task
        task.resume()
    }

    func send(_ data: Data) async throws {
        do {
            try await task.send(.data(data))
        } catch {
            if let authErr = ArcaRoomTicket.mapUpgradeHttpError(response: task.response) {
                throw authErr
            }
            throw error
        }
    }

    func receive() async throws -> Data {
        while true {
            let message: URLSessionWebSocketTask.Message
            do {
                message = try await task.receive()
            } catch {
                if let authErr = ArcaRoomTicket.mapUpgradeHttpError(response: task.response) {
                    throw authErr
                }
                throw error
            }
            switch message {
            case .data(let bytes):
                return bytes
            case .string:
                throw ArcaError.invalidCbor(
                    "RelayHandshakeFailed: Relay returned non-binary WebSocket message"
                )
            @unknown default:
                continue
            }
        }
    }

    func sendCloseAndClose(_ closeBytes: Data) {
        task.send(.data(closeBytes)) { _ in }
        close()
    }

    func close() {
        task.cancel(with: .normalClosure, reason: nil)
        session.invalidateAndCancel()
    }
}

/// Reconnect backoff and active client heartbeat (`Ping` -> `Pong`) configuration for
/// `ArcaRelaySyncSession` (`SW7`).
public struct ArcaReconnectPolicy: Equatable, Sendable {
    public var enabled: Bool
    public var initialDelayNanoseconds: UInt64
    public var maxDelayNanoseconds: UInt64
    public var maxAttempts: Int?
    public var heartbeatIntervalNanoseconds: UInt64?
    public var heartbeatTimeoutNanoseconds: UInt64
    public var maxTokenRefreshAttempts: Int

    public init(
        enabled: Bool = true,
        initialDelayNanoseconds: UInt64 = 100_000_000,
        maxDelayNanoseconds: UInt64 = 5_000_000_000,
        maxAttempts: Int? = nil,
        heartbeatIntervalNanoseconds: UInt64? = 15_000_000_000,
        heartbeatTimeoutNanoseconds: UInt64 = 10_000_000_000,
        maxTokenRefreshAttempts: Int = 3
    ) {
        self.enabled = enabled
        self.initialDelayNanoseconds = initialDelayNanoseconds
        self.maxDelayNanoseconds = maxDelayNanoseconds
        self.maxAttempts = maxAttempts
        self.heartbeatIntervalNanoseconds = heartbeatIntervalNanoseconds
        self.heartbeatTimeoutNanoseconds = heartbeatTimeoutNanoseconds
        self.maxTokenRefreshAttempts = max(0, maxTokenRefreshAttempts)
    }

    /// Default policy: automatic exponential-backoff reconnect (`100ms` -> `5s`, unlimited attempts)
    /// and active `15s` / `10s` client heartbeat.
    public static let `default` = ArcaReconnectPolicy()

    /// Disabled policy: no automatic reconnect and no active client heartbeat.
    public static let disabled = ArcaReconnectPolicy(
        enabled: false,
        heartbeatIntervalNanoseconds: nil
    )

    /// Computes exponential backoff delay `min(maxDelay, initialDelay * 2^(attempt - 1))`.
    public func delayNanoseconds(forAttempt attempt: Int) -> UInt64 {
        guard attempt > 1 else {
            return min(initialDelayNanoseconds, maxDelayNanoseconds)
        }
        var delay = initialDelayNanoseconds
        for _ in 1..<attempt {
            if delay >= maxDelayNanoseconds {
                return maxDelayNanoseconds
            }
            let (doubled, overflow) = delay.multipliedReportingOverflow(by: 2)
            if overflow || doubled >= maxDelayNanoseconds {
                return maxDelayNanoseconds
            }
            delay = doubled
        }
        return min(delay, maxDelayNanoseconds)
    }
}

/// When typed text leaves this replica. Local commits are immediate in both modes, and any edit other
/// than typing or deleting text is sent at once, after the text typed before it.
public enum ArcaTypingDelivery: Equatable, Sendable {
    /// Sends consecutive typing together when a word ends (whitespace, punctuation or a symbol),
    /// after a 400 ms pause, or 1 s after the first unsent edit, whichever comes first.
    case word
    /// Sends every edit as soon as it is committed. Peers see each letter, at the cost of one relay
    /// request and one provider transaction per keystroke.
    case letter

    static let pause: Duration = .milliseconds(400)
    static let maximumWait: Duration = .seconds(1)

    /// Whether a commit only types or deletes text and does not end a word.
    static func isUnfinishedTyping(_ patches: [ArcaPatch]) -> Bool {
        var editsText = false
        for patch in patches {
            switch patch {
            case .textInserted(_, _, let text):
                guard !text.contains(where: { $0.isWhitespace || $0.isPunctuation || $0.isSymbol }) else {
                    return false
                }
                editsText = true
            case .textDeleted:
                editsText = true
            case .marksChanged:
                // Typing with an active mark also reports the marks of the new text.
                continue
            default:
                return false
            }
        }
        return editsText
    }
}

/// Outcome returned by `ArcaRelaySyncSession.resynchronizeFromRoom(url:)` when recovering
/// from a terminal relay refusal (ADR-0022 decision 8.5, rule B-5).
public struct ArcaResyncOutcome: Equatable, Sendable {
    public let rejectedChanges: [Data]
    public let serverStateHash: ArcaStateHash

    public init(rejectedChanges: [Data], serverStateHash: ArcaStateHash) {
        self.rejectedChanges = rejectedChanges
        self.serverStateHash = serverStateHash
    }
}

/// The `ChangeBatch` requests a relay session has sent and not yet seen
/// answered, in request order. A batch is never dropped: a Nack hands every
/// in-flight batch (the rejected one and the later ones that depend on it)
/// back for requeueing in its original order.
public struct ArcaInFlightBatches: Sendable {
    private var entries: [(requestId: UInt64, changes: [Data])] = []

    public init() {}

    public var count: Int { entries.count }

    public mutating func begin(requestId: UInt64, changes: [Data]) {
        entries.append((requestId, changes))
    }

    public mutating func acknowledge(requestId: UInt64?) {
        guard let requestId else { return }
        entries.removeAll { $0.requestId == requestId }
    }

    /// Returns every in-flight change in order for requeueing, or `nil` when
    /// `requestId` is no longer in flight because an earlier Nack already
    /// handed its batch back.
    public mutating func reject(requestId: UInt64?) -> [Data]? {
        if let requestId, !entries.contains(where: { $0.requestId == requestId }) {
            return nil
        }
        return takeAll()
    }

    public mutating func takeAll() -> [Data] {
        let changes = entries.flatMap(\.changes)
        entries.removeAll()
        return changes
    }
}

/// Live WebSocket sync session connecting an `ArcaObservableDocument` replica to
/// the Rust `WebSocketRelay` (`collab-ws`, `specs/007-sync-protocol.md`).
///
/// Invariant: Local command commits on `ArcaObservableDocument` never wait for
/// network durability or relay acknowledgement; outbound changes are drained and
/// transmitted asynchronously over the WebSocket session.
@MainActor
@Observable
public final class ArcaRelaySyncSession {
    public let sessionId: ArcaId
    public let document: ArcaObservableDocument
    public let reconnectPolicy: ArcaReconnectPolicy
    /// When typed text is sent to the relay.
    public let typingDelivery: ArcaTypingDelivery
    /// Optional stable device identifier (`1..=128` UTF-8 bytes) advertised in `ClientHello`
    /// `options[0]` when `deviceActorManager == nil` to request a relay-managed exclusive embedded
    /// actor slot (`Wave C Item 9(b)`).
    public let deviceId: String?

    public private(set) var state: ArcaRelayConnectionState = .disconnected {
        didSet {
            guard oldValue != state else { return }
            let next = state
            switch next {
            case .failed, .diverged, .disconnected:
                if activeDeviceLease != nil {
                    scheduleDeviceLeaseRelease(markAmbiguous: true)
                }
            case .connecting, .connected, .reconnecting:
                break
            }
            for observer in stateObservers.values {
                observer(next)
            }
        }
    }
    public private(set) var ackedChangeIds: [ArcaStateHash] = []
    public private(set) var inFlightRequestCount: Int = 0
    public private(set) var receivedFanoutBatches: Int = 0
    public private(set) var peerPresence: [ArcaId: Data] = [:]
    public private(set) var lastNackDiagnostic: String?
    public private(set) var lastTerminalNack: ArcaWireNack?
    public private(set) var lineage: ArcaScopeLineage?
    public private(set) var lastRejectedChanges: [Data] = []
    /// Inbound messages that could not be decoded or applied.
    public private(set) var inboundFailureCount: Int = 0
    public private(set) var lastInboundFailure: String?
    /// Addition C device-actor lease metadata (`ADR-0029`).
    public private(set) var didReuseDeviceActor: Bool = false
    public private(set) var deviceActorRotationReason: ArcaDeviceActorRotationReason?
    public var currentDeviceLease: ArcaDeviceActorLease? { activeDeviceLease }
    /// Exclusive embedded actor slot assigned by the relay in `ServerHello` when `deviceId` was
    /// advertised in `ClientHello` (`Wave C Item 9(b)`).
    public private(set) var assignedActorId: ArcaId?

    static let logger = Logger(subsystem: "dev.arca9.swiftui", category: "relay-session")

    private final class ActiveFeedSubscription {
        let subscribeRequestId: UInt64
        let onBatch: @Sendable (ArcaFeedBatch) throws -> Void
        let onCursorExpired: (@Sendable (ArcaFeedCursorExpired) throws -> Void)?
        let onLineage: (@Sendable (ArcaScopeLineage) throws -> Void)?
        var caughtUp: Bool = false

        init(
            subscribeRequestId: UInt64,
            onBatch: @escaping @Sendable (ArcaFeedBatch) throws -> Void,
            onCursorExpired: (@Sendable (ArcaFeedCursorExpired) throws -> Void)?,
            onLineage: (@Sendable (ArcaScopeLineage) throws -> Void)? = nil
        ) {
            self.subscribeRequestId = subscribeRequestId
            self.onBatch = onBatch
            self.onCursorExpired = onCursorExpired
            self.onLineage = onLineage
        }
    }

    private final class ActiveReadStreamState {
        let stateHash: ArcaStateHash
        let totalBytes: UInt64
        let expectedSha256: ArcaStateHash
        var buffer: Data
        var offset: UInt64 = 0

        init(stateHash: ArcaStateHash, totalBytes: UInt64, expectedSha256: ArcaStateHash) {
            self.stateHash = stateHash
            self.totalBytes = totalBytes
            self.expectedSha256 = expectedSha256
            self.buffer = Data()
            self.buffer.reserveCapacity(Int(clamping: min(totalBytes, 4 * 1024 * 1024)))
        }
    }

    private enum PendingControlRequest {
        case lineage(CheckedContinuation<ArcaScopeLineage, Error>)
        case planReapply(CheckedContinuation<(plan: ArcaSuccessorReapplyPlan, planBytes: Data), Error>)
        case ack(CheckedContinuation<(durableIds: [ArcaStateHash], existingIds: [ArcaStateHash]), Error>)
        case read(CheckedContinuation<(stateHash: ArcaStateHash, viewBytes: Data), Error>)
        case successorIdMap(CheckedContinuation<ArcaSuccessorIdMapOutcome, Error>)
        case checkpoint(CheckedContinuation<ArcaWireCheckpointResponse, Error>)
        case feedSubscribe(ActiveFeedSubscription, CheckedContinuation<ArcaFeedSubscribeResult, Error>)
        case feedUnsubscribe(UInt64, CheckedContinuation<Void, Error>)

        func fail(with error: Error) {
            switch self {
            case .lineage(let continuation):
                continuation.resume(throwing: error)
            case .planReapply(let continuation):
                continuation.resume(throwing: error)
            case .ack(let continuation):
                continuation.resume(throwing: error)
            case .read(let continuation):
                continuation.resume(throwing: error)
            case .successorIdMap(let continuation):
                continuation.resume(throwing: error)
            case .checkpoint(let continuation):
                continuation.resume(throwing: error)
            case .feedSubscribe(_, let continuation):
                continuation.resume(throwing: error)
            case .feedUnsubscribe(_, let continuation):
                continuation.resume(throwing: error)
            }
        }
    }

    private final class ActiveCatchUpState {
        let requestId: UInt64
        let isResync: Bool
        let onSnapshotRestored: (() -> Void)?
        let continuation: CheckedContinuation<ArcaStateHash, Error>

        var snapshotStartInfo: (
            generation: UInt64,
            snapshotBlobHash: ArcaStateHash,
            totalBytes: UInt64,
            stateHash: ArcaStateHash
        )?
        var snapshotBuffer = Data()
        var snapshotOffset: UInt64 = 0
        var snapshotComplete = false
        var catchUpBatchStarted = false
        var catchUpChanges: [Data] = []
        var bufferedFanout: [[Data]] = []

        init(
            requestId: UInt64,
            isResync: Bool,
            onSnapshotRestored: (() -> Void)?,
            continuation: CheckedContinuation<ArcaStateHash, Error>
        ) {
            self.requestId = requestId
            self.isResync = isResync
            self.onSnapshotRestored = onSnapshotRestored
            self.continuation = continuation
        }
    }

    private struct ConnectionBlueprint {
        let resolveTicket: (@Sendable () async throws -> String?)?
        let makeTransport: @Sendable (String?) async throws -> any ArcaRelayTransport
        let hasDynamicTicketProvider: Bool
    }

    @ObservationIgnored
    private nonisolated(unsafe) var transport: (any ArcaRelayTransport)?
    @ObservationIgnored
    private var connectionBlueprint: ConnectionBlueprint?
    @ObservationIgnored
    private let defaultTicketProvider: ArcaRoomTicketProvider?
    @ObservationIgnored
    private var activeConnectionHasDynamicTicketProvider: Bool = false
    @ObservationIgnored
    private var tokenRefreshAttempts: Int = 0
    /// When the current connection was established; `nil` once its loss has been handled.
    @ObservationIgnored
    private var connectedSince: ContinuousClock.Instant?
    /// How long a connection must last for its ticket to count as valid.
    @ObservationIgnored
    var stableConnectionDuration: Duration = .seconds(10)
    @ObservationIgnored
    internal var urlTransportBuilder: @Sendable (URLRequest, Int) -> any ArcaRelayTransport = {
        URLSessionRelayTransport(request: $0, maximumMessageSize: $1)
    }
    @ObservationIgnored
    private nonisolated(unsafe) var receiveTask: Task<Void, Never>?
    @ObservationIgnored
    private nonisolated(unsafe) var heartbeatTask: Task<Void, Never>?
    @ObservationIgnored
    private nonisolated(unsafe) var reconnectTask: Task<Void, Never>?
    @ObservationIgnored
    private var isExplicitlyDisconnected: Bool = false
    @ObservationIgnored
    private var inboundFrameCounter: UInt64 = 0
    @ObservationIgnored
    private var sessionGeneration: UInt64 = 0
    @ObservationIgnored
    private var activeCatchUp: ActiveCatchUpState?
    @ObservationIgnored
    private nonisolated(unsafe) var outboundObserverId: UInt64?
    @ObservationIgnored
    private var nextRequestId: UInt64 = 1
    @ObservationIgnored
    private var nextPresenceSequence: UInt64 = 1
    @ObservationIgnored
    private var inFlight = ArcaInFlightBatches()
    @ObservationIgnored
    private var isFlushing: Bool = false
    /// Callers waiting for the flush in progress, which also sends the text that they released.
    @ObservationIgnored
    private var flushWaiters: [CheckedContinuation<Void, Never>] = []
    /// Time at which the typed text now held must be sent; `nil` while no text is held.
    @ObservationIgnored
    private var typingHoldDeadline: ContinuousClock.Instant?
    @ObservationIgnored
    private nonisolated(unsafe) var typingHoldTask: Task<Void, Never>?
    /// Latest presence body withheld until the text that its anchors may name has been sent.
    @ObservationIgnored
    private var presenceAfterTyping: Data?
    @ObservationIgnored
    private let transientRetryBaseDelay: Duration
    @ObservationIgnored
    private let transientRetryMaxDelay: Duration
    @ObservationIgnored
    private let localMaxFrameBytes: UInt64
    @ObservationIgnored
    private let maxAckedChangeIds: Int
    @ObservationIgnored
    private var negotiatedMaxFrameBytes: UInt64
    @ObservationIgnored
    private var transientRejections = 0
    @ObservationIgnored
    private nonisolated(unsafe) var retryTask: Task<Void, Never>?
    @ObservationIgnored
    private var presenceListeners: [UUID: AsyncStream<ArcaPresenceEvent>.Continuation] = [:]
    @ObservationIgnored
    private var peerPresenceSequences = ArcaPresenceWatermarks()
    @ObservationIgnored
    private var pendingQuiescentCheck: Bool = false
    @ObservationIgnored
    private var pendingControlRequests: [UInt64: PendingControlRequest] = [:]
    @ObservationIgnored
    private var activeReadStreams: [UInt64: ActiveReadStreamState] = [:]
    @ObservationIgnored
    private var activeFeedSubscription: ActiveFeedSubscription?
    @ObservationIgnored
    private let deviceActorManager: ArcaDeviceActorLeaseManager?
    @ObservationIgnored
    private nonisolated(unsafe) var activeDeviceLease: ArcaDeviceActorLease?
    @ObservationIgnored
    private var installedDeviceActorId: ArcaId?
    @ObservationIgnored
    private var deviceLeaseCaughtUp: Bool = false
    @ObservationIgnored
    private var localCommitBeforeCatchUp: Bool = false
    @ObservationIgnored
    private var deviceLeaseRotatedForPreCatchUp: Bool = false
    @ObservationIgnored
    private var deviceLeaseAmbiguous: Bool = false
    @ObservationIgnored
    private var deviceLeaseHasRejectedWrite: Bool = false
    @ObservationIgnored
    private var deviceLeaseNeedsRotation: Bool = false
    @ObservationIgnored
    private var deviceLeaseWriteEpoch: UInt64 = 0
    @ObservationIgnored
    private var autoStampedPrincipalId: String?
    @ObservationIgnored
    private var pendingRelayAssignedActorId: ArcaId?
    @ObservationIgnored
    private nonisolated(unsafe) var installingRelayActorId: ArcaId?
    @ObservationIgnored
    private nonisolated(unsafe) var installedRelayActorId: ArcaId?
    @ObservationIgnored
    private var relayAssignedActorBlocked: Bool = false
    @ObservationIgnored
    private nonisolated(unsafe) var deferredRelayActorRotationTarget: ArcaId?
    @ObservationIgnored
    private nonisolated(unsafe) var deferredRelayActorRotationSource: ArcaId?
    @ObservationIgnored
    private var relayActorRotationTask: Task<Void, Never>?
    @ObservationIgnored
    private var relayActorRotationTaskId: UInt64 = 0
    @ObservationIgnored
    private var inFlightRelayRotationTarget: ArcaId?
    @ObservationIgnored
    private nonisolated(unsafe) var transactionDrainObserverId: UInt64?
    @ObservationIgnored
    private var nextStateObserverId: UInt64 = 1
    @ObservationIgnored
    private var stateObservers: [UInt64: @MainActor (ArcaRelayConnectionState) -> Void] = [:]

    @discardableResult
    public func addStateObserver(
        _ observer: @escaping @MainActor (ArcaRelayConnectionState) -> Void
    ) -> UInt64 {
        let id = nextStateObserverId
        nextStateObserverId &+= 1
        stateObservers[id] = observer
        observer(state)
        return id
    }

    public func removeStateObserver(_ id: UInt64) {
        stateObservers.removeValue(forKey: id)
    }

    /// - Parameters:
    ///   - transientRetryBaseDelay: first resubmission delay after a transient
    ///     Nack; it doubles per consecutive transient Nack.
    ///   - transientRetryMaxDelay: upper bound of the resubmission delay.
    ///   - maxFrameBytes: maximum wire frame size advertised in `ClientHello`.
    ///   - maxAckedChangeIds: maximum history length retained in `ackedChangeIds`.
    ///   - reconnectPolicy: automatic reconnect backoff and client `Ping`/`Pong` heartbeat settings.
    ///   - typingDelivery: when typed text is sent to the relay.
    public init(
        sessionId: ArcaId,
        document: ArcaObservableDocument,
        transientRetryBaseDelay: Duration = .milliseconds(100),
        transientRetryMaxDelay: Duration = .seconds(5),
        maxFrameBytes: UInt64 = ArcaWireFrame.defaultMaxFrameBytes,
        maxAckedChangeIds: Int = 1024,
        reconnectPolicy: ArcaReconnectPolicy = .default,
        ticketProvider: ArcaRoomTicketProvider? = nil,
        deviceActorManager: ArcaDeviceActorLeaseManager? = nil,
        deviceId: String? = nil,
        typingDelivery: ArcaTypingDelivery = .word
    ) {
        let effectiveMaxBytes = maxFrameBytes > 0 ? maxFrameBytes : ArcaWireFrame.defaultMaxFrameBytes
        self.sessionId = sessionId
        self.document = document
        self.reconnectPolicy = reconnectPolicy
        self.typingDelivery = typingDelivery
        self.deviceId = deviceId
        self.defaultTicketProvider = ticketProvider
        self.deviceActorManager = deviceActorManager
        self.activeConnectionHasDynamicTicketProvider = (ticketProvider != nil)
        self.transientRetryBaseDelay = transientRetryBaseDelay
        self.transientRetryMaxDelay = transientRetryMaxDelay
        self.localMaxFrameBytes = effectiveMaxBytes
        self.negotiatedMaxFrameBytes = effectiveMaxBytes
        self.maxAckedChangeIds = max(0, maxAckedChangeIds)
        self.outboundObserverId = document.addOutboundObserver { [weak self] _, patches in
            guard let self else { return }
            let holdsTyping = self.holdTypingIfUnfinished(patches)
            if self.activeDeviceLease != nil && !self.deviceLeaseCaughtUp {
                self.localCommitBeforeCatchUp = true
                self.deviceLeaseAmbiguous = true
                self.deviceLeaseNeedsRotation = true
            }
            Task { @MainActor [weak self] in
                guard let self else { return }
                await self.flushDeferredRelayActorRotation()
                await self.handleLocalOutboundWhileUncaughtUpIfNeeded()
                if !holdsTyping {
                    await self.flushOutboundChanges()
                }
            }
        }
        self.transactionDrainObserverId = document.addTransactionDrainObserver { [weak self] in
            guard let self else { return }
            self.enqueueDeferredRelayActorRotationFlush()
        }
    }

    deinit {
        reconnectTask?.cancel()
        heartbeatTask?.cancel()
        receiveTask?.cancel()
        retryTask?.cancel()
        typingHoldTask?.cancel()
        transport?.close()
        if let lease = activeDeviceLease {
            activeDeviceLease = nil
            Task {
                await lease.markAmbiguous()
                await lease.release()
            }
        }
        if let drainObserverId = transactionDrainObserverId {
            document.removeTransactionDrainObserver(drainObserverId)
        }
        if let observerId = outboundObserverId {
            let doc = document
            Task { @MainActor in
                doc.removeOutboundObserver(observerId)
            }
        }
        let slotToLeave = installedRelayActorId ?? installingRelayActorId ?? deferredRelayActorRotationSource
        let existingDeferredTarget = deferredRelayActorRotationTarget
        if slotToLeave != nil || existingDeferredTarget != nil {
            let doc = document
            let target: ArcaId
            if let existing = existingDeferredTarget, existing != slotToLeave {
                target = existing
            } else {
                var fresh = ArcaId.randomNonZero()
                while fresh == slotToLeave {
                    fresh = ArcaId.randomNonZero()
                }
                target = fresh
            }
            Task { @MainActor in
                let result = await doc.enqueueSerializedRotateActorId(
                    matchingCurrentActor: slotToLeave,
                    to: target
                ).value
                if case .failure(let error) = result {
                    if case ArcaError.runtimeDisposed = error {
                        return
                    }
                    Self.installOneShotDeferredRotation(
                        on: doc,
                        matchingCurrentActor: slotToLeave,
                        to: target
                    )
                }
            }
        }
    }

    private func makeURLTransportBlueprint(
        url: URL,
        ticket: String?
    ) -> ConnectionBlueprint {
        let maxMsg = Int(clamping: max(localMaxFrameBytes, ArcaWireFrame.defaultMaxFrameBytes))
        let builder = urlTransportBuilder
        if let explicitTicket = ticket {
            return ConnectionBlueprint(
                resolveTicket: { explicitTicket },
                makeTransport: { resolved in
                    let request = try ArcaRoomTicket.makeWebSocketRequest(url: url, ticket: resolved)
                    return builder(request, maxMsg)
                },
                hasDynamicTicketProvider: false
            )
        }
        if let provider = defaultTicketProvider {
            return ConnectionBlueprint(
                resolveTicket: { try await provider() },
                makeTransport: { resolved in
                    let request = try ArcaRoomTicket.makeWebSocketRequest(url: url, ticket: resolved)
                    return builder(request, maxMsg)
                },
                hasDynamicTicketProvider: true
            )
        }
        return ConnectionBlueprint(
            resolveTicket: nil,
            makeTransport: { _ in
                let request = try ArcaRoomTicket.makeWebSocketRequest(url: url, ticket: nil)
                return builder(request, maxMsg)
            },
            hasDynamicTicketProvider: false
        )
    }

    /// Connects to the relay WebSocket endpoint, completes the SPEC-007
    /// handshake, runs automatic catch-up when `serverHash != document.stateHash`,
    /// and begins live synchronization (retaining the URL factory for automatic reconnect).
    public func connect(
        url: URL,
        ticket: String? = nil,
        roomLeaseRetryDeadlineMs: UInt64? = nil
    ) async throws {
        let blueprint = makeURLTransportBlueprint(url: url, ticket: ticket)
        try await connectInternal(blueprint: blueprint, roomLeaseRetryDeadlineMs: roomLeaseRetryDeadlineMs)
    }

    /// Connects using a caller-supplied transport factory retained for automatic reconnect
    /// under `reconnectPolicy`.
    public func connect(
        transportFactory: @escaping @Sendable () async throws -> any ArcaRelayTransport,
        roomLeaseRetryDeadlineMs: UInt64? = nil
    ) async throws {
        let blueprint = ConnectionBlueprint(
            resolveTicket: nil,
            makeTransport: { _ in try await transportFactory() },
            hasDynamicTicketProvider: defaultTicketProvider != nil
        )
        try await connectInternal(blueprint: blueprint, roomLeaseRetryDeadlineMs: roomLeaseRetryDeadlineMs)
    }

    private func connectInternal(
        blueprint: ConnectionBlueprint,
        roomLeaseRetryDeadlineMs: UInt64? = nil
    ) async throws {
        let budgetMs = roomLeaseRetryDeadlineMs ?? 30_000
        let startedAt = ContinuousClock.now
        var attempt = 0
        while true {
            await disconnectAndReleaseDeviceLease()
            isExplicitlyDisconnected = false
            connectionBlueprint = blueprint
            activeConnectionHasDynamicTicketProvider = blueprint.hasDynamicTicketProvider
            do {
                _ = try await performConnectAndSync(
                    blueprint: blueprint,
                    forceSnapshotResync: false,
                    onSnapshotRestored: nil,
                    preserveReconnectingState: false
                )
                return
            } catch ArcaError.relayRejected(let nack) {
                guard let retryAfterMs = nack.roomLeaseRetryAfterMs,
                      budgetMs > 0,
                      !isExplicitlyDisconnected else {
                    throw ArcaError.relayRejected(nack)
                }
                let elapsed = ContinuousClock.now - startedAt
                let elapsedMs = UInt64(max(0, elapsed.components.seconds)) * 1_000
                    + UInt64(max(0, elapsed.components.attoseconds) / 1_000_000_000_000_000)
                if elapsedMs >= budgetMs {
                    throw ArcaError.relayRejected(nack)
                }
                attempt += 1
                let remainingMs = budgetMs - elapsedMs
                let backoffMs = min(2_000, UInt64(150) * UInt64(min(attempt, 16)))
                let waitMs = max(UInt64(50), min(remainingMs, min(retryAfterMs, backoffMs)))
                try await Task.sleep(for: .milliseconds(waitMs))
            }
        }
    }

    /// Connects over a single-shot transport without retaining a reconnect factory.
    public func connect(transport singleTransport: any ArcaRelayTransport) async throws {
        await disconnectAndReleaseDeviceLease()
        isExplicitlyDisconnected = false
        connectionBlueprint = nil
        activeConnectionHasDynamicTicketProvider = false
        let blueprint = ConnectionBlueprint(
            resolveTicket: nil,
            makeTransport: { _ in singleTransport },
            hasDynamicTicketProvider: false
        )
        _ = try await performConnectAndSync(
            blueprint: blueprint,
            forceSnapshotResync: false,
            onSnapshotRestored: nil,
            preserveReconnectingState: false
        )
    }

    /// Explicitly runs a `VersionSummary` catch-up exchange on an active session.
    public func catchUp(mode: ArcaCatchUpMode = .auto) async throws {
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected("Cannot catchUp when relay sync session is not connected")
        }
        guard activeCatchUp == nil else {
            throw ArcaError.invalidCbor("InvalidState: A catch-up exchange is already in progress")
        }
        let catchUpGeneration = sessionGeneration
        let syncedServerHash = try await runCatchUpExchange(
            transport: activeTransport,
            mode: mode,
            isResync: false,
            onSnapshotRestored: nil
        )
        guard sessionGeneration == catchUpGeneration, !isExplicitlyDisconnected else {
            return
        }
        state = .connected(serverStateHash: syncedServerHash)
        if pendingRelayAssignedActorId != nil,
           !relayAssignedActorBlocked,
           document.pendingOutboundChangeCount == 0,
           inFlight.count == 0,
           !hasPendingAckControlRequests,
           !pendingQuiescentCheck {
            await completeRelayAssignedActorOnCatchUp(generation: catchUpGeneration)
        }
        await flushOutboundChanges()
    }

    /// Recovers from a terminal relay refusal (ADR-0022 rule B-5) by draining local unacknowledged
    /// outbound changes without resubmitting them, reconnecting with `VersionSummary(mode: .snapshot)`,
    /// and restoring the room's canonical state.
    public func resynchronizeFromRoom(url: URL, ticket: String? = nil) async throws -> ArcaResyncOutcome {
        await disconnectAndReleaseDeviceLease()
        isExplicitlyDisconnected = false
        let blueprint = makeURLTransportBlueprint(url: url, ticket: ticket)
        connectionBlueprint = blueprint
        activeConnectionHasDynamicTicketProvider = blueprint.hasDynamicTicketProvider
        let rejectedChanges = document.drainOutboundChanges().map { Data($0) }
        var snapshotRestored = false
        do {
            let serverHash = try await performConnectAndSync(
                blueprint: blueprint,
                forceSnapshotResync: true,
                onSnapshotRestored: {
                    snapshotRestored = true
                },
                preserveReconnectingState: false
            )
            self.lastRejectedChanges = rejectedChanges
            return ArcaResyncOutcome(
                rejectedChanges: rejectedChanges,
                serverStateHash: serverHash
            )
        } catch {
            if !snapshotRestored && !rejectedChanges.isEmpty {
                document.requeueOutboundChanges(rejectedChanges)
            }
            throw error
        }
    }

    public func clearRejectedChanges() {
        lastRejectedChanges.removeAll()
    }

    public func sealDocument(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId
    ) async throws -> ArcaScopeLineage {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected("Relay sync session must be connected before calling sealDocument()")
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.sealRequest(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected("Relay sync session must be connected before calling sealDocument()")
                )
                return
            }
            self.pendingControlRequests[requestId] = .lineage(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected("Failed to send SealRequest: \(error.localizedDescription)")
                    )
                }
            }
        }
    }

    public func queryLineage() async throws -> ArcaScopeLineage {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected("Relay sync session must be connected before calling queryLineage()")
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.lineageRequest(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected("Relay sync session must be connected before calling queryLineage()")
                )
                return
            }
            self.pendingControlRequests[requestId] = .lineage(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected("Failed to send LineageRequest: \(error.localizedDescription)")
                    )
                }
            }
        }
    }

    public func planRejectedChangesReapplication(
        changes: [Data]? = nil
    ) async throws -> (plan: ArcaSuccessorReapplyPlan, planBytes: Data) {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling planRejectedChangesReapplication()"
            )
        }
        let sourceChanges = (changes ?? lastRejectedChanges).map { Data($0) }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.planReapplyChanges(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            changes: sourceChanges
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling planRejectedChangesReapplication()"
                    )
                )
                return
            }
            self.pendingControlRequests[requestId] = .planReapply(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send PlanReapplyRequest: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    // MARK: - Wave 3 & Wave 4 Protocol Extensions

    /// Submits a `ConditionalChangeBatch` (frame `26`) guarded by 1..=64 `ArcaHostPrecondition`s.
    /// Automatically promotes to a conditional `ChangeGroup` (`36..=38`) when the encoded
    /// `ConditionalChangeBatch` exceeds `negotiatedMaxFrameBytes` (`Wave C Item 8`).
    public func sendConditionalChanges(
        _ changes: [Data],
        preconditions: [ArcaHostPrecondition]
    ) async throws -> (durableIds: [ArcaStateHash], existingIds: [ArcaStateHash]) {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling sendConditionalChanges()"
            )
        }
        guard !changes.isEmpty else {
            throw ArcaError.invalidCbor("sendConditionalChanges requires at least one change")
        }
        guard !preconditions.isEmpty, preconditions.count <= ArcaHostCommandCodec.maxHostPreconditions else {
            throw ArcaError.invalidCbor(
                "sendConditionalChanges requires 1..=\(ArcaHostCommandCodec.maxHostPreconditions) preconditions"
            )
        }
        let maxBytesLimit = Int(clamping: negotiatedMaxFrameBytes)
        let totalRawBytes = changes.reduce(0) { $0 + $1.count }
        if totalRawBytes >= maxBytesLimit {
            return try await sendChangeGroup(changes, preconditions: preconditions)
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.conditionalChangeBatch(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            changes: changes,
            preconditions: preconditions
        )
        let encoded = try frame.encode()
        if encoded.count > maxBytesLimit {
            return try await sendChangeGroup(changes, preconditions: preconditions)
        }
        if let lease = activeDeviceLease {
            deviceLeaseAmbiguous = true
            deviceLeaseWriteEpoch &+= 1
            let epoch = deviceLeaseWriteEpoch
            let persisted = await lease.markAmbiguousBeforeSend(writeEpoch: epoch)
            if !persisted {
                throw await failClosedOnDeviceLeasePersistenceFailure(
                    lease: lease,
                    context: "ConditionalChangeBatch"
                )
            }
            guard case .connected = self.state, self.transport === activeTransport else {
                throw ArcaError.disconnected("Relay sync session disconnected before sending ConditionalChangeBatch")
            }
        }
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling sendConditionalChanges()"
                    )
                )
                return
            }
            let sendGeneration = self.sessionGeneration
            self.pendingControlRequests[requestId] = .ack(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    if let self, self.sessionGeneration == sendGeneration {
                        if let rotationTask = self.scheduleRelayAssignedActorRotation(
                            clearAssignment: false,
                            expectedGeneration: sendGeneration
                        ) {
                            await rotationTask.value
                        }
                    }
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send ConditionalChangeBatch: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    /// Streams a multi-change atomic commit across `ChangeGroupStart`/`ChangeGroupChunk`/`ChangeGroupCommit`
    /// (`36..=38`) honoring `negotiatedMaxFrameBytes`, with optional `1..=64` atomic host preconditions
    /// (`Wave C Item 8`), awaiting the single atomic `Ack`.
    public func sendChangeGroup(
        _ changes: [Data],
        groupId explicitGroupId: ArcaId? = nil,
        preconditions: [ArcaHostPrecondition]? = nil
    ) async throws -> (durableIds: [ArcaStateHash], existingIds: [ArcaStateHash]) {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling sendChangeGroup()"
            )
        }
        guard !changes.isEmpty else {
            throw ArcaError.invalidCbor("sendChangeGroup requires at least one change")
        }
        if let preconditions {
            guard !preconditions.isEmpty, preconditions.count <= ArcaHostCommandCodec.maxHostPreconditions else {
                throw ArcaError.invalidCbor(
                    "sendChangeGroup preconditions must have 1..=\(ArcaHostCommandCodec.maxHostPreconditions) items"
                )
            }
        }
        let groupId: ArcaId
        if let explicitGroupId {
            groupId = explicitGroupId
        } else if let extracted = ArcaHostCommandCodec.extractAtomicGroupExtension(changes[0]) {
            groupId = extracted.groupId
        } else {
            groupId = ArcaId.randomNonZero()
        }
        let requestId = allocateRequestId()
        let maxBytesLimit = Int(clamping: negotiatedMaxFrameBytes)
        let totalBytes = changes.reduce(UInt64(0)) { $0 + UInt64($1.count) }

        var chunkBatches: [[Data]] = []
        var current: [Data] = []
        for (idx, change) in changes.enumerated() {
            let candidate = current + [change]
            let probe = try ArcaWireFrame.changeGroupChunk(
                sessionId: sessionId,
                documentId: document.documentId,
                scopeId: document.scopeId,
                requestId: requestId,
                groupId: groupId,
                index: UInt64(chunkBatches.count),
                changes: candidate,
                done: idx == changes.count - 1
            ).encode()
            if probe.count <= maxBytesLimit {
                current.append(change)
            } else if !current.isEmpty {
                chunkBatches.append(current)
                let singleProbe = try ArcaWireFrame.changeGroupChunk(
                    sessionId: sessionId,
                    documentId: document.documentId,
                    scopeId: document.scopeId,
                    requestId: requestId,
                    groupId: groupId,
                    index: UInt64(chunkBatches.count),
                    changes: [change],
                    done: idx == changes.count - 1
                ).encode()
                guard singleProbe.count <= maxBytesLimit else {
                    if let lease = activeDeviceLease {
                        await lease.markAmbiguous()
                    }
                    throw ArcaError.conformanceFailure(
                        "LimitExceeded: Single change in ChangeGroup exceeds negotiated max_frame_bytes (\(singleProbe.count) > \(negotiatedMaxFrameBytes))"
                    )
                }
                current = [change]
            } else {
                if let lease = activeDeviceLease {
                    await lease.markAmbiguous()
                }
                throw ArcaError.conformanceFailure(
                    "LimitExceeded: Single change in ChangeGroup exceeds negotiated max_frame_bytes (\(probe.count) > \(negotiatedMaxFrameBytes))"
                )
            }
        }
        if !current.isEmpty {
            chunkBatches.append(current)
        }

        let startEncoded = try ArcaWireFrame.changeGroupStart(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            groupId: groupId,
            totalChanges: UInt64(changes.count),
            totalBytes: totalBytes,
            preconditions: preconditions
        ).encode()
        guard startEncoded.count <= maxBytesLimit else {
            throw ArcaError.limitExceeded(
                "ChangeGroupStart exceeds negotiated max_frame_bytes (\(startEncoded.count) > \(negotiatedMaxFrameBytes))"
            )
        }
        var chunkFrames: [Data] = []
        chunkFrames.reserveCapacity(chunkBatches.count)
        for (idx, batch) in chunkBatches.enumerated() {
            chunkFrames.append(
                try ArcaWireFrame.changeGroupChunk(
                    sessionId: sessionId,
                    documentId: document.documentId,
                    scopeId: document.scopeId,
                    requestId: requestId,
                    groupId: groupId,
                    index: UInt64(idx),
                    changes: batch,
                    done: idx == chunkBatches.count - 1
                ).encode()
            )
        }
        let commitEncoded = try ArcaWireFrame.changeGroupCommit(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            groupId: groupId
        ).encode()
        guard commitEncoded.count <= maxBytesLimit else {
            throw ArcaError.limitExceeded(
                "ChangeGroupCommit exceeds negotiated max_frame_bytes (\(commitEncoded.count) > \(negotiatedMaxFrameBytes))"
            )
        }

        if let lease = activeDeviceLease {
            deviceLeaseAmbiguous = true
            deviceLeaseWriteEpoch &+= 1
            let epoch = deviceLeaseWriteEpoch
            let persisted = await lease.markAmbiguousBeforeSend(writeEpoch: epoch)
            if !persisted {
                throw await failClosedOnDeviceLeasePersistenceFailure(
                    lease: lease,
                    context: "ChangeGroup"
                )
            }
            guard case .connected = self.state, self.transport === activeTransport else {
                throw ArcaError.disconnected("Relay sync session disconnected before sending ChangeGroup")
            }
        }

        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling sendChangeGroup()"
                    )
                )
                return
            }
            let sendGeneration = self.sessionGeneration
            self.pendingControlRequests[requestId] = .ack(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(startEncoded)
                    for encodedChunk in chunkFrames {
                        try await activeTransport.send(encodedChunk)
                    }
                    try await activeTransport.send(commitEncoded)
                } catch {
                    if let lease = self?.activeDeviceLease {
                        await lease.markAmbiguous()
                    }
                    if let self, self.sessionGeneration == sendGeneration {
                        if let rotationTask = self.scheduleRelayAssignedActorRotation(
                            clearAssignment: false,
                            expectedGeneration: sendGeneration
                        ) {
                            await rotationTask.value
                        }
                    }
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send ChangeGroup: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    /// Reads the durable predecessor-to-successor ID map (`SuccessorIdMapRequest` 43 -> `44` or
    /// streamed `31..=32`) for a sealed scope (`ADR-0029` Addition A).
    public func readSuccessorIdMap() async throws -> ArcaSuccessorIdMapOutcome {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling readSuccessorIdMap()"
            )
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.successorIdMapRequest(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling readSuccessorIdMap()"
                    )
                )
                return
            }
            self.pendingControlRequests[requestId] = .successorIdMap(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send SuccessorIdMapRequest: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    /// Subscribes to the per-scope durable change feed (`FeedSubscribe` 27 -> `FeedBatch` 28 /
    /// `FeedCursorExpired` 29, `ADR-0030` Item 5). User callback errors in `onBatch`,
    /// `onCursorExpired`, or `onLineage` are isolated so they never tear down the WebSocket transport.
    public func subscribeFeed(
        afterCursor: UInt64? = nil,
        mode: ArcaFeedMode = .changes,
        maxBatchChanges: UInt64 = ArcaWireFrame.defaultFeedBatchChanges,
        onBatch: @escaping @Sendable (ArcaFeedBatch) throws -> Void,
        onCursorExpired: (@Sendable (ArcaFeedCursorExpired) throws -> Void)? = nil,
        onLineage: (@Sendable (ArcaScopeLineage) throws -> Void)? = nil
    ) async throws -> ArcaFeedSubscribeResult {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling subscribeFeed()"
            )
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.feedSubscribe(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            afterCursor: afterCursor,
            mode: mode,
            maxBatchChanges: maxBatchChanges
        )
        let encoded = try frame.encode()

        if let existing = activeFeedSubscription {
            if case .feedSubscribe(_, let staleContinuation) = pendingControlRequests.removeValue(
                forKey: existing.subscribeRequestId
            ) {
                staleContinuation.resume(
                    throwing: ArcaError.invalidCbor(
                        "Superseded: Feed subscription was replaced by a newer subscribeFeed() call"
                    )
                )
            }
        }

        let subscription = ActiveFeedSubscription(
            subscribeRequestId: requestId,
            onBatch: onBatch,
            onCursorExpired: onCursorExpired,
            onLineage: onLineage
        )
        activeFeedSubscription = subscription

        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                if self.activeFeedSubscription === subscription {
                    self.activeFeedSubscription = nil
                }
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling subscribeFeed()"
                    )
                )
                return
            }
            self.pendingControlRequests[requestId] = .feedSubscribe(subscription, continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    if self?.activeFeedSubscription === subscription {
                        self?.activeFeedSubscription = nil
                    }
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send FeedSubscribe: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    /// Unsubscribes from the per-scope durable change feed (`FeedUnsubscribe` 30) and awaits the
    /// echoed barrier frame without closing the WebSocket session.
    public func unsubscribeFeed() async throws {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling unsubscribeFeed()"
            )
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.feedUnsubscribe(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId
        )
        let encoded = try frame.encode()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling unsubscribeFeed()"
                    )
                )
                return
            }
            self.pendingControlRequests[requestId] = .feedUnsubscribe(requestId, continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send FeedUnsubscribe: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    private func sendCheckpointRequest(_ frame: ArcaWireFrame) async throws -> ArcaWireCheckpointResponse {
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected("Relay sync session must be connected before sending CheckpointRequest")
        }
        guard let requestId = frame.requestId else {
            throw ArcaError.invalidCbor("CheckpointRequest requires a non-nil requestId")
        }
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before sending CheckpointRequest"
                    )
                )
                return
            }
            self.pendingControlRequests[requestId] = .checkpoint(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send CheckpointRequest: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    /// Creates a named pinned checkpoint (`CheckpointRequest [0, label]`, `ADR-0030` Item 9).
    public func createCheckpoint(label: String = "") async throws -> ArcaCheckpointMetadata {
        await sendHeldTyping()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.checkpointCreate(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            label: label
        )
        let response = try await sendCheckpointRequest(frame)
        guard case .created(let metadata) = response else {
            throw ArcaError.invalidCbor("Unexpected CheckpointResponse variant for createCheckpoint")
        }
        return metadata
    }

    /// Lists pinned checkpoints for the current scope (`CheckpointRequest [1]`).
    public func listCheckpoints() async throws -> [ArcaCheckpointMetadata] {
        await sendHeldTyping()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.checkpointList(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId
        )
        let response = try await sendCheckpointRequest(frame)
        guard case .listed(let checkpoints) = response else {
            throw ArcaError.invalidCbor("Unexpected CheckpointResponse variant for listCheckpoints")
        }
        return checkpoints
    }

    /// Deletes a pinned checkpoint (`CheckpointRequest [2, checkpointId]`).
    public func deleteCheckpoint(_ checkpointId: ArcaId) async throws -> ArcaCheckpointDeleteResult {
        await sendHeldTyping()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.checkpointDelete(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            checkpointId: checkpointId
        )
        let response = try await sendCheckpointRequest(frame)
        guard case .deleted(let returnedId, let deleted) = response else {
            throw ArcaError.invalidCbor("Unexpected CheckpointResponse variant for deleteCheckpoint")
        }
        return ArcaCheckpointDeleteResult(checkpointId: returnedId, deleted: deleted)
    }

    /// Executes an off-room as-of checkpoint read (`ReadRequest [3, checkpointId, queryBytes]`).
    /// Supports both single-frame `ReadResponse` and streamed `ReadStreamStart`/`ReadStreamChunk` (`31..=32`).
    public func readAsOfCheckpoint(
        checkpointId: ArcaId,
        queryBytes: Data
    ) async throws -> (stateHash: ArcaStateHash, viewBytes: Data) {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling readAsOfCheckpoint()"
            )
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.readAsOfCheckpoint(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            checkpointId: checkpointId,
            queryBytes: queryBytes
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling readAsOfCheckpoint()"
                    )
                )
                return
            }
            self.pendingControlRequests[requestId] = .read(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send ReadRequest(AsOf): \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    public func readQueryAsOfCheckpoint(
        checkpointId: ArcaId,
        query: ArcaReadQuery
    ) async throws -> (stateHash: ArcaStateHash, viewBytes: Data) {
        let queryBytes = try ArcaReadCodec.encodeQuery(query)
        return try await readAsOfCheckpoint(checkpointId: checkpointId, queryBytes: queryBytes)
    }

    public func readDocumentAsOfCheckpoint(
        checkpointId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        includeDetached: Bool = false,
        includeRegistry: Bool = false
    ) async throws -> (stateHash: ArcaStateHash, document: Arca9Client.ArcaDocumentView) {
        let res = try await readQueryAsOfCheckpoint(
            checkpointId: checkpointId,
            query: .document(
                includeTexts: includeTexts,
                includeComments: includeComments,
                includeDetached: includeDetached,
                includeRegistry: includeRegistry
            )
        )
        let decoded = try ArcaReadCodec.decodeDocumentView(res.viewBytes)
        return (stateHash: res.stateHash, document: decoded)
    }

    public func readSubtreeAsOfCheckpoint(
        checkpointId: ArcaId,
        componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) async throws -> (stateHash: ArcaStateHash, subtree: ArcaSubtreeView) {
        let res = try await readQueryAsOfCheckpoint(
            checkpointId: checkpointId,
            query: .subtree(
                componentId: componentId,
                includeTexts: includeTexts,
                includeComments: includeComments,
                maxDepth: maxDepth
            )
        )
        let decoded = try ArcaReadCodec.decodeSubtreeView(res.viewBytes)
        return (stateHash: res.stateHash, subtree: decoded)
    }

    public func readBatchAsOfCheckpoint(
        checkpointId: ArcaId,
        queries: [ArcaReadQuery]
    ) async throws -> (stateHash: ArcaStateHash, batch: ArcaReadBatchView) {
        let res = try await readQueryAsOfCheckpoint(checkpointId: checkpointId, query: .batch(queries))
        let decoded = try ArcaReadCodec.decodeReadBatchView(res.viewBytes)
        return (stateHash: res.stateHash, batch: decoded)
    }

    /// Seals the current scope from a pinned checkpoint into a successor document/scope
    /// (`SealFromCheckpointRequest` 41 -> `ScopeLineage` 23).
    public func sealFromCheckpoint(
        checkpointId: ArcaId,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId
    ) async throws -> ArcaScopeLineage {
        await sendHeldTyping()
        guard case .connected = state, let activeTransport = transport else {
            throw ArcaError.disconnected(
                "Relay sync session must be connected before calling sealFromCheckpoint()"
            )
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.sealFromCheckpointRequest(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            checkpointId: checkpointId,
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard case .connected = self.state, self.transport === activeTransport else {
                continuation.resume(
                    throwing: ArcaError.disconnected(
                        "Relay sync session must be connected before calling sealFromCheckpoint()"
                    )
                )
                return
            }
            self.pendingControlRequests[requestId] = .lineage(continuation)
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failPendingControlRequest(
                        requestId: requestId,
                        error: ArcaError.disconnected(
                            "Failed to send SealFromCheckpointRequest: \(error.localizedDescription)"
                        )
                    )
                }
            }
        }
    }

    private var hasPendingAckControlRequests: Bool {
        pendingControlRequests.values.contains { pending in
            if case .ack = pending {
                return true
            }
            return false
        }
    }

    private var hasUnackedOutboundWork: Bool {
        inFlight.count > 0 || hasPendingAckControlRequests || document.pendingOutboundChangeCount > 0
    }

    private func resetDeviceLeaseFlags() {
        installedDeviceActorId = nil
        deviceLeaseCaughtUp = false
        localCommitBeforeCatchUp = false
        deviceLeaseRotatedForPreCatchUp = false
        deviceLeaseAmbiguous = false
        deviceLeaseHasRejectedWrite = false
        deviceLeaseNeedsRotation = false
    }

    private func acquireDeviceActorLeaseIfNeeded(generation: UInt64) async throws {
        guard let manager = deviceActorManager else { return }

        // B2: Before each reconnect attempt, if an existing lease is held and any prior work was
        // ambiguous, rejected, committed before catch-up, or still unacknowledged, mark it
        // ambiguous, rotate the runtime actor off it, release the old lease, and acquire a fresh
        // rotated lease.
        if let existingLease = activeDeviceLease {
            if deviceLeaseNeedsRotation
                || deviceLeaseAmbiguous
                || deviceLeaseHasRejectedWrite
                || localCommitBeforeCatchUp
                || hasUnackedOutboundWork {
                let previousInstalled = installedDeviceActorId
                activeDeviceLease = nil
                resetDeviceLeaseFlags()
                await rotateAndReleaseDeviceLease(
                    existingLease,
                    installedActor: previousInstalled,
                    markAmbiguous: true
                )
                guard sessionGeneration == generation, !isExplicitlyDisconnected else {
                    throw ArcaError.disconnected("Session disconnected while rotating ambiguous device actor lease")
                }
            } else {
                return
            }
        }

        let lease = await manager.acquire(documentId: document.documentId, scopeId: document.scopeId)
        guard sessionGeneration == generation, !isExplicitlyDisconnected else {
            await lease.release()
            throw ArcaError.disconnected("Session disconnected while acquiring device actor lease")
        }
        activeDeviceLease = lease
        resetDeviceLeaseFlags()
        didReuseDeviceActor = lease.reused
        deviceActorRotationReason = await lease.rotationReason

        // B1: NEVER install a reused ActorId onto `document` before initial catch-up completes.
        // Keep `document` on a fresh random ActorId during handshake and `runCatchUpExchange`.
        let leaseActor = await lease.actorId
        if document.pendingOutboundChangeCount > 0 {
            localCommitBeforeCatchUp = true
            deviceLeaseAmbiguous = true
            deviceLeaseRotatedForPreCatchUp = true
            let fresh = await lease.onLocalCommitBeforeCatchUp()
            didReuseDeviceActor = false
            deviceActorRotationReason = .preCatchUpLocalCommit
            if document.actorId == leaseActor {
                try await document.rotateActorId(fresh)
                installedDeviceActorId = fresh
            }
        } else if document.actorId == leaseActor {
            var tempActor = ArcaId.randomNonZero()
            while tempActor == leaseActor {
                tempActor = ArcaId.randomNonZero()
            }
            try await document.rotateActorId(tempActor)
        }
    }

    private func completeDeviceLeaseOnCatchUp(generation: UInt64) async throws {
        guard let lease = activeDeviceLease, !deviceLeaseCaughtUp else { return }
        let isClean = !localCommitBeforeCatchUp
            && !deviceLeaseAmbiguous
            && !deviceLeaseHasRejectedWrite
            && !deviceLeaseNeedsRotation
            && document.pendingOutboundChangeCount == 0
            && inFlight.count == 0
            && !hasPendingAckControlRequests

        if isClean {
            let leaseActor = await lease.actorId
            if document.actorId != leaseActor {
                try await document.rotateActorId(leaseActor)
            }
            guard sessionGeneration == generation, !isExplicitlyDisconnected, activeDeviceLease === lease else {
                return
            }
            // Re-check after awaiting `rotateActorId` in case a local commit ran ahead in the
            // document's serialized mutation queue before `rotateActorId` executed.
            if localCommitBeforeCatchUp
                || deviceLeaseAmbiguous
                || deviceLeaseHasRejectedWrite
                || document.pendingOutboundChangeCount > 0 {
                localCommitBeforeCatchUp = true
                deviceLeaseAmbiguous = true
                deviceLeaseRotatedForPreCatchUp = true
                let fresh = await lease.onLocalCommitBeforeCatchUp()
                didReuseDeviceActor = false
                deviceActorRotationReason = .preCatchUpLocalCommit
                do {
                    _ = try await document.rotateActorId(fresh)
                    installedDeviceActorId = fresh
                } catch {
                    deviceLeaseAmbiguous = true
                    await lease.markAmbiguous()
                }
                deviceLeaseCaughtUp = true
                return
            }
            installedDeviceActorId = leaseActor
            deviceLeaseCaughtUp = true
            didReuseDeviceActor = lease.reused
            deviceActorRotationReason = await lease.rotationReason
            await lease.markCaughtUp()
        } else {
            localCommitBeforeCatchUp = true
            deviceLeaseAmbiguous = true
            let fresh: ArcaId
            if !deviceLeaseRotatedForPreCatchUp {
                deviceLeaseRotatedForPreCatchUp = true
                fresh = await lease.onLocalCommitBeforeCatchUp()
            } else {
                fresh = await lease.actorId
            }
            didReuseDeviceActor = false
            deviceActorRotationReason = .preCatchUpLocalCommit
            do {
                if document.actorId != fresh {
                    _ = try await document.rotateActorId(fresh)
                }
                installedDeviceActorId = fresh
            } catch {
                deviceLeaseAmbiguous = true
                await lease.markAmbiguous()
            }
            deviceLeaseCaughtUp = true
        }
    }

    private func handleLocalOutboundWhileUncaughtUpIfNeeded() async {
        guard let lease = activeDeviceLease, !deviceLeaseCaughtUp else { return }
        localCommitBeforeCatchUp = true
        deviceLeaseAmbiguous = true
        deviceLeaseNeedsRotation = true
        let prevLeaseActor = await lease.actorId
        let fresh: ArcaId
        if !deviceLeaseRotatedForPreCatchUp {
            deviceLeaseRotatedForPreCatchUp = true
            fresh = await lease.onLocalCommitBeforeCatchUp()
        } else {
            fresh = prevLeaseActor
        }
        didReuseDeviceActor = false
        deviceActorRotationReason = .preCatchUpLocalCommit
        if document.actorId == prevLeaseActor && fresh != prevLeaseActor {
            do {
                _ = try await document.rotateActorId(fresh)
                installedDeviceActorId = fresh
            } catch {
                deviceLeaseAmbiguous = true
                await lease.markAmbiguous()
            }
        }
    }

    private func rotateAndReleaseDeviceLease(
        _ lease: ArcaDeviceActorLease,
        installedActor: ArcaId?,
        markAmbiguous: Bool
    ) async {
        // M3(a): Re-check pending outbound / in-flight / pending .ack control work right here
        // before releasing so a local commit racing with a deferred disconnect() release cannot
        // leave the persisted record marked ambiguous=false.
        var shouldMarkAmbiguous = markAmbiguous
            || document.pendingOutboundChangeCount > 0
            || hasPendingAckControlRequests
            || inFlight.count > 0
        if shouldMarkAmbiguous {
            await lease.markAmbiguous()
        }
        // Invariant: rotate runtime onto a fresh random non-zero ActorId BEFORE releasing flock!
        let leaseActor = await lease.actorId
        let currentActor = document.actorId
        if installedActor == nil || currentActor == installedActor || currentActor == leaseActor {
            var fresh = ArcaId.randomNonZero()
            while fresh == currentActor || fresh == leaseActor {
                fresh = ArcaId.randomNonZero()
            }
            do {
                _ = try await document.rotateActorId(fresh)
            } catch {
                shouldMarkAmbiguous = true
                await lease.markAmbiguous()
            }
        }
        // Re-check AFTER rotation completes in case a local commit raced onto the old actor
        // while rotateActorId awaited the document's serialized mutation queue.
        if !shouldMarkAmbiguous
            && (document.pendingOutboundChangeCount > 0 || hasPendingAckControlRequests || inFlight.count > 0) {
            await lease.markAmbiguous()
        }
        await lease.release()
    }

    private func releaseActiveDeviceLeaseNow(markAmbiguous: Bool) async {
        guard let lease = activeDeviceLease else { return }
        let previousInstalled = installedDeviceActorId
        activeDeviceLease = nil
        resetDeviceLeaseFlags()
        await rotateAndReleaseDeviceLease(
            lease,
            installedActor: previousInstalled,
            markAmbiguous: markAmbiguous
        )
    }

    private func failClosedOnDeviceLeasePersistenceFailure(
        lease: ArcaDeviceActorLease,
        context: String
    ) async -> ArcaError {
        let err = ArcaError.conformanceFailure(
            "DeviceActorStoreUnavailable: Failed to persist ambiguous=true before \(context); aborting send and rotating actor fail-closed"
        )
        let previousInstalled = installedDeviceActorId
        if activeDeviceLease === lease {
            activeDeviceLease = nil
            resetDeviceLeaseFlags()
        }
        await rotateAndReleaseDeviceLease(
            lease,
            installedActor: previousInstalled,
            markAmbiguous: true
        )
        return err
    }

    private func scheduleDeviceLeaseRelease(markAmbiguous: Bool) {
        guard let lease = activeDeviceLease else { return }
        let previousInstalled = installedDeviceActorId
        activeDeviceLease = nil
        resetDeviceLeaseFlags()
        Task { @MainActor [weak self] in
            if let self {
                await self.rotateAndReleaseDeviceLease(
                    lease,
                    installedActor: previousInstalled,
                    markAmbiguous: markAmbiguous
                )
            } else {
                if markAmbiguous {
                    await lease.markAmbiguous()
                }
                await lease.release()
            }
        }
    }

    /// Generation-guarded atomic auto-stamping of `ChangeMetadata.principal_id` from the room ticket's
    /// JWT `sub` claim (`SPEC-013`, `ADR-0029` §5.2). Preserves explicit host overrides in a single
    /// `ArcaDocumentActor` turn while updating previously auto-stamped principals across ticket refreshes.
    private func applyTicketPrincipalId(_ ticket: String?, generation: UInt64) async {
        guard sessionGeneration == generation,
              !isExplicitlyDisconnected,
              let ticket,
              let sub = ArcaRoomTicket.extractSubject(from: ticket) else {
            return
        }
        let previousAuto = autoStampedPrincipalId
        do {
            let applied = try await document.applyAutoPrincipalIdIfUnsetOrMatching(
                expectedPreviousAuto: previousAuto,
                newPrincipalId: sub
            )
            if applied && sessionGeneration == generation && !isExplicitlyDisconnected {
                autoStampedPrincipalId = sub
            }
        } catch {
            // Ignore if document was concurrently closed/disposed.
        }
    }

    private nonisolated static func installOneShotDeferredRotation(
        on doc: ArcaObservableDocument,
        matchingCurrentActor: ArcaId?,
        to target: ArcaId
    ) {
        final class OneShotBox: @unchecked Sendable {
            private let lock = NSLock()
            private let doc: ArcaObservableDocument
            private var observerId: UInt64?
            private var completed = false

            init(doc: ArcaObservableDocument) {
                self.doc = doc
            }

            func claimCompletion() -> UInt64? {
                lock.withLock {
                    guard !completed else { return nil }
                    completed = true
                    let id = observerId
                    observerId = nil
                    return id
                }
            }

            func setObserverId(_ id: UInt64) {
                let removeNow: Bool = lock.withLock {
                    if completed {
                        return true
                    }
                    observerId = id
                    return false
                }
                if removeNow {
                    doc.removeTransactionDrainObserver(id)
                }
            }
        }

        let box = OneShotBox(doc: doc)
        let attemptRotate: @Sendable () -> Void = {
            Task { @MainActor in
                if await doc.engine.isClosed() {
                    if let obsId = box.claimCompletion() {
                        doc.removeTransactionDrainObserver(obsId)
                    }
                    return
                }
                let result = await doc.enqueueSerializedRotateActorId(
                    matchingCurrentActor: matchingCurrentActor,
                    to: target
                ).value
                switch result {
                case .success:
                    if let obsId = box.claimCompletion() {
                        doc.removeTransactionDrainObserver(obsId)
                    }
                case .failure(let error):
                    if case ArcaError.runtimeDisposed = error,
                       let obsId = box.claimCompletion() {
                        doc.removeTransactionDrainObserver(obsId)
                    }
                }
            }
        }
        let obsId = doc.engine.addTransactionDrainObserver(attemptRotate)
        box.setObserverId(obsId)
        Task {
            if await doc.engine.openTransactionCount == 0 {
                attemptRotate()
            }
        }
    }

    /// Awaits all currently tracked serialized relay-actor rotation tasks to completion.
    private func awaitRelayActorRotationIfNeeded() async {
        while let task = relayActorRotationTask {
            let observedId = relayActorRotationTaskId
            await task.value
            if relayActorRotationTaskId == observedId {
                break
            }
        }
    }

    /// Enqueues a single serialized relay-actor rotation onto `document`'s FIFO mutation queue
    /// synchronously before returning, tracking it in `relayActorRotationTask` so disconnect,
    /// reconnect, and offline commits can never race.
    @discardableResult
    private func enqueueRelayRotationWork(
        matchingCurrentActor: ArcaId?,
        targetReplacement: ArcaId,
        clearAssignment: Bool,
        ownerGeneration: UInt64,
        isDeferredFlush: Bool,
        didRetryAfterDrain: Bool = false
    ) -> Task<Void, Never> {
        deferredRelayActorRotationTarget = targetReplacement
        deferredRelayActorRotationSource = matchingCurrentActor
        inFlightRelayRotationTarget = targetReplacement

        let docTask = document.enqueueSerializedRotateActorId(
            matchingCurrentActor: matchingCurrentActor,
            to: targetReplacement
        )
        relayActorRotationTaskId &+= 1
        let taskId = relayActorRotationTaskId

        let wrapper = Task { @MainActor [weak self] in
            let result = await docTask.value
            guard let self else { return }
            if self.inFlightRelayRotationTarget == targetReplacement {
                self.inFlightRelayRotationTarget = nil
            }
            switch result {
            case .success:
                if self.deferredRelayActorRotationTarget == targetReplacement {
                    self.deferredRelayActorRotationTarget = nil
                    self.deferredRelayActorRotationSource = nil
                }
                if self.sessionGeneration == ownerGeneration || isDeferredFlush {
                    if self.pendingRelayAssignedActorId == nil {
                        self.relayAssignedActorBlocked = false
                    } else if !clearAssignment && !isDeferredFlush {
                        self.relayAssignedActorBlocked = true
                    }
                }
            case .failure(let error):
                if case ArcaError.runtimeDisposed = error {
                    if self.deferredRelayActorRotationTarget == targetReplacement {
                        self.deferredRelayActorRotationTarget = nil
                        self.deferredRelayActorRotationSource = nil
                    }
                } else {
                    self.deferredRelayActorRotationTarget = targetReplacement
                    self.deferredRelayActorRotationSource = matchingCurrentActor
                    if self.sessionGeneration == ownerGeneration || self.deferredRelayActorRotationTarget != nil {
                        self.relayAssignedActorBlocked = true
                    }
                    if !didRetryAfterDrain,
                       let arcaError = error as? ArcaError,
                       arcaError.code == "PreconditionFailed" {
                        let openCount = await self.document.engine.openTransactionCount
                        if openCount == 0,
                           self.deferredRelayActorRotationTarget == targetReplacement,
                           (matchingCurrentActor == nil || self.document.actorId == matchingCurrentActor) {
                            let retryTask = self.enqueueRelayRotationWork(
                                matchingCurrentActor: matchingCurrentActor,
                                targetReplacement: targetReplacement,
                                clearAssignment: clearAssignment,
                                ownerGeneration: self.sessionGeneration,
                                isDeferredFlush: true,
                                didRetryAfterDrain: true
                            )
                            await retryTask.value
                        }
                    }
                }
            }
            if self.relayActorRotationTaskId == taskId {
                self.relayActorRotationTask = nil
            }
        }
        relayActorRotationTask = wrapper
        return wrapper
    }

    /// Synchronously enqueues a flush of `deferredRelayActorRotationTarget` when `openTransactionCount`
    /// drops to `0` (on commit or abort).
    private func enqueueDeferredRelayActorRotationFlush() {
        guard let target = deferredRelayActorRotationTarget else { return }
        if inFlightRelayRotationTarget == target {
            return
        }
        let sourceSlot = deferredRelayActorRotationSource
        _ = enqueueRelayRotationWork(
            matchingCurrentActor: sourceSlot,
            targetReplacement: target,
            clearAssignment: false,
            ownerGeneration: sessionGeneration,
            isDeferredFlush: true
        )
    }

    /// Flushes any deferred rotation away from a previously installed relay-assigned actor once
    /// no interactive transaction blocks `rotateActorId`. Returns `true` when no deferred rotation
    /// remains pending (`Wave C Item 9(b)`).
    @discardableResult
    private func flushDeferredRelayActorRotation() async -> Bool {
        await awaitRelayActorRotationIfNeeded()
        guard let target = deferredRelayActorRotationTarget else {
            return true
        }
        let sourceSlot = deferredRelayActorRotationSource
        let task = enqueueRelayRotationWork(
            matchingCurrentActor: sourceSlot,
            targetReplacement: target,
            clearAssignment: false,
            ownerGeneration: sessionGeneration,
            isDeferredFlush: true
        )
        await task.value
        return deferredRelayActorRotationTarget == nil
    }

    /// Ensures an aborted/interrupted `completeRelayAssignedActorOnCatchUp` install never leaves
    /// `document.actorId == assigned` when the generation that started the install has ended.
    private func ensureRotatedAwayFromAbortedInstall(
        _ assigned: ArcaId,
        failedGeneration: UInt64
    ) async {
        await awaitRelayActorRotationIfNeeded()
        let ownedByNewerLiveGeneration = (sessionGeneration != failedGeneration)
            && !isExplicitlyDisconnected
            && (installedRelayActorId == assigned || installingRelayActorId == assigned)
        guard !ownedByNewerLiveGeneration, document.actorId == assigned else {
            return
        }
        var replacement = ArcaId.randomNonZero()
        while replacement == assigned {
            replacement = ArcaId.randomNonZero()
        }
        let task = enqueueRelayRotationWork(
            matchingCurrentActor: assigned,
            targetReplacement: replacement,
            clearAssignment: false,
            ownerGeneration: failedGeneration,
            isDeferredFlush: false
        )
        await task.value
    }

    /// Installs the relay-assigned exclusive embedded actor slot ONLY after initial catch-up has
    /// completed with zero pending/in-flight outbound work (`Wave C Item 9(b)`).
    private func completeRelayAssignedActorOnCatchUp(generation: UInt64) async {
        guard sessionGeneration == generation, !isExplicitlyDisconnected else { return }
        guard await flushDeferredRelayActorRotation() else { return }
        guard sessionGeneration == generation, !isExplicitlyDisconnected else { return }
        guard let assigned = pendingRelayAssignedActorId,
              !relayAssignedActorBlocked,
              installedRelayActorId != assigned,
              installingRelayActorId != assigned,
              activeCatchUp == nil,
              !pendingQuiescentCheck,
              document.pendingOutboundChangeCount == 0,
              inFlight.count == 0,
              !hasPendingAckControlRequests else {
            return
        }
        if document.actorId == assigned {
            installedRelayActorId = assigned
            return
        }
        // Track in-flight install target BEFORE suspending inside `rotateActorId` so any
        // concurrent disconnect/drop immediately queues rotation away from `assigned` (`Blocker #1`).
        installingRelayActorId = assigned
        let didRotate: Bool
        do {
            didRotate = try await document.rotateActorIdIf(assigned) { [weak self] in
                guard let self else { return false }
                return self.sessionGeneration == generation
                    && !self.isExplicitlyDisconnected
                    && self.pendingRelayAssignedActorId == assigned
                    && !self.relayAssignedActorBlocked
                    && self.activeCatchUp == nil
                    && !self.pendingQuiescentCheck
                    && self.document.pendingOutboundChangeCount == 0
                    && self.inFlight.count == 0
                    && !self.hasPendingAckControlRequests
            }
        } catch {
            if installingRelayActorId == assigned {
                installingRelayActorId = nil
            }
            if sessionGeneration == generation && !isExplicitlyDisconnected {
                if let arcaError = error as? ArcaError, arcaError.code == "PreconditionFailed" {
                    // Open interactive transaction prevented immediate actor switch; fail closed
                    // until the next quiescent point or reconnect (matches TS relay_sync.ts:2036).
                } else {
                    relayAssignedActorBlocked = true
                }
            }
            return
        }

        if installingRelayActorId == assigned {
            installingRelayActorId = nil
        }
        guard didRotate else {
            return
        }
        guard sessionGeneration == generation, !isExplicitlyDisconnected else {
            await ensureRotatedAwayFromAbortedInstall(assigned, failedGeneration: generation)
            return
        }
        installedRelayActorId = assigned
    }

    /// Canonical serialized helper that clears/blocks the relay-assigned actor slot and
    /// synchronously claims a FIFO slot on `document` to rotate away to a fresh random actor
    /// (`Blocker #1`, `Blocker #2`, `Blocker #3`).
    @discardableResult
    private func scheduleRelayAssignedActorRotation(
        explicitSlotActor: ArcaId? = nil,
        clearAssignment: Bool,
        expectedGeneration: UInt64? = nil
    ) -> Task<Void, Never>? {
        let ownerGen = expectedGeneration ?? sessionGeneration
        let isCurrentGeneration = (sessionGeneration == ownerGen)
        let targetActor = explicitSlotActor
            ?? installedRelayActorId
            ?? installingRelayActorId
            ?? (isCurrentGeneration ? pendingRelayAssignedActorId : nil)

        if isCurrentGeneration {
            if clearAssignment {
                pendingRelayAssignedActorId = nil
                assignedActorId = nil
                installedRelayActorId = nil
                if explicitSlotActor == nil || installingRelayActorId == explicitSlotActor {
                    installingRelayActorId = nil
                }
            } else {
                relayAssignedActorBlocked = true
                installedRelayActorId = nil
                if explicitSlotActor == nil || installingRelayActorId == explicitSlotActor {
                    installingRelayActorId = nil
                }
            }
        }

        if let targetActor {
            let replacement: ArcaId
            if let existing = deferredRelayActorRotationTarget, existing != targetActor {
                replacement = existing
            } else {
                var fresh = ArcaId.randomNonZero()
                while fresh == targetActor {
                    fresh = ArcaId.randomNonZero()
                }
                replacement = fresh
            }
            return enqueueRelayRotationWork(
                matchingCurrentActor: targetActor,
                targetReplacement: replacement,
                clearAssignment: clearAssignment,
                ownerGeneration: ownerGen,
                isDeferredFlush: false
            )
        }

        if let existingTarget = deferredRelayActorRotationTarget {
            if inFlightRelayRotationTarget == existingTarget {
                return relayActorRotationTask
            }
            return enqueueRelayRotationWork(
                matchingCurrentActor: deferredRelayActorRotationSource,
                targetReplacement: existingTarget,
                clearAssignment: clearAssignment,
                ownerGeneration: ownerGen,
                isDeferredFlush: true
            )
        }

        if isCurrentGeneration && clearAssignment {
            relayAssignedActorBlocked = false
        }
        return relayActorRotationTask
    }

    private func performConnectAndSync(
        blueprint: ConnectionBlueprint,
        forceSnapshotResync: Bool,
        onSnapshotRestored: (() -> Void)?,
        preserveReconnectingState: Bool
    ) async throws -> ArcaStateHash {
        let connectGeneration = sessionGeneration
        // Blocker #2: Always drain any in-flight prior-generation actor rotation before starting
        // a new connection/handshake/flush so a stale rotation never clobbers the new generation.
        await awaitRelayActorRotationIfNeeded()
        guard sessionGeneration == connectGeneration, !isExplicitlyDisconnected else {
            throw ArcaError.disconnected("Session disconnected or superseded while waiting for actor rotation")
        }
        try await acquireDeviceActorLeaseIfNeeded(generation: connectGeneration)
        do {
            let handshakeInfo = try await document.engine.relayHandshakeInfo()
            guard sessionGeneration == connectGeneration, !isExplicitlyDisconnected else {
                throw ArcaError.disconnected("Session disconnected or superseded before transport creation")
            }
            let officialRegistry = handshakeInfo.officialRegistrySha256
            let stateProfiles = handshakeInfo.stateProfiles
            if !preserveReconnectingState {
                state = .connecting
            }
            lastTerminalNack = nil
            lineage = nil

            // m7: resolve room ticket BEFORE constructing/resuming URLSessionRelayTransport so
            // disconnect() or a newer connect() during async ticket resolution never transmits
            // a stale HTTP upgrade or Bearer header over the network.
            let resolvedTicket: String?
            if let resolveTicket = blueprint.resolveTicket {
                do {
                    resolvedTicket = try await resolveTicket()
                } catch {
                    if sessionGeneration == connectGeneration && !isExplicitlyDisconnected {
                        clearPeerPresence()
                        if !preserveReconnectingState {
                            await releaseActiveDeviceLeaseNow(markAmbiguous: true)
                            state = .failed(String(describing: error))
                        }
                    }
                    throw error
                }
            } else {
                resolvedTicket = nil
            }

            guard sessionGeneration == connectGeneration, !isExplicitlyDisconnected else {
                throw ArcaError.disconnected("Session disconnected or superseded during room ticket resolution")
            }

            await applyTicketPrincipalId(resolvedTicket, generation: connectGeneration)

            guard sessionGeneration == connectGeneration, !isExplicitlyDisconnected else {
                throw ArcaError.disconnected("Session disconnected or superseded during principal_id stamping")
            }

            let activeTransport: any ArcaRelayTransport
            do {
                activeTransport = try await blueprint.makeTransport(resolvedTicket)
            } catch {
                if sessionGeneration == connectGeneration && !isExplicitlyDisconnected {
                    clearPeerPresence()
                    if !preserveReconnectingState {
                        await releaseActiveDeviceLeaseNow(markAmbiguous: true)
                        state = .failed(String(describing: error))
                    }
                }
                throw error
            }

            guard sessionGeneration == connectGeneration, !isExplicitlyDisconnected else {
                activeTransport.close()
                throw ArcaError.disconnected("Session disconnected or superseded before handshake completed")
            }

            self.transport = activeTransport
            let generation = connectGeneration

            let helloReqId = allocateRequestId()
            let sendRelayDeviceId = (deviceActorManager == nil) ? deviceId : nil
            let clientHello = ArcaWireFrame.clientHello(
                sessionId: sessionId,
                documentId: document.documentId,
                scopeId: document.scopeId,
                officialRegistry: officialRegistry,
                stateProfiles: stateProfiles,
                requestId: helloReqId,
                maxFrameBytes: localMaxFrameBytes,
                deviceId: sendRelayDeviceId
            )
            let helloBytes = try clientHello.encode()
            do {
                try await activeTransport.send(helloBytes)
            } catch {
                if sessionGeneration == generation && self.transport === activeTransport {
                    tearDownSocket(sendClose: false)
                    clearPeerPresence()
                    if !preserveReconnectingState {
                        await releaseActiveDeviceLeaseNow(markAmbiguous: true)
                        state = .failed(String(describing: error))
                    }
                } else {
                    activeTransport.close()
                }
                throw error
            }

            let responseBytes: Data
            do {
                responseBytes = try await activeTransport.receive()
            } catch {
                if sessionGeneration == generation && self.transport === activeTransport {
                    tearDownSocket(sendClose: false)
                    clearPeerPresence()
                    if !preserveReconnectingState {
                        await releaseActiveDeviceLeaseNow(markAmbiguous: true)
                        state = .failed(String(describing: error))
                    }
                } else {
                    activeTransport.close()
                }
                throw error
            }

            guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                activeTransport.close()
                throw ArcaError.disconnected("Session disconnected during handshake")
            }

            let decodedHello: ArcaWireFrame
            let serverHash: ArcaStateHash
            do {
                decodedHello = try ArcaWireFrame.decode(responseBytes)
                serverHash = try Self.acceptHandshakeResponse(decodedHello, to: clientHello)
            } catch {
                if case ArcaError.relayRejected(let nack) = error {
                    if nack.code == "DocumentSealed" {
                        applyDocumentSealedDiagnostic(nack.diagnostic)
                    }
                    lastNackDiagnostic = nack.description
                    if ArcaNackClass(code: nack.code) == .terminal {
                        lastTerminalNack = nack
                    }
                }
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                if !preserveReconnectingState || shouldAbortReconnect(for: error) {
                    await releaseActiveDeviceLeaseNow(markAmbiguous: true)
                    state = .failed(String(describing: error))
                }
                throw error
            }

            let serverAssignedActorId: ArcaId?
            if case .serverHello(let serverMaxBytes, _, _, _, _, _, let assigned) = decodedHello.payload {
                negotiatedMaxFrameBytes = max(1, min(localMaxFrameBytes, serverMaxBytes))
                serverAssignedActorId = (sendRelayDeviceId != nil) ? assigned : nil
            } else {
                negotiatedMaxFrameBytes = localMaxFrameBytes
                serverAssignedActorId = nil
            }

            let deferredFlushed = await flushDeferredRelayActorRotation()
            guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                activeTransport.close()
                throw ArcaError.disconnected("Session disconnected during actor rotation")
            }
            pendingRelayAssignedActorId = serverAssignedActorId
            assignedActorId = serverAssignedActorId
            if deferredFlushed {
                installedRelayActorId = nil
                relayAssignedActorBlocked = false
            } else {
                if let assigned = serverAssignedActorId, deferredRelayActorRotationTarget == assigned {
                    var replacement = ArcaId.randomNonZero()
                    while replacement == assigned
                        || replacement == installedRelayActorId
                        || replacement == deferredRelayActorRotationSource {
                        replacement = ArcaId.randomNonZero()
                    }
                    deferredRelayActorRotationTarget = replacement
                }
                relayAssignedActorBlocked = true
            }

            // Minor #9(a) & M2: Resolve deferred stateHash BEFORE comparing against ServerHello.stateHash
            // for pre-catch-up assigned-actor rotation AND catch-up decision.
            if document.isStateHashDeferred {
                _ = try await document.resolveStateHash()
                guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                    activeTransport.close()
                    throw ArcaError.disconnected("Session disconnected while resolving deferred state hash")
                }
            }

            if deferredFlushed,
               let assigned = serverAssignedActorId,
               document.actorId == assigned,
               (forceSnapshotResync || serverHash != document.stateHash || document.pendingOutboundChangeCount > 0) {
                var replacement = ArcaId.randomNonZero()
                while replacement == assigned {
                    replacement = ArcaId.randomNonZero()
                }
                do {
                    _ = try await document.rotateActorId(replacement)
                    guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                        activeTransport.close()
                        throw ArcaError.disconnected("Session disconnected during pre-catch-up actor rotation")
                    }
                } catch {
                    guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                        activeTransport.close()
                        throw ArcaError.disconnected("Session disconnected during pre-catch-up actor rotation")
                    }
                    deferredRelayActorRotationTarget = replacement
                    deferredRelayActorRotationSource = assigned
                    relayAssignedActorBlocked = true
                }
            }

            inboundFrameCounter &+= 1
            startReceiveLoop(transport: activeTransport, generation: generation)

            // Re-check deferred stateHash in case a local deferred edit arrived during pre-catch-up rotation.
            if document.isStateHashDeferred {
                _ = try await document.resolveStateHash()
                guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                    throw ArcaError.disconnected("Session disconnected while resolving deferred state hash")
                }
            }

            let finalServerHash: ArcaStateHash
            if forceSnapshotResync || serverHash != document.stateHash {
                finalServerHash = try await runCatchUpExchange(
                    transport: activeTransport,
                    mode: forceSnapshotResync ? .snapshot : .auto,
                    isResync: forceSnapshotResync,
                    onSnapshotRestored: onSnapshotRestored
                )
            } else {
                finalServerHash = serverHash
            }

            guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                throw ArcaError.disconnected("Session disconnected before synchronization completed")
            }

            // B1: Install reused/rotated lease actor ONLY AFTER initial catch-up completes!
            try await completeDeviceLeaseOnCatchUp(generation: generation)
            // Wave C Item 9(b): Install relay-assigned exclusive embedded actor slot ONLY post-catch-up
            // with zero pending outbound changes.
            await completeRelayAssignedActorOnCatchUp(generation: generation)

            guard sessionGeneration == generation, self.transport === activeTransport, !isExplicitlyDisconnected else {
                throw ArcaError.disconnected("Session disconnected before synchronization completed")
            }

            state = .connected(serverStateHash: finalServerHash)
            connectedSince = .now
            startHeartbeatLoop(transport: activeTransport, generation: generation)
            await flushOutboundChanges()
            return finalServerHash
        } catch {
            if sessionGeneration == connectGeneration && self.transport != nil {
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                requeueInFlightRequests()
            }
            // M3(b): Always release activeDeviceLease on early connect() errors (even when state
            // never transitioned off `.disconnected`, e.g. `relayHandshakeInfo()` throwing).
            if !preserveReconnectingState || shouldAbortReconnect(for: error) {
                if activeDeviceLease != nil {
                    await releaseActiveDeviceLeaseNow(markAmbiguous: true)
                }
            }
            throw error
        }
    }

    private func runCatchUpExchange(
        transport activeTransport: any ArcaRelayTransport,
        mode: ArcaCatchUpMode,
        isResync: Bool,
        onSnapshotRestored: (() -> Void)?
    ) async throws -> ArcaStateHash {
        let requestId = allocateRequestId()
        let actorMax: [ArcaActorMaxEntry]
        let heads: [ArcaStateHash]
        if mode == .snapshot && isResync {
            actorMax = []
            heads = []
        } else {
            let summary = try await document.versionSummary()
            actorMax = summary.actorMax
            heads = summary.heads
        }
        let summaryFrame = ArcaWireFrame.versionSummary(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId,
            mode: mode,
            actorMax: actorMax,
            heads: heads
        )
        let encoded = try summaryFrame.encode()

        return try await withCheckedThrowingContinuation { continuation in
            guard self.transport === activeTransport else {
                continuation.resume(throwing: ArcaError.disconnected("WebSocket closed before VersionSummary"))
                return
            }
            let catchUpState = ActiveCatchUpState(
                requestId: requestId,
                isResync: isResync,
                onSnapshotRestored: onSnapshotRestored,
                continuation: continuation
            )
            self.activeCatchUp = catchUpState
            Task { @MainActor [weak self] in
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    self?.failActiveCatchUp(
                        error: ArcaError.disconnected("Failed to send VersionSummary: \(error.localizedDescription)")
                    )
                }
            }
        }
    }

    /// Interprets the relay's answer to `clientHello`: a Nack becomes
    /// `ArcaError.relayRejected`, and a ServerHello must select the executable
    /// artifact tuple and pin the offered component registry. Returns the
    /// relay's kernel state hash.
    public nonisolated static func acceptHandshakeResponse(
        _ response: ArcaWireFrame,
        to clientHello: ArcaWireFrame
    ) throws -> ArcaStateHash {
        switch response.payload {
        case .nack(let nack):
            throw ArcaError.relayRejected(nack)
        case .serverHello(_, _, _, let stateHash, _, _, _):
            try response.validateServerHello(against: clientHello)
            return stateHash
        default:
            throw ArcaError.invalidCbor("RelayHandshakeFailed: Relay answered ClientHello with a \(response.frameType) frame")
        }
    }

    private func clearPeerPresence() {
        peerPresence.removeAll()
        peerPresenceSequences.removeAll()
    }

    private func applyPresenceUpdate(from peerSessionId: ArcaId, sequence: UInt64, body: Data) {
        guard peerPresenceSequences.accept(
            peerSessionId, sequence: sequence, body: body, previousBody: peerPresence[peerSessionId]
        ) else { return }
        peerPresence[peerSessionId] = body
        for listener in presenceListeners.values {
            listener.yield(presenceEvent(peerId: peerSessionId, body: body))
        }
    }

    private func presenceEvent(peerId: ArcaId? = nil, body: Data? = nil) -> ArcaPresenceEvent {
        let local: ArcaId? = if case .connected = state { sessionId } else { nil }
        return ArcaPresenceEvent(sessionId: local, revision: document.patchSequence, peerId: peerId, body: body)
    }

    func presenceEvents() -> AsyncStream<ArcaPresenceEvent> {
        let id = UUID()
        let (stream, continuation) = AsyncStream<ArcaPresenceEvent>.makeStream(bufferingPolicy: .bufferingNewest(256))
        presenceListeners[id] = continuation
        let stateToken = addStateObserver { [weak self] _ in
            if let self { continuation.yield(self.presenceEvent()) }
        }
        let patchToken = document.addPatchObserver { [weak self] _ in
            if let self { continuation.yield(self.presenceEvent()) }
        }
        continuation.onTermination = { [weak self, weak document] _ in
            Task { @MainActor in
                self?.presenceListeners[id] = nil
                self?.removeStateObserver(stateToken)
                document?.removePatchObserver(patchToken)
            }
        }
        return stream
    }

    public func disconnect() {
        let (lease, installedActor, markAmbiguous, sendingHeldTyping) = disconnectCore()
        if let lease {
            Task { @MainActor [weak self] in
                await sendingHeldTyping?.value
                if let self {
                    await self.rotateAndReleaseDeviceLease(
                        lease,
                        installedActor: installedActor,
                        markAmbiguous: markAmbiguous
                    )
                } else {
                    if markAmbiguous {
                        await lease.markAmbiguous()
                    }
                    await lease.release()
                }
            }
        }
    }

    /// Encodes the text and the presence held by `ArcaTypingDelivery.word` for a synchronous disconnect.
    /// The changes stay queued on `document`, because no acknowledgement can arrive before the socket
    /// closes.
    private func encodeHeldTyping() -> [Data] {
        // A flush that is still persisting the device lease holds changes that this text depends on.
        guard typingHoldDeadline != nil, case .connected = state, activeCatchUp == nil,
              retryTask == nil, !isFlushing || activeDeviceLease == nil else {
            return []
        }
        let changes = document.drainOutboundChanges()
        document.requeueOutboundChanges(changes)
        guard !changes.isEmpty else { return [] }
        do {
            let text = try ArcaWireFrame.changeBatch(
                sessionId: sessionId,
                documentId: document.documentId,
                scopeId: document.scopeId,
                requestId: allocateRequestId(),
                changes: changes
            ).encode()
            guard text.count <= Int(clamping: negotiatedMaxFrameBytes) else { return [] }
            return [text] + (try presenceAfterTyping.map { [try encodePresence($0)] } ?? [])
        } catch {
            Self.logger.error("failed to encode held text: \(String(describing: error), privacy: .public)")
            return []
        }
    }

    /// Disconnects the session, rotates the local runtime onto a fresh random non-zero `ActorId`,
    /// and awaits release of the Addition C `flock` device lease (and any serialized relay-assigned
    /// actor rotation) before returning.
    public func disconnectAndReleaseDeviceLease() async {
        await sendHeldTyping()
        let (lease, installedActor, markAmbiguous, sendingHeldTyping) = disconnectCore()
        await sendingHeldTyping?.value
        if let lease {
            await rotateAndReleaseDeviceLease(
                lease,
                installedActor: installedActor,
                markAmbiguous: markAmbiguous
            )
        }
        await awaitRelayActorRotationIfNeeded()
    }

    private func disconnectCore() -> (
        lease: ArcaDeviceActorLease?,
        installedActor: ArcaId?,
        markAmbiguous: Bool,
        sendingHeldTyping: Task<Void, Never>?
    ) {
        let wasCaughtUp = deviceLeaseCaughtUp
        let hasPendingOrInFlight = hasUnackedOutboundWork
            || deviceLeaseAmbiguous
            || deviceLeaseHasRejectedWrite
            || localCommitBeforeCatchUp
            || deviceLeaseNeedsRotation
        let heldTyping = encodeHeldTyping()
        let lease = activeDeviceLease
        let installedActor = installedDeviceActorId
        activeDeviceLease = nil
        resetDeviceLeaseFlags()

        isExplicitlyDisconnected = true
        tokenRefreshAttempts = 0
        cancelReconnect()
        cancelHeartbeat()
        if let catchUp = activeCatchUp {
            activeCatchUp = nil
            catchUp.continuation.resume(throwing: ArcaError.disconnected("Session disconnected during catch-up"))
        }
        pendingQuiescentCheck = false
        let sendingHeldTyping = tearDownSocket(sendClose: true, lastFrames: heldTyping, sentUnder: lease)
        clearPeerPresence()
        cancelTransientRetry()
        requeueInFlightRequests()
        state = .disconnected
        return (lease, installedActor, hasPendingOrInFlight || !wasCaughtUp, sendingHeldTyping)
    }

    private func cancelHeartbeat() {
        heartbeatTask?.cancel()
        heartbeatTask = nil
    }

    private func cancelReconnect() {
        reconnectTask?.cancel()
        reconnectTask = nil
    }

    /// - Parameters:
    ///   - lastFrames: frames sent before the socket closes.
    ///   - lease: device lease that must persist that it sent a change before `lastFrames` leave.
    /// - Returns: the task that sends `lastFrames` and closes the socket, when there are any.
    @discardableResult
    private func tearDownSocket(
        sendClose: Bool,
        lastFrames: [Data] = [],
        sentUnder lease: ArcaDeviceActorLease? = nil
    ) -> Task<Void, Never>? {
        var sendingLastFrames: Task<Void, Never>?
        sessionGeneration &+= 1
        endTypingHold()
        presenceAfterTyping = nil
        receiveTask?.cancel()
        receiveTask = nil
        cancelHeartbeat()
        activeReadStreams.removeAll()
        activeFeedSubscription = nil
        rejectAllPendingControlRequests(
            error: ArcaError.disconnected("Relay sync session closed before receiving response")
        )
        if let activeTransport = transport {
            transport = nil
            if lastFrames.isEmpty {
                closeTransport(activeTransport, sendClose: sendClose)
            } else {
                sendingLastFrames = Task {
                    do {
                        if await lease?.markAmbiguousBeforeSend() ?? true {
                            for frame in lastFrames {
                                try await activeTransport.send(frame)
                            }
                        }
                    } catch {
                        Self.logger.error("failed to send held text: \(String(describing: error), privacy: .public)")
                    }
                    closeTransport(activeTransport, sendClose: sendClose)
                }
            }
        }
        // Single canonical teardown path: synchronously clear assignment and enqueue serialized
        // actor rotation on `document`'s FIFO queue (covers disconnect, drop, terminal failure,
        // and all `.reconnecting`-preserving catch-up teardowns without duplicate task spawning).
        scheduleRelayAssignedActorRotation(clearAssignment: true)
        return sendingLastFrames
    }

    private func closeTransport(_ activeTransport: any ArcaRelayTransport, sendClose: Bool) {
        guard sendClose, let urlTransport = activeTransport as? URLSessionRelayTransport else {
            activeTransport.close()
            return
        }
        let closeFrame = ArcaWireFrame.close(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId
        )
        do {
            let encoded = try closeFrame.encode()
            urlTransport.sendCloseAndClose(encoded)
        } catch {
            urlTransport.close()
        }
    }

    private func enterDivergedState(localStateHash: ArcaStateHash, serverStateHash: ArcaStateHash) {
        pendingQuiescentCheck = false
        cancelReconnect()
        cancelTransientRetry()
        tearDownSocket(sendClose: true)
        clearPeerPresence()
        requeueInFlightRequests()
        scheduleDeviceLeaseRelease(markAmbiguous: true)
        state = .diverged(localStateHash: localStateHash, serverStateHash: serverStateHash)
    }

    private func failActiveCatchUp(error: Error, terminal: Bool = false) {
        guard let catchUp = activeCatchUp else { return }
        activeCatchUp = nil
        pendingQuiescentCheck = false
        if terminal {
            cancelReconnect()
        }
        cancelTransientRetry()
        tearDownSocket(sendClose: false)
        clearPeerPresence()
        requeueInFlightRequests()
        switch state {
        case .diverged:
            break
        case .reconnecting where !terminal:
            break
        default:
            scheduleDeviceLeaseRelease(markAmbiguous: true)
            state = .failed(String(describing: error))
        }
        catchUp.continuation.resume(throwing: error)
    }

    /// Rule H6: a change whose operation 131 names a profile this client does not execute cannot be
    /// validated, so it is not admitted as mutable. The session closes with `UnsupportedStateProfile`
    /// as a terminal failure and sends nothing more.
    private func failUnsupportedStateProfile(_ message: String) {
        let catchUp = activeCatchUp
        activeCatchUp = nil
        pendingQuiescentCheck = false
        cancelReconnect()
        cancelTransientRetry()
        tearDownSocket(sendClose: true)
        clearPeerPresence()
        requeueInFlightRequests()
        scheduleDeviceLeaseRelease(markAmbiguous: true)
        let failureReason = "UnsupportedStateProfile: \(message)"
        state = .failed(failureReason)
        catchUp?.continuation.resume(throwing: ArcaError.conformanceFailure(failureReason))
    }

    private func requeueInFlightRequests() {
        document.requeueOutboundChanges(inFlight.takeAll())
        inFlightRequestCount = inFlight.count
    }

    internal func shouldAbortReconnect(for error: Error) -> Bool {
        if case .diverged = state {
            return true
        }
        if let arcaError = error as? ArcaError {
            switch arcaError {
            case .relayRejected(let nack):
                if nack.code == "Forbidden" || nack.code == "Unauthorized" {
                    return true
                }
                if nack.code == "TokenExpired" {
                    return !activeConnectionHasDynamicTicketProvider
                        || tokenRefreshAttempts >= reconnectPolicy.maxTokenRefreshAttempts
                }
                return ArcaNackClass(code: nack.code) == .terminal
            case .runtimeDisposed, .abiVersionMismatch, .abiLayoutMismatch,
                 .definitionKeyConflict, .unsupportedComponentVersion:
                return true
            default:
                let code = arcaError.code
                if code == "Forbidden" || code == "Unauthorized" || code == "InvalidRoomTicket" {
                    return true
                }
                if code == "DocumentSealed"
                    || code == "ComponentRegistryMismatch"
                    || code == "UnsupportedArtifactVersion"
                    || code == "UnsupportedStateProfile"
                    || code == "DocumentScopeMismatch"
                    || code == "StateHashDiverged" {
                    return true
                }
            }
        }
        return false
    }

    private func startHeartbeatLoop(transport activeTransport: any ArcaRelayTransport, generation: UInt64) {
        cancelHeartbeat()
        guard let intervalNs = reconnectPolicy.heartbeatIntervalNanoseconds, intervalNs > 0 else {
            return
        }
        let timeoutNs = reconnectPolicy.heartbeatTimeoutNanoseconds
        heartbeatTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(nanoseconds: intervalNs)
                } catch {
                    return
                }
                guard let self,
                      !Task.isCancelled,
                      self.sessionGeneration == generation,
                      case .connected = self.state,
                      self.transport === activeTransport else {
                    return
                }
                let pingId = self.allocateRequestId()
                let activityBeforePing = self.inboundFrameCounter
                let pingFrame = ArcaWireFrame.ping(
                    sessionId: self.sessionId,
                    documentId: self.document.documentId,
                    scopeId: self.document.scopeId,
                    requestId: pingId
                )
                let encoded: Data
                do {
                    encoded = try pingFrame.encode()
                } catch {
                    Self.logger.error("failed to encode heartbeat Ping: \(String(describing: error), privacy: .public)")
                    return
                }
                do {
                    try await activeTransport.send(encoded)
                } catch {
                    if !Task.isCancelled, self.sessionGeneration == generation, self.transport === activeTransport {
                        self.handleUnexpectedTransportDrop(
                            reason: "Heartbeat Ping send failed: \(error.localizedDescription)"
                        )
                    }
                    return
                }
                do {
                    try await Task.sleep(nanoseconds: timeoutNs)
                } catch {
                    return
                }
                guard !Task.isCancelled,
                      self.sessionGeneration == generation,
                      case .connected = self.state,
                      self.transport === activeTransport else {
                    return
                }
                if self.inboundFrameCounter == activityBeforePing {
                    Self.logger.warning(
                        "Heartbeat timeout after \(timeoutNs)ns waiting for Pong(requestId=\(pingId))"
                    )
                    self.handleUnexpectedTransportDrop(
                        reason: "Heartbeat timeout waiting for Pong(requestId=\(pingId))"
                    )
                    return
                }
            }
        }
    }

    /// Starts a new ticket-renewal budget when the connection being lost had been stable: its ticket
    /// worked, so its expiry is routine and not a failed renewal.
    private func renewTicketBudgetAfterStableConnection() {
        if let connectedSince, ContinuousClock.now - connectedSince >= stableConnectionDuration {
            tokenRefreshAttempts = 0
        }
        connectedSince = nil
    }

    private func handleUnexpectedTransportDrop(reason: String) {
        guard !isExplicitlyDisconnected else { return }
        switch state {
        case .failed, .diverged:
            return
        case .disconnected, .connecting, .connected, .reconnecting:
            break
        }
        guard reconnectTask == nil else { return }
        renewTicketBudgetAfterStableConnection()

        let hadUnackedWork = hasUnackedOutboundWork
        let wasUncaughtUp = !deviceLeaseCaughtUp
        let needsRotation = hadUnackedWork
            || wasUncaughtUp
            || deviceLeaseAmbiguous
            || deviceLeaseHasRejectedWrite
            || localCommitBeforeCatchUp
            || deviceLeaseNeedsRotation

        // B2: Reset caught-up state immediately and record synchronous rotation requirement on drop.
        deviceLeaseCaughtUp = false
        if needsRotation {
            deviceLeaseAmbiguous = true
            deviceLeaseNeedsRotation = true
        }

        pendingQuiescentCheck = false
        cancelTransientRetry()
        tearDownSocket(sendClose: false)
        clearPeerPresence()
        requeueInFlightRequests()

        guard reconnectPolicy.enabled, connectionBlueprint != nil else {
            scheduleDeviceLeaseRelease(markAmbiguous: needsRotation)
            state = .disconnected
            return
        }

        if needsRotation, let lease = activeDeviceLease {
            deviceLeaseWriteEpoch &+= 1
            let epoch = deviceLeaseWriteEpoch
            Task {
                await lease.markAmbiguous(writeEpoch: epoch)
            }
        }

        if let maxAttempts = reconnectPolicy.maxAttempts, maxAttempts <= 0 {
            scheduleDeviceLeaseRelease(markAmbiguous: true)
            state = .failed("Disconnected: reconnect attempts exhausted (0): \(reason)")
            return
        }

        reconnectTask = Task { @MainActor [weak self] in
            guard let self else { return }
            var attempt = 1
            while !Task.isCancelled && !self.isExplicitlyDisconnected {
                if let maxAttempts = self.reconnectPolicy.maxAttempts, attempt > maxAttempts {
                    self.reconnectTask = nil
                    self.state = .failed(
                        "Disconnected: reconnect attempts exhausted after \(maxAttempts) attempts"
                    )
                    return
                }
                self.state = .reconnecting(attempt: attempt)
                let delayNs = self.reconnectPolicy.delayNanoseconds(forAttempt: attempt)
                if delayNs > 0 {
                    do {
                        try await Task.sleep(nanoseconds: delayNs)
                    } catch {
                        return
                    }
                }
                guard !Task.isCancelled, !self.isExplicitlyDisconnected else { return }
                guard let blueprint = self.connectionBlueprint else {
                    self.reconnectTask = nil
                    self.state = .disconnected
                    return
                }
                do {
                    _ = try await self.performConnectAndSync(
                        blueprint: blueprint,
                        forceSnapshotResync: false,
                        onSnapshotRestored: nil,
                        preserveReconnectingState: true
                    )
                    self.reconnectTask = nil
                    return
                } catch {
                    guard !Task.isCancelled, !self.isExplicitlyDisconnected else { return }
                    if self.shouldAbortReconnect(for: error) {
                        self.reconnectTask = nil
                        if case .diverged = self.state {
                            // Preserve diverged state
                        } else {
                            self.state = .failed(String(describing: error))
                        }
                        return
                    }
                    if case ArcaError.relayRejected(let nack) = error, nack.code == "TokenExpired" {
                        self.tokenRefreshAttempts += 1
                    }
                    self.tearDownSocket(sendClose: false)
                    self.clearPeerPresence()
                    self.requeueInFlightRequests()
                    attempt += 1
                }
            }
        }
    }

    private func appendAckedIds(_ ids: [ArcaStateHash]) {
        guard !ids.isEmpty else { return }
        if maxAckedChangeIds <= 0 {
            ackedChangeIds.removeAll()
            return
        }
        ackedChangeIds.append(contentsOf: ids)
        if ackedChangeIds.count > maxAckedChangeIds {
            ackedChangeIds.removeFirst(ackedChangeIds.count - maxAckedChangeIds)
        }
    }

    private func failPendingControlRequest(requestId: UInt64, error: Error) {
        if let pending = pendingControlRequests.removeValue(forKey: requestId) {
            pending.fail(with: error)
        }
    }

    private func rejectAllPendingControlRequests(error: Error) {
        guard !pendingControlRequests.isEmpty else { return }
        let pendingList = Array(pendingControlRequests.values)
        pendingControlRequests.removeAll()
        for pending in pendingList {
            pending.fail(with: error)
        }
    }

    private func currentServerStateHash() -> ArcaStateHash? {
        switch state {
        case .connected(let serverStateHash):
            return serverStateHash
        case .diverged(_, let serverStateHash):
            return serverStateHash
        case .disconnected, .connecting, .reconnecting, .failed:
            return nil
        }
    }

    private func applyDocumentSealedDiagnostic(_ diagnostic: String) {
        guard let parsed = ArcaDocumentSealedDiagnostic.parse(diagnostic) else {
            return
        }
        if let existingSeal = lineage?.seal,
           existingSeal.successorDocumentId == parsed.successorDocumentId,
           existingSeal.successorScopeId == parsed.successorScopeId,
           !existingSeal.sealedHeads.isEmpty {
            return
        }
        let nextSeal = ArcaDocumentSeal(
            successorDocumentId: parsed.successorDocumentId,
            successorScopeId: parsed.successorScopeId,
            sealedStateHash: parsed.sealedStateHash ?? currentServerStateHash() ?? .zero,
            sealedHeads: lineage?.seal?.sealedHeads ?? []
        )
        lineage = ArcaScopeLineage(
            predecessor: lineage?.predecessor,
            seal: nextSeal,
            successorIdMapBytes: lineage?.successorIdMapBytes,
            successorIdMap: lineage?.successorIdMap
        )
    }

    private func handleScopeLineageFrame(
        _ frame: ArcaWireFrame,
        predecessor: ArcaPredecessorLink?,
        seal: ArcaDocumentSeal?,
        successorIdMapBytes: Data?
    ) throws {
        let decodedMap: ArcaSuccessorIdMap?
        if let rawBytes = successorIdMapBytes {
            decodedMap = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(rawBytes)
        } else {
            decodedMap = nil
        }
        let nextLineage = ArcaScopeLineage(
            predecessor: predecessor,
            seal: seal,
            successorIdMapBytes: successorIdMapBytes,
            successorIdMap: decodedMap
        )
        guard let requestId = frame.requestId else {
            self.lineage = nextLineage
            if let onLineage = activeFeedSubscription?.onLineage {
                do {
                    try onLineage(nextLineage)
                } catch {
                    Self.logger.warning(
                        "Feed onLineage callback threw (isolated): \(String(describing: error), privacy: .public)"
                    )
                }
            }
            return
        }
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound ScopeLineage response session_id mismatch")
        }
        self.lineage = nextLineage
        if case .lineage(let continuation) = pendingControlRequests.removeValue(forKey: requestId) {
            continuation.resume(returning: nextLineage)
        }
    }

    private func handleReadResponseFrame(
        _ frame: ArcaWireFrame,
        stateHash: ArcaStateHash,
        viewBytes: Data
    ) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound ReadResponse session_id mismatch")
        }
        guard let requestId = frame.requestId,
              let pending = pendingControlRequests.removeValue(forKey: requestId) else {
            return
        }
        switch pending {
        case .read(let continuation):
            continuation.resume(returning: (stateHash: stateHash, viewBytes: Data(viewBytes)))
        default:
            pending.fail(with: ArcaError.invalidCbor("Unexpected ReadResponse for pending control request"))
        }
    }

    private func handleReadStreamStartFrame(
        _ frame: ArcaWireFrame,
        stateHash: ArcaStateHash,
        totalBytes: UInt64,
        viewSha256: ArcaStateHash
    ) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound ReadStreamStart session_id mismatch")
        }
        guard let requestId = frame.requestId, pendingControlRequests[requestId] != nil else {
            return
        }
        guard activeReadStreams[requestId] == nil else {
            throw ArcaError.invalidCbor("Duplicate ReadStreamStart for request \(requestId)")
        }
        guard totalBytes <= ArcaWireFrame.maxReadStreamBytes else {
            throw ArcaError.invalidCbor("ReadStreamStart totalBytes exceeds maxReadStreamBytes")
        }
        activeReadStreams[requestId] = ActiveReadStreamState(
            stateHash: stateHash,
            totalBytes: totalBytes,
            expectedSha256: viewSha256
        )
    }

    private func handleReadStreamChunkFrame(
        _ frame: ArcaWireFrame,
        offset: UInt64,
        data: Data,
        done: Bool
    ) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound ReadStreamChunk session_id mismatch")
        }
        guard let requestId = frame.requestId, let stream = activeReadStreams[requestId] else {
            throw ArcaError.invalidCbor("Unexpected ReadStreamChunk without active ReadStreamStart")
        }
        let chunkLen = UInt64(data.count)
        guard offset == stream.offset, chunkLen <= stream.totalBytes - stream.offset else {
            activeReadStreams.removeValue(forKey: requestId)
            throw ArcaError.invalidCbor("ReadStreamChunk offset or length out of bounds")
        }
        stream.buffer.append(data)
        stream.offset += chunkLen
        if !done {
            guard stream.offset < stream.totalBytes else {
                activeReadStreams.removeValue(forKey: requestId)
                throw ArcaError.invalidCbor("ReadStreamChunk filled totalBytes without done=true")
            }
            return
        }
        activeReadStreams.removeValue(forKey: requestId)
        guard stream.offset == stream.totalBytes else {
            throw ArcaError.invalidCbor("Final ReadStreamChunk did not complete totalBytes")
        }
        let actualDigest = Data(SHA256.hash(data: stream.buffer))
        guard actualDigest == Data(stream.expectedSha256.bytes) else {
            throw ArcaError.conformanceFailure(
                "ReadStreamSha256Mismatch: streamed bytes digest does not match ReadStreamStart.viewSha256"
            )
        }
        guard let pending = pendingControlRequests.removeValue(forKey: requestId) else {
            return
        }
        switch pending {
        case .read(let continuation):
            continuation.resume(returning: (stateHash: stream.stateHash, viewBytes: stream.buffer))
        case .successorIdMap(let continuation):
            do {
                let decoded = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(stream.buffer)
                continuation.resume(
                    returning: ArcaSuccessorIdMapOutcome(
                        sealedStateHash: stream.stateHash,
                        successorDocumentId: lineage?.seal?.successorDocumentId,
                        successorScopeId: lineage?.seal?.successorScopeId,
                        mapBytes: stream.buffer,
                        successorIdMap: decoded
                    )
                )
            } catch {
                continuation.resume(throwing: error)
                throw error
            }
        default:
            pending.fail(with: ArcaError.invalidCbor("Unexpected ReadStream completion for pending control request"))
        }
    }

    private func handleSuccessorIdMapResponseFrame(
        _ frame: ArcaWireFrame,
        sealedStateHash: ArcaStateHash,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        mapBytes: Data
    ) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound SuccessorIdMapResponse session_id mismatch")
        }
        guard let requestId = frame.requestId,
              case .successorIdMap(let continuation) = pendingControlRequests.removeValue(forKey: requestId) else {
            return
        }
        do {
            let normalized = Data(mapBytes)
            let decoded = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(normalized)
            continuation.resume(
                returning: ArcaSuccessorIdMapOutcome(
                    sealedStateHash: sealedStateHash,
                    successorDocumentId: successorDocumentId,
                    successorScopeId: successorScopeId,
                    mapBytes: normalized,
                    successorIdMap: decoded
                )
            )
        } catch {
            continuation.resume(throwing: error)
            throw error
        }
    }

    private func handleCheckpointResponseFrame(
        _ frame: ArcaWireFrame,
        response: ArcaWireCheckpointResponse
    ) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound CheckpointResponse session_id mismatch")
        }
        guard let requestId = frame.requestId,
              case .checkpoint(let continuation) = pendingControlRequests.removeValue(forKey: requestId) else {
            return
        }
        continuation.resume(returning: response)
    }

    private func sendInlineFeedUnsubscribeIfConnected() async {
        guard case .connected = state, let activeTransport = transport else {
            return
        }
        let unsubRequestId = allocateRequestId()
        let frame = ArcaWireFrame.feedUnsubscribe(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: unsubRequestId
        )
        do {
            let encoded = try frame.encode()
            try await activeTransport.send(encoded)
        } catch {
            // Best-effort cleanup; original callback error takes precedence.
        }
    }

    private func handleFeedBatchFrame(
        _ frame: ArcaWireFrame,
        entries: [ArcaFeedEntry],
        nextCursor: UInt64,
        caughtUp: Bool,
        stateHash: ArcaStateHash
    ) async throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound FeedBatch session_id mismatch")
        }
        let batch = ArcaFeedBatch(
            entries: entries,
            nextCursor: nextCursor,
            caughtUp: caughtUp,
            stateHash: stateHash
        )
        if let requestId = frame.requestId {
            guard case .feedSubscribe(let sub, let continuation) = pendingControlRequests[requestId],
                  activeFeedSubscription === sub else {
                return
            }
            if batch.caughtUp {
                pendingControlRequests.removeValue(forKey: requestId)
                sub.caughtUp = true
                do {
                    try sub.onBatch(batch)
                } catch {
                    if activeFeedSubscription === sub {
                        activeFeedSubscription = nil
                        await sendInlineFeedUnsubscribeIfConnected()
                    }
                    continuation.resume(throwing: error)
                    return
                }
                continuation.resume(
                    returning: .caughtUp(
                        batch: batch,
                        nextCursor: batch.nextCursor,
                        stateHash: batch.stateHash
                    )
                )
            } else {
                do {
                    try sub.onBatch(batch)
                } catch {
                    pendingControlRequests.removeValue(forKey: requestId)
                    if activeFeedSubscription === sub {
                        activeFeedSubscription = nil
                        await sendInlineFeedUnsubscribeIfConnected()
                    }
                    continuation.resume(throwing: error)
                    return
                }
            }
        } else if let sub = activeFeedSubscription, sub.caughtUp {
            do {
                try sub.onBatch(batch)
            } catch {
                // Isolate user callback error so the WebSocket transport remains alive.
                Self.logger.warning(
                    "Feed onBatch callback threw (isolated): \(String(describing: error), privacy: .public)"
                )
            }
        }
    }

    private func handleFeedCursorExpiredFrame(
        _ frame: ArcaWireFrame,
        prunedThroughCursor: UInt64,
        latestCursor: UInt64,
        stateHash: ArcaStateHash
    ) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound FeedCursorExpired session_id mismatch")
        }
        guard let requestId = frame.requestId,
              case .feedSubscribe(let sub, let continuation) = pendingControlRequests.removeValue(forKey: requestId) else {
            return
        }
        if activeFeedSubscription === sub {
            activeFeedSubscription = nil
        }
        let expired = ArcaFeedCursorExpired(
            prunedThroughCursor: prunedThroughCursor,
            latestCursor: latestCursor,
            stateHash: stateHash
        )
        do {
            try sub.onCursorExpired?(expired)
        } catch {
            continuation.resume(throwing: error)
            return
        }
        continuation.resume(returning: .cursorExpired(expired: expired))
    }

    private func handleFeedUnsubscribeFrame(_ frame: ArcaWireFrame) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound FeedUnsubscribe session_id mismatch")
        }
        guard let requestId = frame.requestId,
              case .feedUnsubscribe(let unsubReqId, let continuation) = pendingControlRequests.removeValue(
                  forKey: requestId
              ) else {
            return
        }
        if let sub = activeFeedSubscription, sub.subscribeRequestId < unsubReqId {
            activeFeedSubscription = nil
            if case .feedSubscribe(_, let staleCont) = pendingControlRequests.removeValue(
                forKey: sub.subscribeRequestId
            ) {
                staleCont.resume(
                    throwing: ArcaError.disconnected("Feed subscription unsubscribed before reaching caught-up state")
                )
            }
        }
        continuation.resume(returning: ())
    }

    private func handlePlanReapplyResponseFrame(_ frame: ArcaWireFrame, planBytes: Data) throws {
        guard frame.sessionId == self.sessionId else {
            throw ArcaError.invalidIdentifier("SessionMismatch: Inbound PlanReapplyResponse session_id mismatch")
        }
        guard let requestId = frame.requestId,
              case .planReapply(let continuation) = pendingControlRequests.removeValue(forKey: requestId) else {
            return
        }
        do {
            let normalizedBytes = Data(planBytes)
            let decodedPlan = try ArcaReapplyPlanCodec.decodePlan(normalizedBytes)
            continuation.resume(returning: (plan: decodedPlan, planBytes: normalizedBytes))
        } catch {
            continuation.resume(throwing: error)
            throw error
        }
    }

    /// Applies SPEC-007 "Nack classes": every in-flight batch goes back to
    /// the front of the outbound queue; a transient rejection resubmits after
    /// a growing delay, a terminal one fails the session and stops sending.
    private func handleNack(_ nack: ArcaWireNack, requestId: UInt64?) {
        if nack.code == "DocumentSealed" {
            applyDocumentSealedDiagnostic(nack.diagnostic)
        }
        if let requestId, let pendingControl = pendingControlRequests.removeValue(forKey: requestId) {
            activeReadStreams.removeValue(forKey: requestId)
            if case .feedSubscribe(let sub, _) = pendingControl, activeFeedSubscription === sub {
                activeFeedSubscription = nil
            }
            if case .ack = pendingControl {
                if let lease = activeDeviceLease {
                    deviceLeaseHasRejectedWrite = true
                    deviceLeaseAmbiguous = true
                    deviceLeaseNeedsRotation = true
                    deviceLeaseWriteEpoch &+= 1
                    let epoch = deviceLeaseWriteEpoch
                    Task {
                        await lease.markRejectedWrite(writeEpoch: epoch)
                    }
                }
                scheduleRelayAssignedActorRotation(clearAssignment: false)
            }
            lastNackDiagnostic = nack.description
            pendingControl.fail(with: ArcaError.relayRejected(nack))
            return
        }
        if let requestId {
            guard let requeue = inFlight.reject(requestId: requestId) else {
                return
            }
            inFlightRequestCount = inFlight.count
            document.requeueOutboundChanges(requeue)
            if let lease = activeDeviceLease {
                deviceLeaseHasRejectedWrite = true
                deviceLeaseAmbiguous = true
                deviceLeaseNeedsRotation = true
                deviceLeaseWriteEpoch &+= 1
                let epoch = deviceLeaseWriteEpoch
                Task {
                    await lease.markRejectedWrite(writeEpoch: epoch)
                }
            }
        } else {
            let requeue = inFlight.takeAll()
            inFlightRequestCount = inFlight.count
            if !requeue.isEmpty {
                document.requeueOutboundChanges(requeue)
                if let lease = activeDeviceLease {
                    deviceLeaseHasRejectedWrite = true
                    deviceLeaseAmbiguous = true
                    deviceLeaseNeedsRotation = true
                    deviceLeaseWriteEpoch &+= 1
                    let epoch = deviceLeaseWriteEpoch
                    Task {
                        await lease.markRejectedWrite(writeEpoch: epoch)
                    }
                }
            }
        }
        pendingQuiescentCheck = false
        lastNackDiagnostic = nack.description
        if nack.code == "TokenExpired" {
            renewTicketBudgetAfterStableConnection()
        }
        if nack.code == "TokenExpired",
           activeConnectionHasDynamicTicketProvider,
           reconnectPolicy.enabled,
           connectionBlueprint != nil,
           !isExplicitlyDisconnected,
           tokenRefreshAttempts < reconnectPolicy.maxTokenRefreshAttempts {
            tokenRefreshAttempts += 1
            handleUnexpectedTransportDrop(reason: "TokenExpired: \(nack.diagnostic)")
            return
        }
        switch ArcaNackClass(code: nack.code) {
        case .transient:
            scheduleRelayAssignedActorRotation(clearAssignment: false)
            scheduleTransientRetry()
        case .terminal:
            lastTerminalNack = nack
            cancelReconnect()
            cancelTransientRetry()
            tearDownSocket(sendClose: false)
            clearPeerPresence()
            scheduleDeviceLeaseRelease(markAmbiguous: true)
            state = .failed(nack.description)
        }
    }

    /// Delay before the resubmission that follows `rejections` consecutive
    /// transient Nacks.
    public nonisolated static func transientRetryDelay(
        afterRejections rejections: Int,
        base: Duration,
        max: Duration
    ) -> Duration {
        var delay = base
        for _ in 0..<rejections {
            if delay >= max { break }
            delay = delay * 2
        }
        return delay < max ? delay : max
    }

    private func scheduleTransientRetry() {
        guard retryTask == nil else { return }
        let delay = Self.transientRetryDelay(
            afterRejections: transientRejections,
            base: transientRetryBaseDelay,
            max: transientRetryMaxDelay
        )
        transientRejections += 1
        retryTask = Task { @MainActor [weak self] in
            do {
                try await Task.sleep(for: delay)
            } catch {
                return
            }
            guard let self else { return }
            self.retryTask = nil
            await self.flushOutboundChanges()
        }
    }

    private func cancelTransientRetry() {
        retryTask?.cancel()
        retryTask = nil
    }

    /// Starts or extends the wait for the end of the word being typed. Returns `false`, holding
    /// nothing, when the commit must be sent now.
    private func holdTypingIfUnfinished(_ patches: [ArcaPatch]) -> Bool {
        guard typingDelivery == .word, case .connected = state, activeCatchUp == nil,
              ArcaTypingDelivery.isUnfinishedTyping(patches) else {
            return false
        }
        let now = ContinuousClock.now
        let deadline = typingHoldDeadline ?? now + ArcaTypingDelivery.maximumWait
        typingHoldDeadline = deadline
        typingHoldTask?.cancel()
        let wakeUp = min(now + ArcaTypingDelivery.pause, deadline)
        // Keeps the session alive until the text is sent, even if the host releases it first.
        typingHoldTask = Task { @MainActor in
            do {
                try await Task.sleep(until: wakeUp, clock: .continuous)
            } catch {
                return
            }
            await self.sendHeldTyping()
        }
        return true
    }

    /// Sends the text held by `ArcaTypingDelivery.word` now; does nothing when no text is held.
    private func sendHeldTyping() async {
        if typingHoldDeadline != nil {
            await flushOutboundChanges()
        }
    }

    private func endTypingHold() {
        typingHoldDeadline = nil
        typingHoldTask?.cancel()
        typingHoldTask = nil
    }

    /// Flushes any pending local outbound changes from `document` to the relay,
    /// splitting batches so every encoded `ChangeBatch` fits within `negotiatedMaxFrameBytes`.
    /// Text held by `ArcaTypingDelivery.word` is sent too.
    public func flushOutboundChanges() async {
        let releasesHeldTyping = typingHoldDeadline != nil
        endTypingHold()
        if releasesHeldTyping, isFlushing {
            await withCheckedContinuation { flushWaiters.append($0) }
        } else {
            await transmitOutboundChanges()
        }
        if let body = presenceAfterTyping {
            presenceAfterTyping = nil
            do {
                try await sendPresence(body)
            } catch {
                Self.logger.error("failed to send held presence: \(String(describing: error), privacy: .public)")
            }
        }
    }

    private func transmitOutboundChanges() async {
        // While catch-up or a transient-Nack backoff is pending, wait before flushing.
        guard !isFlushing, retryTask == nil, activeCatchUp == nil else { return }
        isFlushing = true
        defer {
            isFlushing = false
            let waiters = flushWaiters
            flushWaiters = []
            for waiter in waiters { waiter.resume() }
        }

        let maxBytesLimit = Int(clamping: negotiatedMaxFrameBytes)

        while case .connected = state, activeCatchUp == nil, retryTask == nil, let activeTransport = transport {
            let generation = sessionGeneration
            let pending = document.drainOutboundChanges()
            guard !pending.isEmpty else {
                break
            }

            let reqId = allocateRequestId()
            var chunk: [Data] = []
            var encodedChunkBytes = Data()
            var splitFailureError: Error?
            var singleOversizedByteCount: Int?

            for change in pending {
                let candidateChanges = chunk + [change]
                let candidateFrame = ArcaWireFrame.changeBatch(
                    sessionId: sessionId,
                    documentId: document.documentId,
                    scopeId: document.scopeId,
                    requestId: reqId,
                    changes: candidateChanges
                )
                do {
                    let candidateBytes = try candidateFrame.encode()
                    if candidateBytes.count <= maxBytesLimit {
                        chunk = candidateChanges
                        encodedChunkBytes = candidateBytes
                    } else if chunk.isEmpty {
                        singleOversizedByteCount = candidateBytes.count
                        break
                    } else {
                        break
                    }
                } catch {
                    splitFailureError = error
                    break
                }
            }

            if let splitFailureError {
                pendingQuiescentCheck = false
                document.requeueOutboundChanges(pending)
                requeueInFlightRequests()
                cancelReconnect()
                tearDownSocket(sendClose: true)
                clearPeerPresence()
                state = .failed(splitFailureError.localizedDescription)
                break
            }

            if let oversizedCount = singleOversizedByteCount {
                pendingQuiescentCheck = false
                document.requeueOutboundChanges(pending)
                requeueInFlightRequests()
                cancelReconnect()
                tearDownSocket(sendClose: true)
                clearPeerPresence()
                state = .failed(
                    "LimitExceeded: outbound ChangeBatch exceeds negotiated max_frame_bytes (\(oversizedCount) > \(negotiatedMaxFrameBytes))"
                )
                break
            }

            let unsentTail = Array(pending.dropFirst(chunk.count))
            if !unsentTail.isEmpty {
                document.requeueOutboundChanges(unsentTail)
            }

            if let lease = activeDeviceLease {
                deviceLeaseAmbiguous = true
                deviceLeaseWriteEpoch &+= 1
                let epoch = deviceLeaseWriteEpoch
                let persisted = await lease.markAmbiguousBeforeSend(writeEpoch: epoch)
                if !persisted {
                    document.requeueOutboundChanges(chunk)
                    let failErr = await failClosedOnDeviceLeasePersistenceFailure(
                        lease: lease,
                        context: "ChangeBatch"
                    )
                    pendingQuiescentCheck = false
                    requeueInFlightRequests()
                    cancelReconnect()
                    tearDownSocket(sendClose: true)
                    clearPeerPresence()
                    state = .failed(failErr.localizedDescription)
                    break
                }
                guard self.sessionGeneration == generation,
                      case .connected = self.state,
                      self.transport === activeTransport else {
                    document.requeueOutboundChanges(chunk)
                    break
                }
            }

            inFlight.begin(requestId: reqId, changes: chunk)
            inFlightRequestCount = inFlight.count
            do {
                try await activeTransport.send(encodedChunkBytes)
            } catch {
                guard self.sessionGeneration == generation, self.transport === activeTransport else {
                    break
                }
                if self.reconnectPolicy.enabled && self.connectionBlueprint != nil && !self.isExplicitlyDisconnected {
                    self.handleUnexpectedTransportDrop(reason: error.localizedDescription)
                } else {
                    pendingQuiescentCheck = false
                    requeueInFlightRequests()
                    tearDownSocket(sendClose: false)
                    clearPeerPresence()
                    switch state {
                    case .diverged, .failed:
                        break
                    default:
                        state = .failed(error.localizedDescription)
                    }
                }
                break
            }
        }
    }

    public func sendPresence(_ update: ArcaPresenceUpdate) async throws {
        try await sendPresence(update.encode())
    }

    public func sendPresence(_ body: Data) async throws {
        guard case .connected = state, let activeTransport = transport else {
            return
        }
        guard typingHoldDeadline == nil else {
            presenceAfterTyping = body
            return
        }
        try await activeTransport.send(try encodePresence(body))
    }

    private func encodePresence(_ body: Data) throws -> Data {
        let seq = nextPresenceSequence
        nextPresenceSequence &+= 1
        return try ArcaWireFrame.presenceUpdate(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            sequence: seq,
            body: body
        ).encode()
    }

    private func sendPong(requestId: UInt64?) {
        guard let activeTransport = transport else { return }
        let pong = ArcaWireFrame.pong(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: requestId
        )
        do {
            let encoded = try pong.encode()
            Task {
                do {
                    try await activeTransport.send(encoded)
                } catch {}
            }
        } catch {
            Self.logger.error("failed to encode Pong: \(String(describing: error), privacy: .public)")
        }
    }

    private func allocateRequestId() -> UInt64 {
        let id = nextRequestId
        nextRequestId &+= 1
        return id
    }

    private func startReceiveLoop(transport activeTransport: any ArcaRelayTransport, generation: UInt64) {
        receiveTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                let bytes: Data
                do {
                    bytes = try await activeTransport.receive()
                } catch {
                    if !Task.isCancelled, let self, self.sessionGeneration == generation {
                        self.handleTransportClosed(error: error)
                    }
                    break
                }
                guard let self, self.sessionGeneration == generation else { break }
                await self.receive(bytes)
            }
        }
    }

    private func handleTransportClosed(error: Error) {
        pendingQuiescentCheck = false
        if let catchUp = activeCatchUp {
            activeCatchUp = nil
            let wasConnected: Bool
            if case .connected = state {
                wasConnected = true
            } else {
                wasConnected = false
            }
            if wasConnected && reconnectPolicy.enabled && connectionBlueprint != nil && !isExplicitlyDisconnected {
                catchUp.continuation.resume(
                    throwing: ArcaError.disconnected("WebSocket closed during catch-up: \(error.localizedDescription)")
                )
                handleUnexpectedTransportDrop(reason: error.localizedDescription)
                return
            }
            tearDownSocket(sendClose: false)
            clearPeerPresence()
            cancelTransientRetry()
            requeueInFlightRequests()
            switch state {
            case .failed, .diverged, .reconnecting:
                break
            case .connecting:
                state = .failed("WebSocket closed during catch-up: \(error.localizedDescription)")
            case .connected, .disconnected:
                state = .disconnected
            }
            catchUp.continuation.resume(
                throwing: ArcaError.disconnected("WebSocket closed during catch-up: \(error.localizedDescription)")
            )
            return
        }
        handleUnexpectedTransportDrop(reason: error.localizedDescription)
    }

    /// Decodes and handles one binary message from the relay. A message that
    /// cannot be decoded, or a fanned-out change this replica cannot apply,
    /// means the replica can no longer follow the room: the failure is
    /// counted and logged and the session fails. It is not a relay Nack.
    func receive(_ bytes: Data) async {
        do {
            let frame = try ArcaWireFrame.decode(bytes)
            try await handleInboundFrame(frame)
        } catch {
            let failure = String(describing: error)
            inboundFailureCount += 1
            lastInboundFailure = failure
            Self.logger.error("inbound failure #\(self.inboundFailureCount): \(failure, privacy: .public)")
            pendingQuiescentCheck = false
            cancelReconnect()
            if let catchUp = activeCatchUp {
                activeCatchUp = nil
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                cancelTransientRetry()
                requeueInFlightRequests()
                if case .diverged = state {
                    // Preserve diverged state
                } else {
                    state = .failed("inbound: \(failure)")
                }
                catchUp.continuation.resume(throwing: error)
            } else {
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                cancelTransientRetry()
                requeueInFlightRequests()
                if case .diverged = state {
                    // Preserve diverged state
                } else {
                    state = .failed("inbound: \(failure)")
                }
            }
        }
    }

    func handleInboundFrame(_ frame: ArcaWireFrame) async throws {
        guard frame.documentId == document.documentId,
              frame.scopeId == document.scopeId else {
            let err = ArcaError.invalidIdentifier("DocumentScopeMismatch: Inbound frame document_id or scope_id mismatch")
            if activeCatchUp != nil {
                failActiveCatchUp(error: err)
                return
            }
            pendingQuiescentCheck = false
            cancelReconnect()
            tearDownSocket(sendClose: false)
            clearPeerPresence()
            cancelTransientRetry()
            requeueInFlightRequests()
            if case .diverged = state {
                // Preserve diverged state
            } else {
                state = .failed(String(describing: err))
            }
            throw err
        }

        inboundFrameCounter &+= 1

        if activeCatchUp != nil {
            try await handleCatchUpInboundFrame(frame)
            return
        }

        switch frame.payload {
        case .ack(let durableIds, let existingIds):
            var controlAckContinuation: CheckedContinuation<(durableIds: [ArcaStateHash], existingIds: [ArcaStateHash]), Error>?
            if let requestId = frame.requestId,
               case .ack(let continuation) = pendingControlRequests.removeValue(forKey: requestId) {
                transientRejections = 0
                tokenRefreshAttempts = 0
                appendAckedIds(durableIds)
                appendAckedIds(existingIds)
                controlAckContinuation = continuation
            } else {
                inFlight.acknowledge(requestId: frame.requestId)
                inFlightRequestCount = inFlight.count
                transientRejections = 0
                tokenRefreshAttempts = 0
                appendAckedIds(durableIds)
                appendAckedIds(existingIds)
            }
            if inFlight.count == 0,
               !hasPendingAckControlRequests,
               document.pendingOutboundChangeCount == 0,
               activeCatchUp == nil,
               deviceLeaseCaughtUp,
               !deviceLeaseHasRejectedWrite,
               !localCommitBeforeCatchUp,
               let lease = activeDeviceLease {
                let ackEpoch = deviceLeaseWriteEpoch
                deviceLeaseAmbiguous = false
                await lease.clearAmbiguousOnQuiescence(ifAtMostEpoch: ackEpoch)
                if deviceLeaseWriteEpoch != ackEpoch || deviceLeaseHasRejectedWrite {
                    deviceLeaseAmbiguous = true
                }
            }
            if let controlAckContinuation {
                controlAckContinuation.resume(returning: (durableIds: durableIds, existingIds: existingIds))
            }
            if pendingQuiescentCheck,
               inFlight.count == 0,
               !hasPendingAckControlRequests,
               document.pendingOutboundChangeCount == 0,
               case .connected = state,
               activeCatchUp == nil {
                pendingQuiescentCheck = false
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    do {
                        try await self.catchUp(mode: .auto)
                    } catch {}
                }
            } else if inFlight.count == 0,
                      !hasPendingAckControlRequests,
                      document.pendingOutboundChangeCount == 0,
                      case .connected = state,
                      activeCatchUp == nil,
                      !pendingQuiescentCheck,
                      pendingRelayAssignedActorId != nil,
                      !relayAssignedActorBlocked,
                      installedRelayActorId != pendingRelayAssignedActorId {
                let ackGeneration = sessionGeneration
                await completeRelayAssignedActorOnCatchUp(generation: ackGeneration)
            }

        case .changeBatch(let changes, _):
            try await applyFanoutBatch(changes)

        case .presenceUpdate(let sequence, let body):
            applyPresenceUpdate(from: frame.sessionId, sequence: sequence, body: body)

        case .scopeLineage(let predecessor, let seal, let successorIdMapBytes):
            try handleScopeLineageFrame(
                frame,
                predecessor: predecessor,
                seal: seal,
                successorIdMapBytes: successorIdMapBytes
            )

        case .planReapplyResponse(let planBytes):
            try handlePlanReapplyResponseFrame(frame, planBytes: planBytes)

        case .readResponse(let readStateHash, let viewBytes, _, _, _):
            try handleReadResponseFrame(frame, stateHash: readStateHash, viewBytes: viewBytes)

        case .readStreamStart(let streamStateHash, let totalBytes, let viewSha256, _, _, _):
            try handleReadStreamStartFrame(
                frame,
                stateHash: streamStateHash,
                totalBytes: totalBytes,
                viewSha256: viewSha256
            )

        case .readStreamChunk(let offset, let chunkData, let done):
            try handleReadStreamChunkFrame(frame, offset: offset, data: chunkData, done: done)

        case .successorIdMapResponse(
            let sealedStateHash,
            let successorDocumentId,
            let successorScopeId,
            let mapBytes
        ):
            try handleSuccessorIdMapResponseFrame(
                frame,
                sealedStateHash: sealedStateHash,
                successorDocumentId: successorDocumentId,
                successorScopeId: successorScopeId,
                mapBytes: mapBytes
            )

        case .checkpointResponse(let response):
            try handleCheckpointResponseFrame(frame, response: response)

        case .feedBatch(let entries, let nextCursor, let caughtUp, let batchStateHash, _):
            try await handleFeedBatchFrame(
                frame,
                entries: entries,
                nextCursor: nextCursor,
                caughtUp: caughtUp,
                stateHash: batchStateHash
            )

        case .feedCursorExpired(let prunedThroughCursor, let latestCursor, let expiredStateHash, _):
            try handleFeedCursorExpiredFrame(
                frame,
                prunedThroughCursor: prunedThroughCursor,
                latestCursor: latestCursor,
                stateHash: expiredStateHash
            )

        case .feedUnsubscribe:
            try handleFeedUnsubscribeFrame(frame)

        case .nack(let nack):
            handleNack(nack, requestId: frame.requestId)

        case .ping:
            sendPong(requestId: frame.requestId)

        case .pong:
            break

        case .close:
            if case .connected = state,
               reconnectPolicy.enabled,
               connectionBlueprint != nil,
               !isExplicitlyDisconnected {
                handleUnexpectedTransportDrop(reason: "Relay closed session")
            } else {
                let hadUnackedWork = hasUnackedOutboundWork
                    || deviceLeaseAmbiguous
                    || deviceLeaseHasRejectedWrite
                    || localCommitBeforeCatchUp
                    || deviceLeaseNeedsRotation
                pendingQuiescentCheck = false
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                cancelTransientRetry()
                requeueInFlightRequests()
                scheduleDeviceLeaseRelease(markAmbiguous: hadUnackedWork || !deviceLeaseCaughtUp)
                switch state {
                case .failed, .diverged:
                    break
                case .connecting, .connected, .reconnecting, .disconnected:
                    state = .disconnected
                }
            }

        case .clientHello, .serverHello, .versionSummary, .catchUpBatch, .snapshotStart, .snapshotChunk,
             .clientOpen, .serverOpen, .commandRequest, .commandResponse,
             .readRequest, .patchPush,
             .sealRequest, .lineageRequest, .planReapplyRequest,
             .conditionalChangeBatch, .feedSubscribe,
             .bulkCommandStart, .bulkCommandChunk, .bulkCommandCommit,
             .changeGroupStart, .changeGroupChunk, .changeGroupCommit,
             .checkpointRequest, .sealFromCheckpointRequest, .undoMarkResponse, .successorIdMapRequest,
             .multiFeedSubscribe, .multiFeedBatch, .multiFeedCursorExpired, .multiFeedUnsubscribe:
            break
        }
    }

    private func applyFanoutBatch(_ changes: [Data]) async throws {
        if !changes.isEmpty {
            do {
                _ = try await document.applyRemoteChanges(changes)
            } catch ArcaError.abiError(let detail)
                where detail.subcode == ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE
                    && detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR {
                failUnsupportedStateProfile(detail.message)
                return
            }
        }
        receivedFanoutBatches &+= 1
    }

    private func handleCatchUpInboundFrame(_ frame: ArcaWireFrame) async throws {
        guard let catchUp = activeCatchUp else { return }
        let generation = sessionGeneration

        switch frame.payload {
        case .ping:
            sendPong(requestId: frame.requestId)

        case .pong:
            break

        case .presenceUpdate(let sequence, let body):
            applyPresenceUpdate(from: frame.sessionId, sequence: sequence, body: body)

        case .ack(let durableIds, let existingIds):
            inFlight.acknowledge(requestId: frame.requestId)
            inFlightRequestCount = inFlight.count
            transientRejections = 0
            tokenRefreshAttempts = 0
            appendAckedIds(durableIds)
            appendAckedIds(existingIds)

        case .changeBatch(let changes, _):
            catchUp.bufferedFanout.append(changes)

        case .scopeLineage(let predecessor, let seal, let successorIdMapBytes):
            try handleScopeLineageFrame(
                frame,
                predecessor: predecessor,
                seal: seal,
                successorIdMapBytes: successorIdMapBytes
            )

        case .planReapplyResponse(let planBytes):
            try handlePlanReapplyResponseFrame(frame, planBytes: planBytes)

        case .readResponse(let readStateHash, let viewBytes, _, _, _):
            try handleReadResponseFrame(frame, stateHash: readStateHash, viewBytes: viewBytes)

        case .readStreamStart(let streamStateHash, let totalBytes, let viewSha256, _, _, _):
            try handleReadStreamStartFrame(
                frame,
                stateHash: streamStateHash,
                totalBytes: totalBytes,
                viewSha256: viewSha256
            )

        case .readStreamChunk(let offset, let chunkData, let done):
            try handleReadStreamChunkFrame(frame, offset: offset, data: chunkData, done: done)

        case .successorIdMapResponse(
            let sealedStateHash,
            let successorDocumentId,
            let successorScopeId,
            let mapBytes
        ):
            try handleSuccessorIdMapResponseFrame(
                frame,
                sealedStateHash: sealedStateHash,
                successorDocumentId: successorDocumentId,
                successorScopeId: successorScopeId,
                mapBytes: mapBytes
            )

        case .checkpointResponse(let response):
            try handleCheckpointResponseFrame(frame, response: response)

        case .feedBatch(let entries, let nextCursor, let caughtUp, let batchStateHash, _):
            try await handleFeedBatchFrame(
                frame,
                entries: entries,
                nextCursor: nextCursor,
                caughtUp: caughtUp,
                stateHash: batchStateHash
            )

        case .feedCursorExpired(let prunedThroughCursor, let latestCursor, let expiredStateHash, _):
            try handleFeedCursorExpiredFrame(
                frame,
                prunedThroughCursor: prunedThroughCursor,
                latestCursor: latestCursor,
                stateHash: expiredStateHash
            )

        case .feedUnsubscribe:
            try handleFeedUnsubscribeFrame(frame)

        case .nack(let nack):
            if let requestId = frame.requestId, pendingControlRequests[requestId] != nil {
                handleNack(nack, requestId: requestId)
            } else if frame.requestId == catchUp.requestId || frame.requestId == nil {
                if nack.code == "DocumentSealed" {
                    applyDocumentSealedDiagnostic(nack.diagnostic)
                }
                activeCatchUp = nil
                pendingQuiescentCheck = false
                lastNackDiagnostic = nack.description
                let isTerminal = ArcaNackClass(code: nack.code) == .terminal
                if isTerminal {
                    lastTerminalNack = nack
                }
                cancelTransientRetry()
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                requeueInFlightRequests()
                if case .reconnecting = state, !isTerminal {
                    // Preserve .reconnecting during transient catch-up Nack so the reconnect loop
                    // advances without flickering .failed (M4).
                } else {
                    state = .failed(nack.description)
                }
                catchUp.continuation.resume(throwing: ArcaError.relayRejected(nack))
            } else {
                handleNack(nack, requestId: frame.requestId)
            }

        case .close:
            activeCatchUp = nil
            pendingQuiescentCheck = false
            let wasConnected: Bool
            if case .connected = state {
                wasConnected = true
            } else {
                wasConnected = false
            }
            if wasConnected && reconnectPolicy.enabled && connectionBlueprint != nil && !isExplicitlyDisconnected {
                catchUp.continuation.resume(throwing: ArcaError.disconnected("Relay closed session during catch-up"))
                handleUnexpectedTransportDrop(reason: "Relay closed session during catch-up")
                return
            }
            tearDownSocket(sendClose: false)
            clearPeerPresence()
            cancelTransientRetry()
            requeueInFlightRequests()
            switch state {
            case .failed, .diverged, .reconnecting:
                break
            case .connecting:
                state = .failed("Relay closed session during catch-up")
            case .connected, .disconnected:
                state = .disconnected
            }
            catchUp.continuation.resume(throwing: ArcaError.disconnected("Relay closed session during catch-up"))

        case .snapshotStart(let generation, let snapshotBlobHash, let totalBytes, let stateHash):
            guard frame.requestId == catchUp.requestId,
                  catchUp.snapshotStartInfo == nil,
                  !catchUp.catchUpBatchStarted,
                  totalBytes >= 1 else {
                failActiveCatchUp(error: ArcaError.invalidCbor("Unexpected SnapshotStart frame during catch-up"))
                return
            }
            let maxSnapshotBytes: UInt64 = 64 * 1024 * 1024 // SPEC-002 §15
            guard totalBytes <= maxSnapshotBytes else {
                failActiveCatchUp(
                    error: ArcaError.limitExceeded("SnapshotStart totalBytes exceeds the \(maxSnapshotBytes)-byte snapshot limit"),
                    terminal: true
                )
                return
            }
            catchUp.snapshotStartInfo = (generation, snapshotBlobHash, totalBytes, stateHash)
            catchUp.snapshotOffset = 0
            catchUp.snapshotComplete = false

        case .snapshotChunk(let offset, let chunkData, let done):
            guard frame.requestId == catchUp.requestId,
                  let startInfo = catchUp.snapshotStartInfo,
                  !catchUp.snapshotComplete else {
                failActiveCatchUp(error: ArcaError.invalidCbor("Unexpected SnapshotChunk frame during catch-up"))
                return
            }
            let chunkLen = UInt64(chunkData.count)
            guard offset == catchUp.snapshotOffset,
                  chunkLen <= startInfo.totalBytes - catchUp.snapshotOffset else {
                failActiveCatchUp(error: ArcaError.invalidCbor("SnapshotChunk offset or length out of bounds"))
                return
            }
            if catchUp.snapshotOffset == 0 {
                catchUp.snapshotBuffer.reserveCapacity(Int(startInfo.totalBytes))
            }
            catchUp.snapshotBuffer.append(chunkData)
            catchUp.snapshotOffset += chunkLen
            if done {
                guard catchUp.snapshotOffset == startInfo.totalBytes else {
                    failActiveCatchUp(error: ArcaError.invalidCbor("Final SnapshotChunk did not complete totalBytes"))
                    return
                }
                let actualBlobHash = ArcaWireFrame.computeSnapshotBlobHash(catchUp.snapshotBuffer)
                guard actualBlobHash == startInfo.snapshotBlobHash else {
                    failActiveCatchUp(
                        error: ArcaError.conformanceFailure(
                            "StateHashDiverged: SnapshotBlobHash mismatch: expected \(startInfo.snapshotBlobHash.hex), got \(actualBlobHash.hex)"
                        )
                    )
                    return
                }
                catchUp.snapshotComplete = true
            } else if catchUp.snapshotOffset >= startInfo.totalBytes {
                failActiveCatchUp(error: ArcaError.invalidCbor("SnapshotChunk filled totalBytes without done=true"))
                return
            }

        case .catchUpBatch(let changes, let done, let batchStateHash):
            guard frame.requestId == catchUp.requestId else {
                failActiveCatchUp(error: ArcaError.invalidCbor("CatchUpBatch request_id mismatch during catch-up"))
                return
            }
            if catchUp.snapshotStartInfo != nil && !catchUp.snapshotComplete {
                failActiveCatchUp(error: ArcaError.invalidCbor("CatchUpBatch arrived before SnapshotChunk stream completed"))
                return
            }
            catchUp.catchUpBatchStarted = true
            catchUp.catchUpChanges.append(contentsOf: changes)
            guard done else { return }

            activeCatchUp = nil

            if let startInfo = catchUp.snapshotStartInfo {
                pendingQuiescentCheck = false
                requeueInFlightRequests()
                let localToKeep = catchUp.isResync ? [] : document.drainOutboundChanges()
                do {
                    _ = try await document.replaceFromSnapshot(
                        snapshotBytes: catchUp.snapshotBuffer,
                        tailChanges: catchUp.catchUpChanges,
                        reapplyingLocalChanges: localToKeep,
                        expectedSnapshotStateHash: startInfo.stateHash,
                        expectedTailStateHash: batchStateHash,
                        requireNonDestructive: !catchUp.isResync
                    )
                } catch ArcaError.conformanceFailure(let msg) where msg.hasPrefix("StateHashDiverged") {
                    if !catchUp.isResync && !localToKeep.isEmpty {
                        document.requeueOutboundChanges(localToKeep)
                    }
                    let (localHash, serverHash) = ArcaObservableDocument.extractDivergedHashes(from: msg)
                        ?? (document.stateHash, batchStateHash)
                    enterDivergedState(localStateHash: localHash, serverStateHash: serverHash)
                    catchUp.continuation.resume(throwing: ArcaError.conformanceFailure(msg))
                    return
                } catch ArcaError.abiError(let detail)
                    where detail.subcode == ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE
                        && detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR {
                    if !catchUp.isResync && !localToKeep.isEmpty {
                        document.requeueOutboundChanges(localToKeep)
                    }
                    failUnsupportedStateProfile(detail.message)
                    catchUp.continuation.resume(
                        throwing: ArcaError.conformanceFailure("UnsupportedStateProfile: \(detail.message)")
                    )
                    return
                } catch {
                    if !catchUp.isResync && !localToKeep.isEmpty {
                        document.requeueOutboundChanges(localToKeep)
                    }
                    tearDownSocket(sendClose: false)
                    clearPeerPresence()
                    cancelTransientRetry()
                    if case .reconnecting = state, !shouldAbortReconnect(for: error) {
                        // Preserve .reconnecting during transient catch-up failure (M4).
                    } else {
                        state = .failed(String(describing: error))
                    }
                    catchUp.continuation.resume(throwing: error)
                    return
                }

                guard sessionGeneration == generation, !isExplicitlyDisconnected else {
                    catchUp.continuation.resume(
                        throwing: ArcaError.disconnected("Session disconnected during snapshot catch-up")
                    )
                    return
                }
                catchUp.onSnapshotRestored?()
            } else {
                if catchUp.isResync {
                    let err = ArcaError.invalidCbor("Room resynchronization required SnapshotStart before CatchUpBatch")
                    pendingQuiescentCheck = false
                    tearDownSocket(sendClose: false)
                    clearPeerPresence()
                    cancelTransientRetry()
                    requeueInFlightRequests()
                    state = .failed(String(describing: err))
                    catchUp.continuation.resume(throwing: err)
                    return
                }

                if !catchUp.catchUpChanges.isEmpty {
                    do {
                        _ = try await document.applyRemoteChanges(catchUp.catchUpChanges)
                    } catch ArcaError.abiError(let detail)
                        where detail.subcode == ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE
                            && detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR {
                        failUnsupportedStateProfile(detail.message)
                        catchUp.continuation.resume(
                            throwing: ArcaError.conformanceFailure("UnsupportedStateProfile: \(detail.message)")
                        )
                        return
                    } catch {
                        pendingQuiescentCheck = false
                        tearDownSocket(sendClose: false)
                        clearPeerPresence()
                        cancelTransientRetry()
                        requeueInFlightRequests()
                        if case .reconnecting = state, !shouldAbortReconnect(for: error) {
                            // Preserve .reconnecting during transient catch-up failure (M4).
                        } else {
                            state = .failed(String(describing: error))
                        }
                        catchUp.continuation.resume(throwing: error)
                        return
                    }
                }

                guard sessionGeneration == generation, !isExplicitlyDisconnected else {
                    catchUp.continuation.resume(
                        throwing: ArcaError.disconnected("Session disconnected during catch-up")
                    )
                    return
                }

                let isQuiescent = document.pendingOutboundChangeCount == 0 && inFlight.count == 0
                if isQuiescent {
                    pendingQuiescentCheck = false
                    if document.isStateHashDeferred {
                        do {
                            _ = try await document.resolveStateHash()
                        } catch {
                            pendingQuiescentCheck = false
                            tearDownSocket(sendClose: false)
                            clearPeerPresence()
                            cancelTransientRetry()
                            requeueInFlightRequests()
                            if case .reconnecting = state, !shouldAbortReconnect(for: error) {
                                // Preserve .reconnecting during transient catch-up failure (M4).
                            } else {
                                state = .failed(String(describing: error))
                            }
                            catchUp.continuation.resume(throwing: error)
                            return
                        }
                        guard sessionGeneration == generation, !isExplicitlyDisconnected else {
                            catchUp.continuation.resume(
                                throwing: ArcaError.disconnected("Session disconnected during catch-up")
                            )
                            return
                        }
                    }
                    if document.stateHash != batchStateHash {
                        enterDivergedState(
                            localStateHash: document.stateHash,
                            serverStateHash: batchStateHash
                        )
                        catchUp.continuation.resume(
                            throwing: ArcaError.conformanceFailure(
                                "StateHashDiverged: quiescent local state_hash \(document.stateHash.hex) != CatchUpBatch.stateHash \(batchStateHash.hex)"
                            )
                        )
                        return
                    }
                } else {
                    pendingQuiescentCheck = true
                }
            }

            var finalServerHash = batchStateHash
            if !catchUp.bufferedFanout.isEmpty {
                for fanoutChanges in catchUp.bufferedFanout {
                    do {
                        try await applyFanoutBatch(fanoutChanges)
                    } catch {
                        pendingQuiescentCheck = false
                        tearDownSocket(sendClose: false)
                        clearPeerPresence()
                        cancelTransientRetry()
                        requeueInFlightRequests()
                        if case .reconnecting = state, !shouldAbortReconnect(for: error) {
                            // Preserve .reconnecting during transient catch-up failure (M4).
                        } else {
                            state = .failed(String(describing: error))
                        }
                        catchUp.continuation.resume(throwing: error)
                        return
                    }
                    guard sessionGeneration == generation, !isExplicitlyDisconnected else {
                        catchUp.continuation.resume(
                            throwing: ArcaError.disconnected("Session disconnected while applying buffered fan-out")
                        )
                        return
                    }
                    if case .failed = state {
                        catchUp.continuation.resume(
                            throwing: ArcaError.conformanceFailure("Session failed while applying buffered fan-out")
                        )
                        return
                    }
                }
                if document.pendingOutboundChangeCount == 0 && inFlight.count == 0 {
                    if document.isStateHashDeferred {
                        do {
                            finalServerHash = try await document.resolveStateHash()
                        } catch {
                            pendingQuiescentCheck = false
                            tearDownSocket(sendClose: false)
                            clearPeerPresence()
                            cancelTransientRetry()
                            requeueInFlightRequests()
                            if case .reconnecting = state, !shouldAbortReconnect(for: error) {
                                // Preserve .reconnecting during transient catch-up failure (M4).
                            } else {
                                state = .failed(String(describing: error))
                            }
                            catchUp.continuation.resume(throwing: error)
                            return
                        }
                        guard sessionGeneration == generation, !isExplicitlyDisconnected else {
                            catchUp.continuation.resume(
                                throwing: ArcaError.disconnected("Session disconnected while resolving deferred state hash")
                            )
                            return
                        }
                    } else {
                        finalServerHash = document.stateHash
                    }
                }
            }

            catchUp.continuation.resume(returning: finalServerHash)

        default:
            failActiveCatchUp(error: ArcaError.invalidCbor("Unexpected frame \(frame.frameType) during catch-up"))
        }
    }
}
