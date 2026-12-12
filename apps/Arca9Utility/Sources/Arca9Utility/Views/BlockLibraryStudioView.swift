import Arca9SwiftUI
import SwiftUI

struct BlockLibraryStudioView: View {
    @Bindable var store: BlockLibraryStore

    var body: some View {
        VStack(spacing: 12) {
            BlockLibraryToolbarView(store: store)

            if let replicaA = store.replicaA, let replicaB = store.replicaB, let presence = store.presence {
                HStack(alignment: .top, spacing: 12) {
                    BlockLibraryReplicaPaneView(
                        title: "Replica A — Alice (Actor 0x11)",
                        badgeText: "Editable",
                        accentColor: .blue,
                        document: replicaA,
                        presence: presence.alice,
                        registry: store.registry,
                        actions: store.actions,
                        localState: store.localStateA,
                        editorController: store.editorControllerA,
                        isEditable: true,
                        storeForPopovers: store
                    )

                    BlockLibraryReplicaPaneView(
                        title: "Replica B — Bob (Actor 0x22)",
                        badgeText: store.replicaBEditable ? "Editable" : "Read-Only",
                        accentColor: .purple,
                        document: replicaB,
                        presence: presence.bob,
                        registry: store.registry,
                        actions: store.actions,
                        localState: store.localStateB,
                        editorController: store.editorControllerB,
                        isEditable: store.replicaBEditable,
                        storeForPopovers: nil
                    )
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ProgressView("Starting live relay & seeding 24 official + 2 custom 131 blocks…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .padding(16)
        .task {
            await store.start()
        }
    }
}

struct BlockLibraryToolbarView: View {
    @Bindable var store: BlockLibraryStore
    @State private var showingLinkPopover: Bool = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 12) {
                HStack(spacing: 8) {
                    Text("Arca-9 Utility — Block Library Studio")
                        .font(.title3.weight(.semibold))

                    Label(
                        store.converged ? "CONVERGED" : "SYNCING",
                        systemImage: store.converged ? "checkmark.seal.fill" : "arrow.triangle.2.circlepath"
                    )
                    .font(.caption.weight(.bold))
                    .foregroundStyle(store.converged ? .green : .orange)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(.quaternary, in: Capsule())

                    Text("24 Official + 2 Custom 131")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(.quaternary.opacity(0.6), in: Capsule())
                }

                Spacer()

                VStack(alignment: .trailing, spacing: 2) {
                    Text("Relay: \(store.relayURLString)")
                        .font(.system(.caption, design: .monospaced))
                    Text("Engine: \(store.engineTurnCount) turns · Main-Thread FFI: \(store.mainThreadTurnCount)")
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(store.mainThreadTurnCount == 0 ? .green : .red)
                }
            }

            Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 8) {
                GridRow {
                    BlockLibraryFormattingBarView(store: store, showingLinkPopover: $showingLinkPopover)
                    groupSeparator
                    historyControls
                    groupSeparator
                    insertControls
                }
                GridRow {
                    structureControls
                    groupSeparator
                    tableMenu
                    groupSeparator
                    HStack(spacing: 8) {
                        Toggle("Replica B Editable", isOn: $store.replicaBEditable)
                            .toggleStyle(.switch)
                            .font(.callout)
                            .fixedSize()

                        Spacer(minLength: 12)

                        Text(store.lastActionBanner)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                }
            }
            .controlSize(.regular)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
    }

    private var groupSeparator: some View {
        Rectangle().fill(.separator).frame(width: 1, height: 18)
    }

    private var historyControls: some View {
        HStack(spacing: 6) {
            Button {
                Task { await store.undo() }
            } label: {
                Label("Undo", systemImage: "arrow.uturn.backward")
            }
            .buttonStyle(.bordered)
            .disabled(!(store.replicaA?.canUndo ?? false))

            Button {
                Task { await store.redo() }
            } label: {
                Label("Redo", systemImage: "arrow.uturn.forward")
            }
            .buttonStyle(.bordered)
            .disabled(!(store.replicaA?.canRedo ?? false))
        }
    }

    private var insertControls: some View {
        HStack(spacing: 6) {
            Menu {
                ForEach(BlockLibraryStore.slashCatalog) { item in
                    Button {
                        Task { await store.applySlashCommand(item) }
                    } label: {
                        Label(item.title, systemImage: item.symbolName)
                    }
                }
            } label: {
                Label("Insert", systemImage: "plus.square.on.square")
            }
            .fixedSize()

            Menu {
                ForEach(BlockLibraryStore.mentionCatalog) { person in
                    Button {
                        Task { await store.applyMention(person) }
                    } label: {
                        Text("@\(person.label) — \(person.role)")
                    }
                }
            } label: {
                Label("Mention", systemImage: "at")
            }
            .fixedSize()

            Menu {
                Button {
                    Task { await store.appendParagraph() }
                } label: {
                    Label("Add Paragraph", systemImage: "text.badge.plus")
                }
                Button {
                    Task { await store.appendCallout() }
                } label: {
                    Label("Add Callout", systemImage: "lightbulb.min")
                }
                Divider()
                Button {
                    Task { await store.toggleFirstTask() }
                } label: {
                    Label("Toggle First Task", systemImage: "checklist")
                }
            } label: {
                Label("Quick Blocks", systemImage: "square.stack.3d.up")
            }
            .fixedSize()

            Button {
                Task { await store.appendCustomMentionCard() }
            } label: {
                Label("Custom 131", systemImage: "puzzlepiece.extension")
            }
            .buttonStyle(.borderedProminent)
        }
        .fixedSize()
    }

    private var structureControls: some View {
        HStack(spacing: 6) {
            Button {
                Task { await store.moveSelectedBlock(delta: -1) }
            } label: {
                Label("Up", systemImage: "arrow.up")
            }
            .buttonStyle(.bordered)
            .help("Move active block up (Option+Up)")

            Button {
                Task { await store.moveSelectedBlock(delta: 1) }
            } label: {
                Label("Down", systemImage: "arrow.down")
            }
            .buttonStyle(.bordered)
            .help("Move active block down (Option+Down)")

            Button {
                store.toggleLockSelectedBlock()
            } label: {
                Label(
                    store.isSelectedBlockLocked ? "Locked" : "Lock",
                    systemImage: store.isSelectedBlockLocked ? "lock.fill" : "lock.open"
                )
            }
            .buttonStyle(.bordered)
            .tint(store.isSelectedBlockLocked ? .orange : nil)
            .help("Guard active block with onBeforeBlockDelete")

            Button(role: .destructive) {
                Task { _ = await store.deleteSelectedBlock() }
            } label: {
                Label("Delete", systemImage: "trash")
            }
            .buttonStyle(.bordered)
        }
    }

    private var tableMenu: some View {
        Menu {
            Section("Table") {
                Button {
                    Task { await store.addRowToActiveTable() }
                } label: {
                    Label("Add Row", systemImage: "plus.rectangle.on.rectangle")
                }
                Button {
                    Task { await store.removeLastRowFromActiveTable() }
                } label: {
                    Label("Remove Last Row", systemImage: "minus.rectangle")
                }
                Button {
                    Task { await store.addColumnToActiveTable() }
                } label: {
                    Label("Add Table Column", systemImage: "rectangle.split.3x1")
                }
                Button {
                    Task { await store.removeLastColumnFromActiveTable() }
                } label: {
                    Label("Remove Last Column", systemImage: "rectangle.split.2x1")
                }
                Button {
                    Task { await store.toggleHeaderOnActiveTable() }
                } label: {
                    Label("Toggle Header Row", systemImage: "tablecells")
                }
            }
            Section("Layout Columns") {
                Button {
                    Task { await store.addColumnToActiveColumnGroup() }
                } label: {
                    Label("Add Layout Column", systemImage: "rectangle.split.3x1.fill")
                }
            }
        } label: {
            Label("Table & Columns", systemImage: "tablecells")
        }
        .fixedSize()
    }
}

private struct BlockLibraryFormattingBarView: View {
    @Bindable var store: BlockLibraryStore
    @Binding var showingLinkPopover: Bool

    var body: some View {
        let marks = store.activeMarks
        HStack(spacing: 6) {
            markButton(label: "B", markKey: "core.bold", isActive: marks.bold, isBold: true)
            markButton(label: "I", markKey: "core.italic", isActive: marks.italic, isItalic: true)
            markButton(label: "U", markKey: "core.underline", isActive: marks.underline, isUnderline: true)
            markButton(label: "</>", markKey: "core.code", isActive: marks.code, isMono: true)
            markButton(label: "S", markKey: "core.strikethrough", isActive: marks.strikethrough, isStrike: true)

            Button {
                if marks.linkUrl != nil {
                    Task { await store.toggleActiveLink() }
                } else {
                    showingLinkPopover = true
                }
            } label: {
                Image(systemName: marks.linkUrl != nil ? "link.badge.minus" : "link")
                    .font(.body)
                    .frame(width: 24, height: 16)
            }
            .buttonStyle(.bordered)
            .tint(marks.linkUrl != nil ? .accentColor : nil)
            .disabled(!store.hasActiveSelection)
            .help(marks.linkUrl != nil ? "Remove link (\(marks.linkUrl ?? ""))" : "Apply link to selection")
            .popover(isPresented: $showingLinkPopover, arrowEdge: .bottom) {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Apply Link")
                        .font(.headline)
                    TextField("https://arca9.dev", text: $store.activeLinkDraft)
                        .textFieldStyle(.roundedBorder)
                        .frame(width: 240)
                        .onSubmit {
                            showingLinkPopover = false
                            Task { await store.toggleActiveLink() }
                        }
                    HStack {
                        Spacer()
                        Button("Cancel") {
                            showingLinkPopover = false
                        }
                        Button("Apply") {
                            showingLinkPopover = false
                            Task { await store.toggleActiveLink() }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                }
                .padding(12)
            }
        }
    }

    @ViewBuilder
    private func markButton(
        label: String,
        markKey: String,
        isActive: Bool,
        isBold: Bool = false,
        isItalic: Bool = false,
        isUnderline: Bool = false,
        isMono: Bool = false,
        isStrike: Bool = false
    ) -> some View {
        Button {
            Task { await store.toggleActiveMark(markKey) }
        } label: {
            Text(label)
                .font(isMono ? .system(.callout, design: .monospaced) : .body)
                .fontWeight(isBold ? .bold : .semibold)
                .italic(isItalic)
                .underline(isUnderline)
                .strikethrough(isStrike)
                .frame(width: 24, height: 16)
        }
        .buttonStyle(.bordered)
        .tint(isActive ? .accentColor : nil)
        .disabled(!store.hasActiveSelection)
    }
}

private struct BlockLibraryTriggerPopoverOverlayView: View {
    let store: BlockLibraryStore

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let slash = store.editorControllerA.slashTrigger {
                let items = store.filteredSlashItems(query: slash.query)
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Label("Slash Command: /\(slash.query)", systemImage: "command")
                            .font(.caption.weight(.semibold))
                        Spacer()
                        Button("Esc") {
                            slash.dismiss()
                        }
                        .buttonStyle(.borderless)
                        .font(.caption2)
                    }
                    if items.isEmpty {
                        Text("No matching blocks.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                ForEach(items) { item in
                                    Button {
                                        Task { await store.applySlashCommand(item) }
                                    } label: {
                                        Label(item.title, systemImage: item.symbolName)
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                }
                            }
                        }
                    }
                }
                .padding(8)
                .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 8))
                .overlay(
                    RoundedRectangle(cornerRadius: 8)
                        .strokeBorder(Color.accentColor.opacity(0.35), lineWidth: 1)
                )
            }

            if let mention = store.editorControllerA.mentionTrigger {
                let people = store.filteredMentions(query: mention.query)
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Label("Mention: @\(mention.query)", systemImage: "at")
                            .font(.caption.weight(.semibold))
                        Spacer()
                        Button("Esc") {
                            mention.dismiss()
                        }
                        .buttonStyle(.borderless)
                        .font(.caption2)
                    }
                    if people.isEmpty {
                        Text("No matching mentions.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        HStack(spacing: 6) {
                            ForEach(people) { person in
                                Button {
                                    Task { await store.applyMention(person) }
                                } label: {
                                    Text("@\(person.label)")
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                    }
                }
                .padding(8)
                .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 8))
                .overlay(
                    RoundedRectangle(cornerRadius: 8)
                        .strokeBorder(Color.indigo.opacity(0.35), lineWidth: 1)
                )
            }
        }
    }
}

private struct BlockLibraryReplicaHeaderView: View {
    let title: String
    let badgeText: String
    let accentColor: Color
    var document: ArcaObservableDocument
    let presence: ArcaPresenceSession
    let isEditable: Bool

    var body: some View {
        HStack(spacing: 8) {
            Circle()
                .fill(accentColor)
                .frame(width: 9, height: 9)
            Text(title)
                .font(.headline)
                .lineLimit(1)
                .layoutPriority(1)
            Text(badgeText)
                .font(.caption2.weight(.semibold))
                .foregroundStyle(isEditable ? accentColor : .secondary)
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background(accentColor.opacity(isEditable ? 0.14 : 0.06), in: Capsule())

            Spacer(minLength: 0)

            Text("\(document.blocks.count) blocks")
                .lineLimit(1)
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)

            Text(document.stateHash.hex.prefix(12) + "…")
                .lineLimit(1)
                .font(.system(.caption2, design: .monospaced))
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
            StudioParticipantsButton(session: presence)
        }
    }
}

private struct BlockLibraryReplicaPaneView: View {
    let title: String
    let badgeText: String
    let accentColor: Color
    var document: ArcaObservableDocument
    let presence: ArcaPresenceSession
    let registry: ArcaBlockRendererRegistry
    let actions: ArcaBlockActions
    let localState: ArcaBlockLocalState
    let editorController: ArcaEditorController
    let isEditable: Bool
    let storeForPopovers: BlockLibraryStore?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            BlockLibraryReplicaHeaderView(
                title: title,
                badgeText: badgeText,
                accentColor: accentColor,
                document: document,
                presence: presence,
                isEditable: isEditable
            )

            if let storeForPopovers,
               editorController.slashTrigger != nil || editorController.mentionTrigger != nil {
                BlockLibraryTriggerPopoverOverlayView(store: storeForPopovers)
            }

            ScrollViewReader { proxy in
                ScrollView {
                    ArcaDocumentView(
                        document: document,
                        registry: registry,
                        theme: .default,
                        isEditable: isEditable,
                        actions: actions,
                        localState: localState,
                        editorController: editorController
                    )
                    .arcaPresence(presence)
                }
                .onChange(of: presence.followedParticipant?.textId) { _, textId in
                    if let textId, let root = document.studioRoot(containing: textId) {
                        proxy.scrollTo(root, anchor: .center)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.background, in: RoundedRectangle(cornerRadius: 8))
            .overlay(
                RoundedRectangle(cornerRadius: 8)
                    .strokeBorder(accentColor.opacity(0.3), lineWidth: 1)
            )
        }
        .padding(12)
        .frame(minWidth: 0, maxWidth: .infinity, maxHeight: .infinity)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
    }
}

extension ArcaObservableDocument {
    /// The lazy document stack mounts root blocks. A followed text can belong to
    /// a descendant (for example a table cell) without being a scroll target itself.
    func studioRoot(containing textId: ArcaId) -> ArcaId? {
        var visited: Set<ArcaId> = []
        for root in rootChildren {
            var pending = [root]
            while let id = pending.popLast() {
                guard visited.insert(id).inserted, let block = blockSnapshot(id: id) else { continue }
                if block.fields.values.contains(.ownedText(textId)) { return root }
                pending.append(contentsOf: block.slots.values.joined())
            }
        }
        return nil
    }
}
