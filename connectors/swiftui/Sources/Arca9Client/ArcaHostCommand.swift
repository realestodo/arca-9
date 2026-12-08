import CryptoKit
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

/// Closed set of ADR-0027 Tier 3 protected component actions.
public enum ArcaProtectedAction: String, CaseIterable, Equatable, Hashable, Sendable {
    case attach = "attach"
    case create = "create"
    case detach = "detach"
    case move = "move"
    case restore = "restore"
    case setField = "set_field"
    case tombstone = "tombstone"
}

/// Unpinned component definition key (`component-definition-key`: `{ type_id, schema_version }`).
public struct ArcaComponentDefinitionKey: Equatable, Hashable, Sendable {
    public let typeId: String
    public let schemaVersion: UInt32

    public init(typeId: String, schemaVersion: UInt32) {
        self.typeId = typeId
        self.schemaVersion = schemaVersion
    }

    internal static func precedes(_ lhs: ArcaComponentDefinitionKey, _ rhs: ArcaComponentDefinitionKey) -> Bool {
        if lhs.typeId != rhs.typeId {
            return lhs.typeId.utf8.lexicographicallyPrecedes(rhs.typeId.utf8)
        }
        return lhs.schemaVersion < rhs.schemaVersion
    }
}

/// One ADR-0027 Addition B leading-area entry (`scope-root-leading-entry`).
public struct ArcaScopeRootLeadingEntry: Equatable, Sendable {
    public let definition: ArcaComponentDefinitionKey
    public let fieldEquals: [(String, ArcaMarkValue)]
    public let emptyTexts: [String]

    public init(
        definition: ArcaComponentDefinitionKey,
        fieldEquals: [(String, ArcaMarkValue)] = [],
        emptyTexts: [String] = []
    ) {
        self.definition = definition
        self.fieldEquals = fieldEquals
        self.emptyTexts = emptyTexts
    }

    public static func == (lhs: ArcaScopeRootLeadingEntry, rhs: ArcaScopeRootLeadingEntry) -> Bool {
        guard lhs.definition == rhs.definition,
              lhs.emptyTexts == rhs.emptyTexts,
              lhs.fieldEquals.count == rhs.fieldEquals.count else {
            return false
        }
        let sortedL = lhs.fieldEquals.sorted { $0.0.utf8.lexicographicallyPrecedes($1.0.utf8) }
        let sortedR = rhs.fieldEquals.sorted { $0.0.utf8.lexicographicallyPrecedes($1.0.utf8) }
        for (a, b) in zip(sortedL, sortedR) {
            if a.0 != b.0 || a.1 != b.1 {
                return false
            }
        }
        return true
    }
}

/// ADR-0027 Addition B leading-area rule (`scope-root-leading`).
public struct ArcaScopeRootLeading: Equatable, Sendable {
    public let entries: [ArcaScopeRootLeadingEntry]
    public let max: UInt32

    public init(entries: [ArcaScopeRootLeadingEntry], max: UInt32) {
        self.entries = entries
        self.max = max
    }
}

/// ADR-0027 scope-root placement policy (`scope-root-policy`).
public struct ArcaScopeRootPolicy: Equatable, Sendable {
    public let allowedDefinitions: [ArcaComponentDefinitionKey]
    public let allowedCapabilities: [String]
    public let max: UInt32?
    public let leading: ArcaScopeRootLeading?

    public init(
        allowedDefinitions: [ArcaComponentDefinitionKey] = [],
        allowedCapabilities: [String] = [],
        max: UInt32? = nil,
        leading: ArcaScopeRootLeading? = nil
    ) {
        self.allowedDefinitions = allowedDefinitions
        self.allowedCapabilities = allowedCapabilities
        self.max = max
        self.leading = leading
    }
}

/// ADR-0027 Tier 3 protected definition rule (`protected-definition-rule`).
public struct ArcaProtectedDefinitionRule: Equatable, Sendable {
    public let definition: ArcaComponentDefinitionKey
    public let protectedActions: [ArcaProtectedAction]
    public let protectedFields: [String]

    public init(
        definition: ArcaComponentDefinitionKey,
        protectedActions: [ArcaProtectedAction] = [],
        protectedFields: [String] = []
    ) {
        self.definition = definition
        self.protectedActions = protectedActions
        self.protectedFields = protectedFields
    }
}

/// ADR-0027 Tier 4 per-field text policy override (`text-policy-override`).
public struct ArcaTextPolicyOverride: Equatable, Sendable {
    public let definition: ArcaComponentDefinitionKey
    public let field: String
    public let allowedMarks: [String]?
    public let allowedInlines: [ArcaInlineKind]?

    public init(
        definition: ArcaComponentDefinitionKey,
        field: String,
        allowedMarks: [String]? = nil,
        allowedInlines: [ArcaInlineKind]? = nil
    ) {
        self.definition = definition
        self.field = field
        self.allowedMarks = allowedMarks
        self.allowedInlines = allowedInlines
    }
}

/// Canonical `scope-policy-v1` document authoring policy (ADR-0027 SP1).
public struct ArcaScopePolicyV1: Equatable, Sendable {
    public let scopeRoot: ArcaScopeRootPolicy?
    public let protectedDefinitions: [ArcaProtectedDefinitionRule]
    public let textPolicyOverrides: [ArcaTextPolicyOverride]

    public init(
        scopeRoot: ArcaScopeRootPolicy? = nil,
        protectedDefinitions: [ArcaProtectedDefinitionRule] = [],
        textPolicyOverrides: [ArcaTextPolicyOverride] = []
    ) {
        self.scopeRoot = scopeRoot
        self.protectedDefinitions = protectedDefinitions
        self.textPolicyOverrides = textPolicyOverrides
    }
}

/// Expected component lifecycle state in `ArcaHostPrecondition.componentLifecycle` (tag 4, ADR-0029 Item 4).
public enum ArcaComponentLifecycleExpected: UInt64, Equatable, Sendable {
    case attached = 0
    case detached = 1
    case tombstoned = 2
}

/// Commit-time / relay-acceptance precondition (`host-precondition` tags `0..=7`, ADR-0029 Item 4).
public enum ArcaHostPrecondition: Equatable, Sendable {
    /// Tag 0: frontier heads must equal the strictly ascending, unique 32-byte ChangeId set.
    case frontierEquals([ArcaStateHash])
    /// Tag 1: canonical `KernelStateHash` must equal `stateHash`.
    case stateHashEquals(ArcaStateHash)
    /// Tag 2: visible text of `textId` must equal `expectedText`.
    case textEquals(textId: ArcaId, expectedText: String)
    /// Tag 3: plain SHA-256 of canonical `text-view` CBOR bytes must equal `expectedSha256`.
    case textHashEquals(textId: ArcaId, expectedSha256: ArcaStateHash)
    /// Tag 4: component lifecycle must equal `expected`.
    case componentLifecycle(componentId: ArcaId, expected: ArcaComponentLifecycleExpected)
    /// Tag 5: component field/map entry must equal `expected`.
    case fieldValueEquals(componentId: ArcaId, field: String, key: String?, expected: ArcaFieldValue)
    /// Tag 6: ordered attached children of `target` must equal `expectedChildren`.
    case slotChildrenEquals(target: ArcaPlacementTarget, expectedChildren: [ArcaId])
    /// Tag 7: plain SHA-256 of canonical `subtree-view` CBOR bytes must equal `expectedSubtreeSha256`.
    case subtreeHashEquals(
        componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil,
        expectedSubtreeSha256: ArcaStateHash
    )

    public static func == (lhs: ArcaHostPrecondition, rhs: ArcaHostPrecondition) -> Bool {
        do {
            let left = try ArcaHostCommandCodec.encodeHostPrecondition(lhs)
            let right = try ArcaHostCommandCodec.encodeHostPrecondition(rhs)
            return left == right
        } catch {
            return false
        }
    }
}

/// Advisory `arcanine.atomic-group.v1` chunk metadata extracted from `ChangeBody@2` metadata key 255.
public struct ArcaAtomicGroupExtension: Equatable, Sendable {
    public let actorId: ArcaId
    public let groupId: ArcaId
    public let index: UInt32
    public let count: UInt32

    public init(actorId: ArcaId, groupId: ArcaId, index: UInt32, count: UInt32) {
        self.actorId = actorId
        self.groupId = groupId
        self.index = index
        self.count = count
    }
}

/// One step command of the host-command grammar (tags 1 to 13 and 15 to 19).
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
    /// Sets the document scope policy at genesis (tag 19, ADR-0027).
    case setScopePolicy(ArcaScopePolicyV1)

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

/// One decoded host command: a step command, an atomic batch, or a conditional atomic transaction.
public enum ArcaHostCommand: Equatable, Sendable {
    case step(ArcaHostStepCommand)
    case transaction([ArcaHostStepCommand])
    case conditionalTransaction(preconditions: [ArcaHostPrecondition], commands: [ArcaHostStepCommand])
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
    public static let conditionalTransactionTag: UInt64 = 20
    public static let maxHostPreconditions: Int = 64
    public static let maxScopePolicyListEntries: Int = 64
    public static let maxScopePolicyMaxChildren: UInt32 = 65_536
    public static let atomicGroupExtensionKind = "arcanine.atomic-group.v1"

    /// The 14 active formatting mark keys in strictly ascending canonical wire order (ADR-0024 / ADR-0027).
    public static let scopePolicyMarkCatalogKeys: Set<String> = [
        "core.background-color",
        "core.bold",
        "core.code",
        "core.color",
        "core.font-family",
        "core.font-size",
        "core.highlight",
        "core.italic",
        "core.kbd",
        "core.link",
        "core.strikethrough",
        "core.subscript",
        "core.superscript",
        "core.underline",
    ]

    internal typealias Value = ArcaCborCodec.Value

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

    /// Encodes a conditional atomic host transaction (`host-command` tag `20`, ADR-0029 Item 4):
    /// `[20, [preconditions, commands]]`.
    public static func encodeConditionalTransaction(
        preconditions: [ArcaHostPrecondition],
        commands: [ArcaHostStepCommand]
    ) throws -> Data {
        guard !preconditions.isEmpty, preconditions.count <= maxHostPreconditions else {
            throw ArcaError.invalidCbor("Structural: a conditional host transaction holds 1..=\(maxHostPreconditions) preconditions")
        }
        guard !commands.isEmpty else {
            throw ArcaError.invalidCbor("Structural: a conditional host transaction holds at least one command")
        }
        let encodedPreconditions = try preconditions.map { try encodeHostPreconditionValue($0) }
        let encodedCommands = try commands.map { try stepValue($0) }
        return ArcaCborCodec.encodeValue(.array([
            .uint(conditionalTransactionTag),
            .array([.array(encodedPreconditions), .array(encodedCommands)]),
        ]))
    }

    /// Computes plain SHA-256 digest of a canonical `text-view` CBOR payload (`TextHashEquals`).
    public static func computeTextViewHash(_ textViewBytes: Data) -> ArcaStateHash {
        let digest = Data(SHA256.hash(data: textViewBytes))
        return try! ArcaStateHash(data: digest)
    }

    /// Computes plain SHA-256 digest of a canonical `subtree-view` CBOR payload (`SubtreeHashEquals`).
    public static func computeSubtreeViewHash(_ subtreeViewBytes: Data) -> ArcaStateHash {
        let digest = Data(SHA256.hash(data: subtreeViewBytes))
        return try! ArcaStateHash(data: digest)
    }

    /// Encodes one `host-precondition` (tags `0..=7`) as canonical CBOR bytes.
    public static func encodeHostPrecondition(_ precondition: ArcaHostPrecondition) throws -> Data {
        ArcaCborCodec.encodeValue(try encodeHostPreconditionValue(precondition))
    }

    /// Decodes one `host-precondition` (tags `0..=7`) from canonical CBOR bytes.
    public static func decodeHostPrecondition(_ data: Data) throws -> ArcaHostPrecondition {
        try decodeHostPreconditionValue(try ArcaCborCodec.decodeRoot(data))
    }

    internal static func encodeHostPreconditionValue(_ precondition: ArcaHostPrecondition) throws -> Value {
        switch precondition {
        case .frontierEquals(let heads):
            for (prev, next) in zip(heads, heads.dropFirst())
                where !prev.bytes.lexicographicallyPrecedes(next.bytes) {
                throw ArcaError.invalidCbor("Structural: frontier precondition heads must be strictly ascending")
            }
            return .array([.uint(0), .array(heads.map { .bytes($0.data) })])
        case .stateHashEquals(let hash):
            return .array([.uint(1), .bytes(hash.data)])
        case .textEquals(let textId, let expectedText):
            return .array([.uint(2), id(textId), .text(expectedText)])
        case .textHashEquals(let textId, let expectedSha256):
            return .array([.uint(3), id(textId), .bytes(expectedSha256.data)])
        case .componentLifecycle(let componentId, let expected):
            return .array([.uint(4), id(componentId), .uint(expected.rawValue)])
        case .fieldValueEquals(let componentId, let field, let key, let expected):
            let expectedVal: Value
            switch expected {
            case .clear:
                expectedVal = .array([.uint(0)])
            case .set(let inner):
                expectedVal = .array([.uint(1), try canonical(inner)])
            }
            return .array([
                .uint(5),
                id(componentId),
                try fieldName(field, "precondition field"),
                key.map { Value.text($0) } ?? .null,
                expectedVal,
            ])
        case .slotChildrenEquals(let target, let expectedChildren):
            return .array([
                .uint(6),
                placementTargetValue(target),
                .array(expectedChildren.map { id($0) }),
            ])
        case .subtreeHashEquals(let componentId, let includeTexts, let includeComments, let maxDepth, let expectedSubtreeSha256):
            return .array([
                .uint(7),
                id(componentId),
                .bool(includeTexts),
                .bool(includeComments),
                maxDepth.map { Value.uint(UInt64($0)) } ?? .null,
                .bytes(expectedSubtreeSha256.data),
            ])
        }
    }

    internal static func decodeHostPreconditionValue(_ value: Value) throws -> ArcaHostPrecondition {
        let items = try expectArray(value, nil, "host-precondition")
        guard items.count >= 2 else {
            throw ArcaError.invalidCbor("Structural: host-precondition must have at least 2 elements")
        }
        let tag = try expectUInt(items[0], "host-precondition tag")
        switch (tag, items.count) {
        case (0, 2):
            let rawHeads = try expectArray(items[1], nil, "frontier precondition heads")
            var heads: [ArcaStateHash] = []
            heads.reserveCapacity(rawHeads.count)
            for raw in rawHeads {
                guard case .bytes(let b) = raw, b.count == 32 else {
                    throw ArcaError.invalidCbor("Structural: precondition frontier change id must be 32 bytes")
                }
                let h = try ArcaStateHash(data: b)
                if let prev = heads.last, !prev.bytes.lexicographicallyPrecedes(h.bytes) {
                    throw ArcaError.invalidCbor("Structural: frontier precondition heads must be strictly ascending")
                }
                heads.append(h)
            }
            return .frontierEquals(heads)
        case (1, 2):
            guard case .bytes(let b) = items[1], b.count == 32 else {
                throw ArcaError.invalidCbor("Structural: precondition state hash must be 32 bytes")
            }
            return .stateHashEquals(try ArcaStateHash(data: b))
        case (2, 3):
            return .textEquals(
                textId: try expectId(items[1], "precondition text id"),
                expectedText: try expectText(items[2], "precondition text expected")
            )
        case (3, 3):
            guard case .bytes(let b) = items[2], b.count == 32 else {
                throw ArcaError.invalidCbor("Structural: precondition text sha256 must be 32 bytes")
            }
            return .textHashEquals(
                textId: try expectId(items[1], "precondition text id"),
                expectedSha256: try ArcaStateHash(data: b)
            )
        case (4, 3):
            let componentId = try expectId(items[1], "precondition lifecycle component")
            let code = try expectUInt(items[2], "precondition lifecycle kind")
            guard let expected = ArcaComponentLifecycleExpected(rawValue: code) else {
                throw ArcaError.invalidCbor("Structural: precondition component-lifecycle must be 0, 1, or 2")
            }
            return .componentLifecycle(componentId: componentId, expected: expected)
        case (5, 5):
            let componentId = try expectId(items[1], "precondition field component")
            let field = try expectText(items[2], "precondition field")
            _ = try fieldName(field, "precondition field")
            let key: String?
            if case .null = items[3] {
                key = nil
            } else {
                key = try expectText(items[3], "precondition field key")
            }
            let markVal = try expectArray(items[4], nil, "precondition field expected")
            let expected: ArcaFieldValue
            if markVal.count == 1, case .uint(0) = markVal[0] {
                expected = .clear
            } else if markVal.count == 2, case .uint(1) = markVal[0] {
                expected = .set(raw(markVal[1]))
            } else {
                throw ArcaError.invalidCbor("Structural: precondition field value must be [0] or [1, value]")
            }
            return .fieldValueEquals(componentId: componentId, field: field, key: key, expected: expected)
        case (6, 3):
            let target = try placementTarget(items[1])
            let rawChildren = try expectArray(items[2], nil, "precondition slot children")
            let children = try rawChildren.map { try expectId($0, "precondition slot child") }
            return .slotChildrenEquals(target: target, expectedChildren: children)
        case (7, 6):
            let componentId = try expectId(items[1], "precondition subtree component")
            guard case .bool(let incTexts) = items[2] else {
                throw ArcaError.invalidCbor("Structural: subtree precondition include-texts must be a bool")
            }
            guard case .bool(let incComments) = items[3] else {
                throw ArcaError.invalidCbor("Structural: subtree precondition include-comments must be a bool")
            }
            let maxDepth: UInt32?
            if case .null = items[4] {
                maxDepth = nil
            } else {
                let rawDepth = try expectUInt(items[4], "precondition subtree max-depth")
                guard let d = UInt32(exactly: rawDepth) else {
                    throw ArcaError.invalidCbor("Structural: precondition subtree max-depth exceeds u32")
                }
                maxDepth = d
            }
            guard case .bytes(let b) = items[5], b.count == 32 else {
                throw ArcaError.invalidCbor("Structural: precondition subtree sha256 must be 32 bytes")
            }
            return .subtreeHashEquals(
                componentId: componentId,
                includeTexts: incTexts,
                includeComments: incComments,
                maxDepth: maxDepth,
                expectedSubtreeSha256: try ArcaStateHash(data: b)
            )
        default:
            throw ArcaError.invalidCbor("Structural: a host precondition is one of the eight tagged forms (0..=7)")
        }
    }

    /// Extracts advisory `arcanine.atomic-group.v1` chunk metadata from canonical `ChangeBody@2`
    /// bytes (`ChangeMetadata` key `255`), returning `nil` if absent or for unrelated extensions.
    public static func extractAtomicGroupExtension(_ changeBytes: Data) -> ArcaAtomicGroupExtension? {
        let root: Value
        do {
            root = try ArcaCborCodec.decodeRoot(changeBytes)
        } catch {
            return nil
        }
        guard case .array(let items) = root,
              items.count == 9,
              case .bytes(let actorRaw) = items[3],
              actorRaw.count == 16,
              case .map(let metadataEntries) = items[7] else {
            return nil
        }
        let actorId: ArcaId
        do {
            actorId = try ArcaId(data: actorRaw)
        } catch {
            return nil
        }
        guard let extValue = metadataEntries.first(where: {
            if case .uint(255) = $0.0 { return true }
            return false
        })?.1,
              case .map(let extMap) = extValue else {
            return nil
        }
        var kind: String?
        var groupRaw: Data?
        var index: UInt32?
        var count: UInt32?
        for (k, v) in extMap {
            guard case .text(let ks) = k else { continue }
            switch ks {
            case "kind":
                if case .text(let s) = v { kind = s }
            case "group_id":
                if case .bytes(let b) = v { groupRaw = b }
            case "index":
                if case .uint(let u) = v, let u32 = UInt32(exactly: u) { index = u32 }
            case "count":
                if case .uint(let u) = v, let u32 = UInt32(exactly: u) { count = u32 }
            default:
                break
            }
        }
        guard kind == atomicGroupExtensionKind,
              let groupRaw, groupRaw.count == 16,
              let index, let count, count >= 1, index < count else {
            return nil
        }
        let groupId: ArcaId
        do {
            groupId = try ArcaId(data: groupRaw)
        } catch {
            return nil
        }
        return ArcaAtomicGroupExtension(actorId: actorId, groupId: groupId, index: index, count: count)
    }

    // MARK: Scope Policy v1 (ADR-0027, tag 19)

    /// Builds a `setScopePolicy` host step command (tag `19`, ADR-0027).
    public static func setScopePolicyStep(_ policy: ArcaScopePolicyV1) -> ArcaHostStepCommand {
        .setScopePolicy(policy)
    }

    /// Encodes `ArcaScopePolicyV1` directly as canonical `scope-policy-v1` CBOR bytes.
    public static func encodeScopePolicyV1(_ policy: ArcaScopePolicyV1) throws -> Data {
        ArcaCborCodec.encodeValue(try scopePolicyV1ToCborValue(policy))
    }

    /// Strictly decodes canonical `scope-policy-v1` CBOR bytes.
    public static func decodeScopePolicyV1(_ data: Data) throws -> ArcaScopePolicyV1 {
        try decodeScopePolicyV1Value(try ArcaCborCodec.decodeRoot(data))
    }

    private static func validateScopeIdentifier(_ id: String, what: String) throws {
        guard ArcaStateProfile.isIdentifier(id) else {
            throw ArcaError.invalidCbor("Structural: invalid \(what): \(id)")
        }
    }

    private static func validateScopeFieldName(_ name: String, what: String) throws {
        let bytes = Array(name.utf8)
        guard (1...64).contains(bytes.count),
              let first = bytes.first,
              (first >= 0x61 && first <= 0x7a),
              bytes.allSatisfy({ ($0 >= 0x61 && $0 <= 0x7a) || ($0 >= 0x30 && $0 <= 0x39) || $0 == 0x5f }) else {
            throw ArcaError.invalidCbor("Structural: invalid \(what): \(name)")
        }
    }

    private static func validateDefinitionKey(_ key: ArcaComponentDefinitionKey, what: String) throws -> ArcaComponentDefinitionKey {
        try validateScopeIdentifier(key.typeId, what: "\(what).type_id")
        guard key.schemaVersion >= 1 else {
            throw ArcaError.invalidCbor("Structural: \(what).schema_version must be >= 1")
        }
        return key
    }

    private static func definitionKeyToCbor(_ key: ArcaComponentDefinitionKey) -> Value {
        .map([
            (.text("type_id"), .text(key.typeId)),
            (.text("schema_version"), .uint(UInt64(key.schemaVersion))),
        ])
    }

    private static func decodeDefinitionKey(_ value: Value, what: String) throws -> ArcaComponentDefinitionKey {
        let map = try expectTextMap(value, what: what)
        for key in map.keys where key != "type_id" && key != "schema_version" {
            throw ArcaError.invalidCbor("Structural: \(what) contains unknown key \(key)")
        }
        guard let typeVal = map["type_id"], let verVal = map["schema_version"] else {
            throw ArcaError.invalidCbor("Structural: \(what) missing type_id or schema_version")
        }
        let typeId = try expectText(typeVal, "\(what).type_id")
        let rawVer = try expectUInt(verVal, "\(what).schema_version")
        guard let ver = UInt32(exactly: rawVer) else {
            throw ArcaError.invalidCbor("Structural: \(what).schema_version exceeds u32")
        }
        return try validateDefinitionKey(ArcaComponentDefinitionKey(typeId: typeId, schemaVersion: ver), what: what)
    }

    private static func expectTextMap(_ value: Value, what: String) throws -> [String: Value] {
        guard case .map(let entries) = value else {
            throw ArcaError.invalidCbor("Structural: \(what) must be a map")
        }
        var out: [String: Value] = [:]
        out.reserveCapacity(entries.count)
        for (k, v) in entries {
            let ks = try expectText(k, "\(what) key")
            guard out[ks] == nil else {
                throw ArcaError.invalidCbor("Structural: \(what) repeats key \(ks)")
            }
            out[ks] = v
        }
        return out
    }

    private static func decodeSortedUniqueStrings(
        _ value: Value,
        what: String,
        requireNonEmpty: Bool
    ) throws -> [String] {
        let items = try expectArray(value, nil, what)
        if requireNonEmpty && items.isEmpty {
            throw ArcaError.invalidCbor("Structural: \(what) must be non-empty")
        }
        guard items.count <= maxScopePolicyListEntries else {
            throw ArcaError.invalidCbor("Structural: \(what) exceeds \(maxScopePolicyListEntries) entries")
        }
        var out: [String] = []
        out.reserveCapacity(items.count)
        for item in items {
            let s = try expectText(item, what)
            if let prev = out.last, !prev.utf8.lexicographicallyPrecedes(s.utf8) {
                throw ArcaError.invalidCbor("Structural: \(what) must be strictly ascending and unique")
            }
            out.append(s)
        }
        return out
    }

    internal static func scopePolicyV1ToCborValue(_ policy: ArcaScopePolicyV1) throws -> Value {
        var topEntries: [(Value, Value)] = []

        if let root = policy.scopeRoot {
            guard root.allowedDefinitions.count <= maxScopePolicyListEntries else {
                throw ArcaError.invalidCbor("Structural: scope_root.allowed_definitions exceeds \(maxScopePolicyListEntries) entries")
            }
            var sortedDefs = try root.allowedDefinitions.enumerated().map { idx, def in
                try validateDefinitionKey(def, what: "scope_root.allowed_definitions[\(idx)]")
            }
            sortedDefs.sort { ArcaComponentDefinitionKey.precedes($0, $1) }
            for (prev, next) in zip(sortedDefs, sortedDefs.dropFirst()) where prev == next {
                throw ArcaError.invalidCbor("Structural: duplicate definition in scope_root.allowed_definitions")
            }

            var rootEntries: [(Value, Value)] = [
                (.text("allowed_definitions"), .array(sortedDefs.map(definitionKeyToCbor))),
            ]

            if !root.allowedCapabilities.isEmpty {
                guard root.allowedCapabilities.count <= maxScopePolicyListEntries else {
                    throw ArcaError.invalidCbor("Structural: scope_root.allowed_capabilities exceeds \(maxScopePolicyListEntries) entries")
                }
                var sortedCaps = root.allowedCapabilities
                for cap in sortedCaps {
                    try validateScopeIdentifier(cap, what: "capability-id")
                }
                sortedCaps.sort { $0.utf8.lexicographicallyPrecedes($1.utf8) }
                for (prev, next) in zip(sortedCaps, sortedCaps.dropFirst()) where prev == next {
                    throw ArcaError.invalidCbor("Structural: duplicate capability in scope_root.allowed_capabilities")
                }
                rootEntries.append((.text("allowed_capabilities"), .array(sortedCaps.map { .text($0) })))
            }

            if let maxVal = root.max {
                guard maxVal <= maxScopePolicyMaxChildren else {
                    throw ArcaError.invalidCbor("Structural: scope_root.max must be in 0..=\(maxScopePolicyMaxChildren)")
                }
                rootEntries.append((.text("max"), .uint(UInt64(maxVal))))
            }

            if let leading = root.leading {
                guard !leading.entries.isEmpty, leading.entries.count <= maxScopePolicyListEntries else {
                    throw ArcaError.invalidCbor("Structural: scope_root.leading.entries must have 1 to \(maxScopePolicyListEntries) entries")
                }
                guard leading.max >= 1, leading.max <= maxScopePolicyMaxChildren else {
                    throw ArcaError.invalidCbor("Structural: scope_root.leading.max must be in 1..=\(maxScopePolicyMaxChildren)")
                }
                var seenEntries: Set<Data> = []
                var encodedLeadingEntries: [Value] = []
                for (idx, entry) in leading.entries.enumerated() {
                    let def = try validateDefinitionKey(entry.definition, what: "scope_root.leading.entries[\(idx)].definition")
                    guard entry.fieldEquals.count <= maxScopePolicyListEntries else {
                        throw ArcaError.invalidCbor("Structural: scope_root.leading entry field_equals exceeds \(maxScopePolicyListEntries) entries")
                    }
                    var feNames: Set<String> = []
                    var encodedFE: [(Value, Value)] = []
                    for (fk, fv) in entry.fieldEquals {
                        try validateScopeFieldName(fk, what: "scope_root.leading.field_equals")
                        guard feNames.insert(fk).inserted else {
                            throw ArcaError.invalidCbor("Structural: duplicate key in scope_root.leading.field_equals")
                        }
                        encodedFE.append((.text(fk), try canonical(fv)))
                    }
                    guard entry.emptyTexts.count <= maxScopePolicyListEntries else {
                        throw ArcaError.invalidCbor("Structural: scope_root.leading entry empty_texts exceeds \(maxScopePolicyListEntries) entries")
                    }
                    var sortedET = entry.emptyTexts
                    for et in sortedET {
                        try validateScopeFieldName(et, what: "scope_root.leading.empty_texts")
                        guard !feNames.contains(et) else {
                            throw ArcaError.invalidCbor("Structural: scope_root.leading entry field cannot appear in both field_equals and empty_texts")
                        }
                    }
                    sortedET.sort { $0.utf8.lexicographicallyPrecedes($1.utf8) }
                    for (prev, next) in zip(sortedET, sortedET.dropFirst()) where prev == next {
                        throw ArcaError.invalidCbor("Structural: duplicate field in scope_root.leading.empty_texts")
                    }
                    var entryMap: [(Value, Value)] = [
                        (.text("definition"), definitionKeyToCbor(def)),
                    ]
                    if !encodedFE.isEmpty {
                        entryMap.append((.text("field_equals"), .map(encodedFE)))
                    }
                    if !sortedET.isEmpty {
                        entryMap.append((.text("empty_texts"), .array(sortedET.map { .text($0) })))
                    }
                    let entryCbor: Value = .map(entryMap)
                    let entryBytes = ArcaCborCodec.encodeValue(entryCbor)
                    guard seenEntries.insert(entryBytes).inserted else {
                        throw ArcaError.invalidCbor("Structural: duplicate entry in scope_root.leading.entries")
                    }
                    encodedLeadingEntries.append(entryCbor)
                }
                rootEntries.append((
                    .text("leading"),
                    .map([
                        (.text("entries"), .array(encodedLeadingEntries)),
                        (.text("max"), .uint(UInt64(leading.max))),
                    ])
                ))
            }
            topEntries.append((.text("scope_root"), .map(rootEntries)))
        }

        if !policy.protectedDefinitions.isEmpty {
            guard policy.protectedDefinitions.count <= maxScopePolicyListEntries else {
                throw ArcaError.invalidCbor("Structural: protected_definitions exceeds \(maxScopePolicyListEntries) entries")
            }
            var rules = try policy.protectedDefinitions.enumerated().map { idx, rule -> (ArcaComponentDefinitionKey, [String], [String]) in
                let def = try validateDefinitionKey(rule.definition, what: "protected_definitions[\(idx)].definition")
                var actions = rule.protectedActions.map(\.rawValue)
                actions.sort { $0.utf8.lexicographicallyPrecedes($1.utf8) }
                for (prev, next) in zip(actions, actions.dropFirst()) where prev == next {
                    throw ArcaError.invalidCbor("Structural: duplicate action in protected_actions")
                }
                guard rule.protectedFields.count <= maxScopePolicyListEntries else {
                    throw ArcaError.invalidCbor("Structural: protected_fields exceeds \(maxScopePolicyListEntries) entries")
                }
                var fields = rule.protectedFields
                for f in fields {
                    try validateScopeFieldName(f, what: "protected_fields")
                }
                fields.sort { $0.utf8.lexicographicallyPrecedes($1.utf8) }
                for (prev, next) in zip(fields, fields.dropFirst()) where prev == next {
                    throw ArcaError.invalidCbor("Structural: duplicate field in protected_fields")
                }
                guard !actions.isEmpty || !fields.isEmpty else {
                    throw ArcaError.invalidCbor("Structural: protected definition rule must declare at least one action or field")
                }
                return (def, actions, fields)
            }
            rules.sort { ArcaComponentDefinitionKey.precedes($0.0, $1.0) }
            for (prev, next) in zip(rules, rules.dropFirst()) where prev.0 == next.0 {
                throw ArcaError.invalidCbor("Structural: duplicate definition in protected_definitions")
            }
            topEntries.append((
                .text("protected_definitions"),
                .array(rules.map { def, actions, fields in
                    var rMap: [(Value, Value)] = [
                        (.text("definition"), definitionKeyToCbor(def)),
                        (.text("protected_actions"), .array(actions.map { .text($0) })),
                    ]
                    if !fields.isEmpty {
                        rMap.append((.text("protected_fields"), .array(fields.map { .text($0) })))
                    }
                    return .map(rMap)
                })
            ))
        }

        if !policy.textPolicyOverrides.isEmpty {
            guard policy.textPolicyOverrides.count <= maxScopePolicyListEntries else {
                throw ArcaError.invalidCbor("Structural: text_policy_overrides exceeds \(maxScopePolicyListEntries) entries")
            }
            var overrides = try policy.textPolicyOverrides.enumerated().map { idx, ov -> (ArcaComponentDefinitionKey, String, [String]?, [String]?) in
                let def = try validateDefinitionKey(ov.definition, what: "text_policy_overrides[\(idx)].definition")
                try validateScopeFieldName(ov.field, what: "text_policy_overrides[\(idx)].field")
                guard ov.allowedMarks != nil || ov.allowedInlines != nil else {
                    throw ArcaError.invalidCbor("Structural: text policy override must specify allowed_marks or allowed_inlines")
                }
                var sortedMarks: [String]?
                if let rawMarks = ov.allowedMarks {
                    for m in rawMarks where !scopePolicyMarkCatalogKeys.contains(m) {
                        throw ArcaError.invalidCbor("Structural: invalid mark key in text_policy_overrides: \(m)")
                    }
                    var copy = rawMarks
                    copy.sort { $0.utf8.lexicographicallyPrecedes($1.utf8) }
                    for (prev, next) in zip(copy, copy.dropFirst()) where prev == next {
                        throw ArcaError.invalidCbor("Structural: duplicate mark key in text_policy_overrides")
                    }
                    sortedMarks = copy
                }
                var sortedInlines: [String]?
                if let rawInlines = ov.allowedInlines {
                    var copy = rawInlines.map(\.rawValue)
                    copy.sort { $0.utf8.lexicographicallyPrecedes($1.utf8) }
                    for (prev, next) in zip(copy, copy.dropFirst()) where prev == next {
                        throw ArcaError.invalidCbor("Structural: duplicate inline kind in text_policy_overrides")
                    }
                    sortedInlines = copy
                }
                return (def, ov.field, sortedMarks, sortedInlines)
            }
            overrides.sort { lhs, rhs in
                if lhs.0 != rhs.0 {
                    return ArcaComponentDefinitionKey.precedes(lhs.0, rhs.0)
                }
                return lhs.1.utf8.lexicographicallyPrecedes(rhs.1.utf8)
            }
            for (prev, next) in zip(overrides, overrides.dropFirst()) where prev.0 == next.0 && prev.1 == next.1 {
                throw ArcaError.invalidCbor("Structural: duplicate target in text_policy_overrides")
            }
            topEntries.append((
                .text("text_policy_overrides"),
                .array(overrides.map { def, field, marks, inlines in
                    var oMap: [(Value, Value)] = [
                        (.text("definition"), definitionKeyToCbor(def)),
                        (.text("field"), .text(field)),
                    ]
                    if let marks {
                        oMap.append((.text("allowed_marks"), .array(marks.map { .text($0) })))
                    }
                    if let inlines {
                        oMap.append((.text("allowed_inlines"), .array(inlines.map { .text($0) })))
                    }
                    return .map(oMap)
                })
            ))
        }

        guard !topEntries.isEmpty else {
            throw ArcaError.invalidCbor("Structural: scope-policy-v1 must declare at least one rule")
        }
        return .map(topEntries)
    }

    internal static func decodeScopePolicyV1Value(_ value: Value) throws -> ArcaScopePolicyV1 {
        let topMap = try expectTextMap(value, what: "scope-policy-v1")
        guard !topMap.isEmpty else {
            throw ArcaError.invalidCbor("Structural: scope-policy-v1 must not be empty")
        }
        var scopeRoot: ArcaScopeRootPolicy?
        var protectedDefinitions: [ArcaProtectedDefinitionRule] = []
        var textPolicyOverrides: [ArcaTextPolicyOverride] = []

        for (key, val) in topMap {
            switch key {
            case "scope_root":
                let rootMap = try expectTextMap(val, what: "scope-root-policy")
                var allowedDefs: [ArcaComponentDefinitionKey]?
                var allowedCaps: [String] = []
                var maxVal: UInt32?
                var leading: ArcaScopeRootLeading?
                for (rk, rv) in rootMap {
                    switch rk {
                    case "allowed_definitions":
                        let items = try expectArray(rv, nil, "scope_root.allowed_definitions")
                        guard items.count <= maxScopePolicyListEntries else {
                            throw ArcaError.invalidCbor("Structural: scope_root.allowed_definitions exceeds 64 entries")
                        }
                        var defs: [ArcaComponentDefinitionKey] = []
                        for (i, item) in items.enumerated() {
                            let dk = try decodeDefinitionKey(item, what: "scope_root.allowed_definitions[\(i)]")
                            if let prev = defs.last, !ArcaComponentDefinitionKey.precedes(prev, dk) {
                                throw ArcaError.invalidCbor("Structural: scope_root.allowed_definitions must be strictly ascending and unique")
                            }
                            defs.append(dk)
                        }
                        allowedDefs = defs
                    case "allowed_capabilities":
                        let caps = try decodeSortedUniqueStrings(rv, what: "scope_root.allowed_capabilities", requireNonEmpty: true)
                        for cap in caps {
                            try validateScopeIdentifier(cap, what: "capability-id")
                        }
                        allowedCaps = caps
                    case "max":
                        let m = try expectUInt(rv, "scope_root.max")
                        guard m <= UInt64(maxScopePolicyMaxChildren) else {
                            throw ArcaError.invalidCbor("Structural: scope_root.max exceeds \(maxScopePolicyMaxChildren)")
                        }
                        maxVal = UInt32(m)
                    case "leading":
                        let lmap = try expectTextMap(rv, what: "scope-root-leading")
                        var lEntries: [ArcaScopeRootLeadingEntry]?
                        var lMax: UInt32?
                        for (lk, lv) in lmap {
                            switch lk {
                            case "entries":
                                let items = try expectArray(lv, nil, "scope_root.leading.entries")
                                guard !items.isEmpty, items.count <= maxScopePolicyListEntries else {
                                    throw ArcaError.invalidCbor("Structural: scope_root.leading.entries must have 1 to 64 entries")
                                }
                                var seenEntryBytes: Set<Data> = []
                                var parsed: [ArcaScopeRootLeadingEntry] = []
                                for (i, item) in items.enumerated() {
                                    let emap = try expectTextMap(item, what: "scope-root-leading-entry")
                                    var def: ArcaComponentDefinitionKey?
                                    var fieldEq: [(String, ArcaMarkValue)] = []
                                    var feKeys: Set<String> = []
                                    var emptyTexts: [String] = []
                                    for (ek, ev) in emap {
                                        switch ek {
                                        case "definition":
                                            def = try decodeDefinitionKey(ev, what: "scope_root.leading.entries[\(i)].definition")
                                        case "field_equals":
                                            let feMap = try expectTextMap(ev, what: "scope_root.leading.field_equals")
                                            guard !feMap.isEmpty else {
                                                throw ArcaError.invalidCbor("Structural: scope_root.leading.field_equals must be omitted when empty")
                                            }
                                            guard feMap.count <= maxScopePolicyListEntries else {
                                                throw ArcaError.invalidCbor("Structural: scope_root.leading entry field_equals exceeds 64 entries")
                                            }
                                            for (fk, fv) in feMap {
                                                try validateScopeFieldName(fk, what: "scope_root.leading.field_equals")
                                                feKeys.insert(fk)
                                                fieldEq.append((fk, raw(fv)))
                                            }
                                        case "empty_texts":
                                            let names = try decodeSortedUniqueStrings(ev, what: "scope_root.leading.empty_texts", requireNonEmpty: true)
                                            for name in names {
                                                try validateScopeFieldName(name, what: "scope_root.leading.empty_texts")
                                            }
                                            emptyTexts = names
                                        default:
                                            throw ArcaError.invalidCbor("Structural: scope-root-leading-entry contains unknown key \(ek)")
                                        }
                                    }
                                    guard let def else {
                                        throw ArcaError.invalidCbor("Structural: scope-root-leading-entry missing definition")
                                    }
                                    for f in emptyTexts where feKeys.contains(f) {
                                        throw ArcaError.invalidCbor("Structural: scope_root.leading entry field cannot appear in both field_equals and empty_texts")
                                    }
                                    let entryBytes = ArcaCborCodec.encodeValue(item)
                                    guard seenEntryBytes.insert(entryBytes).inserted else {
                                        throw ArcaError.invalidCbor("Structural: duplicate entry in scope_root.leading.entries")
                                    }
                                    parsed.append(ArcaScopeRootLeadingEntry(definition: def, fieldEquals: fieldEq, emptyTexts: emptyTexts))
                                }
                                lEntries = parsed
                            case "max":
                                let m = try expectUInt(lv, "scope_root.leading.max")
                                guard m >= 1, m <= UInt64(maxScopePolicyMaxChildren) else {
                                    throw ArcaError.invalidCbor("Structural: scope_root.leading.max must be in 1..=\(maxScopePolicyMaxChildren)")
                                }
                                lMax = UInt32(m)
                            default:
                                throw ArcaError.invalidCbor("Structural: scope-root-leading contains unknown key \(lk)")
                            }
                        }
                        guard let lEntries, let lMax else {
                            throw ArcaError.invalidCbor("Structural: scope-root-leading missing entries or max")
                        }
                        leading = ArcaScopeRootLeading(entries: lEntries, max: lMax)
                    default:
                        throw ArcaError.invalidCbor("Structural: scope-root-policy contains unknown key \(rk)")
                    }
                }
                guard let allowedDefs else {
                    throw ArcaError.invalidCbor("Structural: scope-root-policy missing allowed_definitions")
                }
                scopeRoot = ArcaScopeRootPolicy(
                    allowedDefinitions: allowedDefs,
                    allowedCapabilities: allowedCaps,
                    max: maxVal,
                    leading: leading
                )
            case "protected_definitions":
                let items = try expectArray(val, nil, "protected_definitions")
                guard !items.isEmpty, items.count <= maxScopePolicyListEntries else {
                    throw ArcaError.invalidCbor("Structural: protected_definitions must have 1 to 64 entries")
                }
                for (i, item) in items.enumerated() {
                    let rmap = try expectTextMap(item, what: "protected-definition-rule")
                    var def: ArcaComponentDefinitionKey?
                    var actions: [ArcaProtectedAction]?
                    var fields: [String] = []
                    for (rk, rv) in rmap {
                        switch rk {
                        case "definition":
                            def = try decodeDefinitionKey(rv, what: "protected_definitions[\(i)].definition")
                        case "protected_actions":
                            let rawActions = try decodeSortedUniqueStrings(rv, what: "protected_actions", requireNonEmpty: false)
                            var parsed: [ArcaProtectedAction] = []
                            for a in rawActions {
                                guard let act = ArcaProtectedAction(rawValue: a) else {
                                    throw ArcaError.invalidCbor("Structural: unknown protected action: \(a)")
                                }
                                parsed.append(act)
                            }
                            actions = parsed
                        case "protected_fields":
                            let fs = try decodeSortedUniqueStrings(rv, what: "protected_fields", requireNonEmpty: true)
                            for f in fs {
                                try validateScopeFieldName(f, what: "protected_fields")
                            }
                            fields = fs
                        default:
                            throw ArcaError.invalidCbor("Structural: protected-definition-rule contains unknown key \(rk)")
                        }
                    }
                    guard let def, let actions else {
                        throw ArcaError.invalidCbor("Structural: protected-definition-rule missing definition or protected_actions")
                    }
                    guard !actions.isEmpty || !fields.isEmpty else {
                        throw ArcaError.invalidCbor("Structural: protected definition rule must declare at least one action or field")
                    }
                    if let prev = protectedDefinitions.last, !ArcaComponentDefinitionKey.precedes(prev.definition, def) {
                        throw ArcaError.invalidCbor("Structural: protected_definitions must be strictly ascending and unique by definition")
                    }
                    protectedDefinitions.append(ArcaProtectedDefinitionRule(definition: def, protectedActions: actions, protectedFields: fields))
                }
            case "text_policy_overrides":
                let items = try expectArray(val, nil, "text_policy_overrides")
                guard !items.isEmpty, items.count <= maxScopePolicyListEntries else {
                    throw ArcaError.invalidCbor("Structural: text_policy_overrides must have 1 to 64 entries")
                }
                for (i, item) in items.enumerated() {
                    let omap = try expectTextMap(item, what: "text-policy-override")
                    var def: ArcaComponentDefinitionKey?
                    var field: String?
                    var allowedMarks: [String]?
                    var allowedInlines: [ArcaInlineKind]?
                    for (ok, ov) in omap {
                        switch ok {
                        case "definition":
                            def = try decodeDefinitionKey(ov, what: "text_policy_overrides[\(i)].definition")
                        case "field":
                            let f = try expectText(ov, "text_policy_overrides[\(i)].field")
                            try validateScopeFieldName(f, what: "text_policy_overrides[\(i)].field")
                            field = f
                        case "allowed_marks":
                            let marks = try decodeSortedUniqueStrings(ov, what: "allowed_marks", requireNonEmpty: false)
                            for m in marks where !scopePolicyMarkCatalogKeys.contains(m) {
                                throw ArcaError.invalidCbor("Structural: invalid mark key in text_policy_overrides: \(m)")
                            }
                            allowedMarks = marks
                        case "allowed_inlines":
                            let inlines = try decodeSortedUniqueStrings(ov, what: "allowed_inlines", requireNonEmpty: false)
                            var parsed: [ArcaInlineKind] = []
                            for kindStr in inlines {
                                guard let kind = ArcaInlineKind(rawValue: kindStr) else {
                                    throw ArcaError.invalidCbor("Structural: invalid inline kind in text_policy_overrides: \(kindStr)")
                                }
                                parsed.append(kind)
                            }
                            allowedInlines = parsed
                        default:
                            throw ArcaError.invalidCbor("Structural: text-policy-override contains unknown key \(ok)")
                        }
                    }
                    guard let def, let field else {
                        throw ArcaError.invalidCbor("Structural: text-policy-override missing definition or field")
                    }
                    guard allowedMarks != nil || allowedInlines != nil else {
                        throw ArcaError.invalidCbor("Structural: text policy override must specify allowed_marks or allowed_inlines")
                    }
                    if let prev = textPolicyOverrides.last {
                        let ordered = prev.definition != def
                            ? ArcaComponentDefinitionKey.precedes(prev.definition, def)
                            : prev.field.utf8.lexicographicallyPrecedes(field.utf8)
                        guard ordered else {
                            throw ArcaError.invalidCbor("Structural: text_policy_overrides must be strictly ascending and unique")
                        }
                    }
                    textPolicyOverrides.append(ArcaTextPolicyOverride(
                        definition: def,
                        field: field,
                        allowedMarks: allowedMarks,
                        allowedInlines: allowedInlines
                    ))
                }
            default:
                throw ArcaError.invalidCbor("Structural: scope-policy-v1 contains unknown key \(key)")
            }
        }
        return ArcaScopePolicyV1(
            scopeRoot: scopeRoot,
            protectedDefinitions: protectedDefinitions,
            textPolicyOverrides: textPolicyOverrides
        )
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
        case .setScopePolicy(let policy):
            return step(19, [try scopePolicyV1ToCborValue(policy)])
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
        if tag == conditionalTransactionTag {
            let pair = try expectArray(items[1], 2, "host conditional transaction")
            let rawPreconditions = try expectArray(pair[0], nil, "host conditional transaction preconditions")
            guard !rawPreconditions.isEmpty, rawPreconditions.count <= maxHostPreconditions else {
                throw ArcaError.invalidCbor("Structural: a conditional host transaction holds 1..=\(maxHostPreconditions) preconditions")
            }
            let members = try expectArray(pair[1], nil, "host conditional transaction commands")
            guard !members.isEmpty else {
                throw ArcaError.invalidCbor("Structural: a conditional host transaction holds at least one command")
            }
            return .conditionalTransaction(
                preconditions: try rawPreconditions.map { try decodeHostPreconditionValue($0) },
                commands: try members.map { try stepOf($0) }
            )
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
        guard tag != conditionalTransactionTag else {
            throw ArcaError.invalidCbor("a conditional host transaction is not a step command")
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
        case 19:
            let p = try payload(1)
            return .setScopePolicy(try decodeScopePolicyV1Value(p[0]))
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
