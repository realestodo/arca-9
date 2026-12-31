@testable import Arca9Client
import CryptoKit
import Foundation
import Network
import Observation
import XCTest

final class ArcaThinClientTests: XCTestCase {
    // MARK: - Fixtures & Relay Process Helper

    private static func repoRootURL() -> URL {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 {
            url.deleteLastPathComponent()
        }
        return url
    }

    private static func loadJSONObject(_ relativePath: String) throws -> [String: Any] {
        let data = try Data(contentsOf: repoRootURL().appendingPathComponent(relativePath))
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw ArcaError.conformanceFailure("\(relativePath) is not a JSON object")
        }
        return object
    }

    private static func hexData(_ hex: String) throws -> Data {
        try Data(ArcaId.decodeHex(hex, expectedByteCount: hex.utf8.count / 2))
    }

    private static func remapCborIds(_ data: Data, idMap: [ArcaId: ArcaId]) throws -> Data {
        func rewrite(_ value: ArcaCborCodec.Value) throws -> ArcaCborCodec.Value {
            switch value {
            case .bytes(let raw) where raw.count == 16:
                let id = try ArcaId(data: raw)
                if let mapped = idMap[id] {
                    return .bytes(mapped.data)
                }
                return value
            case .array(let items):
                return .array(try items.map(rewrite))
            case .map(let entries):
                return .map(try entries.map { (try rewrite($0.0), try rewrite($0.1)) })
            default:
                return value
            }
        }
        return ArcaCborCodec.encodeValue(try rewrite(ArcaCborCodec.decodeRoot(data)))
    }

    #if os(macOS)
    private final class LiveRelayProcess {
        let url: URL
        private let process: Process
        private var isSuspended = false

        private init(process: Process, url: URL) {
            self.process = process
            self.url = url
        }

        deinit {
            stop()
        }

        func suspendProcess() {
            if process.isRunning && !isSuspended {
                isSuspended = process.suspend()
            }
        }

        func resumeProcess() {
            if isSuspended {
                _ = process.resume()
                isSuspended = false
            }
        }

        func stop() {
            resumeProcess()
            if process.isRunning {
                process.terminate()
                process.waitUntilExit()
            }
        }

        static func start(
            documentId: ArcaId = .zero,
            scopeId: ArcaId = .zero,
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
            environment: [String: String] = [:]
        ) throws -> LiveRelayProcess {
            let binaryURL = try resolveRelayBinaryURL()
            let process = Process()
            process.executableURL = binaryURL
            process.arguments = arguments
            if !environment.isEmpty {
                var merged = ProcessInfo.processInfo.environment
                for (key, value) in environment {
                    merged[key] = value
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
            let deadline = Date().addingTimeInterval(5.0)
            while Date() < deadline {
                let chunk = handle.availableData
                if chunk.isEmpty {
                    if !process.isRunning {
                        break
                    }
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
            if let cargoTarget = env["CARGO_TARGET_DIR"], !cargoTarget.isEmpty {
                for profile in ["debug", "release"] {
                    let candidate = URL(fileURLWithPath: cargoTarget)
                        .appendingPathComponent(profile)
                        .appendingPathComponent("arca9-relay")
                    if FileManager.default.isExecutableFile(atPath: candidate.path) {
                        return candidate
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
                "Could not locate `arca9-relay` binary; build `cargo build -p collab-ws --bin arca9-relay`."
            )
        }
    }
    #endif

    private actor SnapshotCollector {
        private var snapshots: [ArcaThinClient.Snapshot] = []

        func append(_ snapshot: ArcaThinClient.Snapshot) {
            snapshots.append(snapshot)
        }

        func all() -> [ArcaThinClient.Snapshot] {
            snapshots
        }

        func waitForStatus(
            _ expected: ArcaThinClient.ConnectionStatus,
            afterCount minCount: Int = 0,
            timeout: TimeInterval = 5.0
        ) async throws -> [ArcaThinClient.Snapshot] {
            let deadline = Date().addingTimeInterval(timeout)
            while Date() < deadline {
                if snapshots.count >= minCount && snapshots.last?.status == expected {
                    return snapshots
                }
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            throw ArcaError.conformanceFailure(
                "Timed out waiting for snapshot status \(expected); latest=\(String(describing: snapshots.last?.status))"
            )
        }
    }

    private actor PatchCollector {
        private var events: [ArcaThinClient.PatchEvent] = []

        func append(_ event: ArcaThinClient.PatchEvent) {
            events.append(event)
        }

        func all() -> [ArcaThinClient.PatchEvent] {
            events
        }

        func waitForCount(_ target: Int, timeout: TimeInterval = 5.0) async throws -> [ArcaThinClient.PatchEvent] {
            let deadline = Date().addingTimeInterval(timeout)
            while events.count < target && Date() < deadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            guard events.count >= target else {
                throw ArcaError.conformanceFailure(
                    "Timed out waiting for \(target) PatchEvent items; received \(events.count)"
                )
            }
            return events
        }
    }

    private final class ScriptedWebSocketConnection: @unchecked Sendable {
        private let connection: NWConnection

        init(_ connection: NWConnection, queue: DispatchQueue) {
            self.connection = connection
            connection.start(queue: queue)
        }

        func receiveBinary() async throws -> Data {
            try await withCheckedThrowingContinuation { continuation in
                connection.receiveMessage { content, _, _, error in
                    if let error {
                        continuation.resume(throwing: error)
                        return
                    }
                    guard let content else {
                        continuation.resume(throwing: ArcaError.disconnected("Closed before binary WebSocket frame"))
                        return
                    }
                    continuation.resume(returning: content)
                }
            }
        }

        func sendBinary(_ data: Data) async throws {
            let metadata = NWProtocolWebSocket.Metadata(opcode: .binary)
            let context = NWConnection.ContentContext(identifier: "binary", metadata: [metadata])
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                connection.send(
                    content: data,
                    contentContext: context,
                    isComplete: true,
                    completion: .contentProcessed { error in
                        if let error {
                            continuation.resume(throwing: error)
                        } else {
                            continuation.resume(returning: ())
                        }
                    }
                )
            }
        }

        func close() async {
            let metadata = NWProtocolWebSocket.Metadata(opcode: .close)
            metadata.closeCode = .protocolCode(.normalClosure)
            let context = NWConnection.ContentContext(identifier: "close", metadata: [metadata])
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                connection.send(
                    content: nil,
                    contentContext: context,
                    isComplete: true,
                    completion: .contentProcessed { [connection] _ in
                        connection.cancel()
                        continuation.resume(returning: ())
                    }
                )
            }
        }
    }

    private final class LocalScriptedWebSocketServer: @unchecked Sendable {
        let url: URL
        private let listener: NWListener
        private let handlerTask: Task<Void, Error>

        private init(url: URL, listener: NWListener, handlerTask: Task<Void, Error>) {
            self.url = url
            self.listener = listener
            self.handlerTask = handlerTask
        }

        deinit {
            stop()
        }

        func stop() {
            listener.cancel()
        }

        func waitUntilDone() async throws {
            try await handlerTask.value
        }

        static func start(
            handler: @escaping @Sendable (ScriptedWebSocketConnection) async throws -> Void
        ) async throws -> LocalScriptedWebSocketServer {
            let queue = DispatchQueue(label: "dev.arca9.thinclient.mockws.\(UUID().uuidString)")
            let parameters = NWParameters.tcp
            let wsOptions = NWProtocolWebSocket.Options()
            wsOptions.autoReplyPing = true
            parameters.defaultProtocolStack.applicationProtocols.insert(wsOptions, at: 0)
            let listener = try NWListener(using: parameters, on: .any)

            let (connStream, connContinuation) = AsyncStream<ScriptedWebSocketConnection>.makeStream()
            listener.newConnectionHandler = { nwConn in
                connContinuation.yield(ScriptedWebSocketConnection(nwConn, queue: queue))
            }

            final class OnceGate: @unchecked Sendable {
                var resumed = false
            }
            let gate = OnceGate()
            let port: UInt16 = try await withCheckedThrowingContinuation { continuation in
                listener.stateUpdateHandler = { state in
                    guard !gate.resumed else { return }
                    switch state {
                    case .ready:
                        if let p = listener.port?.rawValue, p > 0 {
                            gate.resumed = true
                            continuation.resume(returning: p)
                        }
                    case .failed(let err):
                        gate.resumed = true
                        continuation.resume(throwing: err)
                    default:
                        break
                    }
                }
                listener.start(queue: queue)
            }

            let url = try XCTUnwrap(URL(string: "ws://127.0.0.1:\(port)"))
            let task = Task {
                for await conn in connStream {
                    try await handler(conn)
                    break
                }
            }
            return LocalScriptedWebSocketServer(url: url, listener: listener, handlerTask: task)
        }
    }

    // MARK: - Tests

    func testZeroFfiDependencyAndAll16ContractGoldenFramesRoundTrip() throws {
        let root = try Self.loadJSONObject("tests/conformance/vectors/contract-goldens.json")
        let frames = try XCTUnwrap(root["frames"] as? [[String: Any]])
        XCTAssertEqual(frames.count, 25)

        let expectedTags: [Int] = Array(1...25)
        XCTAssertEqual(frames.compactMap { $0["tag"] as? Int }.sorted(), expectedTags)

        var decodedById: [String: ArcaWireFrame] = [:]
        var decodedByTag: [Int: ArcaWireFrame] = [:]
        for golden in frames {
            let id = try XCTUnwrap(golden["id"] as? String)
            let tag = try XCTUnwrap(golden["tag"] as? Int)
            let bytes = try Self.hexData(try XCTUnwrap(golden["canonical_cbor_hex"] as? String))
            let frame = try ArcaWireFrame.decode(bytes)
            XCTAssertEqual(frame.protocolVersion, ArcaWireFrame.supportedProtocolVersion, id)
            XCTAssertEqual(frame.frameType.rawValue, UInt64(tag), id)
            XCTAssertEqual(try frame.encode(), bytes, "\(id) must re-encode byte-identically")
            decodedById[id] = frame
            decodedByTag[tag] = frame
        }

        // Catch-up & snapshot frames (tags 3, 4, 6, 7).
        let versionSummary = try XCTUnwrap(decodedById["version-summary"])
        XCTAssertEqual(versionSummary.frameType, .versionSummary)
        guard case .versionSummary(let vsMode, let vsActorMax, let vsHeads) = versionSummary.payload,
              let vsScope = versionSummary.scopeId,
              let vsReq = versionSummary.requestId else {
            return XCTFail("version-summary must carry VersionSummary payload, scopeId, and requestId")
        }
        XCTAssertEqual(vsMode, .auto)
        XCTAssertEqual(vsActorMax.count, 1)
        XCTAssertEqual(vsActorMax[0].sequence, 1)
        XCTAssertEqual(vsHeads.count, 1)
        XCTAssertEqual(
            ArcaWireFrame.versionSummary(
                sessionId: versionSummary.sessionId,
                documentId: versionSummary.documentId,
                scopeId: vsScope,
                requestId: vsReq,
                mode: vsMode,
                actorMax: vsActorMax,
                heads: vsHeads
            ),
            versionSummary
        )

        let catchUpBatch = try XCTUnwrap(decodedById["catch-up-batch"])
        XCTAssertEqual(catchUpBatch.frameType, .catchUpBatch)
        guard case .catchUpBatch(let cubChanges, let cubDone, let cubHash) = catchUpBatch.payload,
              let cubScope = catchUpBatch.scopeId,
              let cubReq = catchUpBatch.requestId else {
            return XCTFail("catch-up-batch must carry CatchUpBatch payload")
        }
        XCTAssertTrue(cubChanges.isEmpty)
        XCTAssertTrue(cubDone)
        XCTAssertEqual(
            ArcaWireFrame.catchUpBatch(
                sessionId: catchUpBatch.sessionId,
                documentId: catchUpBatch.documentId,
                scopeId: cubScope,
                requestId: cubReq,
                changes: cubChanges,
                done: cubDone,
                stateHash: cubHash
            ),
            catchUpBatch
        )

        let snapshotStart = try XCTUnwrap(decodedById["snapshot-start"])
        XCTAssertEqual(snapshotStart.frameType, .snapshotStart)
        guard case .snapshotStart(let ssGen, let ssBlobHash, let ssTotalBytes, let ssStateHash) = snapshotStart.payload,
              let ssScope = snapshotStart.scopeId,
              let ssReq = snapshotStart.requestId else {
            return XCTFail("snapshot-start must carry SnapshotStart payload")
        }
        XCTAssertEqual(ssGen, 1)
        XCTAssertEqual(ssTotalBytes, 64)
        XCTAssertEqual(
            ArcaWireFrame.snapshotStart(
                sessionId: snapshotStart.sessionId,
                documentId: snapshotStart.documentId,
                scopeId: ssScope,
                requestId: ssReq,
                generation: ssGen,
                snapshotBlobHash: ssBlobHash,
                totalBytes: ssTotalBytes,
                stateHash: ssStateHash
            ),
            snapshotStart
        )

        let snapshotChunk = try XCTUnwrap(decodedById["snapshot-chunk"])
        XCTAssertEqual(snapshotChunk.frameType, .snapshotChunk)
        guard case .snapshotChunk(let scOffset, let scData, let scDone) = snapshotChunk.payload,
              let scScope = snapshotChunk.scopeId,
              let scReq = snapshotChunk.requestId else {
            return XCTFail("snapshot-chunk must carry SnapshotChunk payload")
        }
        XCTAssertEqual(scOffset, 0)
        XCTAssertEqual(scData, Data("chunk".utf8))
        XCTAssertTrue(scDone)
        XCTAssertEqual(
            ArcaWireFrame.snapshotChunk(
                sessionId: snapshotChunk.sessionId,
                documentId: snapshotChunk.documentId,
                scopeId: scScope,
                requestId: scReq,
                offset: scOffset,
                data: scData,
                done: scDone
            ),
            snapshotChunk
        )

        // Negotiated artifact 4 (syncProtocolFrame) round-trips in UnsupportedArtifactVersion Nack.
        XCTAssertEqual(ArcaNegotiatedArtifact.syncProtocolFrame.rawValue, 4)
        let protoNack = try ArcaWireNack(
            code: ArcaWireNack.unsupportedArtifactVersionCode,
            diagnostic: "unsupported wire protocol",
            artifact: .syncProtocolFrame,
            offeredVersions: [5],
            supportedVersions: [4]
        )
        let protoNackFrame = ArcaWireFrame(
            frameType: .nack,
            sessionId: versionSummary.sessionId,
            documentId: versionSummary.documentId,
            scopeId: vsScope,
            requestId: 1,
            payload: .nack(protoNack)
        )
        XCTAssertEqual(try ArcaWireFrame.decode(try protoNackFrame.encode()), protoNackFrame)

        // Snapshot blob domain-separated SHA-256 and metadata extraction from golden snapshot.
        let sampleBlob = Data("sample-snapshot-v4".utf8)
        var domainInput = Data("collab-runtime/snapshot-blob/v4\0".utf8)
        domainInput.append(sampleBlob)
        let expectedDigest = try ArcaStateHash(bytes: Array(SHA256.hash(data: domainInput)))
        XCTAssertEqual(ArcaWireFrame.computeSnapshotBlobHash(sampleBlob), expectedDigest)

        let hostGoldens = try Self.loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        let scenarios = try XCTUnwrap(hostGoldens["scenarios"] as? [[String: Any]])
        let firstScenario = try XCTUnwrap(scenarios.first)
        let goldenSnapshotBlob = try Self.hexData(try XCTUnwrap(firstScenario["snapshot_blob_hex"] as? String))
        let snapMeta = try ArcaHostCommandCodec.snapshotMetadata(ofSnapshot: goldenSnapshotBlob)
        XCTAssertEqual(snapMeta.documentId, .zero)
        XCTAssertEqual(snapMeta.scopeId, try ArcaHostCommandCodec.scopeId(ofSnapshot: goldenSnapshotBlob))
        XCTAssertEqual(snapMeta.actorMax.count, 1)
        XCTAssertEqual(snapMeta.actorMax[0].actorId, try ArcaId(hex: try XCTUnwrap(firstScenario["actor_id_hex"] as? String)))
        XCTAssertEqual(snapMeta.actorMax[0].sequence, 7)
        XCTAssertEqual(snapMeta.heads.count, 1)

        // Malformed rejections for tags 3, 6, 7.
        let actor1 = try ArcaId(repeatingNonZero: 0x01)
        let actor2 = try ArcaId(repeatingNonZero: 0x02)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x01, count: 32))
        let hash2 = try ArcaStateHash(bytes: [UInt8](repeating: 0x02, count: 32))

        let badVersionSummaries: [ArcaWireFrame] = [
            .versionSummary(
                sessionId: versionSummary.sessionId,
                documentId: versionSummary.documentId,
                scopeId: vsScope,
                requestId: 1,
                mode: .auto,
                actorMax: [ArcaActorMaxEntry(actorId: actor1, sequence: 0)],
                heads: []
            ),
            .versionSummary(
                sessionId: versionSummary.sessionId,
                documentId: versionSummary.documentId,
                scopeId: vsScope,
                requestId: 1,
                mode: .auto,
                actorMax: [
                    ArcaActorMaxEntry(actorId: actor2, sequence: 1),
                    ArcaActorMaxEntry(actorId: actor1, sequence: 1),
                ],
                heads: []
            ),
            .versionSummary(
                sessionId: versionSummary.sessionId,
                documentId: versionSummary.documentId,
                scopeId: vsScope,
                requestId: 1,
                mode: .snapshot,
                actorMax: [],
                heads: [hash2, hash1]
            ),
            .snapshotStart(
                sessionId: snapshotStart.sessionId,
                documentId: snapshotStart.documentId,
                scopeId: ssScope,
                requestId: 1,
                generation: 1,
                snapshotBlobHash: ssBlobHash,
                totalBytes: 0,
                stateHash: ssStateHash
            ),
            .snapshotChunk(
                sessionId: snapshotChunk.sessionId,
                documentId: snapshotChunk.documentId,
                scopeId: scScope,
                requestId: 1,
                offset: 0,
                data: Data(),
                done: true
            ),
        ]
        for bad in badVersionSummaries {
            XCTAssertThrowsError(try bad.encode()) { error in
                guard case ArcaError.invalidCbor = error else {
                    return XCTFail("expected invalidCbor on malformed catch-up frame encode, got \(error)")
                }
            }
        }

        let badDecodedPayloads: [(ArcaWireFrameType, ArcaCborCodec.Value)] = [
            (.versionSummary, .array([.uint(2), .array([]), .array([])])),
            (.versionSummary, .array([.uint(0), .array([.array([.bytes(actor1.data), .uint(0)])]), .array([])])),
            (.versionSummary, .array([.uint(0), .array([.array([.bytes(actor2.data), .uint(1)]), .array([.bytes(actor1.data), .uint(1)])]), .array([])])),
            (.versionSummary, .array([.uint(0), .array([]), .array([.bytes(hash2.data), .bytes(hash1.data)])])),
            (.snapshotStart, .array([.uint(1), .bytes(ssBlobHash.data), .uint(0), .bytes(ssStateHash.data)])),
            (.snapshotChunk, .array([.uint(0), .bytes(Data()), .bool(true)])),
        ]
        for (tagType, badPayload) in badDecodedPayloads {
            let rawBad = ArcaCborCodec.encodeValue(.map([
                (.text("protocol_version"), .uint(UInt64(ArcaWireFrame.supportedProtocolVersion))),
                (.text("frame_type"), .uint(tagType.rawValue)),
                (.text("session_id"), .bytes(versionSummary.sessionId.data)),
                (.text("document_id"), .bytes(versionSummary.documentId.data)),
                (.text("scope_id"), .bytes(vsScope.data)),
                (.text("request_id"), .uint(1)),
                (.text("payload"), badPayload),
                (.text("checksum"), .null),
            ]))
            XCTAssertThrowsError(try ArcaWireFrame.decode(rawBad)) { error in
                guard case ArcaError.invalidCbor = error else {
                    return XCTFail("expected invalidCbor on malformed \(tagType) decode, got \(error)")
                }
            }
        }

        let clientOpen = try XCTUnwrap(decodedById["client-open"])
        XCTAssertEqual(clientOpen.sessionId, .zero)
        XCTAssertEqual(clientOpen.requestId, 1)
        guard case .clientOpen(let maxFrameBytes, let presence, _, _) = clientOpen.payload,
              let openScope = clientOpen.scopeId else {
            return XCTFail("client-open must carry a ClientOpen payload and scopeId")
        }
        XCTAssertEqual(
            ArcaWireFrame.clientOpen(
                documentId: clientOpen.documentId,
                scopeId: openScope,
                requestId: 1,
                maxFrameBytes: maxFrameBytes,
                presence: presence
            ),
            clientOpen
        )

        for tag in 14...19 {
            let frame = try XCTUnwrap(decodedByTag[tag], "missing tag \(tag)")
            XCTAssertEqual(frame.requestId, 1, "tag \(tag) should carry requestId == 1")
        }

        let serverOpen = try XCTUnwrap(decodedById["server-open"])
        guard case .serverOpen(_, _, _, let registryKeysBytes) = serverOpen.payload else {
            return XCTFail("server-open must carry ServerOpen payload")
        }
        XCTAssertEqual(try ArcaHostCommandCodec.decodeRegistryKeys(registryKeysBytes).count, 24)

        let commandReq = try XCTUnwrap(decodedById["command-request"])
        guard case .commandRequest(.execute(let cmdBytes, let undoable, let undoGroup)) = commandReq.payload,
              let reqScope = commandReq.scopeId else {
            return XCTFail("command-request must carry CommandRequest.execute payload")
        }
        XCTAssertTrue(undoable)
        XCTAssertEqual(undoGroup, "typing")
        XCTAssertEqual(try ArcaHostCommandCodec.decode(cmdBytes), .step(.createRootText))

        let commandResp = try XCTUnwrap(decodedById["command-response"])
        guard case .commandResponse(let changeId, _, let patchesBytes, let createdBytes, let canUndo, let canRedo) = commandResp.payload else {
            return XCTFail("command-response must carry CommandResponse payload")
        }
        XCTAssertNotNil(changeId)
        XCTAssertTrue(canUndo)
        XCTAssertFalse(canRedo)
        XCTAssertEqual(try ArcaCborCodec.decodePatchListV1(patchesBytes), [])
        XCTAssertEqual(try ArcaHostCommandCodec.decodeCreatedIdentities(createdBytes).map(\.kind), [.rootText])

        let readReq = try XCTUnwrap(decodedById["read-request"])
        guard case .readRequest(.query(let queryBytes)) = readReq.payload else {
            return XCTFail("read-request must carry ReadRequest.query payload")
        }
        XCTAssertEqual(queryBytes, try ArcaReadCodec.encodeQuery(.rootTexts))

        let readResp = try XCTUnwrap(decodedById["read-response"])
        guard case .readResponse(_, let viewBytes, _, _, _) = readResp.payload else {
            return XCTFail("read-response must carry ReadResponse payload")
        }
        XCTAssertEqual(try ArcaReadCodec.decodeRootTexts(viewBytes).count, 1)

        let patchPush = try XCTUnwrap(decodedById["patch-push"])
        XCTAssertNil(patchPush.requestId)
        guard case .patchPush(let pushChangeIds, let pushStateHash, let pushPatches) = patchPush.payload else {
            return XCTFail("patch-push must carry PatchPush payload")
        }
        XCTAssertEqual(pushChangeIds.count, 1)
        XCTAssertEqual(try ArcaCborCodec.decodePatchListV1(pushPatches), [])

        // Factory builders round-trip cleanly.
        let builtFrames: [ArcaWireFrame] = [
            .commandExecute(
                sessionId: commandReq.sessionId,
                documentId: commandReq.documentId,
                scopeId: reqScope,
                requestId: 2,
                commandBytes: cmdBytes,
                undoable: true,
                undoGroup: "grp"
            ),
            .commandUndo(sessionId: commandReq.sessionId, documentId: commandReq.documentId, scopeId: reqScope, requestId: 3),
            .commandRedo(sessionId: commandReq.sessionId, documentId: commandReq.documentId, scopeId: reqScope, requestId: 4),
            .commandCloseUndoGroup(sessionId: commandReq.sessionId, documentId: commandReq.documentId, scopeId: reqScope, requestId: 5),
            .readQuery(sessionId: commandReq.sessionId, documentId: commandReq.documentId, scopeId: reqScope, requestId: 6, queryBytes: queryBytes),
            .readRegistryKeys(sessionId: commandReq.sessionId, documentId: commandReq.documentId, scopeId: reqScope, requestId: 7),
        ]
        for built in builtFrames {
            XCTAssertEqual(try ArcaWireFrame.decode(try built.encode()), built)
        }

        // Sealed document & successor frames (tags 21..=25) and CommandRequest.executeReapplyPlan ([4, ...]).
        let sealReq = try XCTUnwrap(decodedById["seal-request"])
        XCTAssertEqual(sealReq.frameType, .sealRequest)
        guard case .sealRequest(let succDoc, let succScope, _, _) = sealReq.payload,
              let sealReqScope = sealReq.scopeId,
              let sealReqId = sealReq.requestId else {
            return XCTFail("seal-request must carry SealRequest payload, scopeId, and requestId")
        }
        XCTAssertEqual(
            ArcaWireFrame.sealRequest(
                sessionId: sealReq.sessionId,
                documentId: sealReq.documentId,
                scopeId: sealReqScope,
                requestId: sealReqId,
                successorDocumentId: succDoc,
                successorScopeId: succScope
            ),
            sealReq
        )

        let lineageReq = try XCTUnwrap(decodedById["lineage-request"])
        XCTAssertEqual(lineageReq.frameType, .lineageRequest)
        guard case .lineageRequest = lineageReq.payload,
              let lineageReqScope = lineageReq.scopeId,
              let lineageReqId = lineageReq.requestId else {
            return XCTFail("lineage-request must carry LineageRequest payload, scopeId, and requestId")
        }
        XCTAssertEqual(
            ArcaWireFrame.lineageRequest(
                sessionId: lineageReq.sessionId,
                documentId: lineageReq.documentId,
                scopeId: lineageReqScope,
                requestId: lineageReqId
            ),
            lineageReq
        )

        let scopeLineageFrame = try XCTUnwrap(decodedById["scope-lineage"])
        XCTAssertEqual(scopeLineageFrame.frameType, .scopeLineage)
        guard case .scopeLineage(let predLink, let sealLink, _) = scopeLineageFrame.payload,
              let slScope = scopeLineageFrame.scopeId else {
            return XCTFail("scope-lineage must carry ScopeLineage payload and scopeId")
        }
        XCTAssertNotNil(predLink)
        XCTAssertNotNil(sealLink)
        XCTAssertEqual(
            ArcaWireFrame.scopeLineage(
                sessionId: scopeLineageFrame.sessionId,
                documentId: scopeLineageFrame.documentId,
                scopeId: slScope,
                requestId: scopeLineageFrame.requestId,
                predecessor: predLink,
                seal: sealLink
            ),
            scopeLineageFrame
        )

        let planReapplyReq = try XCTUnwrap(decodedById["plan-reapply-request"])
        XCTAssertEqual(planReapplyReq.frameType, .planReapplyRequest)
        guard case .planReapplyRequest(.changes(let reqChanges)) = planReapplyReq.payload,
              let prScope = planReapplyReq.scopeId,
              let prReqId = planReapplyReq.requestId else {
            return XCTFail("plan-reapply-request must carry PlanReapplyRequest.changes payload")
        }
        XCTAssertEqual(reqChanges.count, 1)
        XCTAssertEqual(
            ArcaWireFrame.planReapplyChanges(
                sessionId: planReapplyReq.sessionId,
                documentId: planReapplyReq.documentId,
                scopeId: prScope,
                requestId: prReqId,
                changes: reqChanges
            ),
            planReapplyReq
        )

        let planReapplyResp = try XCTUnwrap(decodedById["plan-reapply-response"])
        XCTAssertEqual(planReapplyResp.frameType, .planReapplyResponse)
        guard case .planReapplyResponse(let goldenPlanBytes) = planReapplyResp.payload,
              let prRespScope = planReapplyResp.scopeId,
              let prRespId = planReapplyResp.requestId else {
            return XCTFail("plan-reapply-response must carry PlanReapplyResponse payload")
        }
        let decodedGoldenPlan = try ArcaReapplyPlanCodec.decodePlan(goldenPlanBytes)
        XCTAssertEqual(decodedGoldenPlan.planFormatVersion, 1)
        XCTAssertEqual(decodedGoldenPlan.steps.count, 2)
        XCTAssertEqual(decodedGoldenPlan.skipped.count, 1)
        XCTAssertEqual(try ArcaReapplyPlanCodec.encodePlan(decodedGoldenPlan), goldenPlanBytes)
        XCTAssertEqual(
            ArcaWireFrame.planReapplyResponse(
                sessionId: planReapplyResp.sessionId,
                documentId: planReapplyResp.documentId,
                scopeId: prRespScope,
                requestId: prRespId,
                planBytes: goldenPlanBytes
            ),
            planReapplyResp
        )

        let execPlanFrame = ArcaWireFrame.commandExecuteReapplyPlan(
            sessionId: commandReq.sessionId,
            documentId: commandReq.documentId,
            scopeId: reqScope,
            requestId: 8,
            planBytes: goldenPlanBytes,
            undoable: true,
            undoGroup: "reapply-group"
        )
        XCTAssertEqual(try ArcaWireFrame.decode(try execPlanFrame.encode()), execPlanFrame)
        let planCmdFrame = ArcaWireFrame.planReapplyCommands(
            sessionId: commandReq.sessionId,
            documentId: commandReq.documentId,
            scopeId: reqScope,
            requestId: 9,
            commands: [cmdBytes]
        )
        XCTAssertEqual(try ArcaWireFrame.decode(try planCmdFrame.encode()), planCmdFrame)

        // Malformed ScopeLineage (unsorted heads) must fail on both encode and decode.
        let badPred = ArcaPredecessorLink(
            predecessorDocumentId: try ArcaId(repeatingNonZero: 0x0f),
            predecessorScopeId: try ArcaId(repeatingNonZero: 0x10),
            predecessorStateHash: hash1,
            predecessorHeads: [hash2, hash1]
        )
        let badLineageFrame = ArcaWireFrame.scopeLineage(
            sessionId: scopeLineageFrame.sessionId,
            documentId: scopeLineageFrame.documentId,
            scopeId: slScope,
            requestId: 1,
            predecessor: badPred,
            seal: nil
        )
        XCTAssertThrowsError(try badLineageFrame.encode()) { error in
            guard case ArcaError.invalidCbor = error else {
                return XCTFail("expected invalidCbor on unsorted ScopeLineage encode, got \(error)")
            }
        }

        // Empty changeIds in PatchPush must be rejected on both encode and decode.
        let emptyPushFrame = ArcaWireFrame(
            frameType: .patchPush,
            sessionId: patchPush.sessionId,
            documentId: patchPush.documentId,
            scopeId: patchPush.scopeId,
            requestId: nil,
            payload: .patchPush(changeIds: [], stateHash: pushStateHash, patches: pushPatches)
        )
        XCTAssertThrowsError(try emptyPushFrame.encode()) { error in
            guard case ArcaError.invalidCbor = error else {
                return XCTFail("expected invalidCbor on empty PatchPush encode, got \(error)")
            }
        }

        let rawEmptyPushBytes = ArcaCborCodec.encodeValue(.map([
            (.text("protocol_version"), .uint(UInt64(ArcaWireFrame.supportedProtocolVersion))),
            (.text("frame_type"), .uint(ArcaWireFrameType.patchPush.rawValue)),
            (.text("session_id"), .bytes(patchPush.sessionId.data)),
            (.text("document_id"), .bytes(patchPush.documentId.data)),
            (.text("scope_id"), patchPush.scopeId.map { .bytes($0.data) } ?? .null),
            (.text("request_id"), .null),
            (.text("payload"), .array([.array([]), .bytes(pushStateHash.data), .bytes(pushPatches)])),
            (.text("checksum"), .null),
        ]))
        XCTAssertThrowsError(try ArcaWireFrame.decode(rawEmptyPushBytes)) { error in
            guard case ArcaError.invalidCbor = error else {
                return XCTFail("expected invalidCbor on empty PatchPush decode, got \(error)")
            }
        }
    }

    #if os(macOS)
    func testThinClientReplaysHostDefinedBlockReadsAndIsolatedUndoRedoOverLiveRelay() async throws {
        let relay = try LiveRelayProcess.start(documentId: .zero, scopeId: .zero)
        defer { relay.stop() }

        let clientA = ArcaThinClient(documentId: .zero, scopeId: .zero)
        let clientB = ArcaThinClient(documentId: .zero, scopeId: .zero)

        let snapA = try await clientA.connect(url: relay.url)
        let snapB = try await clientB.connect(url: relay.url)
        let eventsB = await clientB.patchEvents()
        let collectorB = PatchCollector()
        let streamTaskB = Task {
            for await event in eventsB {
                await collectorB.append(event)
            }
        }
        defer { streamTaskB.cancel() }

        XCTAssertEqual(snapA.status, .connected)
        XCTAssertEqual(snapB.status, .connected)
        let actorA = try XCTUnwrap(snapA.actorId)
        let actorB = try XCTUnwrap(snapB.actorId)
        XCTAssertNotEqual(actorA, .zero)
        XCTAssertNotEqual(actorB, .zero)
        XCTAssertNotEqual(actorA, actorB)
        XCTAssertEqual(snapA.registryKeys.count, 24)
        XCTAssertEqual(snapB.registryKeys.count, 24)

        let goldensRoot = try Self.loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        let scenarios = try XCTUnwrap(goldensRoot["scenarios"] as? [[String: Any]])
        let scenario = try XCTUnwrap(scenarios.first { ($0["id"] as? String) == "host-defined-block" })
        func string(_ object: [String: Any], _ key: String) throws -> String {
            try XCTUnwrap(object[key] as? String, key)
        }
        func data(_ object: [String: Any], _ key: String) throws -> Data {
            try Self.hexData(try string(object, key))
        }

        let steps = try XCTUnwrap(scenario["steps"] as? [[String: Any]])
        let texts = try XCTUnwrap(scenario["texts"] as? [[String: Any]])
        let reads = try XCTUnwrap(scenario["reads"] as? [[String: Any]])
        XCTAssertEqual(steps.count, 7)
        XCTAssertEqual(reads.count, 10)

        let scenarioActor = try ArcaId(hex: try string(scenario, "actor_id_hex"))
        var idMap: [ArcaId: ArcaId] = [scenarioActor: actorA]

        for (index, step) in steps.enumerated() {
            let stepId = try string(step, "id")
            let cmdBytes = try Self.remapCborIds(try data(step, "host_command_cbor_hex"), idMap: idMap)
            let outcome = try await clientA.executeHostCommandBytes(cmdBytes, undoable: true)
            XCTAssertNotNil(outcome.changeId, stepId)
            let expectedCreated = try ArcaHostCommandCodec.decodeCreatedIdentities(
                try data(step, "created_identities_cbor_hex")
            )
            XCTAssertEqual(outcome.created.map(\.kind), expectedCreated.map(\.kind), stepId)
            for (expected, actual) in zip(expectedCreated, outcome.created) {
                idMap[expected.id] = actual.id
            }
            if index == 0 {
                let keysAfterStep1 = try await clientA.readRegistryKeys()
                XCTAssertEqual(keysAfterStep1.count, 25)
                XCTAssertEqual(
                    keysAfterStep1,
                    try ArcaHostCommandCodec.decodeRegistryKeys(try data(scenario, "registry_keys_cbor_hex"))
                )
            }
        }

        let snapAfterScenarioA = await clientA.snapshot()
        let convergedScenarioHash = try XCTUnwrap(snapAfterScenarioA.stateHash)

        // Verify all 10 recorded reads byte-for-byte on clientA, plus typed read helpers.
        for read in reads {
            let readId = try string(read, "id")
            let queryBytes = try Self.remapCborIds(try data(read, "query_cbor_hex"), idMap: idMap)
            let expectedViewBytes = try Self.remapCborIds(try data(read, "view_cbor_hex"), idMap: idMap)
            let readOutcome = try await clientA.readBytes(queryBytes)
            XCTAssertEqual(readOutcome.stateHash, convergedScenarioHash, readId)
            XCTAssertEqual(readOutcome.viewBytes, expectedViewBytes, readId)
        }

        let rootChildren = try await clientA.readChildren(.scopeRoot)
        XCTAssertEqual(rootChildren.count, 1)
        let cardId = try XCTUnwrap(rootChildren.first)
        let card = try await clientA.readComponent(cardId)
        XCTAssertEqual(card.componentId, cardId)
        XCTAssertEqual(card.definition.typeId, try string(scenario, "definition_type_id"))
        XCTAssertEqual(card.fields["status"], .value(.text("doing")))
        XCTAssertEqual(card.slots.map(\.slot), ["notes"])

        let titleTextId = try XCTUnwrap(idMap[try ArcaId(hex: try string(texts[0], "text_id_hex"))])
        let noteTextId = try XCTUnwrap(idMap[try ArcaId(hex: try string(texts[1], "text_id_hex"))])
        let titleView = try await clientA.readText(titleTextId)
        XCTAssertEqual(titleView.visible, "Ship the editor")
        XCTAssertEqual(
            titleView.marks,
            [ArcaMarkRangeView(key: "core.bold", range: ArcaScalarRange(start: 0, end: 4), value: .bool(true))]
        )
        let noteView = try await clientA.readText(noteTextId)
        XCTAssertEqual(noteView.visible, "First note")

        let commentIds = try await clientA.readCommentIds()
        XCTAssertEqual(commentIds.count, 1)
        let commentView = try await clientA.readComment(commentIds[0])
        XCTAssertEqual(commentView.status, .open)
        XCTAssertEqual(commentView.messages.first?.body, "check the scope")
        let rootTextsA = try await clientA.readRootTexts()
        XCTAssertEqual(rootTextsA, [])

        // Verify clientB received all 7 remote PatchPush events from eventsB and converged.
        let receivedEventsB = try await collectorB.waitForCount(7)
        let remoteEventsFromA = Array(receivedEventsB.prefix(7))
        XCTAssertEqual(remoteEventsFromA.count, 7)
        for event in remoteEventsFromA {
            XCTAssertEqual(event.source, .remote)
            XCTAssertEqual(event.originActorId, actorA)
            XCTAssertFalse(event.changeIds.isEmpty)
        }
        XCTAssertEqual(remoteEventsFromA.last?.stateHash, convergedScenarioHash)
        let snapAfterScenarioB = await clientB.snapshot()
        XCTAssertEqual(snapAfterScenarioB.stateHash, convergedScenarioHash)
        let childrenB = try await clientB.readChildren(.scopeRoot)
        let cardB = try await clientB.readComponent(cardId)
        let titleViewB = try await clientB.readText(titleTextId)
        let noteViewB = try await clientB.readText(noteTextId)
        let commentIdsB = try await clientB.readCommentIds()
        let commentViewB = try await clientB.readComment(commentIds[0])
        let rootTextsB = try await clientB.readRootTexts()
        XCTAssertEqual(childrenB, [cardId])
        XCTAssertEqual(cardB, card)
        XCTAssertEqual(titleViewB, titleView)
        XCTAssertEqual(noteViewB, noteView)
        XCTAssertEqual(commentIdsB, commentIds)
        XCTAssertEqual(commentViewB, commentView)
        XCTAssertEqual(rootTextsB, [])

        // Isolated per-session undo/redo with holds_foreign_content preservation.
        let keysB = try await clientB.readRegistryKeys()
        XCTAssertEqual(keysB.count, 25)
        let orderBeforePara = try await clientB.readChildren(.scopeRoot)
        let createParaOutcome = try await clientB.executeStep(
            try ArcaHostCommandCodec.createParagraphStep(keys: keysB),
            undoable: true,
            undoGroup: "b-create"
        )
        let paraId = try XCTUnwrap(createParaOutcome.created.first(where: { $0.kind == .component })?.id)
        let paraTextId = try XCTUnwrap(createParaOutcome.created.first(where: { $0.kind == .text })?.id)
        let neighbors = try ArcaHostCommandCodec.blockNeighbors(
            order: orderBeforePara,
            blockIndex: UInt64(orderBeforePara.count)
        )
        _ = try await clientB.executeStep(
            ArcaHostCommandCodec.attachToScopeRootStep(
                componentId: paraId,
                before: neighbors.before,
                after: neighbors.after
            ),
            undoable: true,
            undoGroup: "b-create"
        )
        _ = try await clientB.closeUndoGroup()

        _ = try await clientB.executeStep(
            .insertText(textId: paraTextId, scalarIndex: 0, text: "Beta"),
            undoable: true
        )
        _ = try await clientB.closeUndoGroup()

        _ = try await clientA.executeStep(
            .insertText(textId: paraTextId, scalarIndex: 4, text: " + Alpha"),
            undoable: true
        )
        let paraTextBeforeUndo = try await clientA.readText(paraTextId)
        XCTAssertEqual(paraTextBeforeUndo.visible, "Beta + Alpha")

        let undo1 = try await clientB.undo()
        XCTAssertNotNil(undo1.changeId)
        XCTAssertTrue(undo1.canRedo)
        let paraTextAfterUndo1B = try await clientB.readText(paraTextId)
        let paraTextAfterUndo1A = try await clientA.readText(paraTextId)
        XCTAssertEqual(paraTextAfterUndo1B.visible, " + Alpha")
        XCTAssertEqual(paraTextAfterUndo1A.visible, " + Alpha")

        let undo2 = try await clientB.undo()
        XCTAssertNil(undo2.changeId)
        let paraViewAfterUndo2 = try await clientB.readComponent(paraId)
        guard case .attached(target: .scopeRoot, _) = paraViewAfterUndo2.lifecycle else {
            return XCTFail("paragraph holding foreign content must remain attached, got \(paraViewAfterUndo2.lifecycle)")
        }
        let paraTextAfterUndo2B = try await clientB.readText(paraTextId)
        XCTAssertEqual(paraTextAfterUndo2B.visible, " + Alpha")

        let redo1 = try await clientB.redo()
        XCTAssertNotNil(redo1.changeId)
        XCTAssertTrue(redo1.canUndo)
        let paraTextAfterRedoB = try await clientB.readText(paraTextId)
        let paraTextAfterRedoA = try await clientA.readText(paraTextId)
        XCTAssertEqual(paraTextAfterRedoB.visible, "Beta + Alpha")
        XCTAssertEqual(paraTextAfterRedoA.visible, "Beta + Alpha")

        // Nack survival: out-of-bounds deleteText throws relayRejected(InvalidRange) while keeping session connected.
        do {
            _ = try await clientA.executeStep(
                .deleteText(textId: paraTextId, startScalar: 500, endScalar: 600),
                undoable: true
            )
            XCTFail("Expected out-of-bounds deleteText to throw ArcaError.relayRejected")
        } catch ArcaError.relayRejected(let nack) {
            XCTAssertEqual(nack.code, "InvalidRange")
        }
        let snapAfterNackA = await clientA.snapshot()
        XCTAssertEqual(snapAfterNackA.status, .connected)
        let rootTextsAfterNackA = try await clientA.readRootTexts()
        XCTAssertEqual(rootTextsAfterNackA, [])
        _ = try await clientA.executeStep(
            .insertText(textId: paraTextId, scalarIndex: 12, text: "!"),
            undoable: true
        )
        let paraTextAfterNackEditA = try await clientA.readText(paraTextId)
        XCTAssertEqual(paraTextAfterNackEditA.visible, "Beta + Alpha!")

        // Presence & ping over thin session.
        let presencePayload = Data("thin-cursor:13".utf8)
        try await clientA.publishPresence(presencePayload)
        try await clientA.ping()
        let presenceDeadline = Date().addingTimeInterval(5.0)
        while await clientB.snapshot().peerPresence[actorA] != presencePayload && Date() < presenceDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        let snapWithPresenceB = await clientB.snapshot()
        XCTAssertEqual(snapWithPresenceB.peerPresence[actorA], presencePayload)

        // Disconnect rejection: suspend relay so an in-flight CheckedContinuation is parked on clientA,
        // then disconnect clientA and verify the in-flight call throws ArcaError.disconnected.
        relay.suspendProcess()
        let inFlightTask = Task {
            try await clientA.readRootTexts()
        }
        try await Task.sleep(nanoseconds: 30_000_000)
        await clientA.disconnect()
        do {
            _ = try await inFlightTask.value
            XCTFail("Expected in-flight readRootTexts to throw ArcaError.disconnected on disconnect")
        } catch ArcaError.disconnected {
            // Expected deterministic continuation rejection.
        }
        let snapDisconnectedA = await clientA.snapshot()
        XCTAssertEqual(snapDisconnectedA.status, .disconnected)
        relay.resumeProcess()

        await clientB.disconnect()
        let snapDisconnectedB = await clientB.snapshot()
        XCTAssertEqual(snapDisconnectedB.status, .disconnected)
        XCTAssertTrue(
            snapDisconnectedB.peerPresence.isEmpty,
            "disconnect() must clear stale peerPresence"
        )
    }

    func testThinClientSlowConsumerTerminalNackPreservesFailedAndRecoversOnReconnect() async throws {
        let root = try Self.loadJSONObject("tests/conformance/vectors/contract-goldens.json")
        let frames = try XCTUnwrap(root["frames"] as? [[String: Any]])
        let serverOpenGolden = try XCTUnwrap(frames.first { ($0["id"] as? String) == "server-open" })
        let serverOpenFrame = try ArcaWireFrame.decode(
            try Self.hexData(try XCTUnwrap(serverOpenGolden["canonical_cbor_hex"] as? String))
        )
        guard case .serverOpen(let maxFrameBytes, let presence, let initialStateHash, let registryKeysBytes) = serverOpenFrame.payload else {
            return XCTFail("server-open golden must carry ServerOpen payload")
        }

        let assignedActor = try ArcaId(repeatingNonZero: 0x29)
        let scriptedServer = try await LocalScriptedWebSocketServer.start { conn in
            let openData = try await conn.receiveBinary()
            let openFrame = try ArcaWireFrame.decode(openData)
            XCTAssertEqual(openFrame.frameType, .clientOpen)
            let reply = ArcaWireFrame(
                frameType: .serverOpen,
                sessionId: assignedActor,
                documentId: .zero,
                scopeId: .zero,
                requestId: openFrame.requestId,
                payload: .serverOpen(
                    maxFrameBytes: maxFrameBytes,
                    presence: presence,
                    stateHash: initialStateHash,
                    registryKeys: registryKeysBytes
                )
            )
            try await conn.sendBinary(try reply.encode())

            let slowNack = try ArcaWireNack(code: "SlowConsumer", diagnostic: "outbound queue full")
            let nackFrame = ArcaWireFrame(
                frameType: .nack,
                sessionId: assignedActor,
                documentId: .zero,
                scopeId: .zero,
                requestId: nil,
                payload: .nack(slowNack)
            )
            let closeFrame = ArcaWireFrame.close(
                sessionId: assignedActor,
                documentId: .zero,
                scopeId: .zero
            )
            try await conn.sendBinary(try nackFrame.encode())
            try await conn.sendBinary(try closeFrame.encode())
            await conn.close()
        }
        defer { scriptedServer.stop() }

        let thinClient = ArcaThinClient(documentId: .zero, scopeId: .zero)
        let initialSnap = try await thinClient.connect(url: scriptedServer.url)
        XCTAssertEqual(initialSnap.status, .connected)
        try await scriptedServer.waitUntilDone()

        let failDeadline = Date().addingTimeInterval(5.0)
        while await thinClient.snapshot().status == .connected && Date() < failDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        // Give any trailing Close / EOF callbacks a brief turn to verify .failed is preserved.
        try await Task.sleep(nanoseconds: 30_000_000)
        let failedSnap = await thinClient.snapshot()
        XCTAssertEqual(
            failedSnap.status,
            .failed("SlowConsumer: outbound queue full"),
            "Trailing Close or socket EOF must not overwrite SlowConsumer .failed status"
        )

        // Reconnect the same ArcaThinClient to a live arcanine-relay room and verify full recovery.
        let liveRelay = try LiveRelayProcess.start(documentId: .zero, scopeId: .zero)
        defer { liveRelay.stop() }

        let peerClient = ArcaThinClient(documentId: .zero, scopeId: .zero)
        _ = try await peerClient.connect(url: liveRelay.url)
        let created = try await peerClient.executeStep(.createRootText, undoable: true)
        let rootTextId = try XCTUnwrap(created.created.first(where: { $0.kind == .rootText })?.id)
        let inserted = try await peerClient.executeStep(
            .insertText(textId: rootTextId, scalarIndex: 0, text: "Recovered after SlowConsumer"),
            undoable: true
        )

        let recoveredSnap = try await thinClient.connect(url: liveRelay.url)
        XCTAssertEqual(recoveredSnap.status, .connected)
        XCTAssertEqual(recoveredSnap.stateHash, inserted.stateHash)
        let recoveredText = try await thinClient.readText(rootTextId)
        XCTAssertEqual(recoveredText.visible, "Recovered after SlowConsumer")

        await thinClient.disconnect()
        await peerClient.disconnect()
    }
    #endif

    func testComputeChangeIdAndSnapshotCoverageMatchGoldensWithoutFFI() throws {
        let binaryGoldens = try Self.loadJSONObject("tests/conformance/vectors/binary-v1-goldens.json")
        let changes = try XCTUnwrap(binaryGoldens["changes"] as? [[String: Any]])
        let firstChange = try XCTUnwrap(changes.first)
        let firstChangeHex = try XCTUnwrap(firstChange["canonical_cbor_hex"] as? String)
        let expectedFirstIdHex = try XCTUnwrap(firstChange["change_id"] as? String)
        let computedFirst = ArcaWireFrame.computeChangeId(try Self.hexData(firstChangeHex))
        XCTAssertEqual(computedFirst.hex, expectedFirstIdHex)

        let hostGoldens = try Self.loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        let scenarios = try XCTUnwrap(hostGoldens["scenarios"] as? [[String: Any]])
        let scenario = try XCTUnwrap(scenarios.first { ($0["id"] as? String) == "host-defined-block" })
        let actorIdHex = try XCTUnwrap(scenario["actor_id_hex"] as? String)
        let steps = try XCTUnwrap(scenario["steps"] as? [[String: Any]])
        let snapshotHex = try XCTUnwrap(scenario["snapshot_blob_hex"] as? String)

        let coverage = try ArcaHostCommandCodec.snapshotCoverage(ofSnapshot: try Self.hexData(snapshotHex))
        XCTAssertEqual(coverage.actorClock.count, steps.count)
        XCTAssertTrue(coverage.quarantined.isEmpty)

        for (idx, step) in steps.enumerated() {
            let changeHex = try XCTUnwrap(step["outbound_change_cbor_hex"] as? String)
            let changeId = ArcaWireFrame.computeChangeId(try Self.hexData(changeHex))
            let clockKey = "\(actorIdHex):\(idx + 1)"
            XCTAssertEqual(coverage.actorClock[clockKey], changeId, "mismatch at \(clockKey)")
        }

        let blockGoldens = try Self.loadJSONObject("tests/conformance/vectors/block-kernel-v4-goldens.json")
        let blockCases = try XCTUnwrap(blockGoldens["cases"] as? [[String: Any]])
        let populatedConflict = try XCTUnwrap(
            blockCases.first { ($0["id"] as? String) == "populated-conflict-v4" }
        )
        let conflictBlobData = try Self.hexData(
            try XCTUnwrap(populatedConflict["snapshot_blob_hex"] as? String)
        )
        let conflictCoverage = try ArcaHostCommandCodec.snapshotCoverage(ofSnapshot: conflictBlobData)
        XCTAssertEqual(conflictCoverage.actorClock.count, 3)
        XCTAssertTrue(conflictCoverage.quarantined.isEmpty)
        XCTAssertEqual(
            conflictCoverage.actorClock["\(String(repeating: "01", count: 16)):1"]?.hex,
            "8f80e125efe54c81c981527f585b43e2eba84a648db1dfdea6f99ff281c18f99"
        )
        XCTAssertEqual(
            conflictCoverage.actorClock["\(String(repeating: "02", count: 16)):1"]?.hex,
            "748cf2d63fe126796a2bdc364ba5aa74d606862696af9d072ee7a63159f7def0"
        )
        XCTAssertEqual(
            conflictCoverage.actorClock["\(String(repeating: "ff", count: 16)):1"]?.hex,
            "9d80c0eadfd3244b3214ae45bfcd774ea3365054583ebafc4573e49e2328ff51"
        )

        let placedHierarchy = try XCTUnwrap(
            blockCases.first { ($0["id"] as? String) == "placed-hierarchy-and-lifecycle-v4" }
        )
        let placedBlobData = try Self.hexData(
            try XCTUnwrap(placedHierarchy["snapshot_blob_hex"] as? String)
        )
        let placedCoverage = try ArcaHostCommandCodec.snapshotCoverage(ofSnapshot: placedBlobData)
        XCTAssertEqual(placedCoverage.actorClock.count, 3)
        XCTAssertEqual(
            placedCoverage.actorClock["\(String(repeating: "01", count: 16)):1"]?.hex,
            "bf24271ae78a3a9be2257105d3e4079d39993f084d52f7890211ee2fe06166fa"
        )
        XCTAssertEqual(
            placedCoverage.actorClock["\(String(repeating: "01", count: 16)):2"]?.hex,
            "fe0fa0d536ad616e0733eb1972eff196d1c1f7447c00cf6d374d23de36f25702"
        )
        XCTAssertEqual(
            placedCoverage.actorClock["\(String(repeating: "02", count: 16)):1"]?.hex,
            "3ddb8ca85b3c224d56f2b91fbd9a13a385af1f98854c8fa85615ac95a4088ab6"
        )

        guard case .map(let baseEntries) = try ArcaCborCodec.decodeRoot(conflictBlobData) else {
            XCTFail("expected snapshot blob map")
            return
        }
        func withActorClock(_ actorClock: ArcaCborCodec.Value) -> Data {
            ArcaCborCodec.encodeValue(
                .map(
                    baseEntries.map { key, val in
                        if case .text("actor_clock") = key {
                            return (key, actorClock)
                        }
                        return (key, val)
                    }
                )
            )
        }

        let actor1: ArcaCborCodec.Value = .bytes(Data(repeating: 0x01, count: 16))
        let actor2: ArcaCborCodec.Value = .bytes(Data(repeating: 0x02, count: 16))
        let cid1 = Data(repeating: 0xa1, count: 32)
        let cid2 = Data(repeating: 0xa2, count: 32)
        let cid3 = Data(repeating: 0xa3, count: 32)
        let cid12 = cid1 + cid2
        let cid23 = cid2 + cid3

        // Non-contiguous multi-span stream ([1..1], [3..4]) succeeds.
        let gappedCoverage = try ArcaHostCommandCodec.snapshotCoverage(
            ofSnapshot: withActorClock(
                .array([
                    .array([
                        actor1,
                        .array([
                            .array([.uint(1), .bytes(cid1)]),
                            .array([.uint(3), .bytes(cid23)]),
                        ]),
                        .array([]),
                    ]),
                ])
            )
        )
        XCTAssertEqual(gappedCoverage.actorClock.count, 3)
        XCTAssertEqual(
            gappedCoverage.actorClock["\(String(repeating: "01", count: 16)):1"]?.hex,
            String(repeating: "a1", count: 32)
        )
        XCTAssertEqual(
            gappedCoverage.actorClock["\(String(repeating: "01", count: 16)):3"]?.hex,
            String(repeating: "a2", count: 32)
        )
        XCTAssertEqual(
            gappedCoverage.actorClock["\(String(repeating: "01", count: 16)):4"]?.hex,
            String(repeating: "a3", count: 32)
        )

        // Negative rejections:
        // 1. Empty spans []
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(.array([.array([actor1, .array([]), .array([])])]))
            )
        )
        // 2. change_ids byte length 31 and 0
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(Data(repeating: 0xbb, count: 31))])]),
                            .array([]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(Data())])]),
                            .array([]),
                        ]),
                    ])
                )
            )
        )
        // 3. Adjacent non-coalesced spans [[1, c1], [2, c2]]
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([
                            actor1,
                            .array([
                                .array([.uint(1), .bytes(cid1)]),
                                .array([.uint(2), .bytes(cid2)]),
                            ]),
                            .array([]),
                        ]),
                    ])
                )
            )
        )
        // 4. Unsorted actors and duplicate stream actors
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([actor2, .array([.array([.uint(1), .bytes(cid2)])]), .array([])]),
                        .array([actor1, .array([.array([.uint(1), .bytes(cid1)])]), .array([])]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([actor1, .array([.array([.uint(1), .bytes(cid1)])]), .array([])]),
                        .array([actor1, .array([.array([.uint(3), .bytes(cid2)])]), .array([])]),
                    ])
                )
            )
        )
        // 5. Overlapping spans / duplicate sequence and start_seq == 0
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([
                            actor1,
                            .array([
                                .array([.uint(1), .bytes(cid12)]),
                                .array([.uint(2), .bytes(cid3)]),
                            ]),
                            .array([]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([actor1, .array([.array([.uint(0), .bytes(cid1)])]), .array([])]),
                    ])
                )
            )
        )
        // 6. Malformed dep_overrides (seq == 0, non-bool include_prev, 31-byte extra_dep)
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([.array([.uint(0), .bool(false), .array([])])]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([.array([.uint(1), .uint(0), .array([])])]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: withActorClock(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([
                                .array([
                                    .uint(1),
                                    .bool(false),
                                    .array([.bytes(Data(repeating: 0xcc, count: 31))]),
                                ]),
                            ]),
                        ]),
                    ])
                )
            )
        )

        func withActorClockAndQuarantined(
            _ actorClock: ArcaCborCodec.Value,
            quarantined: [Data]? = nil
        ) throws -> Data {
            var replacedStateData: Data?
            if let quarantined {
                let rawStatePair = try XCTUnwrap(
                    baseEntries.first { key, _ in
                        if case .text("canonical_state") = key { return true }
                        return false
                    }
                )
                guard case .bytes(let rawStateBytes) = rawStatePair.1,
                      case .map(let stateEntries) = try ArcaCborCodec.decodeRoot(rawStateBytes)
                else {
                    XCTFail("expected canonical_state map")
                    return Data()
                }
                replacedStateData = ArcaCborCodec.encodeValue(
                    .map(
                        stateEntries.map { sk, sv in
                            if case .text("quarantined") = sk {
                                return (sk, .array(quarantined.map { .bytes($0) }))
                            }
                            return (sk, sv)
                        }
                    )
                )
            }
            return ArcaCborCodec.encodeValue(
                .map(
                    baseEntries.map { key, val in
                        if case .text("actor_clock") = key {
                            return (key, actorClock)
                        }
                        if let replacedStateData, case .text("canonical_state") = key {
                            return (key, .bytes(replacedStateData))
                        }
                        return (key, val)
                    }
                )
            )
        }

        // UInt64.max single-change span succeeds, UInt64.max + 2-change span throws.
        let u64MaxCoverage = try ArcaHostCommandCodec.snapshotCoverage(
            ofSnapshot: try withActorClockAndQuarantined(
                .array([
                    .array([
                        actor1,
                        .array([.array([.uint(UInt64.max), .bytes(cid1)])]),
                        .array([]),
                    ]),
                ])
            )
        )
        XCTAssertEqual(
            u64MaxCoverage.actorClock["\(String(repeating: "01", count: 16)):\(UInt64.max)"]?.hex,
            String(repeating: "a1", count: 32)
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(UInt64.max), .bytes(cid12)])]),
                            .array([]),
                        ]),
                    ])
                )
            )
        )

        // M2-1: Duplicate ChangeId within a span, across spans, and across actors.
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1 + cid1)])]),
                            .array([]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([
                                .array([.uint(1), .bytes(cid1)]),
                                .array([.uint(3), .bytes(cid1)]),
                            ]),
                            .array([]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([actor1, .array([.array([.uint(1), .bytes(cid1)])]), .array([])]),
                        .array([actor2, .array([.array([.uint(1), .bytes(cid1)])]), .array([])]),
                    ])
                )
            )
        )

        // M2-2: dep_overrides seq outside stream spans.
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([
                                .array([.uint(1), .bytes(cid1)]),
                                .array([.uint(3), .bytes(cid2)]),
                            ]),
                            .array([
                                .array([.uint(2), .bool(false), .array([.bytes(cid3)])]),
                            ]),
                        ]),
                    ])
                )
            )
        )

        // M2-3: > 256 direct dependencies (257 extra_deps, or 256 extra_deps + include_prev = true).
        let deps256: [ArcaCborCodec.Value] = (0..<256).map { idx in
            var buf = Data(repeating: 0, count: 32)
            buf[0] = 0x10
            buf[30] = UInt8((idx >> 8) & 0xff)
            buf[31] = UInt8(idx & 0xff)
            return .bytes(buf)
        }
        var dep257Last = Data(repeating: 0, count: 32)
        dep257Last[0] = 0x11
        let deps257 = deps256 + [.bytes(dep257Last)]
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([.array([.uint(1), .bool(false), .array(deps257)])]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid12)])]),
                            .array([.array([.uint(2), .bool(true), .array(deps256)])]),
                        ]),
                    ])
                )
            )
        )

        // M2-4: Unsorted or duplicate extra_deps.
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([
                                .array([
                                    .uint(1),
                                    .bool(false),
                                    .array([.bytes(cid3), .bytes(cid2)]),
                                ]),
                            ]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([
                                .array([
                                    .uint(1),
                                    .bool(false),
                                    .array([.bytes(cid2), .bytes(cid2)]),
                                ]),
                            ]),
                        ]),
                    ])
                )
            )
        )

        // M2-5: include_prev = true at span start (seq 1, and seq 3 starting a gapped span).
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([.array([.uint(1), .bool(true), .array([.bytes(cid2)])])]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([
                                .array([.uint(1), .bytes(cid1)]),
                                .array([.uint(3), .bytes(cid2)]),
                            ]),
                            .array([.array([.uint(3), .bool(true), .array([.bytes(cid1)])])]),
                        ]),
                    ])
                )
            )
        )

        // M2-6: Redundant default overrides ([1, false, []] at span start and [2, true, []] in span).
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([.array([.uint(1), .bool(false), .array([])])]),
                        ]),
                    ])
                )
            )
        )
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid12)])]),
                            .array([.array([.uint(2), .bool(true), .array([])])]),
                        ]),
                    ])
                )
            )
        )

        // M2-7: prev_in_span inside extra_deps (with include_prev true or false).
        for includePrev in [true, false] {
            XCTAssertThrowsError(
                try ArcaHostCommandCodec.snapshotCoverage(
                    ofSnapshot: try withActorClockAndQuarantined(
                        .array([
                            .array([
                                actor1,
                                .array([.array([.uint(1), .bytes(cid12)])]),
                                .array([
                                    .array([.uint(2), .bool(includePrev), .array([.bytes(cid1)])]),
                                ]),
                            ]),
                        ])
                    )
                )
            )
        }

        // M2-8: quarantine_overlap (ChangeId in both actorClock and canonical_state.quarantined).
        XCTAssertThrowsError(
            try ArcaHostCommandCodec.snapshotCoverage(
                ofSnapshot: try withActorClockAndQuarantined(
                    .array([
                        .array([
                            actor1,
                            .array([.array([.uint(1), .bytes(cid1)])]),
                            .array([]),
                        ]),
                    ]),
                    quarantined: [cid1]
                )
            )
        )
    }

    #if os(macOS)
    @MainActor
    func testObservableThinDocumentStoreCollaboratesAcrossMultiRoomRelayWithoutFFI() async throws {
        let relay = try LiveRelayProcess.startMultiRoom(maxRooms: 8)
        defer { relay.stop() }

        let doc1 = try ArcaId(repeatingNonZero: 0x11)
        let scope1 = try ArcaId(repeatingNonZero: 0x12)
        let doc2 = try ArcaId(repeatingNonZero: 0x21)
        let scope2 = try ArcaId(repeatingNonZero: 0x22)

        let clientA = ArcaThinClient(documentId: doc1, scopeId: scope1)
        let storeA = ArcaThinDocumentStore(client: clientA)
        let storeB = ArcaThinDocumentStore(documentId: doc1, scopeId: scope1)
        let storeC = ArcaThinDocumentStore(documentId: doc2, scopeId: scope2)

        XCTAssertEqual(storeA.documentId, doc1)
        XCTAssertEqual(storeA.scopeId, scope1)
        XCTAssertEqual(storeC.documentId, doc2)
        XCTAssertEqual(storeC.scopeId, scope2)
        XCTAssertEqual(storeA.status, .disconnected)

        let snapshotCollectorA = SnapshotCollector()
        let snapshotStreamA = await clientA.snapshotEvents()
        let snapshotCollectorTask = Task {
            for await snap in snapshotStreamA {
                await snapshotCollectorA.append(snap)
            }
        }
        defer { snapshotCollectorTask.cancel() }

        let snapA = try await storeA.connect(url: relay.url)
        let snapB = try await storeB.connect(url: relay.url)
        let snapC = try await storeC.connect(url: relay.url)

        XCTAssertEqual(snapA.status, .connected)
        XCTAssertEqual(snapB.status, .connected)
        XCTAssertEqual(snapC.status, .connected)
        XCTAssertEqual(storeA.status, .connected)
        XCTAssertEqual(storeB.status, .connected)
        XCTAssertEqual(storeC.status, .connected)
        XCTAssertNotNil(storeA.actorId)
        XCTAssertNotNil(storeB.actorId)
        XCTAssertNotEqual(storeA.actorId, storeB.actorId)
        XCTAssertEqual(storeA.registryKeys.count, 24)
        XCTAssertEqual(storeB.registryKeys.count, 24)
        XCTAssertFalse(storeA.canUndo)
        XCTAssertFalse(storeA.canRedo)
        XCTAssertFalse(storeB.canUndo)
        XCTAssertFalse(storeB.canRedo)

        final class ObservationFlag: @unchecked Sendable {
            var didChange = false
        }
        let observedFlagA = ObservationFlag()
        withObservationTracking {
            _ = storeA.rootChildren
        } onChange: {
            observedFlagA.didChange = true
        }

        // 1. Heading + Paragraph on storeA with immediate synchronous @Observable cache reads.
        let (headingId, headingTextId) = try await storeA.appendHeading(level: 2, text: "Irrumpe Mac")
        XCTAssertTrue(observedFlagA.didChange)
        XCTAssertEqual(storeA.rootChildren, [headingId])
        XCTAssertEqual(storeA.children(of: .scopeRoot), [headingId])
        XCTAssertEqual(storeA.visibleText(of: headingId), "Irrumpe Mac")
        XCTAssertEqual(storeA.text(headingTextId)?.visible, "Irrumpe Mac")
        XCTAssertEqual(storeA.component(headingId)?.definition.typeId, "core.heading")
        XCTAssertEqual(storeA.component(headingId)?.fields["level"], .value(.int(2)))
        XCTAssertTrue(storeA.canUndo)
        XCTAssertFalse(storeA.canRedo)

        let (paraId, paraTextId) = try await storeA.appendParagraph(text: "Hello SwiftUI")
        XCTAssertEqual(storeA.rootChildren, [headingId, paraId])
        XCTAssertEqual(storeA.visibleText(of: paraId), "Hello SwiftUI")

        // 2. Apply core.bold mark + insert core.mention inline atom on paragraph text.
        let mentionValue = ArcaHostCommandCodec.mentionValue(ref: "user:ada", label: "Ada")
        _ = try await storeA.executeTransaction([
            .setMark(
                textId: paraTextId,
                startScalar: 0,
                endScalar: 5,
                key: "core.bold",
                value: .bool(true),
                boundary: .fixed
            ),
            .insertInline(
                textId: paraTextId,
                scalarIndex: 13,
                kind: .mention,
                value: mentionValue
            ),
        ])
        let paraTextViewA = try XCTUnwrap(storeA.text(paraTextId))
        XCTAssertEqual(paraTextViewA.visible, "Hello SwiftUI\u{FFFC}")
        XCTAssertEqual(storeA.visibleText(of: paraId), "Hello SwiftUI\u{FFFC}")
        XCTAssertEqual(
            paraTextViewA.marks,
            [ArcaMarkRangeView(key: "core.bold", range: ArcaScalarRange(start: 0, end: 5), value: .bool(true))]
        )
        XCTAssertEqual(
            paraTextViewA.inlines,
            [ArcaInlineView(index: 13, kind: "core.mention", value: mentionValue)]
        )

        // 3. Create core.callout@1 attached at scopeRoot with a nested paragraph in slot "content".
        let calloutDef = try storeA.resolveDefinition(typeId: "core.callout", schemaVersion: 1)
        let createCallout = try await storeA.executeStep(
            .createComponent(
                definition: calloutDef,
                initialFields: [("variant", .text("info"))],
                references: []
            ),
            undoable: true,
            undoGroup: "callout-create"
        )
        let calloutId = try XCTUnwrap(createCallout.created.first(where: { $0.kind == .component })?.id)
        _ = try await storeA.executeStep(
            .place(
                kind: .attach,
                componentId: calloutId,
                target: .scopeRoot,
                before: .component(paraId),
                after: .end
            ),
            undoable: true,
            undoGroup: "callout-create"
        )
        _ = try await storeA.closeUndoGroup()

        let calloutSlot: ArcaPlacementTarget = .slot(parent: calloutId, slot: "content")
        let (nestedParaId, nestedTextId) = try await storeA.appendParagraph(
            text: "Nested callout note",
            to: calloutSlot
        )
        XCTAssertEqual(storeA.rootChildren, [headingId, paraId, calloutId])
        XCTAssertEqual(storeA.children(of: calloutSlot), [nestedParaId])
        XCTAssertEqual(storeA.visibleText(of: nestedParaId), "Nested callout note")
        XCTAssertEqual(storeA.text(nestedTextId)?.visible, "Nested callout note")

        // 4. Create a comment thread anchored on paraTextId.
        let createComment = try await storeA.executeStep(
            .createComment(
                textId: paraTextId,
                startScalar: 0,
                endScalar: 5,
                body: "Verify thin SwiftUI store",
                createdBy: "pancho",
                quotedContext: "Hello"
            )
        )
        let commentId = try XCTUnwrap(createComment.created.first(where: { $0.kind == .comment })?.id)
        XCTAssertEqual(storeA.commentIds, [commentId])
        let commentViewA = try XCTUnwrap(storeA.comment(commentId))
        XCTAssertEqual(commentViewA.status, .open)
        XCTAssertEqual(commentViewA.messages.first?.body, "Verify thin SwiftUI store")
        XCTAssertTrue(storeA.canUndo)
        XCTAssertFalse(storeA.canRedo)
        XCTAssertNil(storeA.lastError)

        // 5. Verify storeB automatically converges via PatchPush background observation while canUndo stays false.
        let expectedAuthoredHash = try XCTUnwrap(storeA.stateHash)
        try await waitUntil(description: "storeB authored convergence") {
            storeB.stateHash == expectedAuthoredHash
                && storeB.rootChildren == [headingId, paraId, calloutId]
                && storeB.children(of: calloutSlot) == [nestedParaId]
                && storeB.visibleText(of: nestedParaId) == "Nested callout note"
                && storeB.comment(commentId) != nil
        }
        XCTAssertEqual(storeB.stateHash, storeA.stateHash)
        XCTAssertEqual(storeB.rootChildren, storeA.rootChildren)
        XCTAssertEqual(storeB.children(of: calloutSlot), [nestedParaId])
        XCTAssertEqual(storeB.visibleText(of: headingId), "Irrumpe Mac")
        XCTAssertEqual(storeB.visibleText(of: paraId), "Hello SwiftUI\u{FFFC}")
        XCTAssertEqual(storeB.visibleText(of: nestedParaId), "Nested callout note")
        XCTAssertEqual(storeB.text(paraTextId)?.marks, paraTextViewA.marks)
        XCTAssertEqual(storeB.text(paraTextId)?.inlines, paraTextViewA.inlines)
        XCTAssertEqual(storeB.commentIds, [commentId])
        XCTAssertEqual(storeB.comment(commentId), commentViewA)
        XCTAssertFalse(storeB.canUndo)
        XCTAssertFalse(storeB.canRedo)
        XCTAssertNil(storeB.lastError)

        // 6. Verify storeC on (doc2, scope2) is completely isolated.
        XCTAssertTrue(storeC.rootChildren.isEmpty)
        XCTAssertTrue(storeC.commentIds.isEmpty)
        let (doc2ParaId, _) = try await storeC.appendParagraph(text: "Room two isolated paragraph")
        XCTAssertEqual(storeC.rootChildren, [doc2ParaId])
        XCTAssertEqual(storeC.visibleText(of: doc2ParaId), "Room two isolated paragraph")
        XCTAssertEqual(storeA.rootChildren, [headingId, paraId, calloutId])
        XCTAssertEqual(storeB.rootChildren, [headingId, paraId, calloutId])
        XCTAssertNil(storeA.component(doc2ParaId))
        XCTAssertNil(storeB.component(doc2ParaId))

        // 7. storeA calls undo() twice then redo() once; verify reactive convergence at every step.
        let undo1 = try await storeA.undo()
        XCTAssertNotNil(undo1.changeId)
        XCTAssertEqual(storeA.children(of: calloutSlot), [])
        XCTAssertEqual(storeA.rootChildren, [headingId, paraId, calloutId])
        XCTAssertTrue(storeA.canUndo)
        XCTAssertTrue(storeA.canRedo)

        let hashAfterUndo1 = try XCTUnwrap(storeA.stateHash)
        try await waitUntil(description: "storeB undo 1 convergence") {
            storeB.stateHash == hashAfterUndo1 && storeB.children(of: calloutSlot).isEmpty
        }
        XCTAssertEqual(storeB.stateHash, storeA.stateHash)
        XCTAssertEqual(storeB.children(of: calloutSlot), [])
        XCTAssertEqual(storeB.rootChildren, [headingId, paraId, calloutId])
        XCTAssertFalse(storeB.canUndo)
        XCTAssertFalse(storeB.canRedo)

        let undo2 = try await storeA.undo()
        XCTAssertNotNil(undo2.changeId)
        XCTAssertEqual(storeA.rootChildren, [headingId, paraId])
        XCTAssertTrue(storeA.canUndo)
        XCTAssertTrue(storeA.canRedo)

        let hashAfterUndo2 = try XCTUnwrap(storeA.stateHash)
        try await waitUntil(description: "storeB undo 2 convergence") {
            storeB.stateHash == hashAfterUndo2 && storeB.rootChildren == [headingId, paraId]
        }
        XCTAssertEqual(storeB.stateHash, storeA.stateHash)
        XCTAssertEqual(storeB.rootChildren, [headingId, paraId])

        let redo1 = try await storeA.redo()
        XCTAssertNotNil(redo1.changeId)
        XCTAssertEqual(storeA.rootChildren, [headingId, paraId, calloutId])
        XCTAssertTrue(storeA.canUndo)
        XCTAssertTrue(storeA.canRedo)

        let hashAfterRedo1 = try XCTUnwrap(storeA.stateHash)
        try await waitUntil(description: "storeB redo 1 convergence") {
            storeB.stateHash == hashAfterRedo1 && storeB.rootChildren == [headingId, paraId, calloutId]
        }
        XCTAssertEqual(storeB.stateHash, storeA.stateHash)
        XCTAssertEqual(storeB.rootChildren, [headingId, paraId, calloutId])

        // 8. Verify snapshotEvents() yields .disconnected on disconnect() and zero `try?` in Sources/Arca9Client.
        let countBeforeDisconnect = await snapshotCollectorA.all().count
        await storeA.disconnect()
        await storeB.disconnect()
        await storeC.disconnect()

        XCTAssertEqual(storeA.status, .disconnected)
        XCTAssertNil(storeA.actorId)
        XCTAssertFalse(storeA.canUndo)
        XCTAssertFalse(storeA.canRedo)

        let collectedSnapshots = try await snapshotCollectorA.waitForStatus(
            .disconnected,
            afterCount: countBeforeDisconnect + 1
        )
        XCTAssertTrue(collectedSnapshots.contains { $0.status == .connected })
        XCTAssertEqual(collectedSnapshots.last?.status, .disconnected)

        let clientSourcesDir = Self.repoRootURL()
            .appendingPathComponent("connectors/swiftui/Sources/Arca9Client")
        let sourceFiles = try FileManager.default.contentsOfDirectory(
            at: clientSourcesDir,
            includingPropertiesForKeys: nil
        ).filter { $0.pathExtension == "swift" }
        XCTAssertFalse(sourceFiles.isEmpty)
        for fileURL in sourceFiles {
            let contents = try String(contentsOf: fileURL, encoding: .utf8)
            XCTAssertFalse(
                contents.contains("try?"),
                "\(fileURL.lastPathComponent) must contain zero `try?` expressions"
            )
        }
    }

    @MainActor
    func testPreConnectedClientInitAndConcurrentRefreshSerialization() async throws {
        let relay = try LiveRelayProcess.startMultiRoom(maxRooms: 8)
        defer { relay.stop() }

        let doc1 = try ArcaId(repeatingNonZero: 0x31)
        let scope1 = try ArcaId(repeatingNonZero: 0x32)

        // 1. Pre-connect rawClientA before constructing ArcaThinDocumentStore(client:) without storeA.connect.
        let rawClientA = ArcaThinClient(documentId: doc1, scopeId: scope1)
        let rawSnapA = try await rawClientA.connect(url: relay.url)
        XCTAssertEqual(rawSnapA.status, .connected)

        let storeA = ArcaThinDocumentStore(client: rawClientA)
        try await storeA.refreshTree()

        XCTAssertEqual(storeA.status, .connected)
        XCTAssertEqual(storeA.actorId, rawSnapA.actorId)
        XCTAssertNotNil(storeA.actorId)
        XCTAssertFalse(storeA.registryKeys.isEmpty)
        XCTAssertEqual(storeA.registryKeys.count, 24)
        XCTAssertNotNil(storeA.stateHash)
        XCTAssertEqual(storeA.stateHash, rawSnapA.stateHash)

        let (initialParaId, _) = try await storeA.appendParagraph(text: "Initial")
        XCTAssertEqual(storeA.rootChildren, [initialParaId])
        XCTAssertEqual(storeA.visibleText(of: initialParaId), "Initial")

        // 2. Connect storeB to the same room and race concurrent storeA.refreshTree() calls against storeB edits.
        let storeB = ArcaThinDocumentStore(documentId: doc1, scopeId: scope1)
        _ = try await storeB.connect(url: relay.url)
        XCTAssertEqual(storeB.rootChildren, [initialParaId])
        XCTAssertEqual(storeB.visibleText(of: initialParaId), "Initial")

        var refreshTasks: [Task<Void, Error>] = []
        for label in ["Race-1", "Race-2", "Race-3"] {
            refreshTasks.append(Task { @MainActor in
                try await storeA.refreshTree()
            })
            _ = try await storeB.appendParagraph(text: label)
            refreshTasks.append(Task { @MainActor in
                try await storeA.refreshTree()
            })
        }
        for task in refreshTasks {
            try await task.value
        }

        let settledHashB = try XCTUnwrap(storeB.stateHash)
        try await waitUntil(description: "storeA and storeB settle after concurrent refreshTree + PatchPush") {
            storeA.stateHash == settledHashB && storeA.rootChildren.count == 4
        }

        XCTAssertEqual(storeA.stateHash, storeB.stateHash)
        XCTAssertEqual(storeA.rootChildren, storeB.rootChildren)
        let textsA = storeA.rootChildren.map { storeA.visibleText(of: $0) }
        let textsB = storeB.rootChildren.map { storeB.visibleText(of: $0) }
        XCTAssertEqual(textsA, ["Initial", "Race-1", "Race-2", "Race-3"])
        XCTAssertEqual(textsA, textsB)
        XCTAssertNil(storeA.lastError)

        // 3. Disconnect storeA and reconnect to a fresh empty room with preloadTree: false;
        // verify stale stateHash from the prior room is cleared on reconnect.
        let populatedHash = try XCTUnwrap(storeA.stateHash)
        await storeA.disconnect()
        await storeB.disconnect()

        let emptyRelay = try LiveRelayProcess.startMultiRoom(maxRooms: 8)
        defer { emptyRelay.stop() }

        emptyRelay.suspendProcess()
        let reconnectTask = Task { @MainActor in
            try await storeA.connect(url: emptyRelay.url, preloadTree: false)
        }
        try await waitUntil(description: "storeA enters .connecting with cleared stateHash") {
            storeA.status == .connecting
        }
        XCTAssertNil(storeA.stateHash, "clearDocumentCaches() must clear stale stateHash during reconnect")
        XCTAssertTrue(storeA.rootChildren.isEmpty)

        emptyRelay.resumeProcess()
        let emptySnap = try await reconnectTask.value
        XCTAssertEqual(storeA.status, .connected)
        XCTAssertEqual(storeA.stateHash, emptySnap.stateHash)
        XCTAssertNotEqual(storeA.stateHash, populatedHash)
        XCTAssertTrue(storeA.rootChildren.isEmpty)

        await storeA.disconnect()
    }
    #endif

    func testSuccessorReapplyPlanCodecRoundTripsAll17StepsAndRejectsInvalidPlans() throws {
        let predDoc = try ArcaId(repeatingNonZero: 0x11)
        let predScope = try ArcaId(repeatingNonZero: 0x12)
        let succDoc = try ArcaId(repeatingNonZero: 0x21)
        let succScope = try ArcaId(repeatingNonZero: 0x12)
        let predHash = try ArcaStateHash(bytes: [UInt8](repeating: 0xaa, count: 32))
        let srcChange1 = try ArcaStateHash(bytes: [UInt8](repeating: 0xbb, count: 32))
        let srcChange2 = try ArcaStateHash(bytes: [UInt8](repeating: 0xcc, count: 32))

        let concreteTextId = try ArcaId(repeatingNonZero: 0x31)
        let concreteCompId = try ArcaId(repeatingNonZero: 0x32)
        let concreteColId = try ArcaId(repeatingNonZero: 0x33)
        let concreteCommentId = try ArcaId(repeatingNonZero: 0x34)
        let seedActor = try ArcaId(repeatingNonZero: 0x41)
        let defHash = try ArcaStateHash(bytes: [UInt8](repeating: 0x55, count: 32))

        let startAnchorBytes = ArcaReapplyPlanCodec.encodeTextAnchorV1(
            ArcaDecodedTextAnchorV1(
                textId: concreteTextId,
                left: .start,
                right: .atom(ArcaAtomId(actor: seedActor, sequence: 1, operationIndex: 0, offset: 0)),
                association: .afterConcurrent
            )
        )
        let endAnchorBytes = ArcaReapplyPlanCodec.encodeTextAnchorV1(
            ArcaDecodedTextAnchorV1(
                textId: concreteTextId,
                left: .atom(ArcaAtomId(actor: seedActor, sequence: 1, operationIndex: 0, offset: 4)),
                right: .end,
                association: .beforeConcurrent
            )
        )
        XCTAssertEqual(try ArcaReapplyPlanCodec.decodeTextAnchorV1(startAnchorBytes).textId, concreteTextId)
        XCTAssertEqual(try ArcaReapplyPlanCodec.decodeTextAnchorV1(endAnchorBytes).association, .beforeConcurrent)

        // PredecessorLink, DocumentSeal, and DocumentSealedDiagnostic round-trips.
        let predLink = ArcaPredecessorLink(
            predecessorDocumentId: predDoc,
            predecessorScopeId: predScope,
            predecessorStateHash: predHash,
            predecessorHeads: [srcChange1, srcChange2]
        )
        XCTAssertEqual(
            try ArcaReapplyPlanCodec.decodePredecessorLink(try ArcaReapplyPlanCodec.encodePredecessorLink(predLink)),
            predLink
        )
        let docSeal = ArcaDocumentSeal(
            successorDocumentId: succDoc,
            successorScopeId: succScope,
            sealedStateHash: predHash,
            sealedHeads: [srcChange1, srcChange2]
        )
        XCTAssertEqual(
            try ArcaReapplyPlanCodec.decodeDocumentSeal(try ArcaReapplyPlanCodec.encodeDocumentSeal(docSeal)),
            docSeal
        )

        let parsedDiag = try XCTUnwrap(
            ArcaDocumentSealedDiagnostic.parse(
                "DocumentSealed: successor_document_id=\(succDoc.hex.uppercased());successor_scope_id=\(succScope.hex);sealed_state_hash=\(predHash.hex)"
            )
        )
        XCTAssertEqual(parsedDiag.successorDocumentId, succDoc)
        XCTAssertEqual(parsedDiag.successorScopeId, succScope)
        XCTAssertEqual(parsedDiag.sealedStateHash, predHash)
        XCTAssertNil(ArcaDocumentSealedDiagnostic.parse(""))
        XCTAssertNil(ArcaDocumentSealedDiagnostic.parse("successor_document_id=\(succDoc.hex)"))
        XCTAssertNil(ArcaDocumentSealedDiagnostic.parse("successor_document_id=bad;successor_scope_id=\(succScope.hex)"))

        // Build all 17 reapply step kinds (tags 1..=13, 15..=18).
        let sampleDefMap: ArcaMarkValue = .map([
            ("slots", .map([])),
            ("fields", .map([])),
            ("anchors", .array([])),
            ("type_id", .text("com.example.note")),
            ("commands", .array([])),
            ("capabilities", .array([])),
            ("state_profile", .text("core.generic.v1")),
            ("schema_version", .int(1)),
            ("manifest_format", .int(1)),
            ("migration_policy", .text("explicit_only")),
        ])
        let allSteps: [ArcaReapplyStep] = [
            // 0: tag 8 appendRegistryDefinitions
            .appendRegistryDefinitions(definitions: [sampleDefMap]),
            // 1: tag 15 createRootText (creates text at stepIndex=1, slot=0)
            .createRootText,
            // 2: tag 6 createComponent (creates component at stepIndex=2 slot=0, owned text at slot=1)
            .createComponent(
                definition: ArcaPinnedDefinitionKey(
                    typeId: "core.paragraph",
                    schemaVersion: 1,
                    definitionHash: defHash
                ),
                initialFields: [("align", .text("start"))],
                references: [("ref", ArcaReapplyReference(targetScope: succScope, targetComponent: .concrete(concreteCompId)))]
            ),
            // 3: tag 1 insertText (SeedAnchor on concrete text)
            .insertText(
                text: .concrete(concreteTextId),
                pos: .seedAnchor(intraGapOffset: 0, anchorBytes: startAnchorBytes),
                content: "Hello"
            ),
            // 4: tag 1 insertText (Scalar on symbolic text from createComponent slot=1)
            .insertText(
                text: .created(stepIndex: 2, slot: 1),
                pos: .scalar(0),
                content: "Owned body"
            ),
            // 5: tag 2 deleteText
            .deleteText(
                text: .concrete(concreteTextId),
                span: ArcaReapplyTextSpan(
                    start: .seedAnchor(intraGapOffset: 0, anchorBytes: startAnchorBytes),
                    end: .seedAnchor(intraGapOffset: 5, anchorBytes: endAnchorBytes)
                )
            ),
            // 6: tag 3 setMark (flag mark + link mark)
            .setMark(
                text: .created(stepIndex: 1, slot: 0),
                span: ArcaReapplyTextSpan(start: .scalar(0), end: .scalar(3)),
                key: "core.link",
                value: .map([("url", .text("https://arcanine.dev")), ("target", .text("_blank"))]),
                boundary: .expanding
            ),
            // 7: tag 4 clearMark
            .clearMark(
                text: .created(stepIndex: 1, slot: 0),
                span: ArcaReapplyTextSpan(start: .scalar(0), end: .scalar(3)),
                key: "core.bold",
                boundary: .fixed
            ),
            // 8: tag 5 createComment (creates comment at stepIndex=8, slot=0)
            .createComment(
                text: .concrete(concreteTextId),
                span: ArcaReapplyTextSpan(
                    start: .seedAnchor(intraGapOffset: 0, anchorBytes: startAnchorBytes),
                    end: .seedAnchor(intraGapOffset: 5, anchorBytes: endAnchorBytes)
                ),
                body: "Check anchor",
                createdBy: .text("ada"),
                quotedContext: "Hello"
            ),
            // 9: tag 7 setField (with symbolic column key)
            .setField(
                component: .created(stepIndex: 2, slot: 0),
                field: "cell_attributes",
                key: .column(.concrete(concreteColId)),
                value: .set(.text("center"))
            ),
            // 10: tag 9 attachComponent (scopeRoot)
            .attachComponent(
                component: .created(stepIndex: 2, slot: 0),
                target: .scopeRoot,
                before: .start,
                after: .end
            ),
            // 11: tag 10 moveComponent (cellSlot)
            .moveComponent(
                component: .created(stepIndex: 2, slot: 0),
                target: .cellSlot(parent: .concrete(concreteCompId), key: .concrete(concreteColId)),
                before: .start,
                after: .component(.concrete(concreteCompId))
            ),
            // 12: tag 11 detachComponent
            .detachComponent(component: .created(stepIndex: 2, slot: 0)),
            // 13: tag 12 tombstoneComponent
            .tombstoneComponent(component: .concrete(concreteCompId)),
            // 14: tag 13 restoreComponent (slot)
            .restoreComponent(
                component: .concrete(concreteCompId),
                target: .slot(parent: .created(stepIndex: 2, slot: 0), slot: "content"),
                before: .start,
                after: .end
            ),
            // 15: tag 16 insertInline
            .insertInline(
                text: .created(stepIndex: 1, slot: 0),
                pos: .scalar(0),
                inlineKind: .mention,
                value: ArcaHostCommandCodec.mentionValue(ref: "user:grace", label: "Grace")
            ),
            // 16: tag 17 appendComment (with binary metadata author)
            .appendComment(
                comment: .created(stepIndex: 8, slot: 0),
                body: "LGTM",
                author: .bytes(Data([0xaa, 0xbb]))
            ),
            // 17: tag 18 setCommentStatus
            .setCommentStatus(
                comment: .concrete(concreteCommentId),
                status: .resolved
            ),
        ]

        let skippedItems: [ArcaReapplySkippedItem] = [
            ArcaReapplySkippedItem(sourceIndex: 0, operationIndex: nil, reason: .noOp, detail: "merge barrier"),
            ArcaReapplySkippedItem(sourceIndex: 1, operationIndex: 0, reason: .targetTombstoned, detail: "tombstoned"),
            ArcaReapplySkippedItem(sourceIndex: 2, operationIndex: 1, reason: .targetMissing, detail: "missing"),
            ArcaReapplySkippedItem(sourceIndex: 3, operationIndex: nil, reason: .unresolvedDependencies, detail: "deps"),
            ArcaReapplySkippedItem(sourceIndex: 4, operationIndex: nil, reason: .quarantinedFork, detail: "fork"),
            ArcaReapplySkippedItem(sourceIndex: 5, operationIndex: 2, reason: .invalidInput, detail: "invalid"),
        ]

        let fullPlan = ArcaSuccessorReapplyPlan(
            planFormatVersion: 1,
            predecessorDocumentId: predDoc,
            predecessorScopeId: predScope,
            predecessorStateHash: predHash,
            successorDocumentId: succDoc,
            successorScopeId: succScope,
            sourceChangeIds: [srcChange1, srcChange2],
            steps: allSteps,
            skipped: skippedItems
        )
        let encodedPlan = try ArcaReapplyPlanCodec.encodePlan(fullPlan)
        let decodedPlan = try ArcaReapplyPlanCodec.decodePlan(encodedPlan)
        XCTAssertEqual(decodedPlan, fullPlan)
        XCTAssertEqual(try ArcaReapplyPlanCodec.encodePlan(decodedPlan), encodedPlan)

        // Negative validation rejections.
        let invalidPlans: [ArcaSuccessorReapplyPlan] = [
            // Unsupported version
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 2,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [],
                skipped: []
            ),
            // Self-seal (identical predecessor and successor document+scope)
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: predDoc,
                successorScopeId: predScope,
                sourceChangeIds: [],
                steps: [],
                skipped: []
            ),
            // Forward symbolic stepIndex >= currentIdx
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .insertText(text: .created(stepIndex: 0, slot: 0), pos: .scalar(0), content: "bad"),
                ],
                skipped: []
            ),
            // Symbolic ref targeting non-creating step
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .insertText(text: .concrete(concreteTextId), pos: .scalar(0), content: "ok"),
                    .insertText(text: .created(stepIndex: 0, slot: 0), pos: .scalar(0), content: "bad"),
                ],
                skipped: []
            ),
            // CreateRootText symbolic slot != 0
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .createRootText,
                    .insertText(text: .created(stepIndex: 0, slot: 1), pos: .scalar(0), content: "bad"),
                ],
                skipped: []
            ),
            // Symbolic kind mismatch (insertText referencing CreateComment)
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .createComment(
                        text: .concrete(concreteTextId),
                        span: ArcaReapplyTextSpan(start: .scalar(0), end: .scalar(1)),
                        body: "note",
                        createdBy: .text("ada"),
                        quotedContext: nil
                    ),
                    .insertText(text: .created(stepIndex: 0, slot: 0), pos: .scalar(0), content: "bad"),
                ],
                skipped: []
            ),
            // SeedAnchor on symbolic text
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .createRootText,
                    .insertText(
                        text: .created(stepIndex: 0, slot: 0),
                        pos: .seedAnchor(intraGapOffset: 0, anchorBytes: startAnchorBytes),
                        content: "bad"
                    ),
                ],
                skipped: []
            ),
            // SeedAnchor with mismatched textId
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .insertText(
                        text: .concrete(concreteCompId),
                        pos: .seedAnchor(intraGapOffset: 0, anchorBytes: startAnchorBytes),
                        content: "bad"
                    ),
                ],
                skipped: []
            ),
            // SeedAnchor with malformed anchor CBOR
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .insertText(
                        text: .concrete(concreteTextId),
                        pos: .seedAnchor(intraGapOffset: 0, anchorBytes: Data([0x82, 0x00, 0x01])),
                        content: "bad"
                    ),
                ],
                skipped: []
            ),
            // Invalid mark key / value
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .setMark(
                        text: .concrete(concreteTextId),
                        span: ArcaReapplyTextSpan(start: .scalar(0), end: .scalar(1)),
                        key: "core.bold",
                        value: .bool(false),
                        boundary: .fixed
                    ),
                ],
                skipped: []
            ),
            // Invalid inline value (whitespace in footnote identifier)
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .insertInline(
                        text: .concrete(concreteTextId),
                        pos: .scalar(0),
                        inlineKind: .footnoteReference,
                        value: .map([("identifier", .text("bad id"))])
                    ),
                ],
                skipped: []
            ),
            // Empty insertText content
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .insertText(text: .concrete(concreteTextId), pos: .scalar(0), content: ""),
                ],
                skipped: []
            ),
            // Placement before == after
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .attachComponent(
                        component: .concrete(concreteCompId),
                        target: .scopeRoot,
                        before: .start,
                        after: .start
                    ),
                ],
                skipped: []
            ),
            // Empty appendRegistryDefinitions
            ArcaSuccessorReapplyPlan(
                planFormatVersion: 1,
                predecessorDocumentId: predDoc,
                predecessorScopeId: predScope,
                predecessorStateHash: predHash,
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sourceChangeIds: [],
                steps: [
                    .appendRegistryDefinitions(definitions: []),
                ],
                skipped: []
            ),
        ]

        for (index, badPlan) in invalidPlans.enumerated() {
            XCTAssertThrowsError(try ArcaReapplyPlanCodec.encodePlan(badPlan), "invalidPlan[\(index)] must fail encode")
        }

        // B5 + M4: 5-way grammar & invalidCbor parity on tag 8 & tag 6.
        func rawPlanData(steps: [ArcaCborCodec.Value]) -> Data {
            ArcaCborCodec.encodeValue(
                .array([
                    .uint(1),
                    .bytes(predDoc.data),
                    .bytes(predScope.data),
                    .bytes(predHash.data),
                    .bytes(succDoc.data),
                    .bytes(succScope.data),
                    .array([]),
                    .array(steps),
                    .array([]),
                ])
            )
        }
        func assertInvalidCbor(_ block: () throws -> Void, _ message: String) {
            XCTAssertThrowsError(try block(), message) { err in
                guard case ArcaError.invalidCbor = err else {
                    XCTFail("Expected ArcaError.invalidCbor for \(message), got \(err)")
                    return
                }
            }
        }

        // Step [8, [[{}]]] and [8, [{}]] rejected at decode and encode.
        assertInvalidCbor({
            _ = try ArcaReapplyPlanCodec.encodePlan(
                ArcaSuccessorReapplyPlan(
                    planFormatVersion: 1,
                    predecessorDocumentId: predDoc,
                    predecessorScopeId: predScope,
                    predecessorStateHash: predHash,
                    successorDocumentId: succDoc,
                    successorScopeId: succScope,
                    sourceChangeIds: [],
                    steps: [.appendRegistryDefinitions(definitions: [.map([])])],
                    skipped: []
                )
            )
        }, "encode step [8, [[{}]]]")
        assertInvalidCbor({
            _ = try ArcaReapplyPlanCodec.decodePlan(
                rawPlanData(steps: [.array([.uint(8), .array([.array([.map([])])])])])
            )
        }, "decode step [8, [[{}]]]")
        assertInvalidCbor({
            _ = try ArcaReapplyPlanCodec.decodePlan(
                rawPlanData(steps: [.array([.uint(8), .array([.map([])])])])
            )
        }, "decode step [8, [{}]]")

        // Step [6, [["Card", 1, h32], {}, {}]] accepted; "" and 129 'a's rejected.
        let cardPlanBytes = rawPlanData(steps: [
            .array([
                .uint(6),
                .array([
                    .array([.text("Card"), .uint(1), .bytes(defHash.data)]),
                    .map([]),
                    .map([]),
                ]),
            ]),
        ])
        let decodedCardPlan = try ArcaReapplyPlanCodec.decodePlan(cardPlanBytes)
        XCTAssertEqual(try ArcaReapplyPlanCodec.encodePlan(decodedCardPlan), cardPlanBytes)
        for badTypeId in ["", String(repeating: "a", count: 129)] {
            assertInvalidCbor({
                _ = try ArcaReapplyPlanCodec.decodePlan(
                    rawPlanData(steps: [
                        .array([
                            .uint(6),
                            .array([
                                .array([.text(badTypeId), .uint(1), .bytes(defHash.data)]),
                                .map([]),
                                .map([]),
                            ]),
                        ]),
                    ])
                )
            }, "decode step 6 bad typeId len=\(badTypeId.count)")
        }

        // Step [6, [["core.paragraph", 4294967296, h32], {}, {}]], 31-byte hash, and 0 for initial_fields -> invalidCbor.
        assertInvalidCbor({
            _ = try ArcaReapplyPlanCodec.decodePlan(
                rawPlanData(steps: [
                    .array([
                        .uint(6),
                        .array([
                            .array([.text("core.paragraph"), .uint(4_294_967_296), .bytes(defHash.data)]),
                            .map([]),
                            .map([]),
                        ]),
                    ]),
                ])
            )
        }, "decode step 6 schema_version > u32::MAX")
        assertInvalidCbor({
            _ = try ArcaReapplyPlanCodec.decodePlan(
                rawPlanData(steps: [
                    .array([
                        .uint(6),
                        .array([
                            .array([.text("core.paragraph"), .uint(1), .bytes(Data(repeating: 0x77, count: 31))]),
                            .map([]),
                            .map([]),
                        ]),
                    ]),
                ])
            )
        }, "decode step 6 31-byte definition_hash")
        assertInvalidCbor({
            _ = try ArcaReapplyPlanCodec.decodePlan(
                rawPlanData(steps: [
                    .array([
                        .uint(6),
                        .array([
                            .array([.text("core.paragraph"), .uint(1), .bytes(defHash.data)]),
                            .uint(0),
                            .map([]),
                        ]),
                    ]),
                ])
            )
        }, "decode step 6 non-map initial_fields")

        // Verify all 10 Swift source files in Sources/Arca9Client contain ZERO `try?`.
        let clientSourcesDir = Self.repoRootURL()
            .appendingPathComponent("connectors/swiftui/Sources/Arca9Client")
        let sourceFiles = try FileManager.default.contentsOfDirectory(
            at: clientSourcesDir,
            includingPropertiesForKeys: nil
        ).filter { $0.pathExtension == "swift" }
        XCTAssertEqual(sourceFiles.count, 10, "Expected 10 Swift files in Sources/Arca9Client")
        for fileURL in sourceFiles {
            let contents = try String(contentsOf: fileURL, encoding: .utf8)
            XCTAssertFalse(
                contents.contains("try?"),
                "\(fileURL.lastPathComponent) must contain zero `try?` expressions"
            )
        }
    }

    #if os(macOS)
    @MainActor
    func testThinDocumentStoreSealingLineageDurableRestartAndAnchorSafeReapplyWithoutFFI() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arcanine-rm10d-thin-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer {
            do {
                try FileManager.default.removeItem(at: tempDir)
            } catch {}
        }

        let doc1 = try ArcaId(repeatingNonZero: 0x61)
        let doc2 = try ArcaId(repeatingNonZero: 0x62)
        let doc3 = try ArcaId(repeatingNonZero: 0x63)
        let doc4 = try ArcaId(repeatingNonZero: 0x64)
        let scope1 = try ArcaId(repeatingNonZero: 0x65)

        let relay1 = try LiveRelayProcess.startMultiRoom(
            maxRooms: 16,
            extraArguments: [
                "--provider", "filesystem",
                "--data-dir", tempDir.path,
                "--seal-policy", "triggered",
            ]
        )
        var activeRelay: LiveRelayProcess? = relay1
        defer { activeRelay?.stop() }

        let storeA = ArcaThinDocumentStore(documentId: doc1, scopeId: scope1)
        let storeB = ArcaThinDocumentStore(documentId: doc1, scopeId: scope1)
        _ = try await storeA.connect(url: relay1.url)
        _ = try await storeB.connect(url: relay1.url)
        XCTAssertNil(storeA.lineage)
        XCTAssertTrue(storeA.refusedCommands.isEmpty)

        let initialLineage = try await storeA.queryLineage()
        XCTAssertNil(initialLineage.predecessor)
        XCTAssertNil(initialLineage.seal)

        // 1. Under --seal-policy triggered, sealing a healthy room fails with SealNotAllowed without dropping session.
        do {
            _ = try await storeA.sealDocument(successorDocumentId: doc2, successorScopeId: scope1)
            XCTFail("Expected premature sealDocument under triggered policy to fail with SealNotAllowed")
        } catch ArcaError.relayRejected(let nack) {
            XCTAssertEqual(nack.code, "SealNotAllowed")
        }
        XCTAssertEqual(storeA.status, .connected)

        // 2. Author initial content on (doc1, scope1): root text "Hello world" + paragraph "Thin block".
        let rootCreated = try await storeA.executeStep(.createRootText)
        let oldRootTextId = try XCTUnwrap(rootCreated.created.first(where: { $0.kind == .rootText })?.id)
        _ = try await storeA.executeStep(.insertText(textId: oldRootTextId, scalarIndex: 0, text: "Hello world"))
        let (oldParaId, _) = try await storeA.appendParagraph(text: "Thin block")

        let seededHash = try XCTUnwrap(storeA.stateHash)
        try await waitUntil(description: "storeB receives initial seeded state") {
            storeB.stateHash == seededHash
                && storeB.text(oldRootTextId)?.visible == "Hello world"
                && storeB.visibleText(of: oldParaId) == "Thin block"
        }

        // 3. Trigger LimitExceeded on storeA (> 4,096 ops in a raw non-bulk CommandRequest), verify refusedCommands retention + clear.
        do {
            let overOpSteps = (0..<4_097).map { _ in
                ArcaHostStepCommand.insertText(textId: oldRootTextId, scalarIndex: 0, text: "x")
            }
            _ = try await storeA.executeHostCommandBytes(try ArcaHostCommandCodec.encodeTransaction(overOpSteps))
            XCTFail("Expected >4,096 ops in a single non-bulk transaction to fail with LimitExceeded")
        } catch ArcaError.relayRejected(let nack) {
            XCTAssertEqual(nack.code, "LimitExceeded")
        }
        XCTAssertEqual(storeA.refusedCommands.count, 1)
        await storeA.clearRefusedCommands()
        XCTAssertTrue(storeA.refusedCommands.isEmpty)

        // 4. Seal (doc1, scope1) -> (doc2, scope1) and verify live unsolicited ScopeLineage push to storeB!
        let sealedLineage = try await storeA.sealDocument(successorDocumentId: doc2, successorScopeId: scope1)
        XCTAssertNil(sealedLineage.predecessor)
        XCTAssertEqual(sealedLineage.seal?.successorDocumentId, doc2)
        XCTAssertEqual(sealedLineage.seal?.successorScopeId, scope1)
        XCTAssertEqual(sealedLineage.seal?.sealedStateHash, seededHash)
        XCTAssertEqual(storeA.lineage, sealedLineage)

        try await waitUntil(description: "storeB receives live unsolicited ScopeLineage push") {
            storeB.lineage == sealedLineage
        }

        // 5. Subsequent writes on storeA fail with DocumentSealed and retain refusedCommands;
        //    a late-joining store learns lineage.seal from the DocumentSealed Nack diagnostic!
        do {
            _ = try await storeA.executeStep(
                .insertText(textId: oldRootTextId, scalarIndex: 5, text: " brave")
            )
            XCTFail("Expected write on sealed document to fail with DocumentSealed")
        } catch ArcaError.relayRejected(let nack) {
            XCTAssertEqual(nack.code, "DocumentSealed")
        }
        do {
            _ = try await storeA.executeStep(
                .insertText(textId: oldRootTextId, scalarIndex: 17, text: "!")
            )
            XCTFail("Expected second write on sealed document to fail with DocumentSealed")
        } catch ArcaError.relayRejected(let nack) {
            XCTAssertEqual(nack.code, "DocumentSealed")
        }
        XCTAssertEqual(storeA.refusedCommands.count, 2)

        let lateStore = ArcaThinDocumentStore(documentId: doc1, scopeId: scope1)
        _ = try await lateStore.connect(url: relay1.url)
        XCTAssertNil(lateStore.lineage)
        do {
            _ = try await lateStore.executeStep(
                .insertText(textId: oldRootTextId, scalarIndex: 0, text: "late")
            )
            XCTFail("Expected late store write on sealed document to fail with DocumentSealed")
        } catch ArcaError.relayRejected(let nack) {
            XCTAssertEqual(nack.code, "DocumentSealed")
        }
        XCTAssertEqual(lateStore.lineage?.seal?.successorDocumentId, doc2)
        XCTAssertEqual(lateStore.lineage?.seal?.successorScopeId, scope1)
        XCTAssertEqual(lateStore.text(oldRootTextId)?.visible, "Hello world")

        // 6. Plan re-application of the 2 refused commands on sealed (doc1, scope1).
        let (reapplyPlan, reapplyPlanBytes) = try await storeA.planRefusedCommandsReapplication()
        XCTAssertEqual(reapplyPlan.predecessorDocumentId, doc1)
        XCTAssertEqual(reapplyPlan.successorDocumentId, doc2)
        XCTAssertEqual(reapplyPlan.successorScopeId, scope1)
        XCTAssertFalse(reapplyPlan.steps.isEmpty)
        XCTAssertEqual(try ArcaReapplyPlanCodec.decodePlan(reapplyPlanBytes), reapplyPlan)

        // 7. Restart arcanine-relay on the same filesystem dataDir with --seal-policy anytime.
        await lateStore.disconnect()
        await storeA.disconnect()
        await storeB.disconnect()
        relay1.stop()
        activeRelay = nil

        let relay2 = try LiveRelayProcess.startMultiRoom(
            maxRooms: 16,
            extraArguments: [
                "--provider", "filesystem",
                "--data-dir", tempDir.path,
                "--seal-policy", "anytime",
            ]
        )
        activeRelay = relay2

        _ = try await storeA.connect(url: relay2.url)
        let durableLineage = try await storeA.queryLineage()
        XCTAssertEqual(durableLineage.seal?.successorDocumentId, doc2)
        XCTAssertEqual(durableLineage.seal?.successorScopeId, scope1)

        // Verify --seal-policy anytime seals a fresh healthy room immediately.
        let anytimeStore = ArcaThinDocumentStore(documentId: doc3, scopeId: scope1)
        _ = try await anytimeStore.connect(url: relay2.url)
        let anytimeLineage = try await anytimeStore.sealDocument(successorDocumentId: doc4, successorScopeId: scope1)
        XCTAssertEqual(anytimeLineage.seal?.successorDocumentId, doc4)
        await anytimeStore.disconnect()

        // 8. Connect successor stores to (doc2, scope1), verify predecessor link, apply a concurrent peer
        //    edit at scalar 0 BEFORE executeReapplyPlan, and verify exact anchor-safe convergence + undo/redo!
        let succStoreA = ArcaThinDocumentStore(documentId: doc2, scopeId: scope1)
        let succStoreB = ArcaThinDocumentStore(documentId: doc2, scopeId: scope1)
        _ = try await succStoreA.connect(url: relay2.url)
        _ = try await succStoreB.connect(url: relay2.url)

        let succLineage = try await succStoreA.queryLineage()
        XCTAssertEqual(succLineage.predecessor?.predecessorDocumentId, doc1)
        XCTAssertEqual(succLineage.predecessor?.predecessorScopeId, scope1)
        XCTAssertEqual(succLineage.predecessor?.predecessorStateHash, seededHash)
        XCTAssertNil(succLineage.seal)

        XCTAssertEqual(succStoreA.rootTexts.count, 1)
        let newRootTextId = try XCTUnwrap(succStoreA.rootTexts.first)
        XCTAssertEqual(succStoreA.text(newRootTextId)?.visible, "Hello world")
        XCTAssertEqual(succStoreA.rootChildren.count, 1)
        XCTAssertEqual(succStoreA.visibleText(of: succStoreA.rootChildren[0]), "Thin block")

        // Concurrent peer edit at scalar 0 BEFORE executeReapplyPlan!
        _ = try await succStoreB.executeStep(
            .insertText(textId: newRootTextId, scalarIndex: 0, text: "[LIVE] ")
        )
        let afterPeerEditHash = try XCTUnwrap(succStoreB.stateHash)
        try await waitUntil(description: "succStoreA observes concurrent peer prefix") {
            succStoreA.stateHash == afterPeerEditHash
                && succStoreA.text(newRootTextId)?.visible == "[LIVE] Hello world"
        }

        // Execute reapply plan on succStoreA — SeedAnchors must resolve to "[LIVE] Hello brave world!" without offset drift!
        let reapplyOutcome = try await succStoreA.executeReapplyPlan(reapplyPlan)
        XCTAssertNotNil(reapplyOutcome.changeId)
        XCTAssertTrue(reapplyOutcome.canUndo)
        XCTAssertEqual(succStoreA.text(newRootTextId)?.visible, "[LIVE] Hello brave world!")

        let convergedSuccHash = try XCTUnwrap(succStoreA.stateHash)
        try await waitUntil(description: "succStoreB converges after executeReapplyPlan") {
            succStoreB.stateHash == convergedSuccHash
                && succStoreB.text(newRootTextId)?.visible == "[LIVE] Hello brave world!"
        }

        // Verify thin undo() / redo() of executeReapplyPlan!
        let undoOutcome = try await succStoreA.undo()
        XCTAssertNotNil(undoOutcome.changeId)
        XCTAssertTrue(undoOutcome.canRedo)
        XCTAssertEqual(succStoreA.text(newRootTextId)?.visible, "[LIVE] Hello world")

        let redoOutcome = try await succStoreA.redo()
        XCTAssertNotNil(redoOutcome.changeId)
        XCTAssertTrue(redoOutcome.canUndo)
        XCTAssertEqual(succStoreA.text(newRootTextId)?.visible, "[LIVE] Hello brave world!")

        let finalSuccHash = try XCTUnwrap(succStoreA.stateHash)
        try await waitUntil(description: "succStoreB converges after redo") {
            succStoreB.stateHash == finalSuccHash
                && succStoreB.text(newRootTextId)?.visible == "[LIVE] Hello brave world!"
        }

        await storeA.disconnect()
        await succStoreA.disconnect()
        await succStoreB.disconnect()
    }
    #endif

    func testHandshakeDocumentSealedNackPopulatesThinClientLineageAndConnectResetsIt() async throws {
        let predDoc = try ArcaId(repeatingNonZero: 0xc1)
        let predScope = try ArcaId(repeatingNonZero: 0xc2)
        let succDoc = try ArcaId(repeatingNonZero: 0xc3)
        let succScope = try ArcaId(repeatingNonZero: 0xc4)
        let sealedHash = try ArcaStateHash(data: Data(repeating: 0xcd, count: 32))
        let diag = "successor_document_id=\(succDoc.hex);successor_scope_id=\(succScope.hex);sealed_state_hash=\(sealedHash.hex)"

        let sealedServer = try await LocalScriptedWebSocketServer.start { conn in
            let openBytes = try await conn.receiveBinary()
            let openFrame = try ArcaWireFrame.decode(openBytes)
            let nackFrame = ArcaWireFrame(
                frameType: .nack,
                sessionId: .zero,
                documentId: predDoc,
                scopeId: predScope,
                requestId: openFrame.requestId,
                payload: .nack(try ArcaWireNack(code: "DocumentSealed", diagnostic: diag))
            )
            try await conn.sendBinary(try nackFrame.encode())
            await conn.close()
        }
        defer { sealedServer.stop() }

        let client = ArcaThinClient(documentId: predDoc, scopeId: predScope)
        do {
            _ = try await client.connect(url: sealedServer.url)
            XCTFail("Expected handshake DocumentSealed Nack to throw")
        } catch let ArcaError.relayRejected(nack) {
            XCTAssertEqual(nack.code, "DocumentSealed")
        }
        let sealedSnap = await client.snapshot()
        XCTAssertEqual(
            sealedSnap.lineage?.seal,
            ArcaDocumentSeal(
                successorDocumentId: succDoc,
                successorScopeId: succScope,
                sealedStateHash: sealedHash,
                sealedHeads: []
            )
        )

        let openServer = try await LocalScriptedWebSocketServer.start { conn in
            let openBytes = try await conn.receiveBinary()
            let openFrame = try ArcaWireFrame.decode(openBytes)
            let assignedSession = try ArcaId(repeatingNonZero: 0xc5)
            let serverOpen = ArcaWireFrame(
                frameType: .serverOpen,
                sessionId: assignedSession,
                documentId: predDoc,
                scopeId: predScope,
                requestId: openFrame.requestId,
                payload: .serverOpen(
                    maxFrameBytes: 1_048_576,
                    presence: true,
                    stateHash: sealedHash,
                    registryKeys: Data([0x80])
                )
            )
            try await conn.sendBinary(try serverOpen.encode())
        }
        defer { openServer.stop() }

        let nextSnap = try await client.connect(url: openServer.url)
        XCTAssertNil(nextSnap.lineage)
        await client.disconnect()
    }

    // MARK: - RM6d Deliverable 1: Read Queries 7 & 8, Thin Client/Store Parity, and v4 Frames

    #if os(macOS)
    func testReadQueries7And8CodecsThinClientStoreAndBlockKernelV4FramesHoldWithZeroTryOptional() async throws {
        let compId = try ArcaId(repeatingNonZero: 0x51)
        let scopeId = try ArcaId(repeatingNonZero: 0x52)
        let targetCompId = try ArcaId(repeatingNonZero: 0x53)

        // 1. Query encoding: [7, component-id, field-name] and [8]
        let encodedResolve = try ArcaReadCodec.encodeQuery(
            .resolveReference(componentId: compId, field: "source")
        )
        XCTAssertEqual(
            encodedResolve,
            ArcaCborCodec.encodeValue(
                .array([.uint(7), .bytes(compId.data), .text("source")])
            )
        )
        let encodedRegistry = try ArcaReadCodec.encodeQuery(.effectiveRegistry)
        XCTAssertEqual(encodedRegistry, Data([0x81, 0x08]))

        // 2. Reference resolution decoder: null, all 5 closed states 0..=4, and malformed rejections
        XCTAssertNil(try ArcaReadCodec.decodeReferenceResolution(Data([0xf6])))
        let expectedStates: [(UInt64, ArcaReferenceResolutionState)] = [
            (0, .resolved),
            (1, .missingLoadable),
            (2, .tombstoned),
            (3, .inaccessible),
            (4, .invalidType),
        ]
        for (rawTag, expectedState) in expectedStates {
            let encoded = ArcaCborCodec.encodeValue(
                .array([
                    .uint(rawTag),
                    .array([.bytes(scopeId.data), .bytes(targetCompId.data)]),
                ])
            )
            let decoded = try XCTUnwrap(try ArcaReadCodec.decodeReferenceResolution(encoded))
            XCTAssertEqual(decoded.state, expectedState)
            XCTAssertEqual(decoded.targetScopeId, scopeId)
            XCTAssertEqual(decoded.targetComponentId, targetCompId)
        }
        // State 5 (outside 0..=4) must fail closed
        let invalidState5 = ArcaCborCodec.encodeValue(
            .array([
                .uint(5),
                .array([.bytes(scopeId.data), .bytes(targetCompId.data)]),
            ])
        )
        XCTAssertThrowsError(try ArcaReadCodec.decodeReferenceResolution(invalidState5))
        // Extra element in outer array must fail closed
        let invalidArity = ArcaCborCodec.encodeValue(
            .array([
                .uint(0),
                .array([.bytes(scopeId.data), .bytes(targetCompId.data)]),
                .uint(0),
            ])
        )
        XCTAssertThrowsError(try ArcaReadCodec.decodeReferenceResolution(invalidArity))
        // Short 15-byte target ID must fail closed
        let invalidShortId = ArcaCborCodec.encodeValue(
            .array([
                .uint(0),
                .array([.bytes(Data(repeating: 0x01, count: 15)), .bytes(targetCompId.data)]),
            ])
        )
        XCTAssertThrowsError(try ArcaReadCodec.decodeReferenceResolution(invalidShortId))

        // 3. Effective registry decoder: sorted SHA-256 verified manifests & malformed rejections
        func makeValidManifest(typeId: String, schemaVersion: UInt64 = 1) -> ArcaCborCodec.Value {
            let mapEntries: [(ArcaCborCodec.Value, ArcaCborCodec.Value)] = [
                (.text("anchors"), .array([])),
                (.text("slots"), .map([])),
                (.text("fields"), .map([])),
                (.text("type_id"), .text(typeId)),
                (.text("commands"), .array([])),
                (.text("capabilities"), .array([])),
                (.text("state_profile"), .text("core.generic.v1")),
                (.text("schema_version"), .uint(schemaVersion)),
                (.text("manifest_format"), .uint(1)),
                (.text("migration_policy"), .text("explicit_only")),
            ]
            return .map(mapEntries)
        }
        func computeDefinitionHash(_ manifest: ArcaCborCodec.Value) -> (hash: Data, manifestData: Data) {
            let manifestData = ArcaCborCodec.encodeValue(manifest)
            var preimage = Data("collab-runtime/component-definition/v1\0".utf8)
            preimage.append(manifestData)
            return (Data(SHA256.hash(data: preimage)), manifestData)
        }

        let mA = makeValidManifest(typeId: "custom.alpha")
        let mB = makeValidManifest(typeId: "custom.beta", schemaVersion: 2)
        let (hA, bytesA) = computeDefinitionHash(mA)
        let (hB, bytesB) = computeDefinitionHash(mB)
        let sortedPairs: [(Data, Data, ArcaCborCodec.Value, String, UInt64)] =
            hA.lexicographicallyPrecedes(hB)
            ? [(hA, bytesA, mA, "custom.alpha", 1), (hB, bytesB, mB, "custom.beta", 2)]
            : [(hB, bytesB, mB, "custom.beta", 2), (hA, bytesA, mA, "custom.alpha", 1)]

        let validRegistryCbor = ArcaCborCodec.encodeValue(
            .array(sortedPairs.map { .array([.bytes($0.0), $0.2]) })
        )
        let decodedEntries = try ArcaReadCodec.decodeEffectiveRegistry(validRegistryCbor)
        XCTAssertEqual(decodedEntries.count, 2)
        for (idx, expected) in sortedPairs.enumerated() {
            XCTAssertEqual(decodedEntries[idx].definitionHash, expected.0)
            XCTAssertEqual(decodedEntries[idx].manifestData, expected.1)
            XCTAssertEqual(decodedEntries[idx].typeId, expected.3)
            XCTAssertEqual(decodedEntries[idx].schemaVersion, expected.4)
            XCTAssertEqual(decodedEntries[idx].stateProfile, "core.generic.v1")
        }

        // Unsorted hashes must fail closed
        let reversedRegistryCbor = ArcaCborCodec.encodeValue(
            .array(sortedPairs.reversed().map { .array([.bytes($0.0), $0.2]) })
        )
        XCTAssertThrowsError(try ArcaReadCodec.decodeEffectiveRegistry(reversedRegistryCbor))

        // Duplicate hashes must fail closed
        let duplicateRegistryCbor = ArcaCborCodec.encodeValue(
            .array([
                .array([.bytes(sortedPairs[0].0), sortedPairs[0].2]),
                .array([.bytes(sortedPairs[0].0), sortedPairs[0].2]),
            ])
        )
        XCTAssertThrowsError(try ArcaReadCodec.decodeEffectiveRegistry(duplicateRegistryCbor))

        // Tampered SHA-256 digest must fail closed
        var flippedHash = sortedPairs[0].0
        flippedHash[31] ^= 0x01
        let tamperedDigestCbor = ArcaCborCodec.encodeValue(
            .array([.array([.bytes(flippedHash), sortedPairs[0].2])])
        )
        XCTAssertThrowsError(try ArcaReadCodec.decodeEffectiveRegistry(tamperedDigestCbor))

        // Invalid component-definition-v1 (non-dotted type_id) even with matching SHA-256 must fail closed
        let badManifest = makeValidManifest(typeId: "singlesegment")
        let (badHash, _) = computeDefinitionHash(badManifest)
        let badManifestCbor = ArcaCborCodec.encodeValue(
            .array([.array([.bytes(badHash), badManifest])])
        )
        XCTAssertThrowsError(try ArcaReadCodec.decodeEffectiveRegistry(badManifestCbor))

        // 4. Live relay end-to-end verification on ArcaThinClient & ArcaThinDocumentStore
        let liveDocId = try ArcaId(repeatingNonZero: 0x54)
        let liveScopeId = try ArcaId(repeatingNonZero: 0x55)
        let relay = try LiveRelayProcess.start(documentId: liveDocId, scopeId: liveScopeId)
        defer { relay.stop() }

        let client = ArcaThinClient(documentId: liveDocId, scopeId: liveScopeId)
        let store = await MainActor.run {
            ArcaThinDocumentStore(documentId: liveDocId, scopeId: liveScopeId)
        }
        _ = try await client.connect(url: relay.url)
        _ = try await store.connect(url: relay.url)

        let baseRegistry = try await client.effectiveRegistry()
        XCTAssertEqual(baseRegistry.count, 24)
        let storeRegistry = try await store.effectiveRegistry()
        XCTAssertEqual(storeRegistry, baseRegistry)

        let regKeys = await client.snapshot().registryKeys
        let datasetKey = try XCTUnwrap(regKeys.first(where: { $0.typeId == "core.dataset" && $0.schemaVersion == 1 }))
        let tableViewKey = try XCTUnwrap(regKeys.first(where: { $0.typeId == "core.table-view" && $0.schemaVersion == 1 }))
        let paragraphKey = try XCTUnwrap(regKeys.first(where: { $0.typeId == "core.paragraph" && $0.schemaVersion == 1 }))

        let dsPinned = ArcaPinnedDefinitionKey(
            typeId: datasetKey.typeId,
            schemaVersion: datasetKey.schemaVersion,
            definitionHash: datasetKey.definitionHash
        )
        let tvPinned = ArcaPinnedDefinitionKey(
            typeId: tableViewKey.typeId,
            schemaVersion: tableViewKey.schemaVersion,
            definitionHash: tableViewKey.definitionHash
        )
        let paraPinned = ArcaPinnedDefinitionKey(
            typeId: paragraphKey.typeId,
            schemaVersion: paragraphKey.schemaVersion,
            definitionHash: paragraphKey.definitionHash
        )

        let columnsMark: ArcaMarkValue = .array([
            .map([("field_id", .text("name")), ("type", .text("text"))]),
        ])
        let dsOutcome = try await client.executeStep(
            .createComponent(
                definition: dsPinned,
                initialFields: [("columns", columnsMark)],
                references: []
            )
        )
        let datasetId = try XCTUnwrap(
            dsOutcome.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id
        )

        let tvOutcome = try await client.executeStep(
            .createComponent(
                definition: tvPinned,
                initialFields: [],
                references: [
                    ("source", ArcaComponentReference(targetScope: liveScopeId, targetComponent: datasetId)),
                ]
            )
        )
        let tableViewId = try XCTUnwrap(
            tvOutcome.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id
        )

        let rawResolvedClient = try await client.resolveReference(componentId: tableViewId, field: "source")
        let resolvedClient = try XCTUnwrap(rawResolvedClient)
        XCTAssertEqual(
            resolvedClient,
            ArcaReferenceResolutionView(
                state: .resolved,
                targetScopeId: liveScopeId,
                targetComponentId: datasetId
            )
        )
        let rawResolvedStore = try await store.resolveReference(componentId: tableViewId, field: "source")
        let resolvedStore = try XCTUnwrap(rawResolvedStore)
        XCTAssertEqual(resolvedStore, resolvedClient)

        // Invalid field length fails closed locally before sending
        do {
            _ = try await client.resolveReference(componentId: tableViewId, field: "")
            XCTFail("Empty field name must fail closed")
        } catch {}

        // Tombstoning the dataset transitions reference resolution to .tombstoned
        _ = try await client.executeStep(.tombstoneComponent(componentId: datasetId))
        let rawTombstonedView = try await client.resolveReference(componentId: tableViewId, field: "source")
        let tombstonedView = try XCTUnwrap(rawTombstonedView)
        XCTAssertEqual(tombstonedView.state, ArcaReferenceResolutionState.tombstoned)
        XCTAssertEqual(tombstonedView.targetComponentId, datasetId)

        // Appending a custom 131 definition with an optional reference field surfaces in effectiveRegistry() (25 entries)
        // and unset optional reference resolves to nil!
        let customDefMark: ArcaMarkValue = .map([
            ("manifest_format", .int(1)),
            ("type_id", .text("custom.widget")),
            ("schema_version", .int(1)),
            ("state_profile", .text("core.generic.v1")),
            (
                "fields",
                .map([
                    (
                        "opt_ref",
                        .map([
                            ("kind", .text("reference")),
                            ("state_class", .text("replicated")),
                            ("required", .bool(false)),
                            ("immutable", .bool(false)),
                            ("integrity", .text("soft_loadable")),
                            ("scope_policy", .text("same_scope")),
                            (
                                "target_definitions",
                                .array([
                                    .map([
                                        ("type_id", .text("core.dataset")),
                                        ("schema_version", .int(1)),
                                    ]),
                                ])
                            ),
                        ])
                    ),
                ])
            ),
            ("slots", .map([])),
            (
                "commands",
                .array([
                    .map([
                        ("name", .text("create")),
                        ("runtime_command", .text("CreateComponent")),
                        ("atomic", .bool(true)),
                    ]),
                ])
            ),
            ("anchors", .array([])),
            ("capabilities", .array([])),
            ("migration_policy", .text("explicit_only")),
        ])
        _ = try await client.executeStep(.appendRegistryDefinitions(definitions: [customDefMark]))
        let updatedRegistry = try await client.effectiveRegistry()
        XCTAssertEqual(updatedRegistry.count, 25)
        let widgetEntry = try XCTUnwrap(
            updatedRegistry.first(where: { $0.typeId == "custom.widget" && $0.schemaVersion == 1 })
        )
        let widgetPinned = ArcaPinnedDefinitionKey(
            typeId: widgetEntry.typeId,
            schemaVersion: UInt32(widgetEntry.schemaVersion),
            definitionHash: try ArcaStateHash(data: widgetEntry.definitionHash)
        )
        let widgetOut = try await client.executeStep(
            .createComponent(definition: widgetPinned, initialFields: [], references: [])
        )
        let widgetId = try XCTUnwrap(
            widgetOut.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id
        )
        let unsetRef = try await client.resolveReference(componentId: widgetId, field: "opt_ref")
        XCTAssertNil(unsetRef)

        // Attaching two paragraphs updates rootChildren() on both client and store
        let p1Out = try await client.executeStep(
            .createComponent(definition: paraPinned, initialFields: [], references: [])
        )
        let p1Id = try XCTUnwrap(p1Out.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id)
        _ = try await client.executeStep(
            .place(kind: .attach, componentId: p1Id, target: .scopeRoot, before: .start, after: .end)
        )
        let p2Out = try await client.executeStep(
            .createComponent(definition: paraPinned, initialFields: [], references: [])
        )
        let p2Id = try XCTUnwrap(p2Out.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id)
        _ = try await client.executeStep(
            .place(kind: .attach, componentId: p2Id, target: .scopeRoot, before: .component(p1Id), after: .end)
        )

        let clientRoots = try await client.rootChildren()
        XCTAssertEqual(clientRoots, [p1Id, p2Id])
        let storeRoots = try await store.readRootChildren()
        XCTAssertEqual(storeRoots, [p1Id, p2Id])
        let observedRoots = await MainActor.run { store.rootChildren }
        XCTAssertEqual(observedRoots, [p1Id, p2Id])

        await client.disconnect()
        await store.disconnect()

        // 5. All 9 frames in block-kernel-v4-goldens.json decode & re-encode byte-for-byte
        let goldens = try Self.loadJSONObject("tests/conformance/vectors/block-kernel-v4-goldens.json")
        let frames = try XCTUnwrap(goldens["frames"] as? [[String: Any]])
        XCTAssertEqual(frames.count, 9)
        for frameEntry in frames {
            let frameId = try XCTUnwrap(frameEntry["id"] as? String)
            let cborHex = try XCTUnwrap(frameEntry["canonical_cbor_hex"] as? String)
            let raw = try Self.hexData(cborHex)
            let decoded = try ArcaWireFrame.decode(raw)
            let reencoded = try decoded.encode()
            XCTAssertEqual(reencoded, raw, "Frame \(frameId) failed byte-for-byte round-trip")
        }

        // 6. Hard rule: ZERO `try?` across all Swift source files in Sources/Arca9Client/
        let clientSourcesDir = Self.repoRootURL()
            .appendingPathComponent("connectors/swiftui/Sources/Arca9Client")
        let sourceFiles = try FileManager.default.contentsOfDirectory(
            at: clientSourcesDir,
            includingPropertiesForKeys: nil
        ).filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThanOrEqual(sourceFiles.count, 8)
        for fileURL in sourceFiles {
            let sourceText = try String(contentsOf: fileURL, encoding: .utf8)
            XCTAssertFalse(
                sourceText.contains("try?"),
                "Forbidden `try?` found in \(fileURL.lastPathComponent)"
            )
        }
    }

    func testRecordValueSchemaArbitraryTextKeysAndEncodeQueryFieldValidation() async throws {
        let compId = try ArcaId(repeatingNonZero: 0x61)

        // m1: ArcaReadCodec.encodeQuery must enforce 1..=64 UTF-8 bytes on .resolveReference field locally.
        XCTAssertThrowsError(
            try ArcaReadCodec.encodeQuery(.resolveReference(componentId: compId, field: "")),
            "Empty resolveReference field must throw ArcaError"
        ) { error in
            guard case ArcaError.invalidCbor = error else {
                XCTFail("Expected ArcaError.invalidCbor, got \(error)")
                return
            }
        }
        XCTAssertThrowsError(
            try ArcaReadCodec.encodeQuery(
                .resolveReference(componentId: compId, field: String(repeating: "a", count: 65))
            ),
            "65-byte resolveReference field must throw ArcaError"
        ) { error in
            guard case ArcaError.invalidCbor = error else {
                XCTFail("Expected ArcaError.invalidCbor, got \(error)")
                return
            }
        }
        let valid64 = try ArcaReadCodec.encodeQuery(
            .resolveReference(componentId: compId, field: String(repeating: "a", count: 64))
        )
        XCTAssertFalse(valid64.isEmpty)

        // Disconnected client.readQuery(.resolveReference(..., field: "")) must fail locally in encodeQuery
        // with ArcaError.invalidCbor before attempting any wire request!
        let disconnectedDoc = try ArcaId(repeatingNonZero: 0x62)
        let disconnectedScope = try ArcaId(repeatingNonZero: 0x63)
        let disconnectedClient = ArcaThinClient(documentId: disconnectedDoc, scopeId: disconnectedScope)
        do {
            _ = try await disconnectedClient.readQuery(.resolveReference(componentId: compId, field: ""))
            XCTFail("Disconnected readQuery with empty field must throw")
        } catch let error as ArcaError {
            guard case .invalidCbor = error else {
                XCTFail("Expected local ArcaError.invalidCbor before wire send, got \(error)")
                return
            }
        }

        // B1: Custom 131 manifest `app.styled-block@1` with `record` value_schema key `"backgroundColor"` (camelCase).
        let styledBlockManifest: ArcaMarkValue = .map([
            ("manifest_format", .int(1)),
            ("type_id", .text("app.styled-block")),
            ("schema_version", .int(1)),
            ("state_profile", .text("core.generic.v1")),
            (
                "fields",
                .map([
                    (
                        "style",
                        .map([
                            ("kind", .text("profile_state")),
                            ("state_class", .text("replicated")),
                            ("required", .bool(false)),
                            ("immutable", .bool(false)),
                            (
                                "value_schema",
                                .map([
                                    ("type", .text("record")),
                                    (
                                        "fields",
                                        .map([
                                            (
                                                "backgroundColor",
                                                .map([
                                                    ("optional", .bool(true)),
                                                    ("schema", .map([("type", .text("text")), ("max_bytes", .int(32))])),
                                                ])
                                            ),
                                        ])
                                    ),
                                ])
                            ),
                        ])
                    ),
                ])
            ),
            ("slots", .map([])),
            (
                "commands",
                .array([
                    .map([
                        ("name", .text("create")),
                        ("runtime_command", .text("CreateComponent")),
                        ("atomic", .bool(true)),
                    ]),
                ])
            ),
            ("anchors", .array([])),
            ("capabilities", .array([])),
            ("migration_policy", .text("explicit_only")),
        ])

        // Reapply-plan round-trip with camelCase record field key `"backgroundColor"`.
        let predDoc = try ArcaId(repeatingNonZero: 0x64)
        let predScope = try ArcaId(repeatingNonZero: 0x65)
        let succDoc = try ArcaId(repeatingNonZero: 0x66)
        let succScope = try ArcaId(repeatingNonZero: 0x67)
        let predHash = try ArcaStateHash(bytes: [UInt8](repeating: 0x68, count: 32))
        let plan = ArcaSuccessorReapplyPlan(
            planFormatVersion: 1,
            predecessorDocumentId: predDoc,
            predecessorScopeId: predScope,
            predecessorStateHash: predHash,
            successorDocumentId: succDoc,
            successorScopeId: succScope,
            sourceChangeIds: [],
            steps: [.appendRegistryDefinitions(definitions: [styledBlockManifest])],
            skipped: []
        )
        let encodedPlan = try ArcaReapplyPlanCodec.encodePlan(plan)
        XCTAssertEqual(try ArcaReapplyPlanCodec.decodePlan(encodedPlan), plan)

        // Live relay effectiveRegistry() with `"backgroundColor"` record field key.
        let relay = try LiveRelayProcess.start(documentId: predDoc, scopeId: predScope)
        defer { relay.stop() }
        let client = ArcaThinClient(documentId: predDoc, scopeId: predScope)
        _ = try await client.connect(url: relay.url)
        defer { Task { await client.disconnect() } }

        _ = try await client.executeStep(.appendRegistryDefinitions(definitions: [styledBlockManifest]))
        let eff = try await client.effectiveRegistry()
        XCTAssertEqual(eff.count, 25)
        XCTAssertTrue(eff.contains(where: { $0.typeId == "app.styled-block" && $0.schemaVersion == 1 }))
        await client.disconnect()
    }
    #endif

    private static func decodeCatalogReadQuery(_ data: Data) throws -> ArcaReadQuery {
        let root = try ArcaCborCodec.decodeRoot(data)
        guard case .array(let items) = root, let first = items.first, case .uint(let tag) = first else {
            throw ArcaError.invalidCbor("read-query must be a tagged CBOR array")
        }
        func requireId16(_ value: ArcaCborCodec.Value, _ label: String) throws -> ArcaId {
            guard case .bytes(let raw) = value, raw.count == 16 else {
                throw ArcaError.invalidCbor("\(label) must be a 16-byte string")
            }
            return try ArcaId(data: raw)
        }
        func requireText(_ value: ArcaCborCodec.Value, _ label: String) throws -> String {
            guard case .text(let s) = value else {
                throw ArcaError.invalidCbor("\(label) must be text")
            }
            return s
        }
        switch tag {
        case 1:
            guard items.count == 2 else {
                throw ArcaError.invalidCbor("component query expects 2 elements")
            }
            return .component(try requireId16(items[1], "component_id"))
        case 2:
            guard items.count == 2, case .array(let targetItems) = items[1],
                  let targetFirst = targetItems.first, case .uint(let targetTag) = targetFirst else {
                throw ArcaError.invalidCbor("children query expects tagged placement target")
            }
            if targetTag == 0 && targetItems.count == 1 {
                return .children(.scopeRoot)
            }
            if targetTag == 1 && targetItems.count == 3 {
                return .children(.slot(
                    parent: try requireId16(targetItems[1], "slot parent"),
                    slot: try requireText(targetItems[2], "slot name")
                ))
            }
            throw ArcaError.invalidCbor("unknown placement target tag \(targetTag)")
        case 3:
            guard items.count == 2 else {
                throw ArcaError.invalidCbor("text query expects 2 elements")
            }
            return .text(try requireId16(items[1], "text_id"))
        case 4:
            guard items.count == 1 else {
                throw ArcaError.invalidCbor("commentIds query expects 1 element")
            }
            return .commentIds
        case 5:
            guard items.count == 2 else {
                throw ArcaError.invalidCbor("comment query expects 2 elements")
            }
            return .comment(try requireId16(items[1], "comment_id"))
        case 6:
            guard items.count == 1 else {
                throw ArcaError.invalidCbor("rootTexts query expects 1 element")
            }
            return .rootTexts
        case 7:
            guard items.count == 3 else {
                throw ArcaError.invalidCbor("resolveReference query expects 3 elements")
            }
            return .resolveReference(
                componentId: try requireId16(items[1], "resolveReference component_id"),
                field: try requireText(items[2], "resolveReference field")
            )
        case 8:
            guard items.count == 1 else {
                throw ArcaError.invalidCbor("effectiveRegistry query expects 1 element")
            }
            return .effectiveRegistry
        case 9:
            guard items.count == 1 else {
                throw ArcaError.invalidCbor("scopePolicy query expects 1 element")
            }
            return .scopePolicy
        case 13:
            guard items.count == 1 else {
                throw ArcaError.invalidCbor("placementDiagnostics query expects 1 element")
            }
            return .placementDiagnostics
        default:
            throw ArcaError.invalidCbor("unknown read-query tag \(tag)")
        }
    }

    func testCatalogParityV1GoldensReadViewsDecodeWithoutFFI() throws {
        let goldens = try Self.loadJSONObject("tests/conformance/vectors/catalog-parity-v1-goldens.json")
        let formatVersion = try XCTUnwrap(goldens["format_version"] as? Int)
        XCTAssertEqual(formatVersion, 1)

        let families = try XCTUnwrap(goldens["families"] as? [[String: Any]])
        XCTAssertEqual(families.count, 51)

        var totalChanges = 0
        var totalReads = 0
        var totalTableProjections = 0
        var totalChartProjections = 0
        var totalChartProjectionErrors = 0
        var seenQueryTags = Set<UInt64>()

        for family in families {
            let familyId = try XCTUnwrap(family["id"] as? String)
            _ = try ArcaId(hex: try XCTUnwrap(family["document_id_hex"] as? String))
            _ = try ArcaId(hex: try XCTUnwrap(family["scope_id_hex"] as? String))

            let changes = try XCTUnwrap(family["changes"] as? [[String: Any]])
            XCTAssertFalse(changes.isEmpty, "family \(familyId) must have changes")

            var expectedChangeIds = Set<String>()
            for change in changes {
                let changeLabel = try XCTUnwrap(change["id"] as? String)
                let expectedChangeId = try XCTUnwrap(change["change_id"] as? String)
                let cborHex = try XCTUnwrap(change["canonical_cbor_hex"] as? String)
                let cborBytes = try Self.hexData(cborHex)
                let computed = ArcaWireFrame.computeChangeId(cborBytes)
                XCTAssertEqual(
                    computed.hex,
                    expectedChangeId,
                    "family \(familyId) change \(changeLabel) ChangeId mismatch"
                )
                expectedChangeIds.insert(expectedChangeId)
                totalChanges += 1
            }

            let blobHex = try XCTUnwrap(family["snapshot_blob_hex"] as? String)
            let blobBytes = try Self.hexData(blobHex)
            let coverage = try ArcaHostCommandCodec.snapshotCoverage(ofSnapshot: blobBytes)
            XCTAssertTrue(coverage.quarantined.isEmpty, "family \(familyId) must not have quarantined changes")
            XCTAssertEqual(
                coverage.actorClock.count,
                changes.count,
                "family \(familyId) actor_clock count mismatch"
            )
            XCTAssertEqual(
                Set(coverage.actorClock.values.map(\.hex)),
                expectedChangeIds,
                "family \(familyId) actor_clock change IDs mismatch"
            )

            let reads = try XCTUnwrap(family["reads"] as? [[String: Any]])
            XCTAssertFalse(reads.isEmpty, "family \(familyId) must include reads")
            for read in reads {
                let readId = try XCTUnwrap(read["id"] as? String)
                let queryBytes = try Self.hexData(try XCTUnwrap(read["query_cbor_hex"] as? String))
                let viewBytes = try Self.hexData(try XCTUnwrap(read["view_cbor_hex"] as? String))

                let query = try Self.decodeCatalogReadQuery(queryBytes)
                let reencoded = try ArcaReadCodec.encodeQuery(query)
                XCTAssertEqual(
                    reencoded,
                    queryBytes,
                    "family \(familyId) read \(readId) query round-trip mismatch"
                )

                switch query {
                case .component(let componentId):
                    seenQueryTags.insert(1)
                    let view = try ArcaReadCodec.decodeComponentView(viewBytes)
                    XCTAssertEqual(view.componentId, componentId, "family \(familyId) read \(readId)")
                case .children:
                    seenQueryTags.insert(2)
                    _ = try ArcaReadCodec.decodeChildren(viewBytes)
                case .text(let textId):
                    seenQueryTags.insert(3)
                    let view = try ArcaReadCodec.decodeTextView(viewBytes)
                    XCTAssertEqual(view.textId, textId, "family \(familyId) read \(readId)")
                case .commentIds:
                    seenQueryTags.insert(4)
                    _ = try ArcaReadCodec.decodeCommentIds(viewBytes)
                case .comment(let commentId):
                    seenQueryTags.insert(5)
                    let view = try ArcaReadCodec.decodeCommentView(viewBytes)
                    XCTAssertEqual(view.commentId, commentId, "family \(familyId) read \(readId)")
                case .rootTexts:
                    seenQueryTags.insert(6)
                    _ = try ArcaReadCodec.decodeRootTexts(viewBytes)
                case .resolveReference:
                    seenQueryTags.insert(7)
                    _ = try ArcaReadCodec.decodeReferenceResolution(viewBytes)
                case .effectiveRegistry:
                    seenQueryTags.insert(8)
                    let entries = try ArcaReadCodec.decodeEffectiveRegistry(viewBytes)
                    XCTAssertGreaterThanOrEqual(
                        entries.count,
                        24,
                        "family \(familyId) read \(readId) effectiveRegistry count"
                    )
                case .scopePolicy:
                    seenQueryTags.insert(9)
                    _ = try ArcaReadCodec.decodeScopePolicyView(viewBytes)
                case .subtree:
                    seenQueryTags.insert(10)
                    _ = try ArcaReadCodec.decodeSubtreeView(viewBytes)
                case .document:
                    seenQueryTags.insert(11)
                    _ = try ArcaReadCodec.decodeDocumentView(viewBytes)
                case .batch:
                    seenQueryTags.insert(12)
                    _ = try ArcaReadCodec.decodeReadBatchView(viewBytes)
                case .anchorAt(let textId, _, let association):
                    seenQueryTags.insert(14)
                    _ = try ArcaReadCodec.decodeTextAnchor(viewBytes, textId: textId, association: association)
                case .resolveAnchor:
                    seenQueryTags.insert(15)
                    _ = try ArcaReadCodec.decodeResolvedAnchor(viewBytes)
                case .placementDiagnostics:
                    seenQueryTags.insert(13)
                    _ = try ArcaReadCodec.decodePlacementDiagnosticsView(viewBytes)
                }
                totalReads += 1
            }

            if let tableProjections = family["table_projections"] as? [[String: Any]] {
                for tp in tableProjections {
                    let compId = try ArcaId(hex: try XCTUnwrap(tp["component_id_hex"] as? String))
                    let projBytes = try Self.hexData(try XCTUnwrap(tp["projection_cbor_hex"] as? String))
                    let decoded = try ArcaCborCodec.decodeTableProjectionV1(projBytes)
                    XCTAssertEqual(decoded.componentId, compId, "family \(familyId) table_projection componentId")
                    XCTAssertFalse(decoded.fields.isEmpty, "family \(familyId) table_projection fields")
                    totalTableProjections += 1
                }
            }

            if let chartProjections = family["chart_projections"] as? [[String: Any]] {
                for cp in chartProjections {
                    let compId = try ArcaId(hex: try XCTUnwrap(cp["component_id_hex"] as? String))
                    let projBytes = try Self.hexData(try XCTUnwrap(cp["projection_cbor_hex"] as? String))
                    let decoded = try ArcaCborCodec.decodeChartProjectionV1(projBytes)
                    XCTAssertEqual(decoded.componentId, compId, "family \(familyId) chart_projection componentId")
                    XCTAssertFalse(decoded.points.isEmpty, "family \(familyId) chart_projection points")
                    totalChartProjections += 1
                }
            }

            if let chartErrors = family["chart_projection_errors"] as? [[String: Any]] {
                for ce in chartErrors {
                    _ = try ArcaId(hex: try XCTUnwrap(ce["component_id_hex"] as? String))
                    let expectedError = try XCTUnwrap(ce["expected_error"] as? String)
                    XCTAssertEqual(expectedError, "InvalidRange", "family \(familyId) chart_projection_error")
                    totalChartProjectionErrors += 1
                }
            }
        }

        XCTAssertGreaterThanOrEqual(totalChanges, 165)
        XCTAssertGreaterThanOrEqual(totalReads, 100)
        XCTAssertEqual(seenQueryTags, Set<UInt64>(1...9))
        XCTAssertGreaterThanOrEqual(totalTableProjections, 1)
        XCTAssertGreaterThanOrEqual(totalChartProjections, 1)
        XCTAssertGreaterThanOrEqual(totalChartProjectionErrors, 1)
    }

    // MARK: - RM7b: Error Code Parity & Order-Independent ArcaMarkValue.map Equality (SW8)

    func testRM7bErrorCodeParityExhaustiveTableAndConnectorErrors() throws {
        // 1. Exhaustive (status, subcode) -> Rust CollabError::code() / TypeScript ArcaError.code table
        //    covering every status code and subcode in schemas/native-abi-v1.json.
        let expectedStatusSubcodeTable: [(status: UInt32, subcode: UInt32, codeName: String, message: String, expectedCode: String)] = [
            (0, 0, "Ok", "ok", "Ok"),
            (1, 0, "NullPointer", "null pointer", "NullPointer"),
            (2, 0, "InvalidId", "invalid id", "InvalidIdLength"),
            (2, 1, "InvalidId", "invalid id", "InvalidHexLength"),
            (2, 2, "InvalidId", "invalid id", "InvalidHexCharacter"),
            (3, 0, "InvalidUtf8", "invalid utf-8", "InvalidUtf8"),
            (4, 0, "RuntimeError", "runtime error", "RuntimeError"),
            (7, 0, "InvalidArgument", "invalid argument", "InvalidArgument"),
            (8, 0, "InvalidRange", "invalid range or unknown target", "InvalidRange"),
            (8, 1, "InvalidRange", "invalid range or unknown target", "UnknownChange"),
            (8, 2, "InvalidRange", "invalid range or unknown target", "UnknownAtom"),
            (9, 0, "InvalidAnchor", "invalid anchor", "InvalidAnchor"),
            (10, 0, "PendingDependencies", "pending dependencies", "PendingDependencies"),
            (11, 0, "UnsupportedUndo", "unsupported undo", "UnsupportedUndo"),
            (11, 1, "UnsupportedUndo", "unsupported undo", "UndoUnavailable"),
            (11, 2, "UnsupportedUndo", "unsupported undo", "UndoUnavailable"),
            (11, 3, "UnsupportedUndo", "unsupported undo", "UndoUnavailable"),
            (11, 4, "UnsupportedUndo", "unsupported undo", "UndoUnavailable"),
            (11, 5, "UnsupportedUndo", "unsupported undo", "UndoUnavailable"),
            (11, 6, "UnsupportedUndo", "unsupported undo", "UndoUnavailable"),
            (11, 7, "UnsupportedUndo", "unsupported undo", "UndoUnavailable"),
            (12, 0, "StaleTransaction", "stale transaction", "StaleTransaction"),
            (12, 1, "StaleTransaction", "stale transaction", "PreconditionFailed"),
            (12, 2, "StaleTransaction", "stale transaction", "DocumentSealed"),
            (13, 0, "UnknownTransaction", "unknown transaction", "UnknownTransaction"),
            (14, 0, "EmptyTransaction", "empty transaction", "EmptyOperations"),
            (14, 1, "EmptyTransaction", "empty transaction", "EmptyInsertRun"),
            (15, 0, "LimitExceeded", "limit exceeded", "LimitExceeded"),
            (16, 0, "AllocationFailed", "allocation failed", "AllocationFailed"),
            (17, 0, "UnsupportedArtifactVersion", "unsupported artifact version", "UnsupportedArtifactVersion"),
            (18, 0, "InvalidSnapshot", "invalid snapshot", "InvalidSnapshot"),
            (19, 0, "CodecError", "codec error", "Codec"),
            (20, 0, "StructuralError", "structural error", "Structural"),
            (20, 1, "StructuralError", "structural error", "InvalidActorSequence"),
            (20, 2, "StructuralError", "structural error", "InvalidOperationIndex"),
            (20, 3, "StructuralError", "structural error", "ActorFork"),
            (21, 1, "RevisionMismatch", "revision mismatch", "StaleProjectionRevision"),
            (21, 2, "RevisionMismatch", "revision mismatch", "ProjectionInstanceMismatch"),
            (21, 3, "RevisionMismatch", "revision mismatch", "ResyncRequired"),
            (21, 4, "RevisionMismatch", "revision mismatch", "ResyncRequired"),
            (21, 5, "RevisionMismatch", "revision mismatch", "ResyncRequired"),
            (21, 6, "RevisionMismatch", "revision mismatch", "ResyncRequired"),
            (22, 1, "ActorExhausted", "actor sequence or revision exhausted", "ActorSequenceExhausted"),
            (22, 2, "ActorExhausted", "actor sequence or revision exhausted", "RevisionExhausted"),
            // All 12 ComponentKernelError codes:
            (23, 1, "ComponentKernelError", "component kernel error", "ComponentDefinitionConflict"),
            (23, 2, "ComponentKernelError", "component kernel error", "UnsupportedComponentVersion"),
            (23, 3, "ComponentKernelError", "component kernel error", "UnsupportedStateProfile"),
            (23, 4, "ComponentKernelError", "component kernel error", "InvalidComponentDefinition"),
            (23, 5, "ComponentKernelError", "component kernel error", "InvalidComponentEnvelope"),
            (23, 6, "ComponentKernelError", "component kernel error", "OwnershipConflict"),
            (23, 7, "ComponentKernelError", "component kernel error", "InvalidComponentReference"),
            (24, 8, "InvalidComponentPlacement", "invalid component placement", "InvalidComponentPlacement"),
            (24, 0, "InvalidComponentPlacement", "invalid component placement", "InvalidComponentPlacement"),
            (25, 9, "ComponentTombstoned", "component tombstoned", "ComponentTombstoned"),
            (25, 0, "ComponentTombstoned", "component tombstoned", "ComponentTombstoned"),
            (23, 10, "ComponentKernelError", "component kernel error", "MigrationUnavailable"),
            (23, 11, "ComponentKernelError", "component kernel error", "ComponentRegistryMismatch"),
            (23, 12, "ComponentKernelError", "component kernel error", "ComponentLimitExceeded"),
            (26, 0, "AuthoringReconciliationRequired", "authoring reconciliation required", "AuthoringReconciliationRequired"),
            (27, 0, "HandleBusy", "runtime handle is busy", "HandleBusy"),
            (28, 0, "HandlePoisoned", "runtime handle is poisoned", "HandlePoisoned"),
            (255, 0, "Panic", "panic across ffi boundary", "Panic"),
        ]

        for entry in expectedStatusSubcodeTable {
            let detail = ArcaErrorDetailInfo(
                status: entry.status,
                codeName: entry.codeName,
                message: entry.message,
                subcode: entry.subcode,
                primaryValue: 0,
                secondaryValue: 0
            )
            XCTAssertEqual(
                detail.code,
                entry.expectedCode,
                "ArcaErrorDetailInfo.code mismatch for status=\(entry.status) subcode=\(entry.subcode)"
            )
            XCTAssertEqual(
                ArcaError.abiError(detail).code,
                entry.expectedCode,
                "ArcaError.abiError.code mismatch for status=\(entry.status) subcode=\(entry.subcode)"
            )
        }

        // Verify all LimitExceeded subcodes 1..=23, ArtifactVersion 1..=7, InvalidSnapshot 1..=13.
        for subcode: UInt32 in 1...23 {
            let detail = ArcaErrorDetailInfo(
                status: 15, codeName: "LimitExceeded", message: "limit exceeded",
                subcode: subcode, primaryValue: 0, secondaryValue: 0
            )
            XCTAssertEqual(detail.code, "LimitExceeded", "limit subcode \(subcode)")
        }
        for subcode: UInt32 in 1...7 {
            let detail = ArcaErrorDetailInfo(
                status: 17, codeName: "UnsupportedArtifactVersion", message: "unsupported artifact version",
                subcode: subcode, primaryValue: 0, secondaryValue: 0
            )
            XCTAssertEqual(detail.code, "UnsupportedArtifactVersion", "artifact subcode \(subcode)")
        }
        for subcode: UInt32 in 1...13 {
            let detail = ArcaErrorDetailInfo(
                status: 18, codeName: "InvalidSnapshot", message: "invalid snapshot",
                subcode: subcode, primaryValue: 0, secondaryValue: 0
            )
            XCTAssertEqual(detail.code, "InvalidSnapshot", "snapshot subcode \(subcode)")
        }

        // Explicitly confirm Codec (not CodecError) and Structural (not StructuralError).
        XCTAssertNotEqual(
            ArcaErrorDetailInfo(status: 19, codeName: "CodecError", message: "codec error", subcode: 0, primaryValue: 0, secondaryValue: 0).code,
            "CodecError"
        )
        XCTAssertNotEqual(
            ArcaErrorDetailInfo(status: 20, codeName: "StructuralError", message: "structural error", subcode: 0, primaryValue: 0, secondaryValue: 0).code,
            "StructuralError"
        )

        // 2. Identifier & Hash constructor errors distinguish InvalidIdLength, InvalidHexLength, InvalidHexCharacter, InvalidArgument.
        XCTAssertThrowsError(try ArcaId(bytes: [0x01, 0x02])) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidIdLength")
        }
        XCTAssertThrowsError(try ArcaId(hex: "abcd")) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidHexLength")
        }
        XCTAssertThrowsError(try ArcaId(hex: String(repeating: "g", count: 32))) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidHexCharacter")
        }
        XCTAssertThrowsError(try ArcaId(repeatingNonZero: 0)) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidArgument")
        }
        XCTAssertThrowsError(try ArcaStateHash(bytes: [0x01])) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidIdLength")
        }

        // 3. Connector-level ArcaError cases.
        XCTAssertEqual(ArcaError.runtimeDisposed.code, "RuntimeDisposed")
        XCTAssertEqual(ArcaError.invalidCbor("malformed payload").code, "InvalidCbor")
        XCTAssertEqual(ArcaError.disconnected("socket closed").code, "Disconnected")
        XCTAssertEqual(
            ArcaError.definitionKeyConflict(typeId: "com.example.card", schemaVersion: 1, hashes: [.zero]).code,
            "DefinitionKeyConflict"
        )
        XCTAssertEqual(
            ArcaError.unsupportedComponentVersion(typeId: "com.example.card", schemaVersion: 2).code,
            "UnsupportedComponentVersion"
        )
        XCTAssertEqual(
            ArcaError.abiVersionMismatch(found: ArcaAbiVersion(major: 1, minor: 0), requiredMajor: 1, requiredMinor: 2).code,
            "UnsupportedArtifactVersion"
        )
        XCTAssertEqual(
            ArcaError.abiLayoutMismatch(
                library: ArcaAbiLayoutInfo(commandSize: 1, commitResultSize: 1),
                header: ArcaAbiLayoutInfo(commandSize: 2, commitResultSize: 2)
            ).code,
            "UnsupportedArtifactVersion"
        )
        XCTAssertEqual(
            ArcaError.relayRejected(try ArcaWireNack(code: "DocumentSealed", diagnostic: "sealed")).code,
            "DocumentSealed"
        )
        XCTAssertEqual(
            ArcaError.relayRejected(try ArcaWireNack(code: "LimitExceeded", diagnostic: "too big")).code,
            "LimitExceeded"
        )
        XCTAssertEqual(
            ArcaError.conformanceFailure("StateHashDiverged: local=aa server=bb").code,
            "StateHashDiverged"
        )
        XCTAssertEqual(
            ArcaError.invalidIdentifier("DocumentScopeMismatch: document mismatch").code,
            "DocumentScopeMismatch"
        )
        XCTAssertEqual(
            ArcaError.invalidCbor("RelayHandshakeFailed: unexpected handshake frame").code,
            "RelayHandshakeFailed"
        )
        XCTAssertEqual(
            ArcaError.invalidCbor("InvalidArgument: field-name must be 1..64 bytes").code,
            "InvalidArgument"
        )
        XCTAssertEqual(
            ArcaError.invalidCbor("InvalidState: catch-up already running").code,
            "InvalidState"
        )
    }

    func testRM7bMarkValueMapOrderIndependentEquality() {
        let mapA = ArcaMarkValue.map([
            ("a", .int(1)),
            ("b", .map([
                ("x", .bool(true)),
                ("y", .bool(false)),
            ])),
        ])
        let mapB = ArcaMarkValue.map([
            ("b", .map([
                ("y", .bool(false)),
                ("x", .bool(true)),
            ])),
            ("a", .int(1)),
        ])
        XCTAssertEqual(mapA, mapB)

        // Different UTF-8 key lengths (RFC 8949 deterministic CBOR text-key order) + Unicode keys
        let mapLengthA = ArcaMarkValue.map([
            ("longer", .text("v1")),
            ("a", .int(1)),
            ("é", .bool(true)),
            ("bb", .int(2)),
        ])
        let mapLengthB = ArcaMarkValue.map([
            ("bb", .int(2)),
            ("é", .bool(true)),
            ("longer", .text("v1")),
            ("a", .int(1)),
        ])
        XCTAssertEqual(mapLengthA, mapLengthB)

        // Differing values return false
        let mapDiffVal = ArcaMarkValue.map([
            ("b", .map([
                ("y", .bool(true)),
                ("x", .bool(true)),
            ])),
            ("a", .int(1)),
        ])
        XCTAssertNotEqual(mapA, mapDiffVal)

        // Differing lengths return false
        let mapShort = ArcaMarkValue.map([("a", .int(1))])
        XCTAssertNotEqual(mapA, mapShort)

        // Duplicate-key vs distinct-key maps return false
        let dupMap = ArcaMarkValue.map([("a", .int(1)), ("a", .int(1))])
        let distinctMap = ArcaMarkValue.map([("a", .int(1)), ("b", .int(1))])
        XCTAssertNotEqual(dupMap, distinctMap)
        XCTAssertNotEqual(dupMap, mapShort)

        // Duplicate keys preserve relative order under stable sort
        let dupOrder1 = ArcaMarkValue.map([("a", .int(1)), ("a", .int(2))])
        let dupOrder2 = ArcaMarkValue.map([("a", .int(2)), ("a", .int(1))])
        XCTAssertNotEqual(dupOrder1, dupOrder2)
        XCTAssertEqual(dupOrder1, ArcaMarkValue.map([("a", .int(1)), ("a", .int(2))]))
    }

    @MainActor
    private func waitUntil(
        description: String,
        timeout: TimeInterval = 5.0,
        predicate: @MainActor () -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while !predicate() && Date() < deadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        guard predicate() else {
            throw ArcaError.conformanceFailure("Timed out waiting for \(description)")
        }
    }

    // MARK: - AUTH2 Room Ticket Authentication (SPEC-013)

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
        expiresAt: Int64,
        tokenId: String? = nil
    ) throws -> String {
        let headerObj: [String: Any] = ["alg": "HS256", "typ": "JWT"]
        var claimsObj: [String: Any] = [
            "sub": subject,
            "doc": documentId.hex,
            "scope": scopeId.hex,
            "perms": perms,
            "exp": expiresAt,
        ]
        if let tokenId {
            claimsObj["jti"] = tokenId
        }
        let headerData = try JSONSerialization.data(withJSONObject: headerObj, options: [.sortedKeys])
        let claimsData = try JSONSerialization.data(withJSONObject: claimsObj, options: [.sortedKeys])
        let signingInput = "\(base64UrlNoPad(headerData)).\(base64UrlNoPad(claimsData))"
        let key = SymmetricKey(data: Data(secret.utf8))
        let mac = HMAC<SHA256>.authenticationCode(for: Data(signingInput.utf8), using: key)
        return "\(signingInput).\(base64UrlNoPad(Data(mac)))"
    }

    func testAUTH2RoomTicketValidationAndRequestHeadersNeverLeakRawToken() throws {
        let url = try XCTUnwrap(URL(string: "ws://127.0.0.1:9000"))
        let unauthReq = try ArcaRoomTicket.makeWebSocketRequest(url: url, ticket: nil)
        XCTAssertEqual(unauthReq.value(forHTTPHeaderField: "Sec-WebSocket-Protocol"), "arcanine.v4")
        XCTAssertNil(unauthReq.value(forHTTPHeaderField: "Authorization"))

        let sampleJwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1MSJ9.abcDEF_123-xyz"
        let authReq = try ArcaRoomTicket.makeWebSocketRequest(url: url, ticket: sampleJwt)
        XCTAssertEqual(authReq.value(forHTTPHeaderField: "Sec-WebSocket-Protocol"), "arcanine.v4")
        XCTAssertEqual(authReq.value(forHTTPHeaderField: "Authorization"), "Bearer \(sampleJwt)")
        XCTAssertNil(authReq.url?.query)

        let badTokens = [
            "",
            "not-a-jwt-secret-sentinel",
            "only.two-secret-sentinel",
            "a.b.c.d-secret-sentinel",
            "a..c-secret-sentinel",
            "eyJhbGci.eyJzdWIi.sig with space secret-sentinel",
            "eyJhbGci.eyJzdWIi.sig\nnewline-secret-sentinel",
            "eyJhbGci.eyJzdWIi.sig==padding-secret-sentinel",
            "a.b." + String(repeating: "x", count: 8200),
        ]

        for bad in badTokens {
            do {
                _ = try ArcaRoomTicket.makeWebSocketRequest(url: url, ticket: bad)
                XCTFail("Expected InvalidRoomTicket for malformed token")
            } catch let err as ArcaError {
                XCTAssertEqual(err.code, "InvalidRoomTicket")
                if !bad.isEmpty {
                    XCTAssertFalse(err.description.contains(bad), "Error description must never echo raw token")
                    XCTAssertFalse(err.description.contains("secret-sentinel"), "Error description must never leak token contents")
                }
            }
        }
    }

    #if os(macOS)
    func testAUTH2ThinClientLiveRelayAuthAndPermissions() async throws {
        let docId = ArcaId(repeating: 0xa1)
        let scopeId = ArcaId(repeating: 0xa2)
        let wrongDocId = ArcaId(repeating: 0xa3)
        let secret = "arcanine-auth2-swift-client-live-test-secret-32bytes!"
        let nowSec = Int64(Date().timeIntervalSince1970)

        let relay = try LiveRelayProcess.start(
            documentId: docId,
            scopeId: scopeId,
            extraArguments: [
                "--require-auth",
                "--auth-hs256-secret-env", "ARCANINE_TEST_SWIFT_CLIENT_SECRET",
            ],
            environment: ["ARCANINE_TEST_SWIFT_CLIENT_SECRET": secret]
        )
        defer { relay.stop() }

        let rwTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swift-thin-rw",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read", "write"],
            expiresAt: nowSec + 300
        )
        let roTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swift-thin-ro",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read"],
            expiresAt: nowSec + 300
        )
        let wrongDocTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swift-thin-wrong",
            documentId: wrongDocId,
            scopeId: scopeId,
            perms: ["read", "write"],
            expiresAt: nowSec + 300
        )

        // 1. Missing ticket -> fails cleanly without raw token leakage.
        let unauthClient = ArcaThinClient(documentId: docId, scopeId: scopeId)
        do {
            _ = try await unauthClient.connect(url: relay.url)
            XCTFail("Expected unauthenticated ArcaThinClient connect to fail")
        } catch let err as ArcaError {
            XCTAssertTrue(
                err.code == "Unauthorized" || err.code == "Disconnected",
                "Expected Unauthorized or Disconnected, got \(err.code)"
            )
        }

        // 2. Valid read+write ticket via Authorization: Bearer -> connects, writes, reads back!
        final class ProviderCounter: @unchecked Sendable {
            private let lock = NSLock()
            private var count = 0
            func next() -> Int {
                lock.lock()
                defer { lock.unlock() }
                count += 1
                return count
            }
            var value: Int {
                lock.lock()
                defer { lock.unlock() }
                return count
            }
        }
        let counter = ProviderCounter()
        let rwClient = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                _ = counter.next()
                return rwTicket
            }
        )
        let snap = try await rwClient.connect(url: relay.url)
        XCTAssertEqual(snap.status, .connected)
        XCTAssertEqual(counter.value, 1)

        let created = try await rwClient.executeStep(.createRootText)
        let textId = try XCTUnwrap(created.created.first?.id)
        _ = try await rwClient.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "swift thin auth ok"))
        let view = try await rwClient.readText(textId)
        XCTAssertEqual(view.visible, "swift thin auth ok")

        // Reconnect invokes dynamic ticketProvider a second time.
        _ = try await rwClient.connect(url: relay.url)
        XCTAssertEqual(counter.value, 2)
        await rwClient.disconnect()

        // 3. Wrong-document ticket -> rejected with Forbidden.
        let wrongClient = ArcaThinClient(documentId: docId, scopeId: scopeId)
        do {
            _ = try await wrongClient.connect(url: relay.url, ticket: wrongDocTicket)
            XCTFail("Expected wrong-document ticket to be rejected with Forbidden")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden")
            XCTAssertFalse(err.description.contains(wrongDocTicket))
        }

        // 4. Read-only ticket -> reads succeed, writes rejected with Forbidden.
        let roClient = ArcaThinClient(documentId: docId, scopeId: scopeId)
        _ = try await roClient.connect(url: relay.url, ticket: roTicket)
        let roView = try await roClient.readText(textId)
        XCTAssertEqual(roView.visible, "swift thin auth ok")
        do {
            _ = try await roClient.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "blocked"))
            XCTFail("Expected read-only thin client write to fail with Forbidden")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden")
        }
        await roClient.disconnect()
    }
    #endif

    // MARK: - S1: Automatic Backoff Reconnection, JWT Room Ticket Refresh & Store Auto-Rehydration

    private final class AtomicBox<Value>: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: Value

        init(_ initial: Value) {
            self.storage = initial
        }

        func read<T>(_ body: (Value) -> T) -> T {
            lock.lock()
            defer { lock.unlock() }
            return body(storage)
        }

        func mutate<T>(_ body: (inout Value) -> T) -> T {
            lock.lock()
            defer { lock.unlock() }
            return body(&storage)
        }
    }

    private final class LocalMultiConnectionWebSocketServer: @unchecked Sendable {
        let url: URL
        private let listener: NWListener
        private let acceptTask: Task<Void, Never>
        private let headersBox: AtomicBox<[String?]>
        private let connectionCountBox: AtomicBox<Int>

        private init(
            url: URL,
            listener: NWListener,
            acceptTask: Task<Void, Never>,
            headersBox: AtomicBox<[String?]>,
            connectionCountBox: AtomicBox<Int>
        ) {
            self.url = url
            self.listener = listener
            self.acceptTask = acceptTask
            self.headersBox = headersBox
            self.connectionCountBox = connectionCountBox
        }

        deinit {
            stop()
        }

        var authorizationHeaders: [String?] {
            headersBox.read { $0 }
        }

        var acceptedConnectionCount: Int {
            connectionCountBox.read { $0 }
        }

        func stop() {
            acceptTask.cancel()
            listener.cancel()
        }

        static func start(
            handler: @escaping @Sendable (Int, ScriptedWebSocketConnection) async -> Void
        ) async throws -> LocalMultiConnectionWebSocketServer {
            let queue = DispatchQueue(label: "dev.arca9.thinclient.multimockws.\(UUID().uuidString)")
            let parameters = NWParameters.tcp
            let wsOptions = NWProtocolWebSocket.Options()
            wsOptions.autoReplyPing = true
            let headersBox = AtomicBox<[String?]>([])
            wsOptions.setClientRequestHandler(queue) { subprotocols, headers in
                let authHeader = headers.first { $0.0.lowercased() == "authorization" }?.1
                headersBox.mutate { $0.append(authHeader) }
                return NWProtocolWebSocket.Response(
                    status: .accept,
                    subprotocol: subprotocols.first,
                    additionalHeaders: nil
                )
            }
            parameters.defaultProtocolStack.applicationProtocols.insert(wsOptions, at: 0)
            let listener = try NWListener(using: parameters, on: .any)

            let (connStream, connContinuation) = AsyncStream<ScriptedWebSocketConnection>.makeStream()
            listener.newConnectionHandler = { nwConn in
                connContinuation.yield(ScriptedWebSocketConnection(nwConn, queue: queue))
            }

            let resumedGate = AtomicBox(false)
            let port: UInt16 = try await withCheckedThrowingContinuation { continuation in
                listener.stateUpdateHandler = { state in
                    let shouldResume = resumedGate.mutate { already -> Bool in
                        if already { return false }
                        switch state {
                        case .ready:
                            if let p = listener.port?.rawValue, p > 0 {
                                already = true
                                return true
                            }
                            return false
                        case .failed:
                            already = true
                            return true
                        default:
                            return false
                        }
                    }
                    guard shouldResume else { return }
                    switch state {
                    case .ready:
                        if let p = listener.port?.rawValue, p > 0 {
                            continuation.resume(returning: p)
                        }
                    case .failed(let err):
                        continuation.resume(throwing: err)
                    default:
                        break
                    }
                }
                listener.start(queue: queue)
            }

            let url = try XCTUnwrap(URL(string: "ws://127.0.0.1:\(port)"))
            let connectionCountBox = AtomicBox(0)
            let acceptTask = Task {
                for await conn in connStream {
                    if Task.isCancelled { break }
                    let idx = connectionCountBox.mutate { count -> Int in
                        count += 1
                        return count
                    }
                    Task {
                        await handler(idx, conn)
                    }
                }
            }
            return LocalMultiConnectionWebSocketServer(
                url: url,
                listener: listener,
                acceptTask: acceptTask,
                headersBox: headersBox,
                connectionCountBox: connectionCountBox
            )
        }
    }

    private static func emptyRegistryKeysBytes() -> Data {
        ArcaCborCodec.encodeValue(.array([]))
    }

    private static func encodeVisibleTextViewBytes(
        textId: ArcaId,
        visible: String
    ) -> Data {
        ArcaCborCodec.encodeValue(.array([
            .bytes(textId.data),
            .text(visible),
            .array([]),
            .array([]),
        ]))
    }

    private static func encodeEmptyArrayBytes() -> Data {
        ArcaCborCodec.encodeValue(.array([]))
    }

    private static func encodeIdListBytes(_ ids: [ArcaId]) -> Data {
        ArcaCborCodec.encodeValue(.array(ids.map { .bytes($0.data) }))
    }

    private static func makeCommandResponseFrame(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        changeId: ArcaStateHash?,
        stateHash: ArcaStateHash,
        patchesCbor: Data,
        createdCbor: Data,
        canUndo: Bool,
        canRedo: Bool
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .commandResponse,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .commandResponse(
                changeId: changeId,
                stateHash: stateHash,
                patches: patchesCbor,
                created: createdCbor,
                canUndo: canUndo,
                canRedo: canRedo
            )
        )
    }

    private static func makeReadResponseFrame(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64,
        stateHash: ArcaStateHash,
        viewBytes: Data
    ) -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .readResponse,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .readResponse(stateHash: stateHash, viewBytes: viewBytes)
        )
    }

    private static func makeNackFrame(
        sessionId: ArcaId,
        documentId: ArcaId,
        scopeId: ArcaId,
        requestId: UInt64?,
        code: String,
        diagnostic: String
    ) throws -> ArcaWireFrame {
        ArcaWireFrame(
            frameType: .nack,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: requestId,
            payload: .nack(try ArcaWireNack(code: code, diagnostic: diagnostic))
        )
    }

    func testRoutineTicketExpiryKeepsAnIdleThinClientConnected() async throws {
        let documentId = ArcaId.randomNonZero()
        let scopeId = ArcaId.randomNonZero()
        let renewals = 6
        let server = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                _ = try await Self.acceptServerOpen(
                    on: conn, documentId: documentId, scopeId: scopeId, sessionId: sessionId,
                    stateHash: .randomNonZero()
                )
                guard idx <= renewals else { return }
                try await Task.sleep(for: .milliseconds(40))
                let nack = try Self.makeNackFrame(
                    sessionId: sessionId, documentId: documentId, scopeId: scopeId,
                    requestId: nil, code: "TokenExpired", diagnostic: "room ticket has expired"
                )
                try await conn.sendBinary(try nack.encode())
            } catch {
                await conn.close()
            }
        }
        defer { server.stop() }
        let client = ArcaThinClient(
            documentId: documentId,
            scopeId: scopeId,
            ticketProvider: { "hdr.payload.sig" },
            reconnectPolicy: ArcaThinReconnectPolicy(enabled: true)
        )
        await client.setStableConnectionDuration(.milliseconds(20))
        _ = try await client.connect(url: server.url)
        let deadline = Date().addingTimeInterval(5)
        var snapshot = await client.snapshot()
        while snapshot.reconnectCount < renewals, Date() < deadline {
            if case .failed = snapshot.status { break }
            try await Task.sleep(for: .milliseconds(10))
            snapshot = await client.snapshot()
        }
        XCTAssertEqual(snapshot.status, .connected)
        XCTAssertEqual(snapshot.reconnectCount, renewals)
        await client.disconnect()
    }

    private static func acceptServerOpen(
        on conn: ScriptedWebSocketConnection,
        documentId: ArcaId,
        scopeId: ArcaId,
        sessionId: ArcaId,
        stateHash: ArcaStateHash
    ) async throws -> ArcaWireFrame {
        let openBytes = try await conn.receiveBinary()
        let openFrame = try ArcaWireFrame.decode(openBytes)
        let reqId = try XCTUnwrap(openFrame.requestId)
        let serverOpen = ArcaWireFrame(
            frameType: .serverOpen,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: reqId,
            payload: .serverOpen(
                maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                presence: true,
                stateHash: stateHash,
                registryKeys: emptyRegistryKeysBytes()
            )
        )
        try await conn.sendBinary(try serverOpen.encode())
        return openFrame
    }

    func testS1ReconnectPolicyExponentialBackoffAndOverflowSafety() {
        let defaultPolicy = ArcaThinReconnectPolicy.default
        XCTAssertTrue(defaultPolicy.enabled)
        XCTAssertEqual(defaultPolicy.initialDelayNanoseconds, 100_000_000)
        XCTAssertEqual(defaultPolicy.maxDelayNanoseconds, 5_000_000_000)
        XCTAssertNil(defaultPolicy.maxAttempts)
        XCTAssertEqual(defaultPolicy.maxTokenRefreshAttempts, 3)

        let disabledPolicy = ArcaThinReconnectPolicy.disabled
        XCTAssertFalse(disabledPolicy.enabled)
        XCTAssertEqual(disabledPolicy.maxTokenRefreshAttempts, 3)

        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 0), 100_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 1), 100_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 2), 200_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 3), 400_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 4), 800_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 5), 1_600_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 6), 3_200_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 7), 5_000_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: 100), 5_000_000_000)
        XCTAssertEqual(defaultPolicy.delayNanoseconds(forAttempt: Int.max), 5_000_000_000)

        let overflowPolicy = ArcaThinReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: UInt64.max / 2 + 10,
            maxDelayNanoseconds: UInt64.max - 1,
            maxAttempts: 5,
            maxTokenRefreshAttempts: -4
        )
        XCTAssertEqual(overflowPolicy.maxTokenRefreshAttempts, 0)
        XCTAssertEqual(overflowPolicy.delayNanoseconds(forAttempt: 1), UInt64.max / 2 + 10)
        XCTAssertEqual(overflowPolicy.delayNanoseconds(forAttempt: 2), UInt64.max - 1)
        XCTAssertEqual(overflowPolicy.delayNanoseconds(forAttempt: 64), UInt64.max - 1)

        let zeroDelayPolicy = ArcaThinReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 0,
            maxDelayNanoseconds: 1_000_000_000
        )
        XCTAssertEqual(zeroDelayPolicy.delayNanoseconds(forAttempt: 1), 0)
        XCTAssertEqual(zeroDelayPolicy.delayNanoseconds(forAttempt: 10_000), 0)

        let invertedCapPolicy = ArcaThinReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 500_000_000,
            maxDelayNanoseconds: 100_000_000
        )
        XCTAssertEqual(invertedCapPolicy.delayNanoseconds(forAttempt: 1), 100_000_000)
        XCTAssertEqual(invertedCapPolicy.delayNanoseconds(forAttempt: 3), 100_000_000)
    }

    func testS1UnexpectedDropAutoReconnectBackoffFreshTicketAndNoDoubleSubmit() async throws {
        let docId = ArcaId(repeating: 0xc1)
        let scopeId = ArcaId(repeating: 0xc2)
        let textId = ArcaId(repeating: 0xc3)
        let session1 = try ArcaId(repeatingNonZero: 0x11)
        let session4 = try ArcaId(repeatingNonZero: 0x44)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x11, count: 32))
        let hash2 = try ArcaStateHash(bytes: [UInt8](repeating: 0x22, count: 32))
        let changeId2 = try ArcaStateHash(bytes: [UInt8](repeating: 0x33, count: 32))

        let receivedCommandsOnConn = AtomicBox<[(Int, Data)]>([])
        let server = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                if idx == 1 {
                    _ = try await Self.acceptServerOpen(
                        on: conn,
                        documentId: docId,
                        scopeId: scopeId,
                        sessionId: session1,
                        stateHash: hash1
                    )
                    // Receive the in-flight command, record it, then drop the socket without replying.
                    let cmdBytes = try await conn.receiveBinary()
                    let cmdFrame = try ArcaWireFrame.decode(cmdBytes)
                    if case .commandRequest(.execute(let payload, _, _)) = cmdFrame.payload {
                        receivedCommandsOnConn.mutate { $0.append((idx, payload)) }
                    }
                    await conn.close()
                } else if idx == 2 || idx == 3 {
                    // Fail reconnect attempts 1 and 2 before ServerOpen to exercise exponential backoff.
                    _ = try await conn.receiveBinary()
                    await conn.close()
                } else if idx == 4 {
                    _ = try await Self.acceptServerOpen(
                        on: conn,
                        documentId: docId,
                        scopeId: scopeId,
                        sessionId: session4,
                        stateHash: hash1
                    )
                    // Serve one command and one read on the reconnected session.
                    while !Task.isCancelled {
                        let reqBytes = try await conn.receiveBinary()
                        let reqFrame = try ArcaWireFrame.decode(reqBytes)
                        let reqId = reqFrame.requestId ?? 0
                        switch reqFrame.payload {
                        case .commandRequest(.execute(let payload, _, _)):
                            receivedCommandsOnConn.mutate { $0.append((idx, payload)) }
                            let resp = Self.makeCommandResponseFrame(
                                sessionId: session4,
                                documentId: docId,
                                scopeId: scopeId,
                                requestId: reqId,
                                changeId: changeId2,
                                stateHash: hash2,
                                patchesCbor: Self.encodeEmptyArrayBytes(),
                                createdCbor: Self.encodeEmptyArrayBytes(),
                                canUndo: true,
                                canRedo: false
                            )
                            try await conn.sendBinary(try resp.encode())
                        case .readRequest:
                            let resp = Self.makeReadResponseFrame(
                                sessionId: session4,
                                documentId: docId,
                                scopeId: scopeId,
                                requestId: reqId,
                                stateHash: hash2,
                                viewBytes: Self.encodeVisibleTextViewBytes(
                                    textId: textId,
                                    visible: "reconnected-ok"
                                )
                            )
                            try await conn.sendBinary(try resp.encode())
                        case .close:
                            await conn.close()
                            return
                        default:
                            break
                        }
                    }
                }
            } catch {
                await conn.close()
            }
        }
        defer { server.stop() }

        let ticketCalls = AtomicBox(0)
        let sleepDelays = AtomicBox<[UInt64]>([])
        let policy = ArcaThinReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 100_000_000,
            maxDelayNanoseconds: 350_000_000,
            maxAttempts: 5
        )
        let client = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let n = ticketCalls.mutate { count -> Int in
                    count += 1
                    return count
                }
                return "hdr\(n).pay\(n).sig\(n)"
            },
            reconnectPolicy: policy,
            sleep: { delayNs in
                sleepDelays.mutate { $0.append(delayNs) }
            }
        )

        let collector = SnapshotCollector()
        let stream = await client.snapshotEvents()
        let collectorTask = Task {
            for await snap in stream {
                await collector.append(snap)
            }
        }
        defer { collectorTask.cancel() }

        let initialSnap = try await client.connect(url: server.url)
        XCTAssertEqual(initialSnap.status, .connected)
        XCTAssertEqual(initialSnap.reconnectCount, 0)
        XCTAssertFalse(initialSnap.isReconnecting)
        XCTAssertEqual(initialSnap.reconnectAttempt, 0)

        // Issue a non-idempotent command right as connection 1 drops: must reject cleanly, never double-submit!
        do {
            _ = try await client.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "lost-in-flight"))
            XCTFail("Expected in-flight command to fail with disconnected when socket drops")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Disconnected")
        }

        // Wait for automatic reconnect to succeed on connection 4.
        let deadline = Date().addingTimeInterval(5.0)
        var reconnectedSnap = await client.snapshot()
        while (reconnectedSnap.status != .connected || reconnectedSnap.reconnectCount < 1) && Date() < deadline {
            try await Task.sleep(nanoseconds: 10_000_000)
            reconnectedSnap = await client.snapshot()
        }

        XCTAssertEqual(reconnectedSnap.status, .connected)
        XCTAssertEqual(reconnectedSnap.actorId, session4)
        XCTAssertEqual(reconnectedSnap.reconnectCount, 1)
        XCTAssertFalse(reconnectedSnap.isReconnecting)
        XCTAssertEqual(reconnectedSnap.reconnectAttempt, 0)

        // Verify exponential backoff delays (100ms, 200ms, capped at 350ms).
        XCTAssertEqual(sleepDelays.read { $0 }, [100_000_000, 200_000_000, 350_000_000])
        // Verify fresh ticket fetched on every connect/reconnect attempt (1 initial + 3 reconnect attempts).
        XCTAssertEqual(ticketCalls.read { $0 }, 4)
        XCTAssertEqual(server.authorizationHeaders.last ?? nil, "Bearer hdr4.pay4.sig4")

        // Verify snapshot stream observed reconnecting states.
        let allSnaps = await collector.all()
        XCTAssertTrue(allSnaps.contains { $0.isReconnecting && $0.reconnectAttempt == 1 })
        XCTAssertTrue(allSnaps.contains { $0.isReconnecting && $0.reconnectAttempt == 2 })
        XCTAssertTrue(allSnaps.contains { $0.isReconnecting && $0.reconnectAttempt == 3 })

        // Verify the dropped in-flight command was NOT silently double-submitted on connection 4.
        let cmdsBeforeNewEdit = receivedCommandsOnConn.read { $0 }
        XCTAssertEqual(cmdsBeforeNewEdit.count, 1)
        XCTAssertEqual(cmdsBeforeNewEdit.first?.0, 1)

        // Verify new commands and reads succeed cleanly on the reconnected session.
        let postCmd = try await client.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "after-reconnect"))
        XCTAssertEqual(postCmd.stateHash, hash2)
        let readView = try await client.readText(textId)
        XCTAssertEqual(readView.visible, "reconnected-ok")

        await client.disconnect()
    }

    func testS1MaxAttemptsExhaustionFailsCleanly() async throws {
        let docId = ArcaId(repeating: 0xc4)
        let scopeId = ArcaId(repeating: 0xc5)
        let session1 = try ArcaId(repeatingNonZero: 0x12)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x12, count: 32))

        let server = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                if idx == 1 {
                    _ = try await Self.acceptServerOpen(
                        on: conn,
                        documentId: docId,
                        scopeId: scopeId,
                        sessionId: session1,
                        stateHash: hash1
                    )
                    try await Task.sleep(nanoseconds: 20_000_000)
                    await conn.close()
                } else {
                    _ = try await conn.receiveBinary()
                    await conn.close()
                }
            } catch {
                await conn.close()
            }
        }
        defer { server.stop() }

        let sleepDelays = AtomicBox<[UInt64]>([])
        let client = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: ArcaThinReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 50_000_000,
                maxDelayNanoseconds: 500_000_000,
                maxAttempts: 2
            ),
            sleep: { delayNs in
                sleepDelays.mutate { $0.append(delayNs) }
            }
        )

        _ = try await client.connect(url: server.url)

        let deadline = Date().addingTimeInterval(5.0)
        var snap = await client.snapshot()
        while Date() < deadline {
            if case .failed = snap.status { break }
            try await Task.sleep(nanoseconds: 10_000_000)
            snap = await client.snapshot()
        }

        guard case .failed = snap.status else {
            return XCTFail("Expected .failed after exhausting maxAttempts, got \(snap.status)")
        }
        XCTAssertFalse(snap.isReconnecting)
        XCTAssertEqual(snap.reconnectAttempt, 0)
        XCTAssertEqual(snap.reconnectCount, 0)
        XCTAssertEqual(sleepDelays.read { $0 }, [50_000_000, 100_000_000])
        XCTAssertEqual(server.acceptedConnectionCount, 3)

        await client.disconnect()
    }

    func testS1MidSessionTokenExpiredNackAutoRefreshesAndEnforcesMaxTokenRefreshAttempts() async throws {
        let docId = ArcaId(repeating: 0xc6)
        let scopeId = ArcaId(repeating: 0xc7)
        let textId = ArcaId(repeating: 0xc8)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x21, count: 32))

        // Part A: Mid-session TokenExpired with reconnectPolicy = .disabled still auto-refreshes via ticketProvider.
        let serverA = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: hash1
                )
                if idx == 1 {
                    let cmdBytes = try await conn.receiveBinary()
                    let cmdFrame = try ArcaWireFrame.decode(cmdBytes)
                    let nack = try Self.makeNackFrame(
                        sessionId: sessionId,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: cmdFrame.requestId,
                        code: "TokenExpired",
                        diagnostic: "room ticket has expired"
                    )
                    try await conn.sendBinary(try nack.encode())
                    let closeFrame = ArcaWireFrame.close(
                        sessionId: sessionId,
                        documentId: docId,
                        scopeId: scopeId
                    )
                    try await conn.sendBinary(try closeFrame.encode())
                    await conn.close()
                } else {
                    while !Task.isCancelled {
                        let reqBytes = try await conn.receiveBinary()
                        let reqFrame = try ArcaWireFrame.decode(reqBytes)
                        switch reqFrame.payload {
                        case .readRequest:
                            let resp = Self.makeReadResponseFrame(
                                sessionId: sessionId,
                                documentId: docId,
                                scopeId: scopeId,
                                requestId: reqFrame.requestId ?? 0,
                                stateHash: hash1,
                                viewBytes: Self.encodeVisibleTextViewBytes(
                                    textId: textId,
                                    visible: idx == 2 ? "refreshed-1" : "refreshed-2"
                                )
                            )
                            try await conn.sendBinary(try resp.encode())
                        case .commandRequest:
                            let nack = try Self.makeNackFrame(
                                sessionId: sessionId,
                                documentId: docId,
                                scopeId: scopeId,
                                requestId: reqFrame.requestId,
                                code: "TokenExpired",
                                diagnostic: "second expiry after healthy response"
                            )
                            try await conn.sendBinary(try nack.encode())
                            await conn.close()
                            return
                        case .close:
                            await conn.close()
                            return
                        default:
                            break
                        }
                    }
                }
            } catch {
                await conn.close()
            }
        }
        defer { serverA.stop() }

        let callsA = AtomicBox(0)
        let clientA = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let n = callsA.mutate { c -> Int in c += 1; return c }
                return "tokA\(n).body.sig\(n)"
            },
            reconnectPolicy: ArcaThinReconnectPolicy(enabled: false, maxTokenRefreshAttempts: 1),
            sleep: { _ in }
        )

        _ = try await clientA.connect(url: serverA.url)
        do {
            _ = try await clientA.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "expired-cmd"))
            XCTFail("Expected TokenExpired Nack on in-flight command")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "TokenExpired")
        }

        let deadlineA = Date().addingTimeInterval(5.0)
        var snapA = await clientA.snapshot()
        while (snapA.status != .connected || snapA.reconnectCount < 1) && Date() < deadlineA {
            try await Task.sleep(nanoseconds: 10_000_000)
            snapA = await clientA.snapshot()
        }
        XCTAssertEqual(snapA.status, .connected)
        XCTAssertEqual(snapA.reconnectCount, 1)
        XCTAssertFalse(snapA.isReconnecting)
        XCTAssertEqual(callsA.read { $0 }, 2)
        XCTAssertEqual(serverA.authorizationHeaders, ["Bearer tokA1.body.sig1", "Bearer tokA2.body.sig2"])
        let viewA = try await clientA.readText(textId)
        XCTAssertEqual(viewA.visible, "refreshed-1")

        // Authenticated readResponse above must have reset tokenRefreshAttempts to 0 so even with
        // maxTokenRefreshAttempts == 1, a later mid-session TokenExpired refreshes cleanly again.
        do {
            _ = try await clientA.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "expired-cmd-2"))
            XCTFail("Expected second TokenExpired Nack")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "TokenExpired")
        }
        let deadlineA2 = Date().addingTimeInterval(5.0)
        var snapA2 = await clientA.snapshot()
        while (snapA2.status != .connected || snapA2.reconnectCount < 2) && Date() < deadlineA2 {
            try await Task.sleep(nanoseconds: 10_000_000)
            snapA2 = await clientA.snapshot()
        }
        XCTAssertEqual(snapA2.status, .connected)
        XCTAssertEqual(snapA2.reconnectCount, 2)
        XCTAssertEqual(callsA.read { $0 }, 3)
        let viewA2 = try await clientA.readText(textId)
        XCTAssertEqual(viewA2.visible, "refreshed-2")
        await clientA.disconnect()

        // Part B: Bounded failure after maxTokenRefreshAttempts when provider keeps returning expired tickets.
        let serverB = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(min(idx, 250)))
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: hash1
                )
                let nack = try Self.makeNackFrame(
                    sessionId: sessionId,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: nil,
                    code: "TokenExpired",
                    diagnostic: "still expired"
                )
                try await conn.sendBinary(try nack.encode())
                let closeFrame = ArcaWireFrame.close(
                    sessionId: sessionId,
                    documentId: docId,
                    scopeId: scopeId
                )
                try await conn.sendBinary(try closeFrame.encode())
                await conn.close()
            } catch {
                await conn.close()
            }
        }
        defer { serverB.stop() }

        let callsB = AtomicBox(0)
        let clientB = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let n = callsB.mutate { c -> Int in c += 1; return c }
                return "expB\(n).body.sig\(n)"
            },
            reconnectPolicy: ArcaThinReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 10_000_000,
                maxDelayNanoseconds: 50_000_000,
                maxTokenRefreshAttempts: 2
            ),
            sleep: { _ in }
        )
        _ = try await clientB.connect(url: serverB.url)

        let deadlineB = Date().addingTimeInterval(5.0)
        var snapB = await clientB.snapshot()
        while Date() < deadlineB {
            if case .failed = snapB.status { break }
            try await Task.sleep(nanoseconds: 10_000_000)
            snapB = await clientB.snapshot()
        }
        guard case .failed(let failReasonB) = snapB.status else {
            return XCTFail("Expected .failed after exhausting maxTokenRefreshAttempts, got \(snapB.status)")
        }
        XCTAssertTrue(failReasonB.contains("TokenExpired"))
        XCTAssertFalse(snapB.isReconnecting)
        XCTAssertEqual(snapB.reconnectAttempt, 0)
        XCTAssertEqual(snapB.reconnectCount, 2)
        XCTAssertEqual(callsB.read { $0 }, 3)
        await clientB.disconnect()

        // Part C: Static expired ticket with NO ticketProvider NEVER loop-reconnects.
        let serverC = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: hash1
                )
                let nack = try Self.makeNackFrame(
                    sessionId: sessionId,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: nil,
                    code: "TokenExpired",
                    diagnostic: "static token expired"
                )
                try await conn.sendBinary(try nack.encode())
                await conn.close()
            } catch {
                await conn.close()
            }
        }
        defer { serverC.stop() }

        let clientC = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: .default,
            sleep: { _ in }
        )
        _ = try await clientC.connect(url: serverC.url, ticket: "static.exp.sig")
        let deadlineC = Date().addingTimeInterval(5.0)
        var snapC = await clientC.snapshot()
        while Date() < deadlineC {
            if case .failed = snapC.status { break }
            try await Task.sleep(nanoseconds: 10_000_000)
            snapC = await clientC.snapshot()
        }
        guard case .failed = snapC.status else {
            return XCTFail("Expected static TokenExpired to fail without reconnecting, got \(snapC.status)")
        }
        XCTAssertEqual(snapC.reconnectCount, 0)
        XCTAssertFalse(snapC.isReconnecting)
        XCTAssertEqual(serverC.acceptedConnectionCount, 1)
        await clientC.disconnect()
    }

    func testS1ProactiveRefreshAndReconnectRotatesTicketAndFailsInFlightRequests() async throws {
        let docId = ArcaId(repeating: 0xc9)
        let scopeId = ArcaId(repeating: 0xca)
        let textId = ArcaId(repeating: 0xcb)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x41, count: 32))

        // Calling refreshAndReconnect() before connect(url:) must throw InvalidState.
        let unconnected = ArcaThinClient(documentId: docId, scopeId: scopeId)
        do {
            _ = try await unconnected.refreshAndReconnect()
            XCTFail("Expected refreshAndReconnect() before connect(url:) to throw InvalidState")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "InvalidState")
        }

        let inFlightArrived = AtomicBox(false)
        let server = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: hash1
                )
                if idx == 1 {
                    // Hold the first request open without responding until client calls refreshAndReconnect.
                    _ = try await conn.receiveBinary()
                    inFlightArrived.mutate { $0 = true }
                    // Wait until client closes.
                    _ = try await conn.receiveBinary()
                    await conn.close()
                } else {
                    while !Task.isCancelled {
                        let reqBytes = try await conn.receiveBinary()
                        let reqFrame = try ArcaWireFrame.decode(reqBytes)
                        switch reqFrame.payload {
                        case .readRequest:
                            let resp = Self.makeReadResponseFrame(
                                sessionId: sessionId,
                                documentId: docId,
                                scopeId: scopeId,
                                requestId: reqFrame.requestId ?? 0,
                                stateHash: hash1,
                                viewBytes: Self.encodeVisibleTextViewBytes(textId: textId, visible: "conn-\(idx)")
                            )
                            try await conn.sendBinary(try resp.encode())
                        case .close:
                            await conn.close()
                            return
                        default:
                            break
                        }
                    }
                }
            } catch {
                await conn.close()
            }
        }
        defer { server.stop() }

        let providerCalls = AtomicBox(0)
        let client = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let n = providerCalls.mutate { c -> Int in c += 1; return c }
                return "rot\(n).payload.sig\(n)"
            }
        )

        let snap0 = try await client.connect(url: server.url)
        XCTAssertEqual(snap0.reconnectCount, 0)

        let pendingTask = Task { () -> Result<ArcaThinClient.CommandOutcome, Error> in
            do {
                return .success(try await client.executeStep(.insertText(textId: textId, scalarIndex: 0, text: "pending")))
            } catch {
                return .failure(error)
            }
        }
        let waitDeadline = Date().addingTimeInterval(5.0)
        while !inFlightArrived.read({ $0 }) && Date() < waitDeadline {
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        XCTAssertTrue(inFlightArrived.read { $0 })

        // Proactively rotate via ticketProvider.
        let snap1 = try await client.refreshAndReconnect()
        XCTAssertEqual(snap1.status, .connected)
        XCTAssertEqual(snap1.reconnectCount, 1)
        XCTAssertFalse(snap1.isReconnecting)
        XCTAssertEqual(snap1.reconnectAttempt, 0)

        // Previously in-flight command must have failed cleanly with Disconnected.
        let pendingResult = await pendingTask.value
        switch pendingResult {
        case .success:
            XCTFail("Expected in-flight command to fail cleanly during refreshAndReconnect()")
        case .failure(let err):
            XCTAssertEqual((err as? ArcaError)?.code, "Disconnected")
        }

        let view2 = try await client.readText(textId)
        XCTAssertEqual(view2.visible, "conn-2")

        // Proactively rotate with an explicit replacement ticket.
        let snap2 = try await client.refreshAndReconnect(ticket: "explicit3.payload.sig3")
        XCTAssertEqual(snap2.status, .connected)
        XCTAssertEqual(snap2.reconnectCount, 2)
        let view3 = try await client.readText(textId)
        XCTAssertEqual(view3.visible, "conn-3")

        XCTAssertEqual(providerCalls.read { $0 }, 2)
        XCTAssertEqual(
            server.authorizationHeaders,
            [
                "Bearer rot1.payload.sig1",
                "Bearer rot2.payload.sig2",
                "Bearer explicit3.payload.sig3",
            ]
        )

        await client.disconnect()
    }

    func testS1DisconnectCancelsPendingReconnectAndTerminalRefusalsNeverLoop() async throws {
        let docId = ArcaId(repeating: 0xcc)
        let scopeId = ArcaId(repeating: 0xcd)
        let succDocId = ArcaId(repeating: 0xce)
        let succScopeId = ArcaId(repeating: 0xcf)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x51, count: 32))

        // Part A: disconnect() cancels an active reconnect backoff sleep cleanly.
        let serverCancel = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: hash1
                )
                try await Task.sleep(nanoseconds: 15_000_000)
                await conn.close()
            } catch {
                await conn.close()
            }
        }
        defer { serverCancel.stop() }

        let sleepStarted = AtomicBox(false)
        let sleepCancelled = AtomicBox(false)
        let clientCancel = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: ArcaThinReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 60_000_000_000,
                maxDelayNanoseconds: 60_000_000_000
            ),
            sleep: { _ in
                sleepStarted.mutate { $0 = true }
                do {
                    try await Task.sleep(nanoseconds: 60_000_000_000)
                } catch is CancellationError {
                    sleepCancelled.mutate { $0 = true }
                    throw CancellationError()
                }
            }
        )
        _ = try await clientCancel.connect(url: serverCancel.url)
        let waitSleepDeadline = Date().addingTimeInterval(5.0)
        while !sleepStarted.read({ $0 }) && Date() < waitSleepDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(sleepStarted.read { $0 })
        let reconnectingSnap = await clientCancel.snapshot()
        XCTAssertTrue(reconnectingSnap.isReconnecting)
        XCTAssertEqual(reconnectingSnap.reconnectAttempt, 1)

        await clientCancel.disconnect()
        let waitCancelDeadline = Date().addingTimeInterval(5.0)
        while !sleepCancelled.read({ $0 }) && Date() < waitCancelDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(sleepCancelled.read { $0 })
        let finalCancelSnap = await clientCancel.snapshot()
        XCTAssertEqual(finalCancelSnap.status, .disconnected)
        XCTAssertFalse(finalCancelSnap.isReconnecting)
        XCTAssertEqual(finalCancelSnap.reconnectAttempt, 0)
        XCTAssertEqual(serverCancel.acceptedConnectionCount, 1)

        // Part B: Forbidden on reconnect handshake aborts immediately without looping.
        let serverForbidden = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                if idx == 1 {
                    _ = try await Self.acceptServerOpen(
                        on: conn,
                        documentId: docId,
                        scopeId: scopeId,
                        sessionId: sessionId,
                        stateHash: hash1
                    )
                    try await Task.sleep(nanoseconds: 15_000_000)
                    await conn.close()
                } else {
                    let openBytes = try await conn.receiveBinary()
                    let openFrame = try ArcaWireFrame.decode(openBytes)
                    let nack = try Self.makeNackFrame(
                        sessionId: .zero,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: openFrame.requestId,
                        code: "Forbidden",
                        diagnostic: "ticket lacks read permission"
                    )
                    try await conn.sendBinary(try nack.encode())
                    await conn.close()
                }
            } catch {
                await conn.close()
            }
        }
        defer { serverForbidden.stop() }

        let clientForbidden = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: .default,
            sleep: { _ in }
        )
        _ = try await clientForbidden.connect(url: serverForbidden.url)
        let deadlineForb = Date().addingTimeInterval(5.0)
        var snapForb = await clientForbidden.snapshot()
        while Date() < deadlineForb {
            if case .failed = snapForb.status { break }
            try await Task.sleep(nanoseconds: 10_000_000)
            snapForb = await clientForbidden.snapshot()
        }
        guard case .failed(let forbMsg) = snapForb.status else {
            return XCTFail("Expected Forbidden reconnect rejection to fail immediately, got \(snapForb.status)")
        }
        XCTAssertTrue(forbMsg.contains("Forbidden"))
        XCTAssertFalse(snapForb.isReconnecting)
        XCTAssertEqual(snapForb.reconnectAttempt, 0)
        XCTAssertEqual(serverForbidden.acceptedConnectionCount, 2)
        await clientForbidden.disconnect()

        // Part C: DocumentSealed on reconnect handshake aborts immediately and records lineage seal.
        let serverSealed = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                if idx == 1 {
                    _ = try await Self.acceptServerOpen(
                        on: conn,
                        documentId: docId,
                        scopeId: scopeId,
                        sessionId: sessionId,
                        stateHash: hash1
                    )
                    try await Task.sleep(nanoseconds: 15_000_000)
                    await conn.close()
                } else {
                    let openBytes = try await conn.receiveBinary()
                    let openFrame = try ArcaWireFrame.decode(openBytes)
                    let diag = "successor_document_id=\(succDocId.hex);successor_scope_id=\(succScopeId.hex);sealed_state_hash=\(hash1.hex)"
                    let nack = try Self.makeNackFrame(
                        sessionId: .zero,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: openFrame.requestId,
                        code: "DocumentSealed",
                        diagnostic: diag
                    )
                    try await conn.sendBinary(try nack.encode())
                    await conn.close()
                }
            } catch {
                await conn.close()
            }
        }
        defer { serverSealed.stop() }

        let clientSealed = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: .default,
            sleep: { _ in }
        )
        _ = try await clientSealed.connect(url: serverSealed.url)
        let deadlineSealed = Date().addingTimeInterval(5.0)
        var snapSealed = await clientSealed.snapshot()
        while Date() < deadlineSealed {
            if case .failed = snapSealed.status { break }
            try await Task.sleep(nanoseconds: 10_000_000)
            snapSealed = await clientSealed.snapshot()
        }
        guard case .failed(let sealedMsg) = snapSealed.status else {
            return XCTFail("Expected DocumentSealed reconnect rejection to fail immediately, got \(snapSealed.status)")
        }
        XCTAssertTrue(sealedMsg.contains("DocumentSealed"))
        XCTAssertEqual(snapSealed.lineage?.seal?.successorDocumentId, succDocId)
        XCTAssertEqual(snapSealed.lineage?.seal?.successorScopeId, succScopeId)
        XCTAssertFalse(snapSealed.isReconnecting)
        XCTAssertEqual(serverSealed.acceptedConnectionCount, 2)
        await clientSealed.disconnect()

        // Part D: Unsolicited mid-session Forbidden Nack while connected with reconnectPolicy=.default never loops.
        let serverMidForbidden = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: hash1
                )
                let nack = try Self.makeNackFrame(
                    sessionId: sessionId,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: nil,
                    code: "Forbidden",
                    diagnostic: "access revoked mid-session"
                )
                try await conn.sendBinary(try nack.encode())
                let closeFrame = ArcaWireFrame.close(
                    sessionId: sessionId,
                    documentId: docId,
                    scopeId: scopeId
                )
                try await conn.sendBinary(try closeFrame.encode())
                await conn.close()
            } catch {
                await conn.close()
            }
        }
        defer { serverMidForbidden.stop() }

        let clientMidForbidden = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: .default,
            sleep: { _ in }
        )
        _ = try await clientMidForbidden.connect(url: serverMidForbidden.url)
        let deadlineMidForb = Date().addingTimeInterval(5.0)
        var snapMidForb = await clientMidForbidden.snapshot()
        while Date() < deadlineMidForb {
            if case .failed = snapMidForb.status { break }
            try await Task.sleep(nanoseconds: 10_000_000)
            snapMidForb = await clientMidForbidden.snapshot()
        }
        guard case .failed(let midForbMsg) = snapMidForb.status else {
            return XCTFail("Expected unsolicited mid-session Forbidden to fail without reconnecting")
        }
        XCTAssertTrue(midForbMsg.contains("Forbidden"))
        XCTAssertFalse(snapMidForb.isReconnecting)
        XCTAssertEqual(serverMidForbidden.acceptedConnectionCount, 1)
        await clientMidForbidden.disconnect()

        // Part E: deinit cancels pending reconnect backoff sleep cleanly even without explicit disconnect().
        let serverDeinit = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: hash1
                )
                try await Task.sleep(nanoseconds: 15_000_000)
                await conn.close()
            } catch {
                await conn.close()
            }
        }
        defer { serverDeinit.stop() }

        let deinitSleepStarted = AtomicBox(false)
        let deinitSleepCancelled = AtomicBox(false)
        do {
            var transientClient: ArcaThinClient? = ArcaThinClient(
                documentId: docId,
                scopeId: scopeId,
                reconnectPolicy: ArcaThinReconnectPolicy(
                    enabled: true,
                    initialDelayNanoseconds: 60_000_000_000,
                    maxDelayNanoseconds: 60_000_000_000
                ),
                sleep: { _ in
                    deinitSleepStarted.mutate { $0 = true }
                    do {
                        try await Task.sleep(nanoseconds: 60_000_000_000)
                    } catch is CancellationError {
                        deinitSleepCancelled.mutate { $0 = true }
                        throw CancellationError()
                    }
                }
            )
            _ = try await XCTUnwrap(transientClient).connect(url: serverDeinit.url)
            let waitDeinitStart = Date().addingTimeInterval(5.0)
            while !deinitSleepStarted.read({ $0 }) && Date() < waitDeinitStart {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertTrue(deinitSleepStarted.read { $0 })
            // Drop last reference without calling disconnect(): deinit must cancel reconnectTask immediately.
            transientClient = nil
            XCTAssertNil(transientClient)
        }
        let waitDeinitCancel = Date().addingTimeInterval(5.0)
        while !deinitSleepCancelled.read({ $0 }) && Date() < waitDeinitCancel {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(deinitSleepCancelled.read { $0 })
        XCTAssertEqual(serverDeinit.acceptedConnectionCount, 1)
    }

    @MainActor
    func testS1DocumentStoreAutoRefreshTreeRecoversMissedRemoteEditsOnReconnect() async throws {
        let docId = ArcaId(repeating: 0xd1)
        let scopeId = ArcaId(repeating: 0xd2)
        let textId = ArcaId(repeating: 0xd3)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x61, count: 32))
        let hash2 = try ArcaStateHash(bytes: [UInt8](repeating: 0x62, count: 32))
        let hash3 = try ArcaStateHash(bytes: [UInt8](repeating: 0x63, count: 32))

        let conn1Ref = AtomicBox<ScriptedWebSocketConnection?>(nil)
        let server = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(idx))
                let activeHash = idx == 1 ? hash1 : (idx == 2 ? hash2 : hash3)
                let activeVisible = idx == 1
                    ? "before-drop"
                    : (idx == 2 ? "remote-edit-while-offline" : "after-proactive-rotate")
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: activeHash
                )
                if idx == 1 {
                    conn1Ref.mutate { $0 = conn }
                }
                while !Task.isCancelled {
                    let reqBytes = try await conn.receiveBinary()
                    let reqFrame = try ArcaWireFrame.decode(reqBytes)
                    let reqId = reqFrame.requestId ?? 0
                    switch reqFrame.payload {
                    case .readRequest(.query(let queryBytes)):
                        let decoded = try ArcaCborCodec.decodeRoot(queryBytes)
                        var viewBytes = Self.encodeEmptyArrayBytes()
                        if case .array(let items) = decoded,
                           case .uint(let tag) = items.first {
                            switch tag {
                            case 2: // children
                                viewBytes = Self.encodeEmptyArrayBytes()
                            case 3: // text
                                viewBytes = Self.encodeVisibleTextViewBytes(textId: textId, visible: activeVisible)
                            case 4: // commentIds
                                viewBytes = Self.encodeEmptyArrayBytes()
                            case 6: // rootTexts
                                viewBytes = Self.encodeIdListBytes([textId])
                            default:
                                break
                            }
                        }
                        let resp = Self.makeReadResponseFrame(
                            sessionId: sessionId,
                            documentId: docId,
                            scopeId: scopeId,
                            requestId: reqId,
                            stateHash: activeHash,
                            viewBytes: viewBytes
                        )
                        try await conn.sendBinary(try resp.encode())
                    case .close:
                        await conn.close()
                        return
                    default:
                        break
                    }
                }
            } catch {
                await conn.close()
            }
        }
        defer { server.stop() }

        let store = ArcaThinDocumentStore(
            documentId: docId,
            scopeId: scopeId,
            reconnectPolicy: ArcaThinReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 10_000_000,
                maxDelayNanoseconds: 100_000_000
            ),
            sleep: { _ in }
        )

        _ = try await store.connect(url: server.url, preloadTree: true)
        XCTAssertEqual(store.status, .connected)
        XCTAssertEqual(store.reconnectCount, 0)
        XCTAssertFalse(store.isReconnecting)
        XCTAssertEqual(store.reconnectAttempt, 0)
        XCTAssertEqual(store.text(textId)?.visible, "before-drop")

        // Force server-side drop on connection 1; remote edit is served on connection 2 without PatchPush.
        let conn1 = try XCTUnwrap(conn1Ref.read { $0 })
        await conn1.close()

        try await waitUntil(description: "store auto-rehydrates missed remote edit after reconnect") {
            store.status == .connected
                && store.reconnectCount == 1
                && !store.isReconnecting
                && store.text(textId)?.visible == "remote-edit-while-offline"
        }
        XCTAssertEqual(store.stateHash, hash2)
        XCTAssertEqual(store.reconnectAttempt, 0)

        // Proactive store.refreshAndReconnect() increments reconnectCount and rehydrates automatically.
        try await store.refreshAndReconnect()
        XCTAssertEqual(store.status, .connected)
        XCTAssertEqual(store.reconnectCount, 2)
        XCTAssertFalse(store.isReconnecting)
        XCTAssertEqual(store.text(textId)?.visible, "after-proactive-rotate")
        XCTAssertEqual(store.stateHash, hash3)

        await store.disconnect()
    }

    @MainActor
    func testS1DocumentStoreOverlappingRefreshAndReconnectMaintainsRehydrationInvariants() async throws {
        let docId = ArcaId(repeating: 0xd6)
        let scopeId = ArcaId(repeating: 0xd7)
        let textId = ArcaId(repeating: 0xd8)
        let hash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0x71, count: 32))
        let hash2 = try ArcaStateHash(bytes: [UInt8](repeating: 0x72, count: 32))
        let hash3 = try ArcaStateHash(bytes: [UInt8](repeating: 0x73, count: 32))

        let latestConnRef = AtomicBox<ScriptedWebSocketConnection?>(nil)
        let textReadsByConn = AtomicBox<[Int: Int]>([:])
        let server = try await LocalMultiConnectionWebSocketServer.start { idx, conn in
            do {
                let sessionId = try ArcaId(repeatingNonZero: UInt8(min(idx, 250)))
                let activeHash = idx == 1 ? hash1 : (idx == 2 ? hash2 : hash3)
                let activeVisible = "conn-\(idx)"
                _ = try await Self.acceptServerOpen(
                    on: conn,
                    documentId: docId,
                    scopeId: scopeId,
                    sessionId: sessionId,
                    stateHash: activeHash
                )
                latestConnRef.mutate { $0 = conn }
                while !Task.isCancelled {
                    let reqBytes = try await conn.receiveBinary()
                    let reqFrame = try ArcaWireFrame.decode(reqBytes)
                    let reqId = reqFrame.requestId ?? 0
                    switch reqFrame.payload {
                    case .readRequest(.query(let queryBytes)):
                        let decoded = try ArcaCborCodec.decodeRoot(queryBytes)
                        var viewBytes = Self.encodeEmptyArrayBytes()
                        if case .array(let items) = decoded,
                           case .uint(let tag) = items.first {
                            switch tag {
                            case 2:
                                viewBytes = Self.encodeEmptyArrayBytes()
                            case 3:
                                textReadsByConn.mutate { $0[idx, default: 0] += 1 }
                                viewBytes = Self.encodeVisibleTextViewBytes(textId: textId, visible: activeVisible)
                            case 4:
                                viewBytes = Self.encodeEmptyArrayBytes()
                            case 6:
                                viewBytes = Self.encodeIdListBytes([textId])
                            default:
                                break
                            }
                        }
                        let resp = Self.makeReadResponseFrame(
                            sessionId: sessionId,
                            documentId: docId,
                            scopeId: scopeId,
                            requestId: reqId,
                            stateHash: activeHash,
                            viewBytes: viewBytes
                        )
                        try await conn.sendBinary(try resp.encode())
                    case .close:
                        await conn.close()
                        return
                    default:
                        break
                    }
                }
            } catch {
                await conn.close()
            }
        }
        defer { server.stop() }

        let ticketCallCount = AtomicBox(0)
        let firstRefreshEnteredProvider = AtomicBox(false)
        let store = ArcaThinDocumentStore(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let n = ticketCallCount.mutate { c -> Int in c += 1; return c }
                if n == 2 {
                    firstRefreshEnteredProvider.mutate { $0 = true }
                    try await Task.sleep(nanoseconds: 60_000_000)
                }
                return "ov\(n).payload.sig\(n)"
            },
            reconnectPolicy: ArcaThinReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 10_000_000,
                maxDelayNanoseconds: 50_000_000
            ),
            sleep: { _ in }
        )

        _ = try await store.connect(url: server.url, preloadTree: true)
        XCTAssertEqual(store.text(textId)?.visible, "conn-1")

        // Launch two overlapping refreshAndReconnect() calls: call 1 pauses in ticketProvider while call 2 supersedes it.
        let firstTask = Task { @MainActor () -> Result<ArcaThinClient.Snapshot, Error> in
            do {
                return .success(try await store.refreshAndReconnect())
            } catch {
                return .failure(error)
            }
        }
        try await waitUntil(description: "first refreshAndReconnect entered ticketProvider") {
            firstRefreshEnteredProvider.read { $0 }
        }
        let secondSnap = try await store.refreshAndReconnect()
        let firstResult = await firstTask.value

        switch firstResult {
        case .success:
            XCTFail("Expected superseded first refreshAndReconnect() to fail with Disconnected")
        case .failure(let err):
            XCTAssertEqual((err as? ArcaError)?.code, "Disconnected")
        }
        XCTAssertEqual(secondSnap.status, .connected)
        XCTAssertEqual(secondSnap.reconnectCount, 1)
        XCTAssertEqual(store.reconnectCount, 1)
        XCTAssertEqual(store.text(textId)?.visible, "conn-2")
        // Verify activeExplicitRefreshCount prevented any duplicate background refreshTree on connection 2.
        try await Task.sleep(nanoseconds: 30_000_000)
        XCTAssertEqual(textReadsByConn.read { $0[2] ?? 0 }, 1)

        // Subsequent unexpected drop must STILL trigger automatic rehydration (proving activeExplicitRefreshCount returned to 0).
        let conn2 = try XCTUnwrap(latestConnRef.read { $0 })
        await conn2.close()
        try await waitUntil(description: "auto-rehydration works after overlapping explicit refreshes") {
            store.status == .connected
                && store.reconnectCount == 2
                && !store.isReconnecting
                && store.text(textId)?.visible == "conn-3"
        }
        XCTAssertEqual(store.stateHash, hash3)

        await store.disconnect()
    }

    #if os(macOS)
    private final class LocalDropProxy: @unchecked Sendable {
        let wsURL: URL
        private let listener: NWListener
        private let queue: DispatchQueue
        private let blockedBox = AtomicBox(false)
        private let activeConnectionsBox = AtomicBox<[NWConnection]>([])

        private init(wsURL: URL, listener: NWListener, queue: DispatchQueue) {
            self.wsURL = wsURL
            self.listener = listener
            self.queue = queue
        }

        deinit {
            stop()
        }

        func dropAndBlock() {
            blockedBox.mutate { $0 = true }
            let conns = activeConnectionsBox.mutate { list -> [NWConnection] in
                let copy = list
                list.removeAll()
                return copy
            }
            for c in conns {
                c.cancel()
            }
        }

        func unblock() {
            blockedBox.mutate { $0 = false }
        }

        func stop() {
            dropAndBlock()
            listener.cancel()
        }

        private static func pipe(_ src: NWConnection, _ dst: NWConnection) {
            src.receive(minimumIncompleteLength: 1, maximumLength: 65536) { data, _, isComplete, error in
                if let data, !data.isEmpty {
                    dst.send(content: data, completion: .contentProcessed { sendErr in
                        if sendErr != nil {
                            src.cancel()
                            dst.cancel()
                        } else if !isComplete && error == nil {
                            Self.pipe(src, dst)
                        } else {
                            src.cancel()
                            dst.cancel()
                        }
                    })
                    return
                }
                src.cancel()
                dst.cancel()
            }
        }

        static func start(forwardingTo targetURL: URL) async throws -> LocalDropProxy {
            guard let targetPortInt = targetURL.port,
                  let targetPort = NWEndpoint.Port(rawValue: UInt16(targetPortInt)) else {
                throw ArcaError.conformanceFailure("Target relay URL missing numeric port: \(targetURL)")
            }
            let queue = DispatchQueue(label: "dev.arca9.dropproxy.\(UUID().uuidString)")
            let listener = try NWListener(using: .tcp, on: .any)
            let proxyBox = AtomicBox<LocalDropProxy?>(nil)

            listener.newConnectionHandler = { clientConn in
                guard let proxy = proxyBox.read({ $0 }) else {
                    clientConn.cancel()
                    return
                }
                if proxy.blockedBox.read({ $0 }) {
                    clientConn.cancel()
                    return
                }
                let serverConn = NWConnection(host: "127.0.0.1", port: targetPort, using: .tcp)
                proxy.activeConnectionsBox.mutate {
                    $0.append(clientConn)
                    $0.append(serverConn)
                }
                clientConn.start(queue: queue)
                serverConn.start(queue: queue)
                Self.pipe(clientConn, serverConn)
                Self.pipe(serverConn, clientConn)
            }

            let resumed = AtomicBox(false)
            let port: UInt16 = try await withCheckedThrowingContinuation { continuation in
                listener.stateUpdateHandler = { state in
                    let shouldResume = resumed.mutate { flag -> Bool in
                        if flag { return false }
                        switch state {
                        case .ready:
                            if let p = listener.port?.rawValue, p > 0 {
                                flag = true
                                return true
                            }
                            return false
                        case .failed:
                            flag = true
                            return true
                        default:
                            return false
                        }
                    }
                    guard shouldResume else { return }
                    switch state {
                    case .ready:
                        if let p = listener.port?.rawValue, p > 0 {
                            continuation.resume(returning: p)
                        }
                    case .failed(let err):
                        continuation.resume(throwing: err)
                    default:
                        break
                    }
                }
                listener.start(queue: queue)
            }

            let wsURL = try XCTUnwrap(URL(string: "ws://127.0.0.1:\(port)"))
            let proxy = LocalDropProxy(wsURL: wsURL, listener: listener, queue: queue)
            proxyBox.mutate { $0 = proxy }
            return proxy
        }
    }

    @MainActor
    func testS1LiveRelayTokenExpiredAutoRefreshAndStoreDropRehydration() async throws {
        let docId = ArcaId(repeating: 0xd4)
        let scopeId = ArcaId(repeating: 0xd5)
        let secret = "arcanine-s1-live-relay-reconnect-secret-32bytes!!"

        let relay = try LiveRelayProcess.start(
            documentId: docId,
            scopeId: scopeId,
            extraArguments: [
                "--require-auth",
                "--auth-hs256-secret-env", "ARCANINE_TEST_S1_SECRET",
                "--auth-clock-skew-secs", "0",
            ],
            environment: ["ARCANINE_TEST_S1_SECRET": secret]
        )
        defer { relay.stop() }

        // 1. Mid-session TokenExpired on live arca9-relay automatically refreshes ticket & reconnects.
        let tokenCallCount = AtomicBox(0)
        let expiringClient = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let n = tokenCallCount.mutate { c -> Int in c += 1; return c }
                let nowSec = Int64(Date().timeIntervalSince1970)
                let exp = (n == 1) ? (nowSec + 1) : (nowSec + 300)
                return try Self.mintTestRoomTicketHS256(
                    secret: secret,
                    subject: "swift-s1-expiring",
                    documentId: docId,
                    scopeId: scopeId,
                    perms: ["read", "write"],
                    expiresAt: exp,
                    tokenId: "jti-\(n)"
                )
            },
            reconnectPolicy: .disabled
        )

        let snap0 = try await expiringClient.connect(url: relay.url)
        XCTAssertEqual(snap0.status, .connected)
        XCTAssertEqual(tokenCallCount.read { $0 }, 1)

        let created = try await expiringClient.executeStep(.createRootText)
        let rootTextId = try XCTUnwrap(created.created.first?.id)
        _ = try await expiringClient.executeStep(.insertText(textId: rootTextId, scalarIndex: 0, text: "before-expiry"))

        // Wait for live relay's ticket_expiry_deadline to trigger TokenExpired Nack -> automatic refresh.
        let expiryDeadline = Date().addingTimeInterval(6.0)
        var postExpirySnap = await expiringClient.snapshot()
        while (postExpirySnap.status != .connected || postExpirySnap.reconnectCount < 1) && Date() < expiryDeadline {
            try await Task.sleep(nanoseconds: 50_000_000)
            postExpirySnap = await expiringClient.snapshot()
        }
        XCTAssertEqual(postExpirySnap.status, .connected)
        XCTAssertEqual(postExpirySnap.reconnectCount, 1)
        XCTAssertFalse(postExpirySnap.isReconnecting)
        XCTAssertGreaterThanOrEqual(tokenCallCount.read { $0 }, 2)

        _ = try await expiringClient.executeStep(
            .insertText(textId: rootTextId, scalarIndex: 13, text: "+after-refresh")
        )
        let refreshedText = try await expiringClient.readText(rootTextId)
        XCTAssertEqual(refreshedText.visible, "before-expiry+after-refresh")
        await expiringClient.disconnect()

        // 2. Live relay TCP drop + missed remote edits from peer -> ArcaThinDocumentStore auto-refreshTree().
        let proxy = try await LocalDropProxy.start(forwardingTo: relay.url)
        defer { proxy.stop() }

        let storeTicketCalls = AtomicBox(0)
        let store = ArcaThinDocumentStore(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let n = storeTicketCalls.mutate { c -> Int in c += 1; return c }
                let nowSec = Int64(Date().timeIntervalSince1970)
                return try Self.mintTestRoomTicketHS256(
                    secret: secret,
                    subject: "swift-s1-store",
                    documentId: docId,
                    scopeId: scopeId,
                    perms: ["read", "write"],
                    expiresAt: nowSec + 300,
                    tokenId: "store-jti-\(n)"
                )
            },
            reconnectPolicy: ArcaThinReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 40_000_000,
                maxDelayNanoseconds: 160_000_000
            )
        )
        _ = try await store.connect(url: proxy.wsURL, preloadTree: true)
        let (p1CompId, _) = try await store.appendParagraph(text: "initial-block")
        XCTAssertEqual(store.visibleText(of: p1CompId), "initial-block")

        let peer = ArcaThinClient(
            documentId: docId,
            scopeId: scopeId,
            ticketProvider: {
                let nowSec = Int64(Date().timeIntervalSince1970)
                return try Self.mintTestRoomTicketHS256(
                    secret: secret,
                    subject: "swift-s1-peer",
                    documentId: docId,
                    scopeId: scopeId,
                    perms: ["read", "write"],
                    expiresAt: nowSec + 300
                )
            }
        )
        _ = try await peer.connect(url: relay.url)

        // Sever store's proxy connection and keep it blocked while peer edits the live relay.
        proxy.dropAndBlock()
        try await waitUntil(description: "store enters reconnecting state after proxy drop") {
            store.isReconnecting
        }

        let peerDef = try ArcaHostCommandCodec.resolveDefinition(
            keys: await peer.snapshot().registryKeys,
            typeId: "core.paragraph",
            schemaVersion: 1
        )
        let createPeerBlock = try await peer.executeStep(
            .createComponent(definition: peerDef, initialFields: [], references: [])
        )
        let p2CompId = try XCTUnwrap(createPeerBlock.created.first(where: { $0.kind == .component })?.id)
        let p2TextId = try XCTUnwrap(createPeerBlock.created.first(where: { $0.kind == .text })?.id)
        _ = try await peer.executeTransaction([
            .place(
                kind: .attach,
                componentId: p2CompId,
                target: .scopeRoot,
                before: .component(p1CompId),
                after: .end
            ),
            .insertText(textId: p2TextId, scalarIndex: 0, text: "missed-while-offline"),
        ])

        // Re-enable network path: store automatically reconnects and runs refreshTree()!
        proxy.unblock()
        try await waitUntil(description: "store reconnects and auto-rehydrates missed peer paragraph") {
            store.status == .connected
                && store.reconnectCount >= 1
                && !store.isReconnecting
                && store.visibleText(of: p2CompId) == "missed-while-offline"
        }
        let peerHash = await peer.snapshot().stateHash
        XCTAssertEqual(store.stateHash, peerHash)
        XCTAssertGreaterThanOrEqual(storeTicketCalls.read { $0 }, 2)

        // Proactive store.refreshAndReconnect() rotates ticket cleanly against live relay.
        let countBeforeProactive = store.reconnectCount
        let callsBeforeProactive = storeTicketCalls.read { $0 }
        try await store.refreshAndReconnect()
        XCTAssertEqual(store.status, .connected)
        XCTAssertEqual(store.reconnectCount, countBeforeProactive + 1)
        XCTAssertGreaterThan(storeTicketCalls.read { $0 }, callsBeforeProactive)
        XCTAssertEqual(store.visibleText(of: p2CompId), "missed-while-offline")

        await peer.disconnect()
        await store.disconnect()
    }
    #endif
}

extension ArcaThinClientTests {
    func testPresenceSharedFixtures() throws {
        let vector = try Self.loadJSONObject("tests/conformance/vectors/presence-v1.json")
        func bytes(_ key: String) throws -> Data { try Self.hexData(XCTUnwrap(vector[key] as? String)) }
        let id = try ArcaId(data: bytes("text_id_hex"))
        let anchor = try ArcaTextAnchor(cborBytes: bytes("anchor_hex"))
        XCTAssertEqual(
            try ArcaReadCodec.encodeQuery(.anchorAt(textId: id, scalarIndex: 0, association: .afterConcurrent)),
            try bytes("capture_query_hex")
        )
        XCTAssertEqual(
            try ArcaReadCodec.decodeTextAnchor(bytes("capture_view_hex"), textId: id, association: .afterConcurrent),
            anchor
        )
        XCTAssertEqual(try ArcaReadCodec.encodeQuery(.resolveAnchor(anchor)), try bytes("resolve_query_hex"))
        XCTAssertEqual(try ArcaReadCodec.decodeResolvedAnchor(bytes("resolve_view_hex")), 0)
        XCTAssertNil(try ArcaReadCodec.decodeResolvedAnchor(Data([0xf6])))
        let human = try ArcaPresenceIdentity(name: "Zoë", color: "#3B82F6")
        let agent = try ArcaPresenceIdentity(kind: .agent, name: "Atlas", color: "#0e7490")
        let selection = try ArcaPresenceSelection(textId: id, startAnchor: anchor, endAnchor: anchor)
        for (key, update) in [
            ("active_hex", try ArcaPresenceUpdate(identity: human, selection: selection)),
            ("idle_hex", try ArcaPresenceUpdate(identity: agent, status: .idle)),
            ("leave_hex", try ArcaPresenceUpdate(identity: human, status: .leave))
        ] {
            XCTAssertEqual(update.encode(), try bytes(key))
            XCTAssertEqual(try ArcaPresenceUpdate.decode(bytes(key)), update)
        }
        for invalid in try XCTUnwrap(vector["invalid_hex"] as? [String]) {
            XCTAssertThrowsError(try ArcaPresenceUpdate.decode(Self.hexData(invalid)))
        }
        XCTAssertThrowsError(try ArcaPresenceUpdate.decode(Data(repeating: 0, count: 769)))
        XCTAssertThrowsError(try ArcaReadCodec.encodeQuery(.anchorAt(
            textId: id, scalarIndex: .max, association: .afterConcurrent
        )))
        XCTAssertThrowsError(try ArcaReadCodec.decodeResolvedAnchor(Data([0x18, 0x00])))
        XCTAssertThrowsError(try ArcaPresenceIdentity(name: String(repeating: "🚀", count: 17), color: "#AABBCC"))
        XCTAssertThrowsError(try ArcaPresenceIdentity(name: "A\u{061c}B", color: "#AABBCC"))
    }

    #if os(macOS)
    @MainActor
    func testPresenceInterop() async throws {
        guard let value = ProcessInfo.processInfo.environment["ARCA9_PRESENCE_INTEROP_URL"],
              let url = URL(string: value) else {
            throw XCTSkip("Run with the cross-language presence driver")
        }
        let client = ArcaThinClient(documentId: .zero, scopeId: .zero)
        _ = try await client.connect(url: url)
        let session = ArcaPresenceSession(
            client: client, identity: try ArcaPresenceIdentity(kind: .agent, name: "Swift", color: "#0e7490")
        )
        session.start()
        try await waitUntil(description: "Node selection", timeout: 20) {
            session.participants.contains { $0.identity.name == "Node" && $0.range != nil }
        }
        let node = try XCTUnwrap(session.participants.first { $0.identity.name == "Node" })
        XCTAssertEqual(node.identity, try ArcaPresenceIdentity(name: "Node", color: "#3B82F6"))
        let range = try XCTUnwrap(node.range)
        XCTAssertLessThan(range.start, range.end)
        session.setSelection(try XCTUnwrap(node.update.selection))
        try await waitUntil(description: "Node leave", timeout: 20) {
            !session.participants.contains { $0.id == node.id }
        }
        let snapshot = await client.snapshot()
        let leave = try ArcaPresenceUpdate.decode(XCTUnwrap(snapshot.peerPresence[node.id]))
        XCTAssertEqual(leave.status, .leave)
        await session.stop()
        await client.disconnect()
    }

    @MainActor
    func testPresenceLiveThinSelectionAndRemapping() async throws {
        let relay = try LiveRelayProcess.start(documentId: .zero, scopeId: .zero)
        defer { relay.stop() }
        let first = ArcaThinClient(documentId: .zero, scopeId: .zero)
        let second = ArcaThinClient(documentId: .zero, scopeId: .zero)
        _ = try await first.connect(url: relay.url)
        let created = try await first.executeStep(.createRootText, undoable: true)
        let id = try XCTUnwrap(created.created.first?.id)
        let text = "a🚀b"
        _ = try await first.executeStep(.insertText(textId: id, scalarIndex: 0, text: text), undoable: true)
        _ = try await second.connect(url: relay.url)
        let a = ArcaPresenceSession(client: first, identity: try ArcaPresenceIdentity(name: "A", color: "#00aa66"))
        let b = ArcaPresenceSession(client: second, identity: try ArcaPresenceIdentity(name: "B", color: "#0066aa"))
        let range = ArcaScalarRange(start: 1, end: 2)
        let stale = try await first.capturePresenceSelection(textId: id, scalarRange: range, visibleText: "aXb")
        XCTAssertNil(stale)
        let anchor = try await first.anchorAt(textId: id, scalarIndex: 2, association: .beforeConcurrent)
        let resolved = try await second.resolveAnchor(anchor)
        XCTAssertEqual(resolved, 2)
        b.start()
        try await waitUntil(description: "second listener") { b.sessionId != nil }
        a.start()
        a.setSelection(textId: id, scalarRange: range, visibleText: text)
        try await waitUntil(description: "remote range") { b.participants.first?.range == range }
        b.follow(a.sessionId)
        _ = try await second.executeStep(.insertText(textId: id, scalarIndex: 0, text: "🎈"), undoable: true)
        try await waitUntil(description: "anchor remapping") {
            b.followedParticipant?.range == ArcaScalarRange(start: 2, end: 3)
        }
        await a.stop()
        try await waitUntil(description: "explicit leave") { b.following == nil && b.participants.isEmpty }
        await b.stop()
        await first.disconnect()
        await second.disconnect()
    }
    #endif
}

extension ArcaThinClientTests {
    func testPresenceOrdinaryAndStreamedReadsCannotOverwriteNewerHash() async throws {
        let peer = ArcaId(repeating: 17)
        let current = ArcaStateHash.randomNonZero()
        let stale = ArcaStateHash.randomNonZero()
        let result = ArcaCborCodec.encodeValue(.uint(42))
        let digest = try ArcaStateHash(bytes: Array(SHA256.hash(data: result)))
        let server = try await LocalMultiConnectionWebSocketServer.start { _, connection in
            do {
                _ = try await Self.acceptServerOpen(
                    on: connection, documentId: .zero, scopeId: .zero, sessionId: peer, stateHash: current
                )
                for streamed in [false, true] {
                    let request = try ArcaWireFrame.decode(await connection.receiveBinary())
                    let id = try XCTUnwrap(request.requestId)
                    if streamed {
                        let header = ArcaWireFrame(
                            frameType: .readStreamStart, sessionId: peer, documentId: .zero, scopeId: .zero,
                            requestId: id, payload: .readStreamStart(
                                stateHash: stale, totalBytes: UInt64(result.count), viewSha256: digest
                            )
                        )
                        let chunk = ArcaWireFrame(
                            frameType: .readStreamChunk, sessionId: peer, documentId: .zero, scopeId: .zero,
                            requestId: id, payload: .readStreamChunk(offset: 0, data: result, done: true)
                        )
                        try await connection.sendBinary(header.encode())
                        try await connection.sendBinary(chunk.encode())
                    } else {
                        let response = Self.makeReadResponseFrame(
                            sessionId: peer, documentId: .zero, scopeId: .zero, requestId: id,
                            stateHash: stale, viewBytes: result
                        )
                        try await connection.sendBinary(response.encode())
                    }
                }
                _ = try await connection.receiveBinary()
            } catch {
                await connection.close()
            }
        }
        defer { server.stop() }
        let client = ArcaThinClient(documentId: .zero, scopeId: .zero, reconnectPolicy: .disabled)
        _ = try await client.connect(url: server.url)
        let anchor = ArcaTextAnchor(cborBytes: ArcaCborCodec.encodeValue(.array([
            .bytes(peer.data), .array([.uint(0)]), .array([.uint(1)]), .uint(1)
        ])))
        for _ in 0..<2 {
            let resolved = try await client.resolveAnchor(anchor)
            XCTAssertNil(resolved)
            let snapshot = await client.snapshot()
            XCTAssertEqual(snapshot.stateHash, current)
        }
        await client.disconnect()
    }
}
