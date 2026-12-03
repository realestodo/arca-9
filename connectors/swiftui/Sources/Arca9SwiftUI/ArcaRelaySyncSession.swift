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

    public private(set) var state: ArcaRelayConnectionState = .disconnected {
        didSet {
            guard oldValue != state else { return }
            let next = state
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

    static let logger = Logger(subsystem: "dev.arca9.swiftui", category: "relay-session")

    private enum PendingControlRequest {
        case lineage(CheckedContinuation<ArcaScopeLineage, Error>)
        case planReapply(CheckedContinuation<(plan: ArcaSuccessorReapplyPlan, planBytes: Data), Error>)

        func fail(with error: Error) {
            switch self {
            case .lineage(let continuation):
                continuation.resume(throwing: error)
            case .planReapply(let continuation):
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
    private var peerPresenceSequences: [ArcaId: UInt64] = [:]
    @ObservationIgnored
    private var pendingQuiescentCheck: Bool = false
    @ObservationIgnored
    private var pendingControlRequests: [UInt64: PendingControlRequest] = [:]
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
    public init(
        sessionId: ArcaId,
        document: ArcaObservableDocument,
        transientRetryBaseDelay: Duration = .milliseconds(100),
        transientRetryMaxDelay: Duration = .seconds(5),
        maxFrameBytes: UInt64 = ArcaWireFrame.defaultMaxFrameBytes,
        maxAckedChangeIds: Int = 1024,
        reconnectPolicy: ArcaReconnectPolicy = .default,
        ticketProvider: ArcaRoomTicketProvider? = nil
    ) {
        let effectiveMaxBytes = maxFrameBytes > 0 ? maxFrameBytes : ArcaWireFrame.defaultMaxFrameBytes
        self.sessionId = sessionId
        self.document = document
        self.reconnectPolicy = reconnectPolicy
        self.defaultTicketProvider = ticketProvider
        self.activeConnectionHasDynamicTicketProvider = (ticketProvider != nil)
        self.transientRetryBaseDelay = transientRetryBaseDelay
        self.transientRetryMaxDelay = transientRetryMaxDelay
        self.localMaxFrameBytes = effectiveMaxBytes
        self.negotiatedMaxFrameBytes = effectiveMaxBytes
        self.maxAckedChangeIds = max(0, maxAckedChangeIds)
        self.outboundObserverId = document.addOutboundObserver { [weak self] _ in
            guard let self else { return }
            Task { @MainActor [weak self] in
                await self?.flushOutboundChanges()
            }
        }
    }

    deinit {
        reconnectTask?.cancel()
        heartbeatTask?.cancel()
        receiveTask?.cancel()
        retryTask?.cancel()
        transport?.close()
        if let observerId = outboundObserverId {
            let doc = document
            Task { @MainActor in
                doc.removeOutboundObserver(observerId)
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
    public func connect(url: URL, ticket: String? = nil) async throws {
        let blueprint = makeURLTransportBlueprint(url: url, ticket: ticket)
        try await connectInternal(blueprint: blueprint)
    }

    /// Connects using a caller-supplied transport factory retained for automatic reconnect
    /// under `reconnectPolicy`.
    public func connect(
        transportFactory: @escaping @Sendable () async throws -> any ArcaRelayTransport
    ) async throws {
        let blueprint = ConnectionBlueprint(
            resolveTicket: nil,
            makeTransport: { _ in try await transportFactory() },
            hasDynamicTicketProvider: defaultTicketProvider != nil
        )
        try await connectInternal(blueprint: blueprint)
    }

    private func connectInternal(blueprint: ConnectionBlueprint) async throws {
        disconnect()
        isExplicitlyDisconnected = false
        connectionBlueprint = blueprint
        activeConnectionHasDynamicTicketProvider = blueprint.hasDynamicTicketProvider
        _ = try await performConnectAndSync(
            blueprint: blueprint,
            forceSnapshotResync: false,
            onSnapshotRestored: nil,
            preserveReconnectingState: false
        )
    }

    /// Connects over a single-shot transport without retaining a reconnect factory.
    public func connect(transport singleTransport: any ArcaRelayTransport) async throws {
        disconnect()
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
        let syncedServerHash = try await runCatchUpExchange(
            transport: activeTransport,
            mode: mode,
            isResync: false,
            onSnapshotRestored: nil
        )
        state = .connected(serverStateHash: syncedServerHash)
        await flushOutboundChanges()
    }

    /// Recovers from a terminal relay refusal (ADR-0022 rule B-5) by draining local unacknowledged
    /// outbound changes without resubmitting them, reconnecting with `VersionSummary(mode: .snapshot)`,
    /// and restoring the room's canonical state.
    public func resynchronizeFromRoom(url: URL, ticket: String? = nil) async throws -> ArcaResyncOutcome {
        disconnect()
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

    private func performConnectAndSync(
        blueprint: ConnectionBlueprint,
        forceSnapshotResync: Bool,
        onSnapshotRestored: (() -> Void)?,
        preserveReconnectingState: Bool
    ) async throws -> ArcaStateHash {
        let connectGeneration = sessionGeneration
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

        let activeTransport: any ArcaRelayTransport
        do {
            activeTransport = try await blueprint.makeTransport(resolvedTicket)
        } catch {
            if sessionGeneration == connectGeneration && !isExplicitlyDisconnected {
                clearPeerPresence()
                if !preserveReconnectingState {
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
        let clientHello = ArcaWireFrame.clientHello(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            officialRegistry: officialRegistry,
            stateProfiles: stateProfiles,
            requestId: helloReqId,
            maxFrameBytes: localMaxFrameBytes
        )
        let helloBytes = try clientHello.encode()
        do {
            try await activeTransport.send(helloBytes)
        } catch {
            if sessionGeneration == generation && self.transport === activeTransport {
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                if !preserveReconnectingState {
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
                state = .failed(String(describing: error))
            }
            throw error
        }

        if case .serverHello(let serverMaxBytes, _, _, _, _, _) = decodedHello.payload {
            negotiatedMaxFrameBytes = max(1, min(localMaxFrameBytes, serverMaxBytes))
        } else {
            negotiatedMaxFrameBytes = localMaxFrameBytes
        }

        inboundFrameCounter &+= 1
        startReceiveLoop(transport: activeTransport, generation: generation)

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

        state = .connected(serverStateHash: finalServerHash)
        startHeartbeatLoop(transport: activeTransport, generation: generation)
        await flushOutboundChanges()
        return finalServerHash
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
        case .serverHello(_, _, _, let stateHash, _, _):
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
        let previous = peerPresenceSequences[peerSessionId] ?? 0
        guard sequence > previous else { return }
        peerPresenceSequences[peerSessionId] = sequence
        peerPresence[peerSessionId] = body
    }

    public func disconnect() {
        isExplicitlyDisconnected = true
        tokenRefreshAttempts = 0
        cancelReconnect()
        cancelHeartbeat()
        if let catchUp = activeCatchUp {
            activeCatchUp = nil
            catchUp.continuation.resume(throwing: ArcaError.disconnected("Session disconnected during catch-up"))
        }
        pendingQuiescentCheck = false
        tearDownSocket(sendClose: true)
        clearPeerPresence()
        cancelTransientRetry()
        requeueInFlightRequests()
        state = .disconnected
    }

    private func cancelHeartbeat() {
        heartbeatTask?.cancel()
        heartbeatTask = nil
    }

    private func cancelReconnect() {
        reconnectTask?.cancel()
        reconnectTask = nil
    }

    private func tearDownSocket(sendClose: Bool) {
        sessionGeneration &+= 1
        receiveTask?.cancel()
        receiveTask = nil
        cancelHeartbeat()
        rejectAllPendingControlRequests(
            error: ArcaError.disconnected("Relay sync session closed before receiving response")
        )
        if let activeTransport = transport {
            transport = nil
            if sendClose, let urlTransport = activeTransport as? URLSessionRelayTransport {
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
            } else {
                activeTransport.close()
            }
        }
    }

    private func enterDivergedState(localStateHash: ArcaStateHash, serverStateHash: ArcaStateHash) {
        pendingQuiescentCheck = false
        cancelReconnect()
        cancelTransientRetry()
        tearDownSocket(sendClose: true)
        clearPeerPresence()
        requeueInFlightRequests()
        state = .diverged(localStateHash: localStateHash, serverStateHash: serverStateHash)
    }

    private func failActiveCatchUp(error: Error) {
        guard let catchUp = activeCatchUp else { return }
        activeCatchUp = nil
        pendingQuiescentCheck = false
        cancelTransientRetry()
        tearDownSocket(sendClose: false)
        clearPeerPresence()
        requeueInFlightRequests()
        switch state {
        case .diverged, .reconnecting:
            break
        default:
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

    private func handleUnexpectedTransportDrop(reason: String) {
        guard !isExplicitlyDisconnected else { return }
        switch state {
        case .failed, .diverged:
            return
        case .disconnected, .connecting, .connected, .reconnecting:
            break
        }
        guard reconnectTask == nil else { return }

        pendingQuiescentCheck = false
        cancelTransientRetry()
        tearDownSocket(sendClose: false)
        clearPeerPresence()
        requeueInFlightRequests()

        guard reconnectPolicy.enabled, connectionBlueprint != nil else {
            state = .disconnected
            return
        }

        if let maxAttempts = reconnectPolicy.maxAttempts, maxAttempts <= 0 {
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
            seal: nextSeal
        )
    }

    private func handleScopeLineageFrame(
        _ frame: ArcaWireFrame,
        predecessor: ArcaPredecessorLink?,
        seal: ArcaDocumentSeal?
    ) throws {
        let nextLineage = ArcaScopeLineage(predecessor: predecessor, seal: seal)
        guard let requestId = frame.requestId else {
            self.lineage = nextLineage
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
        } else {
            let requeue = inFlight.takeAll()
            inFlightRequestCount = inFlight.count
            if !requeue.isEmpty {
                document.requeueOutboundChanges(requeue)
            }
        }
        pendingQuiescentCheck = false
        lastNackDiagnostic = nack.description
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
            scheduleTransientRetry()
        case .terminal:
            lastTerminalNack = nack
            cancelReconnect()
            cancelTransientRetry()
            tearDownSocket(sendClose: false)
            clearPeerPresence()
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

    /// Flushes any pending local outbound changes from `document` to the relay,
    /// splitting batches so every encoded `ChangeBatch` fits within `negotiatedMaxFrameBytes`.
    public func flushOutboundChanges() async {
        // While catch-up or a transient-Nack backoff is pending, wait before flushing.
        guard !isFlushing, retryTask == nil, activeCatchUp == nil else { return }
        isFlushing = true
        defer { isFlushing = false }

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

    public func sendPresence(_ body: Data) async throws {
        guard case .connected = state, let activeTransport = transport else {
            return
        }
        let seq = nextPresenceSequence
        nextPresenceSequence &+= 1
        let frame = ArcaWireFrame.presenceUpdate(
            sessionId: sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            sequence: seq,
            body: body
        )
        try await activeTransport.send(try frame.encode())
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
            inFlight.acknowledge(requestId: frame.requestId)
            inFlightRequestCount = inFlight.count
            transientRejections = 0
            tokenRefreshAttempts = 0
            appendAckedIds(durableIds)
            appendAckedIds(existingIds)
            if pendingQuiescentCheck,
               inFlight.count == 0,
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
            }

        case .changeBatch(let changes):
            try await applyFanoutBatch(changes)

        case .presenceUpdate(let sequence, let body):
            applyPresenceUpdate(from: frame.sessionId, sequence: sequence, body: body)

        case .scopeLineage(let predecessor, let seal):
            try handleScopeLineageFrame(frame, predecessor: predecessor, seal: seal)

        case .planReapplyResponse(let planBytes):
            try handlePlanReapplyResponseFrame(frame, planBytes: planBytes)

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
                pendingQuiescentCheck = false
                tearDownSocket(sendClose: false)
                clearPeerPresence()
                cancelTransientRetry()
                requeueInFlightRequests()
                switch state {
                case .failed, .diverged:
                    break
                case .connecting, .connected, .reconnecting, .disconnected:
                    state = .disconnected
                }
            }

        case .clientHello, .serverHello, .versionSummary, .catchUpBatch, .snapshotStart, .snapshotChunk,
             .clientOpen, .serverOpen, .commandRequest, .commandResponse,
             .readRequest, .readResponse, .patchPush,
             .sealRequest, .lineageRequest, .planReapplyRequest:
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

        case .changeBatch(let changes):
            catchUp.bufferedFanout.append(changes)

        case .scopeLineage(let predecessor, let seal):
            try handleScopeLineageFrame(frame, predecessor: predecessor, seal: seal)

        case .planReapplyResponse(let planBytes):
            try handlePlanReapplyResponseFrame(frame, planBytes: planBytes)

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
                  !catchUp.catchUpBatchStarted else {
                failActiveCatchUp(error: ArcaError.invalidCbor("Unexpected SnapshotStart frame during catch-up"))
                return
            }
            catchUp.snapshotStartInfo = (generation, snapshotBlobHash, totalBytes, stateHash)
            catchUp.snapshotBuffer = Data()
            catchUp.snapshotBuffer.reserveCapacity(Int(clamping: totalBytes))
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
                    finalServerHash = document.stateHash
                }
            }

            catchUp.continuation.resume(returning: finalServerHash)

        default:
            failActiveCatchUp(error: ArcaError.invalidCbor("Unexpected frame \(frame.frameType) during catch-up"))
        }
    }
}
