import Foundation

/// 16-byte runtime identifier (`DocumentId`, `ScopeId`, `ActorId`, `TextId`, `CommentId`, `ComponentId`).
public struct ArcaId: Hashable, Sendable, CustomStringConvertible {
    public static let zero = ArcaId(uncheckedBytes: [UInt8](repeating: 0, count: 16))

    public let bytes: [UInt8]

    private init(uncheckedBytes: [UInt8]) {
        self.bytes = uncheckedBytes
    }

    public init(bytes: [UInt8]) throws {
        guard bytes.count == 16 else {
            throw ArcaError.invalidIdentifier("InvalidIdLength: ArcaId must be 16 bytes, got \(bytes.count)")
        }
        self.bytes = bytes
    }

    public init(data: Data) throws {
        try self.init(bytes: Array(data))
    }

    public var data: Data {
        Data(bytes)
    }

    public init(repeating byte: UInt8) {
        self.bytes = [UInt8](repeating: byte, count: 16)
    }

    public init(repeatingNonZero byte: UInt8) throws {
        guard byte != 0 else {
            throw ArcaError.invalidIdentifier("InvalidArgument: ArcaId byte cannot be zero")
        }
        self.bytes = [UInt8](repeating: byte, count: 16)
    }

    public init(hex: String) throws {
        let decoded = try Self.decodeHex(hex, expectedByteCount: 16)
        try self.init(bytes: decoded)
    }

    public var hex: String {
        bytes.map { String(format: "%02x", $0) }.joined()
    }

    public var isZero: Bool {
        bytes.allSatisfy { $0 == 0 }
    }

    /// Generates a cryptographically strong non-zero random 16-byte identifier.
    public static func randomNonZero() -> ArcaId {
        var rng = SystemRandomNumberGenerator()
        while true {
            var buf = [UInt8](repeating: 0, count: 16)
            for i in 0..<16 {
                buf[i] = UInt8.random(in: 0...255, using: &rng)
            }
            if buf.contains(where: { $0 != 0 }) {
                return try! ArcaId(bytes: buf)
            }
        }
    }

    public var description: String {
        hex
    }

    public static func decodeHex(_ hex: String, expectedByteCount: Int) throws -> [UInt8] {
        let clean = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard clean.utf8.count == expectedByteCount * 2 else {
            throw ArcaError.invalidIdentifier("InvalidHexLength: Expected \(expectedByteCount * 2) hex chars, got \(clean.utf8.count)")
        }
        var out: [UInt8] = []
        out.reserveCapacity(expectedByteCount)
        var idx = clean.startIndex
        for _ in 0..<expectedByteCount {
            let nextIdx = clean.index(idx, offsetBy: 2)
            let pair = clean[idx..<nextIdx]
            guard let byte = UInt8(pair, radix: 16) else {
                throw ArcaError.invalidIdentifier("InvalidHexCharacter: Invalid hex byte: \(pair)")
            }
            out.append(byte)
            idx = nextIdx
        }
        return out
    }
}

/// 32-byte domain-separated digest (`ChangeId`, `KernelStateHash`, `SnapshotBlobHash`,
/// `ComponentRegistryHash`).
public struct ArcaStateHash: Hashable, Sendable, CustomStringConvertible {
    public static let zero = ArcaStateHash(uncheckedBytes: [UInt8](repeating: 0, count: 32))

    public let bytes: [UInt8]

    private init(uncheckedBytes: [UInt8]) {
        self.bytes = uncheckedBytes
    }

    public init(bytes: [UInt8]) throws {
        guard bytes.count == 32 else {
            throw ArcaError.invalidIdentifier("InvalidIdLength: ArcaStateHash must be 32 bytes")
        }
        self.bytes = bytes
    }

    public init(data: Data) throws {
        try self.init(bytes: Array(data))
    }

    public var data: Data {
        Data(bytes)
    }

    public init(hex: String) throws {
        let decoded = try ArcaId.decodeHex(hex, expectedByteCount: 32)
        try self.init(bytes: decoded)
    }

    public var hex: String {
        bytes.map { String(format: "%02x", $0) }.joined()
    }

    public var isZero: Bool {
        bytes.allSatisfy { $0 == 0 }
    }

    /// Generates a cryptographically strong non-zero random 32-byte state hash.
    public static func randomNonZero() -> ArcaStateHash {
        var rng = SystemRandomNumberGenerator()
        while true {
            var buf = [UInt8](repeating: 0, count: 32)
            for i in 0..<32 {
                buf[i] = UInt8.random(in: 0...255, using: &rng)
            }
            if buf.contains(where: { $0 != 0 }) {
                return try! ArcaStateHash(bytes: buf)
            }
        }
    }

    public var description: String {
        hex
    }
}

/// Native C ABI semantic version (`major.minor`).
public struct ArcaAbiVersionInfo: Equatable, Sendable {
    public let major: UInt16
    public let minor: UInt16

    public init(major: UInt16, minor: UInt16) {
        self.major = major
        self.minor = minor
    }
}

/// Alias matching the Native C ABI v1 `ArcaAbiVersion` semantic version pair (`RM7a`).
public typealias ArcaAbiVersion = ArcaAbiVersionInfo

/// Runtime capability negotiation metadata reported by `arca_abi_capabilities`.
public struct ArcaCapabilitiesInfo: Equatable, Sendable {
    public let abiVersion: ArcaAbiVersionInfo
    public let defaultChangeBodyVersion: UInt16
    public let defaultCanonicalStateEpoch: UInt16
    public let defaultSnapshotFormatVersion: UInt16
    public let defaultProtocolVersion: UInt16
    public let patchFormatVersion: UInt16
    public let textAnchorVersion: UInt16
    public let supportedChangeBodyMask: UInt32
    public let supportedStateEpochMask: UInt32
    public let supportedSnapshotVersionMask: UInt32
    public let supportedProtocolVersionMask: UInt32
    public let capabilityFlags: UInt32

    public init(
        abiVersion: ArcaAbiVersionInfo,
        defaultChangeBodyVersion: UInt16,
        defaultCanonicalStateEpoch: UInt16,
        defaultSnapshotFormatVersion: UInt16,
        defaultProtocolVersion: UInt16,
        patchFormatVersion: UInt16,
        textAnchorVersion: UInt16,
        supportedChangeBodyMask: UInt32,
        supportedStateEpochMask: UInt32,
        supportedSnapshotVersionMask: UInt32,
        supportedProtocolVersionMask: UInt32,
        capabilityFlags: UInt32
    ) {
        self.abiVersion = abiVersion
        self.defaultChangeBodyVersion = defaultChangeBodyVersion
        self.defaultCanonicalStateEpoch = defaultCanonicalStateEpoch
        self.defaultSnapshotFormatVersion = defaultSnapshotFormatVersion
        self.defaultProtocolVersion = defaultProtocolVersion
        self.patchFormatVersion = patchFormatVersion
        self.textAnchorVersion = textAnchorVersion
        self.supportedChangeBodyMask = supportedChangeBodyMask
        self.supportedStateEpochMask = supportedStateEpochMask
        self.supportedSnapshotVersionMask = supportedSnapshotVersionMask
        self.supportedProtocolVersionMask = supportedProtocolVersionMask
        self.capabilityFlags = capabilityFlags
    }
}

/// Structured error detail reported by the C ABI (`ArcaErrorDetail`).
public struct ArcaErrorDetailInfo: Equatable, Sendable {
    public let status: UInt32
    public let codeName: String
    public let message: String
    public let subcode: UInt32
    public let primaryValue: UInt64
    public let secondaryValue: UInt64

    public init(
        status: UInt32,
        codeName: String,
        message: String,
        subcode: UInt32,
        primaryValue: UInt64,
        secondaryValue: UInt64
    ) {
        self.status = status
        self.codeName = codeName
        self.message = message
        self.subcode = subcode
        self.primaryValue = primaryValue
        self.secondaryValue = secondaryValue
    }

    /// Canonical Rust `CollabError::code()` / TypeScript `ArcaError.code` string for this
    /// `(status, subcode)` pair (`schemas/native-abi-v1.json`, `SW8`).
    ///
    /// Pure numeric status/subcode constants keep `Arca9Client` free of native C FFI imports.
    public var code: String {
        switch status {
        case 0: // ARCA_STATUS_OK
            return "Ok"
        case 1: // ARCA_STATUS_NULL_POINTER
            return "NullPointer"
        case 2: // ARCA_STATUS_INVALID_ID
            switch subcode {
            case 1: // ARCA_SUBCODE_ID_INVALID_HEX_LENGTH
                return "InvalidHexLength"
            case 2: // ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER
                return "InvalidHexCharacter"
            default: // 0: ARCA_SUBCODE_ID_INVALID_LENGTH
                return "InvalidIdLength"
            }
        case 3: // ARCA_STATUS_INVALID_UTF8
            return "InvalidUtf8"
        case 4: // ARCA_STATUS_RUNTIME_ERROR
            return "RuntimeError"
        case 7: // ARCA_STATUS_INVALID_ARGUMENT
            return "InvalidArgument"
        case 8: // ARCA_STATUS_INVALID_RANGE
            switch subcode {
            case 1: // ARCA_SUBCODE_RANGE_UNKNOWN_CHANGE
                return "UnknownChange"
            case 2: // ARCA_SUBCODE_RANGE_UNKNOWN_ATOM
                return "UnknownAtom"
            default: // 0: ARCA_SUBCODE_RANGE_INVALID_RANGE
                return "InvalidRange"
            }
        case 9: // ARCA_STATUS_INVALID_ANCHOR
            return "InvalidAnchor"
        case 10: // ARCA_STATUS_PENDING_DEPENDENCIES
            return "PendingDependencies"
        case 11: // ARCA_STATUS_UNSUPPORTED_UNDO
            switch subcode {
            case 1...7: // ARCA_SUBCODE_UNDO_AVAILABLE .. ARCA_SUBCODE_UNDO_NO_VISIBLE_EFFECT
                return "UndoUnavailable"
            default: // 0: ARCA_SUBCODE_UNDO_GENERIC
                return "UnsupportedUndo"
            }
        case 12: // ARCA_STATUS_STALE_TRANSACTION
            switch subcode {
            case 1: // ARCA_SUBCODE_STALE_PRECONDITION_FAILED
                return "PreconditionFailed"
            case 2: // ARCA_SUBCODE_STALE_DOCUMENT_SEALED
                return "DocumentSealed"
            case 3: // ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED
                return "UndoMarkEvicted"
            case 4: // ARCA_SUBCODE_STALE_UNDO_MARK_STALE
                return "UndoMarkStale"
            default: // 0: ARCA_SUBCODE_STALE_TRANSACTION
                return "StaleTransaction"
            }
        case 13: // ARCA_STATUS_UNKNOWN_TRANSACTION
            return "UnknownTransaction"
        case 14: // ARCA_STATUS_EMPTY_TRANSACTION
            switch subcode {
            case 1: // ARCA_SUBCODE_EMPTY_INSERT_RUN
                return "EmptyInsertRun"
            default: // 0: ARCA_SUBCODE_EMPTY_OPERATIONS
                return "EmptyOperations"
            }
        case 15: // ARCA_STATUS_LIMIT_EXCEEDED
            return "LimitExceeded"
        case 16: // ARCA_STATUS_ALLOCATION_FAILED
            return "AllocationFailed"
        case 17: // ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION
            return "UnsupportedArtifactVersion"
        case 18: // ARCA_STATUS_INVALID_SNAPSHOT
            return "InvalidSnapshot"
        case 19: // ARCA_STATUS_CODEC_ERROR -> CollabError::Codec(_)
            return "Codec"
        case 20: // ARCA_STATUS_STRUCTURAL_ERROR -> CollabError::Structural(_) / subcodes
            switch subcode {
            case 1: // ARCA_SUBCODE_STRUCTURAL_INVALID_ACTOR_SEQUENCE
                return "InvalidActorSequence"
            case 2: // ARCA_SUBCODE_STRUCTURAL_INVALID_OPERATION_INDEX
                return "InvalidOperationIndex"
            case 3: // ARCA_SUBCODE_STRUCTURAL_ACTOR_FORK
                return "ActorFork"
            default: // 0: ARCA_SUBCODE_STRUCTURAL_GENERIC
                return "Structural"
            }
        case 21: // ARCA_STATUS_REVISION_MISMATCH
            switch subcode {
            case 1: // ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION
                return "StaleProjectionRevision"
            case 2: // ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH
                return "ProjectionInstanceMismatch"
            case 3...6: // ARCA_SUBCODE_REVISION_RESYNC_*
                return "ResyncRequired"
            default:
                return "ResyncRequired"
            }
        case 22: // ARCA_STATUS_ACTOR_EXHAUSTED
            switch subcode {
            case 2: // ARCA_SUBCODE_EXHAUSTED_REVISION
                return "RevisionExhausted"
            default: // 1: ARCA_SUBCODE_EXHAUSTED_ACTOR_SEQUENCE
                return "ActorSequenceExhausted"
            }
        case 23, 24, 25: // ARCA_STATUS_COMPONENT_KERNEL_ERROR, INVALID_COMPONENT_PLACEMENT, COMPONENT_TOMBSTONED
            switch subcode {
            case 1: // ARCA_SUBCODE_KERNEL_COMPONENT_DEFINITION_CONFLICT
                return "ComponentDefinitionConflict"
            case 2: // ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION
                return "UnsupportedComponentVersion"
            case 3: // ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE
                return "UnsupportedStateProfile"
            case 4: // ARCA_SUBCODE_KERNEL_INVALID_DEFINITION
                return "InvalidComponentDefinition"
            case 5: // ARCA_SUBCODE_KERNEL_INVALID_ENVELOPE
                return "InvalidComponentEnvelope"
            case 6: // ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT
                return "OwnershipConflict"
            case 7: // ARCA_SUBCODE_KERNEL_INVALID_COMPONENT_REFERENCE
                return "InvalidComponentReference"
            case 8: // ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT
                return "InvalidComponentPlacement"
            case 9: // ARCA_SUBCODE_KERNEL_COMPONENT_TOMBSTONED
                return "ComponentTombstoned"
            case 10: // ARCA_SUBCODE_KERNEL_MIGRATION_UNAVAILABLE
                return "MigrationUnavailable"
            case 11: // ARCA_SUBCODE_KERNEL_REGISTRY_MISMATCH
                return "ComponentRegistryMismatch"
            case 12: // ARCA_SUBCODE_KERNEL_LIMIT_EXCEEDED
                return "ComponentLimitExceeded"
            default:
                if status == 24 {
                    return "InvalidComponentPlacement"
                }
                if status == 25 {
                    return "ComponentTombstoned"
                }
                return "ComponentKernelError"
            }
        case 26: // ARCA_STATUS_AUTHORING_RECONCILIATION_REQUIRED
            return "AuthoringReconciliationRequired"
        case 27: // ARCA_STATUS_HANDLE_BUSY
            return "HandleBusy"
        case 28: // ARCA_STATUS_HANDLE_POISONED
            return "HandlePoisoned"
        case 255: // ARCA_STATUS_PANIC
            return "Panic"
        default:
            return codeName.isEmpty ? "UnknownStatus" : codeName
        }
    }
}

/// Errors thrown by the pure-Swift client, SwiftUI connector, and C ABI wrapper.
public enum ArcaError: Error, Equatable, Sendable, CustomStringConvertible {
    case abiError(ArcaErrorDetailInfo)
    case runtimeDisposed
    case invalidIdentifier(String)
    case invalidCbor(String)
    case conformanceFailure(String)
    case relayRejected(ArcaWireNack)
    case disconnected(String)
    /// A definition key `(type_id, schema_version)` that two registry entries share (ADR-0022 rule
    /// R-e). The connector never pins a hash from a key alone, so the host decides.
    case definitionKeyConflict(typeId: String, schemaVersion: UInt32, hashes: [ArcaStateHash])
    /// A definition key that no registry entry holds.
    case unsupportedComponentVersion(typeId: String, schemaVersion: UInt32)
    /// The linked native library reports an ABI version incompatible with the minimum version this
    /// connector requires (`RM7a`, ADR-0019 section 6).
    case abiVersionMismatch(found: ArcaAbiVersion, requiredMajor: UInt16, requiredMinor: UInt16)
    /// The linked library and the header that this connector compiled disagree on the layout of a
    /// host-allocated struct (ADR-0019 section 6), so reading either would use a stale stride.
    case abiLayoutMismatch(library: ArcaAbiLayoutInfo, header: ArcaAbiLayoutInfo)

    /// Produces a `PreconditionFailed`-coded `ArcaError` (`err.code == "PreconditionFailed"`).
    public static func preconditionFailed(_ message: String) -> ArcaError {
        .conformanceFailure("PreconditionFailed: \(message)")
    }

    /// Produces a `LimitExceeded`-coded `ArcaError` (`err.code == "LimitExceeded"`).
    public static func limitExceeded(_ message: String) -> ArcaError {
        .conformanceFailure("LimitExceeded: \(message)")
    }

    private static let canonicalErrorCodes: Set<String> = [
        // CollabError::code()
        "InvalidIdLength",
        "InvalidHexLength",
        "InvalidHexCharacter",
        "InvalidActorSequence",
        "ActorSequenceExhausted",
        "InvalidOperationIndex",
        "InvalidUtf8",
        "EmptyInsertRun",
        "EmptyOperations",
        "LimitExceeded",
        "AllocationFailed",
        "Codec",
        "Structural",
        "UnsupportedArtifactVersion",
        "InvalidSnapshot",
        "PendingDependencies",
        "ActorFork",
        "UnsupportedUndo",
        "UnknownTransaction",
        "StaleTransaction",
        "PreconditionFailed",
        "UndoMarkEvicted",
        "UndoMarkStale",
        "StaleProjectionRevision",
        "ProjectionInstanceMismatch",
        "RevisionExhausted",
        "ResyncRequired",
        "UndoUnavailable",
        "UnknownChange",
        "UnknownAtom",
        "InvalidAnchor",
        "InvalidRange",
        "DocumentSealed",
        // ComponentKernelError::code()
        "ComponentDefinitionConflict",
        "UnsupportedComponentVersion",
        "UnsupportedStateProfile",
        "InvalidComponentDefinition",
        "InvalidComponentEnvelope",
        "OwnershipConflict",
        "InvalidComponentReference",
        "InvalidComponentPlacement",
        "ComponentTombstoned",
        "MigrationUnavailable",
        "ComponentRegistryMismatch",
        "ComponentLimitExceeded",
        // Connector & C ABI status codes
        "RuntimeDisposed",
        "InvalidCbor",
        "Disconnected",
        "DefinitionKeyConflict",
        "StateHashDiverged",
        "DocumentScopeMismatch",
        "RelayHandshakeFailed",
        "SessionMismatch",
        "InvalidArgument",
        "InvalidState",
        "NullPointer",
        "RuntimeError",
        "AuthoringReconciliationRequired",
        "HandleBusy",
        "HandlePoisoned",
        "Panic",
        // SPEC-013 room ticket authentication & authorization
        "InvalidRoomTicket",
        "Unauthorized",
        "Forbidden",
        "TokenExpired",
        // Wave 1-5 relay, stream, checkpoint, policy, and feed errors
        "ChecksumMismatch",
        "PolicyRefused",
        "NotFound",
        "Superseded",
        "ProtocolError",
        "SlowConsumer",
        "InvalidFrame",
        "UnexpectedFrame",
        "OperationNotSupported",
        "InvalidCursor",
    ]

    private static func knownCodePrefix(in message: String) -> String? {
        if let colonIndex = message.firstIndex(of: ":") {
            let prefix = String(message[..<colonIndex])
            if canonicalErrorCodes.contains(prefix) {
                return prefix
            }
        }
        if canonicalErrorCodes.contains(message) {
            return message
        }
        return nil
    }

    /// Canonical Rust/TypeScript error code string (`CollabError::code()` / `ArcaError.code`, `SW8`).
    public var code: String {
        switch self {
        case .abiError(let detail):
            return detail.code
        case .runtimeDisposed:
            return "RuntimeDisposed"
        case .invalidIdentifier(let msg):
            return Self.knownCodePrefix(in: msg) ?? "InvalidIdLength"
        case .invalidCbor(let msg):
            return Self.knownCodePrefix(in: msg) ?? "InvalidCbor"
        case .conformanceFailure(let msg):
            return Self.knownCodePrefix(in: msg) ?? "InvalidState"
        case .relayRejected(let nack):
            return nack.code
        case .disconnected(let msg):
            return Self.knownCodePrefix(in: msg) ?? "Disconnected"
        case .definitionKeyConflict:
            return "DefinitionKeyConflict"
        case .unsupportedComponentVersion:
            return "UnsupportedComponentVersion"
        case .abiVersionMismatch:
            return "UnsupportedArtifactVersion"
        case .abiLayoutMismatch:
            return "UnsupportedArtifactVersion"
        }
    }

    public var description: String {
        switch self {
        case .abiError(let detail):
            return "\(detail.codeName) (status=\(detail.status), subcode=\(detail.subcode), p1=\(detail.primaryValue), p2=\(detail.secondaryValue)): \(detail.message)"
        case .runtimeDisposed:
            return "ArcaRuntimeHandle has already been disposed"
        case .invalidIdentifier(let msg):
            return "Invalid identifier: \(msg)"
        case .invalidCbor(let msg):
            return "Invalid CBOR artifact: \(msg)"
        case .conformanceFailure(let msg):
            return "Conformance failure: \(msg)"
        case .relayRejected(let nack):
            return "Relay rejected the request: \(nack)"
        case .disconnected(let msg):
            return "Disconnected: \(msg)"
        case .definitionKeyConflict(let typeId, let schemaVersion, let hashes):
            return "DefinitionKeyConflict: \(typeId)@\(schemaVersion) maps to \(hashes.count) definitions (\(hashes.map(\.hex).joined(separator: ", "))); a host command pins one hash"
        case .unsupportedComponentVersion(let typeId, let schemaVersion):
            return "UnsupportedComponentVersion: the registry holds no definition \(typeId)@\(schemaVersion)"
        case .abiVersionMismatch(let found, let requiredMajor, let requiredMinor):
            return "UnsupportedArtifactVersion: the linked native C ABI binary reports native ABI \(found.major).\(found.minor), but this connector requires \(requiredMajor).\(requiredMinor) or newer within major \(requiredMajor). Rebuild the Apple XCFramework with `python3 tools/build_apple_xcframework.py`."
        case .abiLayoutMismatch(let library, let header):
            return "UnsupportedArtifactVersion: the linked native C ABI binary lays out ArcaCommand \(library.commandSize) bytes and ArcaCommitResult \(library.commitResultSize) bytes, but the header this connector compiled lays out ArcaCommand \(header.commandSize) and ArcaCommitResult \(header.commitResultSize). Rebuild the Apple XCFramework with `python3 tools/build_apple_xcframework.py`, and delete the ignored .build directory of the Swift package if a stale Clang module cache still holds the old header."
        }
    }
}

/// The layout record of the host-allocated structs whose layout changed in RM4.5: `sizeof` of
/// `ArcaCommand` and `ArcaCommitResult` (`arca_abi_layout`, ADR-0019 section 6).
public struct ArcaAbiLayoutInfo: Equatable, Sendable {
    public let commandSize: UInt32
    public let commitResultSize: UInt32

    public init(commandSize: UInt32, commitResultSize: UInt32) {
        self.commandSize = commandSize
        self.commitResultSize = commitResultSize
    }
}

/// Mark boundary behavior (`ARCA_MARK_BOUNDARY_*`).
public enum ArcaMarkBoundaryMode: UInt32, Sendable, Equatable {
    case fixed = 0
    case expanding = 1
    case explicit = 2
}

/// Anchor association relative to concurrent insertions at the same position (`ARCA_ANCHOR_ASSOC_*`).
public enum ArcaAnchorAssociation: UInt32, Sendable, Equatable {
    case beforeConcurrent = 0
    case afterConcurrent = 1
}

/// Opaque versioned text anchor (`text-anchor-v1` CBOR bytes per ADR-0011 §3).
/// Connectors never inspect or construct internal `AtomId` fields directly.
public struct ArcaTextAnchor: Hashable, Sendable {
    public let cborBytes: Data

    public init(cborBytes: Data) {
        self.cborBytes = cborBytes
    }
}

/// Dataset column field type (`Text` or `Int`).
public enum ArcaDatasetFieldType: UInt32, Equatable, Sendable {
    case text = 0
    case int = 1
}

/// Dataset schema field descriptor.
public struct ArcaDatasetFieldSpec: Equatable, Sendable {
    public let fieldId: String
    public let fieldType: ArcaDatasetFieldType

    public init(fieldId: String, fieldType: ArcaDatasetFieldType) {
        self.fieldId = fieldId
        self.fieldType = fieldType
    }
}

/// Dataset cell value (`Text` or `Int`).
public enum ArcaDatasetCellValue: Equatable, Sendable {
    case text(String)
    case int(Int64)
}

/// Mark attribute value encoded into canonical CBOR when crossing the C ABI.
public enum ArcaMarkValue: Equatable, Sendable {
    case bool(Bool)
    case int(Int64)
    case text(String)
    case bytes(Data)
    case array([ArcaMarkValue])
    case map([(String, ArcaMarkValue)])
    case rawCanonicalCbor(Data)

    public static func == (lhs: ArcaMarkValue, rhs: ArcaMarkValue) -> Bool {
        switch (lhs, rhs) {
        case (.bool(let a), .bool(let b)):
            return a == b
        case (.int(let a), .int(let b)):
            return a == b
        case (.text(let a), .text(let b)):
            return a == b
        case (.bytes(let a), .bytes(let b)):
            return a == b
        case (.array(let a), .array(let b)):
            return a == b
        case (.map(let a), .map(let b)):
            guard a.count == b.count else { return false }
            let sortedA = a.sorted { lhs, rhs in
                Self.canonicalCborTextKeyPrecedes(lhs.0, rhs.0)
            }
            let sortedB = b.sorted { lhs, rhs in
                Self.canonicalCborTextKeyPrecedes(lhs.0, rhs.0)
            }
            for (pairA, pairB) in zip(sortedA, sortedB) {
                if pairA.0 != pairB.0 || pairA.1 != pairB.1 {
                    return false
                }
            }
            return true
        case (.rawCanonicalCbor(let a), .rawCanonicalCbor(let b)):
            return a == b
        default:
            return false
        }
    }

    /// RFC 8949 deterministic CBOR text-key ordering: shorter UTF-8 byte length first,
    /// then lexicographic UTF-8 byte order (strict weak ordering; Swift's stable sort
    /// preserves relative order when keys are equal).
    private static func canonicalCborTextKeyPrecedes(_ lhs: String, _ rhs: String) -> Bool {
        let lhsCount = lhs.utf8.count
        let rhsCount = rhs.utf8.count
        if lhsCount != rhsCount {
            return lhsCount < rhsCount
        }
        return lhs.utf8.lexicographicallyPrecedes(rhs.utf8)
    }
}

/// High-level semantic command descriptor for single-command execution or atomic transactions.
/// Application code cannot emit low-level replicated operations (`InsertRun`, `DeleteAtoms`, etc.).
public enum ArcaCommandSpec: Equatable, Sendable {
    case insertText(textId: ArcaId, scalarIndex: UInt64, text: String)
    case deleteText(textId: ArcaId, startScalar: UInt64, endScalar: UInt64)
    case setMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundary: ArcaMarkBoundaryMode
    )
    case clearMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundary: ArcaMarkBoundaryMode
    )
    case createTextComment(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: String,
        quotedContext: String?
    )
    /// A component command: sugar that the runtime handle expands into generic host commands
    /// (RM4.5 R5). It builds `CreateComponent`, `SetField`, and `AttachComponent` host commands from
    /// the registry keys of the runtime and, for a block, from its text-block order. The identity of
    /// what it creates is derived by the runtime and read from the result's `created` list, so a
    /// command carries none. A component command is stepped inside one transaction (rule I4).
    /// `createRootText` is the one step that creates a root text (ADR-0022 decision 2.3, RT1): a
    /// text exists only after it, and its identity is the root text that the result reports.
    case createRootText
    case createParagraph(blockIndex: UInt64)
    case createHeading(level: UInt8, blockIndex: UInt64)
    case createDataset(fields: [ArcaDatasetFieldSpec])
    case setDatasetCell(
        datasetId: ArcaId,
        rowId: String,
        fieldId: String,
        value: ArcaDatasetCellValue
    )
    case createTableView(datasetId: ArcaId)
    case createChartView(
        datasetId: ArcaId,
        labelField: String,
        valueField: String
    )
    /// Inserts one inline atom (host command 16, ADR-0024 decision 1) at a visible gap.
    case insertInline(textId: ArcaId, scalarIndex: UInt64, kind: ArcaInlineKind, value: ArcaMarkValue)
}

extension ArcaCommandSpec {
    /// Whether the command is component sugar that expands into host commands (RM4.5 R5), as
    /// opposed to a text command that has an `ArcaCommand` form.
    public var isComponentCommand: Bool {
        switch self {
        case .insertText, .deleteText, .setMark, .clearMark, .createTextComment:
            return false
        case .createRootText, .createParagraph, .createHeading, .createDataset, .setDatasetCell,
             .createTableView, .createChartView, .insertInline:
            return true
        }
    }
}

/// UTF-16 code unit range `{ start, len }` as emitted by `TextSplicePatch`.
public struct ArcaUtf16Range: Equatable, Hashable, Sendable {
    public let start: UInt64
    public let len: UInt64

    public init(start: UInt64, len: UInt64) {
        self.start = start
        self.len = len
    }

    public var end: UInt64 {
        start &+ len
    }
}

/// Unicode scalar value range `[start, end)`.
public struct ArcaScalarRange: Equatable, Hashable, Sendable {
    public let start: UInt64
    public let end: UInt64

    public init(start: UInt64, end: UInt64) {
        self.start = start
        self.end = end
    }
}

/// Where a component is attached (ADR-0022 decision 9: a placement target).
public enum ArcaPlacementTarget: Equatable, Hashable, Sendable {
    case scopeRoot
    case slot(parent: ArcaId, slot: String)
}

/// The state a component moves to when it leaves its slot (`new-state` of `ComponentRemoved`).
public enum ArcaRemovedState: UInt8, Equatable, Sendable {
    case detached = 1
    case tombstoned = 2
}

/// A changed field of a component: the field name and, for a map field, the changed key.
public struct ArcaFieldPath: Equatable, Hashable, Sendable {
    public let field: String
    public let key: String?

    public init(field: String, key: String?) {
        self.field = field
        self.key = key
    }
}

/// What a consumer resynchronizes for a patch it does not type (ADR-0022 rule P-U).
public enum ArcaPatchResyncTarget: Equatable, Sendable {
    /// The component or text named by `payload[0]`.
    case identifier(ArcaId)
    /// The whole document.
    case document
}

/// Incremental UI notification patch decoded from patch-list version 1 (ADR-0022 decision 9). Every
/// patch is encoded as `[kind, payload]`.
public enum ArcaPatch: Equatable, Sendable {
    case textInserted(textId: ArcaId, range: ArcaUtf16Range, text: String)
    case textDeleted(textId: ArcaId, range: ArcaUtf16Range)
    case marksChanged(textId: ArcaId, range: ArcaUtf16Range)
    case commentChanged(commentId: ArcaId)
    /// An inline atom became visible or hidden (kind 4, ADR-0024 decision 1, rule I9): `range` is
    /// the UTF-16 range of the atom (length 1), after the `textInserted` that shows it and before
    /// the `textDeleted` that removes it.
    case inlineChanged(textId: ArcaId, range: ArcaUtf16Range)
    /// A component became attached at `index` of `parent` (rule P-I).
    case componentInserted(componentId: ArcaId, parent: ArcaPlacementTarget, index: UInt32)
    /// A component left its slot (or its detached state) for `newState`.
    case componentRemoved(
        componentId: ArcaId,
        oldTarget: ArcaPlacementTarget?,
        oldIndex: UInt32?,
        newState: ArcaRemovedState
    )
    case componentMoved(
        componentId: ArcaId,
        oldTarget: ArcaPlacementTarget,
        oldIndex: UInt32,
        newTarget: ArcaPlacementTarget,
        newIndex: UInt32
    )
    /// A visible change of named fields of a component (rule P-C).
    case componentChanged(componentId: ArcaId, fieldPaths: [ArcaFieldPath])
    /// A projection derived from a component changed (rule P-D).
    case derivedChanged(componentId: ArcaId)
    /// Definitions became visible in the document registry.
    case registryChanged(definitionHashes: [Data])
    /// A kind this connector does not type (rule P-U): every kind above 11, and the kind 10 of
    /// ADR-0024. Its projections cannot be updated incrementally, so the document resynchronizes
    /// them from the runtime. `raw` holds the canonical bytes of the whole patch.
    case unrecognized(kind: UInt64, raw: Data, target: ArcaPatchResyncTarget)
}

/// Result of executing a single command inside an open transaction.
public struct ArcaCommandOutcome: Equatable, Sendable {
    public let patchFormatVersion: UInt16
    public let patchListCbor: Data
    public let patches: [ArcaPatch]
    /// The canonical `created-identities` list of the step (wire-protocol.cddl).
    public let createdCbor: Data
    /// The identities that the step created, in creation order (ADR-0022 decision 2.1).
    public let created: [ArcaCreatedIdentity]

    public init(
        patchFormatVersion: UInt16,
        patchListCbor: Data,
        patches: [ArcaPatch],
        createdCbor: Data,
        created: [ArcaCreatedIdentity]
    ) {
        self.patchFormatVersion = patchFormatVersion
        self.patchListCbor = patchListCbor
        self.patches = patches
        self.createdCbor = createdCbor
        self.created = created
    }
}

/// Result of committing a local command or transaction.
public struct ArcaCommitOutcome: Equatable, Sendable {
    public let changeId: ArcaStateHash
    public let stateHash: ArcaStateHash
    public let patchFormatVersion: UInt16
    public let outboundChangeBytes: Data
    public let patchListCbor: Data
    public let patches: [ArcaPatch]
    /// The canonical `created-identities` list of the change (wire-protocol.cddl).
    public let createdCbor: Data
    /// The identities that the change created, in creation order (ADR-0022 decision 2.1): a
    /// component, then each owned text of it in field-name order, or a comment thread.
    public let created: [ArcaCreatedIdentity]
    /// Why `patchListCbor` could not be decoded, if it could not. The commit
    /// itself happened: `outboundChangeBytes` stays valid either way.
    public let patchDecodeFailure: String?

    public init(
        changeId: ArcaStateHash,
        stateHash: ArcaStateHash,
        patchFormatVersion: UInt16,
        outboundChangeBytes: Data,
        patchListCbor: Data,
        patches: [ArcaPatch],
        createdCbor: Data,
        created: [ArcaCreatedIdentity],
        patchDecodeFailure: String?
    ) {
        self.changeId = changeId
        self.stateHash = stateHash
        self.patchFormatVersion = patchFormatVersion
        self.outboundChangeBytes = outboundChangeBytes
        self.patchListCbor = patchListCbor
        self.patches = patches
        self.createdCbor = createdCbor
        self.created = created
        self.patchDecodeFailure = patchDecodeFailure
    }

    /// Whether the patches cannot be applied incrementally.
    public var requiresProjectionResync: Bool {
        projectionResyncReason(patchDecodeFailure, patches) != nil
    }
}

/// Result of applying a remote change envelope.
public struct ArcaApplyOutcome: Equatable, Sendable {
    public let acceptedChanges: UInt64
    public let pendingChanges: UInt64
    public let stateHash: ArcaStateHash
    public let patchFormatVersion: UInt16
    public let patchListCbor: Data
    public let patches: [ArcaPatch]
    /// Why `patchListCbor` could not be decoded, if it could not. The change
    /// was applied either way.
    public let patchDecodeFailure: String?

    public init(
        acceptedChanges: UInt64,
        pendingChanges: UInt64,
        stateHash: ArcaStateHash,
        patchFormatVersion: UInt16,
        patchListCbor: Data,
        patches: [ArcaPatch],
        patchDecodeFailure: String?
    ) {
        self.acceptedChanges = acceptedChanges
        self.pendingChanges = pendingChanges
        self.stateHash = stateHash
        self.patchFormatVersion = patchFormatVersion
        self.patchListCbor = patchListCbor
        self.patches = patches
        self.patchDecodeFailure = patchDecodeFailure
    }

    /// Whether the patches cannot be applied incrementally.
    public var requiresProjectionResync: Bool {
        projectionResyncReason(patchDecodeFailure, patches) != nil
    }
}

/// Why a patch batch cannot be applied incrementally, or `nil` if it can.
public func projectionResyncReason(_ patchDecodeFailure: String?, _ patches: [ArcaPatch]) -> String? {
    if let patchDecodeFailure {
        return "undecodable patch list: \(patchDecodeFailure)"
    }
    for patch in patches {
        if case .unrecognized(let kind, _, _) = patch {
            return "unrecognized patch kind \(kind)"
        }
    }
    return nil
}

/// Full snapshot artifact produced by `snapshot()`.
public struct ArcaSnapshotOutcome: Equatable, Sendable {
    public let snapshotFormatVersion: UInt16
    public let canonicalStateEpoch: UInt16
    public let snapshotBlobBytes: Data
    public let snapshotBlobHash: ArcaStateHash
    public let canonicalStateBytes: Data
    public let kernelStateHash: ArcaStateHash

    public init(
        snapshotFormatVersion: UInt16,
        canonicalStateEpoch: UInt16,
        snapshotBlobBytes: Data,
        snapshotBlobHash: ArcaStateHash,
        canonicalStateBytes: Data,
        kernelStateHash: ArcaStateHash
    ) {
        self.snapshotFormatVersion = snapshotFormatVersion
        self.canonicalStateEpoch = canonicalStateEpoch
        self.snapshotBlobBytes = snapshotBlobBytes
        self.snapshotBlobHash = snapshotBlobHash
        self.canonicalStateBytes = canonicalStateBytes
        self.kernelStateHash = kernelStateHash
    }
}

/// Projected cell entry inside a `TableProjectionRow`.
public struct ArcaTableCellEntry: Equatable, Sendable {
    public let fieldId: String
    public let value: ArcaDatasetCellValue?

    public init(fieldId: String, value: ArcaDatasetCellValue?) {
        self.fieldId = fieldId
        self.value = value
    }
}

/// Projected row inside a `TableProjection`.
public struct ArcaTableRow: Equatable, Sendable {
    public let rowId: String
    public let cells: [ArcaTableCellEntry]

    public init(rowId: String, cells: [ArcaTableCellEntry]) {
        self.rowId = rowId
        self.cells = cells
    }

    public func cellValue(forField fieldId: String) -> ArcaDatasetCellValue? {
        cells.first(where: { $0.fieldId == fieldId })?.value ?? nil
    }
}

/// Decoded `TableProjection` (`table-projection-v1`).
public struct ArcaTableProjection: Equatable, Sendable {
    public let componentId: ArcaId
    public let datasetId: ArcaId
    public let fields: [ArcaDatasetFieldSpec]
    public let rows: [ArcaTableRow]

    public init(
        componentId: ArcaId,
        datasetId: ArcaId,
        fields: [ArcaDatasetFieldSpec],
        rows: [ArcaTableRow]
    ) {
        self.componentId = componentId
        self.datasetId = datasetId
        self.fields = fields
        self.rows = rows
    }
}

/// Projected point inside a `ChartProjection`.
public struct ArcaChartSeriesPoint: Equatable, Sendable {
    public let rowId: String
    public let label: String
    public let value: Int64

    public init(rowId: String, label: String, value: Int64) {
        self.rowId = rowId
        self.label = label
        self.value = value
    }
}

/// Decoded `ChartProjection` (`chart-projection-v1`).
public struct ArcaChartProjection: Equatable, Sendable {
    public let componentId: ArcaId
    public let datasetId: ArcaId
    public let labelFieldId: String
    public let valueFieldId: String
    public let points: [ArcaChartSeriesPoint]

    public init(
        componentId: ArcaId,
        datasetId: ArcaId,
        labelFieldId: String,
        valueFieldId: String,
        points: [ArcaChartSeriesPoint]
    ) {
        self.componentId = componentId
        self.datasetId = datasetId
        self.labelFieldId = labelFieldId
        self.valueFieldId = valueFieldId
        self.points = points
    }
}

/// SPEC-013 / ADR-0027 room ticket permission strings.
public enum ArcaRoomTicketPermission: String, CaseIterable, Equatable, Hashable, Sendable {
    case read = "read"
    case write = "write"
    case presence = "presence"
    case structural = "structural"
    case seal = "seal"
    case checkpoint = "checkpoint"
    case feed = "feed"

    /// Canonical permission string authorizing protected structural edits (ADR-0027).
    public static let structuralPermission: String = ArcaRoomTicketPermission.structural.rawValue
}

/// Hash computation strategy for native local mutations (`native-abi` `1.3`, ADR-0029 Item 9).
public enum ArcaHashMode: Equatable, Sendable {
    /// Compute canonical `KernelStateHash` eagerly on every commit/apply (default, ABI v1.0-1.2).
    case eager
    /// Defer canonical `KernelStateHash` computation on commit/apply and compute on demand via
    /// `stateHash()` / `stateHashHex()` (`native-abi` `1.3`).
    case deferred
}

/// Result of committing a local command or transaction with deferred state hashing (`native-abi` `1.3`).
public struct ArcaDeferredCommitOutcome: Equatable, Sendable {
    public let changeId: ArcaStateHash
    public let patchFormatVersion: UInt16
    public let outboundChangeBytes: Data
    public let patchListCbor: Data
    public let patches: [ArcaPatch]
    public let createdCbor: Data
    public let created: [ArcaCreatedIdentity]
    public let patchDecodeFailure: String?

    public init(
        changeId: ArcaStateHash,
        patchFormatVersion: UInt16,
        outboundChangeBytes: Data,
        patchListCbor: Data,
        patches: [ArcaPatch],
        createdCbor: Data,
        created: [ArcaCreatedIdentity],
        patchDecodeFailure: String?
    ) {
        self.changeId = changeId
        self.patchFormatVersion = patchFormatVersion
        self.outboundChangeBytes = outboundChangeBytes
        self.patchListCbor = patchListCbor
        self.patches = patches
        self.createdCbor = createdCbor
        self.created = created
        self.patchDecodeFailure = patchDecodeFailure
    }

    public var requiresProjectionResync: Bool {
        projectionResyncReason(patchDecodeFailure, patches) != nil
    }
}

/// Result of applying remote changes with deferred state hashing (`native-abi` `1.3`).
public struct ArcaDeferredApplyOutcome: Equatable, Sendable {
    public let acceptedChanges: UInt64
    public let pendingChanges: UInt64
    public let patchFormatVersion: UInt16
    public let patchListCbor: Data
    public let patches: [ArcaPatch]
    public let patchDecodeFailure: String?

    public init(
        acceptedChanges: UInt64,
        pendingChanges: UInt64,
        patchFormatVersion: UInt16,
        patchListCbor: Data,
        patches: [ArcaPatch],
        patchDecodeFailure: String?
    ) {
        self.acceptedChanges = acceptedChanges
        self.pendingChanges = pendingChanges
        self.patchFormatVersion = patchFormatVersion
        self.patchListCbor = patchListCbor
        self.patches = patches
        self.patchDecodeFailure = patchDecodeFailure
    }

    public var requiresProjectionResync: Bool {
        projectionResyncReason(patchDecodeFailure, patches) != nil
    }
}

/// Result of a chunked transaction commit (`native-abi` `1.3`, ADR-0029 Item 7).
public struct ArcaChunkedCommitOutcome: Equatable, Sendable {
    public let groupId: ArcaId
    public let changeIds: [ArcaStateHash]
    public let changes: [Data]
    public let createdCbor: Data
    public let created: [ArcaCreatedIdentity]
    public let patchFormatVersion: UInt16
    public let patchListCbor: Data
    public let patches: [ArcaPatch]
    public let stateHash: ArcaStateHash?
    public let patchDecodeFailure: String?

    public init(
        groupId: ArcaId,
        changeIds: [ArcaStateHash],
        changes: [Data],
        createdCbor: Data,
        created: [ArcaCreatedIdentity],
        patchFormatVersion: UInt16,
        patchListCbor: Data,
        patches: [ArcaPatch],
        stateHash: ArcaStateHash?,
        patchDecodeFailure: String?
    ) {
        self.groupId = groupId
        self.changeIds = changeIds
        self.changes = changes
        self.createdCbor = createdCbor
        self.created = created
        self.patchFormatVersion = patchFormatVersion
        self.patchListCbor = patchListCbor
        self.patches = patches
        self.stateHash = stateHash
        self.patchDecodeFailure = patchDecodeFailure
    }

    public var requiresProjectionResync: Bool {
        projectionResyncReason(patchDecodeFailure, patches) != nil
    }
}

/// Result of `undoToMark` on a native runtime (`native-abi` `1.3`, ADR-0029 Item 10).
public struct ArcaNativeUndoToMarkOutcome: Equatable, Sendable {
    public let markId: UInt64
    public let undoDepth: UInt64
    public let redoDepth: UInt64
    public let changeIds: [ArcaStateHash]
    public let changes: [Data]
    public let patchFormatVersion: UInt16
    public let patchListCbor: Data
    public let patches: [ArcaPatch]
    public let canUndo: Bool
    public let canRedo: Bool
    public let stateHash: ArcaStateHash?
    public let patchDecodeFailure: String?

    public init(
        markId: UInt64,
        undoDepth: UInt64,
        redoDepth: UInt64,
        changeIds: [ArcaStateHash],
        changes: [Data],
        patchFormatVersion: UInt16,
        patchListCbor: Data,
        patches: [ArcaPatch],
        canUndo: Bool,
        canRedo: Bool,
        stateHash: ArcaStateHash?,
        patchDecodeFailure: String?
    ) {
        self.markId = markId
        self.undoDepth = undoDepth
        self.redoDepth = redoDepth
        self.changeIds = changeIds
        self.changes = changes
        self.patchFormatVersion = patchFormatVersion
        self.patchListCbor = patchListCbor
        self.patches = patches
        self.canUndo = canUndo
        self.canRedo = canRedo
        self.stateHash = stateHash
        self.patchDecodeFailure = patchDecodeFailure
    }

    public var requiresProjectionResync: Bool {
        projectionResyncReason(patchDecodeFailure, patches) != nil
    }
}
