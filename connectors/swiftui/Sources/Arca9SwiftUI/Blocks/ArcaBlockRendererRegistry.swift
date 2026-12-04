import Arca9Client
import Foundation
import SwiftUI

/// Lookup key for `ArcaBlockRendererRegistry`.
///
/// Exact `(typeId, schemaVersion)` registrations take precedence over wildcard
/// `(typeId, nil)` registrations, which in turn take precedence over `fallbackRenderer`.
public struct ArcaBlockRendererKey: Hashable, Sendable {
    public let typeId: String
    public let schemaVersion: UInt32?

    public init(typeId: String, schemaVersion: UInt32? = nil) {
        self.typeId = typeId
        self.schemaVersion = schemaVersion
    }
}

/// Type-erased SwiftUI block renderer closure executed on `@MainActor`.
public typealias ArcaBlockRenderer = @MainActor @Sendable (ArcaBlockRenderContext) -> AnyView

/// Context delivered to every registered block renderer, providing read access to the block,
/// document data source, derived projections, local UI state, host actions, and recursive
/// slot/child rendering for both official containers and app-defined custom `131` blocks.
@MainActor
public struct ArcaBlockRenderContext {
    public let blockId: ArcaId
    public let block: ArcaBlockNodeSnapshot
    public let dataSource: any ArcaBlockDataSource
    public let registry: ArcaBlockRendererRegistry
    public let theme: ArcaBlockTheme
    public let derivedStore: ArcaDocumentDerivedStore
    public let localState: ArcaBlockLocalState
    public let actions: ArcaBlockActions
    public let isEditable: Bool
    public let focusedTextId: Binding<ArcaId?>
    public let editorController: ArcaEditorController?

    public init(
        blockId: ArcaId,
        block: ArcaBlockNodeSnapshot,
        dataSource: any ArcaBlockDataSource,
        registry: ArcaBlockRendererRegistry,
        theme: ArcaBlockTheme = .default,
        derivedStore: ArcaDocumentDerivedStore,
        localState: ArcaBlockLocalState,
        actions: ArcaBlockActions = .none,
        isEditable: Bool = false,
        focusedTextId: Binding<ArcaId?> = .constant(nil),
        editorController: ArcaEditorController? = nil
    ) {
        self.blockId = blockId
        self.block = block
        self.dataSource = dataSource
        self.registry = registry
        self.theme = theme
        self.derivedStore = derivedStore
        self.localState = localState
        self.actions = actions
        self.isEditable = isEditable
        self.focusedTextId = focusedTextId
        self.editorController = editorController
    }

    public init(
        blockId: ArcaId,
        block: ArcaBlockNodeSnapshot,
        dataSource: any ArcaBlockDataSource,
        registry: ArcaBlockRendererRegistry,
        theme: ArcaBlockTheme = .default,
        derived: ArcaDocumentDerivedContext,
        localState: ArcaBlockLocalState,
        actions: ArcaBlockActions = .none,
        isEditable: Bool = false,
        focusedTextId: Binding<ArcaId?> = .constant(nil),
        editorController: ArcaEditorController? = nil
    ) {
        self.init(
            blockId: blockId,
            block: block,
            dataSource: dataSource,
            registry: registry,
            theme: theme,
            derivedStore: ArcaDocumentDerivedStore(initial: derived),
            localState: localState,
            actions: actions,
            isEditable: isEditable,
            focusedTextId: focusedTextId,
            editorController: editorController
        )
    }

    /// Snapshot of all derived document projections. Prefer scoped accessors
    /// (`listOrdinal`, `derivedStore.tocEntries`, `derivedStore.footnoteIndex`) inside views
    /// to preserve per-block `@Observable` isolation.
    public var derived: ArcaDocumentDerivedContext {
        derivedStore.snapshot()
    }

    /// `true` only when both `isEditable` is enabled AND the backing data source supports
    /// embedded local-first inline editing (`ArcaObservableDocument`).
    public var canEditInline: Bool {
        isEditable && dataSource.observableDocument != nil
    }

    public var style: ArcaBlockStyle {
        ArcaBlockStyle.parse(block: block)
    }

    public var listOrdinal: ArcaListOrdinalEntry? {
        derivedStore.ordinalBox(for: blockId).entry
    }

    public func slotChildren(_ slot: String) -> [ArcaId] {
        if dataSource.observableDocument != nil {
            return block.children(inSlot: slot)
        }
        return dataSource.slotChildren(parent: blockId, slot: slot)
    }

    /// Recursively renders one child block inside its own `@Observable`-isolated `ArcaBlockNodeView`.
    public func renderBlock(id childId: ArcaId) -> AnyView {
        AnyView(
            ArcaBlockNodeView(
                blockId: childId,
                dataSource: dataSource,
                registry: registry,
                theme: theme,
                derivedStore: derivedStore,
                localState: localState,
                actions: actions,
                isEditable: isEditable,
                focusedTextId: focusedTextId,
                editorController: editorController
            )
        )
    }

    /// Recursively renders every attached child block inside `slot` in document order.
    public func renderSlot(_ slot: String, spacing: CGFloat = 6) -> AnyView {
        let childIds = slotChildren(slot)
        guard !childIds.isEmpty else {
            return AnyView(EmptyView())
        }
        let contextCopy = self
        return AnyView(
            VStack(alignment: .leading, spacing: spacing) {
                ForEach(childIds, id: \.self) { childId in
                    contextCopy.renderBlock(id: childId)
                }
            }
        )
    }
}

/// Extensible SwiftUI block renderer registry (`BK11`, `ADR-0023`).
///
/// Supports registering official catalog blocks and app-defined custom `131` blocks
/// without modifying runtime enums, C ABI symbols, or wire schemas.
public struct ArcaBlockRendererRegistry: Sendable {
    private var renderers: [ArcaBlockRendererKey: ArcaBlockRenderer]
    public var fallbackRenderer: ArcaBlockRenderer

    public init(
        renderers: [ArcaBlockRendererKey: ArcaBlockRenderer] = [:],
        fallbackRenderer: @escaping ArcaBlockRenderer = ArcaBlockRendererRegistry.defaultFallbackRenderer
    ) {
        self.renderers = renderers
        self.fallbackRenderer = fallbackRenderer
    }

    public mutating func register(
        typeId: String,
        schemaVersion: UInt32? = nil,
        renderer: @escaping ArcaBlockRenderer
    ) {
        renderers[ArcaBlockRendererKey(typeId: typeId, schemaVersion: schemaVersion)] = renderer
    }

    public mutating func register<V: View>(
        typeId: String,
        schemaVersion: UInt32? = nil,
        @ViewBuilder content: @escaping @MainActor @Sendable (ArcaBlockRenderContext) -> V
    ) {
        register(typeId: typeId, schemaVersion: schemaVersion) { context in
            AnyView(content(context))
        }
    }

    public func registering(
        typeId: String,
        schemaVersion: UInt32? = nil,
        renderer: @escaping ArcaBlockRenderer
    ) -> ArcaBlockRendererRegistry {
        var copy = self
        copy.register(typeId: typeId, schemaVersion: schemaVersion, renderer: renderer)
        return copy
    }

    public func registering<V: View>(
        typeId: String,
        schemaVersion: UInt32? = nil,
        @ViewBuilder content: @escaping @MainActor @Sendable (ArcaBlockRenderContext) -> V
    ) -> ArcaBlockRendererRegistry {
        var copy = self
        copy.register(typeId: typeId, schemaVersion: schemaVersion, content: content)
        return copy
    }

    /// Resolves `(typeId, schemaVersion)` > `(typeId, nil)` > `fallbackRenderer`.
    public func resolve(typeId: String, schemaVersion: UInt32) -> ArcaBlockRenderer {
        if let exact = renderers[ArcaBlockRendererKey(typeId: typeId, schemaVersion: schemaVersion)] {
            return exact
        }
        if let wildcard = renderers[ArcaBlockRendererKey(typeId: typeId, schemaVersion: nil)] {
            return wildcard
        }
        return fallbackRenderer
    }

    public func hasRenderer(typeId: String, schemaVersion: UInt32) -> Bool {
        renderers[ArcaBlockRendererKey(typeId: typeId, schemaVersion: schemaVersion)] != nil
            || renderers[ArcaBlockRendererKey(typeId: typeId, schemaVersion: nil)] != nil
    }

    /// Returns `true` when an explicit renderer (exact version or type-level wildcard) is
    /// registered for `typeId`, excluding `fallbackRenderer`.
    public func hasExplicitRenderer(typeId: String, schemaVersion: UInt32? = nil) -> Bool {
        if let schemaVersion {
            return renderers[ArcaBlockRendererKey(typeId: typeId, schemaVersion: schemaVersion)] != nil
                || renderers[ArcaBlockRendererKey(typeId: typeId, schemaVersion: nil)] != nil
        }
        return renderers.keys.contains { $0.typeId == typeId }
    }

    public var registeredKeys: Set<ArcaBlockRendererKey> {
        Set(renderers.keys)
    }

    @MainActor
    public func render(_ context: ArcaBlockRenderContext) -> AnyView {
        resolve(typeId: context.block.typeId, schemaVersion: context.block.schemaVersion)(context)
    }

    /// Sorted list of all 24 official component definition `type_id`s in
    /// `schemas/component-registry-official.json` (`ADR-0023` decision 1).
    public static let officialTypeIds: [String] = [
        "core.audio",
        "core.blockquote",
        "core.callout",
        "core.chart-view",
        "core.code-block",
        "core.column",
        "core.column-group",
        "core.dataset",
        "core.details",
        "core.equation",
        "core.excalidraw",
        "core.file",
        "core.footnote-definition",
        "core.heading",
        "core.horizontal-rule",
        "core.image",
        "core.media-embed",
        "core.paragraph",
        "core.table",
        "core.table-column",
        "core.table-row",
        "core.table-view",
        "core.toc",
        "core.video",
    ]

    /// Empty registry dispatching every block to `defaultFallbackRenderer`.
    public static let empty = ArcaBlockRendererRegistry()

    /// Standard registry populated with dedicated renderers for all 24 official definitions.
    public static let standard: ArcaBlockRendererRegistry = {
        var registry = ArcaBlockRendererRegistry()
        registry.registerOfficialTextBlocks()
        registry.registerOfficialContainerBlocks()
        registry.registerOfficialMediaAndCanvasBlocks()
        registry.registerOfficialTableAndDataBlocks()
        return registry
    }()

    /// Safe fallback view for unregistered or future custom `131` block definitions.
    public static let defaultFallbackRenderer: ArcaBlockRenderer = { context in
        AnyView(ArcaUnknownBlockFallbackView(context: context))
    }
}

@MainActor
private struct ArcaUnknownBlockFallbackView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "cube.transparent")
                    .foregroundStyle(.secondary)
                Text("\(context.block.typeId)@\(context.block.schemaVersion)")
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
            }
            if let textId = context.block.primaryOwnedTextId,
               let text = context.dataSource.textSnapshot(id: textId),
               !text.visibleText.isEmpty {
                Text(text.visibleText)
                    .font(.body)
            }
            ForEach(context.block.sortedSlotNames, id: \.self) { slotName in
                context.renderSlot(slotName)
            }
        }
        .padding(8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 6)
                .fill(Color.secondary.opacity(0.08))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 6)
                .strokeBorder(Color.secondary.opacity(0.25), style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
        )
    }
}
