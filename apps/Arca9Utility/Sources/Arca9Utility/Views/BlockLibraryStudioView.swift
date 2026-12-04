import Arca9SwiftUI
import SwiftUI

struct BlockLibraryStudioView: View {
    @Bindable var store: BlockLibraryStore

    var body: some View {
        VStack(spacing: 12) {
            BlockLibraryToolbarView(store: store)

            if let replicaA = store.replicaA, let replicaB = store.replicaB {
                HStack(alignment: .top, spacing: 12) {
                    BlockLibraryReplicaPaneView(
                        title: "Replica A — Alice (Actor 0x11)",
                        badgeText: "Editable",
                        accentColor: .blue,
                        document: replicaA,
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

private struct BlockLibraryToolbarView: View {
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

            // Live Formatting Bar + Undo/Redo + Quick Insert
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    BlockLibraryFormattingBarView(
                        store: store,
                        showingLinkPopover: $showingLinkPopover
                    )

                    Divider().frame(height: 16)

                    Button {
                        Task { await store.undo() }
                    } label: {
                        Label("Undo", systemImage: "arrow.uturn.backward")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(!(store.replicaA?.canUndo ?? false))

                    Button {
                        Task { await store.redo() }
                    } label: {
                        Label("Redo", systemImage: "arrow.uturn.forward")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(!(store.replicaA?.canRedo ?? false))

                    Divider().frame(height: 16)

                    Menu {
                        ForEach(BlockLibraryStore.slashCatalog) { item in
                            Button {
                                Task { await store.applySlashCommand(item) }
                            } label: {
                                Label(item.title, systemImage: item.symbolName)
                            }
                        }
                    } label: {
                        Label("/ Insert", systemImage: "plus.square.on.square")
                    }
                    .controlSize(.small)

                    Menu {
                        ForEach(BlockLibraryStore.mentionCatalog) { person in
                            Button {
                                Task { await store.applyMention(person) }
                            } label: {
                                Text("@\(person.label) — \(person.role)")
                            }
                        }
                    } label: {
                        Label("@ Mention", systemImage: "at")
                    }
                    .controlSize(.small)

                    Button {
                        Task { await store.appendParagraph() }
                    } label: {
                        Label("Add Paragraph", systemImage: "text.badge.plus")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    Button {
                        Task { await store.appendCallout() }
                    } label: {
                        Label("Add Callout", systemImage: "lightbulb.min")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    Button {
                        Task { await store.appendCustomMentionCard() }
                    } label: {
                        Label("Custom 131", systemImage: "puzzlepiece.extension")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)

                    Button {
                        Task { await store.toggleFirstTask() }
                    } label: {
                        Label("Toggle Task", systemImage: "checklist")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }

            // Block, Lock, Table & Column Controls + Live Banner
            HStack(spacing: 8) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        Button {
                            Task { await store.moveSelectedBlock(delta: -1) }
                        } label: {
                            Label("Up", systemImage: "arrow.up")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .help("Move active block up (Option+Up)")

                        Button {
                            Task { await store.moveSelectedBlock(delta: 1) }
                        } label: {
                            Label("Down", systemImage: "arrow.down")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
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
                        .controlSize(.small)
                        .help("Guard active block with onBeforeBlockDelete")

                        Button(role: .destructive) {
                            Task { _ = await store.deleteSelectedBlock() }
                        } label: {
                            Label("Delete", systemImage: "trash")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Divider().frame(height: 16)

                        Button {
                            Task { await store.addRowToActiveTable() }
                        } label: {
                            Label("+ Row", systemImage: "tablecells.badge.ellipsis")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            Task { await store.removeLastRowFromActiveTable() }
                        } label: {
                            Text("- Row")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            Task { await store.addColumnToActiveTable() }
                        } label: {
                            Text("+ Tbl Col")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            Task { await store.removeLastColumnFromActiveTable() }
                        } label: {
                            Text("- Tbl Col")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            Task { await store.toggleHeaderOnActiveTable() }
                        } label: {
                            Text("Header")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Button {
                            Task { await store.addColumnToActiveColumnGroup() }
                        } label: {
                            Label("+ Layout Col", systemImage: "rectangle.split.3x1")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        Divider().frame(height: 16)

                        Toggle("Replica B Editable", isOn: $store.replicaBEditable)
                            .toggleStyle(.switch)
                            .controlSize(.small)
                            .font(.caption)
                    }
                }

                Spacer(minLength: 8)

                Text(store.lastActionBanner)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
        }
        .padding(12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
    }
}

private struct BlockLibraryFormattingBarView: View {
    @Bindable var store: BlockLibraryStore
    @Binding var showingLinkPopover: Bool

    var body: some View {
        let marks = store.activeMarks
        HStack(spacing: 4) {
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
            }
            .buttonStyle(.bordered)
            .tint(marks.linkUrl != nil ? .accentColor : nil)
            .controlSize(.small)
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
                .font(isMono ? .system(.caption, design: .monospaced) : .caption)
                .fontWeight(isBold ? .bold : .semibold)
                .italic(isItalic)
                .underline(isUnderline)
                .strikethrough(isStrike)
                .frame(minWidth: 18)
        }
        .buttonStyle(.bordered)
        .tint(isActive ? .accentColor : nil)
        .controlSize(.small)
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
    let isEditable: Bool

    var body: some View {
        HStack(spacing: 8) {
            Circle()
                .fill(accentColor)
                .frame(width: 9, height: 9)
            Text(title)
                .font(.headline)
            Text(badgeText)
                .font(.caption2.weight(.semibold))
                .foregroundStyle(isEditable ? accentColor : .secondary)
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background(accentColor.opacity(isEditable ? 0.14 : 0.06), in: Capsule())

            Spacer()

            Text("\(document.blocks.count) blocks")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)

            Text(document.stateHash.hex.prefix(12) + "…")
                .font(.system(.caption2, design: .monospaced))
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
        }
    }
}

private struct BlockLibraryReplicaPaneView: View {
    let title: String
    let badgeText: String
    let accentColor: Color
    var document: ArcaObservableDocument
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
                isEditable: isEditable
            )

            if let storeForPopovers {
                BlockLibraryTriggerPopoverOverlayView(store: storeForPopovers)
            }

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
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.background, in: RoundedRectangle(cornerRadius: 8))
            .overlay(
                RoundedRectangle(cornerRadius: 8)
                    .strokeBorder(accentColor.opacity(0.3), lineWidth: 1)
            )
        }
        .padding(12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
    }
}
