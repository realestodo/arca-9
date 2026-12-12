import Arca9Client
import Foundation

public extension ArcaPresenceSession {
    convenience init(relay: ArcaRelaySyncSession, identity: ArcaPresenceIdentity) {
        let document = relay.document
        self.init(
            identity: identity, documentId: document.documentId, scopeId: document.scopeId,
            events: { relay.presenceEvents() },
            send: { try await relay.sendPresence($0) },
            capture: {
                try await document.engine.capturePresenceSelection(textId: $0, scalarRange: $1, visibleText: $2)
            },
            resolve: { await document.engine.resolvePresenceSelection($0) }
        )
    }
}

public extension ArcaDocumentActor {
    /// Both endpoints and the displayed-text check share a single engine turn.
    func capturePresenceSelection(
        textId: ArcaId, scalarRange: ArcaScalarRange, visibleText: String
    ) throws -> ArcaPresenceSelection? {
        guard scalarRange.start <= scalarRange.end,
              scalarRange.end <= visibleText.unicodeScalars.count,
              try self.visibleText(textId: textId).utf8.elementsEqual(visibleText.utf8),
              let pair = captureSelectionAnchors(textId: textId, scalarRange: scalarRange) else { return nil }
        return try ArcaPresenceSelection(
            textId: textId, startAnchor: pair.startAnchor, endAnchor: pair.endAnchor
        )
    }

    func resolvePresenceSelection(_ selection: ArcaPresenceSelection) -> ArcaScalarRange? {
        resolveSelectionAnchors(ArcaSelectionAnchorPair(
            textId: selection.textId, startAnchor: selection.startAnchor, endAnchor: selection.endAnchor
        ))
    }
}
