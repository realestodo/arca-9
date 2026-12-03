import AppKit
import SwiftUI

@main
struct Arca9UtilityApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var replayStore = ReplayStore()
    @State private var editorStore = CollaborativeEditorStore()
    @State private var blockLibraryStore = BlockLibraryStore()

    var body: some Scene {
        WindowGroup("Arca-9 Utility", id: "main") {
            ContentView(
                store: replayStore,
                editorStore: editorStore,
                blockLibraryStore: blockLibraryStore
            )
                .frame(minWidth: 1120, minHeight: 720)
        }
        .commands {
            CommandGroup(after: .newItem) {
                Button("Run Concurrent Sync Proof") {
                    Task {
                        await editorStore.runConcurrentEditAndSelectionRemapDemo()
                    }
                }
                .keyboardShortcut("k", modifiers: [.command])

                Button("Run Replay") {
                    replayStore.runReplay()
                }
                .keyboardShortcut("r", modifiers: [.command])
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }
}
