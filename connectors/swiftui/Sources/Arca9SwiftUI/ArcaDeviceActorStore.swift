import Arca9Client
import Foundation
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#endif

/// Reason why a device actor lease issued a fresh `ActorId` instead of reusing a persisted one
/// (`ADR-0029` Addition C).
public enum ArcaDeviceActorRotationReason: String, Equatable, Sendable {
    /// Clean reuse of the previously persisted `(documentId, scopeId)` `ActorId`.
    case none
    /// No record existed in storage for this `(documentId, scopeId)`.
    case freshStorage
    /// Stored record was malformed, wrong schema version, or contained an invalid/zero `ActorId`.
    case corruptRecord
    /// Previous session ended with `ambiguous == true` (unacknowledged or crashed outbound writes).
    case ambiguousPreviousSession
    /// Another session or OS process holds the exclusive `flock` for this `(documentId, scopeId)`.
    case lockContended
    /// Backing storage failed during read or write; failed closed onto an ephemeral `ActorId`.
    case storageUnavailable
    /// A local commit occurred before initial catch-up completed, requiring immediate rotation.
    case preCatchUpLocalCommit
}

/// Persisted JSON record stored per `(documentId, scopeId)` under Addition C.
public struct ArcaDeviceActorRecord: Codable, Equatable, Sendable {
    public static let currentVersion: Int = 1

    public let version: Int
    public let actorIdHex: String
    public let ambiguous: Bool
    public let updatedAtMs: UInt64

    public init(
        version: Int = Self.currentVersion,
        actorIdHex: String,
        ambiguous: Bool,
        updatedAtMs: UInt64 = UInt64(Date().timeIntervalSince1970 * 1000.0)
    ) {
        self.version = version
        self.actorIdHex = actorIdHex
        self.ambiguous = ambiguous
        self.updatedAtMs = updatedAtMs
    }
}

/// Abstract durable key-value store backing `ArcaDeviceActorLeaseManager`.
public protocol ArcaDeviceActorStorage: Sendable {
    func read(key: String) async throws -> Data?
    func write(key: String, data: Data) async throws
    func remove(key: String) async throws
}

/// Handle representing a held exclusive cross-process or in-process lock for one `(documentId, scopeId)`.
public protocol ArcaDeviceActorLockHandle: Sendable {
    func release() async
}

/// Abstract non-blocking exclusive lock provider backing `ArcaDeviceActorLeaseManager`.
public protocol ArcaDeviceActorLock: Sendable {
    func tryAcquire(key: String) async -> ArcaDeviceActorLockHandle?
}

/// File-backed atomic JSON persistence for Addition C device actor records (`<dir>/<doc>-<scope>.json`).
public final class ArcaFileDeviceActorStorage: ArcaDeviceActorStorage, @unchecked Sendable {
    public let directory: URL

    public init(directory: URL) throws {
        self.directory = directory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    private func fileURL(for key: String) -> URL {
        directory.appendingPathComponent("\(key).json", isDirectory: false)
    }

    public func read(key: String) async throws -> Data? {
        let url = fileURL(for: key)
        guard FileManager.default.fileExists(atPath: url.path) else {
            return nil
        }
        return try Data(contentsOf: url)
    }

    public func write(key: String, data: Data) async throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let url = fileURL(for: key)
        try data.write(to: url, options: [.atomic])
    }

    public func remove(key: String) async throws {
        let url = fileURL(for: key)
        if FileManager.default.fileExists(atPath: url.path) {
            try FileManager.default.removeItem(at: url)
        }
    }
}

private final class ArcaFlockHandle: ArcaDeviceActorLockHandle, @unchecked Sendable {
    private let lock = NSLock()
    private var fd: Int32

    init(fd: Int32) {
        self.fd = fd
    }

    deinit {
        releaseSync()
    }

    private func releaseSync() {
        lock.lock()
        let current = fd
        fd = -1
        lock.unlock()
        guard current >= 0 else { return }
        _ = flock(current, LOCK_UN)
        _ = close(current)
    }

    func release() async {
        releaseSync()
    }
}

/// Cross-process and same-process non-blocking exclusive `flock(fd, LOCK_EX | LOCK_NB)` lock provider
/// (`<dir>/<doc>-<scope>.lock`).
public final class ArcaFlockDeviceActorLock: ArcaDeviceActorLock, @unchecked Sendable {
    public let directory: URL

    public init(directory: URL) throws {
        self.directory = directory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    private func lockURL(for key: String) -> URL {
        directory.appendingPathComponent("\(key).lock", isDirectory: false)
    }

    public func tryAcquire(key: String) async -> ArcaDeviceActorLockHandle? {
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        } catch {
            return nil
        }
        let path = lockURL(for: key).path
        let fd = open(path, O_CREAT | O_RDWR | O_CLOEXEC, S_IRUSR | S_IWUSR)
        guard fd >= 0 else {
            return nil
        }
        if flock(fd, LOCK_EX | LOCK_NB) != 0 {
            _ = close(fd)
            return nil
        }
        return ArcaFlockHandle(fd: fd)
    }
}

/// In-memory `ArcaDeviceActorStorage` adapter for deterministic unit and fault-injection tests.
public actor ArcaMemoryDeviceActorStorage: ArcaDeviceActorStorage {
    private var store: [String: Data] = [:]
    public var failReads: Bool = false
    public var failWrites: Bool = false

    public init() {}

    public func setFailReads(_ value: Bool) {
        failReads = value
    }

    public func setFailWrites(_ value: Bool) {
        failWrites = value
    }

    public func writeRaw(key: String, data: Data) {
        store[key] = data
    }

    public func clear() {
        store.removeAll()
    }

    public func read(key: String) async throws -> Data? {
        if failReads {
            throw ArcaError.conformanceFailure("Injected storage read failure")
        }
        return store[key]
    }

    public func write(key: String, data: Data) async throws {
        if failWrites {
            throw ArcaError.conformanceFailure("Injected storage write failure")
        }
        store[key] = data
    }

    public func remove(key: String) async throws {
        store.removeValue(forKey: key)
    }
}

private final class ArcaMemoryLockHandle: ArcaDeviceActorLockHandle, @unchecked Sendable {
    private let key: String
    private let token: UInt64
    private let owner: ArcaMemoryDeviceActorLock
    private let guardLock = NSLock()
    private var released = false

    init(key: String, token: UInt64, owner: ArcaMemoryDeviceActorLock) {
        self.key = key
        self.token = token
        self.owner = owner
    }

    private func markReleasedOnce() -> Bool {
        guardLock.withLock {
            if released {
                return false
            }
            released = true
            return true
        }
    }

    func release() async {
        guard markReleasedOnce() else { return }
        await owner.releaseKey(key, token: token)
    }
}

/// In-memory non-blocking exclusive lock adapter for deterministic unit tests.
public actor ArcaMemoryDeviceActorLock: ArcaDeviceActorLock {
    private var held: [String: UInt64] = [:]
    private var nextToken: UInt64 = 1

    public init() {}

    public func tryAcquire(key: String) async -> ArcaDeviceActorLockHandle? {
        guard held[key] == nil else {
            return nil
        }
        let token = nextToken
        nextToken &+= 1
        held[key] = token
        return ArcaMemoryLockHandle(key: key, token: token, owner: self)
    }

    fileprivate func releaseKey(_ key: String, token: UInt64) {
        if held[key] == token {
            held.removeValue(forKey: key)
        }
    }
}

/// Active Addition C lease for one `(documentId, scopeId)` session, enforcing the zero-`ActorFork`
/// persistence invariant:
/// 1. Persist `ambiguous = true` BEFORE transmitting outbound changes.
/// 2. Clear `ambiguous = false` ONLY upon full quiescence after `Ack` (and only if initial catch-up
///    completed before any local commit and no write was rejected).
/// 3. Rotate the local runtime onto a fresh random non-zero 16-byte `ActorId` BEFORE calling `release()`.
public actor ArcaDeviceActorLease {
    public let documentId: ArcaId
    public let scopeId: ArcaId
    public let storageKey: String
    public let reused: Bool
    public let holdsExclusiveLock: Bool

    public private(set) var actorId: ArcaId
    public private(set) var rotationReason: ArcaDeviceActorRotationReason
    public private(set) var caughtUp: Bool = false
    public private(set) var ambiguous: Bool = false
    public private(set) var hasRejectedWrite: Bool = false
    public private(set) var isReleased: Bool = false

    private let storage: ArcaDeviceActorStorage
    private var lockHandle: ArcaDeviceActorLockHandle?
    private var latestWriteEpoch: UInt64 = 0

    internal init(
        documentId: ArcaId,
        scopeId: ArcaId,
        storageKey: String,
        actorId: ArcaId,
        reused: Bool,
        holdsExclusiveLock: Bool,
        rotationReason: ArcaDeviceActorRotationReason,
        storage: ArcaDeviceActorStorage,
        lockHandle: ArcaDeviceActorLockHandle?
    ) {
        self.documentId = documentId
        self.scopeId = scopeId
        self.storageKey = storageKey
        self.actorId = actorId
        self.reused = reused
        self.holdsExclusiveLock = holdsExclusiveLock
        self.rotationReason = rotationReason
        self.storage = storage
        self.lockHandle = lockHandle
    }

    /// Persists `ambiguous = true` to durable storage BEFORE sending outbound changes.
    /// Must be awaited before bytes leave the socket.
    /// Returns `true` when durable persistence succeeded (or when the lease holds an ephemeral
    /// non-persisted actor), and `false` when durable persistence failed and the caller MUST fail
    /// closed before transmitting bytes.
    @discardableResult
    public func markAmbiguousBeforeSend() async -> Bool {
        ambiguous = true
        return await persistRecord(actorId: actorId, ambiguous: true)
    }

    internal func markAmbiguousBeforeSend(writeEpoch: UInt64) async -> Bool {
        if writeEpoch > latestWriteEpoch {
            latestWriteEpoch = writeEpoch
        }
        ambiguous = true
        return await persistRecord(actorId: actorId, ambiguous: true)
    }

    /// Marks the lease ambiguous in memory and durable storage.
    public func markAmbiguous() async {
        ambiguous = true
        _ = await persistRecord(actorId: actorId, ambiguous: true)
    }

    internal func markAmbiguous(writeEpoch: UInt64) async {
        if writeEpoch > latestWriteEpoch {
            latestWriteEpoch = writeEpoch
        }
        ambiguous = true
        _ = await persistRecord(actorId: actorId, ambiguous: true)
    }

    /// Marks a write rejected (e.g., Nack) and forces `ambiguous = true` so the next session rotates.
    public func markRejectedWrite() async {
        hasRejectedWrite = true
        ambiguous = true
        _ = await persistRecord(actorId: actorId, ambiguous: true)
    }

    internal func markRejectedWrite(writeEpoch: UInt64) async {
        if writeEpoch > latestWriteEpoch {
            latestWriteEpoch = writeEpoch
        }
        hasRejectedWrite = true
        ambiguous = true
        _ = await persistRecord(actorId: actorId, ambiguous: true)
    }

    /// Records that initial catch-up has finished cleanly before any local edits.
    public func markCaughtUp() async {
        guard rotationReason != .preCatchUpLocalCommit else { return }
        caughtUp = true
        if !ambiguous && !hasRejectedWrite {
            _ = await persistRecord(actorId: actorId, ambiguous: false)
        }
    }

    /// Clears `ambiguous = false` in durable storage once all outbound changes are acknowledged
    /// and the session is fully quiescent.
    public func clearAmbiguousOnQuiescence() async {
        guard caughtUp, !hasRejectedWrite, rotationReason != .preCatchUpLocalCommit else { return }
        ambiguous = false
        _ = await persistRecord(actorId: actorId, ambiguous: false)
    }

    internal func clearAmbiguousOnQuiescence(ifAtMostEpoch epoch: UInt64) async {
        guard caughtUp,
              !hasRejectedWrite,
              rotationReason != .preCatchUpLocalCommit,
              latestWriteEpoch <= epoch else {
            return
        }
        ambiguous = false
        _ = await persistRecord(actorId: actorId, ambiguous: false)
    }

    /// Invoked if a local commit occurred before initial catch-up completed: immediately rotates onto
    /// a fresh random non-zero 16-byte `ActorId` and persists `ambiguous = true` (fail-closed).
    /// Idempotent once rotated for pre-catch-up commit or after catch-up has completed.
    @discardableResult
    public func onLocalCommitBeforeCatchUp() async -> ArcaId {
        if caughtUp || rotationReason == .preCatchUpLocalCommit {
            return actorId
        }
        let previous = actorId
        var fresh = ArcaId.randomNonZero()
        while fresh == previous {
            fresh = ArcaId.randomNonZero()
        }
        actorId = fresh
        rotationReason = .preCatchUpLocalCommit
        ambiguous = true
        _ = await persistRecord(actorId: fresh, ambiguous: true)
        return fresh
    }

    /// Releases the exclusive lock handle idempotently.
    /// Callers MUST rotate the runtime onto a fresh random `ActorId` BEFORE invoking `release()`.
    public func release() async {
        guard !isReleased else { return }
        isReleased = true
        let handle = lockHandle
        lockHandle = nil
        await handle?.release()
    }

    @discardableResult
    private func persistRecord(actorId: ArcaId, ambiguous: Bool) async -> Bool {
        if !holdsExclusiveLock {
            // Ephemeral non-persisted actor (lockContended / storageUnavailable at acquire):
            // no record on disk references this ActorId, so there is nothing to mark ambiguous.
            return true
        }
        guard !isReleased else {
            // Released exclusive lease must fail closed and never transmit.
            return false
        }
        let record = ArcaDeviceActorRecord(
            version: ArcaDeviceActorRecord.currentVersion,
            actorIdHex: actorId.hex,
            ambiguous: ambiguous
        )
        do {
            let encoded = try JSONEncoder().encode(record)
            try await storage.write(key: storageKey, data: encoded)
            return true
        } catch {
            // Fail closed: keep `ambiguous = true` in memory and report failure to caller.
            self.ambiguous = true
            return false
        }
    }
}

/// Manages file-backed (or in-memory) `(documentId, scopeId)` device actor leases with non-blocking
/// exclusive `flock` locking (`ADR-0029` Addition C).
public final class ArcaDeviceActorLeaseManager: Sendable {
    public let storage: ArcaDeviceActorStorage
    public let lock: ArcaDeviceActorLock

    public init(storage: ArcaDeviceActorStorage, lock: ArcaDeviceActorLock) {
        self.storage = storage
        self.lock = lock
    }

    /// Creates a production file-backed + `flock(fd, LOCK_EX | LOCK_NB)` manager rooted at `directory`.
    public static func fileBacked(directory: URL) throws -> ArcaDeviceActorLeaseManager {
        let storage = try ArcaFileDeviceActorStorage(directory: directory)
        let lock = try ArcaFlockDeviceActorLock(directory: directory)
        return ArcaDeviceActorLeaseManager(storage: storage, lock: lock)
    }

    /// Creates an in-memory manager suitable for deterministic unit tests.
    public static func inMemory(
        storage: ArcaMemoryDeviceActorStorage = ArcaMemoryDeviceActorStorage(),
        lock: ArcaMemoryDeviceActorLock = ArcaMemoryDeviceActorLock()
    ) -> ArcaDeviceActorLeaseManager {
        ArcaDeviceActorLeaseManager(storage: storage, lock: lock)
    }

    public static func storageKey(documentId: ArcaId, scopeId: ArcaId) -> String {
        "\(documentId.hex)-\(scopeId.hex)"
    }

    /// Acquires an Addition C device actor lease for `(documentId, scopeId)`.
    /// Always fails closed onto a fresh random non-zero 16-byte `ActorId` on lock contention,
    /// ambiguous prior shutdown, corrupt record, or storage failure.
    public func acquire(documentId: ArcaId, scopeId: ArcaId) async -> ArcaDeviceActorLease {
        let key = Self.storageKey(documentId: documentId, scopeId: scopeId)

        guard let lockHandle = await lock.tryAcquire(key: key) else {
            return ArcaDeviceActorLease(
                documentId: documentId,
                scopeId: scopeId,
                storageKey: key,
                actorId: ArcaId.randomNonZero(),
                reused: false,
                holdsExclusiveLock: false,
                rotationReason: .lockContended,
                storage: storage,
                lockHandle: nil
            )
        }

        let rawData: Data?
        do {
            rawData = try await storage.read(key: key)
        } catch {
            await lockHandle.release()
            return ArcaDeviceActorLease(
                documentId: documentId,
                scopeId: scopeId,
                storageKey: key,
                actorId: ArcaId.randomNonZero(),
                reused: false,
                holdsExclusiveLock: false,
                rotationReason: .storageUnavailable,
                storage: storage,
                lockHandle: nil
            )
        }

        var chosenActor: ArcaId?
        var reused = false
        var reason: ArcaDeviceActorRotationReason = .none
        var priorActor: ArcaId?

        if let rawData {
            if let decoded = try? JSONDecoder().decode(ArcaDeviceActorRecord.self, from: rawData),
               decoded.version == ArcaDeviceActorRecord.currentVersion,
               let parsedActor = try? ArcaId(hex: decoded.actorIdHex),
               !parsedActor.isZero {
                priorActor = parsedActor
                if decoded.ambiguous {
                    reason = .ambiguousPreviousSession
                } else {
                    chosenActor = parsedActor
                    reused = true
                    reason = .none
                }
            } else {
                reason = .corruptRecord
            }
        } else {
            reason = .freshStorage
        }

        let finalActor: ArcaId
        if let existing = chosenActor {
            finalActor = existing
        } else {
            var fresh = ArcaId.randomNonZero()
            if let priorActor {
                while fresh == priorActor {
                    fresh = ArcaId.randomNonZero()
                }
            }
            finalActor = fresh
        }

        if !reused {
            let record = ArcaDeviceActorRecord(
                version: ArcaDeviceActorRecord.currentVersion,
                actorIdHex: finalActor.hex,
                ambiguous: false
            )
            do {
                let encoded = try JSONEncoder().encode(record)
                try await storage.write(key: key, data: encoded)
            } catch {
                await lockHandle.release()
                return ArcaDeviceActorLease(
                    documentId: documentId,
                    scopeId: scopeId,
                    storageKey: key,
                    actorId: ArcaId.randomNonZero(),
                    reused: false,
                    holdsExclusiveLock: false,
                    rotationReason: .storageUnavailable,
                    storage: storage,
                    lockHandle: nil
                )
            }
        }

        return ArcaDeviceActorLease(
            documentId: documentId,
            scopeId: scopeId,
            storageKey: key,
            actorId: finalActor,
            reused: reused,
            holdsExclusiveLock: true,
            rotationReason: reason,
            storage: storage,
            lockHandle: lockHandle
        )
    }
}
