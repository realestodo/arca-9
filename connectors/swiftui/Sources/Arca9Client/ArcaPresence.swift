import Foundation

/// A peer's self-reported display identity. The relay session ID identifies the peer.
public struct ArcaPresenceIdentity: Equatable, Sendable {
    public enum Kind: UInt64, Sendable { case human, agent }

    public let kind: Kind
    public let name: String
    public let color: String

    public init(kind: Kind = .human, name: String, color: String) throws {
        guard (1...64).contains(name.utf8.count), !name.unicodeScalars.contains(where: {
            switch $0.value {
            case 0...31, 127...159, 0x061C, 0x200E...0x200F, 0x202A...0x202E, 0x2066...0x2069: true
            default: false
            }
        }) else { throw ArcaError.invalidCbor("Invalid presence name") }
        guard color.utf8.count == 7, color.utf8.first == 35,
              color.utf8.dropFirst().allSatisfy({
                  (48...57).contains($0) || (65...70).contains($0) || (97...102).contains($0)
              }) else { throw ArcaError.invalidCbor("Expected a #RRGGBB presence color") }
        self.kind = kind
        self.name = name
        self.color = color
    }
}

public struct ArcaPresenceSelection: Equatable, Sendable {
    public let textId: ArcaId
    public let startAnchor: ArcaTextAnchor
    public let endAnchor: ArcaTextAnchor

    public init(textId: ArcaId, startAnchor: ArcaTextAnchor, endAnchor: ArcaTextAnchor) throws {
        for anchor in [startAnchor, endAnchor] {
            guard try anchor.validated().textId == textId else {
                throw ArcaError.invalidCbor("Presence anchor text ID mismatch")
            }
        }
        self.textId = textId
        self.startAnchor = startAnchor
        self.endAnchor = endAnchor
    }
}

extension ArcaTextAnchor {
    func validated() throws -> ArcaDecodedTextAnchorV1 {
        guard (1...256).contains(cborBytes.count) else {
            throw ArcaError.invalidCbor("Expected 1 to 256 anchor bytes")
        }
        return try ArcaReapplyPlanCodec.decodeTextAnchorV1(cborBytes)
    }
}

/// Canonical, ephemeral payload for the existing opaque PresenceUpdate frame.
public struct ArcaPresenceUpdate: Equatable, Sendable {
    public enum Status: UInt64, Sendable { case active, idle, leave }

    public let identity: ArcaPresenceIdentity
    public let status: Status
    public let selection: ArcaPresenceSelection?

    public init(
        identity: ArcaPresenceIdentity,
        status: Status = .active,
        selection: ArcaPresenceSelection? = nil
    ) throws {
        guard status != .leave || selection == nil else {
            throw ArcaError.invalidCbor("Leave must have a null selection")
        }
        self.identity = identity
        self.status = status
        self.selection = selection
    }

    public func encode() -> Data {
        let range: ArcaCborCodec.Value = selection.map {
            .array([.bytes($0.textId.data), .bytes($0.startAnchor.cborBytes), .bytes($0.endAnchor.cborBytes)])
        } ?? .null
        return ArcaCborCodec.encodeValue(.array([
            .text("arca9.presence"), .uint(1), .uint(identity.kind.rawValue),
            .text(identity.name), .text(identity.color), .uint(status.rawValue), range
        ]))
    }

    public static func decode(_ body: Data) throws -> Self {
        guard body.count <= 768, case .array(let fields) = try ArcaCborCodec.decodeRoot(body),
              fields.count == 7, fields[0] == .text("arca9.presence"), fields[1] == .uint(1),
              case .uint(let kindTag) = fields[2], let kind = ArcaPresenceIdentity.Kind(rawValue: kindTag),
              case .text(let name) = fields[3], case .text(let color) = fields[4],
              case .uint(let statusTag) = fields[5], let status = Status(rawValue: statusTag) else {
            throw ArcaError.invalidCbor("Invalid presence v1 payload")
        }
        let identity = try ArcaPresenceIdentity(kind: kind, name: name, color: color)
        if fields[6] == .null { return try Self(identity: identity, status: status) }
        guard case .array(let range) = fields[6], range.count == 3,
              case .bytes(let text) = range[0], text.count == 16,
              case .bytes(let start) = range[1], case .bytes(let end) = range[2] else {
            throw ArcaError.invalidCbor("Invalid presence selection")
        }
        return try Self(identity: identity, status: status, selection: ArcaPresenceSelection(
            textId: ArcaId(data: text),
            startAnchor: ArcaTextAnchor(cborBytes: start),
            endAnchor: ArcaTextAnchor(cborBytes: end)
        ))
    }
}

public extension ArcaThinClient {
    func anchorAt(
        textId: ArcaId,
        scalarIndex: UInt64,
        association: ArcaAnchorAssociation
    ) async throws -> ArcaTextAnchor {
        let query = ArcaReadQuery.anchorAt(textId: textId, scalarIndex: scalarIndex, association: association)
        guard let result = try await presenceRead(query) else {
            throw ArcaError.conformanceFailure("StaleProjectionRevision: anchor read did not match the current state")
        }
        return try ArcaReadCodec.decodeTextAnchor(result, textId: textId, association: association)
    }

    func resolveAnchor(_ anchor: ArcaTextAnchor) async throws -> UInt64? {
        guard let result = try await presenceRead(.resolveAnchor(anchor)) else { return nil }
        return try ArcaReadCodec.decodeResolvedAnchor(result)
    }

    /// A single atomic read guards both anchors against concurrent edits to the displayed text.
    func capturePresenceSelection(
        textId: ArcaId,
        scalarRange: ArcaScalarRange,
        visibleText: String
    ) async throws -> ArcaPresenceSelection? {
        guard scalarRange.start <= scalarRange.end, scalarRange.end <= visibleText.unicodeScalars.count else {
            return nil
        }
        let end: ArcaAnchorAssociation = scalarRange.start == scalarRange.end ? .afterConcurrent : .beforeConcurrent
        guard let view = try await presenceRead(.batch([
            .text(textId),
            .anchorAt(textId: textId, scalarIndex: scalarRange.start, association: .afterConcurrent),
            .anchorAt(textId: textId, scalarIndex: scalarRange.end, association: end)
        ])) else { return nil }
        let result = try ArcaReadCodec.decodeReadBatchView(view).entries
        guard result.count == 3 else { throw ArcaError.invalidCbor("Incomplete presence capture") }
        let text = try ArcaReadCodec.decodeTextView(result[0])
        guard text.textId == textId, text.visible.utf8.elementsEqual(visibleText.utf8) else { return nil }
        return try ArcaPresenceSelection(
            textId: textId,
            startAnchor: ArcaReadCodec.decodeTextAnchor(result[1], textId: textId, association: .afterConcurrent),
            endAnchor: ArcaReadCodec.decodeTextAnchor(result[2], textId: textId, association: end)
        )
    }

    func resolvePresenceSelection(_ selection: ArcaPresenceSelection) async throws -> ArcaScalarRange? {
        guard let view = try await presenceRead(.batch([
            .resolveAnchor(selection.startAnchor), .resolveAnchor(selection.endAnchor)
        ])) else { return nil }
        let result = try ArcaReadCodec.decodeReadBatchView(view).entries
        guard result.count == 2 else { throw ArcaError.invalidCbor("Incomplete presence resolution") }
        guard let start = try ArcaReadCodec.decodeResolvedAnchor(result[0]),
              let end = try ArcaReadCodec.decodeResolvedAnchor(result[1]) else { return nil }
        return ArcaScalarRange(start: min(start, end), end: max(start, end))
    }

    func publishPresence(_ update: ArcaPresenceUpdate) async throws {
        try await publishPresence(update.encode())
    }
}

/// A replacement sender can reclaim the same relay identity. Restart its sequence
/// only across a completed typed lifecycle. Opaque bodies retain strict ordering.
package struct ArcaPresenceWatermarks {
    static let expiry: Duration = .seconds(20)
    private var latest: [ArcaId: (sequence: UInt64, time: ContinuousClock.Instant)] = [:]

    package init() {}

    package mutating func accept(
        _ peer: ArcaId, sequence: UInt64, body: Data, previousBody: Data?,
        at now: ContinuousClock.Instant = .now
    ) -> Bool {
        guard sequence > 0 else { return false }
        if let last = latest[peer], sequence <= last.sequence {
            guard let previousBody else { return false }
            do {
                let prior = try ArcaPresenceUpdate.decode(previousBody)
                guard prior.status == .leave || last.time.duration(to: now) >= Self.expiry else { return false }
                _ = try ArcaPresenceUpdate.decode(body)
            } catch {
                return false
            }
        }
        latest[peer] = (sequence, now)
        return true
    }

    package mutating func removeAll() { latest.removeAll() }
}
