import Foundation
import Observation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif
@testable import Arca9Client
@testable import Arca9SwiftUI

/// Comprehensive adversarial regression tests for all BL4 rulings (`B1`–`B4`, `M1`–`M7`, `m2`–`m4`).
final class ArcaBlockLibraryAdversarialTests: XCTestCase {
    private final class CounterBox: @unchecked Sendable {
        private let lock = NSLock()
        private var count: Int = 0

        func increment() {
            lock.lock()
            count += 1
            lock.unlock()
        }

        var value: Int {
            lock.lock()
            defer { lock.unlock() }
            return count
        }
    }

    @MainActor
    private final class MockDataSource: ArcaBlockDataSource {
        var rootChildren: [ArcaId] = []
        var canUndo: Bool = false
        var canRedo: Bool = false
        var blocks: [ArcaId: ArcaBlockNodeSnapshot] = [:]
        var texts: [ArcaId: ArcaTextNodeSnapshot] = [:]
        var observableDocument: ArcaObservableDocument? { nil }

        func blockSnapshot(id: ArcaId) -> ArcaBlockNodeSnapshot? { blocks[id] }
        func textSnapshot(id: ArcaId) -> ArcaTextNodeSnapshot? { texts[id] }
        func slotChildren(parent: ArcaId, slot: String) -> [ArcaId] { blocks[parent]?.children(inSlot: slot) ?? [] }
        func tableProjection(viewId: ArcaId) -> ArcaTableProjection? {
            ArcaDatasetProjectionDeriver.tableProjection(viewId: viewId, blockLookup: { self.blocks[$0] })
        }
        func chartProjection(viewId: ArcaId) -> ArcaChartProjection? {
            ArcaDatasetProjectionDeriver.chartProjection(viewId: viewId, blockLookup: { self.blocks[$0] })
        }
        func comments(forTextId textId: ArcaId) -> [ArcaCommentView] { [] }
        func setBlockField(componentId: ArcaId, field: String, key: String?, value: ArcaMarkValue?) async throws {}
        func undo() async throws {}
        func redo() async throws {}
    }

    @MainActor
    private static func hostAndLayout<V: View>(_ view: V, width: CGFloat = 600, height: CGFloat = 600) -> CGSize {
        #if canImport(AppKit)
        let host = NSHostingView(rootView: view.frame(width: width))
        host.frame = NSRect(x: 0, y: 0, width: width, height: height)
        host.layoutSubtreeIfNeeded()
        return host.fittingSize
        #elseif canImport(UIKit)
        let controller = UIHostingController(rootView: view.frame(width: width))
        controller.view.frame = CGRect(x: 0, y: 0, width: width, height: height)
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        return controller.sizeThatFits(in: CGSize(width: width, height: height))
        #endif
    }

    // MARK: - B1: True Per-Block @Observable Isolation Inside ArcaDocumentView

    @MainActor
    func testB1_ArcaDocumentViewAndSiblingBlockHaveZeroInvalidationsOnSiblingEdits() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x61),
            scopeId: ArcaId(repeating: 0x62),
            actorId: ArcaId(repeating: 0x63)
        )
        defer { Task { try? await doc.close() } }

        let paraDef = try await doc.engine.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        let headingDef = try await doc.engine.resolveDefinition(typeId: "core.heading", schemaVersion: 1)

        let createA = try await doc.transactHostStep(.createComponent(definition: paraDef, initialFields: [], references: []))
        let blockAId = try XCTUnwrap(createA.created.first(where: { $0.kind == .component })?.id)
        let textAId = try XCTUnwrap(createA.created.first(where: { $0.kind == .text })?.id)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: blockAId, target: .scopeRoot, before: .start, after: .end))

        let createB = try await doc.transactHostStep(.createComponent(definition: paraDef, initialFields: [], references: []))
        let blockBId = try XCTUnwrap(createB.created.first(where: { $0.kind == .component })?.id)
        let textBId = try XCTUnwrap(createB.created.first(where: { $0.kind == .text })?.id)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: blockBId, target: .scopeRoot, before: .component(blockAId), after: .end))

        let createH = try await doc.transactHostStep(.createComponent(definition: headingDef, initialFields: [("level", .int(1))], references: []))
        let headingId = try XCTUnwrap(createH.created.first(where: { $0.kind == .component })?.id)
        let headingTextId = try XCTUnwrap(createH.created.first(where: { $0.kind == .text })?.id)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: headingId, target: .scopeRoot, before: .component(blockBId), after: .end))

        _ = try await doc.insertText(textId: textAId, scalarIndex: 0, text: "Block A")
        _ = try await doc.insertText(textId: textBId, scalarIndex: 0, text: "Block B")
        _ = try await doc.insertText(textId: headingTextId, scalarIndex: 0, text: "Heading 1")

        let derivedStore = ArcaDocumentDerivedStore(document: doc)
        let localState = ArcaBlockLocalState()
        XCTAssertEqual(doc.patchObserverCount, 1)

        let docView = ArcaDocumentView(
            document: doc,
            isEditable: false,
            localState: localState,
            derivedStore: derivedStore
        )
        let nodeB = ArcaBlockNodeView(
            blockId: blockBId,
            dataSource: doc,
            derivedStore: derivedStore,
            localState: localState,
            isEditable: false
        )

        // 1. Track ArcaDocumentView.body (must track ONLY rootChildren).
        let docBodyInvalidations = CounterBox()
        withObservationTracking {
            _ = docView.body
        } onChange: {
            docBodyInvalidations.increment()
        }

        // 2. Track sibling Block B (block fields/slots + text + its own ordinalBox).
        let blockBInvalidations = CounterBox()
        withObservationTracking {
            let snap = nodeB.observedBlockSnapshot()
            _ = snap?.fields
            if let tid = snap?.ownedTextId("text") {
                _ = nodeB.observedTextSnapshot(id: tid)?.visibleText
            }
            _ = derivedStore.ordinalBox(for: blockBId).entry
        } onChange: {
            blockBInvalidations.increment()
        }

        // 3. Track TOC entries (ONLY core.toc@1 reads tocEntries).
        let tocInvalidations = CounterBox()
        withObservationTracking {
            _ = derivedStore.tocEntries
        } onChange: {
            tocInvalidations.increment()
        }

        // Mutate Block A text & field, plus make Block A a numbered list item:
        _ = try await doc.insertText(textId: textAId, scalarIndex: 7, text: " updated")
        try await doc.setBlockField(componentId: blockAId, field: "text_align", value: .text("center"))
        try await doc.setBlockField(componentId: blockAId, field: "list_type", value: .text("numbered"))

        XCTAssertEqual(derivedStore.ordinalBox(for: blockAId).entry?.ordinal, 1)
        XCTAssertNil(derivedStore.ordinalBox(for: blockBId).entry)
        XCTAssertEqual(docBodyInvalidations.value, 0, "B1: Block A edits must produce 0 invalidations on ArcaDocumentView.body")
        XCTAssertEqual(blockBInvalidations.value, 0, "B1: Block A edits must produce 0 invalidations on sibling Block B")
        XCTAssertEqual(tocInvalidations.value, 0, "B1: Paragraph edits must not invalidate tocEntries")

        // Mutate Heading text -> TOC updates, while ArcaDocumentView.body AND sibling Block B stay at 0 invalidations!
        _ = try await doc.insertText(textId: headingTextId, scalarIndex: 9, text: " edited")
        XCTAssertEqual(tocInvalidations.value, 1, "Heading text edit must update tocEntries")
        XCTAssertEqual(derivedStore.tocEntries.first?.title, "Heading 1 edited")
        XCTAssertEqual(docBodyInvalidations.value, 0, "B1: Heading text edit must produce 0 invalidations on ArcaDocumentView.body")
        XCTAssertEqual(blockBInvalidations.value, 0, "B1: Heading text edit must produce 0 invalidations on sibling Block B")

        // Host full ArcaDocumentView and verify clean layout + observer cleanup on detach.
        let size = Self.hostAndLayout(docView, width: 600, height: 400)
        XCTAssertGreaterThan(size.width, 0)
        XCTAssertGreaterThan(size.height, 0)

        derivedStore.detach()
        XCTAssertEqual(doc.patchObserverCount, 0, "B1: ArcaDocumentDerivedStore.detach() must clean up patchObserver")

        // Also verify deinit cleans up patchObserver on @MainActor even if detach() was not called.
        weak var weakDerivedStore: ArcaDocumentDerivedStore?
        do {
            let ephemeralStore = ArcaDocumentDerivedStore(document: doc)
            weakDerivedStore = ephemeralStore
            XCTAssertEqual(doc.patchObserverCount, 1)
        }
        XCTAssertNil(weakDerivedStore, "ArcaDocumentDerivedStore must deallocate with zero retain cycles")
        try await Task.sleep(nanoseconds: 50_000_000)
        XCTAssertEqual(doc.patchObserverCount, 0, "B1: ArcaDocumentDerivedStore.deinit must remove patchObserver on @MainActor")
    }

    // MARK: - B2: Shared ASCII UTF-8 Hex Decoder (Zero Non-ASCII Crash)

    @MainActor
    func testB2_SharedHexDecoderHandlesNonAsciiAndInvalidStringsWithoutCrash() {
        XCTAssertNil(ArcaDatasetProjectionDeriver.decodeHexBytes("é"))
        XCTAssertNil(ArcaDatasetProjectionDeriver.decodeHexBytes("🚀"))
        XCTAssertNil(ArcaDatasetProjectionDeriver.decodeHexBytes("abc"))
        XCTAssertNil(ArcaDatasetProjectionDeriver.decodeHexBytes("zz"))
        XCTAssertEqual(ArcaDatasetProjectionDeriver.decodeHexBytes("0aFF"), Data([0x0A, 0xFF]))
        XCTAssertEqual(ArcaDatasetProjectionDeriver.decodeHexBytes(""), Data())

        let dsId = ArcaId(repeating: 0x64)
        let tvId = ArcaId(repeating: 0x65)

        let dataset = ArcaBlockNodeSnapshot(
            id: dsId,
            typeId: "core.dataset",
            fields: [
                "columns": .value(.array([
                    .map([("field_id", .text("name")), ("type", .text("text"))]),
                ])),
                "cells": .map([
                    ArcaMapEntryView(key: "é", value: .text("boom1")),
                    ArcaMapEntryView(key: "🚀", value: .text("boom2")),
                    ArcaMapEntryView(key: "zz", value: .text("invalid-hex")),
                ]),
            ]
        )
        let tableView = ArcaBlockNodeSnapshot(
            id: tvId,
            typeId: "core.table-view",
            fields: ["source": .reference(ArcaComponentReference(targetScope: .zero, targetComponent: dsId))]
        )
        let mock = MockDataSource()
        mock.blocks = [dsId: dataset, tvId: tableView]
        mock.rootChildren = [dsId, tvId]

        let projection = ArcaDatasetProjectionDeriver.tableProjection(
            viewId: tvId,
            blockLookup: { mock.blocks[$0] }
        )
        XCTAssertNotNil(projection)
        XCTAssertEqual(projection?.rows.count, 0)

        // Also host ArcaDatasetBlockView directly to verify shared decoder path does not crash.
        let view = ArcaDocumentView(dataSource: mock, isEditable: false)
        let size = Self.hostAndLayout(view, width: 500, height: 300)
        XCTAssertGreaterThan(size.width, 0)
    }

    // MARK: - B3: Strict Weak Ordering in ArcaExcalidrawBlockView.sortedElements

    @MainActor
    func testB3_ExcalidrawSortedElementsObeysStrictWeakOrdering() {
        // Exact 3-element cycle from B3 plus 22 mixed elements.
        var entries: [ArcaMapEntryView] = [
            ArcaMapEntryView(key: "c", value: .map([("type", .text("rectangle")), ("index", .text("a0"))])),
            ArcaMapEntryView(key: "b", value: .map([("type", .text("rectangle"))])),
            ArcaMapEntryView(key: "a", value: .map([("type", .text("rectangle")), ("index", .text("z9"))])),
        ]
        for i in 0..<22 {
            let key = String(format: "el_%02d", (i * 7) % 22)
            var pairs: [(String, ArcaMarkValue)] = [("type", .text("ellipse"))]
            if i % 3 == 0 {
                pairs.append(("index", .text(String(format: "a%02d", i % 5))))
            } else if i % 3 == 1 {
                pairs.append(("zIndex", .int(Int64(i % 4) - 2)))
            }
            entries.append(ArcaMapEntryView(key: key, value: .map(pairs)))
        }

        let block = ArcaBlockNodeSnapshot(
            id: ArcaId(repeating: 0x6B),
            typeId: "core.excalidraw",
            fields: ["elements": .map(entries)]
        )
        let sorted = ArcaExcalidrawBlockView.sortedElements(from: block)
        XCTAssertEqual(sorted.count, entries.count)

        // Verify strict weak ordering axioms over every triple: irreflexivity, asymmetry, transitivity.
        for i in 0..<sorted.count {
            XCTAssertFalse(
                ArcaExcalidrawBlockView.compareElements(sorted[i], sorted[i]),
                "B3: Comparator must be irreflexive"
            )
            for j in (i + 1)..<sorted.count {
                let ltIJ = ArcaExcalidrawBlockView.compareElements(sorted[i], sorted[j])
                let ltJI = ArcaExcalidrawBlockView.compareElements(sorted[j], sorted[i])
                XCTAssertTrue(ltIJ, "B3: Sorted elements must satisfy sorted[\(i)] < sorted[\(j)]")
                XCTAssertFalse(ltJI, "B3: Comparator must be asymmetric")
            }
        }
        // Check exact 3-element relative order: index "a0" ("c") < index "z9" ("a") < nil index ("b").
        let posC = try? XCTUnwrap(sorted.firstIndex(where: { $0.key == "c" }))
        let posA = try? XCTUnwrap(sorted.firstIndex(where: { $0.key == "a" }))
        let posB = try? XCTUnwrap(sorted.firstIndex(where: { $0.key == "b" }))
        if let posC, let posA, let posB {
            XCTAssertLessThan(posC, posA)
            XCTAssertLessThan(posA, posB)
        } else {
            XCTFail("Missing cycle test elements")
        }
    }

    // MARK: - B4: Int64.min Overflow & Signed Bars in ArcaChartViewBlockView

    @MainActor
    func testB4_ChartViewHandlesInt64MinZeroAndNegativeWithoutOverflow() {
        let points: [ArcaChartSeriesPoint] = [
            ArcaChartSeriesPoint(rowId: "r1", label: "min", value: Int64.min),
            ArcaChartSeriesPoint(rowId: "r2", label: "neg", value: -42),
            ArcaChartSeriesPoint(rowId: "r3", label: "zero", value: 0),
            ArcaChartSeriesPoint(rowId: "r4", label: "pos", value: 42),
            ArcaChartSeriesPoint(rowId: "r5", label: "max", value: Int64.max),
        ]
        let metrics = ArcaChartViewBlockView.barMetrics(for: points)
        XCTAssertEqual(metrics.count, 5)
        XCTAssertEqual(metrics[0].fraction, 1.0, accuracy: 0.0001)
        XCTAssertTrue(metrics[0].isNegative)
        XCTAssertFalse(metrics[0].isZero)

        XCTAssertTrue(metrics[1].isNegative)
        XCTAssertFalse(metrics[1].isZero)

        XCTAssertEqual(metrics[2].fraction, 0.0, accuracy: 0.0001)
        XCTAssertFalse(metrics[2].isNegative)
        XCTAssertTrue(metrics[2].isZero)

        XCTAssertFalse(metrics[3].isNegative)
        XCTAssertFalse(metrics[3].isZero)

        XCTAssertFalse(metrics[4].isNegative)
        XCTAssertGreaterThan(metrics[4].fraction, 0.99)

        let dsId = ArcaId(repeating: 0x66)
        let cvId = ArcaId(repeating: 0x67)
        let mock = MockDataSource()

        func cellKey(_ row: String, _ field: String) -> String {
            let encoded = ArcaCborCodec.encodeMarkValue(.array([.text(row), .text(field)]))
            return encoded.map { String(format: "%02x", $0) }.joined()
        }

        mock.blocks[dsId] = ArcaBlockNodeSnapshot(
            id: dsId,
            typeId: "core.dataset",
            fields: [
                "columns": .value(.array([
                    .map([("field_id", .text("label")), ("type", .text("text"))]),
                    .map([("field_id", .text("value")), ("type", .text("int"))]),
                ])),
                "cells": .map([
                    ArcaMapEntryView(key: cellKey("r1", "label"), value: .text("min")),
                    ArcaMapEntryView(key: cellKey("r1", "value"), value: .int(Int64.min)),
                    ArcaMapEntryView(key: cellKey("r2", "label"), value: .text("neg")),
                    ArcaMapEntryView(key: cellKey("r2", "value"), value: .int(-42)),
                    ArcaMapEntryView(key: cellKey("r3", "label"), value: .text("zero")),
                    ArcaMapEntryView(key: cellKey("r3", "value"), value: .int(0)),
                    ArcaMapEntryView(key: cellKey("r4", "label"), value: .text("pos")),
                    ArcaMapEntryView(key: cellKey("r4", "value"), value: .int(42)),
                    ArcaMapEntryView(key: cellKey("r5", "label"), value: .text("max")),
                    ArcaMapEntryView(key: cellKey("r5", "value"), value: .int(Int64.max)),
                ]),
            ]
        )
        mock.blocks[cvId] = ArcaBlockNodeSnapshot(
            id: cvId,
            typeId: "core.chart-view",
            fields: [
                "source": .reference(ArcaComponentReference(targetScope: .zero, targetComponent: dsId)),
                "label_field": .value(.text("label")),
                "value_field": .value(.text("value")),
            ]
        )
        mock.rootChildren = [cvId]

        let view = ArcaDocumentView(dataSource: mock, isEditable: false)
        let size = Self.hostAndLayout(view, width: 520, height: 420)
        XCTAssertGreaterThan(size.width, 0)
        XCTAssertGreaterThan(size.height, 0)
    }

    // MARK: - M1: Observer Cleanup, UndoManager Persistence, IME Cancel, Font Update

    @MainActor
    func testM1_EditorLifecycleObserversUndoManagerIMEAndFontUpdate() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x68),
            scopeId: ArcaId(repeating: 0x69),
            actorId: ArcaId(repeating: 0x6A)
        )
        defer { Task { try? await doc.close() } }

        let paraDef = try await doc.engine.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        let c1 = try await doc.transactHostStep(.createComponent(definition: paraDef, initialFields: [], references: []))
        let t1 = try XCTUnwrap(c1.created.first(where: { $0.kind == .text })?.id)
        let c2 = try await doc.transactHostStep(.createComponent(definition: paraDef, initialFields: [], references: []))
        let t2 = try XCTUnwrap(c2.created.first(where: { $0.kind == .text })?.id)

        _ = try await doc.insertText(textId: t1, scalarIndex: 0, text: "First block")
        try await doc.closeUndoGroup()
        _ = try await doc.insertText(textId: t2, scalarIndex: 0, text: "Second block")
        try await doc.closeUndoGroup()

        #if canImport(AppKit)
        // (0) dismantleNSView synchronously detaches and drops doc.patchObserverCount back to 0.
        let scroll = ArcaPassThroughScrollView()
        let dismantleTV = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 200, height: 40))
        scroll.documentView = dismantleTV
        dismantleTV.attach(to: doc, textId: t1)
        XCTAssertEqual(doc.patchObserverCount, 1)
        ArcaNativeTextEditor.dismantleNSView(scroll, coordinator: ())
        XCTAssertEqual(doc.patchObserverCount, 0, "M1: dismantleNSView must detach and remove patchObserver")

        let ed1 = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 320, height: 80))
        let ed2 = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 320, height: 80))
        ed1.attach(to: doc, textId: t1)
        ed2.attach(to: doc, textId: t2)

        // (1) Detach first editor (LazyVStack scroll-off): second editor retains working document UndoManager!
        ed1.detach()
        ed2.undoManager?.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.visibleText(for: t2), "", "M1: Second editor must retain working document UndoManager after first editor detaches")

        // (2) Stale IME composition on textId reuse:
        try await doc.beginOrUpdateIMEComposition(
            textId: t2,
            markedText: "にほ",
            replacementScalarRange: ArcaScalarRange(start: 0, end: 0),
            selectedRangeWithinMarkedUtf16: ArcaUtf16Range(start: 2, len: 0)
        )
        XCTAssertTrue(doc.imeState(for: t2).isComposing)
        ed2.attach(to: doc, textId: t1)
        XCTAssertFalse(doc.imeState(for: t2).isComposing, "M1: detach/reuse must cancel active IME composition on oldTextId")

        // (3) Font change on same document + textId refreshes NSTextStorage attributes:
        let largeFont = NSFont.systemFont(ofSize: 28, weight: .bold)
        ed2.editorFont = largeFont
        ed2.attach(to: doc, textId: t1)
        let storageFont = ed2.textStorage?.attribute(.font, at: 0, effectiveRange: nil) as? NSFont
        XCTAssertEqual(storageFont?.pointSize ?? 0, 28, accuracy: 0.5, "M1: Changing editorFont on attached view must refresh NSTextStorage font")

        ed2.detach()
        XCTAssertEqual(doc.patchObserverCount, 0)
        #elseif canImport(UIKit)
        let dismantleTV = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 200, height: 40))
        dismantleTV.attach(to: doc, textId: t1)
        XCTAssertEqual(doc.patchObserverCount, 1)
        ArcaNativeTextEditor.dismantleUIView(dismantleTV, coordinator: ())
        XCTAssertEqual(doc.patchObserverCount, 0, "M1: dismantleUIView must detach and remove patchObserver")

        let ed1 = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 320, height: 80))
        let ed2 = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 320, height: 80))
        ed1.attach(to: doc, textId: t1)
        ed2.attach(to: doc, textId: t2)

        ed1.detach()
        ed2.undoManager?.undo()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(doc.visibleText(for: t2), "", "M1: Second UIKit editor must retain working document UndoManager after first editor detaches")

        try await doc.beginOrUpdateIMEComposition(
            textId: t2,
            markedText: "にほ",
            replacementScalarRange: ArcaScalarRange(start: 0, end: 0),
            selectedRangeWithinMarkedUtf16: ArcaUtf16Range(start: 2, len: 0)
        )
        XCTAssertTrue(doc.imeState(for: t2).isComposing)
        ed2.attach(to: doc, textId: t1)
        XCTAssertFalse(doc.imeState(for: t2).isComposing, "M1: detach/reuse must cancel active IME composition on oldTextId")

        let largeFont = UIFont.systemFont(ofSize: 28, weight: .bold)
        ed2.editorFont = largeFont
        ed2.attach(to: doc, textId: t1)
        let storageFont = ed2.textStorage.attribute(.font, at: 0, effectiveRange: nil) as? UIFont
        XCTAssertEqual(storageFont?.pointSize ?? 0, 28, accuracy: 0.5, "M1: Changing editorFont on attached UIKit view must refresh NSTextStorage font")

        ed2.detach()
        XCTAssertEqual(doc.patchObserverCount, 0)
        #endif
    }

    // MARK: - M2: URL Scheme Allowlist on Media Blocks

    @MainActor
    func testM2_MediaBlocksRestrictRemoteURLsToHttpHttpsAndFallbackToBlobURL() {
        XCTAssertNil(ArcaResolvedMediaInfo.validatedRemoteMediaURL(from: "file:///etc/passwd"))
        XCTAssertNil(ArcaResolvedMediaInfo.validatedRemoteMediaURL(from: "javascript:alert(1)"))
        XCTAssertNil(ArcaResolvedMediaInfo.validatedRemoteMediaURL(from: "data:text/html,<script>alert(1)</script>"))
        XCTAssertNil(ArcaResolvedMediaInfo.validatedRemoteMediaURL(from: "relative/image.png"))
        XCTAssertNil(ArcaResolvedMediaInfo.validatedRemoteMediaURL(from: "https://"))
        XCTAssertEqual(
            ArcaResolvedMediaInfo.validatedRemoteMediaURL(from: "https://cdn.example.com/photo.png")?.absoluteString,
            "https://cdn.example.com/photo.png"
        )
        XCTAssertEqual(
            ArcaResolvedMediaInfo.validatedRemoteMediaURL(from: "http://example.com/clip.mp4")?.absoluteString,
            "http://example.com/clip.mp4"
        )

        let mock = MockDataSource()
        let imgId = ArcaId(repeating: 0x6C)
        let blobUrl = URL(string: "https://blobs.example.com/sha/abcdef")!
        let badBlock = ArcaBlockNodeSnapshot(
            id: imgId,
            typeId: "core.image",
            fields: [
                "url": .value(.text("file:///etc/passwd")),
                "source_url": .value(.text("javascript:alert(1)")),
                "blob": .value(.map([
                    ("sha256", .bytes(Data([0xAB, 0xCD, 0xEF]))),
                    ("media_type", .text("image/png")),
                    ("external_url", .text("relative/bad.png")),
                ])),
            ]
        )
        let context = ArcaBlockRenderContext(
            blockId: imgId,
            block: badBlock,
            dataSource: mock,
            registry: .standard,
            derived: .empty,
            localState: ArcaBlockLocalState(),
            actions: ArcaBlockActions(resolveBlobURL: { _, _ in blobUrl }),
            isEditable: false
        )
        let resolved = ArcaResolvedMediaInfo.resolve(from: context)
        XCTAssertEqual(resolved.url, blobUrl, "M2: Rejected schemes must fall back cleanly to host-supplied resolveBlobURL")
    }

    // MARK: - M3: Clamp Overlapping Concurrent Spans in ArcaDocumentTableLayout

    func testM3_DocumentTableLayoutClampsOverlappingConcurrentSpans() {
        let tableId = ArcaId(repeating: 0x70)
        let col0 = ArcaId(repeating: 0x71)
        let col1 = ArcaId(repeating: 0x72)
        let row0 = ArcaId(repeating: 0x73)
        let row1 = ArcaId(repeating: 0x74)

        let blocks: [ArcaId: ArcaBlockNodeSnapshot] = [
            tableId: ArcaBlockNodeSnapshot(
                id: tableId,
                typeId: "core.table",
                slots: ["columns": [col0, col1], "rows": [row0, row1]]
            ),
            col0: ArcaBlockNodeSnapshot(id: col0, typeId: "core.table-column"),
            col1: ArcaBlockNodeSnapshot(id: col1, typeId: "core.table-column"),
            row0: ArcaBlockNodeSnapshot(
                id: row0,
                typeId: "core.table-row",
                fields: [
                    "cell_attributes": .map([
                        ArcaMapEntryView(key: col1.hex, value: .map([("row_span", .int(2))])),
                    ]),
                ]
            ),
            row1: ArcaBlockNodeSnapshot(
                id: row1,
                typeId: "core.table-row",
                fields: [
                    "cell_attributes": .map([
                        ArcaMapEntryView(key: col0.hex, value: .map([("col_span", .int(2))])),
                    ]),
                ]
            ),
        ]

        let layout = ArcaDocumentTableLayout.build(
            tableId: tableId,
            blockLookup: { blocks[$0] },
            slotChildrenLookup: { parent, slot in blocks[parent]?.children(inSlot: slot) ?? [] }
        )

        var occupied: Set<ArcaDocumentTableLayout.GridPosition> = []
        for row in layout.rows {
            for cell in row.cells {
                for r in cell.rowIndex..<(cell.rowIndex + cell.rowSpan) {
                    for c in cell.colIndex..<(cell.colIndex + cell.colSpan) {
                        let pos = ArcaDocumentTableLayout.GridPosition(row: r, col: c)
                        XCTAssertFalse(
                            occupied.contains(pos),
                            "M3: Cell at (\(cell.rowIndex),\(cell.colIndex)) span (\(cell.rowSpan)x\(cell.colSpan)) overlaps (\(r),\(c))"
                        )
                        occupied.insert(pos)
                    }
                }
            }
        }
        XCTAssertEqual(occupied.count, 4)
    }

    // MARK: - M4: Duplicate Dataset Column field_id (Zero Crash)

    func testM4_ChartProjectionHandlesDuplicateColumnFieldIdsWithoutCrash() {
        let dsId = ArcaId(repeating: 0x75)
        let cvId = ArcaId(repeating: 0x76)

        let dataset = ArcaBlockNodeSnapshot(
            id: dsId,
            typeId: "core.dataset",
            fields: [
                "columns": .value(.array([
                    .map([("field_id", .text("metric")), ("type", .text("text"))]),
                    .map([("field_id", .text("metric")), ("type", .text("int"))]),
                    .map([("field_id", .text("name")), ("type", .text("text"))]),
                ])),
            ]
        )
        let chartView = ArcaBlockNodeSnapshot(
            id: cvId,
            typeId: "core.chart-view",
            fields: [
                "source": .reference(ArcaComponentReference(targetScope: .zero, targetComponent: dsId)),
                "label_field": .value(.text("name")),
                "value_field": .value(.text("metric")),
            ]
        )
        let blocks: [ArcaId: ArcaBlockNodeSnapshot] = [dsId: dataset, cvId: chartView]
        let projection = ArcaDatasetProjectionDeriver.chartProjection(viewId: cvId, blockLookup: { blocks[$0] })
        XCTAssertNotNil(projection)
    }

    // MARK: - M5: Real Embedded Editor Wrapped Sizing & macOS Scroll Wheel Forwarding

    @MainActor
    func testM5_EmbeddedEditorMeasuresActualWrappedHeightAndForwardsScrollWheel() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x79),
            scopeId: ArcaId(repeating: 0x7A),
            actorId: ArcaId(repeating: 0x7B)
        )
        defer { Task { try? await doc.close() } }

        let longText = Array(repeating: "Collaborative wrapped text line measurement.", count: 8).joined(separator: " ")
        _ = try await doc.insertText(textId: doc.primaryTextId, scalarIndex: 0, text: longText)

        #if canImport(AppKit)
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        textStorage.addLayoutManager(layoutManager)
        let textContainer = NSTextContainer(containerSize: NSSize(width: 400, height: CGFloat.greatestFiniteMagnitude))
        textContainer.widthTracksTextView = true
        layoutManager.addTextContainer(textContainer)

        let tv = ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 400, height: 40), textContainer: textContainer)
        tv.textContainerInset = NSSize(width: 4, height: 4)
        tv.isEmbeddedMode = true
        tv.attach(to: doc)

        let narrowHeight = tv.measureEmbeddedLayoutHeight(forWidth: 140)
        let wideHeight = tv.measureEmbeddedLayoutHeight(forWidth: 640)
        XCTAssertGreaterThan(narrowHeight, wideHeight, "M5: Narrow column width must wrap to strictly taller layout height than wide width")

        let bodyHeight = tv.measureEmbeddedLayoutHeight(forWidth: 260)
        tv.editorFont = NSFont.systemFont(ofSize: 28, weight: .bold)
        let headingHeight = tv.measureEmbeddedLayoutHeight(forWidth: 260)
        XCTAssertGreaterThan(headingHeight, bodyHeight, "M5: Larger heading font must measure strictly taller layout height")
        tv.detach()

        // Verify ArcaPassThroughScrollView forwards scrollWheel to nextResponder when embedded.
        final class SpyResponder: NSResponder {
            var scrollWheelCallCount = 0
            override func scrollWheel(with event: NSEvent) {
                scrollWheelCallCount += 1
            }
        }
        let spy = SpyResponder()
        let passThrough = ArcaPassThroughScrollView()
        passThrough.forwardsScrollWheel = true
        passThrough.nextResponder = spy
        if let cgEvent = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: -10, wheel2: 0, wheel3: 0),
           let nsEvent = NSEvent(cgEvent: cgEvent) {
            passThrough.scrollWheel(with: nsEvent)
            XCTAssertEqual(spy.scrollWheelCallCount, 1, "M5: Embedded ArcaPassThroughScrollView must forward scrollWheel events to nextResponder")
        }
        #elseif canImport(UIKit)
        let tv = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 400, height: 40))
        tv.isScrollEnabled = false
        tv.isEmbeddedMode = true
        tv.attach(to: doc)

        let narrowHeight = tv.measureEmbeddedLayoutHeight(forWidth: 140)
        let wideHeight = tv.measureEmbeddedLayoutHeight(forWidth: 640)
        XCTAssertGreaterThan(narrowHeight, wideHeight, "M5: Narrow UIKit width must wrap to strictly taller layout height than wide width")
        tv.detach()
        #endif
    }

    // MARK: - M6: Read-Only Task Checkbox Does Not Mutate CRDT

    @MainActor
    func testM6_ReadOnlyTaskCheckboxDoesNotMutateCRDT() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x7C),
            scopeId: ArcaId(repeating: 0x7D),
            actorId: ArcaId(repeating: 0x7E)
        )
        defer { Task { try? await doc.close() } }

        let paraDef = try await doc.engine.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        let created = try await doc.transactHostStep(
            .createComponent(
                definition: paraDef,
                initialFields: [("list_type", .text("task")), ("checked", .bool(false))],
                references: []
            )
        )
        let taskId = try XCTUnwrap(created.created.first(where: { $0.kind == .component })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: taskId, target: .scopeRoot, before: .start, after: .end)
        )
        _ = doc.drainOutboundChanges()
        let hashBefore = doc.stateHash

        // Read-only toggle must be a strict no-op.
        try await ArcaBlockInteractiveActions.toggleTaskCheckbox(
            componentId: taskId,
            currentChecked: false,
            isEditable: false,
            in: doc
        )
        XCTAssertEqual(doc.blockSnapshot(id: taskId)?.boolField("checked"), false)
        XCTAssertEqual(doc.stateHash, hashBefore)
        XCTAssertEqual(doc.pendingOutboundChangeCount, 0)

        // Editable toggle commits CRDT mutation cleanly.
        try await ArcaBlockInteractiveActions.toggleTaskCheckbox(
            componentId: taskId,
            currentChecked: false,
            isEditable: true,
            in: doc
        )
        XCTAssertEqual(doc.blockSnapshot(id: taskId)?.boolField("checked"), true)
        XCTAssertNotEqual(doc.stateHash, hashBefore)
    }

    // MARK: - M7: Finite/Overflow-Safe Geometry in Columns & Excalidraw

    @MainActor
    func testM7_ProportionalColumnsAndExcalidrawGeometryStayFiniteAndContainNegativeLines() {
        let mock = MockDataSource()
        let c1 = ArcaId(repeating: 0x77)
        let c2 = ArcaId(repeating: 0x78)
        mock.blocks[c1] = ArcaBlockNodeSnapshot(id: c1, typeId: "core.column", fields: ["width": .value(.text("1e308"))])
        mock.blocks[c2] = ArcaBlockNodeSnapshot(id: c2, typeId: "core.column", fields: ["width": .value(.text("1e308"))])

        let weights = ArcaColumnGroupBlockView.normalizedWeights(columnIds: [c1, c2], dataSource: mock)
        XCTAssertEqual(weights.count, 2)
        for w in weights {
            XCTAssertTrue(w.isFinite)
            XCTAssertGreaterThan(w, 0)
        }
        XCTAssertEqual(weights[0] + weights[1], 1.0, accuracy: 0.0001)

        // Direct ArcaProportionalColumnsLayout normalization with NaN, negative, infinity, and 1e308.
        let layoutWeights = ArcaProportionalColumnsLayout.normalizedLayoutWeights([.nan, -10, 1e308, 1e308], count: 4)
        XCTAssertEqual(layoutWeights.count, 4)
        XCTAssertTrue(layoutWeights.allSatisfy { $0.isFinite && $0 > 0 })
        XCTAssertEqual(layoutWeights.reduce(0, +), 1.0, accuracy: 0.0001)

        // Excalidraw extreme coordinates (±1e308) and negative line/arrow dimensions without points.
        let canvasBlock = ArcaBlockNodeSnapshot(
            id: ArcaId(repeating: 0x7F),
            typeId: "core.excalidraw",
            fields: [
                "elements": .map([
                    ArcaMapEntryView(key: "neg_arrow", value: .map([
                        ("type", .text("arrow")),
                        ("x", .int(200)),
                        ("y", .int(150)),
                        ("width", .int(-120)),
                        ("height", .int(-80)),
                    ])),
                    ArcaMapEntryView(key: "huge_left", value: .map([
                        ("type", .text("rectangle")),
                        ("x", .text("-1e308")),
                        ("y", .text("-1e308")),
                        ("width", .int(50)),
                        ("height", .int(50)),
                    ])),
                    ArcaMapEntryView(key: "huge_right", value: .map([
                        ("type", .text("rectangle")),
                        ("x", .text("1e308")),
                        ("y", .text("1e308")),
                        ("width", .int(50)),
                        ("height", .int(50)),
                    ])),
                ]),
            ]
        )
        let elements = ArcaExcalidrawBlockView.sortedElements(from: canvasBlock)
        let transform = ArcaExcalidrawBlockView.computeViewportTransform(
            elements: elements,
            size: CGSize(width: 480, height: 240)
        )
        XCTAssertTrue(transform.isFinite, "M7: Excalidraw viewport transform must be strictly finite on ±1e308 coordinates")

        if let arrow = elements.first(where: { $0.key == "neg_arrow" }) {
            let rect = arrow.boundingRect
            XCTAssertEqual(rect.minX, 80, accuracy: 0.01, "M7: Negative arrow width must extend boundingRect to x + width")
            XCTAssertEqual(rect.maxX, 200, accuracy: 0.01)
            XCTAssertEqual(rect.minY, 70, accuracy: 0.01, "M7: Negative arrow height must extend boundingRect to y + height")
            XCTAssertEqual(rect.maxY, 150, accuracy: 0.01)
        } else {
            XCTFail("Expected neg_arrow element")
        }
    }

    // MARK: - m2, m3, m4: RichText Edge Cases, Thin Placeholder Gate, Callout SF Symbol Check

    @MainActor
    func testMinors_M2RichTextEdgeCases_M3ThinPlaceholderGate_M4CalloutSymbolCheck() {
        // m2: UInt64.max inline index skipped cleanly without trap
        let badInline = ArcaInlineView(
            index: UInt64.max,
            kind: ArcaInlineKind.date.rawValue,
            value: .map([("iso", .text("2026-11-30"))])
        )
        let segments = ArcaRichTextSegments.segment(visibleText: "Hello", marks: [], inlines: [badInline])
        XCTAssertEqual(segments.count, 1)

        // m2: ArcaInlineFlowLayout with zero width proposal does not trap or return NaN
        let zeroWidthFlow = ArcaRichTextView(
            visibleText: "Hi \u{FFFC} there",
            inlines: [ArcaInlineView(index: 3, kind: ArcaInlineKind.date.rawValue, value: .map([("iso", .text("2026-11-30"))]))],
            textAlignment: .center
        )
        let zeroSize = Self.hostAndLayout(zeroWidthFlow, width: 0, height: 100)
        XCTAssertTrue(zeroSize.width.isFinite)
        XCTAssertTrue(zeroSize.height.isFinite)

        // m3: canEditInline is false when backed by thin/non-observable data source even if isEditable == true
        let thinStore = ArcaThinDocumentStore(documentId: ArcaId(repeating: 0x81), scopeId: ArcaId(repeating: 0x82))
        let thinCtx = ArcaBlockRenderContext(
            blockId: ArcaId(repeating: 0x83),
            block: ArcaBlockNodeSnapshot(id: ArcaId(repeating: 0x83), typeId: "core.paragraph"),
            dataSource: thinStore,
            registry: .standard,
            derived: .empty,
            localState: ArcaBlockLocalState(),
            isEditable: true
        )
        XCTAssertFalse(thinCtx.canEditInline, "m3: Thin store must never enable inline-editable placeholders")

        // m4: Callout icon SF Symbol existence verification
        XCTAssertFalse(ArcaCalloutBlockView.isValidSystemSymbol("v1.0"), "m4: Non-symbol string with dot must not be treated as SF Symbol")
        XCTAssertFalse(ArcaCalloutBlockView.isValidSystemSymbol("🔥"))
        XCTAssertTrue(ArcaCalloutBlockView.isValidSystemSymbol("exclamationmark.triangle"))
    }

    // MARK: - Wave D (Items 3b, 14, 17): Media URL Policy, asset_ref, alt a11y, %/px Width & core.toc Color

    @MainActor
    func testWaveD_MediaURLPolicyAssetRefAltPercentPxWidthAndTocColor() {
        let mock = MockDataSource()
        let blobSha = Data([0xAB, 0xCD, 0xEF, 0x01, 0x23, 0x45])
        let externalURL = "https://cdn.external.example/leak.png"
        let sourceURL = "https://source.external.example/leak-src.png"
        let blobExternalURL = "https://blob-ext.external.example/leak-blob.png"
        let resolvedAssetURL = URL(string: "https://assets.irrumpe.internal/media/asset-42.png")!
        let resolvedBlobURL = URL(string: "https://blobs.irrumpe.internal/sha/abcdef")!

        // Raw string values match React ArcaMediaUrlPolicy exactly.
        XCTAssertEqual(ArcaMediaURLPolicy.allowExternal.rawValue, "allow-external")
        XCTAssertEqual(ArcaMediaURLPolicy.resolvedOnly.rawValue, "resolved-only")
        XCTAssertEqual(ArcaMediaURLPolicy.assetRefOnly.rawValue, "asset-ref-only")
        XCTAssertEqual(ArcaBlockActions.none.effectiveMediaUrlPolicy, .allowExternal)

        // 1. All 5 official media types enforce ArcaMediaURLPolicy identically!
        let mediaTypes = ["core.image", "core.video", "core.audio", "core.file", "core.media-embed"]
        for (idx, typeId) in mediaTypes.enumerated() {
            let blockId = ArcaId(repeating: UInt8(0x90 + idx))
            let externalOnlyBlock = ArcaBlockNodeSnapshot(
                id: blockId,
                typeId: typeId,
                fields: [
                    "url": .value(.text(externalURL)),
                    "source_url": .value(.text(sourceURL)),
                    "blob": .value(.map([
                        ("sha256", .bytes(blobSha)),
                        ("media_type", .text("image/png")),
                        ("external_url", .text(blobExternalURL)),
                    ])),
                ]
            )

            // Under .assetRefOnly without asset_ref: ZERO external URL or blob URL leaks!
            let assetOnlyCtx = ArcaBlockRenderContext(
                blockId: blockId,
                block: externalOnlyBlock,
                dataSource: mock,
                registry: .standard,
                derived: .empty,
                localState: ArcaBlockLocalState(),
                actions: ArcaBlockActions(
                    resolveBlobURL: { _, _ in resolvedBlobURL },
                    resolveAssetURL: { _, _ in resolvedAssetURL },
                    mediaUrlPolicy: .assetRefOnly
                ),
                isEditable: false
            )
            let assetOnlyInfo = ArcaResolvedMediaInfo.resolve(from: assetOnlyCtx)
            XCTAssertNil(assetOnlyInfo.url, "\(typeId): .assetRefOnly must block url/source_url/blob.external_url/resolveBlobURL")
            XCTAssertNil(assetOnlyInfo.displayURLString, "\(typeId): .assetRefOnly without asset_ref must leak no external/blob displayURLString")

            // Under .resolvedOnly without asset_ref: external URLs blocked, resolveBlobURL permitted!
            let resolvedOnlyCtx = ArcaBlockRenderContext(
                blockId: blockId,
                block: externalOnlyBlock,
                dataSource: mock,
                registry: .standard,
                derived: .empty,
                localState: ArcaBlockLocalState(),
                actions: ArcaBlockActions(
                    resolveBlobURL: { _, _ in resolvedBlobURL },
                    mediaUrlPolicy: .resolvedOnly
                ),
                isEditable: false
            )
            let resolvedOnlyInfo = ArcaResolvedMediaInfo.resolve(from: resolvedOnlyCtx)
            XCTAssertEqual(resolvedOnlyInfo.url, resolvedBlobURL, "\(typeId): .resolvedOnly must skip external URLs and use resolveBlobURL")

            // Under .allowExternal: direct url takes precedence over resolveBlobURL when asset_ref is absent.
            let allowExtCtx = ArcaBlockRenderContext(
                blockId: blockId,
                block: externalOnlyBlock,
                dataSource: mock,
                registry: .standard,
                derived: .empty,
                localState: ArcaBlockLocalState(),
                actions: ArcaBlockActions(
                    resolveBlobURL: { _, _ in resolvedBlobURL },
                    mediaUrlPolicy: .allowExternal
                ),
                isEditable: false
            )
            let allowExtInfo = ArcaResolvedMediaInfo.resolve(from: allowExtCtx)
            XCTAssertEqual(allowExtInfo.url?.absoluteString, externalURL, "\(typeId): .allowExternal permits validated http/https url")
        }

        // 2. asset_ref resolution: passes ArcaAssetResolutionContext, validates strict http/https,
        // and falls back to "asset:<assetRef>" display label without leaking external URLs under .assetRefOnly!
        let assetBlockId = ArcaId(repeating: 0xA1)
        let assetBlock = ArcaBlockNodeSnapshot(
            id: assetBlockId,
            typeId: "core.image",
            fields: [
                "asset_ref": .value(.text("asset-42")),
                "url": .value(.text(externalURL)),
                "alt": .value(.text("Diagram of ArcaNine")),
                "blob": .value(.map([
                    ("sha256", .bytes(blobSha)),
                    ("media_type", .text("image/png")),
                ])),
            ]
        )
        var capturedRef: String?
        var capturedCtx: ArcaAssetResolutionContext?
        let assetResolvedCtx = ArcaBlockRenderContext(
            blockId: assetBlockId,
            block: assetBlock,
            dataSource: mock,
            registry: .standard,
            derived: .empty,
            localState: ArcaBlockLocalState(),
            actions: ArcaBlockActions(
                resolveAssetURL: { ref, ctx in
                    capturedRef = ref
                    capturedCtx = ctx
                    return resolvedAssetURL
                },
                mediaUrlPolicy: .assetRefOnly
            ),
            isEditable: false
        )
        let assetInfo = ArcaResolvedMediaInfo.resolve(from: assetResolvedCtx)
        XCTAssertEqual(capturedRef, "asset-42")
        XCTAssertEqual(
            capturedCtx,
            ArcaAssetResolutionContext(blockId: assetBlockId, typeId: "core.image", fieldName: "asset_ref", mediaType: "image/png")
        )
        XCTAssertEqual(assetInfo.url, resolvedAssetURL)
        XCTAssertEqual(assetInfo.displayURLString, resolvedAssetURL.absoluteString)
        XCTAssertEqual(assetInfo.assetRef, "asset-42")
        XCTAssertEqual(assetInfo.alt, "Diagram of ArcaNine")
        XCTAssertFalse(assetInfo.isDecorativeAlt)

        // Unsafe URL returned by resolveAssetURL (javascript:/file:) MUST be rejected!
        let unsafeResolverCtx = ArcaBlockRenderContext(
            blockId: assetBlockId,
            block: assetBlock,
            dataSource: mock,
            registry: .standard,
            derived: .empty,
            localState: ArcaBlockLocalState(),
            actions: ArcaBlockActions(
                resolveAssetURL: { _, _ in URL(string: "javascript:alert(1)") },
                mediaUrlPolicy: .assetRefOnly
            ),
            isEditable: false
        )
        let unsafeInfo = ArcaResolvedMediaInfo.resolve(from: unsafeResolverCtx)
        XCTAssertNil(unsafeInfo.url, "resolveAssetURL returning non-http/https must be rejected")
        XCTAssertEqual(unsafeInfo.displayURLString, "asset:asset-42", "Unresolved asset_ref must display asset:<ref> and never leak external url")

        // 3. alt accessibility distinction: decorative "" vs non-empty vs unset nil.
        let decorativeBlock = ArcaBlockNodeSnapshot(
            id: ArcaId(repeating: 0xA2),
            typeId: "core.image",
            fields: ["alt": .value(.text(""))]
        )
        let decorativeInfo = ArcaResolvedMediaInfo.resolve(
            from: ArcaBlockRenderContext(
                blockId: decorativeBlock.id,
                block: decorativeBlock,
                dataSource: mock,
                registry: .standard,
                derived: .empty,
                localState: ArcaBlockLocalState()
            )
        )
        XCTAssertEqual(decorativeInfo.alt, "")
        XCTAssertTrue(decorativeInfo.isDecorativeAlt)

        let unsetAltBlock = ArcaBlockNodeSnapshot(id: ArcaId(repeating: 0xA3), typeId: "core.image")
        let unsetAltInfo = ArcaResolvedMediaInfo.resolve(
            from: ArcaBlockRenderContext(
                blockId: unsetAltBlock.id,
                block: unsetAltBlock,
                dataSource: mock,
                registry: .standard,
                derived: .empty,
                localState: ArcaBlockLocalState()
            )
        )
        XCTAssertNil(unsetAltInfo.alt)
        XCTAssertFalse(unsetAltInfo.isDecorativeAlt)

        // 4. Width parsing: decimal_percent (10%..100%) vs positive_decimal px (80..960), audio ignored.
        func widthFor(_ typeId: String, _ raw: String) -> ArcaMediaWidth? {
            let blk = ArcaBlockNodeSnapshot(
                id: ArcaId(repeating: 0xA4),
                typeId: typeId,
                fields: ["width": .value(.text(raw))]
            )
            return ArcaResolvedMediaInfo.parseMediaWidth(from: blk)
        }
        XCTAssertEqual(widthFor("core.image", "50%"), .percent(50))
        XCTAssertEqual(widthFor("core.image", "33.5%"), .percent(33.5))
        XCTAssertEqual(widthFor("core.image", "2%"), .percent(10))
        XCTAssertEqual(widthFor("core.image", "150%"), .percent(100))
        XCTAssertNil(widthFor("core.image", "0%"))
        XCTAssertNil(widthFor("core.image", "-25%"))
        XCTAssertNil(widthFor("core.image", "abc%"))
        XCTAssertEqual(widthFor("core.image", "320"), .pixels(320))
        XCTAssertEqual(widthFor("core.image", "40"), .pixels(80))
        XCTAssertEqual(widthFor("core.image", "1500"), .pixels(960))
        XCTAssertNil(widthFor("core.audio", "50%"))
        XCTAssertNil(widthFor("core.audio", "320"))

        // Verify proportional % width layout renders non-zero height without collapsing!
        let pctImageBlock = ArcaBlockNodeSnapshot(
            id: ArcaId(repeating: 0xA5),
            typeId: "core.image",
            fields: [
                "asset_ref": .value(.text("hero-banner")),
                "width": .value(.text("50%")),
                "alt": .value(.text("Hero banner")),
                "align": .value(.text("center")),
            ]
        )
        let pctCtx = ArcaBlockRenderContext(
            blockId: pctImageBlock.id,
            block: pctImageBlock,
            dataSource: mock,
            registry: .standard,
            derived: .empty,
            localState: ArcaBlockLocalState(),
            actions: ArcaBlockActions(mediaUrlPolicy: .assetRefOnly)
        )
        let pctSize = Self.hostAndLayout(ArcaImageBlockView(context: pctCtx), width: 640, height: 400)
        XCTAssertGreaterThan(pctSize.width, 0)
        XCTAssertGreaterThan(pctSize.height, 0, "Proportional % width media frame must never collapse height")

        // 5. core.toc@1 optional color field (Item 17).
        let validToc = ArcaBlockNodeSnapshot(
            id: ArcaId(repeating: 0xA6),
            typeId: "core.toc",
            fields: ["color": .value(.text("#2563eb"))]
        )
        XCTAssertNotNil(ArcaTocBlockView.resolvedAccentColor(for: validToc))
        let invalidToc = ArcaBlockNodeSnapshot(
            id: ArcaId(repeating: 0xA7),
            typeId: "core.toc",
            fields: ["color": .value(.text("javascript:alert(1)"))]
        )
        XCTAssertNil(ArcaTocBlockView.resolvedAccentColor(for: invalidToc))
        let unsetToc = ArcaBlockNodeSnapshot(id: ArcaId(repeating: 0xA8), typeId: "core.toc")
        XCTAssertNil(ArcaTocBlockView.resolvedAccentColor(for: unsetToc))

        let tocCtx = ArcaBlockRenderContext(
            blockId: validToc.id,
            block: validToc,
            dataSource: mock,
            registry: .standard,
            derived: .empty,
            localState: ArcaBlockLocalState()
        )
        let tocSize = Self.hostAndLayout(ArcaTocBlockView(context: tocCtx), width: 480, height: 300)
        XCTAssertGreaterThan(tocSize.width, 0)
        XCTAssertGreaterThan(tocSize.height, 0)
    }

    // MARK: - Wave D Fix Red-First Regression (Major #4)

    @MainActor
    func testWaveDFix_Major4_ProportionalWidthLayoutHandlesNonFiniteAndZeroProposals() {
        final class ProbeRecorder: @unchecked Sendable {
            var infinitySize: CGSize?
            var zeroSize: CGSize?
            var unspecifiedSize: CGSize?
            var nanSize: CGSize?
            var finiteSize: CGSize?
            var zeroWidthChildOrigin: CGPoint?
            var zeroWidthChildWidth: CGFloat?
        }

        struct ChildPlacementSpyLayout: Layout {
            let onPlace: @Sendable (CGRect) -> Void
            func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
                CGSize(
                    width: (proposal.width?.isFinite == true && (proposal.width ?? 0) >= 0) ? (proposal.width ?? 120) : 120,
                    height: 80
                )
            }
            func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
                onPlace(bounds)
            }
        }

        struct ProposalProbeLayout: Layout {
            let recorder: ProbeRecorder
            func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
                guard let child = subviews.first else { return .zero }
                recorder.infinitySize = child.sizeThatFits(.infinity)
                recorder.zeroSize = child.sizeThatFits(.zero)
                recorder.unspecifiedSize = child.sizeThatFits(.unspecified)
                recorder.nanSize = child.sizeThatFits(ProposedViewSize(width: .nan, height: .nan))
                recorder.finiteSize = child.sizeThatFits(ProposedViewSize(width: 400, height: nil))
                return CGSize(width: 400, height: 100)
            }
            func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
                guard let child = subviews.first else { return }
                // Place at exact zero width to assert target width clamps to 0 and origin.x >= bounds.minX (never -0.5).
                child.place(
                    at: CGPoint(x: bounds.minX, y: bounds.minY),
                    anchor: .topLeading,
                    proposal: ProposedViewSize(width: 0, height: 80)
                )
            }
        }

        for alignment in [Alignment.leading, Alignment.center, Alignment.trailing] {
            let recorder = ProbeRecorder()
            let view = ProposalProbeLayout(recorder: recorder) {
                ArcaProportionalWidthLayout(fraction: 0.5, alignment: alignment) {
                    ChildPlacementSpyLayout(onPlace: { bounds in
                        recorder.zeroWidthChildOrigin = bounds.origin
                        recorder.zeroWidthChildWidth = bounds.width
                    }) {
                        Color.clear
                    }
                }
            }

            #if canImport(AppKit)
            let host = NSHostingView(rootView: view)
            host.frame = NSRect(x: 0, y: 0, width: 400, height: 100)
            host.layoutSubtreeIfNeeded()
            #elseif canImport(UIKit)
            let controller = UIHostingController(rootView: view)
            controller.view.frame = CGRect(x: 0, y: 0, width: 400, height: 100)
            controller.view.setNeedsLayout()
            controller.view.layoutIfNeeded()
            #endif

            let inf = recorder.infinitySize
            XCTAssertNotNil(inf, "Expected .infinity probe to execute")
            if let inf {
                XCTAssertTrue(inf.width.isFinite && !inf.width.isNaN && inf.width >= 0, "Expected finite width on .infinity proposal, got \(inf)")
                XCTAssertTrue(inf.height.isFinite && !inf.height.isNaN && inf.height >= 0, "Expected finite height on .infinity proposal, got \(inf)")
            }

            let zero = recorder.zeroSize
            XCTAssertNotNil(zero, "Expected .zero probe to execute")
            if let zero {
                XCTAssertTrue(zero.width.isFinite && !zero.width.isNaN && zero.width >= 0, "Expected finite width on .zero proposal, got \(zero)")
                XCTAssertTrue(zero.height.isFinite && !zero.height.isNaN && zero.height >= 0, "Expected finite height on .zero proposal, got \(zero)")
            }

            let unspec = recorder.unspecifiedSize
            XCTAssertNotNil(unspec, "Expected .unspecified probe to execute")
            if let unspec {
                XCTAssertTrue(unspec.width.isFinite && !unspec.width.isNaN && unspec.width >= 0, "Expected finite width on .unspecified proposal, got \(unspec)")
                XCTAssertTrue(unspec.height.isFinite && !unspec.height.isNaN && unspec.height >= 0, "Expected finite height on .unspecified proposal, got \(unspec)")
            }

            let nan = recorder.nanSize
            XCTAssertNotNil(nan, "Expected NaN probe to execute")
            if let nan {
                XCTAssertTrue(nan.width.isFinite && !nan.width.isNaN && nan.width >= 0, "Expected finite width on NaN proposal, got \(nan)")
                XCTAssertTrue(nan.height.isFinite && !nan.height.isNaN && nan.height >= 0, "Expected finite height on NaN proposal, got \(nan)")
            }

            if let finite = recorder.finiteSize {
                XCTAssertEqual(finite.width, 400, accuracy: 0.5)
                XCTAssertEqual(finite.height, 80, accuracy: 0.5)
            }

            if let origin = recorder.zeroWidthChildOrigin, let placedWidth = recorder.zeroWidthChildWidth {
                XCTAssertTrue(origin.x.isFinite && !origin.x.isNaN, "Zero-width placement origin.x must be finite")
                XCTAssertGreaterThanOrEqual(origin.x, 0, "Zero-width placement under \(alignment) must never produce negative x (got \(origin.x))")
                XCTAssertEqual(placedWidth, 0, accuracy: 0.001, "Zero-width placement must clamp target width to 0, not 1")
            }

            // Direct placement safety check for non-finite (.infinity, NaN) and zero bounds.
            let nonFiniteBounds: [CGRect] = [
                CGRect(x: 0, y: 0, width: CGFloat.infinity, height: 100),
                CGRect(x: 0, y: 0, width: CGFloat.nan, height: 100),
                CGRect(x: 0, y: 0, width: 0, height: 100),
                CGRect(x: 10, y: 5, width: 0, height: 100),
            ]
            for bounds in nonFiniteBounds {
                let placement = ArcaProportionalWidthLayout.resolvePlacement(
                    fraction: 0.5,
                    alignment: alignment,
                    bounds: bounds
                ) { prop in
                    CGSize(width: prop.width ?? 120, height: 80)
                }
                XCTAssertTrue(placement.origin.x.isFinite && !placement.origin.x.isNaN)
                XCTAssertTrue(placement.origin.y.isFinite && !placement.origin.y.isNaN)
                XCTAssertEqual(placement.proposal.width ?? -1, 0, accuracy: 0.001)
                if bounds.minX.isFinite && bounds.width.isFinite {
                    XCTAssertGreaterThanOrEqual(placement.origin.x, bounds.minX)
                    XCTAssertLessThanOrEqual(placement.origin.x, bounds.maxX)
                }
            }
        }
    }

    @MainActor
    func testAddendumF_PerDefinitionMediaURLPolicySingleDocumentMatrix() throws {
        // One document combining:
        // - core.image with ONLY external url -> blocked (renders nothing external)
        // - core.image with asset_ref -> resolves via resolveAssetURL
        // - core.audio & core.file with ONLY external url -> blocked
        // - core.video (YouTube) & core.media-embed with external url -> allowed!
        let externalImgId = try ArcaId(repeatingNonZero: 0x61)
        let assetImgId = try ArcaId(repeatingNonZero: 0x62)
        let externalAudioId = try ArcaId(repeatingNonZero: 0x63)
        let externalFileId = try ArcaId(repeatingNonZero: 0x64)
        let youtubeVideoId = try ArcaId(repeatingNonZero: 0x65)
        let embedId = try ArcaId(repeatingNonZero: 0x66)

        let blocks: [ArcaBlockNodeSnapshot] = [
            ArcaBlockNodeSnapshot(
                id: externalImgId,
                typeId: "core.image",
                schemaVersion: 1,
                fields: ["url": .value(.text("https://evil.example/hotlink.png"))]
            ),
            ArcaBlockNodeSnapshot(
                id: assetImgId,
                typeId: "core.image",
                schemaVersion: 1,
                fields: [
                    "asset_ref": .value(.text("asset_hero_01")),
                    "url": .value(.text("https://evil.example/ignored-when-asset-ref.png")),
                    "alt": .value(.text("Imported hero")),
                ]
            ),
            ArcaBlockNodeSnapshot(
                id: externalAudioId,
                typeId: "core.audio",
                schemaVersion: 1,
                fields: ["url": .value(.text("https://evil.example/track.mp3"))]
            ),
            ArcaBlockNodeSnapshot(
                id: externalFileId,
                typeId: "core.file",
                schemaVersion: 1,
                fields: ["url": .value(.text("https://evil.example/spec.pdf"))]
            ),
            ArcaBlockNodeSnapshot(
                id: youtubeVideoId,
                typeId: "core.video",
                schemaVersion: 1,
                fields: [
                    "url": .value(.text("https://www.youtube.com/watch?v=dQw4w9WgXcQ")),
                    "provider": .value(.text("youtube")),
                ]
            ),
            ArcaBlockNodeSnapshot(
                id: embedId,
                typeId: "core.media-embed",
                schemaVersion: 1,
                fields: [
                    "url": .value(.text("https://www.figma.com/embed?embed_host=irrumpe&url=https://figma.com/file/abc")),
                    "provider": .value(.text("figma")),
                ]
            ),
        ]

        let dataSource = MockDataSource()
        let actions = ArcaBlockActions(
            resolveBlobURL: { _, _ in URL(string: "https://blob.internal.test/should-not-fire") },
            resolveAssetURL: { ref, ctx in
                XCTAssertEqual(ctx.fieldName, "asset_ref")
                return URL(string: "https://storage.irrumpe.test/assets/\(ref)")
            },
            mediaUrlPolicy: .perDefinition(
                default: .assetRefOnly,
                byDefinition: [
                    "core.video": .allowExternal,
                    "core.media-embed": .allowExternal,
                ]
            )
        )

        func resolve(_ block: ArcaBlockNodeSnapshot) -> ArcaResolvedMediaInfo {
            let ctx = ArcaBlockRenderContext(
                blockId: block.id,
                block: block,
                dataSource: dataSource,
                registry: .standard,
                derived: .empty,
                localState: ArcaBlockLocalState(),
                actions: actions,
                isEditable: false
            )
            return ArcaResolvedMediaInfo.resolve(from: ctx)
        }

        // 1. External image without asset_ref -> nothing rendered, zero URL leak
        let extImg = resolve(blocks[0])
        XCTAssertNil(extImg.url)
        XCTAssertNil(extImg.displayURLString)

        // 2. Image with asset_ref -> resolves strictly through resolveAssetURL
        let assetImg = resolve(blocks[1])
        XCTAssertEqual(assetImg.url?.absoluteString, "https://storage.irrumpe.test/assets/asset_hero_01")
        XCTAssertEqual(assetImg.alt, "Imported hero")

        // 3. External audio & file without asset_ref -> blocked
        XCTAssertNil(resolve(blocks[2]).url)
        XCTAssertNil(resolve(blocks[2]).displayURLString)
        XCTAssertNil(resolve(blocks[3]).url)
        XCTAssertNil(resolve(blocks[3]).displayURLString)

        // 4. YouTube video & Figma media-embed -> allowed as external players
        let yt = resolve(blocks[4])
        XCTAssertEqual(yt.url?.absoluteString, "https://www.youtube.com/watch?v=dQw4w9WgXcQ")
        let embed = resolve(blocks[5])
        XCTAssertEqual(
            embed.url?.absoluteString,
            "https://www.figma.com/embed?embed_host=irrumpe&url=https://figma.com/file/abc"
        )

        // 5. Exact "<typeId>@<schemaVersion>" override takes precedence over bare "<typeId>"
        let versioned = ArcaMediaURLPolicy.perDefinition(
            default: .assetRefOnly,
            byDefinition: [
                "core.video": .allowExternal,
                "core.video@1": .resolvedOnly,
            ]
        )
        XCTAssertEqual(versioned.mode(forTypeId: "core.video", schemaVersion: 1), .resolvedOnly)
        XCTAssertEqual(versioned.mode(forTypeId: "core.video", schemaVersion: 2), .allowExternal)
        XCTAssertEqual(versioned.mode(forTypeId: "core.image", schemaVersion: 1), .assetRefOnly)

        // 6. Alpha.5 Item 1: allowlisted embed player resolution (YouTube, Vimeo, Loom, Figma)
        XCTAssertEqual(yt.embedPlayer?.provider, .youtube)
        XCTAssertEqual(yt.embedPlayer?.embedURL.absoluteString, "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ")
        XCTAssertEqual(embed.embedPlayer?.provider, .figma)
        XCTAssertEqual(
            resolveArcaEmbedPlayer(url: URL(string: "https://vimeo.com/123456789")!)?.embedURL.absoluteString,
            "https://player.vimeo.com/video/123456789"
        )
        XCTAssertEqual(
            resolveArcaEmbedPlayer(url: URL(string: "https://www.loom.com/share/abcdef123456")!)?.embedURL.absoluteString,
            "https://www.loom.com/embed/abcdef123456"
        )
        XCTAssertNil(resolveArcaEmbedPlayer(url: URL(string: "https://evil.example/video")!))
        XCTAssertNil(
            resolveArcaEmbedPlayer(
                url: URL(string: "https://www.youtube.com/watch?v=dQw4w9WgXcQ")!,
                allowedProviders: [.vimeo]
            )
        )
    }

    @MainActor
    func testAlpha5OriginAndActingForPreservedAcrossActorRotation() async throws {
        let docId = try ArcaId(repeatingNonZero: 0x71)
        let scopeId = try ArcaId(repeatingNonZero: 0x72)
        let actor1 = try ArcaId(repeatingNonZero: 0x73)
        let actor2 = try ArcaId(repeatingNonZero: 0x74)
        let doc = try await ArcaObservableDocument.creatingRootText(documentId: docId, scopeId: scopeId, actorId: actor1)
        try await doc.setPrincipalId("svc:writer")
        try await doc.setOrigin("service-writer")
        try await doc.setActingFor("user:77")
        let originBefore = try await doc.origin()
        let actingBefore = try await doc.actingFor()
        XCTAssertEqual(originBefore, "service-writer")
        XCTAssertEqual(actingBefore, "user:77")
        _ = try await doc.engine.rotateActorId(actor2)
        let principalAfter = try await doc.principalId()
        let originAfter = try await doc.origin()
        let actingAfter = try await doc.actingFor()
        XCTAssertEqual(principalAfter, "svc:writer")
        XCTAssertEqual(originAfter, "service-writer")
        XCTAssertEqual(actingAfter, "user:77")
    }
}
