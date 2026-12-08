import Foundation

// Sealed document lineage links, diagnostic parser, and `successor-reapply-plan` v1 codec
// (ADR-0026, `schemas/wire-protocol.cddl`). Pure Foundation-only module with zero FFI linkage.

/// Immutable predecessor link recorded on a seeded successor scope (`predecessor-link`).
public struct ArcaPredecessorLink: Equatable, Sendable {
    public let predecessorDocumentId: ArcaId
    public let predecessorScopeId: ArcaId
    public let predecessorStateHash: ArcaStateHash
    public let predecessorHeads: [ArcaStateHash]

    public init(
        predecessorDocumentId: ArcaId,
        predecessorScopeId: ArcaId,
        predecessorStateHash: ArcaStateHash,
        predecessorHeads: [ArcaStateHash]
    ) {
        self.predecessorDocumentId = predecessorDocumentId
        self.predecessorScopeId = predecessorScopeId
        self.predecessorStateHash = predecessorStateHash
        self.predecessorHeads = predecessorHeads
    }
}

/// Immutable seal link recorded on a sealed predecessor scope (`seal-link`).
public struct ArcaDocumentSeal: Equatable, Sendable {
    public let successorDocumentId: ArcaId
    public let successorScopeId: ArcaId
    public let sealedStateHash: ArcaStateHash
    public let sealedHeads: [ArcaStateHash]

    public init(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        sealedStateHash: ArcaStateHash,
        sealedHeads: [ArcaStateHash]
    ) {
        self.successorDocumentId = successorDocumentId
        self.successorScopeId = successorScopeId
        self.sealedStateHash = sealedStateHash
        self.sealedHeads = sealedHeads
    }
}

/// One contiguous visible text run span recorded in `successor-id-map.seed-text-runs` (ADR-0029 Addition A).
public struct ArcaSeedTextRunSpan: Equatable, Sendable {
    public let startScalar: UInt64
    public let scalarLen: UInt64
    public let operationId: ArcaOperationId

    public init(startScalar: UInt64, scalarLen: UInt64, operationId: ArcaOperationId) {
        self.startScalar = startScalar
        self.scalarLen = scalarLen
        self.operationId = operationId
    }
}

/// Canonical `successor-id-map` v1 (`[1, components, texts, comments, seed-text-runs]`, ADR-0029 Addition A).
public struct ArcaSuccessorIdMap: Equatable, Sendable {
    public static let supportedVersion: UInt64 = 1

    public let version: UInt64
    public let components: [ArcaId: ArcaId]
    public let texts: [ArcaId: ArcaId]
    public let comments: [ArcaId: ArcaId]
    public let seedTextRuns: [ArcaId: [ArcaSeedTextRunSpan]]

    public init(
        version: UInt64 = Self.supportedVersion,
        components: [ArcaId: ArcaId] = [:],
        texts: [ArcaId: ArcaId] = [:],
        comments: [ArcaId: ArcaId] = [:],
        seedTextRuns: [ArcaId: [ArcaSeedTextRunSpan]] = [:]
    ) {
        self.version = version
        self.components = components
        self.texts = texts
        self.comments = comments
        self.seedTextRuns = seedTextRuns
    }
}

/// Result of seeding a successor scope with its deterministic `ArcaSuccessorIdMap` (`native-abi` `1.3`).
public struct ArcaSeedSuccessorOutcome: Equatable, Sendable {
    public let seedChangesCbor: Data
    public let seedChanges: [Data]
    public let successorIdMapBytes: Data
    public let successorIdMap: ArcaSuccessorIdMap

    public init(
        seedChangesCbor: Data,
        seedChanges: [Data],
        successorIdMapBytes: Data,
        successorIdMap: ArcaSuccessorIdMap
    ) {
        self.seedChangesCbor = seedChangesCbor
        self.seedChanges = seedChanges
        self.successorIdMapBytes = successorIdMapBytes
        self.successorIdMap = successorIdMap
    }
}

/// Lineage metadata of a scope (`ScopeLineage` frame payload).
public struct ArcaScopeLineage: Equatable, Sendable {
    public let predecessor: ArcaPredecessorLink?
    public let seal: ArcaDocumentSeal?
    public let successorIdMapBytes: Data?
    public let successorIdMap: ArcaSuccessorIdMap?

    public init(
        predecessor: ArcaPredecessorLink?,
        seal: ArcaDocumentSeal?,
        successorIdMapBytes: Data? = nil,
        successorIdMap: ArcaSuccessorIdMap? = nil
    ) {
        self.predecessor = predecessor
        self.seal = seal
        self.successorIdMapBytes = successorIdMapBytes
        self.successorIdMap = successorIdMap
    }
}

/// Structured fields parsed from a `"DocumentSealed"` Nack diagnostic string.
public struct ArcaDocumentSealedDiagnostic: Equatable, Sendable {
    public let successorDocumentId: ArcaId
    public let successorScopeId: ArcaId
    public let sealedStateHash: ArcaStateHash?

    public init(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        sealedStateHash: ArcaStateHash?
    ) {
        self.successorDocumentId = successorDocumentId
        self.successorScopeId = successorScopeId
        self.sealedStateHash = sealedStateHash
    }

    /// Parses `"successor_document_id=<hex>;successor_scope_id=<hex>[;sealed_state_hash=<hex>]"`
    /// (with or without a leading `"DocumentSealed:"` prefix). Returns `nil` when malformed.
    public static func parse(_ diagnostic: String) -> ArcaDocumentSealedDiagnostic? {
        let stripped: String
        if diagnostic.hasPrefix("DocumentSealed:") {
            stripped = String(diagnostic.dropFirst("DocumentSealed:".count))
                .trimmingCharacters(in: .whitespacesAndNewlines)
        } else {
            stripped = diagnostic.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !stripped.isEmpty else {
            return nil
        }

        var successorDoc: ArcaId?
        var successorScope: ArcaId?
        var sealedHash: ArcaStateHash?

        let segments = stripped.split(separator: ";", omittingEmptySubsequences: false)
        for segment in segments {
            guard let eqIndex = segment.firstIndex(of: "="), eqIndex > segment.startIndex else {
                return nil
            }
            let key = segment[..<eqIndex].trimmingCharacters(in: .whitespacesAndNewlines)
            let nextIndex = segment.index(after: eqIndex)
            let rawValue = segment[nextIndex...].trimmingCharacters(in: .whitespacesAndNewlines)
            switch key {
            case "successor_document_id":
                do {
                    successorDoc = try ArcaId(hex: rawValue)
                } catch {
                    return nil
                }
            case "successor_scope_id":
                do {
                    successorScope = try ArcaId(hex: rawValue)
                } catch {
                    return nil
                }
            case "sealed_state_hash":
                do {
                    sealedHash = try ArcaStateHash(hex: rawValue)
                } catch {
                    return nil
                }
            default:
                break
            }
        }

        guard let successorDoc, let successorScope else {
            return nil
        }
        return ArcaDocumentSealedDiagnostic(
            successorDocumentId: successorDoc,
            successorScopeId: successorScope,
            sealedStateHash: sealedHash
        )
    }
}

/// Decoded `atom-id` (`[[actor-id, actor-seq, op-idx], offset]`).
public struct ArcaAtomId: Hashable, Sendable {
    public let actor: ArcaId
    public let sequence: UInt64
    public let operationIndex: UInt32
    public let offset: UInt32

    public init(actor: ArcaId, sequence: UInt64, operationIndex: UInt32, offset: UInt32) {
        self.actor = actor
        self.sequence = sequence
        self.operationIndex = operationIndex
        self.offset = offset
    }
}

/// Decoded `atom-ref` (`[0]`, `[1]`, or `[2, atom-id]`).
public enum ArcaAtomRef: Hashable, Sendable {
    case start
    case end
    case atom(ArcaAtomId)
}

/// Decoded `text-anchor` v1 (`[text-id, left: atom-ref, right: atom-ref, association: 0|1]`).
public struct ArcaDecodedTextAnchorV1: Equatable, Sendable {
    public let textId: ArcaId
    public let left: ArcaAtomRef
    public let right: ArcaAtomRef
    public let association: ArcaAnchorAssociation

    public init(
        textId: ArcaId,
        left: ArcaAtomRef,
        right: ArcaAtomRef,
        association: ArcaAnchorAssociation
    ) {
        self.textId = textId
        self.left = left
        self.right = right
        self.association = association
    }
}

/// Concrete 16-byte identity or symbolic reference to an earlier step's created identity (`reapply-id-ref`).
public enum ArcaReapplyIdRef: Hashable, Sendable {
    case concrete(ArcaId)
    case created(stepIndex: UInt32, slot: UInt32)
}

/// Placement neighbor reference inside a reapply plan (`reapply-block-ref`).
public enum ArcaReapplyBlockRef: Equatable, Sendable {
    case start
    case end
    case component(ArcaReapplyIdRef)
}

/// Placement target inside a reapply plan (`reapply-placement-target`).
public enum ArcaReapplyPlacementTarget: Equatable, Sendable {
    case scopeRoot
    case slot(parent: ArcaReapplyIdRef, slot: String)
    case cellSlot(parent: ArcaReapplyIdRef, key: ArcaReapplyIdRef)
}

/// Component reference inside a reapply `CreateComponent` step (`reapply-reference`).
public struct ArcaReapplyReference: Equatable, Sendable {
    public let targetScope: ArcaId
    public let targetComponent: ArcaReapplyIdRef

    public init(targetScope: ArcaId, targetComponent: ArcaReapplyIdRef) {
        self.targetScope = targetScope
        self.targetComponent = targetComponent
    }
}

/// Field key inside a reapply `SetField` step (`reapply-field-key`).
public enum ArcaReapplyFieldKey: Equatable, Sendable {
    case none
    case literal(String)
    case column(ArcaReapplyIdRef)
}

/// Text position inside a reapply step (`reapply-text-pos`).
public enum ArcaReapplyTextPos: Equatable, Sendable {
    case scalar(UInt64)
    case seedAnchor(intraGapOffset: UInt64, anchorBytes: Data)
}

/// Text span inside a reapply step (`reapply-text-span`).
public struct ArcaReapplyTextSpan: Equatable, Sendable {
    public let start: ArcaReapplyTextPos
    public let end: ArcaReapplyTextPos

    public init(start: ArcaReapplyTextPos, end: ArcaReapplyTextPos) {
        self.start = start
        self.end = end
    }
}

/// One step of a `SuccessorReapplyPlan` (`reapply-step`, tags 1..=13 and 15..=18).
public enum ArcaReapplyStep: Equatable, Sendable {
    case insertText(text: ArcaReapplyIdRef, pos: ArcaReapplyTextPos, content: String)
    case deleteText(text: ArcaReapplyIdRef, span: ArcaReapplyTextSpan)
    case setMark(
        text: ArcaReapplyIdRef,
        span: ArcaReapplyTextSpan,
        key: String,
        value: ArcaMarkValue,
        boundary: ArcaMarkBoundaryMode
    )
    case clearMark(
        text: ArcaReapplyIdRef,
        span: ArcaReapplyTextSpan,
        key: String,
        boundary: ArcaMarkBoundaryMode
    )
    case createComment(
        text: ArcaReapplyIdRef,
        span: ArcaReapplyTextSpan,
        body: String,
        createdBy: ArcaMetadataValue,
        quotedContext: String?
    )
    case createComponent(
        definition: ArcaPinnedDefinitionKey,
        initialFields: [(String, ArcaMarkValue)],
        references: [(String, ArcaReapplyReference)]
    )
    case setField(
        component: ArcaReapplyIdRef,
        field: String,
        key: ArcaReapplyFieldKey,
        value: ArcaFieldValue
    )
    case appendRegistryDefinitions(definitions: [ArcaMarkValue])
    case attachComponent(
        component: ArcaReapplyIdRef,
        target: ArcaReapplyPlacementTarget,
        before: ArcaReapplyBlockRef,
        after: ArcaReapplyBlockRef
    )
    case moveComponent(
        component: ArcaReapplyIdRef,
        target: ArcaReapplyPlacementTarget,
        before: ArcaReapplyBlockRef,
        after: ArcaReapplyBlockRef
    )
    case detachComponent(component: ArcaReapplyIdRef)
    case tombstoneComponent(component: ArcaReapplyIdRef)
    case restoreComponent(
        component: ArcaReapplyIdRef,
        target: ArcaReapplyPlacementTarget,
        before: ArcaReapplyBlockRef,
        after: ArcaReapplyBlockRef
    )
    case createRootText
    case insertInline(
        text: ArcaReapplyIdRef,
        pos: ArcaReapplyTextPos,
        inlineKind: ArcaInlineKind,
        value: ArcaMarkValue
    )
    case appendComment(
        comment: ArcaReapplyIdRef,
        body: String,
        author: ArcaMetadataValue
    )
    case setCommentStatus(comment: ArcaReapplyIdRef, status: ArcaCommentStatus)

    public static func == (lhs: ArcaReapplyStep, rhs: ArcaReapplyStep) -> Bool {
        do {
            let leftBytes = try ArcaReapplyPlanCodec.encodeStepUnchecked(lhs)
            let rightBytes = try ArcaReapplyPlanCodec.encodeStepUnchecked(rhs)
            return leftBytes == rightBytes
        } catch {
            return false
        }
    }
}

/// Skip reason recorded in `SuccessorReapplyPlan.skipped` (`reapply-skip-reason`).
public enum ArcaReapplySkipReason: UInt64, Equatable, Sendable {
    case noOp = 0
    case targetTombstoned = 1
    case targetMissing = 2
    case unresolvedDependencies = 3
    case quarantinedFork = 4
    case invalidInput = 5
}

/// Diagnostic item for a refused source change or operation omitted from `steps` (`reapply-skipped-item`).
public struct ArcaReapplySkippedItem: Equatable, Sendable {
    public let sourceIndex: UInt32
    public let operationIndex: UInt32?
    public let reason: ArcaReapplySkipReason
    public let detail: String

    public init(
        sourceIndex: UInt32,
        operationIndex: UInt32?,
        reason: ArcaReapplySkipReason,
        detail: String
    ) {
        self.sourceIndex = sourceIndex
        self.operationIndex = operationIndex
        self.reason = reason
        self.detail = detail
    }
}

/// Deterministic `successor-reapply-plan` v1 artifact (`schemas/wire-protocol.cddl#successor-reapply-plan`).
public struct ArcaSuccessorReapplyPlan: Equatable, Sendable {
    public static let supportedVersion: UInt16 = 1

    public let planFormatVersion: UInt16
    public let predecessorDocumentId: ArcaId
    public let predecessorScopeId: ArcaId
    public let predecessorStateHash: ArcaStateHash
    public let successorDocumentId: ArcaId
    public let successorScopeId: ArcaId
    public let sourceChangeIds: [ArcaStateHash]
    public let steps: [ArcaReapplyStep]
    public let skipped: [ArcaReapplySkippedItem]

    public init(
        planFormatVersion: UInt16 = Self.supportedVersion,
        predecessorDocumentId: ArcaId,
        predecessorScopeId: ArcaId,
        predecessorStateHash: ArcaStateHash,
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        sourceChangeIds: [ArcaStateHash],
        steps: [ArcaReapplyStep],
        skipped: [ArcaReapplySkippedItem]
    ) {
        self.planFormatVersion = planFormatVersion
        self.predecessorDocumentId = predecessorDocumentId
        self.predecessorScopeId = predecessorScopeId
        self.predecessorStateHash = predecessorStateHash
        self.successorDocumentId = successorDocumentId
        self.successorScopeId = successorScopeId
        self.sourceChangeIds = sourceChangeIds
        self.steps = steps
        self.skipped = skipped
    }
}

/// Canonical CBOR codec and validator for `predecessor-link`, `seal-link`, `text-anchor` v1,
/// and `successor-reapply-plan` v1.
public enum ArcaReapplyPlanCodec {
    public static let supportedPlanFormatVersion: UInt16 = 1

    internal typealias Value = ArcaCborCodec.Value

    private static let maxTextAnchorBytesV1 = 1024
    private static let maxTypeIdBytes = 128
    private static let maxFieldNameBytes = 64
    private static let maxMarkKeyBytes = 128
    private static let maxMarkValueBytes = 16 * 1024
    private static let maxLinkUrlBytes = 2048
    private static let maxLinkTargetBytes = 64

    private static let flagMarkKeys: Set<String> = [
        "core.bold",
        "core.italic",
        "core.underline",
        "core.strikethrough",
        "core.code",
        "core.subscript",
        "core.superscript",
        "core.highlight",
        "core.kbd",
    ]

    private static let asciiMarkMaxBytes: [String: Int] = [
        "core.color": 64,
        "core.background-color": 64,
        "core.font-size": 32,
        "core.font-family": 256,
    ]

    // MARK: - Lineage Links

    public static func encodePredecessorLink(_ link: ArcaPredecessorLink) throws -> Data {
        ArcaCborCodec.encodeValue(try encodePredecessorLinkValue(link))
    }

    public static func decodePredecessorLink(_ data: Data) throws -> ArcaPredecessorLink {
        try decodePredecessorLinkValue(try ArcaCborCodec.decodeRoot(data))
    }

    internal static func encodePredecessorLinkValue(_ link: ArcaPredecessorLink) throws -> ArcaCborCodec.Value {
        try ArcaWireFrame.validateCanonicalHeads(link.predecessorHeads, label: "predecessor-heads")
        return .array([
            .bytes(link.predecessorDocumentId.data),
            .bytes(link.predecessorScopeId.data),
            .bytes(link.predecessorStateHash.data),
            .array(link.predecessorHeads.map { .bytes($0.data) }),
        ])
    }

    internal static func decodePredecessorLinkValue(_ value: ArcaCborCodec.Value) throws -> ArcaPredecessorLink {
        let items = try expectArray(value, count: 4, what: "predecessor-link")
        let docId = try expectId16(items[0], what: "predecessor-document-id")
        let scopeId = try expectId16(items[1], what: "predecessor-scope-id")
        let stateHash = try expectId32(items[2], what: "predecessor-state-hash")
        let headItems = try expectArray(items[3], count: nil, what: "predecessor-heads")
        let heads = try ArcaWireFrame.decodeHeads(headItems, label: "predecessor-heads")
        return ArcaPredecessorLink(
            predecessorDocumentId: docId,
            predecessorScopeId: scopeId,
            predecessorStateHash: stateHash,
            predecessorHeads: heads
        )
    }

    public static func encodeDocumentSeal(_ seal: ArcaDocumentSeal) throws -> Data {
        ArcaCborCodec.encodeValue(try encodeDocumentSealValue(seal))
    }

    public static func decodeDocumentSeal(_ data: Data) throws -> ArcaDocumentSeal {
        try decodeDocumentSealValue(try ArcaCborCodec.decodeRoot(data))
    }

    internal static func encodeDocumentSealValue(_ seal: ArcaDocumentSeal) throws -> ArcaCborCodec.Value {
        try ArcaWireFrame.validateCanonicalHeads(seal.sealedHeads, label: "sealed-heads")
        return .array([
            .bytes(seal.successorDocumentId.data),
            .bytes(seal.successorScopeId.data),
            .bytes(seal.sealedStateHash.data),
            .array(seal.sealedHeads.map { .bytes($0.data) }),
        ])
    }

    internal static func decodeDocumentSealValue(_ value: ArcaCborCodec.Value) throws -> ArcaDocumentSeal {
        let items = try expectArray(value, count: 4, what: "seal-link")
        let docId = try expectId16(items[0], what: "successor-document-id")
        let scopeId = try expectId16(items[1], what: "successor-scope-id")
        let stateHash = try expectId32(items[2], what: "sealed-state-hash")
        let headItems = try expectArray(items[3], count: nil, what: "sealed-heads")
        let heads = try ArcaWireFrame.decodeHeads(headItems, label: "sealed-heads")
        return ArcaDocumentSeal(
            successorDocumentId: docId,
            successorScopeId: scopeId,
            sealedStateHash: stateHash,
            sealedHeads: heads
        )
    }

    // MARK: - Successor ID Map v1 (ADR-0029 Addition A)

    public static func encodeSuccessorIdMap(_ map: ArcaSuccessorIdMap) throws -> Data {
        ArcaCborCodec.encodeValue(try encodeSuccessorIdMapValue(map))
    }

    public static func decodeSuccessorIdMap(_ data: Data) throws -> ArcaSuccessorIdMap {
        try decodeSuccessorIdMapValue(try ArcaCborCodec.decodeRoot(data))
    }

    private static func encodeIdPairList(_ dict: [ArcaId: ArcaId], what: String) -> Value {
        let sorted = dict.sorted { $0.key.bytes.lexicographicallyPrecedes($1.key.bytes) }
        return .array(sorted.map { pair in
            .array([.bytes(pair.key.data), .bytes(pair.value.data)])
        })
    }

    private static func decodeIdPairMap(_ value: Value, what: String) throws -> [ArcaId: ArcaId] {
        let items = try expectArray(value, count: nil, what: what)
        var out: [ArcaId: ArcaId] = [:]
        out.reserveCapacity(items.count)
        var prevOld: ArcaId?
        for (i, item) in items.enumerated() {
            let pair = try expectArray(item, count: 2, what: "\(what)[\(i)]")
            let oldId = try expectId16(pair[0], what: "\(what)[\(i)].old")
            let newId = try expectId16(pair[1], what: "\(what)[\(i)].new")
            if let prevOld, !prevOld.bytes.lexicographicallyPrecedes(oldId.bytes) {
                throw ArcaError.invalidCbor("Structural: \(what) must be strictly ascending by old id")
            }
            prevOld = oldId
            out[oldId] = newId
        }
        return out
    }

    internal static func encodeSuccessorIdMapValue(_ map: ArcaSuccessorIdMap) throws -> Value {
        guard map.version == ArcaSuccessorIdMap.supportedVersion else {
            throw ArcaError.invalidCbor("Structural: successor-id-map version must be \(ArcaSuccessorIdMap.supportedVersion)")
        }
        let sortedRuns = map.seedTextRuns.sorted { $0.key.bytes.lexicographicallyPrecedes($1.key.bytes) }
        let encodedRuns = try sortedRuns.map { textId, spans -> Value in
            var prevEnd: UInt64?
            let encodedSpans = try spans.map { span -> Value in
                guard span.scalarLen >= 1 else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run scalar_len must be at least 1")
                }
                if let prevEnd, span.startScalar < prevEnd {
                    throw ArcaError.invalidCbor("Structural: successor-id-map seed-text-runs spans must be ascending and non-overlapping")
                }
                let (end, overflow) = span.startScalar.addingReportingOverflow(span.scalarLen)
                guard !overflow else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run span end overflows u64")
                }
                prevEnd = end
                guard span.operationId.sequence >= 1 else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run actor_sequence must be at least 1")
                }
                guard span.operationId.index <= UInt64(UInt32.max) else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run operation_index exceeds u32")
                }
                return .array([
                    .uint(span.startScalar),
                    .uint(span.scalarLen),
                    .array([
                        .bytes(span.operationId.actor.data),
                        .uint(span.operationId.sequence),
                        .uint(span.operationId.index),
                    ]),
                ])
            }
            return .array([.bytes(textId.data), .array(encodedSpans)])
        }
        return .array([
            .uint(ArcaSuccessorIdMap.supportedVersion),
            encodeIdPairList(map.components, what: "successor-id-map.components"),
            encodeIdPairList(map.texts, what: "successor-id-map.texts"),
            encodeIdPairList(map.comments, what: "successor-id-map.comments"),
            .array(encodedRuns),
        ])
    }

    internal static func decodeSuccessorIdMapValue(_ value: Value) throws -> ArcaSuccessorIdMap {
        let items = try expectArray(value, count: 5, what: "successor-id-map")
        guard case .uint(let version) = items[0], version == ArcaSuccessorIdMap.supportedVersion else {
            throw ArcaError.invalidCbor("Structural: successor-id-map version must be \(ArcaSuccessorIdMap.supportedVersion)")
        }
        let components = try decodeIdPairMap(items[1], what: "successor-id-map.components")
        let texts = try decodeIdPairMap(items[2], what: "successor-id-map.texts")
        let comments = try decodeIdPairMap(items[3], what: "successor-id-map.comments")
        let rawRuns = try expectArray(items[4], count: nil, what: "successor-id-map.seed-text-runs")
        var seedTextRuns: [ArcaId: [ArcaSeedTextRunSpan]] = [:]
        seedTextRuns.reserveCapacity(rawRuns.count)
        var prevRunText: ArcaId?
        for (i, rawRun) in rawRuns.enumerated() {
            let pair = try expectArray(rawRun, count: 2, what: "successor-seed-text-runs[\(i)]")
            let textId = try expectId16(pair[0], what: "successor-seed-text-runs[\(i)].text-id")
            if let prevRunText, !prevRunText.bytes.lexicographicallyPrecedes(textId.bytes) {
                throw ArcaError.invalidCbor("Structural: successor-id-map seed-text-runs must be strictly ascending by text-id")
            }
            prevRunText = textId
            let rawSpans = try expectArray(pair[1], count: nil, what: "successor-seed-text-runs[\(i)].spans")
            var spans: [ArcaSeedTextRunSpan] = []
            spans.reserveCapacity(rawSpans.count)
            var prevEnd: UInt64?
            for (j, rawSpan) in rawSpans.enumerated() {
                let spanTuple = try expectArray(rawSpan, count: 3, what: "seed-text-run-span[\(j)]")
                guard case .uint(let startScalar) = spanTuple[0],
                      case .uint(let scalarLen) = spanTuple[1] else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run start and len must be uint")
                }
                guard scalarLen >= 1 else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run scalar_len must be at least 1")
                }
                if let prevEnd, startScalar < prevEnd {
                    throw ArcaError.invalidCbor("Structural: successor-id-map seed-text-runs spans must be ascending and non-overlapping")
                }
                let (end, overflow) = startScalar.addingReportingOverflow(scalarLen)
                guard !overflow else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run span end overflows u64")
                }
                prevEnd = end
                let rawOp = try expectArray(spanTuple[2], count: 3, what: "seed-text-run-op-id")
                let actor = try expectId16(rawOp[0], what: "seed-text-run-actor")
                guard case .uint(let actorSeq) = rawOp[1], actorSeq >= 1 else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run actor_sequence must be at least 1")
                }
                guard case .uint(let opIdx) = rawOp[2], opIdx <= UInt64(UInt32.max) else {
                    throw ArcaError.invalidCbor("Structural: seed-text-run operation_index exceeds u32")
                }
                spans.append(ArcaSeedTextRunSpan(
                    startScalar: startScalar,
                    scalarLen: scalarLen,
                    operationId: ArcaOperationId(actor: actor, sequence: actorSeq, index: opIdx)
                ))
            }
            seedTextRuns[textId] = spans
        }
        return ArcaSuccessorIdMap(
            version: version,
            components: components,
            texts: texts,
            comments: comments,
            seedTextRuns: seedTextRuns
        )
    }

    // MARK: - Text Anchor v1 (`[id16, atom-ref, atom-ref, 0|1]`)

    public static func encodeTextAnchorV1(_ anchor: ArcaDecodedTextAnchorV1) -> Data {
        ArcaCborCodec.encodeValue(.array([
            .bytes(anchor.textId.data),
            encodeAtomRef(anchor.left),
            encodeAtomRef(anchor.right),
            .uint(UInt64(anchor.association.rawValue)),
        ]))
    }

    public static func decodeTextAnchorV1(_ data: Data) throws -> ArcaDecodedTextAnchorV1 {
        let normalized = Data(data)
        guard !normalized.isEmpty, normalized.count <= maxTextAnchorBytesV1 else {
            throw ArcaError.invalidCbor("InvalidAnchor: invalid text-anchor byte length \(normalized.count)")
        }
        let root: Value
        do {
            root = try ArcaCborCodec.decodeRoot(normalized)
        } catch {
            throw ArcaError.invalidCbor("InvalidAnchor: invalid canonical CBOR in text-anchor")
        }
        guard case .array(let items) = root, items.count == 4 else {
            throw ArcaError.invalidCbor("InvalidAnchor: text-anchor must be a 4-element array")
        }
        guard case .bytes(let tidData) = items[0], tidData.count == 16 else {
            throw ArcaError.invalidCbor("InvalidAnchor: text-anchor text_id must be 16 bytes")
        }
        let textId = try ArcaId(data: Data(tidData))
        let left = try decodeAtomRef(items[1])
        let right = try decodeAtomRef(items[2])
        guard case .uint(let rawAssoc) = items[3],
              rawAssoc == 0 || rawAssoc == 1,
              let association = ArcaAnchorAssociation(rawValue: UInt32(rawAssoc)) else {
            throw ArcaError.invalidCbor("InvalidAnchor: text-anchor association must be 0 or 1")
        }
        return ArcaDecodedTextAnchorV1(
            textId: textId,
            left: left,
            right: right,
            association: association
        )
    }

    private static func encodeAtomRef(_ ref: ArcaAtomRef) -> Value {
        switch ref {
        case .start:
            return .array([.uint(0)])
        case .end:
            return .array([.uint(1)])
        case .atom(let atomId):
            return .array([
                .uint(2),
                .array([
                    .array([
                        .bytes(atomId.actor.data),
                        .uint(atomId.sequence),
                        .uint(UInt64(atomId.operationIndex)),
                    ]),
                    .uint(UInt64(atomId.offset)),
                ]),
            ])
        }
    }

    private static func decodeAtomRef(_ value: Value) throws -> ArcaAtomRef {
        guard case .array(let items) = value, let first = items.first,
              case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("InvalidAnchor: atom-ref must be a tagged array")
        }
        switch (tag, items.count) {
        case (0, 1):
            return .start
        case (1, 1):
            return .end
        case (2, 2):
            guard case .array(let atomItems) = items[1], atomItems.count == 2,
                  case .array(let opItems) = atomItems[0], opItems.count == 3,
                  case .bytes(let actorData) = opItems[0], actorData.count == 16,
                  case .uint(let seq) = opItems[1], seq >= 1,
                  case .uint(let opIdxRaw) = opItems[2], let opIdx = UInt32(exactly: opIdxRaw),
                  case .uint(let offsetRaw) = atomItems[1], let offset = UInt32(exactly: offsetRaw) else {
                throw ArcaError.invalidCbor("InvalidAnchor: invalid atom-id fields in text-anchor")
            }
            return .atom(
                ArcaAtomId(
                    actor: try ArcaId(data: Data(actorData)),
                    sequence: seq,
                    operationIndex: opIdx,
                    offset: offset
                )
            )
        default:
            throw ArcaError.invalidCbor("InvalidAnchor: invalid atom-ref shape")
        }
    }

    // MARK: - Plan Encode & Decode

    public static func encodePlan(_ plan: ArcaSuccessorReapplyPlan) throws -> Data {
        try validatePlanSemantics(plan)
        let encodedSteps = try plan.steps.map(stepToCbor)
        let encodedSkipped = plan.skipped.map(skippedItemToCbor)
        let root: Value = .array([
            .uint(UInt64(plan.planFormatVersion)),
            .bytes(plan.predecessorDocumentId.data),
            .bytes(plan.predecessorScopeId.data),
            .bytes(plan.predecessorStateHash.data),
            .bytes(plan.successorDocumentId.data),
            .bytes(plan.successorScopeId.data),
            .array(plan.sourceChangeIds.map { .bytes($0.data) }),
            .array(encodedSteps),
            .array(encodedSkipped),
        ])
        return ArcaCborCodec.encodeValue(root)
    }

    public static func decodePlan(_ data: Data) throws -> ArcaSuccessorReapplyPlan {
        let root = try ArcaCborCodec.decodeRoot(Data(data))
        let items = try expectArray(root, count: 9, what: "successor-reapply-plan")
        let rawVersion = try expectUInt64(items[0], what: "plan-format-version")
        guard rawVersion == UInt64(supportedPlanFormatVersion) else {
            throw ArcaError.invalidCbor("unsupported successor-reapply-plan version \(rawVersion)")
        }
        let predDoc = try expectId16(items[1], what: "predecessor-document-id")
        let predScope = try expectId16(items[2], what: "predecessor-scope-id")
        let predHash = try expectId32(items[3], what: "predecessor-state-hash")
        let succDoc = try expectId16(items[4], what: "successor-document-id")
        let succScope = try expectId16(items[5], what: "successor-scope-id")

        let sourceItems = try expectArray(items[6], count: nil, what: "source-change-ids")
        let sourceChangeIds = try sourceItems.map { try expectId32($0, what: "source-change-id") }

        let stepItems = try expectArray(items[7], count: nil, what: "steps")
        let steps = try stepItems.map(stepFromCbor)

        let skippedItems = try expectArray(items[8], count: nil, what: "skipped")
        let skipped = try skippedItems.map(skippedItemFromCbor)

        let plan = ArcaSuccessorReapplyPlan(
            planFormatVersion: supportedPlanFormatVersion,
            predecessorDocumentId: predDoc,
            predecessorScopeId: predScope,
            predecessorStateHash: predHash,
            successorDocumentId: succDoc,
            successorScopeId: succScope,
            sourceChangeIds: sourceChangeIds,
            steps: steps,
            skipped: skipped
        )
        try validatePlanSemantics(plan)
        return plan
    }

    internal static func encodeStepUnchecked(_ step: ArcaReapplyStep) throws -> Data {
        ArcaCborCodec.encodeValue(try stepToCbor(step))
    }

    // MARK: - Resolved Host-Step Encoding (Supports Text & Binary Metadata)

    /// Encodes a concrete `host-step-command` for `arca_runtime_execute_host_command`, supporting
    /// `ArcaMetadataValue` (`tstr / bstr`) on `CreateComment` (tag 5) and `AppendComment` (tag 17).
    public static func encodeResolvedHostCommentCreate(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: ArcaMetadataValue,
        quotedContext: String?
    ) -> Data {
        ArcaCborCodec.encodeValue(.array([
            .uint(5),
            .array([
                .bytes(textId.data),
                .uint(startScalar),
                .uint(endScalar),
                .text(body),
                metadataValueToCbor(createdBy),
                quotedContext.map(Value.text) ?? .null,
            ]),
        ]))
    }

    public static func encodeResolvedHostCommentAppend(
        commentId: ArcaId,
        body: String,
        author: ArcaMetadataValue
    ) -> Data {
        ArcaCborCodec.encodeValue(.array([
            .uint(17),
            .array([
                .bytes(commentId.data),
                .text(body),
                metadataValueToCbor(author),
            ]),
        ]))
    }

    // MARK: - Semantic Validation

    private enum ExpectedIdKind {
        case component
        case text
        case comment
    }

    private enum StepCreation {
        case none
        case componentAndOwnedTexts
        case rootText
        case comment
    }

    private static func validatePlanSemantics(_ plan: ArcaSuccessorReapplyPlan) throws {
        guard plan.planFormatVersion == supportedPlanFormatVersion else {
            throw ArcaError.invalidCbor("unsupported successor-reapply-plan version \(plan.planFormatVersion)")
        }
        guard !(plan.predecessorDocumentId == plan.successorDocumentId
                && plan.predecessorScopeId == plan.successorScopeId) else {
            throw ArcaError.invalidCbor("InvalidRange: predecessor and successor scope must differ")
        }

        var creations: [StepCreation] = []
        creations.reserveCapacity(plan.steps.count)

        for (currentIdx, step) in plan.steps.enumerated() {
            func checkId(_ idRef: ArcaReapplyIdRef, expected: ExpectedIdKind) throws {
                switch idRef {
                case .concrete:
                    return
                case .created(let stepIndex, let slot):
                    guard let targetIdx = Int(exactly: stepIndex), targetIdx < currentIdx else {
                        throw ArcaError.invalidCbor("InvalidRange: symbolic reapply-id-ref must reference an earlier step")
                    }
                    let actual: ExpectedIdKind
                    switch creations[targetIdx] {
                    case .none:
                        throw ArcaError.invalidCbor("symbolic reapply-id-ref points to a non-creating step")
                    case .componentAndOwnedTexts:
                        actual = slot == 0 ? .component : .text
                    case .rootText:
                        guard slot == 0 else {
                            throw ArcaError.invalidCbor("CreateRootText symbolic slot must be 0")
                        }
                        actual = .text
                    case .comment:
                        guard slot == 0 else {
                            throw ArcaError.invalidCbor("CreateComment symbolic slot must be 0")
                        }
                        actual = .comment
                    }
                    guard actual == expected else {
                        throw ArcaError.invalidCbor("symbolic reapply-id-ref kind mismatch")
                    }
                }
            }

            func checkTextPos(_ text: ArcaReapplyIdRef, _ pos: ArcaReapplyTextPos) throws {
                switch pos {
                case .scalar:
                    return
                case .seedAnchor(_, let anchorBytes):
                    guard case .concrete(let targetTextId) = text else {
                        throw ArcaError.invalidCbor("InvalidAnchor: SeedAnchor requires a concrete text identity")
                    }
                    let decodedAnchor = try decodeTextAnchorV1(anchorBytes)
                    guard decodedAnchor.textId == targetTextId else {
                        throw ArcaError.invalidCbor("InvalidAnchor: SeedAnchor text_id does not match target text")
                    }
                }
            }

            func checkTextSpan(_ text: ArcaReapplyIdRef, _ span: ArcaReapplyTextSpan, nonEmpty: Bool) throws {
                try checkTextPos(text, span.start)
                try checkTextPos(text, span.end)
                if case .scalar(let s) = span.start, case .scalar(let e) = span.end {
                    if (nonEmpty && s >= e) || (!nonEmpty && s > e) {
                        throw ArcaError.invalidCbor("InvalidRange: invalid scalar text span bounds")
                    }
                }
            }

            func checkPlacement(
                component: ArcaReapplyIdRef,
                target: ArcaReapplyPlacementTarget,
                before: ArcaReapplyBlockRef,
                after: ArcaReapplyBlockRef
            ) throws {
                try checkId(component, expected: .component)
                switch target {
                case .scopeRoot:
                    break
                case .slot(let parent, let slot):
                    try checkId(parent, expected: .component)
                    guard !slot.isEmpty else {
                        throw ArcaError.invalidCbor("InvalidRange: placement slot must not be empty")
                    }
                case .cellSlot(let parent, let key):
                    try checkId(parent, expected: .component)
                    try checkId(key, expected: .component)
                }
                if case .component(let bId) = before {
                    try checkId(bId, expected: .component)
                }
                if case .component(let aId) = after {
                    try checkId(aId, expected: .component)
                }
                guard before != after else {
                    throw ArcaError.invalidCbor("InvalidRange: placement before and after must differ")
                }
            }

            let creation: StepCreation
            switch step {
            case .insertText(let text, let pos, let content):
                try checkId(text, expected: .text)
                try checkTextPos(text, pos)
                guard !content.isEmpty else {
                    throw ArcaError.invalidCbor("EmptyInsertRun: insertText content must not be empty")
                }
                creation = .none

            case .deleteText(let text, let span):
                try checkId(text, expected: .text)
                try checkTextSpan(text, span, nonEmpty: true)
                creation = .none

            case .setMark(let text, let span, let key, let value, _):
                try checkId(text, expected: .text)
                try checkTextSpan(text, span, nonEmpty: false)
                try validateMark(key: key, value: try canonicalMarkValue(value))
                creation = .none

            case .clearMark(let text, let span, let key, _):
                try checkId(text, expected: .text)
                try checkTextSpan(text, span, nonEmpty: false)
                try validateMark(key: key, value: nil)
                creation = .none

            case .createComment(let text, let span, let body, _, _):
                try checkId(text, expected: .text)
                try checkTextSpan(text, span, nonEmpty: false)
                guard !body.isEmpty else {
                    throw ArcaError.invalidCbor("InvalidRange: comment body must not be empty")
                }
                creation = .comment

            case .createComponent(let definition, let initialFields, let references):
                try validateTypeId(definition.typeId)
                guard definition.schemaVersion >= 1 else {
                    throw ArcaError.invalidCbor("component-schema-version must be >= 1")
                }
                var seenFields = Set<String>()
                for (name, val) in initialFields {
                    try validateFieldName(name)
                    guard seenFields.insert(name).inserted else {
                        throw ArcaError.invalidCbor("duplicate initial-fields key \(name)")
                    }
                    _ = try canonicalMarkValue(val)
                }
                var seenRefs = Set<String>()
                for (name, ref) in references {
                    try validateFieldName(name)
                    guard seenRefs.insert(name).inserted else {
                        throw ArcaError.invalidCbor("duplicate references key \(name)")
                    }
                    try checkId(ref.targetComponent, expected: .component)
                }
                creation = .componentAndOwnedTexts

            case .setField(let component, let field, let key, let value):
                try checkId(component, expected: .component)
                try validateFieldName(field)
                if case .column(let col) = key {
                    try checkId(col, expected: .component)
                }
                if case .set(let inner) = value {
                    _ = try canonicalMarkValue(inner)
                }
                creation = .none

            case .appendRegistryDefinitions(let definitions):
                guard !definitions.isEmpty else {
                    throw ArcaError.invalidCbor("reapply registry-append requires at least one definition")
                }
                for (dIdx, def) in definitions.enumerated() {
                    try validateComponentDefinitionV1Shape(
                        try canonicalMarkValue(def),
                        what: "steps[\(currentIdx)].definitions[\(dIdx)]"
                    )
                }
                creation = .none

            case .attachComponent(let component, let target, let before, let after),
                 .moveComponent(let component, let target, let before, let after),
                 .restoreComponent(let component, let target, let before, let after):
                try checkPlacement(component: component, target: target, before: before, after: after)
                creation = .none

            case .detachComponent(let component), .tombstoneComponent(let component):
                try checkId(component, expected: .component)
                creation = .none

            case .createRootText:
                creation = .rootText

            case .insertInline(let text, let pos, let inlineKind, let value):
                try checkId(text, expected: .text)
                try checkTextPos(text, pos)
                try ArcaHostCommandCodec.validateInlineValue(inlineKind, try canonicalMarkValue(value))
                creation = .none

            case .appendComment(let comment, let body, _):
                try checkId(comment, expected: .comment)
                guard !body.isEmpty else {
                    throw ArcaError.invalidCbor("InvalidRange: comment reply body must not be empty")
                }
                creation = .none

            case .setCommentStatus(let comment, _):
                try checkId(comment, expected: .comment)
                creation = .none
            }

            creations.append(creation)
        }
    }

    private static let maxManifestSchemaDepth = 32
    private static let maxManifestValueBound: UInt64 = 65_536
    private static let maxManifestKeyBound: UInt64 = 512
    private static let manifestRequiredKeys: Set<String> = [
        "anchors",
        "capabilities",
        "commands",
        "fields",
        "manifest_format",
        "migration_policy",
        "schema_version",
        "slots",
        "state_profile",
        "type_id",
    ]
    private static let manifestTextFormats: Set<String> = [
        "decimal",
        "positive_decimal",
        "signed_decimal",
        "decimal_percent",
        "ascii",
        "ascii_token",
    ]

    private static func expectTextMap(_ value: Value, what: String) throws -> [String: Value] {
        guard case .map(let entries) = value else {
            throw ArcaError.invalidCbor("\(what) must be a map")
        }
        var out: [String: Value] = [:]
        out.reserveCapacity(entries.count)
        for (k, v) in entries {
            guard case .text(let keyStr) = k else {
                throw ArcaError.invalidCbor("\(what) keys must be text")
            }
            guard out.updateValue(v, forKey: keyStr) == nil else {
                throw ArcaError.invalidCbor("\(what) repeats key \(keyStr)")
            }
        }
        return out
    }

    private static func expectExactKeys(
        _ map: [String: Value],
        expected: Set<String>,
        what: String
    ) throws {
        guard Set(map.keys) == expected else {
            throw ArcaError.invalidCbor("\(what) has invalid key set")
        }
    }

    private static func expectBool(_ value: Value, what: String) throws -> Bool {
        guard case .bool(let b) = value else {
            throw ArcaError.invalidCbor("\(what) must be a boolean")
        }
        return b
    }

    private static func validateDefinitionKeyShape(_ value: Value, what: String) throws {
        let map = try expectTextMap(value, what: what)
        try expectExactKeys(map, expected: ["schema_version", "type_id"], what: what)
        guard let typeVal = map["type_id"], let verVal = map["schema_version"] else {
            throw ArcaError.invalidCbor("\(what) missing required keys")
        }
        try validateTypeId(try expectText(typeVal, what: "\(what).type_id"))
        let ver = try expectUInt64(verVal, what: "\(what).schema_version")
        guard (1...UInt64(UInt32.max)).contains(ver) else {
            throw ArcaError.invalidCbor("\(what).schema_version must be 1 to 4294967295")
        }
    }

    private static func validateValueSchemaShape(_ value: Value, depth: Int, what: String) throws {
        guard depth <= maxManifestSchemaDepth else {
            throw ArcaError.invalidCbor("\(what) exceeds maximum schema depth")
        }
        let map = try expectTextMap(value, what: what)
        guard let rawKind = map["type"] else {
            throw ArcaError.invalidCbor("\(what) missing type")
        }
        let kind = try expectText(rawKind, what: "\(what).type")
        let required: Set<String>
        let optional: Set<String>
        switch kind {
        case "null", "bool", "any":
            required = []
            optional = []
        case "int":
            required = []
            optional = ["min", "max"]
        case "text":
            required = []
            optional = ["max_bytes", "enum", "format"]
        case "bytes":
            required = []
            optional = ["exact_size", "max_bytes"]
        case "array":
            required = ["items"]
            optional = ["max_items"]
        case "record":
            required = ["fields"]
            optional = ["open"]
        case "one_of":
            required = ["options"]
            optional = []
        default:
            throw ArcaError.invalidCbor("\(what) has unknown schema type \(kind)")
        }
        let allowed = required.union(optional).union(["type"])
        for k in map.keys where !allowed.contains(k) {
            throw ArcaError.invalidCbor("\(what) has unexpected value-schema key \(k)")
        }
        for req in required where map[req] == nil {
            throw ArcaError.invalidCbor("\(what) lacks required key \(req)")
        }
        func checkBound(_ key: String) throws {
            if let raw = map[key] {
                let v = try expectUInt64(raw, what: "\(what).\(key)")
                guard v <= maxManifestValueBound else {
                    throw ArcaError.invalidCbor("\(what).\(key) exceeds 65536")
                }
            }
        }
        switch kind {
        case "int":
            for k in ["min", "max"] {
                if let raw = map[k] {
                    switch raw {
                    case .uint(let u):
                        guard u <= UInt64(Int64.max) else {
                            throw ArcaError.invalidCbor("\(what).\(k) overflows int64")
                        }
                    case .negInt:
                        break
                    default:
                        throw ArcaError.invalidCbor("\(what).\(k) must be a 64-bit signed integer")
                    }
                }
            }
        case "text":
            try checkBound("max_bytes")
            if let rawEnum = map["enum"] {
                let items = try expectArray(rawEnum, count: nil, what: "\(what).enum")
                guard !items.isEmpty else {
                    throw ArcaError.invalidCbor("\(what).enum must be non-empty")
                }
                for (i, item) in items.enumerated() {
                    _ = try expectText(item, what: "\(what).enum[\(i)]")
                }
            }
            if let rawFmt = map["format"] {
                let fmt = try expectText(rawFmt, what: "\(what).format")
                guard manifestTextFormats.contains(fmt) else {
                    throw ArcaError.invalidCbor("\(what).format is unknown")
                }
            }
        case "bytes":
            if let rawExact = map["exact_size"] {
                _ = try expectUInt64(rawExact, what: "\(what).exact_size")
            }
            try checkBound("max_bytes")
        case "array":
            guard let itemsVal = map["items"] else {
                throw ArcaError.invalidCbor("\(what).items missing")
            }
            try validateValueSchemaShape(itemsVal, depth: depth + 1, what: "\(what).items")
            try checkBound("max_items")
        case "record":
            guard let fieldsVal = map["fields"] else {
                throw ArcaError.invalidCbor("\(what).fields missing")
            }
            let fieldsMap = try expectTextMap(fieldsVal, what: "\(what).fields")
            for (fk, fv) in fieldsMap {
                let fmap = try expectTextMap(fv, what: "\(what).fields.\(fk)")
                try expectExactKeys(fmap, expected: ["optional", "schema"], what: "\(what).fields.\(fk)")
                guard let optVal = fmap["optional"], let schemaVal = fmap["schema"] else {
                    throw ArcaError.invalidCbor("\(what).fields.\(fk) missing keys")
                }
                _ = try expectBool(optVal, what: "\(what).fields.\(fk).optional")
                try validateValueSchemaShape(schemaVal, depth: depth + 1, what: "\(what).fields.\(fk).schema")
            }
            if let openVal = map["open"] {
                guard try expectBool(openVal, what: "\(what).open") == true else {
                    throw ArcaError.invalidCbor("\(what).open must be true when present")
                }
            }
        case "one_of":
            guard let optsVal = map["options"] else {
                throw ArcaError.invalidCbor("\(what).options missing")
            }
            let opts = try expectArray(optsVal, count: nil, what: "\(what).options")
            guard opts.count >= 2 else {
                throw ArcaError.invalidCbor("\(what).options requires at least 2 schemas")
            }
            for (i, opt) in opts.enumerated() {
                try validateValueSchemaShape(opt, depth: depth + 1, what: "\(what).options[\(i)]")
            }
        default:
            break
        }
    }

    private static func validateKeySchemaShape(_ value: Value, what: String) throws {
        let map = try expectTextMap(value, what: what)
        try expectExactKeys(map, expected: ["max_bytes", "type"], what: what)
        guard let typeVal = map["type"], let maxVal = map["max_bytes"] else {
            throw ArcaError.invalidCbor("\(what) missing keys")
        }
        guard try expectText(typeVal, what: "\(what).type") == "text" else {
            throw ArcaError.invalidCbor("\(what).type must equal \"text\"")
        }
        let maxBytes = try expectUInt64(maxVal, what: "\(what).max_bytes")
        guard maxBytes <= maxManifestKeyBound else {
            throw ArcaError.invalidCbor("\(what).max_bytes must be <= 512")
        }
    }

    private static func validateComponentFieldShape(_ value: Value, what: String) throws {
        let map = try expectTextMap(value, what: what)
        guard let rawKind = map["kind"] else {
            throw ArcaError.invalidCbor("\(what).kind missing")
        }
        let kind = try expectText(rawKind, what: "\(what).kind")
        switch kind {
        case "owned_resource":
            try expectExactKeys(
                map,
                expected: ["kind", "primitive", "required", "state_class", "text_policy"],
                what: what
            )
            guard try expectText(map["state_class"]!, what: "\(what).state_class") == "replicated",
                  try expectText(map["primitive"]!, what: "\(what).primitive") == "RText" else {
                throw ArcaError.invalidCbor("\(what) has invalid owned_resource shape")
            }
            _ = try expectBool(map["required"]!, what: "\(what).required")
            let policy = try expectText(map["text_policy"]!, what: "\(what).text_policy")
            guard policy == "rich" || policy == "plain" else {
                throw ArcaError.invalidCbor("\(what).text_policy must be rich or plain")
            }
        case "profile_state":
            try expectExactKeys(
                map,
                expected: ["immutable", "kind", "required", "state_class", "value_schema"],
                what: what
            )
            guard try expectText(map["state_class"]!, what: "\(what).state_class") == "replicated" else {
                throw ArcaError.invalidCbor("\(what).state_class must be replicated")
            }
            _ = try expectBool(map["required"]!, what: "\(what).required")
            _ = try expectBool(map["immutable"]!, what: "\(what).immutable")
            try validateValueSchemaShape(map["value_schema"]!, depth: 1, what: "\(what).value_schema")
        case "profile_map":
            try expectExactKeys(
                map,
                expected: ["key_schema", "kind", "required", "state_class", "value_schema"],
                what: what
            )
            guard try expectText(map["state_class"]!, what: "\(what).state_class") == "replicated",
                  try expectBool(map["required"]!, what: "\(what).required") == false else {
                throw ArcaError.invalidCbor("\(what) has invalid profile_map shape")
            }
            try validateKeySchemaShape(map["key_schema"]!, what: "\(what).key_schema")
            try validateValueSchemaShape(map["value_schema"]!, depth: 1, what: "\(what).value_schema")
        case "reference":
            try expectExactKeys(
                map,
                expected: [
                    "immutable",
                    "integrity",
                    "kind",
                    "required",
                    "scope_policy",
                    "state_class",
                    "target_definitions",
                ],
                what: what
            )
            guard try expectText(map["state_class"]!, what: "\(what).state_class") == "replicated" else {
                throw ArcaError.invalidCbor("\(what).state_class must be replicated")
            }
            _ = try expectBool(map["required"]!, what: "\(what).required")
            _ = try expectBool(map["immutable"]!, what: "\(what).immutable")
            let integrity = try expectText(map["integrity"]!, what: "\(what).integrity")
            guard integrity == "strong_local" || integrity == "soft_loadable" else {
                throw ArcaError.invalidCbor("\(what).integrity is invalid")
            }
            let scopePolicy = try expectText(map["scope_policy"]!, what: "\(what).scope_policy")
            guard scopePolicy == "same_scope" || scopePolicy == "same_document" else {
                throw ArcaError.invalidCbor("\(what).scope_policy is invalid")
            }
            let targets = try expectArray(map["target_definitions"]!, count: nil, what: "\(what).target_definitions")
            guard !targets.isEmpty else {
                throw ArcaError.invalidCbor("\(what).target_definitions must be non-empty")
            }
            for (i, target) in targets.enumerated() {
                try validateDefinitionKeyShape(target, what: "\(what).target_definitions[\(i)]")
            }
        case "local":
            try expectExactKeys(map, expected: ["kind", "required", "state_class"], what: what)
            _ = try expectBool(map["required"]!, what: "\(what).required")
            let sc = try expectText(map["state_class"]!, what: "\(what).state_class")
            guard sc == "derived" || sc == "user_scoped" || sc == "presence" else {
                throw ArcaError.invalidCbor("\(what).state_class is invalid")
            }
        default:
            throw ArcaError.invalidCbor("\(what).kind is unknown")
        }
    }

    private static func validateComponentDefinitionV1Shape(_ value: Value, what: String) throws {
        let map = try expectTextMap(value, what: what)
        for req in manifestRequiredKeys where map[req] == nil {
            throw ArcaError.invalidCbor("\(what) missing required key \(req)")
        }
        for k in map.keys where k != "root_placeable" && !manifestRequiredKeys.contains(k) {
            throw ArcaError.invalidCbor("\(what) has unknown key \(k)")
        }
        guard try expectUInt64(map["manifest_format"]!, what: "\(what).manifest_format") == 1 else {
            throw ArcaError.invalidCbor("\(what).manifest_format must equal 1")
        }
        try validateTypeId(try expectText(map["type_id"]!, what: "\(what).type_id"))
        let sv = try expectUInt64(map["schema_version"]!, what: "\(what).schema_version")
        guard (1...UInt64(UInt32.max)).contains(sv) else {
            throw ArcaError.invalidCbor("\(what).schema_version must be 1 to 4294967295")
        }
        try validateTypeId(try expectText(map["state_profile"]!, what: "\(what).state_profile"))

        let fieldsMap = try expectTextMap(map["fields"]!, what: "\(what).fields")
        for (fname, fval) in fieldsMap {
            try validateFieldName(fname)
            try validateComponentFieldShape(fval, what: "\(what).fields.\(fname)")
        }

        let slotsMap = try expectTextMap(map["slots"]!, what: "\(what).slots")
        for (sname, sval) in slotsMap {
            try validateFieldName(sname)
            let smap = try expectTextMap(sval, what: "\(what).slots.\(sname)")
            let hasFamily = smap["slot_family"] != nil
            try expectExactKeys(
                smap,
                expected: hasFamily
                    ? ["allowed_definitions", "max", "min", "slot_family"]
                    : ["allowed_definitions", "max", "min"],
                what: "\(what).slots.\(sname)"
            )
            let allowed = try expectArray(
                smap["allowed_definitions"]!,
                count: nil,
                what: "\(what).slots.\(sname).allowed_definitions"
            )
            guard !allowed.isEmpty else {
                throw ArcaError.invalidCbor("\(what).slots.\(sname).allowed_definitions must be non-empty")
            }
            for (i, adef) in allowed.enumerated() {
                try validateDefinitionKeyShape(adef, what: "\(what).slots.\(sname).allowed_definitions[\(i)]")
            }
            _ = try expectUInt64(smap["min"]!, what: "\(what).slots.\(sname).min")
            if case .null = smap["max"]! {
                // unbounded
            } else {
                _ = try expectUInt64(smap["max"]!, what: "\(what).slots.\(sname).max")
            }
            if hasFamily {
                let fmap = try expectTextMap(smap["slot_family"]!, what: "\(what).slots.\(sname).slot_family")
                try expectExactKeys(
                    fmap,
                    expected: ["key_definition", "key_slot", "prefix"],
                    what: "\(what).slots.\(sname).slot_family"
                )
                guard try expectText(fmap["prefix"]!, what: "\(what).slot_family.prefix") == "cell" else {
                    throw ArcaError.invalidCbor("\(what).slot_family.prefix must equal \"cell\"")
                }
                try validateFieldName(try expectText(fmap["key_slot"]!, what: "\(what).slot_family.key_slot"))
                try validateDefinitionKeyShape(fmap["key_definition"]!, what: "\(what).slot_family.key_definition")
            }
        }

        let commands = try expectArray(map["commands"]!, count: nil, what: "\(what).commands")
        for (i, cmd) in commands.enumerated() {
            let cmap = try expectTextMap(cmd, what: "\(what).commands[\(i)]")
            try expectExactKeys(
                cmap,
                expected: ["atomic", "name", "runtime_command"],
                what: "\(what).commands[\(i)]"
            )
            try validateFieldName(try expectText(cmap["name"]!, what: "\(what).commands[\(i)].name"))
            _ = try expectText(cmap["runtime_command"]!, what: "\(what).commands[\(i)].runtime_command")
            guard try expectBool(cmap["atomic"]!, what: "\(what).commands[\(i)].atomic") == true else {
                throw ArcaError.invalidCbor("\(what).commands[\(i)].atomic must equal true")
            }
        }

        let anchors = try expectArray(map["anchors"]!, count: nil, what: "\(what).anchors")
        for (i, anc) in anchors.enumerated() {
            let ancStr = try expectText(anc, what: "\(what).anchors[\(i)]")
            guard ancStr == "text_point" || ancStr == "text_range" else {
                throw ArcaError.invalidCbor("\(what).anchors[\(i)] is invalid")
            }
        }

        let caps = try expectArray(map["capabilities"]!, count: nil, what: "\(what).capabilities")
        for (i, cap) in caps.enumerated() {
            _ = try expectText(cap, what: "\(what).capabilities[\(i)]")
        }

        guard try expectText(map["migration_policy"]!, what: "\(what).migration_policy") == "explicit_only" else {
            throw ArcaError.invalidCbor("\(what).migration_policy must equal \"explicit_only\"")
        }
        if let rp = map["root_placeable"] {
            _ = try expectBool(rp, what: "\(what).root_placeable")
        }
    }

    private static func validateTypeId(_ typeId: String) throws {
        guard (1...maxTypeIdBytes).contains(typeId.utf8.count) else {
            throw ArcaError.invalidCbor("type-id must be 1 to \(maxTypeIdBytes) bytes")
        }
    }

    private static func validateFieldName(_ name: String) throws {
        guard (1...maxFieldNameBytes).contains(name.utf8.count) else {
            throw ArcaError.invalidCbor("field-name must be 1 to \(maxFieldNameBytes) bytes")
        }
    }

    private static func validateMark(key: String, value: Value?) throws {
        let keyByteCount = key.utf8.count
        guard (1...maxMarkKeyBytes).contains(keyByteCount) else {
            throw ArcaError.invalidCbor("InvalidRange: invalid mark key length")
        }
        let isFlag = flagMarkKeys.contains(key)
        let asciiMax = asciiMarkMaxBytes[key]
        let isLink = key == "core.link"

        guard isFlag || asciiMax != nil || isLink else {
            throw ArcaError.invalidCbor("InvalidRange: mark key outside catalog or deferred: \(key)")
        }
        guard let value else {
            return
        }
        guard ArcaCborCodec.encodeValue(value).count <= maxMarkValueBytes else {
            throw ArcaError.invalidCbor("InvalidRange: mark value exceeds 16 KiB canonical CBOR limit")
        }
        if isFlag {
            guard case .bool(true) = value else {
                throw ArcaError.invalidCbor("InvalidRange: flag mark \(key) requires boolean true")
            }
            return
        }
        if let asciiMax {
            guard case .text(let str) = value else {
                throw ArcaError.invalidCbor("InvalidRange: mark \(key) requires ASCII text")
            }
            let bytes = Array(str.utf8)
            guard (1...asciiMax).contains(bytes.count),
                  bytes.allSatisfy({ $0 >= 0x20 && $0 <= 0x7e }) else {
                throw ArcaError.invalidCbor("InvalidRange: mark \(key) value violates ASCII text bounds")
            }
            return
        }

        // core.link
        guard case .map(let entries) = value else {
            throw ArcaError.invalidCbor("InvalidRange: core.link value must be a map")
        }
        var hasUrl = false
        var hasTarget = false
        for (mk, mv) in entries {
            guard case .text(let kStr) = mk, case .text(let vStr) = mv else {
                throw ArcaError.invalidCbor("InvalidRange: core.link entries must have text keys and text values")
            }
            let len = vStr.utf8.count
            switch kStr {
            case "url":
                guard !hasUrl, (1...maxLinkUrlBytes).contains(len) else {
                    throw ArcaError.invalidCbor("InvalidRange: invalid core.link url")
                }
                hasUrl = true
            case "target":
                guard !hasTarget, (1...maxLinkTargetBytes).contains(len) else {
                    throw ArcaError.invalidCbor("InvalidRange: invalid core.link target")
                }
                hasTarget = true
            default:
                throw ArcaError.invalidCbor("InvalidRange: unknown core.link key \(kStr)")
            }
        }
        guard hasUrl else {
            throw ArcaError.invalidCbor("InvalidRange: core.link requires url")
        }
    }

    // MARK: - Step & Item CBOR Helpers

    private static func canonicalMarkValue(_ value: ArcaMarkValue) throws -> Value {
        try ArcaCborCodec.decodeRoot(ArcaCborCodec.encodeMarkValue(value))
    }

    private static func rawMarkValue(_ value: Value) -> ArcaMarkValue {
        .rawCanonicalCbor(ArcaCborCodec.encodeValue(value))
    }

    private static func metadataValueToCbor(_ value: ArcaMetadataValue) -> Value {
        switch value {
        case .text(let s):
            return .text(s)
        case .bytes(let b):
            return .bytes(Data(b))
        }
    }

    private static func metadataValueFromCbor(_ value: Value, what: String) throws -> ArcaMetadataValue {
        switch value {
        case .text(let s):
            return .text(s)
        case .bytes(let b):
            return .bytes(Data(b))
        default:
            throw ArcaError.invalidCbor("\(what) must be text or byte string")
        }
    }

    private static func idRefToCbor(_ ref: ArcaReapplyIdRef) -> Value {
        switch ref {
        case .concrete(let id):
            return .array([.uint(0), .bytes(id.data)])
        case .created(let stepIndex, let slot):
            return .array([.uint(1), .uint(UInt64(stepIndex)), .uint(UInt64(slot))])
        }
    }

    private static func idRefFromCbor(_ value: Value) throws -> ArcaReapplyIdRef {
        let items = try expectArray(value, count: nil, what: "reapply-id-ref")
        guard let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("invalid reapply-id-ref")
        }
        switch (tag, items.count) {
        case (0, 2):
            return .concrete(try expectId16(items[1], what: "reapply-id16"))
        case (1, 3):
            return .created(
                stepIndex: try expectUInt32(items[1], what: "reapply-step-index"),
                slot: try expectUInt32(items[2], what: "reapply-slot")
            )
        default:
            throw ArcaError.invalidCbor("invalid reapply-id-ref")
        }
    }

    private static func blockRefToCbor(_ ref: ArcaReapplyBlockRef) -> Value {
        switch ref {
        case .start:
            return .array([.uint(0)])
        case .end:
            return .array([.uint(1)])
        case .component(let idRef):
            return .array([.uint(2), idRefToCbor(idRef)])
        }
    }

    private static func blockRefFromCbor(_ value: Value) throws -> ArcaReapplyBlockRef {
        let items = try expectArray(value, count: nil, what: "reapply-block-ref")
        guard let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("invalid reapply-block-ref")
        }
        switch (tag, items.count) {
        case (0, 1):
            return .start
        case (1, 1):
            return .end
        case (2, 2):
            return .component(try idRefFromCbor(items[1]))
        default:
            throw ArcaError.invalidCbor("invalid reapply-block-ref")
        }
    }

    private static func placementTargetToCbor(_ target: ArcaReapplyPlacementTarget) -> Value {
        switch target {
        case .scopeRoot:
            return .array([.uint(0)])
        case .slot(let parent, let slot):
            return .array([.uint(1), idRefToCbor(parent), .text(slot)])
        case .cellSlot(let parent, let key):
            return .array([.uint(2), idRefToCbor(parent), .text("cell"), idRefToCbor(key)])
        }
    }

    private static func placementTargetFromCbor(_ value: Value) throws -> ArcaReapplyPlacementTarget {
        let items = try expectArray(value, count: nil, what: "reapply-placement-target")
        guard let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("invalid reapply-placement-target")
        }
        switch (tag, items.count) {
        case (0, 1):
            return .scopeRoot
        case (1, 3):
            let parent = try idRefFromCbor(items[1])
            let slot = try expectText(items[2], what: "reapply-slot-name")
            guard !slot.isEmpty else {
                throw ArcaError.invalidCbor("InvalidRange: reapply-slot-name must not be empty")
            }
            return .slot(parent: parent, slot: slot)
        case (2, 4):
            let parent = try idRefFromCbor(items[1])
            let prefix = try expectText(items[2], what: "reapply-cell-prefix")
            guard prefix == "cell" else {
                throw ArcaError.invalidCbor("reapply cell slot prefix must equal \"cell\"")
            }
            let key = try idRefFromCbor(items[3])
            return .cellSlot(parent: parent, key: key)
        default:
            throw ArcaError.invalidCbor("invalid reapply-placement-target")
        }
    }

    private static func fieldKeyToCbor(_ key: ArcaReapplyFieldKey) -> Value {
        switch key {
        case .none:
            return .array([.uint(0)])
        case .literal(let s):
            return .array([.uint(1), .text(s)])
        case .column(let col):
            return .array([.uint(2), idRefToCbor(col)])
        }
    }

    private static func fieldKeyFromCbor(_ value: Value) throws -> ArcaReapplyFieldKey {
        let items = try expectArray(value, count: nil, what: "reapply-field-key")
        guard let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("invalid reapply-field-key")
        }
        switch (tag, items.count) {
        case (0, 1):
            return .none
        case (1, 2):
            return .literal(try expectText(items[1], what: "reapply-field-key-text"))
        case (2, 2):
            return .column(try idRefFromCbor(items[1]))
        default:
            throw ArcaError.invalidCbor("invalid reapply-field-key")
        }
    }

    private static func textPosToCbor(_ pos: ArcaReapplyTextPos) -> Value {
        switch pos {
        case .scalar(let idx):
            return .array([.uint(0), .uint(idx)])
        case .seedAnchor(let intraGapOffset, let anchorBytes):
            return .array([.uint(1), .uint(intraGapOffset), .bytes(Data(anchorBytes))])
        }
    }

    private static func textPosFromCbor(_ value: Value) throws -> ArcaReapplyTextPos {
        let items = try expectArray(value, count: nil, what: "reapply-text-pos")
        guard let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("invalid reapply-text-pos")
        }
        switch (tag, items.count) {
        case (0, 2):
            return .scalar(try expectUInt64(items[1], what: "scalar-index"))
        case (1, 3):
            let intraGapOffset = try expectUInt64(items[1], what: "intra-gap-offset")
            let anchorBytes = try expectBytes(items[2], what: "anchor-cbor")
            return .seedAnchor(intraGapOffset: intraGapOffset, anchorBytes: anchorBytes)
        default:
            throw ArcaError.invalidCbor("invalid reapply-text-pos")
        }
    }

    private static func textSpanToCbor(_ span: ArcaReapplyTextSpan) -> Value {
        .array([textPosToCbor(span.start), textPosToCbor(span.end)])
    }

    private static func textSpanFromCbor(_ value: Value) throws -> ArcaReapplyTextSpan {
        let items = try expectArray(value, count: 2, what: "reapply-text-span")
        return ArcaReapplyTextSpan(
            start: try textPosFromCbor(items[0]),
            end: try textPosFromCbor(items[1])
        )
    }

    private static func boundaryModeFromCbor(_ value: Value) throws -> ArcaMarkBoundaryMode {
        let code = try expectUInt64(value, what: "mark-boundary-mode")
        guard code <= 2, let mode = ArcaMarkBoundaryMode(rawValue: UInt32(code)) else {
            throw ArcaError.invalidCbor("mark-boundary-mode must be 0, 1, or 2")
        }
        return mode
    }

    private static func stepToCbor(_ step: ArcaReapplyStep) throws -> Value {
        func env(_ tag: UInt64, _ payload: [Value]) -> Value {
            .array([.uint(tag), .array(payload)])
        }

        switch step {
        case .insertText(let text, let pos, let content):
            return env(1, [idRefToCbor(text), textPosToCbor(pos), .text(content)])
        case .deleteText(let text, let span):
            return env(2, [idRefToCbor(text), textSpanToCbor(span)])
        case .setMark(let text, let span, let key, let value, let boundary):
            return env(3, [
                idRefToCbor(text),
                textSpanToCbor(span),
                .text(key),
                try canonicalMarkValue(value),
                .uint(UInt64(boundary.rawValue)),
            ])
        case .clearMark(let text, let span, let key, let boundary):
            return env(4, [
                idRefToCbor(text),
                textSpanToCbor(span),
                .text(key),
                .uint(UInt64(boundary.rawValue)),
            ])
        case .createComment(let text, let span, let body, let createdBy, let quotedContext):
            return env(5, [
                idRefToCbor(text),
                textSpanToCbor(span),
                .text(body),
                metadataValueToCbor(createdBy),
                quotedContext.map(Value.text) ?? .null,
            ])
        case .createComponent(let definition, let initialFields, let references):
            return env(6, [
                .array([
                    .text(definition.typeId),
                    .uint(UInt64(definition.schemaVersion)),
                    .bytes(definition.definitionHash.data),
                ]),
                .map(try initialFields.map { (Value.text($0.0), try canonicalMarkValue($0.1)) }),
                .map(references.map { (name, ref) in
                    (
                        Value.text(name),
                        Value.array([.bytes(ref.targetScope.data), idRefToCbor(ref.targetComponent)])
                    )
                }),
            ])
        case .setField(let component, let field, let key, let value):
            let markVal: Value
            switch value {
            case .clear:
                markVal = .array([.uint(0)])
            case .set(let inner):
                markVal = .array([.uint(1), try canonicalMarkValue(inner)])
            }
            return env(7, [
                idRefToCbor(component),
                .text(field),
                fieldKeyToCbor(key),
                markVal,
            ])
        case .appendRegistryDefinitions(let definitions):
            return env(8, [.array(try definitions.map { try canonicalMarkValue($0) })])
        case .attachComponent(let component, let target, let before, let after):
            return env(9, [
                idRefToCbor(component),
                placementTargetToCbor(target),
                blockRefToCbor(before),
                blockRefToCbor(after),
            ])
        case .moveComponent(let component, let target, let before, let after):
            return env(10, [
                idRefToCbor(component),
                placementTargetToCbor(target),
                blockRefToCbor(before),
                blockRefToCbor(after),
            ])
        case .detachComponent(let component):
            return env(11, [idRefToCbor(component)])
        case .tombstoneComponent(let component):
            return env(12, [idRefToCbor(component)])
        case .restoreComponent(let component, let target, let before, let after):
            return env(13, [
                idRefToCbor(component),
                placementTargetToCbor(target),
                blockRefToCbor(before),
                blockRefToCbor(after),
            ])
        case .createRootText:
            return env(15, [])
        case .insertInline(let text, let pos, let inlineKind, let value):
            return env(16, [
                idRefToCbor(text),
                textPosToCbor(pos),
                .text(inlineKind.rawValue),
                try canonicalMarkValue(value),
            ])
        case .appendComment(let comment, let body, let author):
            return env(17, [
                idRefToCbor(comment),
                .text(body),
                metadataValueToCbor(author),
            ])
        case .setCommentStatus(let comment, let status):
            return env(18, [idRefToCbor(comment), .uint(status.rawValue)])
        }
    }

    private static func stepFromCbor(_ value: Value) throws -> ArcaReapplyStep {
        let outer = try expectArray(value, count: 2, what: "reapply-step")
        let tag = try expectUInt64(outer[0], what: "reapply-step-tag")
        let payloadVal = outer[1]

        switch tag {
        case 1:
            let p = try expectArray(payloadVal, count: 3, what: "reapply-insert-text")
            return .insertText(
                text: try idRefFromCbor(p[0]),
                pos: try textPosFromCbor(p[1]),
                content: try expectText(p[2], what: "insert-content")
            )
        case 2:
            let p = try expectArray(payloadVal, count: 2, what: "reapply-delete-text")
            return .deleteText(
                text: try idRefFromCbor(p[0]),
                span: try textSpanFromCbor(p[1])
            )
        case 3:
            let p = try expectArray(payloadVal, count: 5, what: "reapply-set-mark")
            return .setMark(
                text: try idRefFromCbor(p[0]),
                span: try textSpanFromCbor(p[1]),
                key: try expectText(p[2], what: "mark-key"),
                value: rawMarkValue(p[3]),
                boundary: try boundaryModeFromCbor(p[4])
            )
        case 4:
            let p = try expectArray(payloadVal, count: 4, what: "reapply-clear-mark")
            return .clearMark(
                text: try idRefFromCbor(p[0]),
                span: try textSpanFromCbor(p[1]),
                key: try expectText(p[2], what: "mark-key"),
                boundary: try boundaryModeFromCbor(p[3])
            )
        case 5:
            let p = try expectArray(payloadVal, count: 5, what: "reapply-create-comment")
            let quoted: String?
            if case .null = p[4] {
                quoted = nil
            } else {
                quoted = try expectText(p[4], what: "quoted-context")
            }
            return .createComment(
                text: try idRefFromCbor(p[0]),
                span: try textSpanFromCbor(p[1]),
                body: try expectText(p[2], what: "comment-body"),
                createdBy: try metadataValueFromCbor(p[3], what: "created-by"),
                quotedContext: quoted
            )
        case 6:
            let p = try expectArray(payloadVal, count: 3, what: "reapply-create-component")
            let defItems = try expectArray(p[0], count: 3, what: "pinned-definition-key")
            let typeId = try expectText(defItems[0], what: "type-id")
            try validateTypeId(typeId)
            let schemaVersion = try expectUInt32(defItems[1], what: "component-schema-version")
            guard schemaVersion >= 1 else {
                throw ArcaError.invalidCbor("component-schema-version must be 1 to 4294967295")
            }
            let defHash = try expectId32(defItems[2], what: "definition-hash")
            guard case .map(let fieldEntries) = p[1], case .map(let refEntries) = p[2] else {
                throw ArcaError.invalidCbor("initial-fields and references must be maps")
            }
            let initialFields: [(String, ArcaMarkValue)] = try fieldEntries.map { (k, v) in
                let name = try expectText(k, what: "field-name")
                try validateFieldName(name)
                return (name, rawMarkValue(v))
            }
            let references: [(String, ArcaReapplyReference)] = try refEntries.map { (k, v) in
                let name = try expectText(k, what: "reference-name")
                try validateFieldName(name)
                let pair = try expectArray(v, count: 2, what: "reapply-reference")
                return (
                    name,
                    ArcaReapplyReference(
                        targetScope: try expectId16(pair[0], what: "target-scope"),
                        targetComponent: try idRefFromCbor(pair[1])
                    )
                )
            }
            return .createComponent(
                definition: ArcaPinnedDefinitionKey(
                    typeId: typeId,
                    schemaVersion: schemaVersion,
                    definitionHash: defHash
                ),
                initialFields: initialFields,
                references: references
            )
        case 7:
            let p = try expectArray(payloadVal, count: 4, what: "reapply-set-field")
            let component = try idRefFromCbor(p[0])
            let field = try expectText(p[1], what: "field-name")
            try validateFieldName(field)
            let key = try fieldKeyFromCbor(p[2])
            let mv = try expectArray(p[3], count: nil, what: "mark-value")
            let fieldVal: ArcaFieldValue
            if mv.count == 1, case .uint(0) = mv[0] {
                fieldVal = .clear
            } else if mv.count == 2, case .uint(1) = mv[0] {
                fieldVal = .set(rawMarkValue(mv[1]))
            } else {
                throw ArcaError.invalidCbor("invalid mark-value in reapply-set-field")
            }
            return .setField(component: component, field: field, key: key, value: fieldVal)
        case 8:
            let p = try expectArray(payloadVal, count: 1, what: "reapply-append-registry-definitions")
            let defs = try expectArray(p[0], count: nil, what: "registry-definitions")
            guard !defs.isEmpty else {
                throw ArcaError.invalidCbor("reapply registry-append requires at least one definition")
            }
            for (dIdx, d) in defs.enumerated() {
                try validateComponentDefinitionV1Shape(d, what: "definitions[\(dIdx)]")
            }
            return .appendRegistryDefinitions(definitions: defs.map(rawMarkValue))
        case 9, 10, 13:
            let p = try expectArray(payloadVal, count: 4, what: "reapply-placement")
            let comp = try idRefFromCbor(p[0])
            let target = try placementTargetFromCbor(p[1])
            let before = try blockRefFromCbor(p[2])
            let after = try blockRefFromCbor(p[3])
            if tag == 9 {
                return .attachComponent(component: comp, target: target, before: before, after: after)
            } else if tag == 10 {
                return .moveComponent(component: comp, target: target, before: before, after: after)
            } else {
                return .restoreComponent(component: comp, target: target, before: before, after: after)
            }
        case 11:
            let p = try expectArray(payloadVal, count: 1, what: "reapply-placement")
            return .detachComponent(component: try idRefFromCbor(p[0]))
        case 12:
            let p = try expectArray(payloadVal, count: 1, what: "reapply-placement")
            return .tombstoneComponent(component: try idRefFromCbor(p[0]))
        case 15:
            _ = try expectArray(payloadVal, count: 0, what: "reapply-create-root-text")
            return .createRootText
        case 16:
            let p = try expectArray(payloadVal, count: 4, what: "reapply-insert-inline")
            let text = try idRefFromCbor(p[0])
            let pos = try textPosFromCbor(p[1])
            let rawKind = try expectText(p[2], what: "inline-kind")
            guard let inlineKind = ArcaInlineKind(rawValue: rawKind) else {
                throw ArcaError.invalidCbor("InvalidRange: \(rawKind) is not a supported inline kind")
            }
            try ArcaHostCommandCodec.validateInlineValue(inlineKind, p[3])
            return .insertInline(text: text, pos: pos, inlineKind: inlineKind, value: rawMarkValue(p[3]))
        case 17:
            let p = try expectArray(payloadVal, count: 3, what: "reapply-append-comment")
            return .appendComment(
                comment: try idRefFromCbor(p[0]),
                body: try expectText(p[1], what: "comment-body"),
                author: try metadataValueFromCbor(p[2], what: "author")
            )
        case 18:
            let p = try expectArray(payloadVal, count: 2, what: "reapply-set-comment-status")
            let rawStatus = try expectUInt64(p[1], what: "comment-status")
            guard let status = ArcaCommentStatus(rawValue: rawStatus) else {
                throw ArcaError.invalidCbor("comment-status must be 0 or 1")
            }
            return .setCommentStatus(comment: try idRefFromCbor(p[0]), status: status)
        default:
            throw ArcaError.invalidCbor("unknown reapply-step tag \(tag)")
        }
    }

    private static func skippedItemToCbor(_ item: ArcaReapplySkippedItem) -> Value {
        .array([
            .uint(UInt64(item.sourceIndex)),
            item.operationIndex.map { Value.uint(UInt64($0)) } ?? .null,
            .uint(item.reason.rawValue),
            .text(item.detail),
        ])
    }

    private static func skippedItemFromCbor(_ value: Value) throws -> ArcaReapplySkippedItem {
        let items = try expectArray(value, count: 4, what: "reapply-skipped-item")
        let sourceIndex = try expectUInt32(items[0], what: "source-index")
        let opIndex: UInt32?
        if case .null = items[1] {
            opIndex = nil
        } else {
            opIndex = try expectUInt32(items[1], what: "operation-index")
        }
        let rawReason = try expectUInt64(items[2], what: "reapply-skip-reason")
        guard let reason = ArcaReapplySkipReason(rawValue: rawReason) else {
            throw ArcaError.invalidCbor("invalid reapply-skip-reason \(rawReason)")
        }
        let detail = try expectText(items[3], what: "skip-detail")
        return ArcaReapplySkippedItem(
            sourceIndex: sourceIndex,
            operationIndex: opIndex,
            reason: reason,
            detail: detail
        )
    }

    // MARK: - Primitive Expects

    private static func expectArray(_ value: Value, count: Int?, what: String) throws -> [Value] {
        guard case .array(let items) = value, count == nil || items.count == count else {
            let suffix = count.map { " of \($0) elements" } ?? ""
            throw ArcaError.invalidCbor("\(what) must be an array\(suffix)")
        }
        return items
    }

    private static func expectUInt64(_ value: Value, what: String) throws -> UInt64 {
        guard case .uint(let u) = value else {
            throw ArcaError.invalidCbor("\(what) must be an unsigned integer")
        }
        return u
    }

    private static func expectUInt32(_ value: Value, what: String) throws -> UInt32 {
        let raw = try expectUInt64(value, what: what)
        guard let narrowed = UInt32(exactly: raw) else {
            throw ArcaError.invalidCbor("InvalidRange: \(what) exceeds uint32")
        }
        return narrowed
    }

    private static func expectText(_ value: Value, what: String) throws -> String {
        guard case .text(let s) = value else {
            throw ArcaError.invalidCbor("\(what) must be text")
        }
        return s
    }

    private static func expectBytes(_ value: Value, what: String) throws -> Data {
        guard case .bytes(let b) = value else {
            throw ArcaError.invalidCbor("\(what) must be a byte string")
        }
        return Data(b)
    }

    private static func expectId16(_ value: Value, what: String) throws -> ArcaId {
        guard case .bytes(let b) = value, b.count == 16 else {
            throw ArcaError.invalidCbor("\(what) must be a 16-byte string")
        }
        return try ArcaId(data: Data(b))
    }

    private static func expectId32(_ value: Value, what: String) throws -> ArcaStateHash {
        guard case .bytes(let b) = value, b.count == 32 else {
            throw ArcaError.invalidCbor("\(what) must be a 32-byte string")
        }
        return try ArcaStateHash(data: Data(b))
    }
}
