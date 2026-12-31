import Arca9Client
@testable import Arca9SwiftUI
import Arca9TestSupport
import CArca9FFI
import CryptoKit
import Foundation
import XCTest

final class ArcaWave5NativeParityTests: XCTestCase {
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
        from entries: [ArcaEffectiveRegistryEntryView],
        typeId: String,
        schemaVersion: UInt32 = 1
    ) throws -> ArcaPinnedDefinitionKey {
        let entry = try XCTUnwrap(
            entries.first(where: { $0.typeId == typeId && $0.schemaVersion == UInt64(schemaVersion) }),
            "Missing registry definition \(typeId)@\(schemaVersion)"
        )
        return ArcaPinnedDefinitionKey(
            typeId: entry.typeId,
            schemaVersion: UInt32(entry.schemaVersion),
            definitionHash: try ArcaStateHash(data: entry.definitionHash)
        )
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
            let binaryURL = try ArcaWave5NativeParityTests.resolveRelayBinaryURL()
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
    }
    #endif

    private final class LockedFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var flag = false
        private var counter = 0
        func set(_ value: Bool) { lock.withLock { flag = value } }
        func get() -> Bool { lock.withLock { flag } }
        func increment() -> Int { lock.withLock { counter += 1; return counter } }
        func count() -> Int { lock.withLock { counter } }
    }

    @MainActor
    private func waitUntil(
        timeoutSeconds: TimeInterval = 5.0,
        file: StaticString = #filePath,
        line: UInt = #line,
        condition: @MainActor () -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while Date() < deadline {
            if condition() {
                return
            }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTFail("Timed out after \(timeoutSeconds)s waiting for condition", file: file, line: line)
    }

    // MARK: - 1. All 21 Native C ABI v1.3 Functions & Subcodes (12/3, 12/4)

    func testNativeAbiV1_3All21FunctionsDeferredHashUndoMarksBudgetAndSeedSuccessor() throws {
        // Verify ABI version 1.3 and ARCA_CAP_NATIVE_ABI_V1_3 (0x100) / ARCA_CAP_ALL (0x1E5).
        let version = try ArcaRuntimeHandle.checkAbiVersion(expectedMajor: 1, minimumMinor: 3)
        XCTAssertEqual(version.major, 1)
        XCTAssertEqual(version.minor, 3)
        let caps = try ArcaRuntimeHandle.capabilities()
        XCTAssertEqual(caps.capabilityFlags, 0x1E5)
        XCTAssertNotEqual(caps.capabilityFlags & ArcaNativeAbiConstants.capabilityNativeAbiV1_3, 0)
        XCTAssertEqual(ArcaNativeAbiConstants.subcodeStaleUndoMarkEvicted, 3)
        XCTAssertEqual(ArcaNativeAbiConstants.subcodeStaleUndoMarkStale, 4)

        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let actorA = ArcaId.randomNonZero()
        let actorB = ArcaId.randomNonZero()

        let rtA = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorA)
        let registry = try rtA.effectiveRegistry()
        let calloutDef = try Self.pinnedKey(from: registry, typeId: "core.callout")
        let paraDef = try Self.pinnedKey(from: registry, typeId: "core.paragraph")

        // 1-3: setAuthoringPrivileges / hasStructuralPrivilege / lastErrorMessage + ScopePolicyV1.
        XCTAssertFalse(try rtA.hasStructuralPrivilege())
        try rtA.setAuthoringPrivileges(structural: true)
        XCTAssertTrue(try rtA.hasStructuralPrivilege())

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
        _ = try rtA.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.setScopePolicy(policy))
        )
        XCTAssertEqual(try rtA.readScopePolicy()?.effective, policy)

        // Drop structural privilege -> creating protected core.callout fails with PermissionDenied
        // (mapped to ARCA_STATUS_RUNTIME_ERROR in C ABI v1.3) & populates lastErrorMessage().
        try rtA.setAuthoringPrivileges(structural: false)
        XCTAssertFalse(try rtA.hasStructuralPrivilege())
        do {
            _ = try rtA.transactHostCommandDeferredHash(
                undoable: true,
                command: try ArcaHostCommandCodec.encodeStep(
                    .createComponent(definition: calloutDef, initialFields: [("variant", .text("info"))], references: [])
                )
            )
            XCTFail("Expected PermissionDenied (RuntimeError) without structural privilege")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "RuntimeError")
        }
        let errMsg = try rtA.lastErrorMessage()
        XCTAssertFalse(errMsg.isEmpty)
        XCTAssertTrue(
            errMsg.localizedCaseInsensitiveContains("structural")
                || errMsg.localizedCaseInsensitiveContains("protected")
                || errMsg.localizedCaseInsensitiveContains("permission"),
            "Expected structural permission diagnostic in lastErrorMessage, got: \(errMsg)"
        )

        // Re-enable structural privilege -> create parent callout + child paragraph in slot "content".
        try rtA.setAuthoringPrivileges(structural: true)
        let calloutCommit = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(
                .createComponent(definition: calloutDef, initialFields: [("variant", .text("info"))], references: [])
            )
        )
        let calloutId = try XCTUnwrap(
            calloutCommit.created.first(where: { $0.kind == .component })?.id
        )
        _ = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(
                .place(kind: .attach, componentId: calloutId, target: .scopeRoot, before: .start, after: .end)
            )
        )

        let childCommit = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(
                .createComponent(definition: paraDef, initialFields: [], references: [])
            )
        )
        let childId = try XCTUnwrap(childCommit.created.first(where: { $0.kind == .component })?.id)
        let childTextId = try XCTUnwrap(childCommit.created.first(where: { $0.kind == .text })?.id)
        _ = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(
                .place(
                    kind: .attach,
                    componentId: childId,
                    target: .slot(parent: calloutId, slot: "content"),
                    before: .start,
                    after: .end
                )
            )
        )

        // Create a canonical root text via host command tag 15 (.createRootText).
        let rootTextCommit = try rtA.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.createRootText)
        )
        let rootTextId = try XCTUnwrap(
            rootTextCommit.created.first(where: { $0.kind == .rootText })?.id
        )

        // 4: commitTransactionDeferredHash (manual tx open + executeHostCommand + commitTransactionDeferredHash).
        try rtA.closeUndoGroup()
        let tx = try rtA.beginTransaction(undoable: true)
        _ = try rtA.executeHostCommand(
            txHandle: tx,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "DeferredTx"))
        )
        let manualDeferred = try rtA.commitTransactionDeferredHash(txHandle: tx)
        XCTAssertFalse(manualDeferred.outboundChangeBytes.isEmpty)
        XCTAssertEqual(try rtA.visibleText(textId: rootTextId), "DeferredTx")

        // 5-6: undoDeferredHash & redoDeferredHash + undoDepth & redoDepth.
        let depthBeforeUndo = try rtA.undoDepth()
        XCTAssertGreaterThanOrEqual(depthBeforeUndo, 2)
        let undone = try XCTUnwrap(try rtA.undoDeferredHash())
        XCTAssertFalse(undone.outboundChangeBytes.isEmpty)
        XCTAssertEqual(try rtA.visibleText(textId: rootTextId), "")
        XCTAssertEqual(try rtA.redoDepth(), 1)

        let redone = try XCTUnwrap(try rtA.redoDeferredHash())
        XCTAssertFalse(redone.outboundChangeBytes.isEmpty)
        XCTAssertEqual(try rtA.visibleText(textId: rootTextId), "DeferredTx")
        XCTAssertEqual(try rtA.redoDepth(), 0)

        // 7-8: undoMark + undoToMarkDeferredHash + UndoMarkStale (12/4).
        let mark1 = try rtA.undoMark()
        try rtA.closeUndoGroup()
        _ = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: childTextId, scalarIndex: 0, text: "First "))
        )
        try rtA.closeUndoGroup()
        _ = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: childTextId, scalarIndex: 6, text: "Second"))
        )
        XCTAssertEqual(try rtA.readText(childTextId).visible, "First Second")
        let undoToMarkRes = try rtA.undoToMarkDeferredHash(markId: mark1)
        XCTAssertEqual(undoToMarkRes.changes.count, 2)
        XCTAssertEqual(try rtA.readText(childTextId).visible, "")

        // Undo past a captured mark -> UndoMarkStale (status 12, subcode 4)!
        let staleMark = try rtA.undoMark()
        _ = try rtA.undoDeferredHash()
        do {
            _ = try rtA.undoToMarkDeferredHash(markId: staleMark)
            XCTFail("Expected UndoMarkStale (12/4)")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "UndoMarkStale")
            if case .abiError(let detail) = err {
                XCTAssertEqual(detail.status, ARCA_STATUS_STALE_TRANSACTION)
                XCTAssertEqual(detail.subcode, ArcaNativeAbiConstants.subcodeStaleUndoMarkStale)
            }
        }
        _ = try XCTUnwrap(try rtA.redoDeferredHash())

        // 9: tombstoneSubtreeDeferredHash.
        let tombCommit = try rtA.tombstoneSubtreeDeferredHash(componentId: calloutId, undoable: true)
        XCTAssertFalse(tombCommit.outboundChangeBytes.isEmpty)
        XCTAssertEqual(try rtA.readComponent(calloutId).lifecycle, .tombstoned)
        XCTAssertEqual(try rtA.readComponent(childId).lifecycle, .tombstoned)

        // 10: budgetReport().
        let budget = try rtA.budgetReport()
        XCTAssertEqual(budget.version, 1)
        XCTAssertFalse(budget.dimensions.isEmpty)
        XCTAssertTrue(budget.dimensions.contains(where: { $0.used > 0 && $0.hardLimit > 0 }))

        // 11: applyChangesDeferredHash on replica B -> bit-for-bit stateHash convergence!
        let snapA = try rtA.snapshot()
        let rtB = try ArcaRuntimeHandle(snapshotBytes: snapA.snapshotBlobBytes, actorId: actorB)
        let postSnapEdit = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 10, text: " +Sync"))
        )
        let deferredApply = try rtB.applyChangesDeferredHash([postSnapEdit.outboundChangeBytes])
        XCTAssertEqual(deferredApply.acceptedChanges, 1)
        XCTAssertEqual(try rtA.stateHash(), try rtB.stateHash())
        XCTAssertEqual(try rtB.visibleText(textId: rootTextId), "DeferredTx +Sync")

        // 12: UndoMarkEvicted (status 12, subcode 3) by pushing >1,000 undo entries onto an isolated runtime!
        let rtEvict = try ArcaRuntimeHandle(
            documentId: ArcaId.randomNonZero(),
            scopeId: ArcaId.randomNonZero(),
            actorId: ArcaId.randomNonZero()
        )
        let evictRootRes = try rtEvict.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.createRootText)
        )
        let evictTextId = try XCTUnwrap(
            evictRootRes.created.first(where: { $0.kind == .rootText })?.id
        )
        _ = try rtEvict.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: evictTextId, scalarIndex: 0, text: "0"))
        )
        let evictedMark = try rtEvict.undoMark()
        for i in 1...1005 {
            try rtEvict.closeUndoGroup()
            _ = try rtEvict.transactHostCommandDeferredHash(
                undoable: true,
                command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: evictTextId, scalarIndex: UInt64(i), text: "x"))
            )
        }
        do {
            _ = try rtEvict.undoToMarkDeferredHash(markId: evictedMark)
            XCTFail("Expected UndoMarkEvicted (12/3) after exceeding 1,000-entry undo ring")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "UndoMarkEvicted")
            if case .abiError(let detail) = err {
                XCTAssertEqual(detail.status, ARCA_STATUS_STALE_TRANSACTION)
                XCTAssertEqual(detail.subcode, ArcaNativeAbiConstants.subcodeStaleUndoMarkEvicted)
            }
        }

        // 13: seedSuccessorWithIdMap -> deterministic SuccessorIdMap + seedChanges applied on fresh successor!
        let succDocId = ArcaId.randomNonZero()
        let succScopeId = ArcaId.randomNonZero()
        let seedActorId = ArcaId.randomNonZero()
        let liveCompRes = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(
                .createComponent(definition: paraDef, initialFields: [], references: [])
            )
        )
        let liveCompId = try XCTUnwrap(liveCompRes.created.first(where: { $0.kind == .component })?.id)
        let liveTextId = try XCTUnwrap(liveCompRes.created.first(where: { $0.kind == .text })?.id)
        _ = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(
                .place(kind: .attach, componentId: liveCompId, target: .scopeRoot, before: .start, after: .end)
            )
        )
        _ = try rtA.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: liveTextId, scalarIndex: 0, text: "Seeded Text"))
        )

        let seedOutcome = try rtA.seedSuccessorWithIdMap(
            successorDocumentId: succDocId,
            successorScopeId: succScopeId,
            seedActorId: seedActorId
        )
        XCTAssertFalse(seedOutcome.seedChanges.isEmpty)
        let mappedComp = try XCTUnwrap(seedOutcome.successorIdMap.components[liveCompId])
        let mappedText = try XCTUnwrap(seedOutcome.successorIdMap.texts[liveTextId])

        let rtSucc = try ArcaRuntimeHandle(
            documentId: succDocId,
            scopeId: succScopeId,
            actorId: ArcaId.randomNonZero()
        )
        let appliedSeed = try rtSucc.applyChangesDeferredHash(seedOutcome.seedChanges)
        XCTAssertEqual(appliedSeed.acceptedChanges, UInt64(seedOutcome.seedChanges.count))
        if case .attached = try rtSucc.readComponent(mappedComp).lifecycle {
            // Expected attached component in successor scope.
        } else {
            XCTFail("Expected mappedComp to be .attached in successor scope")
        }
        XCTAssertEqual(try rtSucc.readText(mappedText).visible, "Seeded Text")
    }

    // MARK: - 2. Chunked >4,096-Op Transactions (commitTransactionChunked & transactHostCommandChunked)

    func testNativeAbiV1_3ChunkedTransactionsOver4096OpsConvergeAcrossReplicas() throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let rtA = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())
        let rtB = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())

        let rootTextRes = try rtA.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.createRootText)
        )
        let textId = try XCTUnwrap(
            rootTextRes.created.first(where: { $0.kind == .rootText })?.id
        )
        _ = try rtB.applyChangesDeferredHash([rootTextRes.outboundChangeBytes])

        // 1. commitTransactionChunkedDeferredHash with 4,200 insert operations -> multi-chunk atomic group!
        let tx = try rtA.beginTransaction(undoable: true)
        for i in 0..<4200 {
            _ = try rtA.executeHostCommand(
                txHandle: tx,
                command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: textId, scalarIndex: UInt64(i), text: "a"))
            )
        }
        let chunkedTx = try rtA.commitTransactionChunkedDeferredHash(txHandle: tx)
        XCTAssertGreaterThan(chunkedTx.changes.count, 1, ">4,096 ops must emit >1 chunked atomic-group change")
        XCTAssertEqual(chunkedTx.changeIds.count, chunkedTx.changes.count)
        let groupExt = try XCTUnwrap(ArcaHostCommandCodec.extractAtomicGroupExtension(chunkedTx.changes[0]))
        XCTAssertEqual(groupExt.count, UInt32(chunkedTx.changes.count))

        // 2. transactHostCommandChunkedDeferredHash with 4,200 step commands -> multi-chunk atomic group!
        var steps: [ArcaHostStepCommand] = []
        steps.reserveCapacity(4200)
        for i in 0..<4200 {
            steps.append(.insertText(textId: textId, scalarIndex: UInt64(4200 + i), text: "b"))
        }
        let bigCmdBytes = try ArcaHostCommandCodec.encodeTransaction(steps)
        let chunkedHost = try rtA.transactHostCommandChunkedDeferredHash(undoable: true, command: bigCmdBytes)
        XCTAssertGreaterThan(chunkedHost.changes.count, 1)

        // Apply both multi-chunk sequences on replica B -> bit-for-bit convergence!
        _ = try rtB.applyChangesDeferredHash(chunkedTx.changes + chunkedHost.changes)
        XCTAssertEqual(try rtA.stateHash(), try rtB.stateHash())
        XCTAssertEqual(try rtB.visibleText(textId: textId).count, 8400)
    }

    // MARK: - 3. ArcaObservableDocument hashMode (.deferred vs .eager) & On-Demand stateHashHex()

    @MainActor
    func testObservableDocumentDeferredHashModeAndOnDemandStateHashHex() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()

        let deferredDoc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero,
            hashMode: .deferred
        )
        let eagerDoc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero,
            hashMode: .eager
        )

        XCTAssertEqual(deferredDoc.hashMode, .deferred)
        let createRoot = try await deferredDoc.transactHostCommandDeferredHash(
            try ArcaHostCommandCodec.encodeStep(.createRootText),
            undoable: false
        )
        let rootTextId = try XCTUnwrap(
            createRoot.created.first(where: { $0.kind == .rootText })?.id
        )
        _ = try await deferredDoc.transactHostCommandDeferredHash(
            try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "Deferred UI Edit")),
            undoable: true
        )
        XCTAssertTrue(deferredDoc.isStateHashDeferred)
        let outbound = deferredDoc.drainOutboundChanges()
        XCTAssertEqual(outbound.count, 2)

        _ = try await eagerDoc.applyRemoteChanges(outbound)
        let resolvedHex = try await deferredDoc.stateHashHex()
        XCTAssertFalse(deferredDoc.isStateHashDeferred)
        XCTAssertEqual(resolvedHex, eagerDoc.stateHash.hex)
    }

    // MARK: - 4. Addition C Native ArcaDeviceActorStore (flock Contention, Crash Recovery, Rotation, Fault Injection)

    func testAdditionCNativeDeviceActorStoreFlockContentionAmbiguousCrashAndRotationInvariants() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-swift-wave5-flock-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let manager = try ArcaDeviceActorLeaseManager.fileBacked(directory: dir)

        let lease1 = await manager.acquire(documentId: docId, scopeId: scopeId)
        let l1Reused = await lease1.reused
        let l1Locked = await lease1.holdsExclusiveLock
        XCTAssertFalse(l1Reused)
        XCTAssertTrue(l1Locked)
        let r1 = await lease1.rotationReason
        let a1 = await lease1.actorId
        XCTAssertEqual(r1, .freshStorage)
        XCTAssertFalse(a1.isZero)

        // Concurrent flock contention -> second acquire fails closed with .lockContended & distinct ActorId!
        let contended = await manager.acquire(documentId: docId, scopeId: scopeId)
        let cReused = await contended.reused
        let cLocked = await contended.holdsExclusiveLock
        XCTAssertFalse(cReused)
        XCTAssertFalse(cLocked)
        let rContended = await contended.rotationReason
        let aContended = await contended.actorId
        XCTAssertEqual(rContended, .lockContended)
        XCTAssertNotEqual(aContended, a1)
        await contended.release()

        // Clean quiescent lifecycle -> next session REUSES exact same ActorId!
        await lease1.markCaughtUp()
        await lease1.markAmbiguousBeforeSend()
        await lease1.clearAmbiguousOnQuiescence()
        await lease1.release()

        let lease2 = await manager.acquire(documentId: docId, scopeId: scopeId)
        let l2Reused = await lease2.reused
        let l2Locked = await lease2.holdsExclusiveLock
        XCTAssertTrue(l2Reused)
        XCTAssertTrue(l2Locked)
        let r2 = await lease2.rotationReason
        let a2 = await lease2.actorId
        XCTAssertEqual(r2, .none)
        XCTAssertEqual(a2, a1, "Clean quiescent shutdown must reuse persisted ActorId")

        // Simulated hard crash after pre-send markAmbiguousBeforeSend() -> rotates!
        await lease2.markCaughtUp()
        await lease2.markAmbiguousBeforeSend()
        await lease2.release()

        let lease3 = await manager.acquire(documentId: docId, scopeId: scopeId)
        let l3Reused = await lease3.reused
        let l3Locked = await lease3.holdsExclusiveLock
        XCTAssertFalse(l3Reused)
        XCTAssertTrue(l3Locked)
        let r3 = await lease3.rotationReason
        let a3 = await lease3.actorId
        XCTAssertEqual(r3, .ambiguousPreviousSession)
        XCTAssertNotEqual(a3, a1, "Ambiguous previous session MUST rotate ActorId to prevent ActorFork")

        // Local commit before catch-up -> immediate rotation + ambiguous = true!
        let rotatedPreCatchUp = await lease3.onLocalCommitBeforeCatchUp()
        XCTAssertNotEqual(rotatedPreCatchUp, a3)
        let rPre = await lease3.rotationReason
        XCTAssertEqual(rPre, .preCatchUpLocalCommit)
        await lease3.release()

        // Corrupt JSON & storage-failure fault injection via in-memory adapter -> fail closed!
        let memStorage = ArcaMemoryDeviceActorStorage()
        let memLock = ArcaMemoryDeviceActorLock()
        let memMgr = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)
        let key = ArcaDeviceActorLeaseManager.storageKey(documentId: docId, scopeId: scopeId)

        await memStorage.writeRaw(key: key, data: Data("{corrupt-json".utf8))
        let corruptLease = await memMgr.acquire(documentId: docId, scopeId: scopeId)
        let rCorrupt = await corruptLease.rotationReason
        let corruptReused = await corruptLease.reused
        XCTAssertEqual(rCorrupt, .corruptRecord)
        XCTAssertFalse(corruptReused)
        await corruptLease.release()

        await memStorage.setFailReads(true)
        let failReadLease = await memMgr.acquire(documentId: docId, scopeId: scopeId)
        let rFailRead = await failReadLease.rotationReason
        let failReadLocked = await failReadLease.holdsExclusiveLock
        XCTAssertEqual(rFailRead, .storageUnavailable)
        XCTAssertFalse(failReadLocked)
        await failReadLease.release()

        await memStorage.setFailReads(false)
        await memStorage.clear()
        let clearedLease = await memMgr.acquire(documentId: docId, scopeId: scopeId)
        let rCleared = await clearedLease.rotationReason
        XCTAssertEqual(rCleared, .freshStorage)
        await clearedLease.release()
    }

    // MARK: - 5. Live Relay Addition C Sequential Multi-Session Reuse + Lock-Release Rotation (0 ActorFork)

    #if os(macOS)
    @MainActor
    func testLiveRelayAdditionCSequentialMultiSessionReuseAndLockReleaseRotationZeroActorFork() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-swift-wave5-live-reuse-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()

        let relay = try LiveRelayProcess.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let manager = try ArcaDeviceActorLeaseManager.fileBacked(directory: dir)

        // Session 1: fresh storage -> acquires ActorId A1, writes, awaits quiescence, disconnects & rotates BEFORE releasing flock!
        let doc1 = try await ArcaObservableDocument.open(
            documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero(), primaryTextId: .zero
        )
        let session1 = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc1,
            reconnectPolicy: .disabled,
            deviceActorManager: manager
        )
        try await session1.connect(url: relay.url)
        XCTAssertFalse(session1.didReuseDeviceActor)
        XCTAssertEqual(session1.deviceActorRotationReason, .freshStorage)
        let actor1 = doc1.actorId
        XCTAssertFalse(actor1.isZero)

        let rootCreate = try await doc1.transactHostStep(.createRootText)
        let textId = try XCTUnwrap(
            rootCreate.created.first(where: { $0.kind == .rootText })?.id
        )
        _ = try await doc1.transactHostStep(.insertText(textId: textId, scalarIndex: 0, text: "Session1"))
        try await waitUntil { session1.ackedChangeIds.count >= 2 && session1.inFlightRequestCount == 0 && doc1.pendingOutboundChangeCount == 0 }
        try await Task.sleep(nanoseconds: 50_000_000)

        await session1.disconnectAndReleaseDeviceLease()
        XCTAssertNotEqual(doc1.actorId, actor1, "Runtime actor must rotate before flock is released")

        // Session 2: fresh document + same file-backed manager -> REUSES actor1 cleanly, writes more, 0 ActorFork!
        let doc2 = try await ArcaObservableDocument.open(
            documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero(), primaryTextId: textId
        )
        let session2 = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc2,
            reconnectPolicy: .disabled,
            deviceActorManager: manager
        )
        try await session2.connect(url: relay.url)
        XCTAssertTrue(session2.didReuseDeviceActor, "Session 2 must reuse persisted ActorId after clean Session 1 disconnect")
        XCTAssertEqual(session2.deviceActorRotationReason, ArcaDeviceActorRotationReason.none)
        XCTAssertEqual(doc2.actorId, actor1)
        let doc2Text = try await doc2.engine.visibleText(textId: textId)
        XCTAssertEqual(doc2Text, "Session1")

        _ = try await doc2.transactHostStep(.insertText(textId: textId, scalarIndex: 8, text: " + Session2"))
        try await waitUntil { session2.ackedChangeIds.count >= 1 && session2.inFlightRequestCount == 0 && doc2.pendingOutboundChangeCount == 0 }
        XCTAssertNil(session2.lastTerminalNack, "Must have ZERO ActorFork / terminal Nacks")

        // Independent Observer Session 3 converges bit-for-bit!
        let doc3 = try await ArcaObservableDocument.open(
            documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero(), primaryTextId: textId
        )
        let session3 = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc3,
            reconnectPolicy: .disabled
        )
        try await session3.connect(url: relay.url)
        let doc3Text = try await doc3.engine.visibleText(textId: textId)
        XCTAssertEqual(doc3Text, "Session1 + Session2")
        XCTAssertEqual(doc3.stateHash, doc2.stateHash)

        await session2.disconnectAndReleaseDeviceLease()
        session3.disconnect()
    }

    // MARK: - 6. Live Relay ArcaRelaySyncSession Wave 3 (ConditionalChangeBatch, ChangeGroup) & Wave 4 (Feed, Checkpoints, As-Of, SealFromCheckpoint, SuccessorIdMap)

    @MainActor
    func testLiveRelaySyncSessionWave3And4ProtocolSurface() async throws {
        let dataDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-swift-wave5-sync-w34-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dataDir) }

        let docId = ArcaId.randomNonZero()
        let scope1Id = ArcaId.randomNonZero()
        let scope2Id = ArcaId.randomNonZero()
        let secret = "arcanine-swift-wave5-sync-w34-secret-at-least-32-bytes"
        let envKey = "ARCA9_SWIFT_WAVE5_SYNC_W34_SECRET"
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
            secret: secret, subject: "sync-admin", documentId: docId, scopeId: scope1Id,
            perms: ["read", "write", "comment", "seal", "structural"], expiresAt: nowSec + 300
        )

        let docA = try await ArcaObservableDocument.open(
            documentId: docId, scopeId: scope1Id, actorId: ArcaId.randomNonZero(), primaryTextId: .zero
        )
        let docB = try await ArcaObservableDocument.open(
            documentId: docId, scopeId: scope1Id, actorId: ArcaId.randomNonZero(), primaryTextId: .zero
        )
        let syncA = ArcaRelaySyncSession(sessionId: ArcaId.randomNonZero(), document: docA, reconnectPolicy: .disabled)
        let syncB = ArcaRelaySyncSession(sessionId: ArcaId.randomNonZero(), document: docB, reconnectPolicy: .disabled)
        defer {
            syncA.disconnect()
            syncB.disconnect()
        }

        try await syncA.connect(url: relay.url, ticket: adminS1)
        try await syncB.connect(url: relay.url, ticket: adminS1)

        let registry = try await docA.engine.effectiveRegistry()
        let paraDef = try Self.pinnedKey(from: registry, typeId: "core.paragraph")

        // 1. Wave 4 Feed subscription on syncB with callback throw isolation!
        let throwLive = LockedFlag()
        let liveCallbackHits = LockedFlag()
        let subRes = try await syncB.subscribeFeed(
            afterCursor: 0,
            mode: .changes,
            onBatch: { batch in
                for entry in batch.entries {
                    XCTAssertGreaterThan(entry.actorSequence, 0)
                }
                if throwLive.get() {
                    _ = liveCallbackHits.increment()
                    throw NSError(domain: "SyncFeedTestError", code: 99, userInfo: nil)
                }
            }
        )
        guard case .caughtUp = subRes else {
            return XCTFail("Expected .caughtUp on initial empty feed")
        }

        // Create a root text + paragraph via normal sync.
        let rootTextOut = try await docA.transactHostStep(.createRootText)
        let rootTextId = try XCTUnwrap(
            rootTextOut.created.first(where: { $0.kind == .rootText })?.id
        )
        let pOutcome = try await docA.transactHostStep(
            .createComponent(definition: paraDef, initialFields: [], references: [])
        )
        let pId = try XCTUnwrap(pOutcome.created.first(where: { $0.kind == .component })?.id)
        let pTextId = try XCTUnwrap(pOutcome.created.first(where: { $0.kind == .text })?.id)
        _ = try await docA.transactHostStep(
            .place(kind: .attach, componentId: pId, target: .scopeRoot, before: .start, after: .end)
        )
        _ = try await docA.transactHostStep(.insertText(textId: pTextId, scalarIndex: 0, text: "SyncV1"))
        try await waitUntil { syncA.inFlightRequestCount == 0 && docA.pendingOutboundChangeCount == 0 && docB.stateHash == docA.stateHash }

        // 2. Wave 3 ConditionalChangeBatch (frame 26) via isolated snapshot runtime:
        let snapBeforeCas = try await docA.engine.snapshot()
        let subViewBytes = try await docA.engine.readData(
            query: try ArcaReadCodec.encodeQuery(.subtree(componentId: pId))
        )
        let subHash = ArcaHostCommandCodec.computeSubtreeViewHash(subViewBytes)

        let casRt = try ArcaRuntimeHandle(snapshotBytes: snapBeforeCas.snapshotBlobBytes, actorId: ArcaId.randomNonZero())
        try casRt.setPrincipalId("sync-admin")
        let casCommit = try casRt.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: pTextId, scalarIndex: 6, text: " +CAS"))
        )
        let casAck = try await syncA.sendConditionalChanges(
            [casCommit.outboundChangeBytes],
            preconditions: [.subtreeHashEquals(componentId: pId, expectedSubtreeSha256: subHash)]
        )
        XCTAssertEqual(casAck.durableIds.count, 1)
        _ = try await docA.applyRemoteChanges([casCommit.outboundChangeBytes])
        try await waitUntil { docB.stateHash == docA.stateHash }

        // Stale SubtreeHashEquals -> PreconditionFailed (session stays alive!).
        let staleRt = try ArcaRuntimeHandle(snapshotBytes: snapBeforeCas.snapshotBlobBytes, actorId: ArcaId.randomNonZero())
        try staleRt.setPrincipalId("sync-admin")
        let staleCommit = try staleRt.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: pTextId, scalarIndex: 0, text: "NOPE"))
        )
        do {
            _ = try await syncA.sendConditionalChanges(
                [staleCommit.outboundChangeBytes],
                preconditions: [.subtreeHashEquals(componentId: pId, expectedSubtreeSha256: subHash)]
            )
            XCTFail("Expected PreconditionFailed on stale ConditionalChangeBatch")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "PreconditionFailed")
        }

        // 3. Trigger live feed batch whose callback throws -> syncB stays connected!
        throwLive.set(true)
        let snapForGroup = try await docA.engine.snapshot()
        let groupRt = try ArcaRuntimeHandle(snapshotBytes: snapForGroup.snapshotBlobBytes, actorId: ArcaId.randomNonZero())
        try groupRt.setPrincipalId("sync-admin")
        var groupSteps: [ArcaHostStepCommand] = []
        groupSteps.reserveCapacity(4200)
        for i in 0..<4200 {
            groupSteps.append(.insertText(textId: rootTextId, scalarIndex: UInt64(i), text: "z"))
        }
        let chunked = try groupRt.transactHostCommandChunkedDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeTransaction(groupSteps)
        )
        XCTAssertGreaterThan(chunked.changes.count, 1)

        // 4. Wave 3 ChangeGroupStart/Chunk/Commit (36..=38) streams the >4,096-op atomic group!
        let groupAck = try await syncA.sendChangeGroup(chunked.changes)
        XCTAssertEqual(groupAck.durableIds.count, chunked.changes.count)
        _ = try await docA.applyRemoteChanges(chunked.changes)
        try await waitUntil(timeoutSeconds: 8.0) {
            docB.stateHash == docA.stateHash && liveCallbackHits.count() > 0
        }
        let docALen = try await docA.engine.visibleText(textId: rootTextId).count
        let docBLen = try await docB.engine.visibleText(textId: rootTextId).count
        XCTAssertEqual(docALen, 4200)
        XCTAssertEqual(docBLen, 4200)
        // syncB survived the throwing feed callback and cleanly unsubscribes!
        try await syncB.unsubscribeFeed()

        // 5. Wave 4 Checkpoints (39..=40), As-Of Read, SealFromCheckpoint (41) & SuccessorIdMap (43..=44) on ArcaRelaySyncSession!
        let cp = try await syncA.createCheckpoint(label: "sync-v1")
        XCTAssertEqual(cp.label, "sync-v1")
        let cpTemp = try await syncA.createCheckpoint(label: "sync-temp")
        let cpList = try await syncA.listCheckpoints()
        XCTAssertTrue(cpList.contains(where: { $0.checkpointId == cp.checkpointId }))
        let del = try await syncA.deleteCheckpoint(cpTemp.checkpointId)
        XCTAssertTrue(del.deleted)

        _ = try await docA.transactHostStep(.insertText(textId: rootTextId, scalarIndex: 4200, text: "AFTER"))
        try await waitUntil { syncA.inFlightRequestCount == 0 && docA.pendingOutboundChangeCount == 0 }

        let asOfDoc = try await syncA.readDocumentAsOfCheckpoint(checkpointId: cp.checkpointId)
        XCTAssertEqual(asOfDoc.stateHash, cp.stateHash)
        XCTAssertEqual(asOfDoc.document.texts.first(where: { $0.textId == rootTextId })?.visible.count, 4200)

        let lineage = try await syncA.sealFromCheckpoint(
            checkpointId: cp.checkpointId,
            successorDocumentId: docId,
            successorScopeId: scope2Id
        )
        XCTAssertEqual(lineage.seal?.successorScopeId, scope2Id)

        let idMap = try await syncA.readSuccessorIdMap()
        XCTAssertEqual(idMap.successorScopeId, scope2Id)
        XCTAssertNotNil(idMap.successorIdMap.components[pId])
    }
    #endif

    // MARK: - 7. Wave 5 Review Red-First Regression Suite (B1, B2, B3, M1, M2, M3, M4)

    /// Deterministic bidirectional mock `ArcaRelayTransport` for exact frame-ordering and
    /// fault-injection tests without timing flakiness.
    private final class ControllableMockRelayTransport: ArcaRelayTransport, @unchecked Sendable {
        private let lock = NSLock()
        private var sentFrames: [ArcaWireFrame] = []
        private var sendWaiters: [CheckedContinuation<ArcaWireFrame, Error>] = []
        private var inboundQueue: [Result<Data, Error>] = []
        private var receiveWaiters: [CheckedContinuation<Data, Error>] = []
        private var closed = false
        private var onSendHook: (@Sendable (ControllableMockRelayTransport, ArcaWireFrame) -> Void)?

        init(onSend: (@Sendable (ControllableMockRelayTransport, ArcaWireFrame) -> Void)? = nil) {
            self.onSendHook = onSend
        }

        func setOnSend(_ hook: (@Sendable (ControllableMockRelayTransport, ArcaWireFrame) -> Void)?) {
            lock.withLock { onSendHook = hook }
        }

        func send(_ data: Data) async throws {
            let frame = try ArcaWireFrame.decode(data)
            let (isClosed, hook, waiter): (
                Bool,
                (@Sendable (ControllableMockRelayTransport, ArcaWireFrame) -> Void)?,
                CheckedContinuation<ArcaWireFrame, Error>?
            ) = lock.withLock {
                if closed {
                    return (true, onSendHook, nil)
                }
                sentFrames.append(frame)
                let w = sendWaiters.isEmpty ? nil : sendWaiters.removeFirst()
                return (false, onSendHook, w)
            }
            if isClosed {
                throw ArcaError.disconnected("Mock transport closed")
            }
            hook?(self, frame)
            waiter?.resume(returning: frame)
        }

        func receive() async throws -> Data {
            try await withCheckedThrowingContinuation { continuation in
                lock.lock()
                if !inboundQueue.isEmpty {
                    let next = inboundQueue.removeFirst()
                    lock.unlock()
                    continuation.resume(with: next)
                } else if closed {
                    lock.unlock()
                    continuation.resume(throwing: ArcaError.disconnected("Mock transport closed"))
                } else {
                    receiveWaiters.append(continuation)
                    lock.unlock()
                }
            }
        }

        func close() {
            let rWaiters: [CheckedContinuation<Data, Error>]
            let sWaiters: [CheckedContinuation<ArcaWireFrame, Error>]
            lock.lock()
            closed = true
            rWaiters = receiveWaiters
            receiveWaiters.removeAll()
            sWaiters = sendWaiters
            sendWaiters.removeAll()
            lock.unlock()
            let err = ArcaError.disconnected("Mock transport closed")
            for w in rWaiters { w.resume(throwing: err) }
            for w in sWaiters { w.resume(throwing: err) }
        }

        func failReceive(_ error: Error = ArcaError.disconnected("Simulated transport drop")) {
            let waiter: CheckedContinuation<Data, Error>?
            lock.lock()
            if !receiveWaiters.isEmpty {
                waiter = receiveWaiters.removeFirst()
            } else {
                inboundQueue.append(.failure(error))
                waiter = nil
            }
            lock.unlock()
            waiter?.resume(throwing: error)
        }

        func pushInbound(_ frame: ArcaWireFrame) throws {
            let encoded = try frame.encode()
            let waiter: CheckedContinuation<Data, Error>?
            lock.lock()
            if !receiveWaiters.isEmpty {
                waiter = receiveWaiters.removeFirst()
            } else {
                inboundQueue.append(.success(encoded))
                waiter = nil
            }
            lock.unlock()
            waiter?.resume(returning: encoded)
        }

        func recordedFrames() -> [ArcaWireFrame] {
            lock.withLock { sentFrames }
        }

        func nextSentFrame(at index: Int) async throws -> ArcaWireFrame {
            while true {
                let existing: ArcaWireFrame? = lock.withLock {
                    index < sentFrames.count ? sentFrames[index] : nil
                }
                if let existing { return existing }
                _ = try await withCheckedThrowingContinuation { (cont: CheckedContinuation<ArcaWireFrame, Error>) in
                    lock.lock()
                    if index < sentFrames.count {
                        let f = sentFrames[index]
                        lock.unlock()
                        cont.resume(returning: f)
                    } else if closed {
                        lock.unlock()
                        cont.resume(throwing: ArcaError.disconnected("Mock transport closed"))
                    } else {
                        sendWaiters.append(cont)
                        lock.unlock()
                    }
                }
            }
        }
    }

    private static func makeServerHello(
        replyingTo clientHello: ArcaWireFrame,
        stateHash: ArcaStateHash,
        assignedActorId: ArcaId? = nil,
        maxFrameBytesOverride: UInt64? = nil
    ) throws -> ArcaWireFrame {
        guard case .clientHello(
            let maxBytes,
            let presence,
            _,
            _,
            _,
            let officialRegistry,
            let stateProfiles,
            _
        ) = clientHello.payload else {
            throw ArcaError.invalidCbor("Expected ClientHello frame")
        }
        return ArcaWireFrame(
            frameType: .serverHello,
            sessionId: clientHello.sessionId,
            documentId: clientHello.documentId,
            scopeId: clientHello.scopeId,
            requestId: clientHello.requestId,
            payload: .serverHello(
                maxFrameBytes: maxFrameBytesOverride ?? maxBytes,
                presence: presence,
                artifacts: .executable,
                stateHash: stateHash,
                officialRegistry: officialRegistry,
                stateProfiles: stateProfiles,
                assignedActorId: assignedActorId
            )
        )
    }

    private static func extractChangeActorId(_ changeBytes: Data) throws -> ArcaId {
        let root = try ArcaCborCodec.decodeRoot(changeBytes)
        guard case .array(let items) = root,
              items.count == 9,
              case .bytes(let actorRaw) = items[3] else {
            throw ArcaError.invalidCbor("Expected 9-element ChangeBody CBOR array with 16-byte actor_id")
        }
        return try ArcaId(data: actorRaw)
    }

    private static func readPersistedDeviceRecord(
        storage: ArcaMemoryDeviceActorStorage,
        docId: ArcaId,
        scopeId: ArcaId
    ) async throws -> ArcaDeviceActorRecord {
        let key = ArcaDeviceActorLeaseManager.storageKey(documentId: docId, scopeId: scopeId)
        let raw = try await storage.read(key: key)
        let data = try XCTUnwrap(raw)
        return try JSONDecoder().decode(ArcaDeviceActorRecord.self, from: data)
    }

    /// [B1] Reused device `ActorId` MUST NOT be installed onto `document` before initial catch-up
    /// completes; a local commit during catch-up must commit under the initial random actor (0 ActorFork)
    /// and trigger pre-catch-up rotation instead of installing the reused actor.
    @MainActor
    func testWave5B1ReusedActorDeferredUntilCatchUpPreventsPreCatchUpActorFork() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let reusedActor = ArcaId.randomNonZero()

        // Relay already has (reusedActor, seq=1) from a prior clean session.
        let relayRt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: reusedActor)
        let priorCommit = try relayRt.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.createRootText)
        )
        let relayHash = try relayRt.stateHash()

        let memStorage = ArcaMemoryDeviceActorStorage()
        let memLock = ArcaMemoryDeviceActorLock()
        let key = ArcaDeviceActorLeaseManager.storageKey(documentId: docId, scopeId: scopeId)
        let cleanRecord = ArcaDeviceActorRecord(actorIdHex: reusedActor.hex, ambiguous: false)
        await memStorage.writeRaw(key: key, data: try JSONEncoder().encode(cleanRecord))
        let manager = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)

        let initialActor = ArcaId.randomNonZero()
        let doc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: initialActor,
            primaryTextId: .zero
        )
        let session = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc,
            reconnectPolicy: .disabled,
            deviceActorManager: manager
        )
        let transport = ControllableMockRelayTransport()

        let connectTask = Task { @MainActor in
            try await session.connect(transport: transport)
        }

        // Wait for ClientHello, answer with ServerHello(relayHash) -> session enters catch-up.
        let hello = try await transport.nextSentFrame(at: 0)
        XCTAssertEqual(hello.frameType, .clientHello)
        // B1 check #1: Before catch-up even starts, reused actor MUST NOT be installed on doc!
        XCTAssertNotEqual(
            doc.actorId,
            reusedActor,
            "Reused ActorId must not be installed on document before initial catch-up completes"
        )
        try transport.pushInbound(try Self.makeServerHello(replyingTo: hello, stateHash: relayHash))

        // Wait for VersionSummary (catch-up is now paused waiting for CatchUpBatch).
        let summary = try await transport.nextSentFrame(at: 1)
        XCTAssertEqual(summary.frameType, .versionSummary)
        XCTAssertNotEqual(
            doc.actorId,
            reusedActor,
            "Reused ActorId must remain uninstalled while VersionSummary catch-up is in flight"
        )

        // Commit a local edit BEFORE catch-up completes! Under B1 fix, this commits on `initialActor`
        // (NOT `reusedActor`), so applying relay's `(reusedActor, seq=1)` produces ZERO ActorFork!
        let registry = try await doc.engine.effectiveRegistry()
        let paraDef = try Self.pinnedKey(from: registry, typeId: "core.paragraph")
        _ = try await doc.transactHostStep(.createComponent(definition: paraDef, initialFields: [], references: []))

        // Deliver CatchUpBatch with relay's prior `(reusedActor, seq=1)`!
        let catchUp = ArcaWireFrame.catchUpBatch(
            sessionId: session.sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: try XCTUnwrap(summary.requestId),
            changes: [priorCommit.outboundChangeBytes],
            done: true,
            stateHash: relayHash
        )
        try transport.pushInbound(catchUp)

        // Connect must succeed with ZERO ActorFork, rotate off reusedActor, and flush local commit!
        try await connectTask.value
        XCTAssertNotEqual(doc.actorId, reusedActor, "Pre-catch-up local commit must rotate off reusedActor")
        XCTAssertFalse(session.didReuseDeviceActor)
        XCTAssertEqual(session.deviceActorRotationReason, .preCatchUpLocalCommit)
        let persisted = try await Self.readPersistedDeviceRecord(storage: memStorage, docId: docId, scopeId: scopeId)
        XCTAssertNotEqual(persisted.actorIdHex, reusedActor.hex)
        XCTAssertTrue(persisted.ambiguous)

        await session.disconnectAndReleaseDeviceLease()
    }

    /// [B2] Ambiguous unexpected transport drop during auto-reconnect MUST rotate the device actor
    /// lease onto a fresh `ActorId` instead of silently reusing the ambiguous actor.
    @MainActor
    func testWave5B2AmbiguousAutoReconnectRotatesDeviceActorLease() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let memStorage = ArcaMemoryDeviceActorStorage()
        let memLock = ArcaMemoryDeviceActorLock()
        let manager = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)

        let doc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero
        )
        let emptyHash = doc.stateHash

        let transport1 = ControllableMockRelayTransport()
        let transport2 = ControllableMockRelayTransport()
        let factoryCounter = LockedFlag()

        let session = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc,
            reconnectPolicy: ArcaReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 20_000_000,
                maxDelayNanoseconds: 50_000_000,
                maxAttempts: 5,
                heartbeatIntervalNanoseconds: nil
            ),
            deviceActorManager: manager
        )

        let connectTask = Task { @MainActor in
            try await session.connect {
                let idx = factoryCounter.increment()
                return idx == 1 ? transport1 : transport2
            }
        }

        // Complete initial connect #1 cleanly on empty room -> installs actor1.
        let hello1 = try await transport1.nextSentFrame(at: 0)
        try transport1.pushInbound(try Self.makeServerHello(replyingTo: hello1, stateHash: emptyHash))
        try await connectTask.value

        let actorBeforeDrop = doc.actorId
        XCTAssertFalse(actorBeforeDrop.isZero)

        // Author a local commit so ChangeBatch is sent on transport1, then drop BEFORE Ack!
        _ = try await doc.transactHostStep(.createRootText)
        let batchFrame = try await transport1.nextSentFrame(at: 1)
        XCTAssertEqual(batchFrame.frameType, .changeBatch)

        // Drop transport1 without sending Ack -> triggers ambiguous auto-reconnect!
        transport1.failReceive(ArcaError.disconnected("Simulated mid-flight drop before Ack"))

        // Auto-reconnect opens transport2: complete handshake with emptyHash + empty CatchUpBatch.
        let hello2 = try await transport2.nextSentFrame(at: 0)
        XCTAssertEqual(hello2.frameType, .clientHello)
        try transport2.pushInbound(try Self.makeServerHello(replyingTo: hello2, stateHash: emptyHash))

        // CatchUpBatch responds to VersionSummary because local doc hash != emptyHash (pending change).
        let summary2 = try await transport2.nextSentFrame(at: 1)
        XCTAssertEqual(summary2.frameType, .versionSummary)
        try transport2.pushInbound(
            ArcaWireFrame.catchUpBatch(
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: try XCTUnwrap(summary2.requestId),
                changes: [],
                done: true,
                stateHash: emptyHash
            )
        )

        try await waitUntil {
            if case .connected = session.state { return true }
            return false
        }

        XCTAssertNotEqual(
            doc.actorId,
            actorBeforeDrop,
            "Ambiguous auto-reconnect MUST rotate device actor onto a fresh ActorId"
        )
        XCTAssertFalse(session.didReuseDeviceActor)

        await session.disconnectAndReleaseDeviceLease()
    }

    /// [B3] In-flight `.ack` control requests (`ConditionalChangeBatch` / `ChangeGroup`) MUST keep
    /// `ambiguous = true` on disk until ALL pending `.ack` requests settle, and MUST mark ambiguous
    /// on disconnect / drop / `.close`.
    @MainActor
    func testWave5B3InFlightAckControlRequestsPreventPrematureAmbiguousClearAndMarkOnDisconnect() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let memStorage = ArcaMemoryDeviceActorStorage()
        let memLock = ArcaMemoryDeviceActorLock()
        let manager = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)

        let doc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero
        )
        let emptyHash = doc.stateHash
        let session = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc,
            reconnectPolicy: .disabled,
            deviceActorManager: manager
        )
        let transport = ControllableMockRelayTransport()

        let connectTask = Task { @MainActor in
            try await session.connect(transport: transport)
        }
        let hello = try await transport.nextSentFrame(at: 0)
        try transport.pushInbound(try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash))
        try await connectTask.value

        // Prepare two dummy change blobs via an isolated handle.
        let helperRt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())
        let c1 = try helperRt.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.createRootText)
        )
        let c2 = try helperRt.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.createRootText)
        )

        // Launch TWO concurrent ConditionalChangeBatch requests.
        let req1Task = Task { @MainActor in
            try await session.sendConditionalChanges(
                [c1.outboundChangeBytes],
                preconditions: [.stateHashEquals(emptyHash)]
            )
        }
        let f1 = try await transport.nextSentFrame(at: 1)
        XCTAssertEqual(f1.frameType, .conditionalChangeBatch)

        let req2Task = Task { @MainActor in
            try await session.sendConditionalChanges(
                [c2.outboundChangeBytes],
                preconditions: [.stateHashEquals(emptyHash)]
            )
        }
        let f2 = try await transport.nextSentFrame(at: 2)
        XCTAssertEqual(f2.frameType, .conditionalChangeBatch)

        // Ack ONLY Request 1 while Request 2 is still in flight!
        let ack1 = ArcaWireFrame(
            frameType: .ack,
            sessionId: session.sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: f1.requestId,
            payload: .ack(durableIds: [c1.changeId], existingIds: [])
        )
        try transport.pushInbound(ack1)
        _ = try await req1Task.value
        try await Task.sleep(nanoseconds: 30_000_000)

        let recordAfterAck1 = try await Self.readPersistedDeviceRecord(storage: memStorage, docId: docId, scopeId: scopeId)
        XCTAssertTrue(
            recordAfterAck1.ambiguous,
            "Disk record MUST remain ambiguous=true while a second ConditionalChangeBatch .ack is still in flight"
        )

        // Now Ack Request 2 -> fully quiescent -> ambiguous clears to false!
        let ack2 = ArcaWireFrame(
            frameType: .ack,
            sessionId: session.sessionId,
            documentId: docId,
            scopeId: scopeId,
            requestId: f2.requestId,
            payload: .ack(durableIds: [c2.changeId], existingIds: [])
        )
        try transport.pushInbound(ack2)
        _ = try await req2Task.value
        try await Task.sleep(nanoseconds: 30_000_000)

        let recordAfterAck2 = try await Self.readPersistedDeviceRecord(storage: memStorage, docId: docId, scopeId: scopeId)
        XCTAssertFalse(
            recordAfterAck2.ambiguous,
            "Disk record should clear to ambiguous=false once all pending .ack requests settle"
        )

        // Verify disconnect while a sole ConditionalChangeBatch is in flight preserves ambiguous=true!
        let req3Task = Task { @MainActor in
            try await session.sendConditionalChanges(
                [c1.outboundChangeBytes],
                preconditions: [.stateHashEquals(emptyHash)]
            )
        }
        _ = try await transport.nextSentFrame(at: 3)
        await session.disconnectAndReleaseDeviceLease()
        do {
            _ = try await req3Task.value
            XCTFail("Expected disconnected error for in-flight ConditionalChangeBatch")
        } catch {}
        let recordAfterDrop = try await Self.readPersistedDeviceRecord(storage: memStorage, docId: docId, scopeId: scopeId)
        XCTAssertTrue(recordAfterDrop.ambiguous, "Disconnecting with a pending .ack control request must keep ambiguous=true")
    }

    /// [M1] When `storage.write` fails inside `markAmbiguousBeforeSend()`, transmission MUST fail
    /// closed: ZERO bytes leave the transport and the runtime actor rotates off the reused actor.
    @MainActor
    func testWave5M1MarkAmbiguousBeforeSendStorageFailureFailsClosedWithZeroBytesSent() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let reusedActor = ArcaId.randomNonZero()
        let memStorage = ArcaMemoryDeviceActorStorage()
        let memLock = ArcaMemoryDeviceActorLock()
        let key = ArcaDeviceActorLeaseManager.storageKey(documentId: docId, scopeId: scopeId)
        await memStorage.writeRaw(
            key: key,
            data: try JSONEncoder().encode(ArcaDeviceActorRecord(actorIdHex: reusedActor.hex, ambiguous: false))
        )
        let manager = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)

        let doc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero
        )
        let emptyHash = doc.stateHash
        let session = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc,
            reconnectPolicy: .disabled,
            deviceActorManager: manager
        )
        let transport = ControllableMockRelayTransport()

        let connectTask = Task { @MainActor in
            try await session.connect(transport: transport)
        }
        let hello = try await transport.nextSentFrame(at: 0)
        try transport.pushInbound(try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash))
        try await connectTask.value
        XCTAssertEqual(doc.actorId, reusedActor)

        // Inject storage write failure BEFORE sending!
        await memStorage.setFailWrites(true)
        transport.setOnSend { mock, frame in
            if frame.frameType == .conditionalChangeBatch {
                let ack = ArcaWireFrame(
                    frameType: .ack,
                    sessionId: frame.sessionId,
                    documentId: frame.documentId,
                    scopeId: frame.scopeId,
                    requestId: frame.requestId,
                    payload: .ack(durableIds: [], existingIds: [])
                )
                try? mock.pushInbound(ack)
            }
        }

        // 1. sendConditionalChanges must throw and send ZERO ConditionalChangeBatch frames!
        let helperRt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())
        let c1 = try helperRt.transactHostCommandDeferredHash(
            undoable: false,
            command: try ArcaHostCommandCodec.encodeStep(.createRootText)
        )
        do {
            _ = try await session.sendConditionalChanges(
                [c1.outboundChangeBytes],
                preconditions: [.stateHashEquals(emptyHash)]
            )
            XCTFail("Expected fail-closed error when markAmbiguousBeforeSend() storage write fails")
        } catch {
            // Expected fail-closed error.
        }
        let sentAfterCond = transport.recordedFrames().filter { $0.frameType == .conditionalChangeBatch }
        XCTAssertTrue(sentAfterCond.isEmpty, "Zero ConditionalChangeBatch bytes may leave the socket on storage write failure")
        XCTAssertNotEqual(doc.actorId, reusedActor, "Runtime actor must rotate off reusedActor fail-closed")

        await session.disconnectAndReleaseDeviceLease()

        // 2. Also test flushOutboundChanges fail-closed on storage write failure!
        await memStorage.setFailWrites(false)
        await memStorage.writeRaw(
            key: key,
            data: try JSONEncoder().encode(ArcaDeviceActorRecord(actorIdHex: reusedActor.hex, ambiguous: false))
        )
        let doc2 = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero
        )
        let session2 = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc2,
            reconnectPolicy: .disabled,
            deviceActorManager: manager
        )
        let transport2 = ControllableMockRelayTransport()
        let connectTask2 = Task { @MainActor in
            try await session2.connect(transport: transport2)
        }
        let hello2 = try await transport2.nextSentFrame(at: 0)
        try transport2.pushInbound(try Self.makeServerHello(replyingTo: hello2, stateHash: emptyHash))
        try await connectTask2.value
        XCTAssertEqual(doc2.actorId, reusedActor)

        await memStorage.setFailWrites(true)
        _ = try await doc2.transactHostStep(.createRootText)
        try await waitUntil(timeoutSeconds: 1.5) {
            if case .failed = session2.state { return true }
            return false
        }
        let sentChangeBatches = transport2.recordedFrames().filter { $0.frameType == .changeBatch }
        XCTAssertTrue(sentChangeBatches.isEmpty, "Zero ChangeBatch bytes may leave the socket on storage write failure")
        XCTAssertNotEqual(doc2.actorId, reusedActor, "Runtime actor must rotate off reusedActor fail-closed")
    }

    /// [M2] Connecting or running empty-delta catch-up when `document.hashMode == .deferred` and
    /// `document.isStateHashDeferred == true` MUST resolve `stateHash` first and NEVER enter `.diverged`.
    #if os(macOS)
    @MainActor
    func testWave5M2DeferredStateHashResolvesBeforeSyncComparisonsWithoutFalseDiverged() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let relay = try LiveRelayProcess.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let deferredDoc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero,
            hashMode: .deferred
        )
        let eagerPeer = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero,
            hashMode: .eager
        )

        // Commit a deferred-hash edit locally -> isStateHashDeferred == true while stateHash stays stale!
        let created = try await deferredDoc.transactHostCommandDeferredHash(
            try ArcaHostCommandCodec.encodeStep(.createRootText),
            undoable: false
        )
        let rootTextId = try XCTUnwrap(created.created.first(where: { $0.kind == .rootText })?.id)
        _ = try await deferredDoc.transactHostCommandDeferredHash(
            try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "DeferredSync")),
            undoable: true
        )
        XCTAssertTrue(deferredDoc.isStateHashDeferred)

        // Connect eagerPeer while both peer and relay are empty, then push deferredDoc's exact
        // changes to the relay so relay reaches H1 while deferredDoc stays quiescent with stale
        // cached stateHash (emptyHash) and isStateHashDeferred == true!
        let peerSession = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: eagerPeer,
            reconnectPolicy: .disabled
        )
        try await peerSession.connect(url: relay.url)

        let outbound = deferredDoc.drainOutboundChanges()
        _ = try await eagerPeer.applyRemoteChanges(outbound)
        eagerPeer.requeueOutboundChanges(outbound)
        await peerSession.flushOutboundChanges()
        try await waitUntil { peerSession.inFlightRequestCount == 0 && eagerPeer.pendingOutboundChangeCount == 0 }
        peerSession.disconnect()

        XCTAssertTrue(deferredDoc.isStateHashDeferred, "Precondition: deferredDoc stateHash must still be deferred")
        XCTAssertNotEqual(deferredDoc.stateHash, eagerPeer.stateHash, "Precondition: cached stateHash is stale")

        // 1. Connect deferredDoc to live relay (exercises L1558): MUST resolve stateHash cleanly (no false .diverged)!
        let deferredSession = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: deferredDoc,
            reconnectPolicy: .disabled
        )
        defer { deferredSession.disconnect() }
        try await deferredSession.connect(url: relay.url)
        XCTAssertFalse(deferredDoc.isStateHashDeferred)
        if case .connected(let serverHash) = deferredSession.state {
            XCTAssertEqual(serverHash, eagerPeer.stateHash)
        } else {
            XCTFail("Expected .connected, got \(deferredSession.state)")
        }

        // 2. Also test explicit empty CatchUpBatch path (L3262) when stateHash is deferred again!
        // Push an extra change directly to the relay via ConditionalChangeBatch and apply it
        // locally with deferred hashing so relay and deferredDoc have identical state H2 while
        // deferredDoc.stateHash is still stale H1.
        let snapH1 = try await deferredDoc.engine.snapshot()
        let auxRt = try ArcaRuntimeHandle(snapshotBytes: snapH1.snapshotBlobBytes, actorId: ArcaId.randomNonZero())
        let auxCommit = try auxRt.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 12, text: "!"))
        )
        let expectedH2 = try auxRt.stateHash()
        _ = try await deferredSession.sendConditionalChanges(
            [auxCommit.outboundChangeBytes],
            preconditions: [.stateHashEquals(eagerPeer.stateHash)]
        )
        _ = try await deferredDoc.applyRemoteChangesDeferredHash([auxCommit.outboundChangeBytes])
        XCTAssertTrue(deferredDoc.isStateHashDeferred)
        XCTAssertNotEqual(deferredDoc.stateHash, expectedH2)

        try await deferredSession.catchUp(mode: .auto)
        XCTAssertFalse(deferredDoc.isStateHashDeferred)
        if case .connected(let serverHash) = deferredSession.state {
            XCTAssertEqual(serverHash, expectedH2)
        } else {
            XCTFail("Expected .connected after deferred catchUp, got \(deferredSession.state)")
        }
    }
    #endif

    /// [M3] Verify all 3 lease race/leak fixes:
    /// (a) local commit racing with deferred `disconnect()` marks lease ambiguous before release;
    /// (b) early `connect()` error while `state == .disconnected` releases `activeDeviceLease` (no flock leak);
    /// (c) `handleNack` synchronously guards `deviceLeaseHasRejectedWrite = true` so an immediate `Ack`
    ///     cannot race and clear `ambiguous = false`.
    @MainActor
    func testWave5M3LeaseRacesAndLeaksOnDisconnectEarlyConnectErrorAndHandleNack() async throws {
        // (b) Early connect() error while state == .disconnected MUST release flock lease!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let memStorage = ArcaMemoryDeviceActorStorage()
            let memLock = ArcaMemoryDeviceActorLock()
            let manager = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)

            let closedDoc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            try await closedDoc.close()

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: closedDoc,
                reconnectPolicy: .disabled,
                deviceActorManager: manager
            )
            do {
                try await session.connect(transport: ControllableMockRelayTransport())
                XCTFail("Expected connect() on closed document to fail in relayHandshakeInfo()")
            } catch {
                // Expected runtimeDisposed error while state remained .disconnected.
            }

            let probeLease = await manager.acquire(documentId: docId, scopeId: scopeId)
            let probeLocked = await probeLease.holdsExclusiveLock
            XCTAssertTrue(
                probeLocked,
                "Early connect() error while state == .disconnected MUST release activeDeviceLease lock"
            )
            await probeLease.release()
        }

        // (c) handleNack followed IMMEDIATELY by Ack MUST NOT clear ambiguous=false!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let memStorage = ArcaMemoryDeviceActorStorage()
            let memLock = ArcaMemoryDeviceActorLock()
            let manager = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)

            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            let emptyHash = doc.stateHash
            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled,
                deviceActorManager: manager
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash))
            try await connectTask.value

            let helperRt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())
            let c1 = try helperRt.transactHostCommandDeferredHash(
                undoable: false,
                command: try ArcaHostCommandCodec.encodeStep(.createRootText)
            )
            let c2 = try helperRt.transactHostCommandDeferredHash(
                undoable: false,
                command: try ArcaHostCommandCodec.encodeStep(.createRootText)
            )

            let req1Task = Task { @MainActor in
                try await session.sendConditionalChanges(
                    [c1.outboundChangeBytes],
                    preconditions: [.stateHashEquals(emptyHash)]
                )
            }
            let f1 = try await transport.nextSentFrame(at: 1)

            let req2Task = Task { @MainActor in
                try await session.sendConditionalChanges(
                    [c2.outboundChangeBytes],
                    preconditions: [.stateHashEquals(emptyHash)]
                )
            }
            let f2 = try await transport.nextSentFrame(at: 2)

            // Queue Nack(f1) and Ack(f2) BACK-TO-BACK synchronously so Ack(f2) runs immediately after handleNack!
            let nack1 = ArcaWireFrame(
                frameType: .nack,
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: f1.requestId,
                payload: .nack(try ArcaWireNack(code: "PreconditionFailed", diagnostic: "stale"))
            )
            let ack2 = ArcaWireFrame(
                frameType: .ack,
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: f2.requestId,
                payload: .ack(durableIds: [c2.changeId], existingIds: [])
            )
            try transport.pushInbound(nack1)
            try transport.pushInbound(ack2)

            do {
                _ = try await req1Task.value
                XCTFail("Expected PreconditionFailed on req1")
            } catch {}
            _ = try await req2Task.value
            try await Task.sleep(nanoseconds: 50_000_000)

            let record = try await Self.readPersistedDeviceRecord(storage: memStorage, docId: docId, scopeId: scopeId)
            XCTAssertTrue(
                record.ambiguous,
                "Immediate Ack after Nack MUST NOT race and clear ambiguous=false"
            )
            await session.disconnectAndReleaseDeviceLease()
        }

        // (a) Local commit racing after disconnect() before deferred release runs MUST mark ambiguous=true!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let memStorage = ArcaMemoryDeviceActorStorage()
            let memLock = ArcaMemoryDeviceActorLock()
            let manager = ArcaDeviceActorLeaseManager.inMemory(storage: memStorage, lock: memLock)

            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            let emptyHash = doc.stateHash
            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled,
                deviceActorManager: manager
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash))
            try await connectTask.value

            // Start a local commit BEFORE calling disconnect() — wait: to trigger the exact race
            // where disconnect() snapshots pendingOutboundChangeCount == 0 while a commit executes
            // on the old actor before rotateAndReleaseDeviceLease runs, kick off the commit
            // concurrently with disconnect()!
            let commitTask = Task { @MainActor in
                _ = try await doc.transactHostStep(.createRootText)
            }
            session.disconnect()
            try await commitTask.value

            // Wait for the deferred lease release task to release the lock.
            let lockDeadline = Date().addingTimeInterval(5.0)
            var lockReleased = false
            while Date() < lockDeadline {
                if let h = await memLock.tryAcquire(
                    key: ArcaDeviceActorLeaseManager.storageKey(documentId: docId, scopeId: scopeId)
                ) {
                    await h.release()
                    lockReleased = true
                    break
                }
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertTrue(lockReleased, "Timed out waiting for deferred disconnect() lease release")

            let record = try await Self.readPersistedDeviceRecord(storage: memStorage, docId: docId, scopeId: scopeId)
            XCTAssertTrue(
                record.ambiguous,
                "Local commit racing with deferred disconnect() release MUST persist ambiguous=true"
            )
        }
    }

    /// [M4] Failed shared read after a failed placement mutation MUST return empty `lastErrorMessage()`
    /// and MUST NOT leak the prior placement refusal's `key=value;` message into the read error.
    func testWave5M4FailedSharedReadAfterPlacementRefusalDoesNotLeakLastErrorMessage() throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let rt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())

        let registry = try rt.effectiveRegistry()
        let tableRowDef = try Self.pinnedKey(from: registry, typeId: "core.table-row")

        // Trigger a placement refusal that populates lastErrorMessage with `reason=...;`.
        let tx = try rt.beginTransaction(undoable: true)
        let createOut = try rt.executeHostCommand(
            txHandle: tx,
            command: try ArcaHostCommandCodec.encodeStep(
                .createComponent(definition: tableRowDef, initialFields: [], references: [])
            )
        )
        let rowId = try XCTUnwrap(createOut.created.first(where: { $0.kind == .component })?.id)
        do {
            _ = try rt.executeHostCommand(
                txHandle: tx,
                command: try ArcaHostCommandCodec.encodeStep(
                    .place(kind: .attach, componentId: rowId, target: .scopeRoot, before: .start, after: .end)
                )
            )
            XCTFail("Expected InvalidComponentPlacement attaching core.table-row at ScopeRoot")
        } catch let err as ArcaError {
            let lastMsg = try rt.lastErrorMessage()
            XCTAssertTrue(
                err.localizedDescription.contains("reason=") || lastMsg.contains("reason="),
                "Precondition: placement refusal must populate sanitized reason="
            )
        }

        // Now perform a failing shared read (`readData` with invalid CBOR)!
        do {
            _ = try rt.readData(query: Data([0xFF]))
            XCTFail("Expected CodecError on malformed read query")
        } catch let readErr as ArcaError {
            if case .abiError(let detail) = readErr {
                XCTAssertFalse(
                    detail.message.contains("reason="),
                    "Failed shared read MUST NOT inherit stale placement message: \(detail.message)"
                )
            }
        }
        let msgAfterFailedRead = try rt.lastErrorMessage()
        XCTAssertEqual(
            msgAfterFailedRead,
            "",
            "lastErrorMessage() MUST be cleared to empty string after a failed shared read"
        )
        try rt.abortTransaction(txHandle: tx)
    }

    // MARK: - 8. Wave D Parity Suite (Item 13 Swift, PrincipalId Fail-Closed, Chunked Tombstone >4096, Exact Budget & Wave C Relay Sync)

    func testWaveD_Item13CreateParagraphOnSectionOnlyRootUsesRootChildren() throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let rt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())
        defer { try? rt.close() }

        let registry = try rt.effectiveRegistry()
        let calloutDef = try Self.pinnedKey(from: registry, typeId: "core.callout")

        // Attach a non-text container block (`core.callout`) at ScopeRoot so textBlockOrder() is EMPTY
        // while rootChildren() has `[sectionId]`.
        let created = try rt.transactHostCommand(
            command: try ArcaHostCommandCodec.encodeStep(
                .createComponent(definition: calloutDef, initialFields: [], references: [])
            )
        )
        let sectionId = try XCTUnwrap(created.created.first(where: { $0.kind == .component })?.id)
        _ = try rt.transactHostCommand(
            command: try ArcaHostCommandCodec.encodeStep(
                .place(kind: .attach, componentId: sectionId, target: .scopeRoot, before: .start, after: .end)
            )
        )
        XCTAssertEqual(try rt.rootChildren(), [sectionId])
        XCTAssertEqual(try rt.textBlockOrder(), [], "Precondition: section-only root has empty textBlockOrder()")

        // Previously blockOrderMirror used textBlockOrder() and failed or misordered at blockIndex: 0!
        // With rootChildren(), blockIndex: 0 resolves (Start, Component(sectionId)) cleanly.
        let pOutcome = try rt.createParagraph(blockIndex: 0)
        let pId = try XCTUnwrap(pOutcome.created.first(where: { $0.kind == .component })?.id)
        XCTAssertEqual(try rt.rootChildren(), [pId, sectionId])

        let hOutcome = try rt.createHeading(level: 2, blockIndex: 0)
        let hId = try XCTUnwrap(hOutcome.created.first(where: { $0.kind == .component })?.id)
        XCTAssertEqual(try rt.rootChildren(), [hId, pId, sectionId])
    }

    @MainActor
    func testWaveD_TombstoneSubtreeChunkedOver4096AndExactBudgetReport() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let doc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero,
            hashMode: .deferred
        )
        defer { Task { try? await doc.close() } }

        let registry = try await doc.engine.effectiveRegistry()
        let quoteDef = try Self.pinnedKey(from: registry, typeId: "core.blockquote")
        let paraDef = try Self.pinnedKey(from: registry, typeId: "core.paragraph")

        let qOut = try await doc.transactHostStep(
            .createComponent(definition: quoteDef, initialFields: [], references: [])
        )
        let quoteId = try XCTUnwrap(qOut.created.first(where: { $0.kind == .component })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: quoteId, target: .scopeRoot, before: .start, after: .end)
        )

        // Attach 4,100 child paragraphs (> 4,096 single-change operation cap) in one chunked commit!
        let tx = try await doc.engine.beginTransaction(undoable: false)
        var prevChild: ArcaId? = nil
        let createParaBytes = try ArcaHostCommandCodec.encodeStep(
            .createComponent(definition: paraDef, initialFields: [], references: [])
        )
        for _ in 0..<4100 {
            let cOut = try await doc.engine.executeHostCommand(txHandle: tx, command: createParaBytes)
            let cid = try XCTUnwrap(cOut.created.first(where: { $0.kind == .component })?.id)
            let attachBytes = try ArcaHostCommandCodec.encodeStep(
                .place(
                    kind: .attach,
                    componentId: cid,
                    target: .slot(parent: quoteId, slot: "content"),
                    before: prevChild.map(ArcaBlockRef.component) ?? .start,
                    after: .end
                )
            )
            _ = try await doc.engine.executeHostCommand(txHandle: tx, command: attachBytes)
            prevChild = cid
        }
        _ = try await doc.engine.commitTransactionChunkedDeferredHash(txHandle: tx)

        // exactBudgetReport() matches actual snapshot blob length byte-for-byte even below 70%!
        let exactBefore = try await doc.exactBudgetReport()
        let snap = try await doc.engine.snapshot()
        let exactBytesDim = try XCTUnwrap(exactBefore.dimensions.first(where: { $0.name == "max_snapshot_bytes" }))
        XCTAssertEqual(exactBytesDim.used, UInt64(snap.snapshotBlobBytes.count))
        let liveBefore = try XCTUnwrap(exactBefore.dimensions.first(where: { $0.name == "live-components" }))
        XCTAssertEqual(liveBefore.used, 4101)

        // tombstoneSubtreeChunked splits > 4,096 live components across multiple atomic chunks!
        let tombOutcome = try await doc.tombstoneSubtreeChunked(quoteId, undoable: true)
        XCTAssertGreaterThanOrEqual(tombOutcome.changes.count, 2, "4,101 live components must split into >= 2 chunks")
        let exactAfter = try await doc.exactBudgetReport()
        let liveAfter = try XCTUnwrap(exactAfter.dimensions.first(where: { $0.name == "live-components" }))
        let tombAfter = try XCTUnwrap(exactAfter.dimensions.first(where: { $0.name == "tombstoned-components" }))
        XCTAssertEqual(liveAfter.used, 0)
        XCTAssertEqual(tombAfter.used, 4101)
    }

    #if os(macOS)
    @MainActor
    func testWaveD_LiveRelayPrincipalIdFailClosedDeviceIdSlotConditionalGroupAndSealedOnLineage() async throws {
        let dataDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arca9-swift-waved-sync-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dataDir) }

        let docId = ArcaId.randomNonZero()
        let scope1Id = ArcaId.randomNonZero()
        let scope2Id = ArcaId.randomNonZero()
        let secret = "arcanine-swift-waved-live-relay-secret-at-least-32-bytes"
        let envKey = "ARCA9_SWIFT_WAVED_LIVE_SECRET"
        let nowSec = Int64(Date().timeIntervalSince1970)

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

        let aliceTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "user:alice",
            documentId: docId,
            scopeId: scope1Id,
            perms: ["read", "write", "seal", "structural"],
            expiresAt: nowSec + 300
        )

        // 1. Fail-closed verification: pre-connect unattributed edit (principal_id = None) is rejected
        //    with Forbidden (reason=principal_required;) on a ticketed relay!
        let unattributedDoc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scope1Id,
            actorId: ArcaId.randomNonZero()
        )
        let unattributedSync = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: unattributedDoc,
            reconnectPolicy: .disabled
        )
        defer { unattributedSync.disconnect() }
        try await unattributedSync.connect(url: relay.url, ticket: aliceTicket)
        try await waitUntil { unattributedSync.lastTerminalNack?.code == "Forbidden" }
        XCTAssertEqual(unattributedSync.lastTerminalNack?.code, "Forbidden")
        XCTAssertTrue(
            unattributedSync.lastTerminalNack?.diagnostic.contains("principal_required") == true,
            "Expected reason=principal_required;, got \(String(describing: unattributedSync.lastTerminalNack))"
        )
        unattributedSync.disconnect()

        // 2. Relay-managed exclusive embedded actor slot (`deviceId` on ClientHello / `assignedActorId`
        //    on ServerHello) + auto-stamped `principalId` + conditional ChangeGroup + sealed `onLineage`!
        let initialActorA = ArcaId.randomNonZero()
        let docA = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scope1Id,
            actorId: initialActorA,
            primaryTextId: .zero
        )
        let syncA = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: docA,
            reconnectPolicy: .disabled,
            deviceId: "swift-embedded-pod-1"
        )
        defer { syncA.disconnect() }

        try await syncA.connect(url: relay.url, ticket: aliceTicket)
        let stampedPrincipal = try await docA.principalId()
        XCTAssertEqual(stampedPrincipal, "user:alice", "connect() must auto-stamp principalId from ticket sub")
        let assigned = try XCTUnwrap(syncA.assignedActorId, "ServerHello must return assignedActorId when deviceId is sent")
        XCTAssertEqual(docA.actorId, assigned, "Post-catch-up with 0 pending outbound must install relay-assigned actor")

        // Write under auto-stamped principalId and verify convergence + conditional ChangeGroup!
        let rootOut = try await docA.transactHostStep(.createRootText)
        let rootTextId = try XCTUnwrap(rootOut.created.first(where: { $0.kind == .rootText })?.id)
        try await waitUntil { syncA.inFlightRequestCount == 0 && docA.pendingOutboundChangeCount == 0 }

        let hashBeforeGroup = docA.stateHash
        let snapForCondGroup = try await docA.engine.snapshot()
        let groupRt = try ArcaRuntimeHandle(snapshotBytes: snapForCondGroup.snapshotBlobBytes, actorId: ArcaId.randomNonZero())
        try groupRt.setPrincipalId("user:alice")
        let c1 = try groupRt.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "Hello "))
        )
        let c2 = try groupRt.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 6, text: "WaveD"))
        )
        let condGroupAck = try await syncA.sendChangeGroup(
            [c1.outboundChangeBytes, c2.outboundChangeBytes],
            preconditions: [.stateHashEquals(hashBeforeGroup)]
        )
        XCTAssertEqual(condGroupAck.durableIds.count, 2)
        _ = try await docA.applyRemoteChanges([c1.outboundChangeBytes, c2.outboundChangeBytes])

        // Stale precondition on ChangeGroupStart must return non-closing PreconditionFailed!
        let staleRt = try ArcaRuntimeHandle(snapshotBytes: snapForCondGroup.snapshotBlobBytes, actorId: ArcaId.randomNonZero())
        try staleRt.setPrincipalId("user:alice")
        let cStale = try staleRt.transactHostCommandDeferredHash(
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "STALE"))
        )
        do {
            _ = try await syncA.sendChangeGroup(
                [cStale.outboundChangeBytes],
                preconditions: [.stateHashEquals(hashBeforeGroup)]
            )
            XCTFail("Expected PreconditionFailed on stale conditional ChangeGroup")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "PreconditionFailed")
        }
        if case .connected = syncA.state {} else {
            XCTFail("Conditional ChangeGroup PreconditionFailed must keep session connected")
        }

        // Disconnect rotates local document AWAY from relay-assigned actor slot!
        await syncA.disconnectAndReleaseDeviceLease()
        XCTAssertNotEqual(docA.actorId, assigned, "Disconnect must rotate away from relay-assigned actor slot")

        // Seal scope1 via a fresh connected session, then subscribeFeed on already-sealed scope
        // and verify unsolicited ScopeLineage fires onLineage (with throw isolation)!
        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scope1Id,
            actorId: ArcaId.randomNonZero(),
            primaryTextId: .zero,
            principalId: "explicit-override-preserved"
        )
        let syncB = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: docB,
            reconnectPolicy: .disabled
        )
        defer { syncB.disconnect() }
        try await syncB.connect(url: relay.url, ticket: aliceTicket)
        // Explicit host principalId override MUST NOT be overwritten by auto-stamping!
        let preservedPrincipal = try await docB.principalId()
        XCTAssertEqual(preservedPrincipal, "explicit-override-preserved")

        let sealed = try await syncB.sealDocument(successorDocumentId: docId, successorScopeId: scope2Id)
        XCTAssertEqual(sealed.seal?.successorScopeId, scope2Id)

        let lineageHits = LockedFlag()
        let feedRes = try await syncB.subscribeFeed(
            afterCursor: 0,
            mode: .changes,
            onBatch: { _ in },
            onLineage: { lineage in
                XCTAssertEqual(lineage.seal?.successorScopeId, scope2Id)
                _ = lineageHits.increment()
                throw NSError(domain: "EmbeddedOnLineageIsolation", code: 7, userInfo: nil)
            }
        )
        guard case .caughtUp = feedRes else {
            return XCTFail("Expected .caughtUp on already-sealed embedded feed subscribe")
        }
        try await waitUntil { lineageHits.count() == 1 }
        try await syncB.unsubscribeFeed()
        syncB.disconnect()
    }
    #endif

    // MARK: - 9. Wave D Part 2 Verifier Fix Red-First Regressions (Blockers #1-#3, Majors #5-#6, Minors #8-#9)

    /// [Blocker #1] Disconnecting while `completeRelayAssignedActorOnCatchUp` is suspended inside
    /// `await document.rotateActorId(assigned)` MUST still rotate `document` away from `assigned`
    /// onto a fresh ephemeral actor (never leaving `document.actorId == assigned`).
    @MainActor
    func testWaveDFix_Blocker1_DisconnectDuringInFlightRelayAssignedActorInstallRotatesAway() async throws {
        for iteration in 0..<5 {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let initialActor = ArcaId.randomNonZero()
            let assigned = ArcaId.randomNonZero()

            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: initialActor,
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled,
                deviceId: "blocker1-pod-\(iteration)"
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)

            // Keep `doc.engine` busy briefly on its off-main-thread executor so
            // `completeRelayAssignedActorOnCatchUp` deterministically suspends inside
            // `await document.rotateActorId(assigned)` after `ServerHello` is processed.
            let engineBusy = Task.detached {
                for _ in 0..<30 {
                    _ = try? await doc.engine.snapshot()
                }
            }
            try transport.pushInbound(
                try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash, assignedActorId: assigned)
            )

            // Wait until ServerHello was parsed (`session.assignedActorId == assigned`) while
            // `rotateActorId(assigned)` is still in flight (`doc.actorId == initialActor`).
            let deadline = Date().addingTimeInterval(3.0)
            while session.assignedActorId != assigned && Date() < deadline {
                await Task.yield()
            }
            // Trigger disconnect right while `completeRelayAssignedActorOnCatchUp` is suspended!
            await session.disconnectAndReleaseDeviceLease()
            _ = try? await connectTask.value
            await engineBusy.value

            XCTAssertNotEqual(
                doc.actorId,
                assigned,
                "Blocker #1 (iter \(iteration)): doc.actorId MUST NOT remain stuck on relay-assigned slot after mid-install disconnect"
            )
        }
    }

    /// [Blocker #2] (a) Synchronous `disconnect()` immediately followed by an offline commit MUST
    /// author under a rotated ephemeral actor (never `assigned`); (b) fast `disconnect()` -> `connect()`
    /// MUST NOT allow a stale rotation Task to clobber the new generation's `assignedActorId`/`doc.actorId`;
    /// (c) `deinit` MUST rotate `document` away from `installedRelayActorId`.
    @MainActor
    func testWaveDFix_Blocker2_SyncDisconnectBlocksOfflineCommitFastReconnectAndDeinit() async throws {
        // (a) Synchronous disconnect() + immediate offline commit without awaiting!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let assigned = ArcaId.randomNonZero()
            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled,
                deviceId: "blocker2a-pod"
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(
                try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash, assignedActorId: assigned)
            )
            try await connectTask.value
            XCTAssertEqual(doc.actorId, assigned)

            // Synchronous disconnect IMMEDIATELY followed by an offline commit!
            session.disconnect()
            _ = try await doc.transactHostStep(.createRootText)

            let outbound = doc.drainOutboundChanges()
            XCTAssertEqual(outbound.count, 1)
            let authoredActor = try Self.extractChangeActorId(try XCTUnwrap(outbound.first))
            XCTAssertNotEqual(
                authoredActor,
                assigned,
                "Blocker #2a: Offline commit immediately after synchronous disconnect() MUST NOT author under relay-assigned actor"
            )
            XCTAssertNotEqual(doc.actorId, assigned)
        }

        // (b) Fast disconnect() -> immediate connect() with both distinct and reused assignedActorId!
        for reuseSameAssigned in [false, true] {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let assigned1 = ArcaId.randomNonZero()
            let assigned2 = reuseSameAssigned ? assigned1 : ArcaId.randomNonZero()

            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled,
                deviceId: "blocker2b-pod"
            )
            let t1 = ControllableMockRelayTransport()
            let c1 = Task { @MainActor in try await session.connect(transport: t1) }
            let h1 = try await t1.nextSentFrame(at: 0)
            try t1.pushInbound(
                try Self.makeServerHello(replyingTo: h1, stateHash: emptyHash, assignedActorId: assigned1)
            )
            try await c1.value
            XCTAssertEqual(doc.actorId, assigned1)

            // Synchronous disconnect immediately followed by connect() on fresh transport!
            session.disconnect()
            let t2 = ControllableMockRelayTransport()
            let c2 = Task { @MainActor in try await session.connect(transport: t2) }
            let h2 = try await t2.nextSentFrame(at: 0)
            try t2.pushInbound(
                try Self.makeServerHello(replyingTo: h2, stateHash: emptyHash, assignedActorId: assigned2)
            )
            try await c2.value

            // Give any stale detached Tasks time to misfire if unguarded.
            try await Task.sleep(nanoseconds: 80_000_000)
            XCTAssertEqual(
                session.assignedActorId,
                assigned2,
                "Blocker #2b (reuse=\(reuseSameAssigned)): Stale rotation Task must never clear newer generation's assignedActorId"
            )
            XCTAssertEqual(
                doc.actorId,
                assigned2,
                "Blocker #2b (reuse=\(reuseSameAssigned)): Stale rotation Task must never rotate newer generation off its slot"
            )
            await session.disconnectAndReleaseDeviceLease()
        }

        // (c) Deallocating session while installedRelayActorId != nil MUST rotate doc away!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let assigned = ArcaId.randomNonZero()
            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            func connectAndDropSession() async throws {
                let session = ArcaRelaySyncSession(
                    sessionId: ArcaId.randomNonZero(),
                    document: doc,
                    reconnectPolicy: .disabled,
                    deviceId: "blocker2c-pod"
                )
                let transport = ControllableMockRelayTransport()
                let connectTask = Task { @MainActor in
                    try await session.connect(transport: transport)
                }
                let hello = try await transport.nextSentFrame(at: 0)
                try transport.pushInbound(
                    try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash, assignedActorId: assigned)
                )
                try await connectTask.value
                XCTAssertEqual(doc.actorId, assigned)
                // Intentionally drop `session` without calling disconnect() to exercise `deinit`.
            }

            try await connectAndDropSession()
            try await waitUntil(timeoutSeconds: 3.0) { doc.actorId != assigned }
            XCTAssertNotEqual(doc.actorId, assigned, "Blocker #2c: session deinit must rotate document away from installedRelayActorId")
        }
    }

    /// [Blocker #3] (a) Regular `inFlight` `ChangeBatch` transient NACK (`Busy`/`Timeout`/`RateLimited`)
    /// MUST rotate away from the relay-assigned actor and block re-installation; (b) `.reconnecting`-preserving
    /// catch-up failures and transport closes MUST clear/rotate the relay-assigned actor.
    @MainActor
    func testWaveDFix_Blocker3_TransientChangeBatchNackAndReconnectingCatchUpFailuresRotateAway() async throws {
        // (a) Transient ChangeBatch NACK rotates away from relay-assigned slot before next edit!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let assigned = ArcaId.randomNonZero()
            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                transientRetryBaseDelay: .milliseconds(50),
                transientRetryMaxDelay: .milliseconds(100),
                reconnectPolicy: .disabled,
                deviceId: "blocker3a-pod"
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(
                try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash, assignedActorId: assigned)
            )
            try await connectTask.value
            XCTAssertEqual(doc.actorId, assigned)

            // Author edit 1 -> sent as regular ChangeBatch (inFlight).
            let rootOut = try await doc.transactHostStep(.createRootText)
            let rootTextId = try XCTUnwrap(rootOut.created.first(where: { $0.kind == .rootText })?.id)
            let batch1 = try await transport.nextSentFrame(at: 1)
            XCTAssertEqual(batch1.frameType, .changeBatch)

            // Relay replies with transient Nack ("ProviderUnavailable") for the regular inFlight ChangeBatch!
            let transientNack = ArcaWireFrame(
                frameType: .nack,
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: batch1.requestId,
                payload: .nack(try ArcaWireNack(code: "ProviderUnavailable", diagnostic: "transient contention"))
            )
            try transport.pushInbound(transientNack)
            try await waitUntil(timeoutSeconds: 2.0) {
                session.lastNackDiagnostic?.contains("ProviderUnavailable") == true && doc.actorId != assigned
            }

            // Edit 2 authored after the transient NACK MUST use a fresh ephemeral actor, NOT `assigned`!
            let edit2 = try await doc.transactHostStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "post-nack"))
            let edit2Actor = try Self.extractChangeActorId(edit2.outboundChangeBytes)
            XCTAssertNotEqual(
                edit2Actor,
                assigned,
                "Blocker #3a: Regular inFlight ChangeBatch transient NACK MUST rotate document away from relay-assigned slot"
            )
            XCTAssertNotEqual(doc.actorId, assigned)

            // Acknowledge only the changes actually carried in each retry batch.
            let expectedChanges = [
                (bytes: rootOut.outboundChangeBytes, id: rootOut.changeId),
                (bytes: edit2.outboundChangeBytes, id: edit2.changeId),
            ]
            var acknowledgedIds: [ArcaStateHash] = []
            for index in 2...3 {
                try await waitUntil(timeoutSeconds: 2.0) { transport.recordedFrames().count > index }
                let frame = try XCTUnwrap(transport.recordedFrames().dropFirst(index).first)
                XCTAssertEqual(frame.frameType, .changeBatch)
                guard case let .changeBatch(changes, _) = frame.payload else {
                    XCTFail("Expected a ChangeBatch payload")
                    return
                }
                let ids = try changes.map { bytes in
                    try XCTUnwrap(expectedChanges.first(where: { $0.bytes == bytes })?.id, "Unexpected change in retry batch")
                }
                XCTAssertFalse(ids.isEmpty)
                try transport.pushInbound(ArcaWireFrame(
                    frameType: .ack,
                    sessionId: session.sessionId,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: frame.requestId,
                    payload: .ack(durableIds: ids, existingIds: [])
                ))
                acknowledgedIds.append(contentsOf: ids)
                if expectedChanges.allSatisfy({ acknowledgedIds.contains($0.id) }) { break }
            }
            XCTAssertTrue(expectedChanges.allSatisfy { acknowledgedIds.contains($0.id) })
            try await waitUntil(timeoutSeconds: 2.0) {
                expectedChanges.allSatisfy { session.ackedChangeIds.contains($0.id) }
                    && session.inFlightRequestCount == 0 && doc.pendingOutboundChangeCount == 0
            }
            XCTAssertNotEqual(doc.actorId, assigned, "Blocker #3a: Blocked slot must not be reinstalled on subsequent Ack")

            await session.disconnectAndReleaseDeviceLease()
        }

        // (b) .reconnecting-preserving catch-up NACK (L3676) AND transport close during catch-up (L3306)
        //     MUST clear assignedActorId and rotate away!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let assigned0 = ArcaId.randomNonZero()
            let assigned1 = ArcaId.randomNonZero()
            let assigned2 = ArcaId.randomNonZero()
            let otherHash = ArcaStateHash.randomNonZero()

            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            let t0 = ControllableMockRelayTransport()
            let t1 = ControllableMockRelayTransport()
            let t2 = ControllableMockRelayTransport()
            let t3 = ControllableMockRelayTransport()
            let attemptBox = LockedFlag()

            let policy = ArcaReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 25_000_000,
                maxDelayNanoseconds: 50_000_000,
                maxAttempts: 5,
                heartbeatIntervalNanoseconds: nil
            )
            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: policy,
                deviceId: "blocker3b-pod"
            )
            defer { session.disconnect() }

            let connectTask = Task { @MainActor in
                try await session.connect {
                    let idx = attemptBox.increment() - 1
                    switch idx {
                    case 0: return t0
                    case 1: return t1
                    case 2: return t2
                    default: return t3
                    }
                }
            }
            let h0 = try await t0.nextSentFrame(at: 0)
            try t0.pushInbound(try Self.makeServerHello(replyingTo: h0, stateHash: emptyHash, assignedActorId: assigned0))
            try await connectTask.value
            XCTAssertEqual(doc.actorId, assigned0)

            // Drop t0 -> enters .reconnecting!
            t0.failReceive()
            try await waitUntil(timeoutSeconds: 3.0) {
                if case .reconnecting = session.state { return true }
                return false
            }

            // Reconnect attempt 1 (t1): ServerHello returns assigned1 + mismatched hash -> VersionSummary -> transient ProviderUnavailable Nack (preserves .reconnecting!).
            let h1 = try await t1.nextSentFrame(at: 0)
            try t1.pushInbound(try Self.makeServerHello(replyingTo: h1, stateHash: otherHash, assignedActorId: assigned1))
            let vs1 = try await t1.nextSentFrame(at: 1)
            XCTAssertEqual(vs1.frameType, .versionSummary)
            XCTAssertEqual(session.assignedActorId, assigned1)

            let transientCatchUpNack = ArcaWireFrame(
                frameType: .nack,
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: vs1.requestId,
                payload: .nack(try ArcaWireNack(code: "ProviderUnavailable", diagnostic: "catch-up transient"))
            )
            try t1.pushInbound(transientCatchUpNack)
            try await waitUntil(timeoutSeconds: 2.0) { t2.recordedFrames().count > 0 }
            let h2 = try XCTUnwrap(t2.recordedFrames().first)
            XCTAssertEqual(h2.frameType, .clientHello)
            XCTAssertNil(
                session.assignedActorId,
                "Blocker #3b: Transient catch-up Nack preserving .reconnecting MUST clear assignedActorId"
            )

            // Reconnect attempt 2 (t2): ServerHello returns assigned2 + mismatched hash -> VersionSummary -> transport closes (preserves .reconnecting!).
            try t2.pushInbound(try Self.makeServerHello(replyingTo: h2, stateHash: otherHash, assignedActorId: assigned2))
            let vs2 = try await t2.nextSentFrame(at: 1)
            XCTAssertEqual(vs2.frameType, .versionSummary)
            XCTAssertEqual(session.assignedActorId, assigned2)

            t2.failReceive(ArcaError.disconnected("drop during catch-up"))
            try await waitUntil(timeoutSeconds: 2.0) { t3.recordedFrames().count > 0 }
            XCTAssertEqual(try XCTUnwrap(t3.recordedFrames().first).frameType, .clientHello)
            XCTAssertNil(
                session.assignedActorId,
                "Blocker #3b: Transport close during catch-up preserving .reconnecting MUST clear assignedActorId"
            )

            await session.disconnectAndReleaseDeviceLease()
        }
    }

    /// [Major #5] `ArcaDocumentActor.rotateActorId` MUST reject with `PreconditionFailed` while an
    /// interactive transaction is open (keeping the tx handle intact), and `ArcaRelaySyncSession` MUST
    /// flush `deferredRelayActorRotationTarget` when the open tx either ABORTS or COMMITS.
    @MainActor
    func testWaveDFix_Major5_RotateActorIdRejectsOpenTxAndFlushesDeferredRotationOnAbortAndCommit() async throws {
        // (a) Direct open-tx guard preserves tx handle.
        do {
            let doc = try await ArcaObservableDocument.creatingRootText(
                documentId: ArcaId.randomNonZero(),
                scopeId: ArcaId.randomNonZero(),
                actorId: ArcaId.randomNonZero()
            )
            defer { Task { try? await doc.close() } }
            let originalActor = doc.actorId
            let tx = try await doc.engine.beginTransaction(undoable: true)
            _ = try await doc.engine.executeHostStep(
                txHandle: tx,
                .insertText(textId: doc.primaryTextId, scalarIndex: 0, text: "open-tx")
            )

            do {
                _ = try await doc.rotateActorId(ArcaId.randomNonZero())
                XCTFail("Major #5a: rotateActorId MUST throw PreconditionFailed while a transaction is open")
            } catch let err as ArcaError {
                XCTAssertEqual(err.code, "PreconditionFailed")
            }
            XCTAssertEqual(doc.actorId, originalActor)

            // The open tx handle must STILL be valid and committable!
            _ = try await doc.engine.commitTransaction(txHandle: tx)
            let visible = try await doc.engine.visibleText(textId: doc.primaryTextId)
            XCTAssertEqual(visible, "open-tx")
        }

        // (b) Deferred rotation flushes on ABORT AND on COMMIT!
        for shouldCommit in [false, true] {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let assigned = ArcaId.randomNonZero()
            let doc = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero()
            )
            defer { Task { try? await doc.close() } }
            _ = doc.drainOutboundChanges()
            let initialHash = doc.stateHash

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled,
                deviceId: "major5-\(shouldCommit ? "commit" : "abort")"
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(
                try Self.makeServerHello(replyingTo: hello, stateHash: initialHash, assignedActorId: assigned)
            )
            try await connectTask.value
            XCTAssertEqual(doc.actorId, assigned)

            // Open an interactive transaction BEFORE disconnecting -> rotation must defer!
            let tx = try await doc.engine.beginTransaction(undoable: true)
            _ = try await doc.engine.executeHostStep(
                txHandle: tx,
                .insertText(textId: doc.primaryTextId, scalarIndex: 0, text: "tx-payload")
            )

            await session.disconnectAndReleaseDeviceLease()
            XCTAssertEqual(
                doc.actorId,
                assigned,
                "Major #5b: While interactive tx is open, disconnect must defer rotation without destroying tx"
            )

            if shouldCommit {
                _ = try await doc.engine.commitTransaction(txHandle: tx)
            } else {
                try await doc.engine.abortTransaction(txHandle: tx)
            }

            try await waitUntil(timeoutSeconds: 3.0) { doc.actorId != assigned }
            XCTAssertNotEqual(
                doc.actorId,
                assigned,
                "Major #5b: Deferred rotation MUST flush immediately when open tx \(shouldCommit ? "commits" : "aborts")"
            )
        }
    }

    /// [Major #6] Offline-first edits authored before `connect()` MUST defer installing `assignedActorId`
    /// while pending/in-flight, and MUST install `assignedActorId` once edits are `.ack`'d and drained.
    @MainActor
    func testWaveDFix_Major6_OfflineEditsBeforeConnectInstallAssignedActorAfterAckDrain() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let initialActor = ArcaId.randomNonZero()
        let assigned = ArcaId.randomNonZero()

        let doc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: initialActor,
            primaryTextId: .zero
        )
        defer { Task { try? await doc.close() } }
        let emptyHash = doc.stateHash

        // Author an offline edit BEFORE connecting (14f).
        let offlineCommit = try await doc.transactHostStep(.createRootText)
        XCTAssertEqual(doc.pendingOutboundChangeCount, 1)
        let localHashAfterOfflineEdit = doc.stateHash

        let session = ArcaRelaySyncSession(
            sessionId: ArcaId.randomNonZero(),
            document: doc,
            reconnectPolicy: .disabled,
            deviceId: "major6-offline-pod"
        )
        let transport = ControllableMockRelayTransport()
        let connectTask = Task { @MainActor in
            try await session.connect(transport: transport)
        }

        // Server is empty -> ServerHello has emptyHash + assignedActorId.
        let hello = try await transport.nextSentFrame(at: 0)
        try transport.pushInbound(
            try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash, assignedActorId: assigned)
        )
        // Client sends VersionSummary -> Server replies with empty CatchUpBatch(done: true).
        let vs1 = try await transport.nextSentFrame(at: 1)
        XCTAssertEqual(vs1.frameType, .versionSummary)
        try transport.pushInbound(
            ArcaWireFrame(
                frameType: .catchUpBatch,
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: vs1.requestId,
                payload: .catchUpBatch(changes: [], done: true, stateHash: emptyHash)
            )
        )
        try await connectTask.value

        // Pre-catch-up offline edit is still unacked -> MUST still be on initialActor!
        XCTAssertEqual(session.assignedActorId, assigned)
        XCTAssertEqual(doc.actorId, initialActor)

        // Relay receives the offline ChangeBatch and replies with Ack!
        let cb = try await transport.nextSentFrame(at: 2)
        XCTAssertEqual(cb.frameType, .changeBatch)
        try transport.pushInbound(
            ArcaWireFrame(
                frameType: .ack,
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: cb.requestId,
                payload: .ack(durableIds: [offlineCommit.changeId], existingIds: [])
            )
        )

        // Quiescent catch-up VersionSummary confirms convergence with server hash.
        let vs2 = try await transport.nextSentFrame(at: 3)
        XCTAssertEqual(vs2.frameType, .versionSummary)
        try transport.pushInbound(
            ArcaWireFrame(
                frameType: .catchUpBatch,
                sessionId: session.sessionId,
                documentId: docId,
                scopeId: scopeId,
                requestId: vs2.requestId,
                payload: .catchUpBatch(changes: [], done: true, stateHash: localHashAfterOfflineEdit)
            )
        )

        // Once pre-catch-up edits finish draining and quiescent catch-up completes,
        // `assignedActorId` MUST be installed onto `doc`!
        try await waitUntil(timeoutSeconds: 3.0) { doc.actorId == assigned }
        XCTAssertEqual(doc.actorId, assigned, "Major #6: Offline-first session must install assignedActorId after pre-catch-up edits drain")

        await session.disconnectAndReleaseDeviceLease()
    }

    /// [Minor #8] `applyTicketPrincipalId` MUST check-and-set atomically in one `ArcaDocumentActor`
    /// turn so a concurrent host `setPrincipalId("override")` can never be overwritten.
    @MainActor
    func testWaveDFix_Minor8_AtomicPrincipalIdDoesNotOverwriteConcurrentHostOverride() async throws {
        let docId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()

        // 1. Direct single-turn atomic check-and-set semantics on ArcaDocumentActor.
        do {
            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let applied1 = try await doc.engine.applyAutoPrincipalIdIfUnsetOrMatching(
                expectedPreviousAuto: nil,
                newPrincipalId: "user:alice"
            )
            XCTAssertTrue(applied1)
            let p1 = try await doc.principalId()
            XCTAssertEqual(p1, "user:alice")

            let applied2 = try await doc.engine.applyAutoPrincipalIdIfUnsetOrMatching(
                expectedPreviousAuto: "user:alice",
                newPrincipalId: "user:bob"
            )
            XCTAssertTrue(applied2)
            let p2 = try await doc.principalId()
            XCTAssertEqual(p2, "user:bob")

            try await doc.setPrincipalId("override")
            let applied3 = try await doc.engine.applyAutoPrincipalIdIfUnsetOrMatching(
                expectedPreviousAuto: "user:bob",
                newPrincipalId: "user:charlie"
            )
            XCTAssertFalse(applied3)
            let p3 = try await doc.principalId()
            XCTAssertEqual(p3, "override")
        }

        let secret = "arcanine-minor8-atomic-principal-test-secret-32bytes"
        let ticket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "user:ticket-sub",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read", "write"],
            expiresAt: Int64(Date().timeIntervalSince1970) + 300
        )

        // Race concurrent host `setPrincipalId("override")` against `session.connect(url:ticket:)`
        // (intercepted via urlTransportBuilder) across multiple iterations.
        for _ in 0..<20 {
            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled
            )
            let transport = ControllableMockRelayTransport()
            session.urlTransportBuilder = { _, _ in transport }

            // Start connect(url:ticket:) AND concurrently invoke host setPrincipalId("override")!
            let connectTask = Task { @MainActor in
                try await session.connect(url: URL(string: "ws://127.0.0.1:1/ws")!, ticket: ticket)
            }
            let overrideTask = Task { @MainActor in
                try await doc.setPrincipalId("override")
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash))
            try await connectTask.value
            try await overrideTask.value

            let finalPrincipal = try await doc.principalId()
            XCTAssertEqual(
                finalPrincipal,
                "override",
                "Minor #8: Concurrent host setPrincipalId(\"override\") MUST NEVER be overwritten by applyTicketPrincipalId"
            )
            await session.disconnectAndReleaseDeviceLease()
        }
    }

    /// [Minor #9] (a) `performConnectAndSync` MUST resolve deferred `stateHash` BEFORE comparing
    /// `serverHash != document.stateHash` for pre-catch-up assigned-actor rotation; (b) `sendChangeGroup`
    /// MUST reject an oversized `ChangeGroupStart` (e.g. with attached preconditions) with `LimitExceeded`
    /// before sending any wire frame.
    @MainActor
    func testWaveDFix_Minor9_DeferredStateHashResolvedBeforeAssignedCheckAndChangeGroupStartLimit() async throws {
        // (a) Deferred stateHash resolved before checking serverHash != document.stateHash at pre-catch-up!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let assigned = ArcaId.randomNonZero()

            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: assigned,
                primaryTextId: .zero,
                hashMode: .deferred
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            // Apply a remote change in deferred-hash mode so:
            // - pendingOutboundChangeCount == 0
            // - isStateHashDeferred == true
            // - stale doc.stateHash == emptyHash, while true resolved stateHash != emptyHash!
            let remoteRt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: ArcaId.randomNonZero())
            let remoteCommit = try remoteRt.transactHostCommandDeferredHash(
                undoable: false,
                command: try ArcaHostCommandCodec.encodeStep(.createRootText)
            )
            _ = try await doc.applyRemoteChangesDeferredHash([remoteCommit.outboundChangeBytes])
            XCTAssertTrue(doc.isStateHashDeferred)
            XCTAssertEqual(doc.pendingOutboundChangeCount, 0)
            XCTAssertEqual(doc.stateHash, emptyHash, "Precondition: stale deferred stateHash still equals emptyHash")

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                reconnectPolicy: .disabled,
                deviceId: "minor9a-pod"
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(
                try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash, assignedActorId: assigned)
            )

            // Client resolves deferred stateHash != emptyHash, so it MUST rotate away from `assigned`
            // BEFORE sending VersionSummary for catch-up!
            let vs = try await transport.nextSentFrame(at: 1)
            XCTAssertEqual(vs.frameType, .versionSummary)
            XCTAssertNotEqual(
                doc.actorId,
                assigned,
                "Minor #9a: Deferred stateHash mismatch MUST rotate document away from assignedActorId BEFORE catch-up"
            )

            await session.disconnectAndReleaseDeviceLease()
            _ = try? await connectTask.value
        }

        // (b) sendChangeGroup rejects oversized ChangeGroupStart with LimitExceeded before sending!
        do {
            let docId = ArcaId.randomNonZero()
            let scopeId = ArcaId.randomNonZero()
            let doc = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: ArcaId.randomNonZero(),
                primaryTextId: .zero
            )
            defer { Task { try? await doc.close() } }
            let emptyHash = doc.stateHash

            let session = ArcaRelaySyncSession(
                sessionId: ArcaId.randomNonZero(),
                document: doc,
                maxFrameBytes: 256,
                reconnectPolicy: .disabled
            )
            let transport = ControllableMockRelayTransport()
            let connectTask = Task { @MainActor in
                try await session.connect(transport: transport)
            }
            let hello = try await transport.nextSentFrame(at: 0)
            try transport.pushInbound(
                try Self.makeServerHello(replyingTo: hello, stateHash: emptyHash, maxFrameBytesOverride: 256)
            )
            try await connectTask.value

            // Fail fast (do not hang) if buggy code transmits an oversized ChangeGroupStart frame!
            transport.setOnSend { t, frame in
                if frame.frameType == .changeGroupStart {
                    try? t.pushInbound(
                        ArcaWireFrame(
                            frameType: .nack,
                            sessionId: frame.sessionId,
                            documentId: frame.documentId,
                            scopeId: frame.scopeId,
                            requestId: frame.requestId,
                            payload: .nack(try ArcaWireNack(code: "ProtocolError", diagnostic: "unexpected oversized start sent"))
                        )
                    )
                }
            }

            // Small change fits within 256 bytes, but 16 preconditions make ChangeGroupStart > 600 bytes!
            let preconditions = (0..<16).map { _ in
                ArcaHostPrecondition.stateHashEquals(ArcaStateHash.randomNonZero())
            }
            do {
                _ = try await session.sendChangeGroup([Data([0xA0])], preconditions: preconditions)
                XCTFail("Minor #9b: sendChangeGroup MUST reject oversized ChangeGroupStart with LimitExceeded")
            } catch let err as ArcaError {
                XCTAssertEqual(err.code, "LimitExceeded", "Expected LimitExceeded, got \(err)")
            }
            XCTAssertEqual(
                transport.recordedFrames().count,
                1,
                "Minor #9b: Oversized ChangeGroupStart must fail BEFORE transmitting any frame on the wire"
            )
            await session.disconnectAndReleaseDeviceLease()
        }
    }
    // MARK: - 10. Typing delivery

    @MainActor
    private struct Typist {
        let document: ArcaObservableDocument
        let session: ArcaRelaySyncSession
        let transport: ControllableMockRelayTransport
        let textId: ArcaId
        let start: Int

        func type(_ text: String) async throws {
            for letter in text {
                let end = UInt64(document.texts[textId]?.visibleText.unicodeScalars.count ?? 0)
                try await document.insertText(textId: textId, scalarIndex: end, text: String(letter))
            }
        }

        /// What the relay received since the text was created: change counts, or the kind of any other frame.
        func received() -> [String] {
            transport.recordedFrames().dropFirst(start).map { frame in
                if case .changeBatch(let changes, _) = frame.payload { return "\(changes.count)" }
                return "\(frame.frameType)"
            }
        }

        func waitForFrames(_ count: Int) async throws {
            _ = try await transport.nextSentFrame(at: start + count - 1)
        }
    }

    /// Delays every send, so that a test can act while a flush is in progress.
    private final class SlowRelayTransport: ArcaRelayTransport {
        private let base: ControllableMockRelayTransport

        init(_ base: ControllableMockRelayTransport) { self.base = base }

        func send(_ data: Data) async throws {
            try await Task.sleep(for: .milliseconds(100))
            try await base.send(data)
        }

        func receive() async throws -> Data { try await base.receive() }

        func close() { base.close() }
    }

    @MainActor
    private func openTypist(
        _ delivery: ArcaTypingDelivery? = nil,
        slowly: Bool = false,
        lease: ArcaDeviceActorLeaseManager? = nil
    ) async throws -> Typist {
        let document = try await ArcaObservableDocument.open(
            documentId: .randomNonZero(),
            scopeId: .randomNonZero(),
            actorId: .randomNonZero(),
            primaryTextId: .zero
        )
        let transport = ControllableMockRelayTransport()
        let session = delivery.map {
            ArcaRelaySyncSession(
                sessionId: .randomNonZero(), document: document, reconnectPolicy: .disabled, typingDelivery: $0
            )
        } ?? ArcaRelaySyncSession(
            sessionId: .randomNonZero(), document: document, reconnectPolicy: .disabled, deviceActorManager: lease
        )
        let connecting = Task { @MainActor in
            try await session.connect(transport: slowly ? SlowRelayTransport(transport) : transport)
        }
        let hello = try await transport.nextSentFrame(at: 0)
        try transport.pushInbound(try Self.makeServerHello(replyingTo: hello, stateHash: document.stateHash))
        try await connecting.value
        let created = try await document.transactHostStep(.createRootText)
        _ = try await transport.nextSentFrame(at: 1)
        return Typist(
            document: document,
            session: session,
            transport: transport,
            textId: try XCTUnwrap(created.created.first?.id),
            start: 2
        )
    }

    @MainActor
    func testTypingDeliverySendsOneBatchPerWordByDefault() async throws {
        let typist = try await openTypist()
        try await typist.type("hola ")
        try await typist.waitForFrames(1)
        try await typist.type("mundo,")
        try await typist.waitForFrames(2)
        XCTAssertEqual(typist.received(), ["5", "6"])
        typist.session.disconnect()
    }

    @MainActor
    func testTypingDeliverySendsEveryLetterWhenTheHostAsksForIt() async throws {
        let typist = try await openTypist(.letter)
        for (index, letter) in ["h", "o", "l", "a"].enumerated() {
            try await typist.type(letter)
            try await typist.waitForFrames(index + 1)
        }
        XCTAssertEqual(typist.received(), ["1", "1", "1", "1"])
        typist.session.disconnect()
    }

    @MainActor
    func testTypingDeliverySendsAnUnfinishedWordAfterAPause() async throws {
        let typist = try await openTypist()
        try await typist.type("ho")
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(typist.received(), [])
        try await typist.waitForFrames(1)
        XCTAssertEqual(typist.received(), ["2"])
        typist.session.disconnect()
    }

    @MainActor
    func testTypingDeliveryDoesNotHoldTextLongerThanOneSecondWhileTypingContinues() async throws {
        let typist = try await openTypist()
        let start = ContinuousClock.now
        while typist.received().isEmpty, ContinuousClock.now - start < .seconds(3) {
            try await typist.type("a")
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertLessThan(ContinuousClock.now - start, .milliseconds(1500))
        typist.session.disconnect()
    }

    @MainActor
    func testTypingDeliverySendsAnyOtherEditAtOnceAfterTheTextTypedBeforeIt() async throws {
        let typist = try await openTypist()
        try await typist.type("ho")
        let typed = typist.document.drainOutboundChanges()
        typist.document.requeueOutboundChanges(typed)
        XCTAssertEqual(typed.count, 2)
        try await typist.document.transactHostStep(.createRootText)
        try await typist.waitForFrames(1)
        guard case .changeBatch(let changes, _) = try XCTUnwrap(typist.transport.recordedFrames().last).payload else {
            return XCTFail("expected a ChangeBatch")
        }
        XCTAssertEqual(changes.count, 3)
        XCTAssertEqual(Array(changes.prefix(2)), typed)
        typist.session.disconnect()
    }

    @MainActor
    func testTypingDeliverySendsPresenceAfterTheTextThatItsAnchorsMayName() async throws {
        let typist = try await openTypist()
        try await typist.type("ho")
        try await typist.session.sendPresence(Data([1]))
        try await typist.session.sendPresence(Data([2]))
        XCTAssertEqual(typist.received(), [])
        try await typist.waitForFrames(2)
        XCTAssertEqual(typist.received(), ["2", "presenceUpdate"])
        guard case .presenceUpdate(_, let body) = try XCTUnwrap(typist.transport.recordedFrames().last).payload else {
            return XCTFail("expected a PresenceUpdate")
        }
        XCTAssertEqual(body, Data([2]))
        typist.session.disconnect()
    }

    @MainActor
    func testTypingDeliverySendsTheUnfinishedWordBeforeACheckpointRequest() async throws {
        let typist = try await openTypist()
        try await typist.type("ho")
        let checkpoint = Task { @MainActor in try await typist.session.createCheckpoint(label: "v1") }
        try await typist.waitForFrames(2)
        XCTAssertEqual(typist.received(), ["2", "checkpointRequest"])
        typist.session.disconnect()
        _ = await checkpoint.result
    }

    @MainActor
    func testTypingDeliveryCheckpointWaitsForTheUnfinishedWordWhileAFlushIsInProgress() async throws {
        let typist = try await openTypist(slowly: true)
        try await typist.type("hola ")
        try await Task.sleep(for: .milliseconds(30))
        try await typist.type("x")
        let checkpoint = Task { @MainActor in try await typist.session.createCheckpoint(label: "v1") }
        try await typist.waitForFrames(3)
        XCTAssertEqual(typist.received(), ["5", "1", "checkpointRequest"])
        typist.session.disconnect()
        _ = await checkpoint.result
    }

    @MainActor
    func testTypingDeliveryDisconnectSendsTheUnfinishedWordWhileAFlushIsInProgress() async throws {
        for awaitsRelease in [false, true] {
            let typist = try await openTypist(slowly: true)
            try await typist.type("hola ")
            try await Task.sleep(for: .milliseconds(30))
            try await typist.type("x")
            if awaitsRelease {
                await typist.session.disconnectAndReleaseDeviceLease()
            } else {
                typist.session.disconnect()
            }
            try await typist.waitForFrames(2)
            XCTAssertEqual(typist.received(), ["5", "1"])
        }
    }

    @MainActor
    func testTypingDeliveryDisconnectPersistsTheDeviceLeaseAndSendsTheUnfinishedWord() async throws {
        let storage = ArcaMemoryDeviceActorStorage()
        let typist = try await openTypist(
            lease: .inMemory(storage: storage, lock: ArcaMemoryDeviceActorLock())
        )
        try await typist.type("ho")
        typist.session.disconnect()
        try await typist.waitForFrames(1)
        XCTAssertEqual(typist.received(), ["2"])
        let record = try await Self.readPersistedDeviceRecord(
            storage: storage, docId: typist.document.documentId, scopeId: typist.document.scopeId
        )
        XCTAssertTrue(record.ambiguous)
    }

    @MainActor
    func testTypingDeliveryDisconnectSendsTheLatestPresenceAfterTheUnfinishedWord() async throws {
        let typist = try await openTypist()
        try await typist.type("ho")
        try await typist.session.sendPresence(Data([7]))
        typist.session.disconnect()
        try await typist.waitForFrames(2)
        XCTAssertEqual(typist.received(), ["2", "presenceUpdate"])
    }

    @MainActor
    func testTypingDeliverySendsTheUnfinishedWordWhenTheHostReleasesTheSession() async throws {
        var typist: Typist? = try await openTypist()
        try await typist?.type("ho")
        let transport = try XCTUnwrap(typist?.transport)
        weak let session = typist?.session
        typist = nil
        guard case .changeBatch(let changes, _) = try await transport.nextSentFrame(at: 2).payload else {
            return XCTFail("expected a ChangeBatch")
        }
        XCTAssertEqual(changes.count, 2)
        try await waitUntil { session == nil }
    }

    /// A session on a relay that accepts every ticket; `expire` ends the current one.
    @MainActor
    private final class TicketedSession {
        let session: ArcaRelaySyncSession
        private var transports: [ControllableMockRelayTransport] = []

        init(stableAfter duration: Duration) async throws {
            let document = try await ArcaObservableDocument.open(
                documentId: .randomNonZero(), scopeId: .randomNonZero(), actorId: .randomNonZero(), primaryTextId: .zero
            )
            session = ArcaRelaySyncSession(
                sessionId: .randomNonZero(),
                document: document,
                reconnectPolicy: ArcaReconnectPolicy(
                    initialDelayNanoseconds: 1_000_000, heartbeatIntervalNanoseconds: nil
                ),
                ticketProvider: { "hdr.payload.sig" }
            )
            session.stableConnectionDuration = duration
            let hash = document.stateHash
            try await session.connect { @MainActor in
                let transport = ControllableMockRelayTransport { transport, frame in
                    guard case .clientHello = frame.payload,
                          let hello = try? makeServerHello(replyingTo: frame, stateHash: hash) else { return }
                    try? transport.pushInbound(hello)
                }
                self.transports.append(transport)
                return transport
            }
        }

        func expire() async throws {
            let nack = ArcaWireFrame(
                frameType: .nack,
                sessionId: session.sessionId,
                documentId: session.document.documentId,
                scopeId: session.document.scopeId,
                requestId: nil,
                payload: .nack(try ArcaWireNack(code: "TokenExpired", diagnostic: "room ticket has expired"))
            )
            try await untilSettled { try $0.pushInbound(nack) }
        }

        func drop() async throws {
            try await untilSettled { $0.failReceive() }
        }

        private func untilSettled(_ lose: (ControllableMockRelayTransport) throws -> Void) async throws {
            let count = transports.count
            try lose(XCTUnwrap(transports.last))
            for _ in 0..<500 {
                if case .failed = session.state { return }
                if case .connected = session.state, transports.count > count { return }
                try await Task.sleep(for: .milliseconds(5))
            }
            XCTFail("the session neither reconnected nor gave up: \(session.state)")
        }

        var isConnected: Bool {
            if case .connected = session.state { true } else { false }
        }
    }

    /// The limit of refused renewals is covered by the bounded `TokenExpired` loop test.
    @MainActor
    func testRoutineTicketExpiryKeepsAnIdleSessionConnected() async throws {
        let ticketed = try await TicketedSession(stableAfter: .milliseconds(20))
        for renewal in 1...6 {
            try await Task.sleep(for: .milliseconds(30))
            try await ticketed.expire()
            XCTAssertTrue(ticketed.isConnected, "renewal \(renewal)")
        }
        ticketed.session.disconnect()
    }

    @MainActor
    func testTicketRenewsAfterALongSessionThatEndsWithALostConnection() async throws {
        let ticketed = try await TicketedSession(stableAfter: .milliseconds(400))
        for _ in 0..<3 { try await ticketed.expire() }
        XCTAssertTrue(ticketed.isConnected)
        try await Task.sleep(for: .milliseconds(450))
        try await ticketed.drop()
        try await ticketed.expire()
        XCTAssertTrue(ticketed.isConnected)
        ticketed.session.disconnect()
    }

    #if os(macOS)
    @MainActor
    func testTypingDeliverySynchronousDisconnectDeliversTheUnfinishedWordToALiveRelay() async throws {
        let documentId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let server = try ArcaManagedRelayServer.start(documentId: documentId, scopeId: scopeId)
        defer { server.stop() }
        let writer = try await ArcaObservableDocument.open(
            documentId: documentId, scopeId: scopeId, actorId: .randomNonZero(), primaryTextId: .zero
        )
        let writing = ArcaRelaySyncSession(sessionId: .randomNonZero(), document: writer)
        try await writing.connect(url: server.url)
        let created = try await writer.transactHostStep(.createRootText)
        let textId = try XCTUnwrap(created.created.first?.id)
        try await writer.insertText(textId: textId, scalarIndex: 0, text: "hola")
        writing.disconnect()
        XCTAssertGreaterThan(writer.pendingOutboundChangeCount, 0, "unacknowledged text stays queued")

        var delivered: String?
        for _ in 0..<50 where delivered != "hola" {
            let reader = try await ArcaObservableDocument.open(
                documentId: documentId, scopeId: scopeId, actorId: .randomNonZero(), primaryTextId: .zero
            )
            let reading = ArcaRelaySyncSession(sessionId: .randomNonZero(), document: reader)
            try await reading.connect(url: server.url)
            delivered = reader.texts[textId]?.visibleText
            reading.disconnect()
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertEqual(delivered, "hola")
    }
    #endif
}
