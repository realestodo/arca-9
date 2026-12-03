import Foundation
import Observation

/// Per-text `@MainActor @Observable` projection (`SW4`).
///
/// Mutated in place by `ArcaObservableDocument` so SwiftUI views observing one text
/// do not invalidate when unrelated texts or sibling blocks change.
@MainActor
@Observable
public final class ArcaTextProjection: Identifiable {
    public let id: ArcaId

    @ObservationIgnored
    private var _buffer: ArcaIncrementalTextBuffer

    @ObservationIgnored
    private var _cachedVisibleText: String?

    private var _textGeneration: UInt64 = 0

    public internal(set) var marks: [ArcaMarkRangeView]
    public internal(set) var inlines: [ArcaInlineView]
    public internal(set) var commentIds: [ArcaId]
    public internal(set) var revision: UInt64

    /// Current visible text string.
    ///
    /// Backed by an incremental chunked buffer (`ArcaIncrementalTextBuffer`) with a
    /// tracked generation counter so plain typing on large documents avoids full-string
    /// materialization while still firing `Observation` invalidation immediately.
    public var visibleText: String {
        _ = _textGeneration
        if let cached = _cachedVisibleText {
            return cached
        }
        let materialized = _buffer.string
        _cachedVisibleText = materialized
        return materialized
    }

    internal var textBuffer: ArcaIncrementalTextBuffer {
        _buffer
    }

    /// Reads an immutable text snapshot directly from backing storage without registering
    /// `@Observable` dependencies on the caller's tracking scope.
    internal func untrackedSnapshot() -> ArcaTextNodeSnapshot {
        let visible = _cachedVisibleText ?? _buffer.string
        return ArcaTextNodeSnapshot(
            id: id,
            visibleText: visible,
            marks: _marks,
            inlines: _inlines
        )
    }

    public init(
        id: ArcaId,
        visibleText: String = "",
        marks: [ArcaMarkRangeView] = [],
        inlines: [ArcaInlineView] = [],
        commentIds: [ArcaId] = [],
        revision: UInt64 = 0
    ) {
        self.id = id
        self._buffer = ArcaIncrementalTextBuffer(visibleText)
        self._cachedVisibleText = visibleText
        self.marks = marks
        self.inlines = inlines
        self.commentIds = commentIds
        self.revision = revision
    }

    internal init(view: ArcaTextView, commentIds: [ArcaId] = []) {
        self.id = view.textId
        self._buffer = ArcaIncrementalTextBuffer(view.visible)
        self._cachedVisibleText = view.visible
        self.marks = view.marks
        self.inlines = view.inlines
        self.commentIds = commentIds
        self.revision = 0
    }

    /// Applies incremental `TextInserted` / `TextDeleted` patches to this text projection
    /// in place without touching unrelated properties (`marks`, `inlines`, `commentIds`).
    @discardableResult
    internal func applyTextPatches(_ patches: [ArcaPatch]) throws -> Bool {
        let beforeMutations = _buffer.mutationCount
        try _buffer.applyPatches(patches, targetTextId: id)
        guard _buffer.mutationCount != beforeMutations else {
            return false
        }
        _cachedVisibleText = nil
        _textGeneration &+= 1
        revision &+= 1
        return true
    }

    /// Replaces the backing buffer directly when `ArcaObservableDocument` already applied
    /// the incremental patches to its buffer, firing `visibleText` observation without
    /// duplicating chunk work.
    internal func syncIncrementalBuffer(_ updatedBuffer: ArcaIncrementalTextBuffer) {
        _buffer = updatedBuffer
        _cachedVisibleText = nil
        _textGeneration &+= 1
        revision &+= 1
    }

    /// Updates only properties whose values actually changed relative to `view`.
    @discardableResult
    internal func apply(view: ArcaTextView, commentIds nextCommentIds: [ArcaId]? = nil) -> Bool {
        var changed = false
        let currentVisible: String
        if let cached = _cachedVisibleText {
            currentVisible = cached
        } else {
            currentVisible = _buffer.string
        }
        if currentVisible != view.visible {
            _buffer = ArcaIncrementalTextBuffer(view.visible)
            _cachedVisibleText = view.visible
            _textGeneration &+= 1
            changed = true
        } else if _cachedVisibleText == nil {
            _cachedVisibleText = view.visible
        }
        if marks != view.marks {
            marks = view.marks
            changed = true
        }
        if inlines != view.inlines {
            inlines = view.inlines
            changed = true
        }
        if let nextCommentIds, commentIds != nextCommentIds {
            commentIds = nextCommentIds
            changed = true
        }
        if changed {
            revision &+= 1
        }
        return changed
    }

    /// Updates `commentIds` in place only when the sorted list changed.
    @discardableResult
    internal func updateCommentIds(_ nextCommentIds: [ArcaId]) -> Bool {
        guard commentIds != nextCommentIds else {
            return false
        }
        commentIds = nextCommentIds
        revision &+= 1
        return true
    }
}

/// Per-block `@MainActor @Observable` component projection (`SW4`).
///
/// Mutated strictly in place by `ArcaObservableDocument` so editing text, marks, or
/// fields on Block A produces **zero** `Observation` invalidations on sibling Block B.
@MainActor
@Observable
public final class ArcaBlockProjection: Identifiable {
    public let id: ArcaId
    public internal(set) var typeId: String
    public internal(set) var schemaVersion: UInt32
    public internal(set) var lifecycle: ArcaComponentLifecycle
    public internal(set) var parent: ArcaPlacementTarget?
    public internal(set) var fields: [String: ArcaFieldView]
    public internal(set) var ownedTexts: [String: ArcaId]
    public internal(set) var slotChildren: [String: [ArcaId]]
    public internal(set) var primaryText: ArcaTextProjection?
    public internal(set) var revision: UInt64

    public init(
        id: ArcaId,
        typeId: String,
        schemaVersion: UInt32,
        lifecycle: ArcaComponentLifecycle,
        parent: ArcaPlacementTarget?,
        fields: [String: ArcaFieldView],
        ownedTexts: [String: ArcaId],
        slotChildren: [String: [ArcaId]],
        primaryText: ArcaTextProjection?,
        revision: UInt64 = 0
    ) {
        self.id = id
        self.typeId = typeId
        self.schemaVersion = schemaVersion
        self.lifecycle = lifecycle
        self.parent = parent
        self.fields = fields
        self.ownedTexts = ownedTexts
        self.slotChildren = slotChildren
        self.primaryText = primaryText
        self.revision = revision
    }

    internal convenience init(
        view: ArcaComponentView,
        primaryText: ArcaTextProjection?
    ) {
        let parentTarget: ArcaPlacementTarget?
        switch view.lifecycle {
        case .attached(let target, _):
            parentTarget = target
        case .detached, .tombstoned:
            parentTarget = nil
        }
        let owned = Self.extractOwnedTexts(from: view.fields)
        let slots = Self.extractSlotChildren(from: view.slots)
        self.init(
            id: view.componentId,
            typeId: view.definition.typeId,
            schemaVersion: view.definition.schemaVersion,
            lifecycle: view.lifecycle,
            parent: parentTarget,
            fields: view.fields,
            ownedTexts: owned,
            slotChildren: slots,
            primaryText: primaryText,
            revision: 0
        )
    }

    /// Updates only properties whose values actually changed, bumping `revision` once if any
    /// property changed. Never reassigns `primaryText` when the object identity is unchanged.
    @discardableResult
    internal func apply(
        view: ArcaComponentView,
        primaryText nextPrimaryText: ArcaTextProjection?
    ) -> Bool {
        var changed = false
        if typeId != view.definition.typeId {
            typeId = view.definition.typeId
            changed = true
        }
        if schemaVersion != view.definition.schemaVersion {
            schemaVersion = view.definition.schemaVersion
            changed = true
        }
        if lifecycle != view.lifecycle {
            lifecycle = view.lifecycle
            changed = true
        }
        let nextParent: ArcaPlacementTarget?
        switch view.lifecycle {
        case .attached(let target, _):
            nextParent = target
        case .detached, .tombstoned:
            nextParent = nil
        }
        if parent != nextParent {
            parent = nextParent
            changed = true
        }
        if fields != view.fields {
            fields = view.fields
            changed = true
        }
        let nextOwned = Self.extractOwnedTexts(from: view.fields)
        if ownedTexts != nextOwned {
            ownedTexts = nextOwned
            changed = true
        }
        let nextSlots = Self.extractSlotChildren(from: view.slots)
        if slotChildren != nextSlots {
            slotChildren = nextSlots
            changed = true
        }
        if primaryText !== nextPrimaryText {
            primaryText = nextPrimaryText
            changed = true
        }
        if changed {
            revision &+= 1
        }
        return changed
    }

    internal static func extractOwnedTexts(from fields: [String: ArcaFieldView]) -> [String: ArcaId] {
        var result: [String: ArcaId] = [:]
        for (fieldName, fieldView) in fields {
            if case .ownedText(let textId) = fieldView {
                result[fieldName] = textId
            }
        }
        return result
    }

    internal static func primaryOwnedTextId(from ownedTexts: [String: ArcaId]) -> ArcaId? {
        if let textId = ownedTexts["text"] {
            return textId
        }
        guard let firstKey = ownedTexts.keys.sorted().first else {
            return nil
        }
        return ownedTexts[firstKey]
    }

    internal static func extractSlotChildren(from slots: [ArcaSlotView]) -> [String: [ArcaId]] {
        var result: [String: [ArcaId]] = [:]
        result.reserveCapacity(slots.count)
        for slotView in slots {
            result[slotView.slot] = slotView.children
        }
        return result
    }

    /// Reads an immutable block snapshot directly from backing storage without registering
    /// `@Observable` dependencies on the caller's tracking scope.
    internal func untrackedSnapshot() -> ArcaBlockNodeSnapshot {
        ArcaBlockNodeSnapshot(
            id: id,
            typeId: _typeId,
            schemaVersion: _schemaVersion,
            lifecycle: _lifecycle,
            fields: _fields,
            slots: _slotChildren
        )
    }

    internal var untrackedTypeId: String { _typeId }

    internal func untrackedSlotChildren(_ slot: String) -> [ArcaId] {
        _slotChildren[slot] ?? []
    }
}
