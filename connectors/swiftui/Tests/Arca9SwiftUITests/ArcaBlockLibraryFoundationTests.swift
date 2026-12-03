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

final class ArcaBlockLibraryFoundationTests: XCTestCase {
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

    // MARK: - Golden Fixture Helpers

    private static func repoRootURL() -> URL {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 {
            url.deleteLastPathComponent()
        }
        return url
    }

    private static func catalogParityFamily(_ familyId: String) throws -> [String: Any] {
        let url = repoRootURL()
            .appendingPathComponent("tests", isDirectory: true)
            .appendingPathComponent("conformance", isDirectory: true)
            .appendingPathComponent("vectors", isDirectory: true)
            .appendingPathComponent("catalog-parity-v1-goldens.json")
        let data = try Data(contentsOf: url)
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let families = root["families"] as? [[String: Any]],
              let family = families.first(where: { ($0["id"] as? String) == familyId }) else {
            throw ArcaError.conformanceFailure("Missing family \(familyId) in catalog-parity-v1-goldens.json")
        }
        return family
    }

    private static func decodeHex(_ hex: String) throws -> Data {
        guard hex.utf8.count % 2 == 0 else {
            throw ArcaError.conformanceFailure("Odd-length hex string")
        }
        var out = Data(capacity: hex.utf8.count / 2)
        var idx = hex.startIndex
        while idx < hex.endIndex {
            let next = hex.index(idx, offsetBy: 2)
            guard let byte = UInt8(hex[idx..<next], radix: 16) else {
                throw ArcaError.conformanceFailure("Invalid hex byte")
            }
            out.append(byte)
            idx = next
        }
        return out
    }

    // MARK: - (a) ArcaFlatListOrdinals (ADR-0023 L1-L3)

    func testFlatListOrdinalsHonorsL1L2L3StartRestartLevelsAndStyles() throws {
        let b1 = ArcaId(repeating: 0x01)
        let b2 = ArcaId(repeating: 0x02)
        let b3 = ArcaId(repeating: 0x03)
        let b4 = ArcaId(repeating: 0x04)
        let b5 = ArcaId(repeating: 0x05)
        let b6 = ArcaId(repeating: 0x06)
        let b7 = ArcaId(repeating: 0x07)
        let b8 = ArcaId(repeating: 0x08)
        let b9 = ArcaId(repeating: 0x09)
        let b10 = ArcaId(repeating: 0x0A)
        let b11 = ArcaId(repeating: 0x0B)
        let b12 = ArcaId(repeating: 0x0C)

        // list_levels: level 0 starts at 3; level 1 starts at 1 and restarts after level 0.
        let levelsValue: ArcaMarkValue = .array([
            .map([("start", .int(3))]),
            .map([("restart_after", .int(0)), ("start", .int(1))]),
        ])

        let snapshots: [ArcaId: ArcaBlockNodeSnapshot] = [
            // 1. Numbered level 0 with list_levels (starts at 3) and checked=true (ignored per L2)
            b1: ArcaBlockNodeSnapshot(
                id: b1,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("numbered")),
                    "list_id": .value(.text("L1")),
                    "indent": .value(.int(0)),
                    "list_levels": .value(levelsValue),
                    "checked": .value(.bool(true)),
                ]
            ),
            // 2. Numbered level 1 lower-alpha -> 1 -> "a."
            b2: ArcaBlockNodeSnapshot(
                id: b2,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("numbered")),
                    "list_id": .value(.text("L1")),
                    "indent": .value(.int(1)),
                    "list_style": .value(.text("lower-alpha")),
                ]
            ),
            // 3. Numbered level 1 upper-alpha -> 2 -> "B."
            b3: ArcaBlockNodeSnapshot(
                id: b3,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("numbered")),
                    "list_id": .value(.text("L1")),
                    "indent": .value(.int(1)),
                    "list_style": .value(.text("upper-alpha")),
                ]
            ),
            // 4. Non-list paragraph with stray checked & list_start (L1: ignored, does not reset L1)
            b4: ArcaBlockNodeSnapshot(
                id: b4,
                typeId: "core.paragraph",
                fields: [
                    "indent": .value(.int(0)),
                    "checked": .value(.bool(true)),
                    "list_start": .value(.int(99)),
                ]
            ),
            // 5. Numbered level 0 again -> 4 -> "iv." (lower-roman); triggers restart_after=0 for level 1!
            b5: ArcaBlockNodeSnapshot(
                id: b5,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("numbered")),
                    "list_id": .value(.text("L1")),
                    "indent": .value(.int(0)),
                    "list_style": .value(.text("lower-roman")),
                ]
            ),
            // 6. Numbered level 1 after level 0 restarted it -> 1 -> "I." (upper-roman)
            b6: ArcaBlockNodeSnapshot(
                id: b6,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("numbered")),
                    "list_id": .value(.text("L1")),
                    "indent": .value(.int(1)),
                    "list_style": .value(.text("upper-roman")),
                ]
            ),
            // 7. Numbered level 0 with explicit list_restart = 10 -> "10."
            b7: ArcaBlockNodeSnapshot(
                id: b7,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("numbered")),
                    "list_id": .value(.text("L1")),
                    "indent": .value(.int(0)),
                    "list_restart": .value(.int(10)),
                    "list_style": .value(.text("decimal")),
                ]
            ),
            // 8. Separate list_id L2 with list_start = 5 -> "5."
            b8: ArcaBlockNodeSnapshot(
                id: b8,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("numbered")),
                    "list_id": .value(.text("L2")),
                    "indent": .value(.int(0)),
                    "list_start": .value(.int(5)),
                ]
            ),
            // 9-11. Bulleted disc / circle / square + max indent 16
            b9: ArcaBlockNodeSnapshot(
                id: b9,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("bulleted")),
                    "list_style": .value(.text("disc")),
                    "indent": .value(.int(0)),
                ]
            ),
            b10: ArcaBlockNodeSnapshot(
                id: b10,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("bulleted")),
                    "list_style": .value(.text("circle")),
                    "indent": .value(.int(1)),
                ]
            ),
            b11: ArcaBlockNodeSnapshot(
                id: b11,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("bulleted")),
                    "list_style": .value(.text("square")),
                    "indent": .value(.int(16)),
                ]
            ),
            // 12. Task item with checked=true (L2 honored)
            b12: ArcaBlockNodeSnapshot(
                id: b12,
                typeId: "core.paragraph",
                fields: [
                    "list_type": .value(.text("task")),
                    "list_id": .value(.text("T1")),
                    "checked": .value(.bool(true)),
                ]
            ),
        ]

        let rootIds = [b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12]
        let ordinals = ArcaFlatListOrdinals.compute(
            rootIds: rootIds,
            blockLookup: { snapshots[$0] },
            slotChildrenLookup: { _, _ in [] }
        )

        XCTAssertEqual(ordinals[b1]?.ordinal, 3)
        XCTAssertEqual(ordinals[b1]?.marker, "3.")
        XCTAssertNil(ordinals[b1]?.checked, "L2: checked must be ignored for numbered lists")

        XCTAssertEqual(ordinals[b2]?.ordinal, 1)
        XCTAssertEqual(ordinals[b2]?.marker, "a.")

        XCTAssertEqual(ordinals[b3]?.ordinal, 2)
        XCTAssertEqual(ordinals[b3]?.marker, "B.")

        XCTAssertNil(ordinals[b4], "L1: block without list_type must not produce a list ordinal entry")

        XCTAssertEqual(ordinals[b5]?.ordinal, 4)
        XCTAssertEqual(ordinals[b5]?.marker, "iv.")

        XCTAssertEqual(ordinals[b6]?.ordinal, 1, "list_levels restart_after=0 must reset level 1 counter")
        XCTAssertEqual(ordinals[b6]?.marker, "I.")

        XCTAssertEqual(ordinals[b7]?.ordinal, 10)
        XCTAssertEqual(ordinals[b7]?.marker, "10.")

        XCTAssertEqual(ordinals[b8]?.ordinal, 5)
        XCTAssertEqual(ordinals[b8]?.marker, "5.")

        XCTAssertEqual(ordinals[b9]?.kind, .bulleted)
        XCTAssertEqual(ordinals[b9]?.marker, "•")
        XCTAssertEqual(ordinals[b10]?.marker, "◦")
        XCTAssertEqual(ordinals[b11]?.marker, "▪")
        XCTAssertEqual(ordinals[b11]?.indent, 16)

        XCTAssertEqual(ordinals[b12]?.kind, .task)
        XCTAssertNil(ordinals[b12]?.ordinal)
        XCTAssertEqual(ordinals[b12]?.checked, true)
    }

    @MainActor
    func testFlatListOrdinalsMatchesCatalogParityCrossFlatListOrdinalsV1Golden() async throws {
        let family = try Self.catalogParityFamily("cross-flat-list-ordinals-v1")
        guard let snapHex = family["snapshot_blob_hex"] as? String else {
            XCTFail("Missing snapshot_blob_hex")
            return
        }
        let snapBytes = try Self.decodeHex(snapHex)
        let doc = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snapBytes,
            actorId: ArcaId(repeating: 0xAA),
            primaryTextId: .zero
        )
        defer { Task { try? await doc.close() } }

        let rootIds = doc.rootChildren
        XCTAssertEqual(rootIds.count, 7)

        let derived = ArcaDocumentDerivedContext.compute(from: doc)
        let ordinals = derived.listOrdinals

        // Matches tools/oracle/catalog_replay.py lines 946-961:
        // [0] i1: numbered 1, checked ignored (nil)
        XCTAssertEqual(ordinals[rootIds[0]]?.kind, .numbered)
        XCTAssertEqual(ordinals[rootIds[0]]?.ordinal, 1)
        XCTAssertEqual(ordinals[rootIds[0]]?.marker, "1.")
        XCTAssertNil(ordinals[rootIds[0]]?.checked)

        // [1] i2: numbered indent 1, ordinal 1, lower-alpha -> "a."
        XCTAssertEqual(ordinals[rootIds[1]]?.indent, 1)
        XCTAssertEqual(ordinals[rootIds[1]]?.ordinal, 1)
        XCTAssertEqual(ordinals[rootIds[1]]?.marker, "a.")

        // [2] i7: numbered indent 1, ordinal 2 -> "2."
        XCTAssertEqual(ordinals[rootIds[2]]?.indent, 1)
        XCTAssertEqual(ordinals[rootIds[2]]?.ordinal, 2)
        XCTAssertEqual(ordinals[rootIds[2]]?.marker, "2.")

        // [3] i3: L1 non-list break -> nil
        XCTAssertNil(ordinals[rootIds[3]])

        // [4] i4: numbered restart=10 -> "10."
        XCTAssertEqual(ordinals[rootIds[4]]?.ordinal, 10)
        XCTAssertEqual(ordinals[rootIds[4]]?.marker, "10.")

        // [5] i5: numbered 11 -> "11."
        XCTAssertEqual(ordinals[rootIds[5]]?.ordinal, 11)
        XCTAssertEqual(ordinals[rootIds[5]]?.marker, "11.")

        // [6] i6: task checked=true
        XCTAssertEqual(ordinals[rootIds[6]]?.kind, .task)
        XCTAssertNil(ordinals[rootIds[6]]?.ordinal)
        XCTAssertEqual(ordinals[rootIds[6]]?.checked, true)
    }

    // MARK: - (b) ArcaTableOfContents, ArcaFootnoteIndex, and ArcaBlockStyle

    func testTableOfContentsFootnoteIndexAndBlockStyleDerivations() throws {
        let h1 = ArcaId(repeating: 0x11)
        let h1Text = ArcaId(repeating: 0x21)
        let callout = ArcaId(repeating: 0x12)
        let h2 = ArcaId(repeating: 0x13)
        let h2Text = ArcaId(repeating: 0x23)
        let details = ArcaId(repeating: 0x14)
        let summaryHeading = ArcaId(repeating: 0x15)
        let summaryText = ArcaId(repeating: 0x25)
        let contentHeading = ArcaId(repeating: 0x16)
        let contentText = ArcaId(repeating: 0x26)
        let fnA = ArcaId(repeating: 0x17)
        let fnB = ArcaId(repeating: 0x18)

        let blocks: [ArcaId: ArcaBlockNodeSnapshot] = [
            h1: ArcaBlockNodeSnapshot(
                id: h1,
                typeId: "core.heading",
                fields: [
                    "level": .value(.int(1)),
                    "text": .ownedText(h1Text),
                    "text_align": .value(.text("center")),
                    "line_height": .value(.text("1.65")),
                    "indent": .value(.int(2)),
                    "text_indent": .value(.int(-1)),
                    "align": .value(.text("right")),
                ]
            ),
            callout: ArcaBlockNodeSnapshot(
                id: callout,
                typeId: "core.callout",
                slots: ["content": [h2, fnA]]
            ),
            h2: ArcaBlockNodeSnapshot(
                id: h2,
                typeId: "core.heading",
                fields: ["level": .value(.int(2)), "text": .ownedText(h2Text)]
            ),
            details: ArcaBlockNodeSnapshot(
                id: details,
                typeId: "core.details",
                slots: ["content": [contentHeading], "summary": [summaryHeading]]
            ),
            summaryHeading: ArcaBlockNodeSnapshot(
                id: summaryHeading,
                typeId: "core.heading",
                fields: ["level": .value(.int(3)), "text": .ownedText(summaryText)]
            ),
            contentHeading: ArcaBlockNodeSnapshot(
                id: contentHeading,
                typeId: "core.heading",
                fields: ["level": .value(.int(4)), "text": .ownedText(contentText)]
            ),
            fnA: ArcaBlockNodeSnapshot(
                id: fnA,
                typeId: "core.footnote-definition",
                fields: ["identifier": .value(.text("alpha"))]
            ),
            fnB: ArcaBlockNodeSnapshot(
                id: fnB,
                typeId: "core.footnote-definition",
                fields: ["identifier": .value(.text("beta"))]
            ),
        ]

        let texts: [ArcaId: ArcaTextNodeSnapshot] = [
            h1Text: ArcaTextNodeSnapshot(id: h1Text, visibleText: "Introduction"),
            h2Text: ArcaTextNodeSnapshot(id: h2Text, visibleText: "Nested Callout Heading"),
            summaryText: ArcaTextNodeSnapshot(id: summaryText, visibleText: "Details Summary Heading"),
            contentText: ArcaTextNodeSnapshot(id: contentText, visibleText: "Details Body Heading"),
        ]

        let toc = ArcaTableOfContents.extract(
            rootIds: [h1, callout, details, fnB],
            blockLookup: { blocks[$0] },
            textLookup: { texts[$0] },
            slotChildrenLookup: { blocks[$0]?.slots[$1] ?? [] }
        )
        XCTAssertEqual(
            toc,
            [
                ArcaTocEntry(componentId: h1, level: 1, title: "Introduction"),
                ArcaTocEntry(componentId: h2, level: 2, title: "Nested Callout Heading"),
                ArcaTocEntry(componentId: summaryHeading, level: 3, title: "Details Summary Heading"),
                ArcaTocEntry(componentId: contentHeading, level: 4, title: "Details Body Heading"),
            ]
        )

        let footnotes = ArcaFootnoteIndex.extract(
            rootIds: [h1, callout, details, fnB],
            blockLookup: { blocks[$0] },
            slotChildrenLookup: { blocks[$0]?.slots[$1] ?? [] }
        )
        XCTAssertEqual(footnotes.entries.count, 2)
        XCTAssertEqual(footnotes.ordinal(for: "alpha"), 1)
        XCTAssertEqual(footnotes.componentId(for: "alpha"), fnA)
        XCTAssertEqual(footnotes.ordinal(for: "beta"), 2)
        XCTAssertEqual(footnotes.componentId(for: "beta"), fnB)
        XCTAssertNil(footnotes.ordinal(for: "missing"))

        let style = ArcaBlockStyle.parse(block: blocks[h1]!)
        XCTAssertEqual(style.textAlign, .center)
        XCTAssertEqual(style.lineHeight ?? 0, 1.65, accuracy: 0.0001)
        XCTAssertEqual(style.indent, 2)
        XCTAssertEqual(style.textIndent, -1)
        XCTAssertEqual(style.mediaAlign, .right)
    }

    @MainActor
    func testTableOfContentsMatchesDefCoreTocV1Golden() async throws {
        let family = try Self.catalogParityFamily("def-core-toc-v1")
        guard let snapHex = family["snapshot_blob_hex"] as? String else {
            XCTFail("Missing snapshot_blob_hex")
            return
        }
        let doc = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: try Self.decodeHex(snapHex),
            actorId: ArcaId(repeating: 0xAB),
            primaryTextId: .zero
        )
        defer { Task { try? await doc.close() } }

        let toc = ArcaTableOfContents.extract(from: doc)
        XCTAssertEqual(toc.map(\.level), [2, 1, 2, 3])
    }

    // MARK: - (c) ArcaDocumentTableLayout (ADR-0023 M1-M3)

    func testDocumentTableLayoutSpansHeadersBordersAndCoveredCellExclusion() throws {
        let tableId = ArcaId(repeating: 0x30)
        let col1 = ArcaId(repeating: 0x31)
        let col2 = ArcaId(repeating: 0x32)
        let col3 = ArcaId(repeating: 0x33)
        let row1 = ArcaId(repeating: 0x41)
        let row2 = ArcaId(repeating: 0x42)

        let topBorder: ArcaMarkValue = .map([("color", .text("#333333")), ("size", .int(1))])
        let blocks: [ArcaId: ArcaBlockNodeSnapshot] = [
            tableId: ArcaBlockNodeSnapshot(
                id: tableId,
                typeId: "core.table",
                fields: ["margin_left": .value(.text("12.5"))],
                slots: [
                    "columns": [col1, col2, col3],
                    "rows": [row1, row2],
                ]
            ),
            col1: ArcaBlockNodeSnapshot(id: col1, typeId: "core.table-column", fields: ["width": .value(.text("120"))]),
            col2: ArcaBlockNodeSnapshot(id: col2, typeId: "core.table-column", fields: ["width": .value(.text("180.5"))]),
            col3: ArcaBlockNodeSnapshot(id: col3, typeId: "core.table-column", fields: [:]),
            row1: ArcaBlockNodeSnapshot(
                id: row1,
                typeId: "core.table-row",
                fields: [
                    "height": .value(.text("44.5")),
                    "cell_attributes": .map([
                        ArcaMapEntryView(
                            key: col1.hex,
                            value: .map([
                                ("background", .text("#eef2ff")),
                                ("borders", .map([("top", topBorder)])),
                                ("col_span", .int(2)),
                                ("header", .bool(true)),
                                ("row_span", .int(2)),
                            ])
                        ),
                        ArcaMapEntryView(
                            key: col3.hex,
                            value: .map([("header", .bool(true))])
                        ),
                    ]),
                ]
            ),
            row2: ArcaBlockNodeSnapshot(
                id: row2,
                typeId: "core.table-row",
                fields: [
                    "height": .value(.text("32")),
                ]
            ),
        ]

        let layout = ArcaDocumentTableLayout.build(
            tableId: tableId,
            blockLookup: { blocks[$0] },
            slotChildrenLookup: { blocks[$0]?.slots[$1] ?? [] }
        )

        XCTAssertEqual(layout.marginLeft ?? 0, 12.5, accuracy: 0.0001)
        XCTAssertEqual(layout.columns.count, 3)
        XCTAssertEqual(layout.columns[0].width ?? 0, 120, accuracy: 0.0001)
        XCTAssertEqual(layout.columns[1].width ?? 0, 180.5, accuracy: 0.0001)
        XCTAssertNil(layout.columns[2].width)

        XCTAssertEqual(layout.rows.count, 2)
        XCTAssertEqual(layout.rows[0].height ?? 0, 44.5, accuracy: 0.0001)
        // Row 0: col0 spans 2x2 covering (0,1), (1,0), (1,1). So row 0 emits ONLY col0 and col2!
        XCTAssertEqual(layout.rows[0].cells.map(\.columnId), [col1, col3])
        XCTAssertEqual(layout.rows[0].cells[0].slotName, "cell:\(col1.hex)")
        XCTAssertEqual(layout.rows[0].cells[0].colSpan, 2)
        XCTAssertEqual(layout.rows[0].cells[0].rowSpan, 2)
        XCTAssertTrue(layout.rows[0].cells[0].isHeader)
        XCTAssertEqual(layout.rows[0].cells[0].background, "#eef2ff")
        XCTAssertEqual(layout.rows[0].cells[0].borders["top"], .value(topBorder))
        XCTAssertTrue(layout.rows[0].cells[1].isHeader)
        XCTAssertEqual(layout.rows[0].cells[1].colIndex, 2)

        // Row 1: (1,0) and (1,1) are covered by (0,0) 2x2 merge, so row 1 emits ONLY col2!
        XCTAssertEqual(layout.rows[1].height ?? 0, 32, accuracy: 0.0001)
        XCTAssertEqual(layout.rows[1].cells.map(\.columnId), [col3])
        XCTAssertEqual(layout.rows[1].cells[0].rowIndex, 1)
        XCTAssertEqual(layout.rows[1].cells[0].colIndex, 2)
        XCTAssertFalse(layout.rows[1].cells[0].isHeader)
        XCTAssertTrue(layout.isCovered(rowIndex: 0, colIndex: 1))
        XCTAssertTrue(layout.isCovered(rowIndex: 1, colIndex: 0))
        XCTAssertTrue(layout.isCovered(rowIndex: 1, colIndex: 1))
        XCTAssertFalse(layout.isCovered(rowIndex: 1, colIndex: 2))
    }

    // MARK: - (d) ArcaBlockDataSource, ArcaBlockLocalState, and ArcaBlockRendererRegistry

    @MainActor
    func testDataSourceConformanceLocalStateDetailsToggleAndRegistryDispatch() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x51),
            scopeId: ArcaId(repeating: 0x52),
            actorId: ArcaId(repeating: 0x53)
        )
        defer { Task { try? await doc.close() } }

        // Both ArcaObservableDocument and ArcaThinDocumentStore conform to ArcaBlockDataSource.
        let embeddedSource: any ArcaBlockDataSource = doc
        XCTAssertTrue(embeddedSource.observableDocument === doc)

        let thinStore = ArcaThinDocumentStore(
            documentId: ArcaId(repeating: 0x54),
            scopeId: ArcaId(repeating: 0x55)
        )
        let thinSource: any ArcaBlockDataSource = thinStore
        XCTAssertNil(thinSource.observableDocument)

        // Create a core.details block and verify ArcaBlockLocalState toggles open without mutating CRDT state.
        let detailsDef = try await doc.engine.resolveDefinition(typeId: "core.details", schemaVersion: 1)
        let createDetails = try await doc.transactHostStep(
            .createComponent(definition: detailsDef, initialFields: [], references: [])
        )
        let detailsId = try XCTUnwrap(createDetails.created.first(where: { $0.kind == .component })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: detailsId, target: .scopeRoot, before: .start, after: .end)
        )
        _ = doc.drainOutboundChanges()
        let hashBeforeToggle = doc.stateHash

        let localState = ArcaBlockLocalState()
        XCTAssertFalse(localState.isDetailsOpen(blockId: detailsId))
        localState.setDetailsOpen(true, for: detailsId)
        XCTAssertTrue(localState.isDetailsOpen(blockId: detailsId))
        localState.toggleDetailsOpen(for: detailsId)
        XCTAssertFalse(localState.isDetailsOpen(blockId: detailsId))
        XCTAssertEqual(doc.stateHash, hashBeforeToggle, "Toggling details.open must NOT mutate CRDT state")
        XCTAssertEqual(doc.pendingOutboundChangeCount, 0, "Toggling details.open must emit 0 outbound changes")

        // Registry precedence: (typeId, schemaVersion) > (typeId, nil) > fallbackRenderer + custom 131 slot recursion.
        let trace = CounterBox()
        let exactHits = CounterBox()
        let wildcardHits = CounterBox()
        let fallbackHits = CounterBox()
        let childSlotHits = CounterBox()

        var registry = ArcaBlockRendererRegistry(fallbackRenderer: { _ in
            fallbackHits.increment()
            return AnyView(Text("fallback"))
        })
        registry.register(typeId: "irrumpe.card", schemaVersion: nil) { _ in
            wildcardHits.increment()
            return AnyView(Text("wildcard"))
        }
        registry.register(typeId: "irrumpe.card", schemaVersion: 2) { context in
            exactHits.increment()
            return context.renderSlot("body")
        }
        registry.register(typeId: "core.paragraph", schemaVersion: 1) { _ in
            childSlotHits.increment()
            return AnyView(Text("para-child"))
        }

        // Build a synthetic data source with a custom 131 parent containing a child in its "body" slot.
        let paraDef = try await doc.engine.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        let createPara = try await doc.transactHostStep(
            .createComponent(definition: paraDef, initialFields: [], references: [])
        )
        let paraId = try XCTUnwrap(createPara.created.first(where: { $0.kind == .component })?.id)

        let cardV1Id = ArcaId(repeating: 0x61)
        let cardV2Id = ArcaId(repeating: 0x62)
        let unknownId = ArcaId(repeating: 0x63)

        final class MockSlotDataSource: ArcaBlockDataSource {
            var rootChildren: [ArcaId] = []
            var canUndo: Bool = false
            var canRedo: Bool = false
            var snapshots: [ArcaId: ArcaBlockNodeSnapshot] = [:]
            var observableDocument: ArcaObservableDocument? { nil }
            func blockSnapshot(id: ArcaId) -> ArcaBlockNodeSnapshot? { snapshots[id] }
            func textSnapshot(id: ArcaId) -> ArcaTextNodeSnapshot? { nil }
            func slotChildren(parent: ArcaId, slot: String) -> [ArcaId] { snapshots[parent]?.slots[slot] ?? [] }
            func tableProjection(viewId: ArcaId) -> ArcaTableProjection? { nil }
            func chartProjection(viewId: ArcaId) -> ArcaChartProjection? { nil }
            func comments(forTextId textId: ArcaId) -> [ArcaCommentView] { [] }
            func setBlockField(componentId: ArcaId, field: String, key: String?, value: ArcaMarkValue?) async throws {}
            func undo() async throws {}
            func redo() async throws {}
        }

        let mockSource = MockSlotDataSource()
        mockSource.snapshots = [
            cardV1Id: ArcaBlockNodeSnapshot(id: cardV1Id, typeId: "irrumpe.card", schemaVersion: 1),
            cardV2Id: ArcaBlockNodeSnapshot(id: cardV2Id, typeId: "irrumpe.card", schemaVersion: 2, slots: ["body": [paraId]]),
            paraId: ArcaBlockNodeSnapshot(id: paraId, typeId: "core.paragraph", schemaVersion: 1),
            unknownId: ArcaBlockNodeSnapshot(id: unknownId, typeId: "vendor.unknown", schemaVersion: 1),
        ]

        var focused: ArcaId? = nil
        let focusBinding = Binding<ArcaId?>(get: { focused }, set: { focused = $0 })
        let derived = ArcaDocumentDerivedContext.compute(from: mockSource)

        func makeCtx(_ id: ArcaId) -> ArcaBlockRenderContext {
            ArcaBlockRenderContext(
                blockId: id,
                block: mockSource.snapshots[id]!,
                dataSource: mockSource,
                registry: registry,
                derived: derived,
                localState: localState,
                actions: .none,
                isEditable: false,
                focusedTextId: focusBinding
            )
        }

        // 1. Version 1 resolves to type-level (nil) renderer.
        _ = registry.render(makeCtx(cardV1Id))
        XCTAssertEqual(wildcardHits.value, 1)
        XCTAssertEqual(exactHits.value, 0)

        // 2. Version 2 resolves to exact (typeId, 2) renderer and recursively renders slot "body" child!
        let cardV2View = registry.render(makeCtx(cardV2Id))
        XCTAssertEqual(exactHits.value, 1)

        // Host the rendered view so SwiftUI evaluates ForEach inside renderSlot("body")!
        #if canImport(AppKit)
        let host = NSHostingView(rootView: cardV2View)
        host.frame = NSRect(x: 0, y: 0, width: 320, height: 120)
        host.layoutSubtreeIfNeeded()
        #elseif canImport(UIKit)
        let host = UIHostingController(rootView: cardV2View)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 320, height: 120))
        window.rootViewController = host
        window.makeKeyAndVisible()
        _ = host.sizeThatFits(in: CGSize(width: 320, height: 120))
        host.view.setNeedsLayout()
        host.view.layoutIfNeeded()
        window.layoutIfNeeded()
        #endif
        XCTAssertGreaterThanOrEqual(childSlotHits.value, 1, "Custom 131 block renderSlot(_:) must recursively invoke child block renderer")

        // 3. Unknown type resolves to fallbackRenderer.
        _ = registry.render(makeCtx(unknownId))
        XCTAssertEqual(fallbackHits.value, 1)
        _ = trace.value
    }

    // MARK: - (e) Multi-textId Editing & Observation Isolation (AppKit + UIKit)

    @MainActor
    func testMultiTextIdEditingIsolatesSiblingBlockObservationAndKeepsZeroMainThreadFFI() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x71),
            scopeId: ArcaId(repeating: 0x72),
            actorId: ArcaId(repeating: 0x73)
        )
        defer { Task { try? await doc.close() } }

        let paraDef = try await doc.engine.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        let createA = try await doc.transactHostStep(
            .createComponent(definition: paraDef, initialFields: [], references: [])
        )
        let blockAId = try XCTUnwrap(createA.created.first(where: { $0.kind == .component })?.id)
        let textAId = try XCTUnwrap(createA.created.first(where: { $0.kind == .text })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: blockAId, target: .scopeRoot, before: .start, after: .end)
        )

        let createB = try await doc.transactHostStep(
            .createComponent(definition: paraDef, initialFields: [], references: [])
        )
        let blockBId = try XCTUnwrap(createB.created.first(where: { $0.kind == .component })?.id)
        let textBId = try XCTUnwrap(createB.created.first(where: { $0.kind == .text })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: blockBId, target: .scopeRoot, before: .component(blockAId), after: .end)
        )

        _ = try await doc.insertText(textId: textAId, scalarIndex: 0, text: "Alpha paragraph")
        try await doc.closeUndoGroup()

        let blockA = try XCTUnwrap(doc.block(id: blockAId))
        let textA = try XCTUnwrap(doc.text(id: textAId))
        let textB = try XCTUnwrap(doc.text(id: textBId))

        // Attach two native editors: editorA -> textA, editorB -> textB.
        #if canImport(AppKit)
        func makeEditor() -> ArcaEditorTextView {
            let storage = NSTextStorage()
            let layoutManager = NSLayoutManager()
            storage.addLayoutManager(layoutManager)
            let container = NSTextContainer(containerSize: NSSize(width: 400, height: CGFloat.greatestFiniteMagnitude))
            layoutManager.addTextContainer(container)
            return ArcaEditorTextView(frame: NSRect(x: 0, y: 0, width: 400, height: 120), textContainer: container)
        }
        let editorA = makeEditor()
        let editorB = makeEditor()
        editorA.attach(to: doc, textId: textAId)
        editorB.attach(to: doc, textId: textBId)
        XCTAssertEqual(editorA.string, "Alpha paragraph")
        XCTAssertEqual(editorB.string, "")
        #elseif canImport(UIKit)
        let editorA = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 320, height: 100))
        let editorB = ArcaUIKitEditorTextView(frame: CGRect(x: 0, y: 0, width: 320, height: 100))
        editorA.attach(to: doc, textId: textAId)
        editorB.attach(to: doc, textId: textBId)
        XCTAssertEqual(editorA.text, "Alpha paragraph")
        XCTAssertEqual(editorB.text, "")
        #endif
        defer {
            editorA.detach()
            editorB.detach()
        }

        // Observe blockA & textA: editing textB must produce ZERO invalidations on blockA / textA!
        let blockAInvalidations = CounterBox()
        withObservationTracking {
            _ = blockA.fields
            _ = blockA.revision
            _ = textA.visibleText
            _ = textA.marks
            _ = textA.inlines
            _ = textA.revision
        } onChange: {
            blockAInvalidations.increment()
        }

        // Type into editorB.
        #if canImport(AppKit)
        editorB.insertText("Beta", replacementRange: NSRange(location: NSNotFound, length: 0))
        editorB.insertText(" text!", replacementRange: NSRange(location: NSNotFound, length: 0))
        #elseif canImport(UIKit)
        editorB.insertText("Beta")
        editorB.insertText(" text!")
        #endif
        await doc.flushPendingUIEdits()

        XCTAssertEqual(textB.visibleText, "Beta text!")
        XCTAssertEqual(textA.visibleText, "Alpha paragraph")
        XCTAssertEqual(doc.selectionScalarRange(for: textBId), ArcaScalarRange(start: 10, end: 10))
        #if canImport(AppKit)
        XCTAssertEqual(editorB.string, "Beta text!")
        XCTAssertEqual(editorA.string, "Alpha paragraph")
        #elseif canImport(UIKit)
        XCTAssertEqual(editorB.text, "Beta text!")
        XCTAssertEqual(editorA.text, "Alpha paragraph")
        #endif
        XCTAssertEqual(editorA.appliedPatchBatches, 0, "Edits on textB must not trigger patch batches on editorA")
        XCTAssertEqual(editorA.fullTextReplacementsCount, 1)
        XCTAssertEqual(editorB.fullTextReplacementsCount, 1)
        XCTAssertEqual(editorB.inputFailureCount, 0)

        // Format "Beta" in textB via multi-textId selection + toggleMarkAtSelection.
        try await doc.updateSelection(textId: textBId, scalarRange: ArcaScalarRange(start: 0, end: 4))
        _ = try await doc.toggleMarkAtSelection(textId: textBId, key: "core.bold", value: .bool(true))
        XCTAssertTrue(textB.marks.contains { $0.key == "core.bold" && $0.range == ArcaScalarRange(start: 0, end: 4) })
        XCTAssertTrue(textA.marks.isEmpty)

        // Undo the bold mark, then undo each word-grouped typing commit on textB.
        _ = try await doc.undo()
        XCTAssertTrue(textB.marks.isEmpty)
        _ = try await doc.undo()
        XCTAssertEqual(textB.visibleText, "Beta")
        _ = try await doc.undo()
        XCTAssertEqual(textB.visibleText, "")
        XCTAssertEqual(textA.visibleText, "Alpha paragraph")
        #if canImport(AppKit)
        XCTAssertEqual(editorB.string, "")
        XCTAssertEqual(editorA.string, "Alpha paragraph")
        #elseif canImport(UIKit)
        XCTAssertEqual(editorB.text, "")
        XCTAssertEqual(editorA.text, "Alpha paragraph")
        #endif

        // IME composition and commit on editorB must target textB without touching textA or editorA.
        #if canImport(AppKit)
        editorB.setMarkedText("にほ", selectedRange: NSRange(location: 2, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertTrue(editorB.hasMarkedText())
        XCTAssertFalse(editorA.hasMarkedText())
        XCTAssertEqual(textB.visibleText, "", "Uncommitted IME marked text must not emit CRDT ops")
        editorB.insertText("日本", replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        XCTAssertEqual(textB.visibleText, "日本")
        XCTAssertEqual(editorB.string, "日本")
        editorB.deleteBackward(nil)
        await doc.flushPendingUIEdits()
        XCTAssertEqual(textB.visibleText, "日")
        XCTAssertEqual(editorB.string, "日")
        #elseif canImport(UIKit)
        editorB.setMarkedText("にほ", selectedRange: NSRange(location: 2, length: 0))
        XCTAssertTrue(editorB.hasActiveMarkedText)
        XCTAssertFalse(editorA.hasActiveMarkedText)
        XCTAssertEqual(textB.visibleText, "", "Uncommitted IME marked text must not emit CRDT ops")
        editorB.insertText("日本")
        await doc.flushPendingUIEdits()
        XCTAssertEqual(textB.visibleText, "日本")
        XCTAssertEqual(editorB.text, "日本")
        editorB.deleteBackward()
        await doc.flushPendingUIEdits()
        XCTAssertEqual(textB.visibleText, "日")
        XCTAssertEqual(editorB.text, "日")
        #endif

        XCTAssertEqual(textA.visibleText, "Alpha paragraph")
        XCTAssertEqual(editorA.appliedPatchBatches, 0, "All edits/IME/undo on textB must leave editorA untouched")
        XCTAssertEqual(editorB.fullTextReplacementsCount, 1)
        XCTAssertEqual(editorB.inputFailureCount, 0)

        // Assert zero sibling @Observable invalidations and zero main-thread FFI turns!
        XCTAssertEqual(blockAInvalidations.value, 0, "Typing, formatting, IME, and undoing in textB must fire 0 @Observable invalidations on blockA/textA")
        let mainThreadTurns = await doc.engine.mainThreadTurnCount
        XCTAssertEqual(mainThreadTurns, 0, "All engine FFI turns must execute off Thread.isMainThread")
    }

    @MainActor
    func testDocumentTableLayoutMatchesDefCoreTableV1GoldenAndDataSourceMutations() async throws {
        // 1. Replay def-core-table-v1 golden into ArcaDocumentTableLayout.
        let family = try Self.catalogParityFamily("def-core-table-v1")
        guard let snapHex = family["snapshot_blob_hex"] as? String else {
            XCTFail("Missing snapshot_blob_hex")
            return
        }
        let tableDoc = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: try Self.decodeHex(snapHex),
            actorId: ArcaId(repeating: 0xAC),
            primaryTextId: .zero
        )
        defer { Task { try? await tableDoc.close() } }

        let tableId = try XCTUnwrap(
            tableDoc.rootChildren.first(where: { tableDoc.blockSnapshot(id: $0)?.typeId == "core.table" })
        )
        let layout = ArcaDocumentTableLayout.build(tableId: tableId, from: tableDoc)
        XCTAssertEqual(layout.marginLeft ?? 0, 24.5, accuracy: 0.0001)
        XCTAssertEqual(layout.columns.count, 2)
        XCTAssertEqual(layout.rows.count, 2)
        XCTAssertEqual(layout.rows[0].cells.count, 2)
        XCTAssertEqual(layout.rows[1].cells.count, 2)

        // 2. Verify ArcaBlockDataSource protocol auto-loads table/chart projections and supports setBlockField + undo/redo.
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0x81),
            scopeId: ArcaId(repeating: 0x82),
            actorId: ArcaId(repeating: 0x83)
        )
        defer { Task { try? await doc.close() } }

        let datasetOutcome = try await doc.transact(commands: [
            .createDataset(fields: [
                ArcaDatasetFieldSpec(fieldId: "month", fieldType: .text),
                ArcaDatasetFieldSpec(fieldId: "revenue", fieldType: .int),
            ])
        ])
        let datasetId = try XCTUnwrap(datasetOutcome.created.first(where: { $0.kind == .component })?.id)
        _ = try await doc.transact(commands: [
            .setDatasetCell(datasetId: datasetId, rowId: "r1", fieldId: "month", value: .text("Jan")),
            .setDatasetCell(datasetId: datasetId, rowId: "r1", fieldId: "revenue", value: .int(42)),
        ])
        let tableViewOutcome = try await doc.transact(commands: [.createTableView(datasetId: datasetId)])
        let tableViewId = try XCTUnwrap(tableViewOutcome.created.first(where: { $0.kind == .component })?.id)
        let chartViewOutcome = try await doc.transact(commands: [
            .createChartView(datasetId: datasetId, labelField: "month", valueField: "revenue")
        ])
        let chartViewId = try XCTUnwrap(chartViewOutcome.created.first(where: { $0.kind == .component })?.id)

        let dataSource: any ArcaBlockDataSource = doc
        let tableProj = try XCTUnwrap(dataSource.tableProjection(viewId: tableViewId))
        XCTAssertEqual(tableProj.rows.count, 1)
        XCTAssertEqual(tableProj.rows[0].cellValue(forField: "month"), .text("Jan"))
        XCTAssertEqual(tableProj.rows[0].cellValue(forField: "revenue"), .int(42))

        let chartProj = try XCTUnwrap(dataSource.chartProjection(viewId: chartViewId))
        XCTAssertEqual(chartProj.points.count, 1)
        XCTAssertEqual(chartProj.points[0].label, "Jan")
        XCTAssertEqual(chartProj.points[0].value, 42)

        // Mutate a block field through the protocol and exercise protocol undo/redo.
        let headingDef = try await doc.engine.resolveDefinition(typeId: "core.heading", schemaVersion: 1)
        let createHeading = try await doc.transactHostStep(
            .createComponent(definition: headingDef, initialFields: [("level", .int(2))], references: [])
        )
        let headingId = try XCTUnwrap(createHeading.created.first(where: { $0.kind == .component })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: headingId, target: .scopeRoot, before: .start, after: .end)
        )
        try await dataSource.setBlockField(componentId: headingId, field: "level", value: .int(3))
        XCTAssertEqual(dataSource.blockSnapshot(id: headingId)?.intField("level"), 3)
        try await dataSource.undo()
        XCTAssertEqual(dataSource.blockSnapshot(id: headingId)?.intField("level"), 2)
        try await dataSource.redo()
        XCTAssertEqual(dataSource.blockSnapshot(id: headingId)?.intField("level"), 3)

        let mainThreadTurns = await doc.engine.mainThreadTurnCount
        XCTAssertEqual(mainThreadTurns, 0)
    }
}
