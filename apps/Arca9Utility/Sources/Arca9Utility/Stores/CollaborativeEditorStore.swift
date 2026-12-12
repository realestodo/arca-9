import Arca9SwiftUI
import Arca9TestSupport
import Foundation
import Observation

@MainActor
@Observable
final class CollaborativeEditorStore {
    let documentId: ArcaId
    let scopeId: ArcaId
    private(set) var primaryTextId: ArcaId = .zero
    let actorA: ArcaId
    let actorB: ArcaId

    private(set) var replicaA: ArcaObservableDocument?
    private(set) var replicaB: ArcaObservableDocument?
    private(set) var sessionA: ArcaRelaySyncSession?
    private(set) var sessionB: ArcaRelaySyncSession?
    private(set) var presence: StudioPresence?

    private(set) var relayURLString: String = "Offline"
    private(set) var statusBanner: String = "Initializing runtime replicas..."
    private(set) var isRelayRunning: Bool = false
    private(set) var isConnected: Bool = false
    private(set) var patchLog: [String] = []

    var isConverged: Bool {
        guard let replicaA, let replicaB else { return true }
        return replicaA.stateHash == replicaB.stateHash
    }

    var ackCountA: Int {
        sessionA?.ackedChangeIds.count ?? 0
    }

    var ackCountB: Int {
        sessionB?.ackedChangeIds.count ?? 0
    }

    @ObservationIgnored
    private var relayServer: ArcaManagedRelayServer?

    init() {
        self.documentId = ArcaId(repeating: 0x41)
        self.scopeId = ArcaId(repeating: 0x42)
        self.actorA = (try? ArcaId(repeatingNonZero: 0x01)) ?? ArcaId(repeating: 0x01)
        self.actorB = (try? ArcaId(repeatingNonZero: 0x02)) ?? ArcaId(repeating: 0x02)
    }

    private func ensureReplicasInitialized() async throws -> (
        docA: ArcaObservableDocument,
        docB: ArcaObservableDocument,
        sessA: ArcaRelaySyncSession,
        sessB: ArcaRelaySyncSession
    ) {
        if let docA = replicaA, let docB = replicaB, let sessA = sessionA, let sessB = sessionB {
            return (docA, docB, sessA, sessB)
        }
        // A text exists only after a host command created it (ADR-0022 decision 2.3, RT1): replica
        // A creates the primary text, and the identity that the runtime derives is the one that
        // replica B names.
        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: documentId,
            scopeId: scopeId,
            actorId: actorA
        )
        let docB = try await ArcaObservableDocument.open(
            documentId: documentId,
            scopeId: scopeId,
            actorId: actorB,
            primaryTextId: docA.primaryTextId
        )
        let sessA = ArcaRelaySyncSession(sessionId: actorA, document: docA)
        let sessB = ArcaRelaySyncSession(sessionId: actorB, document: docB)

        _ = docA.addPatchObserver { [weak self] event in
            self?.recordPatchEvent(replicaLabel: "Replica A", event: event)
        }
        _ = docB.addPatchObserver { [weak self] event in
            self?.recordPatchEvent(replicaLabel: "Replica B", event: event)
        }

        self.presence = try StudioPresence(sessionA: sessA, sessionB: sessB)
        self.primaryTextId = docA.primaryTextId
        self.replicaA = docA
        self.replicaB = docB
        self.sessionA = sessA
        self.sessionB = sessB
        return (docA, docB, sessA, sessB)
    }

    func startLiveRelayAndSeedIfNeeded() async {
        guard !isRelayRunning else { return }
        do {
            let (docA, _, sessA, sessB) = try await ensureReplicasInitialized()
            let server = try ArcaManagedRelayServer.start(
                documentId: documentId,
                scopeId: scopeId
            )
            self.relayServer = server
            self.relayURLString = server.url.absoluteString
            self.statusBanner = "Connecting Replica A & Replica B to \(server.url.absoluteString)..."

            // Replica B connects first, so that the root text creation that replica A flushes on
            // connect is fanned out to it (the relay delivers a change to connected replicas).
            try await sessB.connect(url: server.url)
            try await sessA.connect(url: server.url)
            self.isRelayRunning = true
            self.isConnected = true

            if docA.primaryTextBuffer.isEmpty {
                let seedText = """
                Arca-9 Native Collaborative Editor (F3)
                Type in either replica, use macOS IME composition (e.g. Option+E or Pinyin), navigate across 👨‍👩‍👧‍👦 grapheme clusters, and watch incremental UTF-16 patches & selection anchors converge live over the Rust WebSocket relay.
                """
                _ = try await docA.insertText(scalarIndex: 0, text: seedText)
                try await docA.updateSelection(scalarRange: ArcaScalarRange(start: 7, end: 34))
                presence?.alice.setSelection(
                    textId: primaryTextId, scalarRange: docA.selectionScalarRange, visibleText: docA.primaryVisibleText
                )
                _ = try await docA.addCommentOnSelection(
                    body: "Anchored to 'Native Collaborative Editor' via text-anchor-v1",
                    author: "alice"
                )
                await sessA.flushOutboundChanges()
            }
            self.statusBanner = "Live two-replica sync active over \(server.url.absoluteString)"
        } catch {
            self.statusBanner = "Relay error: \(error.localizedDescription)"
        }
    }

    func toggleConnection() async {
        guard let server = relayServer, let sessA = sessionA, let sessB = sessionB else { return }
        if isConnected {
            sessA.disconnect()
            sessB.disconnect()
            isConnected = false
            statusBanner = "Offline mode — edits commit locally and queue until Reconnect."
        } else {
            do {
                try await sessA.connect(url: server.url)
                try await sessB.connect(url: server.url)
                isConnected = true
                statusBanner = "Reconnected to \(server.url.absoluteString) — queued offline changes flushed."
            } catch {
                statusBanner = "Reconnect error: \(error.localizedDescription)"
            }
        }
    }

    func runConcurrentEditAndSelectionRemapDemo() async {
        guard let docA = replicaA, let docB = replicaB, let sessA = sessionA, let sessB = sessionB else {
            return
        }
        do {
            let textA = docA.primaryVisibleText
            if let range = textA.range(of: "Collaborative") {
                let startScalar = UInt64(textA.unicodeScalars.distance(
                    from: textA.unicodeScalars.startIndex,
                    to: range.lowerBound.samePosition(in: textA.unicodeScalars) ?? textA.unicodeScalars.startIndex
                ))
                let endScalar = UInt64(textA.unicodeScalars.distance(
                    from: textA.unicodeScalars.startIndex,
                    to: range.upperBound.samePosition(in: textA.unicodeScalars) ?? textA.unicodeScalars.startIndex
                ))
                let range = ArcaScalarRange(start: startScalar, end: endScalar)
                try await docA.updateSelection(scalarRange: range)
                // The demo moves the selection programmatically, outside the native text delegate.
                let anchors = try await docA.engine.capturePresenceSelection(
                    textId: primaryTextId, scalarRange: range, visibleText: textA
                )
                presence?.alice.setSelection(anchors)
            }

            // Replica B concurrently inserts a multi-scalar emoji prefix at offset 0
            _ = try await docB.insertText(scalarIndex: 0, text: "✨ [Live Peer Edit] ")
            // Replica A concurrently appends at the end of the document
            let endA = UInt64(docA.primaryTextBuffer.totalScalarCount)
            _ = try await docA.insertText(scalarIndex: endA, text: "\n• Concurrent edit committed locally without network wait.")

            await sessA.flushOutboundChanges()
            await sessB.flushOutboundChanges()
            statusBanner = "Concurrent edits fanned out over relay; Replica A selection remapped via text-anchor-v1."
        } catch {
            statusBanner = "Concurrent demo error: \(error.localizedDescription)"
        }
    }

    func addSampleComment(on replica: ArcaObservableDocument, author: String) {
        replica.enqueueUIEdit(label: "addSampleComment") { [weak self] doc in
            do {
                _ = try await doc.addCommentOnSelection(
                    body: "Comment by \(author) at [\(doc.selectionScalarRange.start)..\(doc.selectionScalarRange.end))",
                    author: author
                )
            } catch {
                self?.statusBanner = "Comment error: \(error.localizedDescription)"
                throw error
            }
        }
    }

    private func recordPatchEvent(replicaLabel: String, event: ArcaEditorPatchEvent) {
        let source = event.isRemote ? "remote-fanout" : "local-commit"
        for patch in event.patches {
            let desc: String
            switch patch {
            case .textInserted(_, let range, let text):
                let preview = text.replacingOccurrences(of: "\n", with: "⏎")
                let clipped = preview.count > 28 ? String(preview.prefix(28)) + "…" : preview
                desc = "TextInserted utf16[\(range.start)..+\(range.len)] \"\(clipped)\""
            case .textDeleted(_, let range):
                desc = "TextDeleted utf16[\(range.start)..\(range.end))"
            case .marksChanged(_, let range):
                desc = "MarksChanged utf16[\(range.start)..\(range.end))"
            case .commentChanged(let cid):
                desc = "CommentChanged id=\(cid.hex.prefix(8))"
            default:
                desc = "\(patch)"
            }
            let entry = "[\(replicaLabel) • \(source) #\(event.sequence)] \(desc) -> sel[\(event.resolvedSelectionScalarRange.start)..\(event.resolvedSelectionScalarRange.end))"
            patchLog.insert(entry, at: 0)
            if patchLog.count > 40 {
                patchLog.removeLast(patchLog.count - 40)
            }
        }
    }
}
