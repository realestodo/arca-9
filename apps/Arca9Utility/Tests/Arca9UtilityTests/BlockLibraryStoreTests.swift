import AppKit
import Arca9SwiftUI
import SwiftUI
import XCTest
@testable import Arca9Utility

final class BlockLibraryStoreTests: XCTestCase {
    @MainActor
    func testStudioToolbarsFitTheMinimumAndWideWindows() async throws {
        let document = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 1), scopeId: ArcaId(repeating: 2), actorId: ArcaId(repeating: 3)
        )
        let actions = NSHostingController(rootView: BlockLibraryToolbarView(store: BlockLibraryStore()))
        let editor = NSHostingController(rootView: ReplicaEditorToolbar(document: document, onAddComment: {}))
        for width: CGFloat in [1120, 1440, 1728] {
            let studioWidth = width - 2 * 16
            let paneWidth = (studioWidth - 12) / 2 - 2 * 12
            let header = actions.sizeThatFits(in: CGSize(width: studioWidth, height: 180))
            let buttons = editor.sizeThatFits(in: CGSize(width: paneWidth, height: 60))
            XCTAssertLessThanOrEqual(header.width, studioWidth)
            XCTAssertLessThanOrEqual(buttons.width, paneWidth)
            XCTAssertGreaterThan(buttons.height, 0)
            XCTAssertLessThanOrEqual(buttons.height, 32, "Editor actions should fit in one row")
        }
    }

    @MainActor
    func testWorkspaceTabsFitLabelsAndSwitchModes() throws {
        var mode = WorkspaceMode.editor.rawValue
        let picker = WorkspaceModePicker(selection: Binding(get: { mode }, set: { mode = $0 }))
        let host = NSHostingView(rootView: picker.frame(width: 440))
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        host.layoutSubtreeIfNeeded()

        func findControl(in view: NSView) -> NSSegmentedControl? {
            if let control = view as? NSSegmentedControl { return control }
            return view.subviews.lazy.compactMap { findControl(in: $0) }.first
        }

        let control = try XCTUnwrap(findControl(in: host))
        XCTAssertEqual(control.segmentDistribution, .fill)
        XCTAssertEqual(control.selectedSegment, 1)
        XCTAssertEqual(control.segmentCount, WorkspaceMode.allCases.count)
        for (index, item) in WorkspaceMode.allCases.enumerated() {
            XCTAssertEqual(control.label(forSegment: index), item.rawValue)
            control.selectedSegment = index
            XCTAssertTrue(control.sendAction(control.action, to: control.target))
            XCTAssertEqual(mode, item.rawValue)
        }
    }

    @MainActor
    private func waitUntil(
        timeoutSeconds: TimeInterval = 5.0,
        condition: @MainActor () -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while !condition() && Date() < deadline {
            try await Task.sleep(nanoseconds: 15_000_000)
        }
    }

    @MainActor
    func testBlockLibraryStoreSeedsAll24OfficialPlus2Custom131ConvergesAndSupportsInteractiveActions() async throws {
        let store = BlockLibraryStore()
        do {
            await store.start()

            XCTAssertTrue(store.isRelayRunning, "BlockLibraryStore must start a live ArcaManagedRelayServer: \(store.lastActionBanner)")
            XCTAssertFalse(
                store.lastActionBanner.lowercased().contains("error"),
                "BlockLibraryStore.start() failed: \(store.lastActionBanner)"
            )
            XCTAssertTrue(store.relayURLString.hasPrefix("ws://127.0.0.1:"))

            let replicaA = try XCTUnwrap(store.replicaA)
            let replicaB = try XCTUnwrap(store.replicaB)

            // Verify custom 131 renderers are registered cleanly through ArcaBlockRendererRegistry.
            XCTAssertTrue(store.registry.hasExplicitRenderer(typeId: "irrumpe.gallery", schemaVersion: 1))
            XCTAssertTrue(store.registry.hasExplicitRenderer(typeId: "irrumpe.mention-card", schemaVersion: 1))
            for officialTypeId in ArcaBlockRendererRegistry.officialTypeIds {
                XCTAssertTrue(
                    store.registry.hasExplicitRenderer(typeId: officialTypeId, schemaVersion: 1),
                    "Registry must include official renderer \(officialTypeId)@1"
                )
            }

            // Wait for two-replica live relay convergence.
            try await waitUntil {
                store.converged && !replicaB.rootChildren.isEmpty && replicaA.blocks.count == replicaB.blocks.count
            }
            XCTAssertTrue(store.converged, "Replica A and Replica B must converge over live relay")
            XCTAssertEqual(store.replicaAHash, store.replicaBHash)
            XCTAssertEqual(replicaA.stateHash, replicaB.stateHash)
            XCTAssertFalse(store.lastActionBanner.isEmpty)

            // Verify ALL 24 official definitions + 2 custom 131 definitions are seeded on BOTH replicas.
            let typesA = Set(replicaA.blocks.values.map(\.typeId))
            let typesB = Set(replicaB.blocks.values.map(\.typeId))
            for officialTypeId in ArcaBlockRendererRegistry.officialTypeIds {
                XCTAssertTrue(typesA.contains(officialTypeId), "Replica A missing seeded official block \(officialTypeId)")
                XCTAssertTrue(typesB.contains(officialTypeId), "Replica B missing seeded official block \(officialTypeId)")
            }
            XCTAssertTrue(typesA.contains("irrumpe.gallery"), "Replica A missing custom 131 irrumpe.gallery@1")
            XCTAssertTrue(typesB.contains("irrumpe.gallery"), "Replica B missing custom 131 irrumpe.gallery@1")
            XCTAssertTrue(typesA.contains("irrumpe.mention-card"), "Replica A missing custom 131 irrumpe.mention-card@1")
            XCTAssertTrue(typesB.contains("irrumpe.mention-card"), "Replica B missing custom 131 irrumpe.mention-card@1")

            // Verify interactive live actions converge across both replicas.
            let initialRootCount = replicaA.rootChildren.count

            // 1. appendParagraph
            await store.appendParagraph()
            try await waitUntil {
                store.converged && replicaB.rootChildren.count == initialRootCount + 1
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.rootChildren.count, initialRootCount + 1)
            XCTAssertEqual(replicaB.rootChildren.count, initialRootCount + 1)

            // 2. appendCallout
            await store.appendCallout()
            try await waitUntil {
                store.converged && replicaB.rootChildren.count == initialRootCount + 2
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.rootChildren.count, initialRootCount + 2)
            XCTAssertEqual(replicaB.rootChildren.count, initialRootCount + 2)
            let lastCalloutId = try XCTUnwrap(replicaB.rootChildren.last)
            XCTAssertEqual(replicaB.blockSnapshot(id: lastCalloutId)?.typeId, "core.callout")

            // 3. appendCustomMentionCard
            await store.appendCustomMentionCard()
            try await waitUntil {
                store.converged && replicaB.rootChildren.count == initialRootCount + 3
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.rootChildren.count, initialRootCount + 3)
            XCTAssertEqual(replicaB.rootChildren.count, initialRootCount + 3)
            let lastMentionCardId = try XCTUnwrap(replicaB.rootChildren.last)
            XCTAssertEqual(replicaB.blockSnapshot(id: lastMentionCardId)?.typeId, "irrumpe.mention-card")

            // 4. toggleFirstTask
            let firstTaskId = try XCTUnwrap(
                replicaA.rootChildren.first(where: { id in
                    let block = replicaA.blockSnapshot(id: id)
                    return block?.typeId == "core.paragraph" && block?.stringField("list_type") == "task"
                }),
                "Seeded document must contain a task list paragraph"
            )
            let taskCheckedBefore = replicaA.blockSnapshot(id: firstTaskId)?.boolField("checked") ?? false
            await store.toggleFirstTask()
            try await waitUntil {
                store.converged && replicaB.blockSnapshot(id: firstTaskId)?.boolField("checked") == !taskCheckedBefore
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.blockSnapshot(id: firstTaskId)?.boolField("checked"), !taskCheckedBefore)
            XCTAssertEqual(replicaB.blockSnapshot(id: firstTaskId)?.boolField("checked"), !taskCheckedBefore)

            // 5. undo (reverts toggleFirstTask)
            await store.undo()
            try await waitUntil {
                store.converged && replicaB.blockSnapshot(id: firstTaskId)?.boolField("checked") == taskCheckedBefore
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.blockSnapshot(id: firstTaskId)?.boolField("checked"), taskCheckedBefore)
            XCTAssertEqual(replicaB.blockSnapshot(id: firstTaskId)?.boolField("checked"), taskCheckedBefore)

            // 6. redo (re-applies toggleFirstTask)
            await store.redo()
            try await waitUntil {
                store.converged && replicaB.blockSnapshot(id: firstTaskId)?.boolField("checked") == !taskCheckedBefore
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.blockSnapshot(id: firstTaskId)?.boolField("checked"), !taskCheckedBefore)
            XCTAssertEqual(replicaB.blockSnapshot(id: firstTaskId)?.boolField("checked"), !taskCheckedBefore)

            // 7. m1: Verify onActivateMention parameter order (ref, label)
            store.actions.onActivateMention?("user:ada", "Ada")
            XCTAssertEqual(store.lastActionBanner, "Opened reference Ada (user:ada)")
            store.actions.onActivateMention?("user:grace", nil)
            XCTAssertEqual(store.lastActionBanner, "Opened mention user:grace")

            // Before hosting any SwiftUI view, only BlockLibraryStore's own patchObserver is registered.
            XCTAssertEqual(replicaA.patchObserverCount, 1, "M8: Store must register exactly 1 patchObserver on Replica A")
            XCTAssertEqual(replicaB.patchObserverCount, 1, "M8: Store must register exactly 1 patchObserver on Replica B")

            // Host BlockLibraryStudioView in NSHostingView without crash and verify non-zero layout,
            // then unmount the hosted view before checking stop() observer cleanup.
            autoreleasepool {
                let studioView = BlockLibraryStudioView(store: store)
                    .frame(width: 1180, height: 820)
                let host = NSHostingView(rootView: AnyView(studioView))
                host.frame = NSRect(x: 0, y: 0, width: 1180, height: 820)
                host.layoutSubtreeIfNeeded()
                let fittingSize = host.fittingSize
                XCTAssertGreaterThan(fittingSize.width, 0)
                XCTAssertGreaterThan(fittingSize.height, 0)
                host.rootView = AnyView(EmptyView())
                host.layoutSubtreeIfNeeded()
            }

            // Verify zero main-thread FFI turns on both replicas.
            let turnsA = await replicaA.engine.engineTurnCount
            let mainTurnsA = await replicaA.engine.mainThreadTurnCount
            let turnsB = await replicaB.engine.engineTurnCount
            let mainTurnsB = await replicaB.engine.mainThreadTurnCount
            XCTAssertGreaterThan(turnsA, 0)
            XCTAssertGreaterThan(turnsB, 0)
            XCTAssertEqual(mainTurnsA, 0, "Replica A must execute 0 FFI turns on Thread.isMainThread")
            XCTAssertEqual(mainTurnsB, 0, "Replica B must execute 0 FFI turns on Thread.isMainThread")
            XCTAssertEqual(store.mainThreadTurnCount, 0)

            // Verify stop() cleans up patchObservers cleanly (M8) and hosted editors/derived stores detached cleanly.
            let observedDocA = replicaA
            let observedDocB = replicaB
            await store.stop()
            try await Task.sleep(nanoseconds: 50_000_000)
            XCTAssertFalse(store.isRelayRunning)
            XCTAssertEqual(observedDocA.patchObserverCount, 0, "M8: stop() + view unmount must remove all patchObservers from Replica A")
            XCTAssertEqual(observedDocB.patchObserverCount, 0, "M8: stop() + view unmount must remove all patchObservers from Replica B")
        } catch {
            await store.stop()
            throw error
        }
    }

    @MainActor
    func testM8_ReentrantStartDoesNotSpawnDuplicateRelays() async throws {
        let store = BlockLibraryStore()
        do {
            async let first: Void = store.start()
            async let second: Void = store.start()
            _ = await (first, second)

            XCTAssertTrue(store.isRelayRunning)
            let url = store.relayURLString
            XCTAssertTrue(url.hasPrefix("ws://127.0.0.1:"))

            let docA = try XCTUnwrap(store.replicaA)
            let docB = try XCTUnwrap(store.replicaB)
            XCTAssertEqual(docA.patchObserverCount, 1)
            XCTAssertEqual(docB.patchObserverCount, 1)

            // Calling start() again while running is a no-op.
            await store.start()
            XCTAssertEqual(store.relayURLString, url)

            await store.stop()
            XCTAssertFalse(store.isRelayRunning)
            XCTAssertEqual(docA.patchObserverCount, 0)
            XCTAssertEqual(docB.patchObserverCount, 0)
        } catch {
            await store.stop()
            throw error
        }
    }

    @MainActor
    func testS4StudioEditorHooksFormattingLockMoveTableColumnsAndSlashMention() async throws {
        let store = BlockLibraryStore()
        do {
            await store.start()
            XCTAssertTrue(store.isRelayRunning)
            let replicaA = try XCTUnwrap(store.replicaA)
            let replicaB = try XCTUnwrap(store.replicaB)

            try await waitUntil {
                store.converged && !replicaB.rootChildren.isEmpty && replicaA.blocks.count == replicaB.blocks.count
            }

            // 1. Slash & Mention catalogs + query filtering
            XCTAssertGreaterThanOrEqual(BlockLibraryStore.slashCatalog.count, 14)
            XCTAssertTrue(store.filteredSlashItems(query: "head").contains { $0.id == "h1" })
            XCTAssertTrue(store.filteredSlashItems(query: "table").contains { $0.id == "table" })
            XCTAssertTrue(store.filteredMentions(query: "ada").contains { $0.ref == "user:ada" })

            // 2. Append paragraph (single atomic ChangeBody) & select it in editorControllerA
            let initialRootCount = replicaA.rootChildren.count
            await store.appendParagraph()
            try await waitUntil {
                store.converged && replicaB.rootChildren.count == initialRootCount + 1
            }
            let paraId = try XCTUnwrap(replicaA.rootChildren.last)
            let paraTextId = try XCTUnwrap(replicaA.blockSnapshot(id: paraId)?.primaryOwnedTextId)

            // Select "Live" [0..<4] in replicaA and notify editorControllerA
            try await replicaA.updateSelection(textId: paraTextId, scalarRange: ArcaScalarRange(start: 0, end: 4))
            store.editorControllerA.updateSelection(
                ArcaEditorSelectionState(
                    blockId: paraId,
                    textId: paraTextId,
                    utf16Range: ArcaUtf16Range(start: 0, len: 4),
                    scalarRange: ArcaScalarRange(start: 0, end: 4),
                    isCollapsed: false,
                    activeMarks: replicaA.activeMarksSnapshot(for: paraTextId),
                    activeLinkHref: nil
                )
            )
            XCTAssertEqual(store.selectedBlockId, paraId)

            // 3. Live formatting bar: toggle bold & link -> reflected in activeMarks & converged to Replica B
            await store.toggleActiveMark("core.bold")
            XCTAssertTrue(store.activeMarks.bold)
            await store.toggleActiveLink(urlString: "https://arca9.dev/studio")
            XCTAssertEqual(store.activeMarks.linkUrl, "https://arca9.dev/studio")
            try await waitUntil {
                guard store.converged, let marksB = replicaB.textSnapshot(id: paraTextId)?.marks else { return false }
                return ArcaEditorCommands.isMarkActiveAcrossRange(marksB, startScalar: 0, endScalar: 4, key: "core.bold")
                    && ArcaEditorCommands.isMarkActiveAcrossRange(marksB, startScalar: 0, endScalar: 4, key: "core.link")
            }
            XCTAssertTrue(store.converged)

            // Toggle link off clears it cleanly
            await store.toggleActiveLink()
            XCTAssertNil(store.activeMarks.linkUrl)

            // 4. Move selected block up and back down
            let idxBeforeMove = try XCTUnwrap(replicaA.rootChildren.firstIndex(of: paraId))
            await store.moveSelectedBlock(delta: -1)
            try await waitUntil {
                store.converged && replicaB.rootChildren.firstIndex(of: paraId) == idxBeforeMove - 1
            }
            XCTAssertEqual(replicaA.rootChildren.firstIndex(of: paraId), idxBeforeMove - 1)
            await store.moveSelectedBlock(delta: 1)
            try await waitUntil {
                store.converged && replicaB.rootChildren.firstIndex(of: paraId) == idxBeforeMove
            }
            XCTAssertEqual(replicaA.rootChildren.firstIndex(of: paraId), idxBeforeMove)

            // 5. Lock toggle wired to onBeforeBlockDelete blocks deletion until unlocked
            store.toggleLockSelectedBlock()
            XCTAssertTrue(store.isSelectedBlockLocked)
            let blockedDelete = await store.deleteSelectedBlock()
            XCTAssertFalse(blockedDelete)
            XCTAssertNotNil(replicaA.blockSnapshot(id: paraId))
            XCTAssertTrue(store.lastActionBanner.lowercased().contains("locked"))

            store.toggleLockSelectedBlock()
            XCTAssertFalse(store.isSelectedBlockLocked)
            let allowedDelete = await store.deleteSelectedBlock()
            XCTAssertTrue(allowedDelete)
            try await waitUntil {
                store.converged && replicaB.blockSnapshot(id: paraId) == nil
            }
            XCTAssertNil(replicaA.blockSnapshot(id: paraId))
            XCTAssertNil(replicaB.blockSnapshot(id: paraId))

            // 6. Table & Column controls converge to Replica B
            let tableId = try XCTUnwrap(replicaA.rootChildren.first { replicaA.blockSnapshot(id: $0)?.typeId == "core.table" })
            let rowsBefore = replicaA.slotChildren(parent: tableId, slot: "rows").count
            let colsBefore = replicaA.slotChildren(parent: tableId, slot: "columns").count

            await store.addRowToActiveTable()
            try await waitUntil {
                store.converged && replicaB.slotChildren(parent: tableId, slot: "rows").count == rowsBefore + 1
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.slotChildren(parent: tableId, slot: "rows").count, rowsBefore + 1)
            XCTAssertEqual(replicaB.slotChildren(parent: tableId, slot: "rows").count, rowsBefore + 1)

            await store.addColumnToActiveTable()
            try await waitUntil {
                store.converged && replicaB.slotChildren(parent: tableId, slot: "columns").count == colsBefore + 1
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.slotChildren(parent: tableId, slot: "columns").count, colsBefore + 1)
            XCTAssertEqual(replicaB.slotChildren(parent: tableId, slot: "columns").count, colsBefore + 1)

            await store.toggleHeaderOnActiveTable()
            try await waitUntil { store.converged }
            XCTAssertTrue(store.converged)

            await store.removeLastRowFromActiveTable()
            try await waitUntil {
                store.converged && replicaB.slotChildren(parent: tableId, slot: "rows").count == rowsBefore
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.slotChildren(parent: tableId, slot: "rows").count, rowsBefore)
            XCTAssertEqual(replicaB.slotChildren(parent: tableId, slot: "rows").count, rowsBefore)

            await store.removeLastColumnFromActiveTable()
            try await waitUntil {
                store.converged && replicaB.slotChildren(parent: tableId, slot: "columns").count == colsBefore
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.slotChildren(parent: tableId, slot: "columns").count, colsBefore)
            XCTAssertEqual(replicaB.slotChildren(parent: tableId, slot: "columns").count, colsBefore)

            let colGroupId = try XCTUnwrap(replicaA.rootChildren.first { replicaA.blockSnapshot(id: $0)?.typeId == "core.column-group" })
            let layoutColsBefore = replicaA.slotChildren(parent: colGroupId, slot: "columns").count
            await store.addColumnToActiveColumnGroup()
            try await waitUntil {
                store.converged && replicaB.slotChildren(parent: colGroupId, slot: "columns").count == layoutColsBefore + 1
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.slotChildren(parent: colGroupId, slot: "columns").count, layoutColsBefore + 1)
            XCTAssertEqual(replicaB.slotChildren(parent: colGroupId, slot: "columns").count, layoutColsBefore + 1)

            // 7. Apply Slash & Mention commands cleanly
            let rootBeforeSlash = replicaA.rootChildren.count
            let calloutSlash = try XCTUnwrap(BlockLibraryStore.slashCatalog.first { $0.id == "callout" })
            await store.applySlashCommand(calloutSlash)
            try await waitUntil {
                store.converged && replicaB.rootChildren.count == rootBeforeSlash + 1
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.rootChildren.count, rootBeforeSlash + 1)
            XCTAssertEqual(replicaB.rootChildren.count, rootBeforeSlash + 1)

            // Select an editable paragraph and apply a mention
            let mentionTargetPara = try XCTUnwrap(replicaA.rootChildren.first { replicaA.blockSnapshot(id: $0)?.typeId == "core.paragraph" })
            let mentionTargetText = try XCTUnwrap(replicaA.blockSnapshot(id: mentionTargetPara)?.primaryOwnedTextId)
            let mentionInlinesBefore = replicaA.textSnapshot(id: mentionTargetText)?.inlines.count ?? 0
            let mentionEnd = UInt64(replicaA.visibleText(for: mentionTargetText).unicodeScalars.count)
            store.editorControllerA.updateSelection(
                ArcaEditorSelectionState(
                    blockId: mentionTargetPara,
                    textId: mentionTargetText,
                    utf16Range: ArcaUtf16Range(start: UInt64(replicaA.visibleText(for: mentionTargetText).utf16.count), len: 0),
                    scalarRange: ArcaScalarRange(start: mentionEnd, end: mentionEnd),
                    isCollapsed: true,
                    activeMarks: .empty,
                    activeLinkHref: nil
                )
            )
            let ada = try XCTUnwrap(BlockLibraryStore.mentionCatalog.first { $0.ref == "user:ada" })
            await store.applyMention(ada)
            try await waitUntil {
                store.converged && (replicaB.textSnapshot(id: mentionTargetText)?.inlines.count ?? 0) == mentionInlinesBefore + 1
            }
            XCTAssertTrue(store.converged)
            XCTAssertEqual(replicaA.textSnapshot(id: mentionTargetText)?.inlines.count, mentionInlinesBefore + 1)
            XCTAssertEqual(replicaB.textSnapshot(id: mentionTargetText)?.inlines.count, mentionInlinesBefore + 1)

            // 8. Verify M8 invariants: 0 main-thread FFI turns and 1 patchObserver per replica before unmount
            XCTAssertEqual(replicaA.patchObserverCount, 1)
            XCTAssertEqual(replicaB.patchObserverCount, 1)
            XCTAssertEqual(store.mainThreadTurnCount, 0)

            await store.stop()
            XCTAssertEqual(replicaA.patchObserverCount, 0)
            XCTAssertEqual(replicaB.patchObserverCount, 0)
        } catch {
            await store.stop()
            throw error
        }
    }
}

extension BlockLibraryStoreTests {
    @MainActor
    func testCollaborativeStudioPresenceFollowsSeededSelectionAcrossEditsAndReconnect() async throws {
        let store = CollaborativeEditorStore()
        await store.startLiveRelayAndSeedIfNeeded()
        defer {
            store.sessionA?.disconnect()
            store.sessionB?.disconnect()
        }
        XCTAssertTrue(store.isConnected, store.statusBanner)
        let a = try XCTUnwrap(store.replicaA)
        let b = try XCTUnwrap(store.replicaB)
        let presence = try XCTUnwrap(store.presence)
        try await waitUntil { store.isConverged }
        let initialHash = a.stateHash
        presence.bob.start()
        try await waitUntil { presence.bob.sessionId != nil }
        presence.alice.start()
        try await waitUntil { presence.bob.participants.first?.range != nil }
        let alice = try XCTUnwrap(presence.bob.participants.first)
        XCTAssertEqual(alice.identity.name, "Alice")
        XCTAssertEqual(alice.id, store.actorA)
        XCTAssertEqual(alice.range, ArcaScalarRange(start: 7, end: 34))
        presence.bob.follow(alice.id)
        XCTAssertEqual(initialHash, b.stateHash)

        _ = try await b.insertText(scalarIndex: 0, text: "🚀")
        await store.sessionB?.flushOutboundChanges()
        let shifted = ArcaScalarRange(start: 8, end: 35)
        try await waitUntil { store.isConverged && presence.bob.followedParticipant?.range == shifted }
        XCTAssertTrue(store.isConverged)
        XCTAssertEqual(presence.bob.followedParticipant?.range, shifted)
        await store.toggleConnection()
        try await waitUntil { presence.bob.sessionId == nil && presence.alice.sessionId == nil }
        XCTAssertTrue(presence.bob.participants.isEmpty)
        XCTAssertNil(presence.bob.following)

        await store.toggleConnection()
        XCTAssertTrue(store.isConnected, store.statusBanner)
        try await waitUntil { presence.bob.sessionId != nil && presence.alice.sessionId != nil }
        let caret = ArcaScalarRange(start: 2, end: 2)
        presence.alice.setSelection(textId: a.primaryTextId, scalarRange: caret, visibleText: a.primaryVisibleText)
        try await waitUntil { presence.bob.participants.first?.range == caret }
        XCTAssertEqual(presence.bob.participants.first?.range, caret)
        await presence.stop()
        XCTAssertFalse(presence.alice.isRunning)
        XCTAssertFalse(presence.bob.isRunning)
    }

    @MainActor
    func testBlockStudioPresenceTracksOwnedTextAndStopsWithRelay() async throws {
        let store = BlockLibraryStore()
        await store.start()
        do {
            let presence = try XCTUnwrap(store.presence)
            let a = try XCTUnwrap(store.replicaA)
            let b = try XCTUnwrap(store.replicaB)
            try await waitUntil { store.converged }
            let heading = try XCTUnwrap(a.rootChildren.first)
            let text = try XCTUnwrap(a.blockSnapshot(id: heading)?.primaryOwnedTextId)
            let range = ArcaScalarRange(start: 1, end: 4)
            XCTAssertFalse(store.replicaBEditable)
            presence.bob.start()
            try await waitUntil { presence.bob.sessionId != nil }
            presence.alice.start()
            presence.alice.setSelection(textId: text, scalarRange: range, visibleText: a.visibleText(for: text))
            try await waitUntil { presence.bob.participants.first?.range == range }
            presence.bob.follow(store.actorA)
            let followed = try XCTUnwrap(presence.bob.followedParticipant)
            XCTAssertEqual(followed.range, range)
            XCTAssertEqual(b.studioRoot(containing: try XCTUnwrap(followed.textId)), heading)
            let columns = try XCTUnwrap(a.rootChildren.first { a.blockSnapshot(id: $0)?.typeId == "core.column-group" })
            let column = try XCTUnwrap(a.slotChildren(parent: columns, slot: "columns").first)
            let child = try XCTUnwrap(a.slotChildren(parent: column, slot: "content").first)
            let nested = try XCTUnwrap(a.blockSnapshot(id: child)?.primaryOwnedTextId)
            XCTAssertEqual(b.studioRoot(containing: nested), columns)
            XCTAssertNil(b.studioRoot(containing: .zero))
            await store.stop()
            XCTAssertNil(store.presence)
            XCTAssertFalse(presence.alice.isRunning)
            XCTAssertFalse(presence.bob.isRunning)
            XCTAssertEqual(a.patchObserverCount, 0)
            XCTAssertEqual(b.patchObserverCount, 0)
        } catch {
            await store.stop()
            throw error
        }
    }
}
