import AppKit
import SwiftUI

enum WorkspaceMode: String, CaseIterable, Identifiable {
    case blockLibrary = "Block Library"
    case editor = "Collaborative Studio"
    case replay = "Replay Cockpit"

    var id: String { rawValue }
}

// SwiftUI's segmented picker gives all three titles equal widths. Let AppKit
// size each segment to its title and share the remaining space equally.
struct WorkspaceModePicker: NSViewRepresentable {
    @Binding var selection: String

    func makeCoordinator() -> Coordinator { Coordinator(selection: $selection) }

    func makeNSView(context: Context) -> NSSegmentedControl {
        let control = NSSegmentedControl(
            labels: WorkspaceMode.allCases.map(\.rawValue),
            trackingMode: .selectOne,
            target: context.coordinator,
            action: #selector(Coordinator.selectMode(_:))
        )
        control.segmentDistribution = .fill
        control.setAccessibilityLabel("Workspace")
        return control
    }

    func updateNSView(_ control: NSSegmentedControl, context: Context) {
        context.coordinator.selection = $selection
        let index = WorkspaceMode.allCases.firstIndex { $0.rawValue == selection } ?? 0
        if control.selectedSegment != index { control.selectedSegment = index }
    }

    @MainActor
    final class Coordinator: NSObject {
        var selection: Binding<String>

        init(selection: Binding<String>) { self.selection = selection }

        @objc func selectMode(_ control: NSSegmentedControl) {
            let modes = WorkspaceMode.allCases
            guard modes.indices.contains(control.selectedSegment) else { return }
            selection.wrappedValue = modes[control.selectedSegment].rawValue
        }
    }
}

struct ContentView: View {
    var store: ReplayStore
    var editorStore: CollaborativeEditorStore
    var blockLibraryStore: BlockLibraryStore
    @SceneStorage("workspaceMode") private var workspaceModeRaw: String = WorkspaceMode.blockLibrary.rawValue
    @SceneStorage("selectedStepID") private var selectedStepID: Int?

    private var workspaceMode: WorkspaceMode {
        WorkspaceMode(rawValue: workspaceModeRaw) ?? .blockLibrary
    }

    private var selectedStep: ReplayStep? {
        guard let selectedStepID else {
            return store.report?.steps.first
        }
        return store.report?.steps.first(where: { $0.id == selectedStepID })
    }

    var body: some View {
        Group {
            switch workspaceMode {
            case .blockLibrary:
                BlockLibraryStudioView(store: blockLibraryStore)
            case .editor:
                CollaborativeEditorView(store: editorStore)
            case .replay:
                HSplitView {
                    SidebarView(
                        report: store.report,
                        state: store.state,
                        selectedStepID: $selectedStepID
                    )
                    .frame(minWidth: 248, idealWidth: 276, maxWidth: 340)

                    DetailView(
                        report: store.report,
                        selectedStep: selectedStep,
                        state: store.state
                    )
                    .frame(minWidth: 680, maxWidth: .infinity, maxHeight: .infinity)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .toolbar {
            ToolbarItem(placement: .principal) {
                WorkspaceModePicker(selection: $workspaceModeRaw)
                    .frame(width: 440)
            }
            ToolbarItem(placement: .primaryAction) {
                switch workspaceMode {
                case .blockLibrary:
                    Button {
                        Task {
                            await blockLibraryStore.appendCustomMentionCard()
                        }
                    } label: {
                        Label("Add Custom 131", systemImage: "puzzlepiece.extension")
                            .labelStyle(.titleAndIcon)
                            .padding(.horizontal, 8)
                    }
                case .editor:
                    Button {
                        Task {
                            await editorStore.runConcurrentEditAndSelectionRemapDemo()
                        }
                    } label: {
                        Label("Sync Proof", systemImage: "arrow.triangle.2.circlepath")
                            .labelStyle(.titleAndIcon)
                            .padding(.horizontal, 8)
                    }
                case .replay:
                    Button {
                        store.runReplay()
                    } label: {
                        Label("Run Replay", systemImage: "play.fill")
                            .labelStyle(.titleAndIcon)
                            .padding(.horizontal, 8)
                    }
                    .disabled(store.state == .running)
                }
            }
        }
        .task {
            if store.report == nil, store.state == .idle {
                store.runReplay()
            }
        }
    }
}
