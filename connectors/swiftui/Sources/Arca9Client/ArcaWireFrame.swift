import CryptoKit
import Foundation

/// SPEC-007 wire frame type tags (`specs/007-sync-protocol.md`, `schemas/wire-protocol.cddl`).
public enum ArcaWireFrameType: UInt64, Equatable, Sendable {
    case clientHello = 1
    case serverHello = 2
    case versionSummary = 3
    case catchUpBatch = 4
    case changeBatch = 5
    case snapshotStart = 6
    case snapshotChunk = 7
    case ack = 8
    case nack = 9
    case presenceUpdate = 10
    case ping = 11
    case pong = 12
    case close = 13
    case clientOpen = 14
    case serverOpen = 15
    case commandRequest = 16
    case commandResponse = 17
    case readRequest = 18
    case readResponse = 19
    case patchPush = 20
    case sealRequest = 21
    case lineageRequest = 22
    case scopeLineage = 23
    case planReapplyRequest = 24
    case planReapplyResponse = 25
    case conditionalChangeBatch = 26
    case feedSubscribe = 27
    case feedBatch = 28
    case feedCursorExpired = 29
    case feedUnsubscribe = 30
    case readStreamStart = 31
    case readStreamChunk = 32
    case bulkCommandStart = 33
    case bulkCommandChunk = 34
    case bulkCommandCommit = 35
    case changeGroupStart = 36
    case changeGroupChunk = 37
    case changeGroupCommit = 38
    case checkpointRequest = 39
    case checkpointResponse = 40
    case sealFromCheckpointRequest = 41
    case undoMarkResponse = 42
    case successorIdMapRequest = 43
    case successorIdMapResponse = 44
    case multiFeedSubscribe = 45
    case multiFeedBatch = 46
    case multiFeedCursorExpired = 47
    case multiFeedUnsubscribe = 48
}

/// Thin-client actor mode negotiated via `ClientOpen` options map key `1` (ADR-0029 Q(a)).
public enum ArcaThinActorMode: String, Equatable, Sendable {
    case session = "session"
    case serviceWriter = "service-writer"

    internal var wireCode: UInt64 {
        switch self {
        case .session: return 0
        case .serviceWriter: return 1
        }
    }

    internal init?(wireCode: UInt64) {
        switch wireCode {
        case 0: self = .session
        case 1: self = .serviceWriter
        default: return nil
        }
    }
}

/// Change feed delivery mode (`FeedSubscribe` payload element `1`, ADR-0029 Wave 4).
public enum ArcaFeedMode: String, Equatable, Sendable {
    case changes = "changes"
    case metadataOnly = "metadata-only"

    internal var wireCode: UInt64 {
        switch self {
        case .changes: return 0
        case .metadataOnly: return 1
        }
    }

    internal init?(wireCode: UInt64) {
        switch wireCode {
        case 0: self = .changes
        case 1: self = .metadataOnly
        default: return nil
        }
    }
}

/// Structured attribution metadata on `FeedEntry` and `MultiFeedEvent` (`0.1.0-alpha.5` Item 9).
public struct ArcaChangeAttribution: Equatable, Sendable {
    public let principalId: String?
    public let origin: String?
    public let actingFor: String?

    public init(principalId: String? = nil, origin: String? = nil, actingFor: String? = nil) {
        self.principalId = principalId
        self.origin = origin
        self.actingFor = actingFor
    }
}

/// One event in a `MultiFeedBatch` (frame `46`, `0.1.0-alpha.5` Item 4).
public enum ArcaMultiFeedEvent: Equatable, Sendable {
    case change(
        globalCursor: UInt64,
        documentId: ArcaId,
        scopeId: ArcaId,
        scopeCursor: UInt64,
        changeId: ArcaStateHash,
        actorId: ArcaId,
        actorSequence: UInt64,
        transactionId: ArcaId,
        canonicalBytes: Data?,
        attribution: ArcaChangeAttribution?
    )
    case scopeSealed(
        globalCursor: UInt64,
        documentId: ArcaId,
        scopeId: ArcaId,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        sealedStateHash: ArcaStateHash,
        isCheckpointRestore: Bool
    )
    case scopePurged(
        globalCursor: UInt64,
        documentId: ArcaId,
        scopeId: ArcaId
    )
}

/// One durable change entry emitted in `FeedBatch` (`feed-entry`, ADR-0029 Wave 4).
public struct ArcaFeedEntry: Equatable, Sendable {
    public let ingestCursor: UInt64
    public let changeId: ArcaStateHash
    public let actorId: ArcaId
    public let actorSequence: UInt64
    public let transactionId: ArcaId
    public let canonicalBytes: Data?
    public let attribution: ArcaChangeAttribution?

    public init(
        ingestCursor: UInt64,
        changeId: ArcaStateHash,
        actorId: ArcaId,
        actorSequence: UInt64,
        transactionId: ArcaId,
        canonicalBytes: Data?,
        attribution: ArcaChangeAttribution? = nil
    ) {
        self.ingestCursor = ingestCursor
        self.changeId = changeId
        self.actorId = actorId
        self.actorSequence = actorSequence
        self.transactionId = transactionId
        self.canonicalBytes = canonicalBytes
        self.attribution = attribution
    }
}

/// Named checkpoint metadata returned by `CheckpointResponse` (`checkpoint-metadata`, ADR-0029 Wave 4).
public struct ArcaCheckpointMetadata: Equatable, Sendable {
    public let checkpointId: ArcaId
    public let snapshotGeneration: UInt64
    public let stateHash: ArcaStateHash
    public let ingestCursor: UInt64
    public let label: String
    public let createdBy: String?
    public let createdAtUnixSecs: UInt64

    public init(
        checkpointId: ArcaId,
        snapshotGeneration: UInt64,
        stateHash: ArcaStateHash,
        ingestCursor: UInt64,
        label: String,
        createdBy: String?,
        createdAtUnixSecs: UInt64
    ) {
        self.checkpointId = checkpointId
        self.snapshotGeneration = snapshotGeneration
        self.stateHash = stateHash
        self.ingestCursor = ingestCursor
        self.label = label
        self.createdBy = createdBy
        self.createdAtUnixSecs = createdAtUnixSecs
    }
}

/// Checkpoint request variants (`CheckpointRequest` frame 39, ADR-0029 Wave 4).
public enum ArcaWireCheckpointRequest: Equatable, Sendable {
    case create(label: String)
    case list
    case delete(checkpointId: ArcaId)
}

/// Checkpoint response variants (`CheckpointResponse` frame 40, ADR-0029 Wave 4).
public enum ArcaWireCheckpointResponse: Equatable, Sendable {
    case created(ArcaCheckpointMetadata)
    case listed([ArcaCheckpointMetadata])
    case deleted(checkpointId: ArcaId, deleted: Bool)
}

/// Artifact kinds negotiated at Hello and named by `UnsupportedArtifactVersion`
/// Nacks (`schemas/wire-protocol.cddl#artifact-kind`).
public enum ArcaNegotiatedArtifact: UInt64, Equatable, Sendable {
    case changeBody = 1
    case canonicalState = 2
    case snapshotBlob = 3
    case syncProtocolFrame = 4
}

/// Catch-up mode requested in `VersionSummary` (`schemas/wire-protocol.cddl#catch-up-mode`).
public enum ArcaCatchUpMode: UInt64, Equatable, Sendable {
    case auto = 0
    case snapshot = 1
}

/// One `[actor-id, actor-seq]` entry in `VersionSummary.actor_max` or `canonical-state.actor_max`.
public struct ArcaActorMaxEntry: Equatable, Sendable {
    public let actorId: ArcaId
    public let sequence: UInt64

    public init(actorId: ArcaId, sequence: UInt64) {
        self.actorId = actorId
        self.sequence = sequence
    }
}

/// Artifact tuple `(change-body, canonical-state, snapshot-blob)` carried by
/// ClientHello offers and the ServerHello selection.
public struct ArcaArtifactTuple: Equatable, Sendable {
    /// The single executable tuple of the current contract (ADR-0021,
    /// `schemas/contract-versions.json` `sync-protocol-frame` `executable_tuple`).
    public static let executable = ArcaArtifactTuple(
        changeBodyVersion: 2,
        canonicalStateEpoch: 4,
        snapshotBlobVersion: 4
    )

    public let changeBodyVersion: UInt16
    public let canonicalStateEpoch: UInt16
    public let snapshotBlobVersion: UInt16

    public init(changeBodyVersion: UInt16, canonicalStateEpoch: UInt16, snapshotBlobVersion: UInt16) {
        self.changeBodyVersion = changeBodyVersion
        self.canonicalStateEpoch = canonicalStateEpoch
        self.snapshotBlobVersion = snapshotBlobVersion
    }
}

/// The state-profile-id grammar of the wire. The executed set is not here: a connector reads it from
/// the runtime (`ArcaRuntimeHandle.stateProfiles()`, the `arca_runtime_state_profiles` accessor) and
/// keeps no copy of it.
public enum ArcaStateProfile {
    /// The state-profile-id grammar of the wire (ADR-0022 decision 6): the type-id grammar, at most
    /// 128 ASCII bytes. The executed set is checked at admission, not here.
    public static func isIdentifier(_ value: String) -> Bool {
        let bytes = Array(value.utf8)
        guard !bytes.isEmpty, bytes.count <= 128 else { return false }
        let segments = value.split(separator: ".", omittingEmptySubsequences: false)
        guard segments.count >= 2 else { return false }
        return segments.allSatisfy { segment in
            let parts = Array(segment.utf8)
            guard let first = parts.first, first >= 0x61, first <= 0x7a else { return false }
            return parts.allSatisfy { byte in
                (byte >= 0x61 && byte <= 0x7a) || (byte >= 0x30 && byte <= 0x39) || byte == 0x2d
            }
        }
    }
}

/// Nack payload (`schemas/wire-protocol.cddl#nack-frame`).
///
/// The initializer enforces the code-dependent field rules of the contract:
/// `UnsupportedArtifactVersion` requires an artifact and non-empty canonical
/// version sets; `ComponentRegistryMismatch` requires the room's official
/// SHA-256 and no profiles; `UnsupportedStateProfile` requires profiles and no
/// official SHA-256; every other code uses null and empty fields.
public struct ArcaWireNack: Equatable, Sendable, CustomStringConvertible {
    public static let unsupportedArtifactVersionCode = "UnsupportedArtifactVersion"
    public static let componentRegistryMismatchCode = "ComponentRegistryMismatch"
    public static let unsupportedStateProfileCode = "UnsupportedStateProfile"

    public let code: String
    public let diagnostic: String
    public let artifact: ArcaNegotiatedArtifact?
    public let offeredVersions: [UInt16]
    public let supportedVersions: [UInt16]
    public let requiredStateProfiles: [String]
    public let requiredOfficialRegistry: ArcaStateHash?

    public init(
        code: String,
        diagnostic: String,
        artifact: ArcaNegotiatedArtifact? = nil,
        offeredVersions: [UInt16] = [],
        supportedVersions: [UInt16] = [],
        requiredStateProfiles: [String] = [],
        requiredOfficialRegistry: ArcaStateHash? = nil
    ) throws {
        let unsupported = code == Self.unsupportedArtifactVersionCode
        guard unsupported == (artifact != nil),
              unsupported != offeredVersions.isEmpty,
              unsupported != supportedVersions.isEmpty else {
            throw ArcaError.invalidCbor("Nack artifact fields do not match code \(code)")
        }
        try ArcaWireFrame.validateCanonicalVersions(offeredVersions, allowEmpty: !unsupported, label: "offered-versions")
        try ArcaWireFrame.validateCanonicalVersions(supportedVersions, allowEmpty: !unsupported, label: "supported-versions")
        try ArcaWireFrame.validateStateProfiles(requiredStateProfiles, allowEmpty: true, label: "required-state-profiles")
        let pairingValid: Bool
        switch code {
        case Self.componentRegistryMismatchCode:
            pairingValid = requiredOfficialRegistry != nil && requiredStateProfiles.isEmpty
        case Self.unsupportedStateProfileCode:
            pairingValid = requiredOfficialRegistry == nil && !requiredStateProfiles.isEmpty
        default:
            pairingValid = requiredOfficialRegistry == nil && requiredStateProfiles.isEmpty
        }
        guard pairingValid else {
            throw ArcaError.invalidCbor("Nack registry and profile fields do not match code \(code)")
        }
        self.code = code
        self.diagnostic = diagnostic
        self.artifact = artifact
        self.offeredVersions = offeredVersions
        self.supportedVersions = supportedVersions
        self.requiredStateProfiles = requiredStateProfiles
        self.requiredOfficialRegistry = requiredOfficialRegistry
    }

    public var description: String {
        "\(code): \(diagnostic)"
    }
}

/// Thin-client command request variants (`schemas/wire-protocol.cddl#command-request-payload`).
public enum ArcaWireCommandRequest: Equatable, Sendable {
    case execute(commandBytes: Data, undoable: Bool, undoGroup: String?)
    case undo
    case redo
    case closeUndoGroup
    case executeReapplyPlan(planBytes: Data, undoable: Bool, undoGroup: String?)
    case createUndoMark
    case undoToMark(markId: UInt64)
}

/// Thin-client read request variants (`schemas/wire-protocol.cddl#read-request-payload`).
public enum ArcaWireReadRequest: Equatable, Sendable {
    case query(queryBytes: Data)
    case registryKeys
    case budgetReport
    case asOfCheckpoint(checkpointId: ArcaId, queryBytes: Data)
}

/// Re-application planning request variants (`schemas/wire-protocol.cddl#plan-reapply-request-payload`).
public enum ArcaWirePlanReapplyRequest: Equatable, Sendable {
    case changes([Data])
    case commands([Data])
}

/// SPEC-007 frame payload (`specs/007-sync-protocol.md`, `schemas/wire-protocol.cddl#frame`).
public enum ArcaWireFramePayload: Equatable, Sendable {
    case clientHello(
        maxFrameBytes: UInt64,
        presence: Bool,
        changeBodyVersions: [UInt16],
        canonicalStateEpochs: [UInt16],
        snapshotBlobVersions: [UInt16],
        officialRegistry: ArcaStateHash,
        stateProfiles: [String],
        deviceId: String? = nil
    )
    case serverHello(
        maxFrameBytes: UInt64,
        presence: Bool,
        artifacts: ArcaArtifactTuple,
        stateHash: ArcaStateHash,
        officialRegistry: ArcaStateHash,
        stateProfiles: [String],
        assignedActorId: ArcaId? = nil
    )
    case versionSummary(mode: ArcaCatchUpMode, actorMax: [ArcaActorMaxEntry], heads: [ArcaStateHash])
    case catchUpBatch(changes: [Data], done: Bool, stateHash: ArcaStateHash)
    case changeBatch(changes: [Data], clientOperationId: String? = nil)
    case snapshotStart(generation: UInt64, snapshotBlobHash: ArcaStateHash, totalBytes: UInt64, stateHash: ArcaStateHash)
    case snapshotChunk(offset: UInt64, data: Data, done: Bool)
    case ack(durableIds: [ArcaStateHash], existingIds: [ArcaStateHash])
    case nack(ArcaWireNack)
    case presenceUpdate(sequence: UInt64, body: Data)
    case ping
    case pong
    case close
    case clientOpen(maxFrameBytes: UInt64, presence: Bool, deviceId: String? = nil, actorMode: ArcaThinActorMode = .session)
    case serverOpen(maxFrameBytes: UInt64, presence: Bool, stateHash: ArcaStateHash, registryKeys: Data)
    case commandRequest(ArcaWireCommandRequest)
    case commandResponse(
        changeId: ArcaStateHash?,
        stateHash: ArcaStateHash,
        patches: Data,
        created: Data,
        canUndo: Bool,
        canRedo: Bool
    )
    case readRequest(ArcaWireReadRequest)
    case readResponse(
        stateHash: ArcaStateHash,
        viewBytes: Data,
        ingestCursor: UInt64? = nil,
        logId: ArcaId? = nil,
        globalFeedCursor: UInt64? = nil
    )
    case patchPush(changeIds: [ArcaStateHash], stateHash: ArcaStateHash, patches: Data)
    case sealRequest(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        expectedStateHash: ArcaStateHash? = nil,
        expectedCursor: UInt64? = nil
    )
    case lineageRequest
    case scopeLineage(predecessor: ArcaPredecessorLink?, seal: ArcaDocumentSeal?, successorIdMapBytes: Data? = nil)
    case planReapplyRequest(ArcaWirePlanReapplyRequest)
    case planReapplyResponse(planBytes: Data)
    case conditionalChangeBatch(
        changes: [Data],
        preconditions: [ArcaHostPrecondition],
        clientOperationId: String? = nil
    )
    case feedSubscribe(
        afterCursor: UInt64?,
        mode: ArcaFeedMode,
        maxBatchChanges: UInt64,
        expectedLogId: ArcaId? = nil
    )
    case feedBatch(
        entries: [ArcaFeedEntry],
        nextCursor: UInt64,
        caughtUp: Bool,
        stateHash: ArcaStateHash,
        logId: ArcaId? = nil
    )
    case feedCursorExpired(
        prunedThroughCursor: UInt64,
        latestCursor: UInt64,
        stateHash: ArcaStateHash,
        logId: ArcaId? = nil
    )
    case feedUnsubscribe
    case readStreamStart(
        stateHash: ArcaStateHash,
        totalBytes: UInt64,
        viewSha256: ArcaStateHash,
        ingestCursor: UInt64? = nil,
        logId: ArcaId? = nil,
        globalFeedCursor: UInt64? = nil
    )
    case readStreamChunk(offset: UInt64, data: Data, done: Bool)
    case bulkCommandStart(uploadId: UInt64, totalBytes: UInt64, sha256: ArcaStateHash, undoable: Bool, undoGroup: String?)
    case bulkCommandChunk(uploadId: UInt64, offset: UInt64, data: Data, done: Bool)
    case bulkCommandCommit(uploadId: UInt64)
    case changeGroupStart(
        groupId: ArcaId,
        totalChanges: UInt64,
        totalBytes: UInt64,
        preconditions: [ArcaHostPrecondition]? = nil,
        clientOperationId: String? = nil
    )
    case changeGroupChunk(groupId: ArcaId, index: UInt64, changes: [Data], done: Bool)
    case changeGroupCommit(groupId: ArcaId)
    case checkpointRequest(ArcaWireCheckpointRequest)
    case checkpointResponse(ArcaWireCheckpointResponse)
    case sealFromCheckpointRequest(
        checkpointId: ArcaId,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        expectedStateHash: ArcaStateHash? = nil,
        expectedCursor: UInt64? = nil,
        sourceScopeId: ArcaId? = nil
    )
    case undoMarkResponse(
        markId: UInt64,
        undoDepth: UInt64,
        redoDepth: UInt64,
        changeIds: [ArcaStateHash],
        stateHash: ArcaStateHash,
        patches: Data,
        canUndo: Bool,
        canRedo: Bool
    )
    case successorIdMapRequest
    case successorIdMapResponse(
        sealedStateHash: ArcaStateHash,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        mapBytes: Data
    )
    case multiFeedSubscribe(
        afterCursor: UInt64?,
        mode: ArcaFeedMode,
        maxBatchEvents: UInt64,
        expectedLogId: ArcaId? = nil
    )
    case multiFeedBatch(
        events: [ArcaMultiFeedEvent],
        nextCursor: UInt64,
        caughtUp: Bool,
        logId: ArcaId
    )
    case multiFeedCursorExpired(
        prunedThroughCursor: UInt64,
        latestCursor: UInt64,
        logId: ArcaId
    )
    case multiFeedUnsubscribe

    public var frameType: ArcaWireFrameType {
        switch self {
        case .clientHello:
            return .clientHello
        case .serverHello:
            return .serverHello
        case .versionSummary:
            return .versionSummary
        case .catchUpBatch:
            return .catchUpBatch
        case .changeBatch:
            return .changeBatch
        case .snapshotStart:
            return .snapshotStart
        case .snapshotChunk:
            return .snapshotChunk
        case .ack:
            return .ack
        case .nack:
            return .nack
        case .presenceUpdate:
            return .presenceUpdate
        case .ping:
            return .ping
        case .pong:
            return .pong
        case .close:
            return .close
        case .clientOpen:
            return .clientOpen
        case .serverOpen:
            return .serverOpen
        case .commandRequest:
            return .commandRequest
        case .commandResponse:
            return .commandResponse
        case .readRequest:
            return .readRequest
        case .readResponse:
            return .readResponse
        case .patchPush:
            return .patchPush
        case .sealRequest:
            return .sealRequest
        case .lineageRequest:
            return .lineageRequest
        case .scopeLineage:
            return .scopeLineage
        case .planReapplyRequest:
            return .planReapplyRequest
        case .planReapplyResponse:
            return .planReapplyResponse
        case .conditionalChangeBatch:
            return .conditionalChangeBatch
        case .feedSubscribe:
            return .feedSubscribe
        case .feedBatch:
            return .feedBatch
        case .feedCursorExpired:
            return .feedCursorExpired
        case .feedUnsubscribe:
            return .feedUnsubscribe
        case .readStreamStart:
            return .readStreamStart
        case .readStreamChunk:
            return .readStreamChunk
        case .bulkCommandStart:
            return .bulkCommandStart
        case .bulkCommandChunk:
            return .bulkCommandChunk
        case .bulkCommandCommit:
            return .bulkCommandCommit
        case .changeGroupStart:
            return .changeGroupStart
        case .changeGroupChunk:
            return .changeGroupChunk
        case .changeGroupCommit:
            return .changeGroupCommit
        case .checkpointRequest:
            return .checkpointRequest
        case .checkpointResponse:
            return .checkpointResponse
        case .sealFromCheckpointRequest:
            return .sealFromCheckpointRequest
        case .undoMarkResponse:
            return .undoMarkResponse
        case .successorIdMapRequest:
            return .successorIdMapRequest
        case .successorIdMapResponse:
            return .successorIdMapResponse
        case .multiFeedSubscribe:
            return .multiFeedSubscribe
        case .multiFeedBatch:
            return .multiFeedBatch
        case .multiFeedCursorExpired:
            return .multiFeedCursorExpired
        case .multiFeedUnsubscribe:
            return .multiFeedUnsubscribe
        }
    }
}

/// SPEC-007 8-key canonical CBOR wire frame (`specs/007-sync-protocol.md`, `schemas/wire-protocol.cddl`).
public struct ArcaWireFrame: Equatable, Sendable {
    /// The single `sync-protocol-frame` version of the current contract (ADR-0021).
    public static let supportedProtocolVersion: UInt16 = 4
    public static let defaultMaxFrameBytes: UInt64 = 4 * 1024 * 1024
    public static let maxSnapshotChunkDataBytes: Int = 16_777_216
    public static let maxReadStreamBytes: UInt64 = 128 * 1024 * 1024
    public static let maxDeviceIdBytes: Int = 128
    public static let maxCheckpointLabelBytes: Int = 128
    public static let maxFeedBatchChanges: UInt64 = 1024
    public static let defaultFeedBatchChanges: UInt64 = 128
    private static let snapshotBlobDomainPrefix = Data("collab-runtime/snapshot-blob/v4\0".utf8)
    private static let changeIdDomainPrefix = Data("collab-runtime/change/v2\0".utf8)

    /// Computes the domain-separated SHA-256 digest over `"collab-runtime/snapshot-blob/v4\0" + snapshotBytes`.
    public static func computeSnapshotBlobHash(_ snapshotBytes: Data) -> ArcaStateHash {
        var hasher = SHA256()
        hasher.update(data: Self.snapshotBlobDomainPrefix)
        hasher.update(data: snapshotBytes)
        let digest = Array(hasher.finalize())
        do {
            return try ArcaStateHash(bytes: digest)
        } catch {
            preconditionFailure("SHA256 digest must be 32 bytes")
        }
    }

    /// Computes the domain-separated SHA-256 `ChangeId` over `"collab-runtime/change/v2\0" + changeBytes`.
    public static func computeChangeId(_ changeBytes: Data) -> ArcaStateHash {
        var hasher = SHA256()
        hasher.update(data: Self.changeIdDomainPrefix)
        hasher.update(data: changeBytes)
        let digest = Array(hasher.finalize())
        do {
            return try ArcaStateHash(bytes: digest)
        } catch {
            preconditionFailure("SHA256 digest must be 32 bytes")
        }
    }

    public var protocolVersion: UInt16
    public var frameType: ArcaWireFrameType
    public var sessionId: ArcaId
    public var documentId: ArcaId
    public var scopeId: ArcaId?
    public var requestId: UInt64?
    public var payload: ArcaWireFramePayload
    public var checksum: Data?

    public init(
        protocolVersion: UInt16 = Self.supportedProtocolVersion,
        frameType: ArcaWireFrameType,
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId?,
        requestId: UInt64?,
        payload: ArcaWireFramePayload,
        checksum: Data? = nil
    ) {
        self.protocolVersion = protocolVersion
        self.frameType = frameType
        self.sessionId = sessionId
        self.documentId = documentId
        self.scopeId = scopeId
        self.requestId = requestId
        self.payload = payload
        self.checksum = checksum
    }

    /// ClientHello offering exactly the executable artifact tuple, attesting the
    /// official registry SHA-256, and listing the state profiles that the runtime executes
    /// (`ArcaRuntimeHandle.stateProfiles()`).
    public static func clientHello(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        officialRegistry: ArcaStateHash,
        stateProfiles: [String],
        requestId: UInt64 = 1,
        maxFrameBytes: UInt64 = Self.defaultMaxFrameBytes,
        presence: Bool = true,
        deviceId: String? = nil
    ) -> ArcaWireFrame {
        let tuple = ArcaArtifactTuple.executable
        return ArcaWireFrame(
            frameType: .clientHello,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .clientHello(
                maxFrameBytes: maxFrameBytes,
                presence: presence,
                changeBodyVersions: [tuple.changeBodyVersion],
                canonicalStateEpochs: [tuple.canonicalStateEpoch],
                snapshotBlobVersions: [tuple.snapshotBlobVersion],
                officialRegistry: officialRegistry,
                stateProfiles: stateProfiles,
                deviceId: deviceId
            )
        )
    }

    public static func versionSummary(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        mode: ArcaCatchUpMode = .auto,
        actorMax: [ArcaActorMaxEntry],
        heads: [ArcaStateHash]
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .versionSummary,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .versionSummary(mode: mode, actorMax: actorMax, heads: heads)
        )
    }

    public static func catchUpBatch(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        changes: [Data],
        done: Bool,
        stateHash: ArcaStateHash
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .catchUpBatch,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .catchUpBatch(changes: changes, done: done, stateHash: stateHash)
        )
    }

    public static func changeBatch(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        changes: [Data]
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .changeBatch,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .changeBatch(changes: changes)
        )
    }

    public static func snapshotStart(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        generation: UInt64,
        snapshotBlobHash: ArcaStateHash,
        totalBytes: UInt64,
        stateHash: ArcaStateHash
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .snapshotStart,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .snapshotStart(
                generation: generation,
                snapshotBlobHash: snapshotBlobHash,
                totalBytes: totalBytes,
                stateHash: stateHash
            )
        )
    }

    public static func snapshotChunk(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        offset: UInt64,
        data: Data,
        done: Bool
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .snapshotChunk,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .snapshotChunk(offset: offset, data: data, done: done)
        )
    }

    public static func presenceUpdate(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        sequence: UInt64,
        body: Data
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .presenceUpdate,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: nil,
            payload: .presenceUpdate(sequence: sequence, body: body)
        )
    }

    public static func ping(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .ping,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .ping
        )
    }

    public static func pong(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .pong,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .pong
        )
    }

    public static func close(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .close,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: nil,
            payload: .close
        )
    }

    public static func clientOpen(
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64 = 1,
        maxFrameBytes: UInt64 = Self.defaultMaxFrameBytes,
        presence: Bool = true,
        deviceId: String? = nil,
        actorMode: ArcaThinActorMode = .session
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .clientOpen,
            sessionId: .zero,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .clientOpen(
                maxFrameBytes: maxFrameBytes,
                presence: presence,
                deviceId: deviceId,
                actorMode: actorMode
            )
        )
    }

    public static func commandExecute(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        commandBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandRequest(.execute(commandBytes: commandBytes, undoable: undoable, undoGroup: undoGroup))
        )
    }

    public static func commandUndo(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandRequest(.undo)
        )
    }

    public static func commandRedo(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandRequest(.redo)
        )
    }

    public static func commandCloseUndoGroup(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandRequest(.closeUndoGroup)
        )
    }

    public static func readQuery(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        queryBytes: Data
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .readRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .readRequest(.query(queryBytes: queryBytes))
        )
    }

    public static func readRegistryKeys(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .readRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .readRequest(.registryKeys)
        )
    }

    public static func commandExecuteReapplyPlan(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        planBytes: Data,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandRequest(.executeReapplyPlan(planBytes: Data(planBytes), undoable: undoable, undoGroup: undoGroup))
        )
    }

    public static func commandCreateUndoMark(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandRequest(.createUndoMark)
        )
    }

    public static func commandUndoToMark(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        markId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandRequest(.undoToMark(markId: markId))
        )
    }

    public static func readBudgetReport(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .readRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .readRequest(.budgetReport)
        )
    }

    public static func readAsOfCheckpoint(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        checkpointId: ArcaId,
        queryBytes: Data
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .readRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .readRequest(.asOfCheckpoint(checkpointId: checkpointId, queryBytes: Data(queryBytes)))
        )
    }

    public static func conditionalChangeBatch(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        changes: [Data],
        preconditions: [ArcaHostPrecondition]
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .conditionalChangeBatch,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .conditionalChangeBatch(changes: changes.map { Data($0) }, preconditions: preconditions)
        )
    }

    public static func feedSubscribe(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        afterCursor: UInt64? = nil,
        mode: ArcaFeedMode = .changes,
        maxBatchChanges: UInt64 = Self.defaultFeedBatchChanges
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .feedSubscribe,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .feedSubscribe(afterCursor: afterCursor, mode: mode, maxBatchChanges: maxBatchChanges)
        )
    }

    public static func feedUnsubscribe(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .feedUnsubscribe,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .feedUnsubscribe
        )
    }

    public static func bulkCommandStart(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        uploadId: UInt64,
        totalBytes: UInt64,
        sha256: ArcaStateHash,
        undoable: Bool = true,
        undoGroup: String? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .bulkCommandStart,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .bulkCommandStart(
                uploadId: uploadId,
                totalBytes: totalBytes,
                sha256: sha256,
                undoable: undoable,
                undoGroup: undoGroup
            )
        )
    }

    public static func bulkCommandChunk(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        uploadId: UInt64,
        offset: UInt64,
        data: Data,
        done: Bool
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .bulkCommandChunk,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .bulkCommandChunk(uploadId: uploadId, offset: offset, data: Data(data), done: done)
        )
    }

    public static func bulkCommandCommit(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        uploadId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .bulkCommandCommit,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .bulkCommandCommit(uploadId: uploadId)
        )
    }

    public static func changeGroupStart(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        groupId: ArcaId,
        totalChanges: UInt64,
        totalBytes: UInt64,
        preconditions: [ArcaHostPrecondition]? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .changeGroupStart,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .changeGroupStart(
                groupId: groupId,
                totalChanges: totalChanges,
                totalBytes: totalBytes,
                preconditions: preconditions
            )
        )
    }

    public static func changeGroupChunk(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        groupId: ArcaId,
        index: UInt64,
        changes: [Data],
        done: Bool
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .changeGroupChunk,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .changeGroupChunk(groupId: groupId, index: index, changes: changes.map { Data($0) }, done: done)
        )
    }

    public static func changeGroupCommit(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        groupId: ArcaId
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .changeGroupCommit,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .changeGroupCommit(groupId: groupId)
        )
    }

    public static func checkpointCreate(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        label: String
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .checkpointRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .checkpointRequest(.create(label: label))
        )
    }

    public static func checkpointList(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .checkpointRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .checkpointRequest(.list)
        )
    }

    public static func checkpointDelete(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        checkpointId: ArcaId
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .checkpointRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .checkpointRequest(.delete(checkpointId: checkpointId))
        )
    }

    public static func sealFromCheckpointRequest(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        checkpointId: ArcaId,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        expectedStateHash: ArcaStateHash? = nil,
        expectedCursor: UInt64? = nil,
        sourceScopeId: ArcaId? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .sealFromCheckpointRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .sealFromCheckpointRequest(
                checkpointId: checkpointId,
                successorDocumentId: successorDocumentId,
                successorScopeId: successorScopeId,
                expectedStateHash: expectedStateHash,
                expectedCursor: expectedCursor,
                sourceScopeId: sourceScopeId
            )
        )
    }

    public static func successorIdMapRequest(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .successorIdMapRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .successorIdMapRequest
        )
    }

    public static func sealRequest(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        expectedStateHash: ArcaStateHash? = nil,
        expectedCursor: UInt64? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .sealRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .sealRequest(
                successorDocumentId: successorDocumentId,
                successorScopeId: successorScopeId,
                expectedStateHash: expectedStateHash,
                expectedCursor: expectedCursor
            )
        )
    }

    public static func lineageRequest(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .lineageRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .lineageRequest
        )
    }

    public static func scopeLineage(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64?,
        predecessor: ArcaPredecessorLink?,
        seal: ArcaDocumentSeal?,
        successorIdMapBytes: Data? = nil
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .scopeLineage,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .scopeLineage(predecessor: predecessor, seal: seal, successorIdMapBytes: successorIdMapBytes)
        )
    }

    public static func planReapplyChanges(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        changes: [Data]
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .planReapplyRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .planReapplyRequest(.changes(changes.map { Data($0) }))
        )
    }

    public static func planReapplyCommands(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        commands: [Data]
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .planReapplyRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .planReapplyRequest(.commands(commands.map { Data($0) }))
        )
    }

    public static func planReapplyResponse(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        planBytes: Data
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .planReapplyResponse,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .planReapplyResponse(planBytes: Data(planBytes))
        )
    }

    /// Validates a ServerHello against the ClientHello it answers: identical
    /// headers, the executable artifact tuple offered by the client, the same
    /// official registry SHA-256 (rule H5), and a room profile set that the
    /// client executes (rule H5).
    public func validateServerHello(against clientHello: ArcaWireFrame) throws {
        guard case .clientHello(_, _, let offeredChange, let offeredEpoch, let offeredSnapshot, let offeredRegistry, let offeredProfiles, _) =
            clientHello.payload else {
            throw ArcaError.invalidCbor("ClientHello frame does not carry a ClientHello payload")
        }
        guard case .serverHello(_, _, let selected, _, let requiredRegistry, let roomProfiles, _) = payload else {
            throw ArcaError.invalidCbor("ServerHello frame does not carry a ServerHello payload")
        }
        let executable = ArcaArtifactTuple.executable
        guard clientHello.protocolVersion == Self.supportedProtocolVersion,
              clientHello.frameType == .clientHello,
              protocolVersion == Self.supportedProtocolVersion,
              frameType == .serverHello,
              sessionId == clientHello.sessionId,
              documentId == clientHello.documentId,
              scopeId == clientHello.scopeId,
              requestId == clientHello.requestId,
              selected == executable,
              offeredChange.contains(executable.changeBodyVersion),
              offeredEpoch.contains(executable.canonicalStateEpoch),
              offeredSnapshot.contains(executable.snapshotBlobVersion) else {
            throw ArcaError.invalidCbor("Server selected an unoffered or non-executable artifact tuple")
        }
        guard offeredRegistry == requiredRegistry else {
            throw ArcaError.invalidCbor(
                "ComponentRegistryMismatch: official registry \(requiredRegistry.hex) differs from the offered \(offeredRegistry.hex)"
            )
        }
        let missing = roomProfiles.filter { !offeredProfiles.contains($0) }
        guard missing.isEmpty else {
            throw ArcaError.invalidCbor(
                "UnsupportedStateProfile: room state profiles the client does not execute: \(missing.joined(separator: ", "))"
            )
        }
    }

    public func encode() throws -> Data {
        guard protocolVersion == Self.supportedProtocolVersion else {
            throw ArcaError.invalidCbor("Unsupported wire protocol version \(protocolVersion)")
        }
        guard frameType == payload.frameType else {
            throw ArcaError.invalidCbor("Frame type \(frameType) does not match payload \(payload.frameType)")
        }
        let payloadValue = try encodePayload()
        let mapEntries: [(ArcaCborCodec.Value, ArcaCborCodec.Value)] = [
            (.text("protocol_version"), .uint(UInt64(protocolVersion))),
            (.text("frame_type"), .uint(frameType.rawValue)),
            (.text("session_id"), .bytes(sessionId.data)),
            (.text("document_id"), .bytes(documentId.data)),
            (.text("scope_id"), scopeId.map { .bytes($0.data) } ?? .null),
            (.text("request_id"), requestId.map { .uint($0) } ?? .null),
            (.text("payload"), payloadValue),
            (.text("checksum"), checksum.map { .bytes($0) } ?? .null),
        ]
        return ArcaCborCodec.encodeValue(.map(mapEntries))
    }

    private func encodePayload() throws -> ArcaCborCodec.Value {
        switch payload {
        case .clientHello(
            let maxFrameBytes,
            let presence,
            let changeBodyVersions,
            let canonicalStateEpochs,
            let snapshotBlobVersions,
            let officialRegistry,
            let stateProfiles,
            let deviceId
        ):
            try Self.validateCanonicalVersions(changeBodyVersions, allowEmpty: false, label: "change-body-versions")
            try Self.validateCanonicalVersions(canonicalStateEpochs, allowEmpty: false, label: "canonical-state-epochs")
            try Self.validateCanonicalVersions(snapshotBlobVersions, allowEmpty: false, label: "snapshot-blob-versions")
            try Self.validateStateProfiles(stateProfiles, allowEmpty: false, label: "state-profiles")
            var items: [ArcaCborCodec.Value] = [
                .uint(maxFrameBytes),
                .bool(presence),
                Self.encodeVersions(changeBodyVersions),
                Self.encodeVersions(canonicalStateEpochs),
                Self.encodeVersions(snapshotBlobVersions),
                .bytes(officialRegistry.data),
                Self.encodeStateProfiles(stateProfiles),
            ]
            if let deviceId {
                try Self.validateDeviceId(deviceId)
                items.append(.map([(.uint(0), .text(deviceId))]))
            }
            return .array(items)
        case .serverHello(
            let maxFrameBytes,
            let presence,
            let artifacts,
            let stateHash,
            let officialRegistry,
            let stateProfiles,
            let assignedActorId
        ):
            try Self.validateStateProfiles(stateProfiles, allowEmpty: false, label: "state-profiles")
            var items: [ArcaCborCodec.Value] = [
                .uint(maxFrameBytes),
                .bool(presence),
                .uint(UInt64(artifacts.changeBodyVersion)),
                .uint(UInt64(artifacts.canonicalStateEpoch)),
                .uint(UInt64(artifacts.snapshotBlobVersion)),
                .bytes(stateHash.data),
                .bytes(officialRegistry.data),
                Self.encodeStateProfiles(stateProfiles),
            ]
            if let assignedActorId {
                guard !assignedActorId.isZero else {
                    throw ArcaError.invalidCbor("ServerHello assigned_actor_id must be non-zero")
                }
                items.append(.bytes(assignedActorId.data))
            }
            return .array(items)
        case .versionSummary(let mode, let actorMax, let heads):
            try Self.validateCanonicalActorMax(actorMax, label: "VersionSummary.actor_max")
            try Self.validateCanonicalHeads(heads, label: "VersionSummary.heads")
            return .array([
                .uint(mode.rawValue),
                .array(actorMax.map { .array([.bytes($0.actorId.data), .uint($0.sequence)]) }),
                .array(heads.map { .bytes($0.data) }),
            ])
        case .catchUpBatch(let changes, let done, let stateHash):
            return .array([
                .array(changes.map { .bytes($0) }),
                .bool(done),
                .bytes(stateHash.data),
            ])
        case .changeBatch(let changes, let clientOperationId):
            if let clientOp = clientOperationId {
                return .array([.array(changes.map { .bytes($0) }), .text(clientOp)])
            }
            return .array(changes.map { .bytes($0) })
        case .snapshotStart(let generation, let snapshotBlobHash, let totalBytes, let stateHash):
            guard totalBytes >= 1 else {
                throw ArcaError.invalidCbor("SnapshotStart totalBytes must be >= 1")
            }
            return .array([
                .uint(generation),
                .bytes(snapshotBlobHash.data),
                .uint(totalBytes),
                .bytes(stateHash.data),
            ])
        case .snapshotChunk(let offset, let data, let done):
            guard (1...Self.maxSnapshotChunkDataBytes).contains(data.count) else {
                throw ArcaError.invalidCbor(
                    "SnapshotChunk data length \(data.count) must be within 1...\(Self.maxSnapshotChunkDataBytes)"
                )
            }
            return .array([
                .uint(offset),
                .bytes(data),
                .bool(done),
            ])
        case .ack(let durableIds, let existingIds):
            return .array([
                .array(durableIds.map { .bytes($0.data) }),
                .array(existingIds.map { .bytes($0.data) }),
            ])
        case .nack(let nack):
            return .array([
                .text(nack.code),
                .text(nack.diagnostic),
                nack.artifact.map { .uint($0.rawValue) } ?? .null,
                Self.encodeVersions(nack.offeredVersions),
                Self.encodeVersions(nack.supportedVersions),
                Self.encodeStateProfiles(nack.requiredStateProfiles),
                nack.requiredOfficialRegistry.map { .bytes($0.data) } ?? .null,
            ])
        case .presenceUpdate(let sequence, let body):
            return .array([
                .uint(sequence),
                .bytes(body),
            ])
        case .ping, .pong, .close:
            return .null
        case .clientOpen(let maxFrameBytes, let presence, let deviceId, let actorMode):
            if deviceId == nil && actorMode == .session {
                return .array([
                    .uint(maxFrameBytes),
                    .bool(presence),
                ])
            }
            var options: [(ArcaCborCodec.Value, ArcaCborCodec.Value)] = []
            if let deviceId {
                try Self.validateDeviceId(deviceId)
                options.append((.uint(0), .text(deviceId)))
            }
            if actorMode == .serviceWriter {
                options.append((.uint(1), .uint(actorMode.wireCode)))
            }
            return .array([
                .uint(maxFrameBytes),
                .bool(presence),
                .map(options),
            ])
        case .serverOpen(let maxFrameBytes, let presence, let stateHash, let registryKeys):
            return .array([
                .uint(maxFrameBytes),
                .bool(presence),
                .bytes(stateHash.data),
                .bytes(registryKeys),
            ])
        case .commandRequest(let req):
            switch req {
            case .execute(let commandBytes, let undoable, let undoGroup):
                return .array([
                    .uint(0),
                    .bytes(commandBytes),
                    .bool(undoable),
                    undoGroup.map { .text($0) } ?? .null,
                ])
            case .undo:
                return .array([.uint(1)])
            case .redo:
                return .array([.uint(2)])
            case .closeUndoGroup:
                return .array([.uint(3)])
            case .executeReapplyPlan(let planBytes, let undoable, let undoGroup):
                return .array([
                    .uint(4),
                    .bytes(Data(planBytes)),
                    .bool(undoable),
                    undoGroup.map { .text($0) } ?? .null,
                ])
            case .createUndoMark:
                return .array([.uint(5)])
            case .undoToMark(let markId):
                return .array([.uint(6), .uint(markId)])
            }
        case .commandResponse(let changeId, let stateHash, let patches, let created, let canUndo, let canRedo):
            return .array([
                changeId.map { .bytes($0.data) } ?? .null,
                .bytes(stateHash.data),
                .bytes(patches),
                .bytes(created),
                .bool(canUndo),
                .bool(canRedo),
            ])
        case .readRequest(let req):
            switch req {
            case .query(let queryBytes):
                return .array([
                    .uint(0),
                    .bytes(queryBytes),
                ])
            case .registryKeys:
                return .array([.uint(1)])
            case .budgetReport:
                return .array([.uint(2)])
            case .asOfCheckpoint(let checkpointId, let queryBytes):
                return .array([
                    .uint(3),
                    .bytes(checkpointId.data),
                    .bytes(queryBytes),
                ])
            }
        case .readResponse(let stateHash, let viewBytes, let ingestCursor, let logId, let globalFeedCursor):
            var items: [ArcaCborCodec.Value] = [
                .bytes(stateHash.data),
                .bytes(viewBytes),
            ]
            if ingestCursor != nil || logId != nil || globalFeedCursor != nil {
                items.append(ingestCursor.map { .uint($0) } ?? .null)
                if logId != nil || globalFeedCursor != nil {
                    items.append(logId.map { .bytes($0.data) } ?? .null)
                    if let gfc = globalFeedCursor {
                        items.append(.uint(gfc))
                    }
                }
            }
            return .array(items)
        case .patchPush(let changeIds, let stateHash, let patches):
            guard !changeIds.isEmpty else {
                throw ArcaError.invalidCbor("PatchPush changeIds must not be empty")
            }
            return .array([
                .array(changeIds.map { .bytes($0.data) }),
                .bytes(stateHash.data),
                .bytes(patches),
            ])
        case .sealRequest(let successorDocumentId, let successorScopeId, let expectedStateHash, let expectedCursor):
            var items: [ArcaCborCodec.Value] = [
                .bytes(successorDocumentId.data),
                .bytes(successorScopeId.data),
            ]
            if expectedStateHash != nil || expectedCursor != nil {
                items.append(expectedStateHash.map { .bytes($0.data) } ?? .null)
                if let expectedCursor {
                    items.append(.uint(expectedCursor))
                }
            }
            return .array(items)
        case .lineageRequest:
            return .null
        case .scopeLineage(let predecessor, let seal, let successorIdMapBytes):
            let predVal = try predecessor.map { try ArcaReapplyPlanCodec.encodePredecessorLinkValue($0) } ?? .null
            let sealVal = try seal.map { try ArcaReapplyPlanCodec.encodeDocumentSealValue($0) } ?? .null
            if let mapBytes = successorIdMapBytes {
                return .array([predVal, sealVal, .bytes(mapBytes)])
            }
            return .array([predVal, sealVal])
        case .planReapplyRequest(let req):
            switch req {
            case .changes(let changes):
                return .array([
                    .uint(0),
                    .array(changes.map { .bytes(Data($0)) }),
                ])
            case .commands(let commands):
                return .array([
                    .uint(1),
                    .array(commands.map { .bytes(Data($0)) }),
                ])
            }
        case .planReapplyResponse(let planBytes):
            return .array([.bytes(Data(planBytes))])
        case .conditionalChangeBatch(let changes, let preconditions, let clientOperationId):
            guard !changes.isEmpty else {
                throw ArcaError.invalidCbor("ConditionalChangeBatch changes must not be empty")
            }
            guard !preconditions.isEmpty, preconditions.count <= ArcaHostCommandCodec.maxHostPreconditions else {
                throw ArcaError.invalidCbor("ConditionalChangeBatch preconditions must have 1..=\(ArcaHostCommandCodec.maxHostPreconditions) items")
            }
            var items: [ArcaCborCodec.Value] = [
                .array(changes.map { .bytes($0) }),
                .array(try preconditions.map { try ArcaHostCommandCodec.encodeHostPreconditionValue($0) }),
            ]
            if let clientOp = clientOperationId {
                items.append(.text(clientOp))
            }
            return .array(items)
        case .feedSubscribe(let afterCursor, let mode, let maxBatchChanges, let expectedLogId):
            guard (1...Self.maxFeedBatchChanges).contains(maxBatchChanges) else {
                throw ArcaError.invalidCbor("FeedSubscribe maxBatchChanges must be in 1..=\(Self.maxFeedBatchChanges)")
            }
            var items: [ArcaCborCodec.Value] = [
                afterCursor.map { .uint($0) } ?? .null,
                .uint(mode.wireCode),
                .uint(maxBatchChanges),
            ]
            if let expectedLogId {
                items.append(.bytes(expectedLogId.data))
            }
            return .array(items)
        case .feedBatch(let entries, let nextCursor, let caughtUp, let stateHash, let logId):
            let encodedEntries = try entries.map { entry -> ArcaCborCodec.Value in
                guard entry.actorSequence >= 1 else {
                    throw ArcaError.invalidCbor("FeedEntry actorSequence must be >= 1")
                }
                var tuple: [ArcaCborCodec.Value] = [
                    .uint(entry.ingestCursor),
                    .bytes(entry.changeId.data),
                    .bytes(entry.actorId.data),
                    .uint(entry.actorSequence),
                    .bytes(entry.transactionId.data),
                    entry.canonicalBytes.map { .bytes($0) } ?? .null,
                ]
                if let attr = entry.attribution {
                    tuple.append(Self.encodeChangeAttribution(attr))
                }
                return .array(tuple)
            }
            var items: [ArcaCborCodec.Value] = [
                .array(encodedEntries),
                .uint(nextCursor),
                .bool(caughtUp),
                .bytes(stateHash.data),
            ]
            if let logId {
                items.append(.bytes(logId.data))
            }
            return .array(items)
        case .feedCursorExpired(let prunedThroughCursor, let latestCursor, let stateHash, let logId):
            var items: [ArcaCborCodec.Value] = [
                .uint(prunedThroughCursor),
                .uint(latestCursor),
                .bytes(stateHash.data),
            ]
            if let logId {
                items.append(.bytes(logId.data))
            }
            return .array(items)
        case .feedUnsubscribe:
            return .null
        case .readStreamStart(let stateHash, let totalBytes, let viewSha256, let ingestCursor, let logId, let globalFeedCursor):
            guard (1...Self.maxReadStreamBytes).contains(totalBytes) else {
                throw ArcaError.invalidCbor("ReadStreamStart totalBytes must be in 1..=\(Self.maxReadStreamBytes)")
            }
            var items: [ArcaCborCodec.Value] = [
                .bytes(stateHash.data),
                .uint(totalBytes),
                .bytes(viewSha256.data),
            ]
            if ingestCursor != nil || logId != nil || globalFeedCursor != nil {
                items.append(ingestCursor.map { .uint($0) } ?? .null)
                if logId != nil || globalFeedCursor != nil {
                    items.append(logId.map { .bytes($0.data) } ?? .null)
                    if let gfc = globalFeedCursor {
                        items.append(.uint(gfc))
                    }
                }
            }
            return .array(items)
        case .readStreamChunk(let offset, let data, let done):
            guard (1...Self.maxSnapshotChunkDataBytes).contains(data.count) else {
                throw ArcaError.invalidCbor("ReadStreamChunk data length must be in 1..=\(Self.maxSnapshotChunkDataBytes)")
            }
            return .array([
                .uint(offset),
                .bytes(data),
                .bool(done),
            ])
        case .bulkCommandStart(let uploadId, let totalBytes, let sha256, let undoable, let undoGroup):
            guard totalBytes >= 1 else {
                throw ArcaError.invalidCbor("BulkCommandStart totalBytes must be >= 1")
            }
            return .array([
                .uint(uploadId),
                .uint(totalBytes),
                .bytes(sha256.data),
                .bool(undoable),
                undoGroup.map { .text($0) } ?? .null,
            ])
        case .bulkCommandChunk(let uploadId, let offset, let data, let done):
            guard (1...Self.maxSnapshotChunkDataBytes).contains(data.count) else {
                throw ArcaError.invalidCbor("BulkCommandChunk data length must be in 1..=\(Self.maxSnapshotChunkDataBytes)")
            }
            return .array([
                .uint(uploadId),
                .uint(offset),
                .bytes(data),
                .bool(done),
            ])
        case .bulkCommandCommit(let uploadId):
            return .array([.uint(uploadId)])
        case .changeGroupStart(let groupId, let totalChanges, let totalBytes, let preconditions, let clientOperationId):
            guard totalChanges >= 1, totalBytes >= 1 else {
                throw ArcaError.invalidCbor("ChangeGroupStart totalChanges and totalBytes must be >= 1")
            }
            var items: [ArcaCborCodec.Value] = [
                .bytes(groupId.data),
                .uint(totalChanges),
                .uint(totalBytes),
            ]
            if preconditions != nil || clientOperationId != nil {
                if let preconditions {
                    guard !preconditions.isEmpty, preconditions.count <= ArcaHostCommandCodec.maxHostPreconditions else {
                        throw ArcaError.invalidCbor(
                            "ChangeGroupStart preconditions must have 1..=\(ArcaHostCommandCodec.maxHostPreconditions) items"
                        )
                    }
                    items.append(.array(try preconditions.map { try ArcaHostCommandCodec.encodeHostPreconditionValue($0) }))
                } else {
                    items.append(.null)
                }
                if let clientOperationId {
                    items.append(.text(clientOperationId))
                }
            }
            return .array(items)
        case .changeGroupChunk(let groupId, let index, let changes, let done):
            guard !changes.isEmpty else {
                throw ArcaError.invalidCbor("ChangeGroupChunk changes must not be empty")
            }
            return .array([
                .bytes(groupId.data),
                .uint(index),
                .array(changes.map { .bytes($0) }),
                .bool(done),
            ])
        case .changeGroupCommit(let groupId):
            return .array([.bytes(groupId.data)])
        case .checkpointRequest(let req):
            switch req {
            case .create(let label):
                try Self.validateCheckpointLabel(label)
                return .array([.uint(0), .text(label)])
            case .list:
                return .array([.uint(1)])
            case .delete(let checkpointId):
                return .array([.uint(2), .bytes(checkpointId.data)])
            }
        case .checkpointResponse(let resp):
            switch resp {
            case .created(let meta):
                return .array([.uint(0), try Self.encodeCheckpointMetadata(meta)])
            case .listed(let list):
                return .array([.uint(1), .array(try list.map { try Self.encodeCheckpointMetadata($0) })])
            case .deleted(let checkpointId, let deleted):
                return .array([.uint(2), .bytes(checkpointId.data), .bool(deleted)])
            }
        case .sealFromCheckpointRequest(let checkpointId, let successorDocumentId, let successorScopeId, let expectedStateHash, let expectedCursor, let sourceScopeId):
            var items: [ArcaCborCodec.Value] = [
                .bytes(checkpointId.data),
                .bytes(successorDocumentId.data),
                .bytes(successorScopeId.data),
            ]
            if expectedStateHash != nil || expectedCursor != nil || sourceScopeId != nil {
                items.append(expectedStateHash.map { .bytes($0.data) } ?? .null)
                if expectedCursor != nil || sourceScopeId != nil {
                    items.append(expectedCursor.map { .uint($0) } ?? .null)
                    if let sourceScopeId {
                        items.append(.bytes(sourceScopeId.data))
                    }
                }
            }
            return .array(items)
        case .undoMarkResponse(let markId, let undoDepth, let redoDepth, let changeIds, let stateHash, let patches, let canUndo, let canRedo):
            return .array([
                .uint(markId),
                .uint(undoDepth),
                .uint(redoDepth),
                .array(changeIds.map { .bytes($0.data) }),
                .bytes(stateHash.data),
                .bytes(patches),
                .bool(canUndo),
                .bool(canRedo),
            ])
        case .successorIdMapRequest:
            return .null
        case .successorIdMapResponse(let sealedStateHash, let successorDocumentId, let successorScopeId, let mapBytes):
            return .array([
                .bytes(sealedStateHash.data),
                .bytes(successorDocumentId.data),
                .bytes(successorScopeId.data),
                .bytes(mapBytes),
            ])
        case .multiFeedSubscribe(let afterCursor, let mode, let maxBatchEvents, let expectedLogId):
            guard (1...Self.maxFeedBatchChanges).contains(maxBatchEvents) else {
                throw ArcaError.invalidCbor("MultiFeedSubscribe maxBatchEvents must be in 1..=\(Self.maxFeedBatchChanges)")
            }
            var items: [ArcaCborCodec.Value] = [
                afterCursor.map { .uint($0) } ?? .null,
                .uint(mode.wireCode),
                .uint(maxBatchEvents),
            ]
            if let expectedLogId {
                items.append(.bytes(expectedLogId.data))
            }
            return .array(items)
        case .multiFeedBatch(let events, let nextCursor, let caughtUp, let logId):
            let encodedEvents = events.map { Self.encodeMultiFeedEvent($0) }
            return .array([
                .array(encodedEvents),
                .uint(nextCursor),
                .bool(caughtUp),
                .bytes(logId.data),
            ])
        case .multiFeedCursorExpired(let prunedThroughCursor, let latestCursor, let logId):
            return .array([
                .uint(prunedThroughCursor),
                .uint(latestCursor),
                .bytes(logId.data),
            ])
        case .multiFeedUnsubscribe:
            return .null
        }
    }

    public static func decode(_ data: Data) throws -> ArcaWireFrame {
        let root = try ArcaCborCodec.decodeRoot(data)
        guard case .map(let pairs) = root else {
            throw ArcaError.invalidCbor("WireFrame must be a CBOR map")
        }
        var fields: [String: ArcaCborCodec.Value] = [:]
        fields.reserveCapacity(pairs.count)
        for (k, v) in pairs {
            guard case .text(let keyName) = k else {
                throw ArcaError.invalidCbor("WireFrame map key must be text")
            }
            if fields.updateValue(v, forKey: keyName) != nil {
                throw ArcaError.invalidCbor("Duplicate WireFrame field \(keyName)")
            }
        }
        guard fields.count == 8 else {
            throw ArcaError.invalidCbor("WireFrame must contain exactly 8 fields, got \(fields.count)")
        }

        let protoRaw = try requireUInt64(fields, key: "protocol_version")
        guard protoRaw == UInt64(supportedProtocolVersion) else {
            throw ArcaError.invalidCbor("Unsupported wire protocol version \(protoRaw)")
        }
        let protocolVersion = supportedProtocolVersion

        let typeRaw = try requireUInt64(fields, key: "frame_type")
        guard let frameType = ArcaWireFrameType(rawValue: typeRaw) else {
            throw ArcaError.invalidCbor("Unknown wire frame_type \(typeRaw)")
        }

        let sessionId = try ArcaId(data: try requireBytes(fields, key: "session_id"))
        let documentId = try ArcaId(data: try requireBytes(fields, key: "document_id"))

        let scopeId: ArcaId?
        switch try requireField(fields, key: "scope_id") {
        case .null:
            scopeId = nil
        case .bytes(let b):
            scopeId = try ArcaId(data: b)
        default:
            throw ArcaError.invalidCbor("Invalid scope_id field")
        }

        let requestId: UInt64?
        switch try requireField(fields, key: "request_id") {
        case .null:
            requestId = nil
        case .uint(let u):
            requestId = u
        default:
            throw ArcaError.invalidCbor("Invalid request_id field")
        }

        let checksum: Data?
        switch try requireField(fields, key: "checksum") {
        case .null:
            checksum = nil
        case .bytes(let b):
            checksum = b
        default:
            throw ArcaError.invalidCbor("Invalid checksum field")
        }

        let payloadVal = try requireField(fields, key: "payload")
        let payload = try decodePayload(frameType: frameType, value: payloadVal)

        return ArcaWireFrame(
            protocolVersion: protocolVersion,
            frameType: frameType,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: payload,
            checksum: checksum
        )
    }

    private static func decodePayload(
        frameType: ArcaWireFrameType,
        value: ArcaCborCodec.Value
    ) throws -> ArcaWireFramePayload {
        switch frameType {
        case .clientHello:
            guard case .array(let items) = value, (items.count == 7 || items.count == 8),
                  case .uint(let maxBytes) = items[0],
                  case .bool(let presence) = items[1] else {
                throw ArcaError.invalidCbor("Invalid ClientHello payload")
            }
            var deviceId: String?
            if items.count == 8 {
                guard case .map(let optEntries) = items[7] else {
                    throw ArcaError.invalidCbor("ClientHello options must be a map")
                }
                var seenKeys: Set<UInt64> = []
                for (k, v) in optEntries {
                    guard case .uint(let keyNum) = k, keyNum == 0 else {
                        throw ArcaError.invalidCbor("ClientHello options map accepts only key 0")
                    }
                    guard seenKeys.insert(keyNum).inserted else {
                        throw ArcaError.invalidCbor("Duplicate ClientHello options key")
                    }
                    guard case .text(let rawDev) = v else {
                        throw ArcaError.invalidCbor("ClientHello options[0] device_id must be text")
                    }
                    try validateDeviceId(rawDev)
                    deviceId = rawDev
                }
            }
            return .clientHello(
                maxFrameBytes: maxBytes,
                presence: presence,
                changeBodyVersions: try decodeVersions(items[2], allowEmpty: false, label: "change-body-versions"),
                canonicalStateEpochs: try decodeVersions(items[3], allowEmpty: false, label: "canonical-state-epochs"),
                snapshotBlobVersions: try decodeVersions(items[4], allowEmpty: false, label: "snapshot-blob-versions"),
                officialRegistry: try decodeOfficialRegistry(items[5]),
                stateProfiles: try decodeStateProfiles(items[6], allowEmpty: false, label: "state-profiles"),
                deviceId: deviceId
            )
        case .serverHello:
            guard case .array(let items) = value, (items.count == 8 || items.count == 9),
                  case .uint(let maxBytes) = items[0],
                  case .bool(let presence) = items[1],
                  case .uint(let cbv) = items[2],
                  case .uint(let cse) = items[3],
                  case .uint(let sbv) = items[4],
                  case .bytes(let hashBytes) = items[5],
                  let cbv16 = UInt16(exactly: cbv),
                  let cse16 = UInt16(exactly: cse),
                  let sbv16 = UInt16(exactly: sbv) else {
                throw ArcaError.invalidCbor("Invalid ServerHello payload")
            }
            let assignedActorId: ArcaId?
            if items.count == 9 {
                guard case .bytes(let actorBytes) = items[8], actorBytes.count == 16 else {
                    throw ArcaError.invalidCbor("ServerHello assigned_actor_id must be a non-zero 16-byte actor id")
                }
                let decodedActorId = try ArcaId(data: actorBytes)
                guard !decodedActorId.isZero else {
                    throw ArcaError.invalidCbor("ServerHello assigned_actor_id must be a non-zero 16-byte actor id")
                }
                assignedActorId = decodedActorId
            } else {
                assignedActorId = nil
            }
            return .serverHello(
                maxFrameBytes: maxBytes,
                presence: presence,
                artifacts: ArcaArtifactTuple(
                    changeBodyVersion: cbv16,
                    canonicalStateEpoch: cse16,
                    snapshotBlobVersion: sbv16
                ),
                stateHash: try ArcaStateHash(data: hashBytes),
                officialRegistry: try decodeOfficialRegistry(items[6]),
                stateProfiles: try decodeStateProfiles(items[7], allowEmpty: false, label: "state-profiles"),
                assignedActorId: assignedActorId
            )
        case .versionSummary:
            guard case .array(let items) = value, items.count == 3,
                  case .uint(let modeRaw) = items[0],
                  let mode = ArcaCatchUpMode(rawValue: modeRaw),
                  case .array(let actorMaxArr) = items[1],
                  case .array(let headsArr) = items[2] else {
                throw ArcaError.invalidCbor("Invalid VersionSummary payload")
            }
            let actorMax = try decodeActorMaxEntries(actorMaxArr, label: "VersionSummary.actor_max")
            let heads = try decodeHeads(headsArr, label: "VersionSummary.heads")
            return .versionSummary(mode: mode, actorMax: actorMax, heads: heads)
        case .catchUpBatch:
            guard case .array(let items) = value, items.count == 3,
                  case .array(let changeArr) = items[0],
                  case .bool(let done) = items[1],
                  case .bytes(let hashBytes) = items[2] else {
                throw ArcaError.invalidCbor("Invalid CatchUpBatch payload")
            }
            let changes = try changeArr.map { item -> Data in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected byte string in CatchUpBatch")
                }
                return b
            }
            return .catchUpBatch(changes: changes, done: done, stateHash: try ArcaStateHash(data: hashBytes))
        case .changeBatch:
            guard case .array(let items) = value else {
                throw ArcaError.invalidCbor("Invalid ChangeBatch payload")
            }
            if items.count == 2, case .array(let rawChanges) = items[0], case .text(let clientOp) = items[1] {
                let changes = try rawChanges.map { item -> Data in
                    guard case .bytes(let b) = item else {
                        throw ArcaError.invalidCbor("Expected byte string in ChangeBatch")
                    }
                    return b
                }
                return .changeBatch(changes: changes, clientOperationId: clientOp)
            }
            let changes = try items.map { item -> Data in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected byte string in ChangeBatch")
                }
                return b
            }
            return .changeBatch(changes: changes)
        case .snapshotStart:
            guard case .array(let items) = value, items.count == 4,
                  case .uint(let generation) = items[0],
                  case .bytes(let blobHashBytes) = items[1],
                  case .uint(let totalBytes) = items[2],
                  totalBytes >= 1,
                  case .bytes(let stateHashBytes) = items[3] else {
                throw ArcaError.invalidCbor("Invalid SnapshotStart payload")
            }
            return .snapshotStart(
                generation: generation,
                snapshotBlobHash: try ArcaStateHash(data: blobHashBytes),
                totalBytes: totalBytes,
                stateHash: try ArcaStateHash(data: stateHashBytes)
            )
        case .snapshotChunk:
            guard case .array(let items) = value, items.count == 3,
                  case .uint(let offset) = items[0],
                  case .bytes(let chunkData) = items[1],
                  (1...Self.maxSnapshotChunkDataBytes).contains(chunkData.count),
                  case .bool(let done) = items[2] else {
                throw ArcaError.invalidCbor("Invalid SnapshotChunk payload")
            }
            return .snapshotChunk(offset: offset, data: chunkData, done: done)
        case .ack:
            guard case .array(let items) = value, items.count == 2,
                  case .array(let durableArr) = items[0],
                  case .array(let existingArr) = items[1] else {
                throw ArcaError.invalidCbor("Invalid Ack payload")
            }
            let durableIds = try durableArr.map { item -> ArcaStateHash in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected 32-byte ChangeId in Ack.durableIds")
                }
                return try ArcaStateHash(data: b)
            }
            let existingIds = try existingArr.map { item -> ArcaStateHash in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected 32-byte ChangeId in Ack.existingIds")
                }
                return try ArcaStateHash(data: b)
            }
            return .ack(durableIds: durableIds, existingIds: existingIds)
        case .nack:
            guard case .array(let items) = value, items.count == 7,
                  case .text(let code) = items[0],
                  case .text(let diagnostic) = items[1] else {
                throw ArcaError.invalidCbor("Invalid Nack payload")
            }
            let artifact: ArcaNegotiatedArtifact?
            switch items[2] {
            case .null:
                artifact = nil
            case .uint(let u):
                guard let kind = ArcaNegotiatedArtifact(rawValue: u) else {
                    throw ArcaError.invalidCbor("Unknown artifact kind \(u) in Nack")
                }
                artifact = kind
            default:
                throw ArcaError.invalidCbor("Invalid artifact field in Nack")
            }
            return .nack(
                try ArcaWireNack(
                    code: code,
                    diagnostic: diagnostic,
                    artifact: artifact,
                    offeredVersions: try decodeVersions(items[3], allowEmpty: true, label: "offered-versions"),
                    supportedVersions: try decodeVersions(items[4], allowEmpty: true, label: "supported-versions"),
                    requiredStateProfiles: try decodeStateProfiles(items[5], allowEmpty: true, label: "required-state-profiles"),
                    requiredOfficialRegistry: try decodeOptionalOfficialRegistry(items[6])
                )
            )
        case .presenceUpdate:
            guard case .array(let items) = value, items.count == 2,
                  case .uint(let seq) = items[0],
                  case .bytes(let body) = items[1] else {
                throw ArcaError.invalidCbor("Invalid PresenceUpdate payload")
            }
            return .presenceUpdate(sequence: seq, body: body)
        case .ping:
            guard case .null = value else {
                throw ArcaError.invalidCbor("Ping payload must be null")
            }
            return .ping
        case .pong:
            guard case .null = value else {
                throw ArcaError.invalidCbor("Pong payload must be null")
            }
            return .pong
        case .close:
            guard case .null = value else {
                throw ArcaError.invalidCbor("Close payload must be null")
            }
            return .close
        case .clientOpen:
            guard case .array(let items) = value, (items.count == 2 || items.count == 3),
                  case .uint(let maxBytes) = items[0],
                  case .bool(let presence) = items[1] else {
                throw ArcaError.invalidCbor("Invalid ClientOpen payload")
            }
            var deviceId: String?
            var actorMode: ArcaThinActorMode = .session
            if items.count == 3 {
                guard case .map(let optEntries) = items[2] else {
                    throw ArcaError.invalidCbor("ClientOpen options must be a map")
                }
                var seenKeys: Set<UInt64> = []
                for (k, v) in optEntries {
                    guard case .uint(let keyNum) = k, (keyNum == 0 || keyNum == 1) else {
                        throw ArcaError.invalidCbor("ClientOpen options map accepts only keys 0 and 1")
                    }
                    guard seenKeys.insert(keyNum).inserted else {
                        throw ArcaError.invalidCbor("Duplicate ClientOpen options key")
                    }
                    if keyNum == 0 {
                        guard case .text(let rawDev) = v else {
                            throw ArcaError.invalidCbor("ClientOpen deviceId must be text")
                        }
                        try Self.validateDeviceId(rawDev)
                        deviceId = rawDev
                    } else {
                        guard case .uint(let modeCode) = v, let parsed = ArcaThinActorMode(wireCode: modeCode) else {
                            throw ArcaError.invalidCbor("ClientOpen actorMode must be 0 or 1")
                        }
                        actorMode = parsed
                    }
                }
            }
            return .clientOpen(maxFrameBytes: maxBytes, presence: presence, deviceId: deviceId, actorMode: actorMode)
        case .serverOpen:
            guard case .array(let items) = value, items.count == 4,
                  case .uint(let maxBytes) = items[0],
                  case .bool(let presence) = items[1],
                  case .bytes(let hashBytes) = items[2],
                  case .bytes(let registryKeys) = items[3] else {
                throw ArcaError.invalidCbor("Invalid ServerOpen payload")
            }
            return .serverOpen(
                maxFrameBytes: maxBytes,
                presence: presence,
                stateHash: try ArcaStateHash(data: hashBytes),
                registryKeys: registryKeys
            )
        case .commandRequest:
            guard case .array(let items) = value, let first = items.first,
                  case .uint(let tag) = first else {
                throw ArcaError.invalidCbor("Invalid CommandRequest payload")
            }
            switch (tag, items.count) {
            case (0, 4):
                guard case .bytes(let commandBytes) = items[1],
                      case .bool(let undoable) = items[2] else {
                    throw ArcaError.invalidCbor("Invalid CommandRequest.execute fields")
                }
                let undoGroup: String?
                switch items[3] {
                case .null:
                    undoGroup = nil
                case .text(let group):
                    undoGroup = group
                default:
                    throw ArcaError.invalidCbor("Invalid CommandRequest.execute undoGroup")
                }
                return .commandRequest(.execute(commandBytes: commandBytes, undoable: undoable, undoGroup: undoGroup))
            case (1, 1):
                return .commandRequest(.undo)
            case (2, 1):
                return .commandRequest(.redo)
            case (3, 1):
                return .commandRequest(.closeUndoGroup)
            case (4, 4):
                guard case .bytes(let planBytes) = items[1],
                      case .bool(let undoable) = items[2] else {
                    throw ArcaError.invalidCbor("Invalid CommandRequest.executeReapplyPlan fields")
                }
                let undoGroup: String?
                switch items[3] {
                case .null:
                    undoGroup = nil
                case .text(let group):
                    undoGroup = group
                default:
                    throw ArcaError.invalidCbor("Invalid CommandRequest.executeReapplyPlan undoGroup")
                }
                return .commandRequest(
                    .executeReapplyPlan(planBytes: Data(planBytes), undoable: undoable, undoGroup: undoGroup)
                )
            case (5, 1):
                return .commandRequest(.createUndoMark)
            case (6, 2):
                guard case .uint(let markId) = items[1] else {
                    throw ArcaError.invalidCbor("Invalid CommandRequest.undoToMark markId")
                }
                return .commandRequest(.undoToMark(markId: markId))
            default:
                throw ArcaError.invalidCbor("Invalid CommandRequest variant")
            }
        case .commandResponse:
            guard case .array(let items) = value, items.count == 6,
                  case .bytes(let hashBytes) = items[1],
                  case .bytes(let patches) = items[2],
                  case .bytes(let created) = items[3],
                  case .bool(let canUndo) = items[4],
                  case .bool(let canRedo) = items[5] else {
                throw ArcaError.invalidCbor("Invalid CommandResponse payload")
            }
            let changeId: ArcaStateHash?
            switch items[0] {
            case .null:
                changeId = nil
            case .bytes(let cidBytes):
                changeId = try ArcaStateHash(data: cidBytes)
            default:
                throw ArcaError.invalidCbor("Invalid CommandResponse changeId")
            }
            return .commandResponse(
                changeId: changeId,
                stateHash: try ArcaStateHash(data: hashBytes),
                patches: patches,
                created: created,
                canUndo: canUndo,
                canRedo: canRedo
            )
        case .readRequest:
            guard case .array(let items) = value, let first = items.first,
                  case .uint(let tag) = first else {
                throw ArcaError.invalidCbor("Invalid ReadRequest payload")
            }
            switch (tag, items.count) {
            case (0, 2):
                guard case .bytes(let queryBytes) = items[1] else {
                    throw ArcaError.invalidCbor("Invalid ReadRequest.query bytes")
                }
                return .readRequest(.query(queryBytes: queryBytes))
            case (1, 1):
                return .readRequest(.registryKeys)
            case (2, 1):
                return .readRequest(.budgetReport)
            case (3, 3):
                guard case .bytes(let checkpointBytes) = items[1],
                      case .bytes(let queryBytes) = items[2] else {
                    throw ArcaError.invalidCbor("Invalid ReadRequest.asOfCheckpoint fields")
                }
                return .readRequest(.asOfCheckpoint(
                    checkpointId: try ArcaId(data: checkpointBytes),
                    queryBytes: queryBytes
                ))
            default:
                throw ArcaError.invalidCbor("Invalid ReadRequest variant")
            }
        case .readResponse:
            guard case .array(let items) = value, (2...5).contains(items.count),
                  case .bytes(let hashBytes) = items[0],
                  case .bytes(let viewBytes) = items[1] else {
                throw ArcaError.invalidCbor("Invalid ReadResponse payload")
            }
            let ingestCursor: UInt64?
            if items.count >= 3 {
                switch items[2] {
                case .null: ingestCursor = nil
                case .uint(let c): ingestCursor = c
                default: throw ArcaError.invalidCbor("Invalid ReadResponse.ingestCursor")
                }
            } else {
                ingestCursor = nil
            }
            let logId: ArcaId?
            if items.count >= 4 {
                switch items[3] {
                case .null: logId = nil
                case .bytes(let b): logId = try ArcaId(data: b)
                default: throw ArcaError.invalidCbor("Invalid ReadResponse.logId")
                }
            } else {
                logId = nil
            }
            let globalFeedCursor: UInt64?
            if items.count >= 5 {
                switch items[4] {
                case .null: globalFeedCursor = nil
                case .uint(let c): globalFeedCursor = c
                default: throw ArcaError.invalidCbor("Invalid ReadResponse.globalFeedCursor")
                }
            } else {
                globalFeedCursor = nil
            }
            return .readResponse(
                stateHash: try ArcaStateHash(data: hashBytes),
                viewBytes: viewBytes,
                ingestCursor: ingestCursor,
                logId: logId,
                globalFeedCursor: globalFeedCursor
            )
        case .patchPush:
            guard case .array(let items) = value, items.count == 3,
                  case .array(let changeIdItems) = items[0],
                  !changeIdItems.isEmpty,
                  case .bytes(let hashBytes) = items[1],
                  case .bytes(let patches) = items[2] else {
                throw ArcaError.invalidCbor("Invalid PatchPush payload")
            }
            let changeIds = try changeIdItems.map { item -> ArcaStateHash in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected 32-byte ChangeId in PatchPush.changeIds")
                }
                return try ArcaStateHash(data: b)
            }
            return .patchPush(
                changeIds: changeIds,
                stateHash: try ArcaStateHash(data: hashBytes),
                patches: patches
            )
        case .sealRequest:
            guard case .array(let items) = value, (2...4).contains(items.count),
                  case .bytes(let succDocBytes) = items[0],
                  case .bytes(let succScopeBytes) = items[1] else {
                throw ArcaError.invalidCbor("Invalid SealRequest payload")
            }
            let expectedStateHash: ArcaStateHash?
            if items.count >= 3 {
                switch items[2] {
                case .null: expectedStateHash = nil
                case .bytes(let b): expectedStateHash = try ArcaStateHash(data: b)
                default: throw ArcaError.invalidCbor("Invalid SealRequest.expectedStateHash")
                }
            } else {
                expectedStateHash = nil
            }
            let expectedCursor: UInt64?
            if items.count >= 4 {
                switch items[3] {
                case .null: expectedCursor = nil
                case .uint(let c): expectedCursor = c
                default: throw ArcaError.invalidCbor("Invalid SealRequest.expectedCursor")
                }
            } else {
                expectedCursor = nil
            }
            return .sealRequest(
                successorDocumentId: try ArcaId(data: Data(succDocBytes)),
                successorScopeId: try ArcaId(data: Data(succScopeBytes)),
                expectedStateHash: expectedStateHash,
                expectedCursor: expectedCursor
            )
        case .lineageRequest:
            guard case .null = value else {
                throw ArcaError.invalidCbor("LineageRequest payload must be null")
            }
            return .lineageRequest
        case .scopeLineage:
            guard case .array(let items) = value, (items.count == 2 || items.count == 3) else {
                throw ArcaError.invalidCbor("Invalid ScopeLineage payload")
            }
            let predecessor: ArcaPredecessorLink?
            if case .null = items[0] {
                predecessor = nil
            } else {
                predecessor = try ArcaReapplyPlanCodec.decodePredecessorLinkValue(items[0])
            }
            let seal: ArcaDocumentSeal?
            if case .null = items[1] {
                seal = nil
            } else {
                seal = try ArcaReapplyPlanCodec.decodeDocumentSealValue(items[1])
            }
            var successorIdMapBytes: Data?
            if items.count == 3 {
                switch items[2] {
                case .null:
                    successorIdMapBytes = nil
                case .bytes(let rawMap):
                    _ = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(rawMap)
                    successorIdMapBytes = rawMap
                default:
                    throw ArcaError.invalidCbor("ScopeLineage successor-id-map must be bytes or null")
                }
            }
            return .scopeLineage(predecessor: predecessor, seal: seal, successorIdMapBytes: successorIdMapBytes)
        case .planReapplyRequest:
            guard case .array(let items) = value, items.count == 2,
                  case .uint(let tag) = items[0],
                  case .array(let rawBlobs) = items[1] else {
                throw ArcaError.invalidCbor("Invalid PlanReapplyRequest payload")
            }
            let blobs = try rawBlobs.map { item -> Data in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected byte string in PlanReapplyRequest")
                }
                return Data(b)
            }
            switch tag {
            case 0:
                return .planReapplyRequest(.changes(blobs))
            case 1:
                return .planReapplyRequest(.commands(blobs))
            default:
                throw ArcaError.invalidCbor("Invalid PlanReapplyRequest variant \(tag)")
            }
        case .planReapplyResponse:
            guard case .array(let items) = value, items.count == 1,
                  case .bytes(let planBytes) = items[0] else {
                throw ArcaError.invalidCbor("Invalid PlanReapplyResponse payload")
            }
            return .planReapplyResponse(planBytes: Data(planBytes))
        case .conditionalChangeBatch:
            guard case .array(let items) = value, (items.count == 2 || items.count == 3),
                  case .array(let rawChanges) = items[0], !rawChanges.isEmpty,
                  case .array(let rawPreconds) = items[1],
                  !rawPreconds.isEmpty, rawPreconds.count <= ArcaHostCommandCodec.maxHostPreconditions else {
                throw ArcaError.invalidCbor("Invalid ConditionalChangeBatch payload")
            }
            let changes = try rawChanges.map { item -> Data in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected byte string in ConditionalChangeBatch.changes")
                }
                return b
            }
            let preconditions = try rawPreconds.map { try ArcaHostCommandCodec.decodeHostPreconditionValue($0) }
            let clientOperationId: String?
            if items.count == 3 {
                switch items[2] {
                case .null: clientOperationId = nil
                case .text(let s): clientOperationId = s
                default: throw ArcaError.invalidCbor("Invalid ConditionalChangeBatch.clientOperationId")
                }
            } else {
                clientOperationId = nil
            }
            return .conditionalChangeBatch(changes: changes, preconditions: preconditions, clientOperationId: clientOperationId)
        case .feedSubscribe:
            guard case .array(let items) = value, (items.count == 3 || items.count == 4),
                  case .uint(let modeCode) = items[1],
                  let mode = ArcaFeedMode(wireCode: modeCode),
                  case .uint(let maxBatch) = items[2],
                  (1...Self.maxFeedBatchChanges).contains(maxBatch) else {
                throw ArcaError.invalidCbor("Invalid FeedSubscribe payload")
            }
            let afterCursor: UInt64?
            switch items[0] {
            case .null:
                afterCursor = nil
            case .uint(let cursor):
                afterCursor = cursor
            default:
                throw ArcaError.invalidCbor("Invalid FeedSubscribe.afterCursor")
            }
            let expectedLogId: ArcaId?
            if items.count == 4 {
                switch items[3] {
                case .null: expectedLogId = nil
                case .bytes(let b): expectedLogId = try ArcaId(data: b)
                default: throw ArcaError.invalidCbor("Invalid FeedSubscribe.expectedLogId")
                }
            } else {
                expectedLogId = nil
            }
            return .feedSubscribe(afterCursor: afterCursor, mode: mode, maxBatchChanges: maxBatch, expectedLogId: expectedLogId)
        case .feedBatch:
            guard case .array(let items) = value, (items.count == 4 || items.count == 5),
                  case .array(let rawEntries) = items[0],
                  case .uint(let nextCursor) = items[1],
                  case .bool(let caughtUp) = items[2],
                  case .bytes(let hashBytes) = items[3] else {
                throw ArcaError.invalidCbor("Invalid FeedBatch payload")
            }
            let entries = try rawEntries.map { rawItem -> ArcaFeedEntry in
                guard case .array(let tuple) = rawItem, (tuple.count == 6 || tuple.count == 7),
                      case .uint(let cursor) = tuple[0],
                      case .bytes(let changeBytes) = tuple[1],
                      case .bytes(let actorBytes) = tuple[2],
                      case .uint(let actorSeq) = tuple[3],
                      actorSeq >= 1,
                      case .bytes(let txBytes) = tuple[4] else {
                    throw ArcaError.invalidCbor("Invalid FeedEntry fields (actorSequence must be >= 1)")
                }
                let canonicalBytes: Data?
                switch tuple[5] {
                case .null:
                    canonicalBytes = nil
                case .bytes(let b):
                    canonicalBytes = b
                default:
                    throw ArcaError.invalidCbor("FeedEntry.canonicalBytes must be bytes or null")
                }
                let attribution: ArcaChangeAttribution?
                if tuple.count == 7 {
                    attribution = try Self.decodeOptionalChangeAttribution(tuple[6])
                } else {
                    attribution = nil
                }
                return ArcaFeedEntry(
                    ingestCursor: cursor,
                    changeId: try ArcaStateHash(data: changeBytes),
                    actorId: try ArcaId(data: actorBytes),
                    actorSequence: actorSeq,
                    transactionId: try ArcaId(data: txBytes),
                    canonicalBytes: canonicalBytes,
                    attribution: attribution
                )
            }
            let logId: ArcaId?
            if items.count == 5 {
                switch items[4] {
                case .null: logId = nil
                case .bytes(let b): logId = try ArcaId(data: b)
                default: throw ArcaError.invalidCbor("Invalid FeedBatch.logId")
                }
            } else {
                logId = nil
            }
            return .feedBatch(
                entries: entries,
                nextCursor: nextCursor,
                caughtUp: caughtUp,
                stateHash: try ArcaStateHash(data: hashBytes),
                logId: logId
            )
        case .feedCursorExpired:
            guard case .array(let items) = value, (items.count == 3 || items.count == 4),
                  case .uint(let pruned) = items[0],
                  case .uint(let latest) = items[1],
                  case .bytes(let hashBytes) = items[2] else {
                throw ArcaError.invalidCbor("Invalid FeedCursorExpired payload")
            }
            let logId: ArcaId?
            if items.count == 4 {
                switch items[3] {
                case .null: logId = nil
                case .bytes(let b): logId = try ArcaId(data: b)
                default: throw ArcaError.invalidCbor("Invalid FeedCursorExpired.logId")
                }
            } else {
                logId = nil
            }
            return .feedCursorExpired(
                prunedThroughCursor: pruned,
                latestCursor: latest,
                stateHash: try ArcaStateHash(data: hashBytes),
                logId: logId
            )
        case .feedUnsubscribe:
            guard case .null = value else {
                throw ArcaError.invalidCbor("FeedUnsubscribe payload must be null")
            }
            return .feedUnsubscribe
        case .readStreamStart:
            guard case .array(let items) = value, (3...6).contains(items.count),
                  case .bytes(let hashBytes) = items[0],
                  case .uint(let totalBytes) = items[1],
                  (1...Self.maxReadStreamBytes).contains(totalBytes),
                  case .bytes(let shaBytes) = items[2] else {
                throw ArcaError.invalidCbor("Invalid ReadStreamStart payload")
            }
            let ingestCursor: UInt64?
            if items.count >= 4 {
                switch items[3] {
                case .null: ingestCursor = nil
                case .uint(let c): ingestCursor = c
                default: throw ArcaError.invalidCbor("Invalid ReadStreamStart.ingestCursor")
                }
            } else {
                ingestCursor = nil
            }
            let logId: ArcaId?
            if items.count >= 5 {
                switch items[4] {
                case .null: logId = nil
                case .bytes(let b): logId = try ArcaId(data: b)
                default: throw ArcaError.invalidCbor("Invalid ReadStreamStart.logId")
                }
            } else {
                logId = nil
            }
            let globalFeedCursor: UInt64?
            if items.count >= 6 {
                switch items[5] {
                case .null: globalFeedCursor = nil
                case .uint(let c): globalFeedCursor = c
                default: throw ArcaError.invalidCbor("Invalid ReadStreamStart.globalFeedCursor")
                }
            } else {
                globalFeedCursor = nil
            }
            return .readStreamStart(
                stateHash: try ArcaStateHash(data: hashBytes),
                totalBytes: totalBytes,
                viewSha256: try ArcaStateHash(data: shaBytes),
                ingestCursor: ingestCursor,
                logId: logId,
                globalFeedCursor: globalFeedCursor
            )
        case .readStreamChunk:
            guard case .array(let items) = value, items.count == 3,
                  case .uint(let offset) = items[0],
                  case .bytes(let chunkData) = items[1],
                  (1...Self.maxSnapshotChunkDataBytes).contains(chunkData.count),
                  case .bool(let done) = items[2] else {
                throw ArcaError.invalidCbor("Invalid ReadStreamChunk payload")
            }
            return .readStreamChunk(offset: offset, data: chunkData, done: done)
        case .bulkCommandStart:
            guard case .array(let items) = value, items.count == 5,
                  case .uint(let uploadId) = items[0],
                  case .uint(let totalBytes) = items[1],
                  totalBytes >= 1,
                  case .bytes(let shaBytes) = items[2],
                  case .bool(let undoable) = items[3] else {
                throw ArcaError.invalidCbor("Invalid BulkCommandStart payload")
            }
            let undoGroup: String?
            switch items[4] {
            case .null:
                undoGroup = nil
            case .text(let s):
                undoGroup = s
            default:
                throw ArcaError.invalidCbor("Invalid BulkCommandStart.undoGroup")
            }
            return .bulkCommandStart(
                uploadId: uploadId,
                totalBytes: totalBytes,
                sha256: try ArcaStateHash(data: shaBytes),
                undoable: undoable,
                undoGroup: undoGroup
            )
        case .bulkCommandChunk:
            guard case .array(let items) = value, items.count == 4,
                  case .uint(let uploadId) = items[0],
                  case .uint(let offset) = items[1],
                  case .bytes(let chunkData) = items[2],
                  (1...Self.maxSnapshotChunkDataBytes).contains(chunkData.count),
                  case .bool(let done) = items[3] else {
                throw ArcaError.invalidCbor("Invalid BulkCommandChunk payload")
            }
            return .bulkCommandChunk(uploadId: uploadId, offset: offset, data: chunkData, done: done)
        case .bulkCommandCommit:
            guard case .array(let items) = value, items.count == 1,
                  case .uint(let uploadId) = items[0] else {
                throw ArcaError.invalidCbor("Invalid BulkCommandCommit payload")
            }
            return .bulkCommandCommit(uploadId: uploadId)
        case .changeGroupStart:
            guard case .array(let items) = value, (3...5).contains(items.count),
                  case .bytes(let groupBytes) = items[0],
                  case .uint(let totalChanges) = items[1], totalChanges >= 1,
                  case .uint(let totalBytes) = items[2], totalBytes >= 1 else {
                throw ArcaError.invalidCbor("Invalid ChangeGroupStart payload")
            }
            let preconditions: [ArcaHostPrecondition]?
            if items.count >= 4 {
                switch items[3] {
                case .null:
                    preconditions = nil
                case .array(let rawPreconds):
                    guard !rawPreconds.isEmpty,
                          rawPreconds.count <= ArcaHostCommandCodec.maxHostPreconditions else {
                        throw ArcaError.invalidCbor(
                            "Invalid ChangeGroupStart preconditions (must be 1..=\(ArcaHostCommandCodec.maxHostPreconditions) items)"
                        )
                    }
                    preconditions = try rawPreconds.map { try ArcaHostCommandCodec.decodeHostPreconditionValue($0) }
                default:
                    throw ArcaError.invalidCbor("Invalid ChangeGroupStart preconditions")
                }
            } else {
                preconditions = nil
            }
            let clientOperationId: String?
            if items.count >= 5 {
                switch items[4] {
                case .null: clientOperationId = nil
                case .text(let s): clientOperationId = s
                default: throw ArcaError.invalidCbor("Invalid ChangeGroupStart.clientOperationId")
                }
            } else {
                clientOperationId = nil
            }
            return .changeGroupStart(
                groupId: try ArcaId(data: groupBytes),
                totalChanges: totalChanges,
                totalBytes: totalBytes,
                preconditions: preconditions,
                clientOperationId: clientOperationId
            )
        case .changeGroupChunk:
            guard case .array(let items) = value, items.count == 4,
                  case .bytes(let groupBytes) = items[0],
                  case .uint(let index) = items[1],
                  case .array(let rawChanges) = items[2], !rawChanges.isEmpty,
                  case .bool(let done) = items[3] else {
                throw ArcaError.invalidCbor("Invalid ChangeGroupChunk payload")
            }
            let changes = try rawChanges.map { item -> Data in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected byte string in ChangeGroupChunk.changes")
                }
                return b
            }
            return .changeGroupChunk(
                groupId: try ArcaId(data: groupBytes),
                index: index,
                changes: changes,
                done: done
            )
        case .changeGroupCommit:
            guard case .array(let items) = value, items.count == 1,
                  case .bytes(let groupBytes) = items[0] else {
                throw ArcaError.invalidCbor("Invalid ChangeGroupCommit payload")
            }
            return .changeGroupCommit(groupId: try ArcaId(data: groupBytes))
        case .checkpointRequest:
            guard case .array(let items) = value, let first = items.first,
                  case .uint(let tag) = first else {
                throw ArcaError.invalidCbor("Invalid CheckpointRequest payload")
            }
            switch (tag, items.count) {
            case (0, 2):
                guard case .text(let label) = items[1] else {
                    throw ArcaError.invalidCbor("CheckpointRequest.create label must be text")
                }
                try Self.validateCheckpointLabel(label)
                return .checkpointRequest(.create(label: label))
            case (1, 1):
                return .checkpointRequest(.list)
            case (2, 2):
                guard case .bytes(let idBytes) = items[1] else {
                    throw ArcaError.invalidCbor("CheckpointRequest.delete checkpoint_id must be 16 bytes")
                }
                return .checkpointRequest(.delete(checkpointId: try ArcaId(data: idBytes)))
            default:
                throw ArcaError.invalidCbor("Invalid CheckpointRequest variant")
            }
        case .checkpointResponse:
            guard case .array(let items) = value, items.count >= 2,
                  case .uint(let tag) = items[0] else {
                throw ArcaError.invalidCbor("Invalid CheckpointResponse payload")
            }
            switch (tag, items.count) {
            case (0, 2):
                return .checkpointResponse(.created(try Self.decodeCheckpointMetadata(items[1])))
            case (1, 2):
                guard case .array(let rawList) = items[1] else {
                    throw ArcaError.invalidCbor("CheckpointResponse.listed payload must be an array")
                }
                return .checkpointResponse(.listed(try rawList.map { try Self.decodeCheckpointMetadata($0) }))
            case (2, 3):
                guard case .bytes(let idBytes) = items[1],
                      case .bool(let deleted) = items[2] else {
                    throw ArcaError.invalidCbor("Invalid CheckpointResponse.deleted fields")
                }
                return .checkpointResponse(.deleted(checkpointId: try ArcaId(data: idBytes), deleted: deleted))
            default:
                throw ArcaError.invalidCbor("Invalid CheckpointResponse variant")
            }
        case .sealFromCheckpointRequest:
            guard case .array(let items) = value, (3...6).contains(items.count),
                  case .bytes(let ckptBytes) = items[0],
                  case .bytes(let succDocBytes) = items[1],
                  case .bytes(let succScopeBytes) = items[2] else {
                throw ArcaError.invalidCbor("Invalid SealFromCheckpointRequest payload")
            }
            let expectedStateHash: ArcaStateHash?
            if items.count >= 4 {
                switch items[3] {
                case .null: expectedStateHash = nil
                case .bytes(let b): expectedStateHash = try ArcaStateHash(data: b)
                default: throw ArcaError.invalidCbor("Invalid SealFromCheckpointRequest.expectedStateHash")
                }
            } else {
                expectedStateHash = nil
            }
            let expectedCursor: UInt64?
            if items.count >= 5 {
                switch items[4] {
                case .null: expectedCursor = nil
                case .uint(let c): expectedCursor = c
                default: throw ArcaError.invalidCbor("Invalid SealFromCheckpointRequest.expectedCursor")
                }
            } else {
                expectedCursor = nil
            }
            let sourceScopeId: ArcaId?
            if items.count >= 6 {
                switch items[5] {
                case .null: sourceScopeId = nil
                case .bytes(let b): sourceScopeId = try ArcaId(data: b)
                default: throw ArcaError.invalidCbor("Invalid SealFromCheckpointRequest.sourceScopeId")
                }
            } else {
                sourceScopeId = nil
            }
            return .sealFromCheckpointRequest(
                checkpointId: try ArcaId(data: ckptBytes),
                successorDocumentId: try ArcaId(data: succDocBytes),
                successorScopeId: try ArcaId(data: succScopeBytes),
                expectedStateHash: expectedStateHash,
                expectedCursor: expectedCursor,
                sourceScopeId: sourceScopeId
            )
        case .undoMarkResponse:
            guard case .array(let items) = value, items.count == 8,
                  case .uint(let markId) = items[0],
                  case .uint(let undoDepth) = items[1],
                  case .uint(let redoDepth) = items[2],
                  case .array(let rawChangeIds) = items[3],
                  case .bytes(let hashBytes) = items[4],
                  case .bytes(let patches) = items[5],
                  case .bool(let canUndo) = items[6],
                  case .bool(let canRedo) = items[7] else {
                throw ArcaError.invalidCbor("Invalid UndoMarkResponse payload")
            }
            let changeIds = try rawChangeIds.map { item -> ArcaStateHash in
                guard case .bytes(let b) = item else {
                    throw ArcaError.invalidCbor("Expected 32-byte ChangeId in UndoMarkResponse.changeIds")
                }
                return try ArcaStateHash(data: b)
            }
            return .undoMarkResponse(
                markId: markId,
                undoDepth: undoDepth,
                redoDepth: redoDepth,
                changeIds: changeIds,
                stateHash: try ArcaStateHash(data: hashBytes),
                patches: patches,
                canUndo: canUndo,
                canRedo: canRedo
            )
        case .successorIdMapRequest:
            guard case .null = value else {
                throw ArcaError.invalidCbor("SuccessorIdMapRequest payload must be null")
            }
            return .successorIdMapRequest
        case .successorIdMapResponse:
            guard case .array(let items) = value, items.count == 4,
                  case .bytes(let hashBytes) = items[0],
                  case .bytes(let succDocBytes) = items[1],
                  case .bytes(let succScopeBytes) = items[2],
                  case .bytes(let mapBytes) = items[3] else {
                throw ArcaError.invalidCbor("Invalid SuccessorIdMapResponse payload")
            }
            return .successorIdMapResponse(
                sealedStateHash: try ArcaStateHash(data: hashBytes),
                successorDocumentId: try ArcaId(data: succDocBytes),
                successorScopeId: try ArcaId(data: succScopeBytes),
                mapBytes: mapBytes
            )
        case .multiFeedSubscribe:
            guard case .array(let items) = value, (items.count == 3 || items.count == 4),
                  case .uint(let modeCode) = items[1],
                  let mode = ArcaFeedMode(wireCode: modeCode),
                  case .uint(let maxBatch) = items[2],
                  (1...Self.maxFeedBatchChanges).contains(maxBatch) else {
                throw ArcaError.invalidCbor("Invalid MultiFeedSubscribe payload")
            }
            let afterCursor: UInt64?
            switch items[0] {
            case .null: afterCursor = nil
            case .uint(let c): afterCursor = c
            default: throw ArcaError.invalidCbor("Invalid MultiFeedSubscribe.afterCursor")
            }
            let expectedLogId: ArcaId?
            if items.count == 4 {
                switch items[3] {
                case .null: expectedLogId = nil
                case .bytes(let b): expectedLogId = try ArcaId(data: b)
                default: throw ArcaError.invalidCbor("Invalid MultiFeedSubscribe.expectedLogId")
                }
            } else {
                expectedLogId = nil
            }
            return .multiFeedSubscribe(
                afterCursor: afterCursor,
                mode: mode,
                maxBatchEvents: maxBatch,
                expectedLogId: expectedLogId
            )
        case .multiFeedBatch:
            guard case .array(let items) = value, items.count == 4,
                  case .array(let rawEvents) = items[0],
                  case .uint(let nextCursor) = items[1],
                  case .bool(let caughtUp) = items[2],
                  case .bytes(let logBytes) = items[3] else {
                throw ArcaError.invalidCbor("Invalid MultiFeedBatch payload")
            }
            let events = try rawEvents.map { try Self.decodeMultiFeedEvent($0) }
            return .multiFeedBatch(
                events: events,
                nextCursor: nextCursor,
                caughtUp: caughtUp,
                logId: try ArcaId(data: logBytes)
            )
        case .multiFeedCursorExpired:
            guard case .array(let items) = value, items.count == 3,
                  case .uint(let pruned) = items[0],
                  case .uint(let latest) = items[1],
                  case .bytes(let logBytes) = items[2] else {
                throw ArcaError.invalidCbor("Invalid MultiFeedCursorExpired payload")
            }
            return .multiFeedCursorExpired(
                prunedThroughCursor: pruned,
                latestCursor: latest,
                logId: try ArcaId(data: logBytes)
            )
        case .multiFeedUnsubscribe:
            guard case .null = value else {
                throw ArcaError.invalidCbor("MultiFeedUnsubscribe payload must be null")
            }
            return .multiFeedUnsubscribe
        }
    }

    private static func encodeChangeAttribution(_ attr: ArcaChangeAttribution) -> ArcaCborCodec.Value {
        .array([
            attr.principalId.map { .text($0) } ?? .null,
            attr.origin.map { .text($0) } ?? .null,
            attr.actingFor.map { .text($0) } ?? .null,
        ])
    }

    private static func decodeOptionalChangeAttribution(_ value: ArcaCborCodec.Value) throws -> ArcaChangeAttribution? {
        if case .null = value { return nil }
        guard case .array(let tuple) = value, tuple.count == 3 else {
            throw ArcaError.invalidCbor("Invalid ChangeAttribution tuple")
        }
        let principalId: String?
        switch tuple[0] {
        case .null: principalId = nil
        case .text(let s): principalId = s
        default: throw ArcaError.invalidCbor("Invalid ChangeAttribution.principalId")
        }
        let origin: String?
        switch tuple[1] {
        case .null: origin = nil
        case .text(let s): origin = s
        default: throw ArcaError.invalidCbor("Invalid ChangeAttribution.origin")
        }
        let actingFor: String?
        switch tuple[2] {
        case .null: actingFor = nil
        case .text(let s): actingFor = s
        default: throw ArcaError.invalidCbor("Invalid ChangeAttribution.actingFor")
        }
        return ArcaChangeAttribution(principalId: principalId, origin: origin, actingFor: actingFor)
    }

    private static func encodeMultiFeedEvent(_ event: ArcaMultiFeedEvent) -> ArcaCborCodec.Value {
        switch event {
        case .change(let globalCursor, let docId, let scopeId, let scopeCursor, let changeId, let actorId, let actorSeq, let txId, let bytes, let attr):
            return .array([
                .uint(globalCursor),
                .uint(0),
                .bytes(docId.data),
                .bytes(scopeId.data),
                .array([
                    .uint(scopeCursor),
                    .bytes(changeId.data),
                    .bytes(actorId.data),
                    .uint(actorSeq),
                    .bytes(txId.data),
                    bytes.map { .bytes($0) } ?? .null,
                    attr.map { Self.encodeChangeAttribution($0) } ?? .null,
                ]),
            ])
        case .scopeSealed(let globalCursor, let docId, let scopeId, let succDocId, let succScopeId, let sealedHash, let isRestore):
            return .array([
                .uint(globalCursor),
                .uint(1),
                .bytes(docId.data),
                .bytes(scopeId.data),
                .array([
                    .bytes(succDocId.data),
                    .bytes(succScopeId.data),
                    .bytes(sealedHash.data),
                    .bool(isRestore),
                ]),
            ])
        case .scopePurged(let globalCursor, let docId, let scopeId):
            return .array([
                .uint(globalCursor),
                .uint(2),
                .bytes(docId.data),
                .bytes(scopeId.data),
                .null,
            ])
        }
    }

    private static func decodeMultiFeedEvent(_ value: ArcaCborCodec.Value) throws -> ArcaMultiFeedEvent {
        guard case .array(let tuple) = value, tuple.count == 5,
              case .uint(let globalCursor) = tuple[0],
              case .uint(let kind) = tuple[1],
              case .bytes(let docBytes) = tuple[2],
              case .bytes(let scopeBytes) = tuple[3] else {
            throw ArcaError.invalidCbor("Invalid MultiFeedEvent tuple")
        }
        let docId = try ArcaId(data: docBytes)
        let scopeId = try ArcaId(data: scopeBytes)
        switch kind {
        case 0:
            guard case .array(let body) = tuple[4], (body.count == 6 || body.count == 7),
                  case .uint(let scopeCursor) = body[0],
                  case .bytes(let changeBytes) = body[1],
                  case .bytes(let actorBytes) = body[2],
                  case .uint(let actorSeq) = body[3],
                  case .bytes(let txBytes) = body[4] else {
                throw ArcaError.invalidCbor("Invalid MultiFeedEvent.change payload")
            }
            let canonicalBytes: Data?
            switch body[5] {
            case .null: canonicalBytes = nil
            case .bytes(let b): canonicalBytes = b
            default: throw ArcaError.invalidCbor("Invalid MultiFeedEvent.change canonicalBytes")
            }
            let attribution = body.count == 7 ? try Self.decodeOptionalChangeAttribution(body[6]) : nil
            return .change(
                globalCursor: globalCursor,
                documentId: docId,
                scopeId: scopeId,
                scopeCursor: scopeCursor,
                changeId: try ArcaStateHash(data: changeBytes),
                actorId: try ArcaId(data: actorBytes),
                actorSequence: actorSeq,
                transactionId: try ArcaId(data: txBytes),
                canonicalBytes: canonicalBytes,
                attribution: attribution
            )
        case 1:
            guard case .array(let body) = tuple[4], body.count == 4,
                  case .bytes(let succDocBytes) = body[0],
                  case .bytes(let succScopeBytes) = body[1],
                  case .bytes(let sealedHashBytes) = body[2],
                  case .bool(let isRestore) = body[3] else {
                throw ArcaError.invalidCbor("Invalid MultiFeedEvent.scopeSealed payload")
            }
            return .scopeSealed(
                globalCursor: globalCursor,
                documentId: docId,
                scopeId: scopeId,
                successorDocumentId: try ArcaId(data: succDocBytes),
                successorScopeId: try ArcaId(data: succScopeBytes),
                sealedStateHash: try ArcaStateHash(data: sealedHashBytes),
                isCheckpointRestore: isRestore
            )
        case 2:
            return .scopePurged(globalCursor: globalCursor, documentId: docId, scopeId: scopeId)
        default:
            throw ArcaError.invalidCbor("Invalid MultiFeedEvent kind \(kind)")
        }
    }

    internal static func validateDeviceId(_ deviceId: String) throws {
        let len = deviceId.utf8.count
        guard (1...Self.maxDeviceIdBytes).contains(len) else {
            throw ArcaError.invalidCbor("ClientOpen deviceId must be 1..=\(Self.maxDeviceIdBytes) UTF-8 bytes")
        }
    }

    internal static func validateCheckpointLabel(_ label: String) throws {
        let len = label.utf8.count
        guard len <= Self.maxCheckpointLabelBytes else {
            throw ArcaError.invalidCbor("Checkpoint label must be <= \(Self.maxCheckpointLabelBytes) UTF-8 bytes")
        }
    }

    private static func encodeCheckpointMetadata(_ meta: ArcaCheckpointMetadata) throws -> ArcaCborCodec.Value {
        try validateCheckpointLabel(meta.label)
        return .array([
            .bytes(meta.checkpointId.data),
            .uint(meta.snapshotGeneration),
            .bytes(meta.stateHash.data),
            .uint(meta.ingestCursor),
            .text(meta.label),
            meta.createdBy.map { .text($0) } ?? .null,
            .uint(meta.createdAtUnixSecs),
        ])
    }

    private static func decodeCheckpointMetadata(_ value: ArcaCborCodec.Value) throws -> ArcaCheckpointMetadata {
        guard case .array(let items) = value, items.count == 7,
              case .bytes(let idBytes) = items[0],
              case .uint(let gen) = items[1],
              case .bytes(let hashBytes) = items[2],
              case .uint(let cursor) = items[3],
              case .text(let label) = items[4],
              case .uint(let createdAt) = items[6] else {
            throw ArcaError.invalidCbor("Invalid CheckpointMetadata tuple")
        }
        try validateCheckpointLabel(label)
        let createdBy: String?
        switch items[5] {
        case .null:
            createdBy = nil
        case .text(let s):
            createdBy = s
        default:
            throw ArcaError.invalidCbor("CheckpointMetadata.createdBy must be text or null")
        }
        return ArcaCheckpointMetadata(
            checkpointId: try ArcaId(data: idBytes),
            snapshotGeneration: gen,
            stateHash: try ArcaStateHash(data: hashBytes),
            ingestCursor: cursor,
            label: label,
            createdBy: createdBy,
            createdAtUnixSecs: createdAt
        )
    }

    internal static func validateCanonicalActorMax(
        _ entries: [ArcaActorMaxEntry],
        label: String
    ) throws {
        for entry in entries where entry.sequence == 0 {
            throw ArcaError.invalidCbor("\(label) sequence must be >= 1")
        }
        for (previous, next) in zip(entries, entries.dropFirst())
            where !previous.actorId.bytes.lexicographicallyPrecedes(next.actorId.bytes) {
            throw ArcaError.invalidCbor("\(label) must be strictly sorted by actor_id without duplicates")
        }
    }

    internal static func validateCanonicalHeads(
        _ heads: [ArcaStateHash],
        label: String
    ) throws {
        for (previous, next) in zip(heads, heads.dropFirst())
            where !previous.bytes.lexicographicallyPrecedes(next.bytes) {
            throw ArcaError.invalidCbor("\(label) must be strictly sorted without duplicates")
        }
    }

    public static func decodeActorMaxEntries(
        _ items: [ArcaCborCodec.Value],
        label: String
    ) throws -> [ArcaActorMaxEntry] {
        let entries = try items.map { item -> ArcaActorMaxEntry in
            guard case .array(let pair) = item, pair.count == 2,
                  case .bytes(let actorBytes) = pair[0],
                  case .uint(let seq) = pair[1] else {
                throw ArcaError.invalidCbor("Invalid [actor_id, seq] entry in \(label)")
            }
            return ArcaActorMaxEntry(actorId: try ArcaId(data: actorBytes), sequence: seq)
        }
        try validateCanonicalActorMax(entries, label: label)
        return entries
    }

    public static func decodeHeads(
        _ items: [ArcaCborCodec.Value],
        label: String
    ) throws -> [ArcaStateHash] {
        let heads = try items.map { item -> ArcaStateHash in
            guard case .bytes(let b) = item else {
                throw ArcaError.invalidCbor("Expected 32-byte ChangeId in \(label)")
            }
            return try ArcaStateHash(data: b)
        }
        try validateCanonicalHeads(heads, label: label)
        return heads
    }

    internal static func validateCanonicalVersions(
        _ values: [UInt16],
        allowEmpty: Bool,
        label: String
    ) throws {
        if !allowEmpty && values.isEmpty {
            throw ArcaError.invalidCbor("\(label) must not be empty")
        }
        for (previous, next) in zip(values, values.dropFirst()) where previous >= next {
            throw ArcaError.invalidCbor("\(label) must be strictly sorted")
        }
    }

    private static func encodeVersions(_ values: [UInt16]) -> ArcaCborCodec.Value {
        .array(values.map { .uint(UInt64($0)) })
    }

    /// state-profile-id-set: sorted, unique, and each member in the state-profile-id grammar.
    internal static func validateStateProfiles(_ values: [String], allowEmpty: Bool, label: String) throws {
        if !allowEmpty && values.isEmpty {
            throw ArcaError.invalidCbor("\(label) must not be empty")
        }
        for value in values where !ArcaStateProfile.isIdentifier(value) {
            throw ArcaError.invalidCbor("\(label) contains a state profile identifier outside its grammar: \(value)")
        }
        for (previous, next) in zip(values, values.dropFirst()) where previous >= next {
            throw ArcaError.invalidCbor("\(label) must be strictly sorted without duplicates")
        }
    }

    private static func encodeStateProfiles(_ values: [String]) -> ArcaCborCodec.Value {
        .array(values.map { .text($0) })
    }

    private static func decodeStateProfiles(
        _ value: ArcaCborCodec.Value,
        allowEmpty: Bool,
        label: String
    ) throws -> [String] {
        guard case .array(let items) = value else {
            throw ArcaError.invalidCbor("Expected array for \(label)")
        }
        let values = try items.map { item -> String in
            guard case .text(let text) = item else {
                throw ArcaError.invalidCbor("Expected text in \(label)")
            }
            return text
        }
        try validateStateProfiles(values, allowEmpty: allowEmpty, label: label)
        return values
    }

    private static func decodeVersions(
        _ value: ArcaCborCodec.Value,
        allowEmpty: Bool,
        label: String
    ) throws -> [UInt16] {
        guard case .array(let items) = value else {
            throw ArcaError.invalidCbor("Expected array for \(label)")
        }
        let versions = try items.map { item -> UInt16 in
            guard case .uint(let u) = item, let u16 = UInt16(exactly: u) else {
                throw ArcaError.invalidCbor("Expected uint16 in \(label)")
            }
            return u16
        }
        try validateCanonicalVersions(versions, allowEmpty: allowEmpty, label: label)
        return versions
    }

    /// official-registry-sha256 = id32 (ADR-0022 decision 7, H1).
    private static func decodeOfficialRegistry(_ value: ArcaCborCodec.Value) throws -> ArcaStateHash {
        guard case .bytes(let hashBytes) = value else {
            throw ArcaError.invalidCbor("official-registry-sha256 must be a 32-byte string")
        }
        return try ArcaStateHash(data: hashBytes)
    }

    private static func decodeOptionalOfficialRegistry(_ value: ArcaCborCodec.Value) throws -> ArcaStateHash? {
        if case .null = value {
            return nil
        }
        return try decodeOfficialRegistry(value)
    }

    private static func requireField(
        _ fields: [String: ArcaCborCodec.Value],
        key: String
    ) throws -> ArcaCborCodec.Value {
        guard let v = fields[key] else {
            throw ArcaError.invalidCbor("Missing WireFrame field \(key)")
        }
        return v
    }

    private static func requireUInt64(
        _ fields: [String: ArcaCborCodec.Value],
        key: String
    ) throws -> UInt64 {
        guard case .uint(let u) = try requireField(fields, key: key) else {
            throw ArcaError.invalidCbor("Expected uint for WireFrame.\(key)")
        }
        return u
    }

    private static func requireBytes(
        _ fields: [String: ArcaCborCodec.Value],
        key: String
    ) throws -> Data {
        guard case .bytes(let b) = try requireField(fields, key: key) else {
            throw ArcaError.invalidCbor("Expected bytes for WireFrame.\(key)")
        }
        return b
    }
}

/// Connection state of an `ArcaRelaySyncSession`.
public enum ArcaRelayConnectionState: Equatable, Sendable {
    case disconnected
    case connecting
    case reconnecting(attempt: Int)
    case connected(serverStateHash: ArcaStateHash)
    case diverged(localStateHash: ArcaStateHash, serverStateHash: ArcaStateHash)
    case failed(String)
}

/// Alias for `ArcaRelayConnectionState`.
public typealias ArcaRelaySyncState = ArcaRelayConnectionState

/// SPEC-007 "Nack classes": whether a rejected `ChangeBatch` may succeed
/// unchanged later. Unknown codes are terminal.
public enum ArcaNackClass: Equatable, Sendable {
    case transient
    case terminal

    public static let transientCodes: Set<String> = [
        "BlockingCapacityExhausted",
        "PendingDependencies",
        "ProviderUnavailable",
        "AllocationFailed",
    ]

    public init(code: String) {
        self = Self.transientCodes.contains(code) ? .transient : .terminal
    }
}

public extension ArcaWireNack {
    /// Parses `retry_after_ms` from a `BlockingCapacityExhausted` room-lease-held Nack
    /// (`reason=room_lease_held; retry_after_ms=<ms>;`, `0.1.0-alpha.5` Item 2).
    var roomLeaseRetryAfterMs: UInt64? {
        guard code == "BlockingCapacityExhausted",
              diagnostic.contains("reason=room_lease_held") else {
            return nil
        }
        for part in diagnostic.split(separator: ";") {
            let trimmed = part.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.hasPrefix("retry_after_ms="),
               let val = UInt64(trimmed.dropFirst("retry_after_ms=".count)),
               val >= 1 {
                return val
            }
        }
        return nil
    }
}
