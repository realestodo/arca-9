import Arca9Client
import Arca9SwiftUI
import Foundation

/// Canonical digest entry emitted for each of the 29 cross-language conformance vectors (`F1`).
public struct ArcaConnectorVectorDigest: Codable, Equatable, Sendable {
    public let id: String
    public let kind: String
    public let visibleText: String
    public let stateHashHex: String

    public init(id: String, kind: String, visibleText: String, stateHashHex: String) {
        self.id = id
        self.kind = kind
        self.visibleText = visibleText
        self.stateHashHex = stateHashHex
    }
}

// MARK: - Conformance JSON Schemas

public struct ArcaTextV1VectorFile: Codable, Sendable {
    public struct MarkSpec: Codable, Sendable {
        public let start_scalar: UInt64
        public let end_scalar: UInt64
        public let key: String
        public let value: Bool
        public let boundary_mode: String
    }

    public struct SetupStep: Codable, Sendable {
        public let mark: MarkSpec?
    }

    public struct AnchorSpec: Codable, Sendable {
        public let name: String
        public let scalar_index: UInt64
        public let association: String
    }

    public struct InsertCmd: Codable, Sendable {
        public let scalar_index: UInt64
        public let text: String
    }

    public struct DeleteCmd: Codable, Sendable {
        public let start_scalar: UInt64
        public let end_scalar: UInt64
    }

    public struct BranchCommand: Codable, Sendable {
        public let insert: InsertCmd?
        public let delete: DeleteCmd?
    }

    public struct Branch: Codable, Sendable {
        public let actor: String
        public let commands: [BranchCommand]
    }

    public enum DeliveriesSpec: Codable, Sendable {
        case allPermutations
        case explicit([[Int]])

        public init(from decoder: Decoder) throws {
            let container = try decoder.singleValueContainer()
            if let str = try? container.decode(String.self), str == "all_permutations" {
                self = .allPermutations
                return
            }
            let list = try container.decode([[Int]].self)
            self = .explicit(list)
        }

        public func encode(to encoder: Encoder) throws {
            var container = encoder.singleValueContainer()
            switch self {
            case .allPermutations:
                try container.encode("all_permutations")
            case .explicit(let list):
                try container.encode(list)
            }
        }
    }

    public struct ScalarBoundary: Codable, Equatable, Sendable {
        public let scalar: Int
        public let utf8: Int
        public let utf16: Int
    }

    public struct ExpectedSpec: Codable, Sendable {
        public let visible_text: String?
        public let forbidden_substrings: [String]?
        public let contiguous_runs: [String]?
        public let resolved_scalar_indexes: [String: UInt64]?
        public let change_applied_count: UInt64?
        public let utf8_bytes: Int?
        public let utf16_code_units: Int?
        public let unicode_scalars: Int?
        public let scalar_boundaries: [ScalarBoundary]?
    }

    public struct VectorCase: Codable, Sendable {
        public let id: String
        public let initial: String?
        public let setup: [SetupStep]?
        public let anchors: [AnchorSpec]?
        public let branches: [Branch]?
        public let deliveries: DeliveriesSpec?
        public let expected: ExpectedSpec
    }

    public let format_version: Int
    public let kind: String
    public let cases: [VectorCase]
}

public struct ArcaReplicationV1VectorFile: Codable, Sendable {
    public struct VectorCase: Codable, Sendable {
        public let id: String
    }

    public let format_version: Int
    public let kind: String
    public let cases: [VectorCase]
}

public struct ArcaBinaryV1GoldensVectorFile: Codable, Sendable {
    public struct SnapshotGolden: Codable, Sendable {
        public let id: String
        public let snapshot_blob_hex: String
        public let kernel_state_hash: String
        public let snapshot_blob_hash: String
    }

    public struct CommandCaseGolden: Codable, Sendable {
        public let id: String
        public let change_id: String
        public let outbound_change_cbor_hex: String
        public let patches_cbor_hex: String
        public let post_kernel_state_hash: String
    }

    public struct CommandVectorsSection: Codable, Sendable {
        public let actor_id: String
        public let text_id: String
        public let base_kernel_state_hash: String
        public let base_snapshot_blob_hex: String
        public let cases: [CommandCaseGolden]
    }

    public struct TransactionLifecycleGolden: Codable, Sendable {
        public let id: String
        public let actor_id: String
        public let text_id: String
        public let initial_kernel_state_hash: String
        public let step_1_patches_cbor_hex: String
        public let step_2_patches_cbor_hex: String
        public let step_3_expected_error: String
        public let step_4_patches_cbor_hex: String
        public let committed_change_id: String
        public let committed_outbound_change_cbor_hex: String
        public let committed_patches_cbor_hex: String
        public let post_commit_kernel_state_hash: String
        public let post_commit_visible_text: String
        public let followup_change_id: String
        public let followup_outbound_change_cbor_hex: String
        public let followup_patches_cbor_hex: String
        public let post_followup_kernel_state_hash: String
        public let post_followup_visible_text: String
    }

    public struct AnchorVectorGolden: Codable, Sendable {
        public let id: String
        public let text_id: String
        public let actor_1_id: String
        public let actor_2_id: String
        public let base_change_id: String
        public let base_change_cbor_hex: String
        public let start_anchor_cbor_hex: String
        public let gap_before_anchor_cbor_hex: String
        public let gap_after_anchor_cbor_hex: String
        public let end_anchor_cbor_hex: String
        public let initial_resolved: [UInt64]
        public let concurrent_insert_change_cbor_hex: String
        public let concurrent_insert_apply_patches_cbor_hex: String
        public let post_insert_resolved: [UInt64]
        public let concurrent_delete_change_cbor_hex: String
        public let concurrent_delete_apply_patches_cbor_hex: String
        public let post_delete_resolved: [UInt64]
        public let post_delete_visible_text: String
        public let post_delete_kernel_state_hash: String
    }

    public struct UndoStepGolden: Codable, Sendable {
        public let change_id: String
        public let outbound_change_cbor_hex: String
        public let patches_cbor_hex: String
        public let post_kernel_state_hash: String
    }

    public struct UndoActionGolden: Codable, Sendable {
        public let target_change_id: String
        public let change_id: String
        public let outbound_change_cbor_hex: String
        public let patches_cbor_hex: String
        public let post_kernel_state_hash: String
        public let post_visible_text: String
    }

    public struct UnsupportedUndoGolden: Codable, Sendable {
        public let change_id: String
        public let outbound_change_cbor_hex: String
        public let patches_cbor_hex: String
        public let post_kernel_state_hash: String
        public let expected_error: String
    }

    public struct UndoVectorGolden: Codable, Sendable {
        public let id: String
        public let text_id: String
        public let actor_id: String
        public let setup_insert: UndoStepGolden
        public let target_insert: UndoStepGolden
        public let later_insert: UndoStepGolden
        public let undo: UndoActionGolden
        public let unsupported_delete_target: UnsupportedUndoGolden
    }

    public let snapshots: [SnapshotGolden]
    public let command_vectors: CommandVectorsSection
    public let transaction_lifecycle: [TransactionLifecycleGolden]
    public let anchor_vectors: [AnchorVectorGolden]
    public let undo_vectors: [UndoVectorGolden]
}

public struct ArcaConformanceVectorBundle: Sendable {
    public let textVectors: ArcaTextV1VectorFile
    public let replicationVectors: ArcaReplicationV1VectorFile
    public let binaryGoldens: ArcaBinaryV1GoldensVectorFile

    public init(
        textVectors: ArcaTextV1VectorFile,
        replicationVectors: ArcaReplicationV1VectorFile,
        binaryGoldens: ArcaBinaryV1GoldensVectorFile
    ) {
        self.textVectors = textVectors
        self.replicationVectors = replicationVectors
        self.binaryGoldens = binaryGoldens
    }

    public static func load(fromRepoRoot repoRoot: URL) throws -> ArcaConformanceVectorBundle {
        let vectorsDir = repoRoot
            .appendingPathComponent("tests", isDirectory: true)
            .appendingPathComponent("conformance", isDirectory: true)
            .appendingPathComponent("vectors", isDirectory: true)
        let decoder = JSONDecoder()
        let textData = try Data(contentsOf: vectorsDir.appendingPathComponent("text-v1-cases.json"))
        let repData = try Data(contentsOf: vectorsDir.appendingPathComponent("replication-v1-cases.json"))
        let binData = try Data(contentsOf: vectorsDir.appendingPathComponent("binary-v1-goldens.json"))
        return ArcaConformanceVectorBundle(
            textVectors: try decoder.decode(ArcaTextV1VectorFile.self, from: textData),
            replicationVectors: try decoder.decode(ArcaReplicationV1VectorFile.self, from: repData),
            binaryGoldens: try decoder.decode(ArcaBinaryV1GoldensVectorFile.self, from: binData)
        )
    }
}

// MARK: - Cross-Language Conformance Vector Runner (F1 / F2)

public enum ArcaConformanceRunner {
    private static let baseActorHex = "00000000000000000000000000000001"
    private static let observerActorHex = "00000000000000000000000000000009"

    public static func permutations<T>(_ items: [T]) -> [[T]] {
        guard items.count > 1 else {
            return [items]
        }
        var result: [[T]] = []
        for idx in items.indices {
            var rest = items
            let head = rest.remove(at: idx)
            for tail in permutations(rest) {
                result.append([head] + tail)
            }
        }
        return result
    }

    public static func computeScalarBoundaries(
        _ input: String
    ) -> [ArcaTextV1VectorFile.ScalarBoundary] {
        var boundaries: [ArcaTextV1VectorFile.ScalarBoundary] = [
            .init(scalar: 0, utf8: 0, utf16: 0)
        ]
        var scalar = 0
        var utf8 = 0
        var utf16 = 0
        for s in input.unicodeScalars {
            scalar += 1
            utf8 += s.utf8.count
            utf16 += s.utf16.count
            boundaries.append(.init(scalar: scalar, utf8: utf8, utf16: utf16))
        }
        return boundaries
    }

    public static func formatConnectorDigestsJson(
        _ digests: [ArcaConnectorVectorDigest]
    ) throws -> String {
        let encoder = JSONEncoder()
        var parts: [String] = []
        parts.reserveCapacity(digests.count)
        for d in digests {
            let idJson = String(data: try encoder.encode(d.id), encoding: .utf8)!
            let kindJson = String(data: try encoder.encode(d.kind), encoding: .utf8)!
            let visJson = String(data: try encoder.encode(d.visibleText), encoding: .utf8)!
            let hashJson = String(data: try encoder.encode(d.stateHashHex), encoding: .utf8)!
            parts.append(
                "{\"id\":\(idJson),\"kind\":\(kindJson),\"visibleText\":\(visJson),\"stateHashHex\":\(hashJson)}"
            )
        }
        return "[\(parts.joined(separator: ","))]"
    }

    /// The identity of the root text that a root text creation reports (ADR-0022 decision 2.3,
    /// RT1): a creating command reports it in `created` as kind `.rootText`, and the runner never
    /// chooses one.
    static func createdRootTextId(_ created: [ArcaCreatedIdentity]) throws -> ArcaId {
        guard let first = created.first, first.kind == .rootText else {
            throw ArcaError.conformanceFailure("a root text creation reports its root text")
        }
        return first.id
    }

    /// One change that creates a root text and writes `text` into it at index 0 (the write is left
    /// out when `text` is empty): a transaction whose first step creates the text and whose second
    /// step names the identity that the first step reported. The identity is a function of the actor
    /// and the position of the change, so the same actor gets the same text in every vector that
    /// starts with this change.
    static func commitRootTextWith(
        _ runtime: ArcaRuntimeHandle,
        _ text: String
    ) throws -> (textId: ArcaId, commit: ArcaCommitOutcome) {
        let txHandle = try runtime.beginTransaction(undoable: true)
        do {
            let step = try runtime.executeCommandOutcome(txHandle: txHandle, command: .createRootText)
            let textId = try createdRootTextId(step.created)
            if !text.isEmpty {
                try runtime.executeCommand(
                    txHandle: txHandle,
                    command: .insertText(textId: textId, scalarIndex: 0, text: text)
                )
            }
            return (textId, try runtime.commitTransaction(txHandle: txHandle))
        } catch {
            try? runtime.abortTransaction(txHandle: txHandle)
            throw error
        }
    }

    /// The base document of the concurrent replication vectors: one runtime of the base actor
    /// creates the shared root text (ADR-0022 decision 2.3), and each author and each replica
    /// restores its snapshot, so the changes of the vectors stay concurrent edits of the same text.
    static func sharedTextBase(baseActor: ArcaId) throws -> (snapshotBytes: Data, textId: ArcaId) {
        let base = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: baseActor)
        defer { try? base.close() }
        let created = try commitRootTextWith(base, "")
        return (try base.snapshot().snapshotBlobBytes, created.textId)
    }

    /// Drives all 29 canonical conformance vectors (`9 text-v1` + `5 replication-v1` + `15 binary-v1-*`)
    /// through the SwiftUI connector and Native C ABI v1.
    public static func runConnectorConformanceSuite(
        bundle: ArcaConformanceVectorBundle
    ) throws -> [ArcaConnectorVectorDigest] {
        var digests: [ArcaConnectorVectorDigest] = []
        let zeroId = ArcaId.zero
        let baseActor = try ArcaId(hex: baseActorHex)
        let observerActor = try ArcaId(hex: observerActorHex)

        // 1. Abstract text vectors (`text-v1-cases.json`)
        for vectorCase in bundle.textVectors.cases {
            let id = vectorCase.id
            let initial = vectorCase.initial ?? ""

            if id == "unicode-index-conversion" {
                let utf8Bytes = initial.utf8.count
                let utf16Units = initial.utf16.count
                let scalars = initial.unicodeScalars.count
                try requireEqual(utf8Bytes, vectorCase.expected.utf8_bytes, "\(id):utf8_bytes")
                try requireEqual(utf16Units, vectorCase.expected.utf16_code_units, "\(id):utf16_code_units")
                try requireEqual(scalars, vectorCase.expected.unicode_scalars, "\(id):unicode_scalars")

                let boundaries = computeScalarBoundaries(initial)
                let expectedBoundaries = vectorCase.expected.scalar_boundaries ?? []
                try requireEqual(boundaries, expectedBoundaries, "\(id):scalar_boundaries")

                for boundary in boundaries {
                    let mappedScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(
                        in: initial,
                        utf16Offset: boundary.utf16
                    )
                    try requireEqual(Int(mappedScalar), boundary.scalar, "\(id):utf16ToScalar(\(boundary.utf16))")
                    let mappedUtf16 = ArcaTextInputBridge.scalarIndexToUtf16Offset(
                        in: initial,
                        scalarIndex: UInt64(boundary.scalar)
                    )
                    try requireEqual(mappedUtf16, boundary.utf16, "\(id):scalarToUtf16(\(boundary.scalar))")
                }

                let rt = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: baseActor)
                defer { try? rt.close() }
                // The text is one root text that the first change creates (ADR-0022 decision 2.3).
                let (rootTextId, commit) = try commitRootTextWith(rt, initial)
                for boundary in boundaries {
                    let anchor = try rt.anchorAt(
                        textId: rootTextId,
                        scalarIndex: UInt64(boundary.scalar),
                        association: .beforeConcurrent
                    )
                    let resolved = try rt.resolveAnchor(anchor)
                    try requireEqual(Int(resolved), boundary.scalar, "\(id):resolveAnchor(\(boundary.scalar))")
                }
                digests.append(
                    ArcaConnectorVectorDigest(
                        id: id,
                        kind: "text-v1",
                        visibleText: try rt.visibleText(textId: rootTextId),
                        stateHashHex: commit.stateHash.hex
                    )
                )
                continue
            }

            let baseSnapshotBytes: Data
            let baseVisible: String
            var anchorBlobs: [String: ArcaTextAnchor] = [:]
            var textId = zeroId

            do {
                let base = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: baseActor)
                defer { try? base.close() }
                // The base creates the root text of the vector (ADR-0022 decision 2.3), even when
                // its initial content is empty.
                textId = try commitRootTextWith(base, initial).textId
                for step in vectorCase.setup ?? [] {
                    if let mark = step.mark {
                        let boundary: ArcaMarkBoundaryMode = try parseBoundaryMode(mark.boundary_mode)
                        try base.setMark(
                            textId: textId,
                            startScalar: mark.start_scalar,
                            endScalar: mark.end_scalar,
                            key: mark.key,
                            value: .bool(mark.value),
                            boundary: boundary
                        )
                    }
                }
                for anchorSpec in vectorCase.anchors ?? [] {
                    let assoc = try parseAssociation(anchorSpec.association)
                    anchorBlobs[anchorSpec.name] = try base.anchorAt(
                        textId: textId,
                        scalarIndex: anchorSpec.scalar_index,
                        association: assoc
                    )
                }
                baseSnapshotBytes = try base.snapshot().snapshotBlobBytes
                baseVisible = try base.visibleText(textId: textId)
            }

            var branchChanges: [Data] = []
            for branch in vectorCase.branches ?? [] {
                let branchActor = try ArcaId(hex: branch.actor)
                let brRt = try ArcaRuntimeHandle(snapshotBytes: baseSnapshotBytes, actorId: branchActor)
                defer { try? brRt.close() }
                let cmds: [ArcaCommandSpec] = try branch.commands.map { cmd in
                    if let ins = cmd.insert {
                        return .insertText(
                            textId: textId,
                            scalarIndex: ins.scalar_index,
                            text: ins.text
                        )
                    }
                    if let del = cmd.delete {
                        return .deleteText(
                            textId: textId,
                            startScalar: del.start_scalar,
                            endScalar: del.end_scalar
                        )
                    }
                    throw ArcaError.conformanceFailure("Unsupported command in \(id)")
                }
                let commit = try brRt.transact(undoable: true, commands: cmds)
                branchChanges.append(commit.outboundChangeBytes)
            }

            let indices = Array(branchChanges.indices)
            let deliveries: [[Int]]
            switch vectorCase.deliveries {
            case .allPermutations:
                deliveries = permutations(indices)
            case .explicit(let list):
                deliveries = list
            case nil:
                deliveries = [indices]
            }

            var canonicalHash: String?
            var canonicalVisible: String?

            for delivery in deliveries {
                let replica = try ArcaRuntimeHandle(snapshotBytes: baseSnapshotBytes, actorId: baseActor)
                defer { try? replica.close() }
                var projection = baseVisible
                var acceptedTotal: UInt64 = 0
                for index in delivery {
                    let applied = try replica.applyChange(branchChanges[index])
                    acceptedTotal += applied.acceptedChanges
                    projection = try ArcaTextInputBridge.applyConnectorTextPatches(
                        current: projection,
                        targetTextId: textId,
                        patches: applied.patches
                    )
                    try requireEqual(
                        projection,
                        try replica.visibleText(textId: textId),
                        "\(id):patchProjection"
                    )
                }
                let visible = try replica.visibleText(textId: textId)
                if let expVisible = vectorCase.expected.visible_text {
                    try requireEqual(visible, expVisible, "\(id):visible_text")
                }
                for forbidden in vectorCase.expected.forbidden_substrings ?? [] {
                    try requireCondition(!visible.contains(forbidden), "\(id):forbidden(\(forbidden))")
                }
                for run in vectorCase.expected.contiguous_runs ?? [] {
                    try requireCondition(visible.contains(run), "\(id):contiguous(\(run))")
                }
                if let expectedAnchors = vectorCase.expected.resolved_scalar_indexes {
                    for (name, expectedIdx) in expectedAnchors {
                        guard let anchor = anchorBlobs[name] else {
                            throw ArcaError.conformanceFailure("\(id): missing anchor \(name)")
                        }
                        try requireEqual(
                            try replica.resolveAnchor(anchor),
                            expectedIdx,
                            "\(id):resolveAnchor(\(name))"
                        )
                    }
                }
                if let expApplied = vectorCase.expected.change_applied_count {
                    try requireEqual(acceptedTotal, expApplied, "\(id):change_applied_count")
                }
                let stateHashHex = try replica.stateHash().hex
                if let prev = canonicalHash {
                    try requireEqual(stateHashHex, prev, "\(id):permutationHash")
                } else {
                    canonicalHash = stateHashHex
                    canonicalVisible = visible
                }
            }

            digests.append(
                ArcaConnectorVectorDigest(
                    id: id,
                    kind: "text-v1",
                    visibleText: canonicalVisible ?? "",
                    stateHashHex: canonicalHash ?? ""
                )
            )
        }

        // 2. Abstract replication vectors (`replication-v1-cases.json`)
        for repCase in bundle.replicationVectors.cases {
            let id = repCase.id
            switch id {
            case "child-before-parent":
                let author = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: baseActor)
                defer { try? author.close() }
                let replica = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: observerActor)
                defer { try? replica.close() }

                // The first change of the author creates the root text, so the second change
                // depends on the creation and the replica buffers it until the first change arrives.
                let (textId, a1) = try commitRootTextWith(author, "a1")
                let a2 = try author.insertText(textId: textId, scalarIndex: 2, text: "a2")

                let first = try replica.applyChange(a2.outboundChangeBytes)
                try requireEqual(first.acceptedChanges, 0, "\(id):first.accepted")
                try requireEqual(first.pendingChanges, 1, "\(id):first.pending")
                try requireEqual(first.patches.count, 0, "\(id):first.patches")
                try requireEqual(try replica.visibleText(textId: textId), "", "\(id):first.vis")

                let second = try replica.applyChange(a1.outboundChangeBytes)
                try requireEqual(second.acceptedChanges, 2, "\(id):second.accepted")
                try requireEqual(second.pendingChanges, 0, "\(id):second.pending")
                try requireEqual(try replica.visibleText(textId: textId), "a1a2", "\(id):second.vis")
                try requireEqual(try replica.stateHash(), try author.stateHash(), "\(id):stateHash")

                digests.append(
                    ArcaConnectorVectorDigest(
                        id: id,
                        kind: "replication-v1",
                        visibleText: try replica.visibleText(textId: textId),
                        stateHashHex: try replica.stateHash().hex
                    )
                )

            case "duplicate-change":
                let author = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: baseActor)
                defer { try? author.close() }
                let replica = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: observerActor)
                defer { try? replica.close() }

                let (textId, a1) = try commitRootTextWith(author, "a1")
                let first = try replica.applyChange(a1.outboundChangeBytes)
                try requireEqual(first.acceptedChanges, 1, "\(id):first.accepted")
                try requireEqual(first.pendingChanges, 0, "\(id):first.pending")
                for _ in 0..<2 {
                    let dup = try replica.applyChange(a1.outboundChangeBytes)
                    try requireEqual(dup.acceptedChanges, 0, "\(id):dup.accepted")
                    try requireEqual(dup.pendingChanges, 0, "\(id):dup.pending")
                    try requireEqual(dup.patches.count, 0, "\(id):dup.patches")
                }
                try requireEqual(try replica.visibleText(textId: textId), "a1", "\(id):vis")
                try requireEqual(try replica.stateHash(), try author.stateHash(), "\(id):stateHash")

                digests.append(
                    ArcaConnectorVectorDigest(
                        id: id,
                        kind: "replication-v1",
                        visibleText: try replica.visibleText(textId: textId),
                        stateHashHex: try replica.stateHash().hex
                    )
                )

            case "actor-fork-deterministic-winner":
                let authorA = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: baseActor)
                defer { try? authorA.close() }
                let authorB = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: baseActor)
                defer { try? authorB.close() }
                let r1 = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: observerActor)
                defer { try? r1.close() }
                let r2 = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: observerActor)
                defer { try? r2.close() }

                // Two replicas of one actor create the same root text and fill it differently.
                let (textId, forkA) = try commitRootTextWith(authorA, "fork-alpha")
                let (_, forkB) = try commitRootTextWith(authorB, "fork-beta")
                let (lowBytes, highBytes, lowText): (Data, Data, String) =
                    forkA.changeId.hex < forkB.changeId.hex
                    ? (forkA.outboundChangeBytes, forkB.outboundChangeBytes, "fork-alpha")
                    : (forkB.outboundChangeBytes, forkA.outboundChangeBytes, "fork-beta")

                try r1.applyChange(lowBytes)
                try r1.applyChange(highBytes)
                try r2.applyChange(highBytes)
                try r2.applyChange(lowBytes)

                try requireEqual(try r1.visibleText(textId: textId), lowText, "\(id):r1.vis")
                try requireEqual(try r2.visibleText(textId: textId), lowText, "\(id):r2.vis")
                try requireEqual(try r1.stateHash(), try r2.stateHash(), "\(id):hash")

                digests.append(
                    ArcaConnectorVectorDigest(
                        id: id,
                        kind: "replication-v1",
                        visibleText: try r1.visibleText(textId: textId),
                        stateHashHex: try r1.stateHash().hex
                    )
                )

            case "three-concurrent-change-permutations":
                let actorHexes = [
                    "00000000000000000000000000000001",
                    "00000000000000000000000000000002",
                    "00000000000000000000000000000003",
                ]
                let texts = ["a1", "b1", "c1"]
                let shared = try sharedTextBase(baseActor: baseActor)
                var changes: [Data] = []
                for i in 0..<3 {
                    let rt = try ArcaRuntimeHandle(
                        snapshotBytes: shared.snapshotBytes,
                        actorId: try ArcaId(hex: actorHexes[i])
                    )
                    defer { try? rt.close() }
                    changes.append(try rt.insertText(textId: shared.textId, scalarIndex: 0, text: texts[i]).outboundChangeBytes)
                }
                var expectedHash: String?
                for order in permutations([0, 1, 2]) {
                    let replica = try ArcaRuntimeHandle(snapshotBytes: shared.snapshotBytes, actorId: observerActor)
                    defer { try? replica.close() }
                    var proj = ""
                    for idx in order {
                        let applied = try replica.applyChange(changes[idx])
                        proj = try ArcaTextInputBridge.applyConnectorTextPatches(
                            current: proj,
                            targetTextId: shared.textId,
                            patches: applied.patches
                        )
                    }
                    try requireEqual(proj, "a1b1c1", "\(id):proj")
                    try requireEqual(try replica.visibleText(textId: shared.textId), "a1b1c1", "\(id):vis")
                    let h = try replica.stateHash().hex
                    if let prev = expectedHash {
                        try requireEqual(h, prev, "\(id):hash")
                    } else {
                        expectedHash = h
                    }
                }
                digests.append(
                    ArcaConnectorVectorDigest(
                        id: id,
                        kind: "replication-v1",
                        visibleText: "a1b1c1",
                        stateHashHex: expectedHash ?? ""
                    )
                )

            case "merge-barrier-collapses-frontier":
                let actorHexes = [
                    "00000000000000000000000000000001",
                    "00000000000000000000000000000002",
                    "00000000000000000000000000000003",
                ]
                let texts = ["a1", "b1", "c1"]
                let shared = try sharedTextBase(baseActor: baseActor)
                var changes: [Data] = []
                for i in 0..<3 {
                    let rt = try ArcaRuntimeHandle(
                        snapshotBytes: shared.snapshotBytes,
                        actorId: try ArcaId(hex: actorHexes[i])
                    )
                    defer { try? rt.close() }
                    changes.append(try rt.insertText(textId: shared.textId, scalarIndex: 0, text: texts[i]).outboundChangeBytes)
                }
                let barrierRt = try ArcaRuntimeHandle(
                    snapshotBytes: shared.snapshotBytes,
                    actorId: try ArcaId(hex: "00000000000000000000000000000004")
                )
                defer { try? barrierRt.close() }
                for ch in changes {
                    try barrierRt.applyChange(ch)
                }
                let barrier = try barrierRt.insertText(textId: shared.textId, scalarIndex: 6, text: "!")
                for order in permutations([0, 1, 2]) {
                    let replica = try ArcaRuntimeHandle(snapshotBytes: shared.snapshotBytes, actorId: observerActor)
                    defer { try? replica.close() }
                    for idx in order {
                        try replica.applyChange(changes[idx])
                    }
                    try replica.applyChange(barrier.outboundChangeBytes)
                    try requireEqual(try replica.visibleText(textId: shared.textId), "a1b1c1!", "\(id):vis")
                    try requireEqual(try replica.stateHash(), barrier.stateHash, "\(id):hash")
                }
                digests.append(
                    ArcaConnectorVectorDigest(
                        id: id,
                        kind: "replication-v1",
                        visibleText: "a1b1c1!",
                        stateHashHex: barrier.stateHash.hex
                    )
                )

            default:
                throw ArcaError.conformanceFailure("Unknown replication vector id: \(id)")
            }
        }

        // 3. Binary goldens (`binary-v1-goldens.json`)
        let goldens = bundle.binaryGoldens
        let txGolden = goldens.transaction_lifecycle[0]
        let emptyGolden = try snapshotGolden("empty", in: goldens)
        let populatedGolden = try snapshotGolden("populated", in: goldens)

        // Every golden snapshot restores through the native ABI to its pinned
        // kernel state hash and re-exports byte-identically.
        for snapGolden in goldens.snapshots {
            let restored = try ArcaRuntimeHandle(
                snapshotBytes: try decodeHex(snapGolden.snapshot_blob_hex),
                actorId: observerActor
            )
            defer { try? restored.close() }
            try requireEqual(
                try restored.stateHash().hex,
                snapGolden.kernel_state_hash,
                "\(snapGolden.id):restoredStateHash"
            )
            try requireSnapshotMatchesGolden(
                try restored.snapshot(),
                snapGolden,
                "\(snapGolden.id):reexported"
            )
        }

        do {
            let emptyRt = try ArcaRuntimeHandle(documentId: zeroId, scopeId: zeroId, actorId: baseActor)
            defer { try? emptyRt.close() }
            let stateHashHex = try emptyRt.stateHash().hex
            try requireEqual(
                stateHashHex,
                txGolden.initial_kernel_state_hash,
                "empty-runtime:stateHash"
            )
            try requireSnapshotMatchesGolden(try emptyRt.snapshot(), emptyGolden, "empty-runtime:snapshot")
            digests.append(
                ArcaConnectorVectorDigest(
                    id: "empty-runtime",
                    kind: "binary-v1-snapshot",
                    visibleText: "",
                    stateHashHex: stateHashHex
                )
            )
        }

        do {
            let (popRt, popIdentities) = try buildPopulatedGoldenRuntime()
            defer { try? popRt.close() }
            try requireEqual(
                try popRt.stateHash().hex,
                populatedGolden.kernel_state_hash,
                "populated-authoring:stateHash"
            )
            try requireSnapshotMatchesGolden(try popRt.snapshot(), populatedGolden, "populated-authoring:snapshot")
            let blockOrder = try popRt.textBlockOrder()
            // RM4.5 R2b (J8): the runtime derives the identity of the created paragraph
            // (ADR-0022 decision 2.1) and the host identifier 0x21 is unused, so the order holds one
            // entry that is not the host identifier.
            try requireEqual(blockOrder.count, 1, "populated:textBlockOrder:count")
            try requireEqual(blockOrder[0] == ArcaId(repeating: 0x21), false, "populated:textBlockOrder:hostIdentifierUnused")
            guard let populatedCommentId = popIdentities.commentId else {
                throw ArcaError.conformanceFailure("populated:commentId: the populated document holds a comment")
            }
            try requireEqual(populatedCommentId == ArcaId(repeating: 0x41), false, "populated:commentIdentifierUnused")
            let commentRange = try popRt.resolveCommentRange(commentId: populatedCommentId)
            try requireEqual(commentRange, ArcaScalarRange(start: 2, end: 2), "populated:commentRange")
            let tableProj = try popRt.tableProjection(viewId: popIdentities.tableId)
            try requireEqual(tableProj.rows.count, 1, "populated:tableRows")
            try requireEqual(tableProj.rows[0].cellValue(forField: "name"), .text("Ada"), "populated:tableName")
            try requireEqual(tableProj.rows[0].cellValue(forField: "score"), .int(9), "populated:tableScore")
            let chartProj = try popRt.chartProjection(viewId: popIdentities.chartId)
            try requireEqual(chartProj.points.count, 1, "populated:chartPoints")
            try requireEqual(chartProj.points[0].label, "Ada", "populated:chartLabel")
            try requireEqual(chartProj.points[0].value, 9, "populated:chartValue")

            digests.append(
                ArcaConnectorVectorDigest(
                    id: "populated-authoring",
                    kind: "binary-v1-snapshot",
                    visibleText: try popRt.visibleText(textId: popIdentities.textId),
                    stateHashHex: try popRt.stateHash().hex
                )
            )
        }

        let baseSnapBytes = try decodeHex(goldens.command_vectors.base_snapshot_blob_hex)
        let cmdActor = try ArcaId(hex: goldens.command_vectors.actor_id)
        let baseIdentities = try commandBaseIdentities(
            baseSnapshotBlobHex: goldens.command_vectors.base_snapshot_blob_hex
        )
        // The command vectors name the root text that their base document creates.
        try requireEqual(
            baseIdentities.textId.hex,
            goldens.command_vectors.text_id,
            "command_vectors:textId"
        )
        for cmdCase in goldens.command_vectors.cases {
            let rt = try ArcaRuntimeHandle(snapshotBytes: baseSnapBytes, actorId: cmdActor)
            defer { try? rt.close() }
            try requireEqual(
                try rt.stateHash().hex,
                goldens.command_vectors.base_kernel_state_hash,
                "\(cmdCase.id):baseStateHash"
            )
            let res = try rt.transact(
                undoable: true,
                commands: [try commandForGoldenCase(cmdCase.id, identities: baseIdentities)]
            )
            try requireEqual(res.changeId.hex, cmdCase.change_id, "\(cmdCase.id):changeId")
            try requireEqual(
                encodeHex(res.outboundChangeBytes),
                cmdCase.outbound_change_cbor_hex,
                "\(cmdCase.id):outboundChange"
            )
            try requireEqual(
                encodeHex(res.patchListCbor),
                cmdCase.patches_cbor_hex,
                "\(cmdCase.id):patchesBytes"
            )
            try requireEqual(
                res.stateHash.hex,
                cmdCase.post_kernel_state_hash,
                "\(cmdCase.id):postStateHash"
            )
            digests.append(
                ArcaConnectorVectorDigest(
                    id: cmdCase.id,
                    kind: "binary-v1-command",
                    visibleText: try rt.visibleText(textId: baseIdentities.textId),
                    stateHashHex: res.stateHash.hex
                )
            )
        }

        // Transaction lifecycle golden
        do {
            let txRt = try ArcaRuntimeHandle(
                documentId: zeroId,
                scopeId: zeroId,
                actorId: try ArcaId(hex: txGolden.actor_id)
            )
            defer { try? txRt.close() }
            let txHandle = try txRt.beginTransaction(undoable: true)
            // Step 0 creates the root text and reports its identity (ADR-0022 decision 2.3); the
            // later steps write it.
            let s0 = try txRt.executeCommandOutcome(txHandle: txHandle, command: .createRootText)
            let txTextId = try createdRootTextId(s0.created)
            try requireEqual(txTextId.hex, txGolden.text_id, "txGolden:textId")
            try requireEqual(s0.patches.count, 0, "txGolden:step0")
            let s1 = try txRt.executeCommandOutcome(
                txHandle: txHandle,
                command: .createHeading(level: 1, blockIndex: 0)
            )
            try requireEqual(
                encodeHex(s1.patchListCbor),
                txGolden.step_1_patches_cbor_hex,
                "txGolden:step1"
            )
            let s2 = try txRt.executeCommandOutcome(
                txHandle: txHandle,
                command: .insertText(textId: txTextId, scalarIndex: 0, text: "Hi🌍!")
            )
            try requireEqual(
                encodeHex(s2.patchListCbor),
                txGolden.step_2_patches_cbor_hex,
                "txGolden:step2"
            )
            var step3Failed = false
            do {
                _ = try txRt.executeCommandOutcome(
                    txHandle: txHandle,
                    command: .deleteText(textId: txTextId, startScalar: 2, endScalar: 99)
                )
            } catch ArcaError.abiError(let detail) {
                step3Failed = detail.codeName == txGolden.step_3_expected_error
            }
            try requireCondition(step3Failed, "txGolden:step3Failed")

            let s4 = try txRt.executeCommandOutcome(
                txHandle: txHandle,
                command: .setMark(
                    textId: txTextId,
                    startScalar: 0,
                    endScalar: 3,
                    key: "core.bold",
                    value: .bool(true),
                    boundary: .fixed
                )
            )
            try requireEqual(
                encodeHex(s4.patchListCbor),
                txGolden.step_4_patches_cbor_hex,
                "txGolden:step4"
            )
            let committed = try txRt.commitTransaction(txHandle: txHandle)
            try requireEqual(
                committed.changeId.hex,
                txGolden.committed_change_id,
                "txGolden:committedChangeId"
            )
            try requireEqual(
                encodeHex(committed.outboundChangeBytes),
                txGolden.committed_outbound_change_cbor_hex,
                "txGolden:committedOutbound"
            )
            try requireEqual(
                encodeHex(committed.patchListCbor),
                txGolden.committed_patches_cbor_hex,
                "txGolden:committedPatches"
            )
            try requireEqual(
                committed.stateHash.hex,
                txGolden.post_commit_kernel_state_hash,
                "txGolden:postCommitHash"
            )
            try requireEqual(
                try txRt.visibleText(textId: txTextId),
                txGolden.post_commit_visible_text,
                "txGolden:postCommitText"
            )

            let abortHandle = try txRt.beginTransaction(undoable: true)
            _ = try txRt.executeCommandOutcome(
                txHandle: abortHandle,
                command: .deleteText(textId: txTextId, startScalar: 0, endScalar: 2)
            )
            try txRt.abortTransaction(txHandle: abortHandle)
            try requireEqual(
                try txRt.stateHash().hex,
                txGolden.post_commit_kernel_state_hash,
                "txGolden:postAbortHash"
            )

            let followup = try txRt.insertText(textId: txTextId, scalarIndex: 4, text: "?")
            try requireEqual(
                followup.changeId.hex,
                txGolden.followup_change_id,
                "txGolden:followupChangeId"
            )
            try requireEqual(
                followup.stateHash.hex,
                txGolden.post_followup_kernel_state_hash,
                "txGolden:followupStateHash"
            )
            try requireEqual(
                try txRt.visibleText(textId: txTextId),
                txGolden.post_followup_visible_text,
                "txGolden:followupVisibleText"
            )
            digests.append(
                ArcaConnectorVectorDigest(
                    id: txGolden.id,
                    kind: "binary-v1-transaction",
                    visibleText: try txRt.visibleText(textId: txTextId),
                    stateHashHex: followup.stateHash.hex
                )
            )
        }

        // Anchor vector golden
        do {
            let anchorGolden = goldens.anchor_vectors[0]
            let anchorTextId = try ArcaId(hex: anchorGolden.text_id)
            let rtA = try ArcaRuntimeHandle(
                documentId: zeroId,
                scopeId: zeroId,
                actorId: try ArcaId(hex: anchorGolden.actor_1_id)
            )
            defer { try? rtA.close() }
            let rtB = try ArcaRuntimeHandle(
                documentId: zeroId,
                scopeId: zeroId,
                actorId: try ArcaId(hex: anchorGolden.actor_2_id)
            )
            defer { try? rtB.close() }

            // The base change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
            let baseCommit = try rtA.transact(
                undoable: true,
                commands: [
                    .createRootText,
                    .insertText(textId: anchorTextId, scalarIndex: 0, text: "ab👋cd"),
                ]
            )
            try requireEqual(
                try createdRootTextId(baseCommit.created).hex,
                anchorGolden.text_id,
                "anchorGolden:createdTextId"
            )
            try requireEqual(
                baseCommit.changeId.hex,
                anchorGolden.base_change_id,
                "anchorGolden:baseChangeId"
            )
            try requireEqual(
                encodeHex(baseCommit.outboundChangeBytes),
                anchorGolden.base_change_cbor_hex,
                "anchorGolden:baseChangeCbor"
            )
            try rtB.applyChange(baseCommit.outboundChangeBytes)

            let specs: [(UInt64, ArcaAnchorAssociation, String)] = [
                (0, .afterConcurrent, anchorGolden.start_anchor_cbor_hex),
                (3, .beforeConcurrent, anchorGolden.gap_before_anchor_cbor_hex),
                (3, .afterConcurrent, anchorGolden.gap_after_anchor_cbor_hex),
                (5, .beforeConcurrent, anchorGolden.end_anchor_cbor_hex),
            ]
            var anchors: [ArcaTextAnchor] = []
            for (i, spec) in specs.enumerated() {
                let anchor = try rtA.anchorAt(
                    textId: anchorTextId,
                    scalarIndex: spec.0,
                    association: spec.1
                )
                try requireEqual(encodeHex(anchor.cborBytes), spec.2, "anchorGolden:blob[\(i)]")
                try requireEqual(
                    try rtA.resolveAnchor(anchor),
                    anchorGolden.initial_resolved[i],
                    "anchorGolden:initial[\(i)]"
                )
                anchors.append(anchor)
            }

            let insApplied = try rtA.applyChange(
                try decodeHex(anchorGolden.concurrent_insert_change_cbor_hex)
            )
            try requireEqual(
                encodeHex(insApplied.patchListCbor),
                anchorGolden.concurrent_insert_apply_patches_cbor_hex,
                "anchorGolden:insPatches"
            )
            for (i, anchor) in anchors.enumerated() {
                try requireEqual(
                    try rtA.resolveAnchor(anchor),
                    anchorGolden.post_insert_resolved[i],
                    "anchorGolden:postInsert[\(i)]"
                )
            }

            let delApplied = try rtA.applyChange(
                try decodeHex(anchorGolden.concurrent_delete_change_cbor_hex)
            )
            try requireEqual(
                encodeHex(delApplied.patchListCbor),
                anchorGolden.concurrent_delete_apply_patches_cbor_hex,
                "anchorGolden:delPatches"
            )
            for (i, anchor) in anchors.enumerated() {
                try requireEqual(
                    try rtA.resolveAnchor(anchor),
                    anchorGolden.post_delete_resolved[i],
                    "anchorGolden:postDelete[\(i)]"
                )
            }
            try requireEqual(
                try rtA.visibleText(textId: anchorTextId),
                anchorGolden.post_delete_visible_text,
                "anchorGolden:postDeleteText"
            )
            try requireEqual(
                try rtA.stateHash().hex,
                anchorGolden.post_delete_kernel_state_hash,
                "anchorGolden:postDeleteHash"
            )
            digests.append(
                ArcaConnectorVectorDigest(
                    id: anchorGolden.id,
                    kind: "binary-v1-anchor",
                    visibleText: try rtA.visibleText(textId: anchorTextId),
                    stateHashHex: try rtA.stateHash().hex
                )
            )
        }

        // Undo vector golden
        do {
            let undoGolden = goldens.undo_vectors[0]
            let undoTextId = try ArcaId(hex: undoGolden.text_id)
            let undoRt = try ArcaRuntimeHandle(
                documentId: zeroId,
                scopeId: zeroId,
                actorId: try ArcaId(hex: undoGolden.actor_id)
            )
            defer { try? undoRt.close() }

            // The first change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
            let u1 = try undoRt.transact(
                undoable: true,
                commands: [
                    .createRootText,
                    .insertText(textId: undoTextId, scalarIndex: 0, text: "Hello "),
                ]
            )
            try requireEqual(
                try createdRootTextId(u1.created).hex,
                undoGolden.text_id,
                "undoGolden:createdTextId"
            )
            try requireEqual(u1.changeId.hex, undoGolden.setup_insert.change_id, "undoGolden:u1")
            try requireEqual(
                encodeHex(u1.outboundChangeBytes),
                undoGolden.setup_insert.outbound_change_cbor_hex,
                "undoGolden:u1.outbound"
            )
            try requireEqual(
                encodeHex(u1.patchListCbor),
                undoGolden.setup_insert.patches_cbor_hex,
                "undoGolden:u1.patches"
            )
            try requireEqual(
                u1.stateHash.hex,
                undoGolden.setup_insert.post_kernel_state_hash,
                "undoGolden:u1.stateHash"
            )
            let u2 = try undoRt.insertText(textId: undoTextId, scalarIndex: 6, text: "brave ")
            try requireEqual(u2.changeId.hex, undoGolden.target_insert.change_id, "undoGolden:u2")
            try requireEqual(
                encodeHex(u2.outboundChangeBytes),
                undoGolden.target_insert.outbound_change_cbor_hex,
                "undoGolden:u2.outbound"
            )
            try requireEqual(
                encodeHex(u2.patchListCbor),
                undoGolden.target_insert.patches_cbor_hex,
                "undoGolden:u2.patches"
            )
            try requireEqual(
                u2.stateHash.hex,
                undoGolden.target_insert.post_kernel_state_hash,
                "undoGolden:u2.stateHash"
            )
            let u3 = try undoRt.insertText(textId: undoTextId, scalarIndex: 12, text: "world")
            try requireEqual(u3.changeId.hex, undoGolden.later_insert.change_id, "undoGolden:u3")
            try requireEqual(
                encodeHex(u3.outboundChangeBytes),
                undoGolden.later_insert.outbound_change_cbor_hex,
                "undoGolden:u3.outbound"
            )
            try requireEqual(
                encodeHex(u3.patchListCbor),
                undoGolden.later_insert.patches_cbor_hex,
                "undoGolden:u3.patches"
            )
            try requireEqual(
                u3.stateHash.hex,
                undoGolden.later_insert.post_kernel_state_hash,
                "undoGolden:u3.stateHash"
            )

            let undone = try undoRt.undoChange(targetChangeId: u2.changeId)
            try requireEqual(undone.changeId.hex, undoGolden.undo.change_id, "undoGolden:undoChangeId")
            try requireEqual(
                encodeHex(undone.outboundChangeBytes),
                undoGolden.undo.outbound_change_cbor_hex,
                "undoGolden:undoOutbound"
            )
            try requireEqual(
                encodeHex(undone.patchListCbor),
                undoGolden.undo.patches_cbor_hex,
                "undoGolden:undoPatches"
            )
            try requireEqual(
                undone.stateHash.hex,
                undoGolden.undo.post_kernel_state_hash,
                "undoGolden:undoStateHash"
            )
            let postUndoVisible = try undoRt.visibleText(textId: undoTextId)
            try requireEqual(
                postUndoVisible,
                undoGolden.undo.post_visible_text,
                "undoGolden:undoVisibleText"
            )

            let del = try undoRt.deleteText(textId: undoTextId, startScalar: 5, endScalar: 11)
            try requireEqual(
                del.changeId.hex,
                undoGolden.unsupported_delete_target.change_id,
                "undoGolden:delChangeId"
            )
            try requireEqual(
                encodeHex(del.outboundChangeBytes),
                undoGolden.unsupported_delete_target.outbound_change_cbor_hex,
                "undoGolden:delOutbound"
            )
            try requireEqual(
                encodeHex(del.patchListCbor),
                undoGolden.unsupported_delete_target.patches_cbor_hex,
                "undoGolden:delPatches"
            )
            try requireEqual(
                del.stateHash.hex,
                undoGolden.unsupported_delete_target.post_kernel_state_hash,
                "undoGolden:delStateHash"
            )
            var unsupportedRejected = false
            do {
                _ = try undoRt.undoChange(targetChangeId: del.changeId)
            } catch ArcaError.abiError(let detail) {
                unsupportedRejected = detail.codeName == undoGolden.unsupported_delete_target.expected_error
            }
            try requireCondition(unsupportedRejected, "undoGolden:UnsupportedUndo")

            // The digest pins one state, the state after the later delete, so the visible text is
            // sampled there too (RM4.7 review fix, X7); the text after the undo was checked against
            // the vector above.
            digests.append(
                ArcaConnectorVectorDigest(
                    id: undoGolden.id,
                    kind: "binary-v1-undo",
                    visibleText: try undoRt.visibleText(textId: undoTextId),
                    stateHashHex: del.stateHash.hex
                )
            )
        }

        return digests
    }

    // MARK: - Private Helpers

    private static func snapshotGolden(
        _ id: String,
        in goldens: ArcaBinaryV1GoldensVectorFile
    ) throws -> ArcaBinaryV1GoldensVectorFile.SnapshotGolden {
        guard let golden = goldens.snapshots.first(where: { $0.id == id }) else {
            throw ArcaError.conformanceFailure("Missing snapshot golden \(id)")
        }
        return golden
    }

    private static func requireSnapshotMatchesGolden(
        _ snapshot: ArcaSnapshotOutcome,
        _ golden: ArcaBinaryV1GoldensVectorFile.SnapshotGolden,
        _ context: String
    ) throws {
        try requireEqual(encodeHex(snapshot.snapshotBlobBytes), golden.snapshot_blob_hex, "\(context):blobBytes")
        try requireEqual(snapshot.snapshotBlobHash.hex, golden.snapshot_blob_hash, "\(context):blobHash")
        try requireEqual(snapshot.kernelStateHash.hex, golden.kernel_state_hash, "\(context):kernelStateHash")
    }

    /// The identities of the dataset, the table view, and the chart view of a populated document
    /// (RM4.5 R2c). The runtime derives them from the creating operations (ADR-0022 decision 2.1), so
    /// the connector reads each one from the created list of the command that created it and never
    /// chooses it.
    struct PopulatedIdentities {
        /// The root text that the document creates (ADR-0022 decision 2.3, RT1).
        let textId: ArcaId
        let datasetId: ArcaId
        let tableId: ArcaId
        let chartId: ArcaId
        /// The derived identity of the comment thread, when the document holds one (RM4.5 R3).
        let commentId: ArcaId?
    }

    /// The identity of the first created component (or the only created comment) that a step
    /// reports: a creating command reports its identities in `created` (ADR-0022 decision 2.1).
    private static func createdIdentity(
        _ outcome: ArcaCommandOutcome,
        _ kind: ArcaCreatedKind,
        _ context: String
    ) throws -> ArcaId {
        let created = outcome.created.filter { $0.kind == kind }
        guard created.count == 1 else {
            throw ArcaError.conformanceFailure("\(context): expected one created identity of kind \(kind)")
        }
        return created[0].id
    }

    /// Builds a runtime by the commands of `build_populated_golden_document` and of
    /// `build_command_base` in the reference: one transaction executed step by step, so that the
    /// dataset that the views and the cells name is read from the patch of its creation.
    private static func buildPopulatedRuntime(
        actorHex: String,
        freeText: String,
        mark: Bool,
        comment: Bool
    ) throws -> (ArcaRuntimeHandle, PopulatedIdentities) {
        let runtime = try ArcaRuntimeHandle(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(hex: actorHex)
        )
        do {
            let handle = try runtime.beginTransaction(undoable: true)
            try runtime.executeCommand(
                txHandle: handle,
                command: .createParagraph(blockIndex: 0)
            )
            // The text is one root text that the transaction creates (ADR-0022 decision 2.3): the
            // created list reports its identity.
            let textId = try createdRootTextId(
                try runtime.executeCommandOutcome(txHandle: handle, command: .createRootText).created
            )
            try runtime.executeCommand(
                txHandle: handle,
                command: .insertText(textId: textId, scalarIndex: 0, text: freeText)
            )
            // RM4.5 R3 and R5: the thread identity is derived (ADR-0022 decision 2.1), and the
            // host command CreateComment reports it in the created list of the step.
            var commentId: ArcaId?
            if comment {
                commentId = try createdIdentity(
                    try runtime.executeHostCommand(
                        txHandle: handle,
                        command: ArcaHostCommandCodec.encodeStep(.createComment(
                            textId: textId,
                            startScalar: 0,
                            endScalar: 2,
                            body: "note",
                            createdBy: "tester",
                            quotedContext: "ab"
                        ))
                    ),
                    .comment,
                    "createComment"
                )
            }
            if mark {
                try runtime.executeCommand(
                    txHandle: handle,
                    command: .setMark(
                        textId: textId,
                        startScalar: 0,
                        endScalar: 5,
                        key: "core.bold",
                        value: .bool(true),
                        boundary: .fixed
                    )
                )
            }
            let datasetId = try createdIdentity(
                try runtime.executeCommandOutcome(
                    txHandle: handle,
                    command: .createDataset(fields: [
                        ArcaDatasetFieldSpec(fieldId: "name", fieldType: .text),
                        ArcaDatasetFieldSpec(fieldId: "score", fieldType: .int),
                    ])
                ),
                .component,
                "createDataset"
            )
            let tableId = try createdIdentity(
                try runtime.executeCommandOutcome(
                    txHandle: handle,
                    command: .createTableView(datasetId: datasetId)
                ),
                .component,
                "createTableView"
            )
            let chartId = try createdIdentity(
                try runtime.executeCommandOutcome(
                    txHandle: handle,
                    command: .createChartView(
                        datasetId: datasetId,
                        labelField: "name",
                        valueField: "score"
                    )
                ),
                .component,
                "createChartView"
            )
            try runtime.executeCommand(
                txHandle: handle,
                command: .setDatasetCell(
                    datasetId: datasetId,
                    rowId: "row-1",
                    fieldId: "name",
                    value: .text("Ada")
                )
            )
            try runtime.executeCommand(
                txHandle: handle,
                command: .setDatasetCell(
                    datasetId: datasetId,
                    rowId: "row-1",
                    fieldId: "score",
                    value: .int(9)
                )
            )
            try runtime.commitTransaction(txHandle: handle)
            return (
                runtime,
                PopulatedIdentities(
                    textId: textId,
                    datasetId: datasetId,
                    tableId: tableId,
                    chartId: chartId,
                    commentId: commentId
                )
            )
        } catch {
            try? runtime.close()
            throw error
        }
    }

    /// The identities of the dataset and the views of the base document of the command vectors, which
    /// was authored by actor 0x01..01 with the commands of `build_command_base`. The runtime derives
    /// them, so the connector replays those commands, requires the snapshot of the replay to equal
    /// the vector's base snapshot, and returns the identities that the replay read.
    private static func commandBaseIdentities(baseSnapshotBlobHex: String) throws -> PopulatedIdentities {
        let (runtime, identities) = try buildPopulatedRuntime(
            actorHex: String(repeating: "01", count: 16),
            freeText: "alpha👋beta",
            mark: true,
            comment: false
        )
        defer { try? runtime.close() }
        try requireEqual(
            encodeHex(try runtime.snapshot().snapshotBlobBytes),
            baseSnapshotBlobHex,
            "command_vectors:baseSnapshotBlob"
        )
        return identities
    }

    private static func buildPopulatedGoldenRuntime() throws -> (ArcaRuntimeHandle, PopulatedIdentities) {
        let (runtime, identities) = try buildPopulatedRuntime(
            actorHex: baseActorHex,
            freeText: "abcd",
            mark: false,
            comment: true
        )
        do {
            try runtime.insertText(textId: identities.textId, scalarIndex: 0, text: "XY")
            try runtime.deleteText(textId: identities.textId, startScalar: 2, endScalar: 4)
            return (runtime, identities)
        } catch {
            try? runtime.close()
            throw error
        }
    }

    private static func commandForGoldenCase(
        _ caseId: String,
        identities: PopulatedIdentities
    ) throws -> ArcaCommandSpec {
        let textId = identities.textId
        let datasetId = identities.datasetId
        switch caseId {
        case "insert-text":
            return .insertText(textId: textId, scalarIndex: 6, text: "✨")
        case "delete-text":
            return .deleteText(textId: textId, startScalar: 5, endScalar: 7)
        case "set-mark":
            return .setMark(
                textId: textId,
                startScalar: 6,
                endScalar: 10,
                key: "core.italic",
                value: .bool(true),
                boundary: .expanding
            )
        case "clear-mark":
            return .clearMark(
                textId: textId,
                startScalar: 0,
                endScalar: 5,
                key: "core.bold",
                boundary: .fixed
            )
        case "create-text-comment":
            return .createTextComment(
                textId: textId,
                startScalar: 6,
                endScalar: 10,
                body: "check suffix",
                createdBy: "reviewer",
                quotedContext: "beta"
            )
        case "create-text-block":
            return .createHeading(level: 2, blockIndex: 1)
        case "create-dataset":
            return .createDataset(
                fields: [
                    ArcaDatasetFieldSpec(fieldId: "label", fieldType: .text),
                    ArcaDatasetFieldSpec(fieldId: "metric", fieldType: .int),
                ]
            )
        case "set-dataset-cell":
            return .setDatasetCell(
                datasetId: datasetId,
                rowId: "row-2",
                fieldId: "score",
                value: .int(42)
            )
        case "create-table-view":
            return .createTableView(datasetId: datasetId)
        case "create-chart-view":
            return .createChartView(
                datasetId: datasetId,
                labelField: "name",
                valueField: "score"
            )
        default:
            throw ArcaError.conformanceFailure("Unknown command_vectors golden id: \(caseId)")
        }
    }

    private static func parseBoundaryMode(_ mode: String) throws -> ArcaMarkBoundaryMode {
        switch mode {
        case "Fixed":
            return .fixed
        case "Expanding":
            return .expanding
        case "Explicit":
            return .explicit
        default:
            throw ArcaError.conformanceFailure("Unsupported boundary mode: \(mode)")
        }
    }

    private static func parseAssociation(_ assoc: String) throws -> ArcaAnchorAssociation {
        switch assoc {
        case "BeforeConcurrent":
            return .beforeConcurrent
        case "AfterConcurrent":
            return .afterConcurrent
        default:
            throw ArcaError.conformanceFailure("Unsupported anchor association: \(assoc)")
        }
    }

    private static func decodeHex(_ hex: String) throws -> Data {
        let clean = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard clean.utf8.count % 2 == 0 else {
            throw ArcaError.conformanceFailure("Odd-length hex string")
        }
        var data = Data(capacity: clean.utf8.count / 2)
        var idx = clean.startIndex
        while idx < clean.endIndex {
            let nextIdx = clean.index(idx, offsetBy: 2)
            guard let byte = UInt8(clean[idx..<nextIdx], radix: 16) else {
                throw ArcaError.conformanceFailure("Invalid hex byte: \(clean[idx..<nextIdx])")
            }
            data.append(byte)
            idx = nextIdx
        }
        return data
    }

    private static func encodeHex(_ data: Data) -> String {
        data.map { String(format: "%02x", $0) }.joined()
    }

    private static func requireEqual<T: Equatable>(
        _ actual: T,
        _ expected: T,
        _ context: String
    ) throws {
        guard actual == expected else {
            throw ArcaError.conformanceFailure(
                "\(context): actual=\(actual) expected=\(expected)"
            )
        }
    }

    private static func requireCondition(
        _ condition: Bool,
        _ context: String
    ) throws {
        guard condition else {
            throw ArcaError.conformanceFailure(context)
        }
    }
}
