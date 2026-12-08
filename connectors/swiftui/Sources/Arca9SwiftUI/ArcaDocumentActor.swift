import CArca9FFI
import Foundation

// MARK: - Single-Hop Sendable Engine Exchange Types (SW4)

/// Handshake metadata fetched from `ArcaDocumentActor` in one off-main-thread turn.
public struct ArcaRelayHandshakeInfo: Equatable, Sendable {
    public let officialRegistrySha256: ArcaStateHash
    public let stateProfiles: [String]

    public init(officialRegistrySha256: ArcaStateHash, stateProfiles: [String]) {
        self.officialRegistrySha256 = officialRegistrySha256
        self.stateProfiles = stateProfiles
    }
}

/// SPEC-007 `VersionSummary` payload computed off the main thread.
public struct ArcaVersionSummary: Equatable, Sendable {
    public let actorMax: [ArcaActorMaxEntry]
    public let heads: [ArcaStateHash]

    public init(actorMax: [ArcaActorMaxEntry], heads: [ArcaStateHash]) {
        self.actorMax = actorMax
        self.heads = heads
    }
}

/// Context passed from `@MainActor` `ArcaObservableDocument` into `ArcaDocumentActor`
/// so each mutation/apply computes the exact minimal `ArcaEngineDelta` in one actor turn.
public struct ArcaEngineSyncContext: Sendable {
    public var primaryTextId: ArcaId
    public var cachedTextIds: Set<ArcaId>
    public var knownComponentIds: Set<ArcaId>
    public var trackedTableIds: Set<ArcaId>
    public var trackedChartIds: Set<ArcaId>
    public var trackedCommentIds: Set<ArcaId>
    public var selectionAnchorPair: ArcaSelectionAnchorPair?
    public var imeReplacementAnchorPair: ArcaSelectionAnchorPair?
    public var currentSelectionScalarRange: ArcaScalarRange
    public var isIMEComposing: Bool
    public var deferUncachedTextLoad: Bool
    public var textIdsWithMarksOrInlines: Set<ArcaId>
    public var selectionAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair]
    public var currentSelectionScalarRangesByTextId: [ArcaId: ArcaScalarRange]
    public var imeReplacementAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair]

    public init(
        primaryTextId: ArcaId,
        cachedTextIds: Set<ArcaId>,
        knownComponentIds: Set<ArcaId>,
        trackedTableIds: Set<ArcaId>,
        trackedChartIds: Set<ArcaId>,
        trackedCommentIds: Set<ArcaId>,
        selectionAnchorPair: ArcaSelectionAnchorPair?,
        imeReplacementAnchorPair: ArcaSelectionAnchorPair?,
        currentSelectionScalarRange: ArcaScalarRange,
        isIMEComposing: Bool,
        deferUncachedTextLoad: Bool = false,
        textIdsWithMarksOrInlines: Set<ArcaId> = [],
        selectionAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair] = [:],
        currentSelectionScalarRangesByTextId: [ArcaId: ArcaScalarRange] = [:],
        imeReplacementAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair] = [:]
    ) {
        self.primaryTextId = primaryTextId
        self.cachedTextIds = cachedTextIds
        self.knownComponentIds = knownComponentIds
        self.trackedTableIds = trackedTableIds
        self.trackedChartIds = trackedChartIds
        self.trackedCommentIds = trackedCommentIds
        self.selectionAnchorPair = selectionAnchorPair
        self.imeReplacementAnchorPair = imeReplacementAnchorPair
        self.currentSelectionScalarRange = currentSelectionScalarRange
        self.isIMEComposing = isIMEComposing
        self.deferUncachedTextLoad = deferUncachedTextLoad
        self.textIdsWithMarksOrInlines = textIdsWithMarksOrInlines
        self.selectionAnchorPairsByTextId = selectionAnchorPairsByTextId
        self.currentSelectionScalarRangesByTextId = currentSelectionScalarRangesByTextId
        self.imeReplacementAnchorPairsByTextId = imeReplacementAnchorPairsByTextId
    }
}

/// Minimal incremental delta computed by `ArcaDocumentActor` in one off-main-thread turn.
public struct ArcaEngineDelta: Sendable {
    public let stateHash: ArcaStateHash
    public let primaryTextId: ArcaId
    public let patches: [ArcaPatch]
    public let patchDecodeFailure: String?
    public let resyncReason: String?
    public let canUndo: Bool
    public let canRedo: Bool
    public let refreshedTexts: [ArcaId: ArcaTextView]
    public let updatedComponents: [ArcaId: ArcaComponentView]
    public let removedComponentIds: [ArcaId]
    public let rootChildren: [ArcaId]?
    public let textBlockOrder: [ArcaId]?
    public let updatedTableProjections: [ArcaId: ArcaTableProjection]
    public let updatedChartProjections: [ArcaId: ArcaChartProjection]
    public let updatedComments: [ArcaId: ArcaCommentView]
    public let updatedCommentRanges: [ArcaId: ArcaScalarRange]
    public let removedCommentIds: [ArcaId]
    public let resolvedSelectionRange: ArcaScalarRange?
    public let updatedSelectionAnchorPair: ArcaSelectionAnchorPair?
    public let didUpdateSelectionAnchorPair: Bool
    public let resolvedImeRange: ArcaScalarRange?
    public let resolvedSelectionRangesByTextId: [ArcaId: ArcaScalarRange]
    public let updatedSelectionAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair]
    public let resolvedImeRangesByTextId: [ArcaId: ArcaScalarRange]
}

/// Complete initial hydration bundle returned when opening a document on `ArcaDocumentActor`.
public struct ArcaEngineBootstrap: Sendable {
    public let documentId: ArcaId
    public let scopeId: ArcaId
    public let primaryTextId: ArcaId
    public let stateHash: ArcaStateHash
    public let canUndo: Bool
    public let canRedo: Bool
    public let rootChildren: [ArcaId]
    public let textBlockOrder: [ArcaId]
    public let components: [ArcaId: ArcaComponentView]
    public let texts: [ArcaId: ArcaTextView]
    public let tableProjections: [ArcaId: ArcaTableProjection]
    public let chartProjections: [ArcaId: ArcaChartProjection]
    public let comments: [ArcaId: ArcaCommentView]
    public let commentRanges: [ArcaId: ArcaScalarRange]
    public let selectionAnchorPair: ArcaSelectionAnchorPair?
}

/// Combined outcome + delta for a single local commit turn on `ArcaDocumentActor`.
public struct ArcaEngineCommitBundle: Sendable {
    public let outcome: ArcaCommitOutcome
    public let delta: ArcaEngineDelta
}

/// Combined outcome + delta for a single remote apply turn on `ArcaDocumentActor`.
public struct ArcaEngineApplyBundle: Sendable {
    public let outcome: ArcaApplyOutcome
    public let delta: ArcaEngineDelta
}

/// Combined outcome + delta for a single deferred-hash local commit turn (`native-abi` `1.3`).
public struct ArcaEngineDeferredCommitBundle: Sendable {
    public let outcome: ArcaDeferredCommitOutcome
    public let delta: ArcaEngineDelta
}

/// Combined outcome + delta for a single deferred-hash remote apply turn (`native-abi` `1.3`).
public struct ArcaEngineDeferredApplyBundle: Sendable {
    public let outcome: ArcaDeferredApplyOutcome
    public let delta: ArcaEngineDelta
}

/// Combined outcome + delta for a chunked transaction commit (`native-abi` `1.3`).
public struct ArcaEngineChunkedCommitBundle: Sendable {
    public let outcome: ArcaChunkedCommitOutcome
    public let delta: ArcaEngineDelta
}

/// Combined outcome + delta for `undoToMark` (`native-abi` `1.3`).
public struct ArcaEngineUndoToMarkBundle: Sendable {
    public let outcome: ArcaNativeUndoToMarkOutcome
    public let delta: ArcaEngineDelta
}

/// Combined outcomes + per-step deltas for `applyReapplyPlan` in one off-main-thread turn.
public struct ArcaEngineReapplyBundle: Sendable {
    public let outcomes: [ArcaCommitOutcome]
    public let deltas: [ArcaEngineDelta]
}

/// Complete snapshot replacement bundle computed atomically in one `ArcaDocumentActor` turn.
public struct ArcaEngineSnapshotReplaceBundle: Sendable {
    public let snapshotStateHash: ArcaStateHash
    public let tailStateHash: ArcaStateHash
    public let finalStateHash: ArcaStateHash
    public let documentId: ArcaId
    public let scopeId: ArcaId
    public let primaryTextId: ArcaId
    public let canUndo: Bool
    public let canRedo: Bool
    public let rootChildren: [ArcaId]
    public let textBlockOrder: [ArcaId]
    public let components: [ArcaId: ArcaComponentView]
    public let texts: [ArcaId: ArcaTextView]
    public let tableProjections: [ArcaId: ArcaTableProjection]
    public let chartProjections: [ArcaId: ArcaChartProjection]
    public let comments: [ArcaId: ArcaCommentView]
    public let commentRanges: [ArcaId: ArcaScalarRange]
    public let commentBodies: [ArcaId: String]
    public let selectionScalarRange: ArcaScalarRange
    public let selectionAnchorPair: ArcaSelectionAnchorPair?
}

/// Swift Concurrency `actor` isolating an `ArcaRuntimeHandle` instance on a dedicated
/// off-main-thread `ArcaEngineExecutor` (`SW4`).
///
/// All Native C ABI v1 calls (`arca_runtime_*`) execute strictly on `ArcaEngineExecutor`
/// and never on `Thread.isMainThread`.
public actor ArcaDocumentActor {
    private final class TransactionDrainHub: @unchecked Sendable {
        private let lock = NSLock()
        private var nextId: UInt64 = 1
        private var observers: [UInt64: @Sendable () -> Void] = [:]

        func add(_ observer: @escaping @Sendable () -> Void) -> UInt64 {
            lock.withLock {
                let id = nextId
                nextId &+= 1
                observers[id] = observer
                return id
            }
        }

        func remove(_ id: UInt64) {
            _ = lock.withLock {
                observers.removeValue(forKey: id)
            }
        }

        func notify() {
            let snapshot: [@Sendable () -> Void] = lock.withLock {
                Array(observers.values)
            }
            for observer in snapshot {
                observer()
            }
        }
    }

    private let executor: ArcaEngineExecutor
    private var _runtime: ArcaRuntimeHandle?
    private var _hashMode: ArcaHashMode = .eager
    private var liveOpenTxHandles: Set<UInt64> = []
    private let transactionDrainHub = TransactionDrainHub()

    /// Number of currently open interactive transactions started via `beginTransaction(undoable:)`.
    public var openTransactionCount: Int {
        liveOpenTxHandles.count
    }

    /// Registers a callback invoked whenever `openTransactionCount` transitions from `> 0` to `0`
    /// (on either transaction commit or abort). Safe to call synchronously from any isolation domain.
    @discardableResult
    public nonisolated func addTransactionDrainObserver(_ observer: @escaping @Sendable () -> Void) -> UInt64 {
        transactionDrainHub.add(observer)
    }

    /// Unregisters a previously registered transaction-drain observer.
    public nonisolated func removeTransactionDrainObserver(_ id: UInt64) {
        transactionDrainHub.remove(id)
    }

    private func markOpenTransactionClosed(_ txHandle: UInt64) {
        let wasNonEmpty = !liveOpenTxHandles.isEmpty
        liveOpenTxHandles.remove(txHandle)
        if wasNonEmpty && liveOpenTxHandles.isEmpty {
            transactionDrainHub.notify()
        }
    }

    private func markOpenTransactionClosedIfInvalidated(_ txHandle: UInt64, error: Error) {
        guard let arcaError = error as? ArcaError else { return }
        switch arcaError.code {
        case "UnknownTransaction", "StaleTransaction", "PreconditionFailed", "RuntimeDisposed":
            markOpenTransactionClosed(txHandle)
        default:
            break
        }
    }

    /// Total number of actor turns executed on this `ArcaDocumentActor`.
    public private(set) var engineTurnCount: UInt64 = 0
    /// Number of actor turns that ever observed `Thread.isMainThread == true` (must always be `0`).
    public private(set) var mainThreadTurnCount: UInt64 = 0

    /// Alias for `mainThreadTurnCount` matching the RM7c architecture brief.
    public var engineMainThreadCallCount: UInt64 {
        mainThreadTurnCount
    }

    nonisolated public var unownedExecutor: UnownedSerialExecutor {
        executor.asUnownedSerialExecutor()
    }

    public nonisolated init(
        documentId: ArcaId,
        scopeId: ArcaId,
        actorId: ArcaId,
        executor: ArcaEngineExecutor = ArcaEngineExecutor()
    ) async throws {
        self.executor = executor
        self._runtime = nil
        try await self.openFreshRuntime(
            documentId: documentId,
            scopeId: scopeId,
            actorId: actorId
        )
    }

    public nonisolated init(
        snapshotBytes: Data,
        actorId: ArcaId,
        executor: ArcaEngineExecutor = ArcaEngineExecutor()
    ) async throws {
        self.executor = executor
        self._runtime = nil
        try await self.openSnapshotRuntime(
            snapshotBytes: snapshotBytes,
            actorId: actorId
        )
    }

    private func recordTurn() {
        engineTurnCount &+= 1
        if Thread.isMainThread {
            mainThreadTurnCount &+= 1
        }
        executor.checkIsolated()
    }

    private func requireRuntime() throws -> ArcaRuntimeHandle {
        guard let runtime = _runtime else {
            throw ArcaError.runtimeDisposed
        }
        return runtime
    }

    private func openFreshRuntime(
        documentId: ArcaId,
        scopeId: ArcaId,
        actorId: ArcaId
    ) throws {
        recordTurn()
        self._runtime = try ArcaRuntimeHandle(
            documentId: documentId,
            scopeId: scopeId,
            actorId: actorId
        )
    }

    private func openSnapshotRuntime(
        snapshotBytes: Data,
        actorId: ArcaId
    ) throws {
        recordTurn()
        self._runtime = try ArcaRuntimeHandle(
            snapshotBytes: snapshotBytes,
            actorId: actorId
        )
    }

    // MARK: - Direct Runtime Surface

    public func close() throws {
        recordTurn()
        liveOpenTxHandles.removeAll()
        guard let runtime = _runtime else { return }
        try runtime.close()
    }

    public func isClosed() -> Bool {
        recordTurn()
        return _runtime?.isClosed ?? true
    }

    public func isPoisoned() throws -> Bool {
        recordTurn()
        return try requireRuntime().isPoisoned()
    }

    public func beginTransaction(undoable: Bool = true) throws -> UInt64 {
        recordTurn()
        let handle = try requireRuntime().beginTransaction(undoable: undoable)
        liveOpenTxHandles.insert(handle)
        return handle
    }

    @discardableResult
    public func executeCommand(
        txHandle: UInt64,
        command: ArcaCommandSpec
    ) throws -> [ArcaPatch] {
        recordTurn()
        return try requireRuntime().executeCommand(txHandle: txHandle, command: command)
    }

    @discardableResult
    public func executeCommandOutcome(
        txHandle: UInt64,
        command: ArcaCommandSpec
    ) throws -> ArcaCommandOutcome {
        recordTurn()
        return try requireRuntime().executeCommandOutcome(txHandle: txHandle, command: command)
    }

    @discardableResult
    public func executeHostCommand(
        txHandle: UInt64,
        command: Data
    ) throws -> ArcaCommandOutcome {
        recordTurn()
        return try requireRuntime().executeHostCommand(txHandle: txHandle, command: command)
    }

    @discardableResult
    public func executeHostStep(
        txHandle: UInt64,
        _ step: ArcaHostStepCommand
    ) throws -> ArcaCommandOutcome {
        recordTurn()
        return try requireRuntime().executeHostStep(txHandle: txHandle, step)
    }

    @discardableResult
    public func commitTransaction(txHandle: UInt64) throws -> ArcaCommitOutcome {
        recordTurn()
        do {
            let outcome = try requireRuntime().commitTransaction(txHandle: txHandle)
            markOpenTransactionClosed(txHandle)
            return outcome
        } catch {
            markOpenTransactionClosedIfInvalidated(txHandle, error: error)
            throw error
        }
    }

    public func abortTransaction(txHandle: UInt64) throws {
        recordTurn()
        do {
            try requireRuntime().abortTransaction(txHandle: txHandle)
            markOpenTransactionClosed(txHandle)
        } catch {
            markOpenTransactionClosedIfInvalidated(txHandle, error: error)
            throw error
        }
    }

    /// Runs a multi-step host-command closure inside ONE atomic runtime transaction, automatically
    /// aborting on any thrown error and returning the closure result alongside the committed outcome.
    @discardableResult
    public func runAtomicHostTransaction<T: Sendable>(
        undoable: Bool = true,
        _ body: @Sendable (ArcaRuntimeHandle, UInt64) throws -> T
    ) throws -> (value: T, outcome: ArcaCommitOutcome) {
        recordTurn()
        let runtime = try requireRuntime()
        let txHandle = try runtime.beginTransaction(undoable: undoable)
        var committed = false
        defer {
            if !committed {
                do { try runtime.abortTransaction(txHandle: txHandle) } catch {}
            }
        }
        let value = try body(runtime, txHandle)
        let outcome = try runtime.commitTransaction(txHandle: txHandle)
        committed = true
        return (value: value, outcome: outcome)
    }

    public func insertText(
        textId: ArcaId,
        scalarIndex: UInt64,
        text: String
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().insertText(textId: textId, scalarIndex: scalarIndex, text: text)
    }

    public func deleteText(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().deleteText(textId: textId, startScalar: startScalar, endScalar: endScalar)
    }

    public func setMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundary: ArcaMarkBoundaryMode
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().setMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            value: value,
            boundary: boundary
        )
    }

    public func clearMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundary: ArcaMarkBoundaryMode
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().clearMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            boundary: boundary
        )
    }

    public func createTextComment(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: String,
        quotedContext: String? = nil
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createTextComment(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            body: body,
            createdBy: createdBy,
            quotedContext: quotedContext
        )
    }

    /// Creates one root text as one change (ADR-0022 decision 2.3, RT1); the outcome lists its
    /// identity in `created` as kind `.rootText`.
    public func createRootText() throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createRootText()
    }

    public func insertInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().insertInline(textId: textId, scalarIndex: scalarIndex, kind: kind, value: value)
    }

    public func insertMention(
        textId: ArcaId,
        scalarIndex: UInt64,
        ref: String,
        label: String? = nil
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().insertMention(textId: textId, scalarIndex: scalarIndex, ref: ref, label: label)
    }

    public func insertDate(textId: ArcaId, scalarIndex: UInt64, value: String) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().insertDate(textId: textId, scalarIndex: scalarIndex, value: value)
    }

    public func insertInlineEquation(textId: ArcaId, scalarIndex: UInt64, tex: String) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().insertInlineEquation(textId: textId, scalarIndex: scalarIndex, tex: tex)
    }

    public func insertFootnoteReference(
        textId: ArcaId,
        scalarIndex: UInt64,
        identifier: String
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().insertFootnoteReference(textId: textId, scalarIndex: scalarIndex, identifier: identifier)
    }

    public func createParagraph(blockIndex: UInt64) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createParagraph(blockIndex: blockIndex)
    }

    public func createHeading(level: UInt8, blockIndex: UInt64) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createHeading(level: level, blockIndex: blockIndex)
    }

    public func createDataset(fields: [ArcaDatasetFieldSpec]) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createDataset(fields: fields)
    }

    public func setDatasetCell(
        datasetId: ArcaId,
        rowId: String,
        fieldId: String,
        value: ArcaDatasetCellValue
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().setDatasetCell(
            datasetId: datasetId,
            rowId: rowId,
            fieldId: fieldId,
            value: value
        )
    }

    public func createTableView(datasetId: ArcaId) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createTableView(datasetId: datasetId)
    }

    public func createChartView(
        datasetId: ArcaId,
        labelField: String,
        valueField: String
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createChartView(
            datasetId: datasetId,
            labelField: labelField,
            valueField: valueField
        )
    }

    public func createComment(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: String,
        quotedContext: String? = nil
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().createComment(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            body: body,
            createdBy: createdBy,
            quotedContext: quotedContext
        )
    }

    public func appendComment(
        commentId: ArcaId,
        body: String,
        author: String
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().appendComment(commentId: commentId, body: body, author: author)
    }

    public func setCommentStatus(
        commentId: ArcaId,
        status: ArcaCommentStatus
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().setCommentStatus(commentId: commentId, status: status)
    }

    public func resolveComment(commentId: ArcaId) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().resolveComment(commentId: commentId)
    }

    public func reopenComment(commentId: ArcaId) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().reopenComment(commentId: commentId)
    }

    public func transactHostCommand(
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().transactHostCommand(undoable: undoable, command: command)
    }

    @discardableResult
    public func applyReapplyPlan(
        _ plan: ArcaSuccessorReapplyPlan,
        undoable: Bool = true
    ) throws -> [ArcaCommitOutcome] {
        recordTurn()
        return try requireRuntime().applyReapplyPlan(plan, undoable: undoable)
    }

    @discardableResult
    public func applyReapplyPlan(
        _ planBytes: Data,
        undoable: Bool = true
    ) throws -> [ArcaCommitOutcome] {
        recordTurn()
        return try requireRuntime().applyReapplyPlan(planBytes, undoable: undoable)
    }

    public func registryKeys() throws -> [ArcaRegistryKey] {
        recordTurn()
        return try requireRuntime().registryKeys()
    }

    public func readData(query: Data) throws -> Data {
        recordTurn()
        return try requireRuntime().readData(query: query)
    }

    public func readComponent(_ componentId: ArcaId) throws -> ArcaComponentView {
        recordTurn()
        return try requireRuntime().readComponent(componentId)
    }

    public func readChildren(_ target: ArcaPlacementTarget) throws -> [ArcaId] {
        recordTurn()
        return try requireRuntime().readChildren(target)
    }

    public func readText(_ textId: ArcaId) throws -> ArcaTextView {
        recordTurn()
        return try requireRuntime().readText(textId)
    }

    public func readCommentIds() throws -> [ArcaId] {
        recordTurn()
        return try requireRuntime().readCommentIds()
    }

    public func readComment(_ commentId: ArcaId) throws -> ArcaCommentView {
        recordTurn()
        return try requireRuntime().readComment(commentId)
    }

    public func readRootTexts() throws -> [ArcaId] {
        recordTurn()
        return try requireRuntime().readRootTexts()
    }

    public func rootChildren() throws -> [ArcaId] {
        recordTurn()
        return try requireRuntime().rootChildren()
    }

    public func resolveReference(
        componentId: ArcaId,
        field: String
    ) throws -> ArcaReferenceResolutionView? {
        recordTurn()
        return try requireRuntime().resolveReference(componentId: componentId, field: field)
    }

    public func effectiveRegistry() throws -> [ArcaEffectiveRegistryEntryView] {
        recordTurn()
        return try requireRuntime().effectiveRegistry()
    }

    public func readScopePolicy() throws -> ArcaScopePolicyState? {
        recordTurn()
        return try requireRuntime().readScopePolicy()
    }

    public func readSubtree(
        _ componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) throws -> ArcaSubtreeView {
        recordTurn()
        return try requireRuntime().readSubtree(
            componentId,
            includeTexts: includeTexts,
            includeComments: includeComments,
            maxDepth: maxDepth
        )
    }

    public func readDocument(
        includeTexts: Bool = true,
        includeComments: Bool = true,
        includeDetached: Bool = false,
        includeRegistry: Bool = false
    ) throws -> Arca9Client.ArcaDocumentView {
        recordTurn()
        return try requireRuntime().readDocument(
            includeTexts: includeTexts,
            includeComments: includeComments,
            includeDetached: includeDetached,
            includeRegistry: includeRegistry
        )
    }

    public func readBatch(_ queries: [ArcaReadQuery]) throws -> ArcaReadBatchView {
        recordTurn()
        return try requireRuntime().readBatch(queries)
    }

    public func readPlacementDiagnostics() throws -> [ArcaPlacementDiagnosticView] {
        recordTurn()
        return try requireRuntime().readPlacementDiagnostics()
    }

    // MARK: - Native C ABI v1.3 Surface & Actor Rotation

    public func setHashMode(_ mode: ArcaHashMode) {
        recordTurn()
        _hashMode = mode
    }

    public func getHashMode() -> ArcaHashMode {
        recordTurn()
        return _hashMode
    }

    public func stateHashHex() throws -> String {
        recordTurn()
        return try requireRuntime().stateHash().hex
    }

    public func setAuthoringPrivileges(structural: Bool) throws {
        recordTurn()
        try requireRuntime().setAuthoringPrivileges(structural: structural)
    }

    public func hasStructuralPrivilege() throws -> Bool {
        recordTurn()
        return try requireRuntime().hasStructuralPrivilege()
    }

    public func setPrincipalId(_ principalId: String?) throws {
        recordTurn()
        try requireRuntime().setPrincipalId(principalId)
    }

    public func principalId() throws -> String? {
        recordTurn()
        return try requireRuntime().principalId()
    }

    public func setOrigin(_ origin: String?) throws {
        recordTurn()
        try requireRuntime().setOrigin(origin)
    }

    public func origin() throws -> String? {
        recordTurn()
        return try requireRuntime().origin()
    }

    public func setActingFor(_ actingFor: String?) throws {
        recordTurn()
        try requireRuntime().setActingFor(actingFor)
    }

    public func actingFor() throws -> String? {
        recordTurn()
        return try requireRuntime().actingFor()
    }

    /// Atomically checks the current runtime `principalId` and updates it to `newPrincipalId` in a
    /// single actor turn if and only if it is currently `nil` or matches `expectedPreviousAuto`.
    /// Eliminates any TOCTOU window against a concurrent host `setPrincipalId(...)` override.
    @discardableResult
    public func applyAutoPrincipalIdIfUnsetOrMatching(
        expectedPreviousAuto: String?,
        newPrincipalId: String
    ) throws -> Bool {
        recordTurn()
        let runtime = try requireRuntime()
        let current = try runtime.principalId()
        if current == nil || (expectedPreviousAuto != nil && current == expectedPreviousAuto) {
            if current != newPrincipalId {
                try runtime.setPrincipalId(newPrincipalId)
            }
            return true
        }
        return false
    }

    public func lastErrorMessage() throws -> String {
        recordTurn()
        return try requireRuntime().lastErrorMessage()
    }

    public func budgetReportData() throws -> Data {
        recordTurn()
        return try requireRuntime().budgetReportData()
    }

    public func budgetReport() throws -> ArcaBudgetReportView {
        recordTurn()
        return try requireRuntime().budgetReport()
    }

    public func exactBudgetReportData() throws -> Data {
        recordTurn()
        return try requireRuntime().exactBudgetReportData()
    }

    public func exactBudgetReport() throws -> ArcaBudgetReportView {
        recordTurn()
        return try requireRuntime().exactBudgetReport()
    }

    public func undoDepth() throws -> UInt64 {
        recordTurn()
        return try requireRuntime().undoDepth()
    }

    public func redoDepth() throws -> UInt64 {
        recordTurn()
        return try requireRuntime().redoDepth()
    }

    public func undoMark() throws -> UInt64 {
        recordTurn()
        return try requireRuntime().undoMark()
    }

    @discardableResult
    public func tombstoneSubtreeDeferredHash(
        componentId: ArcaId,
        undoable: Bool = true
    ) throws -> ArcaDeferredCommitOutcome {
        recordTurn()
        return try requireRuntime().tombstoneSubtreeDeferredHash(componentId: componentId, undoable: undoable)
    }

    @discardableResult
    public func tombstoneSubtreeChunkedDeferredHash(
        componentId: ArcaId,
        undoable: Bool = true
    ) throws -> ArcaChunkedCommitOutcome {
        recordTurn()
        return try requireRuntime().tombstoneSubtreeChunkedDeferredHash(componentId: componentId, undoable: undoable)
    }

    @discardableResult
    public func undoToMarkDeferredHash(markId: UInt64) throws -> ArcaNativeUndoToMarkOutcome {
        recordTurn()
        return try requireRuntime().undoToMarkDeferredHash(markId: markId)
    }

    @discardableResult
    public func commitTransactionDeferredHash(txHandle: UInt64) throws -> ArcaDeferredCommitOutcome {
        recordTurn()
        do {
            let outcome = try requireRuntime().commitTransactionDeferredHash(txHandle: txHandle)
            markOpenTransactionClosed(txHandle)
            return outcome
        } catch {
            markOpenTransactionClosedIfInvalidated(txHandle, error: error)
            throw error
        }
    }

    @discardableResult
    public func transactHostCommandDeferredHash(
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaDeferredCommitOutcome {
        recordTurn()
        return try requireRuntime().transactHostCommandDeferredHash(undoable: undoable, command: command)
    }

    @discardableResult
    public func applyChangesDeferredHash(_ changes: [Data]) throws -> ArcaDeferredApplyOutcome {
        recordTurn()
        return try requireRuntime().applyChangesDeferredHash(changes)
    }

    @discardableResult
    public func undoDeferredHash() throws -> ArcaDeferredCommitOutcome? {
        recordTurn()
        return try requireRuntime().undoDeferredHash()
    }

    @discardableResult
    public func redoDeferredHash() throws -> ArcaDeferredCommitOutcome? {
        recordTurn()
        return try requireRuntime().redoDeferredHash()
    }

    @discardableResult
    public func commitTransactionChunkedDeferredHash(txHandle: UInt64) throws -> ArcaChunkedCommitOutcome {
        recordTurn()
        do {
            let outcome = try requireRuntime().commitTransactionChunkedDeferredHash(txHandle: txHandle)
            markOpenTransactionClosed(txHandle)
            return outcome
        } catch {
            markOpenTransactionClosedIfInvalidated(txHandle, error: error)
            throw error
        }
    }

    @discardableResult
    public func transactHostCommandChunkedDeferredHash(
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaChunkedCommitOutcome {
        recordTurn()
        return try requireRuntime().transactHostCommandChunkedDeferredHash(undoable: undoable, command: command)
    }

    public func seedSuccessorWithIdMap(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        seedActorId: ArcaId
    ) throws -> ArcaSeedSuccessorOutcome {
        recordTurn()
        return try requireRuntime().seedSuccessorWithIdMap(
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId,
            seedActorId: seedActorId
        )
    }

    /// Atomically rotates the active local runtime onto `newActorId` via canonical snapshot
    /// restoration while preserving document state, structural authoring privileges, and
    /// active `principalId` (`ADR-0029` Addition C / Wave B).
    @discardableResult
    public func rotateActorId(_ newActorId: ArcaId) throws -> ArcaId {
        recordTurn()
        guard !newActorId.isZero else {
            throw ArcaError.invalidIdentifier("InvalidArgument: rotated ActorId must be non-zero")
        }
        let runtime = try requireRuntime()
        if runtime.actorId == newActorId {
            return newActorId
        }
        if !liveOpenTxHandles.isEmpty {
            throw ArcaError.preconditionFailed("Cannot rotate ActorId while a transaction is open")
        }
        let hadStructural = (try? runtime.hasStructuralPrivilege()) ?? false
        let previousPrincipalId = (try? runtime.principalId()) ?? nil
        let previousOrigin = (try? runtime.origin()) ?? nil
        let previousActingFor = (try? runtime.actingFor()) ?? nil
        let snap = try runtime.snapshot()
        let replacement = try ArcaRuntimeHandle(
            snapshotBytes: snap.snapshotBlobBytes,
            actorId: newActorId
        )
        do {
            if hadStructural {
                try replacement.setAuthoringPrivileges(structural: true)
            }
            if let previousPrincipalId {
                try replacement.setPrincipalId(previousPrincipalId)
            }
            if let previousOrigin {
                try replacement.setOrigin(previousOrigin)
            }
            if let previousActingFor {
                try replacement.setActingFor(previousActingFor)
            }
        } catch {
            try? replacement.close()
            throw error
        }
        self._runtime = replacement
        try? runtime.close()
        return newActorId
    }

    /// Single-hop deferred-hash host command commit returning both outcome and incremental projection delta.
    public func commitTransactHostCommandDeferredHash(
        undoable: Bool = true,
        command: Data,
        lastKnownStateHash: ArcaStateHash,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineDeferredCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.transactHostCommandDeferredHash(undoable: undoable, command: command)
        let resolvedHash: ArcaStateHash = (_hashMode == .eager) ? try runtime.stateHash() : lastKnownStateHash
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: resolvedHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineDeferredCommitBundle(outcome: outcome, delta: delta)
    }

    /// Single-hop deferred-hash remote batch apply returning both outcome and incremental projection delta.
    public func commitApplyRemoteChangesDeferredHash(
        _ changes: [Data],
        lastKnownStateHash: ArcaStateHash,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineDeferredApplyBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.applyChangesDeferredHash(changes)
        let resolvedHash: ArcaStateHash = (_hashMode == .eager) ? try runtime.stateHash() : lastKnownStateHash
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: resolvedHash,
            created: [],
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineDeferredApplyBundle(outcome: outcome, delta: delta)
    }

    /// Single-hop subtree tombstone with optional eager/deferred hash resolution.
    public func commitTombstoneSubtree(
        componentId: ArcaId,
        undoable: Bool = true,
        lastKnownStateHash: ArcaStateHash,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineDeferredCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.tombstoneSubtreeDeferredHash(componentId: componentId, undoable: undoable)
        let resolvedHash: ArcaStateHash = (_hashMode == .eager) ? try runtime.stateHash() : lastKnownStateHash
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: resolvedHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineDeferredCommitBundle(outcome: outcome, delta: delta)
    }

    /// Chunked bottom-up subtree tombstone across chained `arcanine.atomic-group.v1` changes
    /// (`> 4,096` live components / `> 512 KiB`, Wave C Item 10).
    public func commitTombstoneSubtreeChunked(
        componentId: ArcaId,
        undoable: Bool = true,
        lastKnownStateHash: ArcaStateHash,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineChunkedCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.tombstoneSubtreeChunkedDeferredHash(componentId: componentId, undoable: undoable)
        let resolvedHash: ArcaStateHash
        if let h = outcome.stateHash {
            resolvedHash = h
        } else if _hashMode == .eager {
            resolvedHash = try runtime.stateHash()
        } else {
            resolvedHash = lastKnownStateHash
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: resolvedHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineChunkedCommitBundle(outcome: outcome, delta: delta)
    }

    /// Single-hop rollback to `markId` with optional eager/deferred hash resolution.
    public func commitUndoToMark(
        markId: UInt64,
        lastKnownStateHash: ArcaStateHash,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineUndoToMarkBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.undoToMarkDeferredHash(markId: markId)
        let resolvedHash: ArcaStateHash
        if let h = outcome.stateHash {
            resolvedHash = h
        } else if _hashMode == .eager {
            resolvedHash = try runtime.stateHash()
        } else {
            resolvedHash = lastKnownStateHash
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: resolvedHash,
            created: [],
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineUndoToMarkBundle(outcome: outcome, delta: delta)
    }

    /// Single-hop chunked host command commit (>4,096 ops or >1 MiB) returning incremental delta.
    public func commitTransactHostCommandChunked(
        undoable: Bool = true,
        command: Data,
        lastKnownStateHash: ArcaStateHash,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineChunkedCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.transactHostCommandChunkedDeferredHash(undoable: undoable, command: command)
        let resolvedHash: ArcaStateHash
        if let h = outcome.stateHash {
            resolvedHash = h
        } else if _hashMode == .eager {
            resolvedHash = try runtime.stateHash()
        } else {
            resolvedHash = lastKnownStateHash
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: resolvedHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineChunkedCommitBundle(outcome: outcome, delta: delta)
    }

    public func readDocumentId() throws -> ArcaId {
        recordTurn()
        return try requireRuntime().readDocumentId()
    }

    public func readScopeId() throws -> ArcaId {
        recordTurn()
        return try requireRuntime().readScopeId()
    }

    public func readActorId() throws -> ArcaId {
        recordTurn()
        return try requireRuntime().readActorId()
    }

    public func resolveDefinition(typeId: String, schemaVersion: UInt32 = 1) throws -> ArcaPinnedDefinitionKey {
        recordTurn()
        return try requireRuntime().resolveDefinition(typeId: typeId, schemaVersion: schemaVersion)
    }

    public func stateProfiles() throws -> [String] {
        recordTurn()
        return try requireRuntime().stateProfiles()
    }

    public func transact(
        undoable: Bool = true,
        commands: [ArcaCommandSpec]
    ) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().transact(undoable: undoable, commands: commands)
    }

    public func undoChange(targetChangeId: ArcaStateHash) throws -> ArcaCommitOutcome {
        recordTurn()
        return try requireRuntime().undoChange(targetChangeId: targetChangeId)
    }

    public func canUndo() throws -> Bool {
        recordTurn()
        return try requireRuntime().canUndo()
    }

    public func canRedo() throws -> Bool {
        recordTurn()
        return try requireRuntime().canRedo()
    }

    public func closeUndoGroup() throws {
        recordTurn()
        try requireRuntime().closeUndoGroup()
    }

    @discardableResult
    public func undo() throws -> ArcaCommitOutcome? {
        recordTurn()
        return try requireRuntime().undo()
    }

    @discardableResult
    public func redo() throws -> ArcaCommitOutcome? {
        recordTurn()
        return try requireRuntime().redo()
    }

    public func anchorAt(
        textId: ArcaId,
        scalarIndex: UInt64,
        association: ArcaAnchorAssociation
    ) throws -> ArcaTextAnchor {
        recordTurn()
        return try requireRuntime().anchorAt(textId: textId, scalarIndex: scalarIndex, association: association)
    }

    public func resolveAnchor(_ anchor: ArcaTextAnchor) throws -> UInt64 {
        recordTurn()
        return try requireRuntime().resolveAnchor(anchor)
    }

    public func resolveCommentRange(commentId: ArcaId) throws -> ArcaScalarRange {
        recordTurn()
        return try requireRuntime().resolveCommentRange(commentId: commentId)
    }

    public func textBlockOrder() throws -> [ArcaId] {
        recordTurn()
        return try requireRuntime().textBlockOrder()
    }

    public func tableProjection(viewId: ArcaId) throws -> ArcaTableProjection {
        recordTurn()
        return try requireRuntime().tableProjection(viewId: viewId)
    }

    public func chartProjection(viewId: ArcaId) throws -> ArcaChartProjection {
        recordTurn()
        return try requireRuntime().chartProjection(viewId: viewId)
    }

    public func applyChange(_ changeBytes: Data) throws -> ArcaApplyOutcome {
        recordTurn()
        return try requireRuntime().applyChange(changeBytes)
    }

    public func applyChanges(_ changes: [Data]) throws -> ArcaApplyOutcome {
        recordTurn()
        return try requireRuntime().applyChanges(changes)
    }

    public func projectionCursor() throws -> ArcaProjectionCursorInfo {
        recordTurn()
        return try requireRuntime().projectionCursor()
    }

    public func projectionSnapshot() throws -> ArcaProjectionSnapshotOutcome {
        recordTurn()
        return try requireRuntime().projectionSnapshot()
    }

    public func transactProjectedHostCommand(
        expectedCursor: ArcaProjectionCursorInfo,
        undoable: Bool = true,
        command: Data
    ) throws -> ArcaProjectedCommitOutcome {
        recordTurn()
        return try requireRuntime().transactProjectedHostCommand(
            expectedCursor: expectedCursor,
            undoable: undoable,
            command: command
        )
    }

    public func applyChangesProjected(_ changes: [Data]) throws -> ArcaProjectedApplyOutcome {
        recordTurn()
        return try requireRuntime().applyChangesProjected(changes)
    }

    public func visibleText(textId: ArcaId) throws -> String {
        recordTurn()
        return try requireRuntime().visibleText(textId: textId)
    }

    public func stateHash() throws -> ArcaStateHash {
        recordTurn()
        return try requireRuntime().stateHash()
    }

    public func officialRegistrySha256() throws -> ArcaStateHash {
        recordTurn()
        return try requireRuntime().officialRegistrySha256()
    }

    public func snapshot() throws -> ArcaSnapshotOutcome {
        recordTurn()
        return try requireRuntime().snapshot()
    }

    // MARK: - Single-Hop Composite Helpers for ArcaObservableDocument & ArcaRelaySyncSession

    public func relayHandshakeInfo() throws -> ArcaRelayHandshakeInfo {
        recordTurn()
        let runtime = try requireRuntime()
        return ArcaRelayHandshakeInfo(
            officialRegistrySha256: try runtime.officialRegistrySha256(),
            stateProfiles: try runtime.stateProfiles()
        )
    }

    public func versionSummary() throws -> ArcaVersionSummary {
        recordTurn()
        let runtime = try requireRuntime()
        let meta = try ArcaHostCommandCodec.canonicalStateMetadata(
            ofCanonicalState: try runtime.snapshot().canonicalStateBytes
        )
        return ArcaVersionSummary(actorMax: meta.actorMax, heads: meta.heads)
    }

    public func captureSelectionAnchors(
        textId: ArcaId,
        scalarRange: ArcaScalarRange
    ) -> ArcaSelectionAnchorPair? {
        recordTurn()
        guard let runtime = _runtime else { return nil }
        return Self.captureAnchorsIfAvailable(in: runtime, textId: textId, scalarRange: scalarRange)
    }

    public func resolveSelectionAnchors(_ anchorPair: ArcaSelectionAnchorPair) -> ArcaScalarRange? {
        recordTurn()
        guard let runtime = _runtime else { return nil }
        return Self.resolveAnchorsIfAvailable(anchorPair, in: runtime)
    }

    public func bootstrap(
        primaryTextId: ArcaId,
        expectedDocumentId: ArcaId = .zero,
        expectedScopeId: ArcaId = .zero
    ) throws -> ArcaEngineBootstrap {
        recordTurn()
        let runtime = try requireRuntime()
        do {
            if expectedDocumentId != .zero && expectedDocumentId != runtime.documentId {
                throw ArcaError.invalidIdentifier(
                    "DocumentScopeMismatch: documentId \(expectedDocumentId) does not match snapshot document_id \(runtime.documentId)"
                )
            }
            if expectedScopeId != .zero && expectedScopeId != runtime.scopeId {
                throw ArcaError.invalidIdentifier(
                    "DocumentScopeMismatch: scopeId \(expectedScopeId) does not match snapshot scope_id \(runtime.scopeId)"
                )
            }
            let effectiveDocumentId = expectedDocumentId == .zero ? runtime.documentId : expectedDocumentId
            let effectiveScopeId = expectedScopeId == .zero ? runtime.scopeId : expectedScopeId
            let rootTexts = try runtime.readRootTexts()
            let effectivePrimaryTextId: ArcaId = primaryTextId == .zero
                ? (rootTexts.first ?? .zero)
                : primaryTextId
            return try Self.buildBootstrap(
                from: runtime,
                documentId: effectiveDocumentId,
                scopeId: effectiveScopeId,
                primaryTextId: effectivePrimaryTextId,
                rootTexts: rootTexts
            )
        } catch {
            do { try runtime.close() } catch {}
            throw error
        }
    }

    public func bootstrapCreatingRootText() throws -> (creation: ArcaCommitOutcome, bootstrap: ArcaEngineBootstrap, delta: ArcaEngineDelta) {
        recordTurn()
        let runtime = try requireRuntime()
        let creation = try runtime.createRootText()
        guard let rootText = creation.created.first(where: { $0.kind == .rootText }) else {
            throw ArcaError.invalidCbor("a root text creation reports its root text")
        }
        let rootTexts = try runtime.readRootTexts()
        let bootstrap = try Self.buildBootstrap(
            from: runtime,
            documentId: runtime.documentId,
            scopeId: runtime.scopeId,
            primaryTextId: rootText.id,
            rootTexts: rootTexts
        )
        let context = ArcaEngineSyncContext(
            primaryTextId: rootText.id,
            cachedTextIds: Set(bootstrap.texts.keys),
            knownComponentIds: Set(bootstrap.components.keys),
            trackedTableIds: [],
            trackedChartIds: [],
            trackedCommentIds: Set(bootstrap.commentRanges.keys),
            selectionAnchorPair: bootstrap.selectionAnchorPair,
            imeReplacementAnchorPair: nil,
            currentSelectionScalarRange: ArcaScalarRange(start: 0, end: 0),
            isIMEComposing: false
        )
        let delta = try Self.buildDelta(
            in: runtime,
            patches: creation.patches,
            patchDecodeFailure: creation.patchDecodeFailure,
            newStateHash: creation.stateHash,
            created: creation.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return (creation, bootstrap, delta)
    }

    public func computeDelta(
        patches: [ArcaPatch],
        patchDecodeFailure: String?,
        newStateHash: ArcaStateHash,
        created: [ArcaCreatedIdentity] = [],
        desiredSelectionAfterCommit: ArcaScalarRange? = nil,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineDelta {
        recordTurn()
        let runtime = try requireRuntime()
        return try Self.buildDelta(
            in: runtime,
            patches: patches,
            patchDecodeFailure: patchDecodeFailure,
            newStateHash: newStateHash,
            created: created,
            desiredSelectionAfterCommit: desiredSelectionAfterCommit,
            context: context
        )
    }

    public func commitInsertText(
        textId: ArcaId,
        scalarIndex: UInt64,
        text: String,
        desiredSelectionAfterCommit: ArcaScalarRange? = nil,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.insertText(textId: textId, scalarIndex: scalarIndex, text: text)
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: desiredSelectionAfterCommit,
            desiredSelectionTextId: desiredSelectionAfterCommit != nil ? textId : nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitDeleteText(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        desiredSelectionAfterCommit: ArcaScalarRange? = nil,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.deleteText(textId: textId, startScalar: startScalar, endScalar: endScalar)
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: desiredSelectionAfterCommit,
            desiredSelectionTextId: desiredSelectionAfterCommit != nil ? textId : nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitSetMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundary: ArcaMarkBoundaryMode,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.setMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            value: value,
            boundary: boundary
        )
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitClearMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundary: ArcaMarkBoundaryMode,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.clearMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            boundary: boundary
        )
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitInsertInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: kind,
            value: value
        )
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitCreateTextComment(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        body: String,
        createdBy: String,
        quotedContext: String?,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.createTextComment(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            body: body,
            createdBy: createdBy,
            quotedContext: quotedContext
        )
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitAppendComment(
        commentId: ArcaId,
        body: String,
        author: String,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.appendComment(commentId: commentId, body: body, author: author)
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitSetCommentStatus(
        commentId: ArcaId,
        status: ArcaCommentStatus,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.setCommentStatus(commentId: commentId, status: status)
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitTransact(
        undoable: Bool,
        commands: [ArcaCommandSpec],
        desiredSelectionAfterCommit: ArcaScalarRange? = nil,
        desiredSelectionTextId: ArcaId? = nil,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.transact(undoable: undoable, commands: commands)
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: desiredSelectionAfterCommit,
            desiredSelectionTextId: desiredSelectionTextId,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitHostCommand(
        undoable: Bool,
        command: Data,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let outcome = try runtime.transactHostCommand(undoable: undoable, command: command)
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    /// Executes a multi-step host transaction atomically on `ArcaEngineExecutor` and computes the
    /// complete projection delta in ONE off-main-thread actor turn. Automatically aborts on throw.
    public func commitAtomicHostTransaction<T: Sendable>(
        undoable: Bool = true,
        closeUndoGroupBefore: Bool = false,
        closeUndoGroupAfter: Bool = false,
        desiredSelectionAfterCommit: ArcaScalarRange? = nil,
        desiredSelectionTextId: ArcaId? = nil,
        context: ArcaEngineSyncContext,
        _ body: @Sendable (ArcaRuntimeHandle, UInt64) throws -> T
    ) throws -> (value: T, bundle: ArcaEngineCommitBundle) {
        recordTurn()
        let runtime = try requireRuntime()
        if closeUndoGroupBefore {
            try runtime.closeUndoGroup()
        }
        let txHandle = try runtime.beginTransaction(undoable: undoable)
        var committed = false
        defer {
            if !committed {
                do { try runtime.abortTransaction(txHandle: txHandle) } catch {}
            }
        }
        let value = try body(runtime, txHandle)
        let outcome = try runtime.commitTransaction(txHandle: txHandle)
        committed = true
        if closeUndoGroupAfter {
            try runtime.closeUndoGroup()
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: desiredSelectionAfterCommit,
            desiredSelectionTextId: desiredSelectionTextId,
            context: context
        )
        return (value: value, bundle: ArcaEngineCommitBundle(outcome: outcome, delta: delta))
    }

    public func commitUndo(context: ArcaEngineSyncContext) throws -> ArcaEngineCommitBundle? {
        recordTurn()
        let runtime = try requireRuntime()
        guard let outcome = try runtime.undo() else {
            return nil
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitRedo(context: ArcaEngineSyncContext) throws -> ArcaEngineCommitBundle? {
        recordTurn()
        let runtime = try requireRuntime()
        guard let outcome = try runtime.redo() else {
            return nil
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitUndoChange(
        targetChangeId: ArcaStateHash,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineCommitBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.undoChange(targetChangeId: targetChangeId)
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: outcome.created,
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineCommitBundle(outcome: outcome, delta: delta)
    }

    public func commitCloseUndoGroup() throws -> (canUndo: Bool, canRedo: Bool) {
        recordTurn()
        let runtime = try requireRuntime()
        try runtime.closeUndoGroup()
        return (try runtime.canUndo(), try runtime.canRedo())
    }

    public func commitApplyReapplyPlan(
        _ plan: ArcaSuccessorReapplyPlan,
        undoable: Bool,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineReapplyBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcomes = try runtime.applyReapplyPlan(plan, undoable: undoable)
        guard !outcomes.isEmpty else {
            return ArcaEngineReapplyBundle(outcomes: [], deltas: [])
        }

        var workingContext = context
        var deltas: [ArcaEngineDelta] = []
        deltas.reserveCapacity(outcomes.count)

        for (index, outcome) in outcomes.enumerated() {
            workingContext.deferUncachedTextLoad = (index + 1 < outcomes.count)
            let delta = try Self.buildDelta(
                in: runtime,
                patches: outcome.patches,
                patchDecodeFailure: outcome.patchDecodeFailure,
                newStateHash: outcome.stateHash,
                created: outcome.created,
                desiredSelectionAfterCommit: nil,
                context: workingContext
            )
            deltas.append(delta)

            workingContext.primaryTextId = delta.primaryTextId
            workingContext.cachedTextIds.formUnion(delta.refreshedTexts.keys)
            workingContext.knownComponentIds.formUnion(delta.updatedComponents.keys)
            workingContext.trackedCommentIds.formUnion(delta.updatedCommentRanges.keys)
            if delta.didUpdateSelectionAnchorPair {
                workingContext.selectionAnchorPair = delta.updatedSelectionAnchorPair
            }
            if let resolved = delta.resolvedSelectionRange {
                workingContext.currentSelectionScalarRange = resolved
            }
        }
        return ArcaEngineReapplyBundle(outcomes: outcomes, deltas: deltas)
    }

    public func commitApplyRemoteChange(
        _ changeBytes: Data,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineApplyBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.applyChange(changeBytes)
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: [],
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineApplyBundle(outcome: outcome, delta: delta)
    }

    public func commitApplyRemoteChanges(
        _ changes: [Data],
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineApplyBundle {
        recordTurn()
        let runtime = try requireRuntime()
        let outcome = try runtime.applyChanges(changes)
        if changes.isEmpty {
            let emptyDelta = ArcaEngineDelta(
                stateHash: outcome.stateHash,
                primaryTextId: context.primaryTextId,
                patches: [],
                patchDecodeFailure: outcome.patchDecodeFailure,
                resyncReason: nil,
                canUndo: try runtime.canUndo(),
                canRedo: try runtime.canRedo(),
                refreshedTexts: [:],
                updatedComponents: [:],
                removedComponentIds: [],
                rootChildren: nil,
                textBlockOrder: nil,
                updatedTableProjections: [:],
                updatedChartProjections: [:],
                updatedComments: [:],
                updatedCommentRanges: [:],
                removedCommentIds: [],
                resolvedSelectionRange: nil,
                updatedSelectionAnchorPair: nil,
                didUpdateSelectionAnchorPair: false,
                resolvedImeRange: nil,
                resolvedSelectionRangesByTextId: [:],
                updatedSelectionAnchorPairsByTextId: [:],
                resolvedImeRangesByTextId: [:]
            )
            return ArcaEngineApplyBundle(outcome: outcome, delta: emptyDelta)
        }
        let delta = try Self.buildDelta(
            in: runtime,
            patches: outcome.patches,
            patchDecodeFailure: outcome.patchDecodeFailure,
            newStateHash: outcome.stateHash,
            created: [],
            desiredSelectionAfterCommit: nil,
            context: context
        )
        return ArcaEngineApplyBundle(outcome: outcome, delta: delta)
    }

    /// Atomically constructs/validates a replacement runtime from `snapshotBytes`, replays
    /// `tailChanges` and `reapplyingLocalChanges`, swaps `self._runtime`, closes the old handle,
    /// and returns the complete rebuilt projection bundle in ONE off-main-thread actor turn.
    public func replaceFromSnapshot(
        snapshotBytes: Data,
        actorId: ArcaId,
        expectedDocumentId: ArcaId,
        expectedScopeId: ArcaId,
        currentPrimaryTextId: ArcaId,
        currentStateHash: ArcaStateHash,
        tailChanges: [Data],
        reapplyingLocalChanges: [Data],
        expectedSnapshotStateHash: ArcaStateHash?,
        expectedTailStateHash: ArcaStateHash?,
        requireNonDestructive: Bool,
        existingTextIds: Set<ArcaId>,
        trackedTableIds: Set<ArcaId>,
        trackedChartIds: Set<ArcaId>,
        existingCommentBodies: [ArcaId: String],
        selectionAnchorPair: ArcaSelectionAnchorPair?,
        currentSelectionScalarRange: ArcaScalarRange
    ) throws -> ArcaEngineSnapshotReplaceBundle {
        recordTurn()
        let currentRuntime = try requireRuntime()
        let hadStructural = (try? currentRuntime.hasStructuralPrivilege()) ?? false
        let previousPrincipalId = (try? currentRuntime.principalId()) ?? nil
        let previousOrigin = (try? currentRuntime.origin()) ?? nil
        let previousActingFor = (try? currentRuntime.actingFor()) ?? nil
        let nextHandle = try ArcaRuntimeHandle(snapshotBytes: snapshotBytes, actorId: actorId)

        let snapshotStateHash: ArcaStateHash
        let tailStateHash: ArcaStateHash
        let finalStateHash: ArcaStateHash
        let nextPrimaryTextId: ArcaId
        var nextTexts: [ArcaId: ArcaTextView] = [:]
        var nextComponents: [ArcaId: ArcaComponentView] = [:]
        let nextBlockOrder: [ArcaId]
        let nextRootChildren: [ArcaId]
        var nextTableProjections: [ArcaId: ArcaTableProjection] = [:]
        var nextChartProjections: [ArcaId: ArcaChartProjection] = [:]
        var nextComments: [ArcaId: ArcaCommentView] = [:]
        var nextCommentRanges: [ArcaId: ArcaScalarRange] = [:]
        var nextCommentBodies: [ArcaId: String] = [:]
        let nextCanUndo: Bool
        let nextCanRedo: Bool
        let resolvedSelection: ArcaScalarRange
        let nextAnchorPair: ArcaSelectionAnchorPair?

        do {
            if hadStructural {
                try nextHandle.setAuthoringPrivileges(structural: true)
            }
            if let previousPrincipalId {
                try nextHandle.setPrincipalId(previousPrincipalId)
            }
            if let previousOrigin {
                try nextHandle.setOrigin(previousOrigin)
            }
            if let previousActingFor {
                try nextHandle.setActingFor(previousActingFor)
            }
            if expectedDocumentId != .zero && nextHandle.documentId != expectedDocumentId {
                throw ArcaError.invalidIdentifier(
                    "DocumentScopeMismatch: Snapshot document_id \(nextHandle.documentId) does not match documentId \(expectedDocumentId)"
                )
            }
            if expectedScopeId != .zero && nextHandle.scopeId != expectedScopeId {
                throw ArcaError.invalidIdentifier(
                    "DocumentScopeMismatch: Snapshot scope_id \(nextHandle.scopeId) does not match scopeId \(expectedScopeId)"
                )
            }

            snapshotStateHash = try nextHandle.stateHash()
            if let expectedSnapshotStateHash, snapshotStateHash != expectedSnapshotStateHash {
                throw ArcaObservableDocument.stateHashDivergedError(
                    local: snapshotStateHash,
                    server: expectedSnapshotStateHash,
                    detail: "snapshot state_hash \(snapshotStateHash.hex) != SnapshotStart.stateHash \(expectedSnapshotStateHash.hex)"
                )
            }
            if !tailChanges.isEmpty {
                _ = try nextHandle.applyChanges(tailChanges)
            }
            tailStateHash = try nextHandle.stateHash()
            if let expectedTailStateHash, tailStateHash != expectedTailStateHash {
                throw ArcaObservableDocument.stateHashDivergedError(
                    local: tailStateHash,
                    server: expectedTailStateHash,
                    detail: "snapshot+tail state_hash \(tailStateHash.hex) != CatchUpBatch.stateHash \(expectedTailStateHash.hex)"
                )
            }

            var localApplyOutcomes: [ArcaApplyOutcome] = []
            localApplyOutcomes.reserveCapacity(reapplyingLocalChanges.count)
            for change in reapplyingLocalChanges {
                localApplyOutcomes.append(try nextHandle.applyChange(change))
            }
            finalStateHash = try nextHandle.stateHash()

            if requireNonDestructive {
                for outcome in localApplyOutcomes {
                    if outcome.acceptedChanges == 0 || outcome.pendingChanges > 0 {
                        throw ArcaObservableDocument.stateHashDivergedError(
                            local: currentStateHash,
                            server: tailStateHash,
                            detail: "snapshot catch-up could not cleanly accept local outbound changes"
                        )
                    }
                }
                let preCoverage = try ArcaHostCommandCodec.snapshotCoverage(
                    ofSnapshot: try currentRuntime.snapshot().snapshotBlobBytes
                )
                if !preCoverage.actorClock.isEmpty {
                    let localIds = Set(reapplyingLocalChanges.map { ArcaWireFrame.computeChangeId($0) })
                    let nextCoverage = try ArcaHostCommandCodec.snapshotCoverage(
                        ofSnapshot: try nextHandle.snapshot().snapshotBlobBytes
                    )
                    for (clockKey, changeId) in preCoverage.actorClock where !localIds.contains(changeId) {
                        if nextCoverage.actorClock[clockKey] != changeId
                            && !nextCoverage.quarantined.contains(changeId) {
                            throw ArcaObservableDocument.stateHashDivergedError(
                                local: currentStateHash,
                                server: tailStateHash,
                                detail: "snapshot catch-up missing committed clock entry \(clockKey)"
                            )
                        }
                    }
                }
            }

            let rootTexts = try nextHandle.readRootTexts()
            if currentPrimaryTextId == .zero {
                nextPrimaryTextId = rootTexts.first ?? .zero
            } else {
                var primaryExists = false
                do {
                    _ = try nextHandle.readText(currentPrimaryTextId)
                    primaryExists = true
                } catch ArcaError.abiError(let detail) where detail.status == ARCA_STATUS_INVALID_RANGE {
                    primaryExists = false
                }
                nextPrimaryTextId = primaryExists ? currentPrimaryTextId : (rootTexts.first ?? .zero)
            }

            nextBlockOrder = try nextHandle.textBlockOrder()
            nextRootChildren = try nextHandle.rootChildren()
            var candidateTextIds = existingTextIds.union(rootTexts)
            if nextPrimaryTextId != .zero {
                candidateTextIds.insert(nextPrimaryTextId)
            }

            let (loadedComponents, ownedTextIds) = try Self.loadComponentTree(
                in: nextHandle,
                rootChildren: nextRootChildren
            )
            nextComponents = loadedComponents
            candidateTextIds.formUnion(ownedTextIds)

            for textId in candidateTextIds where textId != .zero {
                do {
                    nextTexts[textId] = try nextHandle.readText(textId)
                } catch ArcaError.abiError(let detail) where detail.status == ARCA_STATUS_INVALID_RANGE {
                    // Non-existent rejected local text is evicted.
                }
            }
            if nextPrimaryTextId == .zero {
                nextTexts[.zero] = ArcaTextView(textId: .zero, visible: "", marks: [], inlines: [])
            }

            var allTableViewIds = trackedTableIds
            var allChartViewIds = trackedChartIds
            for (compId, compView) in nextComponents where compView.lifecycle != .tombstoned {
                if compView.definition.typeId == "core.table-view" {
                    allTableViewIds.insert(compId)
                } else if compView.definition.typeId == "core.chart-view" {
                    allChartViewIds.insert(compId)
                }
            }
            for viewId in allTableViewIds {
                do {
                    nextTableProjections[viewId] = try nextHandle.tableProjection(viewId: viewId)
                } catch ArcaError.abiError(let detail)
                    where detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR
                        || detail.status == ARCA_STATUS_INVALID_RANGE {
                }
            }
            for viewId in allChartViewIds {
                do {
                    nextChartProjections[viewId] = try nextHandle.chartProjection(viewId: viewId)
                } catch ArcaError.abiError(let detail)
                    where detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR
                        || detail.status == ARCA_STATUS_INVALID_RANGE {
                }
            }

            let liveCommentIds = try nextHandle.readCommentIds()
            for commentId in liveCommentIds {
                nextCommentRanges[commentId] = try nextHandle.resolveCommentRange(commentId: commentId)
                let view = try nextHandle.readComment(commentId)
                nextComments[commentId] = view
                if let firstMessage = view.messages.first {
                    nextCommentBodies[commentId] = firstMessage.body
                } else if let existingBody = existingCommentBodies[commentId] {
                    nextCommentBodies[commentId] = existingBody
                }
            }

            nextCanUndo = try nextHandle.canUndo()
            nextCanRedo = try nextHandle.canRedo()

            let totalScalars = UInt64(nextTexts[nextPrimaryTextId]?.visible.unicodeScalars.count ?? 0)
            if let anchorPair = selectionAnchorPair,
               let resolved = Self.resolveAnchorsIfAvailable(anchorPair, in: nextHandle) {
                resolvedSelection = resolved
                nextAnchorPair = anchorPair
            } else {
                let clampedStart = min(currentSelectionScalarRange.start, totalScalars)
                let clampedEnd = min(currentSelectionScalarRange.end, totalScalars)
                resolvedSelection = ArcaScalarRange(start: clampedStart, end: clampedEnd)
                nextAnchorPair = Self.captureAnchorsIfAvailable(
                    in: nextHandle,
                    textId: nextPrimaryTextId,
                    scalarRange: resolvedSelection
                )
            }
        } catch {
            do { try nextHandle.close() } catch {}
            throw error
        }

        let oldHandle = currentRuntime
        self._runtime = nextHandle
        let hadOpenTx = !liveOpenTxHandles.isEmpty
        liveOpenTxHandles.removeAll()
        do { try oldHandle.close() } catch {}
        if hadOpenTx {
            transactionDrainHub.notify()
        }

        return ArcaEngineSnapshotReplaceBundle(
            snapshotStateHash: snapshotStateHash,
            tailStateHash: tailStateHash,
            finalStateHash: finalStateHash,
            documentId: nextHandle.documentId,
            scopeId: nextHandle.scopeId,
            primaryTextId: nextPrimaryTextId,
            canUndo: nextCanUndo,
            canRedo: nextCanRedo,
            rootChildren: nextRootChildren,
            textBlockOrder: nextBlockOrder,
            components: nextComponents,
            texts: nextTexts,
            tableProjections: nextTableProjections,
            chartProjections: nextChartProjections,
            comments: nextComments,
            commentRanges: nextCommentRanges,
            commentBodies: nextCommentBodies,
            selectionScalarRange: resolvedSelection,
            selectionAnchorPair: nextAnchorPair
        )
    }

    // MARK: - Internal Engine Helpers (Executed Strictly Inside Actor Isolation)

    private static func captureAnchorsIfAvailable(
        in runtime: ArcaRuntimeHandle,
        textId: ArcaId,
        scalarRange: ArcaScalarRange
    ) -> ArcaSelectionAnchorPair? {
        guard textId != .zero else { return nil }
        do {
            return try ArcaSelectionAnchorPair.capture(
                in: runtime,
                textId: textId,
                scalarRange: scalarRange
            )
        } catch {
            return nil
        }
    }

    private static func resolveAnchorsIfAvailable(
        _ anchorPair: ArcaSelectionAnchorPair,
        in runtime: ArcaRuntimeHandle
    ) -> ArcaScalarRange? {
        do {
            return try anchorPair.resolve(in: runtime)
        } catch {
            return nil
        }
    }

    private static func loadComponentTree(
        in runtime: ArcaRuntimeHandle,
        rootChildren: [ArcaId]
    ) throws -> (components: [ArcaId: ArcaComponentView], ownedTextIds: Set<ArcaId>) {
        var visited: Set<ArcaId> = []
        var queue: [ArcaId] = rootChildren
        var index = 0
        var components: [ArcaId: ArcaComponentView] = [:]
        var ownedTextIds: Set<ArcaId> = []

        while index < queue.count {
            let componentId = queue[index]
            index += 1
            guard visited.insert(componentId).inserted else { continue }
            let view = try runtime.readComponent(componentId)
            components[componentId] = view
            for slotView in view.slots {
                for childId in slotView.children where !visited.contains(childId) {
                    queue.append(childId)
                }
            }
            for fieldView in view.fields.values {
                if case .ownedText(let textId) = fieldView {
                    ownedTextIds.insert(textId)
                }
            }
        }
        return (components, ownedTextIds)
    }

    private static func buildBootstrap(
        from runtime: ArcaRuntimeHandle,
        documentId: ArcaId,
        scopeId: ArcaId,
        primaryTextId: ArcaId,
        rootTexts: [ArcaId]
    ) throws -> ArcaEngineBootstrap {
        let initialStateHash = try runtime.stateHash()
        let initialBlockOrder = try runtime.textBlockOrder()
        let initialRootChildren = try runtime.rootChildren()
        let (components, ownedTextIds) = try loadComponentTree(
            in: runtime,
            rootChildren: initialRootChildren
        )

        var texts: [ArcaId: ArcaTextView] = [:]
        var textIdsToLoad = Set(rootTexts).union(ownedTextIds)
        if primaryTextId != .zero {
            textIdsToLoad.insert(primaryTextId)
        }
        for textId in textIdsToLoad {
            do {
                texts[textId] = try runtime.readText(textId)
            } catch ArcaError.abiError(let detail) where detail.status == ARCA_STATUS_INVALID_RANGE {
                let fallback = try runtime.visibleText(textId: textId)
                texts[textId] = ArcaTextView(textId: textId, visible: fallback, marks: [], inlines: [])
            }
        }
        if primaryTextId == .zero && texts[.zero] == nil {
            let initialEmpty = try runtime.visibleText(textId: .zero)
            texts[.zero] = ArcaTextView(textId: .zero, visible: initialEmpty, marks: [], inlines: [])
        }

        var comments: [ArcaId: ArcaCommentView] = [:]
        var commentRanges: [ArcaId: ArcaScalarRange] = [:]
        let commentIds = try runtime.readCommentIds()
        for commentId in commentIds {
            comments[commentId] = try runtime.readComment(commentId)
            commentRanges[commentId] = try runtime.resolveCommentRange(commentId: commentId)
        }

        var tableProjections: [ArcaId: ArcaTableProjection] = [:]
        var chartProjections: [ArcaId: ArcaChartProjection] = [:]
        for (compId, compView) in components where compView.lifecycle != .tombstoned {
            if compView.definition.typeId == "core.table-view" {
                do {
                    tableProjections[compId] = try runtime.tableProjection(viewId: compId)
                } catch ArcaError.abiError(let detail)
                    where detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR
                        || detail.status == ARCA_STATUS_INVALID_RANGE {
                }
            } else if compView.definition.typeId == "core.chart-view" {
                do {
                    chartProjections[compId] = try runtime.chartProjection(viewId: compId)
                } catch ArcaError.abiError(let detail)
                    where detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR
                        || detail.status == ARCA_STATUS_INVALID_RANGE {
                }
            }
        }

        let anchorPair = captureAnchorsIfAvailable(
            in: runtime,
            textId: primaryTextId,
            scalarRange: ArcaScalarRange(start: 0, end: 0)
        )

        return ArcaEngineBootstrap(
            documentId: documentId,
            scopeId: scopeId,
            primaryTextId: primaryTextId,
            stateHash: initialStateHash,
            canUndo: try runtime.canUndo(),
            canRedo: try runtime.canRedo(),
            rootChildren: initialRootChildren,
            textBlockOrder: initialBlockOrder,
            components: components,
            texts: texts,
            tableProjections: tableProjections,
            chartProjections: chartProjections,
            comments: comments,
            commentRanges: commentRanges,
            selectionAnchorPair: anchorPair
        )
    }

    private static func buildDelta(
        in runtime: ArcaRuntimeHandle,
        patches: [ArcaPatch],
        patchDecodeFailure: String?,
        newStateHash: ArcaStateHash,
        created: [ArcaCreatedIdentity],
        desiredSelectionAfterCommit: ArcaScalarRange?,
        desiredSelectionTextId: ArcaId? = nil,
        context: ArcaEngineSyncContext
    ) throws -> ArcaEngineDelta {
        var effectivePrimaryTextId = context.primaryTextId
        if effectivePrimaryTextId == .zero, let firstRoot = (try runtime.readRootTexts()).first {
            effectivePrimaryTextId = firstRoot
        }

        let resyncReason = projectionResyncReason(patchDecodeFailure, patches)

        var touchedTextIds: Set<ArcaId> = []
        var fullRefreshTextIds: Set<ArcaId> = []
        var refreshComponentIds: Set<ArcaId> = []
        var removedComponentIds: [ArcaId] = []
        var refreshBlockOrder = false
        var refreshTableIds: Set<ArcaId> = []
        var refreshChartIds: Set<ArcaId> = []
        var refreshCommentIds: Set<ArcaId> = []
        var refreshCommentMetaIds: Set<ArcaId> = []

        for createdItem in created {
            switch createdItem.kind {
            case .component:
                refreshComponentIds.insert(createdItem.id)
            case .text, .rootText:
                if !context.deferUncachedTextLoad {
                    fullRefreshTextIds.insert(createdItem.id)
                }
            case .comment:
                refreshCommentIds.insert(createdItem.id)
                refreshCommentMetaIds.insert(createdItem.id)
            }
        }

        for patch in patches {
            switch patch {
            case .textInserted(let textId, _, _), .textDeleted(let textId, _):
                touchedTextIds.insert(textId)
                if context.textIdsWithMarksOrInlines.contains(textId) {
                    fullRefreshTextIds.insert(textId)
                }
            case .inlineChanged(let textId, _):
                touchedTextIds.insert(textId)
                fullRefreshTextIds.insert(textId)
            case .marksChanged(let textId, _):
                fullRefreshTextIds.insert(textId)
            case .commentChanged(let commentId):
                refreshCommentIds.insert(commentId)
                refreshCommentMetaIds.insert(commentId)
            case .componentInserted(let componentId, let parent, _):
                refreshBlockOrder = true
                refreshComponentIds.insert(componentId)
                if case .slot(let parentId, _) = parent {
                    refreshComponentIds.insert(parentId)
                }
            case .componentRemoved(let componentId, let oldTarget, _, let newState):
                refreshBlockOrder = true
                if case .slot(let parentId, _) = oldTarget {
                    refreshComponentIds.insert(parentId)
                }
                if newState == .tombstoned {
                    removedComponentIds.append(componentId)
                } else {
                    refreshComponentIds.insert(componentId)
                }
            case .componentMoved(let componentId, let oldTarget, _, let newTarget, _):
                refreshBlockOrder = true
                refreshComponentIds.insert(componentId)
                if case .slot(let oldParentId, _) = oldTarget {
                    refreshComponentIds.insert(oldParentId)
                }
                if case .slot(let newParentId, _) = newTarget {
                    refreshComponentIds.insert(newParentId)
                }
            case .componentChanged(let componentId, _):
                refreshComponentIds.insert(componentId)
            case .derivedChanged(let componentId):
                if context.trackedTableIds.contains(componentId) {
                    refreshTableIds.insert(componentId)
                }
                if context.trackedChartIds.contains(componentId) {
                    refreshChartIds.insert(componentId)
                }
            case .registryChanged, .unrecognized:
                break
            }
        }

        var refreshedTexts: [ArcaId: ArcaTextView] = [:]
        var updatedComponents: [ArcaId: ArcaComponentView] = [:]
        var nextRootChildren: [ArcaId]? = nil
        var nextTextBlockOrder: [ArcaId]? = nil

        if resyncReason != nil {
            refreshBlockOrder = true
            refreshTableIds.formUnion(context.trackedTableIds)
            refreshChartIds.formUnion(context.trackedChartIds)
            refreshCommentIds.formUnion(context.trackedCommentIds)
            let liveCommentIds = try runtime.readCommentIds()
            refreshCommentIds.formUnion(liveCommentIds)
            refreshCommentMetaIds.formUnion(liveCommentIds)

            let rootChildrenNow = try runtime.rootChildren()
            nextRootChildren = rootChildrenNow
            nextTextBlockOrder = try runtime.textBlockOrder()
            let (treeComponents, ownedTexts) = try loadComponentTree(in: runtime, rootChildren: rootChildrenNow)
            updatedComponents = treeComponents

            var resyncTextIds = ownedTexts.union(try runtime.readRootTexts())
            if effectivePrimaryTextId != .zero {
                resyncTextIds.insert(effectivePrimaryTextId)
            }
            for textId in resyncTextIds where textId != .zero {
                do {
                    refreshedTexts[textId] = try runtime.readText(textId)
                    touchedTextIds.insert(textId)
                } catch ArcaError.abiError(let detail) where detail.status == ARCA_STATUS_INVALID_RANGE {
                    if textId == effectivePrimaryTextId {
                        let vis = try runtime.visibleText(textId: textId)
                        refreshedTexts[textId] = ArcaTextView(textId: textId, visible: vis, marks: [], inlines: [])
                        touchedTextIds.insert(textId)
                    }
                }
            }
        } else {
            if !context.deferUncachedTextLoad {
                for textId in touchedTextIds where !context.cachedTextIds.contains(textId) {
                    fullRefreshTextIds.insert(textId)
                }
                if effectivePrimaryTextId != .zero && !context.cachedTextIds.contains(effectivePrimaryTextId) {
                    fullRefreshTextIds.insert(effectivePrimaryTextId)
                }
            }

            if !refreshComponentIds.isEmpty {
                var visited = Set<ArcaId>()
                var queue = Array(refreshComponentIds)
                var idx = 0
                while idx < queue.count {
                    let compId = queue[idx]
                    idx += 1
                    guard visited.insert(compId).inserted else { continue }
                    do {
                        let view = try runtime.readComponent(compId)
                        updatedComponents[compId] = view
                        for fieldView in view.fields.values {
                            if case .ownedText(let ownedTextId) = fieldView,
                               !context.cachedTextIds.contains(ownedTextId),
                               !context.deferUncachedTextLoad {
                                fullRefreshTextIds.insert(ownedTextId)
                            }
                        }
                        for slotView in view.slots {
                            for childId in slotView.children
                                where !context.knownComponentIds.contains(childId) && !visited.contains(childId) {
                                queue.append(childId)
                            }
                        }
                    } catch ArcaError.abiError(let detail)
                        where detail.status == ARCA_STATUS_INVALID_RANGE
                            || detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR {
                        // Component may have been removed or not yet materialized.
                    }
                }
            }

            for textId in fullRefreshTextIds where textId != .zero {
                do {
                    refreshedTexts[textId] = try runtime.readText(textId)
                } catch ArcaError.abiError(let detail) where detail.status == ARCA_STATUS_INVALID_RANGE {
                    let vis = try runtime.visibleText(textId: textId)
                    refreshedTexts[textId] = ArcaTextView(textId: textId, visible: vis, marks: [], inlines: [])
                }
            }

            if refreshBlockOrder {
                nextTextBlockOrder = try runtime.textBlockOrder()
                nextRootChildren = try runtime.rootChildren()
            }
        }

        if !touchedTextIds.isEmpty {
            refreshCommentIds.formUnion(context.trackedCommentIds)
        }

        for (compId, compView) in updatedComponents where compView.lifecycle != .tombstoned {
            if compView.definition.typeId == "core.table-view" {
                refreshTableIds.insert(compId)
            } else if compView.definition.typeId == "core.chart-view" {
                refreshChartIds.insert(compId)
            }
        }

        var updatedTableProjections: [ArcaId: ArcaTableProjection] = [:]
        for viewId in refreshTableIds {
            do {
                updatedTableProjections[viewId] = try runtime.tableProjection(viewId: viewId)
            } catch ArcaError.abiError(let detail)
                where detail.status == ARCA_STATUS_INVALID_RANGE
                    || detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR {
                // Vanished or invalid table view is omitted cleanly.
            }
        }

        var updatedChartProjections: [ArcaId: ArcaChartProjection] = [:]
        for viewId in refreshChartIds {
            do {
                updatedChartProjections[viewId] = try runtime.chartProjection(viewId: viewId)
            } catch ArcaError.abiError(let detail)
                where detail.status == ARCA_STATUS_INVALID_RANGE
                    || detail.status == ARCA_STATUS_COMPONENT_KERNEL_ERROR {
                // Vanished or V2-mismatched chart view is omitted cleanly.
            }
        }

        var updatedComments: [ArcaId: ArcaCommentView] = [:]
        var updatedCommentRanges: [ArcaId: ArcaScalarRange] = [:]
        var removedCommentIds: Set<ArcaId> = []
        for commentId in refreshCommentIds {
            do {
                updatedCommentRanges[commentId] = try runtime.resolveCommentRange(commentId: commentId)
            } catch ArcaError.abiError(let detail) where detail.status == ARCA_STATUS_INVALID_RANGE {
                removedCommentIds.insert(commentId)
            }
        }
        for commentId in refreshCommentMetaIds where !removedCommentIds.contains(commentId) {
            do {
                updatedComments[commentId] = try runtime.readComment(commentId)
            } catch ArcaError.abiError(let detail) where detail.status == ARCA_STATUS_INVALID_RANGE {
                removedCommentIds.insert(commentId)
                updatedCommentRanges.removeValue(forKey: commentId)
            }
        }

        var resolvedSelectionRange: ArcaScalarRange? = nil
        var updatedSelectionAnchorPair: ArcaSelectionAnchorPair? = nil
        var didUpdateSelectionAnchorPair = false
        var resolvedSelectionRangesByTextId: [ArcaId: ArcaScalarRange] = [:]
        var updatedSelectionAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair] = [:]

        let desiredTargetId = desiredSelectionTextId ?? effectivePrimaryTextId
        if let desiredSel = desiredSelectionAfterCommit {
            let captured = captureAnchorsIfAvailable(
                in: runtime,
                textId: desiredTargetId,
                scalarRange: desiredSel
            )
            resolvedSelectionRangesByTextId[desiredTargetId] = desiredSel
            if let captured {
                updatedSelectionAnchorPairsByTextId[desiredTargetId] = captured
            }
            if desiredTargetId == effectivePrimaryTextId {
                resolvedSelectionRange = desiredSel
                updatedSelectionAnchorPair = captured
                didUpdateSelectionAnchorPair = true
            }
        }

        if resolvedSelectionRange == nil {
            if let anchorPair = context.selectionAnchorPair {
                if let resolved = Self.resolveAnchorsIfAvailable(anchorPair, in: runtime) {
                    resolvedSelectionRange = resolved
                } else {
                    let totalScalars: UInt64
                    if effectivePrimaryTextId == .zero {
                        totalScalars = 0
                    } else if let tv = refreshedTexts[effectivePrimaryTextId] {
                        totalScalars = UInt64(tv.visible.unicodeScalars.count)
                    } else {
                        let vis: String
                        do {
                            vis = try runtime.visibleText(textId: effectivePrimaryTextId)
                        } catch {
                            vis = ""
                        }
                        totalScalars = UInt64(vis.unicodeScalars.count)
                    }
                    let clampedStart = min(context.currentSelectionScalarRange.start, totalScalars)
                    let clampedEnd = min(max(clampedStart, context.currentSelectionScalarRange.end), totalScalars)
                    let clampedRange = ArcaScalarRange(start: clampedStart, end: clampedEnd)
                    resolvedSelectionRange = clampedRange
                    updatedSelectionAnchorPair = captureAnchorsIfAvailable(
                        in: runtime,
                        textId: effectivePrimaryTextId,
                        scalarRange: clampedRange
                    )
                    didUpdateSelectionAnchorPair = true
                }
            } else if touchedTextIds.contains(effectivePrimaryTextId) || refreshBlockOrder {
                var nextSel = context.currentSelectionScalarRange
                if nextSel == ArcaScalarRange(start: 0, end: 0),
                   effectivePrimaryTextId != .zero {
                    let textLen: Int
                    if let tv = refreshedTexts[effectivePrimaryTextId] {
                        textLen = tv.visible.unicodeScalars.count
                    } else {
                        textLen = (try runtime.visibleText(textId: effectivePrimaryTextId)).unicodeScalars.count
                    }
                    if textLen > 0 {
                        let endScalar = UInt64(textLen)
                        nextSel = ArcaScalarRange(start: endScalar, end: endScalar)
                    }
                }
                resolvedSelectionRange = nextSel
                updatedSelectionAnchorPair = captureAnchorsIfAvailable(
                    in: runtime,
                    textId: effectivePrimaryTextId,
                    scalarRange: nextSel
                )
                didUpdateSelectionAnchorPair = true
            }
            if let resolvedPrimary = resolvedSelectionRange {
                resolvedSelectionRangesByTextId[effectivePrimaryTextId] = resolvedPrimary
            }
            if let updatedPrimaryAnchor = updatedSelectionAnchorPair {
                updatedSelectionAnchorPairsByTextId[effectivePrimaryTextId] = updatedPrimaryAnchor
            }
        }

        // Resolve anchored selections for non-primary textIds touched by this delta.
        for (tid, anchorPair) in context.selectionAnchorPairsByTextId
            where tid != effectivePrimaryTextId && resolvedSelectionRangesByTextId[tid] == nil {
            guard touchedTextIds.contains(tid) || resyncReason != nil else { continue }
            if let resolved = Self.resolveAnchorsIfAvailable(anchorPair, in: runtime) {
                resolvedSelectionRangesByTextId[tid] = resolved
            } else {
                let totalScalars: UInt64
                if let tv = refreshedTexts[tid] {
                    totalScalars = UInt64(tv.visible.unicodeScalars.count)
                } else {
                    let vis: String
                    do {
                        vis = try runtime.visibleText(textId: tid)
                    } catch {
                        vis = ""
                    }
                    totalScalars = UInt64(vis.unicodeScalars.count)
                }
                let prev = context.currentSelectionScalarRangesByTextId[tid] ?? ArcaScalarRange(start: 0, end: 0)
                let clampedStart = min(prev.start, totalScalars)
                let clampedEnd = min(max(clampedStart, prev.end), totalScalars)
                let clampedRange = ArcaScalarRange(start: clampedStart, end: clampedEnd)
                resolvedSelectionRangesByTextId[tid] = clampedRange
                if let recaptured = captureAnchorsIfAvailable(in: runtime, textId: tid, scalarRange: clampedRange) {
                    updatedSelectionAnchorPairsByTextId[tid] = recaptured
                }
            }
        }

        var resolvedImeRange: ArcaScalarRange? = nil
        if context.isIMEComposing, let imeAnchor = context.imeReplacementAnchorPair {
            resolvedImeRange = resolveAnchorsIfAvailable(imeAnchor, in: runtime)
        }
        var resolvedImeRangesByTextId: [ArcaId: ArcaScalarRange] = [:]
        for (tid, imeAnchor) in context.imeReplacementAnchorPairsByTextId {
            if let resolved = resolveAnchorsIfAvailable(imeAnchor, in: runtime) {
                resolvedImeRangesByTextId[tid] = resolved
            }
        }
        if let resolvedImeRange {
            resolvedImeRangesByTextId[effectivePrimaryTextId] = resolvedImeRange
        }

        return ArcaEngineDelta(
            stateHash: newStateHash,
            primaryTextId: effectivePrimaryTextId,
            patches: patches,
            patchDecodeFailure: patchDecodeFailure,
            resyncReason: resyncReason,
            canUndo: try runtime.canUndo(),
            canRedo: try runtime.canRedo(),
            refreshedTexts: refreshedTexts,
            updatedComponents: updatedComponents,
            removedComponentIds: removedComponentIds,
            rootChildren: nextRootChildren,
            textBlockOrder: nextTextBlockOrder,
            updatedTableProjections: updatedTableProjections,
            updatedChartProjections: updatedChartProjections,
            updatedComments: updatedComments,
            updatedCommentRanges: updatedCommentRanges,
            removedCommentIds: Array(removedCommentIds),
            resolvedSelectionRange: resolvedSelectionRange,
            updatedSelectionAnchorPair: updatedSelectionAnchorPair,
            didUpdateSelectionAnchorPair: didUpdateSelectionAnchorPair,
            resolvedImeRange: resolvedImeRange,
            resolvedSelectionRangesByTextId: resolvedSelectionRangesByTextId,
            updatedSelectionAnchorPairsByTextId: updatedSelectionAnchorPairsByTextId,
            resolvedImeRangesByTextId: resolvedImeRangesByTextId
        )
    }
}
