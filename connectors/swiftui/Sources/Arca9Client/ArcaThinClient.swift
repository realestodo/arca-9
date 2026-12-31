import CryptoKit
import Foundation

/// One delivered batch from a Wave 4 durable change feed subscription (`FeedBatch` frame 28).
public struct ArcaFeedBatch: Equatable, Sendable {
    public let entries: [ArcaFeedEntry]
    public let nextCursor: UInt64
    public let caughtUp: Bool
    public let stateHash: ArcaStateHash

    public init(entries: [ArcaFeedEntry], nextCursor: UInt64, caughtUp: Bool, stateHash: ArcaStateHash) {
        self.entries = entries
        self.nextCursor = nextCursor
        self.caughtUp = caughtUp
        self.stateHash = stateHash
    }
}

/// Cursor expiry notification from a Wave 4 change feed (`FeedCursorExpired` frame 29).
public struct ArcaFeedCursorExpired: Equatable, Sendable {
    public let prunedThroughCursor: UInt64
    public let latestCursor: UInt64
    public let stateHash: ArcaStateHash

    public init(prunedThroughCursor: UInt64, latestCursor: UInt64, stateHash: ArcaStateHash) {
        self.prunedThroughCursor = prunedThroughCursor
        self.latestCursor = latestCursor
        self.stateHash = stateHash
    }
}

/// Outcome of `subscribeFeed(...)` once initial catch-up completes or cursor expiry is reported.
public enum ArcaFeedSubscribeResult: Equatable, Sendable {
    case caughtUp(batch: ArcaFeedBatch, nextCursor: UInt64, stateHash: ArcaStateHash)
    case cursorExpired(expired: ArcaFeedCursorExpired)
}

/// Outcome of `deleteCheckpoint(_:)` (`CheckpointResponse` variant `2`).
public struct ArcaCheckpointDeleteResult: Equatable, Sendable {
    public let checkpointId: ArcaId
    public let deleted: Bool

    public init(checkpointId: ArcaId, deleted: Bool) {
        self.checkpointId = checkpointId
        self.deleted = deleted
    }
}

/// Outcome of `readSuccessorIdMap()` (`SuccessorIdMapResponse` frame 44 or streamed `31..=32`).
public struct ArcaSuccessorIdMapOutcome: Equatable, Sendable {
    public let sealedStateHash: ArcaStateHash
    public let successorDocumentId: ArcaId?
    public let successorScopeId: ArcaId?
    public let mapBytes: Data
    public let successorIdMap: ArcaSuccessorIdMap

    public init(
        sealedStateHash: ArcaStateHash,
        successorDocumentId: ArcaId?,
        successorScopeId: ArcaId?,
        mapBytes: Data,
        successorIdMap: ArcaSuccessorIdMap
    ) {
        self.sealedStateHash = sealedStateHash
        self.successorDocumentId = successorDocumentId
        self.successorScopeId = successorScopeId
        self.mapBytes = mapBytes
        self.successorIdMap = successorIdMap
    }
}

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

    /// Pure, FFI-free parser that extracts the unverified non-empty string `sub` claim from a
    /// compact 3-segment base64url JWT Room Ticket (`header.payload.signature`) without accepting
    /// `=` padding (`SPEC-013`, `ADR-0029` §5.2). Returns `nil` for malformed tokens or missing/
    /// empty `sub` claims; never verifies signatures (the relay verifies signatures).
    public static func extractSubject(from ticket: String) -> String? {
        do {
            _ = try validate(ticket)
        } catch {
            return nil
        }
        let segments = ticket.split(separator: ".", omittingEmptySubsequences: false)
        guard segments.count == 3 else {
            return nil
        }
        let payloadSegment = String(segments[1])
        let rem = payloadSegment.utf8.count % 4
        guard rem != 1 else {
            return nil
        }
        var base64 = payloadSegment
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        if rem == 2 {
            base64.append("==")
        } else if rem == 3 {
            base64.append("=")
        }
        guard let payloadData = Data(base64Encoded: base64),
              String(data: payloadData, encoding: .utf8) != nil else {
            return nil
        }
        let jsonObj: Any
        do {
            jsonObj = try JSONSerialization.jsonObject(with: payloadData, options: [])
        } catch {
            return nil
        }
        guard let dict = jsonObj as? [String: Any],
              let sub = dict["sub"] as? String,
              !sub.isEmpty else {
            return nil
        }
        return sub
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
/// Public alias for `ArcaThinClient.Snapshot`, matching TypeScript `ArcaThinClientSnapshot`.
public typealias ArcaThinClientSnapshot = ArcaThinClient.Snapshot

public actor ArcaThinClient {
    /// Pure deterministic derivation of the room-wide `ServiceWriter` `ActorId` for
    /// `(documentId, scopeId)` (`ADR-0029` Q(a) / Addition C):
    /// `SHA-256("arca9/service-writer-actor/v1" || 0x00 || doc_id_16b || scope_id_16b)[..16]`
    /// (setting byte 15 to `1` if all 16 prefix bytes are zero). Zero FFI dependencies.
    public static func deriveServiceWriterActorId(documentId: ArcaId, scopeId: ArcaId) -> ArcaId {
        var preimage = Data()
        preimage.reserveCapacity(30 + 1 + 16 + 16)
        preimage.append(contentsOf: "arca9/service-writer-actor/v1".utf8)
        preimage.append(0x00)
        preimage.append(documentId.data)
        preimage.append(scopeId.data)
        let digest = SHA256.hash(data: preimage)
        var actorBytes = Array(digest.prefix(16))
        if actorBytes.allSatisfy({ $0 == 0 }) {
            actorBytes[15] = 1
        }
        do {
            return try ArcaId(data: Data(actorBytes))
        } catch {
            return ArcaId(repeating: 0x01)
        }
    }

    public enum ConnectionStatus: Equatable, Sendable {
        case disconnected
        case connecting
        case connected
        case failed(String)
    }

    public struct Snapshot: Equatable, Sendable {
        public let status: ConnectionStatus
        public let actorId: ArcaId?
        /// Effective `ActorId` stamped onto changes authored by this thin client while connected:
        /// `ArcaThinClient.deriveServiceWriterActorId(documentId:scopeId:)` in `.serviceWriter`
        /// mode, `actorId` in `.session` mode, or `nil` when disconnected.
        public let writerActorId: ArcaId?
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
            reconnectAttempt: Int = 0,
            writerActorId: ArcaId? = nil
        ) {
            self.status = status
            self.actorId = actorId
            self.writerActorId = writerActorId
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

    public struct UndoMarkOutcome: Equatable, Sendable {
        public let markId: UInt64
        public let undoDepth: UInt64
        public let redoDepth: UInt64
        public let changeIds: [ArcaStateHash]
        public let stateHash: ArcaStateHash
        public let patchesCbor: Data
        public let patches: [ArcaPatch]
        public let canUndo: Bool
        public let canRedo: Bool

        public init(
            markId: UInt64,
            undoDepth: UInt64,
            redoDepth: UInt64,
            changeIds: [ArcaStateHash],
            stateHash: ArcaStateHash,
            patchesCbor: Data,
            patches: [ArcaPatch],
            canUndo: Bool,
            canRedo: Bool
        ) {
            self.markId = markId
            self.undoDepth = undoDepth
            self.redoDepth = redoDepth
            self.changeIds = changeIds
            self.stateHash = stateHash
            self.patchesCbor = patchesCbor
            self.patches = patches
            self.canUndo = canUndo
            self.canRedo = canRedo
        }
    }

    public struct SubtreeReadResult: Equatable, Sendable {
        public let subtree: ArcaSubtreeView
        public let stateHash: ArcaStateHash
        public let subtreeSha256: ArcaStateHash
        public let viewBytes: Data

        public init(
            subtree: ArcaSubtreeView,
            stateHash: ArcaStateHash,
            subtreeSha256: ArcaStateHash,
            viewBytes: Data
        ) {
            self.subtree = subtree
            self.stateHash = stateHash
            self.subtreeSha256 = subtreeSha256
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

    private enum UndoMarkSource {
        case createUndoMark
        case undoToMark
    }

    private final class ActiveFeedSubscription: @unchecked Sendable {
        let subscribeRequestId: UInt64
        var caughtUp: Bool = false
        let onBatch: @Sendable (ArcaFeedBatch) throws -> Void
        let onCursorExpired: (@Sendable (ArcaFeedCursorExpired) throws -> Void)?
        let onLineage: (@Sendable (ArcaScopeLineage) throws -> Void)?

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

    private struct ActiveReadStream {
        let stateHash: ArcaStateHash
        let totalBytes: Int
        let viewSha256: ArcaStateHash
        var buffer: Data
        var receivedBytes: Int
    }

    private enum PendingRequest {
        case command(
            source: CommandSource,
            refusedCommandCandidate: Data?,
            pipelinedFrames: Int = 1,
            continuation: CheckedContinuation<CommandOutcome, Error>
        )
        case undoMark(
            source: UndoMarkSource,
            continuation: CheckedContinuation<UndoMarkOutcome, Error>
        )
        case read(
            isRegistryKeys: Bool,
            preserveStateHash: Bool,
            continuation: CheckedContinuation<ReadOutcome, Error>
        )
        case lineage(continuation: CheckedContinuation<ArcaScopeLineage, Error>)
        case planReapply(continuation: CheckedContinuation<(plan: ArcaSuccessorReapplyPlan, planBytes: Data), Error>)
        case successorIdMap(continuation: CheckedContinuation<ArcaSuccessorIdMapOutcome, Error>)
        case feedSubscribe(
            subscription: ActiveFeedSubscription,
            continuation: CheckedContinuation<ArcaFeedSubscribeResult, Error>
        )
        case feedUnsubscribe(
            unsubscribeRequestId: UInt64,
            continuation: CheckedContinuation<Void, Error>
        )
        case checkpointCreate(continuation: CheckedContinuation<ArcaCheckpointMetadata, Error>)
        case checkpointList(continuation: CheckedContinuation<[ArcaCheckpointMetadata], Error>)
        case checkpointDelete(continuation: CheckedContinuation<ArcaCheckpointDeleteResult, Error>)

        func fail(with error: Error) {
            switch self {
            case .command(_, _, _, let continuation):
                continuation.resume(throwing: error)
            case .undoMark(_, let continuation):
                continuation.resume(throwing: error)
            case .read(_, _, let continuation):
                continuation.resume(throwing: error)
            case .lineage(let continuation):
                continuation.resume(throwing: error)
            case .planReapply(let continuation):
                continuation.resume(throwing: error)
            case .successorIdMap(let continuation):
                continuation.resume(throwing: error)
            case .feedSubscribe(_, let continuation):
                continuation.resume(throwing: error)
            case .feedUnsubscribe(_, let continuation):
                continuation.resume(throwing: error)
            case .checkpointCreate(let continuation):
                continuation.resume(throwing: error)
            case .checkpointList(let continuation):
                continuation.resume(throwing: error)
            case .checkpointDelete(let continuation):
                continuation.resume(throwing: error)
            }
        }
    }

    public let documentId: ArcaId
    public let scopeId: ArcaId
    public let reconnectPolicy: ArcaThinReconnectPolicy
    public let deviceId: String?
    public let actorMode: ArcaThinActorMode

    private let maxFrameBytes: UInt64
    private var effectiveMaxFrameBytes: UInt64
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
    private var peerPresenceSequences = ArcaPresenceWatermarks()
    private var lineage: ArcaScopeLineage?
    private var refusedCommandList: [Data] = []
    private var reconnectCount: Int = 0
    private var isReconnecting: Bool = false
    private var reconnectAttempt: Int = 0
    private var tokenRefreshAttempts: Int = 0
    /// When the current connection was established; `nil` once its loss has been handled.
    private var connectedSince: ContinuousClock.Instant?
    /// How long a connection must last for its ticket to count as valid.
    private var stableConnectionDuration: Duration = .seconds(10)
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
    private var nextUploadId: UInt64 = 1
    private var presenceListeners: [UUID: AsyncStream<ArcaPresenceEvent>.Continuation] = [:]
    private var nextPresenceSequence: UInt64 = 1
    private static let maxTrackedSettledBulkRequests = 256
    private var pendingRequests: [UInt64: PendingRequest] = [:]
    private var settledBulkRequestRemainingFrames: [UInt64: Int] = [:]
    private var settledBulkRequestOrder: [UInt64] = []
    private var activeReadStreams: [UInt64: ActiveReadStream] = [:]
    private var activeFeedSubscription: ActiveFeedSubscription?

    private var nextStreamId: UInt64 = 1
    private var patchContinuations: [UInt64: AsyncStream<PatchEvent>.Continuation] = [:]
    private var nextSnapshotStreamId: UInt64 = 1
    private var snapshotContinuations: [UInt64: AsyncStream<Snapshot>.Continuation] = [:]

    public init(
        documentId: ArcaId,
        scopeId: ArcaId,
        maxFrameBytes: UInt64 = ArcaWireFrame.defaultMaxFrameBytes,
        presence: Bool = true,
        deviceId: String? = nil,
        actorMode: ArcaThinActorMode = .session,
        sessionConfiguration: URLSessionConfiguration = .ephemeral,
        ticketProvider: ArcaRoomTicketProvider? = nil,
        reconnectPolicy: ArcaThinReconnectPolicy = .disabled,
        sleep: (@Sendable (UInt64) async throws -> Void)? = nil
    ) {
        self.documentId = documentId
        self.scopeId = scopeId
        self.maxFrameBytes = maxFrameBytes
        self.effectiveMaxFrameBytes = maxFrameBytes
        self.presenceEnabled = presence
        self.deviceId = deviceId
        self.actorMode = actorMode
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
        settledBulkRequestRemainingFrames.removeAll()
        settledBulkRequestOrder.removeAll()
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
        let effectiveWriterActorId: ArcaId?
        if status == .connected, let sessionActor = actorId {
            effectiveWriterActorId = (actorMode == .serviceWriter)
                ? Self.deriveServiceWriterActorId(documentId: documentId, scopeId: scopeId)
                : sessionActor
        } else {
            effectiveWriterActorId = nil
        }
        return Snapshot(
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
            reconnectAttempt: reconnectAttempt,
            writerActorId: effectiveWriterActorId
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

    public func connect(
        url: URL,
        ticket: String? = nil,
        roomLeaseRetryDeadlineMs: UInt64? = nil
    ) async throws -> Snapshot {
        let budgetMs = roomLeaseRetryDeadlineMs ?? 30_000
        let startedAt = ContinuousClock.now
        var attempt = 0
        while true {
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
            peerPresenceSequences.removeAll()
            lineage = nil
            isReconnecting = false
            reconnectAttempt = 0
            tokenRefreshAttempts = 0
            isRefreshingToken = false
            emitSnapshot()

            do {
                return try await performOpenAndHandshake(
                    url: url,
                    explicitTicket: ticket,
                    generation: generation,
                    isReconnect: false,
                    suppressFailureStateUpdate: false
                )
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
        let candidateBytes = Data(commandBytes)
        let effMax = effectiveMaxFrameBytes > UInt64(Int.max) ? Int.max : Int(effectiveMaxFrameBytes)
        if candidateBytes.count + 512 > effMax {
            return try await executeBulkCommand(
                candidateBytes,
                undoable: undoable,
                undoGroup: undoGroup
            )
        }
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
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
        let encoded = try ArcaHostCommandCodec.encodeTransaction(steps)
        if steps.count > 4096 {
            return try await executeBulkCommand(encoded, undoable: undoable, undoGroup: undoGroup)
        }
        return try await executeHostCommandBytes(
            encoded,
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    /// Sets the document scope policy at genesis (`host-step-command` tag `19`, ADR-0027).
    public func setScopePolicy(
        _ policy: ArcaScopePolicyV1,
        undoable: Bool = false,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        try await executeStep(.setScopePolicy(policy), undoable: undoable, undoGroup: undoGroup)
    }

    /// Executes a conditional atomic host transaction (`host-command` tag `20`, ADR-0029 Item 4).
    public func executeConditionalTransaction(
        preconditions: [ArcaHostPrecondition],
        steps: [ArcaHostStepCommand],
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        let encoded = try ArcaHostCommandCodec.encodeConditionalTransaction(preconditions: preconditions, commands: steps)
        if steps.count > 4096 {
            return try await executeBulkCommand(encoded, undoable: undoable, undoGroup: undoGroup)
        }
        return try await executeHostCommandBytes(
            encoded,
            undoable: undoable,
            undoGroup: undoGroup
        )
    }

    /// Uploads an arbitrarily large canonical `host-command` CBOR buffer using
    /// `BulkCommandStart`/`BulkCommandChunk`/`BulkCommandCommit` (frames `33..=35`, ADR-0029 Item 7)
    /// with CryptoKit SHA-256 verification and awaits the single `CommandResponse`.
    public func executeBulkCommand(
        _ commandBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil,
        chunkBytes: Int? = nil
    ) async throws -> CommandOutcome {
        let (sessionId, task) = try requireConnectedSession()
        guard !commandBytes.isEmpty else {
            throw ArcaError.invalidCbor("BulkCommand payload must not be empty")
        }
        let requestId = allocateRequestId()
        let uploadId = nextUploadId
        nextUploadId &+= 1
        let digest = try ArcaStateHash(data: Data(SHA256.hash(data: commandBytes)))
        let effMax = effectiveMaxFrameBytes > UInt64(Int.max) ? Int.max : Int(effectiveMaxFrameBytes)
        let maxSafeChunk = max(1024, min(ArcaWireFrame.maxSnapshotChunkDataBytes, max(1024, effMax - 512)))
        let chunkLimit: Int
        if let requested = chunkBytes, requested > 0 {
            chunkLimit = min(requested, maxSafeChunk)
        } else {
            chunkLimit = maxSafeChunk
        }

        let startBytes = try ArcaWireFrame.bulkCommandStart(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            uploadId: uploadId,
            totalBytes: UInt64(commandBytes.count),
            sha256: digest,
            undoable: undoable,
            undoGroup: undoGroup
        ).encode()

        var frames: [Data] = [startBytes]
        var offset = 0
        while offset < commandBytes.count {
            let end = min(offset + chunkLimit, commandBytes.count)
            let slice = Data(commandBytes[offset..<end])
            let chunkFrame = try ArcaWireFrame.bulkCommandChunk(
                sessionId: sessionId,
                documentId: documentId,
                scopeId: scopeId,
                requestId: requestId,
                uploadId: uploadId,
                offset: UInt64(offset),
                data: slice,
                done: end == commandBytes.count
            ).encode()
            frames.append(chunkFrame)
            offset = end
        }
        let commitBytes = try ArcaWireFrame.bulkCommandCommit(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            uploadId: uploadId
        ).encode()
        frames.append(commitBytes)

        let candidate = Data(commandBytes)
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .command(
                source: .local,
                refusedCommandCandidate: candidate,
                pipelinedFrames: frames.count,
                continuation: continuation
            )
            sendOrderedFrames(frames, index: 0, requestId: requestId, task: task)
        }
    }

    /// Reads the subtree rooted at `componentId` and tombstones all non-tombstoned nodes bottom-up
    /// (descendants before parents) in one atomic transaction, automatically falling back to
    /// `executeBulkCommand` when `steps.count > 4096` or the frame exceeds `effectiveMaxFrameBytes`.
    public func tombstoneSubtree(
        _ componentId: ArcaId,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) async throws -> CommandOutcome {
        let subtree = try await readSubtree(componentId, includeTexts: false, includeComments: false)
        var byId: [ArcaId: ArcaComponentView] = [:]
        byId.reserveCapacity(subtree.components.count)
        for comp in subtree.components {
            byId[comp.componentId] = comp
        }
        var visited: Set<ArcaId> = []
        var bottomUp: [ArcaId] = []
        func visit(_ id: ArcaId) {
            guard visited.insert(id).inserted, let node = byId[id] else { return }
            for slot in node.slots {
                for child in slot.children {
                    visit(child)
                }
            }
            if node.lifecycle != .tombstoned {
                bottomUp.append(id)
            }
        }
        visit(subtree.rootComponentId)
        if bottomUp.isEmpty {
            bottomUp.append(subtree.rootComponentId)
        }
        let steps: [ArcaHostStepCommand] = bottomUp.map { .tombstoneComponent(componentId: $0) }
        let commandBytes = try ArcaHostCommandCodec.encodeTransaction(steps)
        let (sessionId, task) = try requireConnectedSession()
        if steps.count > 4096 || UInt64(commandBytes.count) > effectiveMaxFrameBytes {
            return try await executeBulkCommand(commandBytes, undoable: undoable, undoGroup: undoGroup)
        }
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.commandExecute(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            commandBytes: commandBytes,
            undoable: undoable,
            undoGroup: undoGroup
        )
        let encodedFrame = try frame.encode()
        if UInt64(encodedFrame.count) > effectiveMaxFrameBytes {
            return try await executeBulkCommand(commandBytes, undoable: undoable, undoGroup: undoGroup)
        }
        return try await sendCommandFrame(
            requestId: requestId,
            frame: frame,
            source: .local,
            refusedCommandCandidate: commandBytes,
            task: task
        )
    }

    /// Captures a mid-session undo mark handle on the relay (`CommandRequest [5]` -> `UndoMarkResponse` 42).
    public func createUndoMark() async throws -> UndoMarkOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.commandCreateUndoMark(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        return try await sendUndoMarkFrame(requestId: requestId, frame: frame, source: .createUndoMark, task: task)
    }

    /// Convenience alias for `createUndoMark()`.
    public func undoMark() async throws -> UndoMarkOutcome {
        try await createUndoMark()
    }

    /// Rolls back the session undo stack to `markId` (`CommandRequest [6, markId]` -> `UndoMarkResponse` 42).
    public func undoToMark(_ markId: UInt64) async throws -> UndoMarkOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.commandUndoToMark(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            markId: markId
        )
        return try await sendUndoMarkFrame(requestId: requestId, frame: frame, source: .undoToMark, task: task)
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
        successorScopeId: ArcaId,
        expectedStateHash: ArcaStateHash? = nil,
        expectedCursor: UInt64? = nil
    ) async throws -> ArcaScopeLineage {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.sealRequest(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId,
            expectedStateHash: expectedStateHash,
            expectedCursor: expectedCursor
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
        try await readBytes(queryBytes, preserveStateHash: false)
    }

    /// A delayed ephemeral read must never roll back the durable snapshot, including
    /// when a streamed response finishes after an intervening edit.
    func presenceRead(_ query: ArcaReadQuery) async throws -> Data? {
        let generation = connectionGeneration
        let outcome = try await readBytes(ArcaReadCodec.encodeQuery(query), preserveStateHash: true)
        guard connectionGeneration == generation, status == .connected, outcome.stateHash == stateHash else { return nil }
        return outcome.viewBytes
    }

    private func readBytes(_ queryBytes: Data, preserveStateHash: Bool) async throws -> ReadOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.readQuery(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            queryBytes: queryBytes
        )
        return try await sendReadFrame(
            requestId: requestId, frame: frame, isRegistryKeys: false, preserveStateHash: preserveStateHash, task: task
        )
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
        let outcome = try await sendReadFrame(requestId: requestId, frame: frame, isRegistryKeys: true, preserveStateHash: false, task: task)
        return try ArcaHostCommandCodec.decodeRegistryKeys(outcome.viewBytes)
    }

    /// Reads the document scope policy state (`read-query` tag `9`, ADR-0027).
    public func readScopePolicy() async throws -> ArcaScopePolicyState? {
        let outcome = try await readQuery(.scopePolicy)
        return try ArcaReadCodec.decodeScopePolicyView(outcome.viewBytes)
    }

    /// Reads a component subtree in one query (`read-query` tag `10`, ADR-0029 Item 6).
    public func readSubtree(
        _ componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) async throws -> ArcaSubtreeView {
        let outcome = try await readQuery(.subtree(
            componentId: componentId,
            includeTexts: includeTexts,
            includeComments: includeComments,
            maxDepth: maxDepth
        ))
        return try ArcaReadCodec.decodeSubtreeView(outcome.viewBytes)
    }

    /// Reads a component subtree along with its canonical `subtree-view` SHA-256 digest for `SubtreeHashEquals`.
    public func readSubtreeWithHash(
        _ componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) async throws -> SubtreeReadResult {
        let outcome = try await readQuery(.subtree(
            componentId: componentId,
            includeTexts: includeTexts,
            includeComments: includeComments,
            maxDepth: maxDepth
        ))
        let subtree = try ArcaReadCodec.decodeSubtreeView(outcome.viewBytes)
        let digest = ArcaHostCommandCodec.computeSubtreeViewHash(outcome.viewBytes)
        return SubtreeReadResult(
            subtree: subtree,
            stateHash: outcome.stateHash,
            subtreeSha256: digest,
            viewBytes: outcome.viewBytes
        )
    }

    /// Reads the full document view in one query (`read-query` tag `11`, ADR-0029 Item 6).
    public func readDocument(
        includeTexts: Bool = true,
        includeComments: Bool = true,
        includeDetached: Bool = false,
        includeRegistry: Bool = false
    ) async throws -> ArcaDocumentView {
        let outcome = try await readQuery(.document(
            includeTexts: includeTexts,
            includeComments: includeComments,
            includeDetached: includeDetached,
            includeRegistry: includeRegistry
        ))
        return try ArcaReadCodec.decodeDocumentView(outcome.viewBytes)
    }

    /// Executes 1..=256 non-nesting read queries atomically (`read-query` tag `12`, ADR-0029 Item 6).
    public func readBatch(_ queries: [ArcaReadQuery]) async throws -> ArcaReadBatchView {
        let outcome = try await readQuery(.batch(queries))
        return try ArcaReadCodec.decodeReadBatchView(outcome.viewBytes)
    }

    /// Reads deterministic placement conflict diagnostics (`read-query` tag `13`, ADR-0029 Item 10).
    public func readPlacementDiagnostics() async throws -> [ArcaPlacementDiagnosticView] {
        let outcome = try await readQuery(.placementDiagnostics)
        return try ArcaReadCodec.decodePlacementDiagnosticsView(outcome.viewBytes)
    }

    /// Reads live budget telemetry (`ReadRequest [2]` -> `budget-report-view`, ADR-0029 Item 8).
    public func readBudgetReport() async throws -> ArcaBudgetReportView {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.readBudgetReport(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        let outcome = try await sendReadFrame(requestId: requestId, frame: frame, isRegistryKeys: false, preserveStateHash: false, task: task)
        return try ArcaReadCodec.decodeBudgetReportView(outcome.viewBytes)
    }

    /// Reads the deterministic `ArcaSuccessorIdMap` for a sealed scope (`SuccessorIdMapRequest` 43 ->
    /// `SuccessorIdMapResponse` 44 or `ReadStreamStart/Chunk` 31..=32 fallback, ADR-0029 Addition A).
    public func readSuccessorIdMap() async throws -> ArcaSuccessorIdMapOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.successorIdMapRequest(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .successorIdMap(continuation: continuation)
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

    // MARK: - Wave 4: Durable Change Feed (`FeedSubscribe` 27..`FeedUnsubscribe` 30)

    /// Subscribes to the durable room change feed. User errors thrown inside `onBatch`,
    /// `onCursorExpired`, or `onLineage` are strictly isolated and never tear down the WebSocket transport.
    public func subscribeFeed(
        afterCursor: UInt64? = nil,
        mode: ArcaFeedMode = .changes,
        maxBatchChanges: UInt64 = ArcaWireFrame.defaultFeedBatchChanges,
        onBatch: @escaping @Sendable (ArcaFeedBatch) throws -> Void,
        onCursorExpired: (@Sendable (ArcaFeedCursorExpired) throws -> Void)? = nil,
        onLineage: (@Sendable (ArcaScopeLineage) throws -> Void)? = nil
    ) async throws -> ArcaFeedSubscribeResult {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.feedSubscribe(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            afterCursor: afterCursor,
            mode: mode,
            maxBatchChanges: maxBatchChanges
        )
        let encoded = try frame.encode()
        let subscription = ActiveFeedSubscription(
            subscribeRequestId: requestId,
            onBatch: onBatch,
            onCursorExpired: onCursorExpired,
            onLineage: onLineage
        )
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            if let existing = activeFeedSubscription {
                let prevReqId = existing.subscribeRequestId
                if case .feedSubscribe(_, let oldCont) = pendingRequests.removeValue(forKey: prevReqId) {
                    oldCont.resume(throwing: ArcaError.disconnected("Superseded: Feed subscription replaced by a new subscribeFeed call"))
                }
            }
            activeFeedSubscription = subscription
            pendingRequests[requestId] = .feedSubscribe(subscription: subscription, continuation: continuation)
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

    /// Sends a best-effort inline `FeedUnsubscribe` without racing a subsequent `subscribeFeed()`.
    private func sendInlineFeedUnsubscribeIfConnected() {
        guard status == .connected, let sessionId = actorId, let task = webSocketTask else {
            return
        }
        let unsubRequestId = allocateRequestId()
        let frame = ArcaWireFrame.feedUnsubscribe(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: unsubRequestId
        )
        do {
            let encoded = try frame.encode()
            task.send(.data(encoded)) { _ in }
        } catch {
            // Best-effort cleanup; original callback error takes precedence.
        }
    }

    /// Unsubscribes from the active durable change feed and awaits the relay's `FeedUnsubscribe` barrier.
    public func unsubscribeFeed() async throws {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.feedUnsubscribe(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        let encoded = try frame.encode()
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .feedUnsubscribe(
                unsubscribeRequestId: requestId,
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

    // MARK: - Wave 4: Named Checkpoints, As-Of Reads & SealFromCheckpoint (39..=41, ReadRequest [3])

    /// Creates a named immutable checkpoint on the relay (`CheckpointRequest [0, label]`).
    public func createCheckpoint(label: String = "") async throws -> ArcaCheckpointMetadata {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.checkpointCreate(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            label: label
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .checkpointCreate(continuation: continuation)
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

    /// Lists named checkpoints in the room (`CheckpointRequest [1]`).
    public func listCheckpoints() async throws -> [ArcaCheckpointMetadata] {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.checkpointList(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .checkpointList(continuation: continuation)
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

    /// Deletes a named checkpoint (`CheckpointRequest [2, checkpointId]`).
    public func deleteCheckpoint(_ checkpointId: ArcaId) async throws -> ArcaCheckpointDeleteResult {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.checkpointDelete(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            checkpointId: checkpointId
        )
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .checkpointDelete(continuation: continuation)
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

    /// Executes a raw canonical `read-query` bytes payload against an immutable checkpoint (`ReadRequest [3]`).
    /// Does not overwrite the live session `stateHash`.
    public func readAsOfCheckpoint(checkpointId: ArcaId, queryBytes: Data) async throws -> ReadOutcome {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.readAsOfCheckpoint(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            checkpointId: checkpointId,
            queryBytes: queryBytes
        )
        return try await sendReadFrame(requestId: requestId, frame: frame, isRegistryKeys: false, preserveStateHash: true, task: task)
    }

    /// Executes a typed `ArcaReadQuery` against an immutable checkpoint (`ReadRequest [3]`).
    public func readQueryAsOfCheckpoint(checkpointId: ArcaId, query: ArcaReadQuery) async throws -> ReadOutcome {
        try await readAsOfCheckpoint(checkpointId: checkpointId, queryBytes: try ArcaReadCodec.encodeQuery(query))
    }

    /// Reads the full `ArcaDocumentView` as of an immutable checkpoint (`ReadRequest [3]`).
    public func readDocumentAsOfCheckpoint(
        checkpointId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        includeDetached: Bool = false,
        includeRegistry: Bool = false
    ) async throws -> ArcaDocumentView {
        let outcome = try await readQueryAsOfCheckpoint(
            checkpointId: checkpointId,
            query: .document(
                includeTexts: includeTexts,
                includeComments: includeComments,
                includeDetached: includeDetached,
                includeRegistry: includeRegistry
            )
        )
        return try ArcaReadCodec.decodeDocumentView(outcome.viewBytes)
    }

    /// Reads an `ArcaSubtreeView` as of an immutable checkpoint (`ReadRequest [3]`).
    public func readSubtreeAsOfCheckpoint(
        checkpointId: ArcaId,
        componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) async throws -> ArcaSubtreeView {
        let outcome = try await readQueryAsOfCheckpoint(
            checkpointId: checkpointId,
            query: .subtree(
                componentId: componentId,
                includeTexts: includeTexts,
                includeComments: includeComments,
                maxDepth: maxDepth
            )
        )
        return try ArcaReadCodec.decodeSubtreeView(outcome.viewBytes)
    }

    /// Reads a batch of queries as of an immutable checkpoint (`ReadRequest [3]`).
    public func readBatchAsOfCheckpoint(
        checkpointId: ArcaId,
        queries: [ArcaReadQuery]
    ) async throws -> ArcaReadBatchView {
        let outcome = try await readQueryAsOfCheckpoint(checkpointId: checkpointId, query: .batch(queries))
        return try ArcaReadCodec.decodeReadBatchView(outcome.viewBytes)
    }

    /// Atomically seals the room and seeds a successor from an immutable checkpoint (`SealFromCheckpointRequest` 41).
    public func sealFromCheckpoint(
        checkpointId: ArcaId,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        expectedStateHash: ArcaStateHash? = nil,
        expectedCursor: UInt64? = nil,
        sourceScopeId: ArcaId? = nil
    ) async throws -> ArcaScopeLineage {
        let (sessionId, task) = try requireConnectedSession()
        let requestId = allocateRequestId()
        let frame = ArcaWireFrame.sealFromCheckpointRequest(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            checkpointId: checkpointId,
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId,
            expectedStateHash: expectedStateHash,
            expectedCursor: expectedCursor,
            sourceScopeId: sourceScopeId
        )
        return try await sendLineageFrame(requestId: requestId, frame: frame, task: task)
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

    private func sendOrderedFrames(
        _ frames: [Data],
        index: Int,
        requestId: UInt64,
        task: URLSessionWebSocketTask
    ) {
        guard index < frames.count else { return }
        let payload = frames[index]
        task.send(.data(payload)) { [weak self] error in
            if let error {
                Task {
                    await self?.failPendingRequest(
                        requestId: requestId,
                        error: .disconnected("WebSocket send failed: \(error.localizedDescription)")
                    )
                }
            } else if index + 1 < frames.count {
                Task {
                    await self?.continueOrderedFrames(frames, index: index + 1, requestId: requestId, task: task)
                }
            }
        }
    }

    private func continueOrderedFrames(
        _ frames: [Data],
        index: Int,
        requestId: UInt64,
        task: URLSessionWebSocketTask
    ) {
        guard status == .connected, webSocketTask === task, pendingRequests[requestId] != nil else {
            return
        }
        sendOrderedFrames(frames, index: index, requestId: requestId, task: task)
    }

    private func sendUndoMarkFrame(
        requestId: UInt64,
        frame: ArcaWireFrame,
        source: UndoMarkSource,
        task: URLSessionWebSocketTask
    ) async throws -> UndoMarkOutcome {
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .undoMark(source: source, continuation: continuation)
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
        preserveStateHash: Bool,
        task: URLSessionWebSocketTask
    ) async throws -> ReadOutcome {
        let encoded = try frame.encode()
        return try await withCheckedThrowingContinuation { continuation in
            guard status == .connected, webSocketTask === task else {
                continuation.resume(throwing: ArcaError.disconnected("Thin client is not connected"))
                return
            }
            pendingRequests[requestId] = .read(isRegistryKeys: isRegistryKeys, preserveStateHash: preserveStateHash, continuation: continuation)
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
        activeReadStreams.removeValue(forKey: requestId)
        if let pending = pendingRequests.removeValue(forKey: requestId) {
            if case .command(_, _, let pipelinedFrames, _) = pending, pipelinedFrames > 1 {
                recordSettledBulkRequest(requestId, remainingFrames: pipelinedFrames)
            }
            if case .feedSubscribe(let sub, _) = pending, activeFeedSubscription === sub {
                activeFeedSubscription = nil
            }
            pending.fail(with: error)
        }
    }

    private func recordSettledBulkRequest(_ requestId: UInt64, remainingFrames: Int) {
        guard remainingFrames > 0 else { return }
        if settledBulkRequestRemainingFrames[requestId] == nil {
            while settledBulkRequestOrder.count >= Self.maxTrackedSettledBulkRequests {
                let evicted = settledBulkRequestOrder.removeFirst()
                settledBulkRequestRemainingFrames.removeValue(forKey: evicted)
            }
            settledBulkRequestOrder.append(requestId)
        }
        settledBulkRequestRemainingFrames[requestId] = remainingFrames
    }

    private func consumeSettledBulkTrailingNack(_ requestId: UInt64) -> Bool {
        guard let remaining = settledBulkRequestRemainingFrames[requestId] else {
            return false
        }
        if remaining <= 1 {
            settledBulkRequestRemainingFrames.removeValue(forKey: requestId)
            settledBulkRequestOrder.removeAll(where: { $0 == requestId })
        } else {
            settledBulkRequestRemainingFrames[requestId] = remaining - 1
        }
        return true
    }

    private func clearSettledBulkRequests() {
        settledBulkRequestRemainingFrames.removeAll()
        settledBulkRequestOrder.removeAll()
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
            presence: presenceEnabled,
            deviceId: deviceId,
            actorMode: actorMode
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
            guard case .serverOpen(let serverMaxFrameBytes, _, let serverStateHash, let registryKeysBytes) = responseFrame.payload else {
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
            self.connectedSince = .now
            self.actorId = responseFrame.sessionId
            self.effectiveMaxFrameBytes = min(maxFrameBytes, serverMaxFrameBytes)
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
        activeReadStreams.removeAll()
        activeFeedSubscription = nil
        clearSettledBulkRequests()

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
        activeReadStreams.removeAll()
        activeFeedSubscription = nil
        clearSettledBulkRequests()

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
        renewTicketBudgetAfterStableConnection()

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

    /// Shortens the stable period for tests, which cannot wait for the real one.
    func setStableConnectionDuration(_ duration: Duration) {
        stableConnectionDuration = duration
    }

    /// Starts a new ticket-renewal budget when the connection being lost had been stable: its ticket
    /// worked, so its expiry is routine and not a failed renewal.
    private func renewTicketBudgetAfterStableConnection() {
        if let connectedSince, ContinuousClock.now - connectedSince >= stableConnectionDuration {
            tokenRefreshAttempts = 0
        }
        connectedSince = nil
    }

    private func handleTokenExpiredNack(_ nack: ArcaWireNack, matchingPending: PendingRequest?) {
        renewTicketBudgetAfterStableConnection()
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
                  case .command(let cmdSource, _, _, let continuation) = pendingRequests.removeValue(forKey: requestId) else {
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

        case .readResponse(let newStateHash, let viewBytes, _, _, _):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound response session_id mismatch"),
                    pendingError: .disconnected("Inbound response session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .read(let isRegistryKeys, let preserveStateHash, let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            activeReadStreams.removeValue(forKey: requestId)
            do {
                let stateHashChanged = !preserveStateHash && self.stateHash != newStateHash
                if isRegistryKeys {
                    self.registryKeys = try ArcaHostCommandCodec.decodeRegistryKeys(viewBytes)
                }
                self.tokenRefreshAttempts = 0
                if !preserveStateHash {
                    self.stateHash = newStateHash
                }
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

        case .readStreamStart(let newStateHash, let totalBytes, let viewSha256, _, _, _):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound ReadStreamStart session_id mismatch"),
                    pendingError: .disconnected("Inbound ReadStreamStart session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  let pending = pendingRequests[requestId] else {
                return
            }
            switch pending {
            case .read, .successorIdMap:
                break
            default:
                return
            }
            guard activeReadStreams[requestId] == nil,
                  totalBytes >= 1,
                  totalBytes <= ArcaWireFrame.maxReadStreamBytes,
                  let totalInt = Int(exactly: totalBytes) else {
                let err = ArcaError.invalidCbor("ProtocolError: Invalid or duplicate ReadStreamStart")
                failPendingRequest(requestId: requestId, error: err)
                tearDownSession(finalStatus: .failed(String(describing: err)), pendingError: err)
                return
            }
            var buffer = Data()
            buffer.reserveCapacity(totalInt)
            activeReadStreams[requestId] = ActiveReadStream(
                stateHash: newStateHash,
                totalBytes: totalInt,
                viewSha256: viewSha256,
                buffer: buffer,
                receivedBytes: 0
            )

        case .readStreamChunk(let offset, let chunkData, let done):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound ReadStreamChunk session_id mismatch"),
                    pendingError: .disconnected("Inbound ReadStreamChunk session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  let pending = pendingRequests[requestId] else {
                return
            }
            guard var stream = activeReadStreams[requestId] else {
                let err = ArcaError.invalidCbor("InvalidFrame: Orphan ReadStreamChunk for request \(requestId) without preceding ReadStreamStart")
                failPendingRequest(requestId: requestId, error: err)
                return
            }
            switch pending {
            case .read, .successorIdMap:
                break
            default:
                let err = ArcaError.invalidCbor("InvalidFrame: Unexpected ReadStreamChunk for non-stream request \(requestId)")
                failPendingRequest(requestId: requestId, error: err)
                return
            }
            guard offset == UInt64(stream.receivedBytes),
                  stream.receivedBytes + chunkData.count <= stream.totalBytes else {
                let err = ArcaError.invalidCbor("ProtocolError: ReadStreamChunk offset/length mismatch")
                failPendingRequest(requestId: requestId, error: err)
                tearDownSession(finalStatus: .failed(String(describing: err)), pendingError: err)
                return
            }
            stream.buffer.append(chunkData)
            stream.receivedBytes += chunkData.count
            if !done {
                activeReadStreams[requestId] = stream
                return
            }
            activeReadStreams.removeValue(forKey: requestId)
            let removedPending = pendingRequests.removeValue(forKey: requestId)
            guard stream.receivedBytes == stream.totalBytes else {
                let err = ArcaError.invalidCbor("ProtocolError: ReadStream truncated before totalBytes")
                removedPending?.fail(with: err)
                tearDownSession(finalStatus: .failed(String(describing: err)), pendingError: err)
                return
            }
            let actualSha = Data(SHA256.hash(data: stream.buffer))
            guard actualSha == stream.viewSha256.data else {
                let err = ArcaError.invalidCbor("ChecksumMismatch: ReadStream SHA-256 mismatch")
                removedPending?.fail(with: err)
                tearDownSession(finalStatus: .failed(String(describing: err)), pendingError: err)
                return
            }
            switch removedPending {
            case .read(let isRegistryKeys, let preserveStateHash, let continuation):
                do {
                    let stateHashChanged = !preserveStateHash && self.stateHash != stream.stateHash
                    if isRegistryKeys {
                        self.registryKeys = try ArcaHostCommandCodec.decodeRegistryKeys(stream.buffer)
                    }
                    self.tokenRefreshAttempts = 0
                    if !preserveStateHash {
                        self.stateHash = stream.stateHash
                    }
                    if isRegistryKeys || stateHashChanged {
                        emitSnapshot()
                    }
                    continuation.resume(returning: ReadOutcome(stateHash: stream.stateHash, viewBytes: stream.buffer))
                } catch {
                    continuation.resume(throwing: error)
                    tearDownSession(
                        finalStatus: .failed("Invalid streamed ReadResponse payload: \(error)"),
                        pendingError: .disconnected("Session failed due to invalid streamed ReadResponse")
                    )
                }
            case .successorIdMap(let continuation):
                do {
                    let decodedMap = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(stream.buffer)
                    self.tokenRefreshAttempts = 0
                    continuation.resume(returning: ArcaSuccessorIdMapOutcome(
                        sealedStateHash: stream.stateHash,
                        successorDocumentId: lineage?.seal?.successorDocumentId,
                        successorScopeId: lineage?.seal?.successorScopeId,
                        mapBytes: stream.buffer,
                        successorIdMap: decodedMap
                    ))
                } catch {
                    continuation.resume(throwing: error)
                    tearDownSession(
                        finalStatus: .failed("Invalid streamed SuccessorIdMap payload: \(error)"),
                        pendingError: .disconnected("Session failed due to invalid streamed SuccessorIdMap")
                    )
                }
            default:
                break
            }

        case .undoMarkResponse(
            let markId,
            let undoDepth,
            let redoDepth,
            let changeIds,
            let newStateHash,
            let patchesCbor,
            let newCanUndo,
            let newCanRedo
        ):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound UndoMarkResponse session_id mismatch"),
                    pendingError: .disconnected("Inbound UndoMarkResponse session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .undoMark(let source, let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            do {
                let patches = try ArcaCborCodec.decodePatchListV1(patchesCbor)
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
                let outcome = UndoMarkOutcome(
                    markId: markId,
                    undoDepth: undoDepth,
                    redoDepth: redoDepth,
                    changeIds: changeIds,
                    stateHash: newStateHash,
                    patchesCbor: patchesCbor,
                    patches: patches,
                    canUndo: newCanUndo,
                    canRedo: newCanRedo
                )
                if source == .undoToMark, !changeIds.isEmpty, let originActor = self.actorId {
                    emitPatchEvent(PatchEvent(
                        source: .undo,
                        originActorId: originActor,
                        changeIds: changeIds,
                        stateHash: newStateHash,
                        patchesCbor: patchesCbor,
                        patches: patches
                    ))
                }
                continuation.resume(returning: outcome)
            } catch {
                continuation.resume(throwing: error)
                tearDownSession(
                    finalStatus: .failed("Invalid UndoMarkResponse payload: \(error)"),
                    pendingError: .disconnected("Session failed due to invalid UndoMarkResponse")
                )
            }

        case .successorIdMapResponse(let sealedStateHash, let successorDocId, let successorScopeId, let mapBytes):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound SuccessorIdMapResponse session_id mismatch"),
                    pendingError: .disconnected("Inbound SuccessorIdMapResponse session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .successorIdMap(let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            activeReadStreams.removeValue(forKey: requestId)
            do {
                let decodedMap = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(mapBytes)
                self.tokenRefreshAttempts = 0
                continuation.resume(returning: ArcaSuccessorIdMapOutcome(
                    sealedStateHash: sealedStateHash,
                    successorDocumentId: successorDocId,
                    successorScopeId: successorScopeId,
                    mapBytes: mapBytes,
                    successorIdMap: decodedMap
                ))
            } catch {
                continuation.resume(throwing: error)
                tearDownSession(
                    finalStatus: .failed("Invalid SuccessorIdMapResponse payload: \(error)"),
                    pendingError: .disconnected("Session failed due to invalid SuccessorIdMapResponse")
                )
            }

        case .feedBatch(let entries, let nextCursor, let caughtUp, let batchStateHash, _):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound FeedBatch session_id mismatch"),
                    pendingError: .disconnected("Inbound FeedBatch session_id mismatch")
                )
                return
            }
            let batch = ArcaFeedBatch(
                entries: entries,
                nextCursor: nextCursor,
                caughtUp: caughtUp,
                stateHash: batchStateHash
            )
            if let requestId = frame.requestId {
                guard case .feedSubscribe(let sub, let continuation) = pendingRequests[requestId],
                      activeFeedSubscription === sub else {
                    return
                }
                self.tokenRefreshAttempts = 0
                if batch.caughtUp {
                    pendingRequests.removeValue(forKey: requestId)
                    sub.caughtUp = true
                    do {
                        try sub.onBatch(batch)
                    } catch {
                        if activeFeedSubscription === sub {
                            activeFeedSubscription = nil
                            sendInlineFeedUnsubscribeIfConnected()
                        }
                        continuation.resume(throwing: error)
                        return
                    }
                    continuation.resume(returning: .caughtUp(
                        batch: batch,
                        nextCursor: batch.nextCursor,
                        stateHash: batch.stateHash
                    ))
                } else {
                    do {
                        try sub.onBatch(batch)
                    } catch {
                        pendingRequests.removeValue(forKey: requestId)
                        if activeFeedSubscription === sub {
                            activeFeedSubscription = nil
                            sendInlineFeedUnsubscribeIfConnected()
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
                }
            }

        case .feedCursorExpired(let prunedThroughCursor, let latestCursor, let expiredStateHash, _):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound FeedCursorExpired session_id mismatch"),
                    pendingError: .disconnected("Inbound FeedCursorExpired session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .feedSubscribe(let sub, let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            if activeFeedSubscription === sub {
                activeFeedSubscription = nil
            }
            self.tokenRefreshAttempts = 0
            let expired = ArcaFeedCursorExpired(
                prunedThroughCursor: prunedThroughCursor,
                latestCursor: latestCursor,
                stateHash: expiredStateHash
            )
            do {
                try sub.onCursorExpired?(expired)
            } catch {
                continuation.resume(throwing: error)
                return
            }
            continuation.resume(returning: .cursorExpired(expired: expired))

        case .feedUnsubscribe:
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound FeedUnsubscribe session_id mismatch"),
                    pendingError: .disconnected("Inbound FeedUnsubscribe session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  case .feedUnsubscribe(let unsubReqId, let continuation) = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            self.tokenRefreshAttempts = 0
            if let sub = activeFeedSubscription, sub.subscribeRequestId < unsubReqId {
                activeFeedSubscription = nil
                if case .feedSubscribe(_, let staleCont) = pendingRequests.removeValue(forKey: sub.subscribeRequestId) {
                    staleCont.resume(throwing: ArcaError.disconnected("Feed subscription unsubscribed before reaching caught-up state"))
                }
            }
            continuation.resume(returning: ())

        case .checkpointResponse(let response):
            guard frame.sessionId == self.actorId else {
                tearDownSession(
                    finalStatus: .failed("Inbound CheckpointResponse session_id mismatch"),
                    pendingError: .disconnected("Inbound CheckpointResponse session_id mismatch")
                )
                return
            }
            guard let requestId = frame.requestId,
                  let pending = pendingRequests.removeValue(forKey: requestId) else {
                return
            }
            self.tokenRefreshAttempts = 0
            switch (pending, response) {
            case (.checkpointCreate(let cont), .created(let meta)):
                cont.resume(returning: meta)
            case (.checkpointList(let cont), .listed(let list)):
                cont.resume(returning: list)
            case (.checkpointDelete(let cont), .deleted(let id, let deleted)):
                cont.resume(returning: ArcaCheckpointDeleteResult(checkpointId: id, deleted: deleted))
            default:
                pending.fail(with: ArcaError.invalidCbor("ProtocolError: Mismatched CheckpointResponse variant"))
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

        case .scopeLineage(let predecessor, let seal, let mapBytes):
            let decodedMap: ArcaSuccessorIdMap?
            if let mapBytes {
                do {
                    decodedMap = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(mapBytes)
                } catch {
                    if let requestId = frame.requestId,
                       let pending = pendingRequests.removeValue(forKey: requestId) {
                        pending.fail(with: error)
                    }
                    tearDownSession(
                        finalStatus: .failed("Invalid ScopeLineage successor_id_map: \(error)"),
                        pendingError: .disconnected("Session failed due to invalid ScopeLineage")
                    )
                    return
                }
            } else {
                decodedMap = nil
            }
            let nextLineage = ArcaScopeLineage(
                predecessor: predecessor,
                seal: seal,
                successorIdMapBytes: mapBytes,
                successorIdMap: decodedMap
            )
            guard let requestId = frame.requestId else {
                self.lineage = nextLineage
                emitSnapshot()
                if let onLineage = activeFeedSubscription?.onLineage {
                    do {
                        try onLineage(nextLineage)
                    } catch {
                        // Isolate user callback errors so the WebSocket session stays alive.
                    }
                }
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
            if let requestId = frame.requestId,
               pendingRequests[requestId] == nil,
               consumeSettledBulkTrailingNack(requestId) {
                // Silently drop trailing Nacks from pipelined multi-frame executeBulkCommand
                // frames whose requestId already settled on the first Nack.
                return
            }
            let rejected = ArcaError.relayRejected(nack)
            var mutatedState = false
            if nack.code == "DocumentSealed" {
                mutatedState = applyDocumentSealedDiagnostic(nack.diagnostic)
            }
            var matchingPending: PendingRequest? = nil
            if let requestId = frame.requestId,
               let pending = pendingRequests.removeValue(forKey: requestId) {
                activeReadStreams.removeValue(forKey: requestId)
                if case .feedSubscribe(let sub, _) = pending, activeFeedSubscription === sub {
                    activeFeedSubscription = nil
                }
                matchingPending = pending
                if case .command(_, let candidate, let pipelinedFrames, _) = pending {
                    if pipelinedFrames > 1 {
                        recordSettledBulkRequest(requestId, remainingFrames: pipelinedFrames - 1)
                    }
                    if let candidate,
                       nack.code == "LimitExceeded" || nack.code == "DocumentSealed" {
                        refusedCommandList.append(Data(candidate))
                        mutatedState = true
                    }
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
            if peerPresenceSequences.accept(
                frame.sessionId, sequence: sequence, body: body, previousBody: peerPresence[frame.sessionId]
            ) {
                peerPresence[frame.sessionId] = body
                emitSnapshot(peerId: frame.sessionId, body: body)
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
             .sealRequest, .lineageRequest, .planReapplyRequest,
             .conditionalChangeBatch, .feedSubscribe,
             .bulkCommandStart, .bulkCommandChunk, .bulkCommandCommit,
             .changeGroupStart, .changeGroupChunk, .changeGroupCommit,
             .checkpointRequest, .sealFromCheckpointRequest, .successorIdMapRequest,
             .multiFeedSubscribe, .multiFeedBatch, .multiFeedCursorExpired, .multiFeedUnsubscribe:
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

    func presenceEvents() -> AsyncStream<ArcaPresenceEvent> {
        let id = UUID()
        let (stream, continuation) = AsyncStream<ArcaPresenceEvent>.makeStream(bufferingPolicy: .bufferingNewest(256))
        presenceListeners[id] = continuation
        continuation.onTermination = { [weak self] _ in Task { await self?.removePresenceListener(id) } }
        continuation.yield(presenceEvent())
        return stream
    }

    private func removePresenceListener(_ id: UUID) {
        presenceListeners[id] = nil
    }

    private func presenceEvent(peerId: ArcaId? = nil, body: Data? = nil) -> ArcaPresenceEvent {
        ArcaPresenceEvent(
            sessionId: status == .connected && presenceEnabled ? actorId : nil,
            hash: stateHash, peerId: peerId, body: body
        )
    }

    private func emitSnapshot(peerId: ArcaId? = nil, body: Data? = nil) {
        for listener in presenceListeners.values {
            listener.yield(presenceEvent(peerId: peerId, body: body))
        }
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
