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
}

/// Thin-client read request variants (`schemas/wire-protocol.cddl#read-request-payload`).
public enum ArcaWireReadRequest: Equatable, Sendable {
    case query(queryBytes: Data)
    case registryKeys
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
        stateProfiles: [String]
    )
    case serverHello(
        maxFrameBytes: UInt64,
        presence: Bool,
        artifacts: ArcaArtifactTuple,
        stateHash: ArcaStateHash,
        officialRegistry: ArcaStateHash,
        stateProfiles: [String]
    )
    case versionSummary(mode: ArcaCatchUpMode, actorMax: [ArcaActorMaxEntry], heads: [ArcaStateHash])
    case catchUpBatch(changes: [Data], done: Bool, stateHash: ArcaStateHash)
    case changeBatch(changes: [Data])
    case snapshotStart(generation: UInt64, snapshotBlobHash: ArcaStateHash, totalBytes: UInt64, stateHash: ArcaStateHash)
    case snapshotChunk(offset: UInt64, data: Data, done: Bool)
    case ack(durableIds: [ArcaStateHash], existingIds: [ArcaStateHash])
    case nack(ArcaWireNack)
    case presenceUpdate(sequence: UInt64, body: Data)
    case ping
    case pong
    case close
    case clientOpen(maxFrameBytes: UInt64, presence: Bool)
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
    case readResponse(stateHash: ArcaStateHash, viewBytes: Data)
    case patchPush(changeIds: [ArcaStateHash], stateHash: ArcaStateHash, patches: Data)
    case sealRequest(successorDocumentId: ArcaId, successorScopeId: ArcaId)
    case lineageRequest
    case scopeLineage(predecessor: ArcaPredecessorLink?, seal: ArcaDocumentSeal?)
    case planReapplyRequest(ArcaWirePlanReapplyRequest)
    case planReapplyResponse(planBytes: Data)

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
        }
    }
}

/// SPEC-007 8-key canonical CBOR wire frame (`specs/007-sync-protocol.md`, `schemas/wire-protocol.cddl`).
public struct ArcaWireFrame: Equatable, Sendable {
    /// The single `sync-protocol-frame` version of the current contract (ADR-0021).
    public static let supportedProtocolVersion: UInt16 = 4
    public static let defaultMaxFrameBytes: UInt64 = 4 * 1024 * 1024
    public static let maxSnapshotChunkDataBytes: Int = 16_777_216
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
        presence: Bool = true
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
                stateProfiles: stateProfiles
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
        presence: Bool = true
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .clientOpen,
            sessionId: .zero,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .clientOpen(maxFrameBytes: maxFrameBytes, presence: presence)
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

    public static func sealRequest(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .sealRequest,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .sealRequest(successorDocumentId: successorDocumentId, successorScopeId: successorScopeId)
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
        seal: ArcaDocumentSeal?
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .scopeLineage,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .scopeLineage(predecessor: predecessor, seal: seal)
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
        guard case .clientHello(_, _, let offeredChange, let offeredEpoch, let offeredSnapshot, let offeredRegistry, let offeredProfiles) =
            clientHello.payload else {
            throw ArcaError.invalidCbor("ClientHello frame does not carry a ClientHello payload")
        }
        guard case .serverHello(_, _, let selected, _, let requiredRegistry, let roomProfiles) = payload else {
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
            let stateProfiles
        ):
            try Self.validateCanonicalVersions(changeBodyVersions, allowEmpty: false, label: "change-body-versions")
            try Self.validateCanonicalVersions(canonicalStateEpochs, allowEmpty: false, label: "canonical-state-epochs")
            try Self.validateCanonicalVersions(snapshotBlobVersions, allowEmpty: false, label: "snapshot-blob-versions")
            try Self.validateStateProfiles(stateProfiles, allowEmpty: false, label: "state-profiles")
            return .array([
                .uint(maxFrameBytes),
                .bool(presence),
                Self.encodeVersions(changeBodyVersions),
                Self.encodeVersions(canonicalStateEpochs),
                Self.encodeVersions(snapshotBlobVersions),
                .bytes(officialRegistry.data),
                Self.encodeStateProfiles(stateProfiles),
            ])
        case .serverHello(let maxFrameBytes, let presence, let artifacts, let stateHash, let officialRegistry, let stateProfiles):
            try Self.validateStateProfiles(stateProfiles, allowEmpty: false, label: "state-profiles")
            return .array([
                .uint(maxFrameBytes),
                .bool(presence),
                .uint(UInt64(artifacts.changeBodyVersion)),
                .uint(UInt64(artifacts.canonicalStateEpoch)),
                .uint(UInt64(artifacts.snapshotBlobVersion)),
                .bytes(stateHash.data),
                .bytes(officialRegistry.data),
                Self.encodeStateProfiles(stateProfiles),
            ])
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
        case .changeBatch(let changes):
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
        case .clientOpen(let maxFrameBytes, let presence):
            return .array([
                .uint(maxFrameBytes),
                .bool(presence),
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
            }
        case .readResponse(let stateHash, let viewBytes):
            return .array([
                .bytes(stateHash.data),
                .bytes(viewBytes),
            ])
        case .patchPush(let changeIds, let stateHash, let patches):
            guard !changeIds.isEmpty else {
                throw ArcaError.invalidCbor("PatchPush changeIds must not be empty")
            }
            return .array([
                .array(changeIds.map { .bytes($0.data) }),
                .bytes(stateHash.data),
                .bytes(patches),
            ])
        case .sealRequest(let successorDocumentId, let successorScopeId):
            return .array([
                .bytes(successorDocumentId.data),
                .bytes(successorScopeId.data),
            ])
        case .lineageRequest:
            return .null
        case .scopeLineage(let predecessor, let seal):
            let predVal = try predecessor.map { try ArcaReapplyPlanCodec.encodePredecessorLinkValue($0) } ?? .null
            let sealVal = try seal.map { try ArcaReapplyPlanCodec.encodeDocumentSealValue($0) } ?? .null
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
            guard case .array(let items) = value, items.count == 7,
                  case .uint(let maxBytes) = items[0],
                  case .bool(let presence) = items[1] else {
                throw ArcaError.invalidCbor("Invalid ClientHello payload")
            }
            return .clientHello(
                maxFrameBytes: maxBytes,
                presence: presence,
                changeBodyVersions: try decodeVersions(items[2], allowEmpty: false, label: "change-body-versions"),
                canonicalStateEpochs: try decodeVersions(items[3], allowEmpty: false, label: "canonical-state-epochs"),
                snapshotBlobVersions: try decodeVersions(items[4], allowEmpty: false, label: "snapshot-blob-versions"),
                officialRegistry: try decodeOfficialRegistry(items[5]),
                stateProfiles: try decodeStateProfiles(items[6], allowEmpty: false, label: "state-profiles")
            )
        case .serverHello:
            guard case .array(let items) = value, items.count == 8,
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
                stateProfiles: try decodeStateProfiles(items[7], allowEmpty: false, label: "state-profiles")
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
            guard case .array(let items) = value, items.count == 2,
                  case .uint(let maxBytes) = items[0],
                  case .bool(let presence) = items[1] else {
                throw ArcaError.invalidCbor("Invalid ClientOpen payload")
            }
            return .clientOpen(maxFrameBytes: maxBytes, presence: presence)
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
            default:
                throw ArcaError.invalidCbor("Invalid ReadRequest variant")
            }
        case .readResponse:
            guard case .array(let items) = value, items.count == 2,
                  case .bytes(let hashBytes) = items[0],
                  case .bytes(let viewBytes) = items[1] else {
                throw ArcaError.invalidCbor("Invalid ReadResponse payload")
            }
            return .readResponse(
                stateHash: try ArcaStateHash(data: hashBytes),
                viewBytes: viewBytes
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
            guard case .array(let items) = value, items.count == 2,
                  case .bytes(let succDocBytes) = items[0],
                  case .bytes(let succScopeBytes) = items[1] else {
                throw ArcaError.invalidCbor("Invalid SealRequest payload")
            }
            return .sealRequest(
                successorDocumentId: try ArcaId(data: Data(succDocBytes)),
                successorScopeId: try ArcaId(data: Data(succScopeBytes))
            )
        case .lineageRequest:
            guard case .null = value else {
                throw ArcaError.invalidCbor("LineageRequest payload must be null")
            }
            return .lineageRequest
        case .scopeLineage:
            guard case .array(let items) = value, items.count == 2 else {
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
            return .scopeLineage(predecessor: predecessor, seal: seal)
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
        }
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
