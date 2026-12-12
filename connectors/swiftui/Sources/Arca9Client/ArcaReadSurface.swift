import CryptoKit
import Foundation

// The read surface (roadmap step 2, RM6): the closed grammar of the read queries that the C ABI
// accepts as canonical CBOR (`read-query` in schemas/wire-protocol.cddl), and the views that it
// returns. The codec is pure: it builds query bytes and reads view bytes, and it never calls the
// runtime. A view is a function of the canonical state. Text indices count Unicode scalar values,
// as in the host commands.

/// One read query.
public enum ArcaReadQuery: Equatable, Sendable {
    /// The view of one component: its definition, lifecycle, fields, and slots.
    case component(ArcaId)
    /// The attached children of the scope root or of one slot, in order.
    case children(ArcaPlacementTarget)
    /// The view of one text: its visible text, mark ranges, and inline atoms.
    case text(ArcaId)
    /// The identities of every comment thread.
    case commentIds
    /// The view of one comment thread.
    case comment(ArcaId)
    /// The identities of the root texts.
    case rootTexts
    /// Resolves one reference field of a component (`[7, component-id, field-name]`).
    case resolveReference(componentId: ArcaId, field: String)
    /// Reads the effective component registry (`[8]`).
    case effectiveRegistry
    /// Reads the document scope policy state (`[9]`, ADR-0027).
    case scopePolicy
    /// Reads a component subtree in one query (`[10, component-id, include-texts, include-comments, max-depth]`, ADR-0029 Item 6).
    case subtree(componentId: ArcaId, includeTexts: Bool = true, includeComments: Bool = true, maxDepth: UInt32? = nil)
    /// Reads the full document snapshot view in one query (`[11, include-texts, include-comments, include-detached, include-registry]`, ADR-0029 Item 6).
    case document(includeTexts: Bool = true, includeComments: Bool = true, includeDetached: Bool = false, includeRegistry: Bool = false)
    /// Executes 1..=256 non-nesting read queries atomically against a single canonical snapshot (`[12, [* read-query]]`, ADR-0029 Item 6).
    case batch([ArcaReadQuery])
    /// Reads deterministic placement conflict diagnostics (`[13]`, ADR-0029 Item 10).
    case placementDiagnostics
    case anchorAt(textId: ArcaId, scalarIndex: UInt64, association: ArcaAnchorAssociation)
    case resolveAnchor(ArcaTextAnchor)
}

/// One `[operation-id, scope-policy-v1]` entry in `scope-policy-state` (ADR-0027).
public struct ArcaScopePolicyEntry: Equatable, Sendable {
    public let operationId: ArcaOperationId
    public let policy: ArcaScopePolicyV1

    public init(operationId: ArcaOperationId, policy: ArcaScopePolicyV1) {
        self.operationId = operationId
        self.policy = policy
    }
}

/// Decoded `scope-policy-view` state (read query `9`, ADR-0027). `effective == entries[0].policy`.
public struct ArcaScopePolicyState: Equatable, Sendable {
    public let entries: [ArcaScopePolicyEntry]
    public let effective: ArcaScopePolicyV1

    public init(entries: [ArcaScopePolicyEntry], effective: ArcaScopePolicyV1) {
        self.entries = entries
        self.effective = effective
    }
}

/// Decoded `subtree-view` (read query `10`, ADR-0029 Item 6).
public struct ArcaSubtreeView: Equatable, Sendable {
    public let rootComponentId: ArcaId
    public let components: [ArcaComponentView]
    public let texts: [ArcaTextView]
    public let comments: [ArcaCommentView]

    public init(
        rootComponentId: ArcaId,
        components: [ArcaComponentView],
        texts: [ArcaTextView],
        comments: [ArcaCommentView]
    ) {
        self.rootComponentId = rootComponentId
        self.components = components
        self.texts = texts
        self.comments = comments
    }
}

/// Decoded `document-view` (read query `11`, ADR-0029 Item 6).
public struct ArcaDocumentView: Equatable, Sendable {
    public let rootChildren: [ArcaId]
    public let rootTexts: [ArcaId]
    public let components: [ArcaComponentView]
    public let texts: [ArcaTextView]
    public let comments: [ArcaCommentView]
    public let registry: [ArcaEffectiveRegistryEntryView]?

    public init(
        rootChildren: [ArcaId],
        rootTexts: [ArcaId],
        components: [ArcaComponentView],
        texts: [ArcaTextView],
        comments: [ArcaCommentView],
        registry: [ArcaEffectiveRegistryEntryView]?
    ) {
        self.rootChildren = rootChildren
        self.rootTexts = rootTexts
        self.components = components
        self.texts = texts
        self.comments = comments
        self.registry = registry
    }
}

/// Decoded `read-batch-view` (`[* bstr]`, read query `12`, ADR-0029 Item 6).
public struct ArcaReadBatchView: Equatable, Sendable {
    public let entries: [Data]

    public init(entries: [Data]) {
        self.entries = entries
    }
}

/// Deterministic placement conflict reason (`placement-conflict-reason` `0..=5`, ADR-0029 Item 10).
public enum ArcaPlacementConflictReason: UInt64, Equatable, Sendable {
    case cycleDetected = 0
    case targetUnavailable = 1
    case slotConstraintViolation = 2
    case invalidAnchorOrder = 3
    case invalidLifecycleTransition = 4
    case duplicateSiblingKey = 5

    public var name: String {
        switch self {
        case .cycleDetected: return "CycleDetected"
        case .targetUnavailable: return "TargetUnavailable"
        case .slotConstraintViolation: return "SlotConstraintViolation"
        case .invalidAnchorOrder: return "InvalidAnchorOrder"
        case .invalidLifecycleTransition: return "InvalidLifecycleTransition"
        case .duplicateSiblingKey: return "DuplicateSiblingKey"
        }
    }
}

/// One diagnostic entry from `placement-diagnostics-view` (read query `13`, ADR-0029 Item 10).
public struct ArcaPlacementDiagnosticView: Equatable, Sendable {
    public let operationId: ArcaOperationId
    public let componentId: ArcaId
    public let reason: ArcaPlacementConflictReason
    public let target: ArcaPlacementTarget?

    public init(
        operationId: ArcaOperationId,
        componentId: ArcaId,
        reason: ArcaPlacementConflictReason,
        target: ArcaPlacementTarget?
    ) {
        self.operationId = operationId
        self.componentId = componentId
        self.reason = reason
        self.target = target
    }
}

/// Budget telemetry warning tier (`budget-tier` `0..=3`, ADR-0029 Item 8).
public enum ArcaBudgetTier: UInt64, Equatable, Sendable {
    case ok = 0
    case softWarning70 = 1
    case critical90 = 2
    case hardLimit = 3

    public var name: String {
        switch self {
        case .ok: return "Ok"
        case .softWarning70: return "SoftWarning70"
        case .critical90: return "Critical90"
        case .hardLimit: return "HardLimit"
        }
    }
}

/// One dimension in `budget-report-view` (`[name, used, hard-limit, reserve-limit, tier]`).
public struct ArcaBudgetDimensionView: Equatable, Sendable {
    public let name: String
    public let used: UInt64
    public let hardLimit: UInt64
    public let reserveLimit: UInt64
    public let tier: ArcaBudgetTier

    public init(
        name: String,
        used: UInt64,
        hardLimit: UInt64,
        reserveLimit: UInt64,
        tier: ArcaBudgetTier
    ) {
        self.name = name
        self.used = used
        self.hardLimit = hardLimit
        self.reserveLimit = reserveLimit
        self.tier = tier
    }
}

/// Decoded `budget-report-view` (`[version: 1, highest-tier, [+ budget-dimension-view]]`, ADR-0029 Item 8).
public struct ArcaBudgetReportView: Equatable, Sendable {
    public static let supportedVersion: UInt64 = 1

    public let version: UInt64
    public let highestTier: ArcaBudgetTier
    public let dimensions: [ArcaBudgetDimensionView]

    public init(version: UInt64, highestTier: ArcaBudgetTier, dimensions: [ArcaBudgetDimensionView]) {
        self.version = version
        self.highestTier = highestTier
        self.dimensions = dimensions
    }
}

/// Closed target-state classification for `resolve-reference` (`schemas/wire-protocol.cddl#reference-resolution-state`).
public enum ArcaReferenceResolutionState: UInt64, Equatable, Sendable {
    case resolved = 0
    case missingLoadable = 1
    case tombstoned = 2
    case inaccessible = 3
    case invalidType = 4
}

/// Decoded `reference-resolution-view` (`[state, [target-scope-id, target-component-id]]`).
public struct ArcaReferenceResolutionView: Equatable, Sendable {
    public let state: ArcaReferenceResolutionState
    public let targetScopeId: ArcaId
    public let targetComponentId: ArcaId

    public init(
        state: ArcaReferenceResolutionState,
        targetScopeId: ArcaId,
        targetComponentId: ArcaId
    ) {
        self.state = state
        self.targetScopeId = targetScopeId
        self.targetComponentId = targetComponentId
    }
}

/// One verified entry from `effective-registry-view` (`[definition-hash, component-definition-v1]`).
public struct ArcaEffectiveRegistryEntryView: Equatable, Sendable {
    public let definitionHash: Data
    public let manifestData: Data
    public let typeId: String
    public let schemaVersion: UInt64
    public let stateProfile: String

    public init(
        definitionHash: Data,
        manifestData: Data,
        typeId: String,
        schemaVersion: UInt64,
        stateProfile: String
    ) {
        self.definitionHash = definitionHash
        self.manifestData = manifestData
        self.typeId = typeId
        self.schemaVersion = schemaVersion
        self.stateProfile = stateProfile
    }
}

/// Where a component is in its lifecycle.
public enum ArcaComponentLifecycle: Equatable, Sendable {
    case attached(target: ArcaPlacementTarget, index: UInt64)
    case detached
    case tombstoned
}

/// One visible entry of a map field. Keys are compared by their bytes: two keys that Unicode
/// treats as canonically equivalent are two entries.
public struct ArcaMapEntryView: Equatable, Sendable {
    public let key: String
    public let value: ArcaMarkValue

    public init(key: String, value: ArcaMarkValue) {
        self.key = key
        self.value = value
    }

    public static func == (lhs: ArcaMapEntryView, rhs: ArcaMapEntryView) -> Bool {
        Array(lhs.key.utf8) == Array(rhs.key.utf8) && lhs.value == rhs.value
    }
}

/// What a host reads of one field of a component.
public enum ArcaFieldView: Equatable, Sendable {
    /// A register and its visible value. `nil` when no write is visible, which is not the same as
    /// a visible null.
    case value(ArcaMarkValue?)
    /// A map and its visible entries, in the canonical order of the view.
    case map([ArcaMapEntryView])
    /// An owned text.
    case ownedText(ArcaId)
    /// A reference.
    case reference(ArcaComponentReference)
}

/// One slot that has children.
public struct ArcaSlotView: Equatable, Sendable {
    public let slot: String
    public let children: [ArcaId]

    public init(slot: String, children: [ArcaId]) {
        self.slot = slot
        self.children = children
    }
}

/// What a host reads of one component.
public struct ArcaComponentView: Equatable, Sendable {
    public let componentId: ArcaId
    public let definition: ArcaPinnedDefinitionKey
    public let lifecycle: ArcaComponentLifecycle
    public let fields: [String: ArcaFieldView]
    /// The slots that have children, by slot name: static slots and slot family members alike.
    public let slots: [ArcaSlotView]

    public init(
        componentId: ArcaId,
        definition: ArcaPinnedDefinitionKey,
        lifecycle: ArcaComponentLifecycle,
        fields: [String: ArcaFieldView],
        slots: [ArcaSlotView]
    ) {
        self.componentId = componentId
        self.definition = definition
        self.lifecycle = lifecycle
        self.fields = fields
        self.slots = slots
    }
}

/// One projected range of a mark, in Unicode scalar values.
public struct ArcaMarkRangeView: Equatable, Sendable {
    public let key: String
    public let range: ArcaScalarRange
    public let value: ArcaMarkValue

    public init(key: String, range: ArcaScalarRange, value: ArcaMarkValue) {
        self.key = key
        self.range = range
        self.value = value
    }
}

/// One visible inline atom, at its Unicode scalar index.
public struct ArcaInlineView: Equatable, Sendable {
    public let index: UInt64
    public let kind: String
    public let value: ArcaMarkValue

    public init(index: UInt64, kind: String, value: ArcaMarkValue) {
        self.index = index
        self.kind = kind
        self.value = value
    }
}

/// What a host reads of one text.
public struct ArcaTextView: Equatable, Sendable {
    public let textId: ArcaId
    public let visible: String
    public let marks: [ArcaMarkRangeView]
    public let inlines: [ArcaInlineView]

    public init(textId: ArcaId, visible: String, marks: [ArcaMarkRangeView], inlines: [ArcaInlineView]) {
        self.textId = textId
        self.visible = visible
        self.marks = marks
        self.inlines = inlines
    }
}

/// A metadata value: text or bytes.
public enum ArcaMetadataValue: Equatable, Sendable {
    case text(String)
    case bytes(Data)
}

/// The identity of one operation.
public struct ArcaOperationId: Equatable, Sendable {
    public let actor: ArcaId
    public let sequence: UInt64
    public let index: UInt64

    public init(actor: ArcaId, sequence: UInt64, index: UInt64) {
        self.actor = actor
        self.sequence = sequence
        self.index = index
    }
}

/// One message of a comment thread.
public struct ArcaCommentMessageView: Equatable, Sendable {
    public let operationId: ArcaOperationId
    public let author: ArcaMetadataValue
    public let body: String

    public init(operationId: ArcaOperationId, author: ArcaMetadataValue, body: String) {
        self.operationId = operationId
        self.author = author
        self.body = body
    }
}

/// What a host reads of one comment thread.
public struct ArcaCommentView: Equatable, Sendable {
    public let commentId: ArcaId
    public let textId: ArcaId
    public let range: ArcaScalarRange
    public let status: ArcaCommentStatus
    /// In display order.
    public let messages: [ArcaCommentMessageView]
    public let quotedContext: String?
    public let createdBy: ArcaMetadataValue

    public init(
        commentId: ArcaId,
        textId: ArcaId,
        range: ArcaScalarRange,
        status: ArcaCommentStatus,
        messages: [ArcaCommentMessageView],
        quotedContext: String?,
        createdBy: ArcaMetadataValue
    ) {
        self.commentId = commentId
        self.textId = textId
        self.range = range
        self.status = status
        self.messages = messages
        self.quotedContext = quotedContext
        self.createdBy = createdBy
    }
}

/// The codec of the read surface: the query encoder and the closed view decoders.
public enum ArcaReadCodec {
    public static let maxReadBatchQueries: Int = 256
    internal typealias Value = ArcaCborCodec.Value

    /// Encodes a read query as canonical CBOR.
    public static func encodeQuery(_ query: ArcaReadQuery) throws -> Data {
        ArcaCborCodec.encodeValue(try queryValue(query, allowBatch: true))
    }

    private static func queryValue(_ query: ArcaReadQuery, allowBatch: Bool) throws -> Value {
        switch query {
        case .component(let id):
            return .array([.uint(1), .bytes(Data(id.bytes))])
        case .children(let target):
            return .array([.uint(2), targetValue(target)])
        case .text(let id):
            return .array([.uint(3), .bytes(Data(id.bytes))])
        case .commentIds:
            return .array([.uint(4)])
        case .comment(let id):
            return .array([.uint(5), .bytes(Data(id.bytes))])
        case .rootTexts:
            return .array([.uint(6)])
        case .resolveReference(let componentId, let field):
            guard (1...64).contains(field.utf8.count) else {
                throw ArcaError.invalidCbor("resolve-reference field-name must be 1 to 64 UTF-8 bytes")
            }
            return .array([.uint(7), .bytes(Data(componentId.bytes)), .text(field)])
        case .effectiveRegistry:
            return .array([.uint(8)])
        case .scopePolicy:
            return .array([.uint(9)])
        case .subtree(let componentId, let includeTexts, let includeComments, let maxDepth):
            return .array([
                .uint(10),
                .bytes(Data(componentId.bytes)),
                .bool(includeTexts),
                .bool(includeComments),
                maxDepth.map { Value.uint(UInt64($0)) } ?? .null,
            ])
        case .document(let includeTexts, let includeComments, let includeDetached, let includeRegistry):
            return .array([
                .uint(11),
                .bool(includeTexts),
                .bool(includeComments),
                .bool(includeDetached),
                .bool(includeRegistry),
            ])
        case .batch(let queries):
            guard allowBatch else {
                throw ArcaError.invalidCbor("Structural: ReadBatch cannot nest another ReadBatch")
            }
            guard !queries.isEmpty, queries.count <= maxReadBatchQueries else {
                throw ArcaError.invalidCbor("Structural: ReadBatch must hold 1..=\(maxReadBatchQueries) queries")
            }
            let encoded = try queries.map { try queryValue($0, allowBatch: false) }
            return .array([.uint(12), .array(encoded)])
        case .placementDiagnostics:
            return .array([.uint(13)])
        case .anchorAt(let textId, let index, let association):
            guard index <= UInt32.max else {
                throw ArcaError.invalidCbor("Anchor scalar index exceeds u32")
            }
            return .array([.uint(14), .bytes(textId.data), .uint(index), .uint(UInt64(association.rawValue))])
        case .resolveAnchor(let anchor):
            _ = try anchor.validated()
            return .array([.uint(15), .bytes(anchor.cborBytes)])
        }
    }

    public static func decodeTextAnchor(
        _ data: Data,
        textId: ArcaId,
        association: ArcaAnchorAssociation
    ) throws -> ArcaTextAnchor {
        guard case .bytes(let bytes) = try ArcaCborCodec.decodeRoot(data) else {
            throw ArcaError.invalidCbor("Expected text anchor bytes")
        }
        let anchor = ArcaTextAnchor(cborBytes: bytes)
        let decoded = try anchor.validated()
        guard decoded.textId == textId, decoded.association == association else {
            throw ArcaError.invalidCbor("Anchor does not match the requested text or association")
        }
        return anchor
    }

    public static func decodeResolvedAnchor(_ data: Data) throws -> UInt64? {
        switch try ArcaCborCodec.decodeRoot(data) {
        case .null: return nil
        case .uint(let index) where index <= UInt32.max: return index
        default: throw ArcaError.invalidCbor("Expected resolved scalar index or null")
        }
    }

    private static func targetValue(_ target: ArcaPlacementTarget) -> Value {
        switch target {
        case .scopeRoot:
            return .array([.uint(0)])
        case .slot(let parent, let slot):
            return .array([.uint(1), .bytes(Data(parent.bytes)), .text(slot)])
        }
    }

    private static func array(_ value: Value, _ count: Int?, _ what: String) throws -> [Value] {
        guard case .array(let items) = value, count == nil || items.count == count else {
            throw ArcaError.invalidCbor("\(what) must be an array\(count.map { " of \($0) elements" } ?? "")")
        }
        return items
    }

    private static func text(_ value: Value, _ what: String) throws -> String {
        guard case .text(let string) = value else {
            throw ArcaError.invalidCbor("\(what) must be text")
        }
        return string
    }

    private static func uint(_ value: Value, _ what: String) throws -> UInt64 {
        guard case .uint(let number) = value else {
            throw ArcaError.invalidCbor("\(what) must be an unsigned integer")
        }
        return number
    }

    private static func id16(_ value: Value, _ what: String) throws -> ArcaId {
        guard case .bytes(let bytes) = value, bytes.count == 16 else {
            throw ArcaError.invalidCbor("\(what) must be a 16-byte string")
        }
        return try ArcaId(data: bytes)
    }

    private static func textKeyed(_ value: Value, _ what: String) throws -> [(String, Value)] {
        guard case .map(let entries) = value else {
            throw ArcaError.invalidCbor("\(what) must be a map")
        }
        return try entries.map { (try text($0.0, "\(what) key"), $0.1) }
    }

    private static func tag(_ items: [Value], _ what: String) throws -> UInt64 {
        guard let first = items.first else {
            throw ArcaError.invalidCbor("\(what) must start with its tag")
        }
        return try uint(first, "\(what) tag")
    }

    /// A canonical value as the connector's value type. A value that the type cannot name (a null,
    /// an integer above the signed range, a map with a key that is not text) keeps its canonical
    /// CBOR bytes.
    private static func canonical(_ value: Value) -> ArcaMarkValue {
        switch value {
        case .uint(let number):
            if number <= UInt64(Int64.max) {
                return .int(Int64(number))
            }
            return .rawCanonicalCbor(ArcaCborCodec.encodeValue(value))
        case .negInt(let number):
            return .int(number)
        case .bytes(let data):
            return .bytes(data)
        case .text(let string):
            return .text(string)
        case .bool(let flag):
            return .bool(flag)
        case .array(let items):
            return .array(items.map { canonical($0) })
        case .map(let entries):
            var pairs: [(String, ArcaMarkValue)] = []
            for (key, item) in entries {
                guard case .text(let name) = key else {
                    return .rawCanonicalCbor(ArcaCborCodec.encodeValue(value))
                }
                pairs.append((name, canonical(item)))
            }
            return .map(pairs)
        case .bigNegInt:
            return .rawCanonicalCbor(ArcaCborCodec.encodeValue(value))
        case .null:
            return .rawCanonicalCbor(ArcaCborCodec.encodeValue(value))
        }
    }

    private static func target(_ value: Value) throws -> ArcaPlacementTarget {
        let items = try array(value, nil, "placement target")
        let tagValue = try tag(items, "placement target")
        if tagValue == 0 && items.count == 1 {
            return .scopeRoot
        }
        if tagValue == 1 && items.count == 3 {
            return .slot(parent: try id16(items[1], "slot parent id"), slot: try text(items[2], "slot"))
        }
        throw ArcaError.invalidCbor("placement target must be [0] or [1, parent, slot]")
    }

    private static func lifecycle(_ value: Value) throws -> ArcaComponentLifecycle {
        let items = try array(value, nil, "lifecycle")
        let tagValue = try tag(items, "lifecycle")
        if tagValue == 0 && items.count == 3 {
            return .attached(target: try target(items[1]), index: try uint(items[2], "lifecycle index"))
        }
        if tagValue == 1 && items.count == 1 {
            return .detached
        }
        if tagValue == 2 && items.count == 1 {
            return .tombstoned
        }
        throw ArcaError.invalidCbor("lifecycle must be [0, target, index], [1], or [2]")
    }

    private static func field(_ value: Value) throws -> ArcaFieldView {
        let items = try array(value, nil, "field view")
        let tagValue = try tag(items, "field view")
        if tagValue == 0 && items.count == 1 {
            return .value(nil)
        }
        if tagValue == 0 && items.count == 2 {
            return .value(canonical(items[1]))
        }
        if tagValue == 1 && items.count == 2 {
            let entries = try textKeyed(items[1], "map field").map {
                ArcaMapEntryView(key: $0.0, value: canonical($0.1))
            }
            return .map(entries)
        }
        if tagValue == 2 && items.count == 2 {
            return .ownedText(try id16(items[1], "owned text id"))
        }
        if tagValue == 3 && items.count == 2 {
            let pair = try array(items[1], 2, "reference")
            return .reference(ArcaComponentReference(
                targetScope: try id16(pair[0], "reference scope id"),
                targetComponent: try id16(pair[1], "reference component id")
            ))
        }
        throw ArcaError.invalidCbor("a field view is one of the five tagged forms")
    }

    private static func idList(_ value: Value, _ what: String) throws -> [ArcaId] {
        try array(value, nil, what).map { try id16($0, what) }
    }

    /// Decodes a `component-view`. The decoder is closed: any other shape is `invalidCbor`.
    public static func decodeComponentView(_ data: Data) throws -> ArcaComponentView {
        try componentViewFromCbor(try ArcaCborCodec.decodeRoot(data))
    }

    private static func componentViewFromCbor(_ root: Value) throws -> ArcaComponentView {
        let items = try array(root, 5, "component-view")
        let definition = try array(items[1], 3, "definition")
        guard case .bytes(let hash) = definition[2], hash.count == 32 else {
            throw ArcaError.invalidCbor("definition hash must be a 32-byte string")
        }
        let version = try uint(definition[1], "schema version")
        guard version <= UInt64(UInt32.max) else {
            throw ArcaError.invalidCbor("schema version is out of range")
        }
        var fields: [String: ArcaFieldView] = [:]
        for (name, value) in try textKeyed(items[3], "fields") {
            fields[name] = try field(value)
        }
        var slots: [ArcaSlotView] = []
        for entry in try array(items[4], nil, "slots") {
            let pair = try array(entry, 2, "slot")
            let children = try idList(pair[1], "slot children")
            guard !children.isEmpty else {
                throw ArcaError.invalidCbor("a listed slot has at least one child")
            }
            slots.append(ArcaSlotView(slot: try text(pair[0], "slot name"), children: children))
        }
        return ArcaComponentView(
            componentId: try id16(items[0], "component id"),
            definition: ArcaPinnedDefinitionKey(
                typeId: try text(definition[0], "type id"),
                schemaVersion: UInt32(version),
                definitionHash: try ArcaStateHash(data: hash)
            ),
            lifecycle: try lifecycle(items[2]),
            fields: fields,
            slots: slots
        )
    }

    /// Decodes a `component-children` list: the ordered children of a target.
    public static func decodeChildren(_ data: Data) throws -> [ArcaId] {
        try idList(try ArcaCborCodec.decodeRoot(data), "component-children")
    }

    /// Decodes a `text-view`.
    public static func decodeTextView(_ data: Data) throws -> ArcaTextView {
        try textViewFromCbor(try ArcaCborCodec.decodeRoot(data))
    }

    private static func textViewFromCbor(_ root: Value) throws -> ArcaTextView {
        let items = try array(root, 4, "text-view")
        var marks: [ArcaMarkRangeView] = []
        for entry in try array(items[2], nil, "marks") {
            let parts = try array(entry, 4, "mark range")
            marks.append(ArcaMarkRangeView(
                key: try text(parts[0], "mark key"),
                range: ArcaScalarRange(start: try uint(parts[1], "mark start"), end: try uint(parts[2], "mark end")),
                value: canonical(parts[3])
            ))
        }
        var inlines: [ArcaInlineView] = []
        for entry in try array(items[3], nil, "inlines") {
            let parts = try array(entry, 3, "inline")
            inlines.append(ArcaInlineView(
                index: try uint(parts[0], "inline index"),
                kind: try text(parts[1], "inline kind"),
                value: canonical(parts[2])
            ))
        }
        return ArcaTextView(
            textId: try id16(items[0], "text id"),
            visible: try text(items[1], "visible text"),
            marks: marks,
            inlines: inlines
        )
    }

    /// Decodes a `comment-ids` list.
    public static func decodeCommentIds(_ data: Data) throws -> [ArcaId] {
        try idList(try ArcaCborCodec.decodeRoot(data), "comment-ids")
    }

    private static func metadata(_ value: Value, _ what: String) throws -> ArcaMetadataValue {
        switch value {
        case .text(let string):
            return .text(string)
        case .bytes(let bytes):
            return .bytes(bytes)
        default:
            throw ArcaError.invalidCbor("\(what) must be text or bytes")
        }
    }

    /// Decodes a `comment-view`.
    public static func decodeCommentView(_ data: Data) throws -> ArcaCommentView {
        try commentViewFromCbor(try ArcaCborCodec.decodeRoot(data))
    }

    private static func commentViewFromCbor(_ root: Value) throws -> ArcaCommentView {
        let items = try array(root, 7, "comment-view")
        let range = try array(items[2], 2, "comment range")
        guard let status = ArcaCommentStatus(rawValue: try uint(items[3], "comment status")) else {
            throw ArcaError.invalidCbor("comment status must be 0 or 1")
        }
        var messages: [ArcaCommentMessageView] = []
        for entry in try array(items[4], nil, "comment messages") {
            let parts = try array(entry, 3, "comment message")
            let operation = try array(parts[0], 3, "operation id")
            messages.append(ArcaCommentMessageView(
                operationId: ArcaOperationId(
                    actor: try id16(operation[0], "actor id"),
                    sequence: try uint(operation[1], "actor sequence"),
                    index: try uint(operation[2], "operation index")
                ),
                author: try metadata(parts[1], "message author"),
                body: try text(parts[2], "message body")
            ))
        }
        guard !messages.isEmpty else {
            throw ArcaError.invalidCbor("a comment has at least one message")
        }
        let quoted: String?
        if case .null = items[5] {
            quoted = nil
        } else {
            quoted = try text(items[5], "quoted context")
        }
        return ArcaCommentView(
            commentId: try id16(items[0], "comment id"),
            textId: try id16(items[1], "comment text id"),
            range: ArcaScalarRange(start: try uint(range[0], "comment start"), end: try uint(range[1], "comment end")),
            status: status,
            messages: messages,
            quotedContext: quoted,
            createdBy: try metadata(items[6], "created by")
        )
    }

    /// Decodes a `root-texts` list.
    public static func decodeRootTexts(_ data: Data) throws -> [ArcaId] {
        try idList(try ArcaCborCodec.decodeRoot(data), "root-texts")
    }

    /// Decodes a `reference-resolution-view` (`null` or `[state: 0..=4, [scope-id, component-id]]`).
    public static func decodeReferenceResolution(_ data: Data) throws -> ArcaReferenceResolutionView? {
        let root = try ArcaCborCodec.decodeRoot(data)
        if case .null = root {
            return nil
        }
        let items = try array(root, 2, "reference-resolution-view")
        let rawState = try uint(items[0], "reference-resolution-state")
        guard let state = ArcaReferenceResolutionState(rawValue: rawState) else {
            throw ArcaError.invalidCbor("reference-resolution-state must be 0..=4, got \(rawState)")
        }
        let target = try array(items[1], 2, "reference-resolution-target")
        return ArcaReferenceResolutionView(
            state: state,
            targetScopeId: try id16(target[0], "target-scope-id"),
            targetComponentId: try id16(target[1], "target-component-id")
        )
    }

    /// Decodes an `effective-registry-view`, enforcing strictly ascending 32-byte definition hashes,
    /// full `component-definition-v1` schema validation, and SHA-256 domain digest verification.
    public static func decodeEffectiveRegistry(_ data: Data) throws -> [ArcaEffectiveRegistryEntryView] {
        try effectiveRegistryFromCbor(try ArcaCborCodec.decodeRoot(data))
    }

    private static func effectiveRegistryFromCbor(_ root: Value) throws -> [ArcaEffectiveRegistryEntryView] {
        let items = try array(root, nil, "effective-registry-view")
        var entries: [ArcaEffectiveRegistryEntryView] = []
        entries.reserveCapacity(items.count)
        var previousHash: Data?
        let domainPrefix = Data("collab-runtime/component-definition/v1\0".utf8)

        for (index, item) in items.enumerated() {
            let pair = try array(item, 2, "effective-registry-view[\(index)]")
            guard case .bytes(let hashBytes) = pair[0], hashBytes.count == 32 else {
                throw ArcaError.invalidCbor("effective-registry-view[\(index)] definition-hash must be 32 bytes")
            }
            let hashData = Data(hashBytes)
            if let prev = previousHash {
                guard prev.lexicographicallyPrecedes(hashData) else {
                    throw ArcaError.invalidCbor("effective-registry-view definition hashes must be strictly ascending")
                }
            }
            previousHash = hashData

            let header = try validateComponentDefinitionManifest(
                pair[1],
                what: "effective-registry-view[\(index)].manifest"
            )
            let manifestData = ArcaCborCodec.encodeValue(pair[1])
            var preimage = Data(capacity: domainPrefix.count + manifestData.count)
            preimage.append(domainPrefix)
            preimage.append(manifestData)
            let computedHash = Data(SHA256.hash(data: preimage))
            guard computedHash == hashData else {
                throw ArcaError.invalidCbor("effective-registry-view[\(index)] definition-hash mismatch")
            }

            entries.append(
                ArcaEffectiveRegistryEntryView(
                    definitionHash: hashData,
                    manifestData: manifestData,
                    typeId: header.typeId,
                    schemaVersion: header.schemaVersion,
                    stateProfile: header.stateProfile
                )
            )
        }
        return entries
    }

    private static func assertStrictlyAscendingIds(_ ids: [ArcaId], what: String) throws {
        for (prev, next) in zip(ids, ids.dropFirst())
            where !prev.bytes.lexicographicallyPrecedes(next.bytes) {
            throw ArcaError.invalidCbor("Structural: \(what) must be strictly ascending")
        }
    }

    private static func operationIdPrecedes(_ lhs: ArcaOperationId, _ rhs: ArcaOperationId) -> Bool {
        if lhs.actor != rhs.actor {
            return lhs.actor.bytes.lexicographicallyPrecedes(rhs.actor.bytes)
        }
        if lhs.sequence != rhs.sequence {
            return lhs.sequence < rhs.sequence
        }
        return lhs.index < rhs.index
    }

    /// Decodes a canonical `scope-policy-view` payload (read query `9`, ADR-0027).
    public static func decodeScopePolicyView(_ data: Data) throws -> ArcaScopePolicyState? {
        let root = try ArcaCborCodec.decodeRoot(data)
        if case .null = root {
            return nil
        }
        let outer = try array(root, 1, "scope-policy-state")
        let rawEntries = try array(outer[0], nil, "scope-policy-entries")
        guard !rawEntries.isEmpty else {
            throw ArcaError.invalidCbor("Structural: scope-policy-entries must be non-empty")
        }
        var entries: [ArcaScopePolicyEntry] = []
        entries.reserveCapacity(rawEntries.count)
        for (i, rawEntry) in rawEntries.enumerated() {
            let pair = try array(rawEntry, 2, "scope-policy-entry[\(i)]")
            let rawOp = try array(pair[0], 3, "scope-policy-entry[\(i)].operation_id")
            let actor = try id16(rawOp[0], "scope-policy-entry[\(i)].operation_id.actor_id")
            let seq = try uint(rawOp[1], "scope-policy-entry[\(i)].operation_id.actor_sequence")
            guard seq >= 1 else {
                throw ArcaError.invalidCbor("Structural: scope-policy-entry operation_id actor_sequence must be at least 1")
            }
            let opIdx = try uint(rawOp[2], "scope-policy-entry[\(i)].operation_id.operation_index")
            guard opIdx <= UInt64(UInt32.max) else {
                throw ArcaError.invalidCbor("Structural: scope-policy-entry operation_id operation_index exceeds u32")
            }
            let opId = ArcaOperationId(actor: actor, sequence: seq, index: opIdx)
            if let prev = entries.last, !operationIdPrecedes(prev.operationId, opId) {
                throw ArcaError.invalidCbor("Structural: scope-policy-state entries must be strictly ascending by OperationId")
            }
            let policy = try ArcaHostCommandCodec.decodeScopePolicyV1Value(pair[1])
            entries.append(ArcaScopePolicyEntry(operationId: opId, policy: policy))
        }
        return ArcaScopePolicyState(entries: entries, effective: entries[0].policy)
    }

    /// Decodes a canonical `subtree-view` payload (read query `10`, ADR-0029 Item 6).
    public static func decodeSubtreeView(_ data: Data) throws -> ArcaSubtreeView {
        let items = try array(try ArcaCborCodec.decodeRoot(data), 4, "subtree-view")
        let rootId = try id16(items[0], "subtree-view.root")
        let components = try array(items[1], nil, "subtree-view.components").map { try componentViewFromCbor($0) }
        try assertStrictlyAscendingIds(components.map(\.componentId), what: "subtree-view components")
        let texts = try array(items[2], nil, "subtree-view.texts").map { try textViewFromCbor($0) }
        try assertStrictlyAscendingIds(texts.map(\.textId), what: "subtree-view texts")
        let comments = try array(items[3], nil, "subtree-view.comments").map { try commentViewFromCbor($0) }
        try assertStrictlyAscendingIds(comments.map(\.commentId), what: "subtree-view comments")
        return ArcaSubtreeView(rootComponentId: rootId, components: components, texts: texts, comments: comments)
    }

    /// Decodes a canonical `document-view` payload (read query `11`, ADR-0029 Item 6).
    public static func decodeDocumentView(_ data: Data) throws -> ArcaDocumentView {
        let items = try array(try ArcaCborCodec.decodeRoot(data), 6, "document-view")
        let rootChildren = try idList(items[0], "document-view.root-children")
        let rootTexts = try idList(items[1], "document-view.root-texts")
        try assertStrictlyAscendingIds(rootTexts, what: "document-view root_texts")
        let components = try array(items[2], nil, "document-view.components").map { try componentViewFromCbor($0) }
        try assertStrictlyAscendingIds(components.map(\.componentId), what: "document-view components")
        let texts = try array(items[3], nil, "document-view.texts").map { try textViewFromCbor($0) }
        try assertStrictlyAscendingIds(texts.map(\.textId), what: "document-view texts")
        let comments = try array(items[4], nil, "document-view.comments").map { try commentViewFromCbor($0) }
        try assertStrictlyAscendingIds(comments.map(\.commentId), what: "document-view comments")
        let registry: [ArcaEffectiveRegistryEntryView]?
        if case .null = items[5] {
            registry = nil
        } else {
            registry = try effectiveRegistryFromCbor(items[5])
        }
        return ArcaDocumentView(
            rootChildren: rootChildren,
            rootTexts: rootTexts,
            components: components,
            texts: texts,
            comments: comments,
            registry: registry
        )
    }

    /// Decodes a canonical `read-batch-view` payload (`[* bstr]`, read query `12`, ADR-0029 Item 6).
    public static func decodeReadBatchView(_ data: Data) throws -> ArcaReadBatchView {
        let items = try array(try ArcaCborCodec.decodeRoot(data), nil, "read-batch-view")
        guard items.count <= maxReadBatchQueries else {
            throw ArcaError.invalidCbor("Structural: read-batch-view must contain at most \(maxReadBatchQueries) entries")
        }
        let entries = try items.enumerated().map { idx, item -> Data in
            guard case .bytes(let b) = item else {
                throw ArcaError.invalidCbor("Structural: read-batch-view[\(idx)] must be a byte string")
            }
            return b
        }
        return ArcaReadBatchView(entries: entries)
    }

    /// Decodes a canonical `placement-diagnostics-view` payload (read query `13`, ADR-0029 Item 10).
    public static func decodePlacementDiagnosticsView(_ data: Data) throws -> [ArcaPlacementDiagnosticView] {
        let rawEntries = try array(try ArcaCborCodec.decodeRoot(data), nil, "placement-diagnostics-view")
        return try rawEntries.enumerated().map { i, rawEntry in
            let fields = try array(rawEntry, 4, "placement-diagnostic-view[\(i)]")
            let rawOp = try array(fields[0], 3, "placement-diagnostic[\(i)].operation_id")
            let actor = try id16(rawOp[0], "placement-diagnostic[\(i)].operation_id.actor_id")
            let seq = try uint(rawOp[1], "placement-diagnostic[\(i)].operation_id.actor_sequence")
            guard seq >= 1 else {
                throw ArcaError.invalidCbor("Structural: placement-diagnostic operation_id actor_sequence must be at least 1")
            }
            let opIdx = try uint(rawOp[2], "placement-diagnostic[\(i)].operation_id.operation_index")
            guard opIdx <= UInt64(UInt32.max) else {
                throw ArcaError.invalidCbor("Structural: placement-diagnostic operation_id operation_index exceeds u32")
            }
            let componentId = try id16(fields[1], "placement-diagnostic[\(i)].component_id")
            let reasonCode = try uint(fields[2], "placement-diagnostic[\(i)].reason")
            guard let reason = ArcaPlacementConflictReason(rawValue: reasonCode) else {
                throw ArcaError.invalidCbor("Structural: placement-conflict-reason must be 0..=5")
            }
            let targetVal: ArcaPlacementTarget?
            if case .null = fields[3] {
                targetVal = nil
            } else {
                targetVal = try target(fields[3])
            }
            return ArcaPlacementDiagnosticView(
                operationId: ArcaOperationId(actor: actor, sequence: seq, index: opIdx),
                componentId: componentId,
                reason: reason,
                target: targetVal
            )
        }
    }

    /// Decodes a canonical `budget-report-view` payload (`ReadRequest [2]` / native ABI `1.3`, ADR-0029 Item 8).
    public static func decodeBudgetReportView(_ data: Data) throws -> ArcaBudgetReportView {
        let items = try array(try ArcaCborCodec.decodeRoot(data), 3, "budget-report-view")
        let version = try uint(items[0], "budget-report-version")
        guard version == ArcaBudgetReportView.supportedVersion else {
            throw ArcaError.invalidCbor("Structural: budget-report-view version must be \(ArcaBudgetReportView.supportedVersion)")
        }
        let highestTierCode = try uint(items[1], "budget-report-highest-tier")
        guard let highestTier = ArcaBudgetTier(rawValue: highestTierCode) else {
            throw ArcaError.invalidCbor("Structural: budget-tier must be 0..=3")
        }
        let rawDims = try array(items[2], nil, "budget-report-dimensions")
        guard !rawDims.isEmpty else {
            throw ArcaError.invalidCbor("Structural: budget-report-dimensions must be non-empty")
        }
        let dims = try rawDims.enumerated().map { i, rawDim -> ArcaBudgetDimensionView in
            let dim = try array(rawDim, 5, "budget-dimension-view[\(i)]")
            let name = try text(dim[0], "budget-dimension[\(i)].name")
            let used = try uint(dim[1], "budget-dimension[\(i)].used")
            let hardLimit = try uint(dim[2], "budget-dimension[\(i)].hard_limit")
            let reserveLimit = try uint(dim[3], "budget-dimension[\(i)].reserve_limit")
            let tierCode = try uint(dim[4], "budget-dimension[\(i)].tier")
            guard let tier = ArcaBudgetTier(rawValue: tierCode) else {
                throw ArcaError.invalidCbor("Structural: budget-tier must be 0..=3")
            }
            return ArcaBudgetDimensionView(
                name: name,
                used: used,
                hardLimit: hardLimit,
                reserveLimit: reserveLimit,
                tier: tier
            )
        }
        return ArcaBudgetReportView(version: version, highestTier: highestTier, dimensions: dims)
    }

    // MARK: - Strict `component-definition-v1` Validation Helpers

    private static let manifestRequiredKeys: Set<String> = [
        "manifest_format",
        "type_id",
        "schema_version",
        "state_profile",
        "fields",
        "slots",
        "commands",
        "anchors",
        "capabilities",
        "migration_policy",
    ]

    private static let manifestTextFormats: Set<String> = [
        "decimal",
        "positive_decimal",
        "signed_decimal",
        "decimal_percent",
        "ascii",
        "ascii_token",
    ]

    private static func expectTextKeyMap(_ value: Value, what: String) throws -> [String: Value] {
        guard case .map(let entries) = value else {
            throw ArcaError.invalidCbor("\(what) must be a map")
        }
        var out: [String: Value] = [:]
        out.reserveCapacity(entries.count)
        for (rawKey, val) in entries {
            let key = try text(rawKey, "\(what) key")
            if out[key] != nil {
                throw ArcaError.invalidCbor("\(what) has duplicate key \(key)")
            }
            out[key] = val
        }
        return out
    }

    private static func expectExactKeys(
        _ map: [String: Value],
        expected: Set<String>,
        what: String
    ) throws {
        guard Set(map.keys) == expected else {
            throw ArcaError.invalidCbor("\(what) keys do not match closed schema")
        }
    }

    private static func expectBool(_ value: Value, what: String) throws -> Bool {
        guard case .bool(let flag) = value else {
            throw ArcaError.invalidCbor("\(what) must be a boolean")
        }
        return flag
    }

    private static func validateDottedIdentifier(_ value: String, what: String) throws {
        guard ArcaStateProfile.isIdentifier(value) else {
            throw ArcaError.invalidCbor("\(what) is not a valid dotted identifier")
        }
    }

    private static func validateFieldIdentifier(_ value: String, what: String) throws {
        let bytes = Array(value.utf8)
        guard (1...64).contains(bytes.count),
              let first = bytes.first,
              first >= 0x61 && first <= 0x7a else {
            throw ArcaError.invalidCbor("\(what) must be a valid field identifier")
        }
        let validRest = bytes.allSatisfy { byte in
            (byte >= 0x61 && byte <= 0x7a)
                || (byte >= 0x30 && byte <= 0x39)
                || byte == 0x5f
        }
        guard validRest else {
            throw ArcaError.invalidCbor("\(what) contains invalid identifier byte")
        }
    }

    private static func validateDefinitionKey(_ value: Value, what: String) throws {
        let map = try expectTextKeyMap(value, what: what)
        try expectExactKeys(map, expected: ["schema_version", "type_id"], what: what)
        guard let typeVal = map["type_id"], let verVal = map["schema_version"] else {
            throw ArcaError.invalidCbor("\(what) missing required keys")
        }
        try validateDottedIdentifier(try text(typeVal, "\(what).type_id"), what: "\(what).type_id")
        let ver = try uint(verVal, "\(what).schema_version")
        guard (1...UInt64(UInt32.max)).contains(ver) else {
            throw ArcaError.invalidCbor("\(what).schema_version out of range")
        }
    }

    private static func validateValueSchema(_ value: Value, depth: Int, what: String) throws {
        guard depth <= 16 else {
            throw ArcaError.invalidCbor("\(what) exceeds maximum schema depth 16")
        }
        let map = try expectTextKeyMap(value, what: what)
        guard let rawKind = map["type"] else {
            throw ArcaError.invalidCbor("\(what) missing type")
        }
        let kind = try text(rawKind, "\(what).type")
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
            throw ArcaError.invalidCbor("\(what) has unexpected key \(k)")
        }
        for req in required where map[req] == nil {
            throw ArcaError.invalidCbor("\(what) missing required key \(req)")
        }
        func checkMaxBound(_ key: String) throws {
            if let raw = map[key] {
                let bound = try uint(raw, "\(what).\(key)")
                guard bound <= 65_536 else {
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
                        throw ArcaError.invalidCbor("\(what).\(k) must be a signed 64-bit integer")
                    }
                }
            }
        case "text":
            try checkMaxBound("max_bytes")
            if let rawEnum = map["enum"] {
                let items = try array(rawEnum, nil, "\(what).enum")
                guard !items.isEmpty else {
                    throw ArcaError.invalidCbor("\(what).enum must be non-empty")
                }
                for (i, item) in items.enumerated() {
                    _ = try text(item, "\(what).enum[\(i)]")
                }
            }
            if let rawFmt = map["format"] {
                let fmt = try text(rawFmt, "\(what).format")
                guard manifestTextFormats.contains(fmt) else {
                    throw ArcaError.invalidCbor("\(what).format is unknown")
                }
            }
        case "bytes":
            if let rawExact = map["exact_size"] {
                _ = try uint(rawExact, "\(what).exact_size")
            }
            try checkMaxBound("max_bytes")
        case "array":
            guard let itemsVal = map["items"] else {
                throw ArcaError.invalidCbor("\(what).items missing")
            }
            try validateValueSchema(itemsVal, depth: depth + 1, what: "\(what).items")
            try checkMaxBound("max_items")
        case "record":
            guard let fieldsVal = map["fields"] else {
                throw ArcaError.invalidCbor("\(what).fields missing")
            }
            let fieldsMap = try expectTextKeyMap(fieldsVal, what: "\(what).fields")
            for (fk, fv) in fieldsMap {
                let fmap = try expectTextKeyMap(fv, what: "\(what).fields.\(fk)")
                try expectExactKeys(fmap, expected: ["optional", "schema"], what: "\(what).fields.\(fk)")
                guard let optVal = fmap["optional"], let schemaVal = fmap["schema"] else {
                    throw ArcaError.invalidCbor("\(what).fields.\(fk) missing keys")
                }
                _ = try expectBool(optVal, what: "\(what).fields.\(fk).optional")
                try validateValueSchema(schemaVal, depth: depth + 1, what: "\(what).fields.\(fk).schema")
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
            let opts = try array(optsVal, nil, "\(what).options")
            guard opts.count >= 2 else {
                throw ArcaError.invalidCbor("\(what).options requires at least 2 schemas")
            }
            for (i, opt) in opts.enumerated() {
                try validateValueSchema(opt, depth: depth + 1, what: "\(what).options[\(i)]")
            }
        default:
            break
        }
    }

    private static func validateComponentField(_ value: Value, what: String) throws {
        let map = try expectTextKeyMap(value, what: what)
        guard let rawKind = map["kind"] else {
            throw ArcaError.invalidCbor("\(what).kind missing")
        }
        let kind = try text(rawKind, "\(what).kind")
        switch kind {
        case "owned_resource":
            let requiredOwned: Set<String> = ["kind", "primitive", "required", "state_class", "text_policy"]
            let allowedOwned = requiredOwned.union(["allowed_marks", "allowed_inlines"])
            for k in map.keys where !allowedOwned.contains(k) {
                throw ArcaError.invalidCbor("\(what) has unexpected key \(k)")
            }
            for req in requiredOwned where map[req] == nil {
                throw ArcaError.invalidCbor("\(what) missing required key \(req)")
            }
            guard let stateClassVal = map["state_class"],
                  let primitiveVal = map["primitive"],
                  let requiredVal = map["required"],
                  let policyVal = map["text_policy"],
                  try text(stateClassVal, "\(what).state_class") == "replicated",
                  try text(primitiveVal, "\(what).primitive") == "RText" else {
                throw ArcaError.invalidCbor("\(what) has invalid owned_resource shape")
            }
            _ = try expectBool(requiredVal, what: "\(what).required")
            let policy = try text(policyVal, "\(what).text_policy")
            guard policy == "rich" || policy == "plain" else {
                throw ArcaError.invalidCbor("\(what).text_policy must be rich or plain")
            }
            if let marksVal = map["allowed_marks"] {
                let marks = try array(marksVal, nil, "\(what).allowed_marks")
                for (i, m) in marks.enumerated() {
                    let s = try text(m, "\(what).allowed_marks[\(i)]")
                    guard ArcaHostCommandCodec.scopePolicyMarkCatalogKeys.contains(s) else {
                        throw ArcaError.invalidCbor("\(what).allowed_marks[\(i)] invalid mark key \(s)")
                    }
                }
            }
            if let inlinesVal = map["allowed_inlines"] {
                let inlines = try array(inlinesVal, nil, "\(what).allowed_inlines")
                for (i, inl) in inlines.enumerated() {
                    let s = try text(inl, "\(what).allowed_inlines[\(i)]")
                    guard ArcaInlineKind(rawValue: s) != nil else {
                        throw ArcaError.invalidCbor("\(what).allowed_inlines[\(i)] invalid inline kind \(s)")
                    }
                }
            }
        case "profile_state":
            let requiredProfile: Set<String> = ["immutable", "kind", "required", "state_class", "value_schema"]
            let allowedProfile = requiredProfile.union(["unique_among_siblings"])
            for k in map.keys where !allowedProfile.contains(k) {
                throw ArcaError.invalidCbor("\(what) has unexpected key \(k)")
            }
            for req in requiredProfile where map[req] == nil {
                throw ArcaError.invalidCbor("\(what) missing required key \(req)")
            }
            guard let stateClassVal = map["state_class"],
                  let requiredVal = map["required"],
                  let immutableVal = map["immutable"],
                  let schemaVal = map["value_schema"],
                  try text(stateClassVal, "\(what).state_class") == "replicated" else {
                throw ArcaError.invalidCbor("\(what) has invalid profile_state shape")
            }
            _ = try expectBool(requiredVal, what: "\(what).required")
            _ = try expectBool(immutableVal, what: "\(what).immutable")
            if let uas = map["unique_among_siblings"] {
                _ = try expectBool(uas, what: "\(what).unique_among_siblings")
            }
            try validateValueSchema(schemaVal, depth: 1, what: "\(what).value_schema")
        case "profile_map":
            try expectExactKeys(
                map,
                expected: ["key_schema", "kind", "required", "state_class", "value_schema"],
                what: what
            )
            guard let stateClassVal = map["state_class"],
                  let requiredVal = map["required"],
                  let keySchemaVal = map["key_schema"],
                  let valSchemaVal = map["value_schema"],
                  try text(stateClassVal, "\(what).state_class") == "replicated",
                  try expectBool(requiredVal, what: "\(what).required") == false else {
                throw ArcaError.invalidCbor("\(what) has invalid profile_map shape")
            }
            let keyMap = try expectTextKeyMap(keySchemaVal, what: "\(what).key_schema")
            try expectExactKeys(keyMap, expected: ["max_bytes", "type"], what: "\(what).key_schema")
            guard let kTypeVal = keyMap["type"],
                  let kMaxVal = keyMap["max_bytes"],
                  try text(kTypeVal, "\(what).key_schema.type") == "text",
                  try uint(kMaxVal, "\(what).key_schema.max_bytes") <= 512 else {
                throw ArcaError.invalidCbor("\(what).key_schema is invalid")
            }
            try validateValueSchema(valSchemaVal, depth: 1, what: "\(what).value_schema")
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
            guard let stateClassVal = map["state_class"],
                  let requiredVal = map["required"],
                  let immutableVal = map["immutable"],
                  let integrityVal = map["integrity"],
                  let scopePolicyVal = map["scope_policy"],
                  let targetsVal = map["target_definitions"],
                  try text(stateClassVal, "\(what).state_class") == "replicated" else {
                throw ArcaError.invalidCbor("\(what) has invalid reference shape")
            }
            _ = try expectBool(requiredVal, what: "\(what).required")
            _ = try expectBool(immutableVal, what: "\(what).immutable")
            let integrity = try text(integrityVal, "\(what).integrity")
            guard integrity == "strong_local" || integrity == "soft_loadable" else {
                throw ArcaError.invalidCbor("\(what).integrity is invalid")
            }
            let scopePolicy = try text(scopePolicyVal, "\(what).scope_policy")
            guard scopePolicy == "same_scope" || scopePolicy == "same_document" else {
                throw ArcaError.invalidCbor("\(what).scope_policy is invalid")
            }
            let targets = try array(targetsVal, nil, "\(what).target_definitions")
            guard !targets.isEmpty else {
                throw ArcaError.invalidCbor("\(what).target_definitions must be non-empty")
            }
            for (i, target) in targets.enumerated() {
                try validateDefinitionKey(target, what: "\(what).target_definitions[\(i)]")
            }
        case "local":
            try expectExactKeys(map, expected: ["kind", "required", "state_class"], what: what)
            guard let requiredVal = map["required"],
                  let scVal = map["state_class"] else {
                throw ArcaError.invalidCbor("\(what) missing local keys")
            }
            _ = try expectBool(requiredVal, what: "\(what).required")
            let sc = try text(scVal, "\(what).state_class")
            guard sc == "derived" || sc == "user_scoped" || sc == "presence" else {
                throw ArcaError.invalidCbor("\(what).state_class is invalid")
            }
        default:
            throw ArcaError.invalidCbor("\(what).kind is unknown")
        }
    }

    private static func validateComponentDefinitionManifest(
        _ value: Value,
        what: String
    ) throws -> (typeId: String, schemaVersion: UInt64, stateProfile: String) {
        let map = try expectTextKeyMap(value, what: what)
        for req in manifestRequiredKeys where map[req] == nil {
            throw ArcaError.invalidCbor("\(what) missing required key \(req)")
        }
        for k in map.keys where k != "root_placeable" && !manifestRequiredKeys.contains(k) {
            throw ArcaError.invalidCbor("\(what) has unknown key \(k)")
        }
        guard let fmtVal = map["manifest_format"],
              let typeIdVal = map["type_id"],
              let svVal = map["schema_version"],
              let spVal = map["state_profile"],
              let fieldsVal = map["fields"],
              let slotsVal = map["slots"],
              let cmdsVal = map["commands"],
              let anchorsVal = map["anchors"],
              let capsVal = map["capabilities"],
              let migVal = map["migration_policy"] else {
            throw ArcaError.invalidCbor("\(what) missing required entries")
        }
        guard try uint(fmtVal, "\(what).manifest_format") == 1 else {
            throw ArcaError.invalidCbor("\(what).manifest_format must equal 1")
        }
        let typeId = try text(typeIdVal, "\(what).type_id")
        try validateDottedIdentifier(typeId, what: "\(what).type_id")

        let schemaVersion = try uint(svVal, "\(what).schema_version")
        guard (1...UInt64(UInt32.max)).contains(schemaVersion) else {
            throw ArcaError.invalidCbor("\(what).schema_version must be 1..=4294967295")
        }

        let stateProfile = try text(spVal, "\(what).state_profile")
        try validateDottedIdentifier(stateProfile, what: "\(what).state_profile")

        let fieldsMap = try expectTextKeyMap(fieldsVal, what: "\(what).fields")
        for (fname, fval) in fieldsMap {
            try validateFieldIdentifier(fname, what: "\(what).fields.\(fname)")
            try validateComponentField(fval, what: "\(what).fields.\(fname)")
        }

        let slotsMap = try expectTextKeyMap(slotsVal, what: "\(what).slots")
        for (sname, sval) in slotsMap {
            try validateFieldIdentifier(sname, what: "\(what).slots.\(sname)")
            let smap = try expectTextKeyMap(sval, what: "\(what).slots.\(sname)")
            let requiredSlotKeys: Set<String> = ["allowed_definitions", "max", "min"]
            let allowedSlotKeys = requiredSlotKeys.union(["slot_family", "allowed_capabilities"])
            for k in smap.keys where !allowedSlotKeys.contains(k) {
                throw ArcaError.invalidCbor("\(what).slots.\(sname) has unexpected key \(k)")
            }
            for req in requiredSlotKeys where smap[req] == nil {
                throw ArcaError.invalidCbor("\(what).slots.\(sname) missing slot key \(req)")
            }
            guard let allowedVal = smap["allowed_definitions"],
                  let minVal = smap["min"],
                  let maxVal = smap["max"] else {
                throw ArcaError.invalidCbor("\(what).slots.\(sname) missing slot keys")
            }
            let allowed = try array(allowedVal, nil, "\(what).slots.\(sname).allowed_definitions")
            var allowedCapCount = 0
            if let capsVal = smap["allowed_capabilities"] {
                let capItems = try array(capsVal, nil, "\(what).slots.\(sname).allowed_capabilities")
                guard !capItems.isEmpty else {
                    throw ArcaError.invalidCbor("\(what).slots.\(sname).allowed_capabilities must be non-empty when present")
                }
                for (i, cap) in capItems.enumerated() {
                    try validateDottedIdentifier(try text(cap, "\(what).slots.\(sname).allowed_capabilities[\(i)]"), what: "\(what).slots.\(sname).allowed_capabilities[\(i)]")
                }
                allowedCapCount = capItems.count
            }
            guard !allowed.isEmpty || allowedCapCount > 0 else {
                throw ArcaError.invalidCbor("\(what).slots.\(sname) requires non-empty allowed_definitions or allowed_capabilities")
            }
            for (i, adef) in allowed.enumerated() {
                try validateDefinitionKey(adef, what: "\(what).slots.\(sname).allowed_definitions[\(i)]")
            }
            _ = try uint(minVal, "\(what).slots.\(sname).min")
            if case .null = maxVal {
                // unbounded
            } else {
                _ = try uint(maxVal, "\(what).slots.\(sname).max")
            }
            if let familyVal = smap["slot_family"] {
                let fmap = try expectTextKeyMap(familyVal, what: "\(what).slots.\(sname).slot_family")
                try expectExactKeys(
                    fmap,
                    expected: ["key_definition", "key_slot", "prefix"],
                    what: "\(what).slots.\(sname).slot_family"
                )
                guard let pfxVal = fmap["prefix"],
                      let ksVal = fmap["key_slot"],
                      let kdVal = fmap["key_definition"],
                      try text(pfxVal, "\(what).slot_family.prefix") == "cell" else {
                    throw ArcaError.invalidCbor("\(what).slot_family.prefix must equal \"cell\"")
                }
                try validateFieldIdentifier(try text(ksVal, "\(what).slot_family.key_slot"), what: "\(what).slot_family.key_slot")
                try validateDefinitionKey(kdVal, what: "\(what).slot_family.key_definition")
            }
        }

        let commands = try array(cmdsVal, nil, "\(what).commands")
        for (i, cmd) in commands.enumerated() {
            let cmap = try expectTextKeyMap(cmd, what: "\(what).commands[\(i)]")
            try expectExactKeys(
                cmap,
                expected: ["atomic", "name", "runtime_command"],
                what: "\(what).commands[\(i)]"
            )
            guard let nameVal = cmap["name"],
                  let rcVal = cmap["runtime_command"],
                  let atomicVal = cmap["atomic"] else {
                throw ArcaError.invalidCbor("\(what).commands[\(i)] missing keys")
            }
            try validateFieldIdentifier(try text(nameVal, "\(what).commands[\(i)].name"), what: "\(what).commands[\(i)].name")
            _ = try text(rcVal, "\(what).commands[\(i)].runtime_command")
            guard try expectBool(atomicVal, what: "\(what).commands[\(i)].atomic") == true else {
                throw ArcaError.invalidCbor("\(what).commands[\(i)].atomic must equal true")
            }
        }

        let anchors = try array(anchorsVal, nil, "\(what).anchors")
        for (i, anc) in anchors.enumerated() {
            let ancStr = try text(anc, "\(what).anchors[\(i)]")
            guard ancStr == "text_point" || ancStr == "text_range" else {
                throw ArcaError.invalidCbor("\(what).anchors[\(i)] is invalid")
            }
        }

        let caps = try array(capsVal, nil, "\(what).capabilities")
        for (i, cap) in caps.enumerated() {
            _ = try text(cap, "\(what).capabilities[\(i)]")
        }

        guard try text(migVal, "\(what).migration_policy") == "explicit_only" else {
            throw ArcaError.invalidCbor("\(what).migration_policy must equal \"explicit_only\"")
        }
        if let rp = map["root_placeable"] {
            _ = try expectBool(rp, what: "\(what).root_placeable")
        }
        return (typeId: typeId, schemaVersion: schemaVersion, stateProfile: stateProfile)
    }
}
