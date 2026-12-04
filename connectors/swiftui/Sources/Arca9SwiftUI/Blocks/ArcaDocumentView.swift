import Arca9Client
import Foundation
import SwiftUI

/// Per-block `@Observable`-isolated view node (`SW4`, `ADR-0023`).
///
/// When backed by `ArcaObservableDocument`, reads only its own `ArcaBlockProjection`
/// so mutating a sibling block's fields or text produces zero invalidations here.
@MainActor
public struct ArcaBlockNodeView: View {
    public let blockId: ArcaId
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
        dataSource: any ArcaBlockDataSource,
        registry: ArcaBlockRendererRegistry = .standard,
        theme: ArcaBlockTheme = .default,
        derivedStore: ArcaDocumentDerivedStore,
        localState: ArcaBlockLocalState,
        actions: ArcaBlockActions = .none,
        isEditable: Bool = false,
        focusedTextId: Binding<ArcaId?> = .constant(nil),
        editorController: ArcaEditorController? = nil
    ) {
        self.blockId = blockId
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
        dataSource: any ArcaBlockDataSource,
        registry: ArcaBlockRendererRegistry = .standard,
        theme: ArcaBlockTheme = .default,
        derived: ArcaDocumentDerivedContext = .empty,
        localState: ArcaBlockLocalState,
        actions: ArcaBlockActions = .none,
        isEditable: Bool = false,
        focusedTextId: Binding<ArcaId?> = .constant(nil),
        editorController: ArcaEditorController? = nil
    ) {
        self.init(
            blockId: blockId,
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

    /// Reads the block snapshot while isolating `@Observable` tracking strictly to `blockId`
    /// (without registering whole-dictionary tracking on `document.blocks`).
    public func observedBlockSnapshot() -> ArcaBlockNodeSnapshot? {
        if let document = dataSource.observableDocument {
            guard let projection = document.untrackedBlockProjection(id: blockId) else {
                return nil
            }
            return ArcaBlockNodeSnapshot(projection: projection)
        }
        return dataSource.blockSnapshot(id: blockId)
    }

    /// Reads one owned text snapshot while isolating `@Observable` tracking strictly to `textId`
    /// (without registering whole-dictionary tracking on `document.texts`).
    public func observedTextSnapshot(id textId: ArcaId) -> ArcaTextNodeSnapshot? {
        if let document = dataSource.observableDocument {
            guard let projection = document.untrackedTextProjection(id: textId) else {
                return nil
            }
            return ArcaTextNodeSnapshot(projection: projection)
        }
        return dataSource.textSnapshot(id: textId)
    }

    public var body: some View {
        if let snapshot = observedBlockSnapshot() {
            let context = ArcaBlockRenderContext(
                blockId: blockId,
                block: snapshot,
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
            registry.render(context)
        }
    }
}

/// Top-level SwiftUI collaborative document view rendering all 24 official catalog blocks
/// plus custom `131` blocks over either embedded `ArcaObservableDocument` or FFI-free
/// `ArcaThinDocumentStore`.
@MainActor
public struct ArcaDocumentView: View {
    public let dataSource: any ArcaBlockDataSource
    public let registry: ArcaBlockRendererRegistry
    public let theme: ArcaBlockTheme
    public let isEditable: Bool
    public let actions: ArcaBlockActions

    private let externalLocalState: ArcaBlockLocalState?
    private let externalDerivedStore: ArcaDocumentDerivedStore?
    private let externalEditorController: ArcaEditorController?
    @State private var ownedLocalState = ArcaBlockLocalState()
    @State private var ownedDerivedStore = ArcaDocumentDerivedStore()
    @State private var ownedEditorController = ArcaEditorController()
    @State private var focusedTextId: ArcaId? = nil

    public init(
        document: ArcaObservableDocument,
        registry: ArcaBlockRendererRegistry = .standard,
        theme: ArcaBlockTheme = .default,
        isEditable: Bool = true,
        actions: ArcaBlockActions = .none,
        localState: ArcaBlockLocalState? = nil,
        derivedStore: ArcaDocumentDerivedStore? = nil,
        editorController: ArcaEditorController? = nil
    ) {
        self.dataSource = document
        self.registry = registry
        self.theme = theme
        self.isEditable = isEditable
        self.actions = actions
        self.externalLocalState = localState
        self.externalDerivedStore = derivedStore
        self.externalEditorController = editorController
    }

    public init(
        thinStore: ArcaThinDocumentStore,
        registry: ArcaBlockRendererRegistry = .standard,
        theme: ArcaBlockTheme = .default,
        isEditable: Bool = false,
        actions: ArcaBlockActions = .none,
        localState: ArcaBlockLocalState? = nil,
        derivedStore: ArcaDocumentDerivedStore? = nil,
        editorController: ArcaEditorController? = nil
    ) {
        self.dataSource = thinStore
        self.registry = registry
        self.theme = theme
        self.isEditable = isEditable
        self.actions = actions
        self.externalLocalState = localState
        self.externalDerivedStore = derivedStore
        self.externalEditorController = editorController
    }

    public init(
        dataSource: any ArcaBlockDataSource,
        registry: ArcaBlockRendererRegistry = .standard,
        theme: ArcaBlockTheme = .default,
        isEditable: Bool = false,
        actions: ArcaBlockActions = .none,
        localState: ArcaBlockLocalState? = nil,
        derivedStore: ArcaDocumentDerivedStore? = nil,
        editorController: ArcaEditorController? = nil
    ) {
        self.dataSource = dataSource
        self.registry = registry
        self.theme = theme
        self.isEditable = isEditable
        self.actions = actions
        self.externalLocalState = localState
        self.externalDerivedStore = derivedStore
        self.externalEditorController = editorController
    }

    private var activeLocalState: ArcaBlockLocalState {
        externalLocalState ?? ownedLocalState
    }

    private var activeDerivedStore: ArcaDocumentDerivedStore {
        externalDerivedStore ?? ownedDerivedStore
    }

    private var activeEditorController: ArcaEditorController? {
        if let external = externalEditorController {
            return external
        }
        return isEditable ? ownedEditorController : nil
    }

    public var body: some View {
        let rootIds = dataSource.rootChildren
        let store = activeDerivedStore
        let controller = activeEditorController
        controller?.actions = actions
        controller?.activeDataSource = dataSource
        if let document = dataSource.observableDocument {
            store.bindIfNeeded(to: document)
        } else {
            store.syncNonObservable(from: dataSource)
        }

        return LazyVStack(alignment: .leading, spacing: theme.blockSpacing) {
            if rootIds.isEmpty {
                Text("Empty document")
                    .font(theme.captionFont)
                    .foregroundStyle(.tertiary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 8)
            } else {
                ForEach(rootIds, id: \.self) { blockId in
                    ArcaBlockNodeView(
                        blockId: blockId,
                        dataSource: dataSource,
                        registry: registry,
                        theme: theme,
                        derivedStore: store,
                        localState: activeLocalState,
                        actions: actions,
                        isEditable: isEditable,
                        focusedTextId: $focusedTextId,
                        editorController: controller
                    )
                }
            }
        }
        .padding(theme.documentPadding)
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .onAppear {
            if let document = dataSource.observableDocument {
                store.bindIfNeeded(to: document)
            }
        }
        .onDisappear {
            if externalDerivedStore == nil {
                ownedDerivedStore.detach()
            }
        }
    }
}
