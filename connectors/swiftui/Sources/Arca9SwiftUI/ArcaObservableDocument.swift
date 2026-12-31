import Foundation
import Observation
import os

/// Event payload delivered to attached native editor views for every local or
/// remote transaction commit / change application.
public struct ArcaEditorPatchEvent: Equatable, Sendable {
    public let sequence: UInt64
    public let isRemote: Bool
    public let patches: [ArcaPatch]
    public let stateHash: ArcaStateHash
    public let resolvedSelectionScalarRange: ArcaScalarRange
    public let resolvedSelectionUtf16Range: ArcaUtf16Range
    /// The document rebuilt its projections from the runtime instead of
    /// applying `patches`; views must reload instead of patching.
    public let projectionResynchronized: Bool
    /// Per-text resolved selection scalar ranges for multi-block editors.
    public let resolvedSelectionScalarRangesByTextId: [ArcaId: ArcaScalarRange]
    /// Per-text resolved selection UTF-16 ranges for multi-block editors.
    public let resolvedSelectionUtf16RangesByTextId: [ArcaId: ArcaUtf16Range]

    public init(
        sequence: UInt64,
        isRemote: Bool,
        patches: [ArcaPatch],
        stateHash: ArcaStateHash,
        resolvedSelectionScalarRange: ArcaScalarRange,
        resolvedSelectionUtf16Range: ArcaUtf16Range,
        projectionResynchronized: Bool = false,
        resolvedSelectionScalarRangesByTextId: [ArcaId: ArcaScalarRange] = [:],
        resolvedSelectionUtf16RangesByTextId: [ArcaId: ArcaUtf16Range] = [:]
    ) {
        self.sequence = sequence
        self.isRemote = isRemote
        self.patches = patches
        self.stateHash = stateHash
        self.resolvedSelectionScalarRange = resolvedSelectionScalarRange
        self.resolvedSelectionUtf16Range = resolvedSelectionUtf16Range
        self.projectionResynchronized = projectionResynchronized
        self.resolvedSelectionScalarRangesByTextId = resolvedSelectionScalarRangesByTextId
        self.resolvedSelectionUtf16RangesByTextId = resolvedSelectionUtf16RangesByTextId
    }

    public func resolvedSelectionScalarRange(for textId: ArcaId) -> ArcaScalarRange? {
        resolvedSelectionScalarRangesByTextId[textId]
    }

    public func resolvedSelectionUtf16Range(for textId: ArcaId) -> ArcaUtf16Range? {
        resolvedSelectionUtf16RangesByTextId[textId]
    }
}

/// `@MainActor @Observable` SwiftUI document adapter over the off-main-thread
/// `ArcaDocumentActor` engine (`SW4`, `specs/005-text-engine.md`, `specs/006-transactions-commands-patches.md`,
/// `specs/012-native-rendering-sdk.md`).
///
/// Design invariants:
/// - **Zero FFI on `@MainActor`**: `ArcaRuntimeHandle` is isolated exclusively inside
///   `engine: ArcaDocumentActor` on `ArcaEngineExecutor`.
/// - **Per-block `@Observable` isolation**: `blocks[id]` (`ArcaBlockProjection`) and
///   `texts[id]` (`ArcaTextProjection`) are mutated strictly in place when existing items
///   change, so editing Block A produces **0** `Observation` invalidations on sibling Block B.
/// - **Local-first non-blocking commits**: local commands never wait for network durability
///   or relay acknowledgement.
/// - **Incremental UTF-16 projections**: visible text buffers apply `TextInserted` /
///   `TextDeleted` patches without full-string copies (`specs/005-text-engine.md` §17).
@MainActor
@Observable
public final class ArcaObservableDocument {
    static let logger = Logger(subsystem: "dev.arca9.swiftui", category: "document")

    /// Dedicated off-main-thread engine actor isolating `ArcaRuntimeHandle`.
    public let engine: ArcaDocumentActor
    public private(set) var documentId: ArcaId
    public private(set) var scopeId: ArcaId
    public private(set) var actorId: ArcaId
    public private(set) var primaryTextId: ArcaId
    /// Canonical hash computation mode (`native-abi` `1.3`, ADR-0029 Item 9).
    public private(set) var hashMode: ArcaHashMode = .eager
    /// True after a deferred-hash mutation until `resolveStateHash()` or `stateHashHex()` is called.
    public private(set) var isStateHashDeferred: Bool = false

    /// Per-block `@Observable` projections keyed by component identity.
    public private(set) var blocks: [ArcaId: ArcaBlockProjection]
    /// Per-text `@Observable` projections keyed by text identity.
    public private(set) var texts: [ArcaId: ArcaTextProjection]

    public private(set) var textBuffers: [ArcaId: ArcaIncrementalTextBuffer]
    public private(set) var stateHash: ArcaStateHash
    public private(set) var canUndo: Bool
    public private(set) var canRedo: Bool
    public private(set) var textBlockOrder: [ArcaId]
    public private(set) var rootChildren: [ArcaId]
    public private(set) var tableProjections: [ArcaId: ArcaTableProjection]
    public private(set) var chartProjections: [ArcaId: ArcaChartProjection]
    public private(set) var comments: [ArcaId: ArcaCommentView]
    public private(set) var commentRanges: [ArcaId: ArcaScalarRange]
    public private(set) var commentBodies: [ArcaId: String]
    public private(set) var lastPatches: [ArcaPatch]
    /// Times the projections were rebuilt from the runtime because a patch
    /// batch could not be applied incrementally.
    public private(set) var projectionResyncCount: Int = 0
    public private(set) var lastProjectionResyncReason: String?
    public private(set) var patchSequence: UInt64
    public private(set) var outboundChanges: [Data]
    /// Local insertion commits that `undoLastLocalChange` can undo, newest last.
    public private(set) var localUndoStack: [ArcaStateHash]
    public var selectionScalarRange: ArcaScalarRange
    public var imeState: ArcaIMECompositionState
    public var typingMarks: [String: ArcaMarkValue]

    /// Telemetry counters for errors raised inside `enqueueUIEdit` closures.
    public private(set) var inputFailureCount: Int = 0
    public private(set) var lastInputFailure: String?

    /// Configurable pause duration before an active typing burst closes its undo group (`SW6`).
    public var undoGroupingIntervalNanoseconds: UInt64 = 750_000_000

    /// Bound `Foundation.UndoManager` synchronized with `canUndo` / `canRedo` (`SW6`).
    @ObservationIgnored
    public private(set) weak var boundUndoManager: UndoManager?

    /// Document-owned default `UndoManager` used when no external `boundUndoManager` is set,
    /// ensuring multi-block editors in a `LazyVStack` never lose document-wide Cmd+Z when
    /// an earlier block scrolls off-screen and detaches.
    @ObservationIgnored
    private lazy var defaultUndoManager: UndoManager = UndoManager()

    @ObservationIgnored
    private var usesDefaultUndoManager: Bool = false

    /// Returns `boundUndoManager` when explicitly bound, or activates and returns this
    /// document's owned default `UndoManager`.
    public var activeUndoManager: UndoManager {
        if let bound = boundUndoManager {
            return bound
        }
        if !usesDefaultUndoManager {
            usesDefaultUndoManager = true
            lastSyncedUndoState = nil
            syncUndoManager(force: true)
        }
        return defaultUndoManager
    }

    private var effectiveUndoManager: UndoManager? {
        boundUndoManager ?? (usesDefaultUndoManager ? defaultUndoManager : nil)
    }

    private enum TypingUndoKind {
        case insert
        case delete
    }

    private final class UndoManagerTargetProxy: NSObject {}

    @ObservationIgnored
    private let undoManagerProxy = UndoManagerTargetProxy()
    @ObservationIgnored
    private var isSyncingUndoManager: Bool = false
    @ObservationIgnored
    public private(set) var undoGroupDepth: Int = 0
    @ObservationIgnored
    public private(set) var redoGroupDepth: Int = 0
    @ObservationIgnored
    private var pendingUndoManagerOperations: Int = 0
    private struct SyncedUndoManagerState: Equatable {
        var canUndo: Bool
        var canRedo: Bool
        var undoDepth: Int
        var redoDepth: Int
    }
    @ObservationIgnored
    private var lastSyncedUndoState: SyncedUndoManagerState?
    @ObservationIgnored
    private var hasOpenTypingUndoGroup: Bool = false
    @ObservationIgnored
    private var lastTypingKind: TypingUndoKind?
    @ObservationIgnored
    private var lastTypingTextId: ArcaId?
    @ObservationIgnored
    private var lastTypingCaretScalar: UInt64?
    @ObservationIgnored
    nonisolated(unsafe) private var undoGroupDebounceTask: Task<Void, Never>?

    @ObservationIgnored
    private var selectionAnchorPair: ArcaSelectionAnchorPair?
    @ObservationIgnored
    private var imeReplacementAnchorPair: ArcaSelectionAnchorPair?
    @ObservationIgnored
    private var selectionScalarRangesByTextId: [ArcaId: ArcaScalarRange] = [:]
    @ObservationIgnored
    private var selectionAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair] = [:]
    @ObservationIgnored
    private var imeStatesByTextId: [ArcaId: ArcaIMECompositionState] = [:]
    @ObservationIgnored
    private var imeReplacementAnchorPairsByTextId: [ArcaId: ArcaSelectionAnchorPair] = [:]
    @ObservationIgnored
    private var typingMarksByTextId: [ArcaId: [String: ArcaMarkValue]] = [:]
    @ObservationIgnored
    private var pendingClearedTypingMarksByTextId: [ArcaId: Set<String>] = [:]
    @ObservationIgnored
    private var nextObserverId: UInt64 = 1
    @ObservationIgnored
    private var patchObservers: [UInt64: @MainActor (ArcaEditorPatchEvent) -> Void] = [:]
    @ObservationIgnored
    private var outboundObservers: [UInt64: @MainActor (Data, [ArcaPatch]) -> Void] = [:]
    @ObservationIgnored
    private var uiEditQueueTail: Task<Void, Never>?
    @MainActor
    private final class SerializedMutationGate {
        var signaled = false
        var continuation: CheckedContinuation<Void, Never>?

        func signal() {
            signaled = true
            if let continuation {
                self.continuation = nil
                continuation.resume()
            }
        }

        func wait() async {
            if signaled { return }
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                if signaled {
                    continuation.resume()
                } else {
                    self.continuation = continuation
                }
            }
        }
    }

    @ObservationIgnored
    private var isMutatingEngine: Bool = false
    @ObservationIgnored
    private var mutationWaiters: [() -> Void] = []

    deinit {
        undoGroupDebounceTask?.cancel()
    }

    // MARK: - Async Factory Initializers

    /// Opens an empty document over a new off-main-thread `ArcaDocumentActor`.
    public static func open(
        documentId: ArcaId,
        scopeId: ArcaId,
        actorId: ArcaId,
        primaryTextId: ArcaId,
        hashMode: ArcaHashMode = .eager,
        principalId: String? = nil
    ) async throws -> ArcaObservableDocument {
        let engine = try await ArcaDocumentActor(
            documentId: documentId,
            scopeId: scopeId,
            actorId: actorId
        )
        if hashMode != .eager {
            await engine.setHashMode(hashMode)
        }
        if let principalId {
            try await engine.setPrincipalId(principalId)
        }
        let bootstrap = try await engine.bootstrap(
            primaryTextId: primaryTextId,
            expectedDocumentId: documentId,
            expectedScopeId: scopeId
        )
        let doc = ArcaObservableDocument(engine: engine, actorId: actorId, bootstrap: bootstrap)
        doc.hashMode = hashMode
        return doc
    }

    /// Alias for `open(documentId:scopeId:actorId:primaryTextId:)`.
    public static func create(
        documentId: ArcaId,
        scopeId: ArcaId,
        actorId: ArcaId,
        primaryTextId: ArcaId
    ) async throws -> ArcaObservableDocument {
        try await open(
            documentId: documentId,
            scopeId: scopeId,
            actorId: actorId,
            primaryTextId: primaryTextId
        )
    }

    /// Creates a document whose primary text is a new root text (ADR-0022 decision 2.3, RT1).
    /// The creating change is queued in `outboundChanges` like any local change.
    public static func creatingRootText(
        documentId: ArcaId,
        scopeId: ArcaId,
        actorId: ArcaId,
        principalId: String? = nil
    ) async throws -> ArcaObservableDocument {
        let engine = try await ArcaDocumentActor(
            documentId: documentId,
            scopeId: scopeId,
            actorId: actorId
        )
        if let principalId {
            try await engine.setPrincipalId(principalId)
        }
        let (creation, bootstrap, delta) = try await engine.bootstrapCreatingRootText()
        let document = ArcaObservableDocument(engine: engine, actorId: actorId, bootstrap: bootstrap)
        try document.applyCommitBundle(
            ArcaEngineCommitBundle(outcome: creation, delta: delta),
            recordsUndo: false
        )
        try await document.closeUndoGroup()
        return document
    }

    /// Restores a document from a canonical `snapshot-blob` on `ArcaEngineExecutor`.
    public static func fromSnapshot(
        snapshotBytes: Data,
        actorId: ArcaId,
        primaryTextId: ArcaId,
        documentId: ArcaId = .zero,
        scopeId: ArcaId = .zero
    ) async throws -> ArcaObservableDocument {
        let engine = try await ArcaDocumentActor(
            snapshotBytes: snapshotBytes,
            actorId: actorId
        )
        let bootstrap = try await engine.bootstrap(
            primaryTextId: primaryTextId,
            expectedDocumentId: documentId,
            expectedScopeId: scopeId
        )
        return ArcaObservableDocument(engine: engine, actorId: actorId, bootstrap: bootstrap)
    }

    private init(
        engine: ArcaDocumentActor,
        actorId: ArcaId,
        bootstrap: ArcaEngineBootstrap
    ) {
        self.engine = engine
        self.documentId = bootstrap.documentId
        self.scopeId = bootstrap.scopeId
        self.actorId = actorId
        self.primaryTextId = bootstrap.primaryTextId

        var initialCommentIdsByText: [ArcaId: [ArcaId]] = [:]
        var initialCommentBodies: [ArcaId: String] = [:]
        for (commentId, view) in bootstrap.comments {
            initialCommentIdsByText[view.textId, default: []].append(commentId)
            if let first = view.messages.first {
                initialCommentBodies[commentId] = first.body
            }
        }
        for key in initialCommentIdsByText.keys {
            initialCommentIdsByText[key]?.sort { $0.hex < $1.hex }
        }

        var builtTexts: [ArcaId: ArcaTextProjection] = [:]
        var builtBuffers: [ArcaId: ArcaIncrementalTextBuffer] = [:]
        for (textId, textView) in bootstrap.texts {
            let proj = ArcaTextProjection(
                view: textView,
                commentIds: initialCommentIdsByText[textId] ?? []
            )
            builtTexts[textId] = proj
            builtBuffers[textId] = proj.textBuffer
        }
        if builtBuffers[bootstrap.primaryTextId] == nil {
            let emptyProj = ArcaTextProjection(id: bootstrap.primaryTextId)
            builtTexts[bootstrap.primaryTextId] = emptyProj
            builtBuffers[bootstrap.primaryTextId] = emptyProj.textBuffer
        }

        var builtBlocks: [ArcaId: ArcaBlockProjection] = [:]
        for (compId, compView) in bootstrap.components {
            let owned = ArcaBlockProjection.extractOwnedTexts(from: compView.fields)
            let primaryOwned = ArcaBlockProjection.primaryOwnedTextId(from: owned)
                .flatMap { builtTexts[$0] }
            builtBlocks[compId] = ArcaBlockProjection(view: compView, primaryText: primaryOwned)
        }

        self.blocks = builtBlocks
        self.texts = builtTexts
        self.textBuffers = builtBuffers
        self.stateHash = bootstrap.stateHash
        self.canUndo = bootstrap.canUndo
        self.canRedo = bootstrap.canRedo
        self.undoGroupDepth = bootstrap.canUndo ? 1 : 0
        self.redoGroupDepth = bootstrap.canRedo ? 1 : 0
        self.textBlockOrder = bootstrap.textBlockOrder
        self.rootChildren = bootstrap.rootChildren
        self.tableProjections = bootstrap.tableProjections
        self.chartProjections = bootstrap.chartProjections
        self.comments = bootstrap.comments
        self.commentRanges = bootstrap.commentRanges
        self.commentBodies = initialCommentBodies
        self.lastPatches = []
        self.patchSequence = 0
        self.outboundChanges = []
        self.localUndoStack = []
        self.selectionScalarRange = ArcaScalarRange(start: 0, end: 0)
        self.imeState = ArcaIMECompositionState()
        self.typingMarks = [:]
        self.selectionAnchorPair = bootstrap.selectionAnchorPair
    }

    // MARK: - Projection Lookups

    public func block(id: ArcaId) -> ArcaBlockProjection? {
        blocks[id]
    }

    public func text(id: ArcaId) -> ArcaTextProjection? {
        texts[id]
    }

    /// Untracked projection lookups used by per-block views and `ArcaDocumentDerivedStore`
    /// so accessing one block/text never registers whole-dictionary `@Observable` tracking
    /// on `document.blocks`, `document.texts`, or `document.rootChildren`.
    internal var untrackedRootChildren: [ArcaId] {
        _rootChildren
    }

    internal func untrackedBlockProjection(id: ArcaId) -> ArcaBlockProjection? {
        _blocks[id]
    }

    internal func untrackedTextProjection(id: ArcaId) -> ArcaTextProjection? {
        _texts[id]
    }

    internal func untrackedBlockSnapshot(id: ArcaId) -> ArcaBlockNodeSnapshot? {
        _blocks[id]?.untrackedSnapshot()
    }

    internal func untrackedTextSnapshot(id: ArcaId) -> ArcaTextNodeSnapshot? {
        if let projection = _texts[id] {
            return projection.untrackedSnapshot()
        }
        if let buffer = _textBuffers[id] {
            return ArcaTextNodeSnapshot(id: id, visibleText: buffer.string)
        }
        return nil
    }

    internal func untrackedSlotChildren(parent: ArcaId, slot: String) -> [ArcaId] {
        _blocks[parent]?.untrackedSlotChildren(slot) ?? []
    }

    public var primaryTextBuffer: ArcaIncrementalTextBuffer {
        textBuffer(for: primaryTextId)
    }

    public func textBuffer(for textId: ArcaId) -> ArcaIncrementalTextBuffer {
        textBuffers[textId] ?? ArcaIncrementalTextBuffer()
    }

    public var primaryVisibleText: String {
        visibleText(for: primaryTextId)
    }

    public func visibleText(for textId: ArcaId) -> String {
        if let proj = texts[textId] {
            return proj.visibleText
        }
        return textBuffers[textId]?.string ?? ""
    }

    public var visibleTexts: [ArcaId: String] {
        var result: [ArcaId: String] = [:]
        result.reserveCapacity(textBuffers.count)
        for (id, buffer) in textBuffers {
            result[id] = buffer.string
        }
        return result
    }

    public var selectionUtf16Range: ArcaUtf16Range {
        selectionUtf16Range(for: primaryTextId)
    }

    /// Reuse selection anchors captured in the same engine turn as the editor input.
    func shareSelection(for textId: ArcaId, with session: ArcaPresenceSession) {
        guard !imeState(for: textId).isComposing else { return }
        if let pair = selectionAnchorPairsByTextId[textId],
           let selection = try? ArcaPresenceSelection(
               textId: textId, startAnchor: pair.startAnchor, endAnchor: pair.endAnchor
           ) {
            session.setSelection(selection)
        } else {
            session.setSelection(
                textId: textId, scalarRange: selectionScalarRange(for: textId), visibleText: visibleText(for: textId)
            )
        }
    }

    public func selectionScalarRange(for textId: ArcaId) -> ArcaScalarRange {
        if textId == primaryTextId {
            return selectionScalarRange
        }
        return selectionScalarRangesByTextId[textId] ?? ArcaScalarRange(start: 0, end: 0)
    }

    public func selectionUtf16Range(for textId: ArcaId) -> ArcaUtf16Range {
        textBuffer(for: textId).scalarRangeToUtf16Range(selectionScalarRange(for: textId))
    }

    public func imeState(for textId: ArcaId) -> ArcaIMECompositionState {
        if textId == primaryTextId {
            return imeState
        }
        return imeStatesByTextId[textId] ?? ArcaIMECompositionState()
    }

    public func typingMarks(for textId: ArcaId) -> [String: ArcaMarkValue] {
        if textId == primaryTextId {
            return typingMarks
        }
        return typingMarksByTextId[textId] ?? [:]
    }

    public func pendingClearedTypingMarks(for textId: ArcaId) -> Set<String> {
        pendingClearedTypingMarksByTextId[textId] ?? []
    }

    private func setPendingClearedTypingMarks(_ keys: Set<String>, for textId: ArcaId) {
        if keys.isEmpty {
            pendingClearedTypingMarksByTextId.removeValue(forKey: textId)
        } else {
            pendingClearedTypingMarksByTextId[textId] = keys
        }
    }

    /// Computes active formatting marks at the current selection or collapsed caret for `textId`.
    public func activeMarksSnapshot(for textId: ArcaId) -> ArcaActiveMarksSnapshot {
        ArcaEditorCommands.activeMarks(
            in: untrackedTextSnapshot(id: textId),
            selectionScalar: selectionScalarRange(for: textId),
            typingMarks: typingMarks(for: textId),
            clearedTypingMarks: pendingClearedTypingMarks(for: textId)
        )
    }

    /// Synchronously updates local uncommitted IME state for `textId` without emitting CRDT ops.
    public func setLocalIMEMarkedText(
        textId: ArcaId,
        markedText: String,
        replacementScalarRange: ArcaScalarRange,
        selectedRangeWithinMarkedUtf16: ArcaUtf16Range?
    ) {
        if textId == primaryTextId {
            imeState.setMarkedText(
                markedText,
                replacementScalarRange: replacementScalarRange,
                selectedRangeWithinMarkedUtf16: selectedRangeWithinMarkedUtf16
            )
            imeStatesByTextId[textId] = imeState
        } else {
            var state = imeStatesByTextId[textId] ?? ArcaIMECompositionState()
            state.setMarkedText(
                markedText,
                replacementScalarRange: replacementScalarRange,
                selectedRangeWithinMarkedUtf16: selectedRangeWithinMarkedUtf16
            )
            imeStatesByTextId[textId] = state
        }
    }

    private func setSelectionScalarRange(_ range: ArcaScalarRange, for textId: ArcaId) {
        selectionScalarRangesByTextId[textId] = range
        if textId == primaryTextId {
            selectionScalarRange = range
        }
    }

    private func setSelectionAnchorPair(_ pair: ArcaSelectionAnchorPair?, for textId: ArcaId) {
        if let pair {
            selectionAnchorPairsByTextId[textId] = pair
        } else {
            selectionAnchorPairsByTextId.removeValue(forKey: textId)
        }
        if textId == primaryTextId {
            selectionAnchorPair = pair
        }
    }

    private func setIMEState(_ state: ArcaIMECompositionState, for textId: ArcaId) {
        if state.isComposing {
            imeStatesByTextId[textId] = state
        } else {
            imeStatesByTextId.removeValue(forKey: textId)
        }
        if textId == primaryTextId {
            imeState = state
        }
    }

    private func imeReplacementAnchor(for textId: ArcaId) -> ArcaSelectionAnchorPair? {
        if textId == primaryTextId {
            return imeReplacementAnchorPair
        }
        return imeReplacementAnchorPairsByTextId[textId]
    }

    private func setIMEReplacementAnchor(_ pair: ArcaSelectionAnchorPair?, for textId: ArcaId) {
        if let pair {
            imeReplacementAnchorPairsByTextId[textId] = pair
        } else {
            imeReplacementAnchorPairsByTextId.removeValue(forKey: textId)
        }
        if textId == primaryTextId {
            imeReplacementAnchorPair = pair
        }
    }

    private func setTypingMarks(_ marks: [String: ArcaMarkValue], for textId: ArcaId) {
        if marks.isEmpty {
            typingMarksByTextId.removeValue(forKey: textId)
        } else {
            typingMarksByTextId[textId] = marks
        }
        if textId == primaryTextId {
            typingMarks = marks
        }
    }

    // MARK: - Non-Blocking Serial UI Input Queue (SW4)

    /// Enqueues an ordered async edit onto `engine` from synchronous AppKit/UIKit responders
    /// without blocking `@MainActor` or invoking FFI on `Thread.isMainThread`.
    @discardableResult
    public func enqueueUIEdit(
        label: String = "uiEdit",
        onError: (@MainActor (Error) -> Void)? = nil,
        _ operation: @escaping @MainActor (ArcaObservableDocument) async throws -> Void
    ) -> Task<Void, Never> {
        let previous = uiEditQueueTail
        let nextTask = Task { @MainActor [weak self] in
            if let previous {
                await previous.value
            }
            guard let self else { return }
            do {
                try await operation(self)
            } catch {
                self.inputFailureCount += 1
                self.lastInputFailure = "\(label): \(error)"
                Self.logger.error(
                    "UI edit failure #\(self.inputFailureCount): \(label, privacy: .public): \(String(describing: error), privacy: .public)"
                )
                onError?(error)
            }
        }
        uiEditQueueTail = nextTask
        return nextTask
    }

    private func releaseSerializedMutationSlot() {
        if !mutationWaiters.isEmpty {
            let next = mutationWaiters.removeFirst()
            next()
        } else {
            isMutatingEngine = false
        }
    }

    /// Serializes ALL `@MainActor` engine-mutating turns (local edits, remote applies,
    /// snapshot replacement, undo-group closes, undo/redo, selection/IME updates) through one
    /// strict FIFO queue so `ArcaEngineDelta` applications never interleave or roll `stateHash`
    /// backwards (`B1`). Internal helpers called inside `body` must use `*Locked` methods and
    /// never re-enter `performSerializedMutation`.
    private func performSerializedMutation<T>(
        _ body: @MainActor () async throws -> T
    ) async throws -> T {
        if isMutatingEngine {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                mutationWaiters.append {
                    continuation.resume()
                }
            }
        }
        isMutatingEngine = true
        defer {
            releaseSerializedMutationSlot()
        }
        return try await body()
    }

    /// Synchronously claims a FIFO slot in `performSerializedMutation` on `@MainActor` before
    /// returning so no subsequent `async` local commit (e.g. `insertText` / `transactHostStep`)
    /// invoked immediately after synchronous `ArcaRelaySyncSession.disconnect()` can sneak ahead
    /// of the actor rotation.
    internal func enqueueSerializedRotateActorId(
        matchingCurrentActor: ArcaId?,
        to targetActor: ArcaId
    ) -> Task<Result<ArcaId?, Error>, Never> {
        let gate: SerializedMutationGate?
        if isMutatingEngine {
            let g = SerializedMutationGate()
            mutationWaiters.append {
                g.signal()
            }
            gate = g
        } else {
            isMutatingEngine = true
            gate = nil
        }

        return Task { @MainActor in
            if let gate {
                await gate.wait()
            }
            defer {
                self.releaseSerializedMutationSlot()
            }
            if let expected = matchingCurrentActor, self.actorId != expected {
                return .success(nil)
            }
            if self.actorId == targetActor {
                return .success(targetActor)
            }
            do {
                let installed = try await self.engine.rotateActorId(targetActor)
                self.actorId = installed
                return .success(installed)
            } catch {
                return .failure(error)
            }
        }
    }

    /// Conditionally rotates `actorId` inside the FIFO mutation queue, re-evaluating `condition`
    /// only once this operation reaches the head of the queue.
    internal func rotateActorIdIf(
        _ newActorId: ArcaId,
        condition: @escaping @MainActor () -> Bool
    ) async throws -> Bool {
        try await performSerializedMutation {
            guard condition() else {
                return false
            }
            let installed = try await engine.rotateActorId(newActorId)
            self.actorId = installed
            return true
        }
    }

    /// Waits for all queued synchronous UI edits and in-flight serialized mutations to finish.
    public func flushPendingUIEdits() async {
        while let tail = uiEditQueueTail {
            await tail.value
            if uiEditQueueTail == tail {
                uiEditQueueTail = nil
                break
            }
        }
        if isMutatingEngine {
            do {
                try await performSerializedMutation { () async throws -> Void in }
            } catch {}
        }
    }

    /// Alias for `flushPendingUIEdits()`.
    public func flushPendingEdits() async {
        await flushPendingUIEdits()
    }

    // MARK: - Lifecycle & Snapshot / Version Queries

    public func close() async throws {
        await flushPendingUIEdits()
        try await performSerializedMutation {
            try await engine.close()
        }
    }

    public func snapshot() async throws -> ArcaSnapshotOutcome {
        try await engine.snapshot()
    }

    /// Returns all effective component definition keys registered in this document scope.
    public func registryKeys() async throws -> [ArcaRegistryKey] {
        try await engine.registryKeys()
    }

    /// Reads `(actor_max, heads)` from the runtime's current canonical state for SPEC-007 `VersionSummary`.
    public func versionSummary() async throws -> (actorMax: [ArcaActorMaxEntry], heads: [ArcaStateHash]) {
        let summary = try await engine.versionSummary()
        return (actorMax: summary.actorMax, heads: summary.heads)
    }

    /// Loads or refreshes a table view projection and registers it for incremental `DerivedChanged` updates.
    @discardableResult
    public func loadTableProjection(viewId: ArcaId) async throws -> ArcaTableProjection {
        let projection = try await engine.tableProjection(viewId: viewId)
        tableProjections[viewId] = projection
        return projection
    }

    /// Loads or refreshes a chart view projection and registers it for incremental `DerivedChanged` updates.
    @discardableResult
    public func loadChartProjection(viewId: ArcaId) async throws -> ArcaChartProjection {
        let projection = try await engine.chartProjection(viewId: viewId)
        chartProjections[viewId] = projection
        return projection
    }

    nonisolated static func stateHashDivergedError(
        local: ArcaStateHash,
        server: ArcaStateHash,
        detail: String
    ) -> ArcaError {
        ArcaError.conformanceFailure(
            "StateHashDiverged: \(detail) (local=\(local.hex) server=\(server.hex))"
        )
    }

    nonisolated static func extractDivergedHashes(
        from message: String
    ) -> (local: ArcaStateHash, server: ArcaStateHash)? {
        guard let localRange = message.range(of: "local="),
              let serverRange = message.range(of: "server=") else {
            return nil
        }
        let localStart = localRange.upperBound
        let serverStart = serverRange.upperBound
        guard let localEnd = message.index(localStart, offsetBy: 64, limitedBy: message.endIndex),
              let serverEnd = message.index(serverStart, offsetBy: 64, limitedBy: message.endIndex) else {
            return nil
        }
        let localHex = String(message[localStart..<localEnd])
        let serverHex = String(message[serverStart..<serverEnd])
        do {
            return (try ArcaStateHash(hex: localHex), try ArcaStateHash(hex: serverHex))
        } catch {
            return nil
        }
    }

    /// Atomically replaces the underlying runtime handle inside `ArcaDocumentActor` from a
    /// canonical `snapshot-blob` plus optional tail changes and optional unacknowledged local
    /// changes, rebuilding all projections in place on `@MainActor`.
    @discardableResult
    public func replaceFromSnapshot(
        snapshotBytes: Data,
        tailChanges: [Data] = [],
        reapplyingLocalChanges: [Data] = [],
        expectedSnapshotStateHash: ArcaStateHash? = nil,
        expectedTailStateHash: ArcaStateHash? = nil,
        requireNonDestructive: Bool = false
    ) async throws -> (snapshotStateHash: ArcaStateHash, tailStateHash: ArcaStateHash, finalStateHash: ArcaStateHash) {
        try await performSerializedMutation {
            let bundle = try await engine.replaceFromSnapshot(
                snapshotBytes: snapshotBytes,
                actorId: actorId,
                expectedDocumentId: documentId,
                expectedScopeId: scopeId,
                currentPrimaryTextId: primaryTextId,
                currentStateHash: stateHash,
                tailChanges: tailChanges,
                reapplyingLocalChanges: reapplyingLocalChanges,
                expectedSnapshotStateHash: expectedSnapshotStateHash,
                expectedTailStateHash: expectedTailStateHash,
                requireNonDestructive: requireNonDestructive,
                existingTextIds: Set(textBuffers.keys),
                trackedTableIds: Set(tableProjections.keys),
                trackedChartIds: Set(chartProjections.keys),
                existingCommentBodies: commentBodies,
                selectionAnchorPair: selectionAnchorPair,
                currentSelectionScalarRange: selectionScalarRange
            )

            self.documentId = bundle.documentId
            self.scopeId = bundle.scopeId
            self.primaryTextId = bundle.primaryTextId
            localUndoStack.removeAll()
            cancelIMEComposition()
            imeStatesByTextId.removeAll()
            imeReplacementAnchorPairsByTextId.removeAll()
            selectionScalarRangesByTextId.removeAll()
            selectionAnchorPairsByTextId.removeAll()
            typingMarksByTextId.removeAll()
            if !reapplyingLocalChanges.isEmpty {
                requeueOutboundChanges(reapplyingLocalChanges)
            }

            // Compute per-text comment ID lists from restored comments.
            var commentIdsByText: [ArcaId: [ArcaId]] = [:]
            for (commentId, view) in bundle.comments {
                commentIdsByText[view.textId, default: []].append(commentId)
            }
            for key in commentIdsByText.keys {
                commentIdsByText[key]?.sort { $0.hex < $1.hex }
            }

            // Update existing ArcaTextProjection instances in place; insert new, remove vanished.
            let validTextIds = Set(bundle.texts.keys)
            for existingId in Array(texts.keys) where !validTextIds.contains(existingId) {
                texts.removeValue(forKey: existingId)
            }
            var nextBuffers: [ArcaId: ArcaIncrementalTextBuffer] = [:]
            for (textId, textView) in bundle.texts {
                let nextCIds = commentIdsByText[textId] ?? []
                if let existing = texts[textId] {
                    existing.apply(view: textView, commentIds: nextCIds)
                    nextBuffers[textId] = existing.textBuffer
                } else {
                    let created = ArcaTextProjection(view: textView, commentIds: nextCIds)
                    texts[textId] = created
                    nextBuffers[textId] = created.textBuffer
                }
            }
            self.textBuffers = nextBuffers

            // Update existing ArcaBlockProjection instances in place; insert new, remove vanished.
            let validCompIds = Set(bundle.components.keys)
            for existingId in Array(blocks.keys) where !validCompIds.contains(existingId) {
                blocks.removeValue(forKey: existingId)
            }
            for (compId, compView) in bundle.components {
                let owned = ArcaBlockProjection.extractOwnedTexts(from: compView.fields)
                let primaryOwned = ArcaBlockProjection.primaryOwnedTextId(from: owned)
                    .flatMap { texts[$0] }
                if let existing = blocks[compId] {
                    existing.apply(view: compView, primaryText: primaryOwned)
                } else {
                    blocks[compId] = ArcaBlockProjection(view: compView, primaryText: primaryOwned)
                }
            }

            self.textBlockOrder = bundle.textBlockOrder
            self.rootChildren = bundle.rootChildren
            self.tableProjections = bundle.tableProjections
            self.chartProjections = bundle.chartProjections
            self.comments = bundle.comments
            self.commentRanges = bundle.commentRanges
            self.commentBodies = bundle.commentBodies
            self.canUndo = bundle.canUndo
            self.canRedo = bundle.canRedo
            self.undoGroupDepth = bundle.canUndo ? 1 : 0
            self.redoGroupDepth = bundle.canRedo ? 1 : 0
            self.lastSyncedUndoState = nil
            self.selectionScalarRange = bundle.selectionScalarRange
            self.selectionAnchorPair = bundle.selectionAnchorPair
            cancelTypingUndoGroupTracking()
            syncUndoManager()

            projectionResyncCount += 1
            lastProjectionResyncReason = "snapshot catch-up resynchronization"
            stateHash = bundle.finalStateHash
            lastPatches = []
            patchSequence &+= 1

            if !patchObservers.isEmpty {
                let utf16Sel = primaryTextBuffer.scalarRangeToUtf16Range(selectionScalarRange)
                let event = ArcaEditorPatchEvent(
                    sequence: patchSequence,
                    isRemote: true,
                    patches: [],
                    stateHash: bundle.finalStateHash,
                    resolvedSelectionScalarRange: selectionScalarRange,
                    resolvedSelectionUtf16Range: utf16Sel,
                    projectionResynchronized: true
                )
                for observer in patchObservers.values {
                    observer(event)
                }
            }

            return (bundle.snapshotStateHash, bundle.tailStateHash, bundle.finalStateHash)
        }
    }

    // MARK: - Observers

    public var patchObserverCount: Int {
        patchObservers.count
    }

    @discardableResult
    public func addPatchObserver(_ observer: @escaping @MainActor (ArcaEditorPatchEvent) -> Void) -> UInt64 {
        let id = nextObserverId
        nextObserverId &+= 1
        patchObservers[id] = observer
        return id
    }

    public func removePatchObserver(_ id: UInt64) {
        patchObservers.removeValue(forKey: id)
    }

    @discardableResult
    public func addOutboundObserver(_ observer: @escaping @MainActor (Data) -> Void) -> UInt64 {
        addOutboundObserver { change, _ in observer(change) }
    }

    /// Registers an observer that also receives the patches of the commit that produced the change.
    /// The patches are empty for commits that are not direct edits, such as undo and redo.
    func addOutboundObserver(
        _ observer: @escaping @MainActor (Data, [ArcaPatch]) -> Void
    ) -> UInt64 {
        let id = nextObserverId
        nextObserverId &+= 1
        outboundObservers[id] = observer
        return id
    }

    public func removeOutboundObserver(_ id: UInt64) {
        outboundObservers.removeValue(forKey: id)
    }

    var outboundObserverCount: Int {
        outboundObservers.count
    }

    /// Registers a `@MainActor` observer invoked whenever `engine.openTransactionCount` drops to `0`
    /// (on both transaction commit and abort).
    @discardableResult
    public func addTransactionDrainObserver(_ observer: @escaping @MainActor () -> Void) -> UInt64 {
        engine.addTransactionDrainObserver {
            Task { @MainActor in
                observer()
            }
        }
    }

    /// Unregisters a previously registered transaction-drain observer.
    public nonisolated func removeTransactionDrainObserver(_ id: UInt64) {
        engine.removeTransactionDrainObserver(id)
    }

    // MARK: - Selection & Grapheme Navigation

    public func updateSelection(scalarRange: ArcaScalarRange) async throws {
        try await updateSelection(textId: primaryTextId, scalarRange: scalarRange)
    }

    public func updateSelection(textId: ArcaId, scalarRange: ArcaScalarRange) async throws {
        try await performSerializedMutation {
            try await updateSelectionLocked(textId: textId, scalarRange: scalarRange)
        }
    }

    private func updateSelectionLocked(textId: ArcaId, scalarRange: ArcaScalarRange) async throws {
        let buffer = textBuffer(for: textId)
        let snappedStart = buffer.nearestGraphemeBoundaryScalarIndex(scalarRange.start)
        let snappedEnd = buffer.nearestGraphemeBoundaryScalarIndex(max(scalarRange.start, scalarRange.end))
        let snappedRange = ArcaScalarRange(start: snappedStart, end: max(snappedStart, snappedEnd))
        if hasOpenTypingUndoGroup {
            let expectedCaret = lastTypingCaretScalar
            let isAdjacentSameCaret = (snappedRange.start == snappedRange.end)
                && (expectedCaret == snappedRange.start)
                && (lastTypingTextId == textId)
            if !isAdjacentSameCaret {
                try await closeUndoGroupLocked()
            }
        }
        let previousRange = selectionScalarRange(for: textId)
        if previousRange != snappedRange {
            setPendingClearedTypingMarks([], for: textId)
        }
        setSelectionScalarRange(snappedRange, for: textId)
        let anchor = await engine.captureSelectionAnchors(
            textId: textId,
            scalarRange: snappedRange
        )
        setSelectionAnchorPair(anchor, for: textId)
    }

    public func updateSelection(utf16Range: ArcaUtf16Range) async throws {
        try await updateSelection(textId: primaryTextId, utf16Range: utf16Range)
    }

    public func updateSelection(textId: ArcaId, utf16Range: ArcaUtf16Range) async throws {
        try await performSerializedMutation {
            let scalarRange = textBuffer(for: textId).utf16RangeToScalarRange(utf16Range)
            try await updateSelectionLocked(textId: textId, scalarRange: scalarRange)
        }
    }

    public func moveCaretBackwardByGrapheme() async throws {
        try await moveCaretBackwardByGrapheme(textId: primaryTextId)
    }

    public func moveCaretBackwardByGrapheme(textId: ArcaId) async throws {
        try await performSerializedMutation {
            let current = selectionScalarRange(for: textId)
            let currentStart = current.start
            if current.end > currentStart {
                try await updateSelectionLocked(textId: textId, scalarRange: ArcaScalarRange(start: currentStart, end: currentStart))
                return
            }
            let prev = textBuffer(for: textId).previousGraphemeScalarIndex(from: currentStart)
            try await updateSelectionLocked(textId: textId, scalarRange: ArcaScalarRange(start: prev, end: prev))
        }
    }

    public func moveCaretForwardByGrapheme() async throws {
        try await moveCaretForwardByGrapheme(textId: primaryTextId)
    }

    public func moveCaretForwardByGrapheme(textId: ArcaId) async throws {
        try await performSerializedMutation {
            let current = selectionScalarRange(for: textId)
            let currentEnd = current.end
            if currentEnd > current.start {
                try await updateSelectionLocked(textId: textId, scalarRange: ArcaScalarRange(start: currentEnd, end: currentEnd))
                return
            }
            let next = textBuffer(for: textId).nextGraphemeScalarIndex(from: currentEnd)
            try await updateSelectionLocked(textId: textId, scalarRange: ArcaScalarRange(start: next, end: next))
        }
    }

    // MARK: - Interactive Editor Input & IME Composition

    /// Starts or updates active platform IME marked-text composition locally without
    /// emitting durable CRDT operations (`specs/005-text-engine.md` §12).
    public func beginOrUpdateIMEComposition(
        markedText: String,
        replacementScalarRange: ArcaScalarRange? = nil,
        selectedRangeWithinMarkedUtf16: ArcaUtf16Range? = nil
    ) async throws {
        try await beginOrUpdateIMEComposition(
            textId: primaryTextId,
            markedText: markedText,
            replacementScalarRange: replacementScalarRange,
            selectedRangeWithinMarkedUtf16: selectedRangeWithinMarkedUtf16
        )
    }

    public func beginOrUpdateIMEComposition(
        textId: ArcaId,
        markedText: String,
        replacementScalarRange: ArcaScalarRange? = nil,
        selectedRangeWithinMarkedUtf16: ArcaUtf16Range? = nil
    ) async throws {
        try await performSerializedMutation {
            var currentIME = imeState(for: textId)
            let targetRange: ArcaScalarRange
            if let explicit = replacementScalarRange {
                targetRange = explicit
            } else if currentIME.isComposing, let existing = currentIME.replacementScalarRange {
                if let anchorPair = imeReplacementAnchor(for: textId),
                   let resolved = await engine.resolveSelectionAnchors(anchorPair) {
                    targetRange = resolved
                } else {
                    targetRange = existing
                }
            } else {
                targetRange = selectionScalarRange(for: textId)
            }

            let shouldCapture = !currentIME.isComposing || replacementScalarRange != nil
            currentIME.setMarkedText(
                markedText,
                replacementScalarRange: targetRange,
                selectedRangeWithinMarkedUtf16: selectedRangeWithinMarkedUtf16
            )
            setIMEState(currentIME, for: textId)
            if shouldCapture {
                let captured = await engine.captureSelectionAnchors(
                    textId: textId,
                    scalarRange: targetRange
                )
                setIMEReplacementAnchor(captured, for: textId)
            }
        }
    }

    public func cancelIMEComposition() {
        cancelIMEComposition(textId: primaryTextId)
    }

    public func cancelIMEComposition(textId: ArcaId) {
        var currentIME = imeState(for: textId)
        currentIME.cancelComposition()
        setIMEState(currentIME, for: textId)
        setIMEReplacementAnchor(nil, for: textId)
    }

    /// Commits the active IME composition as a single atomic transaction.
    @discardableResult
    public func commitIMEComposition(committedText: String? = nil) async throws -> ArcaCommitOutcome? {
        try await commitIMEComposition(textId: primaryTextId, committedText: committedText)
    }

    @discardableResult
    public func commitIMEComposition(
        textId: ArcaId,
        committedText: String? = nil
    ) async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            try await commitIMECompositionLocked(textId: textId, committedText: committedText)
        }
    }

    private func commitIMECompositionLocked(
        textId: ArcaId,
        committedText: String? = nil
    ) async throws -> ArcaCommitOutcome? {
        var currentIME = imeState(for: textId)
        guard currentIME.isComposing || (committedText != nil && !(committedText?.isEmpty ?? true)) else {
            cancelIMEComposition(textId: textId)
            return nil
        }
        let resolvedRange: ArcaScalarRange?
        if let anchorPair = imeReplacementAnchor(for: textId) {
            resolvedRange = await engine.resolveSelectionAnchors(anchorPair)
        } else {
            resolvedRange = currentIME.replacementScalarRange
        }
        if let resolvedRange {
            currentIME.setMarkedText(
                currentIME.markedText,
                replacementScalarRange: resolvedRange,
                selectedRangeWithinMarkedUtf16: currentIME.selectedRangeWithinMarkedUtf16
            )
        }
        let currentSelection = selectionScalarRange(for: textId)
        let insertStart = (resolvedRange ?? currentSelection).start
        let finalText = committedText ?? currentIME.markedText
        var commands = currentIME.commitComposition(
            textId: textId,
            committedText: finalText,
            defaultInsertionScalarIndex: currentSelection.start
        )
        setIMEState(currentIME, for: textId)
        setIMEReplacementAnchor(nil, for: textId)
        guard !commands.isEmpty else {
            return nil
        }

        let activeTypingMarks = typingMarks(for: textId)
        let clearedTypingMarks = pendingClearedTypingMarks(for: textId)
        let insertedScalars = UInt64(finalText.unicodeScalars.count)
        if insertedScalars > 0 {
            for key in activeTypingMarks.keys.sorted() {
                if let val = activeTypingMarks[key] {
                    let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
                    commands.append(
                        .setMark(
                            textId: textId,
                            startScalar: insertStart,
                            endScalar: insertStart + insertedScalars,
                            key: canonicalKey,
                            value: ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: val),
                            boundary: ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                        )
                    )
                }
            }
            for key in clearedTypingMarks.sorted() {
                let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
                commands.append(
                    .clearMark(
                        textId: textId,
                        startScalar: insertStart,
                        endScalar: insertStart + insertedScalars,
                        key: canonicalKey,
                        boundary: ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                    )
                )
            }
        }

        let newCaret = insertStart + insertedScalars
        let isPureInsert = (resolvedRange?.end ?? insertStart) == insertStart
            && activeTypingMarks.isEmpty
            && clearedTypingMarks.isEmpty
        let shouldCloseBefore = isPureInsert
            ? needsTypingGroupCloseBefore(kind: .insert, textId: textId, atScalar: insertStart)
            : hasOpenTypingUndoGroup
        let shouldCloseAfter = !isPureInsert
        let openedNewGroup = !hasOpenTypingUndoGroup || shouldCloseBefore

        let bundle = try await engine.commitTransact(
            undoable: true,
            commands: commands,
            desiredSelectionAfterCommit: ArcaScalarRange(start: newCaret, end: newCaret),
            desiredSelectionTextId: textId,
            closeUndoGroupBefore: shouldCloseBefore,
            closeUndoGroupAfter: shouldCloseAfter,
            context: makeSyncContext()
        )
        recordLocalUndoableCommit(openedNewGroup: openedNewGroup, delta: bundle.delta)
        try applyCommitBundle(bundle, recordsUndo: Self.isInsertionOnly(commands))
        if shouldCloseAfter {
            cancelTypingUndoGroupTracking()
        } else {
            recordTypingUndoCommit(kind: .insert, textId: textId, resultingCaretScalar: newCaret)
        }
        return bundle.outcome
    }

    /// Inserts text at the current `selectionScalarRange` (replacing any non-empty selection
    /// and applying any active SPEC-005 §13.3 `typingMarks` in the same transaction) in ONE
    /// off-main-thread actor turn.
    @discardableResult
    public func insertTextAtSelection(_ text: String) async throws -> ArcaCommitOutcome {
        try await insertTextAtSelection(textId: primaryTextId, text)
    }

    @discardableResult
    public func insertTextAtSelection(
        textId: ArcaId,
        _ text: String
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            if imeState(for: textId).isComposing {
                if let outcome = try await commitIMECompositionLocked(textId: textId, committedText: text) {
                    return outcome
                }
            }
            let range = selectionScalarRange(for: textId)
            let activeTypingMarks = typingMarks(for: textId)
            let clearedTypingMarks = pendingClearedTypingMarks(for: textId)
            let insertedScalars = UInt64(text.unicodeScalars.count)
            let newCaret = range.start + insertedScalars
            let desiredSelection = ArcaScalarRange(start: newCaret, end: newCaret)

            if range.start == range.end && activeTypingMarks.isEmpty && clearedTypingMarks.isEmpty {
                let closeBefore = needsTypingGroupCloseBefore(
                    kind: .insert,
                    textId: textId,
                    atScalar: range.start
                )
                let openedNewGroup = !hasOpenTypingUndoGroup || closeBefore
                let bundle = try await engine.commitInsertText(
                    textId: textId,
                    scalarIndex: range.start,
                    text: text,
                    desiredSelectionAfterCommit: desiredSelection,
                    closeUndoGroupBefore: closeBefore,
                    closeUndoGroupAfter: false,
                    context: makeSyncContext()
                )
                if !text.isEmpty {
                    recordLocalUndoableCommit(openedNewGroup: openedNewGroup, delta: bundle.delta)
                }
                try applyCommitBundle(bundle, recordsUndo: !text.isEmpty)
                if !text.isEmpty {
                    recordTypingUndoCommit(kind: .insert, textId: textId, resultingCaretScalar: newCaret)
                }
                return bundle.outcome
            } else {
                let isDeleteOrReplacement = text.isEmpty || range.end > range.start
                let closeBefore = hasOpenTypingUndoGroup
                let closeAfter = isDeleteOrReplacement
                let openedNewGroup = !hasOpenTypingUndoGroup || closeBefore
                var cmds: [ArcaCommandSpec] = []
                if range.end > range.start {
                    cmds.append(
                        .deleteText(
                            textId: textId,
                            startScalar: range.start,
                            endScalar: range.end
                        )
                    )
                }
                if !text.isEmpty {
                    cmds.append(
                        .insertText(
                            textId: textId,
                            scalarIndex: range.start,
                            text: text
                        )
                    )
                    for key in activeTypingMarks.keys.sorted() {
                        if let val = activeTypingMarks[key] {
                            let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
                            cmds.append(
                                .setMark(
                                    textId: textId,
                                    startScalar: range.start,
                                    endScalar: range.start + insertedScalars,
                                    key: canonicalKey,
                                    value: ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: val),
                                    boundary: ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                                )
                            )
                        }
                    }
                    for key in clearedTypingMarks.sorted() {
                        let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
                        cmds.append(
                            .clearMark(
                                textId: textId,
                                startScalar: range.start,
                                endScalar: range.start + insertedScalars,
                                key: canonicalKey,
                                boundary: ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                            )
                        )
                    }
                }
                let bundle = try await engine.commitTransact(
                    undoable: true,
                    commands: cmds,
                    desiredSelectionAfterCommit: desiredSelection,
                    desiredSelectionTextId: textId,
                    closeUndoGroupBefore: closeBefore,
                    closeUndoGroupAfter: closeAfter,
                    context: makeSyncContext()
                )
                recordLocalUndoableCommit(openedNewGroup: openedNewGroup, delta: bundle.delta)
                try applyCommitBundle(bundle, recordsUndo: Self.isInsertionOnly(cmds))
                if closeAfter {
                    cancelTypingUndoGroupTracking()
                } else {
                    recordTypingUndoCommit(kind: .insert, textId: textId, resultingCaretScalar: newCaret)
                }
                return bundle.outcome
            }
        }
    }

    @discardableResult
    public func deleteBackwardByGrapheme() async throws -> ArcaCommitOutcome? {
        try await deleteBackwardByGrapheme(textId: primaryTextId)
    }

    @discardableResult
    public func deleteBackwardByGrapheme(textId: ArcaId) async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            if imeState(for: textId).isComposing {
                cancelIMEComposition(textId: textId)
                return nil
            }
            let range = selectionScalarRange(for: textId)
            if range.end > range.start {
                let closeBefore = hasOpenTypingUndoGroup
                let bundle = try await engine.commitDeleteText(
                    textId: textId,
                    startScalar: range.start,
                    endScalar: range.end,
                    desiredSelectionAfterCommit: ArcaScalarRange(start: range.start, end: range.start),
                    closeUndoGroupBefore: closeBefore,
                    closeUndoGroupAfter: true,
                    context: makeSyncContext()
                )
                recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
                try applyCommitBundle(bundle, recordsUndo: false)
                cancelTypingUndoGroupTracking()
                return bundle.outcome
            }
            guard range.start > 0 else { return nil }
            let prev = textBuffer(for: textId).previousGraphemeScalarIndex(from: range.start)
            guard prev < range.start else { return nil }
            let closeBefore = needsTypingGroupCloseBefore(
                kind: .delete,
                textId: textId,
                atScalar: range.start
            )
            let openedNewGroup = !hasOpenTypingUndoGroup || closeBefore
            let bundle = try await engine.commitDeleteText(
                textId: textId,
                startScalar: prev,
                endScalar: range.start,
                desiredSelectionAfterCommit: ArcaScalarRange(start: prev, end: prev),
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: false,
                context: makeSyncContext()
            )
            recordLocalUndoableCommit(openedNewGroup: openedNewGroup, delta: bundle.delta)
            try applyCommitBundle(bundle, recordsUndo: false)
            recordTypingUndoCommit(kind: .delete, textId: textId, resultingCaretScalar: prev)
            return bundle.outcome
        }
    }

    @discardableResult
    public func deleteForwardByGrapheme() async throws -> ArcaCommitOutcome? {
        try await deleteForwardByGrapheme(textId: primaryTextId)
    }

    @discardableResult
    public func deleteForwardByGrapheme(textId: ArcaId) async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            if imeState(for: textId).isComposing {
                cancelIMEComposition(textId: textId)
                return nil
            }
            let range = selectionScalarRange(for: textId)
            if range.end > range.start {
                let closeBefore = hasOpenTypingUndoGroup
                let bundle = try await engine.commitDeleteText(
                    textId: textId,
                    startScalar: range.start,
                    endScalar: range.end,
                    desiredSelectionAfterCommit: ArcaScalarRange(start: range.start, end: range.start),
                    closeUndoGroupBefore: closeBefore,
                    closeUndoGroupAfter: true,
                    context: makeSyncContext()
                )
                recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
                try applyCommitBundle(bundle, recordsUndo: false)
                cancelTypingUndoGroupTracking()
                return bundle.outcome
            }
            let buffer = textBuffer(for: textId)
            let total = UInt64(buffer.totalScalarCount)
            guard range.start < total else { return nil }
            let next = buffer.nextGraphemeScalarIndex(from: range.start)
            guard next > range.start else { return nil }
            let closeBefore = needsTypingGroupCloseBefore(
                kind: .delete,
                textId: textId,
                atScalar: range.start
            )
            let openedNewGroup = !hasOpenTypingUndoGroup || closeBefore
            let bundle = try await engine.commitDeleteText(
                textId: textId,
                startScalar: range.start,
                endScalar: next,
                desiredSelectionAfterCommit: ArcaScalarRange(start: range.start, end: range.start),
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: false,
                context: makeSyncContext()
            )
            recordLocalUndoableCommit(openedNewGroup: openedNewGroup, delta: bundle.delta)
            try applyCommitBundle(bundle, recordsUndo: false)
            recordTypingUndoCommit(kind: .delete, textId: textId, resultingCaretScalar: range.start)
            return bundle.outcome
        }
    }

    // MARK: - Formatting & Comments

    @discardableResult
    public func setMark(
        textId: ArcaId? = nil,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            try await setMarkLocked(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                key: key,
                value: value,
                boundary: boundary
            )
        }
    }

    private func setMarkLocked(
        textId: ArcaId?,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundary: ArcaMarkBoundaryMode
    ) async throws -> ArcaCommitOutcome {
        let closeBefore = hasOpenTypingUndoGroup
        let targetId = textId ?? primaryTextId
        let bundle = try await engine.commitSetMark(
            textId: targetId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            value: value,
            boundary: boundary,
            closeUndoGroupBefore: closeBefore,
            closeUndoGroupAfter: true,
            context: makeSyncContext()
        )
        recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
        try applyCommitBundle(bundle, recordsUndo: false)
        cancelTypingUndoGroupTracking()
        return bundle.outcome
    }

    @discardableResult
    public func clearMark(
        textId: ArcaId? = nil,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            try await clearMarkLocked(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                key: key,
                boundary: boundary
            )
        }
    }

    private func clearMarkLocked(
        textId: ArcaId?,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundary: ArcaMarkBoundaryMode
    ) async throws -> ArcaCommitOutcome {
        let closeBefore = hasOpenTypingUndoGroup
        let targetId = textId ?? primaryTextId
        let bundle = try await engine.commitClearMark(
            textId: targetId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            boundary: boundary,
            closeUndoGroupBefore: closeBefore,
            closeUndoGroupAfter: true,
            context: makeSyncContext()
        )
        recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
        try applyCommitBundle(bundle, recordsUndo: false)
        cancelTypingUndoGroupTracking()
        return bundle.outcome
    }

    /// Applies a mark over a non-empty selection or updates local `typingMarks` at a
    /// collapsed caret per SPEC-005 §13.3.
    @discardableResult
    public func toggleMarkAtSelection(
        key: String,
        value: ArcaMarkValue = .bool(true),
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome? {
        try await toggleMarkAtSelection(
            textId: primaryTextId,
            key: key,
            value: value,
            boundary: boundary
        )
    }

    @discardableResult
    public func toggleMarkAtSelection(
        textId: ArcaId,
        key: String,
        value: ArcaMarkValue = .bool(true),
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            let range = selectionScalarRange(for: textId)
            let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
            let normalizedValue = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
            if range.start == range.end {
                if hasOpenTypingUndoGroup {
                    try await closeUndoGroupLocked()
                }
                var marks = typingMarks(for: textId)
                var cleared = pendingClearedTypingMarks(for: textId)
                let underlyingActive = ArcaEditorCommands.activeMarks(
                    in: untrackedTextSnapshot(id: textId),
                    selectionScalar: range
                ).isActive(canonicalKey)
                let currentlyActive: Bool
                if marks[canonicalKey] != nil || marks[key] != nil {
                    currentlyActive = true
                } else if cleared.contains(canonicalKey) {
                    currentlyActive = false
                } else {
                    currentlyActive = underlyingActive
                }

                if currentlyActive {
                    marks.removeValue(forKey: canonicalKey)
                    marks.removeValue(forKey: key)
                    if underlyingActive {
                        cleared.insert(canonicalKey)
                    }
                } else {
                    cleared.remove(canonicalKey)
                    marks[canonicalKey] = normalizedValue
                }
                setTypingMarks(marks, for: textId)
                setPendingClearedTypingMarks(cleared, for: textId)
                return nil
            }
            let existingMarks = untrackedTextSnapshot(id: textId)?.marks ?? []
            if ArcaEditorCommands.isMarkActiveAcrossRange(
                existingMarks,
                startScalar: range.start,
                endScalar: range.end,
                key: canonicalKey
            ) {
                return try await clearMarkLocked(
                    textId: textId,
                    startScalar: range.start,
                    endScalar: range.end,
                    key: canonicalKey,
                    boundary: boundary
                )
            }
            return try await setMarkLocked(
                textId: textId,
                startScalar: range.start,
                endScalar: range.end,
                key: canonicalKey,
                value: normalizedValue,
                boundary: boundary
            )
        }
    }

    @discardableResult
    public func setMarkAtSelection(
        key: String,
        value: ArcaMarkValue = .bool(true),
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome? {
        try await setMarkAtSelection(textId: primaryTextId, key: key, value: value, boundary: boundary)
    }

    @discardableResult
    public func setMarkAtSelection(
        textId: ArcaId,
        key: String,
        value: ArcaMarkValue = .bool(true),
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            let range = selectionScalarRange(for: textId)
            let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
            let normalizedValue = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
            if range.start == range.end {
                if hasOpenTypingUndoGroup {
                    try await closeUndoGroupLocked()
                }
                var marks = typingMarks(for: textId)
                var cleared = pendingClearedTypingMarks(for: textId)
                cleared.remove(canonicalKey)
                marks[canonicalKey] = normalizedValue
                setTypingMarks(marks, for: textId)
                setPendingClearedTypingMarks(cleared, for: textId)
                return nil
            }
            return try await setMarkLocked(
                textId: textId,
                startScalar: range.start,
                endScalar: range.end,
                key: canonicalKey,
                value: normalizedValue,
                boundary: boundary
            )
        }
    }

    @discardableResult
    public func clearMarkAtSelection(
        key: String,
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome? {
        try await clearMarkAtSelection(textId: primaryTextId, key: key, boundary: boundary)
    }

    @discardableResult
    public func clearMarkAtSelection(
        textId: ArcaId,
        key: String,
        boundary: ArcaMarkBoundaryMode = .expanding
    ) async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            let range = selectionScalarRange(for: textId)
            let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
            if range.start == range.end {
                if hasOpenTypingUndoGroup {
                    try await closeUndoGroupLocked()
                }
                var marks = typingMarks(for: textId)
                var cleared = pendingClearedTypingMarks(for: textId)
                marks.removeValue(forKey: canonicalKey)
                marks.removeValue(forKey: key)
                let underlyingActive = ArcaEditorCommands.activeMarks(
                    in: untrackedTextSnapshot(id: textId),
                    selectionScalar: range
                ).isActive(canonicalKey)
                if underlyingActive {
                    cleared.insert(canonicalKey)
                }
                setTypingMarks(marks, for: textId)
                setPendingClearedTypingMarks(cleared, for: textId)
                return nil
            }
            return try await clearMarkLocked(
                textId: textId,
                startScalar: range.start,
                endScalar: range.end,
                key: canonicalKey,
                boundary: boundary
            )
        }
    }

    @discardableResult
    public func addCommentOnSelection(
        body: String,
        author: String
    ) async throws -> ArcaCommitOutcome {
        try await addCommentOnSelection(textId: primaryTextId, body: body, author: author)
    }

    @discardableResult
    public func addCommentOnSelection(
        textId: ArcaId,
        body: String,
        author: String
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let range = selectionScalarRange(for: textId)
            let quoted = textBuffer(for: textId).substring(scalarRange: range)
            let bundle = try await engine.commitCreateTextComment(
                textId: textId,
                startScalar: range.start,
                endScalar: range.end,
                body: body,
                createdBy: author,
                quotedContext: quoted,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: true,
                context: makeSyncContext()
            )
            if let thread = bundle.outcome.created.first(where: { $0.kind == .comment }) {
                commentBodies[thread.id] = body
            }
            recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            try applyCommitBundle(bundle, recordsUndo: false)
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func appendComment(
        commentId: ArcaId,
        body: String,
        author: String
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let bundle = try await engine.commitAppendComment(
                commentId: commentId,
                body: body,
                author: author,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: true,
                context: makeSyncContext()
            )
            recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            try applyCommitBundle(bundle, recordsUndo: false)
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func setCommentStatus(
        commentId: ArcaId,
        status: ArcaCommentStatus
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let bundle = try await engine.commitSetCommentStatus(
                commentId: commentId,
                status: status,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: true,
                context: makeSyncContext()
            )
            recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            try applyCommitBundle(bundle, recordsUndo: false)
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func resolveComment(commentId: ArcaId) async throws -> ArcaCommitOutcome {
        try await setCommentStatus(commentId: commentId, status: .resolved)
    }

    @discardableResult
    public func reopenComment(commentId: ArcaId) async throws -> ArcaCommitOutcome {
        try await setCommentStatus(commentId: commentId, status: .open)
    }

    // MARK: - UndoManager Integration & Undo / Redo (SW6)

    /// Binds a `Foundation.UndoManager` to this document so system Cmd+Z / Cmd+Shift+Z and
    /// programmatic `undoManager.undo()` / `redo()` execute against the CRDT runtime undo stack.
    public func bindUndoManager(_ undoManager: UndoManager?) {
        if let previous = boundUndoManager, previous !== undoManager {
            previous.removeAllActions(withTarget: undoManagerProxy)
        }
        if undoManager != nil && usesDefaultUndoManager && undoManager !== defaultUndoManager {
            defaultUndoManager.removeAllActions(withTarget: undoManagerProxy)
            usesDefaultUndoManager = false
        }
        undoGroupDebounceTask?.cancel()
        undoGroupDebounceTask = nil
        boundUndoManager = undoManager
        lastSyncedUndoState = nil
        syncUndoManager(force: true)
    }

    /// Triggers `activeUndoManager.undo()` (or `boundUndoManager`) and awaits completion of the queued engine turn.
    public func performUndoWithManager() async {
        guard let undoManager = effectiveUndoManager else { return }
        undoManager.undo()
        await flushPendingUIEdits()
    }

    /// Triggers `activeUndoManager.redo()` (or `boundUndoManager`) and awaits completion of the queued engine turn.
    public func performRedoWithManager() async {
        guard let undoManager = effectiveUndoManager else { return }
        undoManager.redo()
        await flushPendingUIEdits()
    }

    @discardableResult
    public func undo() async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            cancelTypingUndoGroupTracking()
            guard let bundle = try await engine.commitUndo(context: makeSyncContext()) else {
                reconcileUndoDepths(canUndo: false, canRedo: canRedo)
                syncUndoManager()
                return nil
            }
            undoGroupDepth = max(0, undoGroupDepth - 1)
            redoGroupDepth += 1
            reconcileUndoDepths(canUndo: bundle.delta.canUndo, canRedo: bundle.delta.canRedo)
            outboundChanges.append(bundle.outcome.outboundChangeBytes)
            try applyDelta(bundle.delta, isRemote: false)
            notifyOutboundObservers(bundle.outcome.outboundChangeBytes)
            return bundle.outcome
        }
    }

    @discardableResult
    public func redo() async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            cancelTypingUndoGroupTracking()
            guard let bundle = try await engine.commitRedo(context: makeSyncContext()) else {
                reconcileUndoDepths(canUndo: canUndo, canRedo: false)
                syncUndoManager()
                return nil
            }
            redoGroupDepth = max(0, redoGroupDepth - 1)
            undoGroupDepth += 1
            reconcileUndoDepths(canUndo: bundle.delta.canUndo, canRedo: bundle.delta.canRedo)
            outboundChanges.append(bundle.outcome.outboundChangeBytes)
            try applyDelta(bundle.delta, isRemote: false)
            notifyOutboundObservers(bundle.outcome.outboundChangeBytes)
            return bundle.outcome
        }
    }

    public func closeUndoGroup() async throws {
        try await performSerializedMutation {
            try await closeUndoGroupLocked()
        }
    }

    private func closeUndoGroupLocked() async throws {
        cancelTypingUndoGroupTracking()
        let flags = try await engine.commitCloseUndoGroup()
        canUndo = flags.canUndo
        canRedo = flags.canRedo
        reconcileUndoDepths(canUndo: flags.canUndo, canRedo: flags.canRedo)
        syncUndoManager()
    }

    private func reconcileUndoDepths(canUndo nextCanUndo: Bool, canRedo nextCanRedo: Bool) {
        if !nextCanUndo {
            undoGroupDepth = 0
        } else if undoGroupDepth == 0 {
            undoGroupDepth = 1
        }
        if !nextCanRedo {
            redoGroupDepth = 0
        } else if redoGroupDepth == 0 {
            redoGroupDepth = 1
        }
    }

    private func recordLocalUndoableCommit(openedNewGroup: Bool, delta: ArcaEngineDelta) {
        if openedNewGroup {
            undoGroupDepth += 1
        }
        redoGroupDepth = 0
        reconcileUndoDepths(canUndo: delta.canUndo, canRedo: delta.canRedo)
    }

    private func needsTypingGroupCloseBefore(
        kind: TypingUndoKind,
        textId: ArcaId,
        atScalar scalarIndex: UInt64
    ) -> Bool {
        guard hasOpenTypingUndoGroup else { return false }
        return lastTypingKind != kind
            || lastTypingTextId != textId
            || lastTypingCaretScalar != scalarIndex
    }

    private func cancelTypingUndoGroupTracking() {
        undoGroupDebounceTask?.cancel()
        undoGroupDebounceTask = nil
        hasOpenTypingUndoGroup = false
        lastTypingKind = nil
        lastTypingTextId = nil
        lastTypingCaretScalar = nil
    }

    private func recordTypingUndoCommit(
        kind: TypingUndoKind,
        textId: ArcaId,
        resultingCaretScalar: UInt64
    ) {
        hasOpenTypingUndoGroup = true
        lastTypingKind = kind
        lastTypingTextId = textId
        lastTypingCaretScalar = resultingCaretScalar
        scheduleUndoGroupCloseTimer()
    }

    private func scheduleUndoGroupCloseTimer() {
        undoGroupDebounceTask?.cancel()
        let delay = undoGroupingIntervalNanoseconds
        undoGroupDebounceTask = Task { @MainActor [weak self] in
            do {
                try await Task.sleep(nanoseconds: delay)
            } catch {
                return
            }
            guard !Task.isCancelled, let self, self.hasOpenTypingUndoGroup else { return }
            do {
                try await self.performSerializedMutation {
                    guard self.hasOpenTypingUndoGroup else { return }
                    try await self.closeUndoGroupLocked()
                }
            } catch {
                self.inputFailureCount += 1
                self.lastInputFailure = "closeUndoGroupTimer: \(error)"
            }
        }
    }

    private func syncUndoManager(force: Bool = false) {
        guard let undoManager = effectiveUndoManager, !isSyncingUndoManager else { return }
        if !force && pendingUndoManagerOperations > 0 {
            return
        }
        let desired = SyncedUndoManagerState(
            canUndo: canUndo,
            canRedo: canRedo,
            undoDepth: canUndo ? max(1, undoGroupDepth) : 0,
            redoDepth: canRedo ? max(1, redoGroupDepth) : 0
        )
        if !force && lastSyncedUndoState == desired {
            return
        }
        isSyncingUndoManager = true
        defer { isSyncingUndoManager = false }

        let savedGroupsByEvent = undoManager.groupsByEvent
        undoManager.groupsByEvent = false
        defer { undoManager.groupsByEvent = savedGroupsByEvent }

        undoManager.removeAllActions(withTarget: undoManagerProxy)

        for _ in 0..<desired.undoDepth {
            undoManager.beginUndoGrouping()
            undoManager.registerUndo(withTarget: undoManagerProxy) { [weak self] _ in
                self?.handleUndoManagerUndo()
            }
            undoManager.endUndoGrouping()
        }

        for _ in 0..<desired.redoDepth {
            // Seed each redo entry without disturbing preceding undo entries:
            // invoking undo() pops this temporary group while `isUndoing == true`,
            // placing the real redo action onto Foundation's redo stack.
            undoManager.beginUndoGrouping()
            undoManager.registerUndo(withTarget: undoManagerProxy) { [weak self] proxy in
                guard let self, let um = self.effectiveUndoManager else { return }
                um.registerUndo(withTarget: proxy) { [weak self] _ in
                    self?.handleUndoManagerRedo()
                }
            }
            undoManager.endUndoGrouping()
            undoManager.undo()
        }
        lastSyncedUndoState = desired
    }

    private func handleUndoManagerUndo() {
        guard !isSyncingUndoManager else { return }
        if let um = effectiveUndoManager {
            um.registerUndo(withTarget: undoManagerProxy) { [weak self] _ in
                self?.handleUndoManagerRedo()
            }
            if var synced = lastSyncedUndoState {
                synced.undoDepth = max(0, synced.undoDepth - 1)
                synced.redoDepth += 1
                synced.canUndo = synced.undoDepth > 0
                synced.canRedo = synced.redoDepth > 0
                lastSyncedUndoState = synced
            }
        }
        pendingUndoManagerOperations += 1
        enqueueUIEdit(
            label: "undoManager.undo",
            onError: { [weak self] _ in
                guard let self else { return }
                self.lastSyncedUndoState = nil
                self.syncUndoManager(force: true)
            }
        ) { doc in
            defer {
                if doc.pendingUndoManagerOperations > 0 {
                    doc.pendingUndoManagerOperations -= 1
                }
            }
            _ = try await doc.undo()
            doc.syncUndoManager()
        }
    }

    private func handleUndoManagerRedo() {
        guard !isSyncingUndoManager else { return }
        if let um = effectiveUndoManager {
            um.registerUndo(withTarget: undoManagerProxy) { [weak self] _ in
                self?.handleUndoManagerUndo()
            }
            if var synced = lastSyncedUndoState {
                synced.redoDepth = max(0, synced.redoDepth - 1)
                synced.undoDepth += 1
                synced.canUndo = synced.undoDepth > 0
                synced.canRedo = synced.redoDepth > 0
                lastSyncedUndoState = synced
            }
        }
        pendingUndoManagerOperations += 1
        enqueueUIEdit(
            label: "undoManager.redo",
            onError: { [weak self] _ in
                guard let self else { return }
                self.lastSyncedUndoState = nil
                self.syncUndoManager(force: true)
            }
        ) { doc in
            defer {
                if doc.pendingUndoManagerOperations > 0 {
                    doc.pendingUndoManagerOperations -= 1
                }
            }
            _ = try await doc.redo()
            doc.syncUndoManager()
        }
    }

    @discardableResult
    public func undoLastLocalChange() async throws -> ArcaCommitOutcome? {
        try await performSerializedMutation {
            guard let lastChangeId = localUndoStack.last else {
                return nil
            }
            // A failed undo throws before the entry is removed, so it is kept.
            let bundle = try await engine.commitUndoChange(
                targetChangeId: lastChangeId,
                context: makeSyncContext()
            )
            localUndoStack.removeLast()
            reconcileUndoDepths(canUndo: bundle.delta.canUndo, canRedo: bundle.delta.canRedo)
            outboundChanges.append(bundle.outcome.outboundChangeBytes)
            try applyDelta(bundle.delta, isRemote: false)
            notifyOutboundObservers(bundle.outcome.outboundChangeBytes)
            return bundle.outcome
        }
    }

    @discardableResult
    public func undoChange(targetChangeId: ArcaStateHash) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitUndoChange(
                targetChangeId: targetChangeId,
                context: makeSyncContext()
            )
            if let index = localUndoStack.lastIndex(of: targetChangeId) {
                localUndoStack.remove(at: index)
            }
            reconcileUndoDepths(canUndo: bundle.delta.canUndo, canRedo: bundle.delta.canRedo)
            outboundChanges.append(bundle.outcome.outboundChangeBytes)
            try applyDelta(bundle.delta, isRemote: false)
            notifyOutboundObservers(bundle.outcome.outboundChangeBytes)
            return bundle.outcome
        }
    }

    // MARK: - Direct Semantic Commands

    @discardableResult
    public func insertText(
        textId: ArcaId? = nil,
        scalarIndex: UInt64,
        text: String
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let targetId = textId ?? primaryTextId
            let closeBefore = needsTypingGroupCloseBefore(kind: .insert, textId: targetId, atScalar: scalarIndex)
            let openedNewGroup = !hasOpenTypingUndoGroup || closeBefore
            let bundle = try await engine.commitInsertText(
                textId: targetId,
                scalarIndex: scalarIndex,
                text: text,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: false,
                context: makeSyncContext()
            )
            if !text.isEmpty {
                recordLocalUndoableCommit(openedNewGroup: openedNewGroup, delta: bundle.delta)
            }
            try applyCommitBundle(bundle, recordsUndo: !text.isEmpty)
            if !text.isEmpty {
                recordTypingUndoCommit(
                    kind: .insert,
                    textId: targetId,
                    resultingCaretScalar: scalarIndex + UInt64(text.unicodeScalars.count)
                )
            }
            return bundle.outcome
        }
    }

    @discardableResult
    public func insertInline(
        textId: ArcaId? = nil,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let targetId = textId ?? primaryTextId
            let bundle = try await engine.commitInsertInline(
                textId: targetId,
                scalarIndex: scalarIndex,
                kind: kind,
                value: value,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: true,
                context: makeSyncContext()
            )
            recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            try applyCommitBundle(bundle, recordsUndo: true)
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func insertMention(
        textId: ArcaId? = nil,
        scalarIndex: UInt64,
        ref: String,
        label: String? = nil
    ) async throws -> ArcaCommitOutcome {
        try await insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .mention,
            value: ArcaHostCommandCodec.mentionValue(ref: ref, label: label)
        )
    }

    @discardableResult
    public func insertDate(
        textId: ArcaId? = nil,
        scalarIndex: UInt64,
        value: String
    ) async throws -> ArcaCommitOutcome {
        try await insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .date,
            value: ArcaHostCommandCodec.dateValue(value)
        )
    }

    @discardableResult
    public func insertInlineEquation(
        textId: ArcaId? = nil,
        scalarIndex: UInt64,
        tex: String
    ) async throws -> ArcaCommitOutcome {
        try await insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .inlineEquation,
            value: ArcaHostCommandCodec.inlineEquationValue(tex: tex)
        )
    }

    @discardableResult
    public func insertFootnoteReference(
        textId: ArcaId? = nil,
        scalarIndex: UInt64,
        identifier: String
    ) async throws -> ArcaCommitOutcome {
        try await insertInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: .footnoteReference,
            value: ArcaHostCommandCodec.footnoteReferenceValue(identifier: identifier)
        )
    }

    @discardableResult
    public func deleteText(
        textId: ArcaId? = nil,
        startScalar: UInt64,
        endScalar: UInt64
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let targetId = textId ?? primaryTextId
            let bundle = try await engine.commitDeleteText(
                textId: targetId,
                startScalar: startScalar,
                endScalar: endScalar,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: true,
                context: makeSyncContext()
            )
            recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            try applyCommitBundle(bundle, recordsUndo: false)
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func transact(
        undoable: Bool = true,
        commands: [ArcaCommandSpec]
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let bundle = try await engine.commitTransact(
                undoable: undoable,
                commands: commands,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: undoable,
                context: makeSyncContext()
            )
            if undoable {
                recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            }
            try applyCommitBundle(bundle, recordsUndo: undoable && Self.isInsertionOnly(commands))
            if undoable {
                cancelTypingUndoGroupTracking()
            }
            return bundle.outcome
        }
    }

    @discardableResult
    public func transactHostCommand(
        undoable: Bool = true,
        command: Data
    ) async throws -> ArcaCommitOutcome {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let bundle = try await engine.commitHostCommand(
                undoable: undoable,
                command: command,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: undoable,
                context: makeSyncContext()
            )
            if undoable {
                recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            }
            try applyCommitBundle(bundle, recordsUndo: false)
            if undoable {
                cancelTypingUndoGroupTracking()
            }
            return bundle.outcome
        }
    }

    @discardableResult
    public func transactHostStep(
        _ step: ArcaHostStepCommand,
        undoable: Bool = true
    ) async throws -> ArcaCommitOutcome {
        try await transactHostCommand(
            undoable: undoable,
            command: try ArcaHostCommandCodec.encodeStep(step)
        )
    }

    /// Runs a multi-step host-command transaction inside ONE canonical `ChangeBody` and ONE
    /// `UndoManager` undo step, aborting automatically if `body` throws and refreshing all
    /// `@Observable` projections, patch observers, and outbound observers cleanly on commit.
    @discardableResult
    public func runAtomicHostTransaction<T: Sendable>(
        undoable: Bool = true,
        _ body: @Sendable (ArcaRuntimeHandle, UInt64) throws -> T
    ) async throws -> (value: T, outcome: ArcaCommitOutcome) {
        try await performSerializedMutation {
            let closeBefore = hasOpenTypingUndoGroup
            let (value, bundle) = try await engine.commitAtomicHostTransaction(
                undoable: undoable,
                closeUndoGroupBefore: closeBefore,
                closeUndoGroupAfter: undoable,
                context: makeSyncContext(),
                body
            )
            if undoable {
                recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.delta)
            }
            try applyCommitBundle(bundle, recordsUndo: false)
            if undoable {
                cancelTypingUndoGroupTracking()
            }
            return (value: value, outcome: bundle.outcome)
        }
    }

    /// Executes an anchor-safe `SuccessorReapplyPlan` against this successor document, recording
    /// outbound changes and updating local projections (`ADR-0026`, `RM10d`).
    @discardableResult
    public func applyReapplyPlan(
        _ planBytes: Data,
        undoable: Bool = true
    ) async throws -> [ArcaCommitOutcome] {
        try await applyReapplyPlan(try ArcaReapplyPlanCodec.decodePlan(planBytes), undoable: undoable)
    }

    @discardableResult
    public func applyReapplyPlan(
        _ plan: ArcaSuccessorReapplyPlan,
        undoable: Bool = true
    ) async throws -> [ArcaCommitOutcome] {
        try await performSerializedMutation {
            let bundle = try await engine.commitApplyReapplyPlan(
                plan,
                undoable: undoable,
                context: makeSyncContext()
            )
            guard !bundle.outcomes.isEmpty else {
                return []
            }

            let isSingleInsertionOnly = bundle.outcomes.count == 1
                && !plan.steps.isEmpty
                && plan.steps.allSatisfy { step in
                    switch step {
                    case .insertText(_, _, let content):
                        return !content.isEmpty
                    case .insertInline:
                        return true
                    default:
                        return false
                    }
                }

            if bundle.outcomes.count == 1 {
                if undoable {
                    recordLocalUndoableCommit(openedNewGroup: true, delta: bundle.deltas[0])
                }
                try applyCommitBundle(
                    ArcaEngineCommitBundle(outcome: bundle.outcomes[0], delta: bundle.deltas[0]),
                    recordsUndo: undoable && isSingleInsertionOnly
                )
                cancelTypingUndoGroupTracking()
                return bundle.outcomes
            }

            for (outcome, delta) in zip(bundle.outcomes, bundle.deltas) {
                if undoable {
                    recordLocalUndoableCommit(openedNewGroup: true, delta: delta)
                }
                outboundChanges.append(outcome.outboundChangeBytes)
                try applyDelta(delta, isRemote: false)
                notifyOutboundObservers(outcome.outboundChangeBytes)
            }
            cancelTypingUndoGroupTracking()
            return bundle.outcomes
        }
    }

    @discardableResult
    public func applyRemoteChange(_ changeBytes: Data) async throws -> ArcaApplyOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitApplyRemoteChange(changeBytes, context: makeSyncContext())
            try applyDelta(bundle.delta, isRemote: true)
            return bundle.outcome
        }
    }

    @discardableResult
    public func applyRemoteChanges(_ changes: [Data]) async throws -> ArcaApplyOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitApplyRemoteChanges(changes, context: makeSyncContext())
            guard !changes.isEmpty else {
                return bundle.outcome
            }
            isStateHashDeferred = false
            try applyDelta(bundle.delta, isRemote: true)
            return bundle.outcome
        }
    }

    // MARK: - Native C ABI v1.3 Surface, Hash Mode & Addition C Actor Rotation

    /// Switches canonical state hashing between `.eager` (default) and `.deferred` (`native-abi` `1.3`).
    public func setHashMode(_ mode: ArcaHashMode) async {
        await engine.setHashMode(mode)
        self.hashMode = mode
    }

    /// Computes canonical `KernelStateHash` on demand, clears `isStateHashDeferred`, and updates `stateHash`.
    public func resolveStateHash() async throws -> ArcaStateHash {
        let resolved = try await engine.stateHash()
        self.stateHash = resolved
        self.isStateHashDeferred = false
        return resolved
    }

    /// Computes canonical `KernelStateHash` on demand and returns its 64-character lowercase hex string.
    public func stateHashHex() async throws -> String {
        try await resolveStateHash().hex
    }

    /// Atomically rotates the runtime onto `newActorId` (or a fresh random non-zero 16-byte `ActorId`
    /// when omitted), preserving document state and structural privileges (`ADR-0029` Addition C).
    @discardableResult
    public func rotateActorId(_ newActorId: ArcaId? = nil) async throws -> ArcaId {
        try await performSerializedMutation {
            var target = newActorId ?? ArcaId.randomNonZero()
            if newActorId == nil {
                while target == self.actorId {
                    target = ArcaId.randomNonZero()
                }
            }
            let installed = try await engine.rotateActorId(target)
            self.actorId = installed
            return installed
        }
    }

    public func setAuthoringPrivileges(structural: Bool) async throws {
        try await engine.setAuthoringPrivileges(structural: structural)
    }

    public func hasStructuralPrivilege() async throws -> Bool {
        try await engine.hasStructuralPrivilege()
    }

    public func setPrincipalId(_ principalId: String?) async throws {
        try await engine.setPrincipalId(principalId)
    }

    public func principalId() async throws -> String? {
        try await engine.principalId()
    }

    public func setOrigin(_ origin: String?) async throws {
        try await engine.setOrigin(origin)
    }

    public func origin() async throws -> String? {
        try await engine.origin()
    }

    public func setActingFor(_ actingFor: String?) async throws {
        try await engine.setActingFor(actingFor)
    }

    public func actingFor() async throws -> String? {
        try await engine.actingFor()
    }

    @discardableResult
    internal func applyAutoPrincipalIdIfUnsetOrMatching(
        expectedPreviousAuto: String?,
        newPrincipalId: String
    ) async throws -> Bool {
        try await engine.applyAutoPrincipalIdIfUnsetOrMatching(
            expectedPreviousAuto: expectedPreviousAuto,
            newPrincipalId: newPrincipalId
        )
    }

    public func lastErrorMessage() async throws -> String {
        try await engine.lastErrorMessage()
    }

    public func budgetReport() async throws -> ArcaBudgetReportView {
        try await engine.budgetReport()
    }

    public func exactBudgetReport() async throws -> ArcaBudgetReportView {
        try await engine.exactBudgetReport()
    }

    public func readScopePolicy() async throws -> ArcaScopePolicyState? {
        try await engine.readScopePolicy()
    }

    public func readSubtree(
        _ componentId: ArcaId,
        includeTexts: Bool = true,
        includeComments: Bool = true,
        maxDepth: UInt32? = nil
    ) async throws -> ArcaSubtreeView {
        try await engine.readSubtree(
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
    ) async throws -> Arca9Client.ArcaDocumentView {
        try await engine.readDocument(
            includeTexts: includeTexts,
            includeComments: includeComments,
            includeDetached: includeDetached,
            includeRegistry: includeRegistry
        )
    }

    public func readBatch(_ queries: [ArcaReadQuery]) async throws -> ArcaReadBatchView {
        try await engine.readBatch(queries)
    }

    public func readPlacementDiagnostics() async throws -> [ArcaPlacementDiagnosticView] {
        try await engine.readPlacementDiagnostics()
    }

    public func undoDepth() async throws -> UInt64 {
        try await engine.undoDepth()
    }

    public func redoDepth() async throws -> UInt64 {
        try await engine.redoDepth()
    }

    public func undoMark() async throws -> UInt64 {
        try await engine.undoMark()
    }

    @discardableResult
    public func undoToMark(_ markId: UInt64) async throws -> ArcaNativeUndoToMarkOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitUndoToMark(
                markId: markId,
                lastKnownStateHash: stateHash,
                context: makeSyncContext()
            )
            if bundle.outcome.stateHash == nil && hashMode == .deferred {
                isStateHashDeferred = true
            } else {
                isStateHashDeferred = false
            }
            for changeBytes in bundle.outcome.changes {
                outboundChanges.append(changeBytes)
            }
            try applyDelta(bundle.delta, isRemote: false)
            for changeBytes in bundle.outcome.changes {
                notifyOutboundObservers(changeBytes)
            }
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func tombstoneSubtree(
        _ componentId: ArcaId,
        undoable: Bool = true
    ) async throws -> ArcaDeferredCommitOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitTombstoneSubtree(
                componentId: componentId,
                undoable: undoable,
                lastKnownStateHash: stateHash,
                context: makeSyncContext()
            )
            isStateHashDeferred = (hashMode == .deferred)
            outboundChanges.append(bundle.outcome.outboundChangeBytes)
            try applyDelta(bundle.delta, isRemote: false)
            notifyOutboundObservers(bundle.outcome.outboundChangeBytes)
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    /// Atomically tombstones `componentId` and every attached descendant, automatically splitting
    /// subtrees exceeding single-change limits (`> 4,096` live components / `> 512 KiB`) across
    /// chained `arcanine.atomic-group.v1` changes (Wave C Item 10).
    @discardableResult
    public func tombstoneSubtreeChunked(
        _ componentId: ArcaId,
        undoable: Bool = true
    ) async throws -> ArcaChunkedCommitOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitTombstoneSubtreeChunked(
                componentId: componentId,
                undoable: undoable,
                lastKnownStateHash: stateHash,
                context: makeSyncContext()
            )
            if bundle.outcome.stateHash == nil && hashMode == .deferred {
                isStateHashDeferred = true
            } else {
                isStateHashDeferred = false
            }
            for changeBytes in bundle.outcome.changes {
                outboundChanges.append(changeBytes)
            }
            try applyDelta(bundle.delta, isRemote: false)
            for changeBytes in bundle.outcome.changes {
                notifyOutboundObservers(changeBytes)
            }
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func transactHostCommandDeferredHash(
        _ command: Data,
        undoable: Bool = true
    ) async throws -> ArcaDeferredCommitOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitTransactHostCommandDeferredHash(
                undoable: undoable,
                command: command,
                lastKnownStateHash: stateHash,
                context: makeSyncContext()
            )
            isStateHashDeferred = (hashMode == .deferred)
            outboundChanges.append(bundle.outcome.outboundChangeBytes)
            try applyDelta(bundle.delta, isRemote: false)
            notifyOutboundObservers(bundle.outcome.outboundChangeBytes)
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    @discardableResult
    public func applyRemoteChangesDeferredHash(_ changes: [Data]) async throws -> ArcaDeferredApplyOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitApplyRemoteChangesDeferredHash(
                changes,
                lastKnownStateHash: stateHash,
                context: makeSyncContext()
            )
            guard !changes.isEmpty else {
                return bundle.outcome
            }
            isStateHashDeferred = (hashMode == .deferred)
            try applyDelta(bundle.delta, isRemote: true)
            return bundle.outcome
        }
    }

    @discardableResult
    public func transactHostCommandChunked(
        _ command: Data,
        undoable: Bool = true
    ) async throws -> ArcaChunkedCommitOutcome {
        try await performSerializedMutation {
            let bundle = try await engine.commitTransactHostCommandChunked(
                undoable: undoable,
                command: command,
                lastKnownStateHash: stateHash,
                context: makeSyncContext()
            )
            if bundle.outcome.stateHash == nil && hashMode == .deferred {
                isStateHashDeferred = true
            } else {
                isStateHashDeferred = false
            }
            for changeBytes in bundle.outcome.changes {
                outboundChanges.append(changeBytes)
            }
            try applyDelta(bundle.delta, isRemote: false)
            for changeBytes in bundle.outcome.changes {
                notifyOutboundObservers(changeBytes)
            }
            cancelTypingUndoGroupTracking()
            return bundle.outcome
        }
    }

    public func seedSuccessorWithIdMap(
        successorDocumentId: ArcaId,
        successorScopeId: ArcaId,
        seedActorId: ArcaId
    ) async throws -> ArcaSeedSuccessorOutcome {
        try await engine.seedSuccessorWithIdMap(
            successorDocumentId: successorDocumentId,
            successorScopeId: successorScopeId,
            seedActorId: seedActorId
        )
    }

    // MARK: - Outbound Queue

    public func drainOutboundChanges() -> [Data] {
        let pending = outboundChanges
        outboundChanges.removeAll(keepingCapacity: true)
        return pending
    }

    public func requeueOutboundChanges(_ changes: [Data]) {
        guard !changes.isEmpty else { return }
        outboundChanges.insert(contentsOf: changes, at: 0)
    }

    public var pendingOutboundChangeCount: Int {
        outboundChanges.count
    }

    /// Whether a transaction only inserts text, which the legacy `undoChange` helper tracks.
    static func isInsertionOnly(_ commands: [ArcaCommandSpec]) -> Bool {
        !commands.isEmpty && commands.allSatisfy { command in
            if case .insertText(_, _, let text) = command {
                return !text.isEmpty
            }
            return false
        }
    }

    /// Internal helper used by tests that construct or modify an `ArcaCommitOutcome` directly.
    func processCommitOutcome(_ outcome: ArcaCommitOutcome, recordsUndo: Bool) async throws {
        try await performSerializedMutation {
            let delta = try await engine.computeDelta(
                patches: outcome.patches,
                patchDecodeFailure: outcome.patchDecodeFailure,
                newStateHash: outcome.stateHash,
                created: outcome.created,
                context: makeSyncContext()
            )
            try applyCommitBundle(
                ArcaEngineCommitBundle(outcome: outcome, delta: delta),
                recordsUndo: recordsUndo
            )
        }
    }

    // MARK: - Internal Delta Application (O(1) In-Place Per-Block Observation)

    private func makeSyncContext() -> ArcaEngineSyncContext {
        let textsWithRichState = Set(
            texts.values
                .filter { !$0.marks.isEmpty || !$0.inlines.isEmpty }
                .map(\.id)
        )
        var trackedTables = Set(tableProjections.keys)
        var trackedCharts = Set(chartProjections.keys)
        for (compId, block) in blocks where block.lifecycle != .tombstoned {
            if block.typeId == "core.table-view" {
                trackedTables.insert(compId)
            } else if block.typeId == "core.chart-view" {
                trackedCharts.insert(compId)
            }
        }
        var anchorsByText = selectionAnchorPairsByTextId
        if let primaryAnchor = selectionAnchorPair {
            anchorsByText[primaryTextId] = primaryAnchor
        }
        var rangesByText = selectionScalarRangesByTextId
        rangesByText[primaryTextId] = selectionScalarRange
        var imeAnchorsByText = imeReplacementAnchorPairsByTextId
        if let primaryImeAnchor = imeReplacementAnchorPair {
            imeAnchorsByText[primaryTextId] = primaryImeAnchor
        }
        return ArcaEngineSyncContext(
            primaryTextId: primaryTextId,
            cachedTextIds: Set(textBuffers.keys),
            knownComponentIds: Set(blocks.keys),
            trackedTableIds: trackedTables,
            trackedChartIds: trackedCharts,
            trackedCommentIds: Set(commentRanges.keys),
            selectionAnchorPair: selectionAnchorPair,
            imeReplacementAnchorPair: imeReplacementAnchorPair,
            currentSelectionScalarRange: selectionScalarRange,
            isIMEComposing: imeState.isComposing,
            textIdsWithMarksOrInlines: textsWithRichState,
            selectionAnchorPairsByTextId: anchorsByText,
            currentSelectionScalarRangesByTextId: rangesByText,
            imeReplacementAnchorPairsByTextId: imeAnchorsByText
        )
    }

    private func applyCommitBundle(_ bundle: ArcaEngineCommitBundle, recordsUndo: Bool) throws {
        outboundChanges.append(bundle.outcome.outboundChangeBytes)
        if recordsUndo {
            localUndoStack.append(bundle.outcome.changeId)
        }
        try applyDelta(bundle.delta, isRemote: false)
        notifyOutboundObservers(bundle.outcome.outboundChangeBytes, patches: bundle.delta.patches)
    }

    private func notifyOutboundObservers(_ changeBytes: Data, patches: [ArcaPatch] = []) {
        for observer in outboundObservers.values {
            observer(changeBytes, patches)
        }
    }

    private func applyDelta(_ delta: ArcaEngineDelta, isRemote: Bool) throws {
        if primaryTextId != delta.primaryTextId {
            primaryTextId = delta.primaryTextId
        }

        if let resyncReason = delta.resyncReason {
            projectionResyncCount += 1
            lastProjectionResyncReason = resyncReason
            Self.logger.error("projection resync #\(self.projectionResyncCount): \(resyncReason, privacy: .public)")

            // Evict vanished texts/buffers not present in the resynchronized snapshot (M6).
            let validTextIds = Set(delta.refreshedTexts.keys)
            for existingId in Array(texts.keys) where !validTextIds.contains(existingId) {
                if existingId == .zero && primaryTextId == .zero { continue }
                texts.removeValue(forKey: existingId)
                textBuffers.removeValue(forKey: existingId)
            }
            for (textId, textView) in delta.refreshedTexts {
                if let existing = texts[textId] {
                    existing.apply(view: textView)
                    textBuffers[textId] = existing.textBuffer
                } else {
                    let created = ArcaTextProjection(view: textView)
                    texts[textId] = created
                    textBuffers[textId] = created.textBuffer
                }
            }
            if primaryTextId == .zero && texts[.zero] == nil {
                let emptyProj = ArcaTextProjection(id: .zero)
                texts[.zero] = emptyProj
                textBuffers[.zero] = emptyProj.textBuffer
            }
        } else {
            var touchedTextIds: Set<ArcaId> = []
            for patch in delta.patches {
                switch patch {
                case .textInserted(let textId, _, _),
                     .textDeleted(let textId, _),
                     .inlineChanged(let textId, _):
                    touchedTextIds.insert(textId)
                default:
                    break
                }
            }

            // 1. Apply full text views returned by engine (new texts, marksChanged, inlineChanged).
            for (textId, textView) in delta.refreshedTexts {
                if let existing = texts[textId] {
                    existing.apply(view: textView)
                    textBuffers[textId] = existing.textBuffer
                } else {
                    let created = ArcaTextProjection(view: textView)
                    texts[textId] = created
                    textBuffers[textId] = created.textBuffer
                }
            }

            // 2. Apply incremental UTF-16 text patches ONLY for texts not already replaced by a full view.
            for textId in touchedTextIds where delta.refreshedTexts[textId] == nil {
                if var buffer = textBuffers[textId] {
                    try buffer.applyPatches(delta.patches, targetTextId: textId)
                    textBuffers[textId] = buffer
                    if let existing = texts[textId] {
                        existing.syncIncrementalBuffer(buffer)
                    } else {
                        let created = ArcaTextProjection(id: textId, visibleText: buffer.string)
                        texts[textId] = created
                    }
                }
            }
        }

        // 3. Apply component projections IN PLACE (never reassigning `blocks[id] = ...` for existing blocks!)
        //    and evict tombstoned / vanished components (M6).
        if delta.resyncReason != nil {
            let validCompIds = Set(delta.updatedComponents.keys)
            for existingId in Array(blocks.keys) where !validCompIds.contains(existingId) {
                blocks.removeValue(forKey: existingId)
            }
        }
        for (compId, compView) in delta.updatedComponents {
            let owned = ArcaBlockProjection.extractOwnedTexts(from: compView.fields)
            let primaryOwned = ArcaBlockProjection.primaryOwnedTextId(from: owned)
                .flatMap { texts[$0] }
            if let existing = blocks[compId] {
                existing.apply(view: compView, primaryText: primaryOwned)
            } else {
                blocks[compId] = ArcaBlockProjection(view: compView, primaryText: primaryOwned)
            }
        }
        if !delta.removedComponentIds.isEmpty {
            var evictedOwnedTextIds: Set<ArcaId> = []
            for compId in delta.removedComponentIds {
                if let removed = blocks.removeValue(forKey: compId) {
                    evictedOwnedTextIds.formUnion(
                        ArcaBlockProjection.extractOwnedTexts(from: removed.fields).values
                    )
                }
            }
            if !evictedOwnedTextIds.isEmpty {
                var liveReferencedTextIds: Set<ArcaId> = [primaryTextId]
                for liveBlock in blocks.values {
                    liveReferencedTextIds.formUnion(
                        ArcaBlockProjection.extractOwnedTexts(from: liveBlock.fields).values
                    )
                }
                for textId in evictedOwnedTextIds where !liveReferencedTextIds.contains(textId) {
                    texts.removeValue(forKey: textId)
                    textBuffers.removeValue(forKey: textId)
                }
            }
        }

        // 4. Update structural orders and derived projections only when present in delta.
        if let nextBlockOrder = delta.textBlockOrder, textBlockOrder != nextBlockOrder {
            textBlockOrder = nextBlockOrder
        }
        if let nextRootChildren = delta.rootChildren, rootChildren != nextRootChildren {
            rootChildren = nextRootChildren
        }
        if delta.resyncReason != nil {
            tableProjections = delta.updatedTableProjections
            chartProjections = delta.updatedChartProjections
        } else {
            for (viewId, tableProj) in delta.updatedTableProjections {
                tableProjections[viewId] = tableProj
            }
            for (viewId, chartProj) in delta.updatedChartProjections {
                chartProjections[viewId] = chartProj
            }
        }

        // 5. Update comments and per-text commentIds in place.
        var affectedCommentTextIds: Set<ArcaId> = []
        for removedCommentId in delta.removedCommentIds {
            if let existing = comments.removeValue(forKey: removedCommentId) {
                affectedCommentTextIds.insert(existing.textId)
            }
            commentRanges.removeValue(forKey: removedCommentId)
            commentBodies.removeValue(forKey: removedCommentId)
        }
        for (commentId, view) in delta.updatedComments {
            comments[commentId] = view
            if let first = view.messages.first {
                commentBodies[commentId] = first.body
            }
            affectedCommentTextIds.insert(view.textId)
        }
        for (commentId, range) in delta.updatedCommentRanges {
            commentRanges[commentId] = range
        }
        for textId in affectedCommentTextIds {
            if let textProj = texts[textId] {
                let idsForText = comments.values
                    .filter { $0.textId == textId }
                    .map(\.commentId)
                    .sorted { $0.hex < $1.hex }
                textProj.updateCommentIds(idsForText)
            }
        }

        // 6. Update selection & IME state (preserving primaryTextId isolation).
        for (tid, resolvedRange) in delta.resolvedSelectionRangesByTextId {
            selectionScalarRangesByTextId[tid] = resolvedRange
        }
        for (tid, updatedAnchor) in delta.updatedSelectionAnchorPairsByTextId {
            selectionAnchorPairsByTextId[tid] = updatedAnchor
        }
        if let resolvedSelection = delta.resolvedSelectionRange, selectionScalarRange != resolvedSelection {
            selectionScalarRange = resolvedSelection
            selectionScalarRangesByTextId[primaryTextId] = resolvedSelection
        }
        if delta.didUpdateSelectionAnchorPair {
            selectionAnchorPair = delta.updatedSelectionAnchorPair
            if let pair = delta.updatedSelectionAnchorPair {
                selectionAnchorPairsByTextId[primaryTextId] = pair
            } else {
                selectionAnchorPairsByTextId.removeValue(forKey: primaryTextId)
            }
        }
        for (tid, resolvedIme) in delta.resolvedImeRangesByTextId where tid != primaryTextId {
            if var state = imeStatesByTextId[tid], state.isComposing {
                state.setMarkedText(
                    state.markedText,
                    replacementScalarRange: resolvedIme,
                    selectedRangeWithinMarkedUtf16: state.selectedRangeWithinMarkedUtf16
                )
                imeStatesByTextId[tid] = state
            }
        }
        if imeState.isComposing, let resolvedIme = delta.resolvedImeRange {
            imeState.setMarkedText(
                imeState.markedText,
                replacementScalarRange: resolvedIme,
                selectedRangeWithinMarkedUtf16: imeState.selectedRangeWithinMarkedUtf16
            )
            imeStatesByTextId[primaryTextId] = imeState
        }

        if canUndo != delta.canUndo {
            canUndo = delta.canUndo
        }
        if canRedo != delta.canRedo {
            canRedo = delta.canRedo
        }
        reconcileUndoDepths(canUndo: canUndo, canRedo: canRedo)
        syncUndoManager()
        stateHash = delta.stateHash
        lastPatches = delta.patches
        patchSequence &+= 1

        if !patchObservers.isEmpty {
            let utf16Sel = primaryTextBuffer.scalarRangeToUtf16Range(selectionScalarRange)
            var resolvedScalarMap = delta.resolvedSelectionRangesByTextId
            resolvedScalarMap[primaryTextId] = selectionScalarRange
            var resolvedUtf16Map: [ArcaId: ArcaUtf16Range] = [:]
            resolvedUtf16Map.reserveCapacity(resolvedScalarMap.count)
            for (tid, sRange) in resolvedScalarMap {
                resolvedUtf16Map[tid] = textBuffer(for: tid).scalarRangeToUtf16Range(sRange)
            }
            let event = ArcaEditorPatchEvent(
                sequence: patchSequence,
                isRemote: isRemote,
                patches: delta.patches,
                stateHash: delta.stateHash,
                resolvedSelectionScalarRange: selectionScalarRange,
                resolvedSelectionUtf16Range: utf16Sel,
                projectionResynchronized: delta.resyncReason != nil,
                resolvedSelectionScalarRangesByTextId: resolvedScalarMap,
                resolvedSelectionUtf16RangesByTextId: resolvedUtf16Map
            )
            for observer in patchObservers.values {
                observer(event)
            }
        }
    }
}
