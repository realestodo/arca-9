import SwiftUI
import XCTest
@testable import Arca9SwiftUI

final class ArcaNativePresenceTests: XCTestCase {
    @MainActor
    private func eventually(_ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !condition() && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition())
    }

    @MainActor
    func testPresenceNativeOverlayPreservesLocalSelectionAndDocument() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 8), scopeId: ArcaId(repeating: 7), actorId: ArcaId(repeating: 1)
        )
        try await doc.insertText(scalarIndex: 0, text: "A🚀B")
        let local = doc.actorId
        let peer = ArcaId(repeating: 2)
        let id = doc.primaryTextId
        let range = ArcaScalarRange(start: 1, end: 2)
        let pair = try await doc.engine.capturePresenceSelection(textId: id, scalarRange: range, visibleText: "A🚀B")
        let selection = try XCTUnwrap(pair)
        let who = try ArcaPresenceIdentity(kind: .agent, name: "Agent", color: "#abcdef")
        let (stream, events) = AsyncStream<ArcaPresenceEvent>.makeStream()
        var sent: [ArcaPresenceUpdate] = []
        let presence = ArcaPresenceSession(
            identity: who, documentId: doc.documentId, scopeId: doc.scopeId, events: { stream },
            send: { sent.append($0) },
            capture: { try await doc.engine.capturePresenceSelection(textId: $0, scalarRange: $1, visibleText: $2) },
            resolve: { await doc.engine.resolvePresenceSelection($0) }
        )
        presence.start()
        events.yield(ArcaPresenceEvent(
            sessionId: local, peerId: peer, body: try ArcaPresenceUpdate(identity: who, selection: selection).encode()
        ))
        try await eventually { presence.participants.first?.range == range }
        let hash = doc.stateHash
        let changes = doc.outboundChanges
        let frame = CGRect(x: 0, y: 0, width: 400, height: 240)
        #if canImport(AppKit)
        _ = NSApplication.shared
        let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        let editor = ArcaEditorTextView(frame: frame)
        window.contentView = editor
        editor.attach(to: doc)
        XCTAssertTrue(window.makeFirstResponder(editor))
        editor.setSelectedRange(NSRange(location: 0, length: 1))
        await doc.flushPendingUIEdits()
        let localRange = editor.selectedRange()
        #else
        let editor = ArcaUIKitEditorTextView(frame: frame)
        editor.attach(to: doc)
        editor.selectedRange = NSRange(location: 0, length: 1)
        editor.textViewDidChangeSelection(editor)
        await doc.flushPendingUIEdits()
        let localRange = editor.selectedRange
        #endif
        presence.follow(peer)
        editor.bindPresence(presence, reduceMotion: false)
        #if canImport(AppKit)
        let layers = editor.layer?.sublayers ?? []
        XCTAssertEqual(editor.selectedRange(), localRange)
        try await eventually { sent.last?.selection != nil }
        let localSelection = try XCTUnwrap(sent.last?.selection)
        let resolved = await doc.engine.resolvePresenceSelection(localSelection)
        XCTAssertEqual(resolved, ArcaScalarRange(start: 0, end: 1))
        #else
        let layers = editor.layer.sublayers ?? []
        XCTAssertEqual(editor.selectedRange, localRange)
        #endif
        let label = try XCTUnwrap(layers.compactMap { $0 as? CATextLayer }.first)
        XCTAssertEqual((label.string as? NSAttributedString)?.string, "✦ Agent")
        XCTAssertFalse(label.isHidden)
        let second = ArcaId(repeating: 3)
        events.yield(ArcaPresenceEvent(
            sessionId: local, peerId: second, body: try ArcaPresenceUpdate(identity: who, selection: selection).encode()
        ))
        try await eventually { presence.participants.last?.id == second && presence.participants.last?.range == range }
        editor.bindPresence(presence, reduceMotion: true)
        #if canImport(AppKit)
        let allLayers = editor.layer?.sublayers ?? []
        #else
        let allLayers = editor.layer.sublayers ?? []
        #endif
        let another = try XCTUnwrap(allLayers.compactMap { $0 as? CATextLayer }.first { $0 !== label })
        XCTAssertFalse(another.isHidden)
        XCTAssertFalse(another.frame.intersects(label.frame))
        for id in [peer, second] {
            events.yield(ArcaPresenceEvent(
                sessionId: local, peerId: id,
                body: try ArcaPresenceUpdate(identity: who, status: .idle, selection: selection).encode()
            ))
        }
        try await eventually { presence.participants.allSatisfy(\.isIdle) }
        editor.bindPresence(presence, reduceMotion: true)
        XCTAssertFalse(label.isHidden)
        XCTAssertTrue(another.isHidden)
        XCTAssertTrue(layers.compactMap { $0 as? CAShapeLayer }.contains { $0.path?.isEmpty == false })
        XCTAssertEqual(doc.stateHash, hash)
        XCTAssertEqual(doc.outboundChanges, changes)
        XCTAssertEqual(doc.selectionScalarRange, ArcaScalarRange(start: 0, end: 1))
        editor.detach()
        XCTAssertNil(label.superlayer)
        await presence.stop()
        XCTAssertEqual(sent.last?.status, .leave)
    }
}

#if os(macOS)
import Arca9TestSupport

extension ArcaNativePresenceTests {
    @MainActor
    func testPresenceLiveThinEmbeddedReconnectAndRemapping() async throws {
        let documentId = ArcaId(repeating: 10)
        let scopeId = ArcaId(repeating: 11)
        let server = try ArcaManagedRelayServer.start(documentId: documentId, scopeId: scopeId)
        defer { server.stop() }
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: documentId, scopeId: scopeId, actorId: ArcaId(repeating: 12)
        )
        let id = doc.primaryTextId
        let text = "a🚀bc"
        try await doc.insertText(scalarIndex: 0, text: text)
        let relay = ArcaRelaySyncSession(sessionId: doc.actorId, document: doc)
        defer { relay.disconnect() }
        try await relay.connect(url: server.url)
        await relay.flushOutboundChanges()
        try await eventually { relay.ackedChangeIds.count >= 2 }
        let thin = ArcaThinClient(documentId: documentId, scopeId: scopeId)
        _ = try await thin.connect(url: server.url)
        let embedded = ArcaPresenceSession(
            relay: relay, identity: try ArcaPresenceIdentity(name: "Local", color: "#E56F44")
        )
        let remote = ArcaPresenceSession(
            client: thin, identity: try ArcaPresenceIdentity(kind: .agent, name: "Remote", color: "#224499")
        )
        let initialHash = doc.stateHash
        let initialObservers = doc.patchObserverCount
        let range = ArcaScalarRange(start: 1, end: 3)
        try await doc.updateSelection(scalarRange: range)
        remote.start()
        try await eventually { remote.sessionId != nil }
        embedded.start()
        doc.shareSelection(for: id, with: embedded)
        try await eventually { remote.participants.first?.range == range }
        remote.setSelection(textId: id, scalarRange: range, visibleText: text)
        try await eventually { embedded.participants.first?.range == range }
        XCTAssertEqual(initialHash, doc.stateHash)
        XCTAssertTrue(doc.outboundChanges.isEmpty)
        embedded.follow(remote.sessionId)
        _ = try await thin.executeStep(.insertText(textId: id, scalarIndex: 0, text: "🍎"), undoable: true)
        let moved = ArcaScalarRange(start: 2, end: 4)
        try await eventually {
            embedded.followedParticipant?.range == moved && remote.participants.first?.range == moved
        }
        relay.disconnect()
        try await eventually { embedded.sessionId == nil && embedded.participants.isEmpty }
        XCTAssertNil(embedded.following)
        try await relay.connect(url: server.url)
        try await eventually { embedded.sessionId == relay.sessionId }
        remote.setSelection(textId: id, scalarRange: ArcaScalarRange(start: 0, end: 0), visibleText: "🍎" + text)
        try await eventually { embedded.participants.first?.range == ArcaScalarRange(start: 0, end: 0) }
        await embedded.stop()
        try await eventually { remote.participants.isEmpty && doc.patchObserverCount == initialObservers }
        // A new session object reusing the same actor begins at sequence one.
        // The uninterrupted thin observer accepted the old sender's leave above.
        relay.disconnect()
        let replacement = ArcaRelaySyncSession(sessionId: doc.actorId, document: doc)
        defer { replacement.disconnect() }
        try await replacement.connect(url: server.url)
        let newcomer = ArcaPresenceSession(
            relay: replacement, identity: try ArcaPresenceIdentity(name: "Replacement", color: "#333333")
        )
        newcomer.start()
        try await eventually { remote.participants.first?.identity.name == "Replacement" }
        await newcomer.stop()
        await remote.stop()
        await thin.disconnect()
    }
}
#endif

#if canImport(AppKit)
extension ArcaNativePresenceTests {
    @MainActor
    func testPresenceSwiftUIEditorReactsToIncomingPeerAndLeave() async throws {
        _ = NSApplication.shared
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 3), scopeId: ArcaId(repeating: 5), actorId: ArcaId(repeating: 1)
        )
        try await doc.insertText(scalarIndex: 0, text: "Shared")
        let pair = try await doc.engine.capturePresenceSelection(
            textId: doc.primaryTextId, scalarRange: ArcaScalarRange(start: 2, end: 2), visibleText: "Shared"
        )
        let who = try ArcaPresenceIdentity(name: "Visitor", color: "#448877")
        let (stream, events) = AsyncStream<ArcaPresenceEvent>.makeStream()
        let presence = ArcaPresenceSession(
            identity: who, documentId: doc.documentId, scopeId: doc.scopeId, events: { stream },
            send: { _ in }, capture: { _, _, _ in nil }, resolve: { await doc.engine.resolvePresenceSelection($0) }
        )
        presence.start()
        let host = NSHostingView(rootView: ArcaNativeTextEditor(document: doc)
            .arcaPresence(presence, manageLifecycle: false).frame(width: 400, height: 240))
        let frame = CGRect(x: 0, y: 0, width: 400, height: 240)
        let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = host
        host.frame = frame
        host.layoutSubtreeIfNeeded()
        func editor(_ view: NSView) -> ArcaEditorTextView? {
            if let text = view as? ArcaEditorTextView { return text }
            for child in view.subviews {
                if let text = editor(child) { return text }
            }
            return nil
        }
        let textView = try XCTUnwrap(editor(host))
        let peer = ArcaId(repeating: 2)
        events.yield(ArcaPresenceEvent(
            sessionId: doc.actorId, peerId: peer, body: try ArcaPresenceUpdate(identity: who, selection: pair).encode()
        ))
        try await eventually {
            host.layoutSubtreeIfNeeded()
            return textView.layer?.sublayers?.contains { $0 is CATextLayer } == true
        }
        events.yield(ArcaPresenceEvent(
            sessionId: doc.actorId, peerId: peer, body: try ArcaPresenceUpdate(identity: who, status: .leave).encode()
        ))
        try await eventually {
            host.layoutSubtreeIfNeeded()
            return textView.layer?.sublayers?.contains { $0 is CATextLayer } != true
        }
        await presence.stop()
    }
}
#endif
