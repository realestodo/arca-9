import SwiftUI

enum WorkspaceMode: String, CaseIterable, Identifiable {
    case blockLibrary = "Block Library"
    case editor = "Collaborative Studio"
    case replay = "Replay Cockpit"

    var id: String { rawValue }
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
                NavigationSplitView {
                    SidebarView(
                        report: store.report,
                        state: store.state,
                        selectedStepID: $selectedStepID
                    )
                } detail: {
                    DetailView(
                        report: store.report,
                        selectedStep: selectedStep,
                        state: store.state
                    )
                }
            }
        }
        .toolbar {
            ToolbarItem(placement: .principal) {
                Picker("Mode", selection: $workspaceModeRaw) {
                    ForEach(WorkspaceMode.allCases) { mode in
                        Text(mode.rawValue).tag(mode.rawValue)
                    }
                }
                .pickerStyle(.segmented)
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
                        Label("Add Mention Card", systemImage: "puzzlepiece.extension")
                    }
                case .editor:
                    Button {
                        Task {
                            await editorStore.runConcurrentEditAndSelectionRemapDemo()
                        }
                    } label: {
                        Label("Sync Proof", systemImage: "arrow.triangle.2.circlepath")
                    }
                case .replay:
                    Button {
                        store.runReplay()
                    } label: {
                        Label("Run Replay", systemImage: "play.fill")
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
