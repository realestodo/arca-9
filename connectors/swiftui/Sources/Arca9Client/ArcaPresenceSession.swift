import Foundation
import Observation

public struct ArcaParticipant: Identifiable, Equatable, Sendable {
    public let id: ArcaId
    public let update: ArcaPresenceUpdate
    public internal(set) var range: ArcaScalarRange?
    public var identity: ArcaPresenceIdentity { update.identity }
    public var textId: ArcaId? { update.selection?.textId }
    public var isIdle: Bool { update.status == .idle }
}

/// Each event carries connection and revision state, even if intermediate events were coalesced.
/// Both transports already discard stale and duplicate sequence numbers before delivery.
package struct ArcaPresenceEvent: Sendable {
    let sessionId: ArcaId?
    let hash: ArcaStateHash?
    let revision: UInt64
    let peerId: ArcaId?
    let body: Data?
    let received: ContinuousClock.Instant

    package init(
        sessionId: ArcaId?, hash: ArcaStateHash? = nil, revision: UInt64 = 0,
        peerId: ArcaId? = nil, body: Data? = nil, received: ContinuousClock.Instant = .now
    ) {
        self.sessionId = sessionId
        self.hash = hash
        self.revision = revision
        self.peerId = peerId
        self.body = body
        self.received = received
    }
}

/// One opt-in presence session per connected document. No presence data enters the change log.
@Observable @MainActor
public final class ArcaPresenceSession {
    public let identity: ArcaPresenceIdentity
    public let documentId: ArcaId
    public let scopeId: ArcaId
    public private(set) var participants: [ArcaParticipant] = []
    public private(set) var following: ArcaId?
    public private(set) var sessionId: ArcaId?
    public private(set) var isRunning = false
    public private(set) var isIdle = false
    public private(set) var lastError: String?

    public var followedParticipant: ArcaParticipant? {
        participants.first { $0.id == following }
    }

    private let events: @MainActor () async -> AsyncStream<ArcaPresenceEvent>
    private let send: @MainActor (ArcaPresenceUpdate) async throws -> Void
    private let capture: @MainActor (ArcaId, ArcaScalarRange, String) async throws -> ArcaPresenceSelection?
    private let resolve: @MainActor (ArcaPresenceSelection) async throws -> ArcaScalarRange?
    @ObservationIgnored private var listener: Task<Void, Never>?
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var publisher: Task<Void, Never>?
    @ObservationIgnored private var captureTask: Task<Void, Never>?
    @ObservationIgnored private var captureRevision: UInt64 = 0
    @ObservationIgnored private var captureError: String?
    @ObservationIgnored private var lastCapture: ContinuousClock.Instant?
    @ObservationIgnored private var resolutions: [ArcaId: Task<Void, Never>] = [:]
    @ObservationIgnored private var lastSeen: [ArcaId: ContinuousClock.Instant] = [:]
    @ObservationIgnored private var lastActivity = ContinuousClock.now
    @ObservationIgnored private var lastSent: ContinuousClock.Instant?
    @ObservationIgnored private var lastHash: ArcaStateHash?
    @ObservationIgnored private var revision: UInt64 = 0
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var publication: UInt64 = 0
    @ObservationIgnored private var localSelection: ArcaPresenceSelection?
    @ObservationIgnored private var pending: (ArcaId, ArcaScalarRange, String)?

    public convenience init(client: ArcaThinClient, identity: ArcaPresenceIdentity) {
        self.init(
            identity: identity, documentId: client.documentId, scopeId: client.scopeId,
            events: { await client.presenceEvents() },
            send: { try await client.publishPresence($0) },
            capture: { try await client.capturePresenceSelection(textId: $0, scalarRange: $1, visibleText: $2) },
            resolve: { try await client.resolvePresenceSelection($0) }
        )
    }

    package init(
        identity: ArcaPresenceIdentity, documentId: ArcaId, scopeId: ArcaId,
        events: @escaping @MainActor () async -> AsyncStream<ArcaPresenceEvent>,
        send: @escaping @MainActor (ArcaPresenceUpdate) async throws -> Void,
        capture: @escaping @MainActor (ArcaId, ArcaScalarRange, String) async throws -> ArcaPresenceSelection?,
        resolve: @escaping @MainActor (ArcaPresenceSelection) async throws -> ArcaScalarRange?
    ) {
        self.identity = identity
        self.documentId = documentId
        self.scopeId = scopeId
        self.events = events
        self.send = send
        self.capture = capture
        self.resolve = resolve
    }

    isolated deinit {
        listener?.cancel()
        timer?.cancel()
        publisher?.cancel()
        captureTask?.cancel()
        for task in resolutions.values { task.cancel() }
    }

    public func start() {
        guard !isRunning else { return }
        isRunning = true
        lastActivity = .now
        isIdle = false
        listener = Task { [weak self, events] in
            for await event in await events() {
                guard !Task.isCancelled else { return }
                self?.receive(event)
            }
        }
        timer = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                self?.tick(at: .now)
            }
        }
    }

    public func stop() async {
        guard isRunning else { return }
        let connected = sessionId != nil
        isRunning = false
        listener?.cancel()
        listener = nil
        timer?.cancel()
        timer = nil
        pending = nil
        localSelection = nil
        resetConnection()
        if connected {
            do { try await send(ArcaPresenceUpdate(identity: identity, status: .leave)) }
            catch { lastError = String(describing: error) }
        }
    }

    public func follow(_ id: ArcaId?) {
        following = participants.first { $0.id == id }?.id
    }

    public func activity() {
        lastActivity = .now
        if isIdle {
            isIdle = false
            schedulePublication()
        }
    }

    /// Call from custom editors with the exact displayed text, before asynchronous capture.
    public func setSelection(textId: ArcaId, scalarRange: ArcaScalarRange, visibleText: String) {
        activity()
        captureRevision &+= 1
        pending = (textId, scalarRange, visibleText)
        scheduleCapture()
    }

    /// Hosts that already maintain anchored selections can avoid a redundant capture.
    public func setSelection(_ selection: ArcaPresenceSelection?) {
        activity()
        guard pending != nil || localSelection != selection else { return }
        captureRevision &+= 1
        captureError = nil
        pending = nil
        localSelection = selection
        schedulePublication()
    }

    public func clearSelection(for textId: ArcaId) {
        if (pending?.0 ?? localSelection?.textId) == textId { setSelection(nil) }
    }

    private func resetConnection() {
        sessionId = nil
        publisher?.cancel()
        publisher = nil
        captureTask?.cancel()
        captureTask = nil
        lastCapture = nil
        captureError = nil
        lastSent = nil
        following = nil
        participants.removeAll()
        lastSeen.removeAll()
        for task in resolutions.values { task.cancel() }
        resolutions.removeAll()
    }

    func tick(at now: ContinuousClock.Instant) {
        for (id, seen) in lastSeen where seen.duration(to: now) >= ArcaPresenceWatermarks.expiry { remove(id) }
        let idle = lastActivity.duration(to: now) >= .seconds(15)
        let changed = isIdle != idle
        isIdle = idle
        if changed || (publisher == nil && (lastSent?.duration(to: now) ?? .seconds(5)) >= .seconds(5)) {
            schedulePublication()
        }
    }

    /// One capture at a time, keeping only the latest displayed selection. A slow
    /// or superseded read must never block heartbeats or publication of a clear.
    private func scheduleCapture() {
        guard sessionId != nil, pending != nil, captureTask == nil else { return }
        captureTask = Task { [weak self, capture] in
            while !Task.isCancelled {
                if let last = self?.lastCapture {
                    do { try await Task.sleep(until: last.advanced(by: .milliseconds(67)), clock: .continuous) }
                    catch { return }
                }
                guard let (id, range, text) = self?.pending, !Task.isCancelled else { break }
                let revision = self?.captureRevision
                self?.lastCapture = .now
                var pair: ArcaPresenceSelection?
                var failure: String?
                do { pair = try await capture(id, range, text) }
                catch { failure = String(describing: error) }
                guard !Task.isCancelled, let self else { return }
                guard revision == self.captureRevision else { continue }
                self.captureError = failure
                self.localSelection = pair
                self.pending = nil
                self.schedulePublication()
                break
            }
            if !Task.isCancelled { self?.captureTask = nil }
        }
    }

    private func schedulePublication() {
        guard sessionId != nil else { return }
        publication &+= 1
        guard publisher == nil else { return }
        publisher = Task { [weak self] in
            while !Task.isCancelled {
                if let last = self?.lastSent {
                    do { try await Task.sleep(until: last.advanced(by: .milliseconds(67)), clock: .continuous) }
                    catch { return }
                }
                guard let self, !Task.isCancelled else { return }
                let token = self.publication
                do {
                    let update = try ArcaPresenceUpdate(
                        identity: self.identity, status: self.isIdle ? .idle : .active,
                        selection: self.pending == nil ? self.localSelection : nil
                    )
                    self.lastSent = .now
                    try await self.send(update)
                    guard !Task.isCancelled else { return }
                    self.lastError = self.captureError
                } catch {
                    guard !Task.isCancelled else { return }
                    self.lastError = String(describing: error)
                    self.lastSent = .now
                }
                if token == self.publication {
                    self.publisher = nil
                    return
                }
            }
        }
    }

    func receive(_ event: ArcaPresenceEvent) {
        if event.sessionId != sessionId {
            resetConnection()
            sessionId = event.sessionId
            scheduleCapture()
            schedulePublication()
        }
        guard let sessionId else { return }
        if lastHash != event.hash || revision != event.revision {
            lastHash = event.hash
            revision = event.revision
            generation &+= 1
            for peer in participants { resolvePeer(peer.id) }
        }
        guard let id = event.peerId, id != sessionId, let bytes = event.body else { return }
        let update: ArcaPresenceUpdate
        do { update = try ArcaPresenceUpdate.decode(bytes) }
        catch { return } // Raw presence remains available on the underlying client.
        if update.status == .leave {
            remove(id)
            return
        }
        lastSeen[id] = event.received
        if let index = participants.firstIndex(where: { $0.id == id }) {
            let old = participants[index]
            let same = old.update.selection == update.selection
            if old.update != update {
                participants[index] = ArcaParticipant(id: id, update: update, range: same ? old.range : nil)
            }
            if same && old.range != nil { return }
        } else {
            participants.append(ArcaParticipant(id: id, update: update))
        }
        resolvePeer(id)
    }

    private func remove(_ id: ArcaId) {
        resolutions.removeValue(forKey: id)?.cancel()
        participants.removeAll { $0.id == id }
        lastSeen.removeValue(forKey: id)
        if following == id { following = nil }
    }

    /// One in-flight read per peer. A newer anchor or revision supersedes a slow read.
    private func resolvePeer(_ id: ArcaId) {
        guard resolutions[id] == nil, participants.first(where: { $0.id == id })?.update.selection != nil else { return }
        resolutions[id] = Task { [weak self, resolve] in
            while !Task.isCancelled {
                guard let selection = self?.participants.first(where: { $0.id == id })?.update.selection else { break }
                let version = self?.generation
                let range: ArcaScalarRange?
                do { range = try await resolve(selection) }
                catch { range = nil } // A failed read hides only this peer's decoration.
                guard !Task.isCancelled, let self,
                      let index = self.participants.firstIndex(where: { $0.id == id }) else { return }
                guard version == self.generation, self.participants[index].update.selection == selection else { continue }
                self.participants[index].range = range
                break
            }
            if !Task.isCancelled { self?.resolutions[id] = nil }
        }
    }
}
