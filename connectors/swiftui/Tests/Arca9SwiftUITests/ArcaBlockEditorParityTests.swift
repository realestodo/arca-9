import Arca9Client
import Foundation
import Observation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif
@testable import Arca9SwiftUI
#if os(macOS)
import Arca9TestSupport
#endif

/// RED-FIRST parity test suite covering failure scenarios FS3–FS12 across macOS AppKit and iOS UIKit:
/// - Atomic multi-step host transactions (`runAtomicHostTransaction`)
/// - FS3: `splitBlock` preserving tail marks & inline atoms in 1 canonical `ChangeBody` & 1 `undo()`
/// - FS4: `mergeWithPreviousBlock` cascade (outdent -> clear list -> convert heading -> rich merge)
/// - FS5: `Tab`/`Shift+Tab` block indent/outdent (`0...8`) vs literal tab in `core.code-block`
/// - FS6: `Return` split, `Shift+Return` soft newline, `Cmd+Return` code-block exit, heading end -> paragraph, empty list exit
/// - FS7: `Cmd+B/I/U/E/Shift+S` mark toggling & collapsed `pendingMarks` (including clear-override)
/// - FS8: Markdown shortcuts (`# `..`###### `, `- `, `1. `, `[] `, `> `, `---`), `/` slash & `@` mention triggers
/// - FS9: Rich HTML paste, URL-over-selection auto-link, `onPasteFiles` & `onPasteUrl`
/// - FS10: `deleteBlock` & `onBeforeBlockDelete` guard on locked blocks
/// - FS11: Table & column operations + two-replica `stateHash` convergence
/// - FS12: Clean iOS 26 UIKit parity without macOS-only AppKit assumptions
final class ArcaBlockEditorParityTests: XCTestCase {

    @MainActor
    private final class HookRecorder {
        var lastSelection: ArcaEditorSelectionState?
        var lastSlash: ArcaSlashTriggerEvent?
        var lastMention: ArcaMentionTriggerEvent?
        var pastedFiles: [URL] = []
        var pastedUrls: [URL] = []
        var lockedBlocks: Set<ArcaId> = []
    }

    // MARK: - Helpers

    @MainActor
    private func makeDocument(actorByte: UInt8 = 0x11) async throws -> ArcaObservableDocument {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xA1),
            scopeId: ArcaId(repeating: 0xA2),
            actorId: try ArcaId(repeatingNonZero: actorByte)
        )
        return doc
    }

    @MainActor
    private func makeReplicaPair() async throws -> (ArcaObservableDocument, ArcaObservableDocument) {
        let docId = ArcaId(repeating: 0xB1)
        let scopeId = ArcaId(repeating: 0xB2)
        let docA = try await ArcaObservableDocument.creatingRootText(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x01)
        )
        let docB = try await ArcaObservableDocument.open(
            documentId: docId,
            scopeId: scopeId,
            actorId: try ArcaId(repeatingNonZero: 0x02),
            primaryTextId: docA.primaryTextId
        )
        let initial = docA.drainOutboundChanges()
        _ = try await docB.applyRemoteChanges(initial)
        XCTAssertEqual(docA.stateHash, docB.stateHash)
        return (docA, docB)
    }

    @MainActor
    private func syncAtoB(_ docA: ArcaObservableDocument, _ docB: ArcaObservableDocument) async throws {
        let changes = docA.drainOutboundChanges()
        if !changes.isEmpty {
            _ = try await docB.applyRemoteChanges(changes)
        }
    }

    #if canImport(AppKit)
    @MainActor
    private func makeMacEditor() -> ArcaEditorTextView {
        let storage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        storage.addLayoutManager(layoutManager)
        let container = NSTextContainer(containerSize: NSSize(width: 480, height: CGFloat.greatestFiniteMagnitude))
        layoutManager.addTextContainer(container)
        return ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 480, height: 120), textContainer: container)
    }
    #elseif canImport(UIKit)
    @MainActor
    private func makeIOSEditor() -> ArcaUIKitEditorTextView {
        ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 360, height: 120))
    }
    #endif

    // MARK: - 1. Atomic Multi-Step Host Transactions

    @MainActor
    func testRunAtomicHostTransactionCommitsOneChangeBodyAndAbortsOnThrow() async throws {
        let doc = try await makeDocument()
        defer { Task { try? await doc.close() } }

        let keys = try await doc.registryKeys()
        let paraDef = try ArcaHostCommandCodec.resolveDefinition(keys: keys, typeId: "core.paragraph", schemaVersion: 1)

        let outboundBefore = doc.outboundChanges.count
        let (createdIds, outcome) = try await doc.runAtomicHostTransaction(undoable: true) { runtime, tx in
            let created = try runtime.executeHostStep(
                txHandle: tx,
                .createComponent(definition: paraDef, initialFields: [], references: [])
            )
            guard let blockId = created.created.first(where: { $0.kind == .component })?.id,
                  let textId = created.created.first(where: { $0.kind == .text })?.id else {
                throw ArcaError.conformanceFailure("Missing created component/text")
            }
            _ = try runtime.executeHostStep(
                txHandle: tx,
                .place(kind: .attach, componentId: blockId, target: .scopeRoot, before: .start, after: .end)
            )
            _ = try runtime.executeHostStep(
                txHandle: tx,
                .insertText(textId: textId, scalarIndex: 0, text: "Atomic paragraph")
            )
            return (blockId, textId)
        }

        XCTAssertEqual(doc.outboundChanges.count, outboundBefore + 1, "Multi-step transaction must commit ONE ChangeBody")
        XCTAssertEqual(doc.stateHash, outcome.stateHash)
        XCTAssertEqual(doc.rootChildren, [createdIds.0])
        XCTAssertEqual(doc.textSnapshot(id: createdIds.1)?.visibleText, "Atomic paragraph")

        // Throwing inside the transaction must abort cleanly with zero side effects.
        let hashBeforeAbort = doc.stateHash
        let outboundBeforeAbort = doc.outboundChanges.count
        struct SimulatedFailure: Error {}
        do {
            let _: Int = try await doc.runAtomicHostTransaction(undoable: true) { runtime, tx in
                _ = try runtime.executeHostStep(
                    txHandle: tx,
                    .createComponent(definition: paraDef, initialFields: [], references: [])
                )
                throw SimulatedFailure()
            }.value
            XCTFail("Expected SimulatedFailure to propagate")
        } catch is SimulatedFailure {
            // Expected
        }
        XCTAssertEqual(doc.stateHash, hashBeforeAbort)
        XCTAssertEqual(doc.outboundChanges.count, outboundBeforeAbort)
        XCTAssertEqual(doc.rootChildren, [createdIds.0])

        // One undo reverts the entire multi-step creation + attach + text insertion.
        _ = try await doc.undo()
        XCTAssertTrue(doc.rootChildren.isEmpty)
    }

    // MARK: - FS3: Atomic splitBlock Preserving Marks & Inline Atoms

    @MainActor
    func testFS3_SplitBlockPreservesTailMarksAndInlineAtomsInSingleAtomicUndoAndConverges() async throws {
        let (docA, docB) = try await makeReplicaPair()
        defer {
            Task {
                try? await docA.close()
                try? await docB.close()
            }
        }

        // Text with surrogate-pair emoji ("🚀 ") + "Hello World" + mention atom at tail.
        let created = try await docA.createBlock(.paragraph(text: "🚀 Hello World"), placement: .endOfRoot)
        let blockId = created.blockId
        let textId = try XCTUnwrap(created.textId)

        // Scalar indices: 🚀(0) ' '(1) H(2) e(3) l(4) l(5) o(6) ' '(7) W(8) o(9) r(10) l(11) d(12)
        // Insert a mention atom after "World" at scalar 13.
        try await docA.insertTextInline(
            textId: textId,
            scalarIndex: 13,
            kind: .mention,
            value: ArcaHostCommandCodec.mentionValue(ref: "user:ada", label: "Ada")
        )
        // Bold across "Hello World" [2..<13], link across "World" [8..<13].
        try await docA.setTextMark(textId: textId, startScalar: 2, endScalar: 13, key: "core.bold", value: .bool(true))
        try await docA.setTextMark(
            textId: textId,
            startScalar: 8,
            endScalar: 13,
            key: "core.link",
            value: .text("https://arca9.dev")
        )
        try await syncAtoB(docA, docB)
        XCTAssertEqual(docA.stateHash, docB.stateHash)

        // Split right before "World" -> UTF-16 offset: 🚀(2) + ' '(1) + "Hello "(6) = 9 (scalar 8).
        let outboundBeforeSplit = docA.outboundChanges.count
        let split = try await docA.splitBlock(blockId: blockId, splitUtf16Offset: 9)

        XCTAssertEqual(split.action, .split)
        let newBlockId = try XCTUnwrap(split.newBlockId)
        let newTextId = try XCTUnwrap(split.newTextId)
        XCTAssertEqual(split.focusBlockId, newBlockId)
        XCTAssertEqual(split.focusTextId, newTextId)
        XCTAssertEqual(split.focusUtf16Offset, 0)
        XCTAssertEqual(
            docA.outboundChanges.count,
            outboundBeforeSplit + 1,
            "FS3: splitBlock must commit as ONE canonical ChangeBody"
        )
        XCTAssertEqual(docA.rootChildren, [blockId, newBlockId])

        let headSnap = try XCTUnwrap(docA.textSnapshot(id: textId))
        let tailSnap = try XCTUnwrap(docA.textSnapshot(id: newTextId))
        XCTAssertEqual(headSnap.visibleText, "🚀 Hello ")
        XCTAssertEqual(tailSnap.visibleText, "World\u{FFFC}")

        // Verify tail marks re-offset to [0..<5] and mention re-offset to scalar 5!
        XCTAssertTrue(
            ArcaEditorCommands.isMarkActiveAcrossRange(tailSnap.marks, startScalar: 0, endScalar: 5, key: "core.bold"),
            "FS3: tail bold mark must be preserved and re-offset to [0..<5]"
        )
        XCTAssertTrue(
            ArcaEditorCommands.isMarkActiveAcrossRange(tailSnap.marks, startScalar: 0, endScalar: 5, key: "core.link"),
            "FS3: tail link mark must be preserved and re-offset to [0..<5]"
        )
        XCTAssertEqual(tailSnap.inlines.count, 1)
        XCTAssertEqual(tailSnap.inlines.first?.index, 5)
        XCTAssertEqual(tailSnap.inlines.first?.kind, ArcaInlineKind.mention.rawValue)

        // Verify two-replica convergence.
        try await syncAtoB(docA, docB)
        XCTAssertEqual(docA.stateHash, docB.stateHash)
        XCTAssertEqual(docB.textSnapshot(id: newTextId)?.visibleText, "World\u{FFFC}")

        // Verify ONE single undo reverts the entire split atomically!
        _ = try await docA.undo()
        XCTAssertEqual(docA.rootChildren, [blockId])
        let restored = try XCTUnwrap(docA.textSnapshot(id: textId))
        XCTAssertEqual(restored.visibleText, "🚀 Hello World\u{FFFC}")
        XCTAssertEqual(restored.inlines.count, 1)
        XCTAssertEqual(restored.inlines.first?.index, 13)
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(restored.marks, startScalar: 2, endScalar: 13, key: "core.bold"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(restored.marks, startScalar: 8, endScalar: 13, key: "core.link"))

        // Verify ONE single redo restores the split identically!
        _ = try await docA.redo()
        XCTAssertEqual(docA.rootChildren, [blockId, newBlockId])
        XCTAssertEqual(docA.textSnapshot(id: newTextId)?.visibleText, "World\u{FFFC}")
        try await syncAtoB(docA, docB)
        XCTAssertEqual(docA.stateHash, docB.stateHash)
    }

    // MARK: - FS6: splitBlock Special Behaviors (code-block, empty list, heading end)

    @MainActor
    func testFS6_SplitBlockCodeBlockEmptyListAndHeadingEnd() async throws {
        let doc = try await makeDocument()
        defer { Task { try? await doc.close() } }

        // 1. Code block: Enter inserts "\n", forceParagraphExit creates paragraph below.
        let codeBlock = try await doc.createBlock(.codeBlock(language: "swift", code: "let x = 1"), placement: .endOfRoot)
        let codeRes1 = try await doc.splitBlock(blockId: codeBlock.blockId, splitUtf16Offset: 9, forceParagraphExit: false)
        XCTAssertEqual(codeRes1.action, .newline)
        XCTAssertEqual(codeRes1.focusUtf16Offset, 10)
        XCTAssertEqual(doc.textSnapshot(id: try XCTUnwrap(codeBlock.textId))?.visibleText, "let x = 1\n")

        let codeRes2 = try await doc.splitBlock(blockId: codeBlock.blockId, splitUtf16Offset: 10, forceParagraphExit: true)
        XCTAssertEqual(codeRes2.action, .split)
        let exitedParaId = try XCTUnwrap(codeRes2.newBlockId)
        XCTAssertEqual(doc.blockSnapshot(id: exitedParaId)?.typeId, "core.paragraph")

        // 2. Empty indented list item: outdent first, then exit list.
        let listItem = try await doc.createBlock(.bulletedList(text: "", indent: 1), placement: .endOfRoot)
        let listRes1 = try await doc.splitBlock(blockId: listItem.blockId, splitUtf16Offset: 0)
        XCTAssertEqual(listRes1.action, .outdent)
        XCTAssertEqual(doc.blockSnapshot(id: listItem.blockId)?.intField("indent") ?? 0, 0)
        XCTAssertEqual(doc.blockSnapshot(id: listItem.blockId)?.stringField("list_type"), "bulleted")

        let listRes2 = try await doc.splitBlock(blockId: listItem.blockId, splitUtf16Offset: 0)
        XCTAssertEqual(listRes2.action, .exitList)
        XCTAssertNil(doc.blockSnapshot(id: listItem.blockId)?.stringField("list_type"))

        // 3. Heading at end -> creates core.paragraph below (not another heading).
        let heading = try await doc.createBlock(.heading(level: 2, text: "Section Title"), placement: .endOfRoot)
        let headingRes = try await doc.splitBlock(blockId: heading.blockId, splitUtf16Offset: 13)
        XCTAssertEqual(headingRes.action, .paragraphAfterHeading)
        let afterHeadingId = try XCTUnwrap(headingRes.newBlockId)
        XCTAssertEqual(doc.blockSnapshot(id: afterHeadingId)?.typeId, "core.paragraph")
    }

    // MARK: - FS4: mergeWithPreviousBlock Cascade & Atomic Rich Merge

    @MainActor
    func testFS4_MergeWithPreviousBlockCascadeAndAtomicRichMerge() async throws {
        let (docA, docB) = try await makeReplicaPair()
        defer {
            Task {
                try? await docA.close()
                try? await docB.close()
            }
        }

        let first = try await docA.createBlock(.paragraph(text: "First 🚀"), placement: .endOfRoot)
        let secondHeading = try await docA.createBlock(
            .heading(level: 2, text: "Second", listType: .bulleted, indent: 1),
            placement: .afterBlock(first.blockId)
        )
        let secondTextId = try XCTUnwrap(secondHeading.textId)
        try await docA.setTextMark(textId: secondTextId, startScalar: 0, endScalar: 6, key: "core.italic", value: .bool(true))
        try await docA.insertTextInline(
            textId: secondTextId,
            scalarIndex: 6,
            kind: .date,
            value: ArcaHostCommandCodec.dateValue("2026-12-04")
        )

        // Step 1: indent > 0 -> outdent.
        let r1 = try await docA.mergeWithPreviousBlock(blockId: secondHeading.blockId)
        XCTAssertEqual(r1.action, .outdent)
        XCTAssertEqual(docA.blockSnapshot(id: secondHeading.blockId)?.intField("indent") ?? 0, 0)

        // Step 2: list_type set -> clear list_type.
        let r2 = try await docA.mergeWithPreviousBlock(blockId: secondHeading.blockId)
        XCTAssertEqual(r2.action, .clearList)
        XCTAssertNil(docA.blockSnapshot(id: secondHeading.blockId)?.stringField("list_type"))

        // Step 3: core.heading -> convert to core.paragraph preserving marks & inlines.
        let r3 = try await docA.mergeWithPreviousBlock(blockId: secondHeading.blockId)
        XCTAssertEqual(r3.action, .convertHeading)
        let convertedId = r3.targetBlockId
        let convertedTextId = try XCTUnwrap(r3.targetTextId)
        XCTAssertEqual(docA.blockSnapshot(id: convertedId)?.typeId, "core.paragraph")
        XCTAssertEqual(docA.textSnapshot(id: convertedTextId)?.visibleText, "Second\u{FFFC}")
        XCTAssertEqual(docA.textSnapshot(id: convertedTextId)?.inlines.count, 1)

        // Step 4: Merge into previous sibling paragraph in ONE canonical ChangeBody & ONE undo step!
        let outboundBeforeMerge = docA.outboundChanges.count
        let r4 = try await docA.mergeWithPreviousBlock(blockId: convertedId)
        XCTAssertEqual(r4.action, .merged)
        XCTAssertEqual(r4.targetBlockId, first.blockId)
        XCTAssertEqual(r4.targetTextId, first.textId)
        XCTAssertEqual(r4.joinUtf16Offset, "First 🚀".utf16.count)
        XCTAssertEqual(docA.outboundChanges.count, outboundBeforeMerge + 1)
        XCTAssertEqual(docA.rootChildren, [first.blockId])

        let mergedSnap = try XCTUnwrap(docA.textSnapshot(id: try XCTUnwrap(first.textId)))
        XCTAssertEqual(mergedSnap.visibleText, "First 🚀Second\u{FFFC}")
        // "First 🚀" has 7 Unicode scalars (F,i,r,s,t,' ',🚀)
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(mergedSnap.marks, startScalar: 7, endScalar: 13, key: "core.italic"))
        XCTAssertEqual(mergedSnap.inlines.count, 1)
        XCTAssertEqual(mergedSnap.inlines.first?.index, 13)
        XCTAssertEqual(mergedSnap.inlines.first?.kind, ArcaInlineKind.date.rawValue)

        try await syncAtoB(docA, docB)
        XCTAssertEqual(docA.stateHash, docB.stateHash)

        // ONE undo reverts the entire merge atomically!
        _ = try await docA.undo()
        XCTAssertEqual(docA.rootChildren, [first.blockId, convertedId])
        XCTAssertEqual(docA.textSnapshot(id: try XCTUnwrap(first.textId))?.visibleText, "First 🚀")
        XCTAssertEqual(docA.textSnapshot(id: convertedTextId)?.visibleText, "Second\u{FFFC}")

        _ = try await docA.redo()
        XCTAssertEqual(docA.rootChildren, [first.blockId])
        XCTAssertEqual(docA.textSnapshot(id: try XCTUnwrap(first.textId))?.visibleText, "First 🚀Second\u{FFFC}")
    }

    // MARK: - Block Creation, Conversion, Indent, Move & FS10 Lock Guard

    @MainActor
    func testCreateBlockAllOfficialKindsConvertIndentMoveAndLockGuard() async throws {
        let doc = try await makeDocument()
        defer { Task { try? await doc.close() } }

        let specs: [ArcaBlockCreationSpec] = [
            .paragraph(text: "Para"),
            .heading(level: 3, text: "H3"),
            .bulletedList(text: "Bullet"),
            .numberedList(text: "Number"),
            .taskList(checked: true, text: "Task"),
            .blockquote(text: "Quote"),
            .callout(icon: "💡", tone: "tip", text: "Tip"),
            .details(summary: "Summary", content: "Body"),
            .codeBlock(language: "rust", code: "fn main() {}"),
            .horizontalRule,
            .columnGroup(columnCount: 2),
            .table(rows: 2, columns: 2, hasHeaderRow: true),
            .image(url: "https://arca9.dev/a.png", caption: "Img"),
            .video(url: "https://arca9.dev/v.mp4", caption: "Vid"),
            .audio(url: "https://arca9.dev/a.mp3", caption: "Aud"),
            .file(url: "https://arca9.dev/f.pdf", name: "spec.pdf", caption: "File"),
            .mediaEmbed(url: "https://arca9.dev/e", provider: "youtube", sourceKind: "iframe", caption: "Embed"),
            .equation(tex: "E=mc^2"),
            .toc,
            .footnoteDefinition(identifier: "fn1", text: "Note 1"),
        ]

        var createdIds: [ArcaId] = []
        for spec in specs {
            let res = try await doc.createBlock(spec, placement: .endOfRoot)
            createdIds.append(res.blockId)
        }
        XCTAssertEqual(doc.rootChildren.count, specs.count)

        // Indent clamping 0...8
        let firstId = createdIds[0]
        let indentBelowZero = try await doc.indentBlock(blockId: firstId, delta: -1)
        XCTAssertEqual(indentBelowZero, 0)
        for expected in 1...8 {
            let nextIndent = try await doc.indentBlock(blockId: firstId, delta: 1)
            XCTAssertEqual(nextIndent, expected)
        }
        let clampedIndent = try await doc.indentBlock(blockId: firstId, delta: 1)
        XCTAssertEqual(clampedIndent, 8, "Indent must clamp at 8")

        // Move block by delta
        let movedDown = try await doc.moveBlockByDelta(blockId: firstId, delta: 1)
        XCTAssertTrue(movedDown)
        XCTAssertEqual(doc.rootChildren[1], firstId)
        let movedUp = try await doc.moveBlockByDelta(blockId: firstId, delta: -1)
        XCTAssertTrue(movedUp)
        XCTAssertEqual(doc.rootChildren[0], firstId)
        let movedOutOfBounds = try await doc.moveBlockByDelta(blockId: firstId, delta: -1)
        XCTAssertFalse(movedOutOfBounds, "Moving first block up must return false")

        // In-place convert paragraph -> taskList
        let inPlace = try await doc.convertBlock(blockId: firstId, to: .taskList(checked: false))
        XCTAssertFalse(inPlace.replaced)
        XCTAssertEqual(inPlace.blockId, firstId)
        XCTAssertEqual(doc.blockSnapshot(id: firstId)?.stringField("list_type"), "task")
        XCTAssertEqual(doc.blockSnapshot(id: firstId)?.boolField("checked"), false)

        // Cross-type convert paragraph -> callout -> codeBlock (plain policy)
        let toCallout = try await doc.convertBlock(blockId: firstId, to: .callout(icon: "🔥", tone: "warning"))
        XCTAssertTrue(toCallout.replaced)
        XCTAssertEqual(doc.blockSnapshot(id: toCallout.blockId)?.typeId, "core.callout")
        XCTAssertEqual(doc.textSnapshot(id: try XCTUnwrap(toCallout.textId))?.visibleText, "Para")

        let toCode = try await doc.convertBlock(blockId: toCallout.blockId, to: .codeBlock(language: "swift"))
        XCTAssertTrue(toCode.replaced)
        XCTAssertEqual(doc.blockSnapshot(id: toCode.blockId)?.typeId, "core.code-block")
        XCTAssertEqual(doc.textSnapshot(id: try XCTUnwrap(toCode.textId))?.visibleText, "Para")

        // FS10: onBeforeBlockDelete guard blocks deletion of locked block
        let controller = ArcaEditorController()
        let lockedId = toCode.blockId
        let recorder = HookRecorder()
        recorder.lockedBlocks = [lockedId]
        controller.actions = ArcaBlockActions(
            onBeforeBlockDelete: { candidateId in
                !recorder.lockedBlocks.contains(candidateId)
            }
        )
        let blockedResult = try await controller.deleteBlock(lockedId, in: doc)
        XCTAssertFalse(blockedResult.deleted, "FS10: locked block must not be deleted")
        XCTAssertNotNil(doc.blockSnapshot(id: lockedId))

        recorder.lockedBlocks.remove(lockedId)
        let allowedResult = try await controller.deleteBlock(lockedId, in: doc)
        XCTAssertTrue(allowedResult.deleted)
        XCTAssertNil(doc.blockSnapshot(id: lockedId))
    }

    // MARK: - FS11: Table & Column Operations + Two-Replica Convergence

    @MainActor
    func testFS11_TableAndColumnOperationsAndTwoReplicaConvergence() async throws {
        let (docA, docB) = try await makeReplicaPair()
        defer {
            Task {
                try? await docA.close()
                try? await docB.close()
            }
        }

        let tableRes = try await docA.createBlock(.table(rows: 2, columns: 2, hasHeaderRow: true), placement: .endOfRoot)
        let tableId = tableRes.blockId
        XCTAssertEqual(docA.slotChildren(parent: tableId, slot: "rows").count, 2)
        XCTAssertEqual(docA.slotChildren(parent: tableId, slot: "columns").count, 2)

        // Add row
        let newRow = try await docA.addTableRow(tableId: tableId)
        XCTAssertEqual(newRow.cellBlockIds.count, 2)
        XCTAssertEqual(docA.slotChildren(parent: tableId, slot: "rows").count, 3)

        // Add column
        let newCol = try await docA.addTableColumn(tableId: tableId)
        XCTAssertEqual(newCol.cellBlockIds.count, 3)
        XCTAssertEqual(docA.slotChildren(parent: tableId, slot: "columns").count, 3)

        // Toggle header row off then on
        let firstRowId = try XCTUnwrap(docA.slotChildren(parent: tableId, slot: "rows").first)
        let afterToggleOff = try await docA.toggleTableHeaderRow(tableId: tableId, rowId: firstRowId)
        XCTAssertFalse(afterToggleOff)
        let afterToggleOn = try await docA.toggleTableHeaderRow(tableId: tableId, rowId: firstRowId)
        XCTAssertTrue(afterToggleOn)

        // Delete column & row
        try await docA.deleteTableColumn(tableId: tableId, columnId: newCol.columnId)
        XCTAssertEqual(docA.slotChildren(parent: tableId, slot: "columns").count, 2)
        try await docA.deleteTableRow(tableId: tableId, rowId: newRow.rowId)
        XCTAssertEqual(docA.slotChildren(parent: tableId, slot: "rows").count, 2)

        // Column group: addColumn & deleteColumn
        let groupRes = try await docA.createBlock(.columnGroup(columnCount: 2), placement: .afterBlock(tableId))
        XCTAssertEqual(docA.slotChildren(parent: groupRes.blockId, slot: "columns").count, 2)
        let addedCol = try await docA.addColumn(groupId: groupRes.blockId)
        XCTAssertEqual(docA.slotChildren(parent: groupRes.blockId, slot: "columns").count, 3)
        try await docA.deleteColumn(groupId: groupRes.blockId, columnId: addedCol.columnId)
        XCTAssertEqual(docA.slotChildren(parent: groupRes.blockId, slot: "columns").count, 2)

        // Verify two-replica convergence
        try await syncAtoB(docA, docB)
        XCTAssertEqual(docA.stateHash, docB.stateHash)
        XCTAssertEqual(docB.slotChildren(parent: tableId, slot: "rows").count, 2)
        XCTAssertEqual(docB.slotChildren(parent: tableId, slot: "columns").count, 2)
        XCTAssertEqual(docB.slotChildren(parent: groupRes.blockId, slot: "columns").count, 2)
    }

    func testTableRowHeaderUsesCanonicalKeyRegardlessOfEntryOrder() {
        let rowId = ArcaId(repeating: 0x01)
        let columnId = ArcaId(repeating: 0xab)
        let canonical = ArcaMapEntryView(key: columnId.hex, value: .map([("header", .bool(true))]))
        let alias = ArcaMapEntryView(key: columnId.hex.uppercased(), value: .map([("header", .bool(false))]))
        for entries in [[canonical, alias], [alias, canonical]] {
            let row = ArcaBlockNodeSnapshot(
                id: rowId,
                typeId: "core.table-row",
                fields: ["cell_attributes": .map(entries)]
            )
            XCTAssertTrue(ArcaEditorCommands.isTableRowHeader(rowBlock: row, columnIds: [columnId]))
        }

        let row = ArcaBlockNodeSnapshot(
            id: rowId,
            typeId: "core.table-row",
            fields: ["cell_attributes": .map([
                ArcaMapEntryView(key: alias.key, value: .map([("header", .bool(true))]))
            ])]
        )
        XCTAssertFalse(ArcaEditorCommands.isTableRowHeader(rowBlock: row, columnIds: [columnId]))
    }

    @MainActor
    func testEmbeddedTableEditsPreserveReplicatedCellAttributes() async throws {
        let (writer, editor) = try await makeReplicaPair()
        defer {
            Task {
                try? await writer.close()
                try? await editor.close()
            }
        }
        let table = try await writer.createBlock(.table(rows: 1, columns: 2, hasHeaderRow: true), placement: .endOfRoot)
        try await seedTableCellAttributes(on: writer, tableId: table.blockId)
        try await syncAtoB(writer, editor)

        try await assertTableEditsPreserveCellAttributes(on: editor, tableId: table.blockId)

        try await syncAtoB(editor, writer)
        XCTAssertEqual(writer.stateHash, editor.stateHash)
    }

    @MainActor
    private func seedTableCellAttributes(on source: any ArcaBlockDataSource, tableId: ArcaId) async throws {
        let rowId = try XCTUnwrap(source.slotChildren(parent: tableId, slot: "rows").first)
        let columnId = try XCTUnwrap(source.slotChildren(parent: tableId, slot: "columns").first)
        let columnKey = columnId.hex
        var values: [(String, ArcaMarkValue)] = [
            (columnKey, .map([("background", .text("#ddeeff")), ("header", .bool(true))])),
            ("legacy-cell", .map([("header", .bool(true))])),
            ("LEGACY-CELL", .map([("header", .bool(false))])),
        ]
        if columnKey.uppercased() != columnKey {
            values.append((columnKey.uppercased(), .map([("header", .bool(false))])))
        }
        for (key, value) in values {
            try await source.setBlockField(componentId: rowId, field: "cell_attributes", key: key, value: value)
        }
    }

    @MainActor
    private func assertTableEditsPreserveCellAttributes(on source: any ArcaBlockDataSource, tableId: ArcaId) async throws {
        let columns = source.slotChildren(parent: tableId, slot: "columns")
        let columnId = try XCTUnwrap(columns.first)
        let rowId = try XCTUnwrap(source.slotChildren(parent: tableId, slot: "rows").first)
        let initialRow = try XCTUnwrap(source.blockSnapshot(id: rowId))
        let initialAttributes = initialRow.mapField("cell_attributes")

        let addedColumn = try await source.addTableColumn(tableId: tableId)
        let expandedLayout = ArcaDocumentTableLayout.build(tableId: tableId, from: source)
        let addedCell = try XCTUnwrap(expandedLayout.rows.first?.cells.first { $0.columnId == addedColumn.columnId })
        XCTAssertTrue(addedCell.isHeader)

        let isHeader = try await source.toggleTableHeaderRow(tableId: tableId, rowId: rowId)
        XCTAssertFalse(isHeader)
        let updatedRow = try XCTUnwrap(source.blockSnapshot(id: rowId))
        let updatedAttributes = updatedRow.mapField("cell_attributes")
        XCTAssertEqual(
            updatedAttributes.first { $0.key == columnId.hex }?.value,
            .map([("background", .text("#ddeeff")), ("header", .bool(false))])
        )
        let untouchedAttributes = initialAttributes.filter { entry in !columns.contains { $0.hex == entry.key } }
        for entry in untouchedAttributes {
            XCTAssertTrue(updatedAttributes.contains(entry))
        }
        let updatedLayout = ArcaDocumentTableLayout.build(tableId: tableId, from: source)
        XCTAssertEqual(updatedLayout.rows.first?.cells.map(\.isHeader), [false, false, false])

        try await source.undo()
        let restoredHeaders = ArcaDocumentTableLayout.build(tableId: tableId, from: source)
        XCTAssertEqual(restoredHeaders.rows.first?.cells.map(\.isHeader), [true, true, true])
        try await source.undo()
        XCTAssertEqual(source.slotChildren(parent: tableId, slot: "columns"), columns)
        XCTAssertEqual(source.blockSnapshot(id: rowId)?.mapField("cell_attributes"), initialAttributes)
    }

    // MARK: - FS7: Marks Toggle, All 4 Inlines & Collapsed Pending Marks

    @MainActor
    func testFS7_MarksToggleInlinesAndCollapsedPendingMarks() async throws {
        let doc = try await makeDocument()
        defer { Task { try? await doc.close() } }

        let para = try await doc.createBlock(.paragraph(text: "Hello"), placement: .endOfRoot)
        let textId = try XCTUnwrap(para.textId)

        let toggledOn = try await doc.toggleTextMark(textId: textId, startScalar: 0, endScalar: 5, key: "bold")
        XCTAssertTrue(toggledOn)
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: textId)!.marks, startScalar: 0, endScalar: 5, key: "core.bold"))

        let toggledOff = try await doc.toggleTextMark(textId: textId, startScalar: 0, endScalar: 5, key: "bold")
        XCTAssertFalse(toggledOff)
        XCTAssertFalse(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: textId)!.marks, startScalar: 0, endScalar: 5, key: "core.bold"))

        // Collapsed pending mark ON then OFF
        try await doc.updateSelection(textId: textId, scalarRange: ArcaScalarRange(start: 5, end: 5))
        _ = try await doc.toggleMarkAtSelection(textId: textId, key: "core.bold", value: .bool(true))
        _ = try await doc.insertTextAtSelection(textId: textId, " Bold")
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: textId)!.marks, startScalar: 5, endScalar: 10, key: "core.bold"))

        // Caret is now at scalar 10 (at end of expanding bold). Toggling bold OFF must clear bold on next typed text!
        _ = try await doc.toggleMarkAtSelection(textId: textId, key: "core.bold", value: .bool(true))
        _ = try await doc.insertTextAtSelection(textId: textId, " Plain")
        let finalSnap = try XCTUnwrap(doc.textSnapshot(id: textId))
        XCTAssertEqual(finalSnap.visibleText, "Hello Bold Plain")
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(finalSnap.marks, startScalar: 5, endScalar: 10, key: "core.bold"))
        XCTAssertFalse(ArcaEditorCommands.isMarkActiveAcrossRange(finalSnap.marks, startScalar: 10, endScalar: 16, key: "core.bold"))
    }

    // MARK: - FS8 & FS9: Pure-Swift Shared Matchers & Parsers (Cross-Platform macOS + iOS)

    func testFS8_MarkdownShortcutsAndInlineTriggerDetection() {
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "#")?.spec, .heading(level: 1))
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "######")?.spec, .heading(level: 6))
        XCTAssertNil(ArcaMarkdownShortcut.match(textBeforeSpace: "#######"))
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "-")?.spec, .bulletedList())
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "*")?.spec, .bulletedList())
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "1.")?.spec, .numberedList())
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "[]")?.spec, .taskList(checked: false))
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "[ ]")?.spec, .taskList(checked: false))
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: "[x]")?.spec, .taskList(checked: true))
        XCTAssertEqual(ArcaMarkdownShortcut.match(textBeforeSpace: ">")?.spec, .blockquote())
        let hr = ArcaMarkdownShortcut.match(textBeforeSpace: "---")
        XCTAssertEqual(hr?.spec, .horizontalRule)
        XCTAssertEqual(hr?.createTrailingParagraph, true)
        XCTAssertNil(ArcaMarkdownShortcut.match(textBeforeSpace: "#", blockTypeId: "core.heading"))
        XCTAssertNil(ArcaMarkdownShortcut.match(textBeforeSpace: "-", blockTypeId: "core.paragraph", hasListType: true))

        // Positive triggers
        let slashRoot = ArcaInlineTriggerDetector.detect(text: "/head", caretUtf16: 5)
        XCTAssertEqual(slashRoot?.kind, .slash)
        XCTAssertEqual(slashRoot?.query, "head")
        XCTAssertEqual(slashRoot?.triggerStartUtf16, 0)

        let mentionMid = ArcaInlineTriggerDetector.detect(text: "Hi @ada", caretUtf16: 7)
        XCTAssertEqual(mentionMid?.kind, .mention)
        XCTAssertEqual(mentionMid?.query, "ada")
        XCTAssertEqual(mentionMid?.triggerStartUtf16, 3)

        // Negative triggers: email, URL, mid-word slash, space after query
        XCTAssertNil(ArcaInlineTriggerDetector.detect(text: "foo@bar.com", caretUtf16: 11))
        XCTAssertNil(ArcaInlineTriggerDetector.detect(text: "https://arca9.dev", caretUtf16: 17))
        XCTAssertNil(ArcaInlineTriggerDetector.detect(text: "a/b", caretUtf16: 3))
        XCTAssertNil(ArcaInlineTriggerDetector.detect(text: "/heading ", caretUtf16: 9))
    }

    func testFS9_RichPasteHTMLParserAndSafeURLValidation() {
        let html = """
        <p>🚀 <strong>Bold</strong> <em>Italic</em> <u>Under</u> <del>Strike</del> <code>Code</code> \
        <a href="https://arca9.dev/docs">Safe</a> <a href="javascript:alert(1)">Unsafe</a></p><script>evil()</script>
        """
        let parsed = ArcaRichPasteParser.parseHTML(html)
        XCTAssertEqual(parsed.text, "🚀 Bold Italic Under Strike Code Safe Unsafe")
        XCTAssertFalse(parsed.text.contains("evil"))

        // Verify scalar offsets account for surrogate-pair emoji 🚀 (1 scalar, 2 UTF-16 units)
        XCTAssertTrue(parsed.marks.contains { $0.key == "core.bold" && $0.startOffsetScalar == 2 && $0.endOffsetScalar == 6 })
        XCTAssertTrue(parsed.marks.contains { $0.key == "core.italic" && $0.startOffsetScalar == 7 && $0.endOffsetScalar == 13 })
        XCTAssertTrue(parsed.marks.contains { $0.key == "core.underline" && $0.startOffsetScalar == 14 && $0.endOffsetScalar == 19 })
        XCTAssertTrue(parsed.marks.contains { $0.key == "core.strikethrough" && $0.startOffsetScalar == 20 && $0.endOffsetScalar == 26 })
        XCTAssertTrue(parsed.marks.contains { $0.key == "core.code" && $0.startOffsetScalar == 27 && $0.endOffsetScalar == 31 })
        XCTAssertTrue(parsed.marks.contains {
            $0.key == "core.link" && $0.startOffsetScalar == 32 && $0.endOffsetScalar == 36
                && $0.value == .map([("url", .text("https://arca9.dev/docs"))])
        })
        XCTAssertFalse(parsed.marks.contains { $0.key == "core.link" && $0.startOffsetScalar == 37 }, "Unsafe javascript: link must be stripped")

        XCTAssertEqual(ArcaRichPasteParser.autoLinkURL(from: "https://arca9.dev")?.absoluteString, "https://arca9.dev")
        XCTAssertNil(ArcaRichPasteParser.autoLinkURL(from: "javascript:alert(1)"))
        XCTAssertNil(ArcaRichPasteParser.autoLinkURL(from: "not a url"))
    }

    @MainActor
    func testReplicatedRichTextLinkRemainsStoredButRendersInert() async throws {
        let (writer, reader) = try await makeReplicaPair()
        defer {
            Task {
                try? await writer.close()
                try? await reader.close()
            }
        }
        let label = "Reference"
        let block = try await writer.createBlock(.paragraph(text: label), placement: .endOfRoot)
        let textId = try XCTUnwrap(block.textId)
        let mark: ArcaMarkValue = .map([("url", .text("arca-fixture:reference"))])
        try await writer.setTextMark(
            textId: textId,
            startScalar: 0,
            endScalar: UInt64(label.unicodeScalars.count),
            key: "core.link",
            value: mark
        )
        try await syncAtoB(writer, reader)

        let snapshot = try XCTUnwrap(reader.textSnapshot(id: textId))
        XCTAssertEqual(snapshot.visibleText, label)
        XCTAssertEqual(snapshot.marks.first?.value, mark)
        let native = ArcaRichTextAttributes.nsAttributedString(visibleText: snapshot.visibleText, marks: snapshot.marks, inlines: snapshot.inlines)
        XCTAssertEqual(native.string, label)
        XCTAssertNil(native.attribute(.link, at: 0, effectiveRange: nil))
    }

    // MARK: - Platform Editor Ergonomics Tests (macOS AppKit & iOS UIKit — FS5, FS6, FS7, FS8, FS9, FS10, FS12)

    @MainActor
    func testPlatformEditorErgonomicsShortcutsTriggersPasteAndStandaloneCompat() async throws {
        let doc = try await makeDocument()
        defer { Task { try? await doc.close() } }

        let p1 = try await doc.createBlock(.paragraph(text: "Alpha"), placement: .endOfRoot)
        let p2 = try await doc.createBlock(.paragraph(text: "Beta"), placement: .afterBlock(p1.blockId))
        let code = try await doc.createBlock(.codeBlock(language: "swift", code: "x"), placement: .afterBlock(p2.blockId))
        let p1TextId = try XCTUnwrap(p1.textId)
        let p2TextId = try XCTUnwrap(p2.textId)
        let codeTextId = try XCTUnwrap(code.textId)

        let controller = ArcaEditorController()
        let hooks = HookRecorder()

        let actions = ArcaBlockActions(
            onSelectionChange: { hooks.lastSelection = $0 },
            onSlashTrigger: { hooks.lastSlash = $0 },
            onMentionTrigger: { hooks.lastMention = $0 },
            onPasteFiles: { urls, _ in
                hooks.pastedFiles = urls
                return true
            },
            onPasteUrl: { url, _ in
                if url.host == "intercept.arca9.dev" {
                    hooks.pastedUrls.append(url)
                    return true
                }
                return false
            },
            onBeforeBlockDelete: { !hooks.lockedBlocks.contains($0) }
        )
        controller.actions = actions
        controller.activeDataSource = doc

        #if canImport(AppKit)
        func makeKey(_ ch: String, modifiers: NSEvent.ModifierFlags, keyCode: UInt16 = 0) throws -> NSEvent {
            try XCTUnwrap(NSEvent.keyEvent(
                with: .keyDown,
                location: .zero,
                modifierFlags: modifiers,
                timestamp: 0,
                windowNumber: 0,
                context: nil,
                characters: ch,
                charactersIgnoringModifiers: ch,
                isARepeat: false,
                keyCode: keyCode
            ))
        }

        let editor1 = makeMacEditor()
        editor1.attach(
            to: doc,
            textId: p1TextId,
            blockId: p1.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        let editor2 = makeMacEditor()
        editor2.attach(
            to: doc,
            textId: p2TextId,
            blockId: p2.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        let codeEditor = makeMacEditor()
        codeEditor.attach(
            to: doc,
            textId: codeTextId,
            blockId: code.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )

        // FS7: Cmd+B, Cmd+I, Cmd+U, Cmd+E, Cmd+Shift+S on selected "Beta"
        editor2.setSelectedRange(NSRange(location: 0, length: 4))
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 0, end: 4))
        XCTAssertTrue(editor2.handleKeyEvent(try makeKey("b", modifiers: [.command], keyCode: 11)))
        XCTAssertTrue(editor2.handleKeyEvent(try makeKey("i", modifiers: [.command], keyCode: 34)))
        XCTAssertTrue(editor2.handleKeyEvent(try makeKey("u", modifiers: [.command], keyCode: 32)))
        XCTAssertTrue(editor2.handleKeyEvent(try makeKey("e", modifiers: [.command], keyCode: 14)))
        XCTAssertTrue(editor2.handleKeyEvent(try makeKey("s", modifiers: [.command, .shift], keyCode: 1)))
        await doc.flushPendingUIEdits()
        let p2Marks = try XCTUnwrap(doc.textSnapshot(id: p2TextId)?.marks)
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.bold"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.italic"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.underline"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.code"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.strikethrough"))
        XCTAssertEqual(hooks.lastSelection?.blockId, p2.blockId)

        // Option+Up / Option+Down moves block p2 up then back down
        XCTAssertTrue(editor2.handleKeyEvent(try makeKey("", modifiers: [.option], keyCode: 126)))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren.first, p2.blockId)
        XCTAssertTrue(editor2.handleKeyEvent(try makeKey("", modifiers: [.option], keyCode: 125)))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren[1], p2.blockId)

        // Cross-block left navigation from offset 0 of p2 moves focus to p1 end
        editor2.setSelectedRange(NSRange(location: 0, length: 0))
        editor2.moveLeft(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(editor1.selectedRange().location, 5)

        // FS5: Tab / Shift+Tab indents paragraph vs literal tab inside core.code-block
        editor2.insertTab(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.blockSnapshot(id: p2.blockId)?.intField("indent"), 1)
        editor2.insertBacktab(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.blockSnapshot(id: p2.blockId)?.intField("indent") ?? 0, 0)

        codeEditor.setSelectedRange(NSRange(location: 1, length: 0))
        try await doc.updateSelection(textId: codeTextId, scalarRange: ArcaScalarRange(start: 1, end: 1))
        codeEditor.insertTab(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: codeTextId)?.visibleText, "x\t")

        // FS6: Shift+Return inserts soft newline; Cmd+Return exits code-block to paragraph
        XCTAssertTrue(codeEditor.handleKeyEvent(try makeKey("\r", modifiers: [.command], keyCode: 36)))
        await doc.flushPendingUIEdits()
        let exitedAfterCode = try XCTUnwrap(doc.rootChildren.last)
        XCTAssertEqual(doc.blockSnapshot(id: exitedAfterCode)?.typeId, "core.paragraph")
        _ = try await doc.deleteBlock(blockId: exitedAfterCode)

        // FS9: Paste file URLs -> onPasteFiles; intercepted URL -> onPasteUrl; URL over selection -> auto-link; HTML paste -> marks
        editor2.performPaste(plainText: nil, html: nil, fileURLs: [URL(fileURLWithPath: "/tmp/demo.png")])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.pastedFiles.map(\.lastPathComponent), ["demo.png"])

        editor2.performPaste(plainText: "https://intercept.arca9.dev/item", html: nil, fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.pastedUrls.map(\.absoluteString), ["https://intercept.arca9.dev/item"])

        editor2.setSelectedRange(NSRange(location: 0, length: 4))
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 0, end: 4))
        editor2.performPaste(plainText: "https://arca9.dev", html: nil, fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: p2TextId)?.visibleText, "Beta")
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: p2TextId)!.marks, startScalar: 0, endScalar: 4, key: "core.link"))

        editor2.setSelectedRange(NSRange(location: 4, length: 0))
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 4, end: 4))
        editor2.performPaste(plainText: " ok", html: " <em>ok</em>", fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: p2TextId)?.visibleText, "Beta ok")
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: p2TextId)!.marks, startScalar: 5, endScalar: 7, key: "core.italic"))

        // FS8: Mention trigger & insertMention
        editor2.insertText(" @ada", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.lastMention?.query, "ada")
        try await hooks.lastMention?.insertMention(ref: "user:ada", label: "Ada")
        XCTAssertNil(controller.mentionTrigger)
        XCTAssertTrue(doc.textSnapshot(id: p2TextId)?.inlines.contains { $0.kind == ArcaInlineKind.mention.rawValue } == true)

        // FS10: Locked block rejects Backspace-at-0 merge
        hooks.lockedBlocks.insert(p2.blockId)
        editor2.setSelectedRange(NSRange(location: 0, length: 0))
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 0, end: 0))
        editor2.deleteBackward(nil)
        await doc.flushPendingUIEdits()
        XCTAssertNotNil(doc.blockSnapshot(id: p2.blockId), "FS10: locked block must not merge/delete on Backspace at 0")

        // Unlock -> Backspace at 0 merges p2 into p1
        hooks.lockedBlocks.remove(p2.blockId)
        editor2.deleteBackward(nil)
        await doc.flushPendingUIEdits()
        XCTAssertNil(doc.blockSnapshot(id: p2.blockId))
        XCTAssertTrue(doc.textSnapshot(id: p1TextId)?.visibleText.hasPrefix("AlphaBeta") == true)

        // FS8: Markdown autoformat on Space
        let mdPara = try await doc.createBlock(.paragraph(text: "##"), placement: .endOfRoot)
        let mdTextId = try XCTUnwrap(mdPara.textId)
        let mdEditor = makeMacEditor()
        mdEditor.attach(
            to: doc,
            textId: mdTextId,
            blockId: mdPara.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        mdEditor.setSelectedRange(NSRange(location: 2, length: 0))
        try await doc.updateSelection(textId: mdTextId, scalarRange: ArcaScalarRange(start: 2, end: 2))
        mdEditor.insertText(" ", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        let convertedHeadingId = try XCTUnwrap(doc.rootChildren.last)
        XCTAssertEqual(doc.blockSnapshot(id: convertedHeadingId)?.typeId, "core.heading")
        XCTAssertEqual(doc.blockSnapshot(id: convertedHeadingId)?.intField("level"), 2)

        // Slash trigger test + Escape dismissal + replaceTriggerWithBlock
        let slashPara = try await doc.createBlock(.paragraph(text: ""), placement: .endOfRoot)
        let slashTextId = try XCTUnwrap(slashPara.textId)
        let slashEditor = makeMacEditor()
        slashEditor.attach(
            to: doc,
            textId: slashTextId,
            blockId: slashPara.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        slashEditor.insertText("/quo", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.lastSlash?.query, "quo")
        XCTAssertTrue(slashEditor.handleKeyEvent(try makeKey("\u{1B}", modifiers: [], keyCode: 53)))
        XCTAssertNil(controller.slashTrigger)

        // Re-trigger slash on a clean block and replace with blockquote
        let slashPara2 = try await doc.createBlock(.paragraph(text: ""), placement: .endOfRoot)
        let slashTextId2 = try XCTUnwrap(slashPara2.textId)
        let slashEditor2 = makeMacEditor()
        slashEditor2.attach(
            to: doc,
            textId: slashTextId2,
            blockId: slashPara2.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        slashEditor2.insertText("/quo", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.lastSlash?.query, "quo")
        let replaced = try await hooks.lastSlash?.replaceTriggerWithBlock(.blockquote(text: "Quoted"))
        XCTAssertEqual(doc.blockSnapshot(id: try XCTUnwrap(replaced?.blockId))?.typeId, "core.blockquote")

        // Standalone single-text editor backward compatibility (no blockId / controller)
        let standalone = makeMacEditor()
        standalone.attach(to: doc)
        standalone.insertNewline(nil)
        standalone.insertTab(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "\n    ")

        #elseif canImport(UIKit) && !os(macOS)
        let editor1 = makeIOSEditor()
        editor1.attach(
            to: doc,
            textId: p1TextId,
            blockId: p1.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        let editor2 = makeIOSEditor()
        editor2.attach(
            to: doc,
            textId: p2TextId,
            blockId: p2.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        let codeEditor = makeIOSEditor()
        codeEditor.attach(
            to: doc,
            textId: codeTextId,
            blockId: code.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )

        // Verify hardware keyboard commands exist on UIKit editor
        let commands = editor2.keyCommands ?? []
        XCTAssertTrue(commands.contains { $0.input == "b" && $0.modifierFlags == .command })
        XCTAssertTrue(commands.contains { $0.input == "i" && $0.modifierFlags == .command })
        XCTAssertTrue(commands.contains { $0.input == "u" && $0.modifierFlags == .command })
        XCTAssertTrue(commands.contains { $0.input == "e" && $0.modifierFlags == .command })

        // FS7: Toggle marks on UIKit editor
        editor2.selectedRange = NSRange(location: 0, length: 4)
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 0, end: 4))
        editor2.toggleFormattingMark("core.bold")
        editor2.toggleFormattingMark("core.italic")
        editor2.toggleFormattingMark("core.underline")
        editor2.toggleFormattingMark("core.code")
        editor2.toggleFormattingMark("core.strikethrough")
        await doc.flushPendingUIEdits()
        let p2Marks = try XCTUnwrap(doc.textSnapshot(id: p2TextId)?.marks)
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.bold"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.italic"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.underline"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.code"))
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(p2Marks, startScalar: 0, endScalar: 4, key: "core.strikethrough"))
        XCTAssertEqual(hooks.lastSelection?.blockId, p2.blockId)

        // Option+Up / Option+Down move block on UIKit
        editor2.performBlockMoveByDelta(-1)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren.first, p2.blockId)
        editor2.performBlockMoveByDelta(1)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.rootChildren[1], p2.blockId)

        // Cross-block navigation on UIKit
        XCTAssertTrue(editor2.performCrossBlockNavigation(direction: -1, caret: .end))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(editor1.selectedRange.location, 5)

        // FS5: Tab indent on paragraph vs literal tab in code block
        editor2.performBlockTab(isShift: false)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.blockSnapshot(id: p2.blockId)?.intField("indent"), 1)
        editor2.performBlockTab(isShift: true)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.blockSnapshot(id: p2.blockId)?.intField("indent") ?? 0, 0)

        codeEditor.selectedRange = NSRange(location: 1, length: 0)
        try await doc.updateSelection(textId: codeTextId, scalarRange: ArcaScalarRange(start: 1, end: 1))
        codeEditor.performBlockTab(isShift: false)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: codeTextId)?.visibleText, "x\t")

        // FS9: Paste file URLs, intercepted URL, auto-link, HTML paste
        editor2.performPaste(plainText: nil, html: nil, fileURLs: [URL(fileURLWithPath: "/tmp/ios.png")])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.pastedFiles.map(\.lastPathComponent), ["ios.png"])

        editor2.performPaste(plainText: "https://intercept.arca9.dev/ios", html: nil, fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.pastedUrls.map(\.absoluteString), ["https://intercept.arca9.dev/ios"])

        editor2.selectedRange = NSRange(location: 0, length: 4)
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 0, end: 4))
        editor2.performPaste(plainText: "https://arca9.dev", html: nil, fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: p2TextId)!.marks, startScalar: 0, endScalar: 4, key: "core.link"))

        editor2.selectedRange = NSRange(location: 4, length: 0)
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 4, end: 4))
        editor2.performPaste(plainText: " ok", html: " <strong>ok</strong>", fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: p2TextId)?.visibleText, "Beta ok")
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: p2TextId)!.marks, startScalar: 5, endScalar: 7, key: "core.bold"))

        // FS8: Mention trigger
        editor2.insertText(" @ada")
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.lastMention?.query, "ada")
        try await hooks.lastMention?.insertMention(ref: "user:ada", label: "Ada")
        XCTAssertTrue(doc.textSnapshot(id: p2TextId)?.inlines.contains { $0.kind == ArcaInlineKind.mention.rawValue } == true)

        // FS10: Locked block rejects Backspace at 0
        hooks.lockedBlocks.insert(p2.blockId)
        editor2.selectedRange = NSRange(location: 0, length: 0)
        try await doc.updateSelection(textId: p2TextId, scalarRange: ArcaScalarRange(start: 0, end: 0))
        editor2.deleteBackward()
        await doc.flushPendingUIEdits()
        XCTAssertNotNil(doc.blockSnapshot(id: p2.blockId))

        hooks.lockedBlocks.remove(p2.blockId)
        editor2.deleteBackward()
        await doc.flushPendingUIEdits()
        XCTAssertNil(doc.blockSnapshot(id: p2.blockId))
        XCTAssertTrue(doc.textSnapshot(id: p1TextId)?.visibleText.hasPrefix("AlphaBeta") == true)

        // FS8: Slash trigger on UIKit
        let slashPara = try await doc.createBlock(.paragraph(text: ""), placement: .endOfRoot)
        let slashTextId = try XCTUnwrap(slashPara.textId)
        let slashEditor = makeIOSEditor()
        slashEditor.attach(
            to: doc,
            textId: slashTextId,
            blockId: slashPara.blockId,
            editorController: controller,
            blockActions: actions,
            blockDataSource: doc
        )
        slashEditor.insertText("/h1")
        await doc.flushPendingUIEdits()
        XCTAssertEqual(hooks.lastSlash?.query, "h1")
        let replaced = try await hooks.lastSlash?.replaceTriggerWithBlock(.heading(level: 1, text: "Title"))
        XCTAssertEqual(doc.blockSnapshot(id: try XCTUnwrap(replaced?.blockId))?.typeId, "core.heading")

        // Standalone UIKit backward compatibility
        let standalone = makeIOSEditor()
        standalone.attach(to: doc)
        standalone.insertText("\n")
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.primaryVisibleText, "\n")
        #endif
    }

    // MARK: - Per-Block @Observable Isolation With ArcaEditorController

    @MainActor
    func testEditorControllerPreservesPerBlockObservableIsolation() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xD1),
            scopeId: ArcaId(repeating: 0xD2),
            actorId: ArcaId(repeating: 0x11)
        )
        let p1 = try await doc.createBlock(.paragraph(text: "Sibling One"), placement: .endOfRoot)
        let p2 = try await doc.createBlock(.paragraph(text: "Sibling Two"), placement: .endOfRoot)
        let p1TextId = try XCTUnwrap(p1.textId)
        let p2TextId = try XCTUnwrap(p2.textId)

        let controller = ArcaEditorController()
        controller.activeDataSource = doc
        controller.actions = .none

        let derived = ArcaDocumentDerivedStore(document: doc)
        let localState = ArcaBlockLocalState()
        let docView = ArcaDocumentView(
            document: doc,
            isEditable: true,
            localState: localState,
            derivedStore: derived,
            editorController: controller
        )
        let nodeP2 = ArcaBlockNodeView(
            blockId: p2.blockId,
            dataSource: doc,
            derivedStore: derived,
            localState: localState,
            isEditable: true,
            editorController: controller
        )

        final class CounterBox: @unchecked Sendable {
            var count = 0
        }
        let docBodyInvalidations = CounterBox()
        let siblingInvalidations = CounterBox()

        withObservationTracking {
            _ = docView.body
        } onChange: {
            docBodyInvalidations.count += 1
        }

        withObservationTracking {
            let snap = nodeP2.observedBlockSnapshot()
            _ = snap?.fields
            _ = snap?.slots
            _ = nodeP2.observedTextSnapshot(id: p2TextId)?.visibleText
            _ = nodeP2.observedTextSnapshot(id: p2TextId)?.marks
        } onChange: {
            siblingInvalidations.count += 1
        }

        // Updating selection, slashTrigger, mentionTrigger, and editing sibling p1 must NOT invalidate docView or p2!
        controller.updateSelection(
            ArcaEditorSelectionState(
                blockId: p1.blockId,
                textId: p1TextId,
                utf16Range: ArcaUtf16Range(start: 0, len: 7),
                scalarRange: ArcaScalarRange(start: 0, end: 7),
                isCollapsed: false,
                activeMarks: .empty,
                activeLinkHref: nil
            )
        )
        controller.updateSlashTrigger(
            ArcaSlashTriggerEvent(
                blockId: p1.blockId,
                textId: p1TextId,
                triggerUtf16Offset: 0,
                triggerEndUtf16Offset: 2,
                query: "h",
                onDismiss: {},
                onReplace: { _ in nil }
            )
        )
        controller.updateMentionTrigger(
            ArcaMentionTriggerEvent(
                blockId: p1.blockId,
                textId: p1TextId,
                triggerUtf16Offset: 0,
                triggerEndUtf16Offset: 2,
                query: "a",
                onDismiss: {},
                onInsert: { _, _ in }
            )
        )
        try await doc.setTextMark(textId: p1TextId, startScalar: 0, endScalar: 7, key: "core.bold", value: .bool(true))
        controller.dismissTriggers()

        XCTAssertEqual(docBodyInvalidations.count, 0, "ArcaEditorController updates must not invalidate ArcaDocumentView.body")
        XCTAssertEqual(siblingInvalidations.count, 0, "ArcaEditorController updates and p1 edits must not invalidate sibling block p2")
        XCTAssertEqual(doc.untrackedBlockSnapshot(id: p2.blockId)?.typeId, "core.paragraph")
        XCTAssertEqual(controller.orderedEditableTextIds(in: doc).map(\.blockId), [p1.blockId, p2.blockId])
        try await doc.close()
    }

    // MARK: - Adversarial Verifier Regressions (Rapid Queued Input, Deinit Cleanup, Collapsed SetMark, UIKit Arrows/Escape, HTML-Only Paste, Pure Helpers)

    @MainActor
    func testVerifierRegressionsRapidInputSelectionDeinitSetMarkAndPureEdgeCases() async throws {
        // 6a. Unterminated HTML comment must not leak its last 2 characters
        let unterminated = ArcaRichPasteParser.parseHTML("Hello <!-- unterminated comment")
        XCTAssertEqual(unterminated.text, "Hello ")
        XCTAssertTrue(unterminated.marks.isEmpty)

        // 6b. buildRichTextCopySteps with an unmatched U+FFFC scalar remaps mark bounds accurately
        let orphanSnapshot = ArcaTextNodeSnapshot(
            id: ArcaId(repeating: 0xE0),
            visibleText: "A\u{FFFC}BC",
            marks: [
                ArcaMarkRangeView(
                    key: "core.bold",
                    range: ArcaScalarRange(start: 2, end: 4),
                    value: .bool(true)
                )
            ],
            inlines: []
        )
        let copySteps = ArcaEditorCommands.buildRichTextCopySteps(
            from: orphanSnapshot,
            sliceStartScalar: 0,
            sliceEndScalar: 4,
            destinationTextId: ArcaId(repeating: 0xE1),
            destinationBaseScalar: 0,
            policy: .rich
        )
        let insertedStrings: [String] = copySteps.compactMap { step in
            if case .insertText(_, _, let text) = step { return text }
            return nil
        }
        XCTAssertEqual(insertedStrings.joined(), "ABC")
        let firstMarkStep: ArcaHostStepCommand? = copySteps.first { step in
            if case .setMark = step { return true }
            return false
        }
        let markStep = try XCTUnwrap(firstMarkStep)
        if case let .setMark(_, startScalar, endScalar, key, _, _) = markStep {
            XCTAssertEqual(key, "core.bold")
            XCTAssertEqual(startScalar, 1)
            XCTAssertEqual(endScalar, 3)
        } else {
            XCTFail("Expected remapped setMark step")
        }

        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xE2),
            scopeId: ArcaId(repeating: 0xE3),
            actorId: ArcaId(repeating: 0x11)
        )
        defer { Task { try? await doc.close() } }
        let controller = ArcaEditorController()
        controller.activeDataSource = doc

        // 1a. Rapid "#" + " " without awaiting between keystrokes triggers Heading 1 autoformat
        let mdBlock = try await doc.createBlock(.paragraph(text: ""), placement: .endOfRoot)
        let mdTextId = try XCTUnwrap(mdBlock.textId)

        // 1b. Rapid "Hello" + Return without awaiting keeps "Hello" in first block and creates empty sibling below
        let rapidSplitBlock = try await doc.createBlock(.paragraph(text: ""), placement: .endOfRoot)
        let rapidSplitTextId = try XCTUnwrap(rapidSplitBlock.textId)

        // 1c. Return over a non-collapsed selection deletes selected range before splitting
        let selSplitBlock = try await doc.createBlock(.paragraph(text: "abcdef"), placement: .endOfRoot)
        let selSplitTextId = try XCTUnwrap(selSplitBlock.textId)

        // 1d. Rapid Backspace through offset 0 merges into previous block
        let mergeBase = try await doc.createBlock(.paragraph(text: "Base"), placement: .endOfRoot)
        let mergeBaseTextId = try XCTUnwrap(mergeBase.textId)
        let mergeChild = try await doc.createBlock(.paragraph(text: "x"), placement: .afterBlock(mergeBase.blockId))
        let mergeChildTextId = try XCTUnwrap(mergeChild.textId)

        // 5. HTML-only paste with zero marks (e.g. "<p>Plain HTML</p>")
        let pasteBlock = try await doc.createBlock(.paragraph(text: ""), placement: .endOfRoot)
        let pasteTextId = try XCTUnwrap(pasteBlock.textId)

        #if canImport(AppKit)
        let makeMac = { () -> ArcaEditorTextView in
            let v = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 320, height: 80))
            v.isEditable = true
            return v
        }

        // 1a: Rapid "#" + " "
        let mdEd = makeMac()
        mdEd.attach(to: doc, textId: mdTextId, blockId: mdBlock.blockId, editorController: controller, blockDataSource: doc)
        mdEd.insertText("#", replacementRange: NSRange(location: NSNotFound, length: 0))
        mdEd.insertText(" ", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        let firstRootId = try XCTUnwrap(doc.rootChildren.first)
        XCTAssertEqual(doc.blockSnapshot(id: firstRootId)?.typeId, "core.heading")
        XCTAssertEqual(doc.blockSnapshot(id: firstRootId)?.intField("level"), 1)

        // 1b: Rapid "Hello" + Return
        let splitEd = makeMac()
        splitEd.attach(to: doc, textId: rapidSplitTextId, blockId: rapidSplitBlock.blockId, editorController: controller, blockDataSource: doc)
        splitEd.insertText("Hello", replacementRange: NSRange(location: NSNotFound, length: 0))
        splitEd.insertNewline(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: rapidSplitTextId)?.visibleText, "Hello")
        let rapidIdx = try XCTUnwrap(doc.rootChildren.firstIndex(of: rapidSplitBlock.blockId))
        let rapidSiblingId = doc.rootChildren[rapidIdx + 1]
        let rapidSiblingTextId = try XCTUnwrap(doc.blockSnapshot(id: rapidSiblingId)?.primaryOwnedTextId)
        XCTAssertEqual(doc.textSnapshot(id: rapidSiblingTextId)?.visibleText, "")

        // 1c: Return over non-collapsed selection "cd" [2, 4) in "abcdef" -> "ab" | "ef"
        let selEd = makeMac()
        selEd.attach(to: doc, textId: selSplitTextId, blockId: selSplitBlock.blockId, editorController: controller, blockDataSource: doc)
        selEd.setSelectedRange(NSRange(location: 2, length: 2))
        try await doc.updateSelection(textId: selSplitTextId, utf16Range: ArcaUtf16Range(start: 2, len: 2))
        selEd.insertNewline(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: selSplitTextId)?.visibleText, "ab")
        let selIdx = try XCTUnwrap(doc.rootChildren.firstIndex(of: selSplitBlock.blockId))
        let selSiblingId = doc.rootChildren[selIdx + 1]
        let selSiblingTextId = try XCTUnwrap(doc.blockSnapshot(id: selSiblingId)?.primaryOwnedTextId)
        XCTAssertEqual(doc.textSnapshot(id: selSiblingTextId)?.visibleText, "ef")

        // 1d: Rapid Backspace twice on "x" -> deletes "x" then merges into "Base"
        let mergeEd = makeMac()
        mergeEd.attach(to: doc, textId: mergeChildTextId, blockId: mergeChild.blockId, editorController: controller, blockDataSource: doc)
        mergeEd.setSelectedRange(NSRange(location: 1, length: 0))
        try await doc.updateSelection(textId: mergeChildTextId, utf16Range: ArcaUtf16Range(start: 1, len: 0))
        mergeEd.deleteBackward(nil)
        mergeEd.deleteBackward(nil)
        await doc.flushPendingUIEdits()
        XCTAssertNil(doc.blockSnapshot(id: mergeChild.blockId))
        XCTAssertEqual(doc.textSnapshot(id: mergeBaseTextId)?.visibleText, "Base")

        // 5: HTML-only paste with zero marks
        let pasteEd = makeMac()
        pasteEd.attach(to: doc, textId: pasteTextId, blockId: pasteBlock.blockId, editorController: controller, blockDataSource: doc)
        pasteEd.performPaste(plainText: nil, html: "<p>Plain HTML only</p>", fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: pasteTextId)?.visibleText, "Plain HTML only")

        // 3: setMarkOnActiveSelection on a collapsed caret with active bold stays bold (never toggles off)
        pasteEd.setSelectedRange(NSRange(location: 5, length: 0))
        try await doc.updateSelection(textId: pasteTextId, utf16Range: ArcaUtf16Range(start: 5, len: 0))
        controller.updateSelection(
            ArcaEditorSelectionState(
                blockId: pasteBlock.blockId,
                textId: pasteTextId,
                utf16Range: ArcaUtf16Range(start: 5, len: 0),
                scalarRange: ArcaScalarRange(start: 5, end: 5),
                isCollapsed: true,
                activeMarks: doc.activeMarksSnapshot(for: pasteTextId),
                activeLinkHref: nil
            )
        )
        try await controller.setMarkOnActiveSelection("core.bold", value: .bool(true))
        XCTAssertTrue(controller.selection?.activeMarks.bold == true)
        try await controller.setMarkOnActiveSelection("core.bold", value: .bool(true))
        XCTAssertTrue(controller.selection?.activeMarks.bold == true, "setMark on collapsed caret must be idempotent, not toggle off")

        // 2: Deallocating mounted editor without detach() unregisters its handle so controller falls back cleanly
        let deinitBlock = try await doc.createBlock(.paragraph(text: "Fallback"), placement: .endOfRoot)
        let deinitTextId = try XCTUnwrap(deinitBlock.textId)
        autoreleasepool {
            let tempEd = makeMac()
            tempEd.attach(to: doc, textId: deinitTextId, blockId: deinitBlock.blockId, editorController: controller, blockDataSource: doc)
            tempEd.setSelectedRange(NSRange(location: 0, length: 8))
        }
        try await doc.updateSelection(textId: deinitTextId, utf16Range: ArcaUtf16Range(start: 0, len: 8))
        try await Task.sleep(nanoseconds: 25_000_000)
        controller.updateSelection(
            ArcaEditorSelectionState(
                blockId: deinitBlock.blockId,
                textId: deinitTextId,
                utf16Range: ArcaUtf16Range(start: 0, len: 8),
                scalarRange: ArcaScalarRange(start: 0, end: 8),
                isCollapsed: false,
                activeMarks: .empty,
                activeLinkHref: nil
            )
        )
        let toggled = try await controller.toggleMarkOnActiveSelection("core.bold")
        XCTAssertTrue(toggled)
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: deinitTextId)!.marks, startScalar: 0, endScalar: 8, key: "core.bold"))

        #elseif canImport(UIKit) && !os(macOS)
        let makeIOS = { () -> ArcaUIKitEditorTextView in
            let v = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 320, height: 80))
            v.isEditable = true
            return v
        }

        // 1a: Rapid "#" + " "
        let mdEd = makeIOS()
        mdEd.attach(to: doc, textId: mdTextId, blockId: mdBlock.blockId, editorController: controller, blockDataSource: doc)
        mdEd.insertText("#")
        mdEd.insertText(" ")
        await doc.flushPendingUIEdits()
        let firstRootId = try XCTUnwrap(doc.rootChildren.first)
        XCTAssertEqual(doc.blockSnapshot(id: firstRootId)?.typeId, "core.heading")
        XCTAssertEqual(doc.blockSnapshot(id: firstRootId)?.intField("level"), 1)

        // 1b: Rapid "Hello" + Return
        let splitEd = makeIOS()
        splitEd.attach(to: doc, textId: rapidSplitTextId, blockId: rapidSplitBlock.blockId, editorController: controller, blockDataSource: doc)
        splitEd.insertText("Hello")
        splitEd.insertText("\n")
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: rapidSplitTextId)?.visibleText, "Hello")
        let rapidIdx = try XCTUnwrap(doc.rootChildren.firstIndex(of: rapidSplitBlock.blockId))
        let rapidSiblingId = doc.rootChildren[rapidIdx + 1]
        let rapidSiblingTextId = try XCTUnwrap(doc.blockSnapshot(id: rapidSiblingId)?.primaryOwnedTextId)
        XCTAssertEqual(doc.textSnapshot(id: rapidSiblingTextId)?.visibleText, "")

        // 1c: Return over non-collapsed selection via UITextViewDelegate shouldChangeTextIn
        let selEd = makeIOS()
        selEd.attach(to: doc, textId: selSplitTextId, blockId: selSplitBlock.blockId, editorController: controller, blockDataSource: doc)
        selEd.selectedRange = NSRange(location: 2, length: 2)
        try await doc.updateSelection(textId: selSplitTextId, utf16Range: ArcaUtf16Range(start: 2, len: 2))
        _ = selEd.textView(selEd, shouldChangeTextIn: NSRange(location: 2, length: 2), replacementText: "\n")
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: selSplitTextId)?.visibleText, "ab")
        let selIdx = try XCTUnwrap(doc.rootChildren.firstIndex(of: selSplitBlock.blockId))
        let selSiblingId = doc.rootChildren[selIdx + 1]
        let selSiblingTextId = try XCTUnwrap(doc.blockSnapshot(id: selSiblingId)?.primaryOwnedTextId)
        XCTAssertEqual(doc.textSnapshot(id: selSiblingTextId)?.visibleText, "ef")

        // 1d: Rapid Backspace twice on "x" -> deletes "x" then merges into "Base"
        let mergeEd = makeIOS()
        mergeEd.attach(to: doc, textId: mergeChildTextId, blockId: mergeChild.blockId, editorController: controller, blockDataSource: doc)
        mergeEd.selectedRange = NSRange(location: 1, length: 0)
        try await doc.updateSelection(textId: mergeChildTextId, utf16Range: ArcaUtf16Range(start: 1, len: 0))
        mergeEd.deleteBackward()
        mergeEd.deleteBackward()
        await doc.flushPendingUIEdits()
        XCTAssertNil(doc.blockSnapshot(id: mergeChild.blockId))
        XCTAssertEqual(doc.textSnapshot(id: mergeBaseTextId)?.visibleText, "Base")

        // 4: Hardware keyboard Escape guard + boundary Arrow navigation
        let navEd1 = makeIOS()
        navEd1.attach(to: doc, textId: mergeBaseTextId, blockId: mergeBase.blockId, editorController: controller, blockDataSource: doc)
        let pasteEd = makeIOS()
        pasteEd.attach(to: doc, textId: pasteTextId, blockId: pasteBlock.blockId, editorController: controller, blockDataSource: doc)

        XCTAssertFalse((pasteEd.keyCommands ?? []).contains { $0.input == UIKeyCommand.inputEscape })
        XCTAssertFalse(pasteEd.canPerformAction(#selector(ArcaUIKitEditorTextView.arcaHandleDismissTriggers), withSender: nil))
        pasteEd.insertText("/h")
        await doc.flushPendingUIEdits()
        XCTAssertTrue((pasteEd.keyCommands ?? []).contains { $0.input == UIKeyCommand.inputEscape })
        XCTAssertTrue(pasteEd.canPerformAction(#selector(ArcaUIKitEditorTextView.arcaHandleDismissTriggers), withSender: nil))
        pasteEd.dismissActiveTriggers()
        XCTAssertFalse((pasteEd.keyCommands ?? []).contains { $0.input == UIKeyCommand.inputEscape })

        // Shift+Left must NOT trigger cross-block navigation; unmodified Left at 0 MUST jump to previous block's end
        pasteEd.selectedRange = NSRange(location: 0, length: 0)
        XCTAssertFalse(pasteEd.handleHardwareArrowKey(.keyboardLeftArrow, modifierFlags: [.shift]))
        XCTAssertTrue(pasteEd.handleHardwareArrowKey(.keyboardLeftArrow, modifierFlags: []))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(navEd1.selectedRange.location, 4)
        XCTAssertTrue(navEd1.handleHardwareArrowKey(.keyboardRightArrow, modifierFlags: []))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(pasteEd.selectedRange.location, 0)

        // 5: HTML-only paste with zero marks
        pasteEd.selectedRange = NSRange(location: 0, length: pasteEd.textStorage.length)
        try await doc.updateSelection(textId: pasteTextId, utf16Range: ArcaUtf16Range(start: 0, len: UInt64(pasteEd.textStorage.length)))
        pasteEd.performPaste(plainText: nil, html: "<p>Plain HTML only</p>", fileURLs: [])
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.textSnapshot(id: pasteTextId)?.visibleText, "Plain HTML only")

        // 3: setMarkOnActiveSelection on a collapsed caret with active bold stays bold (never toggles off)
        pasteEd.selectedRange = NSRange(location: 5, length: 0)
        try await doc.updateSelection(textId: pasteTextId, utf16Range: ArcaUtf16Range(start: 5, len: 0))
        controller.updateSelection(
            ArcaEditorSelectionState(
                blockId: pasteBlock.blockId,
                textId: pasteTextId,
                utf16Range: ArcaUtf16Range(start: 5, len: 0),
                scalarRange: ArcaScalarRange(start: 5, end: 5),
                isCollapsed: true,
                activeMarks: doc.activeMarksSnapshot(for: pasteTextId),
                activeLinkHref: nil
            )
        )
        try await controller.setMarkOnActiveSelection("core.bold", value: .bool(true))
        XCTAssertTrue(controller.selection?.activeMarks.bold == true)
        try await controller.setMarkOnActiveSelection("core.bold", value: .bool(true))
        XCTAssertTrue(controller.selection?.activeMarks.bold == true)

        // 2: Deallocating mounted editor without detach() unregisters its handle so controller falls back cleanly
        let deinitBlock = try await doc.createBlock(.paragraph(text: "Fallback"), placement: .endOfRoot)
        let deinitTextId = try XCTUnwrap(deinitBlock.textId)
        autoreleasepool {
            let tempEd = makeIOS()
            tempEd.attach(to: doc, textId: deinitTextId, blockId: deinitBlock.blockId, editorController: controller, blockDataSource: doc)
            tempEd.selectedRange = NSRange(location: 0, length: 8)
        }
        try await doc.updateSelection(textId: deinitTextId, utf16Range: ArcaUtf16Range(start: 0, len: 8))
        try await Task.sleep(nanoseconds: 25_000_000)
        controller.updateSelection(
            ArcaEditorSelectionState(
                blockId: deinitBlock.blockId,
                textId: deinitTextId,
                utf16Range: ArcaUtf16Range(start: 0, len: 8),
                scalarRange: ArcaScalarRange(start: 0, end: 8),
                isCollapsed: false,
                activeMarks: .empty,
                activeLinkHref: nil
            )
        )
        let toggled = try await controller.toggleMarkOnActiveSelection("core.bold")
        XCTAssertTrue(toggled)
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(doc.textSnapshot(id: deinitTextId)!.marks, startScalar: 0, endScalar: 8, key: "core.bold"))
        #endif
    }

    #if os(macOS)
    // MARK: - Thin Client Data Source Atomic Undo Parity (Live Relay)

    @MainActor
    func testThinDocumentStoreAtomicBlockCommandsOverLiveRelay() async throws {
        let docId = ArcaId(repeating: 0xC1)
        let scopeId = ArcaId(repeating: 0xC2)
        let relay = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        defer { relay.stop() }

        let thinStore = ArcaThinDocumentStore(documentId: docId, scopeId: scopeId)
        _ = try await thinStore.connect(url: relay.url)
        defer { Task { await thinStore.disconnect() } }

        let p1 = try await thinStore.createBlock(.paragraph(text: "Hello Thin"), placement: .endOfRoot)
        let p1TextId = try XCTUnwrap(p1.textId)
        try await thinStore.setTextMark(textId: p1TextId, startScalar: 6, endScalar: 10, key: "core.bold", value: .bool(true))

        let split = try await thinStore.splitBlock(blockId: p1.blockId, splitUtf16Offset: 6)
        XCTAssertEqual(split.action, .split)
        let p2Id = try XCTUnwrap(split.newBlockId)
        let p2TextId = try XCTUnwrap(split.newTextId)
        XCTAssertEqual(thinStore.rootChildren, [p1.blockId, p2Id])
        XCTAssertEqual(thinStore.textSnapshot(id: p1TextId)?.visibleText, "Hello ")
        XCTAssertEqual(thinStore.textSnapshot(id: p2TextId)?.visibleText, "Thin")
        XCTAssertTrue(ArcaEditorCommands.isMarkActiveAcrossRange(thinStore.textSnapshot(id: p2TextId)!.marks, startScalar: 0, endScalar: 4, key: "core.bold"))

        // Single undo reverts the shared-undoGroup thin split atomically!
        let _: ArcaThinClient.CommandOutcome = try await thinStore.undo()
        XCTAssertEqual(thinStore.rootChildren, [p1.blockId])
        XCTAssertEqual(thinStore.textSnapshot(id: p1TextId)?.visibleText, "Hello Thin")

        // Table ops on thin store
        let table = try await thinStore.createBlock(.table(rows: 1, columns: 2, hasHeaderRow: true), placement: .endOfRoot)
        let addedRow = try await thinStore.addTableRow(tableId: table.blockId)
        XCTAssertEqual(thinStore.slotChildren(parent: table.blockId, slot: "rows").count, 2)
        try await thinStore.deleteTableRow(tableId: table.blockId, rowId: addedRow.rowId)
        XCTAssertEqual(thinStore.slotChildren(parent: table.blockId, slot: "rows").count, 1)
        try await seedTableCellAttributes(on: thinStore, tableId: table.blockId)
        try await assertTableEditsPreserveCellAttributes(on: thinStore, tableId: table.blockId)
    }
    #endif

    // MARK: - Visual Contrast, Embedded Alignment, Footnote Parity & Responsive Table Widths (D1-D10)

    private func srgbRelativeLuminance(r: CGFloat, g: CGFloat, b: CGFloat) -> Double {
        func linearize(_ c: CGFloat) -> Double {
            let s = Double(min(max(c, 0), 1))
            return s <= 0.03928 ? (s / 12.92) : pow((s + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
    }

    private func wcagContrast(_ l1: Double, _ l2: Double) -> Double {
        let hi = max(l1, l2)
        let lo = min(l1, l2)
        return (hi + 0.05) / (lo + 0.05)
    }

    #if os(macOS)
    private func resolvedRGB(_ color: NSColor, dark: Bool) -> (r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat) {
        let appearance = NSAppearance(named: dark ? .darkAqua : .aqua)!
        var result: (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 0, 1)
        appearance.performAsCurrentDrawingAppearance {
            let rgb = color.usingColorSpace(.sRGB) ?? color
            result = (rgb.redComponent, rgb.greenComponent, rgb.blueComponent, rgb.alphaComponent)
        }
        return result
    }
    #elseif canImport(UIKit)
    private func resolvedRGB(_ color: UIColor, dark: Bool) -> (r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat) {
        let trait = UITraitCollection(userInterfaceStyle: dark ? .dark : .light)
        let resolved = color.resolvedColor(with: trait)
        var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 1
        resolved.getRed(&r, green: &g, blue: &b, alpha: &a)
        return (r, g, b, a)
    }
    #endif

    @MainActor
    func testAdaptiveDarkModeContrastForCalloutTableAndRichTextMarks() throws {
        // D1/D2: Explicit light pastel surface fills (#ecfdf5, #eff6ff, #eef2ff) must remain
        // faithful in Light Mode while adapting in Dark Mode so white text achieves >= 4.5:1 WCAG AA.
        let whiteLum = srgbRelativeLuminance(r: 1, g: 1, b: 1)
        let darkCanvasLum = srgbRelativeLuminance(r: 0.11, g: 0.11, b: 0.11)

        for hex in ["#ecfdf5", "#eff6ff", "#eef2ff", "#dbeafe"] {
            let platformBg = try XCTUnwrap(ArcaRichTextAttributes.adaptiveSurfacePlatformColor(css: hex))
            let light = resolvedRGB(platformBg, dark: false)
            let dark = resolvedRGB(platformBg, dark: true)

            let lightLum = srgbRelativeLuminance(r: light.r, g: light.g, b: light.b)
            let darkLum = srgbRelativeLuminance(r: dark.r, g: dark.g, b: dark.b)

            // Light mode preserves pastel luminance (> 0.80)
            XCTAssertGreaterThan(lightLum, 0.80, "Light mode should preserve pastel fill for \(hex)")
            // Dark mode adapts to dark tinted surface with >= 6.0:1 contrast against white label text
            let darkContrast = wcagContrast(whiteLum, darkLum)
            XCTAssertGreaterThanOrEqual(
                darkContrast,
                6.0,
                "Dark mode surface for \(hex) must provide >= 6.0:1 contrast against white text (got \(darkContrast))"
            )
        }

        // D3: Inline core.background-color (#dbeafe) and core.color (#dc2626) maintain WCAG AA in Dark Mode.
        let marks: [ArcaMarkRangeView] = [
            ArcaMarkRangeView(key: "core.background-color", range: ArcaScalarRange(start: 0, end: 2), value: .text("#dbeafe")),
            ArcaMarkRangeView(key: "core.color", range: ArcaScalarRange(start: 3, end: 8), value: .text("#dc2626")),
        ]
        let nsAttr = ArcaRichTextAttributes.nsAttributedString(
            visibleText: "Bg Color",
            marks: marks,
            inlines: []
        )
        let bgAttr = try XCTUnwrap(nsAttr.attribute(.backgroundColor, at: 0, effectiveRange: nil) as? ArcaPlatformColor)
        let bgDark = resolvedRGB(bgAttr, dark: true)
        let bgDarkLum = srgbRelativeLuminance(r: bgDark.r, g: bgDark.g, b: bgDark.b)
        XCTAssertGreaterThanOrEqual(
            wcagContrast(whiteLum, bgDarkLum),
            4.5,
            "core.background-color #dbeafe must provide >= 4.5:1 contrast with white text in Dark Mode"
        )

        let fgAttr = try XCTUnwrap(nsAttr.attribute(.foregroundColor, at: 3, effectiveRange: nil) as? ArcaPlatformColor)
        let fgDark = resolvedRGB(fgAttr, dark: true)
        let fgDarkLum = srgbRelativeLuminance(r: fgDark.r, g: fgDark.g, b: fgDark.b)
        XCTAssertGreaterThanOrEqual(
            wcagContrast(fgDarkLum, darkCanvasLum),
            4.5,
            "core.color #dc2626 must lift to >= 4.5:1 contrast against dark canvas in Dark Mode"
        )
    }

    @MainActor
    func testEmbeddedEditorFlushLeftAlignmentTextAlignmentAndFootnoteOrdinal() async throws {
        let doc = try await makeDocument(actorByte: 0xE7)
        let p = try await doc.createBlock(.paragraph(text: "Note \u{FFFC}"), placement: .endOfRoot)
        let textId = try XCTUnwrap(p.textId)
        try await doc.insertTextInline(
            textId: textId,
            scalarIndex: 5,
            kind: .footnoteReference,
            value: .map([("identifier", .text("parity"))])
        )
        let fnIndex = ArcaFootnoteIndex(entries: [
            ArcaFootnoteEntry(componentId: ArcaId(repeating: 0x99), identifier: "parity", ordinal: 1)
        ])

        #if os(macOS)
        let configured = ArcaNativeTextEditor.makeEmbeddedScrollView(
            document: doc,
            textId: textId,
            blockId: p.blockId,
            font: ArcaRichTextAttributes.defaultFont,
            isEditable: true,
            isEmbeddedInBlock: true,
            textAlignment: .center,
            footnoteIndex: fnIndex,
            editorController: nil,
            blockActions: .none,
            blockDataSource: doc,
            onFocusChange: nil,
            onContentMetricsChange: nil
        )
        let tv = try XCTUnwrap(configured.documentView as? ArcaEditorTextView)
        XCTAssertEqual(tv.textContainer?.lineFragmentPadding ?? -1, 0, accuracy: 0.01, "Embedded text must have 0 lineFragmentPadding to eliminate +10pt horizontal shift (D6)")
        XCTAssertEqual(tv.textContainerInset.width, 0, accuracy: 0.01, "Embedded text must have 0 horizontal textContainerInset (D6)")
        XCTAssertEqual(tv.textAlignment, .center, "Embedded editor must store requested textAlignment (D6)")
        tv.detach()
        #endif

        // Verify direct ArcaRichTextAttributes support for footnoteIndex + textAlignment
        let storage = NSMutableAttributedString(string: "Eq \u{FFFC}")
        let inlines = [
            ArcaInlineView(
                index: 3,
                kind: "core.footnote-reference",
                value: .map([("identifier", .text("parity"))])
            )
        ]
        ArcaRichTextAttributes.applyAttributes(
            to: storage,
            visibleText: "Eq \u{FFFC}",
            marks: [],
            inlines: inlines,
            baseFont: ArcaRichTextAttributes.defaultFont,
            baseForegroundColor: ArcaRichTextAttributes.defaultForegroundColor,
            textAlignment: .center,
            footnoteIndex: fnIndex
        )
        let pStyle = try XCTUnwrap(storage.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle)
        XCTAssertEqual(pStyle.alignment, .center, "applyAttributes must honor textAlignment: .center (D6)")
        let atomLabel = storage.attribute(.arcaInlineAtomLabel, at: 3, effectiveRange: nil) as? String
        XCTAssertEqual(atomLabel, "[1]", "Editable footnote atom must resolve ordinal [1] instead of raw [parity] (D10)")

        // D7: Table column scaling expands cleanly to fill container width without collapsing narrow tables.
        let expanded = ArcaDocumentTableGridLayout.resolvedColumnWidths(
            baseWidths: [148, 148],
            availableWidth: 740
        )
        XCTAssertEqual(expanded.reduce(0, +), 740, accuracy: 0.5)
        XCTAssertEqual(expanded[0], 370, accuracy: 0.5)

        let narrow = ArcaDocumentTableGridLayout.resolvedColumnWidths(
            baseWidths: [148, 148, 148],
            availableWidth: 260
        )
        XCTAssertEqual(narrow.reduce(0, +), 444, accuracy: 0.5, "Must preserve minimum widths when scrolling horizontally")
    }
}
