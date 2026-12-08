import CryptoKit
import Foundation
import XCTest
@testable import Arca9Client

final class ArcaWave5ClientParityTests: XCTestCase {
    // MARK: - Helpers

    private static func repoRootURL() -> URL {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 {
            url.deleteLastPathComponent()
        }
        return url
    }

    private static func base64UrlNoPad(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    private static func mintTestRoomTicketHS256(
        secret: String,
        subject: String,
        documentId: ArcaId,
        scopeId: ArcaId,
        perms: [String],
        expiresAt: Int64
    ) throws -> String {
        let headerObj: [String: Any] = ["alg": "HS256", "typ": "JWT"]
        let claimsObj: [String: Any] = [
            "sub": subject,
            "doc": documentId.hex,
            "scope": scopeId.hex,
            "perms": perms,
            "exp": expiresAt,
        ]
        let headerData = try JSONSerialization.data(withJSONObject: headerObj, options: [.sortedKeys])
        let claimsData = try JSONSerialization.data(withJSONObject: claimsObj, options: [.sortedKeys])
        let signingInput = "\(base64UrlNoPad(headerData)).\(base64UrlNoPad(claimsData))"
        let key = SymmetricKey(data: Data(secret.utf8))
        let mac = HMAC<SHA256>.authenticationCode(for: Data(signingInput.utf8), using: key)
        return "\(signingInput).\(base64UrlNoPad(Data(mac)))"
    }

    private static func resolveRelayBinaryURL() throws -> URL {
        let env = ProcessInfo.processInfo.environment
        for envKey in ["ARCA9_RELAY_BIN", "ARCANINE_RELAY_BIN"] {
            if let explicit = env[envKey], !explicit.isEmpty {
                let url = URL(fileURLWithPath: explicit)
                if FileManager.default.isExecutableFile(atPath: url.path) {
                    return url
                }
            }
        }
        for profile in ["debug", "release"] {
            let candidate = repoRootURL()
                .appendingPathComponent("runtime/target")
                .appendingPathComponent(profile)
                .appendingPathComponent("arca9-relay")
            if FileManager.default.isExecutableFile(atPath: candidate.path) {
                return candidate
            }
        }
        throw ArcaError.conformanceFailure(
            "Could not locate `arca9-relay` binary; set ARCANINE_RELAY_BIN or build `cargo build -p collab-ws --bin arca9-relay`."
        )
    }

    private static func pinnedKey(
        from keys: [ArcaRegistryKey],
        typeId: String,
        schemaVersion: UInt32 = 1
    ) throws -> ArcaPinnedDefinitionKey {
        let entry = try XCTUnwrap(
            keys.first(where: { $0.typeId == typeId && $0.schemaVersion == schemaVersion }),
            "Missing registry definition \(typeId)@\(schemaVersion)"
        )
        return ArcaPinnedDefinitionKey(
            typeId: entry.typeId,
            schemaVersion: entry.schemaVersion,
            definitionHash: entry.definitionHash
        )
    }

    private static func createAndPlaceParagraph(
        on client: ArcaThinClient,
        def: ArcaPinnedDefinitionKey,
        target: ArcaPlacementTarget = .scopeRoot,
        before: ArcaBlockRef = .start,
        after: ArcaBlockRef = .end
    ) async throws -> (componentId: ArcaId, textId: ArcaId) {
        let created = try await client.executeStep(
            .createComponent(definition: def, initialFields: [], references: [])
        )
        let compId = try XCTUnwrap(created.created.first(where: { $0.kind == .component })?.id)
        let textId = try XCTUnwrap(created.created.first(where: { $0.kind == .text })?.id)
        _ = try await client.executeStep(
            .place(kind: .attach, componentId: compId, target: target, before: before, after: after)
        )
        return (compId, textId)
    }

    private static func createAndPlaceCallout(
        on client: ArcaThinClient,
        def: ArcaPinnedDefinitionKey,
        target: ArcaPlacementTarget = .scopeRoot,
        before: ArcaBlockRef = .start,
        after: ArcaBlockRef = .end
    ) async throws -> ArcaId {
        let created = try await client.executeStep(
            .createComponent(definition: def, initialFields: [("variant", .text("info"))], references: [])
        )
        let compId = try XCTUnwrap(created.created.first(where: { $0.kind == .component })?.id)
        _ = try await client.executeStep(
            .place(kind: .attach, componentId: compId, target: target, before: before, after: after)
        )
        return compId
    }

    #if os(macOS)
    private final class LiveRelayProcess {
        let url: URL
        private let process: Process

        private init(process: Process, url: URL) {
            self.process = process
            self.url = url
        }

        deinit {
            stop()
        }

        func stop() {
            if process.isRunning {
                process.terminate()
                process.waitUntilExit()
            }
        }

        static func start(
            documentId: ArcaId,
            scopeId: ArcaId,
            extraArguments: [String] = [],
            environment: [String: String] = [:]
        ) throws -> LiveRelayProcess {
            try startWithArguments(
                [
                    "--bind", "127.0.0.1:0",
                    "--document-id", documentId.hex,
                    "--scope-id", scopeId.hex,
                ] + extraArguments,
                environment: environment
            )
        }

        static func startMultiRoom(
            maxRooms: Int = 8,
            extraArguments: [String] = [],
            environment: [String: String] = [:]
        ) throws -> LiveRelayProcess {
            try startWithArguments(
                [
                    "--bind", "127.0.0.1:0",
                    "--multi-room",
                    "--max-rooms", "\(maxRooms)",
                ] + extraArguments,
                environment: environment
            )
        }

        private static func startWithArguments(
            _ arguments: [String],
            environment: [String: String]
        ) throws -> LiveRelayProcess {
            let binaryURL = try ArcaWave5ClientParityTests.resolveRelayBinaryURL()
            let process = Process()
            process.executableURL = binaryURL
            process.arguments = arguments
            if !environment.isEmpty {
                var merged = ProcessInfo.processInfo.environment
                for (k, v) in environment {
                    merged[k] = v
                }
                process.environment = merged
            }
            let stdoutPipe = Pipe()
            let stderrPipe = Pipe()
            process.standardOutput = stdoutPipe
            process.standardError = stderrPipe
            try process.run()

            let handle = stdoutPipe.fileHandleForReading
            var accumulated = Data()
            let deadline = Date().addingTimeInterval(8.0)
            while Date() < deadline {
                let chunk = handle.availableData
                if chunk.isEmpty {
                    if !process.isRunning { break }
                    Thread.sleep(forTimeInterval: 0.01)
                    continue
                }
                accumulated.append(chunk)
                if let text = String(data: accumulated, encoding: .utf8),
                   let firstLine = text.split(separator: "\n").first,
                   firstLine.hasPrefix("ARCANINE_RELAY_LISTENING ") {
                    let parts = firstLine.split(separator: " ")
                    if parts.count >= 2, let wsURL = URL(string: String(parts[1])) {
                        return LiveRelayProcess(process: process, url: wsURL)
                    }
                }
            }
            if process.isRunning {
                process.terminate()
            }
            let errData = stderrPipe.fileHandleForReading.availableData
            let errStr = String(data: errData, encoding: .utf8) ?? ""
            throw ArcaError.conformanceFailure("Failed to start arca9-relay: \(errStr)")
        }

        static func runSubcommand(_ arguments: [String]) throws {
            let binaryURL = try ArcaWave5ClientParityTests.resolveRelayBinaryURL()
            let process = Process()
            process.executableURL = binaryURL
            process.arguments = arguments
            let stderrPipe = Pipe()
            process.standardOutput = Pipe()
            process.standardError = stderrPipe
            try process.run()
            process.waitUntilExit()
            if process.terminationStatus != 0 {
                let errData = stderrPipe.fileHandleForReading.readDataToEndOfFile()
                let errStr = String(data: errData, encoding: .utf8) ?? ""
                throw ArcaError.conformanceFailure(
                    "arca9-relay \(arguments.first ?? "") exited \(process.terminationStatus): \(errStr)"
                )
            }
        }
    }
    #endif

    private final class LockedFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var flag = false
        private var counter = 0
        private var ids = Set<ArcaId>()
        func set(_ value: Bool) { lock.withLock { flag = value } }
        func get() -> Bool { lock.withLock { flag } }
        func increment() -> Int { lock.withLock { counter += 1; return counter } }
        func count() -> Int { lock.withLock { counter } }
        func insertId(_ id: ArcaId) { _ = lock.withLock { ids.insert(id) } }
        func uniqueIdCount() -> Int { lock.withLock { ids.count } }
    }

    // MARK: - 1. Unit Codec & Wire Frame Parity Tests (Waves 1, 3, 4)

    func testWave1And3And4CodecAndWireFrameRoundTrips() throws {
        // Wave 1: structural permission constant & ScopePolicyV1 (tag 19) + ReadQuery tag 9.
        XCTAssertEqual(ArcaRoomTicketPermission.structural.rawValue, "structural")
        let policy = ArcaScopePolicyV1(
            scopeRoot: ArcaScopeRootPolicy(
                allowedDefinitions: [
                    ArcaComponentDefinitionKey(typeId: "core.callout", schemaVersion: 1),
                    ArcaComponentDefinitionKey(typeId: "core.paragraph", schemaVersion: 1),
                ],
                leading: ArcaScopeRootLeading(
                    entries: [
                        ArcaScopeRootLeadingEntry(
                            definition: ArcaComponentDefinitionKey(typeId: "core.paragraph", schemaVersion: 1),
                            fieldEquals: [],
                            emptyTexts: ["body"]
                        ),
                    ],
                    max: 1
                )
            ),
            protectedDefinitions: [
                ArcaProtectedDefinitionRule(
                    definition: ArcaComponentDefinitionKey(typeId: "core.callout", schemaVersion: 1),
                    protectedActions: [.create, .tombstone]
                ),
            ],
            textPolicyOverrides: [
                ArcaTextPolicyOverride(
                    definition: ArcaComponentDefinitionKey(typeId: "core.paragraph", schemaVersion: 1),
                    field: "body",
                    allowedMarks: ["core.bold", "core.italic"],
                    allowedInlines: []
                ),
            ]
        )
        let policyStep = ArcaHostStepCommand.setScopePolicy(policy)
        let encodedPolicyCmd = try ArcaHostCommandCodec.encodeStep(policyStep)
        let decodedPolicyCmd = try ArcaHostCommandCodec.decode(encodedPolicyCmd)
        XCTAssertEqual(decodedPolicyCmd, .step(policyStep))
        XCTAssertEqual(try ArcaReadCodec.encodeQuery(.scopePolicy), Data([0x81, 0x09]))

        // Wave 3: All 8 HostPrecondition variants (0..=7) + ConditionalTransaction (tag 20).
        let cid = ArcaId.randomNonZero()
        let tid = ArcaId.randomNonZero()
        let h1 = try ArcaStateHash(bytes: [UInt8](repeating: 0xAA, count: 32))
        let h2 = try ArcaStateHash(bytes: [UInt8](repeating: 0xBB, count: 32))
        let preconditions: [ArcaHostPrecondition] = [
            .frontierEquals([h1, h2]),
            .stateHashEquals(h1),
            .textEquals(textId: tid, expectedText: "Hello"),
            .textHashEquals(textId: tid, expectedSha256: h1),
            .componentLifecycle(componentId: cid, expected: .attached),
            .fieldValueEquals(componentId: cid, field: "variant", key: nil, expected: .set(.text("info"))),
            .slotChildrenEquals(target: .slot(parent: cid, slot: "content"), expectedChildren: [cid]),
            .subtreeHashEquals(componentId: cid, expectedSubtreeSha256: h2),
        ]
        let condBytes = try ArcaHostCommandCodec.encodeConditionalTransaction(
            preconditions: preconditions,
            commands: [.setField(componentId: cid, field: "variant", key: nil, value: .set(.text("warning")))]
        )
        let decodedCond = try ArcaHostCommandCodec.decode(condBytes)
        XCTAssertEqual(
            decodedCond,
            .conditionalTransaction(
                preconditions: preconditions,
                commands: [.setField(componentId: cid, field: "variant", key: nil, value: .set(.text("warning")))]
            )
        )

        // Wave 3: ReadQuery 10..=13 round-trips.
        XCTAssertEqual(try ArcaReadCodec.encodeQuery(.placementDiagnostics), Data([0x81, 0x0D]))
        let subQuery = try ArcaReadCodec.encodeQuery(.subtree(componentId: cid, includeTexts: true, includeComments: false, maxDepth: 3))
        let docQuery = try ArcaReadCodec.encodeQuery(.document(includeTexts: true, includeComments: true, includeDetached: false, includeRegistry: true))
        let batchQuery = try ArcaReadCodec.encodeQuery(.batch([.rootTexts, .scopePolicy, .placementDiagnostics]))
        XCTAssertFalse(subQuery.isEmpty)
        XCTAssertFalse(docQuery.isEmpty)
        XCTAssertFalse(batchQuery.isEmpty)

        // Wave 3: ClientOpen preserves 2-element default, encodes 3rd options map when deviceId or actorMode set.
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let sessionId = ArcaId.randomNonZero()
        let defaultOpen = ArcaWireFrame.clientOpen(documentId: docId, scopeId: scopeId, requestId: 1)
        let defaultDecoded = try ArcaWireFrame.decode(try defaultOpen.encode())
        XCTAssertEqual(defaultDecoded, defaultOpen)
        let deviceOpen = ArcaWireFrame.clientOpen(
            documentId: docId,
            scopeId: scopeId,
            requestId: 2,
            deviceId: "mac-device-01",
            actorMode: .serviceWriter
        )
        let deviceDecoded = try ArcaWireFrame.decode(try deviceOpen.encode())
        XCTAssertEqual(deviceDecoded, deviceOpen)

        // Wave 3 & 4 frames 26..=44 round-trips.
        let cpId = ArcaId.randomNonZero()
        let groupId = ArcaId.randomNonZero()
        let changeBytes = Data([0xA0])
        let idMap = ArcaSuccessorIdMap(
            components: [cid: ArcaId.randomNonZero()],
            texts: [tid: ArcaId.randomNonZero()],
            comments: [:],
            seedTextRuns: [:]
        )
        let idMapBytes = try ArcaReapplyPlanCodec.encodeSuccessorIdMap(idMap)
        XCTAssertEqual(try ArcaReapplyPlanCodec.decodeSuccessorIdMap(idMapBytes), idMap)

        let frames: [ArcaWireFrame] = [
            ArcaWireFrame.conditionalChangeBatch(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 10,
                changes: [changeBytes], preconditions: [preconditions[7]]
            ),
            ArcaWireFrame.feedSubscribe(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 11,
                afterCursor: 0, mode: .metadataOnly, maxBatchChanges: 64
            ),
            ArcaWireFrame(
                frameType: .feedBatch, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 11,
                payload: .feedBatch(
                    entries: [
                        ArcaFeedEntry(
                            ingestCursor: 1, changeId: h1, actorId: cid, actorSequence: 1,
                            transactionId: cid, canonicalBytes: changeBytes
                        ),
                    ],
                    nextCursor: 1, caughtUp: true, stateHash: h2
                )
            ),
            ArcaWireFrame(
                frameType: .feedCursorExpired, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 11,
                payload: .feedCursorExpired(prunedThroughCursor: 5, latestCursor: 9, stateHash: h2)
            ),
            ArcaWireFrame.feedUnsubscribe(sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 12),
            ArcaWireFrame(
                frameType: .readStreamStart, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 13,
                payload: .readStreamStart(stateHash: h1, totalBytes: 12, viewSha256: h2)
            ),
            ArcaWireFrame(
                frameType: .readStreamChunk, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 13,
                payload: .readStreamChunk(offset: 0, data: Data("hello-stream".utf8), done: true)
            ),
            ArcaWireFrame.bulkCommandStart(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 14,
                uploadId: 1, totalBytes: 4, sha256: h1, undoable: true, undoGroup: "g1"
            ),
            ArcaWireFrame.bulkCommandChunk(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 14,
                uploadId: 1, offset: 0, data: Data([1, 2, 3, 4]), done: true
            ),
            ArcaWireFrame.bulkCommandCommit(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 14, uploadId: 1
            ),
            ArcaWireFrame.changeGroupStart(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 15,
                groupId: groupId, totalChanges: 1, totalBytes: 1
            ),
            ArcaWireFrame.changeGroupChunk(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 15,
                groupId: groupId, index: 0, changes: [changeBytes], done: true
            ),
            ArcaWireFrame.changeGroupCommit(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 15, groupId: groupId
            ),
            ArcaWireFrame.checkpointCreate(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 16, label: "v1"
            ),
            ArcaWireFrame(
                frameType: .checkpointResponse, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 16,
                payload: .checkpointResponse(.created(
                    ArcaCheckpointMetadata(
                        checkpointId: cpId, snapshotGeneration: 1, stateHash: h1, ingestCursor: 3,
                        label: "v1", createdBy: "admin", createdAtUnixSecs: 1_700_000_000
                    )
                ))
            ),
            ArcaWireFrame.sealFromCheckpointRequest(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 17,
                checkpointId: cpId, successorDocumentId: docId, successorScopeId: ArcaId.randomNonZero()
            ),
            ArcaWireFrame(
                frameType: .undoMarkResponse, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 18,
                payload: .undoMarkResponse(
                    markId: 7, undoDepth: 2, redoDepth: 0, changeIds: [h1],
                    stateHash: h2, patches: Data([0x80]), canUndo: true, canRedo: false
                )
            ),
            ArcaWireFrame.successorIdMapRequest(
                sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 19
            ),
            ArcaWireFrame(
                frameType: .successorIdMapResponse, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 19,
                payload: .successorIdMapResponse(
                    sealedStateHash: h1,
                    successorDocumentId: docId,
                    successorScopeId: scopeId,
                    mapBytes: idMapBytes
                )
            ),
            ArcaWireFrame(
                frameType: .scopeLineage, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 20,
                payload: .scopeLineage(predecessor: nil, seal: nil, successorIdMapBytes: idMapBytes)
            ),
        ]
        for frame in frames {
            let encoded = try frame.encode()
            let decoded = try ArcaWireFrame.decode(encoded)
            XCTAssertEqual(decoded, frame, "Round-trip failed for frameType \(frame.frameType)")
        }

        // FeedBatch MUST reject actor_sequence == 0!
        let badFeedFrame = ArcaWireFrame(
            frameType: .feedBatch, sessionId: sessionId, documentId: docId, scopeId: scopeId, requestId: 11,
            payload: .feedBatch(
                entries: [
                    ArcaFeedEntry(
                        ingestCursor: 1, changeId: h1, actorId: cid, actorSequence: 0,
                        transactionId: cid, canonicalBytes: nil
                    ),
                ],
                nextCursor: 1, caughtUp: true, stateHash: h2
            )
        )
        XCTAssertThrowsError(try badFeedFrame.encode())
    }

    // MARK: - 2. Live Relay Wave 1 ScopePolicy & "structural" Permission

    #if os(macOS)
    func testLiveWave1ScopePolicyAndStructuralPermissionEnforcement() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let secret = "arcanine-swift-wave5-policy-secret-at-least-32-bytes"
        let envKey = "ARCA9_SWIFT_WAVE5_POLICY_SECRET"
        let nowSec = Int64(Date().timeIntervalSince1970)

        let relay = try LiveRelayProcess.start(
            documentId: docId,
            scopeId: scopeId,
            extraArguments: ["--require-auth", "--auth-hs256-secret-env", envKey],
            environment: [envKey: secret]
        )
        defer { relay.stop() }

        let adminTicket = try Self.mintTestRoomTicketHS256(
            secret: secret, subject: "admin", documentId: docId, scopeId: scopeId,
            perms: ["read", "write", ArcaRoomTicketPermission.structural.rawValue], expiresAt: nowSec + 300
        )
        let regularTicket = try Self.mintTestRoomTicketHS256(
            secret: secret, subject: "editor", documentId: docId, scopeId: scopeId,
            perms: ["read", "write"], expiresAt: nowSec + 300
        )

        let admin = ArcaThinClient(documentId: docId, scopeId: scopeId)
        let regular = ArcaThinClient(documentId: docId, scopeId: scopeId)
        defer {
            Task {
                await admin.disconnect()
                await regular.disconnect()
            }
        }

        _ = try await admin.connect(url: relay.url, ticket: adminTicket)
        _ = try await regular.connect(url: relay.url, ticket: regularTicket)

        let keys = try await admin.readRegistryKeys()
        let calloutDef = try Self.pinnedKey(from: keys, typeId: "core.callout")
        let paraDef = try Self.pinnedKey(from: keys, typeId: "core.paragraph")

        let policy = ArcaScopePolicyV1(
            scopeRoot: ArcaScopeRootPolicy(
                allowedDefinitions: [
                    ArcaComponentDefinitionKey(typeId: "core.callout", schemaVersion: 1),
                    ArcaComponentDefinitionKey(typeId: "core.paragraph", schemaVersion: 1),
                ]
            ),
            protectedDefinitions: [
                ArcaProtectedDefinitionRule(
                    definition: ArcaComponentDefinitionKey(typeId: "core.callout", schemaVersion: 1),
                    protectedActions: [.create, .tombstone]
                ),
            ],
            textPolicyOverrides: []
        )
        _ = try await admin.setScopePolicy(policy)

        let readPolicy = try await regular.readScopePolicy()
        XCTAssertEqual(readPolicy?.effective, policy)

        // Regular editor without "structural" is refused creating protected core.callout (non-fatal Forbidden).
        do {
            _ = try await regular.executeStep(
                .createComponent(definition: calloutDef, initialFields: [("variant", .text("info"))], references: [])
            )
            XCTFail("Expected Forbidden for non-structural create of protected core.callout")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden")
        }

        // Session stays alive and can still create non-protected core.paragraph!
        let (paraId, _) = try await Self.createAndPlaceParagraph(on: regular, def: paraDef)
        XCTAssertFalse(paraId.isZero)

        // Structural admin can create protected core.callout!
        let calloutId = try await Self.createAndPlaceCallout(on: admin, def: calloutDef, before: .component(paraId))
        XCTAssertFalse(calloutId.isZero)
    }

    // MARK: - 3. Live Relay Wave 3 Reads (>1 MiB Stream 31..=32), ConditionalTx, UndoMark, Budget, TombstoneSubtree, BulkCommand

    func testLiveWave3ReadsStreamedConditionalTxUndoMarkBudgetTombstoneAndBulkCommand() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let relay = try LiveRelayProcess.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let client = ArcaThinClient(documentId: docId, scopeId: scopeId)
        defer { Task { await client.disconnect() } }
        _ = try await client.connect(url: relay.url)

        let keys = try await client.readRegistryKeys()
        let calloutDef = try Self.pinnedKey(from: keys, typeId: "core.callout")
        let paraDef = try Self.pinnedKey(from: keys, typeId: "core.paragraph")

        // Create parent callout + child paragraph in slot "content".
        let parentId = try await Self.createAndPlaceCallout(on: client, def: calloutDef)
        let (childId, childTextId) = try await Self.createAndPlaceParagraph(
            on: client,
            def: paraDef,
            target: .slot(parent: parentId, slot: "content")
        )
        _ = try await client.executeStep(.insertText(textId: childTextId, scalarIndex: 0, text: "Wave3 Base"))

        // Single-trip SubtreeRead + SubtreeHash + DocumentRead + ReadBatch + PlacementDiagnostics + BudgetReport.
        let subtreeWithHash = try await client.readSubtreeWithHash(parentId)
        XCTAssertEqual(subtreeWithHash.subtree.rootComponentId, parentId)
        XCTAssertEqual(subtreeWithHash.subtree.components.count, 2)
        XCTAssertEqual(subtreeWithHash.subtree.texts.first(where: { $0.textId == childTextId })?.visible, "Wave3 Base")

        let docView = try await client.readDocument(includeTexts: true, includeComments: true, includeRegistry: true)
        XCTAssertTrue(docView.rootChildren.contains(parentId))
        XCTAssertNotNil(docView.registry)

        let batchView = try await client.readBatch([.rootTexts, .children(.scopeRoot), .placementDiagnostics])
        XCTAssertEqual(batchView.entries.count, 3)

        let diagnostics = try await client.readPlacementDiagnostics()
        XCTAssertTrue(diagnostics.isEmpty)

        let budget = try await client.readBudgetReport()
        XCTAssertEqual(budget.version, 1)
        XCTAssertFalse(budget.dimensions.isEmpty)
        XCTAssertTrue(budget.dimensions.contains(where: { $0.used > 0 && $0.hardLimit > 0 }))

        // ConditionalTransaction with matching SubtreeHashEquals -> succeeds!
        _ = try await client.executeConditionalTransaction(
            preconditions: [.subtreeHashEquals(componentId: parentId, expectedSubtreeSha256: subtreeWithHash.subtreeSha256)],
            steps: [.insertText(textId: childTextId, scalarIndex: 10, text: " +CAS")]
        )
        let afterCasText = try await client.readText(childTextId).visible
        XCTAssertEqual(afterCasText, "Wave3 Base +CAS")

        // ConditionalTransaction with STALE SubtreeHashEquals -> PreconditionFailed (session stays alive!).
        do {
            _ = try await client.executeConditionalTransaction(
                preconditions: [.subtreeHashEquals(componentId: parentId, expectedSubtreeSha256: subtreeWithHash.subtreeSha256)],
                steps: [.insertText(textId: childTextId, scalarIndex: 0, text: "SHOULD_FAIL")]
            )
            XCTFail("Expected PreconditionFailed on stale SubtreeHashEquals")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "PreconditionFailed")
        }
        let stillCasText = try await client.readText(childTextId).visible
        XCTAssertEqual(stillCasText, "Wave3 Base +CAS")

        // CreateUndoMark / UndoToMark (frame 42) + UndoMarkStale!
        let mark = try await client.createUndoMark()
        XCTAssertGreaterThan(mark.markId, 0)
        _ = try await client.executeStep(.insertText(textId: childTextId, scalarIndex: 15, text: " [temp1]"))
        _ = try await client.closeUndoGroup()
        _ = try await client.executeStep(.insertText(textId: childTextId, scalarIndex: 23, text: " [temp2]"))
        let beforeUndoMarkText = try await client.readText(childTextId).visible
        XCTAssertEqual(beforeUndoMarkText, "Wave3 Base +CAS [temp1] [temp2]")

        let undoMarkRes = try await client.undoToMark(mark.markId)
        XCTAssertFalse(undoMarkRes.changeIds.isEmpty)
        let afterUndoMarkText = try await client.readText(childTextId).visible
        XCTAssertEqual(afterUndoMarkText, "Wave3 Base +CAS")

        // Undo past a captured mark -> UndoMarkStale!
        _ = try await client.closeUndoGroup()
        _ = try await client.executeStep(.insertText(textId: childTextId, scalarIndex: 15, text: " [a]"))
        let mark2 = try await client.createUndoMark()
        _ = try await client.undo()
        do {
            _ = try await client.undoToMark(mark2.markId)
            XCTFail("Expected UndoMarkStale after undoing past mark")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "UndoMarkStale")
        }

        // TombstoneSubtree tombstones both child and parent bottom-up in one atomic transaction.
        _ = try await client.tombstoneSubtree(parentId)
        let parentLifecycle = try await client.readComponent(parentId).lifecycle
        let childLifecycle = try await client.readComponent(childId).lifecycle
        XCTAssertEqual(parentLifecycle, .tombstoned)
        XCTAssertEqual(childLifecycle, .tombstoned)

        // BulkCommandStart/Chunk/Commit (33..=35) + >1 MiB ReadStreamStart/Chunk (31..=32) with SHA-256 verification!
        let payloadChunk = String(repeating: "A", count: 220_000)
        var createdTextIds: [ArcaId] = []
        var prevPara: ArcaId? = nil
        for i in 0..<6 {
            let (pId, tId) = try await Self.createAndPlaceParagraph(
                on: client,
                def: paraDef,
                before: prevPara.map { .component($0) } ?? .start
            )
            prevPara = pId
            createdTextIds.append(tId)
            let bulkCmd = try ArcaHostCommandCodec.encodeStep(
                .insertText(textId: tId, scalarIndex: 0, text: "BLK\(i):" + payloadChunk)
            )
            _ = try await client.executeBulkCommand(bulkCmd, chunkBytes: 65_536)
        }

        // Connect thin reader with 256 KiB maxFrameBytes so the >1.3 MiB readDocument MUST stream via 31..=32!
        let streamReader = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            maxFrameBytes: 262_144
        )
        defer { Task { await streamReader.disconnect() } }
        _ = try await streamReader.connect(url: relay.url)
        let streamedDoc = try await streamReader.readDocument(includeTexts: true, includeComments: false)
        XCTAssertEqual(streamedDoc.texts.filter { createdTextIds.contains($0.textId) }.count, 6)
        for (idx, tId) in createdTextIds.enumerated() {
            let tv = try XCTUnwrap(streamedDoc.texts.first(where: { $0.textId == tId }))
            XCTAssertEqual(tv.visible.count, 5 + 220_000)
            XCTAssertTrue(tv.visible.hasPrefix("BLK\(idx):"))
        }
    }

    // MARK: - 4. Live Relay Addition C Thin deviceId Slot Reuse & Q(a) service-writer

    func testLiveWave3ThinDeviceIdSlotReuseAndServiceWriterMode() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let relay = try LiveRelayProcess.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let c1 = ArcaThinClient(documentId: docId, scopeId: scopeId, deviceId: "swift-mac-device-1")
        let snap1 = try await c1.connect(url: relay.url)
        let actor1 = try XCTUnwrap(snap1.actorId)
        let keys = try await c1.readRegistryKeys()
        let paraDef = try Self.pinnedKey(from: keys, typeId: "core.paragraph")
        _ = try await Self.createAndPlaceParagraph(on: c1, def: paraDef)
        await c1.disconnect()

        let c2 = ArcaThinClient(documentId: docId, scopeId: scopeId, deviceId: "swift-mac-device-1")
        defer { Task { await c2.disconnect() } }
        let snap2 = try await c2.connect(url: relay.url)
        let actor2 = try XCTUnwrap(snap2.actorId)
        XCTAssertEqual(actor2, actor1, "Clean thin reconnect with same deviceId must reuse actorId slot")
        _ = try await Self.createAndPlaceParagraph(on: c2, def: paraDef)

        // Q(a): service-writer actorMode shares ONE single room-wide service writer ActorId
        // across separate connections and forces undoable=false!
        let feedWatcher = ArcaThinClient(documentId: docId, scopeId: scopeId)
        defer { Task { await feedWatcher.disconnect() } }
        _ = try await feedWatcher.connect(url: relay.url)
        let preSvcRes = try await feedWatcher.subscribeFeed(afterCursor: nil, mode: .metadataOnly, onBatch: { _ in })
        guard case .caughtUp(_, let cursorBeforeSvc, _) = preSvcRes else {
            return XCTFail("Expected .caughtUp before service-writer writes")
        }
        try await feedWatcher.unsubscribeFeed()

        let svc1 = ArcaThinClient(
            documentId: docId, scopeId: scopeId, deviceId: "swift-service-worker-1", actorMode: .serviceWriter
        )
        _ = try await svc1.connect(url: relay.url)
        let svcCmd1 = try await svc1.executeStep(.createRootText)
        XCTAssertFalse(svcCmd1.canUndo, "service-writer must force undoable=false")
        do {
            _ = try await svc1.undo()
            XCTFail("Expected service-writer undo() to be rejected")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Rejected")
            XCTAssertTrue(err.description.contains("service_writer_no_undo"))
        }
        await svc1.disconnect()

        let svc2 = ArcaThinClient(
            documentId: docId, scopeId: scopeId, deviceId: "swift-service-worker-2", actorMode: .serviceWriter
        )
        defer { Task { await svc2.disconnect() } }
        _ = try await svc2.connect(url: relay.url)
        let svcCmd2 = try await svc2.executeStep(.createRootText)
        XCTAssertFalse(svcCmd2.canUndo)

        // Verify via feed that BOTH service-writer connections committed under the EXACT SAME room service actorId!
        let actorBox = LockedFlag()
        _ = try await feedWatcher.subscribeFeed(
            afterCursor: cursorBeforeSvc,
            mode: .metadataOnly,
            onBatch: { batch in
                for entry in batch.entries {
                    actorBox.insertId(entry.actorId)
                    _ = actorBox.increment()
                }
            }
        )
        try await feedWatcher.unsubscribeFeed()
        XCTAssertEqual(actorBox.count(), 2)
        XCTAssertEqual(actorBox.uniqueIdCount(), 1, "Multiple service-writer connections must share exactly 1 room actor")
    }

    // MARK: - 5. Live Relay Wave 4 Change Feed (27..=30), Callback Error Isolation & FeedCursorExpired (29)

    func testLiveWave4ChangeFeedCallbackIsolationAndCursorExpired() async throws {
        let dataDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-swift-wave5-feed-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dataDir) }

        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let relayArgs = [
            "--provider", "filesystem",
            "--data-dir", dataDir.path,
            "--snapshot-every", "2",
            "--shutdown-flush-snapshots",
        ]

        var relay = try LiveRelayProcess.start(documentId: docId, scopeId: scopeId, extraArguments: relayArgs)
        defer { relay.stop() }

        let writer = ArcaThinClient(documentId: docId, scopeId: scopeId)
        let reader = ArcaThinClient(documentId: docId, scopeId: scopeId)
        defer {
            Task {
                await writer.disconnect()
                await reader.disconnect()
            }
        }

        _ = try await writer.connect(url: relay.url)
        _ = try await reader.connect(url: relay.url)

        let keys = try await writer.readRegistryKeys()
        let paraDef = try Self.pinnedKey(from: keys, typeId: "core.paragraph")
        let (_, tId) = try await Self.createAndPlaceParagraph(on: writer, def: paraDef)
        for word in ["One ", "Two ", "Three ", "Four "] {
            let cur = try await writer.readText(tId).visible.unicodeScalars.count
            _ = try await writer.executeStep(.insertText(textId: tId, scalarIndex: UInt64(cur), text: word))
        }

        let throwOnNextLive = LockedFlag()
        let liveHitCount = LockedFlag()
        let replayCount = LockedFlag()
        let subRes = try await reader.subscribeFeed(
            afterCursor: 0,
            mode: .changes,
            maxBatchChanges: 2,
            onBatch: { batch in
                for entry in batch.entries {
                    XCTAssertGreaterThan(entry.actorSequence, 0)
                    XCTAssertNotNil(entry.canonicalBytes)
                }
                if throwOnNextLive.get() {
                    _ = liveHitCount.increment()
                    throw NSError(domain: "Wave5TestCallback", code: 42, userInfo: nil)
                }
                _ = replayCount.increment()
            }
        )
        guard case .caughtUp(_, let cursorAfterReplay, _) = subRes else {
            return XCTFail("Expected .caughtUp from subscribeFeed")
        }
        XCTAssertGreaterThanOrEqual(cursorAfterReplay, 5)
        XCTAssertGreaterThanOrEqual(replayCount.count(), 2)

        // Trigger a live batch whose user onBatch throws -> WebSocket MUST survive!
        throwOnNextLive.set(true)
        let curLen = try await writer.readText(tId).visible.unicodeScalars.count
        _ = try await writer.executeStep(.insertText(textId: tId, scalarIndex: UInt64(curLen), text: "Five"))
        let deadline = Date().addingTimeInterval(3.0)
        while liveHitCount.count() == 0 && Date() < deadline {
            try await Task.sleep(nanoseconds: 25_000_000)
        }
        XCTAssertEqual(liveHitCount.count(), 1)
        let docAfterThrow = try await reader.readDocument()
        XCTAssertEqual(docAfterThrow.texts.first(where: { $0.textId == tId })?.visible, "One Two Three Four Five")
        try await reader.unsubscribeFeed()

        await writer.disconnect()
        await reader.disconnect()
        relay.stop()

        try LiveRelayProcess.runSubcommand([
            "prune-changes",
            "--provider", "filesystem",
            "--data-dir", dataDir.path,
            "--document-id", docId.hex,
            "--scope-id", scopeId.hex,
            "--min-age-secs", "0",
            "--retain-tail", "1",
        ])

        relay = try LiveRelayProcess.start(documentId: docId, scopeId: scopeId, extraArguments: relayArgs)
        _ = try await reader.connect(url: relay.url)

        let expiredFlag = LockedFlag()
        let expiredRes = try await reader.subscribeFeed(
            afterCursor: 0,
            mode: .changes,
            onBatch: { _ in
                XCTFail("Pruned cursor must emit FeedCursorExpired, not FeedBatch")
            },
            onCursorExpired: { expired in
                XCTAssertGreaterThanOrEqual(expired.prunedThroughCursor, 1)
                XCTAssertGreaterThanOrEqual(expired.latestCursor, expired.prunedThroughCursor)
                expiredFlag.set(true)
            }
        )
        guard case .cursorExpired(let expired) = expiredRes else {
            return XCTFail("Expected .cursorExpired after prune-changes")
        }
        XCTAssertTrue(expiredFlag.get())
        XCTAssertGreaterThanOrEqual(expired.prunedThroughCursor, 1)

        let recovered = try await reader.readDocument()
        XCTAssertEqual(recovered.texts.first(where: { $0.textId == tId })?.visible, "One Two Three Four Five")
    }

    // MARK: - 6. Live Relay Wave 4 Checkpoints (39..=40), As-Of Read, SealFromCheckpoint (41) & Addition A readSuccessorIdMap (43..=44)

    func testLiveWave4CheckpointsAsOfReadSealFromCheckpointAndSuccessorIdMap() async throws {
        let dataDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-swift-wave5-cp-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dataDir) }

        let docId = ArcaId.randomNonZero()
        let scope1Id = ArcaId.randomNonZero()
        let scope2Id = ArcaId.randomNonZero()
        let secret = "arcanine-swift-wave5-checkpoint-secret-at-least-32-bytes"
        let envKey = "ARCA9_SWIFT_WAVE5_CP_SECRET"
        let nowSec = Int64(Date().timeIntervalSince1970)

        let relay = try LiveRelayProcess.startMultiRoom(
            extraArguments: [
                "--provider", "filesystem",
                "--data-dir", dataDir.path,
                "--require-auth",
                "--auth-hs256-secret-env", envKey,
            ],
            environment: [envKey: secret]
        )
        defer { relay.stop() }

        let adminS1 = try Self.mintTestRoomTicketHS256(
            secret: secret, subject: "admin", documentId: docId, scopeId: scope1Id,
            perms: ["read", "write", "comment", "seal", "structural"], expiresAt: nowSec + 300
        )
        let readerS2 = try Self.mintTestRoomTicketHS256(
            secret: secret, subject: "reader-s2", documentId: docId, scopeId: scope2Id,
            perms: ["read", "write"], expiresAt: nowSec + 300
        )

        let client = ArcaThinClient(documentId: docId, scopeId: scope1Id)
        let successorClient = ArcaThinClient(documentId: docId, scopeId: scope2Id)
        defer {
            Task {
                await client.disconnect()
                await successorClient.disconnect()
            }
        }

        _ = try await client.connect(url: relay.url, ticket: adminS1)
        let keys = try await client.readRegistryKeys()
        let paraDef = try Self.pinnedKey(from: keys, typeId: "core.paragraph")

        let (pId, tId) = try await Self.createAndPlaceParagraph(on: client, def: paraDef)
        _ = try await client.executeStep(.insertText(textId: tId, scalarIndex: 0, text: "Checkpoint Alpha"))

        let cpV1 = try await client.createCheckpoint(label: "v1")
        XCTAssertEqual(cpV1.label, "v1")
        let cpTemp = try await client.createCheckpoint(label: "temp")
        let listed = try await client.listCheckpoints()
        XCTAssertTrue(listed.contains(where: { $0.checkpointId == cpV1.checkpointId }))
        XCTAssertTrue(listed.contains(where: { $0.checkpointId == cpTemp.checkpointId }))

        let delRes = try await client.deleteCheckpoint(cpTemp.checkpointId)
        XCTAssertTrue(delRes.deleted)
        XCTAssertEqual(delRes.checkpointId, cpTemp.checkpointId)

        let v2Cmd = try await client.executeStep(.insertText(textId: tId, scalarIndex: 16, text: " — Mutated Beta"))
        XCTAssertNotEqual(v2Cmd.stateHash, cpV1.stateHash)

        // Off-room As-Of Reads return v1 state WITHOUT mutating live state!
        let asOfRaw = try await client.readQueryAsOfCheckpoint(
            checkpointId: cpV1.checkpointId,
            query: .document(includeTexts: true, includeComments: true, includeDetached: false, includeRegistry: false)
        )
        XCTAssertEqual(asOfRaw.stateHash, cpV1.stateHash)
        let asOfDoc = try await client.readDocumentAsOfCheckpoint(checkpointId: cpV1.checkpointId)
        XCTAssertEqual(asOfDoc.texts.first(where: { $0.textId == tId })?.visible, "Checkpoint Alpha")

        let asOfSub = try await client.readSubtreeAsOfCheckpoint(checkpointId: cpV1.checkpointId, componentId: pId)
        XCTAssertEqual(asOfSub.texts.first(where: { $0.textId == tId })?.visible, "Checkpoint Alpha")

        let asOfBatch = try await client.readBatchAsOfCheckpoint(
            checkpointId: cpV1.checkpointId,
            queries: [.text(tId), .children(.scopeRoot)]
        )
        XCTAssertEqual(try ArcaReadCodec.decodeTextView(asOfBatch.entries[0]).visible, "Checkpoint Alpha")

        let liveV2Text = try await client.readText(tId).visible
        XCTAssertEqual(liveV2Text, "Checkpoint Alpha — Mutated Beta")

        // SealFromCheckpoint (frame 41) into scope2 + Addition A readSuccessorIdMap (43..=44)!
        let lineage = try await client.sealFromCheckpoint(
            checkpointId: cpV1.checkpointId,
            successorDocumentId: docId,
            successorScopeId: scope2Id
        )
        XCTAssertEqual(lineage.seal?.successorDocumentId, docId)
        XCTAssertEqual(lineage.seal?.successorScopeId, scope2Id)

        let idMapOutcome = try await client.readSuccessorIdMap()
        XCTAssertEqual(idMapOutcome.successorDocumentId, docId)
        XCTAssertEqual(idMapOutcome.successorScopeId, scope2Id)
        let mappedCompId = try XCTUnwrap(idMapOutcome.successorIdMap.components[pId])
        let mappedTextId = try XCTUnwrap(idMapOutcome.successorIdMap.texts[tId])

        _ = try await successorClient.connect(url: relay.url, ticket: readerS2)
        let s2Doc = try await successorClient.readDocument()
        XCTAssertTrue(s2Doc.rootChildren.contains(mappedCompId))
        XCTAssertEqual(s2Doc.texts.first(where: { $0.textId == mappedTextId })?.visible, "Checkpoint Alpha")
    }

    func testWave5MinorM1StateHashRandomNonZeroAndM3ImmediateFeedResubscribe() async throws {
        // [m1] ArcaStateHash.randomNonZero() returns 32 non-zero bytes of type ArcaStateHash.
        let h1: ArcaStateHash = ArcaStateHash.randomNonZero()
        let h2: ArcaStateHash = ArcaStateHash.randomNonZero()
        XCTAssertEqual(h1.bytes.count, 32)
        XCTAssertEqual(h2.bytes.count, 32)
        XCTAssertFalse(h1.isZero)
        XCTAssertFalse(h2.isZero)
        XCTAssertNotEqual(h1, h2)

        // [m3] When onBatch throws during initial subscribeFeed replay, inline FeedUnsubscribe
        // precedes the thrown error so an immediate re-subscribe is never cancelled by a stale Task.
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let relay = try LiveRelayProcess.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let client = ArcaThinClient(documentId: docId, scopeId: scopeId, reconnectPolicy: .disabled)
        defer { Task { await client.disconnect() } }
        _ = try await client.connect(url: relay.url)

        let rootOut = try await client.executeStep(.createRootText)
        let rootTextId = try XCTUnwrap(rootOut.created.first(where: { $0.kind == .rootText })?.id)

        do {
            _ = try await client.subscribeFeed(
                afterCursor: 0,
                mode: .changes,
                onBatch: { _ in
                    throw NSError(domain: "Wave5M3Test", code: 1, userInfo: nil)
                }
            )
            XCTFail("Expected initial onBatch error to propagate")
        } catch {
            // Expected error from onBatch.
        }

        // Immediately re-subscribe and verify live events are STILL delivered (not cancelled by racy unsub)!
        let liveReceived = LockedFlag()
        let resub = try await client.subscribeFeed(
            afterCursor: 0,
            mode: .changes,
            onBatch: { batch in
                for _ in batch.entries {
                    _ = liveReceived.increment()
                }
            }
        )
        guard case .caughtUp = resub else {
            return XCTFail("Expected .caughtUp on immediate re-subscribe")
        }
        let baseline = liveReceived.count()
        _ = try await client.executeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "AfterResub"))

        let deadline = Date().addingTimeInterval(3.0)
        while Date() < deadline && liveReceived.count() <= baseline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertGreaterThan(
            liveReceived.count(),
            baseline,
            "Immediate re-subscribe after initial onBatch throw must continue receiving live feed batches"
        )
        try await client.unsubscribeFeed()
    }

    func testWaveD_ClientExtractSubjectDeriveServiceWriterWireFramesAndSealedFeedOnLineage() async throws {
        // 1. ArcaRoomTicket.extractSubject: valid Unicode sub, rejects '=' padding & malformed tokens.
        let docId = try ArcaId(hex: "0102030405060708090a0b0c0d0e0f10")
        let scopeId = try ArcaId(hex: "1112131415161718191a1b1c1d1e1f20")
        let secret = "arcanine-swift-waved-client-parity-secret-at-least-32-bytes"
        let nowSec = Int64(Date().timeIntervalSince1970)
        let unicodeTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "user:álvaro-🚀",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read", "write", "seal"],
            expiresAt: nowSec + 300
        )
        XCTAssertEqual(ArcaRoomTicket.extractSubject(from: unicodeTicket), "user:álvaro-🚀")
        XCTAssertNil(ArcaRoomTicket.extractSubject(from: "not-a-jwt"))
        XCTAssertNil(ArcaRoomTicket.extractSubject(from: ""))
        XCTAssertNil(ArcaRoomTicket.extractSubject(from: "a.b"))
        // Reject '=' base64 padding cleanly (matching TS extractTicketSubject!).
        XCTAssertNil(ArcaRoomTicket.extractSubject(from: "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyOmEifQ==.c2ln"))
        // Missing sub claim -> nil.
        XCTAssertNil(ArcaRoomTicket.extractSubject(from: "eyJhbGciOiJIUzI1NiJ9.eyJyb2xlIjoiYWRtaW4ifQ.c2ln"))

        // 2. ArcaThinClient.deriveServiceWriterActorId matches exact SHA-256 domain-separated formula.
        let derived = ArcaThinClient.deriveServiceWriterActorId(documentId: docId, scopeId: scopeId)
        XCTAssertFalse(derived.isZero)
        XCTAssertEqual(derived, ArcaThinClient.deriveServiceWriterActorId(documentId: docId, scopeId: scopeId))
        XCTAssertNotEqual(derived, ArcaThinClient.deriveServiceWriterActorId(documentId: scopeId, scopeId: docId))

        // 3. Wave C additive wire frames: ClientHello 8th (deviceId), ServerHello 9th (assignedActorId),
        //    ChangeGroupStart 4th (preconditions 1..=64) round-trip + reject invalid values!
        let sessionId = ArcaId.randomNonZero()
        let assignedActor = ArcaId.randomNonZero()
        let regHash = ArcaStateHash.randomNonZero()
        let stateHash = ArcaStateHash.randomNonZero()
        let groupId = ArcaId.randomNonZero()

        let helloWithDevice = ArcaWireFrame.clientHello(
            sessionId: sessionId,
            documentId: docId,
            scopeId: scopeId,
            officialRegistry: regHash,
            stateProfiles: ["core.generic.v1"],
            requestId: 1,
            deviceId: "pod-swift-01"
        )
        let helloDecoded = try ArcaWireFrame.decode(try helloWithDevice.encode())
        XCTAssertEqual(helloDecoded, helloWithDevice)
        if case .clientHello(_, _, _, _, _, _, _, let dev) = helloDecoded.payload {
            XCTAssertEqual(dev, "pod-swift-01")
        } else {
            XCTFail("Expected ClientHello payload")
        }

        let serverHelloAssigned = ArcaWireFrame(
            frameType: .serverHello,
            sessionId: sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: 1,
            payload: .serverHello(
                maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                presence: true,
                artifacts: .executable,
                stateHash: stateHash,
                officialRegistry: regHash,
                stateProfiles: ["core.generic.v1"],
                assignedActorId: assignedActor
            )
        )
        let serverDecoded = try ArcaWireFrame.decode(try serverHelloAssigned.encode())
        XCTAssertEqual(serverDecoded, serverHelloAssigned)
        try serverDecoded.validateServerHello(against: helloDecoded)
        if case .serverHello(_, _, _, _, _, _, let decodedAssigned) = serverDecoded.payload {
            XCTAssertEqual(decodedAssigned, assignedActor)
        } else {
            XCTFail("Expected ServerHello payload")
        }

        let condStart = ArcaWireFrame.changeGroupStart(
            sessionId: sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: 9,
            groupId: groupId,
            totalChanges: 3,
            totalBytes: 512,
            preconditions: [.stateHashEquals(stateHash)]
        )
        let condStartDecoded = try ArcaWireFrame.decode(try condStart.encode())
        XCTAssertEqual(condStartDecoded, condStart)

        // Reject empty and >64 preconditions on ChangeGroupStart!
        let emptyPrecondStart = ArcaWireFrame.changeGroupStart(
            sessionId: sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: 10,
            groupId: groupId,
            totalChanges: 1,
            totalBytes: 10,
            preconditions: []
        )
        XCTAssertThrowsError(try emptyPrecondStart.encode())
        let tooManyPreconds = Array(repeating: ArcaHostPrecondition.stateHashEquals(stateHash), count: 65)
        let overflowPrecondStart = ArcaWireFrame.changeGroupStart(
            sessionId: sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: 11,
            groupId: groupId,
            totalChanges: 1,
            totalBytes: 10,
            preconditions: tooManyPreconds
        )
        XCTAssertThrowsError(try overflowPrecondStart.encode())

        // 4. Live relay: writerActorId on ArcaThinClientSnapshot (serviceWriter vs session vs disconnected)
        //    AND onLineage callback on already-sealed scope feed subscribe (ArcaThinClient + ArcaThinDocumentStore)!
        let scope2Id = ArcaId.randomNonZero()
        let dataDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-swift-waved-client-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dataDir) }

        let envKey = "ARCA9_SWIFT_WAVED_CLIENT_SECRET"
        let relay = try LiveRelayProcess.startMultiRoom(
            extraArguments: [
                "--provider", "filesystem",
                "--data-dir", dataDir.path,
                "--require-auth",
                "--auth-hs256-secret-env", envKey,
                "--seal-policy", "anytime",
            ],
            environment: [envKey: secret]
        )
        defer { relay.stop() }

        let writerClient = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            actorMode: .serviceWriter,
            reconnectPolicy: .disabled
        )
        defer { Task { await writerClient.disconnect() } }
        let disconnectedSnap: ArcaThinClientSnapshot = await writerClient.snapshot()
        XCTAssertNil(disconnectedSnap.writerActorId)

        _ = try await writerClient.connect(url: relay.url, ticket: unicodeTicket)
        let connectedSnap: ArcaThinClientSnapshot = await writerClient.snapshot()
        XCTAssertEqual(connectedSnap.writerActorId, derived)
        XCTAssertNotEqual(connectedSnap.writerActorId, connectedSnap.actorId)

        let rootOut = try await writerClient.executeStep(.createRootText)
        let rootTextId = try XCTUnwrap(rootOut.created.first(where: { $0.kind == .rootText })?.id)
        _ = try await writerClient.executeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "before-seal"))

        // Seal scope1 -> scope2 so scope1 is already sealed before subscribing!
        let sealLineage = try await writerClient.sealDocument(
            successorDocumentId: docId,
            successorScopeId: scope2Id
        )
        XCTAssertEqual(sealLineage.seal?.successorScopeId, scope2Id)

        // Fresh ArcaThinClient subscribing to the already-sealed feed receives unsolicited ScopeLineage
        // via onLineage (and throwing inside onLineage stays isolated!).
        let subClient = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            actorMode: .session,
            reconnectPolicy: .disabled
        )
        defer { Task { await subClient.disconnect() } }
        _ = try await subClient.connect(url: relay.url, ticket: unicodeTicket)
        let sessionSnap = await subClient.snapshot()
        XCTAssertEqual(sessionSnap.writerActorId, sessionSnap.actorId)

        let lineageCount = LockedFlag()
        let batchEntries = LockedFlag()
        let subRes = try await subClient.subscribeFeed(
            afterCursor: 0,
            mode: .changes,
            onBatch: { batch in
                for _ in batch.entries {
                    _ = batchEntries.increment()
                }
            },
            onLineage: { lineage in
                XCTAssertEqual(lineage.seal?.successorScopeId, scope2Id)
                XCTAssertNotNil(lineage.successorIdMap)
                _ = lineageCount.increment()
                throw NSError(domain: "OnLineageIsolationTest", code: 42, userInfo: nil)
            }
        )
        guard case .caughtUp = subRes else {
            return XCTFail("Expected .caughtUp on sealed feed subscribe")
        }
        let lineageDeadline = Date().addingTimeInterval(3.0)
        while Date() < lineageDeadline && lineageCount.count() == 0 {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertEqual(lineageCount.count(), 1, "Already-sealed feed subscribe must deliver unsolicited ScopeLineage once")
        XCTAssertGreaterThanOrEqual(batchEntries.count(), 2)
        // Session survived the throwing onLineage callback and can cleanly unsubscribe!
        try await subClient.unsubscribeFeed()
        await subClient.disconnect()

        // Also verify ArcaThinDocumentStore.subscribeFeed forwards onLineage cleanly!
        let storeSub = await MainActor.run {
            ArcaThinDocumentStore(
                documentId: docId,
                scopeId: scopeId,
                reconnectPolicy: .disabled
            )
        }
        _ = try await storeSub.connect(url: relay.url, ticket: unicodeTicket)
        let storeLineageCount = LockedFlag()
        let storeFeedRes = try await storeSub.subscribeFeed(
            afterCursor: 0,
            mode: .changes,
            onBatch: { _ in },
            onLineage: { lineage in
                XCTAssertEqual(lineage.seal?.successorScopeId, scope2Id)
                _ = storeLineageCount.increment()
            }
        )
        guard case .caughtUp = storeFeedRes else {
            return XCTFail("Expected .caughtUp on ArcaThinDocumentStore sealed feed subscribe")
        }
        let storeDeadline = Date().addingTimeInterval(3.0)
        while Date() < storeDeadline && storeLineageCount.count() == 0 {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertEqual(storeLineageCount.count(), 1, "ArcaThinDocumentStore.subscribeFeed must forward onLineage")
        try await storeSub.unsubscribeFeed()
        await storeSub.disconnect()
        await writerClient.disconnect()
    }

    /// Wave E Item 15(c) regression (ported `reads-writes/p15-read-only-ticket.ts`):
    /// A read-only Room Ticket must complete all read APIs, reject plain/conditional/multi-frame
    /// bulk writes AND `undoMark()` non-terminally with `Forbidden` (without trailing bulk Nacks
    /// tearing down the session or misattributing `undoMark`), and still serve `readText()` afterward.
    func testWaveEItem15c_ReadOnlyTicketSurvivesPipelinedExecuteBulkCommandNackStorm() async throws {
        let secret = "swift-wave-e-item15c-secret-0123456789abcdef"
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let relay = try LiveRelayProcess.start(
            documentId: docId,
            scopeId: scopeId,
            extraArguments: [
                "--require-auth",
                "--auth-hs256-secret-env", "ARCA9_TEST_HS256",
            ],
            environment: ["ARCA9_TEST_HS256": secret]
        )
        defer { relay.stop() }

        let now = Int64(Date().timeIntervalSince1970)
        let writeTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swift-writer",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read", "write", "presence"],
            expiresAt: now + 3600
        )
        let readTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swift-reader",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read"],
            expiresAt: now + 3600
        )

        let writer = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: .disabled
        )
        defer { Task { await writer.disconnect() } }
        let writerSnap = try await writer.connect(url: relay.url, ticket: writeTicket)
        let paraDef = try Self.pinnedKey(from: writerSnap.registryKeys, typeId: "core.paragraph")
        let (compId, textId) = try await Self.createAndPlaceParagraph(on: writer, def: paraDef)
        _ = try await writer.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "hello"))

        let reader = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: .disabled
        )
        defer { Task { await reader.disconnect() } }
        _ = try await reader.connect(url: relay.url, ticket: readTicket)

        // All read APIs succeed on read-only ticket.
        let docView = try await reader.readDocument(includeTexts: true, includeComments: false)
        XCTAssertGreaterThanOrEqual(docView.components.count, 1)
        let subtreeWithHash = try await reader.readSubtreeWithHash(compId)
        XCTAssertEqual(subtreeWithHash.subtreeSha256.data.count, 32)
        let batch = try await reader.readBatch([.component(compId)])
        XCTAssertEqual(batch.entries.count, 1)
        let budget = try await reader.readBudgetReport()
        XCTAssertGreaterThan(budget.dimensions.count, 0)
        _ = try await reader.readPlacementDiagnostics()

        // 1. Plain insertText -> Forbidden, session remains .connected.
        do {
            _ = try await reader.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "x"))
            XCTFail("Expected plain insertText on read-only ticket to fail")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden", "Expected Forbidden for plain insertText, got \(err)")
        }
        var snap = await reader.snapshot()
        XCTAssertEqual(snap.status, .connected)

        // 2. Conditional tag 20 -> Forbidden, session remains .connected.
        do {
            _ = try await reader.executeConditionalTransaction(
                preconditions: [.subtreeHashEquals(componentId: compId, expectedSubtreeSha256: subtreeWithHash.subtreeSha256)],
                steps: [.insertText(textId: textId, scalarIndex: 0, text: "x")]
            )
            XCTFail("Expected conditional transaction on read-only ticket to fail")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden", "Expected Forbidden for conditional tx, got \(err)")
        }
        snap = await reader.snapshot()
        XCTAssertEqual(snap.status, .connected)

        // 3. Multi-frame pipelined executeBulkCommand (Start + multiple Chunks + Commit) -> Forbidden,
        //    trailing Nacks must be dropped without tearing down the session!
        let largeBulkPayload = try ArcaHostCommandCodec.encodeTransaction([
            .insertText(textId: textId, scalarIndex: 0, text: String(repeating: "x", count: 3200)),
        ])
        do {
            _ = try await reader.executeBulkCommand(largeBulkPayload, chunkBytes: 1024)
            XCTFail("Expected executeBulkCommand on read-only ticket to fail")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden", "Expected Forbidden for bulk command, got \(err)")
        }
        snap = await reader.snapshot()
        XCTAssertEqual(snap.status, .connected)

        // 4. Immediate undoMark() -> receives its OWN Forbidden diagnostic (NOT stale "bulk command")
        //    and session stays .connected!
        do {
            _ = try await reader.undoMark()
            XCTFail("Expected undoMark on read-only ticket to fail")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden", "Expected Forbidden for undoMark, got \(err)")
            let desc = String(describing: err)
            XCTAssertFalse(
                desc.lowercased().contains("bulk command"),
                "undoMark must not fail with stale bulk-command Nack error; got: \(desc)"
            )
        }
        snap = await reader.snapshot()
        XCTAssertEqual(snap.status, .connected, "Session must stay connected after rejected bulk + undoMark")

        // 5. Subsequent readText succeeds and text is unchanged!
        let textAfter = try await reader.readText(textId)
        XCTAssertEqual(textAfter.visible, "hello")

        await reader.disconnect()
        await writer.disconnect()
    }
    #endif

    // MARK: - Wave D Fix Red-First Regression (Minor #7)

    func testWaveDFix_Minor7_ServerHelloRejectsAllZeroAssignedActorIdOnEncodeAndDecode() throws {
        let sessionId = ArcaId.randomNonZero()
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let stateHash = ArcaStateHash.randomNonZero()
        let regHash = ArcaStateHash.randomNonZero()

        // 1. Encode MUST reject all-zero assignedActorId with ArcaError.invalidCbor.
        let zeroAssignedFrame = ArcaWireFrame(
            frameType: .serverHello,
            sessionId: sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: 1,
            payload: .serverHello(
                maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                presence: true,
                artifacts: .executable,
                stateHash: stateHash,
                officialRegistry: regHash,
                stateProfiles: ["core.generic.v1"],
                assignedActorId: .zero
            )
        )
        do {
            _ = try zeroAssignedFrame.encode()
            XCTFail("Expected ServerHello.encode() to reject all-zero assignedActorId")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "InvalidCbor", "Expected InvalidCbor on all-zero ServerHello assignedActorId encode, got \(err)")
        }

        // 2. Decode MUST reject raw CBOR ServerHello carrying 16 zero bytes as 9th payload item with ArcaError.invalidCbor.
        let rawEnvelope = ArcaCborCodec.Value.map([
            (.text("protocol_version"), .uint(UInt64(ArcaWireFrame.supportedProtocolVersion))),
            (.text("frame_type"), .uint(ArcaWireFrameType.serverHello.rawValue)),
            (.text("session_id"), .bytes(sessionId.data)),
            (.text("document_id"), .bytes(docId.data)),
            (.text("scope_id"), .bytes(scopeId.data)),
            (.text("request_id"), .uint(1)),
            (.text("payload"), .array([
                .uint(ArcaWireFrame.defaultMaxFrameBytes),
                .bool(true),
                .uint(UInt64(ArcaArtifactTuple.executable.changeBodyVersion)),
                .uint(UInt64(ArcaArtifactTuple.executable.canonicalStateEpoch)),
                .uint(UInt64(ArcaArtifactTuple.executable.snapshotBlobVersion)),
                .bytes(stateHash.data),
                .bytes(regHash.data),
                .array([.text("core.generic.v1")]),
                .bytes(Data(repeating: 0, count: 16)),
            ])),
            (.text("checksum"), .null),
        ])
        let rawBytes = ArcaCborCodec.encodeValue(rawEnvelope)
        do {
            _ = try ArcaWireFrame.decode(rawBytes)
            XCTFail("Expected ServerHello.decode() to reject all-zero 9th element assigned_actor_id")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "InvalidCbor", "Expected InvalidCbor on all-zero ServerHello assigned_actor_id decode, got \(err)")
        }
    }
}
