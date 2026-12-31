import Arca9Client
import CoreGraphics
import Foundation
import Observation

/// Target caret or selection when programmatically focusing an editable block.
public enum ArcaCaretTarget: Equatable, Sendable {
    case offset(Int)
    case start
    case end
    /// UTF-16 range to select. Find uses this so the hit is a selection, not a caret.
    /// Callers that must keep keyboard focus elsewhere (the find field) rely on editors
    /// applying this range without becoming first responder.
    case selection(location: Int, length: Int)
}

/// Headless selection payload emitted by `ArcaBlockActions.onSelectionChange` and `ArcaEditorController`.
public struct ArcaEditorSelectionState: Equatable, Sendable {
    public let blockId: ArcaId?
    public let textId: ArcaId
    public let utf16Range: ArcaUtf16Range
    public let scalarRange: ArcaScalarRange
    public let isCollapsed: Bool
    public let activeMarks: ArcaActiveMarksSnapshot
    public let activeLinkHref: String?
    public let anchorRect: CGRect?

    public var nsRange: NSRange {
        NSRange(location: Int(utf16Range.start), length: Int(utf16Range.len))
    }

    public init(
        blockId: ArcaId?,
        textId: ArcaId,
        utf16Range: ArcaUtf16Range,
        scalarRange: ArcaScalarRange,
        isCollapsed: Bool,
        activeMarks: ArcaActiveMarksSnapshot,
        activeLinkHref: String?,
        anchorRect: CGRect? = nil
    ) {
        self.blockId = blockId
        self.textId = textId
        self.utf16Range = utf16Range
        self.scalarRange = scalarRange
        self.isCollapsed = isCollapsed
        self.activeMarks = activeMarks
        self.activeLinkHref = activeLinkHref
        self.anchorRect = anchorRect
    }
}

/// Headless `/` slash trigger event emitted by `ArcaBlockActions.onSlashTrigger` and `ArcaEditorController`.
public struct ArcaSlashTriggerEvent: Sendable {
    public let blockId: ArcaId
    public let textId: ArcaId
    public let triggerUtf16Offset: Int
    public let triggerEndUtf16Offset: Int
    public let query: String
    public let anchorRect: CGRect?

    private let onDismiss: @MainActor @Sendable () -> Void
    private let onReplace: @MainActor @Sendable (ArcaBlockCreationSpec) async throws -> ArcaCreatedBlockResult?

    public init(
        blockId: ArcaId,
        textId: ArcaId,
        triggerUtf16Offset: Int,
        triggerEndUtf16Offset: Int,
        query: String,
        anchorRect: CGRect? = nil,
        onDismiss: @escaping @MainActor @Sendable () -> Void,
        onReplace: @escaping @MainActor @Sendable (ArcaBlockCreationSpec) async throws -> ArcaCreatedBlockResult?
    ) {
        self.blockId = blockId
        self.textId = textId
        self.triggerUtf16Offset = triggerUtf16Offset
        self.triggerEndUtf16Offset = triggerEndUtf16Offset
        self.query = query
        self.anchorRect = anchorRect
        self.onDismiss = onDismiss
        self.onReplace = onReplace
    }

    @MainActor
    public func dismiss() {
        onDismiss()
    }

    @MainActor
    @discardableResult
    public func replaceTriggerWithBlock(_ spec: ArcaBlockCreationSpec) async throws -> ArcaCreatedBlockResult? {
        try await onReplace(spec)
    }
}

/// Headless `@` mention trigger event emitted by `ArcaBlockActions.onMentionTrigger` and `ArcaEditorController`.
public struct ArcaMentionTriggerEvent: Sendable {
    public let blockId: ArcaId?
    public let textId: ArcaId
    public let triggerUtf16Offset: Int
    public let triggerEndUtf16Offset: Int
    public let query: String
    public let anchorRect: CGRect?

    private let onDismiss: @MainActor @Sendable () -> Void
    private let onInsert: @MainActor @Sendable (String, String?) async throws -> Void

    public init(
        blockId: ArcaId?,
        textId: ArcaId,
        triggerUtf16Offset: Int,
        triggerEndUtf16Offset: Int,
        query: String,
        anchorRect: CGRect? = nil,
        onDismiss: @escaping @MainActor @Sendable () -> Void,
        onInsert: @escaping @MainActor @Sendable (String, String?) async throws -> Void
    ) {
        self.blockId = blockId
        self.textId = textId
        self.triggerUtf16Offset = triggerUtf16Offset
        self.triggerEndUtf16Offset = triggerEndUtf16Offset
        self.query = query
        self.anchorRect = anchorRect
        self.onDismiss = onDismiss
        self.onInsert = onInsert
    }

    @MainActor
    public func dismiss() {
        onDismiss()
    }

    @MainActor
    public func insertMention(ref: String, label: String? = nil) async throws {
        try await onInsert(ref, label)
    }
}

/// Caret/selection location delivered to `onPasteFiles` and `onPasteUrl`.
public struct ArcaBlockPasteLocation: Equatable, Sendable {
    public let blockId: ArcaId?
    public let textId: ArcaId
    public let utf16Range: ArcaUtf16Range
    public let scalarRange: ArcaScalarRange

    public init(
        blockId: ArcaId?,
        textId: ArcaId,
        utf16Range: ArcaUtf16Range,
        scalarRange: ArcaScalarRange
    ) {
        self.blockId = blockId
        self.textId = textId
        self.utf16Range = utf16Range
        self.scalarRange = scalarRange
    }
}

/// Imperative registration handle for one mounted editable text block (macOS AppKit or iOS UIKit).
@MainActor
public final class ArcaMountedEditorHandle {
    public let blockId: ArcaId?
    public let textId: ArcaId
    public let focusAt: @MainActor (ArcaCaretTarget) -> Bool
    public let toggleMark: @MainActor (String, ArcaMarkValue?, ArcaMarkBoundaryMode?) async throws -> Bool
    public let setMark: @MainActor (String, ArcaMarkValue, ArcaMarkBoundaryMode?) async throws -> Void
    public let clearMark: @MainActor (String, ArcaMarkBoundaryMode?) async throws -> Void
    public let dismissTriggers: @MainActor () -> Void

    public init(
        blockId: ArcaId?,
        textId: ArcaId,
        focusAt: @escaping @MainActor (ArcaCaretTarget) -> Bool,
        toggleMark: @escaping @MainActor (String, ArcaMarkValue?, ArcaMarkBoundaryMode?) async throws -> Bool,
        setMark: @escaping @MainActor (String, ArcaMarkValue, ArcaMarkBoundaryMode?) async throws -> Void,
        clearMark: @escaping @MainActor (String, ArcaMarkBoundaryMode?) async throws -> Void,
        dismissTriggers: @escaping @MainActor () -> Void
    ) {
        self.blockId = blockId
        self.textId = textId
        self.focusAt = focusAt
        self.toggleMark = toggleMark
        self.setMark = setMark
        self.clearMark = clearMark
        self.dismissTriggers = dismissTriggers
    }
}

/// Headless `@MainActor @Observable` imperative editor coordinator shared across all editable blocks
/// in an `ArcaDocumentView` without introducing `@Observable` invalidations on sibling blocks.
@MainActor
@Observable
public final class ArcaEditorController {
    public private(set) var selection: ArcaEditorSelectionState? = nil
    public private(set) var slashTrigger: ArcaSlashTriggerEvent? = nil
    public private(set) var mentionTrigger: ArcaMentionTriggerEvent? = nil

    @ObservationIgnored
    public var actions: ArcaBlockActions = .none

    @ObservationIgnored
    public weak var activeDataSource: (any ArcaBlockDataSource)?

    @ObservationIgnored
    private var editorsByTextId: [ArcaId: ArcaMountedEditorHandle] = [:]

    @ObservationIgnored
    private var editorsByBlockId: [ArcaId: ArcaMountedEditorHandle] = [:]

    @ObservationIgnored
    private var pendingFocus: (blockId: ArcaId?, textId: ArcaId?, target: ArcaCaretTarget)?

    public init(actions: ArcaBlockActions = .none) {
        self.actions = actions
    }

    public func registerEditor(_ handle: ArcaMountedEditorHandle) -> @MainActor @Sendable () -> Void {
        editorsByTextId[handle.textId] = handle
        if let bid = handle.blockId {
            editorsByBlockId[bid] = handle
        }

        if let pending = consumePendingFocus(blockId: handle.blockId, textId: handle.textId) {
            _ = handle.focusAt(pending)
        }

        return { @MainActor [weak self, weak handle] in
            guard let self, let handle else { return }
            if self.editorsByTextId[handle.textId] === handle {
                self.editorsByTextId.removeValue(forKey: handle.textId)
            }
            if let bid = handle.blockId, self.editorsByBlockId[bid] === handle {
                self.editorsByBlockId.removeValue(forKey: bid)
            }
        }
    }

    public func focusBlock(blockId: ArcaId, utf16Offset: Int = 0) {
        focusBlock(blockId: blockId, target: .offset(max(0, utf16Offset)))
    }

    public func focusBlock(blockId: ArcaId, target: ArcaCaretTarget) {
        if let handle = editorsByBlockId[blockId], handle.focusAt(target) {
            pendingFocus = nil
            return
        }
        pendingFocus = (blockId: blockId, textId: nil, target: target)
    }

    public func focusText(textId: ArcaId, utf16Offset: Int = 0) {
        focusText(textId: textId, target: .offset(max(0, utf16Offset)))
    }

    public func focusText(textId: ArcaId, target: ArcaCaretTarget) {
        if let handle = editorsByTextId[textId], handle.focusAt(target) {
            pendingFocus = nil
            return
        }
        pendingFocus = (blockId: nil, textId: textId, target: target)
    }

    public func consumePendingFocus(blockId: ArcaId?, textId: ArcaId) -> ArcaCaretTarget? {
        guard let pending = pendingFocus else { return nil }
        let matchedByText = pending.textId != nil && pending.textId == textId
        let matchedByBlock = pending.blockId != nil && pending.blockId == blockId
        guard matchedByText || matchedByBlock else { return nil }
        pendingFocus = nil
        return pending.target
    }

    /// Walks the document tree in visual order (using untracked lookups on `ArcaObservableDocument`
    /// to avoid `@Observable` tracking side effects) and returns every editable `(blockId, textId)` pair.
    public func orderedEditableTextIds(in dataSource: any ArcaBlockDataSource) -> [(blockId: ArcaId, textId: ArcaId)] {
        let rootIds: [ArcaId]
        let blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?
        let slotLookup: (ArcaId, String) -> [ArcaId]
        if let doc = dataSource.observableDocument {
            rootIds = doc.untrackedRootChildren
            blockLookup = { doc.untrackedBlockSnapshot(id: $0) }
            slotLookup = { doc.untrackedSlotChildren(parent: $0, slot: $1) }
        } else {
            rootIds = dataSource.rootChildren
            blockLookup = { dataSource.blockSnapshot(id: $0) }
            slotLookup = { dataSource.slotChildren(parent: $0, slot: $1) }
        }

        var result: [(blockId: ArcaId, textId: ArcaId)] = []
        var visited: Set<ArcaId> = []

        func walk(_ blockIds: [ArcaId]) {
            for cid in blockIds {
                guard visited.insert(cid).inserted, let block = blockLookup(cid) else { continue }
                if let textId = block.primaryOwnedTextId {
                    result.append((blockId: cid, textId: textId))
                }
                if block.typeId == "core.table" {
                    let cols = slotLookup(cid, "columns")
                    let rows = slotLookup(cid, "rows")
                    for rowId in rows {
                        for colId in cols {
                            walk(slotLookup(rowId, "cell:\(colId.hex)"))
                        }
                    }
                } else {
                    for slotName in block.sortedSlotNames {
                        walk(slotLookup(cid, slotName))
                    }
                }
            }
        }

        walk(rootIds)
        return result
    }

    @discardableResult
    public func focusAdjacentEditor(
        fromTextId currentTextId: ArcaId,
        direction: Int,
        caretPosition: ArcaCaretTarget,
        in dataSource: any ArcaBlockDataSource
    ) -> Bool {
        guard direction != 0 else { return false }
        let ordered = orderedEditableTextIds(in: dataSource)
        guard let curIdx = ordered.firstIndex(where: { $0.textId == currentTextId }) else {
            return false
        }
        var targetIdx = curIdx + (direction > 0 ? 1 : -1)
        while targetIdx >= 0 && targetIdx < ordered.count {
            let candidate = ordered[targetIdx]
            if let handle = editorsByTextId[candidate.textId], handle.focusAt(caretPosition) {
                pendingFocus = nil
                return true
            }
            targetIdx += (direction > 0 ? 1 : -1)
        }
        return false
    }

    public func updateSelection(_ next: ArcaEditorSelectionState?) {
        guard selection != next else { return }
        selection = next
        actions.onSelectionChange?(next)
    }

    public func updateSlashTrigger(_ next: ArcaSlashTriggerEvent?) {
        let same = (slashTrigger == nil && next == nil)
            || (slashTrigger?.blockId == next?.blockId
                && slashTrigger?.textId == next?.textId
                && slashTrigger?.triggerUtf16Offset == next?.triggerUtf16Offset
                && slashTrigger?.query == next?.query)
        guard !same else { return }
        slashTrigger = next
        actions.onSlashTrigger?(next)
    }

    public func updateMentionTrigger(_ next: ArcaMentionTriggerEvent?) {
        let same = (mentionTrigger == nil && next == nil)
            || (mentionTrigger?.blockId == next?.blockId
                && mentionTrigger?.textId == next?.textId
                && mentionTrigger?.triggerUtf16Offset == next?.triggerUtf16Offset
                && mentionTrigger?.query == next?.query)
        guard !same else { return }
        mentionTrigger = next
        actions.onMentionTrigger?(next)
    }

    public func dismissTriggers() {
        for handle in editorsByTextId.values {
            handle.dismissTriggers()
        }
        updateSlashTrigger(nil)
        updateMentionTrigger(nil)
    }

    @discardableResult
    public func toggleMarkOnActiveSelection(
        _ key: String,
        value: ArcaMarkValue? = nil,
        boundaryMode: ArcaMarkBoundaryMode? = nil
    ) async throws -> Bool {
        guard let sel = selection else { return false }
        if let handle = editorsByTextId[sel.textId] {
            return try await handle.toggleMark(key, value, boundaryMode)
        }
        if let doc = activeDataSource?.observableDocument {
            let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
            let normalizedVal = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
            let boundary = boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
            _ = try await doc.toggleMarkAtSelection(
                textId: sel.textId,
                key: canonicalKey,
                value: normalizedVal,
                boundary: boundary
            )
            let updatedMarks = doc.activeMarksSnapshot(for: sel.textId)
            updateSelection(
                ArcaEditorSelectionState(
                    blockId: sel.blockId,
                    textId: sel.textId,
                    utf16Range: sel.utf16Range,
                    scalarRange: sel.scalarRange,
                    isCollapsed: sel.isCollapsed,
                    activeMarks: updatedMarks,
                    activeLinkHref: updatedMarks.linkUrl,
                    anchorRect: sel.anchorRect
                )
            )
            return updatedMarks.isActive(canonicalKey)
        }
        return false
    }

    public func setMarkOnActiveSelection(
        _ key: String,
        value: ArcaMarkValue,
        boundaryMode: ArcaMarkBoundaryMode? = nil
    ) async throws {
        guard let sel = selection else { return }
        if let handle = editorsByTextId[sel.textId] {
            try await handle.setMark(key, value, boundaryMode)
            return
        }
        if let doc = activeDataSource?.observableDocument {
            let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
            let normalizedVal = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
            let boundary = boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
            _ = try await doc.setMarkAtSelection(
                textId: sel.textId,
                key: canonicalKey,
                value: normalizedVal,
                boundary: boundary
            )
            let updatedMarks = doc.activeMarksSnapshot(for: sel.textId)
            updateSelection(
                ArcaEditorSelectionState(
                    blockId: sel.blockId,
                    textId: sel.textId,
                    utf16Range: sel.utf16Range,
                    scalarRange: sel.scalarRange,
                    isCollapsed: sel.isCollapsed,
                    activeMarks: updatedMarks,
                    activeLinkHref: updatedMarks.linkUrl,
                    anchorRect: sel.anchorRect
                )
            )
        } else if let ds = activeDataSource, sel.scalarRange.end > sel.scalarRange.start {
            try await ds.setTextMark(
                textId: sel.textId,
                startScalar: sel.scalarRange.start,
                endScalar: sel.scalarRange.end,
                key: key,
                value: value,
                boundaryMode: boundaryMode
            )
        }
    }

    public func clearMarkOnActiveSelection(
        _ key: String,
        boundaryMode: ArcaMarkBoundaryMode? = nil
    ) async throws {
        guard let sel = selection else { return }
        if let handle = editorsByTextId[sel.textId] {
            try await handle.clearMark(key, boundaryMode)
            return
        }
        if let doc = activeDataSource?.observableDocument {
            let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
            let boundary = boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
            _ = try await doc.clearMarkAtSelection(
                textId: sel.textId,
                key: canonicalKey,
                boundary: boundary
            )
            let updatedMarks = doc.activeMarksSnapshot(for: sel.textId)
            updateSelection(
                ArcaEditorSelectionState(
                    blockId: sel.blockId,
                    textId: sel.textId,
                    utf16Range: sel.utf16Range,
                    scalarRange: sel.scalarRange,
                    isCollapsed: sel.isCollapsed,
                    activeMarks: updatedMarks,
                    activeLinkHref: updatedMarks.linkUrl,
                    anchorRect: sel.anchorRect
                )
            )
        } else if let ds = activeDataSource, sel.scalarRange.end > sel.scalarRange.start {
            try await ds.clearTextMark(
                textId: sel.textId,
                startScalar: sel.scalarRange.start,
                endScalar: sel.scalarRange.end,
                key: key,
                boundaryMode: boundaryMode
            )
        }
    }

    /// Evaluates the host `onBeforeBlockDelete` guard (defaults to `true` when unset).
    public func canDeleteBlock(_ blockId: ArcaId) -> Bool {
        actions.onBeforeBlockDelete?(blockId) ?? true
    }

    /// Deletes `blockId` while honoring `actions.onBeforeBlockDelete` and transferring focus
    /// to the best surviving adjacent block.
    @discardableResult
    public func deleteBlock(
        _ blockId: ArcaId,
        in dataSource: any ArcaBlockDataSource
    ) async throws -> ArcaDeleteBlockResult {
        guard canDeleteBlock(blockId) else {
            let block = dataSource.blockSnapshot(id: blockId)
            return ArcaDeleteBlockResult(
                deleted: false,
                focusBlockId: blockId,
                focusTextId: block?.primaryOwnedTextId
            )
        }
        let result = try await dataSource.deleteBlock(blockId: blockId)
        if result.deleted {
            dismissTriggers()
            if selection?.blockId == blockId {
                updateSelection(nil)
            }
            if let focusTextId = result.focusTextId {
                focusText(textId: focusTextId, target: .end)
            } else if let focusBlockId = result.focusBlockId {
                focusBlock(blockId: focusBlockId, target: .end)
            }
        }
        return result
    }
}

// MARK: - Shared Block-Editor Behavior Helpers (macOS AppKit + iOS UIKit)

@MainActor
internal enum ArcaBlockEditorBehavior {
    /// Returns `true` when `mergeWithPreviousBlock(blockId:)` would tombstone `blockId`
    /// (as opposed to outdenting, clearing list_type, converting heading, or no-oping).
    static func wouldMergeTombstoneBlock(
        blockId: ArcaId,
        in dataSource: any ArcaBlockDataSource
    ) -> Bool {
        let block: ArcaBlockNodeSnapshot?
        let siblings: [ArcaId]
        let prevBlockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?
        if let doc = dataSource.observableDocument {
            block = doc.untrackedBlockSnapshot(id: blockId)
            if let b = block, case .attached(let target, _) = b.lifecycle {
                switch target {
                case .scopeRoot: siblings = doc.untrackedRootChildren
                case .slot(let parent, let slot): siblings = doc.untrackedSlotChildren(parent: parent, slot: slot)
                }
            } else {
                siblings = []
            }
            prevBlockLookup = { doc.untrackedBlockSnapshot(id: $0) }
        } else {
            block = dataSource.blockSnapshot(id: blockId)
            if let b = block, case .attached(let target, _) = b.lifecycle {
                switch target {
                case .scopeRoot: siblings = dataSource.rootChildren
                case .slot(let parent, let slot): siblings = dataSource.slotChildren(parent: parent, slot: slot)
                }
            } else {
                siblings = []
            }
            prevBlockLookup = { dataSource.blockSnapshot(id: $0) }
        }

        guard let block, case .attached = block.lifecycle else { return false }
        if (block.intField("indent") ?? 0) > 0 { return false }
        if block.stringField("list_type") != nil { return false }
        if block.typeId == "core.heading" { return false }
        guard block.primaryOwnedTextId != nil,
              let idx = siblings.firstIndex(of: blockId),
              idx > 0 else {
            return false
        }
        return prevBlockLookup(siblings[idx - 1])?.primaryOwnedTextId != nil
    }

    /// Evaluates active `/` slash or `@` mention triggers for `textId` at `caretUtf16` and updates
    /// `controller` / `actions` cleanly.
    static func evaluateTriggers(
        document: ArcaObservableDocument,
        dataSource: any ArcaBlockDataSource,
        blockId: ArcaId?,
        textId: ArcaId,
        caretUtf16: Int,
        isCollapsed: Bool,
        anchorRect: CGRect?,
        suppressedTriggerOffset: Int?,
        onSuppress: @escaping @MainActor @Sendable (Int?) -> Void,
        controller: ArcaEditorController?,
        actions: ArcaBlockActions
    ) {
        func clearAll() {
            if let controller {
                if controller.slashTrigger?.textId == textId {
                    controller.updateSlashTrigger(nil)
                }
                if controller.mentionTrigger?.textId == textId {
                    controller.updateMentionTrigger(nil)
                }
            } else {
                actions.onSlashTrigger?(nil)
                actions.onMentionTrigger?(nil)
            }
        }

        guard isCollapsed else {
            clearAll()
            return
        }

        let visible = document.visibleText(for: textId)
        guard let match = ArcaInlineTriggerDetector.detect(text: visible, caretUtf16: caretUtf16) else {
            if suppressedTriggerOffset != nil {
                onSuppress(nil)
            }
            clearAll()
            return
        }

        if suppressedTriggerOffset == match.triggerStartUtf16 {
            clearAll()
            return
        }

        switch match.kind {
        case .slash:
            guard let blockId else {
                clearAll()
                return
            }
            let event = ArcaSlashTriggerEvent(
                blockId: blockId,
                textId: textId,
                triggerUtf16Offset: match.triggerStartUtf16,
                triggerEndUtf16Offset: match.triggerEndUtf16,
                query: match.query,
                anchorRect: anchorRect,
                onDismiss: { [weak controller] in
                    onSuppress(match.triggerStartUtf16)
                    if let controller {
                        controller.updateSlashTrigger(nil)
                    } else {
                        actions.onSlashTrigger?(nil)
                    }
                },
                onReplace: { [weak document, weak dataSource, weak controller] spec in
                    onSuppress(nil)
                    if let controller {
                        controller.updateSlashTrigger(nil)
                    } else {
                        actions.onSlashTrigger?(nil)
                    }
                    guard let ds = dataSource ?? document else { return nil }
                    let currentVisible = document?.visibleText(for: textId)
                        ?? ds.textSnapshot(id: textId)?.visibleText
                        ?? ""
                    let totalUtf16 = currentVisible.utf16.count
                    let clampedStart = max(0, min(match.triggerStartUtf16, totalUtf16))
                    let clampedEnd = max(clampedStart, min(match.triggerEndUtf16, totalUtf16))
                    let triggerLen = clampedEnd - clampedStart

                    let isWholeBlockTrigger: Bool
                    if clampedStart == 0 && clampedEnd == totalUtf16 {
                        isWholeBlockTrigger = true
                    } else {
                        let ns = currentVisible as NSString
                        let before = ns.substring(to: clampedStart)
                        let after = ns.substring(from: clampedEnd)
                        isWholeBlockTrigger = (before + after).trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    }

                    let result: ArcaCreatedBlockResult
                    if isWholeBlockTrigger {
                        if let doc = document {
                            let keys = try await doc.registryKeys()
                            let targetTypeId = ArcaEditorCommands.blockTypeId(for: spec)
                            let curBlock = doc.untrackedBlockSnapshot(id: blockId)
                            if let curBlock, curBlock.typeId == targetTypeId {
                                let totalScalars = UInt64(currentVisible.unicodeScalars.count)
                                let replacementText = ArcaEditorCommands.initialText(for: spec)
                                var steps: [ArcaHostStepCommand] = []
                                if totalScalars > 0 {
                                    steps.append(.deleteText(textId: textId, startScalar: 0, endScalar: totalScalars))
                                }
                                if !replacementText.isEmpty {
                                    steps.append(.insertText(textId: textId, scalarIndex: 0, text: replacementText))
                                }
                                steps.append(contentsOf: ArcaBlockSyncFactory.inPlaceConvertSteps(block: curBlock, target: spec))
                                let finalSteps = steps
                                _ = try await doc.runAtomicHostTransaction(undoable: true) { runtime, tx in
                                    for step in finalSteps {
                                        _ = try runtime.executeHostStep(txHandle: tx, step)
                                    }
                                }
                                result = ArcaCreatedBlockResult(blockId: blockId, textId: textId, replaced: false)
                            } else {
                                let resolved = try ArcaEditorCommands.resolvePlacement(
                                    .afterBlock(blockId),
                                    blockLookup: { doc.untrackedBlockSnapshot(id: $0) },
                                    childrenLookup: { target in
                                        switch target {
                                        case .scopeRoot: return doc.untrackedRootChildren
                                        case .slot(let p, let s): return doc.untrackedSlotChildren(parent: p, slot: s)
                                        }
                                    }
                                )
                                let (created, _) = try await doc.runAtomicHostTransaction(undoable: true) { runtime, tx in
                                    let res = try Self.createReplacementBlockSync(
                                        runtime: runtime,
                                        tx: tx,
                                        keys: keys,
                                        spec: spec,
                                        placement: resolved
                                    )
                                    _ = try runtime.executeHostStep(txHandle: tx, .tombstoneComponent(componentId: blockId))
                                    return res
                                }
                                result = created
                            }
                        } else {
                            if totalUtf16 > 0 {
                                try await ds.replaceTextUtf16Range(
                                    textId: textId,
                                    startUtf16: 0,
                                    lengthUtf16: totalUtf16,
                                    insertedText: ArcaEditorCommands.initialText(for: spec),
                                    marks: []
                                )
                            }
                            result = try await ds.convertBlock(blockId: blockId, to: spec)
                        }
                    } else {
                        if triggerLen > 0 {
                            try await ds.replaceTextUtf16Range(
                                textId: textId,
                                startUtf16: clampedStart,
                                lengthUtf16: triggerLen,
                                insertedText: "",
                                marks: []
                            )
                        }
                        result = try await ds.createBlock(spec, placement: .afterBlock(blockId))
                    }

                    if let focusTextId = result.textId {
                        let initialLen = ArcaEditorCommands.initialText(for: spec).utf16.count
                        controller?.focusText(textId: focusTextId, utf16Offset: initialLen)
                    } else {
                        controller?.focusBlock(blockId: result.blockId, utf16Offset: 0)
                    }
                    return result
                }
            )
            if let controller {
                if controller.mentionTrigger?.textId == textId {
                    controller.updateMentionTrigger(nil)
                }
                controller.updateSlashTrigger(event)
            } else {
                actions.onMentionTrigger?(nil)
                actions.onSlashTrigger?(event)
            }

        case .mention:
            let event = ArcaMentionTriggerEvent(
                blockId: blockId,
                textId: textId,
                triggerUtf16Offset: match.triggerStartUtf16,
                triggerEndUtf16Offset: match.triggerEndUtf16,
                query: match.query,
                anchorRect: anchorRect,
                onDismiss: { [weak controller] in
                    onSuppress(match.triggerStartUtf16)
                    if let controller {
                        controller.updateMentionTrigger(nil)
                    } else {
                        actions.onMentionTrigger?(nil)
                    }
                },
                onInsert: { [weak document, weak dataSource, weak controller] ref, label in
                    onSuppress(nil)
                    if let controller {
                        controller.updateMentionTrigger(nil)
                    } else {
                        actions.onMentionTrigger?(nil)
                    }
                    guard let ds = dataSource ?? document else { return }
                    let currentVisible = document?.visibleText(for: textId)
                        ?? ds.textSnapshot(id: textId)?.visibleText
                        ?? ""
                    let startScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(
                        in: currentVisible,
                        utf16Offset: match.triggerStartUtf16
                    )
                    let endScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(
                        in: currentVisible,
                        utf16Offset: match.triggerEndUtf16
                    )
                    try await ds.insertTextInline(
                        textId: textId,
                        scalarIndex: startScalar,
                        kind: .mention,
                        value: ArcaHostCommandCodec.mentionValue(ref: ref, label: label),
                        replaceEndScalar: endScalar
                    )
                    let afterCaretScalar = startScalar + 1
                    if let doc = document {
                        try await doc.updateSelection(
                            textId: textId,
                            scalarRange: ArcaScalarRange(start: afterCaretScalar, end: afterCaretScalar)
                        )
                    }
                    controller?.focusText(textId: textId, utf16Offset: match.triggerStartUtf16 + 1)
                }
            )
            if let controller {
                if controller.slashTrigger?.textId == textId {
                    controller.updateSlashTrigger(nil)
                }
                controller.updateMentionTrigger(event)
            } else {
                actions.onSlashTrigger?(nil)
                actions.onMentionTrigger?(event)
            }
        }
    }

    private nonisolated static func createReplacementBlockSync(
        runtime: ArcaRuntimeHandle,
        tx: UInt64,
        keys: [ArcaRegistryKey],
        spec: ArcaBlockCreationSpec,
        placement: ArcaResolvedPlacement
    ) throws -> ArcaCreatedBlockResult {
        try ArcaBlockSyncFactory.createBlock(
            runtime: runtime,
            tx: tx,
            keys: keys,
            spec: spec,
            placement: placement
        )
    }
}
