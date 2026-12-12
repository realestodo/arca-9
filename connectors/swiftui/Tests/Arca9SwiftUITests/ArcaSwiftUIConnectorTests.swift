import Foundation
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif
import SwiftUI
import Arca9TestSupport
import CArca9FFI
import CryptoKit
import Network
import XCTest
@testable import Arca9SwiftUI

final class ArcaSwiftUIConnectorTests: XCTestCase {
    // MARK: - Root texts (ADR-0022 decision 2.3, RT1)

    /// Creates one root text on `runtime` through the host command `CreateRootText` and returns the
    /// identity that the commit reports together with the commit. A host never chooses a text
    /// identity, and a text command on any identity that no change created is refused.
    @discardableResult
    private func createRootText(
        _ runtime: ArcaRuntimeHandle
    ) throws -> (textId: ArcaId, commit: ArcaCommitOutcome) {
        let commit = try runtime.createRootText()
        XCTAssertEqual(commit.created.map(\.kind), [.rootText])
        return (commit.created[0].id, commit)
    }

    // MARK: - Repository vector fixtures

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

    private static func vectorCases(_ fileName: String, key: String) throws -> [[String: Any]] {
        let root = try loadJSONObject("tests/conformance/vectors/\(fileName)")
        guard let cases = root[key] as? [[String: Any]] else {
            throw ArcaError.conformanceFailure("\(fileName) has no \(key) array")
        }
        return cases
    }

    private static func hexData(_ hex: String) throws -> Data {
        guard hex.utf8.count % 2 == 0 else {
            throw ArcaError.conformanceFailure("Odd-length hex string")
        }
        var out = Data(capacity: hex.utf8.count / 2)
        var index = hex.startIndex
        while index < hex.endIndex {
            let next = hex.index(index, offsetBy: 2)
            guard let byte = UInt8(hex[index..<next], radix: 16) else {
                throw ArcaError.conformanceFailure("Invalid hex byte \(hex[index..<next])")
            }
            out.append(byte)
            index = next
        }
        return out
    }

    /// Write version of `artifact` registered in `schemas/contract-versions.json`.
    private static func contractWriteVersion(_ artifact: String) throws -> UInt16 {
        let registry = try loadJSONObject("schemas/contract-versions.json")
        guard let artifacts = registry["artifacts"] as? [String: Any],
              let entry = artifacts[artifact] as? [String: Any],
              let write = entry["write"] as? Int,
              let read = entry["read"] as? [Int],
              read == [write] else {
            throw ArcaError.conformanceFailure("contract-versions.json has no single version for \(artifact)")
        }
        return UInt16(write)
    }

    private static func abiErrorDetail(_ error: Error) -> ArcaErrorDetailInfo? {
        guard case ArcaError.abiError(let detail) = error else {
            return nil
        }
        return detail
    }

    // MARK: - Native ABI surface

    func testAbiVersionAndCapabilitiesReportTheSingleCurrentContract() throws {
        let version = try ArcaRuntimeHandle.checkAbiVersion()
        XCTAssertEqual(version.major, 1)
        XCTAssertEqual(version.minor, 3)
        XCTAssertEqual(ArcaRuntimeHandle.abiVersion(), version)
        for minimumMinor: UInt16 in [0, 1, 2, 3] {
            XCTAssertEqual(
                try ArcaRuntimeHandle.checkAbiVersion(expectedMajor: 1, minimumMinor: minimumMinor),
                version
            )
        }

        let caps = try ArcaRuntimeHandle.capabilities()
        XCTAssertEqual(caps.abiVersion, version)
        XCTAssertEqual(caps.patchFormatVersion, UInt16(ARCA_PATCH_FORMAT_VERSION_V1))
        XCTAssertEqual(caps.textAnchorVersion, try Self.contractWriteVersion("text-anchor"))
        XCTAssertEqual(caps.capabilityFlags, ARCA_CAP_ALL)
        // Wave 5 / Native ABI 1.3 advertises 0x1E5 (adds ARCA_CAP_NATIVE_ABI_V1_3 = 0x100).
        XCTAssertEqual(ARCA_CAP_ALL, 0x1E5)
        XCTAssertEqual(caps.capabilityFlags, 0x1E5)
        XCTAssertNotEqual(caps.capabilityFlags & 0x40, 0)
        XCTAssertNotEqual(caps.capabilityFlags & ArcaNativeAbiConstants.capabilityNativeAbiV1_3, 0)

        // One version per artifact (ADR-0021): the native runtime, the schema
        // registry and the Swift wire codec name the same tuple.
        let changeBody = try Self.contractWriteVersion("change-body")
        let canonicalState = try Self.contractWriteVersion("canonical-state")
        let snapshotBlob = try Self.contractWriteVersion("snapshot-blob")
        let protocolFrame = try Self.contractWriteVersion("sync-protocol-frame")
        XCTAssertEqual(caps.defaultChangeBodyVersion, changeBody)
        XCTAssertEqual(caps.defaultCanonicalStateEpoch, canonicalState)
        XCTAssertEqual(caps.defaultSnapshotFormatVersion, snapshotBlob)
        XCTAssertEqual(caps.defaultProtocolVersion, protocolFrame)
        XCTAssertEqual(caps.supportedChangeBodyMask, UInt32(1) << (changeBody - 1))
        XCTAssertEqual(caps.supportedStateEpochMask, UInt32(1) << (canonicalState - 1))
        XCTAssertEqual(caps.supportedSnapshotVersionMask, UInt32(1) << (snapshotBlob - 1))
        XCTAssertEqual(caps.supportedProtocolVersionMask, UInt32(1) << (protocolFrame - 1))
        XCTAssertEqual(
            ArcaArtifactTuple.executable,
            ArcaArtifactTuple(
                changeBodyVersion: changeBody,
                canonicalStateEpoch: canonicalState,
                snapshotBlobVersion: snapshotBlob
            )
        )
        XCTAssertEqual(ArcaWireFrame.supportedProtocolVersion, protocolFrame)

        XCTAssertThrowsError(
            try ArcaRuntimeHandle.checkAbiVersion(expectedMajor: 1, minimumMinor: 4)
        ) { error in
            guard case ArcaError.abiError(let detail) = error else {
                XCTFail("Expected abiError, got \(error)")
                return
            }
            XCTAssertEqual(detail.codeName, "UnsupportedArtifactVersion")
        }

        XCTAssertThrowsError(
            try ArcaRuntimeHandle.checkAbiVersion(expectedMajor: 99, minimumMinor: 0)
        ) { error in
            guard case ArcaError.abiError(let detail) = error else {
                XCTFail("Expected abiError, got \(error)")
                return
            }
            XCTAssertEqual(detail.codeName, "UnsupportedArtifactVersion")
        }
    }

    func testInsertDeleteRoundTripAppliesUtf16Patches() throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        defer { try? runtime.close() }
        let textId = try createRootText(runtime).textId

        var projection = ""
        let insert = try runtime.insertText(textId: textId, scalarIndex: 0, text: "ab👋cd")
        projection = try ArcaTextInputBridge.applyConnectorTextPatches(
            current: projection,
            targetTextId: textId,
            patches: insert.patches
        )
        XCTAssertEqual(projection, try runtime.visibleText(textId: textId))

        let delete = try runtime.deleteText(textId: textId, startScalar: 2, endScalar: 3)
        projection = try ArcaTextInputBridge.applyConnectorTextPatches(
            current: projection,
            targetTextId: textId,
            patches: delete.patches
        )
        XCTAssertEqual(projection, "abcd")
        XCTAssertEqual(projection, try runtime.visibleText(textId: textId))
        XCTAssertEqual(delete.stateHash, try runtime.stateHash())
    }

    func testClosedHandleFailsClosed() throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        XCTAssertFalse(runtime.isClosed)
        XCTAssertFalse(try runtime.isPoisoned())
        try runtime.close()
        XCTAssertTrue(runtime.isClosed)
        try runtime.close() // idempotent
        XCTAssertThrowsError(try runtime.stateHash()) { error in
            XCTAssertEqual(error as? ArcaError, .runtimeDisposed)
        }
    }

    func testSnapshotRestoreRoundTripPreservesStateBytesAndAuthoring() throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        let restoreActor = try ArcaId(repeatingNonZero: 0x02)

        let rt = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        defer { try? rt.close() }
        let textId = try createRootText(rt).textId
        let heading = try rt.createHeading(level: 2, blockIndex: 0)
        XCTAssertEqual(heading.created.map(\.kind), [.component, .text])
        try rt.insertText(textId: textId, scalarIndex: 0, text: "Block Kernel 👋")
        let snap = try rt.snapshot()
        XCTAssertEqual(snap.snapshotFormatVersion, ArcaArtifactTuple.executable.snapshotBlobVersion)
        XCTAssertEqual(snap.canonicalStateEpoch, ArcaArtifactTuple.executable.canonicalStateEpoch)
        XCTAssertEqual(snap.kernelStateHash, try rt.stateHash())

        let restored = try ArcaRuntimeHandle(snapshotBytes: snap.snapshotBlobBytes, actorId: restoreActor)
        defer { try? restored.close() }
        XCTAssertEqual(try restored.visibleText(textId: textId), "Block Kernel 👋")
        XCTAssertEqual(try restored.stateHash(), snap.kernelStateHash)
        // RM4.5 R2b (J8, R5): the runtime derives the identity of the created heading and reports it,
        // so the order of the restored runtime equals the order of the source and holds that one id.
        let restoredOrder = try restored.textBlockOrder()
        XCTAssertEqual(restoredOrder, [heading.created[0].id])
        XCTAssertEqual(restoredOrder, try rt.textBlockOrder())
        // The restored runtime names the scope that its snapshot carries (a view reference is
        // same_scope), and its profile set is the accessor's, equal to the source's.
        XCTAssertEqual(restored.scopeId, rt.scopeId)
        XCTAssertEqual(try restored.stateProfiles(), try rt.stateProfiles())
        XCTAssertEqual(try restored.officialRegistrySha256(), try rt.officialRegistrySha256())

        // The restored snapshot re-exports byte-identically.
        let reexported = try restored.snapshot()
        XCTAssertEqual(reexported.snapshotBlobBytes, snap.snapshotBlobBytes)
        XCTAssertEqual(reexported.snapshotBlobHash, snap.snapshotBlobHash)
        XCTAssertEqual(reexported.canonicalStateBytes, snap.canonicalStateBytes)

        // A restored replica authors directly and converges with its origin.
        let edit = try restored.insertText(textId: textId, scalarIndex: 0, text: ">> ")
        let applied = try rt.applyChange(edit.outboundChangeBytes)
        XCTAssertEqual(applied.acceptedChanges, 1)
        XCTAssertEqual(try rt.visibleText(textId: textId), ">> Block Kernel 👋")
        XCTAssertEqual(try rt.stateHash(), edit.stateHash)
    }

    func testRestoreRejectsContractRejectionSnapshotsWithTypedErrors() throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        let caps = try ArcaRuntimeHandle.capabilities()
        let cases = try Self.vectorCases("contract-rejections.json", key: "cases")
        let snapshotCases = cases.filter { $0["rule"] as? String == "snapshot" }
        XCTAssertFalse(snapshotCases.isEmpty)
        XCTAssertTrue(snapshotCases.contains { $0["id"] as? String == "snapshot-unknown-version" })

        for vector in snapshotCases {
            let id = try XCTUnwrap(vector["id"] as? String)
            let bytes = try Self.hexData(try XCTUnwrap(vector["cbor_hex"] as? String))
            XCTAssertThrowsError(try ArcaRuntimeHandle(snapshotBytes: bytes, actorId: actorId), id) { error in
                guard let detail = Self.abiErrorDetail(error) else {
                    XCTFail("\(id): expected a typed ABI error, got \(error)")
                    return
                }
                guard vector["expected_layer"] as? String == "version" else {
                    XCTAssertNotEqual(detail.status, ARCA_STATUS_OK, id)
                    return
                }
                // The rejected version is read from the vector itself.
                guard case .map(let fields) = try? ArcaCborCodec.decodeRoot(bytes),
                      let requested = fields.first(where: {
                          if case .text("snapshot_format_version") = $0.0 { return true }
                          return false
                      }),
                      case .uint(let requestedVersion) = requested.1 else {
                    XCTFail("\(id): vector does not carry a snapshot_format_version")
                    return
                }
                XCTAssertEqual(detail.status, ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION, id)
                XCTAssertEqual(detail.codeName, "UnsupportedArtifactVersion", id)
                XCTAssertEqual(detail.subcode, ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB, id)
                XCTAssertEqual(detail.primaryValue, requestedVersion, id)
                XCTAssertEqual(detail.secondaryValue, UInt64(caps.supportedSnapshotVersionMask), id)
            }
        }

        let changeCase = try XCTUnwrap(cases.first { $0["id"] as? String == "change-unknown-version" })
        let changeBytes = try Self.hexData(try XCTUnwrap(changeCase["cbor_hex"] as? String))
        guard case .array(let changeFields) = try ArcaCborCodec.decodeRoot(changeBytes),
              case .uint(let requestedChangeVersion) = changeFields.first else {
            return XCTFail("change-unknown-version does not lead with a format version")
        }
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        defer { try? runtime.close() }
        let hashBefore = try runtime.stateHash()
        XCTAssertThrowsError(try runtime.applyChange(changeBytes)) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.codeName, "UnsupportedArtifactVersion")
            XCTAssertEqual(detail?.subcode, ARCA_SUBCODE_ARTIFACT_CHANGE_BODY)
            XCTAssertEqual(detail?.primaryValue, requestedChangeVersion)
            XCTAssertEqual(detail?.secondaryValue, UInt64(caps.supportedChangeBodyMask))
        }
        XCTAssertEqual(try runtime.stateHash(), hashBefore)
        XCTAssertFalse(try runtime.isPoisoned())
    }

    func testOfficialRegistrySha256ThroughTheAbiMatchesContractGoldensAndPin() async throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        defer { try? runtime.close() }
        let official = try runtime.officialRegistrySha256()

        // The pin of schemas/contract-versions.json (ADR-0022 rule R-a), read by value.
        let versions = try Self.loadJSONObject("schemas/contract-versions.json")
        let supporting = try XCTUnwrap(versions["supporting_profiles"] as? [String: Any])
        let officialProfile = try XCTUnwrap(supporting["component-registry-official"] as? [String: Any])
        XCTAssertEqual(official.hex, try XCTUnwrap(officialProfile["sha256"] as? String))

        // The golden ClientHello and ServerHello frames attest the official registry.
        let frames = try Self.vectorCases("contract-goldens.json", key: "frames")
        for id in ["client-hello", "server-hello"] {
            let golden = try XCTUnwrap(frames.first { $0["id"] as? String == id })
            let frame = try ArcaWireFrame.decode(try Self.hexData(try XCTUnwrap(golden["canonical_cbor_hex"] as? String)))
            switch frame.payload {
            case .clientHello(_, _, _, _, _, let sha, _, _), .serverHello(_, _, _, _, let sha, _, _):
                XCTAssertEqual(sha, official, id)
            default:
                XCTFail("\(id) golden does not decode to a Hello payload")
            }
        }

        // Every document over the official registry, restored or concurrent, pins the same SHA-256.
        let restored = try ArcaRuntimeHandle(snapshotBytes: try runtime.snapshot().snapshotBlobBytes, actorId: actorId)
        defer { try? restored.close() }
        XCTAssertEqual(try restored.officialRegistrySha256(), official)
        let docActor = try await ArcaDocumentActor(documentId: ArcaId(repeating: 0x61), scopeId: ArcaId(repeating: 0x62), actorId: actorId)
        let actorSha = try await docActor.officialRegistrySha256()
        XCTAssertEqual(actorSha, official)
        try await docActor.close()

        try runtime.close()
        XCTAssertThrowsError(try runtime.officialRegistrySha256()) { error in
            XCTAssertEqual(error as? ArcaError, .runtimeDisposed)
        }
    }

    func testStateProfileGrammarAndExecutedSetMatchTheGoldens() throws {
        // The executed set is pinned by the client-hello golden (RM4.4 run 7).
        let frames = try Self.vectorCases("contract-goldens.json", key: "frames")
        let golden = try XCTUnwrap(frames.first { $0["id"] as? String == "client-hello" })
        let frame = try ArcaWireFrame.decode(try Self.hexData(try XCTUnwrap(golden["canonical_cbor_hex"] as? String)))
        guard case .clientHello(_, _, _, _, _, _, let goldenProfiles, _) = frame.payload else {
            return XCTFail("client-hello golden carries no ClientHello payload")
        }
        // The executed set is the accessor's (the C ABI reports it; the connector keeps no copy).
        let rt = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? rt.close() }
        XCTAssertEqual(goldenProfiles, try rt.stateProfiles())

        // The wire grammar is the type-id grammar; the executed set is not part of it.
        XCTAssertTrue(ArcaStateProfile.isIdentifier("core.generic.v1"))
        XCTAssertTrue(ArcaStateProfile.isIdentifier("com.irrumpe.kanban-card"))
        for refused in ["Core.Generic.v1", "core", "core..v1", "core." + String(repeating: "a", count: 124), "core.gen eric"] {
            XCTAssertFalse(ArcaStateProfile.isIdentifier(refused), refused)
        }
        XCTAssertTrue(ArcaStateProfile.isIdentifier("core." + String(repeating: "a", count: 123)))
    }

    // MARK: - Sync protocol frames

    func testWireFrameCodecRoundTripsEveryContractGoldenFrame() throws {
        let frames = try Self.vectorCases("contract-goldens.json", key: "frames")
        XCTAssertEqual(frames.count, 25)
        XCTAssertEqual(frames.compactMap { $0["tag"] as? Int }.sorted(), Array(1...25))
        var decodedById: [String: ArcaWireFrame] = [:]
        for golden in frames {
            let id = try XCTUnwrap(golden["id"] as? String)
            let tag = try XCTUnwrap(golden["tag"] as? Int)
            let bytes = try Self.hexData(try XCTUnwrap(golden["canonical_cbor_hex"] as? String))
            let frame = try ArcaWireFrame.decode(bytes)
            XCTAssertEqual(frame.protocolVersion, ArcaWireFrame.supportedProtocolVersion, id)
            XCTAssertEqual(frame.frameType.rawValue, UInt64(tag), id)
            XCTAssertEqual(try frame.encode(), bytes, "\(id) must re-encode byte-identically")
            decodedById[id] = frame
        }

        let clientHello = try XCTUnwrap(decodedById["client-hello"])
        guard case .clientHello(_, _, let changeBody, let canonicalState, let snapshotBlob, let officialRegistry, let stateProfiles, _) = clientHello.payload else {
            return XCTFail("client-hello golden carries no ClientHello payload")
        }
        let executable = ArcaArtifactTuple.executable
        XCTAssertEqual(changeBody, [executable.changeBodyVersion])
        XCTAssertEqual(canonicalState, [executable.canonicalStateEpoch])
        XCTAssertEqual(snapshotBlob, [executable.snapshotBlobVersion])
        let profileRuntime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? profileRuntime.close() }
        XCTAssertEqual(stateProfiles, try profileRuntime.stateProfiles())

        // The Swift factory reproduces the golden ClientHello from its headers.
        guard let scopeId = clientHello.scopeId,
              case .clientHello(let maxFrameBytes, let presence, _, _, _, _, _, _) = clientHello.payload else {
            return XCTFail("client-hello golden has no scope")
        }
        var rebuilt = ArcaWireFrame.clientHello(
            sessionId: clientHello.sessionId,
            documentId: clientHello.documentId,
            scopeId: scopeId,
            officialRegistry: officialRegistry,
            stateProfiles: stateProfiles,
            maxFrameBytes: maxFrameBytes,
            presence: presence
        )
        rebuilt.requestId = clientHello.requestId
        XCTAssertEqual(rebuilt, clientHello)

        let serverHello = try XCTUnwrap(decodedById["server-hello"])
        XCTAssertNoThrow(try serverHello.validateServerHello(against: clientHello))
        XCTAssertNoThrow(try ArcaRelaySyncSession.acceptHandshakeResponse(serverHello, to: clientHello))

        let nackFrame = try XCTUnwrap(decodedById["nack"])
        guard case .nack(let nack) = nackFrame.payload else {
            return XCTFail("nack golden carries no Nack payload")
        }
        XCTAssertNil(nack.artifact)
        XCTAssertTrue(nack.offeredVersions.isEmpty && nack.supportedVersions.isEmpty)
        XCTAssertNil(nack.requiredOfficialRegistry)
        XCTAssertEqual(nack.requiredStateProfiles, [])
        XCTAssertThrowsError(try ArcaRelaySyncSession.acceptHandshakeResponse(nackFrame, to: clientHello)) { error in
            XCTAssertEqual(error as? ArcaError, .relayRejected(nack))
        }
    }

    func testWireFrameDecoderRejectsEveryContractRejectionFrame() throws {
        let cases = try Self.vectorCases("contract-rejections.json", key: "cases")
            .filter { $0["rule"] as? String == "frame" }
        XCTAssertFalse(cases.isEmpty)
        for vector in cases {
            let id = try XCTUnwrap(vector["id"] as? String)
            let bytes = try Self.hexData(try XCTUnwrap(vector["cbor_hex"] as? String))
            XCTAssertThrowsError(try ArcaWireFrame.decode(bytes), id)
        }
    }

    func testNackFieldRulesAndServerHelloRegistryMismatch() throws {
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? runtime.close() }
        let official = try runtime.officialRegistrySha256()
        var foreignHash = official.bytes
        foreignHash[0] ^= 0xff
        let foreign = try ArcaStateHash(bytes: foreignHash)
        // A grammatical profile identifier that no build executes (core.generic.v1 is executed since
        // RM4.5 R2b, so it can no longer stand for an unexecuted profile).
        let profiles = ["unknown.profile"]

        // Code-dependent field rules of the nack-frame contract rule (decision 7 and the CDDL comment).
        XCTAssertNoThrow(try ArcaWireNack(
            code: ArcaWireNack.componentRegistryMismatchCode,
            diagnostic: "room registry",
            requiredOfficialRegistry: official
        ))
        XCTAssertNoThrow(try ArcaWireNack(
            code: ArcaWireNack.unsupportedStateProfileCode,
            diagnostic: "profile",
            requiredStateProfiles: profiles
        ))
        XCTAssertThrowsError(try ArcaWireNack(
            code: ArcaWireNack.componentRegistryMismatchCode,
            diagnostic: "missing required registry"
        ))
        XCTAssertThrowsError(try ArcaWireNack(
            code: ArcaWireNack.componentRegistryMismatchCode,
            diagnostic: "registry and profiles",
            requiredStateProfiles: profiles,
            requiredOfficialRegistry: official
        ))
        XCTAssertThrowsError(try ArcaWireNack(
            code: ArcaWireNack.unsupportedStateProfileCode,
            diagnostic: "profile with registry",
            requiredStateProfiles: profiles,
            requiredOfficialRegistry: official
        ))
        XCTAssertThrowsError(try ArcaWireNack(
            code: ArcaWireNack.unsupportedStateProfileCode,
            diagnostic: "profile without profiles"
        ))
        XCTAssertThrowsError(try ArcaWireNack(code: "Rejected", diagnostic: "x", requiredOfficialRegistry: foreign))
        XCTAssertThrowsError(try ArcaWireNack(code: "Rejected", diagnostic: "x", requiredStateProfiles: profiles))
        XCTAssertThrowsError(try ArcaWireNack(code: ArcaWireNack.unsupportedArtifactVersionCode, diagnostic: "x"))
        XCTAssertThrowsError(try ArcaWireNack(
            code: ArcaWireNack.unsupportedArtifactVersionCode,
            diagnostic: "unsorted",
            artifact: .snapshotBlob,
            offeredVersions: [5, 3],
            supportedVersions: [4]
        ))
        XCTAssertThrowsError(try ArcaWireNack(code: "Rejected", diagnostic: "x", artifact: .changeBody))

        let sessionId = try ArcaId(repeatingNonZero: 0x09)
        let documentId = try ArcaId(repeatingNonZero: 0x01)
        let scopeId = try ArcaId(repeatingNonZero: 0x02)
        let executedProfiles = try runtime.stateProfiles()
        let clientHello = ArcaWireFrame.clientHello(
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            officialRegistry: official,
            stateProfiles: executedProfiles
        )
        let mismatch = try ArcaWireNack(
            code: ArcaWireNack.componentRegistryMismatchCode,
            diagnostic: "component registry mismatch",
            requiredOfficialRegistry: official
        )
        let nackFrame = ArcaWireFrame(
            frameType: .nack,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: clientHello.requestId,
            payload: .nack(mismatch)
        )
        XCTAssertEqual(try ArcaWireFrame.decode(try nackFrame.encode()), nackFrame)
        XCTAssertThrowsError(try ArcaRelaySyncSession.acceptHandshakeResponse(nackFrame, to: clientHello)) { error in
            XCTAssertEqual(error as? ArcaError, .relayRejected(mismatch))
        }

        // H5: a ServerHello carrying another official SHA-256 is refused, with the code in the message.
        let serverHello = ArcaWireFrame(
            frameType: .serverHello,
            sessionId: sessionId,
            documentId: documentId,
            scopeId: scopeId,
            requestId: clientHello.requestId,
            payload: .serverHello(
                maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                presence: true,
                artifacts: .executable,
                stateHash: try runtime.stateHash(),
                officialRegistry: official,
                stateProfiles: executedProfiles
            )
        )
        XCTAssertEqual(try ArcaWireFrame.decode(try serverHello.encode()), serverHello)
        XCTAssertNoThrow(try serverHello.validateServerHello(against: clientHello))
        var otherRegistry = serverHello
        otherRegistry.payload = .serverHello(
            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
            presence: true,
            artifacts: .executable,
            stateHash: try runtime.stateHash(),
            officialRegistry: foreign,
            stateProfiles: executedProfiles
        )
        assertInvalidCbor(prefix: "ComponentRegistryMismatch") {
            try otherRegistry.validateServerHello(against: clientHello)
        }
        assertInvalidCbor(prefix: "ComponentRegistryMismatch") {
            _ = try ArcaRelaySyncSession.acceptHandshakeResponse(otherRegistry, to: clientHello)
        }

        // H5: a room profile that the client does not execute is refused client-side.
        var unexecuted = serverHello
        unexecuted.payload = .serverHello(
            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
            presence: true,
            artifacts: .executable,
            stateHash: try runtime.stateHash(),
            officialRegistry: official,
            stateProfiles: profiles
        )
        assertInvalidCbor(prefix: "UnsupportedStateProfile") {
            try unexecuted.validateServerHello(against: clientHello)
        }
        assertInvalidCbor(prefix: "UnsupportedStateProfile") {
            _ = try ArcaRelaySyncSession.acceptHandshakeResponse(unexecuted, to: clientHello)
        }

        // A ServerHello selecting anything but the executable tuple is refused.
        var unoffered = serverHello
        unoffered.payload = .serverHello(
            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
            presence: true,
            artifacts: ArcaArtifactTuple(
                changeBodyVersion: ArcaArtifactTuple.executable.changeBodyVersion,
                canonicalStateEpoch: ArcaArtifactTuple.executable.canonicalStateEpoch,
                snapshotBlobVersion: ArcaArtifactTuple.executable.snapshotBlobVersion + 1
            ),
            stateHash: try runtime.stateHash(),
            officialRegistry: official,
            stateProfiles: executedProfiles
        )
        XCTAssertThrowsError(try unoffered.validateServerHello(against: clientHello))

        // Frames of any other protocol version are neither encoded nor decoded.
        var otherVersion = serverHello
        otherVersion.protocolVersion = ArcaWireFrame.supportedProtocolVersion + 1
        XCTAssertThrowsError(try otherVersion.encode())
    }

    /// Asserts that `body` throws `ArcaError.invalidCbor` whose message starts with `prefix`.
    private func assertInvalidCbor(prefix: String, _ body: () throws -> Void) {
        XCTAssertThrowsError(try body()) { error in
            guard case ArcaError.invalidCbor(let message) = error else {
                return XCTFail("expected invalidCbor, got \(error)")
            }
            XCTAssertTrue(message.hasPrefix(prefix), message)
        }
    }

    @MainActor
    func testChangeBatchNamingAnUnexecutedProfileFailsTheSessionAndIsNotAdmitted() async throws {
        // Rule H6. The vector change targets the zero document and scope.
        let document = try await ArcaObservableDocument.creatingRootText(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(repeatingNonZero: 0x03)
        )
        let session = ArcaRelaySyncSession(sessionId: try ArcaId(repeatingNonZero: 0x05), document: document)
        let before = try await document.engine.stateHash()
        let vector = try XCTUnwrap(
            Self.vectorCases("contract-rejections.json", key: "cases").first { $0["id"] as? String == "unsupported-profile-131" }
        )
        let change = try Self.hexData(try XCTUnwrap(vector["cbor_hex"] as? String))
        let batch = ArcaWireFrame.changeBatch(
            sessionId: session.sessionId,
            documentId: document.documentId,
            scopeId: document.scopeId,
            requestId: 1,
            changes: [change]
        )

        try await session.handleInboundFrame(batch)

        guard case .failed(let reason) = session.state else {
            return XCTFail("the session must fail, got \(session.state)")
        }
        XCTAssertTrue(reason.hasPrefix("UnsupportedStateProfile"), reason)
        let afterHash = try await document.engine.stateHash()
        XCTAssertEqual(afterHash, before, "the refused change is not admitted")
        XCTAssertNil(session.lastInboundFailure, "H6 is a terminal state, not an inbound failure")
    }

    func testSemanticCommandsMarksCommentsDatasetsTablesAndCharts() throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        // RM4.5 R2c and R5: the runtime derives the identity of a created dataset and of a created
        // view (ADR-0022 decision 2.1), and each identity is read from the created list of the
        // commit of the command that created it. The text is a root text that a host command
        // created (decision 2.3).

        let rt = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        defer { try? rt.close() }

        try rt.createParagraph(blockIndex: 0)
        let textId = try createRootText(rt).textId
        try rt.insertText(textId: textId, scalarIndex: 0, text: "Hello collaborative world")
        let markCommit = try rt.setMark(
            textId: textId,
            startScalar: 0,
            endScalar: 5,
            key: "core.bold",
            value: .bool(true),
            boundary: .expanding
        )
        XCTAssertTrue(markCommit.patches.contains(.marksChanged(textId: textId, range: ArcaUtf16Range(start: 0, len: 5))))

        let clearCommit = try rt.clearMark(
            textId: textId,
            startScalar: 0,
            endScalar: 5,
            key: "core.bold",
            boundary: .fixed
        )
        XCTAssertTrue(clearCommit.patches.contains(.marksChanged(textId: textId, range: ArcaUtf16Range(start: 0, len: 5))))

        // The thread identity is derived (ADR-0022 decision 2.1); the host passes none, and the
        // identity is read from the CommentChanged patch of the commit.
        let commentCommit = try rt.createTextComment(
            textId: textId,
            startScalar: 6,
            endScalar: 19,
            body: "Verify merge",
            createdBy: "alice",
            quotedContext: "collaborative"
        )
        guard commentCommit.patches.count == 1,
              case .commentChanged(let derivedCommentId) = commentCommit.patches[0]
        else {
            return XCTFail("a comment creation reports its identity in one commentChanged patch")
        }
        XCTAssertEqual(try rt.resolveCommentRange(commentId: derivedCommentId), ArcaScalarRange(start: 6, end: 19))

        let datasetCommit = try rt.createDataset(
            fields: [
                ArcaDatasetFieldSpec(fieldId: "service", fieldType: .text),
                ArcaDatasetFieldSpec(fieldId: "latency", fieldType: .int),
            ]
        )
        XCTAssertEqual(datasetCommit.created.map(\.kind), [.component], "a dataset owns no text")
        let datasetId = datasetCommit.created[0].id
        guard datasetCommit.patches.count == 1,
              case .componentChanged(let patchedDatasetId, _) = datasetCommit.patches[0]
        else {
            return XCTFail("a dataset creation reports its columns in one componentChanged patch")
        }
        XCTAssertEqual(patchedDatasetId, datasetId)
        let tableCommit = try rt.createTableView(datasetId: datasetId)
        XCTAssertEqual(tableCommit.created.map(\.kind), [.component])
        let tableId = tableCommit.created[0].id
        guard tableCommit.patches.count == 1,
              case .derivedChanged(let patchedTableId) = tableCommit.patches[0]
        else {
            return XCTFail("a table view creation reports its projection in one derivedChanged patch")
        }
        XCTAssertEqual(patchedTableId, tableId)
        let chartCommit = try rt.createChartView(
            datasetId: datasetId,
            labelField: "service",
            valueField: "latency"
        )
        XCTAssertEqual(chartCommit.created.map(\.kind), [.component])
        let chartId = chartCommit.created[0].id
        // The chart reports its initial fields (componentChanged) and its projection (derivedChanged).
        guard chartCommit.patches.count == 2,
              case .derivedChanged(let patchedChartId) = chartCommit.patches[1]
        else {
            return XCTFail("a chart view creation reports its projection in its derivedChanged patch")
        }
        XCTAssertEqual(patchedChartId, chartId)
        try rt.setDatasetCell(datasetId: datasetId, rowId: "r1", fieldId: "service", value: .text("relay"))
        try rt.setDatasetCell(datasetId: datasetId, rowId: "r1", fieldId: "latency", value: .int(3))

        let table = try rt.tableProjection(viewId: tableId)
        XCTAssertEqual(table.componentId, tableId)
        XCTAssertEqual(table.datasetId, datasetId)
        XCTAssertEqual(table.rows.count, 1)
        XCTAssertEqual(table.rows[0].cellValue(forField: "service"), .text("relay"))
        XCTAssertEqual(table.rows[0].cellValue(forField: "latency"), .int(3))

        let chart = try rt.chartProjection(viewId: chartId)
        XCTAssertEqual(chart.componentId, chartId)
        XCTAssertEqual(chart.points, [ArcaChartSeriesPoint(rowId: "r1", label: "relay", value: 3)])
    }

    // MARK: - Read surface (step 2)

    func testStep2ReadSurfaceReturnsTheRecordedViewsAndDecodesThem() throws {
        let root = try Self.loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        let scenarios = try XCTUnwrap(root["scenarios"] as? [[String: Any]])
        let scenario = try XCTUnwrap(scenarios.first)
        func string(_ object: [String: Any], _ key: String) throws -> String {
            try XCTUnwrap(object[key] as? String, key)
        }
        func data(_ object: [String: Any], _ key: String) throws -> Data {
            try Self.hexData(try string(object, key))
        }
        let steps = try XCTUnwrap(scenario["steps"] as? [[String: Any]])
        let texts = try XCTUnwrap(scenario["texts"] as? [[String: Any]])
        let reads = try XCTUnwrap(scenario["reads"] as? [[String: Any]])

        let author = try ArcaRuntimeHandle(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(hex: try string(scenario, "actor_id_hex"))
        )
        for step in steps {
            try author.transactHostCommand(command: try data(step, "host_command_cbor_hex"))
        }
        let restored = try ArcaRuntimeHandle(
            snapshotBytes: try data(scenario, "snapshot_blob_hex"),
            actorId: try ArcaId(hex: try string(scenario, "replica_actor_id_hex"))
        )

        // Every recorded query returns the recorded view bytes, on a runtime that replayed the host
        // commands and on a runtime restored from the snapshot. A read changes nothing.
        XCTAssertEqual(reads.count, 10)
        var recorded: [String: (query: Data, view: Data)] = [:]
        for read in reads {
            let id = try string(read, "id")
            let query = try data(read, "query_cbor_hex")
            let view = try data(read, "view_cbor_hex")
            XCTAssertEqual(try author.readData(query: query), view, "author read \(id)")
            XCTAssertEqual(try restored.readData(query: query), view, "restored read \(id)")
            recorded[id] = (query, view)
        }
        XCTAssertEqual(try author.stateHash().hex, try string(scenario, "kernel_state_hash"))
        XCTAssertEqual(try restored.stateHash().hex, try string(scenario, "kernel_state_hash"))

        // The typed reads: the tree, the fields, the texts, and the comment of the scenario.
        let titleText = try ArcaId(hex: try string(texts[0], "text_id_hex"))
        let noteText = try ArcaId(hex: try string(texts[1], "text_id_hex"))
        let rootChildren = try author.readChildren(.scopeRoot)
        XCTAssertEqual(rootChildren.count, 1)
        let cardId = try XCTUnwrap(rootChildren.first)
        let card = try author.readComponent(cardId)
        XCTAssertEqual(card.componentId, cardId)
        XCTAssertEqual(card.definition.typeId, try string(scenario, "definition_type_id"))
        XCTAssertEqual(card.definition.schemaVersion, 1)
        XCTAssertEqual(Data(card.definition.definitionHash.bytes), try data(scenario, "definition_hash_hex"))
        XCTAssertEqual(card.lifecycle, .attached(target: .scopeRoot, index: 0))
        XCTAssertEqual(card.fields.keys.sorted(), ["points", "status", "title"])
        XCTAssertEqual(card.fields["status"], .value(.text("doing")))
        XCTAssertEqual(card.fields["points"], .value(nil))
        XCTAssertEqual(card.fields["title"], .ownedText(titleText))
        XCTAssertEqual(card.slots.map(\.slot), ["notes"])
        let noteId = try XCTUnwrap(card.slots.first?.children.first)
        let notes = ArcaPlacementTarget.slot(parent: cardId, slot: "notes")
        XCTAssertEqual(try author.readChildren(notes), [noteId])
        let note = try author.readComponent(noteId)
        XCTAssertEqual(note.definition.typeId, "core.paragraph")
        XCTAssertEqual(note.lifecycle, .attached(target: notes, index: 0))
        XCTAssertEqual(note.fields["line_height"], .value(.text("1.5")))
        XCTAssertEqual(note.fields["text_align"], .value(.text("center")))
        XCTAssertEqual(note.fields["indent"], .value(nil))
        XCTAssertEqual(note.fields["text"], .ownedText(noteText))
        XCTAssertTrue(note.slots.isEmpty)

        let title = try author.readText(titleText)
        XCTAssertEqual(title.textId, titleText)
        XCTAssertEqual(title.visible, "Ship the editor")
        XCTAssertEqual(
            title.marks,
            [ArcaMarkRangeView(key: "core.bold", range: ArcaScalarRange(start: 0, end: 4), value: .bool(true))]
        )
        XCTAssertTrue(title.inlines.isEmpty)
        XCTAssertEqual(try author.readText(noteText).visible, "First note")

        let commentIds = try author.readCommentIds()
        XCTAssertEqual(commentIds.count, 1)
        let commentId = try XCTUnwrap(commentIds.first)
        let comment = try author.readComment(commentId)
        XCTAssertEqual(comment.commentId, commentId)
        XCTAssertEqual(comment.textId, titleText)
        XCTAssertEqual(comment.range, ArcaScalarRange(start: 5, end: 8))
        XCTAssertEqual(comment.status, .open)
        XCTAssertEqual(comment.messages.count, 1)
        XCTAssertEqual(comment.messages.first?.body, "check the scope")
        XCTAssertEqual(comment.messages.first?.author, .text("ana"))
        XCTAssertEqual(comment.messages.first?.operationId.actor, try ArcaId(hex: try string(scenario, "actor_id_hex")))
        XCTAssertNil(comment.quotedContext)
        XCTAssertEqual(comment.createdBy, .text("ana"))
        XCTAssertEqual(try author.readRootTexts(), [])

        // The typed query encoder builds the recorded query bytes.
        let typed: [String: ArcaReadQuery] = [
            "root-children": .children(.scopeRoot),
            "card": .component(cardId),
            "card-notes": .children(notes),
            "note": .component(noteId),
            "note-content": .children(.slot(parent: noteId, slot: "content")),
            "title-text": .text(titleText),
            "note-text": .text(noteText),
            "comment-ids": .commentIds,
            "comment": .comment(commentId),
            "root-texts": .rootTexts,
        ]
        XCTAssertEqual(typed.count, recorded.count)
        for (id, query) in typed {
            XCTAssertEqual(try ArcaReadCodec.encodeQuery(query), try XCTUnwrap(recorded[id]).query, id)
        }
        // The decoders read the recorded bytes without a runtime.
        XCTAssertEqual(try ArcaReadCodec.decodeComponentView(try XCTUnwrap(recorded["card"]).view), card)
        XCTAssertEqual(try ArcaReadCodec.decodeTextView(try XCTUnwrap(recorded["title-text"]).view), title)
        XCTAssertEqual(try ArcaReadCodec.decodeCommentView(try XCTUnwrap(recorded["comment"]).view), comment)

        // Refusals: a query outside the grammar, an unknown identity, and a view of another shape.
        XCTAssertThrowsError(try author.readData(query: Data([0x81, 0x07])))
        XCTAssertThrowsError(try author.readComponent(ArcaId(repeating: 0xee)))
        XCTAssertThrowsError(try author.readText(ArcaId(repeating: 0xee)))
        XCTAssertThrowsError(try author.readComment(ArcaId(repeating: 0xee)))
        XCTAssertThrowsError(try ArcaReadCodec.decodeComponentView(Data([0x80])))
        XCTAssertThrowsError(try ArcaReadCodec.decodeTextView(try XCTUnwrap(recorded["card"]).view))
        XCTAssertThrowsError(try ArcaReadCodec.decodeCommentView(try XCTUnwrap(recorded["title-text"]).view))
    }

    func testStep2ReadCoverageScenarioReturnsTheRecordedViewsAndDecodesEveryFieldKind() throws {
        let root = try Self.loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        let scenarios = try XCTUnwrap(root["read_scenarios"] as? [[String: Any]])
        XCTAssertEqual(scenarios.count, 2)
        let scenario = try XCTUnwrap(scenarios.first)
        func string(_ object: [String: Any], _ key: String) throws -> String {
            try XCTUnwrap(object[key] as? String, key)
        }
        func data(_ object: [String: Any], _ key: String) throws -> Data {
            try Self.hexData(try string(object, key))
        }
        let steps = try XCTUnwrap(scenario["steps"] as? [[String: Any]])
        let reads = try XCTUnwrap(scenario["reads"] as? [[String: Any]])
        let author = try ArcaRuntimeHandle(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(hex: try string(scenario, "actor_id_hex"))
        )
        for step in steps {
            let commit = try author.transactHostCommand(command: try data(step, "host_command_cbor_hex"))
            XCTAssertEqual(commit.outboundChangeBytes, try data(step, "outbound_change_cbor_hex"))
        }
        let restored = try ArcaRuntimeHandle(
            snapshotBytes: try data(scenario, "snapshot_blob_hex"),
            actorId: try ArcaId(hex: try string(scenario, "replica_actor_id_hex"))
        )
        XCTAssertEqual(try author.stateHash().hex, try string(scenario, "kernel_state_hash"))
        XCTAssertEqual(reads.count, 10)
        var view: [String: Data] = [:]
        for read in reads {
            let id = try string(read, "id")
            let query = try data(read, "query_cbor_hex")
            let recorded = try data(read, "view_cbor_hex")
            XCTAssertEqual(try author.readData(query: query), recorded, "author read \(id)")
            XCTAssertEqual(try restored.readData(query: query), recorded, "restored read \(id)")
            view[id] = recorded
        }

        // A root text with an inline atom: the atom is one scalar of the visible text.
        let rootTexts = try author.readRootTexts()
        XCTAssertEqual(rootTexts.count, 1)
        let text = try author.readText(try XCTUnwrap(rootTexts.first))
        XCTAssertEqual(text, try ArcaReadCodec.decodeTextView(try XCTUnwrap(view["text"])))
        XCTAssertEqual(text.visible, "Hello\u{FFFC} world")
        XCTAssertEqual(text.inlines.count, 1)
        XCTAssertEqual(text.inlines.first?.index, 5)
        XCTAssertEqual(text.inlines.first?.kind, "core.mention")

        // A dataset: an immutable register and a map with its two visible entries.
        let dataset = try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["dataset"]))
        XCTAssertEqual(try author.readComponent(dataset.componentId), dataset)
        XCTAssertEqual(dataset.definition.typeId, "core.dataset")
        XCTAssertEqual(dataset.lifecycle, .detached)
        guard case .map(let cells)? = dataset.fields["cells"] else {
            return XCTFail("the cells field is a map")
        }
        XCTAssertEqual(cells.count, 2)
        XCTAssertTrue(cells.map(\.value).contains(.text("alpha")))
        XCTAssertTrue(cells.map(\.value).contains(.int(7)))
        guard case .value(let columns)? = dataset.fields["columns"] else {
            return XCTFail("the columns field is a register")
        }
        XCTAssertNotNil(columns)

        // A table view: its reference names the dataset.
        let tableView = try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["table-view"]))
        XCTAssertEqual(
            tableView.fields["source"],
            .reference(ArcaComponentReference(targetScope: .zero, targetComponent: dataset.componentId))
        )

        // Lifecycles: a tombstoned component, a detached one, and a root with no child.
        XCTAssertEqual(try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["tombstoned"])).lifecycle, .tombstoned)
        XCTAssertEqual(try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["detached"])).lifecycle, .detached)
        XCTAssertEqual(try author.readChildren(.scopeRoot), [])

        // A resolved comment with a reply, in display order, with a text author and a bytes author.
        let comment = try ArcaReadCodec.decodeCommentView(try XCTUnwrap(view["comment"]))
        XCTAssertEqual(try author.readComment(comment.commentId), comment)
        XCTAssertEqual(try author.readCommentIds(), [comment.commentId])
        XCTAssertEqual(comment.status, .resolved)
        XCTAssertEqual(comment.range, ArcaScalarRange(start: 0, end: 5))
        XCTAssertEqual(comment.messages.map(\.body), ["first", "second"])
        XCTAssertEqual(comment.messages.first?.author, .text("ana"))
        XCTAssertEqual(comment.messages.last?.author, .bytes(Data([0x01, 0x02])))
        XCTAssertEqual(comment.quotedContext, "Hello")
    }

    func testStep2ReviewDecoderKeepsBomBigNegativesDeepValuesAndDistinctMapKeys() throws {
        // A text view whose visible text starts with U+FEFF: text-view = [id, visible, [], []].
        var textView = Data([0x84, 0x50])
        textView.append(Data(repeating: 0x22, count: 16))
        textView.append(Data([0x68, 0xEF, 0xBB, 0xBF, 0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x80, 0x80]))
        let text = try ArcaReadCodec.decodeTextView(textView)
        XCTAssertEqual(text.visible.unicodeScalars.count, 6)
        XCTAssertEqual(text.visible.unicodeScalars.first?.value, 0xFEFF)

        // A component view: [id, [type, 1, hash], [1], fields, []] with one register and one map.
        func componentView(fields: Data) -> Data {
            var view = Data([0x85, 0x50])
            view.append(Data(repeating: 0x11, count: 16))
            view.append(Data([0x83, 0x69]))
            view.append(Data("example.x".utf8))
            view.append(Data([0x01, 0x58, 0x20]))
            view.append(Data(repeating: 0x44, count: 32))
            view.append(Data([0x81, 0x01]))
            view.append(fields)
            view.append(Data([0x80]))
            return view
        }
        // fields = {"n": [0, -2^63 - 1]}: the value keeps its canonical bytes.
        let bigNegative = Data([0x3B, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])
        var numberFields = Data([0xA1, 0x61, 0x6E, 0x82, 0x00])
        numberFields.append(bigNegative)
        let number = try ArcaReadCodec.decodeComponentView(componentView(fields: numberFields))
        XCTAssertEqual(number.fields["n"], .value(.rawCanonicalCbor(bigNegative)))

        // fields = {"d": [0, value]} with a value nested 40 arrays deep.
        var deep = Data(repeating: 0x81, count: 40)
        deep.append(0x00)
        var deepFields = Data([0xA1, 0x61, 0x64, 0x82, 0x00])
        deepFields.append(deep)
        XCTAssertNoThrow(try ArcaReadCodec.decodeComponentView(componentView(fields: deepFields)))

        // fields = {"m": [1, {"é" precomposed: 1, "e" + U+0301: 2}]}: two byte-distinct keys that are
        // canonically equivalent stay two entries, in the order of the view.
        var mapFields = Data([0xA1, 0x61, 0x6D, 0x82, 0x01, 0xA2])
        mapFields.append(Data([0x62, 0xC3, 0xA9, 0x01]))
        mapFields.append(Data([0x63, 0x65, 0xCC, 0x81, 0x02]))
        let mapped = try ArcaReadCodec.decodeComponentView(componentView(fields: mapFields))
        guard case .map(let entries)? = mapped.fields["m"] else {
            return XCTFail("the field m is a map")
        }
        XCTAssertEqual(entries.count, 2)
        XCTAssertEqual(entries.map { Array($0.key.utf8) }, [[0xC3, 0xA9], [0x65, 0xCC, 0x81]])
        XCTAssertEqual(entries.map(\.value), [.int(1), .int(2)])
    }

    func testStep2ReviewReadConcurrencyScenarioReplaysWithARemoteActorAndDecodesItsViews() throws {
        let root = try Self.loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        let scenarios = try XCTUnwrap(root["read_scenarios"] as? [[String: Any]])
        let scenario = try XCTUnwrap(scenarios.first { ($0["id"] as? String) == "read-concurrency" })
        func string(_ object: [String: Any], _ key: String) throws -> String {
            try XCTUnwrap(object[key] as? String, key)
        }
        func data(_ object: [String: Any], _ key: String) throws -> Data {
            try Self.hexData(try string(object, key))
        }
        let steps = try XCTUnwrap(scenario["steps"] as? [[String: Any]])
        let reads = try XCTUnwrap(scenario["reads"] as? [[String: Any]])
        let author = try ArcaRuntimeHandle(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(hex: try string(scenario, "actor_id_hex"))
        )
        for step in steps {
            let stepId = try string(step, "id")
            if step["remote_change_cbor_hex"] != nil {
                // A change of the remote actor of the scenario: the author applies it.
                _ = try author.applyChange(try data(step, "remote_change_cbor_hex"))
            } else {
                let commit = try author.transactHostCommand(command: try data(step, "host_command_cbor_hex"))
                XCTAssertEqual(commit.outboundChangeBytes, try data(step, "outbound_change_cbor_hex"), stepId)
            }
            XCTAssertEqual(try author.stateHash().hex, try string(step, "kernel_state_hash"), stepId)
        }
        let restored = try ArcaRuntimeHandle(
            snapshotBytes: try data(scenario, "snapshot_blob_hex"),
            actorId: try ArcaId(hex: try string(scenario, "replica_actor_id_hex"))
        )
        XCTAssertEqual(try author.stateHash().hex, try string(scenario, "kernel_state_hash"))
        XCTAssertEqual(reads.count, 15)
        var view: [String: Data] = [:]
        for read in reads {
            let id = try string(read, "id")
            let query = try data(read, "query_cbor_hex")
            let recorded = try data(read, "view_cbor_hex")
            XCTAssertEqual(try author.readData(query: query), recorded, "author read \(id)")
            XCTAssertEqual(try restored.readData(query: query), recorded, "restored read \(id)")
            view[id] = recorded
        }

        // A text that starts with U+FEFF keeps it; the deleted inline atom is not listed.
        let bom = try ArcaReadCodec.decodeTextView(try XCTUnwrap(view["bom-text"]))
        XCTAssertEqual(bom.visible.unicodeScalars.first?.value, 0xFEFF)
        XCTAssertEqual(bom.visible.unicodeScalars.count, 23)
        XCTAssertEqual(bom.inlines.count, 1)
        XCTAssertEqual(bom.inlines.first?.index, 6)
        XCTAssertEqual(bom.marks.map(\.key), ["core.bold", "core.bold", "core.italic"])
        XCTAssertEqual(try ArcaReadCodec.decodeTextView(try XCTUnwrap(view["empty-text"])).visible, "")
        XCTAssertEqual(try author.readRootTexts().count, 3)

        // A slot with three children: the index order is the order of attachment.
        let quote = try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["quote"]))
        let contested = try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["contested-paragraph"]))
        let last = try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["last-child"]))
        XCTAssertEqual(quote.slots.count, 1)
        XCTAssertEqual(quote.slots.first?.slot, "content")
        XCTAssertEqual(quote.slots.first?.children.count, 3)
        XCTAssertEqual(quote.slots.first?.children.first, contested.componentId)
        XCTAssertEqual(quote.slots.first?.children.last, last.componentId)
        let slot = ArcaPlacementTarget.slot(parent: quote.componentId, slot: "content")
        XCTAssertEqual(contested.lifecycle, .attached(target: slot, index: 0))
        XCTAssertEqual(last.lifecycle, .attached(target: slot, index: 2))
        XCTAssertEqual(
            try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["detached-child"])).lifecycle,
            .detached
        )
        XCTAssertEqual(
            try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["tombstoned-child"])).lifecycle,
            .tombstoned
        )

        // Concurrent register writes: the candidate of the greater actor wins, and a winning Clear
        // reads as unset.
        XCTAssertEqual(contested.fields["indent"], .value(.int(3)))
        XCTAssertEqual(contested.fields["text_align"], .value(nil))

        // A map: canonical key order (shorter keys first), without the cleared key.
        let drawing = try ArcaReadCodec.decodeComponentView(try XCTUnwrap(view["drawing"]))
        guard case .some(.map(let elements)) = drawing.fields["elements"] else {
            return XCTFail("the elements field is a map")
        }
        XCTAssertEqual(elements.map { Array($0.key.utf8) }, [[0x62], [0x61, 0x61], [0xC3, 0xA9]])
        // A register with an integer below -2^63, a text that starts with U+FEFF, and a deep value.
        guard case .some(.value(.some(.map(let state)))) = drawing.fields["app_state"] else {
            return XCTFail("the app_state field is a set map")
        }
        var byName: [String: ArcaMarkValue] = [:]
        for (name, value) in state {
            byName[name] = value
        }
        XCTAssertEqual(
            byName["n"],
            .rawCanonicalCbor(Data([0x3B, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]))
        )
        guard case .some(.text(let bomValue)) = byName["bom"] else {
            return XCTFail("the bom entry is a text")
        }
        XCTAssertEqual(bomValue.unicodeScalars.map(\.value), [0xFEFF, 0x78])
        var depth = 0
        var cursor = byName["deep"]
        while case .some(.array(let items)) = cursor, items.count == 1 {
            depth += 1
            cursor = items[0]
        }
        XCTAssertEqual(depth, 40)

        // A thread in display order with a status that two actors wrote concurrently, and a comment
        // on an empty range.
        let thread = try ArcaReadCodec.decodeCommentView(try XCTUnwrap(view["thread"]))
        XCTAssertEqual(thread.status, .open)
        XCTAssertEqual(thread.messages.map(\.body), ["first", "from remote", "third"])
        let collapsed = try ArcaReadCodec.decodeCommentView(try XCTUnwrap(view["collapsed"]))
        XCTAssertEqual(collapsed.range.start, collapsed.range.end)
        XCTAssertEqual(try author.readCommentIds().count, 2)
    }

    // MARK: - Host-defined block scenario (C3)

    func testC3HostDefinedBlockReplaysFromRecordedHostCommandBytes() throws {
        let root = try Self.loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        let scenarios = try XCTUnwrap(root["scenarios"] as? [[String: Any]])
        XCTAssertEqual(scenarios.count, 1)
        func string(_ object: [String: Any], _ key: String) throws -> String {
            try XCTUnwrap(object[key] as? String, key)
        }
        func data(_ object: [String: Any], _ key: String) throws -> Data {
            try Self.hexData(try string(object, key))
        }
        for scenario in scenarios {
            let id = try string(scenario, "id")
            let actor = try ArcaId(hex: try string(scenario, "actor_id_hex"))
            let replicaActor = try ArcaId(hex: try string(scenario, "replica_actor_id_hex"))
            let finalHash = try string(scenario, "kernel_state_hash")
            let snapshot = try data(scenario, "snapshot_blob_hex")
            let registryKeys = try data(scenario, "registry_keys_cbor_hex")
            let steps = try XCTUnwrap(scenario["steps"] as? [[String: Any]])
            let texts = try XCTUnwrap(scenario["texts"] as? [[String: Any]])

            // The author replays the host command bytes: every commit reports the recorded
            // change, identities, and state.
            let author = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actor)
            var changes: [Data] = []
            for step in steps {
                let stepId = try string(step, "id")
                let commit = try author.transactHostCommand(command: try data(step, "host_command_cbor_hex"))
                XCTAssertEqual(commit.createdCbor, try data(step, "created_identities_cbor_hex"), "\(id)/\(stepId) created")
                XCTAssertEqual(commit.outboundChangeBytes, try data(step, "outbound_change_cbor_hex"), "\(id)/\(stepId) change")
                XCTAssertEqual(commit.stateHash.hex, try string(step, "kernel_state_hash"), "\(id)/\(stepId) state")
                changes.append(commit.outboundChangeBytes)
            }
            XCTAssertEqual(try author.snapshot().snapshotBlobBytes, snapshot, "\(id) author snapshot")
            // The host definition resolves by its key to the recorded hash.
            let typeId = try string(scenario, "definition_type_id")
            XCTAssertEqual(
                Data(try author.resolveDefinition(typeId: typeId).definitionHash.bytes),
                try data(scenario, "definition_hash_hex")
            )

            // A replica in delivery order, and a replica in reverse order that holds each change
            // until its causes arrive.
            let ordered = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: replicaActor)
            for change in changes {
                _ = try ordered.applyChange(change)
            }
            let reversed = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: replicaActor)
            var pending: UInt64 = .max
            for change in changes.reversed() {
                pending = try reversed.applyChange(change).pendingChanges
            }
            XCTAssertEqual(pending, 0, "\(id) nothing stays pending")
            let restored = try ArcaRuntimeHandle(snapshotBytes: snapshot, actorId: replicaActor)

            let runtimes: [(String, ArcaRuntimeHandle)] = [
                ("author", author), ("ordered replica", ordered), ("reversed replica", reversed), ("restored", restored),
            ]
            for (who, runtime) in runtimes {
                XCTAssertEqual(try runtime.stateHash().hex, finalHash, "\(id) \(who) state")
                XCTAssertEqual(try runtime.registryKeysData(), registryKeys, "\(id) \(who) registry keys")
                for text in texts {
                    let textId = try ArcaId(hex: try string(text, "text_id_hex"))
                    XCTAssertEqual(try runtime.visibleText(textId: textId), try string(text, "visible_text"), "\(id) \(who) text")
                }
            }
        }
    }

    // MARK: - Host commands (RM4.5 R5)

    private struct HostCommandGoldens {
        let commands: [(id: String, tag: Int, bytes: Data)]
        let transactions: [(id: String, members: [String], bytes: Data)]
        let registryKeys: Data
        let rejections: [(id: String, bytes: Data)]

        func command(_ id: String) throws -> Data {
            try XCTUnwrap(commands.first { $0.id == id }).bytes
        }
    }

    private static func hostCommandGoldens() throws -> HostCommandGoldens {
        let root = try loadJSONObject("tests/conformance/vectors/host-command-goldens.json")
        func entries(_ key: String) throws -> [[String: Any]] {
            try XCTUnwrap(root[key] as? [[String: Any]])
        }
        return HostCommandGoldens(
            commands: try entries("commands").map {
                (
                    try XCTUnwrap($0["id"] as? String),
                    try XCTUnwrap($0["tag"] as? Int),
                    try hexData(try XCTUnwrap($0["canonical_cbor_hex"] as? String))
                )
            },
            transactions: try entries("transactions").map {
                (
                    try XCTUnwrap($0["id"] as? String),
                    try XCTUnwrap($0["members"] as? [String]),
                    try hexData(try XCTUnwrap($0["canonical_cbor_hex"] as? String))
                )
            },
            registryKeys: try hexData(try XCTUnwrap(try entries("registry_keys")[0]["canonical_cbor_hex"] as? String)),
            rejections: try entries("rejections")
                .filter { $0["rule"] as? String == "host-command" }
                .map {
                    (
                        try XCTUnwrap($0["id"] as? String),
                        try hexData(try XCTUnwrap($0["cbor_hex"] as? String))
                    )
                }
        )
    }

    func testHostCommandEncoderReproducesTheGoldensAndTheDecoderIsClosed() throws {
        let goldens = try Self.hostCommandGoldens()
        // S13: the closed decoder reads every golden command and transaction, and the encoder
        // re-encodes what it read to the same bytes; every step tag and the batch are covered.
        var tags = Set<Int>()
        for entry in goldens.commands {
            guard case .step(let command) = try ArcaHostCommandCodec.decode(entry.bytes) else {
                return XCTFail("\(entry.id) is a step command")
            }
            XCTAssertEqual(try ArcaHostCommandCodec.encodeStep(command), entry.bytes, entry.id)
            tags.insert(entry.tag)
        }
        // Every step tag: 1 to 13, 15 (the root text creation of ADR-0022 decision 2.3), 16 (the
        // inline atom of ADR-0024 decision 1), 17 and 18 (the comment reply and status of ADR-0024
        // decision 5), and 19 (SetScopePolicy of ADR-0027 Wave 1).
        XCTAssertEqual(tags, Set(1...13).union([15, 16, 17, 18, 19]))
        let seven = ArcaId(repeating: 0x07)
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(
                ArcaHostCommandCodec.appendCommentStep(commentId: seven, body: "agreed", author: "reviewer")
            ),
            try goldens.command("append-comment")
        )
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(
                ArcaHostCommandCodec.setCommentStatusStep(commentId: seven, status: .resolved)
            ),
            try goldens.command("set-comment-status")
        )
        for entry in goldens.transactions {
            guard case .transaction(let commands) = try ArcaHostCommandCodec.decode(entry.bytes) else {
                return XCTFail("\(entry.id) is a transaction")
            }
            XCTAssertEqual(try ArcaHostCommandCodec.encodeTransaction(commands), entry.bytes, entry.id)
            XCTAssertEqual(commands.count, entry.members.count, entry.id)
            for (command, member) in zip(commands, entry.members) {
                XCTAssertEqual(try ArcaHostCommandCodec.encodeStep(command), try goldens.command(member), member)
            }
        }
        for rejection in goldens.rejections {
            XCTAssertThrowsError(try ArcaHostCommandCodec.decode(rejection.bytes), rejection.id)
        }
        XCTAssertThrowsError(try ArcaHostCommandCodec.encodeTransaction([]))

        // The sugar builders produce the bytes of the golden commands for the same arguments.
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? runtime.close() }
        let keys = try runtime.registryKeys()
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(.createRootText),
            try goldens.command("create-root-text")
        )
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(try ArcaHostCommandCodec.createHeadingStep(keys: keys, level: 2)),
            try goldens.command("create-component")
        )
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(.insertInline(
                textId: ArcaId(repeating: 0x11),
                scalarIndex: 6,
                kind: .mention,
                value: ArcaHostCommandCodec.mentionValue(ref: "user:1", label: "Ada")
            )),
            try goldens.command("insert-inline")
        )
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(.insertInline(
                textId: ArcaId(repeating: 0x11),
                scalarIndex: 0,
                kind: .inlineEquation,
                value: ArcaHostCommandCodec.inlineEquationValue(tex: "E = mc^2")
            )),
            try goldens.command("insert-inline-equation")
        )
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(try ArcaHostCommandCodec.createTableViewStep(
                keys: keys,
                scopeId: ArcaId(repeating: 0x00),
                datasetId: ArcaId(repeating: 0x31)
            )),
            try goldens.command("create-component-with-reference")
        )
        XCTAssertEqual(
            try ArcaHostCommandCodec.encodeStep(ArcaHostCommandCodec.attachToScopeRootStep(
                componentId: ArcaId(repeating: 0x34),
                before: .start,
                after: .component(ArcaId(repeating: 0x35))
            )),
            try goldens.command("attach-component")
        )
        let neighbors = try ArcaHostCommandCodec.blockNeighbors(order: [ArcaId(repeating: 0xaa), ArcaId(repeating: 0xbb)], blockIndex: 1)
        XCTAssertEqual(neighbors.before, .component(ArcaId(repeating: 0xaa)))
        XCTAssertEqual(neighbors.after, .component(ArcaId(repeating: 0xbb)))
        XCTAssertThrowsError(try ArcaHostCommandCodec.blockNeighbors(order: [], blockIndex: 1))
        XCTAssertEqual(
            try ArcaHostCommandCodec.datasetCellKey(rowId: "row-1", fieldId: "score"),
            try ArcaHostCommandCodec.datasetCellKey(rowId: "row-1", fieldId: "score")
        )

        // The created-identities decoder is closed: kind 4, a 15-byte id, and a trailing byte fail,
        // and kind 3 is a root text (ADR-0022 decision 2.3).
        let component = ArcaCborCodec.encodeValue(.array([.array([.uint(0), .bytes(Data(repeating: 1, count: 16))])]))
        XCTAssertEqual(
            try ArcaHostCommandCodec.decodeCreatedIdentities(component),
            [ArcaCreatedIdentity(kind: .component, id: ArcaId(repeating: 1))]
        )
        XCTAssertEqual(
            try ArcaHostCommandCodec.decodeCreatedIdentities(
                ArcaCborCodec.encodeValue(.array([.array([.uint(3), .bytes(Data(repeating: 2, count: 16))])]))
            ),
            [ArcaCreatedIdentity(kind: .rootText, id: ArcaId(repeating: 2))]
        )
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeCreatedIdentities(
            ArcaCborCodec.encodeValue(.array([.array([.uint(4), .bytes(Data(repeating: 1, count: 16))])]))
        ))
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeCreatedIdentities(
            ArcaCborCodec.encodeValue(.array([.array([.uint(0), .bytes(Data(repeating: 1, count: 15))])]))
        ))
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeCreatedIdentities(component + Data([0])))
    }

    func testRegistryKeysResolveDefinitionsAndReportKeyConflicts() throws {
        let goldens = try Self.hostCommandGoldens()
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? runtime.close() }

        // The accessor returns the list that the regeneration command produced and the oracle verified.
        XCTAssertEqual(try runtime.registryKeysData(), goldens.registryKeys)
        let keys = try runtime.registryKeys()
        XCTAssertEqual(keys.map(\.definitionHash.bytes), keys.map(\.definitionHash.bytes).sorted { $0.lexicographicallyPrecedes($1) })
        // Every official key resolves to the hash that the reference pinned in the golden command.
        guard case .step(.createComponent(let heading, _, _)) = try ArcaHostCommandCodec.decode(try goldens.command("create-component")) else {
            return XCTFail("create-component golden is a CreateComponent")
        }
        XCTAssertEqual(try runtime.resolveDefinition(typeId: "core.heading").definitionHash, heading.definitionHash)
        for typeId in ["core.paragraph", "core.heading", "core.dataset", "core.table-view", "core.chart-view"] {
            XCTAssertEqual(try runtime.resolveDefinition(typeId: typeId).typeId, typeId)
        }
        XCTAssertThrowsError(try runtime.resolveDefinition(typeId: "core.heading", schemaVersion: 2)) { error in
            XCTAssertEqual(error as? ArcaError, .unsupportedComponentVersion(typeId: "core.heading", schemaVersion: 2))
        }

        // Two definitions that share one key are both kept by the registry (rule R-e); the connector
        // resolves neither and reports the conflict with both hashes.
        guard case .step(.appendRegistryDefinitions(let appended)) = try ArcaHostCommandCodec.decode(
            try goldens.command("append-registry-definitions")
        ), case .rawCanonicalCbor(let definitionBytes) = appended[0],
              case .map(let entries) = try ArcaCborCodec.decodeRoot(definitionBytes) else {
            return XCTFail("the append golden carries one definition")
        }
        func variant(_ capabilities: [String]) -> ArcaMarkValue {
            let edited = entries.map { entry -> (ArcaCborCodec.Value, ArcaCborCodec.Value) in
                if case .text("type_id") = entry.0 { return (entry.0, .text("example.shared")) }
                if case .text("capabilities") = entry.0 { return (entry.0, .array(capabilities.map { .text($0) })) }
                return entry
            }
            return .rawCanonicalCbor(ArcaCborCodec.encodeValue(.map(edited)))
        }
        let before = try runtime.registryKeys().count
        try runtime.transactHostCommand(command: ArcaHostCommandCodec.encodeStep(
            .appendRegistryDefinitions(definitions: [variant(["example.first"]), variant(["example.second"])])
        ))
        let after = try runtime.registryKeys()
        XCTAssertEqual(after.count, before + 2)
        let shared = after.filter { $0.typeId == "example.shared" }
        XCTAssertEqual(shared.count, 2)
        XCTAssertThrowsError(try runtime.resolveDefinition(typeId: "example.shared")) { error in
            XCTAssertEqual(
                error as? ArcaError,
                .definitionKeyConflict(typeId: "example.shared", schemaVersion: 1, hashes: shared.map(\.definitionHash))
            )
        }
        // The official keys still resolve beside the conflict.
        XCTAssertEqual(try runtime.resolveDefinition(typeId: "core.heading").definitionHash, heading.definitionHash)

        // The registry-keys decoder is closed.
        func entry(_ hashByte: UInt8, typeId: String = "core.paragraph", version: ArcaCborCodec.Value = .uint(1)) -> ArcaCborCodec.Value {
            .array([.bytes(Data(repeating: hashByte, count: 32)), .text(typeId), version])
        }
        func list(_ entries: ArcaCborCodec.Value...) -> Data {
            ArcaCborCodec.encodeValue(.array(entries))
        }
        XCTAssertEqual(try ArcaHostCommandCodec.decodeRegistryKeys(list(entry(1), entry(2))).count, 2)
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeRegistryKeys(list(entry(2), entry(1))), "unsorted")
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeRegistryKeys(list(entry(1), entry(1))), "repeated hash")
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeRegistryKeys(list(.array([.bytes(Data(count: 31)), .text("core.a"), .uint(1)]))), "31-byte hash")
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeRegistryKeys(list(entry(1, version: .text("1")))), "text version")
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeRegistryKeys(list(entry(1, typeId: ""))), "empty type id")
        XCTAssertThrowsError(try ArcaHostCommandCodec.decodeRegistryKeys(list(entry(1)) + Data([0])), "trailing byte")
    }

    func testHostCommandSurfaceCommitsStepsAndNamesCreatedIdentities() throws {
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? runtime.close() }
        // The executed state-profile set is the accessor's, sorted, and the client-hello-v4 golden's.
        let profiles = try runtime.stateProfiles()
        XCTAssertEqual(profiles, profiles.sorted())
        XCTAssertFalse(profiles.isEmpty)

        // One creating command through the one-shot entry reports a component and its owned text.
        let keys = try runtime.registryKeys()
        let paragraphBytes = try ArcaHostCommandCodec.encodeStep(try ArcaHostCommandCodec.createParagraphStep(keys: keys))
        let commit = try runtime.transactHostCommand(command: paragraphBytes)
        XCTAssertEqual(commit.created.map(\.kind), [.component, .text])
        XCTAssertEqual(commit.createdCbor, ArcaCborCodec.encodeValue(.array(commit.created.map {
            .array([.uint(UInt64($0.kind.rawValue)), .bytes($0.id.data)])
        })))
        let text = commit.created[1].id
        // A step inside an open transaction names the identity that the previous step created.
        let tx = try runtime.beginTransaction(undoable: true)
        let attach = try runtime.executeHostCommand(
            txHandle: tx,
            command: ArcaHostCommandCodec.encodeStep(ArcaHostCommandCodec.attachToScopeRootStep(
                componentId: commit.created[0].id, before: .start, after: .end
            ))
        )
        XCTAssertEqual(attach.created, [])
        XCTAssertEqual(attach.createdCbor, Data([0x80]))
        try runtime.executeHostCommand(
            txHandle: tx,
            command: ArcaHostCommandCodec.encodeStep(.insertText(textId: text, scalarIndex: 0, text: "hi"))
        )
        try runtime.commitTransaction(txHandle: tx)
        XCTAssertEqual(try runtime.visibleText(textId: text), "hi")
        XCTAssertEqual(try runtime.textBlockOrder(), [commit.created[0].id])
        // A batch is not a step, and a malformed command is a codec failure of the ABI.
        let tx2 = try runtime.beginTransaction(undoable: true)
        XCTAssertThrowsError(try runtime.executeHostCommand(
            txHandle: tx2,
            command: ArcaHostCommandCodec.encodeTransaction([.insertText(textId: text, scalarIndex: 0, text: "x")])
        )) { error in
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "StructuralError")
        }
        try runtime.abortTransaction(txHandle: tx2)
        XCTAssertThrowsError(try runtime.transactHostCommand(command: Data())) { error in
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "CodecError")
        }
        // CreateComment reports the derived identity of the thread.
        let comment = try runtime.createComment(textId: text, startScalar: 0, endScalar: 2, body: "note", createdBy: "alice", quotedContext: "hi")
        XCTAssertEqual(comment.created.map(\.kind), [.comment])
        XCTAssertEqual(try runtime.resolveCommentRange(commentId: comment.created[0].id), ArcaScalarRange(start: 0, end: 2))
    }

    func testCommentReplyAndStatusTravelAsHostCommands17And18() throws {
        // Setup as in testHostCommandSurfaceCommitsStepsAndNamesCreatedIdentities: a paragraph whose
        // text holds "hi", and one comment on the scalar range 0 to 2.
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? runtime.close() }
        let keys = try runtime.registryKeys()
        let paragraphBytes = try ArcaHostCommandCodec.encodeStep(try ArcaHostCommandCodec.createParagraphStep(keys: keys))
        let commit = try runtime.transactHostCommand(command: paragraphBytes)
        XCTAssertEqual(commit.created.map(\.kind), [.component, .text])
        let text = commit.created[1].id
        let tx = try runtime.beginTransaction(undoable: true)
        try runtime.executeHostCommand(
            txHandle: tx,
            command: ArcaHostCommandCodec.encodeStep(ArcaHostCommandCodec.attachToScopeRootStep(
                componentId: commit.created[0].id, before: .start, after: .end
            ))
        )
        try runtime.executeHostCommand(
            txHandle: tx,
            command: ArcaHostCommandCodec.encodeStep(.insertText(textId: text, scalarIndex: 0, text: "hi"))
        )
        try runtime.commitTransaction(txHandle: tx)
        XCTAssertEqual(try runtime.visibleText(textId: text), "hi")
        let comment = try runtime.createComment(textId: text, startScalar: 0, endScalar: 2, body: "note", createdBy: "alice", quotedContext: "hi")
        XCTAssertEqual(comment.created.map(\.kind), [.comment])
        let commentId = comment.created[0].id

        // Tag 17: one reply is one change whose only patch is commentChanged for the thread.
        let replied = try runtime.appendComment(commentId: commentId, body: "second", author: "bob")
        XCTAssertEqual(replied.patches, [.commentChanged(commentId: commentId)])
        // Tag 18: resolving and reopening are each one change with the same patch.
        let resolved = try runtime.resolveComment(commentId: commentId)
        XCTAssertEqual(resolved.patches, [.commentChanged(commentId: commentId)])
        let reopened = try runtime.reopenComment(commentId: commentId)
        XCTAssertEqual(reopened.patches, [.commentChanged(commentId: commentId)])

        // The runtime refuses an unknown thread and an empty reply as invalid ranges.
        let unknown = ArcaId(repeating: 0x5a)
        XCTAssertThrowsError(try runtime.appendComment(commentId: unknown, body: "lost", author: "bob")) { error in
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "InvalidRange")
        }
        XCTAssertThrowsError(try runtime.setCommentStatus(commentId: unknown, status: .resolved)) { error in
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "InvalidRange")
        }
        XCTAssertThrowsError(try runtime.appendComment(commentId: commentId, body: "", author: "bob")) { error in
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "InvalidRange")
        }
        // The thread keeps its range through the reply and the status writes.
        XCTAssertEqual(try runtime.resolveCommentRange(commentId: commentId), ArcaScalarRange(start: 0, end: 2))
    }

    func testSugarInsertsInlineAtomsAndReportsTextInsertedThenInlineChanged() throws {
        // RM4.7 T2 (ADR-0024 decision 1): one inline atom is one scalar, U+FFFC, with an immutable
        // typed payload. The sugar builds host command 16, and the patches are `TextInserted` then
        // `InlineChanged` at the same UTF-16 position.
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? runtime.close() }
        let textId = try createRootText(runtime).textId
        try runtime.insertText(textId: textId, scalarIndex: 0, text: "ab")
        func inserted(_ start: UInt64) -> ArcaPatch {
            .textInserted(textId: textId, range: ArcaUtf16Range(start: start, len: 1), text: "\u{FFFC}")
        }
        func changed(_ start: UInt64) -> ArcaPatch {
            .inlineChanged(textId: textId, range: ArcaUtf16Range(start: start, len: 1))
        }

        let mention = try runtime.insertMention(textId: textId, scalarIndex: 1, ref: "user:1", label: "Ada")
        XCTAssertEqual(mention.patches, [inserted(1), changed(1)])
        XCTAssertNil(mention.patchDecodeFailure)
        XCTAssertFalse(mention.requiresProjectionResync)
        XCTAssertEqual(try runtime.visibleText(textId: textId), "a\u{FFFC}b")

        XCTAssertEqual(try runtime.insertDate(textId: textId, scalarIndex: 0, value: "2026-11-13").patches, [inserted(0), changed(0)])
        XCTAssertEqual(try runtime.insertInlineEquation(textId: textId, scalarIndex: 4, tex: "E = mc^2").patches, [inserted(4), changed(4)])
        XCTAssertEqual(try runtime.insertFootnoteReference(textId: textId, scalarIndex: 2, identifier: "fn-1").patches, [inserted(2), changed(2)])
        XCTAssertEqual(
            try runtime.insertInline(
                textId: textId,
                scalarIndex: 5,
                kind: .mention,
                value: ArcaHostCommandCodec.mentionValue(ref: "user:2", label: nil)
            ).patches,
            [inserted(5), changed(5)]
        )
        XCTAssertEqual(try runtime.visibleText(textId: textId), "\u{FFFC}a\u{FFFC}\u{FFFC}b\u{FFFC}\u{FFFC}")

        // A deletion that covers an atom reports it before the removal.
        let removed = try runtime.deleteText(textId: textId, startScalar: 0, endScalar: 1)
        XCTAssertEqual(
            removed.patches,
            [changed(0), .textDeleted(textId: textId, range: ArcaUtf16Range(start: 0, len: 1))]
        )
        // A typed U+FFFC is ordinary text.
        XCTAssertEqual(try runtime.insertText(textId: textId, scalarIndex: 0, text: "\u{FFFC}").patches, [inserted(0)])

        // The kind and the value are checked: the class of every text catalog failure is InvalidRange.
        for attempt in [
            { try runtime.insertMention(textId: textId, scalarIndex: 1, ref: "", label: nil) },
            { try runtime.insertFootnoteReference(textId: textId, scalarIndex: 1, identifier: "a b") },
            { try runtime.insertDate(textId: textId, scalarIndex: 1, value: "") },
        ] {
            XCTAssertThrowsError(try attempt()) { error in
                XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "InvalidRange")
            }
        }
        // The closed decoder of the connector refuses what the runtime refuses.
        XCTAssertThrowsError(try ArcaHostCommandCodec.decode(try ArcaHostCommandCodec.encodeStep(.insertInline(
            textId: textId, scalarIndex: 0, kind: .date, value: ArcaHostCommandCodec.mentionValue(ref: "u", label: nil)
        ))))
        XCTAssertThrowsError(try ArcaHostCommandCodec.decode(ArcaCborCodec.encodeValue(.array([
            .uint(16),
            .array([.bytes(Data(repeating: 0x11, count: 16)), .uint(0), .text("core.link"), .map([(.text("ref"), .text("u"))])]),
        ]))))
    }

    @MainActor
    func testObservableDocumentAppliesInlineAtomsIncrementallyAndSyncsTheActor() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x41),
            scopeId: ArcaId(repeating: 0x42),
            actorId: try ArcaId(repeatingNonZero: 0x07)
        )
        _ = try await doc.insertText(scalarIndex: 0, text: "ab")
        let mention = try await doc.insertMention(scalarIndex: 1, ref: "user:1", label: "Ada")
        XCTAssertEqual(mention.patches.count, 2)
        // The projection follows the two patches, with no resynchronization: an inline patch is a
        // refresh of the text range.
        XCTAssertEqual(doc.primaryVisibleText, "a\u{FFFC}b")
        let engineVisible = try await doc.engine.visibleText(textId: doc.primaryTextId)
        XCTAssertEqual(doc.primaryVisibleText, engineVisible)
        XCTAssertEqual(doc.projectionResyncCount, 0)
        _ = try await doc.undoLastLocalChange()
        XCTAssertEqual(doc.primaryVisibleText, "ab")
        XCTAssertEqual(doc.projectionResyncCount, 0)

        // The actor exposes the same API.
        let actor = try await ArcaDocumentActor(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x08))
        let root = try await actor.createRootText()
        let textId = root.created[0].id
        _ = try await actor.insertText(textId: textId, scalarIndex: 0, text: "xy")
        let viaActor = try await actor.insertMention(textId: textId, scalarIndex: 1, ref: "user:3", label: nil)
        XCTAssertEqual(viaActor.patches.count, 2)
        let visible = try await actor.visibleText(textId: textId)
        XCTAssertEqual(visible, "x\u{FFFC}y")
    }

    func testSugarPlacesSeveralBlocksOfOneTransactionInTheRequestedOrder() throws {
        // RM4.5 review fix F2: the sugar seeds a local order mirror once per transaction, inserts
        // each created and placed block at its index, and computes the neighbors of the next block
        // from the mirror, as the Rust BlockPlacer does.
        func components(_ outcome: ArcaCommitOutcome) -> [ArcaId] {
            outcome.created.filter { $0.kind == .component }.map(\.id)
        }
        let runtime = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x01))
        defer { try? runtime.close() }
        // An empty document: two blocks at indices 0 and 1 of one transaction.
        let two = try runtime.transact(commands: [
            .createParagraph(blockIndex: 0),
            .createHeading(level: 2, blockIndex: 1),
        ])
        let first = components(two)
        XCTAssertEqual(first.count, 2)
        XCTAssertEqual(try runtime.textBlockOrder(), first)
        // The non-empty document [a, b]: x at 1, y at the end (3), and z at 1 again.
        let mixed = try runtime.transact(commands: [
            .createParagraph(blockIndex: 1),
            .createParagraph(blockIndex: 3),
            .createParagraph(blockIndex: 1),
        ])
        let next = components(mixed)
        XCTAssertEqual(try runtime.textBlockOrder(), [first[0], next[2], next[0], first[1], next[1]])
        // The step form: a commit or an abort drops the mirror, so the next transaction reads the
        // committed order again; a refused index changes nothing.
        let tx = try runtime.beginTransaction(undoable: true)
        let appended = try runtime.executeCommandOutcome(txHandle: tx, command: .createParagraph(blockIndex: 5))
        XCTAssertThrowsError(try runtime.executeCommandOutcome(txHandle: tx, command: .createParagraph(blockIndex: 7)))
        _ = try runtime.executeCommandOutcome(txHandle: tx, command: .createParagraph(blockIndex: 6))
        try runtime.commitTransaction(txHandle: tx)
        XCTAssertEqual(try runtime.textBlockOrder().count, 7)
        XCTAssertEqual(try runtime.textBlockOrder()[5], appended.created.first(where: { $0.kind == .component })?.id)
        let aborted = try runtime.beginTransaction(undoable: true)
        _ = try runtime.executeCommandOutcome(txHandle: aborted, command: .createParagraph(blockIndex: 7))
        try runtime.abortTransaction(txHandle: aborted)
        let after = try runtime.beginTransaction(undoable: true)
        XCTAssertThrowsError(
            try runtime.executeCommandOutcome(txHandle: after, command: .createParagraph(blockIndex: 8)),
            "an aborted transaction leaves no mirror behind"
        )
        try runtime.abortTransaction(txHandle: after)
        // Three blocks on an empty document, and the same index twice (the later request first).
        let three = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x02))
        defer { try? three.close() }
        let created = try three.transact(commands: [
            .createParagraph(blockIndex: 0),
            .createParagraph(blockIndex: 1),
            .createHeading(level: 1, blockIndex: 2),
        ])
        XCTAssertEqual(try three.textBlockOrder(), components(created))
        let twice = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: try ArcaId(repeatingNonZero: 0x03))
        defer { try? twice.close() }
        let both = try twice.transact(commands: [
            .createParagraph(blockIndex: 0),
            .createParagraph(blockIndex: 0),
        ])
        XCTAssertEqual(try twice.textBlockOrder(), Array(components(both).reversed()))
    }

    func testAbiLayoutGuardAcceptsTheHeaderAndRejectsAMismatchWithAClearError() throws {
        // RM4.5 review fix F2 (ADR-0019 section 6): the library reports sizeof(ArcaCommand) and
        // sizeof(ArcaCommitResult), and the connector compares them with the structs of the header it
        // compiled on first use.
        let header = ArcaRuntimeHandle.headerLayout
        XCTAssertEqual(header, ArcaAbiLayoutInfo(commandSize: 112, commitResultSize: 144))
        XCTAssertEqual(try ArcaRuntimeHandle.libraryLayout(), header)
        XCTAssertNoThrow(try ArcaRuntimeHandle.requireCompatibleAbiLayout())
        XCTAssertNoThrow(try ArcaRuntimeHandle.verifyAbiLayout(library: header, header: header))
        // A library of the earlier generation (ArcaCommand was 128 bytes) and a stale header read of
        // ArcaCommitResult are refused with both layouts named.
        for (library, expected) in [
            (ArcaAbiLayoutInfo(commandSize: 128, commitResultSize: 144), "ArcaCommand 128"),
            (ArcaAbiLayoutInfo(commandSize: 112, commitResultSize: 120), "ArcaCommitResult 120"),
        ] {
            XCTAssertThrowsError(try ArcaRuntimeHandle.verifyAbiLayout(library: library, header: header)) { error in
                XCTAssertEqual(error as? ArcaError, .abiLayoutMismatch(library: library, header: header))
                let message = "\(error)"
                XCTAssertTrue(message.contains(expected), message)
                XCTAssertTrue(message.contains("ArcaCommand 112") && message.contains("ArcaCommitResult 144"), message)
                XCTAssertTrue(message.contains("build_apple_xcframework.py"), message)
                XCTAssertFalse(message.contains("dylib"), message)
                XCTAssertTrue(message.contains("module cache"), message)
            }
        }
        // RM7a (SW3) + Wave 5 (v1.3): ABI version mismatch guard accepts 1.3+ and rejects stale minor or wrong major cleanly.
        XCTAssertNoThrow(try ArcaRuntimeHandle.verifyAbiVersion(found: ArcaAbiVersion(major: 1, minor: 3)))
        XCTAssertNoThrow(try ArcaRuntimeHandle.verifyAbiVersion(found: ArcaAbiVersion(major: 1, minor: 4)))
        XCTAssertThrowsError(
            try ArcaRuntimeHandle.verifyAbiVersion(
                found: ArcaAbiVersion(major: 1, minor: 2)
            )
        ) { error in
            XCTAssertEqual(
                error as? ArcaError,
                .abiVersionMismatch(found: ArcaAbiVersion(major: 1, minor: 2), requiredMajor: 1, requiredMinor: 3)
            )
            XCTAssertTrue("\(error)".contains("build_apple_xcframework.py"))
        }
        XCTAssertThrowsError(
            try ArcaRuntimeHandle.verifyAbiVersion(
                found: ArcaAbiVersion(major: 1, minor: 1),
                requiredMajor: 1,
                requiredMinor: 2
            )
        ) { error in
            XCTAssertEqual(
                error as? ArcaError,
                .abiVersionMismatch(found: ArcaAbiVersion(major: 1, minor: 1), requiredMajor: 1, requiredMinor: 2)
            )
            XCTAssertTrue("\(error)".contains("build_apple_xcframework.py"))
        }
        // RM7a (SW8): deinit HANDLE_BUSY diagnostic counter records busy status cleanly.
        let busyBefore = ArcaRuntimeHandle.destroyBusyCount
        ArcaRuntimeHandle.recordDestroyStatus(UInt32(ARCA_STATUS_OK), triggerAssertion: false)
        XCTAssertEqual(ArcaRuntimeHandle.destroyBusyCount, busyBefore)
        ArcaRuntimeHandle.recordDestroyStatus(UInt32(ARCA_STATUS_HANDLE_BUSY), triggerAssertion: false)
        XCTAssertEqual(ArcaRuntimeHandle.destroyBusyCount, busyBefore + 1)
    }

    func testSessionUndoRedoCoversDeletionsMarksComponentsMovesAndGrouping() async throws {
        let docId = try ArcaId(repeatingNonZero: 0x41)
        let scopeId = try ArcaId(repeatingNonZero: 0x42)
        let actorId = try ArcaId(repeatingNonZero: 0x43)
        let handle = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorId)
        defer { try? handle.close() }

        XCTAssertFalse(try handle.canUndo())
        XCTAssertFalse(try handle.canRedo())
        XCTAssertNil(try handle.undo())
        XCTAssertNil(try handle.redo())

        // 1. Create root text and insert "Hello world"
        let rootTextId = try createRootText(handle).textId
        try handle.closeUndoGroup()
        _ = try handle.insertText(textId: rootTextId, scalarIndex: 0, text: "Hello world")
        try handle.closeUndoGroup()

        // 2. Delete "Hello " -> "world"
        _ = try handle.deleteText(textId: rootTextId, startScalar: 0, endScalar: 6)
        XCTAssertEqual(try handle.visibleText(textId: rootTextId), "world")
        try handle.closeUndoGroup()

        // 3. Apply bold mark
        _ = try handle.setMark(
            textId: rootTextId,
            startScalar: 0,
            endScalar: 5,
            key: "core.bold",
            value: .bool(true),
            boundary: .expanding
        )
        XCTAssertEqual(try handle.readText(rootTextId).marks.count, 1)
        try handle.closeUndoGroup()

        // 4. Create two headings (attached to scope root)
        let h1Commit = try handle.createHeading(level: 1, blockIndex: 0)
        guard let h1 = h1Commit.created.first(where: { $0.kind == .component })?.id else {
            XCTFail("Expected heading 1 component id")
            return
        }
        try handle.closeUndoGroup()
        let h2Commit = try handle.createHeading(level: 2, blockIndex: 1)
        guard let h2 = h2Commit.created.first(where: { $0.kind == .component })?.id else {
            XCTFail("Expected heading 2 component id")
            return
        }
        try handle.closeUndoGroup()
        XCTAssertEqual(try handle.rootChildren(), [h1, h2])

        // 5. Update field "level" on h1 from 1 -> 3
        let setLevelCbor = try ArcaHostCommandCodec.encodeStep(
            .setField(
                componentId: h1,
                field: "level",
                key: nil,
                value: .set(.int(3))
            )
        )
        _ = try handle.transactHostCommand(undoable: true, command: setLevelCbor)
        XCTAssertEqual(try handle.readComponent(h1).fields["level"], .value(.int(3)))
        try handle.closeUndoGroup()

        // 6. Move h2 before h1
        let moveH2Cbor = try ArcaHostCommandCodec.encodeStep(
            .place(
                kind: .move,
                componentId: h2,
                target: .scopeRoot,
                before: .start,
                after: .component(h1)
            )
        )
        _ = try handle.transactHostCommand(undoable: true, command: moveH2Cbor)
        XCTAssertEqual(try handle.rootChildren(), [h2, h1])
        try handle.closeUndoGroup()

        // Undo & redo move
        XCTAssertNotNil(try handle.undo())
        XCTAssertEqual(try handle.rootChildren(), [h1, h2])
        XCTAssertTrue(try handle.canRedo())
        XCTAssertNotNil(try handle.redo())
        XCTAssertEqual(try handle.rootChildren(), [h2, h1])
        XCTAssertNotNil(try handle.undo())
        XCTAssertEqual(try handle.rootChildren(), [h1, h2])

        // Undo field write
        XCTAssertNotNil(try handle.undo())
        XCTAssertEqual(try handle.readComponent(h1).fields["level"], .value(.int(1)))

        // Undo heading creations
        XCTAssertNotNil(try handle.undo())
        XCTAssertEqual(try handle.rootChildren(), [h1])
        XCTAssertNotNil(try handle.undo())
        XCTAssertEqual(try handle.rootChildren(), [])

        // Undo mark
        XCTAssertNotNil(try handle.undo())
        XCTAssertTrue(try handle.readText(rootTextId).marks.isEmpty)

        // Undo deletion -> restores "Hello world", then redo deletion -> "world"
        XCTAssertNotNil(try handle.undo())
        XCTAssertEqual(try handle.visibleText(textId: rootTextId), "Hello world")
        XCTAssertNotNil(try handle.redo())
        XCTAssertEqual(try handle.visibleText(textId: rootTextId), "world")

        // Coalescing vs closeUndoGroup() boundary on ArcaDocumentActor
        let actor = try await ArcaDocumentActor(documentId: docId, scopeId: scopeId, actorId: actorId)
        defer { Task { try? await actor.close() } }
        let actorRoot = try await actor.createRootText()
        guard let actorTextId = actorRoot.created.first(where: { $0.kind == .rootText })?.id else {
            XCTFail("Expected actor root text id")
            return
        }
        try await actor.closeUndoGroup()
        _ = try await actor.insertText(textId: actorTextId, scalarIndex: 0, text: "a")
        _ = try await actor.insertText(textId: actorTextId, scalarIndex: 1, text: "b")
        try await actor.closeUndoGroup()
        _ = try await actor.insertText(textId: actorTextId, scalarIndex: 2, text: "c")
        let visABC = try await actor.visibleText(textId: actorTextId)
        XCTAssertEqual(visABC, "abc")
        let actorCanUndo = try await actor.canUndo()
        let actorCanRedo = try await actor.canRedo()
        XCTAssertTrue(actorCanUndo)
        XCTAssertFalse(actorCanRedo)
        let undo1 = try await actor.undo()
        XCTAssertNotNil(undo1)
        let visAB = try await actor.visibleText(textId: actorTextId)
        XCTAssertEqual(visAB, "ab")
        let undo2 = try await actor.undo()
        XCTAssertNotNil(undo2)
        let visEmpty = try await actor.visibleText(textId: actorTextId)
        XCTAssertEqual(visEmpty, "")
        let redo1 = try await actor.redo()
        XCTAssertNotNil(redo1)
        let visAB2 = try await actor.visibleText(textId: actorTextId)
        XCTAssertEqual(visAB2, "ab")
        let redo2 = try await actor.redo()
        XCTAssertNotNil(redo2)
        let visABC2 = try await actor.visibleText(textId: actorTextId)
        XCTAssertEqual(visABC2, "abc")
        let actorCanRedoAfter = try await actor.canRedo()
        XCTAssertFalse(actorCanRedoAfter)
        let redoEmpty = try await actor.redo()
        XCTAssertNil(redoEmpty)
    }

    func testUtf16ScalarMappingAndGraphemeNavigation() throws {
        // "A" (1 scalar, 1 utf16) + "👋🏽" (2 scalars, 4 utf16) + "👨‍👩‍👧" (5 scalars, 8 utf16) + "e\u{0301}" (2 scalars, 2 utf16) + "Z" (1 scalar, 1 utf16)
        let sample = "A👋🏽👨‍👩‍👧e\u{0301}Z"
        XCTAssertEqual(sample.unicodeScalars.count, 11)
        XCTAssertEqual(sample.utf16.count, 16)

        // Mid-surrogate offset inside "👋" (utf16 offset 2) snaps down to scalar index 1
        XCTAssertEqual(ArcaTextInputBridge.utf16OffsetToScalarIndex(in: sample, utf16Offset: 2), 1)
        XCTAssertEqual(ArcaTextInputBridge.scalarIndexToUtf16Offset(in: sample, scalarIndex: 1), 1)
        XCTAssertEqual(ArcaTextInputBridge.scalarIndexToUtf16Offset(in: sample, scalarIndex: 3), 5)

        let scalarRange = ArcaScalarRange(start: 1, end: 8)
        let utf16Range = ArcaTextInputBridge.scalarRangeToUtf16Range(in: sample, scalarRange: scalarRange)
        XCTAssertEqual(utf16Range, ArcaUtf16Range(start: 1, len: 12))
        XCTAssertEqual(
            ArcaTextInputBridge.utf16RangeToScalarRange(in: sample, utf16Range: utf16Range),
            scalarRange
        )

        // Grapheme navigation must step over whole extended grapheme clusters:
        // Cluster boundaries in scalars: 0 ("A"), 1 ("👋🏽"), 3 ("👨‍👩‍👧"), 8 ("e\u{0301}"), 10 ("Z"), 11 (end)
        var cursor: UInt64 = 0
        var forwardStops: [UInt64] = [cursor]
        while cursor < 11 {
            cursor = ArcaTextInputBridge.nextGraphemeScalarIndex(in: sample, from: cursor)
            forwardStops.append(cursor)
        }
        XCTAssertEqual(forwardStops, [0, 1, 3, 8, 10, 11])

        var backwardStops: [UInt64] = [cursor]
        while cursor > 0 {
            cursor = ArcaTextInputBridge.previousGraphemeScalarIndex(in: sample, from: cursor)
            backwardStops.append(cursor)
        }
        XCTAssertEqual(backwardStops, [11, 10, 8, 3, 1, 0])

        // Snapping an interior scalar index inside the ZWJ family emoji snaps to the cluster start (3)
        XCTAssertEqual(ArcaTextInputBridge.nearestGraphemeBoundaryScalarIndex(in: sample, scalarIndex: 5), 3)
        // Snapping inside combining acute accent snaps to start of "e\u{0301}" (8)
        XCTAssertEqual(ArcaTextInputBridge.nearestGraphemeBoundaryScalarIndex(in: sample, scalarIndex: 9), 8)
    }

    func testSelectionAnchorPairAndIMECompositionBridge() throws {
        let actorA = try ArcaId(repeatingNonZero: 0x01)
        let actorB = try ArcaId(repeatingNonZero: 0x02)

        let rtA = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorA)
        defer { try? rtA.close() }
        let rtB = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorB)
        defer { try? rtB.close() }

        // Replica B learns the root text by applying the change that created it.
        let (textId, creation) = try createRootText(rtA)
        try rtB.applyChange(creation.outboundChangeBytes)
        let base = try rtA.insertText(textId: textId, scalarIndex: 0, text: "Hello world")
        try rtB.applyChange(base.outboundChangeBytes)

        // Anchor selection around "world" ([6, 11)) on replica A
        let selectionPair = try ArcaSelectionAnchorPair.capture(
            in: rtA,
            textId: textId,
            scalarRange: ArcaScalarRange(start: 6, end: 11)
        )
        XCTAssertEqual(try selectionPair.resolve(in: rtA), ArcaScalarRange(start: 6, end: 11))

        // Concurrent prefix insertion on replica B shifts selection to [10, 15)
        let remoteEdit = try rtB.insertText(textId: textId, scalarIndex: 0, text: "🌍>>>")
        try rtA.applyChange(remoteEdit.outboundChangeBytes)
        XCTAssertEqual(try selectionPair.resolve(in: rtA), ArcaScalarRange(start: 10, end: 15))

        // IME composition state lifecycle
        var ime = ArcaIMECompositionState()
        XCTAssertFalse(ime.isComposing)
        ime.setMarkedText(
            "nihao",
            replacementScalarRange: ArcaScalarRange(start: 10, end: 15),
            selectedRangeWithinMarkedUtf16: ArcaUtf16Range(start: 5, len: 0)
        )
        XCTAssertTrue(ime.isComposing)
        let cmds = ime.commitComposition(
            textId: textId,
            committedText: "你好",
            defaultInsertionScalarIndex: 0
        )
        XCTAssertFalse(ime.isComposing)
        XCTAssertEqual(
            cmds,
            [
                .deleteText(textId: textId, startScalar: 10, endScalar: 15),
                .insertText(textId: textId, scalarIndex: 10, text: "你好"),
            ]
        )
        try rtA.transact(undoable: true, commands: cmds)
        XCTAssertEqual(try rtA.visibleText(textId: textId), "🌍>>>Hello 你好")
    }

    func testDocumentActorSerializesConcurrentTasks() async throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        let docActor = try await ArcaDocumentActor(documentId: .zero, scopeId: .zero, actorId: actorId)
        let creation = try await docActor.createRootText()
        XCTAssertEqual(creation.created.map(\.kind), [.rootText])
        let textId = creation.created[0].id

        try await withThrowingTaskGroup(of: Void.self) { group in
            for i in 0..<8 {
                group.addTask {
                    _ = try await docActor.insertText(textId: textId, scalarIndex: 0, text: "\(i)")
                }
            }
            try await group.waitForAll()
        }

        let finalVisible = try await docActor.visibleText(textId: textId)
        XCTAssertEqual(finalVisible.count, 8)
        for i in 0..<8 {
            XCTAssertTrue(finalVisible.contains("\(i)"))
        }
        try await docActor.close()
        let closed = await docActor.isClosed()
        XCTAssertTrue(closed)
    }

    @MainActor
    func testObservableDocumentTwoReplicaConvergenceAndSelectionRemapping() async throws {
        let actorA = try ArcaId(repeatingNonZero: 0x01)
        let actorB = try ArcaId(repeatingNonZero: 0x02)

        // Replica A creates the primary text (ADR-0022 decision 2.3, RT1); replica B names the
        // same identity and learns the text by applying the change that created it.
        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: .zero,
            scopeId: .zero,
            actorId: actorA
        )
        let textId = docA.primaryTextId
        let docB = try await ArcaObservableDocument.open(
            documentId: .zero,
            scopeId: .zero,
            actorId: actorB,
            primaryTextId: textId
        )
        XCTAssertEqual(docA.pendingOutboundChangeCount, 1)
        for change in docA.drainOutboundChanges() {
            try await docB.applyRemoteChange(change)
        }

        let seed = try await docA.insertText(scalarIndex: 0, text: "alpha beta")
        // Initial collapsed caret at (0, 0) advances to (10, 10) after inserting 10 scalars
        XCTAssertEqual(docA.selectionScalarRange, ArcaScalarRange(start: 10, end: 10))
        try await docB.applyRemoteChange(seed.outboundChangeBytes)
        _ = docA.drainOutboundChanges()
        XCTAssertEqual(docA.primaryVisibleText, "alpha beta")
        XCTAssertEqual(docB.primaryVisibleText, "alpha beta")

        _ = try await docA.transact(commands: [
            .createTextComment(
                textId: textId,
                startScalar: 6,
                endScalar: 10,
                body: "on beta",
                createdBy: "alice",
                quotedContext: ""
            )
        ])
        // The document tracks the thread under its derived identity, which it learns from the
        // CommentChanged patch; the host passes no identifier.
        XCTAssertEqual(docA.commentRanges.count, 1)
        guard let commentId = docA.commentRanges.keys.first else {
            return XCTFail("the document tracks the created comment")
        }
        XCTAssertEqual(docA.commentRanges[commentId], ArcaScalarRange(start: 6, end: 10))

        // Place selection on docA around "beta" ([6, 10))
        try await docA.updateSelection(scalarRange: ArcaScalarRange(start: 6, end: 10))

        // Concurrent edits on docA and docB
        try await docA.insertText(scalarIndex: 10, text: "!")
        try await docB.insertText(scalarIndex: 0, text: "✨ ")

        for change in docA.drainOutboundChanges() {
            try await docB.applyRemoteChange(change)
        }
        for change in docB.drainOutboundChanges() {
            try await docA.applyRemoteChange(change)
        }

        XCTAssertEqual(docA.primaryVisibleText, "✨ alpha beta!")
        XCTAssertEqual(docB.primaryVisibleText, "✨ alpha beta!")
        XCTAssertEqual(docA.stateHash, docB.stateHash)
        // Selection and comment range around "beta" ([6, 10)) shifted by "✨ " (2 scalars) to [8, 12)
        XCTAssertEqual(docA.selectionScalarRange, ArcaScalarRange(start: 8, end: 12))
        XCTAssertEqual(docA.commentRanges[commentId], ArcaScalarRange(start: 8, end: 12))
    }

    func testEmptyQuotedContextParityAndHostileCborBounds() throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)

        let rtDirect = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        defer { try? rtDirect.close() }
        let rtBatch = try ArcaRuntimeHandle(documentId: .zero, scopeId: .zero, actorId: actorId)
        defer { try? rtBatch.close() }
        // Both runtimes share the actor, so the creation derives the same identity in each.
        let textId = try createRootText(rtDirect).textId
        XCTAssertEqual(try createRootText(rtBatch).textId, textId)

        try rtDirect.insertText(textId: textId, scalarIndex: 0, text: "hello")
        try rtBatch.insertText(textId: textId, scalarIndex: 0, text: "hello")

        let c1 = try rtDirect.createTextComment(
            textId: textId,
            startScalar: 0,
            endScalar: 5,
            body: "b",
            createdBy: "u",
            quotedContext: ""
        )
        let c2 = try rtBatch.transact(commands: [
            .createTextComment(
                textId: textId,
                startScalar: 0,
                endScalar: 5,
                body: "b",
                createdBy: "u",
                quotedContext: ""
            )
        ])
        XCTAssertEqual(c1.changeId, c2.changeId)
        XCTAssertEqual(c1.stateHash, c2.stateHash)

        // Non-canonical 1-byte uint for value 5 (0x18, 0x05)
        XCTAssertThrowsError(try ArcaCborCodec.decodePatchListV1(Data([0x81, 0x18, 0x05])))
        // Trailing bytes after empty array
        XCTAssertThrowsError(try ArcaCborCodec.decodePatchListV1(Data([0x80, 0x00])))
        // Truncated array
        XCTAssertThrowsError(try ArcaCborCodec.decodePatchListV1(Data([0x82, 0x01])))
        // 64-bit huge byte-string and array lengths near Int.max must fail closed without trapping
        XCTAssertThrowsError(
            try ArcaCborCodec.decodePatchListV1(
                Data([0x81, 0x5b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff])
            )
        )
        XCTAssertThrowsError(
            try ArcaCborCodec.decodePatchListV1(
                Data([0x9b, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff])
            )
        )
    }

    /// ADR-0022 decision 9 (patch-list version 1): every patch is `[kind, payload]`. The literal bytes
    /// were produced by the independent encoder of tools/oracle/cbor.py, not by the code under test.
    func testPatchListDecodesEveryKindOfTheKindTable() throws {
        func list(_ hex: String) throws -> [ArcaPatch] {
            try ArcaCborCodec.decodePatchListV1(Data([0x81]) + Self.hexData(hex))
        }
        let text = try ArcaId(repeatingNonZero: 0x01)
        let comment = try ArcaId(repeatingNonZero: 0x04)
        let component = try ArcaId(repeatingNonZero: 0x05)
        let parent = try ArcaId(repeatingNonZero: 0x06)
        XCTAssertEqual(
            try list("8200845001010101010101010101010101010101020565616c706861"),
            [.textInserted(textId: text, range: ArcaUtf16Range(start: 2, len: 5), text: "alpha")]
        )
        XCTAssertEqual(
            try list("82018350010101010101010101010101010101010004"),
            [.textDeleted(textId: text, range: ArcaUtf16Range(start: 0, len: 4))]
        )
        XCTAssertEqual(
            try list("8203815004040404040404040404040404040404"),
            [.commentChanged(commentId: comment)]
        )
        // Kind 4 (ADR-0024 decision 1, typed by RM4.7 T2): the payload of the kinds 1 and 2.
        XCTAssertEqual(
            try list("820483500e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0301"),
            [.inlineChanged(textId: try ArcaId(repeatingNonZero: 0x0e), range: ArcaUtf16Range(start: 3, len: 1))]
        )
        XCTAssertEqual(
            try list("8205835005050505050505050505050505050505810003"),
            [.componentInserted(componentId: component, parent: .scopeRoot, index: 3)]
        )
        XCTAssertEqual(
            try list("820583500505050505050505050505050505050583015006060606060606060606060606060606686368696c6472656e00"),
            [.componentInserted(componentId: component, parent: .slot(parent: parent, slot: "children"), index: 0)]
        )
        let removed = try ArcaId(repeatingNonZero: 0x07)
        XCTAssertEqual(
            try list("820684500707070707070707070707070707070783015006060606060606060606060606060606686368696c6472656e0202"),
            [.componentRemoved(
                componentId: removed,
                oldTarget: .slot(parent: parent, slot: "children"),
                oldIndex: 2,
                newState: .tombstoned
            )]
        )
        XCTAssertEqual(
            try list("8206845007070707070707070707070707070707f6f601"),
            [.componentRemoved(componentId: removed, oldTarget: nil, oldIndex: nil, newState: .detached)]
        )
        let moved = try ArcaId(repeatingNonZero: 0x08)
        XCTAssertEqual(
            try list("82078550080808080808080808080808080808088100018301500606060606060606060606060606060665617369646500"),
            [.componentMoved(
                componentId: moved,
                oldTarget: .scopeRoot,
                oldIndex: 1,
                newTarget: .slot(parent: parent, slot: "aside"),
                newIndex: 0
            )]
        )
        let changed = try ArcaId(repeatingNonZero: 0x09)
        XCTAssertEqual(
            try list("82088250090909090909090909090909090909098282657469746c65f6826563656c6c73626162"),
            [.componentChanged(
                componentId: changed,
                fieldPaths: [ArcaFieldPath(field: "title", key: nil), ArcaFieldPath(field: "cells", key: "ab")]
            )]
        )
        XCTAssertEqual(
            try list("820981500a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a"),
            [.derivedChanged(componentId: try ArcaId(repeatingNonZero: 0x0a))]
        )
        XCTAssertEqual(
            try list("820b81825820111111111111111111111111111111111111111111111111111111111111111158202222222222222222222222222222222222222222222222222222222222222222"),
            [.registryChanged(definitionHashes: [Data(repeating: 0x11, count: 32), Data(repeating: 0x22, count: 32)])]
        )
        // Rule P-U: the kind 10 (ADR-0024) and every kind above 11 are carried with their raw
        // bytes and the resync target that `payload[0]` names (or the whole document).
        let identified = "820c82500d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d01"
        XCTAssertEqual(
            try list(identified),
            [.unrecognized(
                kind: 12,
                raw: try Self.hexData(identified),
                target: .identifier(try ArcaId(repeatingNonZero: 0x0d))
            )]
        )
        let reserved = "820a81500f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f"
        XCTAssertEqual(
            try list(reserved),
            [.unrecognized(
                kind: 10,
                raw: try Self.hexData(reserved),
                target: .identifier(try ArcaId(repeatingNonZero: 0x0f))
            )]
        )
        let documentWide = "8218c8816178"
        XCTAssertEqual(
            try list(documentWide),
            [.unrecognized(kind: 200, raw: try Self.hexData(documentWide), target: .document)]
        )
    }

    func testPatchListRefusesTheFlatEncodingAndMalformedPayloads() throws {
        for (name, hex) in [
            ("the flat TextInserted of ADR-0011", "818500501111111111111111111111111111111100066648656c6c6f20"),
            ("the flat CommentChanged of ADR-0011", "8182035004040404040404040404040404040404"),
            ("a removed patch with a target and no index", "8182068450070707070707070707070707070707078100f601"),
            ("a removed patch with the state 3", "818206845007070707070707070707070707070707f6f603"),
            ("a component change with no field path", "81820882500909090909090909090909090909090980"),
        ] {
            XCTAssertThrowsError(try ArcaCborCodec.decodePatchListV1(Self.hexData(hex)), name)
        }
    }

    func testUnknownPatchKindsDecodeInsteadOfDiscardingTheCommit() throws {
        // A patch kind this connector does not know (here 99) must not make
        // the decoder throw: the commit already happened in Rust, and the
        // throw discarded its outbound change bytes.
        let unknownKind = Data([0x81, 0x82, 0x18, 0x63, 0x40])
        XCTAssertEqual(
            try ArcaCborCodec.decodePatchListV1(unknownKind),
            [.unrecognized(kind: 99, raw: Data([0x82, 0x18, 0x63, 0x40]), target: .document)]
        )
        let (patches, failure) = ArcaRuntimeHandle.decodeCommittedPatches(Data([0x82, 0x01]))
        XCTAssertEqual(patches, [])
        XCTAssertNotNil(failure, "an undecodable list is reported, not thrown")
    }

    @MainActor
    func testDocumentResynchronizesProjectionsForPatchesItCannotInterpret() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x39),
            scopeId: ArcaId(repeating: 0x3a),
            actorId: try ArcaId(repeatingNonZero: 0x05)
        )
        let textId = doc.primaryTextId
        _ = try await doc.insertText(scalarIndex: 0, text: "abc")
        // Commit straight through the runtime so the document's projection
        // is stale, then hand the document that commit with patches it
        // cannot interpret.
        let committed = try await doc.engine.insertText(textId: textId, scalarIndex: 3, text: "d")
        let opaque = ArcaCommitOutcome(
            changeId: committed.changeId,
            stateHash: committed.stateHash,
            patchFormatVersion: committed.patchFormatVersion,
            outboundChangeBytes: committed.outboundChangeBytes,
            patchListCbor: committed.patchListCbor,
            patches: [.unrecognized(kind: 99, raw: Data([0x82, 0x18, 0x63, 0x40]), target: .document)],
            createdCbor: committed.createdCbor,
            created: committed.created,
            patchDecodeFailure: nil
        )
        var events: [ArcaEditorPatchEvent] = []
        let observer = doc.addPatchObserver { events.append($0) }
        defer { doc.removePatchObserver(observer) }
        try await doc.processCommitOutcome(opaque, recordsUndo: true)
        XCTAssertEqual(doc.primaryVisibleText, "abcd")
        // The root text creation, the insertion, and the opaque commit are three local changes.
        XCTAssertEqual(doc.pendingOutboundChangeCount, 3)
        XCTAssertEqual(doc.projectionResyncCount, 1)
        XCTAssertEqual(doc.lastProjectionResyncReason, "unrecognized patch kind 99")
        XCTAssertEqual(events.map(\.projectionResynchronized), [true])
    }

    #if canImport(AppKit)
    @MainActor
    func testEditorDivergenceIsExplicitAndCountedInsteadOfClampedSilently() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(repeatingNonZero: 0x06)
        )
        let textId = doc.primaryTextId
        _ = try await doc.insertText(scalarIndex: 0, text: "abc")
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        textStorage.addLayoutManager(layoutManager)
        let textContainer = NSTextContainer(containerSize: NSSize(width: 600, height: 1000))
        layoutManager.addTextContainer(textContainer)
        let editor = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: textContainer)
        editor.attach(to: doc)
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)

        // A patch that does not fit the editor's storage is a divergence: it
        // must not be clamped into place, and the full-text replacement that
        // repairs it must be counted.
        editor.applyPatchEvent(ArcaEditorPatchEvent(
            sequence: 99,
            isRemote: true,
            patches: [.textInserted(textId: textId, range: ArcaUtf16Range(start: 40, len: 1), text: "x")],
            stateHash: doc.stateHash,
            resolvedSelectionScalarRange: ArcaScalarRange(start: 3, end: 3),
            resolvedSelectionUtf16Range: ArcaUtf16Range(start: 3, len: 0)
        ))
        XCTAssertEqual(editor.string, "abc")
        XCTAssertEqual(editor.fullTextReplacementsCount, 2)
    }

    @MainActor
    func testEditorInputFailuresAreReportedInsteadOfDropped() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(repeatingNonZero: 0x08)
        )
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        textStorage.addLayoutManager(layoutManager)
        let textContainer = NSTextContainer(containerSize: NSSize(width: 600, height: 1000))
        layoutManager.addTextContainer(textContainer)
        let editor = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: textContainer)
        editor.attach(to: doc)
        try await doc.engine.close()

        editor.insertText("x", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(editor.string, "")
        XCTAssertEqual(editor.inputFailureCount, 1)
        XCTAssertTrue(editor.lastInputFailure?.hasPrefix("insertTextAtSelection") ?? false,
                      String(describing: editor.lastInputFailure))
    }
    #endif

    @MainActor
    func testUndoRecordsOnlyInsertionsAndKeepsTheEntryWhenUndoFails() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: .zero,
            scopeId: .zero,
            actorId: try ArcaId(repeatingNonZero: 0x09)
        )
        // The core undoes insertions only (matching TypeScript): a deletion
        // is not recorded as undoable.
        _ = try await doc.insertText(scalarIndex: 0, text: "ab")
        _ = try await doc.deleteText(startScalar: 0, endScalar: 1)
        XCTAssertEqual(doc.localUndoStack.count, 1)
        _ = try await doc.insertText(scalarIndex: 1, text: "c")
        try await doc.engine.close()
        do {
            _ = try await doc.undoLastLocalChange()
            XCTFail("Expected undoLastLocalChange to throw on closed runtime")
        } catch {}
        XCTAssertEqual(doc.localUndoStack.count, 2, "a failed undo keeps its entry")
    }

    #if os(macOS) && canImport(AppKit)
    @MainActor
    func testNativeEditorTextViewIMELifecycleGraphemeNavigationAndIncrementalPatches() async throws {
        let actorId = try ArcaId(repeatingNonZero: 0x01)
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: .zero,
            scopeId: .zero,
            actorId: actorId
        )

        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        textStorage.addLayoutManager(layoutManager)
        let textContainer = NSTextContainer(containerSize: NSSize(width: 600, height: 1000))
        layoutManager.addTextContainer(textContainer)
        let editor = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: textContainer)
        editor.attach(to: doc)

        XCTAssertEqual(editor.fullTextReplacementsCount, 1)
        XCTAssertEqual(editor.appliedPatchBatches, 0)

        // 1. Insert plain text and multi-scalar ZWJ family emoji via NSTextInputClient.insertText
        editor.insertText("Hello ", replacementRange: NSRange(location: NSNotFound, length: 0))
        editor.insertText("👨‍👩‍👧‍👦!", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()

        XCTAssertEqual(doc.primaryVisibleText, "Hello 👨‍👩‍👧‍👦!")
        XCTAssertEqual(editor.string, "Hello 👨‍👩‍👧‍👦!")
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)
        XCTAssertEqual(editor.appliedPatchBatches, 2)
        // "Hello " is 6 scalars; "👨‍👩‍👧‍👦" is 7 scalars (11 UTF-16 units); "!" is 1 scalar => total 14 scalars
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 14, end: 14))

        // 2. Grapheme navigation: moveLeft once steps over "!" (to scalar 13), moveLeft again steps over the entire 7-scalar ZWJ emoji (to scalar 6)
        editor.moveLeft(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 13, end: 13))
        editor.moveLeft(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 6, end: 6))

        // 3. IME composition at scalar 6 (UTF-16 offset 6, right before the ZWJ emoji):
        let outboundBeforeIME = doc.outboundChanges.count
        editor.setMarkedText(
            "ni",
            selectedRange: NSRange(location: 2, length: 0),
            replacementRange: NSRange(location: NSNotFound, length: 0)
        )
        await doc.flushPendingUIEdits()
        XCTAssertTrue(editor.hasMarkedText())
        XCTAssertEqual(editor.markedRange(), NSRange(location: 6, length: 2))
        XCTAssertEqual(editor.string, "Hello ni👨‍👩‍👧‍👦!")
        // Uncommitted IME composition must NOT emit any durable CRDT change
        XCTAssertEqual(doc.outboundChanges.count, outboundBeforeIME)
        XCTAssertEqual(doc.primaryVisibleText, "Hello 👨‍👩‍👧‍👦!")

        editor.setMarkedText(
            "nihao",
            selectedRange: NSRange(location: 5, length: 0),
            replacementRange: NSRange(location: NSNotFound, length: 0)
        )
        await doc.flushPendingUIEdits()
        XCTAssertTrue(editor.hasMarkedText())
        XCTAssertEqual(editor.markedRange(), NSRange(location: 6, length: 5))
        XCTAssertEqual(editor.string, "Hello nihao👨‍👩‍👧‍👦!")
        XCTAssertEqual(doc.outboundChanges.count, outboundBeforeIME)

        // Commit IME composition as a single atomic transaction
        editor.insertText("你好", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertFalse(editor.hasMarkedText())
        XCTAssertEqual(doc.outboundChanges.count, outboundBeforeIME + 1)
        XCTAssertEqual(doc.primaryVisibleText, "Hello 你好👨‍👩‍👧‍👦!")
        XCTAssertEqual(editor.string, "Hello 你好👨‍👩‍👧‍👦!")
        // Caret is now immediately after "你好" (scalar 6 + 2 = 8)
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 8, end: 8))

        // 4. Move right across the ZWJ emoji in a single grapheme step (8 -> 15), then deleteBackward deletes the entire 7-scalar ZWJ emoji in one command!
        editor.moveRight(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 15, end: 15))
        editor.deleteBackward(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "Hello 你好!")
        XCTAssertEqual(editor.string, "Hello 你好!")
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 8, end: 8))

        // 5. SPEC-005 §13.3 empty-selection typing mark: toggling bold at a collapsed caret emits no change until text is inserted
        let outboundBeforeMark = doc.outboundChanges.count
        let markOutcome = try await doc.toggleMarkAtSelection(key: "core.bold", value: .bool(true))
        XCTAssertNil(markOutcome)
        XCTAssertEqual(doc.outboundChanges.count, outboundBeforeMark)
        editor.insertText(" world", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.outboundChanges.count, outboundBeforeMark + 1)
        XCTAssertEqual(doc.primaryVisibleText, "Hello 你好 world!")
        XCTAssertEqual(editor.string, "Hello 你好 world!")
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)
    }

    @MainActor
    func testLiveTwoReplicaWebSocketRelaySyncAndSelectionRemapping() async throws {
        let docId = ArcaId(repeating: 0x31)
        let scopeId = ArcaId(repeating: 0x32)
        let actorA = try ArcaId(repeatingNonZero: 0x01)
        let actorB = try ArcaId(repeatingNonZero: 0x02)

        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        // Replica A creates the primary text (ADR-0022 decision 2.3, RT1); its creating change is
        // the first one that the relay delivers to replica B, which names the same identity.
        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorB,
            primaryTextId: docA.primaryTextId
        )

        let storageA = NSTextStorage()
        let lmA = NSLayoutManager()
        storageA.addLayoutManager(lmA)
        let tcA = NSTextContainer(containerSize: NSSize(width: 500, height: 500))
        lmA.addTextContainer(tcA)
        let editorA = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 500, height: 300), textContainer: tcA)
        editorA.attach(to: docA)

        let storageB = NSTextStorage()
        let lmB = NSLayoutManager()
        storageB.addLayoutManager(lmB)
        let tcB = NSTextContainer(containerSize: NSSize(width: 500, height: 500))
        lmB.addTextContainer(tcB)
        let editorB = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 500, height: 300), textContainer: tcB)
        editorB.attach(to: docB)

        let sessionA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
        let sessionB = ArcaRelaySyncSession(sessionId: actorB, document: docB)
        defer {
            sessionA.disconnect()
            sessionB.disconnect()
        }

        // Replica B connects first, so that the creating change that replica A flushes on connect is
        // fanned out to it (the relay delivers a change to the replicas that are connected).
        try await sessionB.connect(url: relay.url)
        try await sessionA.connect(url: relay.url)
        let creationDeadline = Date().addingTimeInterval(5.0)
        while docB.stateHash != docA.stateHash && Date() < creationDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docA.stateHash, docB.stateHash, "replica B applied the root text creation")

        // Replica A seeds initial text via its native editor
        editorA.insertText("Collaborative SwiftUI runtime", replacementRange: NSRange(location: NSNotFound, length: 0))
        await docA.flushPendingUIEdits()
        await sessionA.flushOutboundChanges()

        // Wait for Replica B to receive fan-out over the WebSocket relay
        let seedDeadline = Date().addingTimeInterval(5.0)
        while docB.primaryVisibleText != "Collaborative SwiftUI runtime" && Date() < seedDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docB.primaryVisibleText, "Collaborative SwiftUI runtime")
        XCTAssertEqual(editorB.string, "Collaborative SwiftUI runtime")
        XCTAssertEqual(docA.stateHash, docB.stateHash)

        // Select "SwiftUI" ([14, 21)) on Replica A
        try await docA.updateSelection(scalarRange: ArcaScalarRange(start: 14, end: 21))

        // Replica B inserts a prefix with emoji via IME composition and sends a presence update
        try await docB.updateSelection(scalarRange: ArcaScalarRange(start: 0, end: 0))
        editorB.setMarkedText(
            "rocket",
            selectedRange: NSRange(location: 6, length: 0),
            replacementRange: NSRange(location: 0, length: 0)
        )
        editorB.insertText("🚀 ", replacementRange: NSRange(location: NSNotFound, length: 0))
        await docB.flushPendingUIEdits()
        await sessionB.flushOutboundChanges()
        try await sessionB.sendPresence(Data("cursor:0".utf8))

        // Wait for Replica A to receive Replica B's fan-out and presence
        let syncDeadline = Date().addingTimeInterval(5.0)
        while (docA.primaryVisibleText != "🚀 Collaborative SwiftUI runtime" || sessionA.peerPresence[actorB] == nil)
            && Date() < syncDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        XCTAssertEqual(docA.primaryVisibleText, "🚀 Collaborative SwiftUI runtime")
        XCTAssertEqual(editorA.string, "🚀 Collaborative SwiftUI runtime")
        XCTAssertEqual(editorB.string, "🚀 Collaborative SwiftUI runtime")
        XCTAssertEqual(docA.stateHash, docB.stateHash)
        XCTAssertFalse(sessionA.ackedChangeIds.isEmpty)
        XCTAssertFalse(sessionB.ackedChangeIds.isEmpty)
        XCTAssertEqual(sessionA.peerPresence[actorB], Data("cursor:0".utf8))

        // Selection on Replica A around "SwiftUI" ([14, 21)) shifted by "🚀 " (2 scalars) to [16, 23)
        XCTAssertEqual(docA.selectionScalarRange, ArcaScalarRange(start: 16, end: 23))
        // And UTF-16 selection on editorA shifted by "🚀 " (3 UTF-16 code units: surrogate pair + space) to location 17, length 7
        XCTAssertEqual(editorA.selectedRange(), NSRange(location: 17, length: 7))

        // Real AppKit NSEvent.keyEvent interpretKeyEvents typing on editorA at the end of the text
        let endScalar = UInt64(docA.primaryTextBuffer.totalScalarCount)
        try await docA.updateSelection(scalarRange: ArcaScalarRange(start: endScalar, end: endScalar))
        let commentOutcome = try await docA.addCommentOnSelection(
            body: "Test comment",
            author: "alice"
        )
        // The document keeps the body under the identity that the runtime derived and reported.
        let derivedCommentId = try XCTUnwrap(commentOutcome.created.first(where: { $0.kind == .comment })?.id)
        XCTAssertEqual(docA.commentBodies[derivedCommentId], "Test comment")
        for ch in ["!", "!", "!"] {
            if let keyEv = NSEvent.keyEvent(
                with: .keyDown,
                location: .zero,
                modifierFlags: [],
                timestamp: 0,
                windowNumber: 0,
                context: nil,
                characters: ch,
                charactersIgnoringModifiers: ch,
                isARepeat: false,
                keyCode: 0
            ) {
                editorA.interpretKeyEvents([keyEv])
            }
        }

        let keyDownDeadline = Date().addingTimeInterval(5.0)
        while editorB.string != "🚀 Collaborative SwiftUI runtime!!!" && Date() < keyDownDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(editorA.string, "🚀 Collaborative SwiftUI runtime!!!")
        XCTAssertEqual(editorB.string, "🚀 Collaborative SwiftUI runtime!!!")
        XCTAssertEqual(docA.stateHash, docB.stateHash)

        // Paste (Cmd+V) and word-delete (Option+Backspace via shouldChangeText) on editorA sync to editorB
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(" pasted_block", forType: .string)
        editorA.paste(nil)
        editorA.paste(nil)
        await docA.flushPendingUIEdits()
        editorA.deleteWordBackward(nil)
        await docA.flushPendingUIEdits()

        let pasteDeadline = Date().addingTimeInterval(5.0)
        while editorB.string != "🚀 Collaborative SwiftUI runtime!!! pasted_block " && Date() < pasteDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(editorA.string, "🚀 Collaborative SwiftUI runtime!!! pasted_block ")
        XCTAssertEqual(editorB.string, "🚀 Collaborative SwiftUI runtime!!! pasted_block ")
        XCTAssertEqual(docA.stateHash, docB.stateHash)

        // Both editors only hydrated once at attachment; all edits and remote fan-out rendered via incremental UTF-16 patches
        XCTAssertEqual(editorA.fullTextReplacementsCount, 1)
        XCTAssertEqual(editorB.fullTextReplacementsCount, 1)
    }

    @MainActor
    func testLiveTransientNackKeepsTheRejectedBatchQueued() async throws {
        // SPEC-007 Nack classes: a change whose dependency the relay has not
        // persisted is rejected with the transient PendingDependencies code.
        // The session must put the batch back in the outbound queue instead
        // of leaving it stuck in flight.
        let docId = ArcaId(repeating: 0x35)
        let scopeId = ArcaId(repeating: 0x36)
        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x02)
        )
        _ = try await doc.insertText(scalarIndex: 0, text: "a")
        _ = doc.drainOutboundChanges()
        _ = try await doc.insertText(scalarIndex: 1, text: "b")
        XCTAssertEqual(doc.pendingOutboundChangeCount, 1)

        // A long backoff keeps the resubmission out of the observation window.
        let session = ArcaRelaySyncSession(
            sessionId: try ArcaId(repeatingNonZero: 0x09),
            document: doc,
            transientRetryBaseDelay: .seconds(60)
        )
        try await session.connect(url: relay.url)
        defer { session.disconnect() }
        let deadline = Date().addingTimeInterval(10)
        while session.lastNackDiagnostic == nil, Date() < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(session.lastNackDiagnostic?.contains("PendingDependencies") ?? false,
                      String(describing: session.lastNackDiagnostic))
        XCTAssertEqual(session.inFlightRequestCount, 0)
        XCTAssertEqual(doc.pendingOutboundChangeCount, 1)
        guard case .connected = session.state else {
            return XCTFail("a transient Nack must keep the session connected: \(session.state)")
        }
    }

    @MainActor
    func testLiveTerminalNackKeepsEveryBatchAndStopsSending() async throws {
        // Two documents reusing one actor create the same root text (the same first change) and fork
        // at actor sequence 2. The relay rejects the second terminally; that session must keep the
        // batch, stop sending later changes, and fail.
        let docId = ArcaId(repeating: 0x37)
        let scopeId = ArcaId(repeating: 0x38)
        let sharedActor = try ArcaId(repeatingNonZero: 0x04)
        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let original = try await ArcaObservableDocument.creatingRootText(
            documentId: docId, scopeId: scopeId, actorId: sharedActor
        )
        _ = try await original.insertText(scalarIndex: 0, text: "a")
        let first = ArcaRelaySyncSession(sessionId: try ArcaId(repeatingNonZero: 0x0a), document: original)
        try await first.connect(url: relay.url)
        defer { first.disconnect() }
        var deadline = Date().addingTimeInterval(10)
        while first.ackedChangeIds.isEmpty, Date() < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertEqual(first.ackedChangeIds.count, 2, "the root text creation and the insertion")

        let fork = try await ArcaObservableDocument.creatingRootText(
            documentId: docId, scopeId: scopeId, actorId: sharedActor
        )
        XCTAssertEqual(fork.primaryTextId, original.primaryTextId)
        _ = try await fork.insertText(scalarIndex: 0, text: "z")
        let second = ArcaRelaySyncSession(sessionId: try ArcaId(repeatingNonZero: 0x0b), document: fork)
        try await second.connect(url: relay.url)
        defer { second.disconnect() }
        deadline = Date().addingTimeInterval(10)
        while second.lastNackDiagnostic == nil, Date() < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(second.lastNackDiagnostic?.hasPrefix("Rejected:") ?? false,
                      String(describing: second.lastNackDiagnostic))
        guard case .failed = second.state else {
            return XCTFail("a terminal Nack must fail the session: \(second.state)")
        }
        XCTAssertEqual(second.inFlightRequestCount, 0)
        XCTAssertEqual(fork.pendingOutboundChangeCount, 2, "the batch holds the creation and the insertion")
        _ = try await fork.insertText(scalarIndex: 1, text: "y")
        await second.flushOutboundChanges()
        XCTAssertEqual(second.inFlightRequestCount, 0)
        XCTAssertEqual(fork.pendingOutboundChangeCount, 3)
    }
    #endif

    @MainActor
    func testInboundFailuresFailTheSessionInsteadOfPosingAsNacks() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x3b),
            scopeId: ArcaId(repeating: 0x3c),
            actorId: try ArcaId(repeatingNonZero: 0x07)
        )
        let session = ArcaRelaySyncSession(sessionId: try ArcaId(repeatingNonZero: 0x0c), document: doc)
        // An undecodable message, then a fan-out carrying a change this
        // replica cannot apply: both are inbound failures, not relay Nacks.
        await session.receive(Data([0xff]))
        XCTAssertNil(session.lastNackDiagnostic)
        XCTAssertEqual(session.inboundFailureCount, 1)
        guard case .failed = session.state else {
            return XCTFail("an inbound failure must fail the session: \(session.state)")
        }
        let fanout = ArcaWireFrame.changeBatch(
            sessionId: try ArcaId(repeatingNonZero: 0x0d),
            documentId: doc.documentId,
            scopeId: doc.scopeId,
            requestId: 1,
            changes: [Data([0x80])]
        )
        await session.receive(try fanout.encode())
        XCTAssertNil(session.lastNackDiagnostic)
        XCTAssertEqual(session.inboundFailureCount, 2)
        XCTAssertNotNil(session.lastInboundFailure)
    }

    func testBudgetRefusalNackIsATerminalLimitExceededOnTheWire() throws {
        // ADR-0022 decision 8.5, rule B-3: a relay that refuses a batch past a budget answers with
        // the terminal Nack `LimitExceeded`, whose diagnostic names the budget. The code is not in
        // the transient set, so a session fails and keeps every batch instead of resubmitting the
        // same bytes. The client path that resynchronizes from the room is RM5 (rule B-5).
        let diagnostic = "limit=live-components;actual=3;maximum=2"
        let nack = try ArcaWireNack(code: "LimitExceeded", diagnostic: diagnostic)
        XCTAssertEqual(ArcaNackClass(code: nack.code), .terminal)
        XCTAssertTrue(nack.description.hasPrefix("LimitExceeded:"), nack.description)
        XCTAssertTrue(nack.description.contains(diagnostic), nack.description)
        let frame = ArcaWireFrame(
            frameType: .nack,
            sessionId: try ArcaId(repeatingNonZero: 0x0e),
            documentId: try ArcaId(repeatingNonZero: 0x01),
            scopeId: try ArcaId(repeatingNonZero: 0x02),
            requestId: 7,
            payload: .nack(nack)
        )
        XCTAssertEqual(try ArcaWireFrame.decode(try frame.encode()), frame)
        // The relay policy of rule R-e names its own code, and an unknown code is terminal too.
        XCTAssertEqual(ArcaNackClass(code: "DefinitionKeyConflict"), .terminal)
        for name in ["live-components", "tombstoned-components", "component-definitions", "snapshot-values", "max_snapshot_bytes"] {
            let named = try ArcaWireNack(code: "LimitExceeded", diagnostic: "limit=\(name);actual=5;maximum=4")
            XCTAssertEqual(ArcaNackClass(code: named.code), .terminal, name)
        }
    }

    func testNackClassesAndInFlightBatchesNeverDropACausalPrefix() {
        for code in ["BlockingCapacityExhausted", "PendingDependencies", "ProviderUnavailable", "AllocationFailed"] {
            XCTAssertEqual(ArcaNackClass(code: code), .transient, code)
        }
        for code in ["Rejected", "LimitExceeded", "UnsupportedArtifactVersion", "SessionMismatch", "SomethingNew"] {
            XCTAssertEqual(ArcaNackClass(code: code), .terminal, code)
        }

        let a = Data([1]), b = Data([2]), c = Data([3])
        var batches = ArcaInFlightBatches()
        batches.begin(requestId: 4, changes: [a])
        batches.begin(requestId: 5, changes: [b, c])
        XCTAssertEqual(batches.reject(requestId: 4), [a, b, c])
        XCTAssertEqual(batches.count, 0)
        XCTAssertNil(batches.reject(requestId: 5), "a Nack for a batch already handed back is stale")

        batches.begin(requestId: 6, changes: [a])
        batches.begin(requestId: 7, changes: [b])
        batches.acknowledge(requestId: 6)
        XCTAssertEqual(batches.count, 1)
        XCTAssertEqual(batches.reject(requestId: nil), [b])

        let base = Duration.milliseconds(100), cap = Duration.milliseconds(350)
        XCTAssertEqual(ArcaRelaySyncSession.transientRetryDelay(afterRejections: 0, base: base, max: cap), .milliseconds(100))
        XCTAssertEqual(ArcaRelaySyncSession.transientRetryDelay(afterRejections: 1, base: base, max: cap), .milliseconds(200))
        XCTAssertEqual(ArcaRelaySyncSession.transientRetryDelay(afterRejections: 2, base: base, max: cap), .milliseconds(350))
        XCTAssertEqual(ArcaRelaySyncSession.transientRetryDelay(afterRejections: 60, base: base, max: cap), .milliseconds(350))
    }

    #if os(macOS) && canImport(AppKit)
    @MainActor
    func testLiveRelayRejectsMismatchedComponentRegistryWithTypedNack() async throws {
        let docId = ArcaId(repeating: 0x33)
        let scopeId = ArcaId(repeating: 0x34)
        let actorA = try ArcaId(repeatingNonZero: 0x01)
        let foreignSession = try ArcaId(repeatingNonZero: 0x07)

        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        // The relay holds an empty document, so the state hash that it reports is the empty one.
        let emptyStateHash = try {
            let empty = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorA)
            defer { try? empty.close() }
            return try empty.stateHash()
        }()
        let official = try await doc.engine.officialRegistrySha256()
        var foreignHash = official.bytes
        foreignHash[31] ^= 0x01
        let foreign = try ArcaStateHash(bytes: foreignHash)

        // A peer attesting another registry receives a typed Nack, then Close.
        let urlSession = URLSession(configuration: .default)
        defer { urlSession.invalidateAndCancel() }
        let socket = urlSession.webSocketTask(with: relay.url)
        socket.resume()
        let hello = ArcaWireFrame.clientHello(
            sessionId: foreignSession,
            documentId: docId,
            scopeId: scopeId,
            officialRegistry: foreign,
            stateProfiles: try await doc.engine.stateProfiles()
        )
        try await socket.send(.data(try hello.encode()))
        guard case .data(let responseBytes) = try await socket.receive() else {
            return XCTFail("Relay answered with a non-binary message")
        }
        let response = try ArcaWireFrame.decode(responseBytes)
        XCTAssertEqual(response.sessionId, foreignSession)
        XCTAssertEqual(response.requestId, hello.requestId)
        guard case .nack(let nack) = response.payload else {
            return XCTFail("Expected a Nack, got \(response.payload)")
        }
        XCTAssertEqual(nack.code, ArcaWireNack.componentRegistryMismatchCode)
        XCTAssertEqual(nack.requiredOfficialRegistry, official)
        XCTAssertEqual(nack.requiredStateProfiles, [])
        XCTAssertThrowsError(try ArcaRelaySyncSession.acceptHandshakeResponse(response, to: hello)) { error in
            XCTAssertEqual(error as? ArcaError, .relayRejected(nack))
        }
        guard case .data(let closeBytes) = try await socket.receive() else {
            return XCTFail("Relay did not follow the Nack with a binary Close frame")
        }
        XCTAssertEqual(try ArcaWireFrame.decode(closeBytes).payload, .close)
        socket.cancel(with: .normalClosure, reason: nil)

        // A session attesting the document's own registry is accepted.
        let session = ArcaRelaySyncSession(sessionId: actorA, document: doc)
        defer { session.disconnect() }
        try await session.connect(url: relay.url)
        XCTAssertEqual(session.state, .connected(serverStateHash: emptyStateHash))
        XCTAssertNil(session.lastNackDiagnostic)
    }

    @MainActor
    func testSpec005Section17EditorPathGateWhenAuthorized() async throws {
        try XCTSkipUnless(
            ProcessInfo.processInfo.environment["ARCANINE_RUN_F3_EDITOR_BENCH"] == "1",
            "Skipped by default per Resource-Safe Performance Work rules; set ARCANINE_RUN_F3_EDITOR_BENCH=1 after preflight manifest."
        )
        let report = try await ArcaEditorLatencyBench.runSpec005Section17Canary()
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        if let data = try? encoder.encode(report), let json = String(data: data, encoding: .utf8) {
            print("SPEC_005_SECTION_17_EDITOR_REPORT:\n\(json)")
        }
        XCTAssertLessThan(report.localInsertP50Ms, 2.0)
        XCTAssertLessThan(report.localInsertP99Ms, 8.0)
        XCTAssertEqual(report.fullTextReplacementsAfterAttach, 0)
        XCTAssertEqual(report.patchesForMultiScalarRun, 1)
        XCTAssertTrue(report.gatesPassed)
    }

    @MainActor
    func testThinClientAndEmbeddedRelaySyncSessionConvergeOverLiveRelay() async throws {
        let docId = ArcaId(repeating: 0x41)
        let scopeId = ArcaId(repeating: 0x42)
        let embeddedActor = try ArcaId(repeatingNonZero: 0x43)
        let embeddedSessionId = try ArcaId(repeatingNonZero: 0x44)

        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let embeddedDoc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: embeddedActor
        )
        let embeddedSession = ArcaRelaySyncSession(sessionId: embeddedSessionId, document: embeddedDoc)
        try await embeddedSession.connect(url: relay.url)
        defer { embeddedSession.disconnect() }

        // Wait for embeddedDoc's initial root-text creation to be acknowledged by the relay.
        let ackDeadline = Date().addingTimeInterval(5.0)
        while embeddedSession.ackedChangeIds.isEmpty && Date() < ackDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(embeddedSession.ackedChangeIds.count, 1)

        let thinClient = ArcaThinClient(documentId: docId, scopeId: scopeId)
        let thinSnap = try await thinClient.connect(url: relay.url)
        XCTAssertEqual(thinSnap.status, .connected)
        XCTAssertEqual(thinSnap.stateHash, embeddedDoc.stateHash)

        let thinEvents = await thinClient.patchEvents()
        actor RemotePatchBox {
            var events: [ArcaThinClient.PatchEvent] = []
            func append(_ ev: ArcaThinClient.PatchEvent) { events.append(ev) }
            func remoteEvents() -> [ArcaThinClient.PatchEvent] { events.filter { $0.source == .remote } }
        }
        let patchBox = RemotePatchBox()
        let collectTask = Task {
            for await event in thinEvents {
                await patchBox.append(event)
            }
        }
        defer { collectTask.cancel() }

        // 1. Thin client authors a root text and inserts text -> embedded document receives ChangeBatch and updates.
        let createOutcome = try await thinClient.executeStep(.createRootText, undoable: true)
        let thinTextId = try XCTUnwrap(createOutcome.created.first(where: { $0.kind == .rootText })?.id)
        let thinEditOutcome = try await thinClient.executeStep(
            .insertText(textId: thinTextId, scalarIndex: 0, text: "Thin client"),
            undoable: true
        )

        let thinToEmbeddedDeadline = Date().addingTimeInterval(5.0)
        while (embeddedDoc.visibleTexts[thinTextId] != "Thin client" || embeddedDoc.stateHash != thinEditOutcome.stateHash)
            && Date() < thinToEmbeddedDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertGreaterThanOrEqual(embeddedSession.receivedFanoutBatches, 2)
        XCTAssertEqual(embeddedDoc.visibleTexts[thinTextId], "Thin client")
        let embeddedVisible = try await embeddedDoc.engine.readText(thinTextId).visible
        XCTAssertEqual(embeddedVisible, "Thin client")
        XCTAssertEqual(embeddedDoc.stateHash, thinEditOutcome.stateHash)

        // 2. Embedded document authors an edit -> thin client receives PatchPush and reads converged text & stateHash.
        let embeddedEditOutcome = try await embeddedDoc.insertText(
            textId: thinTextId,
            scalarIndex: 11,
            text: " + Embedded SwiftUI"
        )
        await embeddedSession.flushOutboundChanges()

        let embeddedToThinDeadline = Date().addingTimeInterval(5.0)
        while Date() < embeddedToThinDeadline {
            let currentRemotes = await patchBox.remoteEvents()
            let currentHash = await thinClient.snapshot().stateHash
            if !currentRemotes.isEmpty && currentHash == embeddedEditOutcome.stateHash {
                break
            }
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        let remotePushes = await patchBox.remoteEvents()
        XCTAssertFalse(remotePushes.isEmpty)
        XCTAssertEqual(remotePushes.last?.originActorId, embeddedSessionId)
        XCTAssertEqual(remotePushes.last?.stateHash, embeddedEditOutcome.stateHash)
        let finalThinSnap = await thinClient.snapshot()
        let finalThinTextView = try await thinClient.readText(thinTextId)
        XCTAssertEqual(finalThinSnap.stateHash, embeddedDoc.stateHash)
        XCTAssertEqual(finalThinTextView.visible, "Thin client + Embedded SwiftUI")
        XCTAssertEqual(embeddedDoc.visibleTexts[thinTextId], "Thin client + Embedded SwiftUI")

        await thinClient.disconnect()
    }
    #endif

    // MARK: - RM5d Catch-Up, Diverged, Rule B-5 Recovery, and Live Relay Convergence

    private final class ScriptedRelayConnection: @unchecked Sendable {
        private let connection: NWConnection

        init(_ connection: NWConnection, queue: DispatchQueue) {
            self.connection = connection
            connection.start(queue: queue)
        }

        func receiveFrame() async throws -> ArcaWireFrame {
            let bytes = try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Data, Error>) in
                connection.receiveMessage { content, _, _, error in
                    if let error {
                        continuation.resume(throwing: error)
                        return
                    }
                    guard let content else {
                        continuation.resume(throwing: ArcaError.disconnected("Socket closed before binary frame"))
                        return
                    }
                    continuation.resume(returning: content)
                }
            }
            return try ArcaWireFrame.decode(bytes)
        }

        func sendFrame(_ frame: ArcaWireFrame) async throws {
            let data = try frame.encode()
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

    private final class LocalScriptedRelayServer: @unchecked Sendable {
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
            handler: @escaping @Sendable (ScriptedRelayConnection) async throws -> Void
        ) async throws -> LocalScriptedRelayServer {
            let queue = DispatchQueue(label: "dev.arca9.swiftui.mockrelay.\(UUID().uuidString)")
            let parameters = NWParameters.tcp
            let wsOptions = NWProtocolWebSocket.Options()
            wsOptions.autoReplyPing = true
            parameters.defaultProtocolStack.applicationProtocols.insert(wsOptions, at: 0)
            let listener = try NWListener(using: parameters, on: .any)

            let (connStream, connContinuation) = AsyncStream<ScriptedRelayConnection>.makeStream()
            listener.newConnectionHandler = { nwConn in
                connContinuation.yield(ScriptedRelayConnection(nwConn, queue: queue))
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
            return LocalScriptedRelayServer(url: url, listener: listener, handlerTask: task)
        }
    }

    #if os(macOS)
    @MainActor
    func testSW7SnapshotRestoredDocumentPopulatesIdsAndSyncsOverLiveRelay() async throws {
        let docId = ArcaId(repeating: 0x51)
        let scopeId = ArcaId(repeating: 0x52)
        let actorA = try ArcaId(repeatingNonZero: 0x11)
        let actorB = try ArcaId(repeatingNonZero: 0x12)

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        _ = try await docA.insertText(scalarIndex: 0, text: "Seeded before snapshot")
        XCTAssertEqual(docA.documentId, docId)
        XCTAssertEqual(docA.scopeId, scopeId)

        let snapA = try await docA.engine.snapshot()
        let metaA = try ArcaHostCommandCodec.snapshotMetadata(ofSnapshot: snapA.snapshotBlobBytes)
        let summaryA = try await docA.versionSummary()
        XCTAssertEqual(metaA.documentId, docId)
        XCTAssertEqual(metaA.scopeId, scopeId)
        XCTAssertEqual(summaryA.actorMax, metaA.actorMax)
        XCTAssertEqual(summaryA.heads, metaA.heads)

        // SW7: restoring without passing documentId or scopeId populates both from the snapshot.
        let docB = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snapA.snapshotBlobBytes,
            actorId: actorB,
            primaryTextId: docA.primaryTextId
        )
        XCTAssertEqual(docB.documentId, docId)
        XCTAssertEqual(docB.scopeId, scopeId)
        XCTAssertEqual(docB.primaryVisibleText, "Seeded before snapshot")
        XCTAssertEqual(docB.stateHash, docA.stateHash)

        // Mismatched explicit non-zero documentId or scopeId fails closed with invalidIdentifier.
        do {
            _ = try await ArcaObservableDocument.fromSnapshot(
                snapshotBytes: snapA.snapshotBlobBytes,
                actorId: actorB,
                primaryTextId: docA.primaryTextId,
                documentId: ArcaId(repeating: 0x99)
            )
            XCTFail("Expected invalidIdentifier on mismatched documentId")
        } catch {
            guard case ArcaError.invalidIdentifier = error else {
                return XCTFail("Expected invalidIdentifier on mismatched documentId, got \(error)")
            }
        }
        do {
            _ = try await ArcaObservableDocument.fromSnapshot(
                snapshotBytes: snapA.snapshotBlobBytes,
                actorId: actorB,
                primaryTextId: docA.primaryTextId,
                scopeId: ArcaId(repeating: 0x98)
            )
            XCTFail("Expected invalidIdentifier on mismatched scopeId")
        } catch {
            guard case ArcaError.invalidIdentifier = error else {
                return XCTFail("Expected invalidIdentifier on mismatched scopeId, got \(error)")
            }
        }

        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let sessionA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
        let sessionB = ArcaRelaySyncSession(sessionId: actorB, document: docB)
        defer {
            sessionA.disconnect()
            sessionB.disconnect()
        }

        try await sessionA.connect(url: relay.url)
        await sessionA.flushOutboundChanges()
        let seedAckDeadline = Date().addingTimeInterval(5.0)
        while sessionA.ackedChangeIds.count < 2 && Date() < seedAckDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        try await sessionB.connect(url: relay.url)
        _ = try await docB.insertText(scalarIndex: UInt64(docB.primaryTextBuffer.totalScalarCount), text: " + Restored B")
        await sessionB.flushOutboundChanges()

        let syncDeadline = Date().addingTimeInterval(5.0)
        while docA.primaryVisibleText != "Seeded before snapshot + Restored B" && Date() < syncDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docA.primaryVisibleText, "Seeded before snapshot + Restored B")
        XCTAssertEqual(docB.primaryVisibleText, "Seeded before snapshot + Restored B")
        XCTAssertEqual(docA.stateHash, docB.stateHash)
    }

    @MainActor
    func testBoundedAckedChangeIdsAndOutboundChangeBatchChunkingUnderMaxFrameBytes() async throws {
        let docId = ArcaId(repeating: 0x53)
        let scopeId = ArcaId(repeating: 0x54)
        let actorA = try ArcaId(repeatingNonZero: 0x13)
        let actorB = try ArcaId(repeatingNonZero: 0x14)

        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorB,
            primaryTextId: docA.primaryTextId
        )

        var expectedIds: [ArcaStateHash] = []
        // CreateRootText is already queued; add 5 insertions so 6 total changes split across multiple <=600B frames.
        for idx in 1...5 {
            let piece = "Chunk-\(idx)-" + String(repeating: "a", count: 80) + " "
            let commit = try await docA.insertText(
                scalarIndex: UInt64(docA.primaryTextBuffer.totalScalarCount),
                text: piece
            )
            expectedIds.append(commit.changeId)
        }
        XCTAssertEqual(docA.pendingOutboundChangeCount, 6)

        let sessionA = ArcaRelaySyncSession(
            sessionId: actorA,
            document: docA,
            maxFrameBytes: 600,
            maxAckedChangeIds: 3
        )
        let sessionB = ArcaRelaySyncSession(sessionId: actorB, document: docB)
        defer {
            sessionA.disconnect()
            sessionB.disconnect()
        }

        try await sessionB.connect(url: relay.url)
        try await sessionA.connect(url: relay.url)

        let convergeDeadline = Date().addingTimeInterval(5.0)
        while (docB.stateHash != docA.stateHash || sessionA.inFlightRequestCount > 0) && Date() < convergeDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docB.stateHash, docA.stateHash)
        XCTAssertEqual(docB.primaryVisibleText, docA.primaryVisibleText)
        XCTAssertEqual(sessionA.ackedChangeIds.count, 3, "ackedChangeIds must remain bounded to maxAckedChangeIds")
        XCTAssertEqual(sessionA.ackedChangeIds, Array(expectedIds.suffix(3)))

        // Single change exceeding negotiated maxFrameBytes fails closed with LimitExceeded and preserves the change.
        _ = try await docA.insertText(
            scalarIndex: UInt64(docA.primaryTextBuffer.totalScalarCount),
            text: String(repeating: "Z", count: 800)
        )
        await sessionA.flushOutboundChanges()
        guard case .failed(let reason) = sessionA.state else {
            return XCTFail("Expected single oversized change to fail session, got \(sessionA.state)")
        }
        XCTAssertTrue(reason.hasPrefix("LimitExceeded"), reason)
        XCTAssertEqual(sessionA.inFlightRequestCount, 0)
        XCTAssertEqual(docA.pendingOutboundChangeCount, 1)

        // Unsolicited terminal Nack (requestId == nil, inFlight == 0) fails sessionB and survives trailing Close.
        XCTAssertEqual(sessionB.inFlightRequestCount, 0)
        let slowNack = try ArcaWireNack(code: "SlowConsumer", diagnostic: "fanout queue overflow")
        try await sessionB.handleInboundFrame(
            ArcaWireFrame(
                frameType: .nack,
                sessionId: actorB,
                documentId: docId,
                scopeId: scopeId,
                requestId: nil,
                payload: .nack(slowNack)
            )
        )
        try await sessionB.handleInboundFrame(
            ArcaWireFrame.close(sessionId: actorB, documentId: docId, scopeId: scopeId)
        )
        XCTAssertEqual(sessionB.lastTerminalNack, slowNack)
        XCTAssertEqual(sessionB.state, .failed("SlowConsumer: fanout queue overflow"))
    }

    @MainActor
    func testLiveRelayLateJoinerDeltaAndMultiChunkSnapshotPlusTailCatchUp() async throws {
        // 1. Delta catch-up for late joiner.
        do {
            let docId = ArcaId(repeating: 0x55)
            let scopeId = ArcaId(repeating: 0x56)
            let actorA = try ArcaId(repeatingNonZero: 0x15)
            let actorLate = try ArcaId(repeatingNonZero: 0x16)

            let relay = try ArcaManagedRelayServer.start(
                documentId: docId,
                scopeId: scopeId,
                extraArguments: ["--catch-up-threshold-bytes", "65536"]
            )
            defer { relay.stop() }

            let docA = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorA
            )
            let sessionA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
            defer { sessionA.disconnect() }
            try await sessionA.connect(url: relay.url)

            _ = try await docA.insertText(scalarIndex: 0, text: "Delta catch-up line 1\n")
            _ = try await docA.insertText(scalarIndex: UInt64(docA.primaryTextBuffer.totalScalarCount), text: "Delta catch-up line 2 🚀")
            await sessionA.flushOutboundChanges()

            let ackDeadline = Date().addingTimeInterval(5.0)
            while sessionA.ackedChangeIds.count < 3 && Date() < ackDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }

            let docLate = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorLate,
                primaryTextId: .zero
            )
            let sessionLate = ArcaRelaySyncSession(sessionId: actorLate, document: docLate)
            defer { sessionLate.disconnect() }
            try await sessionLate.connect(url: relay.url)

            XCTAssertEqual(docLate.primaryTextId, docA.primaryTextId)
            XCTAssertEqual(docLate.stateHash, docA.stateHash)
            XCTAssertEqual(docLate.primaryVisibleText, docA.primaryVisibleText)
            XCTAssertEqual(docLate.projectionResyncCount, 0, "Delta catch-up applies incremental changes without snapshot resync")
        }

        // 2. Multi-chunk SnapshotStart + SnapshotChunk* + CatchUpBatch* catch-up for late joiner.
        do {
            let docId = ArcaId(repeating: 0x57)
            let scopeId = ArcaId(repeating: 0x58)
            let actorA = try ArcaId(repeatingNonZero: 0x17)
            let actorSnap = try ArcaId(repeatingNonZero: 0x18)

            let relay = try ArcaManagedRelayServer.start(
                documentId: docId,
                scopeId: scopeId,
                extraArguments: ["--snapshot-every", "2", "--catch-up-threshold-bytes", "128"]
            )
            defer { relay.stop() }

            let docA = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorA
            )
            let sessionA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
            defer { sessionA.disconnect() }
            try await sessionA.connect(url: relay.url)

            for idx in 1...4 {
                let blockText = "Snapshot-Section-\(idx)-" + String(repeating: "S", count: 220) + "\n"
                _ = try await docA.insertText(
                    scalarIndex: UInt64(docA.primaryTextBuffer.totalScalarCount),
                    text: blockText
                )
            }
            await sessionA.flushOutboundChanges()
            let ackDeadline = Date().addingTimeInterval(5.0)
            while sessionA.ackedChangeIds.count < 5 && Date() < ackDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }

            let docSnap = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorSnap,
                primaryTextId: .zero
            )
            // Negotiate small maxFrameBytes (768) so the >1.5KB snapshot streams across >=3 SnapshotChunks plus 1 tail change!
            let sessionSnap = ArcaRelaySyncSession(
                sessionId: actorSnap,
                document: docSnap,
                maxFrameBytes: 768
            )
            defer { sessionSnap.disconnect() }
            try await sessionSnap.connect(url: relay.url)

            XCTAssertEqual(docSnap.primaryTextId, docA.primaryTextId)
            XCTAssertEqual(docSnap.projectionResyncCount, 1)
            XCTAssertEqual(docSnap.stateHash, docA.stateHash)
            XCTAssertEqual(docSnap.primaryVisibleText, docA.primaryVisibleText)

            // Explicit catchUp(mode: .snapshot) on an already-connected session also succeeds and keeps convergence.
            try await sessionSnap.catchUp(mode: .snapshot)
            XCTAssertEqual(docSnap.projectionResyncCount, 2)
            XCTAssertEqual(docSnap.stateHash, docA.stateHash)

            // Subsequent live authoring on docSnap fans out cleanly to docA.
            _ = try await docSnap.insertText(
                scalarIndex: UInt64(docSnap.primaryTextBuffer.totalScalarCount),
                text: "[Tail-Live-Edit]"
            )
            await sessionSnap.flushOutboundChanges()
            let liveDeadline = Date().addingTimeInterval(5.0)
            while docA.stateHash != docSnap.stateHash && Date() < liveDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(docA.stateHash, docSnap.stateHash)
            XCTAssertTrue(docA.primaryVisibleText.hasSuffix("[Tail-Live-Edit]"))
        }
    }

    @MainActor
    func testLiveRelayReconnectWithConcurrentOfflineEditsUnderDeltaAndSnapshotPlusTail() async throws {
        struct Scenario {
            let name: String
            let docByte: UInt8
            let scopeByte: UInt8
            let relayArgs: [String]
            let maxFrameBytes: UInt64
            let expectSnapshotResync: Bool
        }

        let scenarios: [Scenario] = [
            Scenario(
                name: "delta",
                docByte: 0x59,
                scopeByte: 0x5a,
                relayArgs: ["--catch-up-threshold-bytes", "65536"],
                maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                expectSnapshotResync: false
            ),
            Scenario(
                name: "snapshot-plus-tail",
                docByte: 0x5b,
                scopeByte: 0x5c,
                relayArgs: ["--snapshot-every", "2", "--catch-up-threshold-bytes", "128"],
                maxFrameBytes: 900,
                expectSnapshotResync: true
            ),
        ]

        for scenario in scenarios {
            let docId = ArcaId(repeating: scenario.docByte)
            let scopeId = ArcaId(repeating: scenario.scopeByte)
            let actorA = try ArcaId(repeatingNonZero: 0x21)
            let actorB = try ArcaId(repeatingNonZero: 0x22)

            let relay = try ArcaManagedRelayServer.start(
                documentId: docId,
                scopeId: scopeId,
                extraArguments: scenario.relayArgs
            )
            defer { relay.stop() }

            let docA = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorA
            )
            let docB = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorB,
                primaryTextId: docA.primaryTextId
            )

            let sessionA = ArcaRelaySyncSession(
                sessionId: actorA,
                document: docA,
                maxFrameBytes: scenario.maxFrameBytes
            )
            let sessionB = ArcaRelaySyncSession(
                sessionId: actorB,
                document: docB,
                maxFrameBytes: scenario.maxFrameBytes
            )
            defer {
                sessionA.disconnect()
                sessionB.disconnect()
            }

            try await sessionB.connect(url: relay.url)
            try await sessionA.connect(url: relay.url)
            _ = try await docA.insertText(scalarIndex: 0, text: "Base")
            await sessionA.flushOutboundChanges()

            let seedDeadline = Date().addingTimeInterval(5.0)
            while docB.primaryVisibleText != "Base" && Date() < seedDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(docA.stateHash, docB.stateHash, scenario.name)

            // Both disconnect; both author concurrent offline edits while disconnected.
            sessionA.disconnect()
            sessionB.disconnect()
            XCTAssertTrue(sessionA.peerPresence.isEmpty)
            XCTAssertTrue(sessionB.peerPresence.isEmpty)

            for idx in 1...5 {
                _ = try await docA.insertText(
                    scalarIndex: 0,
                    text: "<A\(idx)-" + String(repeating: "m", count: 60) + ">"
                )
            }
            _ = try await docB.insertText(scalarIndex: UInt64(docB.primaryTextBuffer.totalScalarCount), text: " [B-offline-1]")
            _ = try await docB.insertText(scalarIndex: UInt64(docB.primaryTextBuffer.totalScalarCount), text: " [B-offline-2]")
            XCTAssertEqual(docB.pendingOutboundChangeCount, 2, scenario.name)

            // Replica A reconnects first and flushes all 5 edits (triggering snapshot compaction on scenario 2).
            try await sessionA.connect(url: relay.url)
            await sessionA.flushOutboundChanges()
            let ackADeadline = Date().addingTimeInterval(5.0)
            while sessionA.ackedChangeIds.count < 7 && Date() < ackADeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }

            // Replica B reconnects with 2 unacknowledged local changes, catches up (reapplying local edits if snapshot), and flushes!
            try await sessionB.connect(url: relay.url)
            await sessionB.flushOutboundChanges()

            let convergeDeadline = Date().addingTimeInterval(5.0)
            while docA.stateHash != docB.stateHash && Date() < convergeDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(docA.stateHash, docB.stateHash, scenario.name)
            XCTAssertEqual(docA.primaryVisibleText, docB.primaryVisibleText, scenario.name)
            XCTAssertTrue(docB.primaryVisibleText.contains("[B-offline-1]"), scenario.name)
            XCTAssertTrue(docB.primaryVisibleText.contains("[B-offline-2]"), scenario.name)
            XCTAssertTrue(docB.primaryVisibleText.contains("<A5-"), scenario.name)
            if scenario.expectSnapshotResync {
                XCTAssertGreaterThanOrEqual(docB.projectionResyncCount, 1, scenario.name)
            } else {
                XCTAssertEqual(docB.projectionResyncCount, 0, scenario.name)
            }
        }
    }

    @MainActor
    func testRuleB5TerminalRefusalAndResynchronizeFromRoomRecovery() async throws {
        // 1. DefinitionKeyConflict terminal policy refusal + resynchronizeFromRoom against live arcanine-relay.
        do {
            let docId = ArcaId(repeating: 0x5d)
            let scopeId = ArcaId(repeating: 0x5e)
            let actorA = try ArcaId(repeatingNonZero: 0x31)
            let actorB = try ArcaId(repeatingNonZero: 0x32)

            let goldens = try Self.hostCommandGoldens()
            guard case .step(.appendRegistryDefinitions(let appended)) = try ArcaHostCommandCodec.decode(
                try goldens.command("append-registry-definitions")
            ), case .rawCanonicalCbor(let definitionBytes) = appended[0],
                  case .map(let baseDefEntries) = try ArcaCborCodec.decodeRoot(definitionBytes) else {
                return XCTFail("append-registry-definitions golden must carry one definition")
            }
            func cardDefinition(_ capabilities: [String]) -> ArcaMarkValue {
                let edited = baseDefEntries.map { entry -> (ArcaCborCodec.Value, ArcaCborCodec.Value) in
                    if case .text("type_id") = entry.0 { return (entry.0, .text("com.example.card")) }
                    if case .text("capabilities") = entry.0 { return (entry.0, .array(capabilities.map { .text($0) })) }
                    return entry
                }
                return .rawCanonicalCbor(ArcaCborCodec.encodeValue(.map(edited)))
            }

            let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
            defer { relay.stop() }

            let docA = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorA
            )
            _ = try await docA.insertText(scalarIndex: 0, text: "Room canonical base")
            let baseSnap = try await docA.engine.snapshot()

            let sessionA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
            defer { sessionA.disconnect() }
            try await sessionA.connect(url: relay.url)
            let appendRoomDef = try await docA.engine.transactHostCommand(
                command: try ArcaHostCommandCodec.encodeStep(
                    .appendRegistryDefinitions(definitions: [cardDefinition(["com.example.first"])])
                )
            )
            try await docA.processCommitOutcome(appendRoomDef, recordsUndo: false)
            _ = try await docA.insertText(scalarIndex: UInt64(docA.primaryTextBuffer.totalScalarCount), text: " + Room v1")
            await sessionA.flushOutboundChanges()

            let ackADeadline = Date().addingTimeInterval(5.0)
            while sessionA.ackedChangeIds.count < 4 && Date() < ackADeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }

            // Replica B starts from baseSnap, commits a conflicting com.example.card@1 + dependent local text edit (2 changes).
            let docB = try await ArcaObservableDocument.fromSnapshot(
                snapshotBytes: baseSnap.snapshotBlobBytes,
                actorId: actorB,
                primaryTextId: docA.primaryTextId
            )
            let conflictDefCommit = try await docB.engine.transactHostCommand(
                command: try ArcaHostCommandCodec.encodeStep(
                    .appendRegistryDefinitions(definitions: [cardDefinition(["com.example.second"])])
                )
            )
            try await docB.processCommitOutcome(conflictDefCommit, recordsUndo: false)
            let dependentTextCommit = try await docB.insertText(
                scalarIndex: UInt64(docB.primaryTextBuffer.totalScalarCount),
                text: " + Local rejected tail"
            )
            XCTAssertEqual(docB.pendingOutboundChangeCount, 2)

            let official = try await docB.engine.officialRegistrySha256()
            let profiles = try await docB.engine.stateProfiles()
            let baseHash = baseSnap.kernelStateHash

            let policyServer = try await LocalScriptedRelayServer.start { conn in
                let hello = try await conn.receiveFrame()
                XCTAssertEqual(hello.frameType, .clientHello)
                let serverHello = ArcaWireFrame(
                    frameType: .serverHello,
                    sessionId: actorB,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: hello.requestId,
                    payload: .serverHello(
                        maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                        presence: true,
                        artifacts: .executable,
                        stateHash: baseHash,
                        officialRegistry: official,
                        stateProfiles: profiles
                    )
                )
                try await conn.sendFrame(serverHello)

                let vs = try await conn.receiveFrame()
                XCTAssertEqual(vs.frameType, .versionSummary)
                let vsReq = try XCTUnwrap(vs.requestId)
                try await conn.sendFrame(
                    ArcaWireFrame.catchUpBatch(
                        sessionId: actorB,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: vsReq,
                        changes: [],
                        done: true,
                        stateHash: baseHash
                    )
                )

                // Receive outbound ChangeBatch (2 changes) and reject terminally with DefinitionKeyConflict + Close.
                let batch = try await conn.receiveFrame()
                XCTAssertEqual(batch.frameType, .changeBatch)
                let nack = try ArcaWireNack(
                    code: "DefinitionKeyConflict",
                    diagnostic: "conflicting definition com.example.card@1"
                )
                try await conn.sendFrame(
                    ArcaWireFrame(
                        frameType: .nack,
                        sessionId: actorB,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: batch.requestId,
                        payload: .nack(nack)
                    )
                )
                try await conn.sendFrame(
                    ArcaWireFrame.close(sessionId: actorB, documentId: docId, scopeId: scopeId)
                )
                await conn.close()
            }
            defer { policyServer.stop() }

            let sessionB = ArcaRelaySyncSession(sessionId: actorB, document: docB)
            defer { sessionB.disconnect() }
            try await sessionB.connect(url: policyServer.url)
            try await policyServer.waitUntilDone()

            let nackDeadline = Date().addingTimeInterval(5.0)
            while sessionB.lastTerminalNack == nil && Date() < nackDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            try await Task.sleep(nanoseconds: 30_000_000)

            XCTAssertEqual(sessionB.lastTerminalNack?.code, "DefinitionKeyConflict")
            XCTAssertEqual(
                sessionB.state,
                .failed("DefinitionKeyConflict: conflicting definition com.example.card@1"),
                "Trailing Close must not overwrite terminal Nack .failed state"
            )
            XCTAssertEqual(docB.pendingOutboundChangeCount, 2)

            // Pre-restore transport failure during resynchronizeFromRoom must requeue rejectedChanges!
            let deadURL = try XCTUnwrap(URL(string: "ws://127.0.0.1:1"))
            do {
                _ = try await sessionB.resynchronizeFromRoom(url: deadURL)
                XCTFail("Expected resynchronizeFromRoom against unreachable URL to throw")
            } catch {
                XCTAssertEqual(docB.pendingOutboundChangeCount, 2, "Failed resync before restore must preserve rejectedChanges")
            }

            // Now resynchronizeFromRoom against the live arcanine-relay room!
            let outcome = try await sessionB.resynchronizeFromRoom(url: relay.url)
            XCTAssertEqual(
                outcome.rejectedChanges,
                [conflictDefCommit.outboundChangeBytes, dependentTextCommit.outboundChangeBytes]
            )
            XCTAssertEqual(outcome.serverStateHash, docA.stateHash)
            XCTAssertNil(sessionB.lastTerminalNack)
            XCTAssertEqual(docB.pendingOutboundChangeCount, 0)
            XCTAssertEqual(docB.stateHash, docA.stateHash)
            XCTAssertEqual(docB.primaryVisibleText, "Room canonical base + Room v1")

            // Replica B immediately authors a valid edit and converges with Replica A.
            _ = try await docB.insertText(scalarIndex: UInt64(docB.primaryTextBuffer.totalScalarCount), text: " + Recovered B")
            await sessionB.flushOutboundChanges()
            let recoverDeadline = Date().addingTimeInterval(5.0)
            while docA.stateHash != docB.stateHash && Date() < recoverDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(docA.stateHash, docB.stateHash)
            XCTAssertEqual(docA.primaryVisibleText, "Room canonical base + Room v1 + Recovered B")
        }

        // 2. 100% live arcanine-relay terminal refusal (2 causal changes) + resynchronizeFromRoom recovery.
        do {
            let docId = ArcaId(repeating: 0x5f)
            let scopeId = ArcaId(repeating: 0x60)
            let seedActor = try ArcaId(repeatingNonZero: 0x33)
            let sharedActor = try ArcaId(repeatingNonZero: 0x34)

            let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
            defer { relay.stop() }

            let docSeed = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: seedActor
            )
            _ = try await docSeed.insertText(scalarIndex: 0, text: "Shared root")
            let seedSnap = try await docSeed.engine.snapshot()

            let sessionSeed = ArcaRelaySyncSession(sessionId: seedActor, document: docSeed)
            try await sessionSeed.connect(url: relay.url)
            await sessionSeed.flushOutboundChanges()
            let seedAckDeadline = Date().addingTimeInterval(5.0)
            while sessionSeed.ackedChangeIds.count < 2 && Date() < seedAckDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            sessionSeed.disconnect()

            let docOnline = try await ArcaObservableDocument.fromSnapshot(
                snapshotBytes: seedSnap.snapshotBlobBytes,
                actorId: sharedActor,
                primaryTextId: docSeed.primaryTextId
            )
            _ = try await docOnline.insertText(scalarIndex: UInt64(docOnline.primaryTextBuffer.totalScalarCount), text: " [online-seq1]")
            let sessionOnline = ArcaRelaySyncSession(sessionId: try ArcaId(repeatingNonZero: 0x35), document: docOnline)
            try await sessionOnline.connect(url: relay.url)
            await sessionOnline.flushOutboundChanges()
            let onlineAckDeadline = Date().addingTimeInterval(5.0)
            while sessionOnline.ackedChangeIds.count < 1 && Date() < onlineAckDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            sessionOnline.disconnect()

            let docStale = try await ArcaObservableDocument.fromSnapshot(
                snapshotBytes: seedSnap.snapshotBlobBytes,
                actorId: sharedActor,
                primaryTextId: docSeed.primaryTextId
            )
            let stale1 = try await docStale.insertText(scalarIndex: UInt64(docStale.primaryTextBuffer.totalScalarCount), text: " [stale-1]")
            let stale2 = try await docStale.insertText(scalarIndex: UInt64(docStale.primaryTextBuffer.totalScalarCount), text: " [stale-2]")

            let sessionStale = ArcaRelaySyncSession(sessionId: try ArcaId(repeatingNonZero: 0x36), document: docStale)
            defer { sessionStale.disconnect() }
            try await sessionStale.connect(url: relay.url)

            let failDeadline = Date().addingTimeInterval(5.0)
            while sessionStale.lastTerminalNack == nil && Date() < failDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(sessionStale.lastTerminalNack?.code, "Rejected")
            guard case .failed = sessionStale.state else {
                return XCTFail("Expected live terminal refusal to fail session, got \(sessionStale.state)")
            }
            XCTAssertEqual(docStale.pendingOutboundChangeCount, 2)

            let liveOutcome = try await sessionStale.resynchronizeFromRoom(url: relay.url)
            XCTAssertEqual(liveOutcome.rejectedChanges, [stale1.outboundChangeBytes, stale2.outboundChangeBytes])
            XCTAssertEqual(docStale.stateHash, docOnline.stateHash)
            XCTAssertEqual(docStale.primaryVisibleText, "Shared root [online-seq1]")
            XCTAssertEqual(docStale.pendingOutboundChangeCount, 0)

            // Restored actor_clock on docStale now cleanly authors seq 2 without conflict!
            _ = try await docStale.insertText(scalarIndex: UInt64(docStale.primaryTextBuffer.totalScalarCount), text: " [clean-seq2]")
            await sessionStale.flushOutboundChanges()
            let cleanAckDeadline = Date().addingTimeInterval(5.0)
            while sessionStale.ackedChangeIds.count < 1 && Date() < cleanAckDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(sessionStale.ackedChangeIds.count, 1)
            XCTAssertEqual(docStale.primaryVisibleText, "Shared root [online-seq1] [clean-seq2]")
        }
    }
    #endif

    @MainActor
    func testQuiescentStateHashMismatchEntersDivergedAndHaltsOutboundSends() async throws {
        let docId = ArcaId(repeating: 0x61)
        let scopeId = ArcaId(repeating: 0x62)
        let actorA = try ArcaId(repeatingNonZero: 0x41)

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        _ = doc.drainOutboundChanges()
        let localHash = doc.stateHash
        let bogusServerHash = try ArcaStateHash(bytes: [UInt8](repeating: 0xff, count: 32))
        let official = try await doc.engine.officialRegistrySha256()
        let profiles = try await doc.engine.stateProfiles()

        // 1. Quiescent CatchUpBatch stateHash mismatch during connect() (+ Ping/Pong during catch-up + trailing Close).
        actor FrameCounter {
            var postDivergenceFrames = 0
            var receivedPong = false
            func recordPong() { receivedPong = true }
            func recordPostDivergence() { postDivergenceFrames += 1 }
        }
        let counter = FrameCounter()

        let catchUpServer = try await LocalScriptedRelayServer.start { conn in
            let hello = try await conn.receiveFrame()
            XCTAssertEqual(hello.frameType, .clientHello)
            try await conn.sendFrame(
                ArcaWireFrame(
                    frameType: .serverHello,
                    sessionId: actorA,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: hello.requestId,
                    payload: .serverHello(
                        maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                        presence: true,
                        artifacts: .executable,
                        stateHash: bogusServerHash,
                        officialRegistry: official,
                        stateProfiles: profiles
                    )
                )
            )

            let vs = try await conn.receiveFrame()
            XCTAssertEqual(vs.frameType, .versionSummary)
            let vsReq = try XCTUnwrap(vs.requestId)

            // Send Ping during catch-up and verify client answers Pong before CatchUpBatch completes!
            try await conn.sendFrame(
                ArcaWireFrame.ping(sessionId: actorA, documentId: docId, scopeId: scopeId, requestId: 99)
            )
            let maybePong = try await conn.receiveFrame()
            if maybePong.frameType == .pong && maybePong.requestId == 99 {
                await counter.recordPong()
            }

            try await conn.sendFrame(
                ArcaWireFrame.catchUpBatch(
                    sessionId: actorA,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: vsReq,
                    changes: [],
                    done: true,
                    stateHash: bogusServerHash
                )
            )
            try await conn.sendFrame(
                ArcaWireFrame.close(sessionId: actorA, documentId: docId, scopeId: scopeId)
            )
            await conn.close()
        }
        defer { catchUpServer.stop() }

        let session = ArcaRelaySyncSession(sessionId: actorA, document: doc)
        defer { session.disconnect() }

        do {
            try await session.connect(url: catchUpServer.url)
            XCTFail("Expected connect() to throw StateHashDiverged conformanceFailure")
        } catch ArcaError.conformanceFailure(let msg) {
            XCTAssertTrue(msg.hasPrefix("StateHashDiverged"), msg)
        }
        try await catchUpServer.waitUntilDone()
        let gotPong = await counter.receivedPong
        XCTAssertTrue(gotPong, "Client must reply Pong to Ping during catch-up")

        try await Task.sleep(nanoseconds: 30_000_000)
        XCTAssertEqual(
            session.state,
            .diverged(localStateHash: localHash, serverStateHash: bogusServerHash),
            "Trailing Close must not overwrite .diverged"
        )

        // Subsequent local commits must NOT send outbound frames while diverged.
        _ = try await doc.insertText(scalarIndex: 0, text: "Do not transmit while diverged")
        await session.flushOutboundChanges()
        XCTAssertEqual(session.inFlightRequestCount, 0)
        XCTAssertEqual(doc.pendingOutboundChangeCount, 1)

        // 2. SnapshotStart stateHash mismatch during catchUp(mode: .snapshot).
        let snapBlob = try await doc.engine.snapshot().snapshotBlobBytes
        let snapBlobHash = ArcaWireFrame.computeSnapshotBlobHash(snapBlob)
        let currentHash = doc.stateHash

        let snapDivergeServer = try await LocalScriptedRelayServer.start { conn in
            let hello = try await conn.receiveFrame()
            try await conn.sendFrame(
                ArcaWireFrame(
                    frameType: .serverHello,
                    sessionId: actorA,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: hello.requestId,
                    payload: .serverHello(
                        maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                        presence: true,
                        artifacts: .executable,
                        stateHash: currentHash,
                        officialRegistry: official,
                        stateProfiles: profiles
                    )
                )
            )
            // Drain the queued outbound ChangeBatch and Ack it so session is cleanly connected.
            let batch = try await conn.receiveFrame()
            if batch.frameType == .changeBatch {
                try await conn.sendFrame(
                    ArcaWireFrame(
                        frameType: .ack,
                        sessionId: actorA,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: batch.requestId,
                        payload: .ack(durableIds: [], existingIds: [])
                    )
                )
            }
            let vs = try await conn.receiveFrame()
            XCTAssertEqual(vs.frameType, .versionSummary)
            let vsReq = try XCTUnwrap(vs.requestId)
            try await conn.sendFrame(
                ArcaWireFrame.snapshotStart(
                    sessionId: actorA,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: vsReq,
                    generation: 1,
                    snapshotBlobHash: snapBlobHash,
                    totalBytes: UInt64(snapBlob.count),
                    stateHash: bogusServerHash
                )
            )
            try await conn.sendFrame(
                ArcaWireFrame.snapshotChunk(
                    sessionId: actorA,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: vsReq,
                    offset: 0,
                    data: snapBlob,
                    done: true
                )
            )
            try await conn.sendFrame(
                ArcaWireFrame.catchUpBatch(
                    sessionId: actorA,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: vsReq,
                    changes: [],
                    done: true,
                    stateHash: currentHash
                )
            )
            await conn.close()
        }
        defer { snapDivergeServer.stop() }

        try await session.connect(url: snapDivergeServer.url)
        let drainDeadline = Date().addingTimeInterval(5.0)
        while doc.pendingOutboundChangeCount > 0 && Date() < drainDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        do {
            try await session.catchUp(mode: .snapshot)
            XCTFail("Expected catchUp(mode: .snapshot) with mismatched SnapshotStart.stateHash to throw")
        } catch ArcaError.conformanceFailure(let msg) {
            XCTAssertTrue(msg.hasPrefix("StateHashDiverged"), msg)
        }
        try await snapDivergeServer.waitUntilDone()
        XCTAssertEqual(
            session.state,
            .diverged(localStateHash: currentHash, serverStateHash: bogusServerHash)
        )
    }

    #if os(macOS)
    @MainActor
    func testLiveRelayFilesystemProviderProcessRestartDurability() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arcanine-rm5d-fs-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer {
            do {
                try FileManager.default.removeItem(at: tempDir)
            } catch {}
        }

        let docId = ArcaId(repeating: 0x63)
        let scopeId = ArcaId(repeating: 0x64)
        let actorA = try ArcaId(repeatingNonZero: 0x45)
        let actorRecovered = try ArcaId(repeatingNonZero: 0x46)

        let fsArgs = [
            "--provider", "filesystem",
            "--data-dir", tempDir.path,
            "--snapshot-every", "2",
        ]

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let paraCommit = try await docA.engine.createParagraph(blockIndex: 0)
        try await docA.processCommitOutcome(paraCommit, recordsUndo: false)
        _ = try await docA.insertText(scalarIndex: 0, text: "Durable across ")
        _ = try await docA.insertText(scalarIndex: UInt64(docA.primaryTextBuffer.totalScalarCount), text: "filesystem ")
        _ = try await docA.insertText(scalarIndex: UInt64(docA.primaryTextBuffer.totalScalarCount), text: "relay restart 🚀")

        do {
            let relay1 = try ArcaManagedRelayServer.start(
                documentId: docId,
                scopeId: scopeId,
                extraArguments: fsArgs
            )
            defer { relay1.stop() }

            let sessionA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
            try await sessionA.connect(url: relay1.url)
            await sessionA.flushOutboundChanges()

            let ackDeadline = Date().addingTimeInterval(5.0)
            while sessionA.ackedChangeIds.count < 5 && Date() < ackDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(sessionA.ackedChangeIds.count, 5)
            sessionA.disconnect()
            relay1.stop()
        }

        // Start a fresh arcanine-relay process on the same --data-dir and connect a fresh Swift replica!
        let relay2 = try ArcaManagedRelayServer.start(
            documentId: docId,
            scopeId: scopeId,
            extraArguments: fsArgs
        )
        defer { relay2.stop() }

        let docRecovered = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorRecovered,
            primaryTextId: .zero
        )
        let sessionRecovered = ArcaRelaySyncSession(sessionId: actorRecovered, document: docRecovered)
        defer { sessionRecovered.disconnect() }

        try await sessionRecovered.connect(url: relay2.url)
        XCTAssertEqual(docRecovered.primaryTextId, docA.primaryTextId)
        XCTAssertEqual(docRecovered.stateHash, docA.stateHash)
        XCTAssertEqual(docRecovered.primaryVisibleText, "Durable across filesystem relay restart 🚀")
        XCTAssertEqual(docRecovered.textBlockOrder, docA.textBlockOrder)
    }
    #endif

    @MainActor
    func testRM5FixB2NonDestructiveCatchUpAndQuiescentDivergenceCheck() async throws {
        let docId = ArcaId(repeating: 0x71)
        let scopeId = ArcaId(repeating: 0x72)
        let actorA = try ArcaId(repeatingNonZero: 0x51)
        let actorB = try ArcaId(repeatingNonZero: 0x52)

        // 1. Non-destructive replaceFromSnapshot rejects missing pre-existing actorClock entries & mismatched hashes before handle swap.
        do {
            let serverDoc = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorA
            )
            _ = try await serverDoc.insertText(scalarIndex: 0, text: "ServerBase")
            let serverSnap = try await serverDoc.engine.snapshot()

            let localDoc = try await ArcaObservableDocument.fromSnapshot(
                snapshotBytes: serverSnap.snapshotBlobBytes,
                actorId: actorB,
                primaryTextId: serverDoc.primaryTextId
            )
            _ = try await localDoc.insertText(
                scalarIndex: UInt64(localDoc.primaryTextBuffer.totalScalarCount),
                text: " + LocalCommitted"
            )
            _ = localDoc.drainOutboundChanges()
            let localHashBefore = localDoc.stateHash
            let localTextBefore = localDoc.primaryVisibleText

            do {
                _ = try await localDoc.replaceFromSnapshot(
                    snapshotBytes: serverSnap.snapshotBlobBytes,
                    tailChanges: [],
                    reapplyingLocalChanges: [],
                    expectedSnapshotStateHash: nil,
                    expectedTailStateHash: nil,
                    requireNonDestructive: true
                )
                XCTFail("Expected StateHashDiverged conformanceFailure")
            } catch {
                guard case ArcaError.conformanceFailure(let msg) = error else {
                    return XCTFail("Expected StateHashDiverged conformanceFailure, got \(error)")
                }
                XCTAssertTrue(msg.hasPrefix("StateHashDiverged"), msg)
            }
            XCTAssertEqual(localDoc.stateHash, localHashBefore)
            XCTAssertEqual(localDoc.primaryVisibleText, localTextBefore)

            let bogusHash = try ArcaStateHash(bytes: [UInt8](repeating: 0xaa, count: 32))
            do {
                _ = try await localDoc.replaceFromSnapshot(
                    snapshotBytes: serverSnap.snapshotBlobBytes,
                    expectedSnapshotStateHash: bogusHash
                )
                XCTFail("Expected StateHashDiverged conformanceFailure")
            } catch {
                guard case ArcaError.conformanceFailure(let msg) = error else {
                    return XCTFail("Expected StateHashDiverged conformanceFailure, got \(error)")
                }
                XCTAssertTrue(msg.hasPrefix("StateHashDiverged"), msg)
            }
            XCTAssertEqual(localDoc.stateHash, localHashBefore)
            XCTAssertEqual(localDoc.primaryVisibleText, localTextBefore)

            // Over LocalScriptedRelayServer, automatic snapshot catch-up that would drop localDoc's committed history enters .diverged without clobbering localDoc!
            let official = try await localDoc.engine.officialRegistrySha256()
            let profiles = try await localDoc.engine.stateProfiles()
            let snapBytes = serverSnap.snapshotBlobBytes
            let snapBlobHash = ArcaWireFrame.computeSnapshotBlobHash(snapBytes)
            let serverStateHash = serverSnap.kernelStateHash

            let snapServer = try await LocalScriptedRelayServer.start { conn in
                let hello = try await conn.receiveFrame()
                try await conn.sendFrame(
                    ArcaWireFrame(
                        frameType: .serverHello,
                        sessionId: actorB,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: hello.requestId,
                        payload: .serverHello(
                            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                            presence: true,
                            artifacts: .executable,
                            stateHash: serverStateHash,
                            officialRegistry: official,
                            stateProfiles: profiles
                        )
                    )
                )
                let vs = try await conn.receiveFrame()
                let vsReq = try XCTUnwrap(vs.requestId)
                try await conn.sendFrame(
                    ArcaWireFrame.snapshotStart(
                        sessionId: actorB,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: vsReq,
                        generation: 1,
                        snapshotBlobHash: snapBlobHash,
                        totalBytes: UInt64(snapBytes.count),
                        stateHash: serverStateHash
                    )
                )
                try await conn.sendFrame(
                    ArcaWireFrame.snapshotChunk(
                        sessionId: actorB,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: vsReq,
                        offset: 0,
                        data: snapBytes,
                        done: true
                    )
                )
                try await conn.sendFrame(
                    ArcaWireFrame.catchUpBatch(
                        sessionId: actorB,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: vsReq,
                        changes: [],
                        done: true,
                        stateHash: serverStateHash
                    )
                )
                await conn.close()
            }
            defer { snapServer.stop() }

            let syncLocal = ArcaRelaySyncSession(sessionId: actorB, document: localDoc)
            defer { syncLocal.disconnect() }
            do {
                try await syncLocal.connect(url: snapServer.url)
                XCTFail("Expected destructive automatic snapshot catch-up to throw StateHashDiverged")
            } catch ArcaError.conformanceFailure(let msg) {
                XCTAssertTrue(msg.hasPrefix("StateHashDiverged"), msg)
            }
            XCTAssertEqual(
                syncLocal.state,
                .diverged(localStateHash: localHashBefore, serverStateHash: serverStateHash)
            )
            XCTAssertEqual(localDoc.primaryVisibleText, localTextBefore)
        }

        // 2. pendingQuiescentCheck: delta catch-up while pendingOutboundChangeCount > 0 triggers post-Ack catchUp(mode: .auto) and detects mixed-ahead divergence!
        do {
            let qActor = try ArcaId(repeatingNonZero: 0x53)
            let qDoc = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: qActor
            )
            XCTAssertEqual(qDoc.pendingOutboundChangeCount, 1)
            let official = try await qDoc.engine.officialRegistrySha256()
            let profiles = try await qDoc.engine.stateProfiles()
            let serverHash1 = try ArcaStateHash(bytes: [UInt8](repeating: 0xbb, count: 32))
            let serverHash2 = try ArcaStateHash(bytes: [UInt8](repeating: 0xcc, count: 32))

            let qServer = try await LocalScriptedRelayServer.start { conn in
                let hello = try await conn.receiveFrame()
                try await conn.sendFrame(
                    ArcaWireFrame(
                        frameType: .serverHello,
                        sessionId: qActor,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: hello.requestId,
                        payload: .serverHello(
                            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                            presence: true,
                            artifacts: .executable,
                            stateHash: serverHash1,
                            officialRegistry: official,
                            stateProfiles: profiles
                        )
                    )
                )
                let vs1 = try await conn.receiveFrame()
                XCTAssertEqual(vs1.frameType, .versionSummary)
                try await conn.sendFrame(
                    ArcaWireFrame.catchUpBatch(
                        sessionId: qActor,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: try XCTUnwrap(vs1.requestId),
                        changes: [],
                        done: true,
                        stateHash: serverHash1
                    )
                )
                let batch = try await conn.receiveFrame()
                XCTAssertEqual(batch.frameType, .changeBatch)
                try await conn.sendFrame(
                    ArcaWireFrame(
                        frameType: .ack,
                        sessionId: qActor,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: batch.requestId,
                        payload: .ack(durableIds: [], existingIds: [])
                    )
                )
                let vs2 = try await conn.receiveFrame()
                XCTAssertEqual(vs2.frameType, .versionSummary)
                try await conn.sendFrame(
                    ArcaWireFrame.catchUpBatch(
                        sessionId: qActor,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: try XCTUnwrap(vs2.requestId),
                        changes: [],
                        done: true,
                        stateHash: serverHash2
                    )
                )
                await conn.close()
            }
            defer { qServer.stop() }

            let qSession = ArcaRelaySyncSession(sessionId: qActor, document: qDoc)
            defer { qSession.disconnect() }
            try await qSession.connect(url: qServer.url)
            try await qServer.waitUntilDone()

            let divergeDeadline = Date().addingTimeInterval(5.0)
            while qSession.state != .diverged(localStateHash: qDoc.stateHash, serverStateHash: serverHash2)
                && Date() < divergeDeadline {
                try await Task.sleep(nanoseconds: 10_000_000)
            }
            XCTAssertEqual(
                qSession.state,
                .diverged(localStateHash: qDoc.stateHash, serverStateHash: serverHash2)
            )
        }
    }

    #if os(macOS)
    @MainActor
    func testRM5FixM4StaleGenerationFlushSendFailureDoesNotCorruptReconnectedSession() async throws {
        let docId = ArcaId(repeating: 0x73)
        let scopeId = ArcaId(repeating: 0x74)
        let actorA = try ArcaId(repeatingNonZero: 0x54)

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let rootChange = doc.drainOutboundChanges()
        let official = try await doc.engine.officialRegistrySha256()
        let profiles = try await doc.engine.stateProfiles()
        let currentHash = doc.stateHash

        let staleServer = try await LocalScriptedRelayServer.start { conn in
            let hello = try await conn.receiveFrame()
            try await conn.sendFrame(
                ArcaWireFrame(
                    frameType: .serverHello,
                    sessionId: actorA,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: hello.requestId,
                    payload: .serverHello(
                        maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                        presence: true,
                        artifacts: .executable,
                        stateHash: currentHash,
                        officialRegistry: official,
                        stateProfiles: profiles
                    )
                )
            )
            // Abruptly close server socket so subsequent client task.send throws on stale socket.
            await conn.close()
        }
        defer { staleServer.stop() }

        let liveRelay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { liveRelay.stop() }

        let session = ArcaRelaySyncSession(sessionId: actorA, document: doc)
        defer { session.disconnect() }

        try await session.connect(url: staleServer.url)
        try await staleServer.waitUntilDone()

        // Requeue rootChange + a new edit so flushOutboundChanges enters task.send(...)
        doc.requeueOutboundChanges(rootChange)
        _ = try await doc.insertText(scalarIndex: 0, text: "Survive stale send error")

        // Start flush on the dying generation-N socket AND immediately reconnect to liveRelay (generation N+1)
        let staleFlush = Task { @MainActor in
            await session.flushOutboundChanges()
        }
        try await session.connect(url: liveRelay.url)
        await staleFlush.value
        await session.flushOutboundChanges()

        let ackDeadline = Date().addingTimeInterval(5.0)
        while session.ackedChangeIds.count < 2 && Date() < ackDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        guard case .connected = session.state else {
            return XCTFail("Stale-generation send failure must not clobber reconnected session state, got \(session.state)")
        }
        XCTAssertEqual(session.ackedChangeIds.count, 2)
    }

    @MainActor
    func testRM5Fixm1InboundDocumentScopeMismatchAndMonotonicPresenceSequence() async throws {
        let docId = ArcaId(repeating: 0x75)
        let scopeId = ArcaId(repeating: 0x76)
        let actorA = try ArcaId(repeatingNonZero: 0x55)
        let peerActor = try ArcaId(repeatingNonZero: 0x56)

        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let session = ArcaRelaySyncSession(sessionId: actorA, document: doc)
        defer { session.disconnect() }

        try await session.connect(url: relay.url)
        let ackDeadline = Date().addingTimeInterval(5.0)
        while session.ackedChangeIds.count < 1 && Date() < ackDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        // 1. Monotonic presence sequence filtering + reset across disconnect/reconnect
        try await session.handleInboundFrame(
            ArcaWireFrame.presenceUpdate(
                sessionId: peerActor,
                documentId: docId,
                scopeId: scopeId,
                sequence: 5,
                body: Data([1, 2, 3])
            )
        )
        XCTAssertEqual(session.peerPresence[peerActor], Data([1, 2, 3]))

        try await session.handleInboundFrame(
            ArcaWireFrame.presenceUpdate(
                sessionId: peerActor,
                documentId: docId,
                scopeId: scopeId,
                sequence: 3,
                body: Data([9, 9])
            )
        )
        try await session.handleInboundFrame(
            ArcaWireFrame.presenceUpdate(
                sessionId: peerActor,
                documentId: docId,
                scopeId: scopeId,
                sequence: 5,
                body: Data([8, 8])
            )
        )
        XCTAssertEqual(
            session.peerPresence[peerActor],
            Data([1, 2, 3]),
            "Stale or duplicate presence sequence must be ignored"
        )

        try await session.handleInboundFrame(
            ArcaWireFrame.presenceUpdate(
                sessionId: peerActor,
                documentId: docId,
                scopeId: scopeId,
                sequence: 6,
                body: Data([4, 5])
            )
        )
        XCTAssertEqual(session.peerPresence[peerActor], Data([4, 5]))

        session.disconnect()
        XCTAssertTrue(session.peerPresence.isEmpty)
        try await session.connect(url: relay.url)

        try await session.handleInboundFrame(
            ArcaWireFrame.presenceUpdate(
                sessionId: peerActor,
                documentId: docId,
                scopeId: scopeId,
                sequence: 1,
                body: Data([7])
            )
        )
        XCTAssertEqual(
            session.peerPresence[peerActor],
            Data([7]),
            "peerPresenceSequences must reset on disconnect so sequence 1 is accepted after reconnect"
        )

        // 2. Post-handshake documentId / scopeId mismatch fails closed and clears presence
        let badDocFrame = ArcaWireFrame.ping(
            sessionId: actorA,
            documentId: ArcaId(repeating: 0x99),
            scopeId: scopeId,
            requestId: 77
        )
        await session.receive(try badDocFrame.encode())
        guard case .failed = session.state else {
            return XCTFail("Expected mismatched documentId frame to fail session closed, got \(session.state)")
        }
        XCTAssertTrue(session.peerPresence.isEmpty)

        try await session.connect(url: relay.url)
        let badScopeFrame = ArcaWireFrame.ping(
            sessionId: actorA,
            documentId: docId,
            scopeId: ArcaId(repeating: 0x98),
            requestId: 78
        )
        await session.receive(try badScopeFrame.encode())
        guard case .failed = session.state else {
            return XCTFail("Expected mismatched scopeId frame to fail session closed, got \(session.state)")
        }
    }
    #endif

    @MainActor
    func testRM5Fixm2BufferedFanoutUpdatesServerStateHashAndReplaceFromSnapshotEvictsDeletedLocalTexts() async throws {
        let docId = ArcaId(repeating: 0x77)
        let scopeId = ArcaId(repeating: 0x78)
        let actorAuthor = try ArcaId(repeatingNonZero: 0x57)
        let actorClient = try ArcaId(repeatingNonZero: 0x58)

        // 1. Draining non-empty bufferedFanout updates quiescent serverStateHash
        do {
            let docAuthor = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorAuthor
            )
            let c1Changes = docAuthor.drainOutboundChanges()
            let hashAfterC1 = docAuthor.stateHash
            let c2 = try await docAuthor.insertText(scalarIndex: 0, text: "Buffered Swift Fanout")
            let hashAfterC2 = docAuthor.stateHash

            let docClient = try await ArcaObservableDocument.open(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorClient,
                primaryTextId: docAuthor.primaryTextId
            )
            let official = try await docClient.engine.officialRegistrySha256()
            let profiles = try await docClient.engine.stateProfiles()

            let fanoutServer = try await LocalScriptedRelayServer.start { conn in
                let hello = try await conn.receiveFrame()
                try await conn.sendFrame(
                    ArcaWireFrame(
                        frameType: .serverHello,
                        sessionId: actorClient,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: hello.requestId,
                        payload: .serverHello(
                            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                            presence: true,
                            artifacts: .executable,
                            stateHash: hashAfterC1,
                            officialRegistry: official,
                            stateProfiles: profiles
                        )
                    )
                )
                let vs = try await conn.receiveFrame()
                let vsReq = try XCTUnwrap(vs.requestId)
                try await conn.sendFrame(
                    ArcaWireFrame.changeBatch(
                        sessionId: actorClient,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: 90,
                        changes: [c2.outboundChangeBytes]
                    )
                )
                try await conn.sendFrame(
                    ArcaWireFrame.catchUpBatch(
                        sessionId: actorClient,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: vsReq,
                        changes: c1Changes,
                        done: true,
                        stateHash: hashAfterC1
                    )
                )
                await conn.close()
            }
            defer { fanoutServer.stop() }

            let sessionClient = ArcaRelaySyncSession(sessionId: actorClient, document: docClient)
            defer { sessionClient.disconnect() }
            try await sessionClient.connect(url: fanoutServer.url)
            XCTAssertEqual(docClient.primaryVisibleText, "Buffered Swift Fanout")
            XCTAssertEqual(sessionClient.state, .connected(serverStateHash: hashAfterC2))
        }

        // 2. replaceFromSnapshot evicts non-existent rejected local texts from textBuffers and falls back primaryTextId
        do {
            let docCanon = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorAuthor
            )
            _ = try await docCanon.insertText(scalarIndex: 0, text: "Canonical Root")
            let canonSnap = try await docCanon.engine.snapshot()

            let docLocal = try await ArcaObservableDocument.creatingRootText(
                documentId: docId,
                scopeId: scopeId,
                actorId: actorClient
            )
            let localOnlyPrimaryId = docLocal.primaryTextId
            _ = try await docLocal.insertText(scalarIndex: 0, text: "Rejected Local Root")
            _ = docLocal.drainOutboundChanges()

            _ = try await docLocal.replaceFromSnapshot(snapshotBytes: canonSnap.snapshotBlobBytes)
            XCTAssertNil(
                docLocal.textBuffers[localOnlyPrimaryId],
                "Non-existent rejected local text must be evicted from textBuffers"
            )
            XCTAssertEqual(docLocal.primaryTextId, docCanon.primaryTextId)
            XCTAssertEqual(docLocal.primaryVisibleText, "Canonical Root")
        }
    }

    #if os(macOS)
    @MainActor
    func testEmbeddedRelaySyncSessionSealingPlanReapplyAndAnchorSafeRuntimeExecution() async throws {
        let doc1 = try ArcaId(repeatingNonZero: 0x81)
        let doc2 = try ArcaId(repeatingNonZero: 0x82)
        let scope1 = try ArcaId(repeatingNonZero: 0x83)
        let actorA = try ArcaId(repeatingNonZero: 0x84)
        let actorB = try ArcaId(repeatingNonZero: 0x85)
        let actorLate = try ArcaId(repeatingNonZero: 0x86)
        let actorSucc = try ArcaId(repeatingNonZero: 0x87)
        let actorPeerSucc = try ArcaId(repeatingNonZero: 0x88)
        let actorOffline = try ArcaId(repeatingNonZero: 0x89)

        let relay = try ArcaManagedRelayServer.startMultiRoom(
            maxRooms: 16,
            extraArguments: ["--seal-policy", "triggered"]
        )
        defer { relay.stop() }

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: doc1,
            scopeId: scope1,
            actorId: actorA
        )
        let oldRootTextId = docA.primaryTextId
        _ = try await docA.insertText(textId: oldRootTextId, scalarIndex: 0, text: "Hello world")

        let docB = try await ArcaObservableDocument.open(
            documentId: doc1,
            scopeId: scope1,
            actorId: actorB,
            primaryTextId: .zero
        )

        let syncA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
        let syncB = ArcaRelaySyncSession(sessionId: actorB, document: docB)
        defer {
            syncA.disconnect()
            syncB.disconnect()
        }

        try await syncA.connect(url: relay.url)
        try await syncB.connect(url: relay.url)

        let seedDeadline = Date().addingTimeInterval(5.0)
        while (syncA.inFlightRequestCount > 0 || docB.primaryVisibleText != "Hello world") && Date() < seedDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docB.primaryVisibleText, "Hello world")
        XCTAssertEqual(docB.stateHash, docA.stateHash)
        XCTAssertNil(syncA.lineage)
        XCTAssertTrue(syncA.lastRejectedChanges.isEmpty)

        // 1. Under --seal-policy triggered, premature sealDocument throws SealNotAllowed without dropping session!
        do {
            _ = try await syncA.sealDocument(successorDocumentId: doc2, successorScopeId: scope1)
            XCTFail("Expected premature sealDocument to throw SealNotAllowed")
        } catch ArcaError.relayRejected(let nack) {
            XCTAssertEqual(nack.code, "SealNotAllowed")
        }
        guard case .connected = syncA.state else {
            return XCTFail("Expected syncA to remain connected after SealNotAllowed, got \(syncA.state)")
        }

        // 2. Saturate 256 concurrent frontier heads from baseSnap so the 257th concurrent change hits LimitExceeded!
        let baseSnap = try await docA.engine.snapshot().snapshotBlobBytes
        var barrierChanges: [Data] = []
        barrierChanges.reserveCapacity(256)
        for index in 0..<256 {
            var actorBytes = [UInt8](repeating: 0xaa, count: 16)
            actorBytes[0] = 0x99
            actorBytes[1] = UInt8((index >> 8) & 0xff)
            actorBytes[2] = UInt8(index & 0xff)
            let tempRt = try ArcaRuntimeHandle(
                snapshotBytes: baseSnap,
                actorId: try ArcaId(bytes: actorBytes)
            )
            defer {
                do { try tempRt.close() } catch {}
            }
            let commit = try tempRt.clearMark(
                textId: oldRootTextId,
                startScalar: 0,
                endScalar: 1,
                key: "core.bold",
                boundary: .fixed
            )
            barrierChanges.append(commit.outboundChangeBytes)
        }

        // Author multi-step offline changes against baseSnap (same-gap insertText + insertInline + setMark + new paragraph + comment)
        var offlineChanges: [Data] = []
        do {
            let offlineRt = try ArcaRuntimeHandle(snapshotBytes: baseSnap, actorId: actorOffline)
            defer {
                do { try offlineRt.close() } catch {}
            }
            // Insert " brave " + mention + "new" all in the gap after "Hello" (scalar 5)!
            offlineChanges.append(
                try offlineRt.insertText(textId: oldRootTextId, scalarIndex: 5, text: " brave ").outboundChangeBytes
            )
            offlineChanges.append(
                try offlineRt.insertMention(textId: oldRootTextId, scalarIndex: 12, ref: "user:ada", label: "Ada").outboundChangeBytes
            )
            offlineChanges.append(
                try offlineRt.insertText(textId: oldRootTextId, scalarIndex: 13, text: " new").outboundChangeBytes
            )
            offlineChanges.append(
                try offlineRt.setMark(
                    textId: oldRootTextId,
                    startScalar: 6,
                    endScalar: 11,
                    key: "core.bold",
                    value: .bool(true),
                    boundary: .fixed
                ).outboundChangeBytes
            )
            offlineChanges.append(
                try offlineRt.setMark(
                    textId: oldRootTextId,
                    startScalar: 18,
                    endScalar: 23,
                    key: "core.italic",
                    value: .bool(true),
                    boundary: .fixed
                ).outboundChangeBytes
            )
            let paraCommit = try offlineRt.createParagraph(blockIndex: 0)
            offlineChanges.append(paraCommit.outboundChangeBytes)
            let offlineParaTextId = try XCTUnwrap(paraCommit.created.first(where: { $0.kind == .text })?.id)
            offlineChanges.append(
                try offlineRt.insertText(textId: offlineParaTextId, scalarIndex: 0, text: "Offline paragraph").outboundChangeBytes
            )
            offlineChanges.append(
                try offlineRt.createComment(
                    textId: oldRootTextId,
                    startScalar: 0,
                    endScalar: 5,
                    body: "Keep anchor accurate",
                    createdBy: "ada",
                    quotedContext: "Hello"
                ).outboundChangeBytes
            )
        }

        for change in barrierChanges {
            _ = try await docB.applyRemoteChange(change)
        }
        docB.requeueOutboundChanges(barrierChanges)
        await syncB.flushOutboundChanges()

        let barrierDeadline = Date().addingTimeInterval(8.0)
        while (syncB.inFlightRequestCount > 0 || docA.stateHash != docB.stateHash) && Date() < barrierDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docA.stateHash, docB.stateHash)
        let sealedPredecessorHash = docA.stateHash

        // Submit offlineChanges through syncA -> 257th concurrent head triggers FrontierHeads LimitExceeded!
        docA.requeueOutboundChanges(offlineChanges)
        await syncA.flushOutboundChanges()

        let limitDeadline = Date().addingTimeInterval(5.0)
        while syncA.lastTerminalNack?.code != "LimitExceeded" && Date() < limitDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(syncA.lastTerminalNack?.code, "LimitExceeded")
        guard case .failed = syncA.state else {
            return XCTFail("Expected syncA to fail on terminal LimitExceeded Nack, got \(syncA.state)")
        }

        // 3. Resynchronize syncA from room -> restores canonical room state and retains lastRejectedChanges!
        let resyncOutcome = try await syncA.resynchronizeFromRoom(url: relay.url)
        XCTAssertEqual(resyncOutcome.rejectedChanges, offlineChanges)
        XCTAssertEqual(syncA.lastRejectedChanges, offlineChanges)
        XCTAssertEqual(syncA.state, .connected(serverStateHash: sealedPredecessorHash))
        XCTAssertEqual(docA.primaryVisibleText, "Hello world")

        // 4. Seal (doc1, scope1) -> (doc2, scope1) via syncA and verify live unsolicited ScopeLineage push to syncB!
        let sealedLineage = try await syncA.sealDocument(successorDocumentId: doc2, successorScopeId: scope1)
        XCTAssertEqual(sealedLineage.seal?.successorDocumentId, doc2)
        XCTAssertEqual(sealedLineage.seal?.successorScopeId, scope1)
        XCTAssertEqual(syncA.lineage, sealedLineage)

        let lineagePushDeadline = Date().addingTimeInterval(5.0)
        while syncB.lineage != sealedLineage && Date() < lineagePushDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(syncB.lineage, sealedLineage)

        // Late embedded replica learns lineage.seal from DocumentSealed Nack!
        let docLate = try await ArcaObservableDocument.open(
            documentId: doc1,
            scopeId: scope1,
            actorId: actorLate,
            primaryTextId: .zero
        )
        let syncLate = ArcaRelaySyncSession(sessionId: actorLate, document: docLate)
        defer { syncLate.disconnect() }
        try await syncLate.connect(url: relay.url)
        XCTAssertEqual(docLate.primaryVisibleText, "Hello world")
        _ = try await docLate.insertText(scalarIndex: 0, text: "late ")
        await syncLate.flushOutboundChanges()
        let lateNackDeadline = Date().addingTimeInterval(5.0)
        while syncLate.lastTerminalNack?.code != "DocumentSealed" && Date() < lateNackDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(syncLate.lastTerminalNack?.code, "DocumentSealed")
        XCTAssertEqual(syncLate.lineage?.seal?.successorDocumentId, doc2)

        // 5. Plan re-application of lastRejectedChanges on sealed (doc1, scope1)!
        let (reapplyPlan, reapplyPlanBytes) = try await syncA.planRejectedChangesReapplication()
        XCTAssertEqual(reapplyPlan.predecessorDocumentId, doc1)
        XCTAssertEqual(reapplyPlan.successorDocumentId, doc2)
        XCTAssertEqual(reapplyPlan.successorScopeId, scope1)
        XCTAssertFalse(reapplyPlan.steps.isEmpty)
        XCTAssertEqual(try ArcaReapplyPlanCodec.decodePlan(reapplyPlanBytes), reapplyPlan)

        syncA.clearRejectedChanges()
        XCTAssertTrue(syncA.lastRejectedChanges.isEmpty)

        // 6. Connect embedded successor docSucc + peer docPeerSucc to (doc2, scope1), verify predecessor link,
        //    apply a concurrent peer edit at scalar 0 BEFORE applyReapplyPlan, and verify exact convergence!
        let docSucc = try await ArcaObservableDocument.open(
            documentId: doc2,
            scopeId: scope1,
            actorId: actorSucc,
            primaryTextId: .zero
        )
        let docPeerSucc = try await ArcaObservableDocument.open(
            documentId: doc2,
            scopeId: scope1,
            actorId: actorPeerSucc,
            primaryTextId: .zero
        )
        let syncSucc = ArcaRelaySyncSession(sessionId: actorSucc, document: docSucc)
        let syncPeerSucc = ArcaRelaySyncSession(sessionId: actorPeerSucc, document: docPeerSucc)
        defer {
            syncSucc.disconnect()
            syncPeerSucc.disconnect()
        }
        try await syncSucc.connect(url: relay.url)
        try await syncPeerSucc.connect(url: relay.url)

        let succLineage = try await syncSucc.queryLineage()
        XCTAssertEqual(succLineage.predecessor?.predecessorDocumentId, doc1)
        XCTAssertEqual(succLineage.predecessor?.predecessorScopeId, scope1)
        XCTAssertEqual(succLineage.predecessor?.predecessorStateHash, sealedPredecessorHash)
        XCTAssertEqual(docSucc.primaryVisibleText, "Hello world")
        let newRootTextId = docSucc.primaryTextId

        // Concurrent peer edit at scalar 0 BEFORE applyReapplyPlan!
        _ = try await docPeerSucc.insertText(textId: newRootTextId, scalarIndex: 0, text: "[LIVE] ")
        await syncPeerSucc.flushOutboundChanges()
        let peerEditDeadline = Date().addingTimeInterval(5.0)
        while docSucc.primaryVisibleText != "[LIVE] Hello world" && Date() < peerEditDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docSucc.primaryVisibleText, "[LIVE] Hello world")

        // Also verify ArcaDocumentActor.applyReapplyPlan produces the exact same state hash on a cloned snapshot!
        let preReapplySnap = try await docSucc.engine.snapshot().snapshotBlobBytes
        let actorClone = try await ArcaDocumentActor(snapshotBytes: preReapplySnap, actorId: actorSucc)
        let actorCommits: [ArcaCommitOutcome]
        do {
            actorCommits = try await actorClone.applyReapplyPlan(reapplyPlanBytes, undoable: true)
            try await actorClone.close()
        } catch {
            do { try await actorClone.close() } catch {}
            throw error
        }
        XCTAssertFalse(actorCommits.isEmpty)

        // Apply plan on live embedded docSucc and flush to successor room!
        let docCommits = try await docSucc.applyReapplyPlan(reapplyPlan, undoable: true)
        XCTAssertEqual(docCommits.count, actorCommits.count)
        XCTAssertEqual(actorCommits.last?.stateHash, docSucc.stateHash)
        XCTAssertEqual(docSucc.primaryVisibleText, "[LIVE] Hello brave \u{FFFC} new world")
        XCTAssertEqual(docSucc.textBlockOrder.count, 1)

        await syncSucc.flushOutboundChanges()
        let convergeDeadline = Date().addingTimeInterval(5.0)
        while (syncSucc.inFlightRequestCount > 0 || docPeerSucc.stateHash != docSucc.stateHash) && Date() < convergeDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docPeerSucc.stateHash, docSucc.stateHash)
        XCTAssertEqual(docPeerSucc.primaryVisibleText, "[LIVE] Hello brave \u{FFFC} new world")
        try await syncPeerSucc.catchUp()
        try await syncSucc.catchUp()
        XCTAssertEqual(syncPeerSucc.state, .connected(serverStateHash: docPeerSucc.stateHash))
        XCTAssertEqual(syncSucc.state, .connected(serverStateHash: docSucc.stateHash))

        let succTextView = try await docSucc.engine.readText(newRootTextId)
        XCTAssertEqual(succTextView.visible, "[LIVE] Hello brave \u{FFFC} new world")
        XCTAssertEqual(succTextView.inlines.count, 1)
        XCTAssertEqual(succTextView.inlines.first?.kind, "core.mention")
        XCTAssertEqual(
            succTextView.marks,
            [
                ArcaMarkRangeView(key: "core.bold", range: ArcaScalarRange(start: 13, end: 18), value: .bool(true)),
                ArcaMarkRangeView(key: "core.italic", range: ArcaScalarRange(start: 25, end: 30), value: .bool(true)),
            ]
        )
        let succComments = try await docSucc.engine.readCommentIds()
        XCTAssertEqual(succComments.count, 1)
        let succCommentView = try await docSucc.engine.readComment(succComments[0])
        XCTAssertEqual(succCommentView.range, ArcaScalarRange(start: 7, end: 12))
        XCTAssertEqual(succCommentView.messages.first?.body, "Keep anchor accurate")

        // 7. B1 + B4: Empty seeded paragraph + concurrent "PEER" at 0 + "Red \u{FFFC} Blue" sub-range
        //    marks/comment + Explicit boundary state-hash parity between embedded Swift and Rust relay!
        let b1PredDoc = try ArcaId(repeatingNonZero: 0xc5)
        let b1SuccDoc = try ArcaId(repeatingNonZero: 0xc6)
        let docB1Pred = try await ArcaObservableDocument.creatingRootText(
            documentId: b1PredDoc,
            scopeId: scope1,
            actorId: actorA
        )
        let syncB1Pred = ArcaRelaySyncSession(sessionId: actorA, document: docB1Pred)
        defer { syncB1Pred.disconnect() }
        try await syncB1Pred.connect(url: relay.url)

        let emptyParaCommit = try await docB1Pred.transact(commands: [.createParagraph(blockIndex: 0)])
        let b1OldTextId = try XCTUnwrap(emptyParaCommit.created.first(where: { $0.kind == .text })?.id)
        let b1RootTextId = docB1Pred.primaryTextId
        _ = try await docB1Pred.insertText(textId: b1RootTextId, scalarIndex: 0, text: "Explicit base")
        await syncB1Pred.flushOutboundChanges()
        let b1FlushDeadline = Date().addingTimeInterval(5.0)
        while syncB1Pred.inFlightRequestCount > 0 && Date() < b1FlushDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        let b1BaseSnap = try await docB1Pred.engine.snapshot().snapshotBlobBytes
        var b1Barriers: [Data] = []
        for index in 0..<256 {
            var actorBytes = [UInt8](repeating: 0xbb, count: 16)
            actorBytes[0] = 0x98
            actorBytes[1] = UInt8((index >> 8) & 0xff)
            actorBytes[2] = UInt8(index & 0xff)
            let tempRt = try ArcaRuntimeHandle(snapshotBytes: b1BaseSnap, actorId: try ArcaId(bytes: actorBytes))
            defer {
                do { try tempRt.close() } catch {}
            }
            b1Barriers.append(
                try tempRt.clearMark(
                    textId: b1RootTextId,
                    startScalar: 0,
                    endScalar: 1,
                    key: "core.bold",
                    boundary: .fixed
                ).outboundChangeBytes
            )
        }
        for ch in b1Barriers {
            _ = try await docB1Pred.applyRemoteChange(ch)
        }
        docB1Pred.requeueOutboundChanges(b1Barriers)
        await syncB1Pred.flushOutboundChanges()
        let b1BarrierDeadline = Date().addingTimeInterval(8.0)
        while syncB1Pred.inFlightRequestCount > 0 && Date() < b1BarrierDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        var b1OfflineChanges: [Data] = []
        do {
            let offlineRt = try ArcaRuntimeHandle(snapshotBytes: b1BaseSnap, actorId: actorOffline)
            defer {
                do { try offlineRt.close() } catch {}
            }
            b1OfflineChanges.append(
                try offlineRt.insertText(textId: b1OldTextId, scalarIndex: 0, text: "Red ").outboundChangeBytes
            )
            b1OfflineChanges.append(
                try offlineRt.insertMention(textId: b1OldTextId, scalarIndex: 4, ref: "user:red", label: "Red").outboundChangeBytes
            )
            b1OfflineChanges.append(
                try offlineRt.insertText(textId: b1OldTextId, scalarIndex: 5, text: " Blue").outboundChangeBytes
            )
            b1OfflineChanges.append(
                try offlineRt.setMark(
                    textId: b1OldTextId,
                    startScalar: 0,
                    endScalar: 3,
                    key: "core.color",
                    value: .text("red"),
                    boundary: .fixed
                ).outboundChangeBytes
            )
            b1OfflineChanges.append(
                try offlineRt.setMark(
                    textId: b1OldTextId,
                    startScalar: 6,
                    endScalar: 10,
                    key: "core.color",
                    value: .text("blue"),
                    boundary: .fixed
                ).outboundChangeBytes
            )
            b1OfflineChanges.append(
                try offlineRt.createComment(
                    textId: b1OldTextId,
                    startScalar: 6,
                    endScalar: 10,
                    body: "Blue range only",
                    createdBy: "ada",
                    quotedContext: "Blue"
                ).outboundChangeBytes
            )
            b1OfflineChanges.append(
                try offlineRt.setMark(
                    textId: b1RootTextId,
                    startScalar: 0,
                    endScalar: 8,
                    key: "core.bold",
                    value: .bool(true),
                    boundary: .expanding
                ).outboundChangeBytes
            )
            b1OfflineChanges.append(
                try offlineRt.clearMark(
                    textId: b1RootTextId,
                    startScalar: 5,
                    endScalar: 8,
                    key: "core.bold",
                    boundary: .expanding
                ).outboundChangeBytes
            )
        }

        _ = try await syncB1Pred.sealDocument(successorDocumentId: b1SuccDoc, successorScopeId: scope1)
        let (b1Plan, b1PlanBytes) = try await syncB1Pred.planRejectedChangesReapplication(changes: b1OfflineChanges)

        let docB1SuccEmbedded = try await ArcaObservableDocument.open(
            documentId: b1SuccDoc,
            scopeId: scope1,
            actorId: actorSucc,
            primaryTextId: .zero
        )
        let syncB1SuccEmbedded = ArcaRelaySyncSession(sessionId: actorSucc, document: docB1SuccEmbedded)
        let thinB1Succ = ArcaThinClient(
            documentId: b1SuccDoc,
            scopeId: scope1
        )
        defer {
            syncB1SuccEmbedded.disconnect()
            Task { await thinB1Succ.disconnect() }
        }
        try await syncB1SuccEmbedded.connect(url: relay.url)
        let thinB1Snap = try await thinB1Succ.connect(url: relay.url)
        let b1ApplyActor = try XCTUnwrap(thinB1Snap.actorId)

        let b1SuccChildren = try await docB1SuccEmbedded.engine.readChildren(.scopeRoot)
        XCTAssertEqual(b1SuccChildren.count, 1)
        let b1SuccComp = try await docB1SuccEmbedded.engine.readComponent(b1SuccChildren[0])
        guard case .ownedText(let b1NewTextId) = b1SuccComp.fields.first(where: { $0.0 == "text" })?.1 else {
            return XCTFail("Expected owned text on seeded paragraph")
        }

        // Concurrent peer inserts "PEER" at 0 on b1NewTextId via embedded peer before plan execution!
        let docB1Peer = try await ArcaObservableDocument.open(
            documentId: b1SuccDoc,
            scopeId: scope1,
            actorId: actorPeerSucc,
            primaryTextId: .zero
        )
        let syncB1Peer = ArcaRelaySyncSession(sessionId: actorPeerSucc, document: docB1Peer)
        defer { syncB1Peer.disconnect() }
        try await syncB1Peer.connect(url: relay.url)
        _ = try await docB1Peer.insertText(textId: b1NewTextId, scalarIndex: 0, text: "PEER")
        await syncB1Peer.flushOutboundChanges()
        let b1PeerDeadline = Date().addingTimeInterval(5.0)
        while (try await docB1SuccEmbedded.engine.visibleText(textId: b1NewTextId)) != "PEER" && Date() < b1PeerDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        let b1PeerVisible = try await docB1SuccEmbedded.engine.visibleText(textId: b1NewTextId)
        XCTAssertEqual(b1PeerVisible, "PEER")

        // Snapshot before applying plan so we can also test Rust relay executeReapplyPlan parity!
        // Note: thinB1Succ's server-assigned actorId has 0 local commits so far!
        let b1EmbeddedClone = try ArcaRuntimeHandle(
            snapshotBytes: try await docB1SuccEmbedded.engine.snapshot().snapshotBlobBytes,
            actorId: b1ApplyActor
        )
        defer {
            do { try b1EmbeddedClone.close() } catch {}
        }

        let b1ThinOutcome = try await thinB1Succ.executeReapplyPlan(b1PlanBytes, undoable: false)
        let b1CloneOutcomes = try b1EmbeddedClone.applyReapplyPlan(b1Plan, undoable: false)
        XCTAssertEqual(b1CloneOutcomes.last?.stateHash, b1ThinOutcome.stateHash)

        let b1TextView = try b1EmbeddedClone.readText(b1NewTextId)
        XCTAssertEqual(b1TextView.visible, "Red \u{FFFC} BluePEER")
        XCTAssertEqual(
            b1TextView.marks,
            [
                ArcaMarkRangeView(key: "core.color", range: ArcaScalarRange(start: 0, end: 3), value: .text("red")),
                ArcaMarkRangeView(key: "core.color", range: ArcaScalarRange(start: 6, end: 10), value: .text("blue")),
            ]
        )
        let b1CommentIds = try b1EmbeddedClone.readCommentIds()
        XCTAssertEqual(b1CommentIds.count, 1)
        let b1CommentView = try b1EmbeddedClone.readComment(b1CommentIds[0])
        XCTAssertEqual(b1CommentView.range, ArcaScalarRange(start: 6, end: 10))
    }

    @MainActor
    func testMultiChunkReapplyPlanFailureIsAllOrNothing() async throws {
        let predDoc = try ArcaId(repeatingNonZero: 0xd1)
        let succDoc = try ArcaId(repeatingNonZero: 0xd2)
        let scope1 = try ArcaId(repeatingNonZero: 0xd3)
        let actorA = try ArcaId(repeatingNonZero: 0xd4)
        let actorPeer = try ArcaId(repeatingNonZero: 0xd5)

        let relay = try ArcaManagedRelayServer.startMultiRoom(maxRooms: 8)
        defer { relay.stop() }

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: succDoc,
            scopeId: scope1,
            actorId: actorA
        )
        let docPeer = try await ArcaObservableDocument.open(
            documentId: succDoc,
            scopeId: scope1,
            actorId: actorPeer,
            primaryTextId: .zero
        )
        let syncA = ArcaRelaySyncSession(sessionId: actorA, document: doc)
        let syncPeer = ArcaRelaySyncSession(sessionId: actorPeer, document: docPeer)
        defer {
            syncA.disconnect()
            syncPeer.disconnect()
        }
        try await syncA.connect(url: relay.url)
        try await syncPeer.connect(url: relay.url)

        _ = try await doc.insertText(scalarIndex: 0, text: "ok")
        await syncA.flushOutboundChanges()
        let syncDeadline = Date().addingTimeInterval(5.0)
        while (syncA.inFlightRequestCount > 0 || docPeer.stateHash != doc.stateHash) && Date() < syncDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docPeer.primaryVisibleText, "ok")
        let undoBefore = doc.localUndoStack
        XCTAssertFalse(undoBefore.isEmpty)

        let hashBefore = doc.stateHash
        let rootsBefore = try await doc.engine.readRootTexts()
        let outboundCountBefore = doc.outboundChanges.count

        var badSteps: [ArcaReapplyStep] = Array(repeating: .createRootText, count: 512)
        badSteps.append(
            .deleteText(
                text: .created(stepIndex: 0, slot: 0),
                span: ArcaReapplyTextSpan(start: .scalar(0), end: .scalar(10))
            )
        )
        let badPlan = ArcaSuccessorReapplyPlan(
            planFormatVersion: 1,
            predecessorDocumentId: predDoc,
            predecessorScopeId: scope1,
            predecessorStateHash: hashBefore,
            successorDocumentId: succDoc,
            successorScopeId: scope1,
            sourceChangeIds: [],
            steps: badSteps,
            skipped: []
        )

        do {
            _ = try await doc.applyReapplyPlan(badPlan, undoable: true)
            XCTFail("Expected InvalidRange on badPlan")
        } catch {
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "InvalidRange")
        }
        XCTAssertEqual(doc.stateHash, hashBefore)
        let afterHash = try await doc.engine.stateHash()
        XCTAssertEqual(afterHash, hashBefore)
        let afterRoots = try await doc.engine.readRootTexts()
        XCTAssertEqual(afterRoots, rootsBefore)
        XCTAssertEqual(doc.outboundChanges.count, outboundCountBefore)
        XCTAssertEqual(doc.localUndoStack, undoBefore)

        // Subsequent valid edit must replicate cleanly without sequence gaps / PendingDependencies!
        _ = try await doc.insertText(scalarIndex: 2, text: "!")
        await syncA.flushOutboundChanges()
        let postDeadline = Date().addingTimeInterval(5.0)
        while (syncA.inFlightRequestCount > 0 || docPeer.stateHash != doc.stateHash) && Date() < postDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docPeer.stateHash, doc.stateHash)
        XCTAssertEqual(docPeer.primaryVisibleText, "ok!")
    }

    @MainActor
    func testMultiChunkReapplyPlanAppliesIncrementalPatchesAndRelaySyncConnectResetsLineage() async throws {
        // 1. M2: 513-step plan on ArcaObservableDocument with step 0 = .createComment(...) and
        //    steps 1..512 = .createRootText must keep projectionResyncCount == 0 and populate commentRanges!
        let predDoc = try ArcaId(repeatingNonZero: 0xd1)
        let succDoc = try ArcaId(repeatingNonZero: 0xd2)
        let scopeId = try ArcaId(repeatingNonZero: 0xd3)
        let actorId = try ArcaId(repeatingNonZero: 0xd4)

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: succDoc,
            scopeId: scopeId,
            actorId: actorId
        )
        _ = try await doc.insertText(scalarIndex: 0, text: "Hello world")
        let rootId = doc.primaryTextId
        XCTAssertEqual(doc.projectionResyncCount, 0)

        var steps: [ArcaReapplyStep] = [
            .createComment(
                text: .concrete(rootId),
                span: ArcaReapplyTextSpan(start: .scalar(0), end: .scalar(5)),
                body: "Chunk 1 comment",
                createdBy: .text("alice"),
                quotedContext: "Hello"
            ),
        ]
        for _ in 1...512 {
            steps.append(.createRootText)
        }
        XCTAssertEqual(steps.count, 513)

        let plan = ArcaSuccessorReapplyPlan(
            planFormatVersion: 1,
            predecessorDocumentId: predDoc,
            predecessorScopeId: scopeId,
            predecessorStateHash: doc.stateHash,
            successorDocumentId: succDoc,
            successorScopeId: scopeId,
            sourceChangeIds: [],
            steps: steps,
            skipped: []
        )

        let outcomes = try await doc.applyReapplyPlan(plan, undoable: true)
        XCTAssertEqual(outcomes.count, 2)
        let commentId = try XCTUnwrap(outcomes[0].created.first(where: { $0.kind == .comment })?.id)
        XCTAssertEqual(doc.projectionResyncCount, 0)
        XCTAssertEqual(doc.commentRanges[commentId], ArcaScalarRange(start: 0, end: 5))
        XCTAssertEqual(doc.commentBodies[commentId], "Chunk 1 comment")

        // 2. M5: ArcaRelaySyncSession.connect(url:) resets stale lineage to nil!
        let relay1 = try ArcaManagedRelayServer.startMultiRoom(
            maxRooms: 8,
            extraArguments: ["--seal-policy", "anytime"]
        )
        defer { relay1.stop() }
        let relay2 = try ArcaManagedRelayServer.startMultiRoom(
            maxRooms: 8,
            extraArguments: ["--seal-policy", "anytime"]
        )
        defer { relay2.stop() }

        let predSessionDoc = try await ArcaObservableDocument.open(
            documentId: predDoc,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0xd5),
            primaryTextId: .zero
        )
        let syncPred = ArcaRelaySyncSession(
            sessionId: try ArcaId(repeatingNonZero: 0xd6),
            document: predSessionDoc
        )
        defer { syncPred.disconnect() }

        try await syncPred.connect(url: relay1.url)
        let sealedLineage = try await syncPred.sealDocument(
            successorDocumentId: succDoc,
            successorScopeId: scopeId
        )
        XCTAssertNotNil(sealedLineage.seal)
        XCTAssertNotNil(syncPred.lineage)

        // Connecting the same ArcaRelaySyncSession to a fresh unsealed room must clear stale lineage!
        try await syncPred.connect(url: relay2.url)
        XCTAssertNil(syncPred.lineage)
    }
    #endif

    // MARK: - RM6d Deliverable 2 & 3: Native ABI v1.1 Adoption & 6-Surface Goldens

    func testHandleLevelIdentityReadsOnHandleAndActorAndSnapshotRestore() async throws {
        let docId = try ArcaId(repeatingNonZero: 0x61)
        let scopeId = try ArcaId(repeatingNonZero: 0x62)
        let actorA = try ArcaId(repeatingNonZero: 0x63)
        let actorB = try ArcaId(repeatingNonZero: 0x64)

        let runtimeA = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorA)
        defer { try? runtimeA.close() }
        XCTAssertEqual(try runtimeA.readDocumentId(), docId)
        XCTAssertEqual(try runtimeA.readScopeId(), scopeId)
        XCTAssertEqual(try runtimeA.readActorId(), actorA)

        let textId = try createRootText(runtimeA).textId
        _ = try runtimeA.insertText(textId: textId, scalarIndex: 0, text: "Identity v1.1")
        let snap = try runtimeA.snapshot()

        // Snapshot restore reads documentId, scopeId, and actorId directly from C ABI handle!
        let restored = try ArcaRuntimeHandle(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: actorB
        )
        defer { try? restored.close() }
        XCTAssertEqual(restored.documentId, docId)
        XCTAssertEqual(restored.scopeId, scopeId)
        XCTAssertEqual(restored.actorId, actorB)
        XCTAssertEqual(try restored.readDocumentId(), docId)
        XCTAssertEqual(try restored.readScopeId(), scopeId)
        XCTAssertEqual(try restored.readActorId(), actorB)
        XCTAssertEqual(try restored.visibleText(textId: textId), "Identity v1.1")

        // ArcaDocumentActor async identity reads
        let actorHandle = try await ArcaDocumentActor(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: actorB
        )
        let actorDocId = try await actorHandle.readDocumentId()
        let actorScopeId = try await actorHandle.readScopeId()
        let actorActorId = try await actorHandle.readActorId()
        XCTAssertEqual(actorDocId, docId)
        XCTAssertEqual(actorScopeId, scopeId)
        XCTAssertEqual(actorActorId, actorB)
        try await actorHandle.close()
    }

    #if os(macOS)
    @MainActor
    func testBatchedApplyChangesContiguousArenaRollbackAndRelaySyncBatching() async throws {
        let docId = try ArcaId(repeatingNonZero: 0x65)
        let scopeId = try ArcaId(repeatingNonZero: 0x66)
        let actorA = try ArcaId(repeatingNonZero: 0x67)
        let actorB = try ArcaId(repeatingNonZero: 0x68)

        let rtA = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorA)
        let rtB = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorB)
        defer {
            try? rtA.close()
            try? rtB.close()
        }

        // Empty batch is a clean no-op
        let emptyApply = try rtB.applyChanges([])
        XCTAssertEqual(emptyApply.acceptedChanges, 0)
        XCTAssertEqual(emptyApply.pendingChanges, 0)
        XCTAssertEqual(emptyApply.patches, [])

        let (textId, c1) = try createRootText(rtA)
        let c2 = try rtA.insertText(textId: textId, scalarIndex: 0, text: "Hello")
        let c3 = try rtA.insertText(textId: textId, scalarIndex: 5, text: " arena!")

        // Atomic rollback when second element is malformed CBOR or empty Data()
        let beforeHash = try rtB.stateHash()
        XCTAssertThrowsError(try rtB.applyChanges([c1.outboundChangeBytes, Data([0xff])])) { error in
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "CodecError")
        }
        XCTAssertEqual(try rtB.stateHash(), beforeHash)
        XCTAssertEqual(try rtB.readRootTexts(), [])

        XCTAssertThrowsError(try rtB.applyChanges([c1.outboundChangeBytes, Data()])) { error in
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "CodecError")
        }
        XCTAssertEqual(try rtB.stateHash(), beforeHash)

        // Out-of-order batch [c3, c2, c1] converges in ONE contiguous-arena applyChanges call!
        let batchOutcome = try rtB.applyChanges([
            c3.outboundChangeBytes,
            c2.outboundChangeBytes,
            c1.outboundChangeBytes,
        ])
        XCTAssertEqual(batchOutcome.acceptedChanges, 3)
        XCTAssertEqual(batchOutcome.pendingChanges, 0)
        XCTAssertEqual(batchOutcome.stateHash, try rtA.stateHash())
        XCTAssertEqual(try rtB.visibleText(textId: textId), "Hello arena!")

        // ArcaDocumentActor async applyChanges
        let docActor = try await ArcaDocumentActor(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x69)
        )
        let actorApply = try await docActor.applyChanges([
            c3.outboundChangeBytes,
            c2.outboundChangeBytes,
            c1.outboundChangeBytes,
        ])
        XCTAssertEqual(actorApply.acceptedChanges, 3)
        let actorVisible = try await docActor.visibleText(textId: textId)
        XCTAssertEqual(actorVisible, "Hello arena!")
        try await docActor.close()

        // ArcaRelaySyncSession batches multi-change ChangeBatch and CatchUpBatch through applyChanges
        // (incrementing patchSequence ONCE per multi-change frame rather than N times)!
        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let obsSender = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x6a)
        )
        let senderTextId = obsSender.primaryTextId
        _ = try await obsSender.insertText(scalarIndex: 0, text: "Batch")
        _ = try await obsSender.insertText(scalarIndex: 5, text: "Sync")
        XCTAssertEqual(obsSender.outboundChanges.count, 3)

        let obsLivePeer = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x6b),
            primaryTextId: .zero
        )
        let syncSender = ArcaRelaySyncSession(
            sessionId: try ArcaId(repeatingNonZero: 0x6c),
            document: obsSender
        )
        let syncLivePeer = ArcaRelaySyncSession(
            sessionId: try ArcaId(repeatingNonZero: 0x6d),
            document: obsLivePeer
        )
        defer {
            syncSender.disconnect()
            syncLivePeer.disconnect()
        }

        try await syncLivePeer.connect(url: relay.url)
        let seqBeforeLive = obsLivePeer.patchSequence
        try await syncSender.connect(url: relay.url)
        await syncSender.flushOutboundChanges()

        let liveDeadline = Date().addingTimeInterval(5.0)
        while obsLivePeer.stateHash != obsSender.stateHash && Date() < liveDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(obsLivePeer.stateHash, obsSender.stateHash)
        let obsLiveVisible = try await obsLivePeer.engine.visibleText(textId: senderTextId)
        XCTAssertEqual(obsLiveVisible, "BatchSync")
        // All 3 outbound changes were sent in one ChangeBatch and applied in 1 batched call!
        XCTAssertEqual(obsLivePeer.patchSequence - seqBeforeLive, 1)

        // Late-joining peer receives all 3 changes in one CatchUpBatch -> 1 batched apply!
        let obsCatchUpPeer = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x6e),
            primaryTextId: .zero
        )
        let syncCatchUp = ArcaRelaySyncSession(
            sessionId: try ArcaId(repeatingNonZero: 0x6f),
            document: obsCatchUpPeer
        )
        defer { syncCatchUp.disconnect() }
        let seqBeforeCatchUp = obsCatchUpPeer.patchSequence
        try await syncCatchUp.connect(url: relay.url)
        let catchUpDeadline = Date().addingTimeInterval(5.0)
        while obsCatchUpPeer.stateHash != obsSender.stateHash && Date() < catchUpDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(obsCatchUpPeer.stateHash, obsSender.stateHash)
        let obsCatchUpVisible = try await obsCatchUpPeer.engine.visibleText(textId: senderTextId)
        XCTAssertEqual(obsCatchUpVisible, "BatchSync")
        XCTAssertEqual(obsCatchUpPeer.patchSequence - seqBeforeCatchUp, 1)
    }
    #endif

    func testR0ProjectionCursorPatchBatchCodecValidationAndResyncRecovery() async throws {
        let docId = try ArcaId(repeatingNonZero: 0x71)
        let scopeId = try ArcaId(repeatingNonZero: 0x72)
        let actorA = try ArcaId(repeatingNonZero: 0x73)
        let actorB = try ArcaId(repeatingNonZero: 0x74)

        let rtA = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorA)
        let rtB = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorB)
        defer {
            try? rtA.close()
            try? rtB.close()
        }

        let cursorA0 = try rtA.projectionCursor()
        let cursorB0 = try rtB.projectionCursor()
        XCTAssertNotEqual(cursorA0.instanceId, .zero)
        XCTAssertNotEqual(cursorB0.instanceId, .zero)
        XCTAssertNotEqual(cursorA0.instanceId, cursorB0.instanceId)
        XCTAssertEqual(cursorA0.revision, 0)
        XCTAssertEqual(cursorB0.revision, 0)

        // 1. Normal progression 0 -> 1 -> 2 via transactProjectedHostCommand
        let createRootCmd = try ArcaHostCommandCodec.encodeStep(.createRootText)
        let proj1 = try rtA.transactProjectedHostCommand(
            expectedCursor: cursorA0,
            undoable: true,
            command: createRootCmd
        )
        XCTAssertEqual(proj1.patchBatch.batchVersion, 1)
        XCTAssertEqual(proj1.patchBatch.patchFormatVersion, 1)
        XCTAssertEqual(proj1.patchBatch.instanceId, cursorA0.instanceId)
        XCTAssertEqual(proj1.patchBatch.baseRevision, 0)
        XCTAssertEqual(proj1.patchBatch.revision, 1)
        XCTAssertEqual(try decodeProjectionPatchBatch(proj1.patchBatchCbor), proj1.patchBatch)

        let val1 = try ArcaRuntimeHandle.validatePatchBatch(
            currentCursor: cursorA0,
            patchBatchCbor: proj1.patchBatchCbor
        )
        XCTAssertEqual(val1.disposition, .apply)
        XCTAssertEqual(
            val1.nextCursor,
            ArcaProjectionCursorInfo(instanceId: cursorA0.instanceId, revision: 1)
        )

        let rootTextId = try XCTUnwrap(proj1.commit.created.first(where: { $0.kind == .rootText })?.id)
        let insertCmd = try ArcaHostCommandCodec.encodeStep(
            .insertText(textId: rootTextId, scalarIndex: 0, text: "Projected R0")
        )
        let proj2 = try rtA.transactProjectedHostCommand(
            expectedCursor: val1.nextCursor,
            undoable: true,
            command: insertCmd
        )
        XCTAssertEqual(proj2.patchBatch.baseRevision, 1)
        XCTAssertEqual(proj2.patchBatch.revision, 2)
        XCTAssertFalse(proj2.patchBatch.patches.isEmpty)

        let val2 = try ArcaRuntimeHandle.validatePatchBatch(
            currentCursor: val1.nextCursor,
            patchBatchCbor: proj2.patchBatchCbor
        )
        XCTAssertEqual(val2.disposition, .apply)
        XCTAssertEqual(val2.nextCursor.revision, 2)

        // 2. Duplicate / older batch tolerance -> .ignoredOld without cursor regression
        let dupVal = try ArcaRuntimeHandle.validatePatchBatch(
            currentCursor: val2.nextCursor,
            patchBatchCbor: proj1.patchBatchCbor
        )
        XCTAssertEqual(dupVal.disposition, .ignoredOld)
        XCTAssertEqual(dupVal.nextCursor, val2.nextCursor)

        // 3. Stale cursor & wrong instance on transactProjectedHostCommand
        XCTAssertThrowsError(
            try rtA.transactProjectedHostCommand(
                expectedCursor: cursorA0,
                undoable: true,
                command: createRootCmd
            )
        ) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.status, ARCA_STATUS_REVISION_MISMATCH)
            XCTAssertEqual(detail?.subcode, ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION)
        }

        XCTAssertThrowsError(
            try rtA.transactProjectedHostCommand(
                expectedCursor: ArcaProjectionCursorInfo(instanceId: cursorB0.instanceId, revision: 2),
                undoable: true,
                command: createRootCmd
            )
        ) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.status, ARCA_STATUS_REVISION_MISMATCH)
            XCTAssertEqual(detail?.subcode, ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH)
        }

        // 4. applyChangesProjected: pending change keeps revision == baseRevision with pending diagnostic,
        //    then applying missing dependency advances revision 0 -> 1!
        let pendingProj = try rtB.applyChangesProjected([proj2.commit.outboundChangeBytes])
        XCTAssertEqual(pendingProj.apply.acceptedChanges, 0)
        XCTAssertEqual(pendingProj.apply.pendingChanges, 1)
        XCTAssertEqual(pendingProj.patchBatch.baseRevision, 0)
        XCTAssertEqual(pendingProj.patchBatch.revision, 0)
        XCTAssertTrue(pendingProj.patchBatch.patches.isEmpty)
        XCTAssertEqual(pendingProj.patchBatch.diagnostics, [.pendingDependencies(count: 1)])

        let resolvedProj = try rtB.applyChangesProjected([proj1.commit.outboundChangeBytes])
        XCTAssertEqual(resolvedProj.apply.acceptedChanges, 2)
        XCTAssertEqual(resolvedProj.apply.pendingChanges, 0)
        XCTAssertEqual(resolvedProj.patchBatch.baseRevision, 0)
        XCTAssertEqual(resolvedProj.patchBatch.revision, 1)
        XCTAssertEqual(resolvedProj.patchBatch.diagnostics, [])

        // 5. validatePatchBatch ResyncRequired subcodes 3..=6 & full projectionSnapshot() resync recovery!
        // Subcode 3: different instance
        XCTAssertThrowsError(
            try ArcaRuntimeHandle.validatePatchBatch(
                currentCursor: cursorB0,
                patchBatchCbor: proj1.patchBatchCbor
            )
        ) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.status, ARCA_STATUS_REVISION_MISMATCH)
            XCTAssertEqual(detail?.subcode, ARCA_SUBCODE_REVISION_RESYNC_DIFFERENT_INSTANCE)
        }

        // Subcode 6: sequence gap (currentCursor at rev 0 receiving batch base=1, rev=2)
        XCTAssertThrowsError(
            try ArcaRuntimeHandle.validatePatchBatch(
                currentCursor: cursorA0,
                patchBatchCbor: proj2.patchBatchCbor
            )
        ) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.status, ARCA_STATUS_REVISION_MISMATCH)
            XCTAssertEqual(detail?.subcode, ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH)
        }

        // Subcode 4: unsupported patch format version (2)
        let badPatchVerCbor = ArcaCborCodec.encodeValue(
            .array([
                .uint(1),
                .uint(2),
                .bytes(cursorA0.instanceId.data),
                .uint(0),
                .uint(0),
                .array([]),
                .array([]),
            ])
        )
        XCTAssertThrowsError(
            try ArcaRuntimeHandle.validatePatchBatch(
                currentCursor: cursorA0,
                patchBatchCbor: badPatchVerCbor
            )
        ) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.status, ARCA_STATUS_REVISION_MISMATCH)
            XCTAssertEqual(detail?.subcode, ARCA_SUBCODE_REVISION_RESYNC_UNSUPPORTED_VERSION)
        }
        XCTAssertThrowsError(try decodeProjectionPatchBatch(badPatchVerCbor))

        // Subcode 5: invalid patch batch progression (base=0, rev=2 jumps by 2) & malformed structural CBOR
        let invalidProgressionBatchCbor = ArcaCborCodec.encodeValue(
            .array([
                .uint(1),
                .uint(1),
                .bytes(cursorA0.instanceId.data),
                .uint(0),
                .uint(2),
                .array([]),
                .array([]),
            ])
        )
        XCTAssertThrowsError(
            try ArcaRuntimeHandle.validatePatchBatch(
                currentCursor: cursorA0,
                patchBatchCbor: invalidProgressionBatchCbor
            )
        ) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.status, ARCA_STATUS_REVISION_MISMATCH)
            XCTAssertEqual(detail?.subcode, ARCA_SUBCODE_REVISION_RESYNC_INVALID_BATCH)
        }
        XCTAssertThrowsError(try decodeProjectionPatchBatch(invalidProgressionBatchCbor))

        XCTAssertThrowsError(
            try ArcaRuntimeHandle.validatePatchBatch(
                currentCursor: cursorA0,
                patchBatchCbor: Data([0x82, 0x01, 0x01])
            )
        ) { error in
            let detail = Self.abiErrorDetail(error)
            XCTAssertEqual(detail?.status, ARCA_STATUS_STRUCTURAL_ERROR)
        }

        // Full resync recovery via projectionSnapshot(): restores synced cursor at revision 2!
        let resync = try rtA.projectionSnapshot()
        XCTAssertEqual(resync.cursor, ArcaProjectionCursorInfo(instanceId: cursorA0.instanceId, revision: 2))
        XCTAssertEqual(resync.snapshot.kernelStateHash, try rtA.stateHash())
        let proj3 = try rtA.transactProjectedHostCommand(
            expectedCursor: resync.cursor,
            undoable: true,
            command: try ArcaHostCommandCodec.encodeStep(
                .insertText(textId: rootTextId, scalarIndex: 12, text: "!")
            )
        )
        XCTAssertEqual(proj3.patchBatch.baseRevision, 2)
        XCTAssertEqual(proj3.patchBatch.revision, 3)
        XCTAssertEqual(try rtA.visibleText(textId: rootTextId), "Projected R0!")

        // Diagnostic grammar checks on decodeProjectionPatchBatch (actorFork & quarantined)
        let hash1 = try ArcaStateHash(data: Data(repeating: 0x11, count: 32))
        let hash2 = try ArcaStateHash(data: Data(repeating: 0x22, count: 32))
        let diagBatchCbor = ArcaCborCodec.encodeValue(
            .array([
                .uint(1),
                .uint(1),
                .bytes(cursorA0.instanceId.data),
                .uint(3),
                .uint(3),
                .array([]),
                .array([
                    .array([.uint(0), .uint(2)]),
                    .array([.uint(1), .bytes(actorA.data), .bytes(hash1.data), .bytes(hash2.data)]),
                    .array([.uint(2), .array([.bytes(hash1.data), .bytes(hash2.data)])]),
                ]),
            ])
        )
        let decodedDiagBatch = try decodeProjectionPatchBatch(diagBatchCbor)
        XCTAssertEqual(
            decodedDiagBatch.diagnostics,
            [
                .pendingDependencies(count: 2),
                .actorFork(actorId: actorA, canonical: hash1, quarantined: hash2),
                .quarantined(changes: [hash1, hash2]),
            ]
        )
        // Identical canonical & quarantined in actorFork must fail closed
        let badForkDiagCbor = ArcaCborCodec.encodeValue(
            .array([
                .uint(1),
                .uint(1),
                .bytes(cursorA0.instanceId.data),
                .uint(3),
                .uint(3),
                .array([]),
                .array([
                    .array([.uint(1), .bytes(actorA.data), .bytes(hash1.data), .bytes(hash1.data)]),
                ]),
            ])
        )
        XCTAssertThrowsError(try decodeProjectionPatchBatch(badForkDiagCbor))

        // ArcaDocumentActor async R0 projection surface
        let docActor = try await ArcaDocumentActor(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x75)
        )
        let ac0 = try await docActor.projectionCursor()
        XCTAssertEqual(ac0.revision, 0)
        let acCommit = try await docActor.transactProjectedHostCommand(
            expectedCursor: ac0,
            undoable: true,
            command: createRootCmd
        )
        XCTAssertEqual(acCommit.patchBatch.revision, 1)
        let acSnap = try await docActor.projectionSnapshot()
        XCTAssertEqual(acSnap.cursor.revision, 1)
        let acApply = try await docActor.applyChangesProjected([proj1.commit.outboundChangeBytes])
        XCTAssertEqual(acApply.apply.acceptedChanges, 1)
        try await docActor.close()
    }

    func testDecodeProjectionPatchBatchDirectValueDecodeMatchesPatchListV1AndRejectsInvalidPatches() throws {
        let instanceId = try ArcaId(repeatingNonZero: 0x31)
        let textId = try ArcaId(repeatingNonZero: 0x32)
        let commentId = try ArcaId(repeatingNonZero: 0x33)
        let compId = try ArcaId(repeatingNonZero: 0x34)
        let parentId = try ArcaId(repeatingNonZero: 0x35)
        let defHash = Data(repeating: 0x44, count: 32)

        let patchValues: [ArcaCborCodec.Value] = [
            // 0: TextInserted
            .array([.uint(0), .array([.bytes(textId.data), .uint(0), .uint(5), .text("hello")])]),
            // 1: TextDeleted
            .array([.uint(1), .array([.bytes(textId.data), .uint(1), .uint(2)])]),
            // 2: MarksChanged
            .array([.uint(2), .array([.bytes(textId.data), .uint(0), .uint(3)])]),
            // 3: CommentChanged
            .array([.uint(3), .array([.bytes(commentId.data)])]),
            // 4: InlineChanged
            .array([.uint(4), .array([.bytes(textId.data), .uint(2), .uint(1)])]),
            // 5: ComponentInserted (scopeRoot + slot)
            .array([.uint(5), .array([.bytes(compId.data), .array([.uint(0)]), .uint(0)])]),
            .array([.uint(5), .array([.bytes(compId.data), .array([.uint(1), .bytes(parentId.data), .text("body")]), .uint(2)])]),
            // 6: ComponentRemoved (detached with target/index + tombstoned with nil/nil)
            .array([.uint(6), .array([.bytes(compId.data), .array([.uint(0)]), .uint(1), .uint(1)])]),
            .array([.uint(6), .array([.bytes(compId.data), .null, .null, .uint(2)])]),
            // 7: ComponentMoved
            .array([.uint(7), .array([
                .bytes(compId.data),
                .array([.uint(0)]),
                .uint(0),
                .array([.uint(1), .bytes(parentId.data), .text("items")]),
                .uint(3),
            ])]),
            // 8: ComponentChanged
            .array([.uint(8), .array([
                .bytes(compId.data),
                .array([
                    .array([.text("title"), .null]),
                    .array([.text("attrs"), .text("align")]),
                ]),
            ])]),
            // 9: DerivedChanged
            .array([.uint(9), .array([.bytes(compId.data)])]),
            // 11: RegistryChanged
            .array([.uint(11), .array([.array([.bytes(defHash)])])]),
            // 10 & 99: Unrecognized (identifier target + document target)
            .array([.uint(10), .array([.bytes(compId.data), .text("future")])]),
            .array([.uint(99), .array([.uint(7)])]),
        ]

        let patchListValue: ArcaCborCodec.Value = .array(patchValues)
        let expectedPatches = try ArcaCborCodec.decodePatchListV1(ArcaCborCodec.encodeValue(patchListValue))
        XCTAssertEqual(expectedPatches.count, patchValues.count)

        let batchCbor = ArcaCborCodec.encodeValue(
            .array([
                .uint(1),
                .uint(1),
                .bytes(instanceId.data),
                .uint(4),
                .uint(5),
                patchListValue,
                .array([]),
            ])
        )
        let decodedBatch = try decodeProjectionPatchBatch(batchCbor)
        XCTAssertEqual(decodedBatch.patches, expectedPatches)
        XCTAssertEqual(decodedBatch.baseRevision, 4)
        XCTAssertEqual(decodedBatch.revision, 5)

        // Invalid patch payloads must be rejected with identical validation checks.
        let invalidPatchArrays: [(String, ArcaCborCodec.Value)] = [
            ("non-array patches", .uint(0)),
            ("malformed patch tuple arity", .array([.array([.uint(0)])])),
            ("ComponentRemoved mismatched nil target/index", .array([
                .array([.uint(6), .array([.bytes(compId.data), .null, .uint(0), .uint(1)])]),
            ])),
            ("ComponentRemoved invalid new-state", .array([
                .array([.uint(6), .array([.bytes(compId.data), .null, .null, .uint(3)])]),
            ])),
            ("ComponentChanged empty field paths", .array([
                .array([.uint(8), .array([.bytes(compId.data), .array([])])]),
            ])),
            ("ComponentChanged overlong field name", .array([
                .array([.uint(8), .array([.bytes(compId.data), .array([.array([.text(String(repeating: "x", count: 65)), .null])])])]),
            ])),
            ("ComponentInserted empty slot name", .array([
                .array([.uint(5), .array([.bytes(compId.data), .array([.uint(1), .bytes(parentId.data), .text("")]), .uint(0)])]),
            ])),
            ("ComponentInserted index u32 overflow", .array([
                .array([.uint(5), .array([.bytes(compId.data), .array([.uint(0)]), .uint(UInt64(UInt32.max) + 1)])]),
            ])),
            ("RegistryChanged wrong hash length", .array([
                .array([.uint(11), .array([.array([.bytes(Data(repeating: 0x11, count: 16))])])]),
            ])),
        ]
        for (label, badPatches) in invalidPatchArrays {
            let badBatchCbor = ArcaCborCodec.encodeValue(
                .array([
                    .uint(1),
                    .uint(1),
                    .bytes(instanceId.data),
                    .uint(4),
                    .uint(5),
                    badPatches,
                    .array([]),
                ])
            )
            XCTAssertThrowsError(try decodeProjectionPatchBatch(badBatchCbor), label)
        }
    }

    @MainActor
    func testEmbeddedReadQueries7And8AndObservableDocumentRootChildren() async throws {
        let docId = try ArcaId(repeatingNonZero: 0x81)
        let scopeId = try ArcaId(repeatingNonZero: 0x82)
        let actorId = try ArcaId(repeatingNonZero: 0x83)

        let obsDoc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorId,
            primaryTextId: .zero
        )
        XCTAssertEqual(obsDoc.rootChildren, [])
        let baseReg = try await obsDoc.engine.effectiveRegistry()
        XCTAssertEqual(baseReg.count, 24)

        // Create dataset + table-view, attach paragraph + table-view at root
        let p1Commit = try await obsDoc.transact(commands: [.createParagraph(blockIndex: 0)])
        let p1CompId = try XCTUnwrap(
            p1Commit.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id
        )
        XCTAssertEqual(obsDoc.rootChildren, [p1CompId])
        let engineRootChildren = try await obsDoc.engine.rootChildren()
        XCTAssertEqual(engineRootChildren, [p1CompId])

        let dsCommit = try await obsDoc.transact(
            commands: [.createDataset(fields: [ArcaDatasetFieldSpec(fieldId: "col", fieldType: .text)])]
        )
        let datasetId = try XCTUnwrap(
            dsCommit.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id
        )
        let tvCommit = try await obsDoc.transact(commands: [.createTableView(datasetId: datasetId)])
        let tableViewId = try XCTUnwrap(
            tvCommit.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id
        )

        let resolvedOpt = try await obsDoc.engine.resolveReference(componentId: tableViewId, field: "source")
        let resolved = try XCTUnwrap(resolvedOpt)
        XCTAssertEqual(
            resolved,
            ArcaReferenceResolutionView(
                state: .resolved,
                targetScopeId: scopeId,
                targetComponentId: datasetId
            )
        )
        do {
            _ = try await obsDoc.engine.resolveReference(componentId: tableViewId, field: "missing")
            XCTFail("Expected InvalidRange for missing field")
        } catch {
            XCTAssertEqual(Self.abiErrorDetail(error)?.codeName, "InvalidRange")
        }

        // Attach non-text-block component (table-view) at root -> rootChildren includes BOTH p1CompId and tableViewId,
        // while textBlockOrder contains only p1CompId!
        _ = try await obsDoc.transactHostStep(
            .place(
                kind: .attach,
                componentId: tableViewId,
                target: .scopeRoot,
                before: .component(p1CompId),
                after: .end
            )
        )
        XCTAssertEqual(obsDoc.rootChildren, [p1CompId, tableViewId])
        XCTAssertEqual(obsDoc.textBlockOrder, [p1CompId])

        // Move tableViewId before p1CompId -> rootChildren updates immediately via placement patch!
        _ = try await obsDoc.transactHostStep(
            .place(
                kind: .move,
                componentId: tableViewId,
                target: .scopeRoot,
                before: .start,
                after: .component(p1CompId)
            )
        )
        XCTAssertEqual(obsDoc.rootChildren, [tableViewId, p1CompId])

        // Detach tableViewId -> rootChildren updates to [p1CompId]
        _ = try await obsDoc.transactHostStep(.detachComponent(componentId: tableViewId))
        XCTAssertEqual(obsDoc.rootChildren, [p1CompId])

        // Tombstone dataset -> resolveReference reports .tombstoned
        _ = try await obsDoc.transactHostStep(.tombstoneComponent(componentId: datasetId))
        let tombRefOpt = try await obsDoc.engine.resolveReference(componentId: tableViewId, field: "source")
        let tombRef = try XCTUnwrap(tombRefOpt)
        XCTAssertEqual(tombRef.state, ArcaReferenceResolutionState.tombstoned)

        // Append custom definition with optional reference -> effectiveRegistry() reports 25 entries,
        // and unset optional reference returns nil!
        let customManifest: ArcaMarkValue = .map([
            ("manifest_format", .int(1)),
            ("type_id", .text("custom.callout")),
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
        _ = try await obsDoc.transactHostStep(.appendRegistryDefinitions(definitions: [customManifest]))
        let updatedReg = try await obsDoc.engine.effectiveRegistry()
        XCTAssertEqual(updatedReg.count, 25)
        let calloutEntry = try XCTUnwrap(
            updatedReg.first(where: { $0.typeId == "custom.callout" && $0.schemaVersion == 1 })
        )
        let calloutPinned = ArcaPinnedDefinitionKey(
            typeId: calloutEntry.typeId,
            schemaVersion: UInt32(calloutEntry.schemaVersion),
            definitionHash: try ArcaStateHash(data: calloutEntry.definitionHash)
        )
        let calloutCommit = try await obsDoc.transactHostStep(
            .createComponent(definition: calloutPinned, initialFields: [], references: [])
        )
        let calloutId = try XCTUnwrap(
            calloutCommit.created.first(where: { $0.kind == ArcaCreatedKind.component })?.id
        )
        let optRefResolved = try await obsDoc.engine.resolveReference(componentId: calloutId, field: "opt_ref")
        XCTAssertNil(optRefResolved)

        // Snapshot restore into fresh ArcaObservableDocument & ArcaDocumentActor preserves rootChildren & reads
        let snap = try await obsDoc.engine.snapshot()
        let restoredObs = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: try ArcaId(repeatingNonZero: 0x84),
            primaryTextId: .zero
        )
        XCTAssertEqual(restoredObs.rootChildren, [p1CompId])

        let docActor = try await ArcaDocumentActor(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: try ArcaId(repeatingNonZero: 0x85)
        )
        let actorRoots = try await docActor.rootChildren()
        let actorReg = try await docActor.effectiveRegistry()
        let actorRef = try await docActor.resolveReference(componentId: tableViewId, field: "source")
        XCTAssertEqual(actorRoots, [p1CompId])
        XCTAssertEqual(actorReg.count, 25)
        XCTAssertEqual(actorRef?.state, ArcaReferenceResolutionState.tombstoned)
        try await docActor.close()
    }

    func testBlockKernelV4GoldensVerifiesAll54ItemsAcrossSwiftConnector() throws {
        let root = try Self.loadJSONObject("tests/conformance/vectors/block-kernel-v4-goldens.json")
        let cases = try XCTUnwrap(root["cases"] as? [[String: Any]])
        let rejections = try XCTUnwrap(root["rejections"] as? [[String: Any]])
        let changes = try XCTUnwrap(root["changes"] as? [[String: Any]])
        let frames = try XCTUnwrap(root["frames"] as? [[String: Any]])
        XCTAssertEqual(cases.count, 16)
        XCTAssertEqual(rejections.count, 22)
        XCTAssertEqual(changes.count, 7)
        XCTAssertEqual(frames.count, 9)
        XCTAssertEqual(cases.count + rejections.count + changes.count + frames.count, 54)

        func scalarToUtf16Offsets(_ text: String) -> [Int] {
            var offsets = [0]
            offsets.reserveCapacity(text.unicodeScalars.count + 1)
            var utf16 = 0
            for scalar in text.unicodeScalars {
                utf16 += scalar.utf16.count
                offsets.append(utf16)
            }
            return offsets
        }

        func cborValueToGoldenJSON(_ val: ArcaCborCodec.Value) throws -> Any {
            switch val {
            case .bool(let b):
                return ["bool": b] as NSDictionary
            case .uint(let u):
                return ["int": NSNumber(value: u)] as NSDictionary
            case .negInt(let n):
                return ["int": NSNumber(value: n)] as NSDictionary
            case .bigNegInt:
                throw ArcaError.conformanceFailure("Unexpected bigNegInt in mark value")
            case .text(let s):
                return ["text": s] as NSDictionary
            case .bytes(let d):
                return ["bytes": d.map { String(format: "%02x", $0) }.joined()] as NSDictionary
            case .array(let items):
                return ["array": try items.map(cborValueToGoldenJSON)] as NSDictionary
            case .map(let entries):
                var mapped: [String: Any] = [:]
                for (k, v) in entries {
                    guard case .text(let key) = k else {
                        throw ArcaError.conformanceFailure("Expected text key in mark value map")
                    }
                    mapped[key] = try cborValueToGoldenJSON(v)
                }
                return ["map": mapped] as NSDictionary
            case .null:
                return "null"
            }
        }

        func markValueToGoldenJSON(_ val: ArcaMarkValue) throws -> Any {
            let cbor = try ArcaCborCodec.decodeRoot(ArcaCborCodec.encodeMarkValue(val))
            return try cborValueToGoldenJSON(cbor)
        }

        let actorRestore = try ArcaId(repeatingNonZero: 0x79)

        // 1. All 16 canonical snapshot cases
        for entry in cases {
            let id = try XCTUnwrap(entry["id"] as? String)
            let blobHex = try XCTUnwrap(entry["snapshot_blob_hex"] as? String)
            let blobHashHex = try XCTUnwrap(entry["snapshot_blob_hash"] as? String)
            let canonicalHex = try XCTUnwrap(entry["canonical_state_hex"] as? String)
            let stateHashHex = try XCTUnwrap(entry["kernel_state_hash"] as? String)
            let regHashHex = try XCTUnwrap(entry["registry_hash"] as? String)
            let regHex = try XCTUnwrap(entry["registry_hex"] as? String)
            let textProjs = try XCTUnwrap(entry["text_projections"] as? [[String: Any]])

            let blobBytes = try Self.hexData(blobHex)
            let canonicalBytes = try Self.hexData(canonicalHex)
            let regStateRoot = try ArcaCborCodec.decodeRoot(try Self.hexData(regHex))
            guard case .array(let regArr) = regStateRoot,
                  regArr.count == 3,
                  case .array(let carriedEntries) = regArr[1] else {
                XCTFail("Invalid registry_hex in case \(id)")
                continue
            }

            let rt = try ArcaRuntimeHandle(snapshotBytes: blobBytes, actorId: actorRestore)
            defer { try? rt.close() }

            XCTAssertEqual(try rt.stateHash().hex, stateHashHex, "case \(id) stateHash")
            XCTAssertEqual(try rt.officialRegistrySha256().hex, regHashHex, "case \(id) officialRegistry")

            let snap = try rt.snapshot()
            XCTAssertEqual(snap.snapshotBlobBytes, blobBytes, "case \(id) blobBytes")
            XCTAssertEqual(snap.snapshotBlobHash.hex, blobHashHex, "case \(id) blobHash")
            XCTAssertEqual(snap.canonicalStateBytes, canonicalBytes, "case \(id) canonicalState")
            XCTAssertEqual(snap.kernelStateHash.hex, stateHashHex, "case \(id) kernelHash")

            let eff = try rt.effectiveRegistry()
            XCTAssertEqual(eff.count, 24 + carriedEntries.count, "case \(id) effectiveRegistry count")
            for carriedItem in carriedEntries {
                guard case .array(let pair) = carriedItem,
                      pair.count >= 2,
                      case .bytes(let expectedHash) = pair[0] else {
                    XCTFail("Malformed carried registry entry in \(id)")
                    continue
                }
                let expectedManifest = ArcaCborCodec.encodeValue(pair[1])
                let match = try XCTUnwrap(
                    eff.first(where: { $0.definitionHash == expectedHash }),
                    "case \(id) missing carried definition"
                )
                XCTAssertEqual(match.manifestData, expectedManifest, "case \(id) carried manifest")
            }

            _ = try rt.rootChildren()

            for proj in textProjs {
                let textIdHex = try XCTUnwrap(proj["text_id"] as? String)
                let expectedVisible = try XCTUnwrap(proj["visible_text"] as? String)
                let expectedMarksObj = try XCTUnwrap(proj["marks"] as? [String: [[Any]]])
                let expectedInlinesArr = try XCTUnwrap(proj["inline_atoms"] as? [[String: Any]])

                let textId = try ArcaId(hex: textIdHex)
                let tv = try rt.readText(textId)
                XCTAssertEqual(tv.visible, expectedVisible, "case \(id) visibleText")

                let offsets = scalarToUtf16Offsets(tv.visible)
                var actualMarks: [String: [NSArray]] = [:]
                for m in tv.marks {
                    let utf16Start = offsets[Int(m.range.start)]
                    let utf16End = offsets[Int(m.range.end)]
                    let valObj = try markValueToGoldenJSON(m.value)
                    actualMarks[m.key, default: []].append([utf16Start, utf16End, valObj] as NSArray)
                }
                var filteredExpectedMarks: [String: [NSArray]] = [:]
                for (k, ranges) in expectedMarksObj where !ranges.isEmpty {
                    filteredExpectedMarks[k] = ranges.map { $0 as NSArray }
                }
                XCTAssertEqual(
                    actualMarks as NSDictionary,
                    filteredExpectedMarks as NSDictionary,
                    "case \(id) marks"
                )

                let actualInlines = tv.inlines.map { inl in
                    "\(offsets[Int(inl.index)]):\(inl.kind)"
                }
                let expectedInlines = expectedInlinesArr
                    .compactMap { atom -> (Int, String)? in
                        guard let idx = atom["visible_utf16_index"] as? Int,
                              let kind = atom["kind"] as? String else {
                            return nil
                        }
                        return (idx, kind)
                    }
                    .sorted { $0.0 < $1.0 }
                    .map { "\($0.0):\($0.1)" }
                XCTAssertEqual(actualInlines, expectedInlines, "case \(id) inlines")
            }
        }

        // 2. All 22 invalid v4 snapshot rejections
        for rej in rejections {
            let id = try XCTUnwrap(rej["id"] as? String)
            let expectedError = try XCTUnwrap(rej["error"] as? String)
            let blobHex = try XCTUnwrap(rej["snapshot_blob_hex"] as? String)
            let blobBytes = try Self.hexData(blobHex)
            XCTAssertThrowsError(
                try ArcaRuntimeHandle(snapshotBytes: blobBytes, actorId: actorRestore),
                "rejection \(id) must fail closed"
            ) { error in
                guard let detail = Self.abiErrorDetail(error) else {
                    XCTFail("rejection \(id) expected ArcaError.abiError, got \(error)")
                    return
                }
                switch expectedError {
                case "InvalidComponentPlacement":
                    XCTAssertEqual(detail.status, ARCA_STATUS_INVALID_COMPONENT_PLACEMENT, "rejection \(id) status")
                    XCTAssertEqual(detail.subcode, ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT, "rejection \(id) subcode")
                case "OwnershipConflict":
                    XCTAssertEqual(detail.status, ARCA_STATUS_COMPONENT_KERNEL_ERROR, "rejection \(id) status")
                    XCTAssertEqual(detail.subcode, ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT, "rejection \(id) subcode")
                case "UnsupportedComponentVersion":
                    XCTAssertEqual(detail.status, ARCA_STATUS_COMPONENT_KERNEL_ERROR, "rejection \(id) status")
                    XCTAssertEqual(detail.subcode, ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION, "rejection \(id) subcode")
                case "UnsupportedStateProfile":
                    XCTAssertEqual(detail.status, ARCA_STATUS_COMPONENT_KERNEL_ERROR, "rejection \(id) status")
                    XCTAssertEqual(detail.subcode, ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE, "rejection \(id) subcode")
                case "InvalidComponentDefinition":
                    XCTAssertEqual(detail.status, ARCA_STATUS_COMPONENT_KERNEL_ERROR, "rejection \(id) status")
                    XCTAssertEqual(detail.subcode, ARCA_SUBCODE_KERNEL_INVALID_DEFINITION, "rejection \(id) subcode")
                case "InvalidSnapshot":
                    XCTAssertEqual(detail.status, ARCA_STATUS_INVALID_SNAPSHOT, "rejection \(id) status")
                    XCTAssertTrue((1...13).contains(detail.subcode), "rejection \(id) subcode \(detail.subcode)")
                case "Structural":
                    XCTAssertEqual(detail.status, ARCA_STATUS_STRUCTURAL_ERROR, "rejection \(id) status")
                    XCTAssertEqual(detail.subcode, 0, "rejection \(id) subcode")
                case "InvalidRange":
                    XCTAssertEqual(detail.status, ARCA_STATUS_INVALID_RANGE, "rejection \(id) status")
                    XCTAssertEqual(detail.subcode, 0, "rejection \(id) subcode")
                default:
                    XCTFail("unexpected rejection error class \(expectedError) for \(id)")
                }
            }
        }

        // 3. All 7 v2 changes verify change_id & admit onto a fresh runtime via applyChanges
        let changeDoc = try ArcaId(repeatingNonZero: 0x01)
        let changeScope = try ArcaId(repeatingNonZero: 0x02)
        let changeActor = try ArcaId(repeatingNonZero: 0x09)
        let changeDomain = Data("collab-runtime/change/v2\0".utf8)
        for ch in changes {
            let id = try XCTUnwrap(ch["id"] as? String)
            let expectedChangeId = try XCTUnwrap(ch["change_id"] as? String)
            let cborHex = try XCTUnwrap(ch["canonical_cbor_hex"] as? String)
            let cborBytes = try Self.hexData(cborHex)
            let computedChangeId = SHA256.hash(data: changeDomain + cborBytes)
                .map { String(format: "%02x", $0) }
                .joined()
            XCTAssertEqual(computedChangeId, expectedChangeId, "change \(id) change_id")
            let rt = try ArcaRuntimeHandle(
                documentId: changeDoc,
                scopeId: changeScope,
                actorId: changeActor
            )
            defer { try? rt.close() }
            let outcome = try rt.applyChanges([cborBytes])
            XCTAssertGreaterThanOrEqual(
                outcome.acceptedChanges + outcome.pendingChanges,
                1,
                "change \(id) must be accepted or buffered pending"
            )
        }

        // 4. All 9 v4 sync frames decode & re-encode byte-for-byte
        for frame in frames {
            let id = try XCTUnwrap(frame["id"] as? String)
            let cborHex = try XCTUnwrap(frame["canonical_cbor_hex"] as? String)
            let raw = try Self.hexData(cborHex)
            let decoded = try ArcaWireFrame.decode(raw)
            XCTAssertEqual(try decoded.encode(), raw, "frame \(id)")
        }
    }

    func testRecordValueSchemaArbitraryTextKeysAndEncodeQueryValidationEmbedded() throws {
        let docId = try ArcaId(repeatingNonZero: 0x91)
        let scopeId = try ArcaId(repeatingNonZero: 0x92)
        let actorId = try ArcaId(repeatingNonZero: 0x93)
        let rt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorId)
        defer { try? rt.close() }

        // m1: encodeQuery rejects empty and 65-byte resolveReference field names locally.
        XCTAssertThrowsError(
            try ArcaReadCodec.encodeQuery(.resolveReference(componentId: docId, field: "")),
            "Empty resolveReference field must throw ArcaError"
        )
        XCTAssertThrowsError(
            try ArcaReadCodec.encodeQuery(
                .resolveReference(componentId: docId, field: String(repeating: "a", count: 65))
            ),
            "65-byte resolveReference field must throw ArcaError"
        )
        XCTAssertThrowsError(
            try rt.resolveReference(componentId: docId, field: "")
        ) { error in
            guard case ArcaError.invalidCbor = error else {
                XCTFail("Expected local ArcaError.invalidCbor before FFI crossing, got \(error)")
                return
            }
        }

        // B1: Custom 131 manifest `app.styled-block@1` with `record` value_schema key `"backgroundColor"`.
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

        let succDoc = try ArcaId(repeatingNonZero: 0x94)
        let succScope = try ArcaId(repeatingNonZero: 0x95)
        let predHash = try rt.stateHash()
        let plan = ArcaSuccessorReapplyPlan(
            planFormatVersion: 1,
            predecessorDocumentId: docId,
            predecessorScopeId: scopeId,
            predecessorStateHash: predHash,
            successorDocumentId: succDoc,
            successorScopeId: succScope,
            sourceChangeIds: [],
            steps: [.appendRegistryDefinitions(definitions: [styledBlockManifest])],
            skipped: []
        )
        let encodedPlan = try ArcaReapplyPlanCodec.encodePlan(plan)
        XCTAssertEqual(try ArcaReapplyPlanCodec.decodePlan(encodedPlan), plan)

        _ = try rt.transactHostCommand(
            command: try ArcaHostCommandCodec.encodeStep(
                .appendRegistryDefinitions(definitions: [styledBlockManifest])
            )
        )
        let eff = try rt.effectiveRegistry()
        XCTAssertEqual(eff.count, 25)
        XCTAssertTrue(eff.contains(where: { $0.typeId == "app.styled-block" && $0.schemaVersion == 1 }))
    }

    func testM1ConcurrentSharedReadersIsolateThreadErrors() throws {
        let docId = try ArcaId(repeatingNonZero: 0xa1)
        let scopeId = try ArcaId(repeatingNonZero: 0xa2)
        let actorId = try ArcaId(repeatingNonZero: 0xa3)
        let rt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorId)
        defer { try? rt.close() }

        let (textId, _) = try createRootText(rt)

        final class FailureBox: @unchecked Sendable {
            private let lock = NSLock()
            private(set) var messages: [String] = []
            func record(_ message: String) {
                lock.lock()
                messages.append(message)
                lock.unlock()
            }
        }
        final class HandleRef: @unchecked Sendable {
            let rt: ArcaRuntimeHandle
            init(_ rt: ArcaRuntimeHandle) { self.rt = rt }
        }

        let failures = FailureBox()
        let shared = HandleRef(rt)
        let iterations = 3000
        let malformedReadQuery = Data([0x81, 0x07])
        let oversizedReadQuery = Data(count: 1_048_577)

        DispatchQueue.concurrentPerform(iterations: 3) { worker in
            for round in 0..<iterations {
                switch worker {
                case 0:
                    do {
                        _ = try shared.rt.readData(query: malformedReadQuery)
                        failures.record("worker 0 round \(round): expected StructuralError")
                        return
                    } catch {
                        guard let detail = Self.abiErrorDetail(error) else {
                            failures.record("worker 0 round \(round): expected abiError, got \(error)")
                            return
                        }
                        if detail.status != ARCA_STATUS_STRUCTURAL_ERROR || detail.subcode != 0 {
                            failures.record(
                                "worker 0 round \(round): expected (status=\(ARCA_STATUS_STRUCTURAL_ERROR), subcode=0), got (status=\(detail.status), subcode=\(detail.subcode))"
                            )
                            return
                        }
                    }
                case 1:
                    do {
                        let visible = try shared.rt.visibleText(textId: textId)
                        if !visible.isEmpty {
                            failures.record("worker 1 round \(round): expected empty text, got \(visible)")
                            return
                        }
                    } catch {
                        failures.record("worker 1 round \(round): unexpected error \(error)")
                        return
                    }
                default:
                    do {
                        _ = try shared.rt.readData(query: oversizedReadQuery)
                        failures.record("worker 2 round \(round): expected LimitExceeded")
                        return
                    } catch {
                        guard let detail = Self.abiErrorDetail(error) else {
                            failures.record("worker 2 round \(round): expected abiError, got \(error)")
                            return
                        }
                        if detail.status != ARCA_STATUS_LIMIT_EXCEEDED
                            || detail.subcode != ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES
                            || detail.primaryValue != 1_048_577
                            || detail.secondaryValue != 1_048_576 {
                            failures.record(
                                "worker 2 round \(round): expected LimitExceeded(subcode=1, 1048577, 1048576), got (status=\(detail.status), subcode=\(detail.subcode), p1=\(detail.primaryValue), p2=\(detail.secondaryValue))"
                            )
                            return
                        }
                    }
                }
            }
        }

        XCTAssertTrue(
            failures.messages.isEmpty,
            "Concurrent reader error isolation failures: \(failures.messages.joined(separator: "; "))"
        )
    }

    private static func indexPermutations(count: Int) -> [[Int]] {
        var indices = Array(0..<count)
        var result: [[Int]] = []
        func generate(_ start: Int) {
            if start == indices.count {
                result.append(indices)
                return
            }
            for i in start..<indices.count {
                indices.swapAt(start, i)
                generate(start + 1)
                indices.swapAt(start, i)
            }
        }
        generate(0)
        return result
    }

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
        default:
            throw ArcaError.invalidCbor("unknown read-query tag \(tag)")
        }
    }

    func testCatalogParityV1GoldensConvergeAll49Families() throws {
        let goldens = try Self.loadJSONObject("tests/conformance/vectors/catalog-parity-v1-goldens.json")
        let formatVersion = try XCTUnwrap(goldens["format_version"] as? Int)
        XCTAssertEqual(formatVersion, 1)

        let families = try XCTUnwrap(goldens["families"] as? [[String: Any]])
        XCTAssertEqual(families.count, 51)

        let observerActor = try ArcaId(repeatingNonZero: 0xee)
        var totalPermutations = 0

        for family in families {
            let familyId = try XCTUnwrap(family["id"] as? String)
            let docId = try ArcaId(hex: try XCTUnwrap(family["document_id_hex"] as? String))
            let scopeId = try ArcaId(hex: try XCTUnwrap(family["scope_id_hex"] as? String))
            let expectedCanonicalBytes = try Self.hexData(
                try XCTUnwrap(family["canonical_state_hex"] as? String)
            )
            let expectedStateHashHex = try XCTUnwrap(family["kernel_state_hash"] as? String)
            let expectedBlobBytes = try Self.hexData(
                try XCTUnwrap(family["snapshot_blob_hex"] as? String)
            )
            let expectedBlobHashHex = try XCTUnwrap(family["snapshot_blob_hash"] as? String)

            let rawChanges = try XCTUnwrap(family["changes"] as? [[String: Any]])
            let changePayloads: [Data] = try rawChanges.map { ch in
                let expectedId = try XCTUnwrap(ch["change_id"] as? String)
                let cborBytes = try Self.hexData(try XCTUnwrap(ch["canonical_cbor_hex"] as? String))
                XCTAssertEqual(
                    ArcaWireFrame.computeChangeId(cborBytes).hex,
                    expectedId,
                    "family \(familyId) ChangeId mismatch"
                )
                return cborBytes
            }

            let rawReads = try XCTUnwrap(family["reads"] as? [[String: Any]])
            let reads: [(id: String, queryBytes: Data, query: ArcaReadQuery, viewBytes: Data)] = try rawReads.map { rd in
                let readId = try XCTUnwrap(rd["id"] as? String)
                let qBytes = try Self.hexData(try XCTUnwrap(rd["query_cbor_hex"] as? String))
                let vBytes = try Self.hexData(try XCTUnwrap(rd["view_cbor_hex"] as? String))
                let parsed = try Self.decodeCatalogReadQuery(qBytes)
                XCTAssertEqual(try ArcaReadCodec.encodeQuery(parsed), qBytes, "family \(familyId) read \(readId) query")
                return (readId, qBytes, parsed, vBytes)
            }

            let tableProjs: [(componentId: ArcaId, expected: ArcaTableProjection)] =
                try (family["table_projections"] as? [[String: Any]] ?? []).map { tp in
                    let compId = try ArcaId(hex: try XCTUnwrap(tp["component_id_hex"] as? String))
                    let rawProj = try Self.hexData(try XCTUnwrap(tp["projection_cbor_hex"] as? String))
                    return (compId, try ArcaCborCodec.decodeTableProjectionV1(rawProj))
                }

            let chartProjs: [(componentId: ArcaId, expected: ArcaChartProjection)] =
                try (family["chart_projections"] as? [[String: Any]] ?? []).map { cp in
                    let compId = try ArcaId(hex: try XCTUnwrap(cp["component_id_hex"] as? String))
                    let rawProj = try Self.hexData(try XCTUnwrap(cp["projection_cbor_hex"] as? String))
                    return (compId, try ArcaCborCodec.decodeChartProjectionV1(rawProj))
                }

            let chartErrors: [ArcaId] =
                try (family["chart_projection_errors"] as? [[String: Any]] ?? []).map { ce in
                    let expectedErr = try XCTUnwrap(ce["expected_error"] as? String)
                    XCTAssertEqual(expectedErr, "InvalidRange", "family \(familyId) expected_error")
                    return try ArcaId(hex: try XCTUnwrap(ce["component_id_hex"] as? String))
                }

            func assertConvergedState(
                _ rt: ArcaRuntimeHandle,
                context: String,
                checkTypedReads: Bool,
                checkSnapshot: Bool
            ) throws {
                XCTAssertEqual(try rt.stateHash().hex, expectedStateHashHex, "\(context) stateHash")

                if checkSnapshot {
                    let snap = try rt.snapshot()
                    XCTAssertEqual(snap.canonicalStateBytes, expectedCanonicalBytes, "\(context) canonicalState")
                    XCTAssertEqual(snap.snapshotBlobBytes, expectedBlobBytes, "\(context) snapshotBlob")
                    XCTAssertEqual(snap.snapshotBlobHash.hex, expectedBlobHashHex, "\(context) snapshotBlobHash")
                    XCTAssertEqual(snap.kernelStateHash.hex, expectedStateHashHex, "\(context) kernelStateHash")
                }

                for read in reads {
                    let actualView = try rt.readData(query: read.queryBytes)
                    XCTAssertEqual(actualView, read.viewBytes, "\(context) readData \(read.id)")
                    if checkTypedReads {
                        switch read.query {
                        case .component(let compId):
                            XCTAssertEqual(
                                try rt.readComponent(compId),
                                try ArcaReadCodec.decodeComponentView(read.viewBytes),
                                "\(context) readComponent \(read.id)"
                            )
                        case .children(let target):
                            XCTAssertEqual(
                                try rt.readChildren(target),
                                try ArcaReadCodec.decodeChildren(read.viewBytes),
                                "\(context) readChildren \(read.id)"
                            )
                        case .text(let textId):
                            XCTAssertEqual(
                                try rt.readText(textId),
                                try ArcaReadCodec.decodeTextView(read.viewBytes),
                                "\(context) readText \(read.id)"
                            )
                        case .commentIds:
                            XCTAssertEqual(
                                try rt.readCommentIds(),
                                try ArcaReadCodec.decodeCommentIds(read.viewBytes),
                                "\(context) readCommentIds \(read.id)"
                            )
                        case .comment(let commentId):
                            XCTAssertEqual(
                                try rt.readComment(commentId),
                                try ArcaReadCodec.decodeCommentView(read.viewBytes),
                                "\(context) readComment \(read.id)"
                            )
                        case .rootTexts:
                            XCTAssertEqual(
                                try rt.readRootTexts(),
                                try ArcaReadCodec.decodeRootTexts(read.viewBytes),
                                "\(context) readRootTexts \(read.id)"
                            )
                        case .resolveReference(let compId, let field):
                            XCTAssertEqual(
                                try rt.resolveReference(componentId: compId, field: field),
                                try ArcaReadCodec.decodeReferenceResolution(read.viewBytes),
                                "\(context) resolveReference \(read.id)"
                            )
                        case .effectiveRegistry:
                            XCTAssertEqual(
                                try rt.effectiveRegistry(),
                                try ArcaReadCodec.decodeEffectiveRegistry(read.viewBytes),
                                "\(context) effectiveRegistry \(read.id)"
                            )
                        case .scopePolicy:
                            XCTAssertEqual(
                                try rt.readScopePolicy(),
                                try ArcaReadCodec.decodeScopePolicyView(read.viewBytes),
                                "\(context) readScopePolicy \(read.id)"
                            )
                        case .subtree(let compId, let includeTexts, let includeComments, let maxDepth):
                            XCTAssertEqual(
                                try rt.readSubtree(
                                    compId,
                                    includeTexts: includeTexts,
                                    includeComments: includeComments,
                                    maxDepth: maxDepth
                                ),
                                try ArcaReadCodec.decodeSubtreeView(read.viewBytes),
                                "\(context) readSubtree \(read.id)"
                            )
                        case .document(let includeTexts, let includeComments, let includeDetached, let includeRegistry):
                            XCTAssertEqual(
                                try rt.readDocument(
                                    includeTexts: includeTexts,
                                    includeComments: includeComments,
                                    includeDetached: includeDetached,
                                    includeRegistry: includeRegistry
                                ),
                                try ArcaReadCodec.decodeDocumentView(read.viewBytes),
                                "\(context) readDocument \(read.id)"
                            )
                        case .batch(let queries):
                            XCTAssertEqual(
                                try rt.readBatch(queries),
                                try ArcaReadCodec.decodeReadBatchView(read.viewBytes),
                                "\(context) readBatch \(read.id)"
                            )
                        case .anchorAt(let textId, let index, let association):
                            XCTAssertEqual(
                                try rt.anchorAt(textId: textId, scalarIndex: index, association: association),
                                try ArcaReadCodec.decodeTextAnchor(read.viewBytes, textId: textId, association: association)
                            )
                        case .resolveAnchor(let anchor):
                            XCTAssertEqual(try? rt.resolveAnchor(anchor), try ArcaReadCodec.decodeResolvedAnchor(read.viewBytes))
                        case .placementDiagnostics:
                            XCTAssertEqual(
                                try rt.readPlacementDiagnostics(),
                                try ArcaReadCodec.decodePlacementDiagnosticsView(read.viewBytes),
                                "\(context) readPlacementDiagnostics \(read.id)"
                            )
                        }
                    }
                }

                for tp in tableProjs {
                    XCTAssertEqual(
                        try rt.tableProjection(viewId: tp.componentId),
                        tp.expected,
                        "\(context) tableProjection"
                    )
                }

                for cp in chartProjs {
                    XCTAssertEqual(
                        try rt.chartProjection(viewId: cp.componentId),
                        cp.expected,
                        "\(context) chartProjection"
                    )
                }

                for badChartId in chartErrors {
                    XCTAssertThrowsError(
                        try rt.chartProjection(viewId: badChartId),
                        "\(context) V2 chart projection error must fail closed"
                    ) { error in
                        guard let detail = Self.abiErrorDetail(error) else {
                            XCTFail("\(context) expected abiError, got \(error)")
                            return
                        }
                        XCTAssertEqual(
                            detail.status,
                            ARCA_STATUS_INVALID_RANGE,
                            "\(context) V2 chart error must be ARCA_STATUS_INVALID_RANGE"
                        )
                        XCTAssertEqual(
                            detail.subcode,
                            ARCA_SUBCODE_NONE,
                            "\(context) V2 chart error subcode must be ARCA_SUBCODE_NONE"
                        )
                    }
                }
            }

            // 1. Every N! delivery permutation via incremental applyChange(...)
            let perms = Self.indexPermutations(count: changePayloads.count)
            var sawPending = false
            for (permIdx, perm) in perms.enumerated() {
                totalPermutations += 1
                let rt = try ArcaRuntimeHandle(
                    documentId: docId,
                    scopeId: scopeId,
                    actorId: observerActor
                )
                defer { XCTAssertNoThrow(try rt.close()) }

                var lastOutcome: ArcaApplyOutcome?
                for idx in perm {
                    let outcome = try rt.applyChange(changePayloads[idx])
                    if outcome.pendingChanges > 0 {
                        sawPending = true
                    }
                    lastOutcome = outcome
                }
                let finalOutcome = try XCTUnwrap(lastOutcome)
                XCTAssertEqual(
                    finalOutcome.pendingChanges,
                    0,
                    "family \(familyId) perm \(perm) must drain pending changes"
                )
                try assertConvergedState(
                    rt,
                    context: "family \(familyId) perm \(perm)",
                    checkTypedReads: permIdx == 0,
                    checkSnapshot: permIdx == 0
                )
            }
            XCTAssertTrue(
                sawPending,
                "family \(familyId) must exercise pending dependency buffering across permutations"
            )

            // 2. Forward and reversed batched applyChanges(...)
            do {
                let fwdRt = try ArcaRuntimeHandle(
                    documentId: docId,
                    scopeId: scopeId,
                    actorId: observerActor
                )
                defer { XCTAssertNoThrow(try fwdRt.close()) }
                let fwdOutcome = try fwdRt.applyChanges(changePayloads)
                XCTAssertEqual(fwdOutcome.pendingChanges, 0, "family \(familyId) forward batch pending")
                try assertConvergedState(
                    fwdRt,
                    context: "family \(familyId) forward batch",
                    checkTypedReads: false,
                    checkSnapshot: true
                )
            }
            do {
                let revRt = try ArcaRuntimeHandle(
                    documentId: docId,
                    scopeId: scopeId,
                    actorId: observerActor
                )
                defer { XCTAssertNoThrow(try revRt.close()) }
                let revOutcome = try revRt.applyChanges(Array(changePayloads.reversed()))
                XCTAssertEqual(revOutcome.pendingChanges, 0, "family \(familyId) reversed batch pending")
                try assertConvergedState(
                    revRt,
                    context: "family \(familyId) reversed batch",
                    checkTypedReads: false,
                    checkSnapshot: true
                )
            }

            // 3. Snapshot restore via ArcaRuntimeHandle(snapshotBytes:actorId:)
            do {
                let restored = try ArcaRuntimeHandle(
                    snapshotBytes: expectedBlobBytes,
                    actorId: observerActor
                )
                defer { XCTAssertNoThrow(try restored.close()) }
                try assertConvergedState(
                    restored,
                    context: "family \(familyId) snapshot restore",
                    checkTypedReads: true,
                    checkSnapshot: true
                )
            }
        }

        XCTAssertEqual(totalPermutations, 648)
    }

    // MARK: - RM7b: Live Error Code Parity (SW8) & Relay Reconnect + Heartbeat (SW7)

    func testRM7bLiveRuntimeErrorCodeParity() throws {
        let actorId = try ArcaId(repeatingNonZero: 0x71)
        let rt = try ArcaRuntimeHandle(documentId: ArcaId(repeating: 0x72), scopeId: ArcaId(repeating: 0x73), actorId: actorId)
        defer { try? rt.close() }
        let root = try createRootText(rt).textId

        // EmptyInsertRun
        XCTAssertThrowsError(try rt.insertText(textId: root, scalarIndex: 0, text: "")) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "EmptyInsertRun")
        }

        // InvalidRange
        XCTAssertThrowsError(try rt.deleteText(textId: root, startScalar: 0, endScalar: 5)) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidRange")
        }

        // EmptyOperations
        let emptyTx = try rt.beginTransaction()
        XCTAssertThrowsError(try rt.commitTransaction(txHandle: emptyTx)) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "EmptyOperations")
        }

        // UnknownTransaction
        XCTAssertThrowsError(try rt.commitTransaction(txHandle: 99_999)) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "UnknownTransaction")
        }

        // StaleTransaction
        let tx1 = try rt.beginTransaction()
        let tx2 = try rt.beginTransaction()
        _ = try rt.executeCommand(txHandle: tx1, command: .insertText(textId: root, scalarIndex: 0, text: "hi"))
        _ = try rt.commitTransaction(txHandle: tx1)
        XCTAssertThrowsError(
            try rt.executeCommand(txHandle: tx2, command: .insertText(textId: root, scalarIndex: 0, text: "x"))
        ) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "StaleTransaction")
        }

        // Codec (NOT CodecError)
        XCTAssertThrowsError(try rt.applyChange(Data([0xff]))) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "Codec")
        }

        // InvalidAnchor
        XCTAssertThrowsError(try rt.resolveAnchor(ArcaTextAnchor(cborBytes: Data([0x80])))) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidAnchor")
        }

        // StaleProjectionRevision & ProjectionInstanceMismatch
        let cursor = try rt.projectionCursor()
        let insertHostCmd = try ArcaHostCommandCodec.encodeStep(
            .insertText(textId: root, scalarIndex: 0, text: "p")
        )
        XCTAssertThrowsError(
            try rt.transactProjectedHostCommand(
                expectedCursor: ArcaProjectionCursorInfo(instanceId: cursor.instanceId, revision: cursor.revision + 99),
                command: insertHostCmd
            )
        ) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "StaleProjectionRevision")
        }
        let foreignInstance = try ArcaId(repeatingNonZero: 0xfe)
        XCTAssertThrowsError(
            try rt.transactProjectedHostCommand(
                expectedCursor: ArcaProjectionCursorInfo(instanceId: foreignInstance, revision: cursor.revision),
                command: insertHostCmd
            )
        ) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "ProjectionInstanceMismatch")
        }

        // ComponentTombstoned (tombstone paragraph then try to write a field on it)
        let paraOutcome = try rt.createParagraph(blockIndex: 0)
        let paraId = try XCTUnwrap(paraOutcome.created.first(where: { $0.kind == .component })?.id)
        let tombstoneCmd = try ArcaHostCommandCodec.encodeStep(.tombstoneComponent(componentId: paraId))
        _ = try rt.transactHostCommand(undoable: true, command: tombstoneCmd)
        let writeTombstonedCmd = try ArcaHostCommandCodec.encodeStep(
            .setField(componentId: paraId, field: "align", key: nil, value: .set(.text("center")))
        )
        XCTAssertThrowsError(try rt.transactHostCommand(undoable: true, command: writeTombstonedCmd)) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "ComponentTombstoned")
        }

        // RuntimeDisposed
        try rt.close()
        XCTAssertThrowsError(try rt.stateHash()) { error in
            XCTAssertEqual((error as? ArcaError)?.code, "RuntimeDisposed")
        }
    }

    private final class MockRelayTransport: ArcaRelayTransport, @unchecked Sendable {
        private let lock = NSLock()
        private var sentFramesBuffer: [Data] = []
        private var inboundQueue: [Result<Data, Error>] = []
        private var receiveWaiters: [CheckedContinuation<Data, Error>] = []
        private var sendWaiters: [CheckedContinuation<Data, Never>] = []
        private var closed = false
        private let onSendHandler: (@Sendable (Data, MockRelayTransport) -> Void)?

        init(onSend: (@Sendable (Data, MockRelayTransport) -> Void)? = nil) {
            self.onSendHandler = onSend
        }

        var isClosed: Bool {
            lock.lock()
            defer { lock.unlock() }
            return closed
        }

        var sentFrames: [Data] {
            lock.lock()
            defer { lock.unlock() }
            return sentFramesBuffer
        }

        func send(_ data: Data) async throws {
            let (isAlreadyClosed, waiter): (Bool, CheckedContinuation<Data, Never>?) = lock.withLock {
                if closed {
                    return (true, nil)
                }
                sentFramesBuffer.append(data)
                let nextWaiter = sendWaiters.isEmpty ? nil : sendWaiters.removeFirst()
                return (false, nextWaiter)
            }
            if isAlreadyClosed {
                throw ArcaError.disconnected("MockRelayTransport is closed")
            }
            waiter?.resume(returning: data)
            onSendHandler?(data, self)
        }

        func receive() async throws -> Data {
            return try await withCheckedThrowingContinuation { continuation in
                let immediate: Result<Data, Error>? = lock.withLock {
                    if !inboundQueue.isEmpty {
                        return inboundQueue.removeFirst()
                    }
                    if closed {
                        return .failure(ArcaError.disconnected("MockRelayTransport closed"))
                    }
                    receiveWaiters.append(continuation)
                    return nil
                }
                if let immediate {
                    continuation.resume(with: immediate)
                }
            }
        }

        func close() {
            let waiters: [CheckedContinuation<Data, Error>]
            lock.lock()
            closed = true
            waiters = receiveWaiters
            receiveWaiters.removeAll()
            lock.unlock()
            for waiter in waiters {
                waiter.resume(throwing: ArcaError.disconnected("MockRelayTransport closed"))
            }
        }

        func pushInboundFrame(_ frame: ArcaWireFrame) {
            do {
                let bytes = try frame.encode()
                pushInboundResult(.success(bytes))
            } catch {
                pushInboundResult(.failure(error))
            }
        }

        func simulateDrop(_ error: Error = ArcaError.disconnected("Simulated transport drop")) {
            let waiters: [CheckedContinuation<Data, Error>]
            lock.lock()
            closed = true
            waiters = receiveWaiters
            receiveWaiters.removeAll()
            lock.unlock()
            for waiter in waiters {
                waiter.resume(throwing: error)
            }
        }

        private func pushInboundResult(_ result: Result<Data, Error>) {
            lock.lock()
            if !receiveWaiters.isEmpty {
                let waiter = receiveWaiters.removeFirst()
                lock.unlock()
                waiter.resume(with: result)
            } else {
                inboundQueue.append(result)
                lock.unlock()
            }
        }
    }

    @MainActor
    func testSnapshotCatchUpBoundsAnnouncementAndStopsReconnectOnOversize() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x81),
            scopeId: ArcaId(repeating: 0x82),
            actorId: try ArcaId(repeatingNonZero: 0x83)
        )
        let localHash = doc.stateHash
        let localChanges = doc.outboundChanges
        XCTAssertFalse(localChanges.isEmpty)
        let relayHash = try ArcaStateHash(bytes: [UInt8](repeating: 0x77, count: 32))
        let officialRegistry = try await doc.engine.officialRegistrySha256()
        let profiles = try await doc.engine.stateProfiles()
        let snapshotLimit: UInt64 = 64 * 1024 * 1024
        let makeTransport: @Sendable (ArcaStateHash, UInt64?) -> MockRelayTransport = { stateHash, totalBytes in
            MockRelayTransport { bytes, transport in
                guard let frame = try? ArcaWireFrame.decode(bytes), let requestId = frame.requestId else { return }
                switch frame.payload {
                case .clientHello:
                    transport.pushInboundFrame(ArcaWireFrame(
                        frameType: .serverHello,
                        sessionId: frame.sessionId,
                        documentId: frame.documentId,
                        scopeId: frame.scopeId,
                        requestId: requestId,
                        payload: .serverHello(
                            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                            presence: true,
                            artifacts: .executable,
                            stateHash: stateHash,
                            officialRegistry: officialRegistry,
                            stateProfiles: profiles
                        )
                    ))
                case .versionSummary:
                    guard let totalBytes, let scopeId = frame.scopeId else { return }
                    transport.pushInboundFrame(ArcaWireFrame.snapshotStart(
                        sessionId: frame.sessionId,
                        documentId: frame.documentId,
                        scopeId: scopeId,
                        requestId: requestId,
                        generation: 1,
                        snapshotBlobHash: stateHash,
                        totalBytes: totalBytes,
                        stateHash: stateHash
                    ))
                    // No snapshot data is needed to distinguish header rejection from an incomplete stream.
                    transport.pushInboundFrame(ArcaWireFrame.catchUpBatch(
                        sessionId: frame.sessionId,
                        documentId: frame.documentId,
                        scopeId: scopeId,
                        requestId: requestId,
                        changes: [],
                        done: true,
                        stateHash: stateHash
                    ))
                default:
                    break
                }
            }
        }

        let boundary = ArcaRelaySyncSession(sessionId: doc.actorId, document: doc)
        do {
            try await boundary.connect(transport: makeTransport(relayHash, snapshotLimit))
            XCTFail("Expected an incomplete snapshot stream")
        } catch {
            XCTAssertEqual((error as? ArcaError)?.code, "InvalidCbor")
            XCTAssertTrue(String(describing: error).contains("arrived before SnapshotChunk stream completed"))
        }
        boundary.disconnect()

        let session = ArcaRelaySyncSession(
            sessionId: doc.actorId,
            document: doc,
            reconnectPolicy: ArcaReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 1_000_000,
                maxDelayNanoseconds: 2_000_000,
                maxAttempts: 2,
                heartbeatIntervalNanoseconds: nil
            )
        )
        defer { session.disconnect() }
        final class Attempts: @unchecked Sendable {
            let lock = NSLock()
            var count = 0
        }
        let attempts = Attempts()
        let initial = makeTransport(localHash, nil)
        try await session.connect(transportFactory: {
            let attempt = attempts.lock.withLock {
                attempts.count += 1
                return attempts.count
            }
            return attempt == 1 ? initial : makeTransport(relayHash, snapshotLimit + 1)
        })
        initial.simulateDrop()

        let deadline = ContinuousClock.now + .seconds(2)
        while ContinuousClock.now < deadline {
            if case .failed = session.state { break }
            try await Task.sleep(for: .milliseconds(5))
        }
        guard case .failed(let reason) = session.state else {
            return XCTFail("Expected a terminal snapshot-size failure, got \(session.state)")
        }
        XCTAssertTrue(reason.contains("LimitExceeded: SnapshotStart totalBytes"), reason)
        XCTAssertEqual(attempts.lock.withLock { attempts.count }, 2)
        XCTAssertEqual(doc.stateHash, localHash)
        XCTAssertEqual(doc.outboundChanges, localChanges)
    }

    @MainActor
    func testRM7bRelaySessionReconnectBackoffHeartbeatAndTerminalNacks() async throws {
        let docId = ArcaId(repeating: 0x81)
        let scopeId = ArcaId(repeating: 0x82)
        let actorClient = try ArcaId(repeatingNonZero: 0x83)
        let actorRemote = try ArcaId(repeatingNonZero: 0x84)

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorClient
        )
        let rootTextId = doc.primaryTextId
        let createRootChange = try XCTUnwrap(doc.outboundChanges.first)

        // Prepare a remote peer runtime that knows the root text and makes a remote edit while client is disconnected.
        let remoteRt = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorRemote)
        defer { try? remoteRt.close() }
        _ = try remoteRt.applyChange(createRootChange)
        let hashAfterRoot = try remoteRt.stateHash()
        let remoteCommit = try remoteRt.insertText(textId: rootTextId, scalarIndex: 0, text: "[REMOTE] ")
        let remoteEditChange = remoteCommit.outboundChangeBytes
        let hashAfterRemote = remoteCommit.stateHash
        let officialRegistry = try await doc.engine.officialRegistrySha256()
        let stateProfiles = try await doc.engine.stateProfiles()

        // (a) Unexpected transport drop + backoff + requeue in-flight once in causal order + catch-up missed remote edit.
        let reconnectPolicy = ArcaReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 20_000_000,
            maxDelayNanoseconds: 80_000_000,
            maxAttempts: 5,
            heartbeatIntervalNanoseconds: nil,
            heartbeatTimeoutNanoseconds: 100_000_000
        )
        let session = ArcaRelaySyncSession(
            sessionId: actorClient,
            document: doc,
            reconnectPolicy: reconnectPolicy
        )
        defer { session.disconnect() }

        final class DropScenarioBox: @unchecked Sendable {
            let lock = NSLock()
            var factoryCalls = 0
            var receivedOnReconnect: [Data] = []
            var firstTransport: MockRelayTransport?
            var serverStateHash: ArcaStateHash
            var servedRemoteCatchUp = false
            let serverRuntime: ArcaRuntimeHandle

            init(serverStateHash: ArcaStateHash, serverRuntime: ArcaRuntimeHandle) {
                self.serverStateHash = serverStateHash
                self.serverRuntime = serverRuntime
            }
        }
        let dropBox = DropScenarioBox(serverStateHash: hashAfterRemote, serverRuntime: remoteRt)

        var observedStates: [ArcaRelayConnectionState] = []
        let stateCancellable = session.addStateObserver { observedStates.append($0) }
        defer { session.removeStateObserver(stateCancellable) }

        let makeServerHello: @Sendable (UInt64?, ArcaStateHash) -> ArcaWireFrame = { requestId, stateHash in
            ArcaWireFrame(
                frameType: .serverHello,
                sessionId: actorClient,
                documentId: docId,
                scopeId: scopeId,
                requestId: requestId,
                payload: .serverHello(
                    maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                    presence: true,
                    artifacts: .executable,
                    stateHash: stateHash,
                    officialRegistry: officialRegistry,
                    stateProfiles: stateProfiles
                )
            )
        }

        let makeAck: @Sendable (UInt64?, [ArcaStateHash]) -> ArcaWireFrame = { requestId, durableIds in
            ArcaWireFrame(
                frameType: .ack,
                sessionId: actorClient,
                documentId: docId,
                scopeId: scopeId,
                requestId: requestId,
                payload: .ack(durableIds: durableIds, existingIds: [])
            )
        }

        try await session.connect { () async throws -> any ArcaRelayTransport in
            let callIndex: Int = dropBox.lock.withLock {
                dropBox.factoryCalls += 1
                return dropBox.factoryCalls
            }

            if callIndex == 1 {
                let transport = MockRelayTransport { data, mock in
                    guard let frame = try? ArcaWireFrame.decode(data) else { return }
                    switch frame.payload {
                    case .clientHello:
                        mock.pushInboundFrame(makeServerHello(frame.requestId, hashAfterRoot))
                    case .changeBatch(let changes, _):
                        // Ack the initial createRootChange so doc is synced; leave later edits unacked to test requeue!
                        if changes == [createRootChange] {
                            let id = ArcaWireFrame.computeChangeId(createRootChange)
                            mock.pushInboundFrame(makeAck(frame.requestId, [id]))
                        }
                    default:
                        break
                    }
                }
                dropBox.lock.withLock {
                    dropBox.firstTransport = transport
                }
                return transport
            } else if callIndex == 2 {
                // First reconnect attempt fails to exercise exponential backoff -> attempt 2!
                throw ArcaError.disconnected("Simulated reconnect attempt 1 refused")
            } else {
                // Attempt 2 succeeds, serves remoteEditChange during catch-up, and acks requeued local edits!
                return MockRelayTransport { data, mock in
                    guard let frame = try? ArcaWireFrame.decode(data) else { return }
                    switch frame.payload {
                    case .clientHello:
                        let currentHash = dropBox.lock.withLock { dropBox.serverStateHash }
                        mock.pushInboundFrame(makeServerHello(frame.requestId, currentHash))
                    case .versionSummary:
                        let (catchUpChanges, currentHash): ([Data], ArcaStateHash) = dropBox.lock.withLock {
                            let changes = dropBox.servedRemoteCatchUp ? [] : [remoteEditChange]
                            dropBox.servedRemoteCatchUp = true
                            return (changes, dropBox.serverStateHash)
                        }
                        mock.pushInboundFrame(
                            ArcaWireFrame.catchUpBatch(
                                sessionId: actorClient,
                                documentId: docId,
                                scopeId: scopeId,
                                requestId: frame.requestId ?? 0,
                                changes: catchUpChanges,
                                done: true,
                                stateHash: currentHash
                            )
                        )
                    case .changeBatch(let changes, _):
                        dropBox.lock.withLock {
                            dropBox.receivedOnReconnect.append(contentsOf: changes)
                            if let applied = try? dropBox.serverRuntime.applyChanges(changes) {
                                dropBox.serverStateHash = applied.stateHash
                            }
                        }
                        let ids = changes.map { ArcaWireFrame.computeChangeId($0) }
                        mock.pushInboundFrame(makeAck(frame.requestId, ids))
                    default:
                        break
                    }
                }
            }
        }

        // Wait for initial createRootChange ack.
        let initDeadline = Date().addingTimeInterval(3.0)
        while (session.inFlightRequestCount > 0 || doc.pendingOutboundChangeCount > 0) && Date() < initDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(session.state, .connected(serverStateHash: hashAfterRoot))

        // Commit two local edits that remain unacked in flight on transport 1.
        let local1 = try await doc.insertText(textId: rootTextId, scalarIndex: 0, text: "One")
        let local2 = try await doc.insertText(textId: rootTextId, scalarIndex: 3, text: "Two")
        await session.flushOutboundChanges()
        let inFlightDeadline = Date().addingTimeInterval(2.0)
        while session.inFlightRequestCount == 0 && Date() < inFlightDeadline {
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        XCTAssertGreaterThan(session.inFlightRequestCount, 0)

        // Simulate unexpected drop of transport 1.
        let t1 = dropBox.lock.withLock { dropBox.firstTransport }
        t1?.simulateDrop()

        // Wait for automatic reconnect -> catch-up -> requeued flush + ack.
        let reconnectDeadline = Date().addingTimeInterval(5.0)
        while Date() < reconnectDeadline {
            let reconnected: Bool
            if case .connected = session.state {
                reconnected = true
            } else {
                reconnected = false
            }
            let count = dropBox.lock.withLock { dropBox.receivedOnReconnect.count }
            if reconnected && count == 2 && session.inFlightRequestCount == 0 && doc.pendingOutboundChangeCount == 0 {
                break
            }
            try await Task.sleep(nanoseconds: 10_000_000)
        }

        XCTAssertTrue(observedStates.contains(.reconnecting(attempt: 1)), "Must transition through .reconnecting(attempt: 1), saw: \(observedStates)")
        XCTAssertTrue(observedStates.contains(.reconnecting(attempt: 2)), "Must transition through .reconnecting(attempt: 2), saw: \(observedStates)")
        if case .connected = session.state {
            // ok
        } else {
            XCTFail("Expected .connected after reconnect, got \(session.state)")
        }
        let sentAfterReconnect = dropBox.lock.withLock { dropBox.receivedOnReconnect }
        XCTAssertEqual(
            sentAfterReconnect,
            [local1.outboundChangeBytes, local2.outboundChangeBytes],
            "In-flight batches must be requeued ONCE in exact causal order without duplication"
        )
        XCTAssertTrue(doc.primaryVisibleText.contains("[REMOTE] "))
        XCTAssertTrue(doc.primaryVisibleText.contains("OneTwo"))

        // (d) Explicit disconnect() does NOT auto-reconnect.
        let callsBeforeDisconnect = dropBox.lock.withLock { dropBox.factoryCalls }
        session.disconnect()
        XCTAssertEqual(session.state, .disconnected)
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(session.state, .disconnected)
        XCTAssertEqual(
            dropBox.lock.withLock { dropBox.factoryCalls },
            callsBeforeDisconnect,
            "Explicit disconnect must never trigger reconnect"
        )

        // (b) Active client Ping -> Pong heartbeat timeout triggers reconnect, and valid Pong keeps session alive.
        let hbDoc = try await ArcaObservableDocument.open(documentId: docId, scopeId: scopeId, actorId: actorClient, primaryTextId: .zero)
        let hbHash = hbDoc.stateHash
        let hbSession = ArcaRelaySyncSession(
            sessionId: actorClient,
            document: hbDoc,
            reconnectPolicy: ArcaReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 15_000_000,
                maxDelayNanoseconds: 60_000_000,
                maxAttempts: 3,
                heartbeatIntervalNanoseconds: 30_000_000,
                heartbeatTimeoutNanoseconds: 40_000_000
            )
        )
        defer { hbSession.disconnect() }

        final class HeartbeatBox: @unchecked Sendable {
            let lock = NSLock()
            var connectionCount = 0
            var pingsSeenOnConn1 = 0
            var pongsRepliedOnConn2 = 0
            var conn1: MockRelayTransport?
        }
        let hbBox = HeartbeatBox()
        var hbStates: [ArcaRelayConnectionState] = []
        let hbCanc = hbSession.addStateObserver { hbStates.append($0) }
        defer { hbSession.removeStateObserver(hbCanc) }

        try await hbSession.connect { () async throws -> any ArcaRelayTransport in
            let idx: Int = hbBox.lock.withLock {
                hbBox.connectionCount += 1
                return hbBox.connectionCount
            }
            if idx == 1 {
                let t = MockRelayTransport { data, mock in
                    guard let frame = try? ArcaWireFrame.decode(data) else { return }
                    switch frame.payload {
                    case .clientHello:
                        mock.pushInboundFrame(makeServerHello(frame.requestId, hbHash))
                    case .ping:
                        // Deliberately ignore Ping to trigger heartbeat timeout!
                        hbBox.lock.withLock {
                            hbBox.pingsSeenOnConn1 += 1
                        }
                    default:
                        break
                    }
                }
                hbBox.lock.withLock {
                    hbBox.conn1 = t
                }
                return t
            } else {
                return MockRelayTransport { data, mock in
                    guard let frame = try? ArcaWireFrame.decode(data) else { return }
                    switch frame.payload {
                    case .clientHello:
                        mock.pushInboundFrame(makeServerHello(frame.requestId, hbHash))
                    case .ping:
                        hbBox.lock.withLock {
                            hbBox.pongsRepliedOnConn2 += 1
                        }
                        mock.pushInboundFrame(
                            ArcaWireFrame.pong(
                                sessionId: actorClient,
                                documentId: docId,
                                scopeId: scopeId,
                                requestId: frame.requestId
                            )
                        )
                    default:
                        break
                    }
                }
            }
        }

        let hbDeadline = Date().addingTimeInterval(3.0)
        while Date() < hbDeadline {
            let (c, pongs) = hbBox.lock.withLock { (hbBox.connectionCount, hbBox.pongsRepliedOnConn2) }
            if c == 2 && pongs >= 1 && hbSession.state == .connected(serverStateHash: hbHash) {
                break
            }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        let hbSnapshot = hbBox.lock.withLock {
            (hbBox.pingsSeenOnConn1, hbBox.conn1?.isClosed == true, hbBox.connectionCount, hbBox.pongsRepliedOnConn2)
        }
        XCTAssertGreaterThanOrEqual(hbSnapshot.0, 1)
        XCTAssertTrue(hbSnapshot.1, "Dead transport must be closed on heartbeat timeout")
        XCTAssertEqual(hbSnapshot.2, 2, "Should reconnect once and stay alive when Pong arrives")
        XCTAssertGreaterThanOrEqual(hbSnapshot.3, 1)
        XCTAssertTrue(hbStates.contains(.reconnecting(attempt: 1)))
        XCTAssertEqual(hbSession.state, .connected(serverStateHash: hbHash))
        hbSession.disconnect()

        // (c) maxAttempts exhaustion transitions to .failed and stops retrying.
        let maxDoc = try await ArcaObservableDocument.open(documentId: docId, scopeId: scopeId, actorId: actorClient, primaryTextId: .zero)
        let maxHash = maxDoc.stateHash
        let maxSession = ArcaRelaySyncSession(
            sessionId: actorClient,
            document: maxDoc,
            reconnectPolicy: ArcaReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 10_000_000,
                maxDelayNanoseconds: 20_000_000,
                maxAttempts: 2,
                heartbeatIntervalNanoseconds: nil,
                heartbeatTimeoutNanoseconds: 100_000_000
            )
        )
        defer { maxSession.disconnect() }

        final class MaxBox: @unchecked Sendable {
            let lock = NSLock()
            var calls = 0
            var initialTransport: MockRelayTransport?
        }
        let maxBox = MaxBox()
        var maxStates: [ArcaRelayConnectionState] = []
        let maxCanc = maxSession.addStateObserver { maxStates.append($0) }
        defer { maxSession.removeStateObserver(maxCanc) }

        try await maxSession.connect { () async throws -> any ArcaRelayTransport in
            let call: Int = maxBox.lock.withLock {
                maxBox.calls += 1
                return maxBox.calls
            }
            if call == 1 {
                let t = MockRelayTransport { data, mock in
                    guard let frame = try? ArcaWireFrame.decode(data) else { return }
                    if case .clientHello = frame.payload {
                        mock.pushInboundFrame(makeServerHello(frame.requestId, maxHash))
                    }
                }
                maxBox.lock.withLock {
                    maxBox.initialTransport = t
                }
                return t
            }
            throw ArcaError.disconnected("Always down")
        }
        let maxT1 = maxBox.lock.withLock { maxBox.initialTransport }
        maxT1?.simulateDrop()

        let maxDeadline = Date().addingTimeInterval(3.0)
        while Date() < maxDeadline {
            if case .failed = maxSession.state { break }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        guard case .failed = maxSession.state else {
            XCTFail("Expected .failed after maxAttempts exhaustion, got \(maxSession.state)")
            return
        }
        XCTAssertTrue(maxStates.contains(.reconnecting(attempt: 1)))
        XCTAssertTrue(maxStates.contains(.reconnecting(attempt: 2)))
        try await Task.sleep(nanoseconds: 60_000_000)
        XCTAssertEqual(maxBox.lock.withLock { maxBox.calls }, 3, "1 initial connect + 2 reconnect attempts only")

        // (e) Terminal Nacks (DocumentSealed, ComponentRegistryMismatch, UnsupportedArtifactVersion) do NOT reconnect.
        let terminalNacks: [ArcaWireNack] = [
            try ArcaWireNack(code: "DocumentSealed", diagnostic: "document is sealed"),
            try ArcaWireNack(
                code: "ComponentRegistryMismatch",
                diagnostic: "registry mismatch",
                requiredOfficialRegistry: try ArcaStateHash(bytes: [UInt8](repeating: 0xab, count: 32))
            ),
            try ArcaWireNack(
                code: "UnsupportedArtifactVersion",
                diagnostic: "unsupported version",
                artifact: .changeBody,
                offeredVersions: [4],
                supportedVersions: [5]
            ),
        ]
        for nack in terminalNacks {
            let termDoc = try await ArcaObservableDocument.open(documentId: docId, scopeId: scopeId, actorId: actorClient, primaryTextId: .zero)
            let termHash = termDoc.stateHash
            let termSession = ArcaRelaySyncSession(
                sessionId: actorClient,
                document: termDoc,
                reconnectPolicy: ArcaReconnectPolicy(
                    enabled: true,
                    initialDelayNanoseconds: 10_000_000,
                    maxDelayNanoseconds: 20_000_000,
                    maxAttempts: 5,
                    heartbeatIntervalNanoseconds: nil,
                    heartbeatTimeoutNanoseconds: 100_000_000
                )
            )
            defer { termSession.disconnect() }

            final class TermBox: @unchecked Sendable {
                let lock = NSLock()
                var calls = 0
                var transport: MockRelayTransport?
            }
            let termBox = TermBox()
            try await termSession.connect { () async throws -> any ArcaRelayTransport in
                termBox.lock.withLock {
                    termBox.calls += 1
                }
                let t = MockRelayTransport { data, mock in
                    guard let frame = try? ArcaWireFrame.decode(data) else { return }
                    if case .clientHello = frame.payload {
                        mock.pushInboundFrame(makeServerHello(frame.requestId, termHash))
                    }
                }
                termBox.lock.withLock {
                    termBox.transport = t
                }
                return t
            }
            let t = termBox.lock.withLock { termBox.transport }
            t?.pushInboundFrame(
                ArcaWireFrame(
                    frameType: .nack,
                    sessionId: actorClient,
                    documentId: docId,
                    scopeId: scopeId,
                    requestId: nil,
                    payload: .nack(nack)
                )
            )
            let termDeadline = Date().addingTimeInterval(2.0)
            while Date() < termDeadline {
                if case .failed = termSession.state { break }
                try await Task.sleep(nanoseconds: 5_000_000)
            }
            try await Task.sleep(nanoseconds: 60_000_000)
            guard case .failed = termSession.state else {
                XCTFail("Expected .failed on terminal Nack \(nack.code), got \(termSession.state)")
                continue
            }
            XCTAssertEqual(termSession.lastTerminalNack?.code, nack.code)
            XCTAssertEqual(
                termBox.lock.withLock { termBox.calls },
                1,
                "Terminal Nack \(nack.code) must NEVER trigger auto-reconnect"
            )
        }
    }

    #if os(macOS)
    @MainActor
    func testRM7bLiveRelayRestartReconnectsAndConvergesBothPeers() async throws {
        let docId = ArcaId(repeating: 0x91)
        let scopeId = ArcaId(repeating: 0x92)
        let actorA = try ArcaId(repeatingNonZero: 0x93)
        let actorB = try ArcaId(repeatingNonZero: 0x94)

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("arcanine-rm7b-restart-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let relay1 = try ArcaManagedRelayServer.start(
            documentId: docId,
            scopeId: scopeId,
            bindAddress: "127.0.0.1:0",
            extraArguments: ["--provider", "filesystem", "--data-dir", tempDir.path]
        )
        let relayPort = try XCTUnwrap(relay1.url.port)
        let fixedBind = "127.0.0.1:\(relayPort)"
        var activeRelay: ArcaManagedRelayServer? = relay1
        defer { activeRelay?.stop() }

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let rootTextId = docA.primaryTextId
        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorB,
            primaryTextId: rootTextId
        )

        let policy = ArcaReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 50_000_000,
            maxDelayNanoseconds: 250_000_000,
            maxAttempts: 40,
            heartbeatIntervalNanoseconds: 5_000_000_000,
            heartbeatTimeoutNanoseconds: 5_000_000_000
        )
        let sessionA = ArcaRelaySyncSession(sessionId: actorA, document: docA, reconnectPolicy: policy)
        let sessionB = ArcaRelaySyncSession(sessionId: actorB, document: docB, reconnectPolicy: policy)
        defer {
            sessionA.disconnect()
            sessionB.disconnect()
        }

        var statesA: [ArcaRelayConnectionState] = []
        var statesB: [ArcaRelayConnectionState] = []
        let cancA = sessionA.addStateObserver { statesA.append($0) }
        let cancB = sessionB.addStateObserver { statesB.append($0) }
        defer {
            sessionA.removeStateObserver(cancA)
            sessionB.removeStateObserver(cancB)
        }

        try await sessionB.connect(url: relay1.url)
        try await sessionA.connect(url: relay1.url)

        _ = try await docA.insertText(textId: rootTextId, scalarIndex: 0, text: "Alpha")
        await sessionA.flushOutboundChanges()

        let seedDeadline = Date().addingTimeInterval(5.0)
        while (docB.primaryVisibleText != "Alpha" || sessionA.inFlightRequestCount > 0) && Date() < seedDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(docA.primaryVisibleText, "Alpha")
        XCTAssertEqual(docB.primaryVisibleText, "Alpha")
        XCTAssertEqual(docA.stateHash, docB.stateHash)

        // Stop the relay server process!
        relay1.stop()
        activeRelay = nil

        // Wait for both sessions to detect the unexpected drop and enter .reconnecting(attempt:).
        let reconnectingDeadline = Date().addingTimeInterval(5.0)
        while Date() < reconnectingDeadline {
            let aReconnecting: Bool = {
                if case .reconnecting = sessionA.state { return true }
                return false
            }()
            let bReconnecting: Bool = {
                if case .reconnecting = sessionB.state { return true }
                return false
            }()
            if aReconnecting && bReconnecting { break }
            try await Task.sleep(nanoseconds: 15_000_000)
        }
        XCTAssertTrue(statesA.contains(where: { if case .reconnecting = $0 { return true }; return false }))
        XCTAssertTrue(statesB.contains(where: { if case .reconnecting = $0 { return true }; return false }))

        // Both peers author concurrent edits while the relay is down (local commits never wait for network!).
        _ = try await docA.insertText(textId: rootTextId, scalarIndex: 5, text: " + A-offline")
        _ = try await docB.insertText(textId: rootTextId, scalarIndex: 0, text: "B-offline + ")

        // Restart a fresh relay process on the exact same port and filesystem data directory!
        let relay2 = try ArcaManagedRelayServer.start(
            documentId: docId,
            scopeId: scopeId,
            bindAddress: fixedBind,
            extraArguments: ["--provider", "filesystem", "--data-dir", tempDir.path]
        )
        activeRelay = relay2

        // Wait for automatic reconnect, catch-up, flush, and full convergence of both peers!
        let convergeDeadline = Date().addingTimeInterval(10.0)
        while Date() < convergeDeadline {
            let bothConnected: Bool = {
                if case .connected = sessionA.state, case .connected = sessionB.state {
                    return true
                }
                return false
            }()
            if bothConnected &&
                sessionA.inFlightRequestCount == 0 &&
                sessionB.inFlightRequestCount == 0 &&
                docA.pendingOutboundChangeCount == 0 &&
                docB.pendingOutboundChangeCount == 0 &&
                docA.stateHash == docB.stateHash &&
                docA.primaryVisibleText.contains("A-offline") &&
                docA.primaryVisibleText.contains("B-offline") {
                break
            }
            try await Task.sleep(nanoseconds: 20_000_000)
        }

        XCTAssertEqual(docA.stateHash, docB.stateHash)
        XCTAssertEqual(docA.primaryVisibleText, "B-offline + Alpha + A-offline")
        XCTAssertEqual(docB.primaryVisibleText, "B-offline + Alpha + A-offline")
        try await sessionA.catchUp()
        try await sessionB.catchUp()
        XCTAssertEqual(sessionA.state, .connected(serverStateHash: docA.stateHash))
        XCTAssertEqual(sessionB.state, .connected(serverStateHash: docB.stateHash))
    }
    #endif

    // MARK: - RM7c Red-First Tests (SW4: Swift 6 Strict Concurrency, ArcaEngineExecutor, Per-Block @Observable)

    @MainActor
    func testRM7cEngineExecutorNeverRunsOnMainThreadAcrossAllOperations() async throws {
        let docId = ArcaId(repeating: 0xC1)
        let scopeId = ArcaId(repeating: 0xC2)
        let actorA = try ArcaId(repeatingNonZero: 0xA1)
        let actorB = try ArcaId(repeatingNonZero: 0xB2)

        // 1. Document creation & root text creation run on off-main-thread ArcaEngineExecutor
        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let rootTextId = docA.primaryTextId

        // Verify ArcaObservableDocument exposes NO main-thread ArcaRuntimeHandle property
        let mirror = Mirror(reflecting: docA)
        for child in mirror.children {
            XCTAssertFalse(
                child.value is ArcaRuntimeHandle,
                "ArcaObservableDocument must not store ArcaRuntimeHandle on @MainActor (found \(child.label ?? "<unnamed>"))"
            )
        }

        // 2. Typing, formatting, block creation, field write, move, undo/redo
        _ = try await docA.insertTextAtSelection("Hello")
        try await docA.updateSelection(scalarRange: ArcaScalarRange(start: 0, end: 5))
        _ = try await docA.toggleMarkAtSelection(key: "core.bold", value: .bool(true))
        let paraA = try await docA.transact(undoable: true, commands: [.createParagraph(blockIndex: 0)])
        let headingB = try await docA.transact(undoable: true, commands: [.createHeading(level: 2, blockIndex: 1)])
        guard let blockAId = paraA.created.first(where: { $0.kind == .component })?.id,
              let blockBId = headingB.created.first(where: { $0.kind == .component })?.id else {
            XCTFail("Expected created component IDs")
            return
        }
        _ = try await docA.transactHostStep(
            .setField(componentId: blockBId, field: "level", key: nil, value: .set(.int(3)))
        )
        _ = try await docA.transactHostStep(
            .place(
                kind: .move,
                componentId: blockBId,
                target: .scopeRoot,
                before: .start,
                after: .component(blockAId)
            )
        )
        try await docA.closeUndoGroup()
        _ = try await docA.undo()
        _ = try await docA.redo()

        // 3. Snapshot export & snapshot load into second replica
        let snap = try await docA.snapshot()
        let docB = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: actorB,
            primaryTextId: rootTextId,
            documentId: docId,
            scopeId: scopeId
        )

        // 4. Remote change apply, replaceFromSnapshot, & ArcaRelaySyncSession handshake/catchUp
        let nextEdit = try await docA.insertText(textId: rootTextId, scalarIndex: 5, text: " World")
        _ = try await docB.applyRemoteChange(nextEdit.outboundChangeBytes)
        XCTAssertEqual(docB.primaryVisibleText, "Hello World")
        XCTAssertEqual(docA.stateHash, docB.stateHash)

        let postSnap = try await docA.snapshot()
        _ = try await docB.replaceFromSnapshot(
            snapshotBytes: postSnap.snapshotBlobBytes,
            expectedSnapshotStateHash: docA.stateHash
        )
        XCTAssertEqual(docB.stateHash, docA.stateHash)

        let handshakeInfo = try await docB.engine.relayHandshakeInfo()
        let expectedHash = docB.stateHash
        let syncSession = ArcaRelaySyncSession(
            sessionId: actorB,
            document: docB,
            reconnectPolicy: .disabled
        )
        defer { syncSession.disconnect() }
        let mockRelay = MockRelayTransport { data, mock in
            guard let frame = try? ArcaWireFrame.decode(data) else { return }
            if case .clientHello = frame.payload {
                mock.pushInboundFrame(
                    ArcaWireFrame(
                        frameType: .serverHello,
                        sessionId: actorB,
                        documentId: docId,
                        scopeId: scopeId,
                        requestId: frame.requestId,
                        payload: .serverHello(
                            maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                            presence: true,
                            artifacts: .executable,
                            stateHash: expectedHash,
                            officialRegistry: handshakeInfo.officialRegistrySha256,
                            stateProfiles: handshakeInfo.stateProfiles
                        )
                    )
                )
            }
        }
        try await syncSession.connect(transport: mockRelay)
        XCTAssertEqual(syncSession.state, .connected(serverStateHash: expectedHash))
        syncSession.disconnect()

        // 5. Assert every engine turn ran off the main thread
        let turnsA = await docA.engine.engineTurnCount
        let mainTurnsA = await docA.engine.mainThreadTurnCount
        let turnsB = await docB.engine.engineTurnCount
        let mainTurnsB = await docB.engine.mainThreadTurnCount

        XCTAssertGreaterThan(turnsA, 0)
        XCTAssertEqual(mainTurnsA, 0, "ArcaDocumentActor must NEVER run on Thread.isMainThread")
        XCTAssertGreaterThan(turnsB, 0)
        XCTAssertEqual(mainTurnsB, 0, "ArcaDocumentActor must NEVER run on Thread.isMainThread")

        try await docA.close()
        try await docB.close()
    }

    @MainActor
    func testRM7cPerBlockObservableIsolationZeroInvalidationsOnSiblingBlock() async throws {
        let docId = ArcaId(repeating: 0xC3)
        let scopeId = ArcaId(repeating: 0xC4)
        let actorId = try ArcaId(repeatingNonZero: 0xA3)

        let doc = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorId,
            primaryTextId: .zero
        )
        let resA = try await doc.transact(undoable: true, commands: [.createHeading(level: 1, blockIndex: 0)])
        let resB = try await doc.transact(undoable: true, commands: [.createHeading(level: 2, blockIndex: 1)])

        guard let blockAId = resA.created.first(where: { $0.kind == .component })?.id,
              let textAId = resA.created.first(where: { $0.kind == .text })?.id,
              let blockBId = resB.created.first(where: { $0.kind == .component })?.id else {
            XCTFail("Expected block and text IDs for blockA and blockB")
            return
        }

        guard let blockA = doc.block(id: blockAId),
              let blockB = doc.block(id: blockBId),
              let textA = blockA.primaryText,
              let textB = blockB.primaryText else {
            XCTFail("Expected ArcaBlockProjection and primaryText projections for both blocks")
            return
        }

        // Seed initial text on blockB so it is non-empty
        _ = try await doc.insertText(textId: textB.id, scalarIndex: 0, text: "Untouched B")
        XCTAssertEqual(textB.visibleText, "Untouched B")

        // Register Observation tracking on blockB (fields + primaryText.visibleText + marks)
        // and on blockA (fields + primaryText.visibleText + marks).
        let blockBFires = CounterBox()
        let blockAFires = CounterBox()

        func armBlockB() {
            withObservationTracking {
                _ = blockB.fields
                _ = blockB.primaryText?.visibleText
                _ = blockB.primaryText?.marks
                _ = blockB.revision
            } onChange: {
                blockBFires.increment()
            }
        }

        func armBlockAText() {
            withObservationTracking {
                _ = textA.visibleText
            } onChange: {
                blockAFires.increment()
            }
        }

        func armBlockAMarks() {
            withObservationTracking {
                _ = textA.marks
            } onChange: {
                blockAFires.increment()
            }
        }

        func armBlockAFields() {
            withObservationTracking {
                _ = blockA.fields
            } onChange: {
                blockAFires.increment()
            }
        }

        armBlockB()
        armBlockAText()
        _ = try await doc.insertText(textId: textAId, scalarIndex: 0, text: "Hello A")
        XCTAssertEqual(blockAFires.value, 1, "Mutating blockA text must invalidate blockA")
        XCTAssertEqual(blockBFires.value, 0, "Mutating blockA text must NOT invalidate blockB")
        XCTAssertTrue(doc.block(id: blockAId) === blockA, "Block projection identity must be updated in place")
        XCTAssertTrue(doc.block(id: blockBId) === blockB, "Sibling block projection identity must remain stable")

        armBlockAMarks()
        _ = try await doc.setMark(
            textId: textAId,
            startScalar: 0,
            endScalar: 5,
            key: "core.bold",
            value: .bool(true),
            boundary: .expanding
        )
        XCTAssertEqual(blockAFires.value, 2, "Mutating blockA marks must invalidate blockA")
        XCTAssertEqual(blockBFires.value, 0, "Mutating blockA marks must NOT invalidate blockB")

        armBlockAFields()
        _ = try await doc.transactHostStep(
            .setField(componentId: blockAId, field: "level", key: nil, value: .set(.int(3)))
        )
        XCTAssertEqual(blockAFires.value, 3, "Mutating blockA fields must invalidate blockA")
        XCTAssertEqual(blockBFires.value, 0, "Mutating blockA fields must NOT invalidate blockB")

        XCTAssertEqual(textA.visibleText, "Hello A")
        XCTAssertEqual(textA.marks.count, 1)
        XCTAssertEqual(blockA.fields["level"], .value(.int(3)))
        XCTAssertEqual(textB.visibleText, "Untouched B")

        try await doc.close()
    }

    // MARK: - RM7d Red-First Tests (SW3, SW5, SW6: 14 Marks, 4 Inlines, Real Comments, AppKit+UIKit Editors, UndoManager)

    @MainActor
    func testRM7dAll14CatalogMarksAndClearMarkAcrossLoadResyncAndIncrementalPatches() async throws {
        let docId = ArcaId(repeating: 0xD1)
        let scopeId = ArcaId(repeating: 0xD2)
        let actorA = try ArcaId(repeatingNonZero: 0xD3)
        let actorB = try ArcaId(repeatingNonZero: 0xD4)

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let textId = docA.primaryTextId

        // 14 distinct 4-scalar segments ("0000".."1313", total 56 scalars)
        let segments = (0..<14).map { String(format: "%02dxx", $0) }
        let fullText = segments.joined()
        _ = try await docA.insertText(textId: textId, scalarIndex: 0, text: fullText)

        #if canImport(AppKit)
        let storageA = NSTextStorage()
        let lmA = NSLayoutManager()
        storageA.addLayoutManager(lmA)
        let tcA = NSTextContainer(containerSize: NSSize(width: 600, height: 1000))
        lmA.addTextContainer(tcA)
        let editorA = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: tcA)
        editorA.attach(to: docA)
        #elseif canImport(UIKit)
        let editorA = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        editorA.attach(to: docA)
        #endif

        let markSpecs: [(String, ArcaMarkValue)] = [
            ("core.bold", .bool(true)),
            ("core.italic", .bool(true)),
            ("core.underline", .bool(true)),
            ("core.strikethrough", .bool(true)),
            ("core.code", .bool(true)),
            ("core.kbd", .bool(true)),
            ("core.subscript", .bool(true)),
            ("core.superscript", .bool(true)),
            ("core.highlight", .bool(true)),
            ("core.color", .text("#cc3300")),
            ("core.background-color", .text("#224466")),
            ("core.font-size", .text("24px")),
            ("core.font-family", .text("Georgia, serif")),
            ("core.link", .map([("url", .text("https://arcanine.dev/docs"))])),
        ]

        // Apply all 14 catalog marks incrementally so .marksChanged updates the attached native editor
        for (idx, spec) in markSpecs.enumerated() {
            let start = UInt64(idx * 4)
            let end = start + 4
            _ = try await docA.setMark(
                textId: textId,
                startScalar: start,
                endScalar: end,
                key: spec.0,
                value: spec.1,
                boundary: .expanding
            )
        }
        // Also test highlight + explicit background-color coexistence on segment 8 (core.highlight)
        // and bold + italic composability on segment 0 (core.bold)
        _ = try await docA.setMark(
            textId: textId,
            startScalar: 0,
            endScalar: 4,
            key: "core.italic",
            value: .bool(true),
            boundary: .expanding
        )

        func verifyAll14Marks(
            in nsAttr: NSAttributedString,
            swiftUIAttr: AttributedString,
            spans: [ArcaVisualMarkSpan],
            context: String
        ) throws {
            XCTAssertGreaterThanOrEqual(spans.count, 14, context)
            XCTAssertEqual(nsAttr.string, fullText, context)

            // 0: core.bold + core.italic composable
            let attrs0 = nsAttr.attributes(at: 0, effectiveRange: nil)
            let font0 = try XCTUnwrap(attrs0[.font] as? ArcaPlatformFont, context)
            #if canImport(AppKit)
            XCTAssertTrue(font0.fontDescriptor.symbolicTraits.contains(.bold), "\(context): core.bold")
            XCTAssertTrue(font0.fontDescriptor.symbolicTraits.contains(.italic), "\(context): composable core.italic")
            #elseif canImport(UIKit)
            XCTAssertTrue(font0.fontDescriptor.symbolicTraits.contains(.traitBold), "\(context): core.bold")
            XCTAssertTrue(font0.fontDescriptor.symbolicTraits.contains(.traitItalic), "\(context): composable core.italic")
            #endif

            // 1: core.italic
            let attrs1 = nsAttr.attributes(at: 4, effectiveRange: nil)
            let font1 = try XCTUnwrap(attrs1[.font] as? ArcaPlatformFont, context)
            #if canImport(AppKit)
            XCTAssertTrue(font1.fontDescriptor.symbolicTraits.contains(.italic), "\(context): core.italic")
            XCTAssertFalse(font1.fontDescriptor.symbolicTraits.contains(.bold), "\(context): core.italic must not be bold")
            #elseif canImport(UIKit)
            XCTAssertTrue(font1.fontDescriptor.symbolicTraits.contains(.traitItalic), "\(context): core.italic")
            XCTAssertFalse(font1.fontDescriptor.symbolicTraits.contains(.traitBold), "\(context): core.italic must not be bold")
            #endif

            // 2: core.underline
            let attrs2 = nsAttr.attributes(at: 8, effectiveRange: nil)
            XCTAssertEqual(attrs2[.underlineStyle] as? Int, NSUnderlineStyle.single.rawValue, "\(context): core.underline")

            // 3: core.strikethrough
            let attrs3 = nsAttr.attributes(at: 12, effectiveRange: nil)
            XCTAssertEqual(attrs3[.strikethroughStyle] as? Int, NSUnderlineStyle.single.rawValue, "\(context): core.strikethrough")

            // 4: core.code
            let attrs4 = nsAttr.attributes(at: 16, effectiveRange: nil)
            XCTAssertEqual(attrs4[.arcaInlineCode] as? Bool, true, "\(context): core.code key")
            XCTAssertNotNil(attrs4[.backgroundColor], "\(context): core.code background")

            // 5: core.kbd (distinct from core.code)
            let attrs5 = nsAttr.attributes(at: 20, effectiveRange: nil)
            XCTAssertEqual(attrs5[.arcaKbd] as? Bool, true, "\(context): core.kbd key")
            XCTAssertNotNil(attrs5[.backgroundColor], "\(context): core.kbd background")
            XCTAssertNotEqual(
                attrs4[.backgroundColor] as? ArcaPlatformColor,
                attrs5[.backgroundColor] as? ArcaPlatformColor,
                "\(context): core.kbd background must differ from core.code"
            )

            // 6: core.subscript
            let attrs6 = nsAttr.attributes(at: 24, effectiveRange: nil)
            let subBaseline = try XCTUnwrap(attrs6[.baselineOffset] as? Double ?? (attrs6[.baselineOffset] as? CGFloat).map(Double.init), "\(context): core.subscript baseline")
            XCTAssertLessThan(subBaseline, 0, "\(context): core.subscript baseline must be negative")

            // 7: core.superscript
            let attrs7 = nsAttr.attributes(at: 28, effectiveRange: nil)
            let supBaseline = try XCTUnwrap(attrs7[.baselineOffset] as? Double ?? (attrs7[.baselineOffset] as? CGFloat).map(Double.init), "\(context): core.superscript baseline")
            XCTAssertGreaterThan(supBaseline, 0, "\(context): core.superscript baseline must be positive")

            // 8: core.highlight
            let attrs8 = nsAttr.attributes(at: 32, effectiveRange: nil)
            XCTAssertEqual(attrs8[.arcaHighlight] as? Bool, true, "\(context): core.highlight key")
            XCTAssertNotNil(attrs8[.backgroundColor], "\(context): core.highlight background")

            // 9: core.color (#cc3300)
            let attrs9 = nsAttr.attributes(at: 36, effectiveRange: nil)
            let fg9 = try XCTUnwrap(attrs9[.foregroundColor] as? ArcaPlatformColor, "\(context): core.color")
            XCTAssertNotEqual(fg9, ArcaRichTextAttributes.defaultForegroundColor, "\(context): core.color must override default")

            // 10: core.background-color (#224466)
            let attrs10 = nsAttr.attributes(at: 40, effectiveRange: nil)
            XCTAssertNotNil(attrs10[.backgroundColor] as? ArcaPlatformColor, "\(context): core.background-color")

            // 11: core.font-size (24px)
            let attrs11 = nsAttr.attributes(at: 44, effectiveRange: nil)
            let font11 = try XCTUnwrap(attrs11[.font] as? ArcaPlatformFont, "\(context): core.font-size")
            XCTAssertEqual(font11.pointSize, 24, accuracy: 0.5, "\(context): core.font-size")

            // 12: core.font-family (Georgia)
            let attrs12 = nsAttr.attributes(at: 48, effectiveRange: nil)
            let font12 = try XCTUnwrap(attrs12[.font] as? ArcaPlatformFont, "\(context): core.font-family")
            #if canImport(AppKit)
            let family12 = font12.familyName ?? ""
            #elseif canImport(UIKit)
            let family12 = font12.familyName
            #endif
            XCTAssertTrue(
                family12.localizedCaseInsensitiveContains("Georgia")
                    || font12.fontName.localizedCaseInsensitiveContains("Georgia"),
                "\(context): expected Georgia family, got \(font12.fontName)"
            )

            // 13: core.link
            let attrs13 = nsAttr.attributes(at: 52, effectiveRange: nil)
            XCTAssertEqual(attrs13[.link] as? URL, URL(string: "https://arcanine.dev/docs"), "\(context): core.link")
            XCTAssertEqual(attrs13[.underlineStyle] as? Int, NSUnderlineStyle.single.rawValue, "\(context): core.link underline")

            // SwiftUI AttributedString parity checks
            let linkRuns = swiftUIAttr.runs.filter { $0.link == URL(string: "https://arcanine.dev/docs") }
            XCTAssertEqual(linkRuns.count, 1, "\(context): SwiftUI AttributedString link run")
            let strikeRuns = swiftUIAttr.runs.filter { $0.strikethroughStyle == .single }
            XCTAssertFalse(strikeRuns.isEmpty, "\(context): SwiftUI AttributedString strikethrough")
            let subRuns = swiftUIAttr.runs.filter { ($0.baselineOffset ?? 0) < 0 }
            XCTAssertFalse(subRuns.isEmpty, "\(context): SwiftUI AttributedString subscript")
            let supRuns = swiftUIAttr.runs.filter { ($0.baselineOffset ?? 0) > 0 }
            XCTAssertFalse(supRuns.isEmpty, "\(context): SwiftUI AttributedString superscript")
        }

        // 1. Verify on incremental .marksChanged inside live editorA storage + AttributedString
        let textProjA = try XCTUnwrap(docA.text(id: textId))
        let swiftUIAttrA = ArcaRichTextAttributes.attributedString(
            visibleText: textProjA.visibleText,
            marks: textProjA.marks,
            inlines: textProjA.inlines
        )
        let spansA = ArcaRichTextAttributes.visualMarkSpans(
            visibleText: textProjA.visibleText,
            marks: textProjA.marks
        )
        #if canImport(AppKit)
        try verifyAll14Marks(in: try XCTUnwrap(editorA.textStorage), swiftUIAttr: swiftUIAttrA, spans: spansA, context: "incremental-editorA")
        #elseif canImport(UIKit)
        try verifyAll14Marks(in: editorA.textStorage, swiftUIAttr: swiftUIAttrA, spans: spansA, context: "incremental-editorA")
        #endif

        // 2. Verify on initial snapshot load (fromSnapshot) + fresh attached editor
        let snap = try await docA.snapshot()
        let docB = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: actorB,
            primaryTextId: textId,
            documentId: docId,
            scopeId: scopeId
        )
        #if canImport(AppKit)
        let storageB = NSTextStorage()
        let lmB = NSLayoutManager()
        storageB.addLayoutManager(lmB)
        let tcB = NSTextContainer(containerSize: NSSize(width: 600, height: 1000))
        lmB.addTextContainer(tcB)
        let editorB = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: tcB)
        editorB.attach(to: docB)
        #elseif canImport(UIKit)
        let editorB = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        editorB.attach(to: docB)
        #endif
        let textProjB = try XCTUnwrap(docB.text(id: textId))
        let swiftUIAttrB = ArcaRichTextAttributes.attributedString(
            visibleText: textProjB.visibleText,
            marks: textProjB.marks,
            inlines: textProjB.inlines
        )
        let spansB = ArcaRichTextAttributes.visualMarkSpans(visibleText: textProjB.visibleText, marks: textProjB.marks)
        #if canImport(AppKit)
        try verifyAll14Marks(in: try XCTUnwrap(editorB.textStorage), swiftUIAttr: swiftUIAttrB, spans: spansB, context: "fromSnapshot-editorB")
        #elseif canImport(UIKit)
        try verifyAll14Marks(in: editorB.textStorage, swiftUIAttr: swiftUIAttrB, spans: spansB, context: "fromSnapshot-editorB")
        #endif

        // 3. Verify clearMark cleanly removes attributes (NOT painting bold accent!) on incremental patch AND replaceFromSnapshot
        _ = try await docA.clearMark(textId: textId, startScalar: 0, endScalar: 4, key: "core.bold", boundary: .expanding)
        _ = try await docA.clearMark(textId: textId, startScalar: 8, endScalar: 12, key: "core.underline", boundary: .expanding)
        _ = try await docA.clearMark(textId: textId, startScalar: 52, endScalar: 56, key: "core.link", boundary: .expanding)

        #if canImport(AppKit)
        let postClearStorageA = try XCTUnwrap(editorA.textStorage)
        let postBoldFont = try XCTUnwrap(postClearStorageA.attribute(.font, at: 0, effectiveRange: nil) as? NSFont)
        XCTAssertFalse(postBoldFont.fontDescriptor.symbolicTraits.contains(.bold), "clearMark must remove core.bold")
        XCTAssertTrue(postBoldFont.fontDescriptor.symbolicTraits.contains(.italic), "clearing core.bold must preserve core.italic")
        #elseif canImport(UIKit)
        let postClearStorageA = editorA.textStorage
        let postBoldFont = try XCTUnwrap(postClearStorageA.attribute(.font, at: 0, effectiveRange: nil) as? UIFont)
        XCTAssertFalse(postBoldFont.fontDescriptor.symbolicTraits.contains(.traitBold), "clearMark must remove core.bold")
        XCTAssertTrue(postBoldFont.fontDescriptor.symbolicTraits.contains(.traitItalic), "clearing core.bold must preserve core.italic")
        #endif
        XCTAssertNil(postClearStorageA.attribute(.underlineStyle, at: 8, effectiveRange: nil), "clearMark must remove core.underline")
        XCTAssertNil(postClearStorageA.attribute(.link, at: 52, effectiveRange: nil), "clearMark must remove core.link")

        // Also test .bool(false) ignored cleanly by ArcaRichTextAttributes directly
        let falseMarkAttr = ArcaRichTextAttributes.nsAttributedString(
            visibleText: "Plain",
            marks: [ArcaMarkRangeView(key: "core.bold", range: ArcaScalarRange(start: 0, end: 5), value: .bool(false))],
            inlines: []
        )
        let falseFont = try XCTUnwrap(falseMarkAttr.attribute(.font, at: 0, effectiveRange: nil) as? ArcaPlatformFont)
        #if canImport(AppKit)
        XCTAssertFalse(falseFont.fontDescriptor.symbolicTraits.contains(.bold))
        #elseif canImport(UIKit)
        XCTAssertFalse(falseFont.fontDescriptor.symbolicTraits.contains(.traitBold))
        #endif

        // 4. Verify replaceFromSnapshot updates marks cleanly on editorB
        let snapCleared = try await docA.snapshot()
        _ = try await docB.replaceFromSnapshot(
            snapshotBytes: snapCleared.snapshotBlobBytes,
            expectedSnapshotStateHash: docA.stateHash
        )
        #if canImport(AppKit)
        let resyncStorageB = try XCTUnwrap(editorB.textStorage)
        #elseif canImport(UIKit)
        let resyncStorageB = editorB.textStorage
        #endif
        XCTAssertNil(resyncStorageB.attribute(.underlineStyle, at: 8, effectiveRange: nil))
        XCTAssertNil(resyncStorageB.attribute(.link, at: 52, effectiveRange: nil))
        XCTAssertEqual(resyncStorageB.attribute(.arcaHighlight, at: 32, effectiveRange: nil) as? Bool, true)

        try await docA.close()
        try await docB.close()
    }

    @MainActor
    func testRM7dInlineVoidAtomsAttachmentAndUtf16OffsetInvariance() async throws {
        let docId = ArcaId(repeating: 0xD5)
        let scopeId = ArcaId(repeating: 0xD6)
        let actorA = try ArcaId(repeatingNonZero: 0xD7)
        let actorB = try ArcaId(repeatingNonZero: 0xD8)

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let textId = docA.primaryTextId
        // Prefix with a 7-scalar / 11-UTF-16-unit ZWJ emoji to prove UTF-16 <-> scalar mapping invariance
        _ = try await docA.insertText(textId: textId, scalarIndex: 0, text: "A👨‍👩‍👧‍👦Z")

        #if canImport(AppKit)
        let storageA = NSTextStorage()
        let lmA = NSLayoutManager()
        storageA.addLayoutManager(lmA)
        let tcA = NSTextContainer(containerSize: NSSize(width: 600, height: 1000))
        lmA.addTextContainer(tcA)
        let editorA = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: tcA)
        editorA.attach(to: docA)
        #elseif canImport(UIKit)
        let editorA = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        editorA.attach(to: docA)
        #endif

        // Insert all 4 inline atom kinds right after "A👨‍👩‍👧‍👦" (scalar index 8)
        _ = try await docA.insertMention(textId: textId, scalarIndex: 8, ref: "user:alice", label: "Alice")
        _ = try await docA.insertDate(textId: textId, scalarIndex: 9, value: "2026-11-26")
        _ = try await docA.insertInlineEquation(textId: textId, scalarIndex: 10, tex: "E=mc^2")
        _ = try await docA.insertFootnoteReference(textId: textId, scalarIndex: 11, identifier: "fn-1")

        // "A" (1 u16) + "👨‍👩‍👧‍👦" (11 u16) + 4 x U+FFFC (4 u16) + "Z" (1 u16) = 17 UTF-16 code units, 13 scalars
        XCTAssertEqual(docA.primaryTextBuffer.totalScalarCount, 13)
        XCTAssertEqual(docA.primaryTextBuffer.totalUtf16Count, 17)
        XCTAssertEqual(editorA.fullTextReplacementsCount, 1, "Incremental inline insertions must not trigger full text replacement")

        func verifyInlines(in storage: NSTextStorage, context: String) throws {
            XCTAssertEqual(storage.length, 17, "\(context): storage length must remain 17 UTF-16 units")
            let expected: [(Int, ArcaInlineKind, String)] = [
                (12, .mention, "Alice"),
                (13, .date, "2026-11-26"),
                (14, .inlineEquation, "E=mc^2"),
                (15, .footnoteReference, "fn-1"),
            ]
            for (utf16Loc, kind, token) in expected {
                let ch = (storage.string as NSString).character(at: utf16Loc)
                XCTAssertEqual(ch, 0xFFFC, "\(context): scalar at UTF-16 \(utf16Loc) must remain U+FFFC")
                let att = try XCTUnwrap(
                    storage.attribute(.attachment, at: utf16Loc, effectiveRange: nil) as? ArcaInlineAtomAttachment,
                    "\(context): expected ArcaInlineAtomAttachment for \(kind.rawValue)"
                )
                XCTAssertEqual(att.kind, kind, context)
                XCTAssertTrue(att.displayLabel.contains(token), "\(context): label '\(att.displayLabel)' must contain '\(token)'")
                XCTAssertEqual(storage.attribute(.arcaInlineAtomKind, at: utf16Loc, effectiveRange: nil) as? String, kind.rawValue)
                XCTAssertEqual(storage.attribute(.arcaInlineAtomLabel, at: utf16Loc, effectiveRange: nil) as? String, att.displayLabel)
            }
            // Trailing "Z" must still be at UTF-16 index 16 with no attachment
            XCTAssertEqual((storage.string as NSString).character(at: 16), 0x005A, context)
            XCTAssertNil(storage.attribute(.attachment, at: 16, effectiveRange: nil), context)
        }

        #if canImport(AppKit)
        try verifyInlines(in: try XCTUnwrap(editorA.textStorage), context: "incremental-inlineChanged")
        #elseif canImport(UIKit)
        try verifyInlines(in: editorA.textStorage, context: "incremental-inlineChanged")
        #endif

        // Verify on initial snapshot load (fromSnapshot)
        let snap = try await docA.snapshot()
        let docB = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: actorB,
            primaryTextId: textId,
            documentId: docId,
            scopeId: scopeId
        )
        #if canImport(AppKit)
        let storageB = NSTextStorage()
        let lmB = NSLayoutManager()
        storageB.addLayoutManager(lmB)
        let tcB = NSTextContainer(containerSize: NSSize(width: 600, height: 1000))
        lmB.addTextContainer(tcB)
        let editorB = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 600, height: 400), textContainer: tcB)
        editorB.attach(to: docB)
        try verifyInlines(in: try XCTUnwrap(editorB.textStorage), context: "fromSnapshot")
        #elseif canImport(UIKit)
        let editorB = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        editorB.attach(to: docB)
        try verifyInlines(in: editorB.textStorage, context: "fromSnapshot")
        #endif

        try await docA.close()
        try await docB.close()
    }

    @MainActor
    func testRM7dRealCommentThreadsOnSnapshotResyncAndLiveRemoteChanges() async throws {
        let docId = ArcaId(repeating: 0xD9)
        let scopeId = ArcaId(repeating: 0xDA)
        let actorA = try ArcaId(repeatingNonZero: 0xDB)
        let actorB = try ArcaId(repeatingNonZero: 0xDC)
        let actorC = try ArcaId(repeatingNonZero: 0xDD)

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorA
        )
        let textId = docA.primaryTextId
        let createChange = docA.drainOutboundChanges()

        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorB,
            primaryTextId: textId
        )
        _ = try await docB.applyRemoteChanges(createChange)

        let seedCommit = try await docA.insertText(textId: textId, scalarIndex: 0, text: "Review this sentence carefully.")
        _ = try await docB.applyRemoteChange(seedCommit.outboundChangeBytes)

        // 1. Create comment on A and replicate to B via remote .commentChanged
        try await docA.updateSelection(scalarRange: ArcaScalarRange(start: 7, end: 20))
        let commentCommit = try await docA.addCommentOnSelection(body: "Clarify phrasing here", author: "alice")
        let commentId = try XCTUnwrap(commentCommit.created.first(where: { $0.kind == .comment })?.id)

        XCTAssertEqual(docA.comments[commentId]?.status, .open)
        XCTAssertEqual(docA.comments[commentId]?.createdBy, .text("alice"))
        XCTAssertEqual(docA.comments[commentId]?.quotedContext, "this sentence")
        XCTAssertEqual(docA.comments[commentId]?.messages.map(\.body), ["Clarify phrasing here"])
        XCTAssertEqual(docA.commentBodies[commentId], "Clarify phrasing here")

        _ = try await docB.applyRemoteChange(commentCommit.outboundChangeBytes)
        XCTAssertEqual(docB.comments[commentId]?.status, .open)
        XCTAssertEqual(docB.comments[commentId]?.createdBy, .text("alice"))
        XCTAssertEqual(docB.comments[commentId]?.quotedContext, "this sentence")
        XCTAssertEqual(docB.comments[commentId]?.messages.map(\.body), ["Clarify phrasing here"])
        XCTAssertEqual(docB.commentBodies[commentId], "Clarify phrasing here")

        // 2. Remote appendComment + setCommentStatus(.resolved)
        let replyCommit = try await docB.appendComment(commentId: commentId, body: "Updated and tightened", author: "bob")
        let resolveCommit = try await docB.setCommentStatus(commentId: commentId, status: .resolved)

        _ = try await docA.applyRemoteChanges([replyCommit.outboundChangeBytes, resolveCommit.outboundChangeBytes])
        let threadOnA = try XCTUnwrap(docA.comments[commentId])
        XCTAssertEqual(threadOnA.status, .resolved)
        XCTAssertEqual(threadOnA.messages.count, 2)
        XCTAssertEqual(threadOnA.messages.map(\.body), ["Clarify phrasing here", "Updated and tightened"])
        XCTAssertEqual(threadOnA.messages.map(\.author), [.text("alice"), .text("bob")])
        XCTAssertEqual(docA.commentBodies[commentId], "Clarify phrasing here")

        // 3. Verify fromSnapshot populates full ArcaCommentView + commentBodies
        let snap = try await docA.snapshot()
        let docC = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: actorC,
            primaryTextId: textId,
            documentId: docId,
            scopeId: scopeId
        )
        let threadOnC = try XCTUnwrap(docC.comments[commentId])
        XCTAssertEqual(threadOnC.status, .resolved)
        XCTAssertEqual(threadOnC.quotedContext, "this sentence")
        XCTAssertEqual(threadOnC.messages.map(\.body), ["Clarify phrasing here", "Updated and tightened"])
        XCTAssertEqual(docC.commentBodies[commentId], "Clarify phrasing here")

        // 4. Verify replaceFromSnapshot refreshes reopened status & new reply
        let reopenCommit = try await docA.setCommentStatus(commentId: commentId, status: .open)
        _ = try await docB.applyRemoteChange(reopenCommit.outboundChangeBytes)
        let snapReopened = try await docA.snapshot()
        _ = try await docC.replaceFromSnapshot(
            snapshotBytes: snapReopened.snapshotBlobBytes,
            expectedSnapshotStateHash: docA.stateHash
        )
        XCTAssertEqual(docC.comments[commentId]?.status, .open)
        XCTAssertEqual(docC.comments[commentId]?.messages.count, 2)
        XCTAssertEqual(docC.commentBodies[commentId], "Clarify phrasing here")

        try await docA.close()
        try await docB.close()
        try await docC.close()
    }

    @MainActor
    func testRM7dUndoManagerIntegrationGroupingAndFailurePreservation() async throws {
        let docId = ArcaId(repeating: 0xDE)
        let scopeId = ArcaId(repeating: 0xDF)
        let actorId = try ArcaId(repeatingNonZero: 0xE1)

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorId
        )
        let textId = doc.primaryTextId
        // Short grouping window for deterministic fast tests (80ms)
        doc.undoGroupingIntervalNanoseconds = 80_000_000

        let undoManager = UndoManager()
        doc.bindUndoManager(undoManager)

        // 1. Rapid adjacent typing coalesces into ONE undoManager.undo() step
        _ = try await doc.insertTextAtSelection("a")
        _ = try await doc.insertTextAtSelection("b")
        _ = try await doc.insertTextAtSelection("c")
        XCTAssertEqual(doc.primaryVisibleText, "abc")
        XCTAssertTrue(undoManager.canUndo)
        XCTAssertFalse(undoManager.canRedo)

        // Wait past the 80ms grouping window so the debounce timer closes group 1
        try await Task.sleep(nanoseconds: 150_000_000)

        // 2. Second typing burst after pause forms a distinct undo group
        _ = try await doc.insertTextAtSelection("d")
        _ = try await doc.insertTextAtSelection("e")
        XCTAssertEqual(doc.primaryVisibleText, "abcde")

        // Undo group 2 -> "abc"
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "abc")
        XCTAssertTrue(undoManager.canUndo)
        XCTAssertTrue(undoManager.canRedo)

        // Redo group 2 -> "abcde"
        undoManager.redo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "abcde")

        // 3. Explicit closeUndoGroup splits groups immediately even without waiting
        _ = try await doc.insertTextAtSelection("f")
        try await doc.closeUndoGroup()
        _ = try await doc.insertTextAtSelection("g")
        XCTAssertEqual(doc.primaryVisibleText, "abcdefg")
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "abcdef")

        // 4. Deletion, mark, component creation, field write, and move all undo & redo via UndoManager
        _ = try await doc.deleteText(textId: textId, startScalar: 0, endScalar: 3)
        XCTAssertEqual(doc.primaryVisibleText, "def")
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "abcdef")
        undoManager.redo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "def")

        _ = try await doc.setMark(textId: textId, startScalar: 0, endScalar: 3, key: "core.bold", value: .bool(true))
        XCTAssertEqual(doc.text(id: textId)?.marks.count, 1)
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertTrue(doc.text(id: textId)?.marks.isEmpty ?? false)
        undoManager.redo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.text(id: textId)?.marks.count, 1)

        let h1Outcome = try await doc.transact(undoable: true, commands: [.createHeading(level: 1, blockIndex: 0)])
        let h2Outcome = try await doc.transact(undoable: true, commands: [.createHeading(level: 2, blockIndex: 1)])
        let h1 = try XCTUnwrap(h1Outcome.created.first(where: { $0.kind == .component })?.id)
        let h2 = try XCTUnwrap(h2Outcome.created.first(where: { $0.kind == .component })?.id)
        XCTAssertEqual(doc.rootChildren, [h1, h2])

        _ = try await doc.transactHostStep(.setField(componentId: h1, field: "level", key: nil, value: .set(.int(3))))
        XCTAssertEqual(doc.block(id: h1)?.fields["level"], .value(.int(3)))

        _ = try await doc.transactHostStep(
            .place(kind: .move, componentId: h2, target: .scopeRoot, before: .start, after: .component(h1))
        )
        XCTAssertEqual(doc.rootChildren, [h2, h1])

        // Undo & redo move through UndoManager
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren, [h1, h2])
        undoManager.redo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren, [h2, h1])
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren, [h1, h2])

        // Undo field write through UndoManager
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.block(id: h1)?.fields["level"], .value(.int(1)))

        // Undo component creation through UndoManager
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren, [h1])

        // 5. Preserves stack state when undo fails (e.g. closed runtime)
        try await doc.engine.close()
        let failuresBefore = doc.inputFailureCount
        XCTAssertTrue(undoManager.canUndo)
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.inputFailureCount, failuresBefore + 1)
        XCTAssertTrue(undoManager.canUndo, "Failed undo must preserve UndoManager stack availability")
    }

    @MainActor
    func testRM7dCrossPlatformNativeEditorTypingIMESelectionAndUndoManager() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xE2),
            scopeId: ArcaId(repeating: 0xE3),
            actorId: try ArcaId(repeatingNonZero: 0xE4)
        )
        let textId = doc.primaryTextId
        let undoManager = UndoManager()
        doc.bindUndoManager(undoManager)

        // Verify cross-platform SwiftUI representable initializer compiles identically on macOS and iOS
        let representable = ArcaNativeTextEditor(document: doc)
        XCTAssertTrue(representable.document === doc)

        #if canImport(AppKit)
        let storage = NSTextStorage()
        let lm = NSLayoutManager()
        storage.addLayoutManager(lm)
        let tc = NSTextContainer(containerSize: NSSize(width: 500, height: 800))
        lm.addTextContainer(tc)
        let editor = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 500, height: 300), textContainer: tc)
        editor.attach(to: doc)
        XCTAssertTrue(editor.undoManager === undoManager)

        editor.insertText("Hello", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(editor.string, "Hello")

        // IME marked text does not emit durable CRDT ops
        let outboundBefore = doc.outboundChanges.count
        editor.setMarkedText("nihao", selectedRange: NSRange(location: 5, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertTrue(editor.hasMarkedText())
        XCTAssertEqual(doc.outboundChanges.count, outboundBefore)
        XCTAssertEqual(doc.primaryVisibleText, "Hello")

        editor.insertText("你好", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertFalse(editor.hasMarkedText())
        XCTAssertEqual(doc.primaryVisibleText, "Hello你好")
        XCTAssertEqual(editor.string, "Hello你好")
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 7, end: 7))

        _ = try await doc.setMark(textId: textId, startScalar: 0, endScalar: 5, key: "core.underline", value: .bool(true))
        XCTAssertEqual(storage.attribute(.underlineStyle, at: 0, effectiveRange: nil) as? Int, NSUnderlineStyle.single.rawValue)
        #elseif canImport(UIKit)
        let editor = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        editor.attach(to: doc)
        XCTAssertTrue(editor.undoManager === undoManager)
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)

        // Typing via UIKit insertText
        editor.insertText("Hello")
        await doc.flushPendingUIEdits()
        XCTAssertEqual(editor.text, "Hello")
        XCTAssertEqual(doc.primaryVisibleText, "Hello")
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)

        // IME marked text does not emit durable CRDT ops
        let outboundBefore = doc.outboundChanges.count
        editor.setMarkedText("nihao", selectedRange: NSRange(location: 5, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertTrue(editor.hasActiveMarkedText)
        XCTAssertEqual(doc.outboundChanges.count, outboundBefore)
        XCTAssertEqual(doc.primaryVisibleText, "Hello")

        // Commit IME atomically
        editor.insertText("你好")
        await doc.flushPendingUIEdits()
        XCTAssertFalse(editor.hasActiveMarkedText)
        XCTAssertEqual(doc.outboundChanges.count, outboundBefore + 1)
        XCTAssertEqual(doc.primaryVisibleText, "Hello你好")
        XCTAssertEqual(editor.text, "Hello你好")
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 7, end: 7))

        // Selection sync from UIKit delegate
        editor.selectedRange = NSRange(location: 1, length: 4)
        editor.textViewDidChangeSelection(editor)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 1, end: 5))

        // Real mark rendering on incremental .marksChanged
        _ = try await doc.setMark(textId: textId, startScalar: 0, endScalar: 5, key: "core.underline", value: .bool(true))
        XCTAssertEqual(editor.textStorage.attribute(.underlineStyle, at: 0, effectiveRange: nil) as? Int, NSUnderlineStyle.single.rawValue)

        // Inline atom attachment preserves UTF-16 length invariance
        _ = try await doc.insertMention(textId: textId, scalarIndex: 7, ref: "user:bob", label: "Bob")
        XCTAssertEqual(editor.textStorage.length, 8)
        XCTAssertTrue(editor.textStorage.attribute(.attachment, at: 7, effectiveRange: nil) is ArcaInlineAtomAttachment)
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)
        #endif

        try await doc.close()
    }

    // MARK: - RM7 Adversarial Review Fix Pass Red-First Regression Suite (B1-B2, M1-M8, m2-m4)

    func testRM7FixM2SubcodeErrorCodeParityAcrossRealCAbi() throws {
        // 1. Verify additive C header subcode macros for status 2 and status 12.
        XCTAssertEqual(ARCA_SUBCODE_ID_INVALID_LENGTH, 0)
        XCTAssertEqual(ARCA_SUBCODE_ID_INVALID_HEX_LENGTH, 1)
        XCTAssertEqual(ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER, 2)
        XCTAssertEqual(ARCA_SUBCODE_STALE_TRANSACTION, 0)
        XCTAssertEqual(ARCA_SUBCODE_STALE_PRECONDITION_FAILED, 1)
        XCTAssertEqual(ARCA_SUBCODE_STALE_DOCUMENT_SEALED, 2)

        // 2. Real FFI StaleTransaction (12, 0) from concurrent mutation while tx open.
        let rt = try ArcaRuntimeHandle(
            documentId: ArcaId(repeating: 0xF1),
            scopeId: ArcaId(repeating: 0xF2),
            actorId: try ArcaId(repeatingNonZero: 0xF3)
        )
        defer { do { try rt.close() } catch {} }
        let (rootText, _) = try createRootText(rt)
        let tx = try rt.beginTransaction(undoable: true)
        _ = try rt.executeCommand(txHandle: tx, command: .insertText(textId: rootText, scalarIndex: 0, text: "a"))
        _ = try rt.insertText(textId: rootText, scalarIndex: 0, text: "concurrent")
        do {
            _ = try rt.commitTransaction(txHandle: tx)
            XCTFail("Expected StaleTransaction")
        } catch ArcaError.abiError(let detail) {
            XCTAssertEqual(detail.status, ARCA_STATUS_STALE_TRANSACTION)
            XCTAssertEqual(detail.subcode, ARCA_SUBCODE_STALE_TRANSACTION)
            XCTAssertEqual(detail.code, "StaleTransaction")
            XCTAssertEqual(ArcaError.abiError(detail).code, "StaleTransaction")
        }

        // 3. Real C ABI codeName/message strings paired with additive subcodes report exact codes.
        let staleName = arca_status_code_name(ARCA_STATUS_STALE_TRANSACTION).map { String(cString: $0) } ?? ""
        let staleMsg = arca_status_message(ARCA_STATUS_STALE_TRANSACTION).map { String(cString: $0) } ?? ""
        let precondDetail = ArcaErrorDetailInfo(
            status: ARCA_STATUS_STALE_TRANSACTION,
            codeName: staleName,
            message: staleMsg,
            subcode: ARCA_SUBCODE_STALE_PRECONDITION_FAILED,
            primaryValue: 0,
            secondaryValue: 0
        )
        let sealedDetail = ArcaErrorDetailInfo(
            status: ARCA_STATUS_STALE_TRANSACTION,
            codeName: staleName,
            message: staleMsg,
            subcode: ARCA_SUBCODE_STALE_DOCUMENT_SEALED,
            primaryValue: 0,
            secondaryValue: 0
        )
        XCTAssertEqual(precondDetail.code, "PreconditionFailed")
        XCTAssertEqual(ArcaError.abiError(precondDetail).code, "PreconditionFailed")
        XCTAssertEqual(sealedDetail.code, "DocumentSealed")
        XCTAssertEqual(ArcaError.abiError(sealedDetail).code, "DocumentSealed")

        let idName = arca_status_code_name(ARCA_STATUS_INVALID_ID).map { String(cString: $0) } ?? ""
        let idMsg = arca_status_message(ARCA_STATUS_INVALID_ID).map { String(cString: $0) } ?? ""
        XCTAssertEqual(
            ArcaErrorDetailInfo(status: ARCA_STATUS_INVALID_ID, codeName: idName, message: idMsg, subcode: ARCA_SUBCODE_ID_INVALID_LENGTH, primaryValue: 0, secondaryValue: 0).code,
            "InvalidIdLength"
        )
        XCTAssertEqual(
            ArcaErrorDetailInfo(status: ARCA_STATUS_INVALID_ID, codeName: idName, message: idMsg, subcode: ARCA_SUBCODE_ID_INVALID_HEX_LENGTH, primaryValue: 0, secondaryValue: 0).code,
            "InvalidHexLength"
        )
        XCTAssertEqual(
            ArcaErrorDetailInfo(status: ARCA_STATUS_INVALID_ID, codeName: idName, message: idMsg, subcode: ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER, primaryValue: 0, secondaryValue: 0).code,
            "InvalidHexCharacter"
        )
    }

    @MainActor
    func testRM7FixB1UnifiedSerialMutationQueuePreventsInterleaving() async throws {
        let docId = ArcaId(repeating: 0xA1)
        let scopeId = ArcaId(repeating: 0xA2)
        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0xA3)
        )
        let initialChanges = docA.drainOutboundChanges()
        let rootTextId = docA.primaryTextId

        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0xA4),
            primaryTextId: rootTextId
        )
        _ = try await docB.applyRemoteChanges(initialChanges)
        var remoteChanges: [Data] = []
        for i in 0..<12 {
            let outcome = try await docB.insertText(textId: rootTextId, scalarIndex: 0, text: "R\(i)")
            remoteChanges.append(outcome.outboundChangeBytes)
        }
        let midSnap = try await docB.snapshot()

        docA.undoGroupingIntervalNanoseconds = 1_000_000 // 1ms aggressive timer
        var observedSequences: [UInt64] = []
        let obsId = docA.addPatchObserver { event in
            observedSequences.append(event.sequence)
        }
        defer { docA.removePatchObserver(obsId) }

        let firstHalf = Array(remoteChanges.prefix(6))
        let secondHalf = Array(remoteChanges.suffix(6))

        // Fire interleaved local edits, remote applies, undo-timer closes, and snapshot replace concurrently.
        let tLocal = Task { @MainActor in
            for i in 0..<12 {
                _ = try await docA.insertTextAtSelection("L\(i)")
            }
        }
        let tRemote1 = Task { @MainActor in
            for change in firstHalf {
                _ = try await docA.applyRemoteChanges([change])
            }
        }
        let tUndoClose = Task { @MainActor in
            for _ in 0..<6 {
                try await docA.closeUndoGroup()
            }
        }
        let tRemote2 = Task { @MainActor in
            for change in secondHalf {
                _ = try await docA.applyRemoteChanges([change])
            }
        }
        try await tLocal.value
        try await tRemote1.value
        try await tUndoClose.value
        try await tRemote2.value

        // Verify strictly monotonic patchSequence and exact engine hash & text parity.
        XCTAssertFalse(observedSequences.isEmpty)
        for i in 1..<observedSequences.count {
            XCTAssertGreaterThan(observedSequences[i], observedSequences[i - 1], "patchSequence must be strictly monotonic")
        }
        let engineHash1 = try await docA.engine.stateHash()
        let engineText1 = try await docA.engine.visibleText(textId: rootTextId)
        XCTAssertEqual(docA.stateHash, engineHash1, "Observable stateHash must equal engine stateHash after concurrent mutations")
        XCTAssertEqual(docA.primaryVisibleText, engineText1, "Observable projection must equal engine visibleText")

        // Also test concurrent replaceFromSnapshot + local edit serialization.
        let localBeforeSnap = docA.drainOutboundChanges()
        let snapBytes = midSnap.snapshotBlobBytes
        let tReplace = Task { @MainActor in
            _ = try await docA.replaceFromSnapshot(
                snapshotBytes: snapBytes,
                reapplyingLocalChanges: localBeforeSnap
            )
        }
        let tEdit = Task { @MainActor in
            _ = try await docA.insertTextAtSelection("Z")
        }
        try await tReplace.value
        try await tEdit.value
        let engineHash2 = try await docA.engine.stateHash()
        let engineText2 = try await docA.engine.visibleText(textId: rootTextId)
        XCTAssertEqual(docA.stateHash, engineHash2)
        XCTAssertEqual(docA.primaryVisibleText, engineText2)

        try await docA.close()
        try await docB.close()
    }

    @MainActor
    func testRM7FixM5StaleAnchorPairFallsBackWithoutThrowing() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xB1),
            scopeId: ArcaId(repeating: 0xB2),
            actorId: try ArcaId(repeatingNonZero: 0xB3)
        )
        _ = try await doc.insertTextAtSelection("hello")
        let bogusAnchor = ArcaTextAnchor(cborBytes: Data([0xFF, 0x00, 0x01]))
        let stalePair = ArcaSelectionAnchorPair(textId: doc.primaryTextId, startAnchor: bogusAnchor, endAnchor: bogusAnchor)
        let context = ArcaEngineSyncContext(
            primaryTextId: doc.primaryTextId,
            cachedTextIds: [doc.primaryTextId],
            knownComponentIds: Set(doc.blocks.keys),
            trackedTableIds: [],
            trackedChartIds: [],
            trackedCommentIds: [],
            selectionAnchorPair: stalePair,
            imeReplacementAnchorPair: nil,
            currentSelectionScalarRange: ArcaScalarRange(start: 99, end: 120),
            isIMEComposing: false
        )
        let hash = try await doc.engine.stateHash()
        let delta = try await doc.engine.computeDelta(
            patches: [],
            patchDecodeFailure: nil,
            newStateHash: hash,
            context: context
        )
        XCTAssertEqual(delta.resolvedSelectionRange, ArcaScalarRange(start: 5, end: 5))
        XCTAssertTrue(delta.didUpdateSelectionAnchorPair)
        XCTAssertNotNil(delta.updatedSelectionAnchorPair)
        try await doc.close()
    }

    @MainActor
    func testRM7FixM6TombstonedComponentAndResyncEvictStaleProjections() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xC1),
            scopeId: ArcaId(repeating: 0xC2),
            actorId: try ArcaId(repeatingNonZero: 0xC3)
        )
        let createOutcome = try await doc.transact(commands: [.createParagraph(blockIndex: 0)])
        let blockId = try XCTUnwrap(createOutcome.created.first(where: { $0.kind == .component })?.id)
        let ownedTextId = try XCTUnwrap(doc.blocks[blockId]?.primaryText?.id)
        XCTAssertNotNil(doc.blocks[blockId])
        XCTAssertNotNil(doc.texts[ownedTextId])

        // Tombstone the component and verify incremental applyDelta evicts it from doc.blocks!
        _ = try await doc.transactHostStep(.tombstoneComponent(componentId: blockId))
        XCTAssertNil(doc.blocks[blockId], "Tombstoned component must be evicted from doc.blocks")
        XCTAssertNil(doc.texts[ownedTextId], "Unreferenced owned text of tombstoned component must be evicted")

        // Create a second paragraph, tombstone it directly on engine, then trigger resync via unrecognized patch
        // and verify resync evicts vanished blocks & texts.
        let create2 = try await doc.transact(commands: [.createParagraph(blockIndex: 0)])
        let block2 = try XCTUnwrap(create2.created.first(where: { $0.kind == .component })?.id)
        let text2 = try XCTUnwrap(doc.blocks[block2]?.primaryText?.id)
        XCTAssertNotNil(doc.blocks[block2])
        let tombCmd = try ArcaHostCommandCodec.encodeStep(.tombstoneComponent(componentId: block2))
        let rawTomb = try await doc.engine.transactHostCommand(undoable: false, command: tombCmd)
        let fakeUnrecognized = ArcaCommitOutcome(
            changeId: rawTomb.changeId,
            stateHash: rawTomb.stateHash,
            patchFormatVersion: rawTomb.patchFormatVersion,
            outboundChangeBytes: rawTomb.outboundChangeBytes,
            patchListCbor: rawTomb.patchListCbor,
            patches: [.unrecognized(kind: 99, raw: Data([0x82, 0x18, 0x63, 0x80]), target: .document)],
            createdCbor: rawTomb.createdCbor,
            created: [],
            patchDecodeFailure: nil
        )
        try await doc.processCommitOutcome(fakeUnrecognized, recordsUndo: false)
        XCTAssertNil(doc.blocks[block2], "Resync must evict vanished blocks")
        XCTAssertNil(doc.texts[text2], "Resync must evict vanished texts")
        try await doc.close()
    }

    @MainActor
    func testRM7FixM8UndoManagerMultiStepNoSpuriousNotificationIsolationAndCutGrouping() async throws {
        let docId = ArcaId(repeating: 0xD1)
        let scopeId = ArcaId(repeating: 0xD2)
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0xD3)
        )
        let initialChanges = doc.drainOutboundChanges()
        let rootTextId = doc.primaryTextId
        let undoManager = UndoManager()
        doc.bindUndoManager(undoManager)

        // (i) Two rapid undoManager.undo() calls without intermediate flush undo BOTH groups!
        _ = try await doc.insertTextAtSelection("aaa")
        try await doc.closeUndoGroup()
        _ = try await doc.insertTextAtSelection("bbb")
        try await doc.closeUndoGroup()
        XCTAssertEqual(doc.primaryVisibleText, "aaabbb")

        undoManager.undo()
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "", "Two rapid undoManager.undo() calls must undo both groups")
        XCTAssertFalse(doc.canUndo)
        XCTAssertTrue(doc.canRedo)

        // Two rapid undoManager.redo() calls redo BOTH groups!
        undoManager.redo()
        undoManager.redo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "aaabbb")

        // (ii) Remote applyRemoteChanges while canRedo == true posts ZERO NSUndoManagerDidUndoChange notifications!
        undoManager.undo()
        await doc.flushPendingUIEdits()
        XCTAssertTrue(doc.canRedo)
        XCTAssertEqual(doc.primaryVisibleText, "aaa")

        let peer = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0xD4),
            primaryTextId: rootTextId
        )
        _ = try await peer.applyRemoteChanges(initialChanges)
        let remoteOutcome = try await peer.insertText(textId: rootTextId, scalarIndex: 0, text: "REMOTE:")

        let didUndoCount = CounterBox()
        let token = NotificationCenter.default.addObserver(
            forName: .NSUndoManagerDidUndoChange,
            object: undoManager,
            queue: nil
        ) { _ in
            didUndoCount.increment()
        }
        defer { NotificationCenter.default.removeObserver(token) }

        _ = try await doc.applyRemoteChanges([remoteOutcome.outboundChangeBytes])
        XCTAssertEqual(didUndoCount.value, 0, "Remote patches must NEVER post spurious NSUndoManagerDidUndoChangeNotification")

        // (iii) Two editors without explicit bindUndoManager have isolated UndoManagers!
        let doc1 = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xD5),
            scopeId: ArcaId(repeating: 0xD6),
            actorId: try ArcaId(repeatingNonZero: 0xD7)
        )
        let doc2 = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xD8),
            scopeId: ArcaId(repeating: 0xD9),
            actorId: try ArcaId(repeatingNonZero: 0xDA)
        )
        #if canImport(AppKit)
        let ed1 = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 300, height: 200))
        let ed2 = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 300, height: 200))
        ed1.attach(to: doc1)
        ed2.attach(to: doc2)
        XCTAssertNotNil(ed1.undoManager)
        XCTAssertNotNil(ed2.undoManager)
        XCTAssertFalse(ed1.undoManager === ed2.undoManager, "Two editors must have isolated default UndoManagers")
        _ = try await doc1.insertTextAtSelection("one")
        _ = try await doc2.insertTextAtSelection("two")
        ed1.undoManager?.undo()
        await doc1.flushPendingUIEdits()
        await doc2.flushPendingUIEdits()
        XCTAssertEqual(doc1.primaryVisibleText, "")
        XCTAssertEqual(doc2.primaryVisibleText, "two")
        #elseif canImport(UIKit)
        let ed1 = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 300, height: 200))
        let ed2 = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 300, height: 200))
        ed1.attach(to: doc1)
        ed2.attach(to: doc2)
        XCTAssertNotNil(ed1.undoManager)
        XCTAssertNotNil(ed2.undoManager)
        XCTAssertFalse(ed1.undoManager === ed2.undoManager, "Two UIKit editors must have isolated default UndoManagers")
        _ = try await doc1.insertTextAtSelection("one")
        _ = try await doc2.insertTextAtSelection("two")
        ed1.undoManager?.undo()
        await doc1.flushPendingUIEdits()
        await doc2.flushPendingUIEdits()
        XCTAssertEqual(doc1.primaryVisibleText, "")
        XCTAssertEqual(doc2.primaryVisibleText, "two")
        #endif

        // (iv) Cut / selection-delete does not merge into subsequent typing or backspace.
        let docCut = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xDB),
            scopeId: ArcaId(repeating: 0xDC),
            actorId: try ArcaId(repeatingNonZero: 0xDD)
        )
        _ = try await docCut.insertTextAtSelection("hello world")
        try await docCut.closeUndoGroup()
        try await docCut.updateSelection(scalarRange: ArcaScalarRange(start: 5, end: 11))
        _ = try await docCut.insertTextAtSelection("") // Cut/delete selection
        _ = try await docCut.insertTextAtSelection("!")
        XCTAssertEqual(docCut.primaryVisibleText, "hello!")
        _ = try await docCut.undo()
        XCTAssertEqual(docCut.primaryVisibleText, "hello", "Undo after typing post-Cut must undo ONLY the typing")
        _ = try await docCut.undo()
        XCTAssertEqual(docCut.primaryVisibleText, "hello world", "Second undo must restore the Cut text")

        // Bulk selection deletion via deleteBackwardByGrapheme does not merge with subsequent single backspace.
        try await docCut.updateSelection(scalarRange: ArcaScalarRange(start: 5, end: 11))
        _ = try await docCut.deleteBackwardByGrapheme() // deletes " world"
        _ = try await docCut.deleteBackwardByGrapheme() // deletes "o"
        XCTAssertEqual(docCut.primaryVisibleText, "hell")
        _ = try await docCut.undo()
        XCTAssertEqual(docCut.primaryVisibleText, "hello", "First undo must restore only single backspace")
        _ = try await docCut.undo()
        XCTAssertEqual(docCut.primaryVisibleText, "hello world", "Second undo must restore bulk selection delete")

        try await doc.close()
        try await peer.close()
        try await doc1.close()
        try await doc2.close()
        try await docCut.close()
    }

    @MainActor
    func testRM7FixM3M4RelayOverlappingConnectAndReconnectNackNoFlicker() async throws {
        let docId = ArcaId(repeating: 0xE1)
        let scopeId = ArcaId(repeating: 0xE2)
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0xE3)
        )
        let session = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0xE4),
            document: doc,
            reconnectPolicy: ArcaReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 5_000_000,
                maxDelayNanoseconds: 10_000_000,
                maxAttempts: 4,
                heartbeatIntervalNanoseconds: nil,
                heartbeatTimeoutNanoseconds: 100_000_000
            )
        )

        let handshake = try await doc.engine.relayHandshakeInfo()
        let officialRegistry = handshake.officialRegistrySha256
        let stateProfiles = handshake.stateProfiles
        let expectedDocHash = doc.stateHash

        // M3: Overlapping connect() closes superseded slow transport!
        let slowTransport = MockRelayTransport()
        let fastTransport = MockRelayTransport { data, transport in
            guard let frame = try? ArcaWireFrame.decode(data),
                  case .clientHello = frame.payload else { return }
            let serverHello = ArcaWireFrame(
                frameType: .serverHello,
                sessionId: frame.sessionId,
                documentId: frame.documentId,
                scopeId: frame.scopeId,
                requestId: frame.requestId,
                payload: .serverHello(
                    maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                    presence: true,
                    artifacts: .executable,
                    stateHash: expectedDocHash,
                    officialRegistry: officialRegistry,
                    stateProfiles: stateProfiles
                )
            )
            transport.pushInboundFrame(serverHello)
        }
        let slowConnectTask = Task { @MainActor in
            try? await session.connect(transportFactory: {
                try await Task.sleep(nanoseconds: 50_000_000)
                return slowTransport
            })
        }
        // Let slowConnectTask start awaiting relayHandshakeInfo / factory(), then supersede with fastTransport!
        try await Task.sleep(nanoseconds: 10_000_000)
        try await session.connect(transportFactory: { fastTransport })
        // Bounded wait so pre-fix leaks fail fast instead of hanging in slowTransport.receive().
        let closeDeadline = Date().addingTimeInterval(0.35)
        while !slowTransport.isClosed && Date() < closeDeadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        let closedBySession = slowTransport.isClosed
        if !closedBySession {
            slowTransport.close()
        }
        await slowConnectTask.value
        XCTAssertTrue(closedBySession, "Superseded transport from overlapping connect() must be closed")
        if case .connected = session.state {
            // expected
        } else {
            XCTFail("Expected session to remain connected on fastTransport, got \(session.state)")
        }
        session.disconnect()

        // M4: Transient Nack during reconnect catch-up must NOT flicker `.failed`!
        final class ReconnectTestState: @unchecked Sendable {
            let lock = NSLock()
            var attemptNumber = 0
            var firstTransport: MockRelayTransport?
        }
        let reconnectState = ReconnectTestState()

        let initialDocHash = doc.stateHash
        let differentHash = try ArcaStateHash(bytes: [UInt8](repeating: 0x77, count: 32))
        let session2 = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0xE5),
            document: doc,
            reconnectPolicy: ArcaReconnectPolicy(
                enabled: true,
                initialDelayNanoseconds: 5_000_000,
                maxDelayNanoseconds: 10_000_000,
                maxAttempts: 4,
                heartbeatIntervalNanoseconds: nil,
                heartbeatTimeoutNanoseconds: 100_000_000
            )
        )
        var s2States: [ArcaRelayConnectionState] = []
        let s2Obs = session2.addStateObserver { st in
            s2States.append(st)
        }
        defer { session2.removeStateObserver(s2Obs) }

        try await session2.connect(transportFactory: {
            let currentAttempt: Int = reconnectState.lock.withLock {
                reconnectState.attemptNumber += 1
                return reconnectState.attemptNumber
            }
            let transport = MockRelayTransport { data, t in
                guard let frame = try? ArcaWireFrame.decode(data) else { return }
                switch frame.payload {
                case .clientHello:
                    let hashToReport = (currentAttempt == 2) ? differentHash : initialDocHash
                    t.pushInboundFrame(
                        ArcaWireFrame(
                            frameType: .serverHello,
                            sessionId: frame.sessionId,
                            documentId: frame.documentId,
                            scopeId: frame.scopeId,
                            requestId: frame.requestId,
                            payload: .serverHello(
                                maxFrameBytes: ArcaWireFrame.defaultMaxFrameBytes,
                                presence: true,
                                artifacts: .executable,
                                stateHash: hashToReport,
                                officialRegistry: officialRegistry,
                                stateProfiles: stateProfiles
                            )
                        )
                    )
                case .versionSummary:
                    // Attempt 2 triggers catch-up and answers with a transient Nack!
                    if let nack = try? ArcaWireNack(code: "ProviderUnavailable", diagnostic: "transient busy during catch-up") {
                        t.pushInboundFrame(
                            ArcaWireFrame(
                                frameType: .nack,
                                sessionId: frame.sessionId,
                                documentId: frame.documentId,
                                scopeId: frame.scopeId,
                                requestId: frame.requestId,
                                payload: .nack(nack)
                            )
                        )
                    }
                default:
                    break
                }
            }
            if currentAttempt == 1 {
                reconnectState.lock.withLock {
                    reconnectState.firstTransport = transport
                }
            }
            return transport
        })

        // Drop attempt 1 transport -> triggers reconnect attempt 1 (attemptNumber 2: transient Nack during catch-up)
        // -> should stay .reconnecting (ZERO .failed flicker!) -> attempt 2 (attemptNumber 3) succeeds!
        let firstTransport = reconnectState.lock.withLock { reconnectState.firstTransport }
        firstTransport?.close()
        let deadline = Date().addingTimeInterval(3.0)
        while Date() < deadline {
            let curAttempt = reconnectState.lock.withLock { reconnectState.attemptNumber }
            if curAttempt >= 3, case .connected = session2.state {
                break
            }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertGreaterThanOrEqual(reconnectState.lock.withLock { reconnectState.attemptNumber }, 3)
        let failedDuringReconnect = s2States.contains { state in
            if case .failed = state { return true }
            return false
        }
        XCTAssertFalse(failedDuringReconnect, "Transient catch-up Nack during reconnect must NOT flicker .failed: \(s2States)")
        session2.disconnect()

        // m3: ArcaRelaySyncSession.deinit removes its outbound observer from document
        let docDeinit = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xE6),
            scopeId: ArcaId(repeating: 0xE7),
            actorId: try ArcaId(repeatingNonZero: 0xE8)
        )
        XCTAssertEqual(docDeinit.outboundObserverCount, 0)
        do {
            let ephemeralSession = ArcaRelaySyncSession(
                sessionId: ArcaId(repeating: 0xE9),
                document: docDeinit
            )
            XCTAssertEqual(docDeinit.outboundObserverCount, 1)
            _ = ephemeralSession
        }
        // Allow deinit's @MainActor cleanup Task to run.
        let deinitDeadline = Date().addingTimeInterval(1.0)
        while docDeinit.outboundObserverCount > 0 && Date() < deinitDeadline {
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        XCTAssertEqual(docDeinit.outboundObserverCount, 0, "ArcaRelaySyncSession.deinit must remove its outbound observer")

        try await docDeinit.close()
        try await doc.close()
    }

    @MainActor
    func testRM7FixM7m4MultiTextCommentHighlightsInlineAttributedStringAndCssColors() async throws {
        // m4: Strict CSS color validation
        XCTAssertNil(ArcaRichTextAttributes.parseCssColor("rgba(255,0,0,bogus)"))
        XCTAssertNil(ArcaRichTextAttributes.parseCssColor("rgb(nan,0,0)"))
        XCTAssertNil(ArcaRichTextAttributes.parseCssColor("rgb(inf,0,0)"))
        XCTAssertNil(ArcaRichTextAttributes.parseCssColor("rgb(255,0,0,0.5)"))
        XCTAssertNil(ArcaRichTextAttributes.parseCssColor("rgba(255,0,0)"))
        XCTAssertNotNil(ArcaRichTextAttributes.parseCssColor("rgb(255, 0, 128)"))
        XCTAssertNotNil(ArcaRichTextAttributes.parseCssColor("rgba(255, 0, 128, 0.5)"))

        // m4: attributedString handles `inlines` even when `marks` is empty
        let inlineView = ArcaInlineView(
            index: 3,
            kind: ArcaInlineKind.mention.rawValue,
            value: .map([("ref", .text("user:alice")), ("label", .text("Alice"))])
        )
        let attrStr = ArcaRichTextAttributes.attributedString(
            visibleText: "Hi \u{FFFC}!",
            marks: [],
            inlines: [inlineView]
        )
        let annotatedInlineRuns = attrStr.runs.filter { $0.alternateDescription == "@Alice" }
        XCTAssertEqual(annotatedInlineRuns.count, 1, "attributedString must annotate U+FFFC inline runs with displayLabel")

        // M7: Multi-text comment highlight filtering, resolved comment hiding, and non-clobbering mark background!
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xF4),
            scopeId: ArcaId(repeating: 0xF5),
            actorId: try ArcaId(repeatingNonZero: 0xF6)
        )
        let primaryId = doc.primaryTextId
        _ = try await doc.insertText(textId: primaryId, scalarIndex: 0, text: "abcdefghij")

        // Create a secondary paragraph block with its own owned text and add an open comment on it at [0..3).
        let paraOutcome = try await doc.transact(commands: [.createParagraph(blockIndex: 0)])
        let paraId = try XCTUnwrap(paraOutcome.created.first(where: { $0.kind == .component })?.id)
        let secondaryId = try XCTUnwrap(doc.blocks[paraId]?.primaryText?.id)
        _ = try await doc.insertText(textId: secondaryId, scalarIndex: 0, text: "secondary")
        _ = try await doc.transact(commands: [
            .createTextComment(textId: secondaryId, startScalar: 0, endScalar: 3, body: "Other text", createdBy: "alice", quotedContext: "sec")
        ])

        // Add a resolved comment on primaryId [7..10).
        let resolvedOutcome = try await doc.transact(commands: [
            .createTextComment(textId: primaryId, startScalar: 7, endScalar: 10, body: "Done", createdBy: "alice", quotedContext: "hij")
        ])
        let resolvedCommentId = try XCTUnwrap(resolvedOutcome.created.first(where: { $0.kind == .comment })?.id)
        _ = try await doc.resolveComment(commentId: resolvedCommentId)

        // Add a green background mark on primaryId [0..3) and an open comment on primaryId [0..5).
        _ = try await doc.setMark(textId: primaryId, startScalar: 0, endScalar: 3, key: "core.background-color", value: .text("#00ff00"))
        _ = try await doc.transact(commands: [
            .createTextComment(textId: primaryId, startScalar: 0, endScalar: 5, body: "Open", createdBy: "bob", quotedContext: "abcde")
        ])

        #if canImport(AppKit)
        let storage = NSTextStorage()
        let lm = NSLayoutManager()
        storage.addLayoutManager(lm)
        let tc = NSTextContainer(containerSize: NSSize(width: 500, height: 800))
        lm.addTextContainer(tc)
        let editor = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 500, height: 300), textContainer: tc)
        editor.attach(to: doc)
        let rawBgAt0 = try XCTUnwrap(storage.attribute(.backgroundColor, at: 0, effectiveRange: nil) as? NSColor)
        var lightBgAt0: NSColor?
        NSAppearance(named: .aqua)?.performAsCurrentDrawingAppearance {
            lightBgAt0 = rawBgAt0.usingColorSpace(.sRGB)
        }
        var darkBgAt0: NSColor?
        NSAppearance(named: .darkAqua)?.performAsCurrentDrawingAppearance {
            darkBgAt0 = rawBgAt0.usingColorSpace(.sRGB)
        }
        let bgAt3 = storage.attribute(.backgroundColor, at: 3, effectiveRange: nil) as? NSColor
        let bgAt8 = storage.attribute(.backgroundColor, at: 8, effectiveRange: nil) as? NSColor
        XCTAssertNotNil(lightBgAt0)
        XCTAssertGreaterThan(lightBgAt0?.greenComponent ?? 0, 0.9, "Mark green background at [0..3) must not be clobbered by comment highlight in Light Aqua")
        XCTAssertLessThan(lightBgAt0?.redComponent ?? 1, 0.1, "Mark green background at [0..3) must not be clobbered by yellow comment highlight in Light Aqua")
        XCTAssertNotNil(darkBgAt0)
        XCTAssertEqual(darkBgAt0?.greenComponent ?? 0, 0.30, accuracy: 0.05, "Adaptive green highlight at [0..3) must tone down brightness to ~0.30 in Dark Aqua")
        XCTAssertLessThan(darkBgAt0?.redComponent ?? 1, 0.15, "Dark Aqua green highlight must keep low red component")
        XCTAssertLessThan(darkBgAt0?.blueComponent ?? 1, 0.15, "Dark Aqua green highlight must keep low blue component")
        XCTAssertNotNil(bgAt3, "Open comment on primaryTextId at [3..5) must receive highlight")
        XCTAssertNil(bgAt8, "Resolved comment at [7..10) must NOT receive yellow comment highlight")
        #elseif canImport(UIKit)
        let editor = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        editor.attach(to: doc)
        let storage = editor.textStorage
        let rawBgAt0 = try XCTUnwrap(storage.attribute(.backgroundColor, at: 0, effectiveRange: nil) as? UIColor)
        var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
        rawBgAt0.resolvedColor(with: UITraitCollection(userInterfaceStyle: .light)).getRed(&r, green: &g, blue: &b, alpha: &a)
        XCTAssertGreaterThan(g, 0.9, "Mark green background at [0..3) must not be clobbered by comment highlight in Light Mode")
        XCTAssertLessThan(r, 0.1, "Mark green background at [0..3) must not be clobbered by yellow comment highlight in Light Mode")
        rawBgAt0.resolvedColor(with: UITraitCollection(userInterfaceStyle: .dark)).getRed(&r, green: &g, blue: &b, alpha: &a)
        XCTAssertEqual(g, 0.30, accuracy: 0.05, "Adaptive green highlight at [0..3) must tone down brightness to ~0.30 in Dark Mode")
        XCTAssertLessThan(r, 0.15, "Dark Mode green highlight must keep low red component")
        XCTAssertLessThan(b, 0.15, "Dark Mode green highlight must keep low blue component")
        XCTAssertNotNil(storage.attribute(.backgroundColor, at: 3, effectiveRange: nil) as? UIColor)
        XCTAssertNil(storage.attribute(.backgroundColor, at: 8, effectiveRange: nil) as? UIColor, "Resolved comment must NOT receive highlight")
        #endif
        try await doc.close()
    }

    #if canImport(UIKit) && !os(macOS)
    @MainActor
    func testRM7FixB2UIKitRapidShouldChangeEmptyNoopAndNativeIME() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x91),
            scopeId: ArcaId(repeating: 0x92),
            actorId: try ArcaId(repeatingNonZero: 0x93)
        )
        let editor = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        editor.attach(to: doc)
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)

        // 1. Rapid shouldChangeTextIn "a" + "b" before flushing produces "ab", never "ba"
        XCTAssertFalse(editor.textView(editor, shouldChangeTextIn: NSRange(location: 0, length: 0), replacementText: "a"))
        XCTAssertFalse(editor.textView(editor, shouldChangeTextIn: NSRange(location: 0, length: 0), replacementText: "b"))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "ab")
        XCTAssertEqual(editor.text, "ab")
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)

        // 2. Empty replacement at collapsed range is a no-op with 0 failures
        XCTAssertFalse(editor.textView(editor, shouldChangeTextIn: NSRange(location: 2, length: 0), replacementText: ""))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(editor.inputFailureCount, 0)
        XCTAssertEqual(doc.inputFailureCount, 0)
        XCTAssertEqual(editor.text, "ab")

        // 3. setMarkedText + unmarkText IME commit produces exact single text with 0 divergence replacements
        editor.setMarkedText("kanji", selectedRange: NSRange(location: 5, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertTrue(editor.hasActiveMarkedText)
        editor.unmarkText()
        await doc.flushPendingUIEdits()
        XCTAssertFalse(editor.hasActiveMarkedText)
        XCTAssertEqual(doc.primaryVisibleText, "abkanji")
        XCTAssertEqual(editor.text, "abkanji")
        XCTAssertEqual(editor.fullTextReplacementsCount, 1)

        try await doc.close()
    }
    #endif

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

    @MainActor
    func testAUTH2RelaySyncSessionReconnectAbortPolicyForAuthErrors() async throws {
        let docId = ArcaId(repeating: 0xc1)
        let scopeId = ArcaId(repeating: 0xc2)
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x09)
        )
        let policy = ArcaReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 10_000_000,
            maxDelayNanoseconds: 20_000_000,
            maxAttempts: 5,
            heartbeatIntervalNanoseconds: nil
        )
        let staticSession = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x21),
            document: doc,
            reconnectPolicy: policy
        )
        let dynamicSession = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x22),
            document: doc,
            reconnectPolicy: policy,
            ticketProvider: { "aaa.bbb.ccc" }
        )

        let forbiddenErr = ArcaError.relayRejected(try ArcaWireNack(code: "Forbidden", diagnostic: "denied"))
        let unauthErr = ArcaError.relayRejected(try ArcaWireNack(code: "Unauthorized", diagnostic: "bad auth"))
        let expiredErr = ArcaError.relayRejected(try ArcaWireNack(code: "TokenExpired", diagnostic: "expired"))
        let http401Err = ArcaError.disconnected("Unauthorized: WebSocket upgrade rejected with HTTP 401")
        let http403Err = ArcaError.disconnected("Forbidden: WebSocket upgrade rejected with HTTP 403")

        XCTAssertTrue(staticSession.shouldAbortReconnect(for: forbiddenErr))
        XCTAssertTrue(staticSession.shouldAbortReconnect(for: unauthErr))
        XCTAssertTrue(staticSession.shouldAbortReconnect(for: expiredErr))
        XCTAssertTrue(staticSession.shouldAbortReconnect(for: http401Err))
        XCTAssertTrue(staticSession.shouldAbortReconnect(for: http403Err))

        XCTAssertTrue(dynamicSession.shouldAbortReconnect(for: forbiddenErr))
        XCTAssertTrue(dynamicSession.shouldAbortReconnect(for: unauthErr))
        XCTAssertTrue(dynamicSession.shouldAbortReconnect(for: http403Err))
        XCTAssertFalse(dynamicSession.shouldAbortReconnect(for: expiredErr))
        XCTAssertTrue(dynamicSession.shouldAbortReconnect(for: http401Err))
        try await doc.close()
    }

    @MainActor
    func testAUTH4B1TokenExpiredRefreshLoopIsBoundedEvenWhenServerHelloSucceeds() async throws {
        let docId = ArcaId(repeating: 0xd1)
        let scopeId = ArcaId(repeating: 0xd2)
        let actorId = try ArcaId(repeatingNonZero: 0x11)
        let sessionId = ArcaId(repeating: 0x33)

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: actorId
        )
        let textId = doc.primaryTextId
        _ = doc.drainOutboundChanges()
        let initialHash = doc.stateHash

        let policy = ArcaReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 5_000_000,
            maxDelayNanoseconds: 10_000_000,
            maxAttempts: nil,
            heartbeatIntervalNanoseconds: nil
        )
        let factoryCalls = CounterBox()
        let session = ArcaRelaySyncSession(
            sessionId: sessionId,
            document: doc,
            reconnectPolicy: policy,
            ticketProvider: { "aaa.bbb.ccc" }
        )
        defer { session.disconnect() }

        try await session.connect { () async throws -> any ArcaRelayTransport in
            factoryCalls.increment()
            if factoryCalls.value > 8 {
                throw ArcaError.conformanceFailure("Safety breaker: TokenExpired loop exceeded 8 attempts")
            }
            return MockRelayTransport { data, transport in
                guard let frame = try? ArcaWireFrame.decode(data) else { return }
                switch frame.payload {
                case .clientHello(let maxBytes, _, _, _, _, let registry, let profiles, _):
                    let hello = ArcaWireFrame(
                        frameType: .serverHello,
                        sessionId: frame.sessionId,
                        documentId: frame.documentId,
                        scopeId: frame.scopeId,
                        requestId: frame.requestId,
                        payload: .serverHello(
                            maxFrameBytes: maxBytes,
                            presence: true,
                            artifacts: .executable,
                            stateHash: initialHash,
                            officialRegistry: registry,
                            stateProfiles: profiles
                        )
                    )
                    transport.pushInboundFrame(hello)
                case .versionSummary:
                    transport.pushInboundFrame(
                        ArcaWireFrame.catchUpBatch(
                            sessionId: frame.sessionId,
                            documentId: frame.documentId,
                            scopeId: frame.scopeId ?? scopeId,
                            requestId: frame.requestId ?? 0,
                            changes: [],
                            done: true,
                            stateHash: initialHash
                        )
                    )
                case .changeBatch:
                    if let nack = try? ArcaWireNack(code: "TokenExpired", diagnostic: "room ticket has expired") {
                        let frame = ArcaWireFrame(
                            frameType: .nack,
                            sessionId: frame.sessionId,
                            documentId: frame.documentId,
                            scopeId: frame.scopeId,
                            requestId: frame.requestId,
                            payload: .nack(nack)
                        )
                        transport.pushInboundFrame(frame)
                    }
                default:
                    break
                }
            }
        }

        try await doc.insertText(textId: textId, scalarIndex: 0, text: "x")

        let deadline = Date().addingTimeInterval(5.0)
        while Date() < deadline {
            if case .failed = session.state {
                break
            }
            if factoryCalls.value > 5 {
                break
            }
            try await Task.sleep(nanoseconds: 20_000_000)
        }

        if case .failed = session.state {
            // Expected terminal failure after exhausting maxTokenRefreshAttempts
        } else {
            XCTFail("Expected .failed state after exhausting maxTokenRefreshAttempts, got \(session.state) with \(factoryCalls.value) factory calls")
        }
        XCTAssertEqual(session.lastTerminalNack?.code, "TokenExpired")
        XCTAssertEqual(factoryCalls.value, 4, "Expected 1 initial + 3 bounded TokenExpired refresh attempts")

        try await doc.close()
    }

    @MainActor
    func testAUTH4m7DisconnectDuringAsyncTicketProviderNeverOpensWebSocket() async throws {
        let queue = DispatchQueue(label: "dev.arca9.swiftui.auth4m7.\(UUID().uuidString)")
        let listener = try NWListener(using: .tcp, on: .any)
        let acceptedConnections = CounterBox()
        listener.newConnectionHandler = { conn in
            acceptedConnections.increment()
            conn.cancel()
        }

        final class OnceGate: @unchecked Sendable {
            private let lock = NSLock()
            private var resumed = false
            func tryEnter() -> Bool {
                lock.lock()
                defer { lock.unlock() }
                if resumed { return false }
                resumed = true
                return true
            }
        }
        let gate = OnceGate()
        let port: UInt16 = try await withCheckedThrowingContinuation { continuation in
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    if let p = listener.port?.rawValue, p > 0, gate.tryEnter() {
                        continuation.resume(returning: p)
                    }
                case .failed(let err):
                    if gate.tryEnter() {
                        continuation.resume(throwing: err)
                    }
                default:
                    break
                }
            }
            listener.start(queue: queue)
        }
        defer { listener.cancel() }

        let docId = ArcaId(repeating: 0xd3)
        let scopeId = ArcaId(repeating: 0xd4)
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x12)
        )

        let (startedStream, startedCont) = AsyncStream<Void>.makeStream()
        let (releaseStream, releaseCont) = AsyncStream<String>.makeStream()

        let session = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x34),
            document: doc,
            reconnectPolicy: .disabled,
            ticketProvider: {
                startedCont.yield(())
                startedCont.finish()
                for await tok in releaseStream {
                    return tok
                }
                return "aaa.bbb.ccc"
            }
        )
        let transportBuilderCalls = CounterBox()
        let defaultBuilder = session.urlTransportBuilder
        session.urlTransportBuilder = { request, maxMsg in
            transportBuilderCalls.increment()
            return defaultBuilder(request, maxMsg)
        }

        let url = URL(string: "ws://127.0.0.1:\(port)/")!
        let connectTask = Task { @MainActor in
            try await session.connect(url: url)
        }

        // Wait until ticketProvider() has started awaiting.
        for await _ in startedStream {
            break
        }
        // Disconnect BEFORE ticketProvider() resolves.
        session.disconnect()
        // Now allow ticketProvider() to return a ticket.
        releaseCont.yield("aaa.bbb.stale-secret-token")
        releaseCont.finish()

        do {
            try await connectTask.value
            XCTFail("Expected connect() to throw Disconnected after disconnect() during ticketProvider()")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Disconnected")
        }

        XCTAssertEqual(
            transportBuilderCalls.value,
            0,
            "URLSessionRelayTransport must NEVER be constructed if disconnect() happened during ticketProvider()"
        )

        // Give the network stack a brief window to confirm ZERO TCP/HTTP Upgrade attempts were made.
        try await Task.sleep(nanoseconds: 200_000_000)
        XCTAssertEqual(
            acceptedConnections.value,
            0,
            "URLSessionRelayTransport must NEVER be constructed/resumed if disconnect() happened during ticketProvider()"
        )

        try await doc.close()
    }

    #if os(macOS)
    @MainActor
    func testAUTH2RelaySyncSessionLiveAuthPermissionsAndDynamicRefresh() async throws {
        let docId = ArcaId(repeating: 0xb1)
        let scopeId = ArcaId(repeating: 0xb2)
        let wrongDocId = ArcaId(repeating: 0xb3)
        let secret = "arcanine-auth2-swiftui-relay-live-test-secret-32bytes!"
        let nowSec = Int64(Date().timeIntervalSince1970)

        let relay = try ArcaManagedRelayServer.start(
            documentId: docId,
            scopeId: scopeId,
            extraArguments: [
                "--require-auth",
                "--auth-hs256-secret-env", "ARCANINE_TEST_SWIFTUI_SECRET",
                "--auth-clock-skew-secs", "0",
            ],
            environment: ["ARCANINE_TEST_SWIFTUI_SECRET": secret]
        )
        defer { relay.stop() }

        let rwTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swiftui-rw",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read", "write", "presence"],
            expiresAt: nowSec + 300
        )
        let roTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swiftui-ro",
            documentId: docId,
            scopeId: scopeId,
            perms: ["read"],
            expiresAt: nowSec + 300
        )
        let wrongDocTicket = try Self.mintTestRoomTicketHS256(
            secret: secret,
            subject: "swiftui-wrong",
            documentId: wrongDocId,
            scopeId: scopeId,
            perms: ["read", "write"],
            expiresAt: nowSec + 300
        )

        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x01),
            principalId: "swiftui-rw"
        )
        let textId = docA.primaryTextId
        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x02),
            primaryTextId: textId
        )
        let docRo = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x03),
            primaryTextId: textId
        )
        let docWrong = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x04),
            primaryTextId: textId
        )
        let docRefresh = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x05),
            primaryTextId: textId
        )

        let fastPolicy = ArcaReconnectPolicy(
            enabled: true,
            initialDelayNanoseconds: 25_000_000,
            maxDelayNanoseconds: 100_000_000,
            maxAttempts: 5,
            heartbeatIntervalNanoseconds: nil
        )

        let sessionNoAuth = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x10),
            document: docA,
            reconnectPolicy: fastPolicy
        )
        let sessionA = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x11),
            document: docA,
            reconnectPolicy: fastPolicy
        )
        let sessionB = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x12),
            document: docB,
            reconnectPolicy: fastPolicy
        )
        let sessionWrong = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x13),
            document: docWrong,
            reconnectPolicy: fastPolicy
        )
        let sessionRo = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x14),
            document: docRo,
            reconnectPolicy: fastPolicy
        )

        let refreshCounter = CounterBox()
        let sessionRefresh = ArcaRelaySyncSession(
            sessionId: ArcaId(repeating: 0x15),
            document: docRefresh,
            reconnectPolicy: fastPolicy,
            ticketProvider: {
                refreshCounter.increment()
                let attempt = refreshCounter.value
                let t = Int64(Date().timeIntervalSince1970)
                return try Self.mintTestRoomTicketHS256(
                    secret: secret,
                    subject: "swiftui-refresh",
                    documentId: docId,
                    scopeId: scopeId,
                    perms: ["read", "write"],
                    expiresAt: attempt == 1 ? t + 1 : t + 300,
                    tokenId: "swift-refresh-\(attempt)"
                )
            }
        )

        defer {
            sessionNoAuth.disconnect()
            sessionA.disconnect()
            sessionB.disconnect()
            sessionWrong.disconnect()
            sessionRo.disconnect()
            sessionRefresh.disconnect()
        }

        // 1. Missing ticket fails cleanly.
        do {
            try await sessionNoAuth.connect(url: relay.url)
            XCTFail("Expected unauthenticated ArcaRelaySyncSession connect to fail")
        } catch let err as ArcaError {
            XCTAssertTrue(
                err.code == "Unauthorized" || err.code == "Disconnected",
                "Expected Unauthorized or Disconnected, got \(err.code)"
            )
        }

        // 2. Valid read+write ticket via Authorization: Bearer connects and converges two replicas!
        try await sessionA.connect(url: relay.url, ticket: rwTicket)
        try await sessionB.connect(url: relay.url, ticket: rwTicket)

        try await docA.insertText(textId: textId, scalarIndex: 0, text: "swiftui authenticated sync")

        let convergeDeadline = Date().addingTimeInterval(5.0)
        while docB.stateHash != docA.stateHash && Date() < convergeDeadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertEqual(docB.stateHash, docA.stateHash)
        XCTAssertEqual(docB.visibleText(for: textId), "swiftui authenticated sync")

        // 3. Wrong-document ticket fails with Forbidden and does NOT enter reconnect loop.
        do {
            try await sessionWrong.connect(url: relay.url, ticket: wrongDocTicket)
            XCTFail("Expected wrong-document ticket to fail with Forbidden")
        } catch let err as ArcaError {
            XCTAssertEqual(err.code, "Forbidden")
            XCTAssertFalse(err.description.contains(wrongDocTicket))
        }
        XCTAssertEqual(sessionWrong.lastTerminalNack?.code, "Forbidden")
        if case .failed = sessionWrong.state {
            // Expected terminal failure
        } else {
            XCTFail("Expected .failed state on Forbidden, got \(sessionWrong.state)")
        }

        // 4. Read-only ticket reads cleanly and rejects writes with Forbidden (terminal, no reconnect loop).
        try await sessionRo.connect(url: relay.url, ticket: roTicket)
        XCTAssertEqual(docRo.visibleText(for: textId), "swiftui authenticated sync")
        try await docRo.insertText(textId: textId, scalarIndex: 0, text: "blocked")

        let roDeadline = Date().addingTimeInterval(5.0)
        while sessionRo.lastTerminalNack?.code != "Forbidden" && Date() < roDeadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertEqual(sessionRo.lastTerminalNack?.code, "Forbidden")
        if case .failed = sessionRo.state {
            // Expected terminal failure
        } else {
            XCTFail("Expected .failed state on read-only write Forbidden, got \(sessionRo.state)")
        }

        // 5. Dynamic ticketProvider refreshes automatically on mid-session TokenExpired and delivers edit!
        try await sessionRefresh.connect(url: relay.url)
        XCTAssertEqual(refreshCounter.value, 1)

        // Wait until the 1-second ticket expires (clock_skew = 0).
        try await Task.sleep(nanoseconds: 2_100_000_000)

        let lenBefore = UInt64(docRefresh.visibleText(for: textId).unicodeScalars.count)
        try await docRefresh.insertText(textId: textId, scalarIndex: lenBefore, text: " [refreshed]")

        let refreshDeadline = Date().addingTimeInterval(5.0)
        while docA.visibleText(for: textId) != "swiftui authenticated sync [refreshed]" && Date() < refreshDeadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertEqual(docA.visibleText(for: textId), "swiftui authenticated sync [refreshed]")
        XCTAssertGreaterThanOrEqual(refreshCounter.value, 2)

        try await docA.close()
        try await docB.close()
        try await docRo.close()
        try await docWrong.close()
        try await docRefresh.close()
    }
    #endif
}

private final class CounterBox: @unchecked Sendable {
    private let lock = NSLock()
    private var _value: Int = 0

    var value: Int {
        lock.lock()
        defer { lock.unlock() }
        return _value
    }

    func increment() {
        lock.lock()
        _value += 1
        lock.unlock()
    }
}
