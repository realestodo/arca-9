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
                        isEditable: true
                    )

                    BlockLibraryReplicaPaneView(
                        title: "Replica B — Bob (Actor 0x22)",
                        badgeText: store.replicaBEditable ? "Editable" : "Read-Only",
                        accentColor: .purple,
                        document: replicaB,
                        registry: store.registry,
                        actions: store.actions,
                        localState: store.localStateB,
                        isEditable: store.replicaBEditable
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

            HStack(spacing: 8) {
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
                    Label("Add Custom Mention Card", systemImage: "puzzlepiece.extension")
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

                Toggle("Replica B Editable", isOn: $store.replicaBEditable)
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .font(.caption)

                Spacer()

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
    let isEditable: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            BlockLibraryReplicaHeaderView(
                title: title,
                badgeText: badgeText,
                accentColor: accentColor,
                document: document,
                isEditable: isEditable
            )

            ScrollView {
                ArcaDocumentView(
                    document: document,
                    registry: registry,
                    theme: .default,
                    isEditable: isEditable,
                    actions: actions,
                    localState: localState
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
