import Foundation

// Host commands (native-abi 1.0, RM4.5 R5; ADR-0022 decision 5): the closed grammar of generic
// write commands that the C ABI accepts as canonical CBOR (`host-command` in
// schemas/wire-protocol.cddl). This file is pure: it builds and reads bytes and never calls the
// runtime. A connector builds host commands (and offers sugar that builds them) and never emits a
// low-level operation.
//
// Tags 1 to 13 and 15 to 18 are the step commands, in the command order of ADR-0022 decision 5 (tag
// 15, `createRootText`, is the root text creation of decision 2.3; tag 16, `insertInline`, is the
// inline atom of ADR-0024 decision 1); tag 14 is an atomic batch of step commands. A command names existing identities only: a creating command reports the identities
// that it created, and a later step of the same transaction names them from that report (rule I4).
// A text exists only after `createRootText` (or an owning component) created it: a host never
// chooses a text identity, and a text command on any other identity is refused.

/// A definition pinned by content hash (ADR-0022 rule R-c): `[type_id, schema_version, hash]`.
public struct ArcaPinnedDefinitionKey: Equatable, Sendable {
    public let typeId: String
    public let schemaVersion: UInt32
    public let definitionHash: ArcaStateHash

    public init(typeId: String, schemaVersion: UInt32, definitionHash: ArcaStateHash) {
        self.typeId = typeId
        self.schemaVersion = schemaVersion
        self.definitionHash = definitionHash
    }
}

/// One entry of the key list of the effective registry (`registry-keys`, wire-protocol.cddl).
public struct ArcaRegistryKey: Equatable, Sendable {
    public let definitionHash: ArcaStateHash
    public let typeId: String
    public let schemaVersion: UInt32

    public init(definitionHash: ArcaStateHash, typeId: String, schemaVersion: UInt32) {
        self.definitionHash = definitionHash
        self.typeId = typeId
        self.schemaVersion = schemaVersion
    }
}

/// A neighbor of a placement (`block-ref`).
public enum ArcaBlockRef: Equatable, Sendable {
    case start
    case end
    case component(ArcaId)
}

/// A reference of a component to another component (`component-reference`).
public struct ArcaComponentReference: Equatable, Sendable {
    public let targetScope: ArcaId
    public let targetComponent: ArcaId

    public init(targetScope: ArcaId, targetComponent: ArcaId) {
        self.targetScope = targetScope
        self.targetComponent = targetComponent
    }
}

/// The value of `SetField`: a value, or a clear of the field or of one key of a map field.
public enum ArcaFieldValue: Equatable, Sendable {
    case set(ArcaMarkValue)
    case clear
}

/// The three placement commands share one payload.
public enum ArcaPlacementKind: Equatable, Sendable {
    case attach
    case move
    case restore
}

/// The closed set of inline kinds (ADR-0024 decision 1, rule I5): the identifiers of the CDDL rule
/// `inline-kind-id`. An inline atom is one scalar of a text, U+FFFC, with an immutable typed payload.
public enum ArcaInlineKind: String, CaseIterable, Equatable, Sendable {
    case mention = "core.mention"
    case date = "core.date"
    case inlineEquation = "core.inline-equation"
    case footnoteReference = "core.footnote-reference"
}

/// The status of a comment thread (ADR-0024 decision 5, rule K3): the wire values 0 and 1.
public enum ArcaCommentStatus: UInt64, Sendable, Equatable {
    case open = 0
    case resolved = 1
}

/// One step command of the host-command grammar (tags 1 to 13 and 15 to 18).
public enum ArcaHostStepCommand: Equatable, Sendable {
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
    case createComment(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: String,
        quotedContext: String?
    )
    /// Tag 17 (ADR-0024 decision 5, rule K2): one reply to the comment thread `commentId`.
    case appendComment(commentId: ArcaId, body: String, author: String)
    /// Tag 18 (ADR-0024 decision 5, rule K3): one write of the status of a comment thread.
    case setCommentStatus(commentId: ArcaId, status: ArcaCommentStatus)
    case createComponent(
        definition: ArcaPinnedDefinitionKey,
        initialFields: [(String, ArcaMarkValue)],
        references: [(String, ArcaComponentReference)]
    )
    case setField(componentId: ArcaId, field: String, key: String?, value: ArcaFieldValue)
    case appendRegistryDefinitions(definitions: [ArcaMarkValue])
    case place(
        kind: ArcaPlacementKind,
        componentId: ArcaId,
        target: ArcaPlacementTarget,
        before: ArcaBlockRef,
        after: ArcaBlockRef
    )
    case detachComponent(componentId: ArcaId)
    case tombstoneComponent(componentId: ArcaId)
    /// Creates one root text (ADR-0022 decision 2.3, RT1). The payload is empty; the runtime
    /// derives the identity of the text and reports it as created kind `rootText`.
    case createRootText
    /// Inserts one inline atom at the visible gap `scalarIndex` (tag 16, ADR-0024 decision 1): the
    /// payload of `insertText` with the text replaced by the kind and the value.
    case insertInline(textId: ArcaId, scalarIndex: UInt64, kind: ArcaInlineKind, value: ArcaMarkValue)

    public static func == (lhs: ArcaHostStepCommand, rhs: ArcaHostStepCommand) -> Bool {
        // The canonical encoding is the identity of a command: two commands are equal when they
        // encode to the same bytes (a decoded command re-encodes to the bytes that it was read from).
        do {
            let left = try ArcaHostCommandCodec.encodeStep(lhs)
            let right = try ArcaHostCommandCodec.encodeStep(rhs)
            return left == right
        } catch {
            return false
        }
    }
}

/// One decoded host command: a step command or an atomic batch.
public enum ArcaHostCommand: Equatable, Sendable {
    case step(ArcaHostStepCommand)
    case transaction([ArcaHostStepCommand])
}

/// The kind of an identity that a commit or a step created (`created-kind`).
public enum ArcaCreatedKind: UInt8, Equatable, Sendable {
    case component = 0
    case text = 1
    case comment = 2
    case rootText = 3
}

/// An identity that a commit or a step created (ADR-0022 decisions 2.1 and 2.3): a component, an
/// owned text of a component, a comment thread, or a root text. The runtime derives it from the
/// creating operation, so a host reads it from the result and never chooses it.
public struct ArcaCreatedIdentity: Equatable, Sendable {
    public let kind: ArcaCreatedKind
    public let id: ArcaId

    public init(kind: ArcaCreatedKind, id: ArcaId) {
        self.kind = kind
        self.id = id
    }
}

/// Metadata decoded from canonical `canonical-state` or `snapshot-blob` bytes (`schemas/wire-protocol.cddl`).
public struct ArcaSnapshotMetadata: Equatable, Sendable {
    public let documentId: ArcaId
    public let scopeId: ArcaId
    public let actorMax: [ArcaActorMaxEntry]
    public let heads: [ArcaStateHash]

    public init(
        documentId: ArcaId,
        scopeId: ArcaId,
        actorMax: [ArcaActorMaxEntry],
        heads: [ArcaStateHash]
    ) {
        self.documentId = documentId
        self.scopeId = scopeId
        self.actorMax = actorMax
        self.heads = heads
    }
}

/// Causal clock and canonical quarantine coverage decoded from a canonical `snapshot-blob`.
public struct ArcaSnapshotCoverage: Equatable, Sendable {
    public let actorClock: [String: ArcaStateHash]
    public let quarantined: Set<ArcaStateHash>

    public init(actorClock: [String: ArcaStateHash], quarantined: Set<ArcaStateHash>) {
        self.actorClock = actorClock
        self.quarantined = quarantined
    }
}

public enum ArcaHostCommandCodec {
    public static let transactionTag: UInt64 = 14

    private typealias Value = ArcaCborCodec.Value

    // MARK: Encoding

    public static func encodeStep(_ command: ArcaHostStepCommand) throws -> Data {
        ArcaCborCodec.encodeValue(try stepValue(command))
    }

    /// Encodes a non-empty list of step commands as one atomic batch (a `host-transaction`).
    public static func encodeTransaction(_ commands: [ArcaHostStepCommand]) throws -> Data {
        guard !commands.isEmpty else {
            throw ArcaError.invalidCbor("a host transaction holds at least one command")
        }
        let members = try commands.map { try stepValue($0) }
        return ArcaCborCodec.encodeValue(.array([.uint(transactionTag), .array(members)]))
    }

    private static func id(_ value: ArcaId) -> Value {
        .bytes(value.data)
    }

    private static func fieldName(_ name: String, _ what: String) throws -> Value {
        let length = name.utf8.count
        guard (1...64).contains(length) else {
            throw ArcaError.invalidCbor("\(what) must be 1 to 64 bytes")
        }
        return .text(name)
    }

    /// An `ArcaMarkValue` as the canonical value that it encodes to.
    private static func canonical(_ value: ArcaMarkValue) throws -> Value {
        try ArcaCborCodec.decodeRoot(ArcaCborCodec.encodeMarkValue(value))
    }

    private static func blockRefValue(_ ref: ArcaBlockRef) -> Value {
        switch ref {
        case .start:
            return .array([.uint(0)])
        case .end:
            return .array([.uint(1)])
        case .component(let component):
            return .array([.uint(2), id(component)])
        }
    }

    private static func placementTargetValue(_ target: ArcaPlacementTarget) -> Value {
        switch target {
        case .scopeRoot:
            return .array([.uint(0)])
        case .slot(let parent, let slot):
            return .array([.uint(1), id(parent), .text(slot)])
        }
    }

    private static func step(_ tag: UInt64, _ payload: [Value]) -> Value {
        .array([.uint(tag), .array(payload)])
    }

    private static func stepValue(_ command: ArcaHostStepCommand) throws -> Value {
        switch command {
        case .insertText(let textId, let scalarIndex, let text):
            return step(1, [id(textId), .uint(scalarIndex), .text(text)])
        case .deleteText(let textId, let startScalar, let endScalar):
            return step(2, [id(textId), .uint(startScalar), .uint(endScalar)])
        case .setMark(let textId, let startScalar, let endScalar, let key, let value, let boundary):
            return step(3, [
                id(textId), .uint(startScalar), .uint(endScalar), .text(key),
                try canonical(value), .uint(UInt64(boundary.rawValue)),
            ])
        case .clearMark(let textId, let startScalar, let endScalar, let key, let boundary):
            return step(4, [
                id(textId), .uint(startScalar), .uint(endScalar), .text(key),
                .uint(UInt64(boundary.rawValue)),
            ])
        case .createComment(let textId, let startScalar, let endScalar, let body, let createdBy, let quotedContext):
            return step(5, [
                id(textId), .uint(startScalar), .uint(endScalar), .text(body), .text(createdBy),
                quotedContext.map { Value.text($0) } ?? Value.null,
            ])
        case .appendComment(let commentId, let body, let author):
            return step(17, [id(commentId), .text(body), .text(author)])
        case .setCommentStatus(let commentId, let status):
            return step(18, [id(commentId), .uint(status.rawValue)])
        case .createComponent(let definition, let initialFields, let references):
            return step(6, [
                .array([
                    .text(definition.typeId),
                    .uint(UInt64(definition.schemaVersion)),
                    .bytes(definition.definitionHash.data),
                ]),
                .map(try initialFields.map { (try fieldName($0.0, "field name"), try canonical($0.1)) }),
                .map(try references.map { entry in
                    (
                        try fieldName(entry.0, "reference name"),
                        Value.array([id(entry.1.targetScope), id(entry.1.targetComponent)])
                    )
                }),
            ])
        case .setField(let componentId, let field, let key, let value):
            let markValue: Value
            switch value {
            case .set(let inner):
                markValue = .array([.uint(1), try canonical(inner)])
            case .clear:
                markValue = .array([.uint(0)])
            }
            return step(7, [
                id(componentId), try fieldName(field, "field"),
                key.map { Value.text($0) } ?? Value.null, markValue,
            ])
        case .appendRegistryDefinitions(let definitions):
            return step(8, [.array(try definitions.map { try canonical($0) })])
        case .place(let kind, let componentId, let target, let before, let after):
            let tag: UInt64
            switch kind {
            case .attach: tag = 9
            case .move: tag = 10
            case .restore: tag = 13
            }
            return step(tag, [
                id(componentId), placementTargetValue(target),
                blockRefValue(before), blockRefValue(after),
            ])
        case .detachComponent(let componentId):
            return step(11, [id(componentId)])
        case .tombstoneComponent(let componentId):
            return step(12, [id(componentId)])
        case .createRootText:
            return step(15, [])
        case .insertInline(let textId, let scalarIndex, let kind, let value):
            return step(16, [id(textId), .uint(scalarIndex), .text(kind.rawValue), try canonical(value)])
        }
    }

    // MARK: Inline values and steps (ADR-0024 decision 1)

    /// The value of a mention: `ref`, and `label` when given.
    public static func mentionValue(ref: String, label: String?) -> ArcaMarkValue {
        .map([("ref", .text(ref))] + (label.map { [("label", ArcaMarkValue.text($0))] } ?? []))
    }

    /// The value of a date: a canonical date or authored text.
    public static func dateValue(_ value: String) -> ArcaMarkValue {
        .map([("value", .text(value))])
    }

    /// The value of an inline equation: TeX source.
    public static func inlineEquationValue(tex: String) -> ArcaMarkValue {
        .map([("tex", .text(tex))])
    }

    /// The value of a footnote reference: the identifier of its footnote definition.
    public static func footnoteReferenceValue(identifier: String) -> ArcaMarkValue {
        .map([("identifier", .text(identifier))])
    }

    /// The step command that inserts one inline atom of `kind` at a visible gap.
    public static func insertInlineStep(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue
    ) -> ArcaHostStepCommand {
        .insertInline(textId: textId, scalarIndex: scalarIndex, kind: kind, value: value)
    }

    /// The step command that appends one reply to a comment thread (tag 17).
    public static func appendCommentStep(
        commentId: ArcaId,
        body: String,
        author: String
    ) -> ArcaHostStepCommand {
        .appendComment(commentId: commentId, body: body, author: author)
    }

    /// The step command that writes the status of a comment thread (tag 18).
    public static func setCommentStatusStep(
        commentId: ArcaId,
        status: ArcaCommentStatus
    ) -> ArcaHostStepCommand {
        .setCommentStatus(commentId: commentId, status: status)
    }

    /// The closed schema of each inline kind: the text keys, their byte bounds, and whether required
    /// (rule I5). The footnote identifier is `ascii_token` (ADR-0023 decision 4).
    private static func inlineFields(_ kind: ArcaInlineKind) -> [(name: String, min: Int, max: Int, required: Bool, token: Bool)] {
        switch kind {
        case .mention:
            return [("ref", 1, 512, true, false), ("label", 0, 512, false, false)]
        case .date:
            return [("value", 1, 64, true, false)]
        case .inlineEquation:
            return [("tex", 0, 16384, true, false)]
        case .footnoteReference:
            return [("identifier", 1, 64, true, true)]
        }
    }

    /// Rule I5: a value is a map of exactly the text keys of the schema of its kind, each within its
    /// byte bounds and none repeated, every required key present. The runtime applies the same rule
    /// and refuses a failure with `InvalidRange`; this check lets the closed decoder refuse it too.
    internal static func validateInlineValue(_ kind: ArcaInlineKind, _ value: ArcaCborCodec.Value) throws {
        func invalid(_ reason: String) -> ArcaError {
            ArcaError.invalidCbor("InvalidRange: \(kind.rawValue): \(reason)")
        }
        guard case .map(let entries) = value else {
            throw invalid("an inline value must be a map")
        }
        let fields = inlineFields(kind)
        var seen = Set<String>()
        for (key, entry) in entries {
            guard case .text(let name) = key, case .text(let text) = entry else {
                throw invalid("an inline value takes text keys and text values")
            }
            guard let spec = fields.first(where: { $0.name == name }), !seen.contains(name) else {
                throw invalid("key \(name) is outside the schema or repeated")
            }
            let bytes = Array(text.utf8)
            guard (spec.min...spec.max).contains(bytes.count) else {
                throw invalid("\(name) must be \(spec.min) to \(spec.max) bytes")
            }
            if spec.token, bytes.contains(where: { $0 < 0x21 || $0 > 0x7e }) {
                throw invalid("an identifier is ascii_token: printable ASCII without whitespace")
            }
            seen.insert(name)
        }
        for field in fields where field.required && !seen.contains(field.name) {
            throw invalid("\(field.name) is required")
        }
    }

    // MARK: Decoding (the closed reference grammar)

    public static func decode(_ data: Data) throws -> ArcaHostCommand {
        let root = try ArcaCborCodec.decodeRoot(data)
        guard case .array(let items) = root, items.count == 2,
              case .uint(let tag) = items[0] else {
            throw ArcaError.invalidCbor("a host command is [tag, payload]")
        }
        if tag == transactionTag {
            guard case .array(let members) = items[1], !members.isEmpty else {
                throw ArcaError.invalidCbor("a host transaction holds at least one command")
            }
            return .transaction(try members.map { try stepOf($0) })
        }
        return .step(try stepOf(root))
    }

    private static func expectUInt(_ value: Value, _ what: String) throws -> UInt64 {
        guard case .uint(let number) = value else {
            throw ArcaError.invalidCbor("\(what) must be an unsigned integer")
        }
        return number
    }

    private static func expectText(_ value: Value, _ what: String) throws -> String {
        guard case .text(let text) = value else {
            throw ArcaError.invalidCbor("\(what) must be text")
        }
        return text
    }

    private static func expectId(_ value: Value, _ what: String) throws -> ArcaId {
        guard case .bytes(let bytes) = value, bytes.count == 16 else {
            throw ArcaError.invalidCbor("\(what) must be a 16-byte string")
        }
        return try ArcaId(data: bytes)
    }

    private static func expectArray(_ value: Value, _ count: Int?, _ what: String) throws -> [Value] {
        guard case .array(let items) = value, count == nil || items.count == count else {
            throw ArcaError.invalidCbor("\(what) must be an array\(count.map { " of \($0) elements" } ?? "")")
        }
        return items
    }

    private static func boundaryMode(_ value: Value) throws -> ArcaMarkBoundaryMode {
        let code = try expectUInt(value, "boundary mode")
        guard let mode = ArcaMarkBoundaryMode(rawValue: UInt32(truncatingIfNeeded: code)), code <= 2 else {
            throw ArcaError.invalidCbor("boundary mode must be 0, 1, or 2")
        }
        return mode
    }

    private static func blockRef(_ value: Value, _ what: String) throws -> ArcaBlockRef {
        let items = try expectArray(value, nil, what)
        guard let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("\(what) must be [0], [1], or [2, component-id]")
        }
        switch (tag, items.count) {
        case (0, 1): return .start
        case (1, 1): return .end
        case (2, 2): return .component(try expectId(items[1], "\(what) component id"))
        default: throw ArcaError.invalidCbor("\(what) must be [0], [1], or [2, component-id]")
        }
    }

    private static func placementTarget(_ value: Value) throws -> ArcaPlacementTarget {
        let items = try expectArray(value, nil, "placement target")
        guard let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("placement target must be [0] or [1, parent, slot]")
        }
        switch (tag, items.count) {
        case (0, 1): return .scopeRoot
        case (1, 3):
            return .slot(parent: try expectId(items[1], "slot parent id"), slot: try expectText(items[2], "slot"))
        default: throw ArcaError.invalidCbor("placement target must be [0] or [1, parent, slot]")
        }
    }

    private static func raw(_ value: Value) -> ArcaMarkValue {
        .rawCanonicalCbor(ArcaCborCodec.encodeValue(value))
    }

    private static func stepOf(_ value: Value) throws -> ArcaHostStepCommand {
        let items = try expectArray(value, 2, "host step command")
        let tag = try expectUInt(items[0], "host command tag")
        guard tag != transactionTag else {
            throw ArcaError.invalidCbor("a host transaction is not a step command")
        }
        func payload(_ count: Int) throws -> [Value] {
            try expectArray(items[1], count, "host command payload")
        }
        switch tag {
        case 1:
            let p = try payload(3)
            return .insertText(textId: try expectId(p[0], "text id"), scalarIndex: try expectUInt(p[1], "scalar index"), text: try expectText(p[2], "text"))
        case 2:
            let p = try payload(3)
            return .deleteText(
                textId: try expectId(p[0], "text id"),
                startScalar: try expectUInt(p[1], "start scalar"),
                endScalar: try expectUInt(p[2], "end scalar")
            )
        case 3:
            let p = try payload(6)
            return .setMark(
                textId: try expectId(p[0], "text id"),
                startScalar: try expectUInt(p[1], "start scalar"),
                endScalar: try expectUInt(p[2], "end scalar"),
                key: try expectText(p[3], "key"),
                value: raw(p[4]),
                boundary: try boundaryMode(p[5])
            )
        case 4:
            let p = try payload(5)
            return .clearMark(
                textId: try expectId(p[0], "text id"),
                startScalar: try expectUInt(p[1], "start scalar"),
                endScalar: try expectUInt(p[2], "end scalar"),
                key: try expectText(p[3], "key"),
                boundary: try boundaryMode(p[4])
            )
        case 5:
            let p = try payload(6)
            let quoted: String?
            if case .null = p[5] {
                quoted = nil
            } else {
                quoted = try expectText(p[5], "quoted context")
            }
            return .createComment(
                textId: try expectId(p[0], "text id"),
                startScalar: try expectUInt(p[1], "start scalar"),
                endScalar: try expectUInt(p[2], "end scalar"),
                body: try expectText(p[3], "body"),
                createdBy: try expectText(p[4], "created by"),
                quotedContext: quoted
            )
        case 6:
            let p = try payload(3)
            let definition = try expectArray(p[0], 3, "definition key")
            guard case .bytes(let hash) = definition[2] else {
                throw ArcaError.invalidCbor("definition hash must be a 32-byte string")
            }
            guard case .map(let fields) = p[1], case .map(let references) = p[2] else {
                throw ArcaError.invalidCbor("initial fields and references must be maps")
            }
            return .createComponent(
                definition: ArcaPinnedDefinitionKey(
                    typeId: try expectText(definition[0], "type id"),
                    schemaVersion: UInt32(try expectUInt(definition[1], "schema version")),
                    definitionHash: try ArcaStateHash(data: hash)
                ),
                initialFields: try fields.map { (try expectText($0.0, "field name"), raw($0.1)) },
                references: try references.map { entry in
                    let pair = try expectArray(entry.1, 2, "component reference")
                    return (
                        try expectText(entry.0, "reference name"),
                        ArcaComponentReference(
                            targetScope: try expectId(pair[0], "target scope id"),
                            targetComponent: try expectId(pair[1], "target component id")
                        )
                    )
                }
            )
        case 7:
            let p = try payload(4)
            let key: String?
            if case .null = p[2] {
                key = nil
            } else {
                key = try expectText(p[2], "key")
            }
            let markValue = try expectArray(p[3], nil, "field value")
            let value: ArcaFieldValue
            if markValue.count == 1, case .uint(0) = markValue[0] {
                value = .clear
            } else if markValue.count == 2, case .uint(1) = markValue[0] {
                value = .set(raw(markValue[1]))
            } else {
                throw ArcaError.invalidCbor("field value must be [0] or [1, value]")
            }
            return .setField(componentId: try expectId(p[0], "component id"), field: try expectText(p[1], "field"), key: key, value: value)
        case 8:
            let p = try payload(1)
            let definitions = try expectArray(p[0], nil, "definitions")
            guard !definitions.isEmpty else {
                throw ArcaError.invalidCbor("a registry append holds at least one definition")
            }
            return .appendRegistryDefinitions(definitions: definitions.map(raw))
        case 9, 10, 13:
            let p = try payload(4)
            let before = try blockRef(p[2], "before")
            let after = try blockRef(p[3], "after")
            guard ArcaCborCodec.encodeValue(p[2]) != ArcaCborCodec.encodeValue(p[3]) else {
                throw ArcaError.invalidCbor("a placement names different blocks on its two sides")
            }
            return .place(
                kind: tag == 9 ? .attach : (tag == 10 ? .move : .restore),
                componentId: try expectId(p[0], "component id"),
                target: try placementTarget(p[1]),
                before: before,
                after: after
            )
        case 11:
            return .detachComponent(componentId: try expectId(try payload(1)[0], "component id"))
        case 12:
            return .tombstoneComponent(componentId: try expectId(try payload(1)[0], "component id"))
        case 15:
            _ = try payload(0)
            return .createRootText
        case 16:
            let p = try payload(4)
            guard let kind = ArcaInlineKind(rawValue: try expectText(p[2], "inline kind")) else {
                throw ArcaError.invalidCbor("InvalidRange: an inline kind outside the closed set")
            }
            try validateInlineValue(kind, p[3])
            return .insertInline(
                textId: try expectId(p[0], "text id"),
                scalarIndex: try expectUInt(p[1], "scalar index"),
                kind: kind,
                value: raw(p[3])
            )
        case 17:
            let p = try payload(3)
            return .appendComment(
                commentId: try expectId(p[0], "comment id"),
                body: try expectText(p[1], "body"),
                author: try expectText(p[2], "author")
            )
        case 18:
            let p = try payload(2)
            guard let status = ArcaCommentStatus(rawValue: try expectUInt(p[1], "comment status")) else {
                throw ArcaError.invalidCbor("comment status must be 0 or 1")
            }
            return .setCommentStatus(commentId: try expectId(p[0], "comment id"), status: status)
        default:
            throw ArcaError.invalidCbor("unknown host command tag \(tag)")
        }
    }

    // MARK: Created identities and registry keys

    /// Decodes the `created-identities` list of a commit or step result: a definite array of
    /// `[kind, id16]`, kinds 0 to 3 only.
    public static func decodeCreatedIdentities(_ data: Data) throws -> [ArcaCreatedIdentity] {
        let entries = try expectArray(try ArcaCborCodec.decodeRoot(data), nil, "created-identities")
        return try entries.enumerated().map { index, entry in
            let pair = try expectArray(entry, 2, "created-identities[\(index)]")
            let code = try expectUInt(pair[0], "created-kind")
            guard code <= 3, let kind = ArcaCreatedKind(rawValue: UInt8(code)) else {
                throw ArcaError.invalidCbor("created-identities[\(index)] has unknown created-kind \(code)")
            }
            return ArcaCreatedIdentity(kind: kind, id: try expectId(pair[1], "created-identities[\(index)].id"))
        }
    }

    /// Decodes the `registry-keys` list: a definite array of `[definition-hash, type_id,
    /// schema_version]`, sorted by definition hash, each hash once.
    public static func decodeRegistryKeys(_ data: Data) throws -> [ArcaRegistryKey] {
        let entries = try expectArray(try ArcaCborCodec.decodeRoot(data), nil, "registry-keys")
        var keys: [ArcaRegistryKey] = []
        var previous: [UInt8]?
        for (index, entry) in entries.enumerated() {
            let items = try expectArray(entry, 3, "registry-keys[\(index)]")
            guard case .bytes(let hash) = items[0], hash.count == 32 else {
                throw ArcaError.invalidCbor("registry-keys[\(index)] hash must be a 32-byte string")
            }
            let typeId = try expectText(items[1], "registry-keys[\(index)] type id")
            guard (1...128).contains(typeId.utf8.count) else {
                throw ArcaError.invalidCbor("registry-keys[\(index)] type id must be 1 to 128 bytes")
            }
            let version = try expectUInt(items[2], "registry-keys[\(index)] schema version")
            guard version <= UInt64(UInt32.max) else {
                throw ArcaError.invalidCbor("registry-keys[\(index)] schema version is out of range")
            }
            let bytes = Array(hash)
            if let previous, !previous.lexicographicallyPrecedes(bytes) {
                throw ArcaError.invalidCbor("registry-keys must be sorted by definition hash and list each hash once")
            }
            previous = bytes
            keys.append(ArcaRegistryKey(
                definitionHash: try ArcaStateHash(data: hash),
                typeId: typeId,
                schemaVersion: UInt32(version)
            ))
        }
        return keys
    }

    /// Resolves a definition key to the hash that a `CreateComponent` pins (ADR-0022 rule R-c). A key
    /// that two registry entries share is a conflict (rule R-e): the connector never picks one of
    /// the hashes. A key that no entry holds is `unsupportedComponentVersion`.
    public static func resolveDefinition(
        keys: [ArcaRegistryKey],
        typeId: String,
        schemaVersion: UInt32 = 1
    ) throws -> ArcaPinnedDefinitionKey {
        let matches = keys.filter { $0.typeId == typeId && $0.schemaVersion == schemaVersion }
        guard let match = matches.first else {
            throw ArcaError.unsupportedComponentVersion(typeId: typeId, schemaVersion: schemaVersion)
        }
        guard matches.count == 1 else {
            throw ArcaError.definitionKeyConflict(
                typeId: typeId,
                schemaVersion: schemaVersion,
                hashes: matches.map(\.definitionHash)
            )
        }
        return ArcaPinnedDefinitionKey(
            typeId: typeId,
            schemaVersion: schemaVersion,
            definitionHash: match.definitionHash
        )
    }

    /// Extracts `document_id`, `scope_id`, `actor_max`, and `heads` from canonical `canonical-state` CBOR bytes.
    public static func canonicalStateMetadata(ofCanonicalState stateBytes: Data) throws -> ArcaSnapshotMetadata {
        guard case .map(let stateEntries) = try ArcaCborCodec.decodeRoot(stateBytes) else {
            throw ArcaError.invalidCbor("canonical_state must be a CBOR map")
        }
        func field(_ name: String) throws -> Value {
            guard let found = stateEntries.first(where: {
                if case .text(let k) = $0.0 { return k == name }
                return false
            }) else {
                throw ArcaError.invalidCbor("canonical_state is missing \(name)")
            }
            return found.1
        }
        let docId = try expectId(try field("document_id"), "document id")
        let scopeId = try expectId(try field("scope_id"), "scope id")
        guard case .array(let actorMaxItems) = try field("actor_max") else {
            throw ArcaError.invalidCbor("canonical_state.actor_max must be an array")
        }
        guard case .array(let headItems) = try field("heads") else {
            throw ArcaError.invalidCbor("canonical_state.heads must be an array")
        }
        let actorMax = try ArcaWireFrame.decodeActorMaxEntries(actorMaxItems, label: "canonical_state.actor_max")
        let heads = try ArcaWireFrame.decodeHeads(headItems, label: "canonical_state.heads")
        return ArcaSnapshotMetadata(
            documentId: docId,
            scopeId: scopeId,
            actorMax: actorMax,
            heads: heads
        )
    }

    /// Extracts `document_id`, `scope_id`, `actor_max`, and `heads` from canonical `snapshot-blob` CBOR bytes.
    public static func snapshotMetadata(ofSnapshot blob: Data) throws -> ArcaSnapshotMetadata {
        guard case .map(let entries) = try ArcaCborCodec.decodeRoot(blob),
              let state = entries.first(where: {
                  if case .text("canonical_state") = $0.0 { return true }
                  return false
              }),
              case .bytes(let stateBytes) = state.1 else {
            throw ArcaError.invalidCbor("a snapshot blob carries canonical_state byte string")
        }
        return try canonicalStateMetadata(ofCanonicalState: stateBytes)
    }

    /// Extracts `snapshot.actor_clock` (`"<actor_id_hex>:<seq>" -> ChangeId`) and `canonical_state.quarantined`
    /// from canonical `snapshot-blob` CBOR bytes.
    public static func snapshotCoverage(ofSnapshot blob: Data) throws -> ArcaSnapshotCoverage {
        struct SpanEntryInfo {
            let prevInSpan: ArcaStateHash?
        }

        guard case .map(let entries) = try ArcaCborCodec.decodeRoot(blob) else {
            throw ArcaError.invalidCbor("a snapshot blob must be a CBOR map")
        }
        guard let clockEntry = entries.first(where: {
            if case .text("actor_clock") = $0.0 { return true }
            return false
        }), case .array(let actorClockItems) = clockEntry.1 else {
            throw ArcaError.invalidCbor("snapshot.actor_clock must be an array")
        }

        var actorClock: [String: ArcaStateHash] = [:]
        var seenChangeIds = Set<ArcaStateHash>()
        var previousActorBytes: [UInt8]?
        for (streamIndex, streamItem) in actorClockItems.enumerated() {
            let stream = try expectArray(streamItem, 3, "snapshot.actor_clock[\(streamIndex)]")
            let actorId = try expectId(stream[0], "snapshot.actor_clock[\(streamIndex)].actor_id")
            let actorBytes = Array(actorId.data)
            if let previousActorBytes, !previousActorBytes.lexicographicallyPrecedes(actorBytes) {
                throw ArcaError.invalidCbor(
                    "snapshot.actor_clock streams must be strictly ascending by actor_id"
                )
            }
            previousActorBytes = actorBytes

            let spans = try expectArray(stream[1], nil, "snapshot.actor_clock[\(streamIndex)].spans")
            guard !spans.isEmpty else {
                throw ArcaError.invalidCbor("snapshot.actor_clock[\(streamIndex)].spans must not be empty")
            }
            var spanEntries: [UInt64: SpanEntryInfo] = [:]
            var previousSpanEnd: UInt64?
            for (spanIndex, spanItem) in spans.enumerated() {
                let span = try expectArray(
                    spanItem,
                    2,
                    "snapshot.actor_clock[\(streamIndex)].spans[\(spanIndex)]"
                )
                let startSeq = try expectUInt(
                    span[0],
                    "snapshot.actor_clock[\(streamIndex)].spans[\(spanIndex)].start_seq"
                )
                guard startSeq >= 1 else {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].spans[\(spanIndex)].start_seq must be >= 1"
                    )
                }
                guard case .bytes(let changeIdsBytes) = span[1],
                      !changeIdsBytes.isEmpty,
                      changeIdsBytes.count.isMultiple(of: 32) else {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].spans[\(spanIndex)].change_ids must be a non-empty multiple of 32 bytes"
                    )
                }
                let count = changeIdsBytes.count / 32
                let (spanEnd, endOverflow) = startSeq.addingReportingOverflow(UInt64(count - 1))
                guard !endOverflow else {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].spans[\(spanIndex)] overflows UInt64 sequence"
                    )
                }
                if let prevEnd = previousSpanEnd {
                    let (minNext, nextOverflow) = prevEnd.addingReportingOverflow(1)
                    guard !nextOverflow, minNext < startSeq else {
                        throw ArcaError.invalidCbor(
                            "snapshot.actor_clock[\(streamIndex)].spans must be strictly ascending and non-adjacent"
                        )
                    }
                }
                previousSpanEnd = spanEnd

                var prevInSpan: ArcaStateHash?
                for offset in 0..<count {
                    let sequence = startSeq + UInt64(offset)
                    let base = changeIdsBytes.startIndex + (offset * 32)
                    let cidSlice = Data(changeIdsBytes[base ..< (base + 32)])
                    let changeId = try ArcaStateHash(data: cidSlice)
                    guard seenChangeIds.insert(changeId).inserted else {
                        throw ArcaError.invalidCbor("snapshot.actor_clock repeats change_id \(changeId.hex)")
                    }
                    let clockKey = "\(actorId.hex):\(sequence)"
                    guard actorClock[clockKey] == nil else {
                        throw ArcaError.invalidCbor("snapshot.actor_clock repeats \(clockKey)")
                    }
                    actorClock[clockKey] = changeId
                    spanEntries[sequence] = SpanEntryInfo(prevInSpan: prevInSpan)
                    prevInSpan = changeId
                }
            }

            let depOverrides = try expectArray(
                stream[2],
                nil,
                "snapshot.actor_clock[\(streamIndex)].dep_overrides"
            )
            var previousOverrideSeq: UInt64?
            for (overrideIndex, overrideItem) in depOverrides.enumerated() {
                let overrideTuple = try expectArray(
                    overrideItem,
                    3,
                    "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)]"
                )
                let overrideSeq = try expectUInt(
                    overrideTuple[0],
                    "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].seq"
                )
                guard overrideSeq >= 1 else {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].seq must be >= 1"
                    )
                }
                if let prevOverride = previousOverrideSeq, overrideSeq <= prevOverride {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].dep_overrides must be strictly ascending by seq"
                    )
                }
                previousOverrideSeq = overrideSeq
                guard let spanInfo = spanEntries[overrideSeq] else {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].seq must lie within stream spans"
                    )
                }
                guard case .bool(let includePrev) = overrideTuple[1] else {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].include_prev must be a boolean"
                    )
                }
                let extraDeps = try expectArray(
                    overrideTuple[2],
                    nil,
                    "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].extra_deps"
                )
                let totalDeps = extraDeps.count + (includePrev ? 1 : 0)
                guard totalDeps <= 256 else {
                    throw ArcaError.invalidCbor(
                        "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)] exceeds 256 direct dependencies"
                    )
                }
                var extraDepSet = Set<ArcaStateHash>()
                var previousDepBytes: [UInt8]?
                for (depIndex, dep) in extraDeps.enumerated() {
                    guard case .bytes(let depData) = dep, depData.count == 32 else {
                        throw ArcaError.invalidCbor(
                            "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].extra_deps[\(depIndex)] must be 32 bytes"
                        )
                    }
                    let depBytes = Array(depData)
                    if let previousDepBytes, !previousDepBytes.lexicographicallyPrecedes(depBytes) {
                        throw ArcaError.invalidCbor(
                            "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].extra_deps must be strictly ascending and unique"
                        )
                    }
                    previousDepBytes = depBytes
                    extraDepSet.insert(try ArcaStateHash(data: depData))
                }
                if let prevId = spanInfo.prevInSpan {
                    guard !extraDepSet.contains(prevId) else {
                        throw ArcaError.invalidCbor(
                            "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].extra_deps must not contain prev_in_span"
                        )
                    }
                    guard !(includePrev && extraDeps.isEmpty) else {
                        throw ArcaError.invalidCbor(
                            "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)] is redundant with in-span default"
                        )
                    }
                } else {
                    guard !includePrev else {
                        throw ArcaError.invalidCbor(
                            "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)].include_prev must be false at span start"
                        )
                    }
                    guard !extraDeps.isEmpty else {
                        throw ArcaError.invalidCbor(
                            "snapshot.actor_clock[\(streamIndex)].dep_overrides[\(overrideIndex)] is redundant with span-start default"
                        )
                    }
                }
            }
        }

        guard let stateEntry = entries.first(where: {
            if case .text("canonical_state") = $0.0 { return true }
            return false
        }), case .bytes(let stateBytes) = stateEntry.1,
              case .map(let stateEntries) = try ArcaCborCodec.decodeRoot(stateBytes),
              let quarantinedEntry = stateEntries.first(where: {
                  if case .text("quarantined") = $0.0 { return true }
                  return false
              }), case .array(let quarantinedItems) = quarantinedEntry.1 else {
            throw ArcaError.invalidCbor("canonical_state.quarantined must be an array")
        }

        let quarantinedList = try ArcaWireFrame.decodeHeads(
            quarantinedItems,
            label: "canonical_state.quarantined"
        )
        let quarantinedSet = Set(quarantinedList)
        guard quarantinedSet.isDisjoint(with: seenChangeIds) else {
            throw ArcaError.invalidCbor(
                "quarantine_overlap: canonical_state.quarantined overlaps snapshot.actor_clock"
            )
        }
        return ArcaSnapshotCoverage(
            actorClock: actorClock,
            quarantined: quarantinedSet
        )
    }

    /// The scope identifier of a snapshot blob (`snapshot` and `canonical-state` in
    /// schemas/wire-protocol.cddl). A host that opens a runtime from a snapshot reads the scope that
    /// a view reference names (`same_scope`) from the snapshot it restored.
    public static func scopeId(ofSnapshot blob: Data) throws -> ArcaId {
        try snapshotMetadata(ofSnapshot: blob).scopeId
    }

    // MARK: Sugar builders (host commands only)

    /// A `core.paragraph@1` with no initial fields: its rich owned text is empty, and its optional
    /// block styles and list fields are unset.
    public static func createParagraphStep(keys: [ArcaRegistryKey]) throws -> ArcaHostStepCommand {
        .createComponent(
            definition: try resolveDefinition(keys: keys, typeId: "core.paragraph"),
            initialFields: [],
            references: []
        )
    }

    /// A `core.heading@1` whose `level` is a profile-state integer of 1 to 6.
    public static func createHeadingStep(keys: [ArcaRegistryKey], level: UInt8) throws -> ArcaHostStepCommand {
        .createComponent(
            definition: try resolveDefinition(keys: keys, typeId: "core.heading"),
            initialFields: [("level", .int(Int64(level)))],
            references: []
        )
    }

    /// A `core.dataset@1` with `columns` (ADR-0023 rule D1).
    public static func createDatasetStep(
        keys: [ArcaRegistryKey],
        fields: [ArcaDatasetFieldSpec]
    ) throws -> ArcaHostStepCommand {
        .createComponent(
            definition: try resolveDefinition(keys: keys, typeId: "core.dataset"),
            initialFields: [(
                "columns",
                .array(fields.map { field in
                    .map([
                        ("field_id", .text(field.fieldId)),
                        ("type", .text(field.fieldType == .text ? "text" : "int")),
                    ])
                })
            )],
            references: []
        )
    }

    /// The key of a dataset cell: the hexadecimal canonical CBOR of `[row-id, field-id]` (rule D2).
    public static func datasetCellKey(rowId: String, fieldId: String) throws -> String {
        for identifier in [rowId, fieldId] where !(1...64).contains(identifier.utf8.count) {
            throw ArcaError.invalidCbor("a dataset identifier must be 1 to 64 bytes")
        }
        let encoded = ArcaCborCodec.encodeValue(.array([.text(rowId), .text(fieldId)]))
        return encoded.map { String(format: "%02x", $0) }.joined()
    }

    /// A write of one cell of the `cells` map of a dataset (ADR-0023 rules D2 and D3).
    public static func setDatasetCellStep(
        datasetId: ArcaId,
        rowId: String,
        fieldId: String,
        value: ArcaDatasetCellValue
    ) throws -> ArcaHostStepCommand {
        let cell: ArcaMarkValue
        switch value {
        case .text(let text): cell = .text(text)
        case .int(let number): cell = .int(number)
        }
        return .setField(
            componentId: datasetId,
            field: "cells",
            key: try datasetCellKey(rowId: rowId, fieldId: fieldId),
            value: .set(cell)
        )
    }

    /// A `core.table-view@1` over `datasetId` in the scope `scopeId` (ADR-0023 rule V1).
    public static func createTableViewStep(
        keys: [ArcaRegistryKey],
        scopeId: ArcaId,
        datasetId: ArcaId
    ) throws -> ArcaHostStepCommand {
        .createComponent(
            definition: try resolveDefinition(keys: keys, typeId: "core.table-view"),
            initialFields: [],
            references: [("source", ArcaComponentReference(targetScope: scopeId, targetComponent: datasetId))]
        )
    }

    /// A `core.chart-view@1` over `datasetId` with its label and value columns.
    public static func createChartViewStep(
        keys: [ArcaRegistryKey],
        scopeId: ArcaId,
        datasetId: ArcaId,
        labelField: String,
        valueField: String
    ) throws -> ArcaHostStepCommand {
        .createComponent(
            definition: try resolveDefinition(keys: keys, typeId: "core.chart-view"),
            initialFields: [
                ("label_field", .text(labelField)),
                ("value_field", .text(valueField)),
            ],
            references: [("source", ArcaComponentReference(targetScope: scopeId, targetComponent: datasetId))]
        )
    }

    /// The neighbors of a block placed at `blockIndex` among the attached text blocks `order` of the
    /// scope root: `before` is the block at `blockIndex - 1` (or the start) and `after` the block
    /// now at `blockIndex` (or the end). An index beyond the end is an error.
    public static func blockNeighbors(
        order: [ArcaId],
        blockIndex: UInt64
    ) throws -> (before: ArcaBlockRef, after: ArcaBlockRef) {
        guard blockIndex <= UInt64(order.count) else {
            throw ArcaError.invalidCbor("block index \(blockIndex) is outside 0...\(order.count)")
        }
        let index = Int(blockIndex)
        let before: ArcaBlockRef = index == 0 ? .start : .component(order[index - 1])
        let after: ArcaBlockRef = index < order.count ? .component(order[index]) : .end
        return (before, after)
    }

    /// The placement of `componentId` at the scope root between two blocks.
    public static func attachToScopeRootStep(
        componentId: ArcaId,
        before: ArcaBlockRef,
        after: ArcaBlockRef
    ) -> ArcaHostStepCommand {
        .place(kind: .attach, componentId: componentId, target: .scopeRoot, before: before, after: after)
    }
}
