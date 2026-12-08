import Arca9SwiftUI
import SwiftUI

struct CollaborativeEditorView: View {
    var store: CollaborativeEditorStore

    var body: some View {
        VStack(spacing: 12) {
            RelayConvergenceHeaderView(store: store)

            VSplitView {
                Group {
                    if let replicaA = store.replicaA, let replicaB = store.replicaB {
                        HStack(alignment: .top, spacing: 12) {
                            ReplicaEditorPaneView(
                                title: "Replica A — Alice (Actor 0x01)",
                                authorName: "alice",
                                accentColor: .blue,
                                document: replicaA,
                                ackCount: store.ackCountA,
                                onAddComment: {
                                    store.addSampleComment(on: replicaA, author: "alice")
                                }
                            )

                            ReplicaEditorPaneView(
                                title: "Replica B — Bob (Actor 0x02)",
                                authorName: "bob",
                                accentColor: .purple,
                                document: replicaB,
                                ackCount: store.ackCountB,
                                onAddComment: {
                                    store.addSampleComment(on: replicaB, author: "bob")
                                }
                            )
                        }
                    } else {
                        ProgressView("Initializing runtime replicas…")
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
                .frame(minHeight: 300, maxHeight: .infinity)
                .padding(.bottom, 6)

                PatchInspectorFooterView(store: store)
                    .frame(minHeight: 150, idealHeight: 190, maxHeight: 340)
                    .padding(.top, 6)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .padding(16)
        .task {
            await store.startLiveRelayAndSeedIfNeeded()
        }
    }
}

private struct RelayConvergenceHeaderView: View {
    var store: CollaborativeEditorStore

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 12) {
                HStack(spacing: 8) {
                    Text("Arca-9 Utility — Collaborative Studio")
                        .font(.title3.weight(.semibold))
                        .lineLimit(1)
                    Label(
                        store.isConverged ? "CONVERGED" : "SYNCING",
                        systemImage: store.isConverged ? "checkmark.seal.fill" : "arrow.triangle.2.circlepath"
                    )
                    .font(.caption.weight(.bold))
                    .foregroundStyle(store.isConverged ? .green : .orange)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(.quaternary, in: Capsule())
                    .fixedSize()
                }

                Spacer(minLength: 8)

                HStack(spacing: 8) {
                    Button {
                        Task {
                            await store.toggleConnection()
                        }
                    } label: {
                        Label(
                            store.isConnected ? "Disconnect" : "Reconnect",
                            systemImage: store.isConnected ? "wifi.slash" : "wifi"
                        )
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    Button {
                        Task {
                            await store.runConcurrentEditAndSelectionRemapDemo()
                        }
                    } label: {
                        Label("Concurrent Edit + Anchor Remap", systemImage: "bolt.horizontal.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
                .fixedSize()
            }

            HStack(spacing: 12) {
                Text(store.statusBanner)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)

                Spacer(minLength: 8)

                HStack(spacing: 12) {
                    Text("Relay: \(store.relayURLString)")
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Text("StateHash: \((store.replicaA?.stateHash ?? .zero).hex.prefix(16))…")
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
                .fixedSize()
            }
        }
        .padding(12)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
    }
}

private struct ReplicaEditorPaneView: View {
    let title: String
    let authorName: String
    let accentColor: Color
    var document: ArcaObservableDocument
    let ackCount: Int
    let onAddComment: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Circle()
                    .fill(accentColor)
                    .frame(width: 9, height: 9)
                Text(title)
                    .font(.headline)
                Spacer()
                Text("Durable Acks: \(ackCount)")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }

            // Interactive editor toolbar
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    Button("← Grapheme") {
                        document.enqueueUIEdit(label: "moveCaretBackward") { doc in
                            try await doc.moveCaretBackwardByGrapheme()
                        }
                    }
                    .controlSize(.small)

                    Button("Grapheme →") {
                        document.enqueueUIEdit(label: "moveCaretForward") { doc in
                            try await doc.moveCaretForwardByGrapheme()
                        }
                    }
                    .controlSize(.small)

                    Divider().frame(height: 14)

                    Button(document.typingMarks["core.bold"] != nil ? "Bold ✓" : "Bold") {
                        document.enqueueUIEdit(label: "toggleBold") { doc in
                            _ = try await doc.toggleMarkAtSelection(key: "core.bold", value: .bool(true))
                        }
                    }
                    .tint(document.typingMarks["core.bold"] != nil ? .accentColor : nil)
                    .controlSize(.small)

                    Button(document.typingMarks["core.italic"] != nil ? "Italic ✓" : "Italic") {
                        document.enqueueUIEdit(label: "toggleItalic") { doc in
                            _ = try await doc.toggleMarkAtSelection(key: "core.italic", value: .bool(true))
                        }
                    }
                    .tint(document.typingMarks["core.italic"] != nil ? .accentColor : nil)
                    .controlSize(.small)

                    Button("👨‍👩‍👧‍👦 Emoji") {
                        document.enqueueUIEdit(label: "insertEmoji") { doc in
                            _ = try await doc.insertTextAtSelection("👨‍👩‍👧‍👦")
                        }
                    }
                    .controlSize(.small)

                    Button("IME Compose") {
                        document.enqueueUIEdit(label: "imeCompose") { doc in
                            try await doc.beginOrUpdateIMEComposition(
                                markedText: "nihao",
                                selectedRangeWithinMarkedUtf16: ArcaUtf16Range(start: 5, len: 0)
                            )
                        }
                    }
                    .controlSize(.small)

                    Button("IME Commit") {
                        document.enqueueUIEdit(label: "imeCommit") { doc in
                            _ = try await doc.commitIMEComposition(committedText: "你好")
                        }
                    }
                    .controlSize(.small)
                    .disabled(!document.imeState.isComposing)

                    Button("+ Comment") {
                        onAddComment()
                    }
                    .controlSize(.small)

                    Button("Undo") {
                        document.enqueueUIEdit(label: "undo") { doc in
                            _ = try await doc.undo()
                        }
                    }
                    .controlSize(.small)
                    .disabled(!document.canUndo)
                }
            }

            ArcaNativeTextEditor(document: document)
                .frame(minHeight: 220, maxHeight: .infinity)
                .clipShape(RoundedRectangle(cornerRadius: 8))
                .overlay(
                    RoundedRectangle(cornerRadius: 8)
                        .stroke(accentColor.opacity(0.35), lineWidth: 1)
                )

            // Telemetry & Anchor Inspector
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 12) {
                    Text("Scalars: \(document.primaryTextBuffer.totalScalarCount)")
                    Text("UTF-16: \(document.primaryTextBuffer.totalUtf16Count)")
                    Text("Selection(scalar): [\(document.selectionScalarRange.start)..\(document.selectionScalarRange.end))")
                    let u16 = document.selectionUtf16Range
                    Text("UTF-16: (\(u16.start), \(u16.len))")
                }
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(.secondary)

                HStack(spacing: 12) {
                    Text("Hash: \(document.stateHash.hex.prefix(20))…")
                        .font(.system(.caption2, design: .monospaced))
                        .textSelection(.enabled)
                    Spacer()
                    if document.imeState.isComposing {
                        Text("IME Marked: \"\(document.imeState.markedText)\"")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.orange)
                    } else {
                        Text("IME: Committed")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                }

                if !document.comments.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(alignment: .top, spacing: 8) {
                            ForEach(Array(document.comments.keys.sorted(by: { $0.hex < $1.hex })), id: \.self) { cid in
                                if let thread = document.comments[cid] {
                                    let range = document.commentRanges[cid] ?? thread.range
                                    CommentThreadCardView(thread: thread, range: range)
                                }
                            }
                        }
                    }
                }
            }
            .padding(8)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 6))
        }
        .padding(12)
        .frame(minWidth: 0, maxWidth: .infinity, maxHeight: .infinity)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
    }
}

private struct CommentThreadCardView: View {
    let thread: ArcaCommentView
    let range: ArcaScalarRange

    private func displayMetadata(_ value: ArcaMetadataValue) -> String {
        switch value {
        case .text(let text):
            return text
        case .bytes(let data):
            return data.map { String(format: "%02x", $0) }.joined()
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text(thread.status == .resolved ? "Resolved" : "Open")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(thread.status == .resolved ? .green : .orange)
                Text("@\(displayMetadata(thread.createdBy))")
                    .font(.caption2.weight(.medium))
                Text("[\(range.start)..\(range.end))")
                    .font(.system(.caption2, design: .monospaced))
                    .foregroundStyle(.secondary)
            }
            if let quoted = thread.quotedContext, !quoted.isEmpty {
                Text("“\(quoted)”")
                    .font(.caption2.italic())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            ForEach(Array(thread.messages.enumerated()), id: \.offset) { _, message in
                Text("\(displayMetadata(message.author)): \(message.body)")
                    .font(.caption2)
                    .lineLimit(2)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(Color.orange.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
        .overlay(
            RoundedRectangle(cornerRadius: 6)
                .strokeBorder(Color.orange.opacity(0.28), lineWidth: 1)
        )
    }
}

private struct PatchInspectorFooterView: View {
    var store: CollaborativeEditorStore

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Label("Incremental UTF-16 Renderer Patch Stream (patch-format-v1)", systemImage: "waveform.path.ecg")
                    .font(.caption.weight(.semibold))
                Spacer()
                Text("\(store.patchLog.count) recent events")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 3) {
                    ForEach(Array(store.patchLog.enumerated()), id: \.offset) { _, line in
                        Text(line)
                            .font(.system(.caption2, design: .monospaced))
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .frame(minHeight: 100, maxHeight: .infinity)
            .padding(8)
            .background(.black.opacity(0.12), in: RoundedRectangle(cornerRadius: 6))
        }
        .padding(10)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
    }
}
