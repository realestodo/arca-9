import CArca9FFI
import Foundation
import os

/// Projection cursor `(instance_id, revision)` identifying a host's materialized projection state (`AB6`).
public struct ArcaProjectionCursorInfo: Equatable, Sendable {
    public let instanceId: ArcaId
    public let revision: UInt64

    public init(instanceId: ArcaId, revision: UInt64) {
        self.instanceId = instanceId
        self.revision = revision
    }

    internal init(cCursor: ArcaProjectionCursor) throws {
        self.instanceId = try ArcaId(cId: cCursor.instance_id)
        self.revision = cCursor.revision
    }

    internal var cCursor: ArcaProjectionCursor {
        ArcaProjectionCursor(instance_id: instanceId.cId, revision: revision)
    }
}

/// Diagnostic entry emitted in a `projection-patch-batch` (`schemas/wire-protocol.cddl#projection-diagnostic`).
public enum ArcaProjectionDiagnostic: Equatable, Sendable {
    case pendingDependencies(count: UInt64)
    case actorFork(actorId: ArcaId, canonical: ArcaStateHash, quarantined: ArcaStateHash)
    case quarantined(changes: [ArcaStateHash])
}

/// Revisioned projection patch batch (`schemas/wire-protocol.cddl#projection-patch-batch`).
public struct ArcaProjectionPatchBatch: Equatable, Sendable {
    public static let supportedBatchVersion: UInt16 = 1
    public static let supportedPatchFormatVersion: UInt16 = 1

    public let batchVersion: UInt16
    public let patchFormatVersion: UInt16
    public let instanceId: ArcaId
    public let baseRevision: UInt64
    public let revision: UInt64
    public let patches: [ArcaPatch]
    public let diagnostics: [ArcaProjectionDiagnostic]

    public init(
        batchVersion: UInt16 = ArcaProjectionPatchBatch.supportedBatchVersion,
        patchFormatVersion: UInt16 = ArcaProjectionPatchBatch.supportedPatchFormatVersion,
        instanceId: ArcaId,
        baseRevision: UInt64,
        revision: UInt64,
        patches: [ArcaPatch],
        diagnostics: [ArcaProjectionDiagnostic]
    ) {
        self.batchVersion = batchVersion
        self.patchFormatVersion = patchFormatVersion
        self.instanceId = instanceId
        self.baseRevision = baseRevision
        self.revision = revision
        self.patches = patches
        self.diagnostics = diagnostics
    }
}

/// Validation disposition returned by `ArcaRuntimeHandle.validatePatchBatch` (`ARCA_BATCH_DISPOSITION_*`).
public enum ArcaPatchBatchDisposition: UInt8, Equatable, Sendable {
    case ignoredOld = 0
    case apply = 1
}

/// Validated patch-batch transition outcome (`disposition` + `nextCursor`).
public struct ArcaPatchBatchValidation: Equatable, Sendable {
    public let disposition: ArcaPatchBatchDisposition
    public let nextCursor: ArcaProjectionCursorInfo

    public init(disposition: ArcaPatchBatchDisposition, nextCursor: ArcaProjectionCursorInfo) {
        self.disposition = disposition
        self.nextCursor = nextCursor
    }
}

/// Synchronized `(cursor, snapshot)` pair returned by `ArcaRuntimeHandle.projectionSnapshot()`.
public struct ArcaProjectionSnapshotOutcome: Equatable, Sendable {
    public let cursor: ArcaProjectionCursorInfo
    public let snapshot: ArcaSnapshotOutcome

    public init(cursor: ArcaProjectionCursorInfo, snapshot: ArcaSnapshotOutcome) {
        self.cursor = cursor
        self.snapshot = snapshot
    }
}

/// Commit outcome paired with its revisioned `projection-patch-batch` (`AB6`).
public struct ArcaProjectedCommitOutcome: Equatable, Sendable {
    public let commit: ArcaCommitOutcome
    public let patchBatchCbor: Data
    public let patchBatch: ArcaProjectionPatchBatch

    public init(
        commit: ArcaCommitOutcome,
        patchBatchCbor: Data,
        patchBatch: ArcaProjectionPatchBatch
    ) {
        self.commit = commit
        self.patchBatchCbor = patchBatchCbor
        self.patchBatch = patchBatch
    }
}

/// Batched remote apply outcome paired with its revisioned `projection-patch-batch` (`AB6`, `AB7`).
public struct ArcaProjectedApplyOutcome: Equatable, Sendable {
    public let apply: ArcaApplyOutcome
    public let patchBatchCbor: Data
    public let patchBatch: ArcaProjectionPatchBatch

    public init(
        apply: ArcaApplyOutcome,
        patchBatchCbor: Data,
        patchBatch: ArcaProjectionPatchBatch
    ) {
        self.apply = apply
        self.patchBatchCbor = patchBatchCbor
        self.patchBatch = patchBatch
    }
}

/// Decodes a canonical `projection-patch-batch` (`schemas/wire-protocol.cddl#projection-patch-batch`).
public func decodeProjectionPatchBatch(_ data: Data) throws -> ArcaProjectionPatchBatch {
    let root = try ArcaCborCodec.decodeRoot(data)
    guard case .array(let items) = root, items.count == 7 else {
        throw ArcaError.invalidCbor("projection-patch-batch must be a 7-element array")
    }
    guard case .uint(let rawBatchVer) = items[0],
          rawBatchVer == UInt64(ArcaProjectionPatchBatch.supportedBatchVersion) else {
        throw ArcaError.invalidCbor("projection-patch-batch batch-version must equal 1")
    }
    guard case .uint(let rawPatchVer) = items[1],
          rawPatchVer == UInt64(ArcaProjectionPatchBatch.supportedPatchFormatVersion) else {
        throw ArcaError.invalidCbor("projection-patch-batch patch-format-version must equal 1")
    }
    guard case .bytes(let instBytes) = items[2], instBytes.count == 16 else {
        throw ArcaError.invalidCbor("projection-patch-batch instance-id must be 16 bytes")
    }
    let instanceId = try ArcaId(data: Data(instBytes))
    guard instanceId != .zero else {
        throw ArcaError.invalidCbor("projection-patch-batch instance-id must be non-zero")
    }
    guard case .uint(let baseRevision) = items[3],
          case .uint(let revision) = items[4] else {
        throw ArcaError.invalidCbor("projection-patch-batch revisions must be unsigned integers")
    }
    guard case .array = items[5] else {
        throw ArcaError.invalidCbor("projection-patch-batch patches must be an array")
    }
    let patches = try ArcaCborCodec.decodePatchListV1(value: items[5])

    let validProgression =
        (revision == baseRevision && patches.isEmpty)
        || (baseRevision < UInt64.max && baseRevision + 1 == revision)
    guard validProgression else {
        throw ArcaError.invalidCbor(
            "projection-patch-batch revision progression (\(baseRevision) -> \(revision), patches=\(patches.count)) is invalid"
        )
    }

    guard case .array(let diagItems) = items[6] else {
        throw ArcaError.invalidCbor("projection-patch-batch diagnostics must be an array")
    }
    var diagnostics: [ArcaProjectionDiagnostic] = []
    diagnostics.reserveCapacity(diagItems.count)
    for (idx, diagItem) in diagItems.enumerated() {
        guard case .array(let parts) = diagItem,
              let first = parts.first,
              case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("projection-diagnostic[\(idx)] must be a tagged array")
        }
        switch (tag, parts.count) {
        case (0, 2):
            guard case .uint(let count) = parts[1] else {
                throw ArcaError.invalidCbor("projection-diag-pending count must be uint")
            }
            diagnostics.append(.pendingDependencies(count: count))
        case (1, 4):
            guard case .bytes(let actorBytes) = parts[1], actorBytes.count == 16,
                  case .bytes(let canonBytes) = parts[2], canonBytes.count == 32,
                  case .bytes(let quarBytes) = parts[3], quarBytes.count == 32 else {
                throw ArcaError.invalidCbor("projection-diag-actor-fork fields have invalid byte lengths")
            }
            let actorId = try ArcaId(data: Data(actorBytes))
            let canonical = try ArcaStateHash(data: Data(canonBytes))
            let quarantined = try ArcaStateHash(data: Data(quarBytes))
            guard canonical != quarantined else {
                throw ArcaError.invalidCbor("projection-diag-actor-fork canonical and quarantined hashes must differ")
            }
            diagnostics.append(.actorFork(actorId: actorId, canonical: canonical, quarantined: quarantined))
        case (2, 2):
            guard case .array(let rawHashes) = parts[1], !rawHashes.isEmpty else {
                throw ArcaError.invalidCbor("projection-diag-quarantined must be a non-empty array")
            }
            var changes: [ArcaStateHash] = []
            changes.reserveCapacity(rawHashes.count)
            var prevData: Data?
            for rawHash in rawHashes {
                guard case .bytes(let hBytes) = rawHash, hBytes.count == 32 else {
                    throw ArcaError.invalidCbor("projection-diag-quarantined change-id must be 32 bytes")
                }
                let hData = Data(hBytes)
                if let prev = prevData {
                    guard prev.lexicographicallyPrecedes(hData) else {
                        throw ArcaError.invalidCbor("projection-diag-quarantined hashes must be strictly ascending")
                    }
                }
                prevData = hData
                changes.append(try ArcaStateHash(data: hData))
            }
            diagnostics.append(.quarantined(changes: changes))
        default:
            throw ArcaError.invalidCbor("projection-diagnostic[\(idx)] has unknown tag \(tag) or arity \(parts.count)")
        }
    }

    return ArcaProjectionPatchBatch(
        batchVersion: UInt16(rawBatchVer),
        patchFormatVersion: UInt16(rawPatchVer),
        instanceId: instanceId,
        baseRevision: baseRevision,
        revision: revision,
        patches: patches,
        diagnostics: diagnostics
    )
}

extension ArcaCborCodec {
    /// Decodes a `patch-format-v1` array directly from an already-decoded `ArcaCborCodec.Value`,
    /// avoiding a redundant CBOR encode + decode round-trip in `decodeProjectionPatchBatch`.
    ///
    /// Maintenance note: keep this decoder in exact parity with `decodePatchListV1` /
    /// `decodePatchV1` in `Arca9Client/ArcaCborDecoder.swift` (all patch kinds, bounds,
    /// errors, and canonical CBOR validation) until `Arca9Client` exposes a shared
    /// `ArcaCborCodec.Value`-based entry point.
    internal static func decodePatchListV1(value: ArcaCborCodec.Value) throws -> [ArcaPatch] {
        guard case .array(let items) = value else {
            throw ArcaError.invalidCbor("Expected CBOR array for patch-format-v1")
        }
        return try items.map(decodePatchV1Value)
    }

    private static func expectPatchUInt64(_ value: Value, context: String) throws -> UInt64 {
        guard case .uint(let u) = value else {
            throw ArcaError.invalidCbor("Expected unsigned int for \(context)")
        }
        return u
    }

    private static func expectPatchUInt32(_ value: Value, context: String) throws -> UInt32 {
        guard let narrowed = UInt32(exactly: try expectPatchUInt64(value, context: context)) else {
            throw ArcaError.invalidCbor("Value out of range for \(context)")
        }
        return narrowed
    }

    private static func expectPatchText(_ value: Value, context: String) throws -> String {
        guard case .text(let s) = value else {
            throw ArcaError.invalidCbor("Expected text string for \(context)")
        }
        return s
    }

    private static func expectPatchId(_ value: Value, context: String) throws -> ArcaId {
        guard case .bytes(let b) = value else {
            throw ArcaError.invalidCbor("Expected 16-byte ID for \(context)")
        }
        return try ArcaId(bytes: Array(b))
    }

    private static func expectPatchPayload(_ value: Value, count: Int, context: String) throws -> [Value] {
        guard case .array(let items) = value, items.count == count else {
            throw ArcaError.invalidCbor("\(context) payload expects \(count) elements")
        }
        return items
    }

    private static func expectPatchPlacementTarget(
        _ value: Value,
        context: String
    ) throws -> ArcaPlacementTarget {
        guard case .array(let parts) = value, let first = parts.first,
              case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("Expected placement target for \(context)")
        }
        switch (tag, parts.count) {
        case (0, 1):
            return .scopeRoot
        case (1, 3):
            let slot = try expectPatchText(parts[2], context: "\(context).slot")
            guard !slot.isEmpty else {
                throw ArcaError.invalidCbor("Empty slot name for \(context)")
            }
            return .slot(
                parent: try expectPatchId(parts[1], context: "\(context).parent"),
                slot: slot
            )
        default:
            throw ArcaError.invalidCbor("Invalid placement target for \(context)")
        }
    }

    private static func decodePatchV1Value(_ value: Value) throws -> ArcaPatch {
        guard case .array(let fields) = value, fields.count == 2 else {
            throw ArcaError.invalidCbor("Expected [kind, payload] for patch-v1")
        }
        let kind = try expectPatchUInt64(fields[0], context: "patch-kind")
        let payload = fields[1]
        switch kind {
        case 0:
            let p = try expectPatchPayload(payload, count: 4, context: "TextInserted")
            return .textInserted(
                textId: try expectPatchId(p[0], context: "text-id"),
                range: ArcaUtf16Range(
                    start: try expectPatchUInt64(p[1], context: "range-start"),
                    len: try expectPatchUInt64(p[2], context: "range-len")
                ),
                text: try expectPatchText(p[3], context: "patch-text")
            )
        case 1, 2, 4:
            let context = kind == 1 ? "TextDeleted" : (kind == 2 ? "MarksChanged" : "InlineChanged")
            let p = try expectPatchPayload(payload, count: 3, context: context)
            let textId = try expectPatchId(p[0], context: "text-id")
            let range = ArcaUtf16Range(
                start: try expectPatchUInt64(p[1], context: "range-start"),
                len: try expectPatchUInt64(p[2], context: "range-len")
            )
            switch kind {
            case 1: return .textDeleted(textId: textId, range: range)
            case 2: return .marksChanged(textId: textId, range: range)
            default: return .inlineChanged(textId: textId, range: range)
            }
        case 3:
            let p = try expectPatchPayload(payload, count: 1, context: "CommentChanged")
            return .commentChanged(commentId: try expectPatchId(p[0], context: "comment-id"))
        case 5:
            let p = try expectPatchPayload(payload, count: 3, context: "ComponentInserted")
            return .componentInserted(
                componentId: try expectPatchId(p[0], context: "component-id"),
                parent: try expectPatchPlacementTarget(p[1], context: "parent"),
                index: try expectPatchUInt32(p[2], context: "index")
            )
        case 6:
            let p = try expectPatchPayload(payload, count: 4, context: "ComponentRemoved")
            let oldTarget: ArcaPlacementTarget?
            if case .null = p[1] {
                oldTarget = nil
            } else {
                oldTarget = try expectPatchPlacementTarget(p[1], context: "old-target")
            }
            let oldIndex: UInt32?
            if case .null = p[2] {
                oldIndex = nil
            } else {
                oldIndex = try expectPatchUInt32(p[2], context: "old-index")
            }
            guard (oldTarget == nil) == (oldIndex == nil) else {
                throw ArcaError.invalidCbor("ComponentRemoved names its old target and old index together")
            }
            let rawState = try expectPatchUInt64(p[3], context: "new-state")
            guard rawState == 1 || rawState == 2, let state = ArcaRemovedState(rawValue: UInt8(rawState)) else {
                throw ArcaError.invalidCbor("ComponentRemoved new-state must be 1 or 2")
            }
            return .componentRemoved(
                componentId: try expectPatchId(p[0], context: "component-id"),
                oldTarget: oldTarget,
                oldIndex: oldIndex,
                newState: state
            )
        case 7:
            let p = try expectPatchPayload(payload, count: 5, context: "ComponentMoved")
            return .componentMoved(
                componentId: try expectPatchId(p[0], context: "component-id"),
                oldTarget: try expectPatchPlacementTarget(p[1], context: "old-target"),
                oldIndex: try expectPatchUInt32(p[2], context: "old-index"),
                newTarget: try expectPatchPlacementTarget(p[3], context: "new-target"),
                newIndex: try expectPatchUInt32(p[4], context: "new-index")
            )
        case 8:
            let p = try expectPatchPayload(payload, count: 2, context: "ComponentChanged")
            guard case .array(let rawPaths) = p[1], !rawPaths.isEmpty else {
                throw ArcaError.invalidCbor("ComponentChanged expects at least one field path")
            }
            let paths: [ArcaFieldPath] = try rawPaths.map { rawPath in
                guard case .array(let pair) = rawPath, pair.count == 2 else {
                    throw ArcaError.invalidCbor("Expected [field, key] field path")
                }
                let field = try expectPatchText(pair[0], context: "field-name")
                guard (1...64).contains(field.utf8.count) else {
                    throw ArcaError.invalidCbor("field-name must be 1 to 64 bytes")
                }
                if case .null = pair[1] {
                    return ArcaFieldPath(field: field, key: nil)
                }
                return ArcaFieldPath(field: field, key: try expectPatchText(pair[1], context: "field-key"))
            }
            return .componentChanged(
                componentId: try expectPatchId(p[0], context: "component-id"),
                fieldPaths: paths
            )
        case 9:
            let p = try expectPatchPayload(payload, count: 1, context: "DerivedChanged")
            return .derivedChanged(componentId: try expectPatchId(p[0], context: "component-id"))
        case 11:
            let p = try expectPatchPayload(payload, count: 1, context: "RegistryChanged")
            guard case .array(let rawHashes) = p[0], !rawHashes.isEmpty else {
                throw ArcaError.invalidCbor("RegistryChanged expects at least one definition hash")
            }
            let hashes: [Data] = try rawHashes.map { rawHash in
                guard case .bytes(let digest) = rawHash, digest.count == 32 else {
                    throw ArcaError.invalidCbor("definition-hash must be 32 bytes")
                }
                return digest
            }
            return .registryChanged(definitionHashes: hashes)
        default:
            var target = ArcaPatchResyncTarget.document
            if case .array(let items) = payload, let first = items.first,
               case .bytes(let bytes) = first, bytes.count == 16 {
                target = .identifier(try ArcaId(data: bytes))
            }
            return .unrecognized(kind: kind, raw: encodeValue(value), target: target)
        }
    }
}

/// Safe synchronous wrapper around the Native C ABI v1 `ArcaRuntime *` handle.
///
/// Memory ownership:
/// - Every `ArcaByteBuffer`, `ArcaCommitResult`, `ArcaApplyResult`, and
///   `ArcaSnapshotArtifact` returned by `collab-ffi` is copied into Swift-owned
///   `Data` values and immediately released via `arca_*_free` in `defer` blocks.
/// - `close()` is idempotent and `deinit` guarantees `arca_runtime_destroy` is
///   called if not already closed.
public final class ArcaRuntimeHandle {
    private var raw: OpaquePointer?
    /// The text-block order of every open transaction that placed a block through the sugar,
    /// seeded once from the committed order and updated with each block that the transaction
    /// placed, as the Rust `BlockPlacer` does. It is dropped at commit and abort.
    private var blockOrderMirrors: [UInt64: [ArcaId]] = [:]
    /// The document and scope identifiers of this runtime: either those passed at creation or those
    /// carried in the canonical state of the restored snapshot.
    public let documentId: ArcaId
    public let scopeId: ArcaId
    public let actorId: ArcaId

    // MARK: - Static ABI Introspection

    public static let requiredAbiMajor: UInt16 = UInt16(ARCA_ABI_VERSION_MAJOR)
    public static let requiredAbiMinor: UInt16 = UInt16(ARCA_ABI_VERSION_MINOR)

    private static let destroyBusyCounter = OSAllocatedUnfairLock(initialState: 0)
    private static let logger = Logger(subsystem: "dev.arca9.swiftui", category: "ArcaRuntimeHandle")

    /// Counts how many times `ArcaRuntimeHandle.deinit` observed `ARCA_STATUS_HANDLE_BUSY` (`SW8`).
    public static var destroyBusyCount: Int {
        destroyBusyCounter.withLock { $0 }
    }

    internal static func recordDestroyStatus(_ status: arca_status_t, triggerAssertion: Bool = true) {
        if status == UInt32(ARCA_STATUS_HANDLE_BUSY) {
            destroyBusyCounter.withLock { $0 += 1 }
            logger.error("ArcaRuntimeHandle.deinit observed ARCA_STATUS_HANDLE_BUSY while destroying runtime handle")
            if triggerAssertion {
                assertionFailure("ArcaRuntimeHandle.deinit observed ARCA_STATUS_HANDLE_BUSY while destroying runtime handle")
            }
        }
    }

    public static func abiVersion() -> ArcaAbiVersionInfo {
        let v = arca_abi_version()
        return ArcaAbiVersionInfo(major: v.major, minor: v.minor)
    }

    public static func checkAbiVersion(
        expectedMajor: UInt16 = UInt16(ARCA_ABI_VERSION_MAJOR),
        minimumMinor: UInt16 = UInt16(ARCA_ABI_VERSION_MINOR)
    ) throws -> ArcaAbiVersionInfo {
        var actual = CArca9FFI.ArcaAbiVersion()
        let status = arca_abi_check_version(expectedMajor, minimumMinor, &actual)
        if status != ARCA_STATUS_OK {
            throw Self.makeThreadError(fallbackStatus: status)
        }
        return ArcaAbiVersionInfo(major: actual.major, minor: actual.minor)
    }

    /// Fails with `ArcaError.abiVersionMismatch` when `found` does not satisfy `(requiredMajor, requiredMinor)`.
    public static func verifyAbiVersion(
        found: ArcaAbiVersionInfo,
        requiredMajor: UInt16 = requiredAbiMajor,
        requiredMinor: UInt16 = requiredAbiMinor
    ) throws {
        if found.major != requiredMajor || found.minor < requiredMinor {
            throw ArcaError.abiVersionMismatch(
                found: found,
                requiredMajor: requiredMajor,
                requiredMinor: requiredMinor
            )
        }
    }

    // MARK: - ABI Version & Layout Guard (RM4.5 review fix F2, RM7a SW3)

    /// The layout of the structs of the header that this connector compiled.
    public static var headerLayout: ArcaAbiLayoutInfo {
        ArcaAbiLayoutInfo(
            commandSize: UInt32(MemoryLayout<ArcaCommand>.size),
            commitResultSize: UInt32(MemoryLayout<ArcaCommitResult>.size)
        )
    }

    /// The layout that the linked library reports (`arca_abi_layout`).
    public static func libraryLayout() throws -> ArcaAbiLayoutInfo {
        var layout = ArcaAbiLayout()
        let status = arca_abi_layout(&layout)
        if status != ARCA_STATUS_OK {
            throw Self.makeThreadError(fallbackStatus: status)
        }
        return ArcaAbiLayoutInfo(commandSize: layout.command_size, commitResultSize: layout.commit_result_size)
    }

    /// Fails with `abiLayoutMismatch` (a typed error that names both layouts and says to rebuild
    /// the XCFramework) when `library` and `header` differ.
    public static func verifyAbiLayout(library: ArcaAbiLayoutInfo, header: ArcaAbiLayoutInfo) throws {
        if library != header {
            throw ArcaError.abiLayoutMismatch(library: library, header: header)
        }
    }

    private static let abiVerification: Result<Void, ArcaError> = {
        do {
            var actual = CArca9FFI.ArcaAbiVersion()
            let versionStatus = arca_abi_check_version(requiredAbiMajor, requiredAbiMinor, &actual)
            let found = ArcaAbiVersionInfo(major: actual.major, minor: actual.minor)
            if versionStatus != ARCA_STATUS_OK {
                throw ArcaError.abiVersionMismatch(
                    found: found,
                    requiredMajor: requiredAbiMajor,
                    requiredMinor: requiredAbiMinor
                )
            }
            try verifyAbiVersion(found: found, requiredMajor: requiredAbiMajor, requiredMinor: requiredAbiMinor)
            try verifyAbiLayout(library: try libraryLayout(), header: headerLayout)
            return .success(())
        } catch let error as ArcaError {
            return .failure(error)
        } catch {
            return .failure(.invalidCbor("the ABI version and layout check failed: \(error)"))
        }
    }()

    /// Verifies BOTH `arca_abi_check_version(1, 3)` and `arca_abi_layout` against the compiled
    /// header once, on first use. Every runtime creation calls it before any struct crosses the
    /// boundary.
    public static func requireCompatibleAbiLayout() throws {
        try abiVerification.get()
    }

    public static func capabilities() throws -> ArcaCapabilitiesInfo {
        try Self.requireCompatibleAbiLayout()
        var caps = ArcaAbiCapabilities()
        let status = arca_abi_capabilities(&caps)
        if status != ARCA_STATUS_OK {
            throw Self.makeThreadError(fallbackStatus: status)
        }
        return ArcaCapabilitiesInfo(
            abiVersion: ArcaAbiVersionInfo(major: caps.abi_version.major, minor: caps.abi_version.minor),
            defaultChangeBodyVersion: caps.default_change_body_version,
            defaultCanonicalStateEpoch: caps.default_canonical_state_epoch,
            defaultSnapshotFormatVersion: caps.default_snapshot_format_version,
            defaultProtocolVersion: caps.default_protocol_version,
            patchFormatVersion: caps.patch_format_version,
            textAnchorVersion: caps.text_anchor_version,
            supportedChangeBodyMask: caps.supported_change_body_mask,
            supportedStateEpochMask: caps.supported_state_epoch_mask,
            supportedSnapshotVersionMask: caps.supported_snapshot_version_mask,
            supportedProtocolVersionMask: caps.supported_protocol_version_mask,
            capabilityFlags: caps.capability_flags
        )
    }

    // MARK: - Lifecycle

    /// Creates an empty Block Kernel document over the official component registry.
    public init(
        documentId: ArcaId,
        scopeId: ArcaId,
        actorId: ArcaId
    ) throws {
        try Self.requireCompatibleAbiLayout()
        var ptr: OpaquePointer?
        let status = arca_runtime_new(
            documentId.cId,
            scopeId.cId,
            actorId.cId,
            &ptr
        )
        guard status == ARCA_STATUS_OK, let validPtr = ptr else {
            throw Self.makeThreadError(fallbackStatus: status)
        }
        self.raw = validPtr
        self.documentId = documentId
        self.scopeId = scopeId
        self.actorId = actorId
    }

    /// Restores a document from canonical `snapshot-blob` bytes. Any other
    /// snapshot version is rejected with `UnsupportedArtifactVersion`.
    public init(
        snapshotBytes: Data,
        actorId: ArcaId
    ) throws {
        try Self.requireCompatibleAbiLayout()
        var ptr: OpaquePointer?
        let status: arca_status_t = snapshotBytes.withUnsafeBytes { rawBuf in
            arca_runtime_from_snapshot(
                rawBuf.bindMemory(to: UInt8.self).baseAddress,
                UInt64(rawBuf.count),
                actorId.cId,
                &ptr
            )
        }
        guard status == ARCA_STATUS_OK, let validPtr = ptr else {
            throw Self.makeThreadError(fallbackStatus: status)
        }
        var cDoc = ArcaId16()
        var cScope = ArcaId16()
        var cActor = ArcaId16()
        let docStatus = arca_runtime_document_id(validPtr, &cDoc)
        let scopeStatus = docStatus == ARCA_STATUS_OK
            ? arca_runtime_scope_id(validPtr, &cScope)
            : docStatus
        let actorStatus = scopeStatus == ARCA_STATUS_OK
            ? arca_runtime_actor_id(validPtr, &cActor)
            : scopeStatus
        guard actorStatus == ARCA_STATUS_OK else {
            var restored: OpaquePointer? = validPtr
            _ = arca_runtime_destroy(&restored)
            throw Self.makeThreadError(fallbackStatus: actorStatus)
        }
        do {
            self.documentId = try ArcaId(cId: cDoc)
            self.scopeId = try ArcaId(cId: cScope)
            self.actorId = try ArcaId(cId: cActor)
        } catch {
            var restored: OpaquePointer? = validPtr
            _ = arca_runtime_destroy(&restored)
            throw error
        }
        self.raw = validPtr
    }

    // MARK: - Handle-Level Identity Accessors (`AB3`, `SW7`)

    public func readDocumentId() throws -> ArcaId {
        let ptr = try requireHandle()
        var cId = ArcaId16()
        let status = arca_runtime_document_id(ptr, &cId)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try ArcaId(cId: cId)
    }

    public func readScopeId() throws -> ArcaId {
        let ptr = try requireHandle()
        var cId = ArcaId16()
        let status = arca_runtime_scope_id(ptr, &cId)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try ArcaId(cId: cId)
    }

    public func readActorId() throws -> ArcaId {
        let ptr = try requireHandle()
        var cId = ArcaId16()
        let status = arca_runtime_actor_id(ptr, &cId)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try ArcaId(cId: cId)
    }

    deinit {
        if raw != nil {
            var ptr: OpaquePointer? = raw
            let status = arca_runtime_destroy(&ptr)
            Self.recordDestroyStatus(status, triggerAssertion: true)
            raw = nil
        }
    }

    public var isClosed: Bool {
        raw == nil
    }

    /// Idempotently destroys the underlying `ArcaRuntime` handle.
    public func close() throws {
        guard raw != nil else {
            return
        }
        var ptr: OpaquePointer? = raw
        let status = arca_runtime_destroy(&ptr)
        if status != ARCA_STATUS_OK {
            throw Self.makeThreadError(fallbackStatus: status)
        }
        raw = nil
    }

    public func isPoisoned() throws -> Bool {
        let ptr = try requireHandle()
        var flag: UInt8 = 0
        let status = arca_runtime_is_poisoned(ptr, &flag)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return flag != 0
    }

    // MARK: - Semantic Commands

    @discardableResult
    public func insertText(
        textId: ArcaId,
        scalarIndex: UInt64,
        text: String
    ) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        let utf8 = Array(text.utf8)
        var rawResult = ArcaCommitResult()
        let status = utf8.withUnsafeBufferPointer { buf in
            arca_runtime_insert_text(
                ptr,
                textId.cId,
                scalarIndex,
                buf.baseAddress,
                UInt64(buf.count),
                &rawResult
            )
        }
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    @discardableResult
    public func deleteText(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64
    ) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaCommitResult()
        let status = arca_runtime_delete_text(
            ptr,
            textId.cId,
            startScalar,
            endScalar,
            &rawResult
        )
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    @discardableResult
    public func setMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundary: ArcaMarkBoundaryMode
    ) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        let keyBytes = Array(key.utf8)
        let valCbor = Array(ArcaCborCodec.encodeMarkValue(value))
        var rawResult = ArcaCommitResult()
        let status = keyBytes.withUnsafeBufferPointer { keyBuf in
            valCbor.withUnsafeBufferPointer { valBuf in
                arca_runtime_set_mark(
                    ptr,
                    textId.cId,
                    startScalar,
                    endScalar,
                    keyBuf.baseAddress,
                    UInt64(keyBuf.count),
                    valBuf.baseAddress,
                    UInt64(valBuf.count),
                    boundary.rawValue,
                    &rawResult
                )
            }
        }
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    @discardableResult
    public func clearMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundary: ArcaMarkBoundaryMode
    ) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        let keyBytes = Array(key.utf8)
        var rawResult = ArcaCommitResult()
        let status = keyBytes.withUnsafeBufferPointer { keyBuf in
            arca_runtime_clear_mark(
                ptr,
                textId.cId,
                startScalar,
                endScalar,
                keyBuf.baseAddress,
                UInt64(keyBuf.count),
                boundary.rawValue,
                &rawResult
            )
        }
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    @discardableResult
    /// Creates a comment thread on a text range as one change. The runtime derives the identity of
    /// the thread, and the outcome lists it in `created` (ADR-0022 decision 2.1); the host passes
    /// none.
    public func createTextComment(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: String,
        quotedContext: String? = nil
    ) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        let arena = CommandPinArena()
        var rawResult = ArcaCommitResult()
        let status: arca_status_t = withExtendedLifetime(arena) {
            let (bodyPtr, bodyLen) = arena.pinString(body)
            let (authorPtr, authorLen) = arena.pinString(createdBy)
            let (quotePtr, quoteLen): (UnsafePointer<UInt8>?, UInt64) = {
                if let quotedContext {
                    return arena.pinString(quotedContext)
                }
                return (nil, 0)
            }()
            return arca_runtime_create_text_comment(
                ptr,
                textId.cId,
                startScalar,
                endScalar,
                bodyPtr,
                bodyLen,
                authorPtr,
                authorLen,
                quotePtr,
                quoteLen,
                &rawResult
            )
        }
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    // MARK: - Host Commands and Component Sugar (RM4.5 R5)

    /// Runs one host command (canonical CBOR in the closed `host-command` grammar) as one atomic
    /// transaction: a step command is committed as a one-command change, and a batch (tag 14) as
    /// one change. The outcome lists the identities that the change created.
    @discardableResult
    public func transactHostCommand(
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaCommitResult()
        let status: arca_status_t = command.withUnsafeBytes { buffer in
            arca_runtime_transact_host_command(
                ptr,
                undoable ? 1 : 0,
                buffer.bindMemory(to: UInt8.self).baseAddress,
                UInt64(buffer.count),
                &rawResult
            )
        }
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    /// Runs one host step command inside the open transaction `txHandle`. The outcome lists the
    /// identities that the step created, which a later step of the same transaction names
    /// (ADR-0022 rule I4). A batch (tag 14) is refused.
    @discardableResult
    public func executeHostCommand(
        txHandle: UInt64,
        command: Data
    ) throws -> ArcaCommandOutcome {
        let ptr = try requireHandle()
        var rawPatches = ArcaByteBuffer()
        var rawCreated = ArcaByteBuffer()
        let status: arca_status_t = command.withUnsafeBytes { buffer in
            arca_runtime_execute_host_command(
                ptr,
                txHandle,
                buffer.bindMemory(to: UInt8.self).baseAddress,
                UInt64(buffer.count),
                &rawPatches,
                &rawCreated
            )
        }
        defer {
            arca_buffer_free(&rawPatches)
            arca_buffer_free(&rawCreated)
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let patchData = Self.copyBuffer(rawPatches)
        let createdData = Self.copyBuffer(rawCreated)
        return ArcaCommandOutcome(
            patchFormatVersion: UInt16(ARCA_PATCH_FORMAT_VERSION_V1),
            patchListCbor: patchData,
            patches: try ArcaCborCodec.decodePatchListV1(patchData),
            createdCbor: createdData,
            created: try ArcaHostCommandCodec.decodeCreatedIdentities(createdData)
        )
    }

    /// Convenience wrapper encoding one `ArcaHostStepCommand` and executing it inside `txHandle`.
    @discardableResult
    public func executeHostStep(
        txHandle: UInt64,
        _ step: ArcaHostStepCommand
    ) throws -> ArcaCommandOutcome {
        try executeHostCommand(
            txHandle: txHandle,
            command: try ArcaHostCommandCodec.encodeStep(step)
        )
    }

    // MARK: - Anchor-Accurate Successor Re-Application Plan Execution (ADR-0026, RM10d)

    @discardableResult
    public func applyReapplyPlan(
        _ planBytes: Data,
        undoable: Bool = true
    ) throws -> [ArcaCommitOutcome] {
        try applyReapplyPlan(try ArcaReapplyPlanCodec.decodePlan(planBytes), undoable: undoable)
    }

    @discardableResult
    public func applyReapplyPlan(
        _ plan: ArcaSuccessorReapplyPlan,
        undoable: Bool = true
    ) throws -> [ArcaCommitOutcome] {
        _ = try requireHandle()
        _ = try ArcaReapplyPlanCodec.encodePlan(plan)

        guard self.documentId == plan.successorDocumentId,
              self.scopeId == plan.successorScopeId else {
            throw ArcaError.invalidIdentifier(
                "InvalidRange: runtime scope (\(self.documentId), \(self.scopeId)) does not match plan successor (\(plan.successorDocumentId), \(plan.successorScopeId))"
            )
        }

        let chunks = Self.partitionReapplyChunks(plan.steps)
        guard !chunks.isEmpty else {
            return []
        }

        if chunks.count > 1 {
            let preflight = try ArcaRuntimeHandle(
                snapshotBytes: try self.snapshot().snapshotBlobBytes,
                actorId: self.actorId
            )
            defer {
                do {
                    try preflight.close()
                } catch {}
            }
            _ = try preflight.executeReapplyPlanChunks(plan, chunks: chunks, undoable: undoable)
        }

        return try executeReapplyPlanChunks(plan, chunks: chunks, undoable: undoable)
    }

    private func executeReapplyPlanChunks(
        _ plan: ArcaSuccessorReapplyPlan,
        chunks: [(Int, Int)],
        undoable: Bool
    ) throws -> [ArcaCommitOutcome] {
        struct CreatedSlotKey: Hashable {
            let stepIndex: UInt32
            let slot: UInt32
        }

        enum StagedScalar {
            case committed(Int)
            case inserted
        }

        enum PostStepStagedUpdate {
            case none
            case insert(textId: ArcaId, index: Int, count: Int)
            case delete(textId: ArcaId, range: Range<Int>)
        }

        var createdSteps: [CreatedSlotKey: ArcaCreatedIdentity] = [:]
        var commits: [ArcaCommitOutcome] = []
        commits.reserveCapacity(chunks.count)

        func resolveComponent(_ ref: ArcaReapplyIdRef) throws -> ArcaId {
            switch ref {
            case .concrete(let id):
                return id
            case .created(let stepIndex, let slot):
                guard let created = createdSteps[CreatedSlotKey(stepIndex: stepIndex, slot: slot)],
                      created.kind == .component else {
                    throw ArcaError.invalidIdentifier("InvalidRange: unresolved symbolic component (\(stepIndex), \(slot))")
                }
                return created.id
            }
        }

        func resolveText(_ ref: ArcaReapplyIdRef) throws -> ArcaId {
            switch ref {
            case .concrete(let id):
                return id
            case .created(let stepIndex, let slot):
                guard let created = createdSteps[CreatedSlotKey(stepIndex: stepIndex, slot: slot)],
                      created.kind == .text || created.kind == .rootText else {
                    throw ArcaError.invalidIdentifier("InvalidRange: unresolved symbolic text (\(stepIndex), \(slot))")
                }
                return created.id
            }
        }

        func resolveComment(_ ref: ArcaReapplyIdRef) throws -> ArcaId {
            switch ref {
            case .concrete(let id):
                return id
            case .created(let stepIndex, let slot):
                guard let created = createdSteps[CreatedSlotKey(stepIndex: stepIndex, slot: slot)],
                      created.kind == .comment else {
                    throw ArcaError.invalidIdentifier("InvalidRange: unresolved symbolic comment (\(stepIndex), \(slot))")
                }
                return created.id
            }
        }

        func resolveBlockRef(_ ref: ArcaReapplyBlockRef) throws -> ArcaBlockRef {
            switch ref {
            case .start:
                return .start
            case .end:
                return .end
            case .component(let idRef):
                return .component(try resolveComponent(idRef))
            }
        }

        func resolvePlacementTarget(_ target: ArcaReapplyPlacementTarget) throws -> ArcaPlacementTarget {
            switch target {
            case .scopeRoot:
                return .scopeRoot
            case .slot(let parent, let slot):
                return .slot(parent: try resolveComponent(parent), slot: slot)
            case .cellSlot(let parent, let key):
                let parentId = try resolveComponent(parent)
                let colId = try resolveComponent(key)
                return .slot(parent: parentId, slot: "cell:\(colId.hex)")
            }
        }

        for (startStep, endStep) in chunks {
            var stagedTexts: [ArcaId: [StagedScalar]] = [:]
            var executedInChunk = 0
            let txHandle = try beginTransaction(undoable: undoable)

            func ensureStagedText(_ textId: ArcaId) throws -> [StagedScalar] {
                if let existing = stagedTexts[textId] {
                    return existing
                }
                let committedCount = try visibleText(textId: textId).unicodeScalars.count
                let seeded = (0..<committedCount).map { StagedScalar.committed($0) }
                stagedTexts[textId] = seeded
                return seeded
            }

            func resolvePos(
                textId: ArcaId,
                pos: ArcaReapplyTextPos
            ) throws -> UInt64 {
                let staged = try ensureStagedText(textId)
                let len = staged.count
                switch pos {
                case .scalar(let s):
                    return s
                case .seedAnchor(let intraGapOffset, let anchorBytes):
                    let anchor = try ArcaReapplyPlanCodec.decodeTextAnchorV1(anchorBytes)
                    guard anchor.textId == textId else {
                        throw ArcaError.invalidCbor("InvalidAnchor: SeedAnchor text_id mismatch")
                    }
                    let stepOffset = Int(clamping: intraGapOffset)
                    let committedBase: Int
                    do {
                        committedBase = Int(clamping: try resolveAnchor(ArcaTextAnchor(cborBytes: anchorBytes)))
                    } catch {
                        return UInt64(min(stepOffset, len))
                    }

                    let stagedBase: Int
                    switch anchor.association {
                    case .beforeConcurrent:
                        switch anchor.left {
                        case .start:
                            stagedBase = 0
                        case .end:
                            stagedBase = len
                        case .atom:
                            stagedBase = staged.lastIndex(where: { item in
                                if case .committed(let c) = item {
                                    return c < committedBase
                                }
                                return false
                            }).map { $0 + 1 } ?? 0
                        }

                    case .afterConcurrent:
                        switch anchor.right {
                        case .start:
                            stagedBase = 0
                        case .end:
                            stagedBase = len
                        case .atom:
                            stagedBase = staged.firstIndex(where: { item in
                                if case .committed(let c) = item {
                                    return c >= committedBase
                                }
                                return false
                            }) ?? len
                        }
                    }
                    let sum = stagedBase.addingReportingOverflow(stepOffset)
                    let resolved = sum.overflow ? len : sum.partialValue
                    return UInt64(min(resolved, len))
                }
            }

            func hasOutOfRangeScalar(_ span: ArcaReapplyTextSpan, len: Int) -> Bool {
                if case .scalar(let s) = span.start, s > UInt64(len) {
                    return true
                }
                if case .scalar(let e) = span.end, e > UInt64(len) {
                    return true
                }
                return false
            }

            do {
                for offset in 0..<(endStep - startStep) {
                    let stepIndex = UInt32(startStep + offset)
                    let step = plan.steps[startStep + offset]
                    let stepCommandBytes: Data?
                    var postStepUpdate: PostStepStagedUpdate = .none

                    switch step {
                    case .insertText(let textRef, let pos, let content):
                        let textId = try resolveText(textRef)
                        let added = content.unicodeScalars.count
                        let idx = try resolvePos(textId: textId, pos: pos)
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .insertText(textId: textId, scalarIndex: idx, text: content)
                        )
                        postStepUpdate = .insert(textId: textId, index: Int(clamping: idx), count: added)

                    case .deleteText(let textRef, let span):
                        let textId = try resolveText(textRef)
                        let len = try ensureStagedText(textId).count
                        let startIdx = try resolvePos(textId: textId, pos: span.start)
                        let endIdx = try resolvePos(textId: textId, pos: span.end)
                        if startIdx >= endIdx && !hasOutOfRangeScalar(span, len: len) {
                            stepCommandBytes = nil
                        } else {
                            stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                                .deleteText(textId: textId, startScalar: startIdx, endScalar: endIdx)
                            )
                            postStepUpdate = .delete(
                                textId: textId,
                                range: Int(clamping: startIdx)..<Int(clamping: endIdx)
                            )
                        }

                    case .setMark(let textRef, let span, let key, let value, let boundary):
                        let textId = try resolveText(textRef)
                        let len = try ensureStagedText(textId).count
                        let startIdx = try resolvePos(textId: textId, pos: span.start)
                        let endIdx = try resolvePos(textId: textId, pos: span.end)
                        if startIdx >= endIdx && !hasOutOfRangeScalar(span, len: len) {
                            stepCommandBytes = nil
                        } else {
                            stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                                .setMark(
                                    textId: textId,
                                    startScalar: startIdx,
                                    endScalar: endIdx,
                                    key: key,
                                    value: value,
                                    boundary: boundary
                                )
                            )
                        }

                    case .clearMark(let textRef, let span, let key, let boundary):
                        let textId = try resolveText(textRef)
                        let len = try ensureStagedText(textId).count
                        let startIdx = try resolvePos(textId: textId, pos: span.start)
                        let endIdx = try resolvePos(textId: textId, pos: span.end)
                        if startIdx >= endIdx && !hasOutOfRangeScalar(span, len: len) {
                            stepCommandBytes = nil
                        } else {
                            stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                                .clearMark(
                                    textId: textId,
                                    startScalar: startIdx,
                                    endScalar: endIdx,
                                    key: key,
                                    boundary: boundary
                                )
                            )
                        }

                    case .createComment(let textRef, let span, let body, let createdBy, let quotedContext):
                        let textId = try resolveText(textRef)
                        let len = try ensureStagedText(textId).count
                        let startIdx = try resolvePos(textId: textId, pos: span.start)
                        var endIdx = try resolvePos(textId: textId, pos: span.end)
                        if endIdx <= startIdx && startIdx < UInt64(len) && !hasOutOfRangeScalar(span, len: len) {
                            endIdx = startIdx + 1
                        }
                        stepCommandBytes = ArcaReapplyPlanCodec.encodeResolvedHostCommentCreate(
                            textId: textId,
                            startScalar: startIdx,
                            endScalar: endIdx,
                            body: body,
                            createdBy: createdBy,
                            quotedContext: quotedContext
                        )

                    case .createComponent(let definition, let initialFields, let references):
                        let resolvedRefs: [(String, ArcaComponentReference)] = try references.map { (name, r) in
                            (
                                name,
                                ArcaComponentReference(
                                    targetScope: r.targetScope,
                                    targetComponent: try resolveComponent(r.targetComponent)
                                )
                            )
                        }
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .createComponent(
                                definition: definition,
                                initialFields: initialFields,
                                references: resolvedRefs
                            )
                        )

                    case .setField(let compRef, let field, let key, let value):
                        let compId = try resolveComponent(compRef)
                        let resolvedKey: String?
                        switch key {
                        case .none:
                            resolvedKey = nil
                        case .literal(let s):
                            resolvedKey = s
                        case .column(let colRef):
                            resolvedKey = try resolveComponent(colRef).hex
                        }
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .setField(componentId: compId, field: field, key: resolvedKey, value: value)
                        )

                    case .appendRegistryDefinitions(let definitions):
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .appendRegistryDefinitions(definitions: definitions)
                        )

                    case .attachComponent(let compRef, let target, let before, let after):
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .place(
                                kind: .attach,
                                componentId: try resolveComponent(compRef),
                                target: try resolvePlacementTarget(target),
                                before: try resolveBlockRef(before),
                                after: try resolveBlockRef(after)
                            )
                        )

                    case .moveComponent(let compRef, let target, let before, let after):
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .place(
                                kind: .move,
                                componentId: try resolveComponent(compRef),
                                target: try resolvePlacementTarget(target),
                                before: try resolveBlockRef(before),
                                after: try resolveBlockRef(after)
                            )
                        )

                    case .detachComponent(let compRef):
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .detachComponent(componentId: try resolveComponent(compRef))
                        )

                    case .tombstoneComponent(let compRef):
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .tombstoneComponent(componentId: try resolveComponent(compRef))
                        )

                    case .restoreComponent(let compRef, let target, let before, let after):
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .place(
                                kind: .restore,
                                componentId: try resolveComponent(compRef),
                                target: try resolvePlacementTarget(target),
                                before: try resolveBlockRef(before),
                                after: try resolveBlockRef(after)
                            )
                        )

                    case .createRootText:
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(.createRootText)

                    case .insertInline(let textRef, let pos, let inlineKind, let value):
                        let textId = try resolveText(textRef)
                        let idx = try resolvePos(textId: textId, pos: pos)
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .insertInline(textId: textId, scalarIndex: idx, kind: inlineKind, value: value)
                        )
                        postStepUpdate = .insert(textId: textId, index: Int(clamping: idx), count: 1)

                    case .appendComment(let commentRef, let body, let author):
                        stepCommandBytes = ArcaReapplyPlanCodec.encodeResolvedHostCommentAppend(
                            commentId: try resolveComment(commentRef),
                            body: body,
                            author: author
                        )

                    case .setCommentStatus(let commentRef, let status):
                        stepCommandBytes = try ArcaHostCommandCodec.encodeStep(
                            .setCommentStatus(commentId: try resolveComment(commentRef), status: status)
                        )
                    }

                    if let cmdBytes = stepCommandBytes {
                        let cmdOutcome = try executeHostCommand(txHandle: txHandle, command: cmdBytes)
                        executedInChunk += 1
                        switch postStepUpdate {
                        case .none:
                            break
                        case .insert(let textId, let index, let count):
                            var updated = try ensureStagedText(textId)
                            updated.insert(contentsOf: repeatElement(.inserted, count: count), at: index)
                            stagedTexts[textId] = updated
                        case .delete(let textId, let range):
                            var updated = try ensureStagedText(textId)
                            updated.removeSubrange(range)
                            stagedTexts[textId] = updated
                        }
                        for (slotIndex, created) in cmdOutcome.created.enumerated() {
                            createdSteps[CreatedSlotKey(stepIndex: stepIndex, slot: UInt32(slotIndex))] = created
                            if created.kind == .text || created.kind == .rootText {
                                stagedTexts[created.id] = []
                            }
                        }
                    }
                }

                if executedInChunk == 0 {
                    try abortTransaction(txHandle: txHandle)
                } else {
                    commits.append(try commitTransaction(txHandle: txHandle))
                }
            } catch {
                do {
                    try abortTransaction(txHandle: txHandle)
                } catch {}
                throw error
            }
        }

        return commits
    }

    private static func estimateReapplyStepBytes(_ step: ArcaReapplyStep) -> Int {
        switch step {
        case .insertText(_, _, let content):
            return content.utf8.count + 128
        case .insertInline(_, _, _, let value):
            return ArcaCborCodec.encodeMarkValue(value).count + 128
        case .setMark(_, _, let key, let value, _):
            return key.utf8.count + ArcaCborCodec.encodeMarkValue(value).count + 160
        case .createComponent(_, let initialFields, _):
            let fieldsBytes = initialFields.reduce(0) { acc, pair in
                acc + pair.0.utf8.count + ArcaCborCodec.encodeMarkValue(pair.1).count + 8
            }
            return fieldsBytes + 256
        case .setField(_, let field, _, let value):
            let valBytes: Int
            switch value {
            case .clear:
                valBytes = 4
            case .set(let inner):
                valBytes = ArcaCborCodec.encodeMarkValue(inner).count
            }
            return field.utf8.count + valBytes + 96
        case .appendRegistryDefinitions(let definitions):
            let defsBytes = definitions.reduce(0) { acc, def in
                acc + ArcaCborCodec.encodeMarkValue(def).count
            }
            return defsBytes + 64
        case .createComment(_, _, let body, _, _), .appendComment(_, let body, _):
            return body.utf8.count + 192
        default:
            return 128
        }
    }

    private static func partitionReapplyChunks(_ steps: [ArcaReapplyStep]) -> [(Int, Int)] {
        guard !steps.isEmpty else { return [] }
        let maxOpsPerChange = 512
        let planStepSoftBytes = 450 * 1024
        var chunks: [(Int, Int)] = []
        var start = 0
        var count = 0
        var approxBytes = 0

        for (index, step) in steps.enumerated() {
            let stepBytes = estimateReapplyStepBytes(step)
            if count > 0 && (count >= maxOpsPerChange || approxBytes + stepBytes > planStepSoftBytes) {
                chunks.append((start, index))
                start = index
                count = 0
                approxBytes = 0
            }
            count += 1
            approxBytes += stepBytes
        }
        if start < steps.count {
            chunks.append((start, steps.count))
        }
        return chunks
    }

    /// The state profiles that this build executes (the sorted `state-profile-id-set` that the sync
    /// Hello frames advertise, ADR-0022 decision 7, rule H1). The connector keeps no copy of it.
    public func stateProfiles() throws -> [String] {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_state_profiles(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard case .array(let items) = try ArcaCborCodec.decodeRoot(Self.copyBuffer(rawBuf)) else {
            throw ArcaError.invalidCbor("state-profile-id-set must be an array")
        }
        return try items.map { item in
            guard case .text(let profile) = item else {
                throw ArcaError.invalidCbor("a state profile identifier must be text")
            }
            return profile
        }
    }

    /// The canonical `registry-keys` list of the effective registry (the official definitions and
    /// every appended one), sorted by definition hash. For full manifests, call `effectiveRegistry()`.
    public func registryKeysData() throws -> Data {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_registry_keys(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return Self.copyBuffer(rawBuf)
    }

    /// The decoded `registryKeysData`.
    public func registryKeys() throws -> [ArcaRegistryKey] {
        try ArcaHostCommandCodec.decodeRegistryKeys(try registryKeysData())
    }

    /// Answers one read query (`read-query`, wire-protocol.cddl) with the canonical CBOR of the
    /// view that it names. A view is a function of the canonical state, and a read changes nothing.
    public func readData(query: Data) throws -> Data {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status: arca_status_t = query.withUnsafeBytes { buffer in
            arca_runtime_read(
                ptr,
                buffer.bindMemory(to: UInt8.self).baseAddress,
                UInt64(buffer.count),
                &rawBuf
            )
        }
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return Self.copyBuffer(rawBuf)
    }

    /// The view of one component: its definition, lifecycle, fields, and slots.
    public func readComponent(_ componentId: ArcaId) throws -> ArcaComponentView {
        try ArcaReadCodec.decodeComponentView(try readData(query: ArcaReadCodec.encodeQuery(.component(componentId))))
    }

    /// The attached children of the scope root or of one slot, in order.
    public func readChildren(_ target: ArcaPlacementTarget) throws -> [ArcaId] {
        try ArcaReadCodec.decodeChildren(try readData(query: ArcaReadCodec.encodeQuery(.children(target))))
    }

    /// The view of one text: visible text, mark ranges, and inline atoms, in Unicode scalar values.
    public func readText(_ textId: ArcaId) throws -> ArcaTextView {
        try ArcaReadCodec.decodeTextView(try readData(query: ArcaReadCodec.encodeQuery(.text(textId))))
    }

    /// The identities of every comment thread.
    public func readCommentIds() throws -> [ArcaId] {
        try ArcaReadCodec.decodeCommentIds(try readData(query: ArcaReadCodec.encodeQuery(.commentIds)))
    }

    /// The view of one comment thread: range, status, and messages in display order.
    public func readComment(_ commentId: ArcaId) throws -> ArcaCommentView {
        try ArcaReadCodec.decodeCommentView(try readData(query: ArcaReadCodec.encodeQuery(.comment(commentId))))
    }

    /// The identities of the root texts.
    public func readRootTexts() throws -> [ArcaId] {
        try ArcaReadCodec.decodeRootTexts(try readData(query: ArcaReadCodec.encodeQuery(.rootTexts)))
    }

    /// The attached children of the scope root, in order (`read([2, [0]])`).
    public func rootChildren() throws -> [ArcaId] {
        try readChildren(.scopeRoot)
    }

    /// Resolves one reference field on `componentId` (`read([7, component-id, field])`).
    public func resolveReference(
        componentId: ArcaId,
        field: String
    ) throws -> ArcaReferenceResolutionView? {
        let cbor = try readData(
            query: ArcaReadCodec.encodeQuery(.resolveReference(componentId: componentId, field: field))
        )
        return try ArcaReadCodec.decodeReferenceResolution(cbor)
    }

    /// Reads the verified effective component registry (`read([8])`).
    public func effectiveRegistry() throws -> [ArcaEffectiveRegistryEntryView] {
        let cbor = try readData(query: ArcaReadCodec.encodeQuery(.effectiveRegistry))
        return try ArcaReadCodec.decodeEffectiveRegistry(cbor)
    }

    /// Reads the document scope policy (`read([9])`, ADR-0027).
    public func readScopePolicy() throws -> ArcaScopePolicyState? {
        let cbor = try readData(query: ArcaReadCodec.encodeQuery(.scopePolicy))
        return try ArcaReadCodec.decodeScopePolicyView(cbor)
    }

    /// Reads a component subtree in one query (`read([10, ...])`, ADR-0029 Item 6).
    public func readSubtree(
        _ componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) throws -> ArcaSubtreeView {
        let cbor = try readData(query: ArcaReadCodec.encodeQuery(.subtree(
            componentId: componentId,
            includeTexts: includeTexts,
            includeComments: includeComments,
            maxDepth: maxDepth
        )))
        return try ArcaReadCodec.decodeSubtreeView(cbor)
    }

    /// Reads the full document snapshot view in one query (`read([11, ...])`, ADR-0029 Item 6).
    public func readDocument(
        includeTexts: Bool = true,
        includeComments: Bool = true,
        includeDetached: Bool = false,
        includeRegistry: Bool = false
    ) throws -> Arca9Client.ArcaDocumentView {
        let cbor = try readData(query: ArcaReadCodec.encodeQuery(.document(
            includeTexts: includeTexts,
            includeComments: includeComments,
            includeDetached: includeDetached,
            includeRegistry: includeRegistry
        )))
        return try ArcaReadCodec.decodeDocumentView(cbor)
    }

    /// Executes 1..=256 non-nesting read queries atomically (`read([12, ...])`, ADR-0029 Item 6).
    public func readBatch(_ queries: [ArcaReadQuery]) throws -> ArcaReadBatchView {
        let cbor = try readData(query: ArcaReadCodec.encodeQuery(.batch(queries)))
        return try ArcaReadCodec.decodeReadBatchView(cbor)
    }

    /// Reads deterministic placement conflict diagnostics (`read([13])`, ADR-0029 Item 10).
    public func readPlacementDiagnostics() throws -> [ArcaPlacementDiagnosticView] {
        let cbor = try readData(query: ArcaReadCodec.encodeQuery(.placementDiagnostics))
        return try ArcaReadCodec.decodePlacementDiagnosticsView(cbor)
    }

    /// Resolves `typeId@schemaVersion` to the definition that a `CreateComponent` pins, through the
    /// registry keys of this runtime. A key that two definitions share throws
    /// `ArcaError.definitionKeyConflict` and the connector never pins a hash from a key alone
    /// (ADR-0022 rules R-c and R-e).
    public func resolveDefinition(typeId: String, schemaVersion: UInt32 = 1) throws -> ArcaPinnedDefinitionKey {
        try ArcaHostCommandCodec.resolveDefinition(
            keys: try registryKeys(),
            typeId: typeId,
            schemaVersion: schemaVersion
        )
    }

    /// Creates one root text as one change, through the host command `CreateRootText` (tag 15,
    /// ADR-0022 decision 2.3). The runtime derives the identity of the text from the creating
    /// operation, and the outcome lists it in `created` as kind `.rootText`: a host never chooses a
    /// text identity, and a text command on any identity that no change created is refused.
    @discardableResult
    public func createRootText() throws -> ArcaCommitOutcome {
        try transactComponentCommands(undoable: true, commands: [.createRootText])
    }

    /// Inserts one inline atom of `kind` at the visible gap `scalarIndex` as one change, through the
    /// host command `InsertInline` (tag 16, ADR-0024 decision 1). The atom is one scalar, U+FFFC,
    /// with the immutable payload `value`; the patches are `textInserted` then `inlineChanged`. The
    /// runtime checks the kind and the value and refuses a failure with `InvalidRange`.
    @discardableResult
    public func insertInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue
    ) throws -> ArcaCommitOutcome {
        try transactHostCommand(
            undoable: true,
            command: ArcaHostCommandCodec.encodeStep(ArcaHostCommandCodec.insertInlineStep(
                textId: textId, scalarIndex: scalarIndex, kind: kind, value: value
            ))
        )
    }

    /// Inserts a mention (`ref`, and an optional `label`) at a visible gap, as one change.
    @discardableResult
    public func insertMention(
        textId: ArcaId,
        scalarIndex: UInt64,
        ref: String,
        label: String? = nil
    ) throws -> ArcaCommitOutcome {
        try insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .mention,
            value: ArcaHostCommandCodec.mentionValue(ref: ref, label: label)
        )
    }

    /// Inserts a date at a visible gap, as one change.
    @discardableResult
    public func insertDate(textId: ArcaId, scalarIndex: UInt64, value: String) throws -> ArcaCommitOutcome {
        try insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .date,
            value: ArcaHostCommandCodec.dateValue(value)
        )
    }

    /// Inserts an inline equation (TeX source) at a visible gap, as one change.
    @discardableResult
    public func insertInlineEquation(textId: ArcaId, scalarIndex: UInt64, tex: String) throws -> ArcaCommitOutcome {
        try insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .inlineEquation,
            value: ArcaHostCommandCodec.inlineEquationValue(tex: tex)
        )
    }

    /// Inserts a footnote reference (the identifier of its footnote) at a visible gap, as one change.
    @discardableResult
    public func insertFootnoteReference(
        textId: ArcaId,
        scalarIndex: UInt64,
        identifier: String
    ) throws -> ArcaCommitOutcome {
        try insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .footnoteReference,
            value: ArcaHostCommandCodec.footnoteReferenceValue(identifier: identifier)
        )
    }

    /// Appends a paragraph at `blockIndex` among the attached text blocks, as one change.
    @discardableResult
    public func createParagraph(blockIndex: UInt64) throws -> ArcaCommitOutcome {
        try transactComponentCommands(undoable: true, commands: [.createParagraph(blockIndex: blockIndex)])
    }

    /// Appends a heading of `level` (1 to 6) at `blockIndex`, as one change.
    @discardableResult
    public func createHeading(level: UInt8, blockIndex: UInt64) throws -> ArcaCommitOutcome {
        try transactComponentCommands(undoable: true, commands: [.createHeading(level: level, blockIndex: blockIndex)])
    }

    /// Creates a dataset with `fields` as its columns, as one change.
    @discardableResult
    public func createDataset(fields: [ArcaDatasetFieldSpec]) throws -> ArcaCommitOutcome {
        try transactComponentCommands(undoable: true, commands: [.createDataset(fields: fields)])
    }

    /// Writes one cell of a dataset, as one change.
    @discardableResult
    public func setDatasetCell(
        datasetId: ArcaId,
        rowId: String,
        fieldId: String,
        value: ArcaDatasetCellValue
    ) throws -> ArcaCommitOutcome {
        try transactComponentCommands(
            undoable: true,
            commands: [.setDatasetCell(datasetId: datasetId, rowId: rowId, fieldId: fieldId, value: value)]
        )
    }

    /// Creates a table view over a dataset, as one change.
    @discardableResult
    public func createTableView(datasetId: ArcaId) throws -> ArcaCommitOutcome {
        try transactComponentCommands(undoable: true, commands: [.createTableView(datasetId: datasetId)])
    }

    /// Creates a chart view over a dataset, as one change.
    @discardableResult
    public func createChartView(
        datasetId: ArcaId,
        labelField: String,
        valueField: String
    ) throws -> ArcaCommitOutcome {
        try transactComponentCommands(
            undoable: true,
            commands: [.createChartView(datasetId: datasetId, labelField: labelField, valueField: valueField)]
        )
    }

    /// Creates a comment thread on a text range as one change, through the host command
    /// `CreateComment` (tag 5). The runtime derives the identity of the thread and reports it in
    /// `created` (ADR-0022 decision 2.1).
    @discardableResult
    public func createComment(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: String,
        quotedContext: String? = nil
    ) throws -> ArcaCommitOutcome {
        try transactHostCommand(
            undoable: true,
            command: ArcaHostCommandCodec.encodeStep(.createComment(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                body: body,
                createdBy: createdBy,
                quotedContext: quotedContext
            ))
        )
    }

    /// Appends one reply to a comment thread as one change, through the host command
    /// `AppendComment` (tag 17, ADR-0024 decision 5). The reply is valid on an open and on a
    /// resolved thread. The runtime refuses an unknown thread and an empty body as an invalid
    /// range. The patch is one `commentChanged` for the thread.
    @discardableResult
    public func appendComment(
        commentId: ArcaId,
        body: String,
        author: String
    ) throws -> ArcaCommitOutcome {
        try transactHostCommand(
            undoable: true,
            command: ArcaHostCommandCodec.encodeStep(.appendComment(
                commentId: commentId,
                body: body,
                author: author
            ))
        )
    }

    /// Writes the status of a comment thread as one change, through the host command
    /// `SetCommentStatus` (tag 18, ADR-0024 decision 5). Concurrent writes converge on every
    /// replica. The runtime refuses an unknown thread as an invalid range.
    @discardableResult
    public func setCommentStatus(
        commentId: ArcaId,
        status: ArcaCommentStatus
    ) throws -> ArcaCommitOutcome {
        try transactHostCommand(
            undoable: true,
            command: ArcaHostCommandCodec.encodeStep(.setCommentStatus(
                commentId: commentId,
                status: status
            ))
        )
    }

    /// Resolves a comment thread: `setCommentStatus(commentId:status: .resolved)`.
    @discardableResult
    public func resolveComment(commentId: ArcaId) throws -> ArcaCommitOutcome {
        try setCommentStatus(commentId: commentId, status: .resolved)
    }

    /// Reopens a comment thread: `setCommentStatus(commentId:status: .open)`.
    @discardableResult
    public func reopenComment(commentId: ArcaId) throws -> ArcaCommitOutcome {
        try setCommentStatus(commentId: commentId, status: .open)
    }

    /// Runs component commands as one change: it opens a transaction, steps every command (a
    /// component command is one or two host steps), and commits, or aborts when a step fails.
    private func transactComponentCommands(
        undoable: Bool,
        commands: [ArcaCommandSpec]
    ) throws -> ArcaCommitOutcome {
        let txHandle = try beginTransaction(undoable: undoable)
        do {
            for command in commands {
                _ = try executeCommandOutcome(txHandle: txHandle, command: command)
            }
            return try commitTransaction(txHandle: txHandle)
        } catch {
            try? abortTransaction(txHandle: txHandle)
            throw error
        }
    }

    /// The block-order mirror of the transaction, seeded from the committed root children on first use.
    private func blockOrderMirror(txHandle: UInt64) throws -> [ArcaId] {
        if let mirror = blockOrderMirrors[txHandle] {
            return mirror
        }
        let committed = try rootChildren()
        blockOrderMirrors[txHandle] = committed
        return committed
    }

    /// Expands one component command into host steps inside the open transaction `txHandle` and
    /// reports the merged patches and created identities of the steps. A block is created and then
    /// attached from the identity that the creating step reported, at the neighbors that the
    /// block-order mirror of the transaction gives for its index (rule I4): the committed order
    /// plus the blocks that earlier commands of the same transaction placed.
    private func executeComponentCommand(
        txHandle: UInt64,
        command: ArcaCommandSpec
    ) throws -> ArcaCommandOutcome {
        func run(_ step: ArcaHostStepCommand) throws -> ArcaCommandOutcome {
            try executeHostCommand(txHandle: txHandle, command: ArcaHostCommandCodec.encodeStep(step))
        }
        func placed(_ blockIndex: UInt64, _ create: ArcaHostStepCommand) throws -> ArcaCommandOutcome {
            let mirror = try blockOrderMirror(txHandle: txHandle)
            let neighbors = try ArcaHostCommandCodec.blockNeighbors(order: mirror, blockIndex: blockIndex)
            let created = try run(create)
            guard let component = created.created.first(where: { $0.kind == .component }) else {
                throw ArcaError.invalidCbor("a creating step reports its component")
            }
            let attached = try run(ArcaHostCommandCodec.attachToScopeRootStep(
                componentId: component.id,
                before: neighbors.before,
                after: neighbors.after
            ))
            // The block is in the transaction now: the next block of it is placed among the blocks
            // that this one placed. A refused step above leaves the mirror as it was.
            blockOrderMirrors[txHandle, default: mirror].insert(component.id, at: Int(blockIndex))
            return try Self.merge(created, attached)
        }
        switch command {
        case .createRootText:
            return try run(.createRootText)
        case .insertInline(let textId, let scalarIndex, let kind, let value):
            return try run(ArcaHostCommandCodec.insertInlineStep(
                textId: textId, scalarIndex: scalarIndex, kind: kind, value: value
            ))
        case .createParagraph(let blockIndex):
            return try placed(blockIndex, try ArcaHostCommandCodec.createParagraphStep(keys: try registryKeys()))
        case .createHeading(let level, let blockIndex):
            return try placed(blockIndex, try ArcaHostCommandCodec.createHeadingStep(keys: try registryKeys(), level: level))
        case .createDataset(let fields):
            return try run(try ArcaHostCommandCodec.createDatasetStep(keys: try registryKeys(), fields: fields))
        case .setDatasetCell(let datasetId, let rowId, let fieldId, let value):
            return try run(try ArcaHostCommandCodec.setDatasetCellStep(
                datasetId: datasetId, rowId: rowId, fieldId: fieldId, value: value
            ))
        case .createTableView(let datasetId):
            return try run(try ArcaHostCommandCodec.createTableViewStep(
                keys: try registryKeys(), scopeId: scopeId, datasetId: datasetId
            ))
        case .createChartView(let datasetId, let labelField, let valueField):
            return try run(try ArcaHostCommandCodec.createChartViewStep(
                keys: try registryKeys(), scopeId: scopeId, datasetId: datasetId,
                labelField: labelField, valueField: valueField
            ))
        case .insertText, .deleteText, .setMark, .clearMark, .createTextComment:
            throw ArcaError.invalidCbor("a text command is not a component command")
        }
    }

    /// The result of two steps that one component command ran: patches and identities in order.
    private static func merge(_ first: ArcaCommandOutcome, _ second: ArcaCommandOutcome) throws -> ArcaCommandOutcome {
        func concatenated(_ left: Data, _ right: Data) throws -> Data {
            guard case .array(let a) = try ArcaCborCodec.decodeRoot(left),
                  case .array(let b) = try ArcaCborCodec.decodeRoot(right) else {
                throw ArcaError.invalidCbor("a patch list and a created list are arrays")
            }
            return ArcaCborCodec.encodeValue(.array(a + b))
        }
        return ArcaCommandOutcome(
            patchFormatVersion: first.patchFormatVersion,
            patchListCbor: try concatenated(first.patchListCbor, second.patchListCbor),
            patches: first.patches + second.patches,
            createdCbor: try concatenated(first.createdCbor, second.createdCbor),
            created: first.created + second.created
        )
    }

    // MARK: - Transactions & Undo

    public func beginTransaction(undoable: Bool = true) throws -> UInt64 {
        let ptr = try requireHandle()
        var txHandle: UInt64 = 0
        let status = arca_runtime_begin_transaction(ptr, undoable ? 1 : 0, &txHandle)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return txHandle
    }

    @discardableResult
    public func executeCommand(
        txHandle: UInt64,
        command: ArcaCommandSpec
    ) throws -> [ArcaPatch] {
        try executeCommandOutcome(txHandle: txHandle, command: command).patches
    }

    @discardableResult
    public func executeCommandOutcome(
        txHandle: UInt64,
        command: ArcaCommandSpec
    ) throws -> ArcaCommandOutcome {
        if command.isComponentCommand {
            _ = try requireHandle()
            return try executeComponentCommand(txHandle: txHandle, command: command)
        }
        let ptr = try requireHandle()
        var rawPatches = ArcaByteBuffer()
        let status = try Self.withCCommands([command]) { cCmdsPtr, _ in
            arca_runtime_execute_command(ptr, txHandle, cCmdsPtr, &rawPatches)
        }
        defer { arca_buffer_free(&rawPatches) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let patchData = Self.copyBuffer(rawPatches)
        let patches = try ArcaCborCodec.decodePatchListV1(patchData)
        // The typed text step reports no created list; a step that must name an identity it
        // creates (a comment thread) is a host command step (`executeHostCommand`).
        return ArcaCommandOutcome(
            patchFormatVersion: UInt16(ARCA_PATCH_FORMAT_VERSION_V1),
            patchListCbor: patchData,
            patches: patches,
            createdCbor: Data([0x80]),
            created: []
        )
    }

    @discardableResult
    public func commitTransaction(txHandle: UInt64) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        defer { blockOrderMirrors[txHandle] = nil }
        var rawResult = ArcaCommitResult()
        let status = arca_runtime_commit_transaction(ptr, txHandle, &rawResult)
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    public func abortTransaction(txHandle: UInt64) throws {
        let ptr = try requireHandle()
        defer { blockOrderMirrors[txHandle] = nil }
        let status = arca_runtime_abort_transaction(ptr, txHandle)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
    }

    @discardableResult
    public func transact(
        undoable: Bool = true,
        commands: [ArcaCommandSpec]
    ) throws -> ArcaCommitOutcome {
        if commands.contains(where: { $0.isComponentCommand }) {
            // A component command names the identity that an earlier step created, so the commands
            // run as steps of one transaction (rule I4) and commit as one change.
            _ = try requireHandle()
            return try transactComponentCommands(undoable: undoable, commands: commands)
        }
        let ptr = try requireHandle()
        var rawResult = ArcaCommitResult()
        let status = try Self.withCCommands(commands) { cCmdsPtr, cCmdsLen in
            arca_runtime_transact(
                ptr,
                undoable ? 1 : 0,
                cCmdsPtr,
                cCmdsLen,
                &rawResult
            )
        }
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    @discardableResult
    public func undoChange(targetChangeId: ArcaStateHash) throws -> ArcaCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaCommitResult()
        let status = arca_runtime_undo_change(ptr, targetChangeId.cHash, &rawResult)
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    // MARK: - Session Undo / Redo (`native-abi` 1.2, RM7a)

    public func canUndo() throws -> Bool {
        let ptr = try requireHandle()
        var flag: UInt8 = 0
        let status = arca_runtime_can_undo(ptr, &flag)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return flag != 0
    }

    public func canRedo() throws -> Bool {
        let ptr = try requireHandle()
        var flag: UInt8 = 0
        let status = arca_runtime_can_redo(ptr, &flag)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return flag != 0
    }

    public func closeUndoGroup() throws {
        let ptr = try requireHandle()
        let status = arca_runtime_close_undo_group(ptr)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
    }

    @discardableResult
    public func undo() throws -> ArcaCommitOutcome? {
        let ptr = try requireHandle()
        var performed: UInt8 = 0
        var rawResult = ArcaCommitResult()
        let status = arca_runtime_undo(ptr, &performed, &rawResult)
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard performed != 0 else {
            return nil
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    @discardableResult
    public func redo() throws -> ArcaCommitOutcome? {
        let ptr = try requireHandle()
        var performed: UInt8 = 0
        var rawResult = ArcaCommitResult()
        let status = arca_runtime_redo(ptr, &performed, &rawResult)
        defer { arca_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard performed != 0 else {
            return nil
        }
        return try Self.extractCommitOutcome(rawResult)
    }

    // MARK: - Anchors, Comments & Projections

    public func anchorAt(
        textId: ArcaId,
        scalarIndex: UInt64,
        association: ArcaAnchorAssociation
    ) throws -> ArcaTextAnchor {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_anchor_at(
            ptr,
            textId.cId,
            scalarIndex,
            association.rawValue,
            &rawBuf
        )
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return ArcaTextAnchor(cborBytes: Self.copyBuffer(rawBuf))
    }

    public func resolveAnchor(_ anchor: ArcaTextAnchor) throws -> UInt64 {
        let ptr = try requireHandle()
        var scalarIndex: UInt64 = 0
        let status: arca_status_t = anchor.cborBytes.withUnsafeBytes { rawBuf in
            let base = rawBuf.bindMemory(to: UInt8.self).baseAddress
            return arca_runtime_resolve_anchor(
                ptr,
                base,
                UInt64(rawBuf.count),
                &scalarIndex
            )
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return scalarIndex
    }

    public func resolveCommentRange(commentId: ArcaId) throws -> ArcaScalarRange {
        let ptr = try requireHandle()
        var startScalar: UInt64 = 0
        var endScalar: UInt64 = 0
        let status = arca_runtime_resolve_comment_range(
            ptr,
            commentId.cId,
            &startScalar,
            &endScalar
        )
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return ArcaScalarRange(start: startScalar, end: endScalar)
    }

    public func textBlockOrder() throws -> [ArcaId] {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_text_block_order(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let data = Self.copyBuffer(rawBuf)
        guard data.count % 16 == 0 else {
            throw ArcaError.invalidIdentifier("text_block_order buffer length \(data.count) is not a multiple of 16")
        }
        var out: [ArcaId] = []
        out.reserveCapacity(data.count / 16)
        let bytes = Array(data)
        for chunkStart in stride(from: 0, to: bytes.count, by: 16) {
            out.append(try ArcaId(bytes: Array(bytes[chunkStart..<(chunkStart + 16)])))
        }
        return out
    }

    public func tableProjection(viewId: ArcaId) throws -> ArcaTableProjection {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_table_projection(ptr, viewId.cId, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try ArcaCborCodec.decodeTableProjectionV1(Self.copyBuffer(rawBuf))
    }

    public func chartProjection(viewId: ArcaId) throws -> ArcaChartProjection {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_chart_projection(ptr, viewId.cId, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try ArcaCborCodec.decodeChartProjectionV1(Self.copyBuffer(rawBuf))
    }

    // MARK: - Replication & Inspection

    @discardableResult
    public func applyChange(_ changeBytes: Data) throws -> ArcaApplyOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaApplyResult()
        let status: arca_status_t = changeBytes.withUnsafeBytes { rawBuf in
            let base = rawBuf.bindMemory(to: UInt8.self).baseAddress
            return arca_runtime_apply_change(
                ptr,
                base,
                UInt64(rawBuf.count),
                &rawResult
            )
        }
        defer { arca_apply_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractApplyOutcome(rawResult)
    }

    /// Atomically applies a batch of remote `ChangeBody` payloads using a single contiguous byte arena (`AB7`).
    @discardableResult
    public func applyChanges(_ changes: [Data]) throws -> ArcaApplyOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaApplyResult()
        let status = Self.withContiguousByteSlices(changes) { slicesPtr, slicesLen in
            arca_runtime_apply_changes(ptr, slicesPtr, slicesLen, &rawResult)
        }
        defer { arca_apply_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractApplyOutcome(rawResult)
    }

    // MARK: - R0 Projection Cursor, Revisioned Patch Batches, & Resync (`AB6`)

    public static func decodeProjectionPatchBatch(_ data: Data) throws -> ArcaProjectionPatchBatch {
        try Arca9SwiftUI.decodeProjectionPatchBatch(data)
    }

    public func projectionCursor() throws -> ArcaProjectionCursorInfo {
        let ptr = try requireHandle()
        var rawCursor = ArcaProjectionCursor()
        let status = arca_runtime_projection_cursor(ptr, &rawCursor)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try ArcaProjectionCursorInfo(cCursor: rawCursor)
    }

    public func projectionSnapshot() throws -> ArcaProjectionSnapshotOutcome {
        let ptr = try requireHandle()
        var rawCursor = ArcaProjectionCursor()
        var rawArtifact = ArcaSnapshotArtifact()
        let status = arca_runtime_projection_snapshot(ptr, &rawCursor, &rawArtifact)
        defer { arca_snapshot_artifact_free(&rawArtifact) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let snapshot = ArcaSnapshotOutcome(
            snapshotFormatVersion: rawArtifact.snapshot_format_version,
            canonicalStateEpoch: rawArtifact.canonical_state_epoch,
            snapshotBlobBytes: Self.copyBuffer(rawArtifact.snapshot_blob_bytes),
            snapshotBlobHash: ArcaStateHash(cHash: rawArtifact.snapshot_blob_hash),
            canonicalStateBytes: Self.copyBuffer(rawArtifact.canonical_state_bytes),
            kernelStateHash: ArcaStateHash(cHash: rawArtifact.kernel_state_hash)
        )
        return ArcaProjectionSnapshotOutcome(
            cursor: try ArcaProjectionCursorInfo(cCursor: rawCursor),
            snapshot: snapshot
        )
    }

    @discardableResult
    public func transactProjectedHostCommand(
        expectedCursor: ArcaProjectionCursorInfo,
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaProjectedCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaCommitResult()
        var rawBatch = ArcaByteBuffer()
        let status: arca_status_t = command.withUnsafeBytes { cmdBuf in
            arca_runtime_transact_projected_host_command(
                ptr,
                expectedCursor.cCursor,
                undoable ? 1 : 0,
                cmdBuf.bindMemory(to: UInt8.self).baseAddress,
                UInt64(cmdBuf.count),
                &rawResult,
                &rawBatch
            )
        }
        defer {
            arca_commit_result_free(&rawResult)
            arca_buffer_free(&rawBatch)
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let commit = try Self.extractCommitOutcome(rawResult)
        let batchCbor = Self.copyBuffer(rawBatch)
        let batch = try Arca9SwiftUI.decodeProjectionPatchBatch(batchCbor)
        return ArcaProjectedCommitOutcome(
            commit: commit,
            patchBatchCbor: batchCbor,
            patchBatch: batch
        )
    }

    @discardableResult
    public func applyChangesProjected(_ changes: [Data]) throws -> ArcaProjectedApplyOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaApplyResult()
        var rawBatch = ArcaByteBuffer()
        let status = Self.withContiguousByteSlices(changes) { slicesPtr, slicesLen in
            arca_runtime_apply_changes_projected(ptr, slicesPtr, slicesLen, &rawResult, &rawBatch)
        }
        defer {
            arca_apply_result_free(&rawResult)
            arca_buffer_free(&rawBatch)
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let apply = try Self.extractApplyOutcome(rawResult)
        let batchCbor = Self.copyBuffer(rawBatch)
        let batch = try Arca9SwiftUI.decodeProjectionPatchBatch(batchCbor)
        return ArcaProjectedApplyOutcome(
            apply: apply,
            patchBatchCbor: batchCbor,
            patchBatch: batch
        )
    }

    public static func validatePatchBatch(
        currentCursor: ArcaProjectionCursorInfo,
        patchBatchCbor: Data
    ) throws -> ArcaPatchBatchValidation {
        try Self.requireCompatibleAbiLayout()
        var rawNext = ArcaProjectionCursor()
        var rawDisposition: UInt8 = 0
        let status: arca_status_t = patchBatchCbor.withUnsafeBytes { rawBuf in
            arca_validate_patch_batch(
                currentCursor.cCursor,
                rawBuf.bindMemory(to: UInt8.self).baseAddress,
                UInt64(rawBuf.count),
                &rawNext,
                &rawDisposition
            )
        }
        if status != ARCA_STATUS_OK {
            throw Self.makeThreadError(fallbackStatus: status)
        }
        guard let disposition = ArcaPatchBatchDisposition(rawValue: rawDisposition) else {
            throw ArcaError.invalidCbor("Unknown patch batch disposition \(rawDisposition)")
        }
        return ArcaPatchBatchValidation(
            disposition: disposition,
            nextCursor: try ArcaProjectionCursorInfo(cCursor: rawNext)
        )
    }

    private static func withContiguousByteSlices<R>(
        _ payloads: [Data],
        _ body: (UnsafePointer<ArcaByteSlice>?, UInt64) -> R
    ) -> R {
        if payloads.isEmpty {
            return body(nil, 0)
        }
        let totalBytes = payloads.reduce(0) { $0 + $1.count }
        var arena = Data(capacity: max(totalBytes, 1))
        var ranges: [(offset: Int, count: Int)] = []
        ranges.reserveCapacity(payloads.count)
        for item in payloads {
            let offset = arena.count
            let count = item.count
            if count > 0 {
                arena.append(item)
            }
            ranges.append((offset: offset, count: count))
        }
        return arena.withUnsafeBytes { rawArena in
            let arenaBase = rawArena.bindMemory(to: UInt8.self).baseAddress
            let slices: [ArcaByteSlice] = ranges.map { range in
                if range.count == 0 {
                    return ArcaByteSlice(ptr: nil, len: 0)
                }
                return ArcaByteSlice(
                    ptr: arenaBase?.advanced(by: range.offset),
                    len: UInt64(range.count)
                )
            }
            return slices.withUnsafeBufferPointer { sliceBuf in
                body(sliceBuf.baseAddress, UInt64(sliceBuf.count))
            }
        }
    }

    public func visibleText(textId: ArcaId) throws -> String {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_visible_text(ptr, textId.cId, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let data = Self.copyBuffer(rawBuf)
        guard let str = String(data: data, encoding: .utf8) else {
            throw ArcaError.invalidCbor("visible_text returned invalid UTF-8")
        }
        return str
    }

    public func stateHash() throws -> ArcaStateHash {
        let ptr = try requireHandle()
        var cHash = ArcaHash32()
        let status = arca_runtime_state_hash(ptr, &cHash)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return ArcaStateHash(cHash: cHash)
    }

    /// SHA-256 of the official definition file (ADR-0022 rule R-a). Sync peers attest it in ClientHello.
    public func officialRegistrySha256() throws -> ArcaStateHash {
        let ptr = try requireHandle()
        var cHash = ArcaHash32()
        let status = arca_runtime_official_registry_sha256(ptr, &cHash)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return ArcaStateHash(cHash: cHash)
    }

    public func snapshot() throws -> ArcaSnapshotOutcome {
        let ptr = try requireHandle()
        var rawArtifact = ArcaSnapshotArtifact()
        let status = arca_runtime_snapshot(ptr, &rawArtifact)
        defer { arca_snapshot_artifact_free(&rawArtifact) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return ArcaSnapshotOutcome(
            snapshotFormatVersion: rawArtifact.snapshot_format_version,
            canonicalStateEpoch: rawArtifact.canonical_state_epoch,
            snapshotBlobBytes: Self.copyBuffer(rawArtifact.snapshot_blob_bytes),
            snapshotBlobHash: ArcaStateHash(cHash: rawArtifact.snapshot_blob_hash),
            canonicalStateBytes: Self.copyBuffer(rawArtifact.canonical_state_bytes),
            kernelStateHash: ArcaStateHash(cHash: rawArtifact.kernel_state_hash)
        )
    }

    // MARK: - Native C ABI v1.3 Surface (Waves 1, 3, 5)

    /// Grants or revokes structural authoring privileges on this runtime (`arca_runtime_set_authoring_privileges`).
    public func setAuthoringPrivileges(structural: Bool) throws {
        let ptr = try requireHandle()
        let status = arca_runtime_set_authoring_privileges(ptr, structural ? 1 : 0)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
    }

    /// Returns whether this runtime holds structural authoring privilege (`arca_runtime_has_structural_privilege`).
    public func hasStructuralPrivilege() throws -> Bool {
        let ptr = try requireHandle()
        var outFlag: UInt8 = 0
        let status = arca_runtime_has_structural_privilege(ptr, &outFlag)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return outFlag != 0
    }

    /// Sets or clears the session-scoped default `ChangeMetadata.principal_id` stamped onto
    /// locally authored changes (`arca_runtime_set_principal_id`, `SPEC-013`, `ADR-0029` §5.2).
    /// Passing `nil` or an empty string clears the default principal.
    public func setPrincipalId(_ principalId: String?) throws {
        let ptr = try requireHandle()
        let status: arca_status_t
        if let principalId, !principalId.isEmpty {
            let utf8Bytes = Array(principalId.utf8)
            status = utf8Bytes.withUnsafeBufferPointer { buf in
                arca_runtime_set_principal_id(ptr, buf.baseAddress, UInt64(buf.count))
            }
        } else {
            status = arca_runtime_set_principal_id(ptr, nil, 0)
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
    }

    /// Returns the session-scoped default `ChangeMetadata.principal_id`, or `nil` when unset
    /// (`arca_runtime_principal_id`, `SPEC-013`, `ADR-0029` §5.2).
    public func principalId() throws -> String? {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_principal_id(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard rawBuf.len > 0 else {
            return nil
        }
        let data = Self.copyBuffer(rawBuf)
        guard let decoded = String(data: data, encoding: .utf8), !decoded.isEmpty else {
            return nil
        }
        return decoded
    }

    /// Sets or clears the session-scoped default `ChangeMetadata.origin` stamped onto
    /// locally authored changes (`arca_runtime_set_origin`, `0.1.0-alpha.5` Item 9).
    public func setOrigin(_ origin: String?) throws {
        let ptr = try requireHandle()
        let status: arca_status_t
        if let origin, !origin.isEmpty {
            let utf8Bytes = Array(origin.utf8)
            status = utf8Bytes.withUnsafeBufferPointer { buf in
                arca_runtime_set_origin(ptr, buf.baseAddress, UInt64(buf.count))
            }
        } else {
            status = arca_runtime_set_origin(ptr, nil, 0)
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
    }

    /// Returns the session-scoped default `ChangeMetadata.origin`, or `nil` when unset
    /// (`arca_runtime_origin`, `0.1.0-alpha.5` Item 9).
    public func origin() throws -> String? {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_origin(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard rawBuf.len > 0 else {
            return nil
        }
        let data = Self.copyBuffer(rawBuf)
        guard let decoded = String(data: data, encoding: .utf8), !decoded.isEmpty else {
            return nil
        }
        return decoded
    }

    /// Sets or clears the session-scoped default `acting_for` attribution stamped onto
    /// locally authored changes (`arca_runtime_set_acting_for`, `0.1.0-alpha.5` Item 9).
    public func setActingFor(_ actingFor: String?) throws {
        let ptr = try requireHandle()
        let status: arca_status_t
        if let actingFor, !actingFor.isEmpty {
            let utf8Bytes = Array(actingFor.utf8)
            status = utf8Bytes.withUnsafeBufferPointer { buf in
                arca_runtime_set_acting_for(ptr, buf.baseAddress, UInt64(buf.count))
            }
        } else {
            status = arca_runtime_set_acting_for(ptr, nil, 0)
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
    }

    /// Returns the session-scoped default `acting_for` attribution, or `nil` when unset
    /// (`arca_runtime_acting_for`, `0.1.0-alpha.5` Item 9).
    public func actingFor() throws -> String? {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_acting_for(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard rawBuf.len > 0 else {
            return nil
        }
        let data = Self.copyBuffer(rawBuf)
        guard let decoded = String(data: data, encoding: .utf8), !decoded.isEmpty else {
            return nil
        }
        return decoded
    }

    /// Returns the detailed UTF-8 diagnostic message for the last error on this runtime (`arca_runtime_last_error_message`).
    public func lastErrorMessage() throws -> String {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_last_error_message(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let data = Self.copyBuffer(rawBuf)
        return String(data: data, encoding: .utf8) ?? ""
    }

    /// Returns canonical `budget-report-view` CBOR bytes (`arca_runtime_budget_report`).
    public func budgetReportData() throws -> Data {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_budget_report(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return Self.copyBuffer(rawBuf)
    }

    /// Returns decoded live budget telemetry (`arca_runtime_budget_report`).
    public func budgetReport() throws -> ArcaBudgetReportView {
        try ArcaReadCodec.decodeBudgetReportView(try budgetReportData())
    }

    /// Unconditionally measures exact canonical `SnapshotValues` and `SnapshotBytes` and returns
    /// canonical `budget-report-view` CBOR bytes (`arca_runtime_exact_budget_report`, Wave C Item 10).
    public func exactBudgetReportData() throws -> Data {
        let ptr = try requireHandle()
        var rawBuf = ArcaByteBuffer()
        let status = arca_runtime_exact_budget_report(ptr, &rawBuf)
        defer { arca_buffer_free(&rawBuf) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return Self.copyBuffer(rawBuf)
    }

    /// Unconditionally measures exact canonical `SnapshotValues` and `SnapshotBytes` and returns
    /// the decoded `ArcaBudgetReportView` (`arca_runtime_exact_budget_report`, Wave C Item 10).
    public func exactBudgetReport() throws -> ArcaBudgetReportView {
        try ArcaReadCodec.decodeBudgetReportView(try exactBudgetReportData())
    }

    /// Tombstones the entire subtree rooted at `componentId` bottom-up with deferred state hashing
    /// (`arca_runtime_tombstone_subtree_deferred_hash`).
    @discardableResult
    public func tombstoneSubtreeDeferredHash(
        componentId: ArcaId,
        undoable: Bool = true
    ) throws -> ArcaDeferredCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaDeferredCommitResult()
        let status = arca_runtime_tombstone_subtree_deferred_hash(
            ptr,
            componentId.cId,
            undoable ? 1 : 0,
            &rawResult
        )
        defer { arca_deferred_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractDeferredCommitOutcome(rawResult)
    }

    /// Atomically tombstones `componentId` and every attached descendant, automatically splitting
    /// subtrees exceeding single-change limits (`> 4,096` live components / `> 512 KiB`) across
    /// chained `arcanine.atomic-group.v1` changes without computing `KernelStateHash`
    /// (`arca_runtime_tombstone_subtree_chunked_deferred_hash`, Wave C Item 10).
    @discardableResult
    public func tombstoneSubtreeChunkedDeferredHash(
        componentId: ArcaId,
        undoable: Bool = true
    ) throws -> ArcaChunkedCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaChunkedCommitResult()
        let status = arca_runtime_tombstone_subtree_chunked_deferred_hash(
            ptr,
            componentId.cId,
            undoable ? 1 : 0,
            &rawResult
        )
        defer { arca_chunked_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractChunkedCommitOutcome(rawResult)
    }

    /// Atomically tombstones `componentId` and every attached descendant in chunks and returns
    /// the resulting `ArcaChunkedCommitOutcome` (`arca_runtime_tombstone_subtree_chunked_deferred_hash`).
    @discardableResult
    public func tombstoneSubtreeChunked(
        componentId: ArcaId,
        undoable: Bool = true
    ) throws -> ArcaChunkedCommitOutcome {
        try tombstoneSubtreeChunkedDeferredHash(componentId: componentId, undoable: undoable)
    }

    /// Returns the number of undoable entries currently on the session undo stack (`arca_runtime_undo_depth`).
    public func undoDepth() throws -> UInt64 {
        let ptr = try requireHandle()
        var depth: UInt64 = 0
        let status = arca_runtime_undo_depth(ptr, &depth)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return depth
    }

    /// Returns the number of redoable entries currently on the session redo stack (`arca_runtime_redo_depth`).
    public func redoDepth() throws -> UInt64 {
        let ptr = try requireHandle()
        var depth: UInt64 = 0
        let status = arca_runtime_redo_depth(ptr, &depth)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return depth
    }

    /// Captures a mid-session undo mark handle (`arca_runtime_undo_mark`).
    public func undoMark() throws -> UInt64 {
        let ptr = try requireHandle()
        var markId: UInt64 = 0
        let status = arca_runtime_undo_mark(ptr, &markId)
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return markId
    }

    /// Rolls back the undo stack to `markId` with deferred state hashing (`arca_runtime_undo_to_mark_deferred_hash`).
    @discardableResult
    public func undoToMarkDeferredHash(markId: UInt64) throws -> ArcaNativeUndoToMarkOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaUndoToMarkResult()
        let status = arca_runtime_undo_to_mark_deferred_hash(ptr, markId, &rawResult)
        defer { arca_undo_to_mark_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractUndoToMarkOutcome(rawResult)
    }

    /// Commits an open transaction without eagerly computing canonical `KernelStateHash`
    /// (`arca_runtime_commit_transaction_deferred_hash`).
    @discardableResult
    public func commitTransactionDeferredHash(txHandle: UInt64) throws -> ArcaDeferredCommitOutcome {
        let ptr = try requireHandle()
        defer { blockOrderMirrors[txHandle] = nil }
        var rawResult = ArcaDeferredCommitResult()
        let status = arca_runtime_commit_transaction_deferred_hash(ptr, txHandle, &rawResult)
        defer { arca_deferred_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractDeferredCommitOutcome(rawResult)
    }

    /// Executes and commits one canonical `host-command` without eagerly computing canonical `KernelStateHash`
    /// (`arca_runtime_transact_host_command_deferred_hash`).
    @discardableResult
    public func transactHostCommandDeferredHash(
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaDeferredCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaDeferredCommitResult()
        let status: arca_status_t = command.withUnsafeBytes { buf in
            arca_runtime_transact_host_command_deferred_hash(
                ptr,
                undoable ? 1 : 0,
                buf.bindMemory(to: UInt8.self).baseAddress,
                UInt64(buf.count),
                &rawResult
            )
        }
        defer { arca_deferred_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractDeferredCommitOutcome(rawResult)
    }

    /// Applies remote changes without eagerly computing canonical `KernelStateHash`
    /// (`arca_runtime_apply_changes_deferred_hash`).
    @discardableResult
    public func applyChangesDeferredHash(_ changes: [Data]) throws -> ArcaDeferredApplyOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaDeferredApplyResult()
        let status = Self.withContiguousByteSlices(changes) { slicesPtr, slicesLen in
            arca_runtime_apply_changes_deferred_hash(ptr, slicesPtr, slicesLen, &rawResult)
        }
        defer { arca_deferred_apply_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return Self.extractDeferredApplyOutcome(rawResult)
    }

    /// Performs one undo step without eagerly computing canonical `KernelStateHash`
    /// (`arca_runtime_undo_deferred_hash`). Returns `nil` when nothing was undone.
    @discardableResult
    public func undoDeferredHash() throws -> ArcaDeferredCommitOutcome? {
        let ptr = try requireHandle()
        var performed: UInt8 = 0
        var rawResult = ArcaDeferredCommitResult()
        let status = arca_runtime_undo_deferred_hash(ptr, &performed, &rawResult)
        defer { arca_deferred_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard performed != 0 else { return nil }
        return try Self.extractDeferredCommitOutcome(rawResult)
    }

    /// Performs one redo step without eagerly computing canonical `KernelStateHash`
    /// (`arca_runtime_redo_deferred_hash`). Returns `nil` when nothing was redone.
    @discardableResult
    public func redoDeferredHash() throws -> ArcaDeferredCommitOutcome? {
        let ptr = try requireHandle()
        var performed: UInt8 = 0
        var rawResult = ArcaDeferredCommitResult()
        let status = arca_runtime_redo_deferred_hash(ptr, &performed, &rawResult)
        defer { arca_deferred_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        guard performed != 0 else { return nil }
        return try Self.extractDeferredCommitOutcome(rawResult)
    }

    /// Commits a large open transaction (>4,096 operations or >1 MiB) as a linked chain of
    /// `arcanine.atomic-group.v1` changes (`arca_runtime_commit_transaction_chunked_deferred_hash`).
    @discardableResult
    public func commitTransactionChunkedDeferredHash(txHandle: UInt64) throws -> ArcaChunkedCommitOutcome {
        let ptr = try requireHandle()
        defer { blockOrderMirrors[txHandle] = nil }
        var rawResult = ArcaChunkedCommitResult()
        let status = arca_runtime_commit_transaction_chunked_deferred_hash(ptr, txHandle, &rawResult)
        defer { arca_chunked_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractChunkedCommitOutcome(rawResult)
    }

    /// Executes and commits an arbitrarily large canonical `host-command` as a linked chain of
    /// `arcanine.atomic-group.v1` changes (`arca_runtime_transact_host_command_chunked_deferred_hash`).
    @discardableResult
    public func transactHostCommandChunkedDeferredHash(
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaChunkedCommitOutcome {
        let ptr = try requireHandle()
        var rawResult = ArcaChunkedCommitResult()
        let status: arca_status_t = command.withUnsafeBytes { buf in
            arca_runtime_transact_host_command_chunked_deferred_hash(
                ptr,
                undoable ? 1 : 0,
                buf.bindMemory(to: UInt8.self).baseAddress,
                UInt64(buf.count),
                &rawResult
            )
        }
        defer { arca_chunked_commit_result_free(&rawResult) }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        return try Self.extractChunkedCommitOutcome(rawResult)
    }

    /// Exports deterministic successor seed changes together with the canonical `ArcaSuccessorIdMap`
    /// (`arca_runtime_seed_successor_with_id_map`, ADR-0029 Addition A).
    public func seedSuccessorWithIdMap(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        seedActorId: ArcaId
    ) throws -> ArcaSeedSuccessorOutcome {
        let ptr = try requireHandle()
        var rawSeedChanges = ArcaByteBuffer()
        var rawIdMap = ArcaByteBuffer()
        let status = arca_runtime_seed_successor_with_id_map(
            ptr,
            successorDocumentId.cId,
            successorScopeId.cId,
            seedActorId.cId,
            &rawSeedChanges,
            &rawIdMap
        )
        defer {
            arca_buffer_free(&rawSeedChanges)
            arca_buffer_free(&rawIdMap)
        }
        if status != ARCA_STATUS_OK {
            throw makeError(handle: ptr, status: status)
        }
        let seedChangesCbor = Self.copyBuffer(rawSeedChanges)
        let seedChanges = try Self.decodeByteStringList(seedChangesCbor, what: "seed_changes_cbor")
        let idMapBytes = Self.copyBuffer(rawIdMap)
        let idMap = try ArcaReapplyPlanCodec.decodeSuccessorIdMap(idMapBytes)
        return ArcaSeedSuccessorOutcome(
            seedChangesCbor: seedChangesCbor,
            seedChanges: seedChanges,
            successorIdMapBytes: idMapBytes,
            successorIdMap: idMap
        )
    }

    // MARK: - Internal Helpers

    private func requireHandle() throws -> OpaquePointer {
        guard let ptr = raw else {
            throw ArcaError.runtimeDisposed
        }
        return ptr
    }

    private static func copyBuffer(_ buffer: ArcaByteBuffer) -> Data {
        guard buffer.len > 0, let ptr = buffer.ptr else {
            return Data()
        }
        return Data(bytes: ptr, count: Int(buffer.len))
    }

    /// The commit already happened in Rust when this runs, so the outbound
    /// change bytes are copied first and a patch list that cannot be decoded
    /// becomes a resync signal instead of an error that would lose them.
    private static func extractCommitOutcome(_ rawResult: ArcaCommitResult) throws -> ArcaCommitOutcome {
        let outbound = copyBuffer(rawResult.outbound_change)
        let patchListCbor = copyBuffer(rawResult.patch_list_cbor)
        let (patches, failure) = decodeCommittedPatches(patchListCbor)
        let createdCbor = copyBuffer(rawResult.created_cbor)
        return ArcaCommitOutcome(
            changeId: ArcaStateHash(cHash: rawResult.change_id),
            stateHash: ArcaStateHash(cHash: rawResult.state_hash),
            patchFormatVersion: rawResult.patch_format_version,
            outboundChangeBytes: outbound,
            patchListCbor: patchListCbor,
            patches: patches,
            createdCbor: createdCbor,
            created: try ArcaHostCommandCodec.decodeCreatedIdentities(createdCbor),
            patchDecodeFailure: failure
        )
    }

    private static func extractApplyOutcome(_ rawResult: ArcaApplyResult) throws -> ArcaApplyOutcome {
        let patchListCbor = copyBuffer(rawResult.patch_list_cbor)
        let (patches, failure) = decodeCommittedPatches(patchListCbor)
        return ArcaApplyOutcome(
            acceptedChanges: rawResult.accepted_changes,
            pendingChanges: rawResult.pending_changes,
            stateHash: ArcaStateHash(cHash: rawResult.state_hash),
            patchFormatVersion: rawResult.patch_format_version,
            patchListCbor: patchListCbor,
            patches: patches,
            patchDecodeFailure: failure
        )
    }

    private static func decodeChangeIdList(_ data: Data, what: String) throws -> [ArcaStateHash] {
        guard case .array(let items) = try ArcaCborCodec.decodeRoot(data) else {
            throw ArcaError.invalidCbor("\(what) must be a CBOR array")
        }
        return try items.map { item in
            guard case .bytes(let b) = item else {
                throw ArcaError.invalidCbor("\(what) items must be 32-byte strings")
            }
            return try ArcaStateHash(data: b)
        }
    }

    private static func decodeByteStringList(_ data: Data, what: String) throws -> [Data] {
        guard case .array(let items) = try ArcaCborCodec.decodeRoot(data) else {
            throw ArcaError.invalidCbor("\(what) must be a CBOR array")
        }
        return try items.map { item in
            guard case .bytes(let b) = item else {
                throw ArcaError.invalidCbor("\(what) items must be byte strings")
            }
            return b
        }
    }

    private static func extractDeferredCommitOutcome(_ rawResult: ArcaDeferredCommitResult) throws -> ArcaDeferredCommitOutcome {
        let outbound = copyBuffer(rawResult.outbound_change)
        let patchListCbor = copyBuffer(rawResult.patch_list_cbor)
        let (patches, failure) = decodeCommittedPatches(patchListCbor)
        let createdCbor = copyBuffer(rawResult.created_cbor)
        return ArcaDeferredCommitOutcome(
            changeId: ArcaStateHash(cHash: rawResult.change_id),
            patchFormatVersion: rawResult.patch_format_version,
            outboundChangeBytes: outbound,
            patchListCbor: patchListCbor,
            patches: patches,
            createdCbor: createdCbor,
            created: try ArcaHostCommandCodec.decodeCreatedIdentities(createdCbor),
            patchDecodeFailure: failure
        )
    }

    private static func extractDeferredApplyOutcome(_ rawResult: ArcaDeferredApplyResult) -> ArcaDeferredApplyOutcome {
        let patchListCbor = copyBuffer(rawResult.patch_list_cbor)
        let (patches, failure) = decodeCommittedPatches(patchListCbor)
        return ArcaDeferredApplyOutcome(
            acceptedChanges: rawResult.accepted_changes,
            pendingChanges: rawResult.pending_changes,
            patchFormatVersion: rawResult.patch_format_version,
            patchListCbor: patchListCbor,
            patches: patches,
            patchDecodeFailure: failure
        )
    }

    private static func extractChunkedCommitOutcome(_ rawResult: ArcaChunkedCommitResult) throws -> ArcaChunkedCommitOutcome {
        let groupId = try ArcaId(cId: rawResult.group_id)
        let changeIds = try decodeChangeIdList(copyBuffer(rawResult.change_ids_cbor), what: "change_ids_cbor")
        let changes = try decodeByteStringList(copyBuffer(rawResult.changes_cbor), what: "changes_cbor")
        let createdCbor = copyBuffer(rawResult.created_cbor)
        let created = try ArcaHostCommandCodec.decodeCreatedIdentities(createdCbor)
        let patchesCbor = copyBuffer(rawResult.patches_cbor)
        let (patches, failure) = decodeCommittedPatches(patchesCbor)
        let stateHash: ArcaStateHash? = rawResult.has_state_hash != 0 ? ArcaStateHash(cHash: rawResult.state_hash) : nil
        return ArcaChunkedCommitOutcome(
            groupId: groupId,
            changeIds: changeIds,
            changes: changes,
            createdCbor: createdCbor,
            created: created,
            patchFormatVersion: rawResult.patch_format_version,
            patchListCbor: patchesCbor,
            patches: patches,
            stateHash: stateHash,
            patchDecodeFailure: failure
        )
    }

    private static func extractUndoToMarkOutcome(_ rawResult: ArcaUndoToMarkResult) throws -> ArcaNativeUndoToMarkOutcome {
        let changeIds = try decodeChangeIdList(copyBuffer(rawResult.change_ids_cbor), what: "change_ids_cbor")
        let changes = try decodeByteStringList(copyBuffer(rawResult.changes_cbor), what: "changes_cbor")
        let patchesCbor = copyBuffer(rawResult.patches_cbor)
        let (patches, failure) = decodeCommittedPatches(patchesCbor)
        let stateHash: ArcaStateHash? = rawResult.has_state_hash != 0 ? ArcaStateHash(cHash: rawResult.state_hash) : nil
        return ArcaNativeUndoToMarkOutcome(
            markId: rawResult.mark_id,
            undoDepth: rawResult.undo_depth,
            redoDepth: rawResult.redo_depth,
            changeIds: changeIds,
            changes: changes,
            patchFormatVersion: rawResult.patch_format_version,
            patchListCbor: patchesCbor,
            patches: patches,
            canUndo: rawResult.can_undo != 0,
            canRedo: rawResult.can_redo != 0,
            stateHash: stateHash,
            patchDecodeFailure: failure
        )
    }

    static func decodeCommittedPatches(_ patchListCbor: Data) -> ([ArcaPatch], String?) {
        do {
            return (try ArcaCborCodec.decodePatchListV1(patchListCbor), nil)
        } catch {
            return ([], String(describing: error))
        }
    }

    private func makeError(handle: OpaquePointer, status: arca_status_t) -> ArcaError {
        var detail = ArcaErrorDetail()
        _ = arca_last_thread_error(&detail)
        if detail.status == ARCA_STATUS_OK {
            _ = arca_runtime_last_error(handle, &detail)
        }
        let effectiveStatus = detail.status != ARCA_STATUS_OK ? detail.status : status
        var detailedMessage: String? = nil
        if effectiveStatus != ARCA_STATUS_HANDLE_BUSY,
           effectiveStatus != ARCA_STATUS_HANDLE_POISONED,
           effectiveStatus != ARCA_STATUS_PANIC,
           effectiveStatus != ARCA_STATUS_NULL_POINTER {
            var rawMsg = ArcaByteBuffer()
            if arca_runtime_last_error_message(handle, &rawMsg) == ARCA_STATUS_OK {
                defer { arca_buffer_free(&rawMsg) }
                let msgData = Self.copyBuffer(rawMsg)
                if !msgData.isEmpty, let decoded = String(data: msgData, encoding: .utf8), !decoded.isEmpty {
                    detailedMessage = decoded
                }
            }
        }
        return Self.detailToError(detail: detail, effectiveStatus: effectiveStatus, detailedMessage: detailedMessage)
    }

    private static func makeThreadError(fallbackStatus: arca_status_t) -> ArcaError {
        var detail = ArcaErrorDetail()
        _ = arca_last_thread_error(&detail)
        let effectiveStatus = detail.status != ARCA_STATUS_OK ? detail.status : fallbackStatus
        return detailToError(detail: detail, effectiveStatus: effectiveStatus, detailedMessage: nil)
    }

    private static func detailToError(
        detail: ArcaErrorDetail,
        effectiveStatus: arca_status_t,
        detailedMessage: String?
    ) -> ArcaError {
        let codeName = arca_status_code_name(effectiveStatus).map { String(cString: $0) } ?? "ARCA_STATUS_UNKNOWN"
        let fallbackMessage = arca_status_message(effectiveStatus).map { String(cString: $0) } ?? "Unknown C ABI status"
        let message = detailedMessage ?? fallbackMessage
        return .abiError(
            ArcaErrorDetailInfo(
                status: effectiveStatus,
                codeName: codeName,
                message: message,
                subcode: detail.subcode,
                primaryValue: detail.primary_value,
                secondaryValue: detail.secondary_value
            )
        )
    }

    private final class CommandPinArena {
        var byteBuffers: [UnsafeMutableBufferPointer<UInt8>] = []

        func pinBytes(_ bytes: [UInt8]) -> (UnsafePointer<UInt8>?, UInt64) {
            guard !bytes.isEmpty else {
                return (nil, 0)
            }
            let buf = UnsafeMutableBufferPointer<UInt8>.allocate(capacity: bytes.count)
            _ = buf.initialize(from: bytes)
            byteBuffers.append(buf)
            return (UnsafePointer(buf.baseAddress), UInt64(bytes.count))
        }

        func pinString(_ str: String) -> (UnsafePointer<UInt8>?, UInt64) {
            let utf8 = Array(str.utf8)
            if utf8.isEmpty {
                // Keep a non-null pointer for empty non-optional strings when required
                let buf = UnsafeMutableBufferPointer<UInt8>.allocate(capacity: 1)
                buf[0] = 0
                byteBuffers.append(buf)
                return (UnsafePointer(buf.baseAddress), 0)
            }
            return pinBytes(utf8)
        }

        deinit {
            for buf in byteBuffers {
                buf.deallocate()
            }
        }
    }

    private static func withCCommands<R>(
        _ specs: [ArcaCommandSpec],
        body: (UnsafePointer<ArcaCommand>?, UInt64) -> R
    ) throws -> R {
        let arena = CommandPinArena()
        return try withExtendedLifetime(arena) {
            let cCommands: [ArcaCommand] = try specs.map { spec in
                var cmd = ArcaCommand()
                switch spec {
                case .insertText(let textId, let scalarIndex, let text):
                    cmd.kind = ARCA_COMMAND_INSERT_TEXT
                    cmd.primary_id = textId.cId
                    cmd.start_index = scalarIndex
                    let (ptr, len) = arena.pinString(text)
                    cmd.str1_ptr = ptr
                    cmd.str1_len = len
                case .deleteText(let textId, let startScalar, let endScalar):
                    cmd.kind = ARCA_COMMAND_DELETE_TEXT
                    cmd.primary_id = textId.cId
                    cmd.start_index = startScalar
                    cmd.end_index = endScalar
                case .setMark(let textId, let startScalar, let endScalar, let key, let value, let boundary):
                    cmd.kind = ARCA_COMMAND_SET_MARK
                    cmd.tag_u32 = boundary.rawValue
                    cmd.primary_id = textId.cId
                    cmd.start_index = startScalar
                    cmd.end_index = endScalar
                    let (kPtr, kLen) = arena.pinString(key)
                    cmd.str1_ptr = kPtr
                    cmd.str1_len = kLen
                    let cborBytes = Array(ArcaCborCodec.encodeMarkValue(value))
                    let (vPtr, vLen) = arena.pinBytes(cborBytes)
                    cmd.bytes_ptr = vPtr
                    cmd.bytes_len = vLen
                case .clearMark(let textId, let startScalar, let endScalar, let key, let boundary):
                    cmd.kind = ARCA_COMMAND_CLEAR_MARK
                    cmd.tag_u32 = boundary.rawValue
                    cmd.primary_id = textId.cId
                    cmd.start_index = startScalar
                    cmd.end_index = endScalar
                    let (kPtr, kLen) = arena.pinString(key)
                    cmd.str1_ptr = kPtr
                    cmd.str1_len = kLen
                case .createTextComment(let textId, let startScalar, let endScalar, let commentBody, let createdBy, let quotedContext):
                    cmd.kind = ARCA_COMMAND_CREATE_TEXT_COMMENT
                    cmd.primary_id = textId.cId
                    cmd.start_index = startScalar
                    cmd.end_index = endScalar
                    let (bPtr, bLen) = arena.pinString(commentBody)
                    cmd.str1_ptr = bPtr
                    cmd.str1_len = bLen
                    let (cPtr, cLen) = arena.pinString(createdBy)
                    cmd.str2_ptr = cPtr
                    cmd.str2_len = cLen
                    if let quotedContext {
                        let (qPtr, qLen) = arena.pinString(quotedContext)
                        cmd.str3_ptr = qPtr
                        cmd.str3_len = qLen
                    } else {
                        cmd.str3_ptr = nil
                        cmd.str3_len = 0
                    }
                case .createRootText, .createParagraph, .createHeading, .createDataset,
                     .setDatasetCell, .createTableView, .createChartView, .insertInline:
                    // A component command is stepped as host commands and never sent as an
                    // ArcaCommand (the callers filter on `isComponentCommand`).
                    throw ArcaError.invalidCbor("a component command is not an ArcaCommand")
                }
                return cmd
            }
            return cCommands.withUnsafeBufferPointer { cmdBuf in
                body(cmdBuf.baseAddress, UInt64(cmdBuf.count))
            }
        }
    }
}
