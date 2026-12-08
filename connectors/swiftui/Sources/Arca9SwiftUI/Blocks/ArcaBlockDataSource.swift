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

    var tableCellAttributes: [String: ArcaMarkValue] {
        // The registry can admit noncanonical keys. Keep their case when indexing stored values.
        var attributes: [String: ArcaMarkValue] = [:]
        for entry in mapField("cell_attributes") {
            attributes[entry.key] = entry.value
        }
        return attributes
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

/// Ergonomic aliases matching the React/TypeScript block data source naming.
public typealias ArcaEmbeddedBlockDataSource = ArcaObservableDocument
public typealias ArcaThinBlockDataSource = ArcaThinDocumentStore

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

    // MARK: - Rich-Text & Atomic Block Command Primitives (v0.1.0-alpha.3)

    func setTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws

    func clearTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws

    @discardableResult
    func toggleTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue?,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws -> Bool

    func insertTextInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue,
        replaceEndScalar: UInt64?
    ) async throws

    func replaceTextUtf16Range(
        textId: ArcaId,
        startUtf16: Int,
        lengthUtf16: Int,
        insertedText: String,
        marks: [ArcaPendingMarkOp]
    ) async throws

    @discardableResult
    func createBlock(
        _ spec: ArcaBlockCreationSpec,
        placement: ArcaBlockPlacement
    ) async throws -> ArcaCreatedBlockResult

    @discardableResult
    func splitBlock(
        blockId: ArcaId,
        splitUtf16Offset: Int,
        forceParagraphExit: Bool
    ) async throws -> ArcaSplitBlockResult

    @discardableResult
    func mergeWithPreviousBlock(blockId: ArcaId) async throws -> ArcaMergeBlockResult

    @discardableResult
    func convertBlock(
        blockId: ArcaId,
        to target: ArcaBlockConversionTarget
    ) async throws -> ArcaCreatedBlockResult

    @discardableResult
    func applyMarkdownShortcut(
        blockId: ArcaId,
        match: ArcaMarkdownShortcutMatch
    ) async throws -> ArcaCreatedBlockResult

    func moveBlock(
        blockId: ArcaId,
        target: ArcaPlacementTarget,
        before: ArcaBlockRef,
        after: ArcaBlockRef
    ) async throws

    @discardableResult
    func moveBlockByDelta(blockId: ArcaId, delta: Int) async throws -> Bool

    @discardableResult
    func deleteBlock(blockId: ArcaId) async throws -> ArcaDeleteBlockResult

    @discardableResult
    func indentBlock(blockId: ArcaId, delta: Int) async throws -> Int

    @discardableResult
    func addTableRow(tableId: ArcaId, afterRowId: ArcaId?) async throws -> ArcaTableRowResult

    func deleteTableRow(tableId: ArcaId, rowId: ArcaId) async throws

    @discardableResult
    func addTableColumn(tableId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaTableColumnResult

    func deleteTableColumn(tableId: ArcaId, columnId: ArcaId) async throws

    @discardableResult
    func toggleTableHeaderRow(tableId: ArcaId, rowId: ArcaId) async throws -> Bool

    @discardableResult
    func addColumn(groupId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaColumnResult

    func deleteColumn(groupId: ArcaId, columnId: ArcaId) async throws
}

public extension ArcaBlockDataSource {
    func setBlockField(
        componentId: ArcaId,
        field: String,
        value: ArcaMarkValue?
    ) async throws {
        try await setBlockField(componentId: componentId, field: field, key: nil, value: value)
    }

    // Default unsupported stubs preserve source compatibility for read-only/mock conformers.
    func setTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws {
        throw ArcaError.conformanceFailure("setTextMark is not supported by this ArcaBlockDataSource")
    }

    func setTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue
    ) async throws {
        try await setTextMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            value: value,
            boundaryMode: nil
        )
    }

    func clearTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws {
        throw ArcaError.conformanceFailure("clearTextMark is not supported by this ArcaBlockDataSource")
    }

    func clearTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String
    ) async throws {
        try await clearTextMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            boundaryMode: nil
        )
    }

    @discardableResult
    func toggleTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue?,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws -> Bool {
        throw ArcaError.conformanceFailure("toggleTextMark is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func toggleTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue? = nil
    ) async throws -> Bool {
        try await toggleTextMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            value: value,
            boundaryMode: nil
        )
    }

    func insertTextInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue,
        replaceEndScalar: UInt64?
    ) async throws {
        throw ArcaError.conformanceFailure("insertTextInline is not supported by this ArcaBlockDataSource")
    }

    func insertTextInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue
    ) async throws {
        try await insertTextInline(
            textId: textId,
            scalarIndex: scalarIndex,
            kind: kind,
            value: value,
            replaceEndScalar: nil
        )
    }

    func replaceTextUtf16Range(
        textId: ArcaId,
        startUtf16: Int,
        lengthUtf16: Int,
        insertedText: String,
        marks: [ArcaPendingMarkOp]
    ) async throws {
        throw ArcaError.conformanceFailure("replaceTextUtf16Range is not supported by this ArcaBlockDataSource")
    }

    func replaceTextUtf16Range(
        textId: ArcaId,
        startUtf16: Int,
        lengthUtf16: Int,
        insertedText: String
    ) async throws {
        try await replaceTextUtf16Range(
            textId: textId,
            startUtf16: startUtf16,
            lengthUtf16: lengthUtf16,
            insertedText: insertedText,
            marks: []
        )
    }

    @discardableResult
    func createBlock(
        _ spec: ArcaBlockCreationSpec,
        placement: ArcaBlockPlacement
    ) async throws -> ArcaCreatedBlockResult {
        throw ArcaError.conformanceFailure("createBlock is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func createBlock(_ spec: ArcaBlockCreationSpec) async throws -> ArcaCreatedBlockResult {
        try await createBlock(spec, placement: .endOfRoot)
    }

    @discardableResult
    func splitBlock(
        blockId: ArcaId,
        splitUtf16Offset: Int,
        forceParagraphExit: Bool
    ) async throws -> ArcaSplitBlockResult {
        throw ArcaError.conformanceFailure("splitBlock is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func splitBlock(blockId: ArcaId, splitUtf16Offset: Int) async throws -> ArcaSplitBlockResult {
        try await splitBlock(blockId: blockId, splitUtf16Offset: splitUtf16Offset, forceParagraphExit: false)
    }

    @discardableResult
    func mergeWithPreviousBlock(blockId: ArcaId) async throws -> ArcaMergeBlockResult {
        throw ArcaError.conformanceFailure("mergeWithPreviousBlock is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func convertBlock(
        blockId: ArcaId,
        to target: ArcaBlockConversionTarget
    ) async throws -> ArcaCreatedBlockResult {
        throw ArcaError.conformanceFailure("convertBlock is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func applyMarkdownShortcut(
        blockId: ArcaId,
        match: ArcaMarkdownShortcutMatch
    ) async throws -> ArcaCreatedBlockResult {
        throw ArcaError.conformanceFailure("applyMarkdownShortcut is not supported by this ArcaBlockDataSource")
    }

    func moveBlock(
        blockId: ArcaId,
        target: ArcaPlacementTarget,
        before: ArcaBlockRef,
        after: ArcaBlockRef
    ) async throws {
        throw ArcaError.conformanceFailure("moveBlock is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func moveBlockByDelta(blockId: ArcaId, delta: Int) async throws -> Bool {
        throw ArcaError.conformanceFailure("moveBlockByDelta is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func deleteBlock(blockId: ArcaId) async throws -> ArcaDeleteBlockResult {
        throw ArcaError.conformanceFailure("deleteBlock is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func indentBlock(blockId: ArcaId, delta: Int) async throws -> Int {
        throw ArcaError.conformanceFailure("indentBlock is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func addTableRow(tableId: ArcaId, afterRowId: ArcaId?) async throws -> ArcaTableRowResult {
        throw ArcaError.conformanceFailure("addTableRow is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func addTableRow(tableId: ArcaId) async throws -> ArcaTableRowResult {
        try await addTableRow(tableId: tableId, afterRowId: nil)
    }

    func deleteTableRow(tableId: ArcaId, rowId: ArcaId) async throws {
        throw ArcaError.conformanceFailure("deleteTableRow is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func addTableColumn(tableId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaTableColumnResult {
        throw ArcaError.conformanceFailure("addTableColumn is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func addTableColumn(tableId: ArcaId) async throws -> ArcaTableColumnResult {
        try await addTableColumn(tableId: tableId, afterColumnId: nil)
    }

    func deleteTableColumn(tableId: ArcaId, columnId: ArcaId) async throws {
        throw ArcaError.conformanceFailure("deleteTableColumn is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func toggleTableHeaderRow(tableId: ArcaId, rowId: ArcaId) async throws -> Bool {
        throw ArcaError.conformanceFailure("toggleTableHeaderRow is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func addColumn(groupId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaColumnResult {
        throw ArcaError.conformanceFailure("addColumn is not supported by this ArcaBlockDataSource")
    }

    @discardableResult
    func addColumn(groupId: ArcaId) async throws -> ArcaColumnResult {
        try await addColumn(groupId: groupId, afterColumnId: nil)
    }

    func deleteColumn(groupId: ArcaId, columnId: ArcaId) async throws {
        throw ArcaError.conformanceFailure("deleteColumn is not supported by this ArcaBlockDataSource")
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

/// Resolution mode controlling which media URL sources an official media renderer
/// (`core.image`, `core.video`, `core.audio`, `core.file`, `core.media-embed`) may resolve
/// (`ADR-0023` Amd. 1, Wave B Item 3(b), Wave D Item 14, Addendum F).
///
/// Raw string values match TypeScript/React `ArcaMediaUrlMode` (`"allow-external"`,
/// `"resolved-only"`, `"asset-ref-only"`).
public enum ArcaMediaURLPolicyMode: String, Equatable, Hashable, Sendable {
    /// Resolves `asset_ref` via `resolveAssetURL`, then falls back to validated
    /// `url` / `source_url` / `blob.external_url`, then `resolveBlobURL(blob)`.
    case allowExternal = "allow-external"
    /// Resolves only via host resolvers `resolveAssetURL(asset_ref)` and
    /// `resolveBlobURL(blob)`; never falls back to `url`, `source_url`, or `blob.external_url`.
    case resolvedOnly = "resolved-only"
    /// Resolves strictly via `resolveAssetURL(asset_ref)`; never falls back to
    /// `url`, `source_url`, `blob.external_url`, or `resolveBlobURL(blob)`.
    case assetRefOnly = "asset-ref-only"
}

/// Policy controlling which media URL sources official media renderers may resolve, either
/// uniformly across all media blocks (`.allowExternal`, `.resolvedOnly`, `.assetRefOnly`) or
/// per component definition via `.perDefinition(default:byDefinition:)` (Addendum F).
///
/// Definition lookup checks exact `"<type_id>@<schema_version>"` first, then bare `"<type_id>"`,
/// falling back to `defaultMode`.
public struct ArcaMediaURLPolicy: Equatable, Hashable, Sendable {
    public var defaultMode: ArcaMediaURLPolicyMode
    public var byDefinition: [String: ArcaMediaURLPolicyMode]

    /// Raw string value of `defaultMode` (`"allow-external"`, `"resolved-only"`, `"asset-ref-only"`).
    public var rawValue: String { defaultMode.rawValue }

    public init(
        default defaultMode: ArcaMediaURLPolicyMode = .allowExternal,
        byDefinition: [String: ArcaMediaURLPolicyMode] = [:]
    ) {
        self.defaultMode = defaultMode
        self.byDefinition = byDefinition
    }

    /// Resolves `asset_ref`, then external `url`/`source_url`/`blob.external_url`, then `resolveBlobURL`.
    public static let allowExternal = ArcaMediaURLPolicy(default: .allowExternal)
    /// Resolves only through `resolveAssetURL` and `resolveBlobURL` (blocks external URLs).
    public static let resolvedOnly = ArcaMediaURLPolicy(default: .resolvedOnly)
    /// Resolves strictly through `resolveAssetURL(asset_ref)` for all media blocks.
    public static let assetRefOnly = ArcaMediaURLPolicy(default: .assetRefOnly)

    /// Creates a per-definition media URL policy (e.g., default `.assetRefOnly` while allowing
    /// `"core.video"` and `"core.media-embed"` to render third-party external players).
    public static func perDefinition(
        default defaultMode: ArcaMediaURLPolicyMode,
        byDefinition: [String: ArcaMediaURLPolicyMode]
    ) -> ArcaMediaURLPolicy {
        ArcaMediaURLPolicy(default: defaultMode, byDefinition: byDefinition)
    }

    /// Resolves the effective mode for a component definition, checking `"<typeId>@<schemaVersion>"`
    /// first, then `"<typeId>"`, then `defaultMode`.
    public func mode(forTypeId typeId: String, schemaVersion: UInt32? = nil) -> ArcaMediaURLPolicyMode {
        if let schemaVersion, let exact = byDefinition["\(typeId)@\(schemaVersion)"] {
            return exact
        }
        return byDefinition[typeId] ?? defaultMode
    }
}

/// Metadata passed to `ArcaBlockActions.resolveAssetURL` for official media blocks
/// (`ADR-0023` Amd. 1).
public struct ArcaAssetResolutionContext: Equatable, Hashable, Sendable {
    public let blockId: ArcaId
    public let typeId: String
    public let fieldName: String
    public let mediaType: String?

    public init(
        blockId: ArcaId,
        typeId: String,
        fieldName: String = "asset_ref",
        mediaType: String? = nil
    ) {
        self.blockId = blockId
        self.typeId = typeId
        self.fieldName = fieldName
        self.mediaType = mediaType
    }
}

/// Allowlisted external embed providers for `core.video` and `core.media-embed` (`0.1.0-alpha.5` Item 1).
public enum ArcaEmbedProviderId: String, CaseIterable, Equatable, Hashable, Sendable {
    case youtube = "youtube"
    case vimeo = "vimeo"
    case loom = "loom"
    case figma = "figma"
}

/// Resolved external embed player metadata produced by `resolveArcaEmbedPlayer` (`0.1.0-alpha.5` Item 1).
public struct ArcaResolvedEmbedPlayer: Equatable, Hashable, Sendable {
    public let provider: ArcaEmbedProviderId
    public let embedURL: URL
    public let title: String
    public let aspectRatio: CGFloat

    public init(
        provider: ArcaEmbedProviderId,
        embedURL: URL,
        title: String,
        aspectRatio: CGFloat = 16.0 / 9.0
    ) {
        self.provider = provider
        self.embedURL = embedURL
        self.title = title
        self.aspectRatio = aspectRatio
    }
}

/// Resolves an external URL for `core.video` / `core.media-embed` to an allowlisted embed player URL
/// (`youtube`, `vimeo`, `loom`, `figma`), or returns `nil` when unrecognized or not in `allowedProviders`.
public func resolveArcaEmbedPlayer(
    url rawURL: URL,
    allowedProviders: [ArcaEmbedProviderId] = ArcaEmbedProviderId.allCases
) -> ArcaResolvedEmbedPlayer? {
    guard let components = URLComponents(url: rawURL, resolvingAgainstBaseURL: false),
          let scheme = components.scheme?.lowercased(),
          (scheme == "http" || scheme == "https"),
          let host = components.host?.lowercased(),
          !host.isEmpty else {
        return nil
    }
    let allowedSet = Set(allowedProviders)
    let segments = rawURL.pathComponents.filter { $0 != "/" && !$0.isEmpty }
    let queryItems = components.queryItems ?? []
    let queryValue: (String) -> String? = { name in
        queryItems.first(where: { $0.name == name })?.value
    }

    func isSafeVideoToken(_ value: String) -> Bool {
        guard !value.isEmpty, value.count <= 64 else { return false }
        return value.unicodeScalars.allSatisfy { s in
            (s >= "a" && s <= "z") || (s >= "A" && s <= "Z") || (s >= "0" && s <= "9") || s == "_" || s == "-"
        }
    }

    // YouTube: youtube.com/watch?v=, youtu.be/<id>, youtube.com/shorts/<id>, youtube.com/embed/<id>
    if allowedSet.contains(.youtube) {
        var videoId: String?
        if host == "youtu.be" || host == "www.youtu.be" {
            videoId = segments.first
        } else if host == "youtube.com" || host == "www.youtube.com" || host == "m.youtube.com" || host == "youtube-nocookie.com" || host == "www.youtube-nocookie.com" {
            if segments.first == "watch" {
                videoId = queryValue("v")
            } else if segments.count >= 2 && (segments[0] == "embed" || segments[0] == "shorts" || segments[0] == "live") {
                videoId = segments[1]
            }
        }
        if let id = videoId, isSafeVideoToken(id),
           let embedURL = URL(string: "https://www.youtube-nocookie.com/embed/\(id)") {
            return ArcaResolvedEmbedPlayer(
                provider: .youtube,
                embedURL: embedURL,
                title: "YouTube video",
                aspectRatio: 16.0 / 9.0
            )
        }
    }

    // Vimeo: vimeo.com/<digits>, player.vimeo.com/video/<digits>
    if allowedSet.contains(.vimeo) {
        var vimeoId: String?
        if host == "vimeo.com" || host == "www.vimeo.com" {
            vimeoId = segments.first(where: { !$0.isEmpty && $0.allSatisfy(\.isNumber) })
        } else if host == "player.vimeo.com", segments.count >= 2, segments[0] == "video",
                  segments[1].allSatisfy(\.isNumber) {
            vimeoId = segments[1]
        }
        if let id = vimeoId, !id.isEmpty, id.count <= 32,
           let embedURL = URL(string: "https://player.vimeo.com/video/\(id)") {
            return ArcaResolvedEmbedPlayer(
                provider: .vimeo,
                embedURL: embedURL,
                title: "Vimeo video",
                aspectRatio: 16.0 / 9.0
            )
        }
    }

    // Loom: loom.com/share/<id>, loom.com/embed/<id>
    if allowedSet.contains(.loom), (host == "loom.com" || host == "www.loom.com") {
        if segments.count >= 2 && (segments[0] == "share" || segments[0] == "embed") && isSafeVideoToken(segments[1]),
           let embedURL = URL(string: "https://www.loom.com/embed/\(segments[1])") {
            return ArcaResolvedEmbedPlayer(
                provider: .loom,
                embedURL: embedURL,
                title: "Loom video",
                aspectRatio: 16.0 / 9.0
            )
        }
    }

    // Figma: figma.com/file|design|proto|board|deck|slides|embed/...
    if allowedSet.contains(.figma), (host == "figma.com" || host == "www.figma.com" || host == "embed.figma.com") {
        if host == "embed.figma.com" {
            return ArcaResolvedEmbedPlayer(
                provider: .figma,
                embedURL: rawURL,
                title: "Figma embed",
                aspectRatio: 16.0 / 10.0
            )
        }
        if segments.first == "embed", let inner = queryValue("url"), !inner.isEmpty {
            return ArcaResolvedEmbedPlayer(
                provider: .figma,
                embedURL: rawURL,
                title: "Figma embed",
                aspectRatio: 16.0 / 10.0
            )
        }
        let validFigmaRoots: Set<String> = ["file", "design", "proto", "board", "deck", "slides"]
        if let first = segments.first, validFigmaRoots.contains(first),
           let encoded = rawURL.absoluteString.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed),
           let embedURL = URL(string: "https://www.figma.com/embed?embed_host=arca9&url=\(encoded)") {
            return ArcaResolvedEmbedPlayer(
                provider: .figma,
                embedURL: embedURL,
                title: "Figma embed",
                aspectRatio: 16.0 / 10.0
            )
        }
    }

    return nil
}

/// Host-supplied interactive callbacks invoked by block and rich-text renderers.
public struct ArcaBlockActions: Sendable {
    public var onSelectHeading: (@MainActor @Sendable (ArcaId) -> Void)?
    public var onActivateLink: (@MainActor @Sendable (URL) -> Void)?
    public var onActivateMention: (@MainActor @Sendable (String, String?) -> Void)?
    public var onActivateFootnote: (@MainActor @Sendable (String) -> Void)?
    public var onOpenMedia: (@MainActor @Sendable (ArcaId, URL?) -> Void)?
    public var resolveBlobURL: (@MainActor @Sendable (Data, String) -> URL?)?
    public var resolveAssetURL: (@MainActor @Sendable (String, ArcaAssetResolutionContext) -> URL?)?
    public var mediaUrlPolicy: ArcaMediaURLPolicy?
    /// Allowlisted external embed providers for `core.video` and `core.media-embed` (defaults to all 4 when `nil`).
    public var allowedEmbedProviders: [ArcaEmbedProviderId]?

    // Headless editor host hooks (v0.1.0-alpha.3)
    public var onSelectionChange: (@MainActor @Sendable (ArcaEditorSelectionState?) -> Void)?
    public var onSlashTrigger: (@MainActor @Sendable (ArcaSlashTriggerEvent?) -> Void)?
    public var onMentionTrigger: (@MainActor @Sendable (ArcaMentionTriggerEvent?) -> Void)?
    public var onPasteFiles: (@MainActor @Sendable ([URL], ArcaBlockPasteLocation) async -> Bool)?
    public var onPasteUrl: (@MainActor @Sendable (URL, ArcaBlockPasteLocation) async -> Bool)?
    public var onBeforeBlockDelete: (@MainActor @Sendable (ArcaId) -> Bool)?

    /// Effective media URL policy, defaulting to `.allowExternal` when `mediaUrlPolicy` is `nil`.
    public var effectiveMediaUrlPolicy: ArcaMediaURLPolicy {
        mediaUrlPolicy ?? .allowExternal
    }

    /// Effective allowlisted embed providers, defaulting to YouTube, Vimeo, Loom, and Figma.
    public var effectiveAllowedEmbedProviders: [ArcaEmbedProviderId] {
        allowedEmbedProviders ?? ArcaEmbedProviderId.allCases
    }

    public static let none = ArcaBlockActions()

    public init(
        onSelectHeading: (@MainActor @Sendable (ArcaId) -> Void)? = nil,
        onActivateLink: (@MainActor @Sendable (URL) -> Void)? = nil,
        onActivateMention: (@MainActor @Sendable (String, String?) -> Void)? = nil,
        onActivateFootnote: (@MainActor @Sendable (String) -> Void)? = nil,
        onOpenMedia: (@MainActor @Sendable (ArcaId, URL?) -> Void)? = nil,
        resolveBlobURL: (@MainActor @Sendable (Data, String) -> URL?)? = nil,
        onSelectionChange: (@MainActor @Sendable (ArcaEditorSelectionState?) -> Void)? = nil,
        onSlashTrigger: (@MainActor @Sendable (ArcaSlashTriggerEvent?) -> Void)? = nil,
        onMentionTrigger: (@MainActor @Sendable (ArcaMentionTriggerEvent?) -> Void)? = nil,
        onPasteFiles: (@MainActor @Sendable ([URL], ArcaBlockPasteLocation) async -> Bool)? = nil,
        onPasteUrl: (@MainActor @Sendable (URL, ArcaBlockPasteLocation) async -> Bool)? = nil,
        onBeforeBlockDelete: (@MainActor @Sendable (ArcaId) -> Bool)? = nil,
        resolveAssetURL: (@MainActor @Sendable (String, ArcaAssetResolutionContext) -> URL?)? = nil,
        mediaUrlPolicy: ArcaMediaURLPolicy? = nil,
        allowedEmbedProviders: [ArcaEmbedProviderId]? = nil
    ) {
        self.onSelectHeading = onSelectHeading
        self.onActivateLink = onActivateLink
        self.onActivateMention = onActivateMention
        self.onActivateFootnote = onActivateFootnote
        self.onOpenMedia = onOpenMedia
        self.resolveBlobURL = resolveBlobURL
        self.resolveAssetURL = resolveAssetURL
        self.mediaUrlPolicy = mediaUrlPolicy
        self.allowedEmbedProviders = allowedEmbedProviders
        self.onSelectionChange = onSelectionChange
        self.onSlashTrigger = onSlashTrigger
        self.onMentionTrigger = onMentionTrigger
        self.onPasteFiles = onPasteFiles
        self.onPasteUrl = onPasteUrl
        self.onBeforeBlockDelete = onBeforeBlockDelete
    }
}

// MARK: - Shared Pure Step Builders & Tree Lookups

internal enum ArcaBlockSyncFactory {
    static func createBlock(
        runtime: ArcaRuntimeHandle,
        tx: UInt64,
        keys: [ArcaRegistryKey],
        spec: ArcaBlockCreationSpec,
        placement: ArcaResolvedPlacement,
        copyFromText: ArcaTextNodeSnapshot? = nil,
        copyStartScalar: UInt64 = 0
    ) throws -> ArcaCreatedBlockResult {
        try ArcaBlockOpsSupport.createBlockInSyncTx(
            runtime: runtime,
            tx: tx,
            keys: keys,
            spec: spec,
            placement: placement,
            copyFromText: copyFromText,
            copyStartScalar: copyStartScalar
        )
    }

    static func inPlaceConvertSteps(
        block: ArcaBlockNodeSnapshot,
        target: ArcaBlockConversionTarget
    ) -> [ArcaHostStepCommand] {
        ArcaBlockOpsSupport.buildInPlaceConvertSteps(block: block, target: target)
    }
}

private enum ArcaBlockOpsSupport {
    static func requireCreatedComponent(
        _ created: [ArcaCreatedIdentity],
        label: String
    ) throws -> (componentId: ArcaId, textId: ArcaId?) {
        guard let comp = created.first(where: { $0.kind == .component }) else {
            throw ArcaError.conformanceFailure("Failed to create \(label) component")
        }
        let text = created.first(where: { $0.kind == .text })?.id
        return (componentId: comp.id, textId: text)
    }

    static func findFirstOwnedTextInSubtree(
        blockId: ArcaId,
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?,
        slotLookup: (ArcaId, String) -> [ArcaId]
    ) -> (blockId: ArcaId, textId: ArcaId)? {
        var visited: Set<ArcaId> = []
        var queue: [ArcaId] = [blockId]
        var idx = 0
        while idx < queue.count {
            let cid = queue[idx]
            idx += 1
            guard visited.insert(cid).inserted, let block = blockLookup(cid) else { continue }
            if let direct = block.primaryOwnedTextId {
                return (blockId: cid, textId: direct)
            }
            for slotName in block.sortedSlotNames {
                for childId in slotLookup(cid, slotName) where !visited.contains(childId) {
                    queue.append(childId)
                }
            }
        }
        return nil
    }

    static func buildReplaceTextSteps(
        textId: ArcaId,
        currentVisibleText: String,
        startUtf16: Int,
        lengthUtf16: Int,
        insertedText: String,
        marks: [ArcaPendingMarkOp]
    ) -> [ArcaHostStepCommand] {
        let clampedStart = max(0, min(startUtf16, currentVisibleText.utf16.count))
        let clampedEnd = max(clampedStart, min(startUtf16 + max(0, lengthUtf16), currentVisibleText.utf16.count))
        let startScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(in: currentVisibleText, utf16Offset: clampedStart)
        let endScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(in: currentVisibleText, utf16Offset: clampedEnd)
        let insertedScalars = UInt64(insertedText.unicodeScalars.count)

        var steps: [ArcaHostStepCommand] = []
        if endScalar > startScalar {
            steps.append(.deleteText(textId: textId, startScalar: startScalar, endScalar: endScalar))
        }
        if !insertedText.isEmpty {
            steps.append(.insertText(textId: textId, scalarIndex: startScalar, text: insertedText))
            for op in marks {
                let relStart = min(insertedScalars, op.startOffsetScalar ?? 0)
                let relEnd = max(relStart, min(insertedScalars, op.endOffsetScalar ?? insertedScalars))
                guard relEnd > relStart else { continue }
                let canonicalKey = ArcaEditorCommands.normalizeMarkKey(op.key)
                let boundary = op.boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                if let val = op.value {
                    steps.append(
                        .setMark(
                            textId: textId,
                            startScalar: startScalar + relStart,
                            endScalar: startScalar + relEnd,
                            key: canonicalKey,
                            value: ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: val),
                            boundary: boundary
                        )
                    )
                } else {
                    steps.append(
                        .clearMark(
                            textId: textId,
                            startScalar: startScalar + relStart,
                            endScalar: startScalar + relEnd,
                            key: canonicalKey,
                            boundary: boundary
                        )
                    )
                }
            }
        }
        return steps
    }

    static func buildClearListSteps(for block: ArcaBlockNodeSnapshot) -> [ArcaHostStepCommand] {
        var steps: [ArcaHostStepCommand] = [
            .setField(componentId: block.id, field: "list_type", key: nil, value: .clear)
        ]
        for f in ["checked", "list_id", "list_style"] where block.fieldValue(f) != nil {
            steps.append(.setField(componentId: block.id, field: f, key: nil, value: .clear))
        }
        return steps
    }

    static func buildInPlaceConvertSteps(
        block: ArcaBlockNodeSnapshot,
        target: ArcaBlockConversionTarget
    ) -> [ArcaHostStepCommand] {
        var steps: [ArcaHostStepCommand] = []
        let targetTypeId = ArcaEditorCommands.blockTypeId(for: target)

        if targetTypeId == "core.paragraph" {
            var nextListType: ArcaListKind? = nil
            var nextChecked: Bool? = nil
            var explicitIndent: Int? = nil

            switch target {
            case .bulletedList(_, let indent, _, _):
                nextListType = .bulleted
                if indent > 0 { explicitIndent = indent }
            case .numberedList(_, let indent, _, _):
                nextListType = .numbered
                if indent > 0 { explicitIndent = indent }
            case .taskList(let checked, _, let indent, _, _):
                nextListType = .task
                nextChecked = checked
                if indent > 0 { explicitIndent = indent }
            case .paragraph(_, let listType, let checked, let indent, _, _, _):
                nextListType = listType
                nextChecked = (listType == .task) ? (checked ?? false) : nil
                if indent > 0 { explicitIndent = indent }
            default:
                break
            }

            steps.append(
                .setField(
                    componentId: block.id,
                    field: "list_type",
                    key: nil,
                    value: nextListType.map { .set(.text($0.rawValue)) } ?? .clear
                )
            )
            if let nextChecked {
                steps.append(.setField(componentId: block.id, field: "checked", key: nil, value: .set(.bool(nextChecked))))
            } else if block.fieldValue("checked") != nil {
                steps.append(.setField(componentId: block.id, field: "checked", key: nil, value: .clear))
            }
            if let explicitIndent {
                let clamped = min(8, max(0, explicitIndent))
                steps.append(
                    .setField(
                        componentId: block.id,
                        field: "indent",
                        key: nil,
                        value: clamped > 0 ? .set(.int(Int64(clamped))) : .clear
                    )
                )
            }
        } else if targetTypeId == "core.heading", case .heading(let level, _, _, _, _) = target {
            steps.append(
                .setField(
                    componentId: block.id,
                    field: "level",
                    key: nil,
                    value: .set(.int(Int64(min(6, max(1, level)))))
                )
            )
        } else if targetTypeId == "core.callout", case let .callout(icon, tone, bg, _) = target {
            if let icon {
                steps.append(.setField(componentId: block.id, field: "icon", key: nil, value: icon.isEmpty ? .clear : .set(.text(icon))))
            }
            if let tone {
                steps.append(.setField(componentId: block.id, field: "variant", key: nil, value: tone.isEmpty ? .clear : .set(.text(tone))))
            }
            if let bg {
                steps.append(.setField(componentId: block.id, field: "background_color", key: nil, value: bg.isEmpty ? .clear : .set(.text(bg))))
            }
        } else if targetTypeId == "core.code-block", case let .codeBlock(language, _) = target {
            if let language {
                steps.append(.setField(componentId: block.id, field: "language", key: nil, value: language.isEmpty ? .clear : .set(.text(language))))
            }
        }
        return steps
    }

    static func resolveInsertAfterNeighbors(
        siblings: [ArcaId],
        afterId: ArcaId?
    ) -> (before: ArcaBlockRef, after: ArcaBlockRef) {
        if let afterId, let idx = siblings.firstIndex(of: afterId) {
            let next = (idx + 1 < siblings.count) ? siblings[idx + 1] : nil
            return (.component(afterId), next.map(ArcaBlockRef.component) ?? .end)
        }
        return (siblings.last.map(ArcaBlockRef.component) ?? .start, .end)
    }

    /// Synchronous single-transaction `createBlock` executed inside `ArcaRuntimeHandle` (`ArcaObservableDocument`).
    static func createBlockInSyncTx(
        runtime: ArcaRuntimeHandle,
        tx: UInt64,
        keys: [ArcaRegistryKey],
        spec: ArcaBlockCreationSpec,
        placement: ArcaResolvedPlacement,
        copyFromText: ArcaTextNodeSnapshot?,
        copyStartScalar: UInt64 = 0
    ) throws -> ArcaCreatedBlockResult {
        let typeId = ArcaEditorCommands.blockTypeId(for: spec)
        let schemaVersion: UInt32
        let explicitHash: ArcaStateHash?
        if case let .custom(_, sv, hash, _, _, _) = spec {
            schemaVersion = sv
            explicitHash = hash
        } else {
            schemaVersion = 1
            explicitHash = nil
        }

        func exec(_ step: ArcaHostStepCommand) throws -> [ArcaCreatedIdentity] {
            try runtime.executeHostStep(txHandle: tx, step).created
        }

        func copyOrInsertText(destTextId: ArcaId, fallbackText: String, policy: ArcaBlockTextPolicy) throws {
            if let source = copyFromText {
                let total = UInt64(source.visibleText.unicodeScalars.count)
                if copyStartScalar < total {
                    let steps = ArcaEditorCommands.buildRichTextCopySteps(
                        from: source,
                        sliceStartScalar: copyStartScalar,
                        sliceEndScalar: total,
                        destinationTextId: destTextId,
                        destinationBaseScalar: 0,
                        policy: policy
                    )
                    for step in steps { _ = try exec(step) }
                    return
                }
            }
            if !fallbackText.isEmpty {
                _ = try exec(.insertText(textId: destTextId, scalarIndex: 0, text: fallbackText))
            }
        }

        switch spec {
        case .blockquote, .callout, .footnoteDefinition:
            let containerDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: typeId, schemaVersion: schemaVersion)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
            let container = try requireCreatedComponent(
                try exec(.createComponent(definition: containerDef, initialFields: ArcaEditorCommands.initialFields(for: spec), references: [])),
                label: typeId
            )
            let para = try requireCreatedComponent(
                try exec(.createComponent(definition: paraDef, initialFields: [], references: [])),
                label: "core.paragraph"
            )
            _ = try exec(.place(kind: .attach, componentId: container.componentId, target: placement.target, before: placement.before, after: placement.after))
            _ = try exec(.place(kind: .attach, componentId: para.componentId, target: .slot(parent: container.componentId, slot: "content"), before: .start, after: .end))
            if let childTextId = para.textId {
                try copyOrInsertText(destTextId: childTextId, fallbackText: ArcaEditorCommands.initialText(for: spec), policy: .rich)
            }
            return ArcaCreatedBlockResult(blockId: container.componentId, textId: para.textId, childBlockIds: [para.componentId])

        case let .details(summaryText, contentText):
            let detailsDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.details", schemaVersion: 1)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
            let details = try requireCreatedComponent(
                try exec(.createComponent(definition: detailsDef, initialFields: [], references: [])),
                label: "core.details"
            )
            let summary = try requireCreatedComponent(
                try exec(.createComponent(definition: paraDef, initialFields: [], references: [])),
                label: "core.paragraph"
            )
            let content = try requireCreatedComponent(
                try exec(.createComponent(definition: paraDef, initialFields: [], references: [])),
                label: "core.paragraph"
            )
            _ = try exec(.place(kind: .attach, componentId: details.componentId, target: placement.target, before: placement.before, after: placement.after))
            _ = try exec(.place(kind: .attach, componentId: summary.componentId, target: .slot(parent: details.componentId, slot: "summary"), before: .start, after: .end))
            _ = try exec(.place(kind: .attach, componentId: content.componentId, target: .slot(parent: details.componentId, slot: "content"), before: .start, after: .end))
            if let summaryTextId = summary.textId {
                try copyOrInsertText(destTextId: summaryTextId, fallbackText: summaryText, policy: .rich)
            }
            if let contentTextId = content.textId, !contentText.isEmpty {
                _ = try exec(.insertText(textId: contentTextId, scalarIndex: 0, text: contentText))
            }
            return ArcaCreatedBlockResult(
                blockId: details.componentId,
                textId: summary.textId,
                secondaryTextId: content.textId,
                childBlockIds: [summary.componentId, content.componentId]
            )

        case let .columnGroup(columnCount, widths):
            let count = max(1, min(6, columnCount))
            let groupDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.column-group", schemaVersion: 1)
            let colDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.column", schemaVersion: 1)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
            let group = try requireCreatedComponent(
                try exec(.createComponent(definition: groupDef, initialFields: [], references: [])),
                label: "core.column-group"
            )
            _ = try exec(.place(kind: .attach, componentId: group.componentId, target: placement.target, before: placement.before, after: placement.after))

            var colIds: [ArcaId] = []
            var firstTextId: ArcaId? = nil
            var prevCol: ArcaBlockRef = .start
            for i in 0..<count {
                let explicitWidth = (widths != nil && i < widths!.count) ? widths![i] : nil
                let widthStr = ArcaEditorCommands.formatColumnWidthPercent(count: count, explicit: explicitWidth)
                let col = try requireCreatedComponent(
                    try exec(.createComponent(definition: colDef, initialFields: [("width", .text(widthStr))], references: [])),
                    label: "core.column"
                )
                let para = try requireCreatedComponent(
                    try exec(.createComponent(definition: paraDef, initialFields: [], references: [])),
                    label: "core.paragraph"
                )
                _ = try exec(.place(kind: .attach, componentId: col.componentId, target: .slot(parent: group.componentId, slot: "columns"), before: prevCol, after: .end))
                _ = try exec(.place(kind: .attach, componentId: para.componentId, target: .slot(parent: col.componentId, slot: "content"), before: .start, after: .end))
                if i == 0, let textId = para.textId {
                    firstTextId = textId
                    try copyOrInsertText(destTextId: textId, fallbackText: "", policy: .rich)
                }
                colIds.append(col.componentId)
                prevCol = .component(col.componentId)
            }
            return ArcaCreatedBlockResult(blockId: group.componentId, textId: firstTextId, childBlockIds: colIds)

        case let .table(rows, columns, hasHeaderRow):
            let rowCount = max(1, min(50, rows))
            let colCount = max(1, min(12, columns))
            let tableDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table", schemaVersion: 1)
            let colDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table-column", schemaVersion: 1)
            let rowDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table-row", schemaVersion: 1)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)

            let table = try requireCreatedComponent(
                try exec(.createComponent(definition: tableDef, initialFields: [], references: [])),
                label: "core.table"
            )
            _ = try exec(.place(kind: .attach, componentId: table.componentId, target: placement.target, before: placement.before, after: placement.after))

            var colIds: [ArcaId] = []
            var prevCol: ArcaBlockRef = .start
            for _ in 0..<colCount {
                let col = try requireCreatedComponent(
                    try exec(.createComponent(definition: colDef, initialFields: [], references: [])),
                    label: "core.table-column"
                )
                _ = try exec(.place(kind: .attach, componentId: col.componentId, target: .slot(parent: table.componentId, slot: "columns"), before: prevCol, after: .end))
                colIds.append(col.componentId)
                prevCol = .component(col.componentId)
            }

            var rowIds: [ArcaId] = []
            var firstCellTextId: ArcaId? = nil
            var prevRow: ArcaBlockRef = .start
            for r in 0..<rowCount {
                let row = try requireCreatedComponent(
                    try exec(.createComponent(definition: rowDef, initialFields: [], references: [])),
                    label: "core.table-row"
                )
                _ = try exec(.place(kind: .attach, componentId: row.componentId, target: .slot(parent: table.componentId, slot: "rows"), before: prevRow, after: .end))
                for (cIdx, colId) in colIds.enumerated() {
                    let para = try requireCreatedComponent(
                        try exec(.createComponent(definition: paraDef, initialFields: [], references: [])),
                        label: "core.paragraph"
                    )
                    _ = try exec(.place(kind: .attach, componentId: para.componentId, target: .slot(parent: row.componentId, slot: "cell:\(colId.hex)"), before: .start, after: .end))
                    if r == 0 && hasHeaderRow {
                        _ = try exec(
                            .setField(
                                componentId: row.componentId,
                                field: "cell_attributes",
                                key: colId.hex,
                                value: .set(.map([("header", .bool(true))]))
                            )
                        )
                    }
                    if r == 0 && cIdx == 0, let tid = para.textId {
                        firstCellTextId = tid
                        try copyOrInsertText(destTextId: tid, fallbackText: "", policy: .rich)
                    }
                }
                rowIds.append(row.componentId)
                prevRow = .component(row.componentId)
            }
            return ArcaCreatedBlockResult(blockId: table.componentId, textId: firstCellTextId, childBlockIds: rowIds)

        default:
            let def = try ArcaEditorCommands.resolveDefinition(
                keys: keys,
                typeId: typeId,
                schemaVersion: schemaVersion,
                explicitHash: explicitHash
            )
            let references: [(String, ArcaComponentReference)]
            if case let .custom(_, _, _, _, refs, _) = spec {
                references = refs
            } else {
                references = []
            }
            let created = try requireCreatedComponent(
                try exec(.createComponent(definition: def, initialFields: ArcaEditorCommands.initialFields(for: spec), references: references)),
                label: typeId
            )
            _ = try exec(.place(kind: .attach, componentId: created.componentId, target: placement.target, before: placement.before, after: placement.after))
            if let textId = created.textId {
                try copyOrInsertText(
                    destTextId: textId,
                    fallbackText: ArcaEditorCommands.initialText(for: spec),
                    policy: ArcaEditorCommands.textPolicy(forBlockType: typeId)
                )
            }
            return ArcaCreatedBlockResult(blockId: created.componentId, textId: created.textId)
        }
    }

    /// Async shared-`undoGroup` `createBlock` executed on `ArcaThinDocumentStore`.
    @MainActor
    static func createBlockInThinStore(
        store: ArcaThinDocumentStore,
        keys: [ArcaRegistryKey],
        spec: ArcaBlockCreationSpec,
        placement: ArcaResolvedPlacement,
        copyFromText: ArcaTextNodeSnapshot?,
        copyStartScalar: UInt64 = 0,
        undoGroup: String
    ) async throws -> ArcaCreatedBlockResult {
        let typeId = ArcaEditorCommands.blockTypeId(for: spec)
        let schemaVersion: UInt32
        let explicitHash: ArcaStateHash?
        if case let .custom(_, sv, hash, _, _, _) = spec {
            schemaVersion = sv
            explicitHash = hash
        } else {
            schemaVersion = 1
            explicitHash = nil
        }

        func createStep(_ step: ArcaHostStepCommand, label: String) async throws -> (componentId: ArcaId, textId: ArcaId?) {
            let outcome = try await store.executeStep(step, undoable: true, undoGroup: undoGroup)
            return try requireCreatedComponent(outcome.created, label: label)
        }

        func textCopySteps(destTextId: ArcaId, fallbackText: String, policy: ArcaBlockTextPolicy) -> [ArcaHostStepCommand] {
            if let source = copyFromText {
                let total = UInt64(source.visibleText.unicodeScalars.count)
                if copyStartScalar < total {
                    return ArcaEditorCommands.buildRichTextCopySteps(
                        from: source,
                        sliceStartScalar: copyStartScalar,
                        sliceEndScalar: total,
                        destinationTextId: destTextId,
                        destinationBaseScalar: 0,
                        policy: policy
                    )
                }
            }
            if !fallbackText.isEmpty {
                return [.insertText(textId: destTextId, scalarIndex: 0, text: fallbackText)]
            }
            return []
        }

        switch spec {
        case .blockquote, .callout, .footnoteDefinition:
            let containerDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: typeId, schemaVersion: schemaVersion)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
            let container = try await createStep(
                .createComponent(definition: containerDef, initialFields: ArcaEditorCommands.initialFields(for: spec), references: []),
                label: typeId
            )
            let para = try await createStep(
                .createComponent(definition: paraDef, initialFields: [], references: []),
                label: "core.paragraph"
            )
            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: container.componentId, target: placement.target, before: placement.before, after: placement.after),
                .place(kind: .attach, componentId: para.componentId, target: .slot(parent: container.componentId, slot: "content"), before: .start, after: .end),
            ]
            if let childTextId = para.textId {
                post.append(contentsOf: textCopySteps(destTextId: childTextId, fallbackText: ArcaEditorCommands.initialText(for: spec), policy: .rich))
            }
            _ = try await store.executeTransaction(post, undoable: true, undoGroup: undoGroup)
            return ArcaCreatedBlockResult(blockId: container.componentId, textId: para.textId, childBlockIds: [para.componentId])

        case let .details(summaryText, contentText):
            let detailsDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.details", schemaVersion: 1)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
            let details = try await createStep(.createComponent(definition: detailsDef, initialFields: [], references: []), label: "core.details")
            let summary = try await createStep(.createComponent(definition: paraDef, initialFields: [], references: []), label: "core.paragraph")
            let content = try await createStep(.createComponent(definition: paraDef, initialFields: [], references: []), label: "core.paragraph")
            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: details.componentId, target: placement.target, before: placement.before, after: placement.after),
                .place(kind: .attach, componentId: summary.componentId, target: .slot(parent: details.componentId, slot: "summary"), before: .start, after: .end),
                .place(kind: .attach, componentId: content.componentId, target: .slot(parent: details.componentId, slot: "content"), before: .start, after: .end),
            ]
            if let summaryTextId = summary.textId {
                post.append(contentsOf: textCopySteps(destTextId: summaryTextId, fallbackText: summaryText, policy: .rich))
            }
            if let contentTextId = content.textId, !contentText.isEmpty {
                post.append(.insertText(textId: contentTextId, scalarIndex: 0, text: contentText))
            }
            _ = try await store.executeTransaction(post, undoable: true, undoGroup: undoGroup)
            return ArcaCreatedBlockResult(
                blockId: details.componentId,
                textId: summary.textId,
                secondaryTextId: content.textId,
                childBlockIds: [summary.componentId, content.componentId]
            )

        case let .columnGroup(columnCount, widths):
            let count = max(1, min(6, columnCount))
            let groupDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.column-group", schemaVersion: 1)
            let colDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.column", schemaVersion: 1)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
            let group = try await createStep(.createComponent(definition: groupDef, initialFields: [], references: []), label: "core.column-group")

            var pairs: [(colId: ArcaId, paraId: ArcaId, textId: ArcaId?)] = []
            for i in 0..<count {
                let explicitWidth = (widths != nil && i < widths!.count) ? widths![i] : nil
                let widthStr = ArcaEditorCommands.formatColumnWidthPercent(count: count, explicit: explicitWidth)
                let col = try await createStep(.createComponent(definition: colDef, initialFields: [("width", .text(widthStr))], references: []), label: "core.column")
                let para = try await createStep(.createComponent(definition: paraDef, initialFields: [], references: []), label: "core.paragraph")
                pairs.append((col.componentId, para.componentId, para.textId))
            }
            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: group.componentId, target: placement.target, before: placement.before, after: placement.after)
            ]
            var prevCol: ArcaBlockRef = .start
            for pair in pairs {
                post.append(.place(kind: .attach, componentId: pair.colId, target: .slot(parent: group.componentId, slot: "columns"), before: prevCol, after: .end))
                post.append(.place(kind: .attach, componentId: pair.paraId, target: .slot(parent: pair.colId, slot: "content"), before: .start, after: .end))
                prevCol = .component(pair.colId)
            }
            if let firstTextId = pairs.first?.textId {
                post.append(contentsOf: textCopySteps(destTextId: firstTextId, fallbackText: "", policy: .rich))
            }
            _ = try await store.executeTransaction(post, undoable: true, undoGroup: undoGroup)
            return ArcaCreatedBlockResult(blockId: group.componentId, textId: pairs.first?.textId, childBlockIds: pairs.map(\.colId))

        case let .table(rows, columns, hasHeaderRow):
            let rowCount = max(1, min(50, rows))
            let colCount = max(1, min(12, columns))
            let tableDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table", schemaVersion: 1)
            let colDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table-column", schemaVersion: 1)
            let rowDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table-row", schemaVersion: 1)
            let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
            let table = try await createStep(.createComponent(definition: tableDef, initialFields: [], references: []), label: "core.table")

            var colIds: [ArcaId] = []
            for _ in 0..<colCount {
                let col = try await createStep(.createComponent(definition: colDef, initialFields: [], references: []), label: "core.table-column")
                colIds.append(col.componentId)
            }

            var rowEntries: [(rowId: ArcaId, cells: [(colId: ArcaId, paraId: ArcaId, textId: ArcaId?)])] = []
            for _ in 0..<rowCount {
                let row = try await createStep(.createComponent(definition: rowDef, initialFields: [], references: []), label: "core.table-row")
                var cells: [(colId: ArcaId, paraId: ArcaId, textId: ArcaId?)] = []
                for colId in colIds {
                    let para = try await createStep(.createComponent(definition: paraDef, initialFields: [], references: []), label: "core.paragraph")
                    cells.append((colId, para.componentId, para.textId))
                }
                rowEntries.append((row.componentId, cells))
            }

            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: table.componentId, target: placement.target, before: placement.before, after: placement.after)
            ]
            var prevCol: ArcaBlockRef = .start
            for colId in colIds {
                post.append(.place(kind: .attach, componentId: colId, target: .slot(parent: table.componentId, slot: "columns"), before: prevCol, after: .end))
                prevCol = .component(colId)
            }
            var prevRow: ArcaBlockRef = .start
            for (rIdx, entry) in rowEntries.enumerated() {
                post.append(.place(kind: .attach, componentId: entry.rowId, target: .slot(parent: table.componentId, slot: "rows"), before: prevRow, after: .end))
                for cell in entry.cells {
                    post.append(.place(kind: .attach, componentId: cell.paraId, target: .slot(parent: entry.rowId, slot: "cell:\(cell.colId.hex)"), before: .start, after: .end))
                    if rIdx == 0 && hasHeaderRow {
                        post.append(
                            .setField(
                                componentId: entry.rowId,
                                field: "cell_attributes",
                                key: cell.colId.hex,
                                value: .set(.map([("header", .bool(true))]))
                            )
                        )
                    }
                }
                prevRow = .component(entry.rowId)
            }
            let firstCellTextId = rowEntries.first?.cells.first?.textId
            if let firstCellTextId {
                post.append(contentsOf: textCopySteps(destTextId: firstCellTextId, fallbackText: "", policy: .rich))
            }
            _ = try await store.executeTransaction(post, undoable: true, undoGroup: undoGroup)
            return ArcaCreatedBlockResult(blockId: table.componentId, textId: firstCellTextId, childBlockIds: rowEntries.map(\.rowId))

        default:
            let def = try ArcaEditorCommands.resolveDefinition(
                keys: keys,
                typeId: typeId,
                schemaVersion: schemaVersion,
                explicitHash: explicitHash
            )
            let references: [(String, ArcaComponentReference)]
            if case let .custom(_, _, _, _, refs, _) = spec {
                references = refs
            } else {
                references = []
            }
            let created = try await createStep(
                .createComponent(definition: def, initialFields: ArcaEditorCommands.initialFields(for: spec), references: references),
                label: typeId
            )
            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: created.componentId, target: placement.target, before: placement.before, after: placement.after)
            ]
            if let textId = created.textId {
                post.append(contentsOf: textCopySteps(
                    destTextId: textId,
                    fallbackText: ArcaEditorCommands.initialText(for: spec),
                    policy: ArcaEditorCommands.textPolicy(forBlockType: typeId)
                ))
            }
            _ = try await store.executeTransaction(post, undoable: true, undoGroup: undoGroup)
            return ArcaCreatedBlockResult(blockId: created.componentId, textId: created.textId)
        }
    }
}

// MARK: - Embedded Data Source Conformance (ArcaObservableDocument — Single Canonical ChangeBody)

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

    private func untrackedChildren(for target: ArcaPlacementTarget) -> [ArcaId] {
        switch target {
        case .scopeRoot: return untrackedRootChildren
        case .slot(let parent, let slot): return untrackedSlotChildren(parent: parent, slot: slot)
        }
    }

    private func executeAtomicSteps(_ steps: [ArcaHostStepCommand]) async throws {
        guard !steps.isEmpty else { return }
        _ = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            for step in steps {
                _ = try runtime.executeHostStep(txHandle: tx, step)
            }
        }
    }

    public func setTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws {
        guard endScalar > startScalar else { return }
        let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
        let normalizedVal = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
        let boundary = boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
        try await executeAtomicSteps([
            .setMark(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                key: canonicalKey,
                value: normalizedVal,
                boundary: boundary
            )
        ])
    }

    public func clearTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws {
        guard endScalar > startScalar else { return }
        let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
        let boundary = boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
        try await executeAtomicSteps([
            .clearMark(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                key: canonicalKey,
                boundary: boundary
            )
        ])
    }

    @discardableResult
    public func toggleTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue?,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws -> Bool {
        guard endScalar > startScalar else { return false }
        let existingMarks = untrackedTextSnapshot(id: textId)?.marks ?? []
        let active = ArcaEditorCommands.isMarkActiveAcrossRange(
            existingMarks,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key
        )
        if active {
            try await clearTextMark(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                key: key,
                boundaryMode: boundaryMode
            )
            return false
        }
        try await setTextMark(
            textId: textId,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key,
            value: value ?? .bool(true),
            boundaryMode: boundaryMode
        )
        return true
    }

    public func insertTextInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue,
        replaceEndScalar: UInt64?
    ) async throws {
        var steps: [ArcaHostStepCommand] = []
        if let replaceEnd = replaceEndScalar, replaceEnd > scalarIndex {
            steps.append(.deleteText(textId: textId, startScalar: scalarIndex, endScalar: replaceEnd))
        }
        steps.append(.insertInline(textId: textId, scalarIndex: scalarIndex, kind: kind, value: value))
        try await executeAtomicSteps(steps)
    }

    public func replaceTextUtf16Range(
        textId: ArcaId,
        startUtf16: Int,
        lengthUtf16: Int,
        insertedText: String,
        marks: [ArcaPendingMarkOp]
    ) async throws {
        let currentVisible = untrackedTextSnapshot(id: textId)?.visibleText ?? ""
        let steps = ArcaBlockOpsSupport.buildReplaceTextSteps(
            textId: textId,
            currentVisibleText: currentVisible,
            startUtf16: startUtf16,
            lengthUtf16: lengthUtf16,
            insertedText: insertedText,
            marks: marks
        )
        try await executeAtomicSteps(steps)
    }

    @discardableResult
    public func createBlock(
        _ spec: ArcaBlockCreationSpec,
        placement: ArcaBlockPlacement
    ) async throws -> ArcaCreatedBlockResult {
        let keys = try await registryKeys()
        let resolved = try ArcaEditorCommands.resolvePlacement(
            placement,
            blockLookup: { self.untrackedBlockSnapshot(id: $0) },
            childrenLookup: { self.untrackedChildren(for: $0) }
        )
        let (created, _) = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            try ArcaBlockOpsSupport.createBlockInSyncTx(
                runtime: runtime,
                tx: tx,
                keys: keys,
                spec: spec,
                placement: resolved,
                copyFromText: nil
            )
        }
        return created
    }

    @discardableResult
    public func splitBlock(
        blockId: ArcaId,
        splitUtf16Offset: Int,
        forceParagraphExit: Bool
    ) async throws -> ArcaSplitBlockResult {
        guard let block = untrackedBlockSnapshot(id: blockId),
              case .attached = block.lifecycle else {
            return ArcaSplitBlockResult(
                newBlockId: nil,
                newTextId: nil,
                focusBlockId: blockId,
                focusTextId: nil,
                focusUtf16Offset: 0,
                action: .noop
            )
        }
        let textId = block.primaryOwnedTextId
        let textSnap = textId.flatMap { untrackedTextSnapshot(id: $0) }
        let visible = textSnap?.visibleText ?? ""
        let clampedUtf16 = max(0, min(visible.utf16.count, splitUtf16Offset))

        // (a) Code block / equation: insert "\n" unless forceParagraphExit
        if block.typeId == "core.code-block" || block.typeId == "core.equation" {
            if !forceParagraphExit, let textId {
                let scalarIdx = ArcaTextInputBridge.utf16OffsetToScalarIndex(in: visible, utf16Offset: clampedUtf16)
                try await executeAtomicSteps([.insertText(textId: textId, scalarIndex: scalarIdx, text: "\n")])
                return ArcaSplitBlockResult(
                    newBlockId: nil,
                    newTextId: nil,
                    focusBlockId: blockId,
                    focusTextId: textId,
                    focusUtf16Offset: clampedUtf16 + 1,
                    action: .newline
                )
            }
            let created = try await createBlock(.paragraph(), placement: .afterBlock(blockId))
            return ArcaSplitBlockResult(
                newBlockId: created.blockId,
                newTextId: created.textId,
                focusBlockId: created.blockId,
                focusTextId: created.textId,
                focusUtf16Offset: 0,
                action: .split
            )
        }

        // (b) Empty list item -> outdent if indent > 0, else exit list
        let listType = block.stringField("list_type")
        let indent = Int(block.intField("indent") ?? 0)
        if visible.isEmpty && listType != nil {
            if indent > 0 {
                let nextIndent = indent - 1
                try await executeAtomicSteps([
                    .setField(
                        componentId: blockId,
                        field: "indent",
                        key: nil,
                        value: nextIndent > 0 ? .set(.int(Int64(nextIndent))) : .clear
                    )
                ])
                return ArcaSplitBlockResult(
                    newBlockId: nil,
                    newTextId: nil,
                    focusBlockId: blockId,
                    focusTextId: textId,
                    focusUtf16Offset: 0,
                    action: .outdent
                )
            }
            try await executeAtomicSteps(ArcaBlockOpsSupport.buildClearListSteps(for: block))
            return ArcaSplitBlockResult(
                newBlockId: nil,
                newTextId: nil,
                focusBlockId: blockId,
                focusTextId: textId,
                focusUtf16Offset: 0,
                action: .exitList
            )
        }

        // (c) End of core.heading -> fresh paragraph below
        if block.typeId == "core.heading" && clampedUtf16 >= visible.utf16.count {
            let created = try await createBlock(.paragraph(), placement: .afterBlock(blockId))
            return ArcaSplitBlockResult(
                newBlockId: created.blockId,
                newTextId: created.textId,
                focusBlockId: created.blockId,
                focusTextId: created.textId,
                focusUtf16Offset: 0,
                action: .paragraphAfterHeading
            )
        }

        // (d) General atomic split preserving tail text, marks, and inline atoms in ONE ChangeBody
        let keys = try await registryKeys()
        let resolved = try ArcaEditorCommands.resolvePlacement(
            .afterBlock(blockId),
            blockLookup: { self.untrackedBlockSnapshot(id: $0) },
            childrenLookup: { self.untrackedChildren(for: $0) }
        )
        let splitScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(in: visible, utf16Offset: clampedUtf16)
        let totalScalars = UInt64(visible.unicodeScalars.count)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
        let inheritedFields = ArcaEditorCommands.inheritedSplitFields(from: block)

        let ((newBlockId, newTextId), _) = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            let created = try runtime.executeHostStep(
                txHandle: tx,
                .createComponent(definition: paraDef, initialFields: inheritedFields, references: [])
            )
            let pair = try ArcaBlockOpsSupport.requireCreatedComponent(created.created, label: "core.paragraph")
            _ = try runtime.executeHostStep(
                txHandle: tx,
                .place(
                    kind: .attach,
                    componentId: pair.componentId,
                    target: resolved.target,
                    before: resolved.before,
                    after: resolved.after
                )
            )
            if let sourceTextId = textId, let sourceSnap = textSnap, let destTextId = pair.textId, splitScalar < totalScalars {
                let copySteps = ArcaEditorCommands.buildRichTextCopySteps(
                    from: sourceSnap,
                    sliceStartScalar: splitScalar,
                    sliceEndScalar: totalScalars,
                    destinationTextId: destTextId,
                    destinationBaseScalar: 0,
                    policy: .rich
                )
                for step in copySteps {
                    _ = try runtime.executeHostStep(txHandle: tx, step)
                }
                _ = try runtime.executeHostStep(
                    txHandle: tx,
                    .deleteText(textId: sourceTextId, startScalar: splitScalar, endScalar: totalScalars)
                )
            }
            return (pair.componentId, pair.textId)
        }

        return ArcaSplitBlockResult(
            newBlockId: newBlockId,
            newTextId: newTextId,
            focusBlockId: newBlockId,
            focusTextId: newTextId,
            focusUtf16Offset: 0,
            action: .split
        )
    }

    @discardableResult
    public func mergeWithPreviousBlock(blockId: ArcaId) async throws -> ArcaMergeBlockResult {
        guard let block = untrackedBlockSnapshot(id: blockId),
              case .attached(let target, _) = block.lifecycle else {
            return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: nil, joinUtf16Offset: 0, action: .noop)
        }
        let curTextId = block.primaryOwnedTextId

        // (a) indent > 0 -> outdent
        let indent = Int(block.intField("indent") ?? 0)
        if indent > 0 {
            let nextIndent = indent - 1
            try await executeAtomicSteps([
                .setField(
                    componentId: blockId,
                    field: "indent",
                    key: nil,
                    value: nextIndent > 0 ? .set(.int(Int64(nextIndent))) : .clear
                )
            ])
            return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: curTextId, joinUtf16Offset: 0, action: .outdent)
        }

        // (b) list_type set -> clear list_type
        if block.stringField("list_type") != nil {
            try await executeAtomicSteps(ArcaBlockOpsSupport.buildClearListSteps(for: block))
            return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: curTextId, joinUtf16Offset: 0, action: .clearList)
        }

        // (c) core.heading -> convert to core.paragraph preserving text/marks/inlines
        if block.typeId == "core.heading" {
            let converted = try await convertBlock(blockId: blockId, to: .paragraph())
            return ArcaMergeBlockResult(
                targetBlockId: converted.blockId,
                targetTextId: converted.textId,
                joinUtf16Offset: 0,
                action: .convertHeading
            )
        }

        // (d) Merge into previous sibling text block in same container slot
        let siblings = untrackedChildren(for: target)
        if let idx = siblings.firstIndex(of: blockId), idx > 0, let curTextId {
            let prevBlockId = siblings[idx - 1]
            if let prevBlock = untrackedBlockSnapshot(id: prevBlockId),
               let prevTextId = prevBlock.primaryOwnedTextId {
                let prevText = untrackedTextSnapshot(id: prevTextId)
                let curText = untrackedTextSnapshot(id: curTextId)
                let prevVisible = prevText?.visibleText ?? ""
                let prevScalarLen = UInt64(prevVisible.unicodeScalars.count)
                let joinUtf16Offset = prevVisible.utf16.count
                let prevPolicy = ArcaEditorCommands.textPolicy(forBlockType: prevBlock.typeId)

                var steps: [ArcaHostStepCommand] = []
                if let curText, !curText.visibleText.isEmpty {
                    steps.append(
                        contentsOf: ArcaEditorCommands.buildRichTextCopySteps(
                            from: curText,
                            sliceStartScalar: 0,
                            sliceEndScalar: UInt64(curText.visibleText.unicodeScalars.count),
                            destinationTextId: prevTextId,
                            destinationBaseScalar: prevScalarLen,
                            policy: prevPolicy
                        )
                    )
                }
                steps.append(.tombstoneComponent(componentId: blockId))
                try await executeAtomicSteps(steps)
                return ArcaMergeBlockResult(
                    targetBlockId: prevBlockId,
                    targetTextId: prevTextId,
                    joinUtf16Offset: joinUtf16Offset,
                    action: .merged
                )
            }
        }

        return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: curTextId, joinUtf16Offset: 0, action: .noop)
    }

    @discardableResult
    public func convertBlock(
        blockId: ArcaId,
        to target: ArcaBlockConversionTarget
    ) async throws -> ArcaCreatedBlockResult {
        guard let block = untrackedBlockSnapshot(id: blockId),
              case .attached = block.lifecycle else {
            throw ArcaError.invalidIdentifier("Block \(blockId.hex) is not attached")
        }
        let targetTypeId = ArcaEditorCommands.blockTypeId(for: target)

        if block.typeId == targetTypeId {
            let steps = ArcaBlockOpsSupport.buildInPlaceConvertSteps(block: block, target: target)
            try await executeAtomicSteps(steps)
            let existingTextId = ArcaBlockOpsSupport.findFirstOwnedTextInSubtree(
                blockId: blockId,
                blockLookup: { self.untrackedBlockSnapshot(id: $0) },
                slotLookup: { self.untrackedSlotChildren(parent: $0, slot: $1) }
            )?.textId
            return ArcaCreatedBlockResult(blockId: blockId, textId: existingTextId, replaced: false)
        }

        let sourceTextId = block.primaryOwnedTextId
            ?? ArcaBlockOpsSupport.findFirstOwnedTextInSubtree(
                blockId: blockId,
                blockLookup: { self.untrackedBlockSnapshot(id: $0) },
                slotLookup: { self.untrackedSlotChildren(parent: $0, slot: $1) }
            )?.textId
        let sourceTextSnap = sourceTextId.flatMap { untrackedTextSnapshot(id: $0) }
        let keys = try await registryKeys()
        let resolved = try ArcaEditorCommands.resolvePlacement(
            .afterBlock(blockId),
            blockLookup: { self.untrackedBlockSnapshot(id: $0) },
            childrenLookup: { self.untrackedChildren(for: $0) }
        )

        let (created, _) = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            let res = try ArcaBlockOpsSupport.createBlockInSyncTx(
                runtime: runtime,
                tx: tx,
                keys: keys,
                spec: target,
                placement: resolved,
                copyFromText: sourceTextSnap
            )
            _ = try runtime.executeHostStep(txHandle: tx, .tombstoneComponent(componentId: blockId))
            return res
        }
        return ArcaCreatedBlockResult(
            blockId: created.blockId,
            textId: created.textId,
            secondaryTextId: created.secondaryTextId,
            childBlockIds: created.childBlockIds,
            replaced: true
        )
    }

    @discardableResult
    public func applyMarkdownShortcut(
        blockId: ArcaId,
        match: ArcaMarkdownShortcutMatch
    ) async throws -> ArcaCreatedBlockResult {
        guard let block = untrackedBlockSnapshot(id: blockId),
              case .attached = block.lifecycle,
              let textId = block.primaryOwnedTextId,
              let textSnap = untrackedTextSnapshot(id: textId) else {
            throw ArcaError.invalidIdentifier("Block \(blockId.hex) is not an attached text block")
        }
        let prefixScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(
            in: textSnap.visibleText,
            utf16Offset: match.prefixUtf16Length
        )
        let targetTypeId = ArcaEditorCommands.blockTypeId(for: match.spec)

        if !match.createTrailingParagraph && block.typeId == targetTypeId {
            var steps: [ArcaHostStepCommand] = []
            if prefixScalar > 0 {
                steps.append(.deleteText(textId: textId, startScalar: 0, endScalar: prefixScalar))
            }
            steps.append(contentsOf: ArcaBlockOpsSupport.buildInPlaceConvertSteps(block: block, target: match.spec))
            try await executeAtomicSteps(steps)
            return ArcaCreatedBlockResult(blockId: blockId, textId: textId, replaced: false)
        }

        let keys = try await registryKeys()
        let resolved = try ArcaEditorCommands.resolvePlacement(
            .afterBlock(blockId),
            blockLookup: { self.untrackedBlockSnapshot(id: $0) },
            childrenLookup: { self.untrackedChildren(for: $0) }
        )

        let (result, _) = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            if match.createTrailingParagraph {
                let primary = try ArcaBlockOpsSupport.createBlockInSyncTx(
                    runtime: runtime,
                    tx: tx,
                    keys: keys,
                    spec: match.spec,
                    placement: resolved,
                    copyFromText: nil
                )
                let trailingPlacement = ArcaResolvedPlacement(
                    target: resolved.target,
                    before: .component(primary.blockId),
                    after: resolved.after
                )
                let trailing = try ArcaBlockOpsSupport.createBlockInSyncTx(
                    runtime: runtime,
                    tx: tx,
                    keys: keys,
                    spec: .paragraph(),
                    placement: trailingPlacement,
                    copyFromText: textSnap,
                    copyStartScalar: prefixScalar
                )
                _ = try runtime.executeHostStep(txHandle: tx, .tombstoneComponent(componentId: blockId))
                return trailing
            }

            let created = try ArcaBlockOpsSupport.createBlockInSyncTx(
                runtime: runtime,
                tx: tx,
                keys: keys,
                spec: match.spec,
                placement: resolved,
                copyFromText: textSnap,
                copyStartScalar: prefixScalar
            )
            _ = try runtime.executeHostStep(txHandle: tx, .tombstoneComponent(componentId: blockId))
            return created
        }
        return result
    }

    public func moveBlock(
        blockId: ArcaId,
        target: ArcaPlacementTarget,
        before: ArcaBlockRef,
        after: ArcaBlockRef
    ) async throws {
        try await executeAtomicSteps([
            .place(kind: .move, componentId: blockId, target: target, before: before, after: after)
        ])
    }

    @discardableResult
    public func moveBlockByDelta(blockId: ArcaId, delta: Int) async throws -> Bool {
        guard let block = untrackedBlockSnapshot(id: blockId),
              case .attached(let target, _) = block.lifecycle else {
            return false
        }
        let siblings = untrackedChildren(for: target)
        guard let neighbors = ArcaEditorCommands.computeMoveByDeltaNeighbors(
            siblings: siblings,
            blockId: blockId,
            delta: delta
        ) else {
            return false
        }
        try await moveBlock(blockId: blockId, target: target, before: neighbors.before, after: neighbors.after)
        return true
    }

    @discardableResult
    public func deleteBlock(blockId: ArcaId) async throws -> ArcaDeleteBlockResult {
        guard let block = untrackedBlockSnapshot(id: blockId) else {
            return ArcaDeleteBlockResult(deleted: false, focusBlockId: nil, focusTextId: nil)
        }
        var focusBlockId: ArcaId? = nil
        var focusTextId: ArcaId? = nil
        if case .attached(let target, _) = block.lifecycle {
            let siblings = untrackedChildren(for: target)
            if let idx = siblings.firstIndex(of: blockId) {
                let candidateId: ArcaId?
                if idx > 0 {
                    candidateId = siblings[idx - 1]
                } else if idx + 1 < siblings.count {
                    candidateId = siblings[idx + 1]
                } else if case .slot(let parentId, _) = target {
                    candidateId = parentId
                } else {
                    candidateId = nil
                }
                if let candidateId {
                    let found = ArcaBlockOpsSupport.findFirstOwnedTextInSubtree(
                        blockId: candidateId,
                        blockLookup: { self.untrackedBlockSnapshot(id: $0) },
                        slotLookup: { self.untrackedSlotChildren(parent: $0, slot: $1) }
                    )
                    focusBlockId = found?.blockId ?? candidateId
                    focusTextId = found?.textId
                }
            }
        }
        try await executeAtomicSteps([.tombstoneComponent(componentId: blockId)])
        return ArcaDeleteBlockResult(deleted: true, focusBlockId: focusBlockId, focusTextId: focusTextId)
    }

    @discardableResult
    public func indentBlock(blockId: ArcaId, delta: Int) async throws -> Int {
        guard let block = untrackedBlockSnapshot(id: blockId) else { return 0 }
        let current = Int(block.intField("indent") ?? 0)
        let next = max(0, min(8, current + delta))
        guard next != current else { return current }
        try await executeAtomicSteps([
            .setField(
                componentId: blockId,
                field: "indent",
                key: nil,
                value: next > 0 ? .set(.int(Int64(next))) : .clear
            )
        ])
        return next
    }

    @discardableResult
    public func addTableRow(tableId: ArcaId, afterRowId: ArcaId?) async throws -> ArcaTableRowResult {
        let columns = untrackedSlotChildren(parent: tableId, slot: "columns")
        let rows = untrackedSlotChildren(parent: tableId, slot: "rows")
        let keys = try await registryKeys()
        let rowDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table-row", schemaVersion: 1)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
        let (before, afterRef) = ArcaBlockOpsSupport.resolveInsertAfterNeighbors(siblings: rows, afterId: afterRowId)

        let (result, _) = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            let row = try ArcaBlockOpsSupport.requireCreatedComponent(
                try runtime.executeHostStep(txHandle: tx, .createComponent(definition: rowDef, initialFields: [], references: [])).created,
                label: "core.table-row"
            )
            _ = try runtime.executeHostStep(
                txHandle: tx,
                .place(kind: .attach, componentId: row.componentId, target: .slot(parent: tableId, slot: "rows"), before: before, after: afterRef)
            )
            var cellIds: [ArcaId] = []
            var firstTextId: ArcaId? = nil
            for colId in columns {
                let cell = try ArcaBlockOpsSupport.requireCreatedComponent(
                    try runtime.executeHostStep(txHandle: tx, .createComponent(definition: paraDef, initialFields: [], references: [])).created,
                    label: "core.paragraph"
                )
                _ = try runtime.executeHostStep(
                    txHandle: tx,
                    .place(kind: .attach, componentId: cell.componentId, target: .slot(parent: row.componentId, slot: "cell:\(colId.hex)"), before: .start, after: .end)
                )
                if firstTextId == nil { firstTextId = cell.textId }
                cellIds.append(cell.componentId)
            }
            return ArcaTableRowResult(rowId: row.componentId, cellBlockIds: cellIds, firstTextId: firstTextId)
        }
        return result
    }

    public func deleteTableRow(tableId: ArcaId, rowId: ArcaId) async throws {
        let rows = untrackedSlotChildren(parent: tableId, slot: "rows")
        guard rows.contains(rowId) else { return }
        try await executeAtomicSteps([.tombstoneComponent(componentId: rowId)])
    }

    @discardableResult
    public func addTableColumn(tableId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaTableColumnResult {
        let columns = untrackedSlotChildren(parent: tableId, slot: "columns")
        let rows = untrackedSlotChildren(parent: tableId, slot: "rows")
        let rowHeaderFlags: [(rowId: ArcaId, isHeader: Bool)] = rows.map { rowId in
            let isHeader = untrackedBlockSnapshot(id: rowId).map {
                ArcaEditorCommands.isTableRowHeader(rowBlock: $0, columnIds: columns)
            } ?? false
            return (rowId, isHeader)
        }
        let keys = try await registryKeys()
        let colDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.table-column", schemaVersion: 1)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
        let (before, afterRef) = ArcaBlockOpsSupport.resolveInsertAfterNeighbors(siblings: columns, afterId: afterColumnId)

        let (result, _) = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            let col = try ArcaBlockOpsSupport.requireCreatedComponent(
                try runtime.executeHostStep(txHandle: tx, .createComponent(definition: colDef, initialFields: [], references: [])).created,
                label: "core.table-column"
            )
            _ = try runtime.executeHostStep(
                txHandle: tx,
                .place(kind: .attach, componentId: col.componentId, target: .slot(parent: tableId, slot: "columns"), before: before, after: afterRef)
            )
            var cellIds: [ArcaId] = []
            var firstTextId: ArcaId? = nil
            for entry in rowHeaderFlags {
                let cell = try ArcaBlockOpsSupport.requireCreatedComponent(
                    try runtime.executeHostStep(txHandle: tx, .createComponent(definition: paraDef, initialFields: [], references: [])).created,
                    label: "core.paragraph"
                )
                _ = try runtime.executeHostStep(
                    txHandle: tx,
                    .place(kind: .attach, componentId: cell.componentId, target: .slot(parent: entry.rowId, slot: "cell:\(col.componentId.hex)"), before: .start, after: .end)
                )
                if entry.isHeader {
                    _ = try runtime.executeHostStep(
                        txHandle: tx,
                        .setField(
                            componentId: entry.rowId,
                            field: "cell_attributes",
                            key: col.componentId.hex,
                            value: .set(.map([("header", .bool(true))]))
                        )
                    )
                }
                if firstTextId == nil { firstTextId = cell.textId }
                cellIds.append(cell.componentId)
            }
            return ArcaTableColumnResult(columnId: col.componentId, cellBlockIds: cellIds, firstTextId: firstTextId)
        }
        return result
    }

    public func deleteTableColumn(tableId: ArcaId, columnId: ArcaId) async throws {
        let columns = untrackedSlotChildren(parent: tableId, slot: "columns")
        guard columns.contains(columnId) else { return }
        let rows = untrackedSlotChildren(parent: tableId, slot: "rows")
        let columnKey = columnId.hex
        var steps: [ArcaHostStepCommand] = []
        for rowId in rows {
            if let rowBlock = untrackedBlockSnapshot(id: rowId) {
                for childId in rowBlock.children(inSlot: "cell:\(columnKey)") {
                    steps.append(.tombstoneComponent(componentId: childId))
                }
                if rowBlock.mapField("cell_attributes").contains(where: { $0.key == columnKey }) {
                    steps.append(.setField(componentId: rowId, field: "cell_attributes", key: columnKey, value: .clear))
                }
            }
        }
        steps.append(.tombstoneComponent(componentId: columnId))
        try await executeAtomicSteps(steps)
    }

    @discardableResult
    public func toggleTableHeaderRow(tableId: ArcaId, rowId: ArcaId) async throws -> Bool {
        let columns = untrackedSlotChildren(parent: tableId, slot: "columns")
        guard let rowBlock = untrackedBlockSnapshot(id: rowId), !columns.isEmpty else {
            return false
        }
        let cellAttributes = rowBlock.tableCellAttributes
        let nextHeader = !ArcaEditorCommands.isTableRowHeader(cellAttributes: cellAttributes, columnIds: columns)
        let steps: [ArcaHostStepCommand] = columns.map { colId in
            let columnKey = colId.hex
            return .setField(
                componentId: rowId,
                field: "cell_attributes",
                key: columnKey,
                value: .set(ArcaEditorCommands.withCellAttributeHeader(existing: cellAttributes[columnKey], header: nextHeader))
            )
        }
        try await executeAtomicSteps(steps)
        return nextHeader
    }

    @discardableResult
    public func addColumn(groupId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaColumnResult {
        let columns = untrackedSlotChildren(parent: groupId, slot: "columns")
        let keys = try await registryKeys()
        let colDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.column", schemaVersion: 1)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)
        let (before, afterRef) = ArcaBlockOpsSupport.resolveInsertAfterNeighbors(siblings: columns, afterId: afterColumnId)
        let widthStr = ArcaEditorCommands.formatColumnWidthPercent(count: columns.count + 1)

        let (result, _) = try await runAtomicHostTransaction(undoable: true) { runtime, tx in
            let col = try ArcaBlockOpsSupport.requireCreatedComponent(
                try runtime.executeHostStep(txHandle: tx, .createComponent(definition: colDef, initialFields: [("width", .text(widthStr))], references: [])).created,
                label: "core.column"
            )
            let para = try ArcaBlockOpsSupport.requireCreatedComponent(
                try runtime.executeHostStep(txHandle: tx, .createComponent(definition: paraDef, initialFields: [], references: [])).created,
                label: "core.paragraph"
            )
            _ = try runtime.executeHostStep(
                txHandle: tx,
                .place(kind: .attach, componentId: col.componentId, target: .slot(parent: groupId, slot: "columns"), before: before, after: afterRef)
            )
            _ = try runtime.executeHostStep(
                txHandle: tx,
                .place(kind: .attach, componentId: para.componentId, target: .slot(parent: col.componentId, slot: "content"), before: .start, after: .end)
            )
            return ArcaColumnResult(columnId: col.componentId, contentBlockId: para.componentId, textId: para.textId)
        }
        return result
    }

    public func deleteColumn(groupId: ArcaId, columnId: ArcaId) async throws {
        let columns = untrackedSlotChildren(parent: groupId, slot: "columns")
        guard columns.contains(columnId) else { return }
        try await executeAtomicSteps([.tombstoneComponent(componentId: columnId)])
    }
}

// MARK: - Thin Data Source Conformance (ArcaThinDocumentStore — Shared undoGroup Atomic User Undo)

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

    private func runThinUndoGroup<T>(_ body: (String) async throws -> T) async throws -> T {
        let group = "arca.blockop.\(UUID().uuidString)"
        let value = try await body(group)
        _ = try await closeUndoGroup()
        return value
    }

    private func executeThinSteps(_ steps: [ArcaHostStepCommand]) async throws {
        guard !steps.isEmpty else { return }
        _ = try await runThinUndoGroup { group in
            _ = try await executeTransaction(steps, undoable: true, undoGroup: group)
        }
    }

    public func setTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws {
        guard endScalar > startScalar else { return }
        let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
        let normalizedVal = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
        let boundary = boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
        try await executeThinSteps([
            .setMark(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                key: canonicalKey,
                value: normalizedVal,
                boundary: boundary
            )
        ])
    }

    public func clearTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws {
        guard endScalar > startScalar else { return }
        let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
        let boundary = boundaryMode ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
        try await executeThinSteps([
            .clearMark(
                textId: textId,
                startScalar: startScalar,
                endScalar: endScalar,
                key: canonicalKey,
                boundary: boundary
            )
        ])
    }

    @discardableResult
    public func toggleTextMark(
        textId: ArcaId,
        startScalar: UInt64,
        endScalar: UInt64,
        key: String,
        value: ArcaMarkValue?,
        boundaryMode: ArcaMarkBoundaryMode?
    ) async throws -> Bool {
        guard endScalar > startScalar else { return false }
        let existingMarks = textSnapshot(id: textId)?.marks ?? []
        let active = ArcaEditorCommands.isMarkActiveAcrossRange(
            existingMarks,
            startScalar: startScalar,
            endScalar: endScalar,
            key: key
        )
        if active {
            try await clearTextMark(textId: textId, startScalar: startScalar, endScalar: endScalar, key: key, boundaryMode: boundaryMode)
            return false
        }
        try await setTextMark(textId: textId, startScalar: startScalar, endScalar: endScalar, key: key, value: value ?? .bool(true), boundaryMode: boundaryMode)
        return true
    }

    public func insertTextInline(
        textId: ArcaId,
        scalarIndex: UInt64,
        kind: ArcaInlineKind,
        value: ArcaMarkValue,
        replaceEndScalar: UInt64?
    ) async throws {
        var steps: [ArcaHostStepCommand] = []
        if let replaceEnd = replaceEndScalar, replaceEnd > scalarIndex {
            steps.append(.deleteText(textId: textId, startScalar: scalarIndex, endScalar: replaceEnd))
        }
        steps.append(.insertInline(textId: textId, scalarIndex: scalarIndex, kind: kind, value: value))
        try await executeThinSteps(steps)
    }

    public func replaceTextUtf16Range(
        textId: ArcaId,
        startUtf16: Int,
        lengthUtf16: Int,
        insertedText: String,
        marks: [ArcaPendingMarkOp]
    ) async throws {
        let currentVisible = textSnapshot(id: textId)?.visibleText ?? ""
        let steps = ArcaBlockOpsSupport.buildReplaceTextSteps(
            textId: textId,
            currentVisibleText: currentVisible,
            startUtf16: startUtf16,
            lengthUtf16: lengthUtf16,
            insertedText: insertedText,
            marks: marks
        )
        try await executeThinSteps(steps)
    }

    @discardableResult
    public func createBlock(
        _ spec: ArcaBlockCreationSpec,
        placement: ArcaBlockPlacement
    ) async throws -> ArcaCreatedBlockResult {
        let resolved = try ArcaEditorCommands.resolvePlacement(
            placement,
            blockLookup: { self.blockSnapshot(id: $0) },
            childrenLookup: { self.children(of: $0) }
        )
        return try await runThinUndoGroup { group in
            try await ArcaBlockOpsSupport.createBlockInThinStore(
                store: self,
                keys: registryKeys,
                spec: spec,
                placement: resolved,
                copyFromText: nil,
                undoGroup: group
            )
        }
    }

    @discardableResult
    public func splitBlock(
        blockId: ArcaId,
        splitUtf16Offset: Int,
        forceParagraphExit: Bool
    ) async throws -> ArcaSplitBlockResult {
        guard let block = blockSnapshot(id: blockId),
              case .attached = block.lifecycle else {
            return ArcaSplitBlockResult(newBlockId: nil, newTextId: nil, focusBlockId: blockId, focusTextId: nil, focusUtf16Offset: 0, action: .noop)
        }
        let textId = block.primaryOwnedTextId
        let textSnap = textId.flatMap { textSnapshot(id: $0) }
        let visible = textSnap?.visibleText ?? ""
        let clampedUtf16 = max(0, min(visible.utf16.count, splitUtf16Offset))

        if block.typeId == "core.code-block" || block.typeId == "core.equation" {
            if !forceParagraphExit, let textId {
                let scalarIdx = ArcaTextInputBridge.utf16OffsetToScalarIndex(in: visible, utf16Offset: clampedUtf16)
                try await executeThinSteps([.insertText(textId: textId, scalarIndex: scalarIdx, text: "\n")])
                return ArcaSplitBlockResult(newBlockId: nil, newTextId: nil, focusBlockId: blockId, focusTextId: textId, focusUtf16Offset: clampedUtf16 + 1, action: .newline)
            }
            let created = try await createBlock(.paragraph(), placement: .afterBlock(blockId))
            return ArcaSplitBlockResult(newBlockId: created.blockId, newTextId: created.textId, focusBlockId: created.blockId, focusTextId: created.textId, focusUtf16Offset: 0, action: .split)
        }

        let listType = block.stringField("list_type")
        let indent = Int(block.intField("indent") ?? 0)
        if visible.isEmpty && listType != nil {
            if indent > 0 {
                let nextIndent = indent - 1
                try await executeThinSteps([
                    .setField(componentId: blockId, field: "indent", key: nil, value: nextIndent > 0 ? .set(.int(Int64(nextIndent))) : .clear)
                ])
                return ArcaSplitBlockResult(newBlockId: nil, newTextId: nil, focusBlockId: blockId, focusTextId: textId, focusUtf16Offset: 0, action: .outdent)
            }
            try await executeThinSteps(ArcaBlockOpsSupport.buildClearListSteps(for: block))
            return ArcaSplitBlockResult(newBlockId: nil, newTextId: nil, focusBlockId: blockId, focusTextId: textId, focusUtf16Offset: 0, action: .exitList)
        }

        if block.typeId == "core.heading" && clampedUtf16 >= visible.utf16.count {
            let created = try await createBlock(.paragraph(), placement: .afterBlock(blockId))
            return ArcaSplitBlockResult(newBlockId: created.blockId, newTextId: created.textId, focusBlockId: created.blockId, focusTextId: created.textId, focusUtf16Offset: 0, action: .paragraphAfterHeading)
        }

        let resolved = try ArcaEditorCommands.resolvePlacement(
            .afterBlock(blockId),
            blockLookup: { self.blockSnapshot(id: $0) },
            childrenLookup: { self.children(of: $0) }
        )
        let splitScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(in: visible, utf16Offset: clampedUtf16)
        let totalScalars = UInt64(visible.unicodeScalars.count)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: registryKeys, typeId: "core.paragraph", schemaVersion: 1)
        let inheritedFields = ArcaEditorCommands.inheritedSplitFields(from: block)

        let (newBlockId, newTextId) = try await runThinUndoGroup { group in
            let createOutcome = try await executeStep(
                .createComponent(definition: paraDef, initialFields: inheritedFields, references: []),
                undoable: true,
                undoGroup: group
            )
            let pair = try ArcaBlockOpsSupport.requireCreatedComponent(createOutcome.created, label: "core.paragraph")
            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: pair.componentId, target: resolved.target, before: resolved.before, after: resolved.after)
            ]
            if let sourceTextId = textId, let sourceSnap = textSnap, let destTextId = pair.textId, splitScalar < totalScalars {
                post.append(
                    contentsOf: ArcaEditorCommands.buildRichTextCopySteps(
                        from: sourceSnap,
                        sliceStartScalar: splitScalar,
                        sliceEndScalar: totalScalars,
                        destinationTextId: destTextId,
                        destinationBaseScalar: 0,
                        policy: .rich
                    )
                )
                post.append(.deleteText(textId: sourceTextId, startScalar: splitScalar, endScalar: totalScalars))
            }
            _ = try await executeTransaction(post, undoable: true, undoGroup: group)
            return (pair.componentId, pair.textId)
        }

        return ArcaSplitBlockResult(
            newBlockId: newBlockId,
            newTextId: newTextId,
            focusBlockId: newBlockId,
            focusTextId: newTextId,
            focusUtf16Offset: 0,
            action: .split
        )
    }

    @discardableResult
    public func mergeWithPreviousBlock(blockId: ArcaId) async throws -> ArcaMergeBlockResult {
        guard let block = blockSnapshot(id: blockId),
              case .attached(let target, _) = block.lifecycle else {
            return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: nil, joinUtf16Offset: 0, action: .noop)
        }
        let curTextId = block.primaryOwnedTextId

        let indent = Int(block.intField("indent") ?? 0)
        if indent > 0 {
            let nextIndent = indent - 1
            try await executeThinSteps([
                .setField(componentId: blockId, field: "indent", key: nil, value: nextIndent > 0 ? .set(.int(Int64(nextIndent))) : .clear)
            ])
            return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: curTextId, joinUtf16Offset: 0, action: .outdent)
        }

        if block.stringField("list_type") != nil {
            try await executeThinSteps(ArcaBlockOpsSupport.buildClearListSteps(for: block))
            return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: curTextId, joinUtf16Offset: 0, action: .clearList)
        }

        if block.typeId == "core.heading" {
            let converted = try await convertBlock(blockId: blockId, to: .paragraph())
            return ArcaMergeBlockResult(targetBlockId: converted.blockId, targetTextId: converted.textId, joinUtf16Offset: 0, action: .convertHeading)
        }

        let siblings = children(of: target)
        if let idx = siblings.firstIndex(of: blockId), idx > 0, let curTextId {
            let prevBlockId = siblings[idx - 1]
            if let prevBlock = blockSnapshot(id: prevBlockId),
               let prevTextId = prevBlock.primaryOwnedTextId {
                let prevText = textSnapshot(id: prevTextId)
                let curText = textSnapshot(id: curTextId)
                let prevVisible = prevText?.visibleText ?? ""
                let prevScalarLen = UInt64(prevVisible.unicodeScalars.count)
                let joinUtf16Offset = prevVisible.utf16.count
                let prevPolicy = ArcaEditorCommands.textPolicy(forBlockType: prevBlock.typeId)

                var steps: [ArcaHostStepCommand] = []
                if let curText, !curText.visibleText.isEmpty {
                    steps.append(
                        contentsOf: ArcaEditorCommands.buildRichTextCopySteps(
                            from: curText,
                            sliceStartScalar: 0,
                            sliceEndScalar: UInt64(curText.visibleText.unicodeScalars.count),
                            destinationTextId: prevTextId,
                            destinationBaseScalar: prevScalarLen,
                            policy: prevPolicy
                        )
                    )
                }
                steps.append(.tombstoneComponent(componentId: blockId))
                try await executeThinSteps(steps)
                return ArcaMergeBlockResult(targetBlockId: prevBlockId, targetTextId: prevTextId, joinUtf16Offset: joinUtf16Offset, action: .merged)
            }
        }

        return ArcaMergeBlockResult(targetBlockId: blockId, targetTextId: curTextId, joinUtf16Offset: 0, action: .noop)
    }

    @discardableResult
    public func convertBlock(
        blockId: ArcaId,
        to target: ArcaBlockConversionTarget
    ) async throws -> ArcaCreatedBlockResult {
        guard let block = blockSnapshot(id: blockId),
              case .attached = block.lifecycle else {
            throw ArcaError.invalidIdentifier("Block \(blockId.hex) is not attached")
        }
        let targetTypeId = ArcaEditorCommands.blockTypeId(for: target)

        if block.typeId == targetTypeId {
            let steps = ArcaBlockOpsSupport.buildInPlaceConvertSteps(block: block, target: target)
            try await executeThinSteps(steps)
            let existingTextId = ArcaBlockOpsSupport.findFirstOwnedTextInSubtree(
                blockId: blockId,
                blockLookup: { self.blockSnapshot(id: $0) },
                slotLookup: { self.slotChildren(parent: $0, slot: $1) }
            )?.textId
            return ArcaCreatedBlockResult(blockId: blockId, textId: existingTextId, replaced: false)
        }

        let sourceTextId = block.primaryOwnedTextId
            ?? ArcaBlockOpsSupport.findFirstOwnedTextInSubtree(
                blockId: blockId,
                blockLookup: { self.blockSnapshot(id: $0) },
                slotLookup: { self.slotChildren(parent: $0, slot: $1) }
            )?.textId
        let sourceTextSnap = sourceTextId.flatMap { textSnapshot(id: $0) }
        let resolved = try ArcaEditorCommands.resolvePlacement(
            .afterBlock(blockId),
            blockLookup: { self.blockSnapshot(id: $0) },
            childrenLookup: { self.children(of: $0) }
        )

        return try await runThinUndoGroup { group in
            let res = try await ArcaBlockOpsSupport.createBlockInThinStore(
                store: self,
                keys: registryKeys,
                spec: target,
                placement: resolved,
                copyFromText: sourceTextSnap,
                undoGroup: group
            )
            _ = try await executeStep(.tombstoneComponent(componentId: blockId), undoable: true, undoGroup: group)
            return ArcaCreatedBlockResult(
                blockId: res.blockId,
                textId: res.textId,
                secondaryTextId: res.secondaryTextId,
                childBlockIds: res.childBlockIds,
                replaced: true
            )
        }
    }

    @discardableResult
    public func applyMarkdownShortcut(
        blockId: ArcaId,
        match: ArcaMarkdownShortcutMatch
    ) async throws -> ArcaCreatedBlockResult {
        guard let block = blockSnapshot(id: blockId),
              case .attached = block.lifecycle,
              let textId = block.primaryOwnedTextId,
              let textSnap = textSnapshot(id: textId) else {
            throw ArcaError.invalidIdentifier("Block \(blockId.hex) is not an attached text block")
        }
        let prefixScalar = ArcaTextInputBridge.utf16OffsetToScalarIndex(
            in: textSnap.visibleText,
            utf16Offset: match.prefixUtf16Length
        )
        let targetTypeId = ArcaEditorCommands.blockTypeId(for: match.spec)

        if !match.createTrailingParagraph && block.typeId == targetTypeId {
            var steps: [ArcaHostStepCommand] = []
            if prefixScalar > 0 {
                steps.append(.deleteText(textId: textId, startScalar: 0, endScalar: prefixScalar))
            }
            steps.append(contentsOf: ArcaBlockOpsSupport.buildInPlaceConvertSteps(block: block, target: match.spec))
            try await executeThinSteps(steps)
            return ArcaCreatedBlockResult(blockId: blockId, textId: textId, replaced: false)
        }

        let resolved = try ArcaEditorCommands.resolvePlacement(
            .afterBlock(blockId),
            blockLookup: { self.blockSnapshot(id: $0) },
            childrenLookup: { self.children(of: $0) }
        )

        return try await runThinUndoGroup { group in
            if match.createTrailingParagraph {
                let primary = try await ArcaBlockOpsSupport.createBlockInThinStore(
                    store: self,
                    keys: registryKeys,
                    spec: match.spec,
                    placement: resolved,
                    copyFromText: nil,
                    undoGroup: group
                )
                let trailingPlacement = ArcaResolvedPlacement(
                    target: resolved.target,
                    before: .component(primary.blockId),
                    after: resolved.after
                )
                let trailing = try await ArcaBlockOpsSupport.createBlockInThinStore(
                    store: self,
                    keys: registryKeys,
                    spec: .paragraph(),
                    placement: trailingPlacement,
                    copyFromText: textSnap,
                    copyStartScalar: prefixScalar,
                    undoGroup: group
                )
                _ = try await executeStep(.tombstoneComponent(componentId: blockId), undoable: true, undoGroup: group)
                return trailing
            }
            let created = try await ArcaBlockOpsSupport.createBlockInThinStore(
                store: self,
                keys: registryKeys,
                spec: match.spec,
                placement: resolved,
                copyFromText: textSnap,
                copyStartScalar: prefixScalar,
                undoGroup: group
            )
            _ = try await executeStep(.tombstoneComponent(componentId: blockId), undoable: true, undoGroup: group)
            return created
        }
    }

    public func moveBlock(
        blockId: ArcaId,
        target: ArcaPlacementTarget,
        before: ArcaBlockRef,
        after: ArcaBlockRef
    ) async throws {
        try await executeThinSteps([
            .place(kind: .move, componentId: blockId, target: target, before: before, after: after)
        ])
    }

    @discardableResult
    public func moveBlockByDelta(blockId: ArcaId, delta: Int) async throws -> Bool {
        guard let block = blockSnapshot(id: blockId),
              case .attached(let target, _) = block.lifecycle else {
            return false
        }
        let siblings = children(of: target)
        guard let neighbors = ArcaEditorCommands.computeMoveByDeltaNeighbors(
            siblings: siblings,
            blockId: blockId,
            delta: delta
        ) else {
            return false
        }
        try await moveBlock(blockId: blockId, target: target, before: neighbors.before, after: neighbors.after)
        return true
    }

    @discardableResult
    public func deleteBlock(blockId: ArcaId) async throws -> ArcaDeleteBlockResult {
        guard let block = blockSnapshot(id: blockId) else {
            return ArcaDeleteBlockResult(deleted: false, focusBlockId: nil, focusTextId: nil)
        }
        var focusBlockId: ArcaId? = nil
        var focusTextId: ArcaId? = nil
        if case .attached(let target, _) = block.lifecycle {
            let siblings = children(of: target)
            if let idx = siblings.firstIndex(of: blockId) {
                let candidateId: ArcaId?
                if idx > 0 {
                    candidateId = siblings[idx - 1]
                } else if idx + 1 < siblings.count {
                    candidateId = siblings[idx + 1]
                } else if case .slot(let parentId, _) = target {
                    candidateId = parentId
                } else {
                    candidateId = nil
                }
                if let candidateId {
                    let found = ArcaBlockOpsSupport.findFirstOwnedTextInSubtree(
                        blockId: candidateId,
                        blockLookup: { self.blockSnapshot(id: $0) },
                        slotLookup: { self.slotChildren(parent: $0, slot: $1) }
                    )
                    focusBlockId = found?.blockId ?? candidateId
                    focusTextId = found?.textId
                }
            }
        }
        try await executeThinSteps([.tombstoneComponent(componentId: blockId)])
        return ArcaDeleteBlockResult(deleted: true, focusBlockId: focusBlockId, focusTextId: focusTextId)
    }

    @discardableResult
    public func indentBlock(blockId: ArcaId, delta: Int) async throws -> Int {
        guard let block = blockSnapshot(id: blockId) else { return 0 }
        let current = Int(block.intField("indent") ?? 0)
        let next = max(0, min(8, current + delta))
        guard next != current else { return current }
        try await executeThinSteps([
            .setField(componentId: blockId, field: "indent", key: nil, value: next > 0 ? .set(.int(Int64(next))) : .clear)
        ])
        return next
    }

    @discardableResult
    public func addTableRow(tableId: ArcaId, afterRowId: ArcaId?) async throws -> ArcaTableRowResult {
        let columns = slotChildren(parent: tableId, slot: "columns")
        let rows = slotChildren(parent: tableId, slot: "rows")
        let rowDef = try ArcaEditorCommands.resolveDefinition(keys: registryKeys, typeId: "core.table-row", schemaVersion: 1)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: registryKeys, typeId: "core.paragraph", schemaVersion: 1)
        let (before, afterRef) = ArcaBlockOpsSupport.resolveInsertAfterNeighbors(siblings: rows, afterId: afterRowId)

        return try await runThinUndoGroup { group in
            let row = try ArcaBlockOpsSupport.requireCreatedComponent(
                try await executeStep(.createComponent(definition: rowDef, initialFields: [], references: []), undoable: true, undoGroup: group).created,
                label: "core.table-row"
            )
            var cells: [(colId: ArcaId, paraId: ArcaId, textId: ArcaId?)] = []
            for colId in columns {
                let cell = try ArcaBlockOpsSupport.requireCreatedComponent(
                    try await executeStep(.createComponent(definition: paraDef, initialFields: [], references: []), undoable: true, undoGroup: group).created,
                    label: "core.paragraph"
                )
                cells.append((colId, cell.componentId, cell.textId))
            }
            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: row.componentId, target: .slot(parent: tableId, slot: "rows"), before: before, after: afterRef)
            ]
            for cell in cells {
                post.append(.place(kind: .attach, componentId: cell.paraId, target: .slot(parent: row.componentId, slot: "cell:\(cell.colId.hex)"), before: .start, after: .end))
            }
            _ = try await executeTransaction(post, undoable: true, undoGroup: group)
            return ArcaTableRowResult(rowId: row.componentId, cellBlockIds: cells.map(\.paraId), firstTextId: cells.first?.textId)
        }
    }

    public func deleteTableRow(tableId: ArcaId, rowId: ArcaId) async throws {
        let rows = slotChildren(parent: tableId, slot: "rows")
        guard rows.contains(rowId) else { return }
        try await executeThinSteps([.tombstoneComponent(componentId: rowId)])
    }

    @discardableResult
    public func addTableColumn(tableId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaTableColumnResult {
        let columns = slotChildren(parent: tableId, slot: "columns")
        let rows = slotChildren(parent: tableId, slot: "rows")
        let rowHeaderFlags: [(rowId: ArcaId, isHeader: Bool)] = rows.map { rowId in
            let isHeader = blockSnapshot(id: rowId).map {
                ArcaEditorCommands.isTableRowHeader(rowBlock: $0, columnIds: columns)
            } ?? false
            return (rowId, isHeader)
        }
        let colDef = try ArcaEditorCommands.resolveDefinition(keys: registryKeys, typeId: "core.table-column", schemaVersion: 1)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: registryKeys, typeId: "core.paragraph", schemaVersion: 1)
        let (before, afterRef) = ArcaBlockOpsSupport.resolveInsertAfterNeighbors(siblings: columns, afterId: afterColumnId)

        return try await runThinUndoGroup { group in
            let col = try ArcaBlockOpsSupport.requireCreatedComponent(
                try await executeStep(.createComponent(definition: colDef, initialFields: [], references: []), undoable: true, undoGroup: group).created,
                label: "core.table-column"
            )
            var cells: [(rowId: ArcaId, paraId: ArcaId, textId: ArcaId?, isHeader: Bool)] = []
            for entry in rowHeaderFlags {
                let cell = try ArcaBlockOpsSupport.requireCreatedComponent(
                    try await executeStep(.createComponent(definition: paraDef, initialFields: [], references: []), undoable: true, undoGroup: group).created,
                    label: "core.paragraph"
                )
                cells.append((entry.rowId, cell.componentId, cell.textId, entry.isHeader))
            }
            var post: [ArcaHostStepCommand] = [
                .place(kind: .attach, componentId: col.componentId, target: .slot(parent: tableId, slot: "columns"), before: before, after: afterRef)
            ]
            for cell in cells {
                post.append(.place(kind: .attach, componentId: cell.paraId, target: .slot(parent: cell.rowId, slot: "cell:\(col.componentId.hex)"), before: .start, after: .end))
                if cell.isHeader {
                    post.append(
                        .setField(
                            componentId: cell.rowId,
                            field: "cell_attributes",
                            key: col.componentId.hex,
                            value: .set(.map([("header", .bool(true))]))
                        )
                    )
                }
            }
            _ = try await executeTransaction(post, undoable: true, undoGroup: group)
            return ArcaTableColumnResult(columnId: col.componentId, cellBlockIds: cells.map(\.paraId), firstTextId: cells.first?.textId)
        }
    }

    public func deleteTableColumn(tableId: ArcaId, columnId: ArcaId) async throws {
        let columns = slotChildren(parent: tableId, slot: "columns")
        guard columns.contains(columnId) else { return }
        let rows = slotChildren(parent: tableId, slot: "rows")
        let columnKey = columnId.hex
        var steps: [ArcaHostStepCommand] = []
        for rowId in rows {
            if let rowBlock = blockSnapshot(id: rowId) {
                for childId in rowBlock.children(inSlot: "cell:\(columnKey)") {
                    steps.append(.tombstoneComponent(componentId: childId))
                }
                if rowBlock.mapField("cell_attributes").contains(where: { $0.key == columnKey }) {
                    steps.append(.setField(componentId: rowId, field: "cell_attributes", key: columnKey, value: .clear))
                }
            }
        }
        steps.append(.tombstoneComponent(componentId: columnId))
        try await executeThinSteps(steps)
    }

    @discardableResult
    public func toggleTableHeaderRow(tableId: ArcaId, rowId: ArcaId) async throws -> Bool {
        let columns = slotChildren(parent: tableId, slot: "columns")
        guard let rowBlock = blockSnapshot(id: rowId), !columns.isEmpty else { return false }
        let cellAttributes = rowBlock.tableCellAttributes
        let nextHeader = !ArcaEditorCommands.isTableRowHeader(cellAttributes: cellAttributes, columnIds: columns)
        let steps: [ArcaHostStepCommand] = columns.map { colId in
            let columnKey = colId.hex
            return .setField(
                componentId: rowId,
                field: "cell_attributes",
                key: columnKey,
                value: .set(ArcaEditorCommands.withCellAttributeHeader(existing: cellAttributes[columnKey], header: nextHeader))
            )
        }
        try await executeThinSteps(steps)
        return nextHeader
    }

    @discardableResult
    public func addColumn(groupId: ArcaId, afterColumnId: ArcaId?) async throws -> ArcaColumnResult {
        let columns = slotChildren(parent: groupId, slot: "columns")
        let colDef = try ArcaEditorCommands.resolveDefinition(keys: registryKeys, typeId: "core.column", schemaVersion: 1)
        let paraDef = try ArcaEditorCommands.resolveDefinition(keys: registryKeys, typeId: "core.paragraph", schemaVersion: 1)
        let (before, afterRef) = ArcaBlockOpsSupport.resolveInsertAfterNeighbors(siblings: columns, afterId: afterColumnId)
        let widthStr = ArcaEditorCommands.formatColumnWidthPercent(count: columns.count + 1)

        return try await runThinUndoGroup { group in
            let col = try ArcaBlockOpsSupport.requireCreatedComponent(
                try await executeStep(.createComponent(definition: colDef, initialFields: [("width", .text(widthStr))], references: []), undoable: true, undoGroup: group).created,
                label: "core.column"
            )
            let para = try ArcaBlockOpsSupport.requireCreatedComponent(
                try await executeStep(.createComponent(definition: paraDef, initialFields: [], references: []), undoable: true, undoGroup: group).created,
                label: "core.paragraph"
            )
            _ = try await executeTransaction([
                .place(kind: .attach, componentId: col.componentId, target: .slot(parent: groupId, slot: "columns"), before: before, after: afterRef),
                .place(kind: .attach, componentId: para.componentId, target: .slot(parent: col.componentId, slot: "content"), before: .start, after: .end),
            ], undoable: true, undoGroup: group)
            return ArcaColumnResult(columnId: col.componentId, contentBlockId: para.componentId, textId: para.textId)
        }
    }

    public func deleteColumn(groupId: ArcaId, columnId: ArcaId) async throws {
        let columns = slotChildren(parent: groupId, slot: "columns")
        guard columns.contains(columnId) else { return }
        try await executeThinSteps([.tombstoneComponent(componentId: columnId)])
    }
}
