import Arca9Client
import Foundation
import Observation

/// Value snapshot of a single component block decoupled from embedded vs thin storage.
public struct ArcaBlockNodeSnapshot: Equatable, Sendable {
    public let id: ArcaId
    public let typeId: String
    public let schemaVersion: UInt32
    public let lifecycle: ArcaComponentLifecycle
    public let fields: [String: ArcaFieldView]
    public let slots: [String: [ArcaId]]

    public init(
        id: ArcaId,
        typeId: String,
        schemaVersion: UInt32 = 1,
        lifecycle: ArcaComponentLifecycle = .attached(target: .scopeRoot, index: 0),
        fields: [String: ArcaFieldView] = [:],
        slots: [String: [ArcaId]] = [:]
    ) {
        self.id = id
        self.typeId = typeId
        self.schemaVersion = schemaVersion
        self.lifecycle = lifecycle
        self.fields = fields
        self.slots = slots
    }

    public init(componentView: ArcaComponentView) {
        var slotMap: [String: [ArcaId]] = [:]
        slotMap.reserveCapacity(componentView.slots.count)
        for slotView in componentView.slots {
            slotMap[slotView.slot] = slotView.children
        }
        self.init(
            id: componentView.componentId,
            typeId: componentView.definition.typeId,
            schemaVersion: componentView.definition.schemaVersion,
            lifecycle: componentView.lifecycle,
            fields: componentView.fields,
            slots: slotMap
        )
    }

    @MainActor
    public init(projection: ArcaBlockProjection) {
        self.init(
            id: projection.id,
            typeId: projection.typeId,
            schemaVersion: projection.schemaVersion,
            lifecycle: projection.lifecycle,
            fields: projection.fields,
            slots: projection.slotChildren
        )
    }

    public func fieldValue(_ name: String) -> ArcaMarkValue? {
        guard let field = fields[name], case .value(let val) = field else {
            return nil
        }
        return val
    }

    public func stringField(_ name: String) -> String? {
        guard let value = fieldValue(name), case .text(let text) = value else {
            return nil
        }
        return text
    }

    public func intField(_ name: String) -> Int64? {
        guard let value = fieldValue(name), case .int(let number) = value else {
            return nil
        }
        return number
    }

    public func boolField(_ name: String) -> Bool? {
        guard let value = fieldValue(name), case .bool(let flag) = value else {
            return nil
        }
        return flag
    }

    public func decimalField(_ name: String) -> Double? {
        guard let value = fieldValue(name) else { return nil }
        switch value {
        case .int(let number):
            return Double(number)
        case .text(let raw):
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, let parsed = Double(trimmed), parsed.isFinite else {
                return nil
            }
            return parsed
        default:
            return nil
        }
    }

    public func mapField(_ name: String) -> [ArcaMapEntryView] {
        guard let field = fields[name], case .map(let entries) = field else {
            return []
        }
        return entries
    }

    public func ownedTextId(_ name: String = "text") -> ArcaId? {
        guard let field = fields[name], case .ownedText(let textId) = field else {
            return nil
        }
        return textId
    }

    public func referenceField(_ name: String) -> ArcaComponentReference? {
        guard let field = fields[name], case .reference(let ref) = field else {
            return nil
        }
        return ref
    }

    public var primaryOwnedTextId: ArcaId? {
        if let textId = ownedTextId("text") {
            return textId
        }
        let ownedKeys = fields.compactMap { key, field -> String? in
            if case .ownedText = field { return key }
            return nil
        }.sorted()
        guard let firstKey = ownedKeys.first else {
            return nil
        }
        return ownedTextId(firstKey)
    }

    public func children(inSlot slot: String) -> [ArcaId] {
        slots[slot] ?? []
    }

    public var sortedSlotNames: [String] {
        slots.keys.sorted()
    }
}

/// Value snapshot of a single text resource decoupled from embedded vs thin storage.
public struct ArcaTextNodeSnapshot: Equatable, Sendable {
    public let id: ArcaId
    public let visibleText: String
    public let marks: [ArcaMarkRangeView]
    public let inlines: [ArcaInlineView]

    public init(
        id: ArcaId,
        visibleText: String,
        marks: [ArcaMarkRangeView] = [],
        inlines: [ArcaInlineView] = []
    ) {
        self.id = id
        self.visibleText = visibleText
        self.marks = marks
        self.inlines = inlines
    }

    public init(textView: ArcaTextView) {
        self.init(
            id: textView.textId,
            visibleText: textView.visible,
            marks: textView.marks,
            inlines: textView.inlines
        )
    }

    @MainActor
    public init(projection: ArcaTextProjection) {
        self.init(
            id: projection.id,
            visibleText: projection.visibleText,
            marks: projection.marks,
            inlines: projection.inlines
        )
    }
}

/// Unified `@MainActor` block data source implemented by both embedded local-first
/// `ArcaObservableDocument` and FFI-free `ArcaThinDocumentStore`.
@MainActor
public protocol ArcaBlockDataSource: AnyObject {
    var rootChildren: [ArcaId] { get }
    var canUndo: Bool { get }
    var canRedo: Bool { get }

    func blockSnapshot(id: ArcaId) -> ArcaBlockNodeSnapshot?
    func textSnapshot(id: ArcaId) -> ArcaTextNodeSnapshot?
    func slotChildren(parent: ArcaId, slot: String) -> [ArcaId]
    func tableProjection(viewId: ArcaId) -> ArcaTableProjection?
    func chartProjection(viewId: ArcaId) -> ArcaChartProjection?
    func comments(forTextId textId: ArcaId) -> [ArcaCommentView]

    /// Embedded local-first document when backed by `ArcaObservableDocument`, or `nil`
    /// when backed by `ArcaThinDocumentStore` or a custom read-only source.
    var observableDocument: ArcaObservableDocument? { get }

    func setBlockField(
        componentId: ArcaId,
        field: String,
        key: String?,
        value: ArcaMarkValue?
    ) async throws
    func undo() async throws
    func redo() async throws
}

public extension ArcaBlockDataSource {
    func setBlockField(
        componentId: ArcaId,
        field: String,
        value: ArcaMarkValue?
    ) async throws {
        try await setBlockField(componentId: componentId, field: field, key: nil, value: value)
    }
}

/// Local-only ephemeral UI state for block presentation (`ADR-0023` decision 1:
/// `core.details@1` open state is user-scoped and never emits durable CRDT mutations).
@MainActor
@Observable
public final class ArcaBlockLocalState {
    public private(set) var detailsOpen: [ArcaId: Bool]

    public init(detailsOpen: [ArcaId: Bool] = [:]) {
        self.detailsOpen = detailsOpen
    }

    public func isDetailsOpen(blockId: ArcaId, defaultOpen: Bool = false) -> Bool {
        detailsOpen[blockId] ?? defaultOpen
    }

    public func setDetailsOpen(_ isOpen: Bool, for blockId: ArcaId) {
        if detailsOpen[blockId] != isOpen {
            detailsOpen[blockId] = isOpen
        }
    }

    public func toggleDetailsOpen(for blockId: ArcaId, defaultOpen: Bool = false) {
        let next = !isDetailsOpen(blockId: blockId, defaultOpen: defaultOpen)
        setDetailsOpen(next, for: blockId)
    }
}

/// Host-supplied interactive callbacks invoked by block and rich-text renderers.
public struct ArcaBlockActions: Sendable {
    public var onSelectHeading: (@MainActor @Sendable (ArcaId) -> Void)?
    public var onActivateLink: (@MainActor @Sendable (URL) -> Void)?
    public var onActivateMention: (@MainActor @Sendable (String, String?) -> Void)?
    public var onActivateFootnote: (@MainActor @Sendable (String) -> Void)?
    public var onOpenMedia: (@MainActor @Sendable (ArcaId, URL?) -> Void)?
    public var resolveBlobURL: (@MainActor @Sendable (Data, String) -> URL?)?

    public static let none = ArcaBlockActions()

    public init(
        onSelectHeading: (@MainActor @Sendable (ArcaId) -> Void)? = nil,
        onActivateLink: (@MainActor @Sendable (URL) -> Void)? = nil,
        onActivateMention: (@MainActor @Sendable (String, String?) -> Void)? = nil,
        onActivateFootnote: (@MainActor @Sendable (String) -> Void)? = nil,
        onOpenMedia: (@MainActor @Sendable (ArcaId, URL?) -> Void)? = nil,
        resolveBlobURL: (@MainActor @Sendable (Data, String) -> URL?)? = nil
    ) {
        self.onSelectHeading = onSelectHeading
        self.onActivateLink = onActivateLink
        self.onActivateMention = onActivateMention
        self.onActivateFootnote = onActivateFootnote
        self.onOpenMedia = onOpenMedia
        self.resolveBlobURL = resolveBlobURL
    }
}

// MARK: - Embedded & Thin Data Source Conformances

extension ArcaObservableDocument: ArcaBlockDataSource {
    public var observableDocument: ArcaObservableDocument? { self }

    public func blockSnapshot(id: ArcaId) -> ArcaBlockNodeSnapshot? {
        blocks[id].map(ArcaBlockNodeSnapshot.init(projection:))
    }

    public func textSnapshot(id: ArcaId) -> ArcaTextNodeSnapshot? {
        if let projection = texts[id] {
            return ArcaTextNodeSnapshot(projection: projection)
        }
        if let buffer = textBuffers[id] {
            return ArcaTextNodeSnapshot(id: id, visibleText: buffer.string)
        }
        return nil
    }

    public func slotChildren(parent: ArcaId, slot: String) -> [ArcaId] {
        blocks[parent]?.slotChildren[slot] ?? []
    }

    public func tableProjection(viewId: ArcaId) -> ArcaTableProjection? {
        if let cached = tableProjections[viewId] {
            return cached
        }
        return ArcaDatasetProjectionDeriver.tableProjection(
            viewId: viewId,
            blockLookup: { self.blockSnapshot(id: $0) }
        )
    }

    public func chartProjection(viewId: ArcaId) -> ArcaChartProjection? {
        if let cached = chartProjections[viewId] {
            return cached
        }
        return ArcaDatasetProjectionDeriver.chartProjection(
            viewId: viewId,
            blockLookup: { self.blockSnapshot(id: $0) }
        )
    }

    public func comments(forTextId textId: ArcaId) -> [ArcaCommentView] {
        comments.values
            .filter { $0.textId == textId }
            .sorted { $0.commentId.hex < $1.commentId.hex }
    }

    public func setBlockField(
        componentId: ArcaId,
        field: String,
        key: String?,
        value: ArcaMarkValue?
    ) async throws {
        let fieldValue: ArcaFieldValue = value.map(ArcaFieldValue.set) ?? .clear
        _ = try await transactHostStep(
            .setField(componentId: componentId, field: field, key: key, value: fieldValue)
        )
    }

    @_disfavoredOverload
    public func undo() async throws {
        let _: ArcaCommitOutcome? = try await self.undo()
    }

    @_disfavoredOverload
    public func redo() async throws {
        let _: ArcaCommitOutcome? = try await self.redo()
    }
}

extension ArcaThinDocumentStore: ArcaBlockDataSource {
    public var observableDocument: ArcaObservableDocument? { nil }

    public func blockSnapshot(id: ArcaId) -> ArcaBlockNodeSnapshot? {
        components[id].map(ArcaBlockNodeSnapshot.init(componentView:))
    }

    public func textSnapshot(id: ArcaId) -> ArcaTextNodeSnapshot? {
        texts[id].map(ArcaTextNodeSnapshot.init(textView:))
    }

    public func slotChildren(parent: ArcaId, slot: String) -> [ArcaId] {
        children(of: .slot(parent: parent, slot: slot))
    }

    public func tableProjection(viewId: ArcaId) -> ArcaTableProjection? {
        ArcaDatasetProjectionDeriver.tableProjection(
            viewId: viewId,
            blockLookup: { self.blockSnapshot(id: $0) }
        )
    }

    public func chartProjection(viewId: ArcaId) -> ArcaChartProjection? {
        ArcaDatasetProjectionDeriver.chartProjection(
            viewId: viewId,
            blockLookup: { self.blockSnapshot(id: $0) }
        )
    }

    public func comments(forTextId textId: ArcaId) -> [ArcaCommentView] {
        comments.values
            .filter { $0.textId == textId }
            .sorted { $0.commentId.hex < $1.commentId.hex }
    }

    public func setBlockField(
        componentId: ArcaId,
        field: String,
        key: String?,
        value: ArcaMarkValue?
    ) async throws {
        let fieldValue: ArcaFieldValue = value.map(ArcaFieldValue.set) ?? .clear
        _ = try await executeStep(
            .setField(componentId: componentId, field: field, key: key, value: fieldValue)
        )
    }

    @_disfavoredOverload
    public func undo() async throws {
        let _: ArcaThinClient.CommandOutcome = try await self.undo()
    }

    @_disfavoredOverload
    public func redo() async throws {
        let _: ArcaThinClient.CommandOutcome = try await self.redo()
    }
}
