import Foundation

/// Async provider returning a fresh compact JWT room ticket for each connect/reconnect attempt (`SPEC-013`).
public typealias ArcaRoomTicketProvider = @Sendable () async throws -> String

/// Provider-agnostic JWT Room Ticket validation and native WebSocket request builder (`SPEC-013`).
/// Never echoes raw JWT token strings in errors or places tokens in URL query parameters.
public enum ArcaRoomTicket {
    public static let wsSubprotocol = "arcanine.v4"
    public static let ticketSubprotocolPrefix = "arcanine.ticket."
    public static let maxTicketBytes = 8192

    /// Validates that `ticket` is a compact 3-segment base64url JWT (1..8192 bytes) with no
    /// whitespace, padding, or control characters. Throws `ArcaError` with code `InvalidRoomTicket`
    /// without echoing the raw token.
    @discardableResult
    public static func validate(_ ticket: String) throws -> String {
        let bytes = Array(ticket.utf8)
        guard !bytes.isEmpty, bytes.count <= maxTicketBytes else {
            throw ArcaError.invalidIdentifier(
                "InvalidRoomTicket: Room ticket must be a compact 3-segment base64url JWT (1..8192 bytes)"
            )
        }
        var dotCount = 0
        var segmentLen = 0
        for byte in bytes {
            if byte == 0x2e { // '.'
                guard segmentLen > 0 else {
                    throw ArcaError.invalidIdentifier(
                        "InvalidRoomTicket: Room ticket contains an empty JWT segment"
                    )
                }
                dotCount += 1
                segmentLen = 0
                if dotCount > 2 {
                    throw ArcaError.invalidIdentifier(
                        "InvalidRoomTicket: Room ticket must have exactly 3 dot-separated JWT segments"
                    )
                }
            } else if (byte >= 0x41 && byte <= 0x5a)
                || (byte >= 0x61 && byte <= 0x7a)
                || (byte >= 0x30 && byte <= 0x39)
                || byte == 0x2d
                || byte == 0x5f
            {
                segmentLen += 1
            } else {
                throw ArcaError.invalidIdentifier(
                    "InvalidRoomTicket: Room ticket contains invalid JWT characters"
                )
            }
        }
        guard dotCount == 2, segmentLen > 0 else {
            throw ArcaError.invalidIdentifier(
                "InvalidRoomTicket: Room ticket must have exactly 3 dot-separated base64url JWT segments"
            )
        }
        return ticket
    }

    /// Builds a `URLRequest` carrying `Sec-WebSocket-Protocol: arcanine.v4` and, when a room
    /// ticket is provided, `Authorization: Bearer <ticket>`.
    public static func makeWebSocketRequest(url: URL, ticket: String?) throws -> URLRequest {
        var request = URLRequest(url: url)
        request.setValue(wsSubprotocol, forHTTPHeaderField: "Sec-WebSocket-Protocol")
        if let ticket {
            let validated = try validate(ticket)
            request.setValue("Bearer \(validated)", forHTTPHeaderField: "Authorization")
        }
        return request
    }

    /// Maps an HTTP 401/403 WebSocket upgrade rejection from `URLSessionWebSocketTask.response`
    /// into a structured `ArcaError` without echoing any credential header.
    public static func mapUpgradeHttpError(response: URLResponse?) -> ArcaError? {
        guard let http = response as? HTTPURLResponse else {
            return nil
        }
        switch http.statusCode {
        case 401:
            return ArcaError.disconnected("Unauthorized: WebSocket upgrade rejected with HTTP 401")
        case 403:
            return ArcaError.disconnected("Forbidden: WebSocket upgrade rejected with HTTP 403")
        default:
            return nil
        }
    }
}

/// Exponential-backoff reconnection and mid-session JWT room ticket refresh policy for
/// `ArcaThinClient` and `ArcaThinDocumentStore`.
public struct ArcaThinReconnectPolicy: Equatable, Sendable {
    public var enabled: Bool
    public var initialDelayNanoseconds: UInt64
    public var maxDelayNanoseconds: UInt64
    public var maxAttempts: Int?
    public var maxTokenRefreshAttempts: Int

    public init(
        enabled: Bool = true,
        initialDelayNanoseconds: UInt64 = 100_000_000,
        maxDelayNanoseconds: UInt64 = 5_000_000_000,
        maxAttempts: Int? = nil,
        maxTokenRefreshAttempts: Int = 3
    ) {
        self.enabled = enabled
        self.initialDelayNanoseconds = initialDelayNanoseconds
        self.maxDelayNanoseconds = maxDelayNanoseconds
        self.maxAttempts = maxAttempts
        self.maxTokenRefreshAttempts = max(0, maxTokenRefreshAttempts)
    }

    /// Default policy: automatic exponential-backoff reconnect (`100ms` -> `5s`, unlimited attempts)
    /// and up to `3` consecutive mid-session `TokenExpired` refreshes when a `ticketProvider` is set.
    public static let `default` = ArcaThinReconnectPolicy(enabled: true)

    /// Disabled policy: no automatic reconnect on unexpected socket close (mid-session `TokenExpired`
    /// Nacks still refresh up to `maxTokenRefreshAttempts` when a `ticketProvider` is configured).
    public static let disabled = ArcaThinReconnectPolicy(enabled: false)

    /// Computes overflow-safe exponential backoff delay `min(maxDelay, initialDelay * 2^(attempt - 1))`.
    public func delayNanoseconds(forAttempt attempt: Int) -> UInt64 {
        guard initialDelayNanoseconds > 0 else {
            return 0
        }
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

/// Pure-Swift (`Foundation`-only) thin client session speaking `sync-protocol-frame@4`
/// tags `14..=25` (`ClientOpen`, `ServerOpen`, `CommandRequest`, `CommandResponse`,
/// `ReadRequest`, `ReadResponse`, `PatchPush`, `SealRequest`, `LineageRequest`,
/// `ScopeLineage`, `PlanReapplyRequest`, `PlanReapplyResponse`) with zero native FFI dependency.
public actor ArcaThinClient {
    public enum ConnectionStatus: Equatable, Sendable {
        case disconnected
        case connecting
        case connected
        case failed(String)
    }

    public struct Snapshot: Equatable, Sendable {
        public let status: ConnectionStatus
        public let actorId: ArcaId?
        public let documentId: ArcaId
        public let scopeId: ArcaId
        public let stateHash: ArcaStateHash?
        public let registryKeys: [ArcaRegistryKey]
        public let canUndo: Bool
        public let canRedo: Bool
        public let peerPresence: [ArcaId: Data]
        public let lineage: ArcaScopeLineage?
        public let refusedCommands: [Data]
        public let reconnectCount: Int
        public let isReconnecting: Bool
        public let reconnectAttempt: Int

        public init(
            status: ConnectionStatus,
            actorId: ArcaId?,
            documentId: ArcaId,
            scopeId: ArcaId,
            stateHash: ArcaStateHash?,
            registryKeys: [ArcaRegistryKey],
            canUndo: Bool,
            canRedo: Bool,
            peerPresence: [ArcaId: Data],
            lineage: ArcaScopeLineage? = nil,
            refusedCommands: [Data] = [],
            reconnectCount: Int = 0,
            isReconnecting: Bool = false,
            reconnectAttempt: Int = 0
        ) {
            self.status = status
            self.actorId = actorId
            self.documentId = documentId
            self.scopeId = scopeId
            self.stateHash = stateHash
            self.registryKeys = registryKeys
            self.canUndo = canUndo
            self.canRedo = canRedo
            self.peerPresence = peerPresence
            self.lineage = lineage
            self.refusedCommands = refusedCommands
            self.reconnectCount = reconnectCount
            self.isReconnecting = isReconnecting
            self.reconnectAttempt = reconnectAttempt
        }
    }

    public struct CommandOutcome: Equatable, Sendable {
        public let changeId: ArcaStateHash?
        public let stateHash: ArcaStateHash
        public let patchesCbor: Data
        public let patches: [ArcaPatch]
        public let createdCbor: Data
        public let created: [ArcaCreatedIdentity]
        public let canUndo: Bool
        public let canRedo: Bool

        public init(
            changeId: ArcaStateHash?,
            stateHash: ArcaStateHash,
            patchesCbor: Data,
            patches: [ArcaPatch],
            createdCbor: Data,
            created: [ArcaCreatedIdentity],
            canUndo: Bool,
            canRedo: Bool
        ) {
            self.changeId = changeId
            self.stateHash = stateHash
            self.patchesCbor = patchesCbor
            self.patches = patches
            self.createdCbor = createdCbor
            self.created = created
            self.canUndo = canUndo
            self.canRedo = canRedo
        }
    }

    public struct ReadOutcome: Equatable, Sendable {
        public let stateHash: ArcaStateHash
        public let viewBytes: Data

        public init(stateHash: ArcaStateHash, viewBytes: Data) {
            self.stateHash = stateHash
            self.viewBytes = viewBytes
        }
    }

    public enum PatchEventSource: String, Equatable, Sendable {
        case local
        case undo
        case redo
        case remote
    }

    public struct PatchEvent: Equatable, Sendable {
        public let source: PatchEventSource
        public let originActorId: ArcaId
        public let changeIds: [ArcaStateHash]
        public let stateHash: ArcaStateHash
        public let patchesCbor: Data
        public let patches: [ArcaPatch]

        public init(
            source: PatchEventSource,
            originActorId: ArcaId,
            changeIds: [ArcaStateHash],
            stateHash: ArcaStateHash,
            patchesCbor: Data,
            patches: [ArcaPatch]
        ) {
            self.source = source
            self.originActorId = originActorId
            self.changeIds = changeIds
            self.stateHash = stateHash
            self.patchesCbor = patchesCbor
            self.patches = patches
        }
    }

    private enum CommandSource {
        case local
        case undo
        case redo
        case closeUndoGroup
    }

    private enum PendingRequest {
        case command(
            source: CommandSource,
            refusedCommandCandidate: Data?,
            continuation: CheckedContinuation<CommandOutcome, Error>
        )
        case read(isRegistryKeys: Bool, continuation: CheckedContinuation<ReadOutcome, Error>)
        case lineage(continuation: CheckedContinuation<ArcaScopeLineage, Error>)
        case planReapply(continuation: CheckedContinuation<(plan: ArcaSuccessorReapplyPlan, planBytes: Data), Error>)

        func fail(with error: Error) {
            switch self {
            case .command(_, _, let continuation):
                continuation.resume(throwing: error)
            case .read(_, let continuation):
                continuation.resume(throwing: error)
            case .lineage(let continuation):
                continuation.resume(throwing: error)
            case .planReapply(let continuation):
                continuation.resume(throwing: error)
            }
        }
    }

    public let documentId: ArcaId
    public let scopeId: ArcaId
    public let reconnectPolicy: ArcaThinReconnectPolicy

    private let maxFrameBytes: UInt64
    private let presenceEnabled: Bool
    private let sessionConfiguration: URLSessionConfiguration
    private let ticketProvider: ArcaRoomTicketProvider?
    private let sleepFunction: @Sendable (UInt64) async throws -> Void

    private var lastURL: URL?
    private var lastExplicitTicket: String?

    private var status: ConnectionStatus = .disconnected
    private var actorId: ArcaId?
    private var stateHash: ArcaStateHash?
    private var registryKeys: [ArcaRegistryKey] = []
    private var canUndo: Bool = false
    private var canRedo: Bool = false
    private var peerPresence: [ArcaId: Data] = [:]
    private var peerPresenceSequences: [ArcaId: UInt64] = [:]
    private var lineage: ArcaScopeLineage?
    private var refusedCommandList: [Data] = []
    private var reconnectCount: Int = 0
    private var isReconnecting: Bool = false
    private var reconnectAttempt: Int = 0
    private var tokenRefreshAttempts: Int = 0
    private var isRefreshingToken: Bool = false
    private var isExplicitlyDisconnected: Bool = false

    private var urlSession: URLSession?
    private var webSocketTask: URLSessionWebSocketTask?
    private var receiveTask: Task<Void, Never>?
    private var reconnectTask: Task<Void, Never>?
    private var activeReconnectLoopToken: UInt64?
    private var nextReconnectLoopToken: UInt64 = 1
    private var connectionGeneration: UInt64 = 0
    private var nextRequestId: UInt64 = 1
    private var nextPresenceSequence: UInt64 = 1
    private var pendingRequests: [UInt64: PendingRequest] = [:]

    private var nextStreamId: UInt64 = 1
    private var patchContinuations: [UInt64: AsyncStream<PatchEvent>.Continuation] = [:]
    private var nextSnapshotStreamId: UInt64 = 1
    private var snapshotContinuations: [UInt64: AsyncStream<Snapshot>.Continuation] = [:]

    public init(
        documentId: ArcaId,
        scopeId: ArcaId,
        maxFrameBytes: UInt64 = ArcaWireFrame.defaultMaxFrameBytes,
        presence: Bool = true,
        sessionConfiguration: URLSessionConfiguration = .ephemeral,
        ticketProvider: ArcaRoomTicketProvider? = nil,
        reconnectPolicy: ArcaThinReconnectPolicy = .disabled,
        sleep: (@Sendable (UInt64) async throws -> Void)? = nil
    ) {
        self.documentId = documentId
        self.scopeId = scopeId
        self.maxFrameBytes = maxFrameBytes
        self.presenceEnabled = presence
        self.sessionConfiguration = sessionConfiguration
        self.ticketProvider = ticketProvider
        self.reconnectPolicy = reconnectPolicy
        self.sleepFunction = sleep ?? { try await Task.sleep(nanoseconds: $0) }
    }

    deinit {
        reconnectTask?.cancel()
        receiveTask?.cancel()
        webSocketTask?.cancel(with: .normalClosure, reason: nil)
        urlSession?.invalidateAndCancel()
        let leftover = Array(pendingRequests.values)
        pendingRequests.removeAll()
        for pending in leftover {
            pending.fail(with: ArcaError.disconnected("ArcaThinClient deallocated"))
        }
        for continuation in patchContinuations.values {
            continuation.finish()
        }
        for continuation in snapshotContinuations.values {
            continuation.finish()
        }
    }

    public func snapshot() -> Snapshot {
        Snapshot(
            status: status,
            actorId: actorId,
            documentId: documentId,
            scopeId: scopeId,
            stateHash: stateHash,
            registryKeys: registryKeys,
            canUndo: canUndo,
            canRedo: canRedo,
            peerPresence: peerPresence,
            lineage: lineage,
            refusedCommands: refusedCommandList,
            reconnectCount: reconnectCount,
            isReconnecting: isReconnecting,
            reconnectAttempt: reconnectAttempt
        )
    }

    public func snapshotEvents() -> AsyncStream<Snapshot> {
        let streamId = nextSnapshotStreamId
        nextSnapshotStreamId &+= 1
        let initial = snapshot()
        return AsyncStream { continuation in
            snapshotContinuations[streamId] = continuation
            continuation.yield(initial)
            continuation.onTermination = { [weak self] _ in
                Task {
                    await self?.removeSnapshotContinuation(streamId)
                }
            }
        }
    }

    private func removeSnapshotContinuation(_ streamId: UInt64) {
        snapshotContinuations.removeValue(forKey: streamId)
    }

    public func patchEvents() -> AsyncStream<PatchEvent> {
        let streamId = nextStreamId
        nextStreamId &+= 1
        return AsyncStream { continuation in
            patchContinuations[streamId] = continuation
            continuation.onTermination = { [weak self] _ in
                Task {
                    await self?.removePatchContinuation(streamId)
                }
            }
        }
    }

    private func removePatchContinuation(_ streamId: UInt64) {
        patchContinuations.removeValue(forKey: streamId)
    }

    public func connect(url: URL, ticket: String? = nil) async throws -> Snapshot {
        cancelReconnect()
        tearDownSession(
            finalStatus: .disconnected,
            pendingError: .disconnected("Thin client reconnecting"),
            emitSnapshotUpdate: false
        )
        lastURL = url
        lastExplicitTicket = ticket
        isExplicitlyDisconnected = false

        connectionGeneration &+= 1
        let generation = connectionGeneration

        status = .connecting
        actorId = nil
        canUndo = false
        canRedo = false
        peerPresence = [:]
        peerPresenceSequences = [:]
        lineage = nil
        isReconnecting = false
        reconnectAttempt = 0
        tokenRefreshAttempts = 0
        isRefreshingToken = false
        emitSnapshot()

        return try await performOpenAndHandshake(
            url: url,
            explicitTicket: ticket,
            generation: generation,
            isReconnect: false,
            suppressFailureStateUpdate: false
        )
    }

    /// Proactively rotates the room ticket and reconnects before TTL expiry.
    /// Tears down the current socket, fails any in-flight requests cleanly with
    /// `ArcaError.disconnected` so non-idempotent commands are never double-submitted,
    /// invokes `ticketProvider` (or uses the explicit replacement `ticket`), completes
    /// `ClientOpen`/`ServerOpen`, and increments `reconnectCount`.
    public func refreshAndReconnect(ticket: String? = nil) async throws -> Snapshot {
        guard let url = lastURL else {
            throw ArcaError.conformanceFailure(
                "InvalidState: Cannot call refreshAndReconnect() before connect(url:)"
            )
        }
        if let explicit = ticket {
            lastExplicitTicket = explicit
        } else if ticketProvider != nil {
            lastExplicitTicket = nil
        }
        let effectiveExplicitTicket = lastExplicitTicket

        cancelReconnect()
        isExplicitlyDisconnected = false
        tearDownSocketOnly(
            sendClose: true,
            pendingError: .disconnected("Thin client reconnecting with refreshed room ticket")
        )
        let generation = connectionGeneration

        status = .connecting
        isReconnecting = true
        reconnectAttempt = 1
        isRefreshingToken = true
        tokenRefreshAttempts = 0
        emitSnapshot()

        return try await performOpenAndHandshake(
            url: url,
            explicitTicket: effectiveExplicitTicket,
            generation: generation,
            isReconnect: true,
            suppressFailureStateUpdate: false
        )
    }

    public func disconnect() async {
        isExplicitlyDisconnected = true
        cancelReconnect()
        tokenRefreshAttempts = 0
        isRefreshingToken = false
        if status == .connected, let task = webSocketTask, let sessionId = actorId {
            let closeFrame = ArcaWireFrame.close(
                sessionId: sessionId,
                documentId: documentId,
                scopeId: scopeId
            )
            do {
                let encoded = try closeFrame.encode()
                task.send(.data(encoded)) { _ in }
            } catch {
                // Proceed directly to session teardown if Close frame encoding fails.
            }
        }
        tearDownSession(
            finalStatus: .disconnected,
            pendingError: .disconnected("Thin client disconnected before receiving response")
        )
    }

    public func executeHostCommandBytes(
        _ commandBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let candidateBytes = Data(commandBytes)
        let frame = ArcaWireFrame.commandExecute(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            commandBytes: candidateBytes,
            undoable: undoable,
            undoGroup: undoGroup
        )
        return try await sendCommandFrame(
            requestId: requestId,
            frame: frame,
            source: .local,
            refusedCommandCandidate: candidateBytes,
            task: task
        )
    }

    public func executeStep(
        _ step: ArcaHostStepCommand,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        try await executeHostCommandBytes(
            try ArcaHostCommandCodec.encodeStep(step),
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    public func executeTransaction(
        _ steps: [ArcaHostStepCommand],
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        try await executeHostCommandBytes(
            try ArcaHostCommandCodec.encodeTransaction(steps),
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    public func undo() async throws -> CommandOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.commandUndo(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        return try await sendCommandFrame(requestId: requestId, frame: frame, source: .undo, task: task)
    }

    public func redo() async throws -> CommandOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.commandRedo(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        return try await sendCommandFrame(requestId: requestId, frame: frame, source: .redo, task: task)
    }

    public func closeUndoGroup() async throws -> CommandOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.commandCloseUndoGroup(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        return try await sendCommandFrame(requestId: requestId, frame: frame, source: .closeUndoGroup, task: task)
    }

    public func clearRefusedCommands() {
        guard !refusedCommandList.isEmpty else { return }
        refusedCommandList.removeAll()
        emitSnapshot()
    }

    public func sealDocument(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId
    ) async throws -> ArcaScopeLineage {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.sealRequest(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId
        )
        return try await sendLineageFrame(requestId: requestId, frame: frame, task: task)
    }

    public func queryLineage() async throws -> ArcaScopeLineage {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.lineageRequest(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        return try await sendLineageFrame(requestId: requestId, frame: frame, task: task)
    }

    public func planRefusedCommandsReapplication(
        commands: [Data]? = nil
    ) async throws -> (plan: ArcaSuccessorReapplyPlan, planBytes: Data) {
        let (sessionId, task) = try requireConnectedSession()
        let sourceCommands = (commands ?? refusedCommandList).map { Data($0) }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.planReapplyCommands(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            commands: sourceCommands
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .planReapply(continuation: continuation)
            task.send(.data(encoded)) { [weak self] error in
                if let error {
                    Task {
                        await self?.failPendingRequest(
                            requestId: requestId,
                            error: .disconnected("WebSocket send failed: \(error.localizedDescription)")
                        )
                    }
                }
            }
        }
    }

    public func executeReapplyPlan(
        _ planBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.commandExecuteReapplyPlan(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            planBytes: Data(planBytes),
            undoable: undoable,
            undoGroup: undoGroup
        )
        return try await sendCommandFrame(
            requestId: requestId,
            frame: frame,
            source: .local,
            refusedCommandCandidate: nil,
            task: task
        )
    }

    public func executeReapplyPlan(
        _ plan: ArcaSuccessorReapplyPlan,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        try await executeReapplyPlan(
            try ArcaReapplyPlanCodec.encodePlan(plan),
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    public func readBytes(_ queryBytes: Data) async throws -> ReadOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.readQuery(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            queryBytes: queryBytes
        )
        return try await sendReadFrame(requestId: requestId, frame: frame, isRegistryKeys: false, task: task)
    }

    public func readQuery(_ query: ArcaReadQuery) async throws -> ReadOutcome {
        let encoded = try ArcaReadCodec.encodeQuery(query)
        return try await readBytes(encoded)
    }

    public func readComponent(_ componentId: ArcaId) async throws -> ArcaComponentView {
        let outcome = try await readQuery(.component(componentId))
        return try ArcaReadCodec.decodeComponentView(outcome.viewBytes)
    }

    public func readChildren(_ target: ArcaPlacementTarget) async throws -> [ArcaId] {
        let outcome = try await readQuery(.children(target))
        return try ArcaReadCodec.decodeChildren(outcome.viewBytes)
    }

    public func readText(_ textId: ArcaId) async throws -> ArcaTextView {
        let outcome = try await readQuery(.text(textId))
        return try ArcaReadCodec.decodeTextView(outcome.viewBytes)
    }

    public func readCommentIds() async throws -> [ArcaId] {
        let outcome = try await readQuery(.commentIds)
        return try ArcaReadCodec.decodeCommentIds(outcome.viewBytes)
    }

    public func readComment(_ commentId: ArcaId) async throws -> ArcaCommentView {
        let outcome = try await readQuery(.comment(commentId))
        return try ArcaReadCodec.decodeCommentView(outcome.viewBytes)
    }

    public func readRootTexts() async throws -> [ArcaId] {
        let outcome = try await readQuery(.rootTexts)
        return try ArcaReadCodec.decodeRootTexts(outcome.viewBytes)
    }

    public func rootChildren() async throws -> [ArcaId] {
        try await readChildren(.scopeRoot)
    }

    public func resolveReference(
        componentId: ArcaId,
        field: String
    ) async throws -> ArcaReferenceResolutionView? {
        guard (1...64).contains(field.utf8.count) else {
            throw ArcaError.invalidCbor("InvalidArgument: resolve-reference field-name must be 1 to 64 UTF-8 bytes")
        }
        let outcome = try await readQuery(.resolveReference(componentId: componentId, field: field))
        return try ArcaReadCodec.decodeReferenceResolution(outcome.viewBytes)
    }

    public func effectiveRegistry() async throws -> [ArcaEffectiveRegistryEntryView] {
        let outcome = try await readQuery(.effectiveRegistry)
        return try ArcaReadCodec.decodeEffectiveRegistry(outcome.viewBytes)
    }

    public func readRegistryKeys() async throws -> [ArcaRegistryKey] {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.readRegistryKeys(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        let outcome = try await sendReadFrame(requestId: requestId, frame: frame, isRegistryKeys: true, task: task)
        return try ArcaHostCommandCodec.decodeRegistryKeys(outcome.viewBytes)
    }

    public func publishPresence(_ body: Data) async throws {
        let (sessionId, task) = try requireConnectedSession()
        let sequence = nextPresenceSequence
        nextPresenceSequence &+= 1
        let frame = ArcaWireFrame.presenceUpdate(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            sequence: sequence,
            body: body
        )
        let encoded = try frame.encode()
        do {
            try await task.send(.data(encoded))
        } catch {
            throw ArcaError.disconnected("Failed to send PresenceUpdate: \(error.localizedDescription)")
        }
    }

    public func ping() async throws {
        let (sessionId, task) = try requireConnectedSession()
        let frame = ArcaWireFrame.ping(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: allocateRequestId()
        )
        let encoded = try frame.encode()
        do {
            try await task.send(.data(encoded))
        } catch {
            throw ArcaError.disconnected("Failed to send Ping: \(error.localizedDescription)")
        }
    }

    // MARK: - Internal Session & Framing Helpers

    private func requireConnectedSession() throws -> (ArcaId, URLSessionWebSocketTask) {
        guard status == .connected, let sessionId = actorId, let task = webSocketTask else {
            throw ArcaError.disconnected("Thin client is not connected")
        }
        return (sessionId, task)
    }

    private func allocateRequestId() -> UInt64 {
        let id = nextRequestId
        nextRequestId &+= 1
        return id
    }

    private func sendCommandFrame(
        requestId: UInt64,
        frame: ArcaWireFrame,
        source: CommandSource,
        refusedCommandCandidate: Data? = nil,
        task: URLSessionWebSocketTask
    ) async throws -> CommandOutcome {
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .command(
                source: source,
                refusedCommandCandidate: refusedCommandCandidate,
                continuation: continuation
            )
            task.send(.data(encoded)) { [weak self] error in
                if let error {
                    Task {
                        await self?.failPendingRequest(
                            requestId: requestId,
                            error: .disconnected("WebSocket send failed: \(error.localizedDescription)")
                        )
                    }
                }
            }
        }
    }

    private func sendLineageFrame(
        requestId: UInt64,
        frame: ArcaWireFrame,
        task: URLSessionWebSocketTask
    ) async throws -> ArcaScopeLineage {
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .lineage(continuation: continuation)
            task.send(.data(encoded)) { [weak self] error in
                if let error {
                    Task {
                        await self?.failPendingRequest(
                            requestId: requestId,
                            error: .disconnected("WebSocket send failed: \(error.localizedDescription)")
                        )
                    }
                }
            }
        }
    }

    private func sendReadFrame(
        requestId: UInt64,
        frame: ArcaWireFrame,
        isRegistryKeys: Bool,
        task: URLSessionWebSocketTask
    ) async throws -> ReadOutcome {
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .read(isRegistryKeys: isRegistryKeys, continuation: continuation)
            task.send(.data(encoded)) { [weak self] error in
                if let error {
                    Task {
                        await self?.failPendingRequest(
                            requestId: requestId,
                            error: .disconnected("WebSocket send failed: \(error.localizedDescription)")
                        )
                    }
                }
            }
        }
    }

    private func failPendingRequest(requestId: UInt64, error: ArcaError) {
        if let pending = pendingRequests.removeValue(forKey: requestId) {
            pending.fail(with: error)
        }
    }

    private var hasDynamicTicketProvider: Bool {
        lastExplicitTicket == nil && ticketProvider != nil
    }

    private func allocateReconnectLoopToken() -> UInt64 {
        let token = nextReconnectLoopToken
        nextReconnectLoopToken &+= 1
        return token
    }

    private func cancelReconnect() {
        activeReconnectLoopToken = nil
        reconnectTask?.cancel()
        reconnectTask = nil
    }

    private static let terminalReconnectErrorCodes: Set<String> = [
        "Forbidden",
        "Unauthorized",
        "DocumentSealed",
        "InvalidRoomTicket",
        "UnsupportedVersion",
        "UnsupportedArtifactVersion",
        "UnsupportedStateProfile",
        "ComponentRegistryMismatch",
        "RegistryMismatch",
        "InvalidFrame",
        "InvalidCbor",
        "DocumentScopeMismatch",
        "SessionMismatch",
        "SlowConsumer",
        "LimitExceeded",
        "UnexpectedFrame",
        "ProtocolError",
        "RelayHandshakeFailed",
        "StateHashDiverged",
    ]

    private enum ReconnectFailureDisposition {
        case retry
        case terminal
    }

    private func consumeReconnectFailureDisposition(for error: Error) -> ReconnectFailureDisposition {
        if let arcaError = error as? ArcaError {
            switch arcaError {
            case .relayRejected(let nack):
                if ArcaNackClass(code: nack.code) == .transient {
                    return .retry
                }
                if nack.code == "TokenExpired" {
                    if hasDynamicTicketProvider && tokenRefreshAttempts < reconnectPolicy.maxTokenRefreshAttempts {
                        tokenRefreshAttempts += 1
                        return .retry
                    }
                    return .terminal
                }
                return .terminal
            case .runtimeDisposed, .abiVersionMismatch, .abiLayoutMismatch,
                 .definitionKeyConflict, .unsupportedComponentVersion:
                return .terminal
            default:
                let code = arcaError.code
                if Self.terminalReconnectErrorCodes.contains(code) {
                    return .terminal
                }
                if code == "TokenExpired" {
                    if hasDynamicTicketProvider && tokenRefreshAttempts < reconnectPolicy.maxTokenRefreshAttempts {
                        tokenRefreshAttempts += 1
                        return .retry
                    }
                    return .terminal
                }
                return .retry
            }
        }
        return .retry
    }

    private func performOpenAndHandshake(
        url: URL,
        explicitTicket: String?,
        generation: UInt64,
        isReconnect: Bool,
        suppressFailureStateUpdate: Bool
    ) async throws -> Snapshot {
        let request: URLRequest
        do {
            let resolvedTicket: String?
            if let explicitTicket {
                resolvedTicket = explicitTicket
            } else if let provider = ticketProvider {
                resolvedTicket = try await provider()
            } else {
                resolvedTicket = nil
            }
            guard connectionGeneration == generation else {
                throw ArcaError.disconnected("Thin client disconnected while resolving room ticket")
            }
            request = try ArcaRoomTicket.makeWebSocketRequest(url: url, ticket: resolvedTicket)
        } catch {
            if connectionGeneration != generation || isExplicitlyDisconnected {
                throw ArcaError.disconnected("Thin client disconnected before ServerOpen handshake")
            }
            let mappedError: Error = (error is ArcaError)
                ? error
                : ArcaError.disconnected("Room ticket resolution failed: \(error.localizedDescription)")
            if !suppressFailureStateUpdate {
                tearDownSession(
                    finalStatus: .failed(String(describing: mappedError)),
                    pendingError: .disconnected("Room ticket resolution failed")
                )
            }
            throw mappedError
        }

        let session = URLSession(configuration: sessionConfiguration)
        let task = session.webSocketTask(with: request)
        let cappedMax = maxFrameBytes > UInt64(Int.max) ? Int.max : Int(maxFrameBytes)
        task.maximumMessageSize = max(cappedMax, 1024)
        self.urlSession = session
        self.webSocketTask = task
        task.resume()

        let openRequestId = allocateRequestId()
        let clientOpen = ArcaWireFrame.clientOpen(
            documentId: documentId,
            scopeId: scopeId,
            requestId: openRequestId,
            maxFrameBytes: maxFrameBytes,
            presence: presenceEnabled
        )

        do {
            try await task.send(.data(try clientOpen.encode()))
            guard connectionGeneration == generation, webSocketTask === task else {
                if webSocketTask !== task {
                    task.cancel(with: .normalClosure, reason: nil)
                }
                if urlSession !== session {
                    session.invalidateAndCancel()
                }
                throw ArcaError.disconnected("Thin client disconnected before ServerOpen handshake")
            }

            let firstMessage = try await task.receive()
            guard connectionGeneration == generation, webSocketTask === task else {
                if webSocketTask !== task {
                    task.cancel(with: .normalClosure, reason: nil)
                }
                if urlSession !== session {
                    session.invalidateAndCancel()
                }
                throw ArcaError.disconnected("Thin client disconnected before ServerOpen handshake")
            }

            guard case .data(let responseBytes) = firstMessage else {
                throw ArcaError.invalidCbor("RelayHandshakeFailed: Relay returned non-binary WebSocket message during ServerOpen handshake")
            }

            let responseFrame = try ArcaWireFrame.decode(responseBytes)
            if case .nack(let nack) = responseFrame.payload {
                if nack.code == "DocumentSealed" {
                    _ = applyDocumentSealedDiagnostic(nack.diagnostic)
                }
                throw ArcaError.relayRejected(nack)
            }
            guard case .serverOpen(_, _, let serverStateHash, let registryKeysBytes) = responseFrame.payload else {
                throw ArcaError.invalidCbor("RelayHandshakeFailed: Expected ServerOpen frame, got \(responseFrame.frameType)")
            }
            guard responseFrame.documentId == documentId,
                  responseFrame.scopeId == scopeId,
                  responseFrame.requestId == openRequestId,
                  responseFrame.sessionId != .zero else {
                throw ArcaError.invalidCbor("RelayHandshakeFailed: ServerOpen headers do not match ClientOpen request")
            }

            let decodedKeys = try ArcaHostCommandCodec.decodeRegistryKeys(registryKeysBytes)
            self.status = .connected
            self.actorId = responseFrame.sessionId
            self.stateHash = serverStateHash
            self.registryKeys = decodedKeys
            self.canUndo = false
            self.canRedo = false
            self.isReconnecting = false
            self.reconnectAttempt = 0
            self.isRefreshingToken = false
            if isReconnect {
                self.reconnectCount += 1
            }
            if suppressFailureStateUpdate {
                self.activeReconnectLoopToken = nil
                self.reconnectTask = nil
            }
            emitSnapshot()
            startReceiveLoop(task: task, generation: generation)
            return snapshot()
        } catch {
            if connectionGeneration != generation || isExplicitlyDisconnected {
                if webSocketTask !== task {
                    task.cancel(with: .normalClosure, reason: nil)
                }
                if urlSession !== session {
                    session.invalidateAndCancel()
                }
                throw ArcaError.disconnected("Thin client disconnected before ServerOpen handshake")
            }
            let mappedError: Error
            if error is ArcaError {
                mappedError = error
            } else if let httpAuthError = ArcaRoomTicket.mapUpgradeHttpError(response: task.response) {
                mappedError = httpAuthError
            } else {
                mappedError = ArcaError.disconnected("WebSocket handshake failed: \(error.localizedDescription)")
            }
            if suppressFailureStateUpdate {
                if webSocketTask === task {
                    webSocketTask = nil
                }
                task.cancel(with: .normalClosure, reason: nil)
                if urlSession === session {
                    urlSession = nil
                }
                session.invalidateAndCancel()
            } else {
                tearDownSession(
                    finalStatus: .failed(String(describing: mappedError)),
                    pendingError: .disconnected("WebSocket handshake failed")
                )
            }
            throw mappedError
        }
    }

    private func tearDownSocketOnly(sendClose: Bool, pendingError: ArcaError) {
        if sendClose, status == .connected, let task = webSocketTask, let sessionId = actorId {
            let closeFrame = ArcaWireFrame.close(
                sessionId: sessionId,
                documentId: documentId,
                scopeId: scopeId
            )
            do {
                let encoded = try closeFrame.encode()
                task.send(.data(encoded)) { _ in }
            } catch {
                // Proceed directly to socket teardown if Close frame encoding fails.
            }
        }
        connectionGeneration &+= 1
        receiveTask?.cancel()
        receiveTask = nil
        if let task = webSocketTask {
            task.cancel(with: .normalClosure, reason: nil)
        }
        webSocketTask = nil
        urlSession?.invalidateAndCancel()
        urlSession = nil
        actorId = nil
        canUndo = false
        canRedo = false
        peerPresence.removeAll()
        peerPresenceSequences.removeAll()
        nextPresenceSequence = 1

        let pending = Array(pendingRequests.values)
        pendingRequests.removeAll()
        for item in pending {
            item.fail(with: pendingError)
        }
    }

    private func tearDownSession(
        finalStatus: ConnectionStatus,
        pendingError: ArcaError,
        emitSnapshotUpdate: Bool = true
    ) {
        cancelReconnect()
        connectionGeneration &+= 1
        receiveTask?.cancel()
        receiveTask = nil
        if let task = webSocketTask {
            task.cancel(with: .normalClosure, reason: nil)
        }
        webSocketTask = nil
        urlSession?.invalidateAndCancel()
        urlSession = nil
        status = finalStatus
        if case .disconnected = finalStatus {
            actorId = nil
        }
        canUndo = false
        canRedo = false
        isReconnecting = false
        reconnectAttempt = 0
        isRefreshingToken = false
        peerPresence.removeAll()
        peerPresenceSequences.removeAll()
        nextPresenceSequence = 1

        let pending = Array(pendingRequests.values)
        pendingRequests.removeAll()
        for item in pending {
            item.fail(with: pendingError)
        }
        if emitSnapshotUpdate {
            emitSnapshot()
        }
    }

    private func handleUnexpectedDrop(reason: String, pendingError: ArcaError) {
        guard !isExplicitlyDisconnected else { return }
        if case .failed = status { return }
        guard reconnectTask == nil else { return }

        tearDownSocketOnly(sendClose: false, pendingError: pendingError)

        guard reconnectPolicy.enabled, lastURL != nil else {
            status = .disconnected
            isReconnecting = false
            reconnectAttempt = 0
            isRefreshingToken = false
            emitSnapshot()
            return
        }

        if let maxAttempts = reconnectPolicy.maxAttempts, maxAttempts <= 0 {
            status = .failed("Disconnected: reconnect attempts exhausted (0): \(reason)")
            isReconnecting = false
            reconnectAttempt = 0
            isRefreshingToken = false
            emitSnapshot()
            return
        }

        let loopToken = allocateReconnectLoopToken()
        activeReconnectLoopToken = loopToken
        status = .connecting
        isReconnecting = true
        reconnectAttempt = 1
        emitSnapshot()

        spawnBackoffReconnectLoop(
            loopToken: loopToken,
            startingAttempt: 1,
            allowOnlyTokenExpiredRetries: false
        )
    }

    private func handleTokenExpiredNack(_ nack: ArcaWireNack, matchingPending: PendingRequest?) {
        let rejected = ArcaError.relayRejected(nack)
        let canRefresh = hasDynamicTicketProvider
            && lastURL != nil
            && !isRefreshingToken
            && !isExplicitlyDisconnected
            && tokenRefreshAttempts < reconnectPolicy.maxTokenRefreshAttempts

        guard canRefresh else {
            tearDownSession(
                finalStatus: .failed(nack.description),
                pendingError: .disconnected("Session terminated by relay Nack: \(nack.description)")
            )
            matchingPending?.fail(with: rejected)
            return
        }

        tokenRefreshAttempts += 1
        cancelReconnect()
        let loopToken = allocateReconnectLoopToken()
        activeReconnectLoopToken = loopToken
        isRefreshingToken = true
        isReconnecting = true
        reconnectAttempt = tokenRefreshAttempts
        tearDownSocketOnly(
            sendClose: false,
            pendingError: .disconnected("Thin client reconnecting after TokenExpired")
        )
        status = .connecting
        emitSnapshot()
        matchingPending?.fail(with: rejected)

        let sleepFn = self.sleepFunction
        reconnectTask = Task { [weak self] in
            guard !Task.isCancelled else { return }
            guard let initialOutcome = await self?.attemptTokenRefreshReconnect(loopToken: loopToken) else {
                return
            }
            switch initialOutcome {
            case .connected, .stop:
                return
            case .retryWithBackoff(let allowOnlyTokenExpiredRetries):
                await Self.driveBackoffLoop(
                    client: { [weak self] in self },
                    sleepFn: sleepFn,
                    loopToken: loopToken,
                    startingAttempt: 1,
                    allowOnlyTokenExpiredRetries: allowOnlyTokenExpiredRetries
                )
            }
        }
    }

    private enum TokenRefreshAttemptOutcome: Sendable {
        case connected
        case stop
        case retryWithBackoff(allowOnlyTokenExpiredRetries: Bool)
    }

    private enum BackoffPreparation: Sendable {
        case sleep(UInt64)
        case stop
    }

    private enum ScheduledAttemptOutcome: Sendable {
        case connected
        case retry
        case stop
    }

    private func spawnBackoffReconnectLoop(
        loopToken: UInt64,
        startingAttempt: Int,
        allowOnlyTokenExpiredRetries: Bool
    ) {
        let sleepFn = self.sleepFunction
        reconnectTask = Task { [weak self] in
            await Self.driveBackoffLoop(
                client: { [weak self] in self },
                sleepFn: sleepFn,
                loopToken: loopToken,
                startingAttempt: startingAttempt,
                allowOnlyTokenExpiredRetries: allowOnlyTokenExpiredRetries
            )
        }
    }

    private static func driveBackoffLoop(
        client clientProvider: @escaping @Sendable () -> ArcaThinClient?,
        sleepFn: @escaping @Sendable (UInt64) async throws -> Void,
        loopToken: UInt64,
        startingAttempt: Int,
        allowOnlyTokenExpiredRetries: Bool
    ) async {
        var attempt = startingAttempt
        while !Task.isCancelled {
            guard let step = await clientProvider()?.prepareBackoffStep(
                loopToken: loopToken,
                attempt: attempt,
                startingAttempt: startingAttempt,
                allowOnlyTokenExpiredRetries: allowOnlyTokenExpiredRetries
            ) else {
                return
            }
            switch step {
            case .stop:
                return
            case .sleep(let delayNs):
                do {
                    try await sleepFn(delayNs)
                } catch {
                    if !Task.isCancelled {
                        await clientProvider()?.handleReconnectSleepFailure(loopToken: loopToken, error: error)
                    }
                    return
                }
            }
            guard !Task.isCancelled else { return }
            guard let outcome = await clientProvider()?.attemptScheduledReconnect(
                loopToken: loopToken,
                allowOnlyTokenExpiredRetries: allowOnlyTokenExpiredRetries
            ) else {
                return
            }
            switch outcome {
            case .connected, .stop:
                return
            case .retry:
                attempt += 1
            }
        }
    }

    private func attemptTokenRefreshReconnect(loopToken: UInt64) async -> TokenRefreshAttemptOutcome {
        guard !Task.isCancelled,
              !isExplicitlyDisconnected,
              activeReconnectLoopToken == loopToken,
              let url = lastURL else {
            return .stop
        }
        connectionGeneration &+= 1
        let attemptGeneration = connectionGeneration
        do {
            _ = try await performOpenAndHandshake(
                url: url,
                explicitTicket: lastExplicitTicket,
                generation: attemptGeneration,
                isReconnect: true,
                suppressFailureStateUpdate: true
            )
            return .connected
        } catch {
            guard !Task.isCancelled,
                  !isExplicitlyDisconnected,
                  activeReconnectLoopToken == loopToken else {
                return .stop
            }
            isRefreshingToken = false
            let disposition = consumeReconnectFailureDisposition(for: error)
            let isTokenExpiredError = (error as? ArcaError)?.code == "TokenExpired"
            if disposition == .retry && (reconnectPolicy.enabled || isTokenExpiredError) {
                return .retryWithBackoff(allowOnlyTokenExpiredRetries: !reconnectPolicy.enabled)
            }
            activeReconnectLoopToken = nil
            reconnectTask = nil
            isReconnecting = false
            reconnectAttempt = 0
            status = .failed(String(describing: error))
            emitSnapshot()
            return .stop
        }
    }

    private func prepareBackoffStep(
        loopToken: UInt64,
        attempt: Int,
        startingAttempt: Int,
        allowOnlyTokenExpiredRetries: Bool
    ) -> BackoffPreparation {
        guard !isExplicitlyDisconnected, activeReconnectLoopToken == loopToken else {
            return .stop
        }
        if !allowOnlyTokenExpiredRetries,
           let maxAttempts = reconnectPolicy.maxAttempts,
           attempt > maxAttempts {
            activeReconnectLoopToken = nil
            reconnectTask = nil
            isReconnecting = false
            reconnectAttempt = 0
            isRefreshingToken = false
            status = .failed("Disconnected: reconnect attempts exhausted after \(maxAttempts) attempts")
            emitSnapshot()
            return .stop
        }
        let displayAttempt = allowOnlyTokenExpiredRetries ? tokenRefreshAttempts : attempt
        if attempt > startingAttempt || status != .connecting || !isReconnecting || reconnectAttempt != displayAttempt {
            status = .connecting
            isReconnecting = true
            reconnectAttempt = displayAttempt
            emitSnapshot()
        }
        return .sleep(reconnectPolicy.delayNanoseconds(forAttempt: attempt))
    }

    private func handleReconnectSleepFailure(loopToken: UInt64, error: Error) {
        guard !isExplicitlyDisconnected, activeReconnectLoopToken == loopToken else {
            return
        }
        activeReconnectLoopToken = nil
        reconnectTask = nil
        isReconnecting = false
        reconnectAttempt = 0
        isRefreshingToken = false
        status = .failed("Reconnect sleep interrupted: \(error.localizedDescription)")
        emitSnapshot()
    }

    private func attemptScheduledReconnect(
        loopToken: UInt64,
        allowOnlyTokenExpiredRetries: Bool
    ) async -> ScheduledAttemptOutcome {
        guard !Task.isCancelled,
              !isExplicitlyDisconnected,
              activeReconnectLoopToken == loopToken,
              let url = lastURL else {
            return .stop
        }
        connectionGeneration &+= 1
        let attemptGeneration = connectionGeneration
        do {
            _ = try await performOpenAndHandshake(
                url: url,
                explicitTicket: lastExplicitTicket,
                generation: attemptGeneration,
                isReconnect: true,
                suppressFailureStateUpdate: true
            )
            return .connected
        } catch {
            guard !Task.isCancelled,
                  !isExplicitlyDisconnected,
                  activeReconnectLoopToken == loopToken else {
                return .stop
            }
            let disposition = consumeReconnectFailureDisposition(for: error)
            let isTokenExpiredError = (error as? ArcaError)?.code == "TokenExpired"
            if disposition == .terminal || (allowOnlyTokenExpiredRetries && !isTokenExpiredError) {
                activeReconnectLoopToken = nil
                reconnectTask = nil
                isReconnecting = false
                reconnectAttempt = 0
                isRefreshingToken = false
                status = .failed(String(describing: error))
                emitSnapshot()
                return .stop
            }
            return .retry
        }
    }

    private func startReceiveLoop(task: URLSessionWebSocketTask, generation: UInt64) {
        receiveTask = Task { [weak self] in
            while !Task.isCancelled {
                let message: URLSessionWebSocketTask.Message
                do {
                    message = try await task.receive()
                } catch {
                    await self?.handleTransportClosed(generation: generation, error: error)
                    break
                }
                guard let self else { break }
                guard case .data(let bytes) = message else {
                    continue
                }
                await self.handleInboundBytes(bytes, generation: generation)
            }
        }
    }

    private func handleTransportClosed(generation: UInt64, error: Error) {
        guard connectionGeneration == generation else { return }
        guard !isExplicitlyDisconnected else { return }
        if status == .connected && reconnectPolicy.enabled && lastURL != nil {
            let reason = "WebSocket closed before receiving response: \(error.localizedDescription)"
            handleUnexpectedDrop(reason: reason, pendingError: .disconnected(reason))
            return
        }
        let nextStatus: ConnectionStatus
        if case .failed = status {
            nextStatus = status
        } else {
            nextStatus = .disconnected
        }
        tearDownSession(
            finalStatus: nextStatus,
            pendingError: .disconnected("WebSocket closed before receiving response: \(error.localizedDescription)")
        )
    }

    private func handleInboundBytes(_ bytes: Data, generation: UInt64) {
        guard connectionGeneration == generation else { return }
        let frame: ArcaWireFrame
        do {
            frame = try ArcaWireFrame.decode(bytes)
        } catch {
            tearDownSession(
                finalStatus: .failed("Inbound decode failure: \(error)"),
                pendingError: .disconnected("Session failed due to malformed inbound frame")
            )
            return
        }

        guard frame.documentId == documentId, frame.scopeId == scopeId else {
            tearDownSession(
                finalStatus: .failed("Inbound frame document_id or scope_id mismatch"),
                pendingError: .disconnected("Inbound frame document_id or scope_id mismatch")
            )
            return
        }

        switch frame.payload {
        case .commandResponse(let changeId, let newStateHash, let patchesCbor, let createdCbor, let newCanUndo, let newCanRedo):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound response session_id mismatch"),
                    pendingError: .disconnected("Inbound response session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .command(let cmdSource, _, let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            do {
                let patches = try ArcaCborCodec.decodePatchListV1(patchesCbor)
                let created = try ArcaHostCommandCodec.decodeCreatedIdentities(createdCbor)
                self.tokenRefreshAttempts = 0
                self.stateHash = newStateHash
                self.canUndo = newCanUndo
                self.canRedo = newCanRedo
                emitSnapshot()
                if patches.contains(where: { if case .registryChanged = $0 { return true } else { return false } }) {
                    Task { [weak self] in
                        await self?.refreshRegistryKeys(generation: generation)
                    }
                }
                let outcome = CommandOutcome(
                    changeId: changeId,
                    stateHash: newStateHash,
                    patchesCbor: patchesCbor,
                    patches: patches,
                    createdCbor: createdCbor,
                    created: created,
                    canUndo: newCanUndo,
                    canRedo: newCanRedo
                )
                if let changeId, let originActor = self.actorId, cmdSource != .closeUndoGroup {
                    let eventSource: PatchEventSource
                    switch cmdSource {
                    case .local, .closeUndoGroup:
                        eventSource = .local
                    case .undo:
                        eventSource = .undo
                    case .redo:
                        eventSource = .redo
                    }
                    emitPatchEvent(
                        PatchEvent(
                            source: eventSource,
                            originActorId: originActor,
                            changeIds: [changeId],
                            stateHash: newStateHash,
                            patchesCbor: patchesCbor,
                            patches: patches
                        )
                    )
                }
                continuation.resume(returning: outcome)
            } catch {
                continuation.resume(throwing: error)
                tearDownSession(
                    finalStatus: .failed("Invalid CommandResponse payload: \(error)"),
                    pendingError: .disconnected("Session failed due to invalid CommandResponse")
                )
            }

        case .readResponse(let newStateHash, let viewBytes):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound response session_id mismatch"),
                    pendingError: .disconnected("Inbound response session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .read(let isRegistryKeys, let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            do {
                let stateHashChanged = self.stateHash != newStateHash
                if isRegistryKeys {
                    self.registryKeys = try ArcaHostCommandCodec.decodeRegistryKeys(viewBytes)
                }
                self.tokenRefreshAttempts = 0
                self.stateHash = newStateHash
                if isRegistryKeys || stateHashChanged {
                    emitSnapshot()
                }
                continuation.resume(returning: ReadOutcome(stateHash: newStateHash, viewBytes: viewBytes))
            } catch {
                continuation.resume(throwing: error)
                tearDownSession(
                    finalStatus: .failed("Invalid ReadResponse payload: \(error)"),
                    pendingError: .disconnected("Session failed due to invalid ReadResponse")
                )
            }

        case .patchPush(let changeIds, let newStateHash, let patchesCbor):
            do {
                let patches = try ArcaCborCodec.decodePatchListV1(patchesCbor)
                self.stateHash = newStateHash
                emitSnapshot()
                if patches.contains(where: { if case .registryChanged = $0 { return true } else { return false } }) {
                    Task { [weak self] in
                        await self?.refreshRegistryKeys(generation: generation)
                    }
                }
                emitPatchEvent(
                    PatchEvent(
                        source: .remote,
                        originActorId: frame.sessionId,
                        changeIds: changeIds,
                        stateHash: newStateHash,
                        patchesCbor: patchesCbor,
                        patches: patches
                    )
                )
            } catch {
                tearDownSession(
                    finalStatus: .failed("Invalid PatchPush payload: \(error)"),
                    pendingError: .disconnected("Session failed due to invalid PatchPush")
                )
            }

        case .scopeLineage(let predecessor, let seal):
            let nextLineage = ArcaScopeLineage(predecessor: predecessor, seal: seal)
            guard let requestId = frame.requestId else {
                self.lineage = nextLineage
                emitSnapshot()
                return
            }
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound ScopeLineage response session_id mismatch"),
                    pendingError: .disconnected("Inbound ScopeLineage response session_id mismatch")
                )
                return
            }
            guard case .lineage(let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            self.tokenRefreshAttempts = 0
            self.lineage = nextLineage
            emitSnapshot()
            continuation.resume(returning: nextLineage)

        case .planReapplyResponse(let planBytes):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound PlanReapplyResponse session_id mismatch"),
                    pendingError: .disconnected("Inbound PlanReapplyResponse session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .planReapply(let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            do {
                let normalizedBytes = Data(planBytes)
                let decodedPlan = try ArcaReapplyPlanCodec.decodePlan(normalizedBytes)
                self.tokenRefreshAttempts = 0
                continuation.resume(returning: (plan: decodedPlan, planBytes: normalizedBytes))
            } catch {
                continuation.resume(throwing: error)
                tearDownSession(
                    finalStatus: .failed("Invalid PlanReapplyResponse payload: \(error)"),
                    pendingError: .disconnected("Session failed due to invalid PlanReapplyResponse")
                )
            }

        case .nack(let nack):
            let rejected = ArcaError.relayRejected(nack)
            var mutatedState = false
            if nack.code == "DocumentSealed" {
                mutatedState = applyDocumentSealedDiagnostic(nack.diagnostic)
            }
            var matchingPending: PendingRequest? = nil
            if let requestId = frame.requestId,
               let pending = pendingRequests.removeValue(forKey: requestId) {
                matchingPending = pending
                if case .command(_, let candidate?, _) = pending,
                   nack.code == "LimitExceeded" || nack.code == "DocumentSealed" {
                    refusedCommandList.append(Data(candidate))
                    mutatedState = true
                }
            }
            if nack.code == "TokenExpired" {
                handleTokenExpiredNack(nack, matchingPending: matchingPending)
                return
            }
            if let matchingPending {
                if mutatedState {
                    emitSnapshot()
                }
                matchingPending.fail(with: rejected)
                return
            }
            tearDownSession(
                finalStatus: .failed(nack.description),
                pendingError: .disconnected("Session terminated by relay Nack: \(nack.description)")
            )

        case .presenceUpdate(let sequence, let body):
            let previous = peerPresenceSequences[frame.sessionId] ?? 0
            if sequence > previous {
                peerPresenceSequences[frame.sessionId] = sequence
                peerPresence[frame.sessionId] = body
                emitSnapshot()
            }

        case .ping:
            if status == .connected, let task = webSocketTask, let sessionId = actorId {
                let pong = ArcaWireFrame.pong(
                    sessionId: sessionId,
                    documentId: documentId,
                    scopeId: scopeId,
                    requestId: frame.requestId
                )
                do {
                    let encoded = try pong.encode()
                    task.send(.data(encoded)) { _ in }
                } catch {
                    tearDownSession(
                        finalStatus: .failed("Failed to encode Pong frame: \(error)"),
                        pendingError: .disconnected("Session failed while encoding Pong")
                    )
                }
            }

        case .close:
            if status == .connected && reconnectPolicy.enabled && lastURL != nil && !isExplicitlyDisconnected {
                handleUnexpectedDrop(
                    reason: "Relay closed thin client session",
                    pendingError: .disconnected("Relay closed thin client session")
                )
                return
            }
            let nextStatus: ConnectionStatus
            if case .failed = status {
                nextStatus = status
            } else {
                nextStatus = .disconnected
            }
            tearDownSession(
                finalStatus: nextStatus,
                pendingError: .disconnected("Relay closed thin client session")
            )

        case .clientHello, .serverHello, .versionSummary, .catchUpBatch, .changeBatch,
             .snapshotStart, .snapshotChunk, .ack, .pong,
             .clientOpen, .serverOpen, .commandRequest, .readRequest,
             .sealRequest, .lineageRequest, .planReapplyRequest:
            break
        }
    }

    private func applyDocumentSealedDiagnostic(_ diagnostic: String) -> Bool {
        guard let parsed = ArcaDocumentSealedDiagnostic.parse(diagnostic) else {
            return false
        }
        if let existingSeal = lineage?.seal,
           existingSeal.successorDocumentId == parsed.successorDocumentId,
           existingSeal.successorScopeId == parsed.successorScopeId,
           !existingSeal.sealedHeads.isEmpty {
            return false
        }
        let nextSeal = ArcaDocumentSeal(
            successorDocumentId: parsed.successorDocumentId,
            successorScopeId: parsed.successorScopeId,
            sealedStateHash: parsed.sealedStateHash ?? stateHash ?? .zero,
            sealedHeads: lineage?.seal?.sealedHeads ?? []
        )
        let nextLineage = ArcaScopeLineage(
            predecessor: lineage?.predecessor,
            seal: nextSeal
        )
        guard lineage != nextLineage else {
            return false
        }
        lineage = nextLineage
        return true
    }

    private func refreshRegistryKeys(generation: UInt64) async {
        guard connectionGeneration == generation else { return }
        do {
            _ = try await readRegistryKeys()
        } catch {
            guard connectionGeneration == generation else { return }
            if case ArcaError.disconnected = error {
                return
            }
            tearDownSession(
                finalStatus: .failed("Registry refresh failed: \(error)"),
                pendingError: .disconnected("Session failed during registry refresh")
            )
        }
    }

    private func emitSnapshot() {
        let current = snapshot()
        for continuation in snapshotContinuations.values {
            continuation.yield(current)
        }
    }

    private func emitPatchEvent(_ event: PatchEvent) {
        for continuation in patchContinuations.values {
            continuation.yield(event)
        }
    }
}
