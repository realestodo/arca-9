import XCTest
@testable import Arca9Client

final class ArcaPresenceSessionTests: XCTestCase {
    @MainActor
    private func eventually(_ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        while !condition() && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertTrue(condition())
    }

    @MainActor
    func testPresenceHeartbeatExpiryReconnectAndIsolation() async throws {
        let local = ArcaId(repeating: 1)
        let remote = ArcaId(repeating: 2)
        let other = ArcaId(repeating: 3)
        let who = try ArcaPresenceIdentity(name: "Shared name", color: "#2277cc")
        let (stream, events) = AsyncStream<ArcaPresenceEvent>.makeStream()
        var sent: [ArcaPresenceUpdate] = []
        let session = ArcaPresenceSession(
            identity: who, documentId: .zero, scopeId: .zero, events: { stream },
            send: { sent.append($0) },
            capture: { _, _, _ in throw ArcaError.invalidCbor("Concurrent deletion") },
            resolve: { _ in nil }
        )
        session.start()
        session.start()
        events.yield(ArcaPresenceEvent(sessionId: local))
        try await eventually { sent.count == 1 }
        let origin = ContinuousClock.now
        let active = try ArcaPresenceUpdate(identity: who).encode()
        let idle = try ArcaPresenceUpdate(identity: who, status: .idle).encode()
        for id in [remote, other, local] {
            session.receive(ArcaPresenceEvent(sessionId: local, peerId: id, body: active, received: origin))
        }
        XCTAssertEqual(session.participants.map(\.id), [remote, other])
        session.follow(remote)
        session.tick(at: origin.advanced(by: .seconds(6)))
        try await eventually { sent.count == 2 }
        XCTAssertEqual(sent.last?.status, .active)
        session.tick(at: origin.advanced(by: .seconds(16)))
        try await eventually { sent.last?.status == .idle }
        session.receive(ArcaPresenceEvent(
            sessionId: local, peerId: remote, body: idle, received: origin.advanced(by: .seconds(16))
        ))
        session.receive(ArcaPresenceEvent(
            sessionId: local, peerId: other, body: Data("unrelated".utf8), received: origin.advanced(by: .seconds(17))
        ))
        session.tick(at: origin.advanced(by: .seconds(20)))
        XCTAssertEqual(session.participants.map(\.id), [remote])
        XCTAssertEqual(session.followedParticipant?.isIdle, true)
        session.activity()
        try await eventually { sent.last?.status == .active }
        session.receive(ArcaPresenceEvent(sessionId: nil))
        XCTAssertTrue(session.participants.isEmpty)
        XCTAssertNil(session.following)
        let count = sent.count
        session.receive(ArcaPresenceEvent(sessionId: local))
        try await eventually { sent.count == count + 1 }
        session.receive(ArcaPresenceEvent(sessionId: local, peerId: other, body: idle, received: origin))
        session.follow(other)
        session.tick(at: origin.advanced(by: .seconds(21)))
        XCTAssertNil(session.following)
        let previous = sent.count
        session.setSelection(textId: other, scalarRange: ArcaScalarRange(start: 0, end: 1), visibleText: "X")
        try await eventually { sent.count > previous }
        XCTAssertNil(sent.last?.selection)
        XCTAssertNotNil(session.lastError)
        await session.stop()
        XCTAssertEqual(sent.last?.status, .leave)
        XCTAssertTrue(session.participants.isEmpty)
        XCTAssertFalse(session.isRunning)
    }

    @MainActor
    func testPresenceSupersededCaptureAndResolutionNeverRestoreClearedSelection() async throws {
        let local = ArcaId(repeating: 1)
        let remote = ArcaId(repeating: 2)
        let id = ArcaId(repeating: 4)
        let who = try ArcaPresenceIdentity(name: "A", color: "#11ff99")
        let anchor = ArcaTextAnchor(cborBytes: ArcaCborCodec.encodeValue(.array([
            .bytes(id.data), .array([.uint(0)]), .array([.uint(1)]), .uint(1)
        ])))
        let pair = try ArcaPresenceSelection(textId: id, startAnchor: anchor, endAnchor: anchor)
        var capture: CheckedContinuation<ArcaPresenceSelection?, Never>?
        var resolution: CheckedContinuation<ArcaScalarRange?, Never>?
        var sent: [ArcaPresenceUpdate] = []
        let (stream, events) = AsyncStream<ArcaPresenceEvent>.makeStream()
        let session = ArcaPresenceSession(
            identity: who, documentId: .zero, scopeId: .zero, events: { stream },
            send: { sent.append($0) },
            capture: { _, _, _ in await withCheckedContinuation { capture = $0 } },
            resolve: { _ in await withCheckedContinuation { resolution = $0 } }
        )
        session.start()
        let range = ArcaScalarRange(start: 0, end: 0)
        session.setSelection(textId: id, scalarRange: range, visibleText: "")
        events.yield(ArcaPresenceEvent(
            sessionId: local, peerId: remote, body: try ArcaPresenceUpdate(identity: who, selection: pair).encode()
        ))
        try await eventually { capture != nil && resolution != nil && sent.count == 1 }
        // New offsets arrive before the first read completes. Even with that read
        // suspended, the independent heartbeat must advertise the active participant.
        session.setSelection(textId: id, scalarRange: range, visibleText: "moving")
        session.tick(at: ContinuousClock.now.advanced(by: .seconds(6)))
        try await eventually { sent.count == 2 }
        XCTAssertEqual(sent.last?.status, .active)
        XCTAssertNil(sent.last?.selection)
        session.setSelection(nil)
        session.receive(ArcaPresenceEvent(
            sessionId: local, peerId: remote, body: try ArcaPresenceUpdate(identity: who).encode()
        ))
        capture?.resume(returning: pair)
        resolution?.resume(returning: range)
        try await eventually { sent.count == 3 }
        XCTAssertTrue(sent.allSatisfy { $0.selection == nil })
        XCTAssertNil(session.participants.first?.range)
        await session.stop()
    }
}

extension ArcaPresenceSessionTests {
    func testPresenceSequenceRestartRequiresCompletedTypedLifecycle() throws {
        let id = ArcaId(repeating: 9)
        let who = try ArcaPresenceIdentity(name: "Visitor", color: "#4499ff")
        let active = try ArcaPresenceUpdate(identity: who).encode()
        let leave = try ArcaPresenceUpdate(identity: who, status: .leave).encode()
        let opaque = Data("raw".utf8)
        let start = ContinuousClock.now
        var filter = ArcaPresenceWatermarks()
        func accept(_ n: UInt64, _ body: Data, after prior: Data?, seconds: Int = 0) -> Bool {
            filter.accept(id, sequence: n, body: body, previousBody: prior, at: start.advanced(by: .seconds(seconds)))
        }
        XCTAssertTrue(accept(18, active, after: nil))
        XCTAssertFalse(accept(18, active, after: active))
        XCTAssertFalse(accept(1, active, after: active, seconds: 19))
        XCTAssertFalse(accept(1, opaque, after: active, seconds: 20))
        XCTAssertTrue(accept(1, active, after: active, seconds: 20))
        XCTAssertTrue(accept(3, leave, after: active, seconds: 21))
        XCTAssertFalse(accept(1, opaque, after: leave, seconds: 21))
        XCTAssertFalse(accept(0, active, after: leave, seconds: 21))
        XCTAssertTrue(accept(1, active, after: leave, seconds: 21))
        XCTAssertTrue(accept(11, opaque, after: active, seconds: 21))
        XCTAssertFalse(accept(1, active, after: opaque, seconds: 50))
        XCTAssertFalse(accept(1, opaque, after: opaque, seconds: 50))
    }
}
