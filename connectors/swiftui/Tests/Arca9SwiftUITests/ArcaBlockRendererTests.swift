import Foundation
import Observation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif
#if os(macOS)
import Arca9TestSupport
#endif
@testable import Arca9Client
@testable import Arca9SwiftUI

final class ArcaBlockRendererTests: XCTestCase {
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

    private static let expectedOfficialDefinitions: [(typeId: String, schemaVersion: UInt32)] = [
        ("core.audio", 1),
        ("core.blockquote", 1),
        ("core.callout", 1),
        ("core.chart-view", 1),
        ("core.code-block", 1),
        ("core.column", 1),
        ("core.column-group", 1),
        ("core.dataset", 1),
        ("core.details", 1),
        ("core.equation", 1),
        ("core.excalidraw", 1),
        ("core.file", 1),
        ("core.footnote-definition", 1),
        ("core.heading", 1),
        ("core.horizontal-rule", 1),
        ("core.image", 1),
        ("core.media-embed", 1),
        ("core.paragraph", 1),
        ("core.table", 1),
        ("core.table-column", 1),
        ("core.table-row", 1),
        ("core.table-view", 1),
        ("core.toc", 1),
        ("core.video", 1),
    ]

    #if os(macOS)
    private static func repoRootURL() -> URL {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 {
            url.deleteLastPathComponent()
        }
        return url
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
    #endif

    @MainActor
    private static func hostAndLayout<V: View>(
        _ view: V,
        width: CGFloat = 680,
        height: CGFloat = 960
    ) -> CGSize {
        #if canImport(AppKit)
        let host = NSHostingView(rootView: view.frame(width: width))
        host.frame = NSRect(x: 0, y: 0, width: width, height: height)
        host.layoutSubtreeIfNeeded()
        let fitting = host.fittingSize
        return CGSize(width: max(fitting.width, host.bounds.width), height: fitting.height)
        #elseif canImport(UIKit)
        let host = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: width, height: height))
        window.rootViewController = host
        window.makeKeyAndVisible()
        host.view.frame = CGRect(x: 0, y: 0, width: width, height: height)
        host.view.setNeedsLayout()
        host.view.layoutIfNeeded()
        window.layoutIfNeeded()
        let fitted = host.sizeThatFits(in: CGSize(width: width, height: CGFloat.greatestFiniteMagnitude))
        return fitted
        #endif
    }

    private static func makeCustom131Manifest(
        typeId: String,
        schemaVersion: UInt32 = 1,
        fields: [String: ArcaMarkValue] = [:],
        slots: [String: ArcaMarkValue] = [:],
        capabilities: [String] = ["core.container"]
    ) throws -> ArcaMarkValue {
        let cmd: (String, String) -> ArcaMarkValue = { name, runtimeCommand in
            .map([
                ("atomic", .bool(true)),
                ("name", .text(name)),
                ("runtime_command", .text(runtimeCommand)),
            ])
        }
        var commands: [ArcaMarkValue] = [
            cmd("create", "CreateComponent"),
            cmd("attach", "AttachComponent"),
            cmd("move", "MoveComponent"),
            cmd("detach", "DetachComponent"),
            cmd("tombstone", "TombstoneComponent"),
            cmd("restore", "RestoreComponent"),
            cmd("set_field", "SetField"),
        ]
        if fields.values.contains(where: { val in
            if case .map(let pairs) = val {
                return pairs.contains(where: { $0.0 == "kind" && $0.1 == .text("owned_resource") })
            }
            return false
        }) {
            commands.append(cmd("insert_text", "InsertText"))
            commands.append(cmd("delete_text", "DeleteText"))
            commands.append(cmd("set_mark", "SetMark"))
            commands.append(cmd("clear_mark", "ClearMark"))
            commands.append(cmd("insert_inline", "InsertInline"))
        }

        let manifestValue: ArcaMarkValue = .map([
            ("anchors", .array([])),
            ("capabilities", .array(capabilities.map { .text($0) })),
            ("commands", .array(commands)),
            ("fields", .map(fields.map { ($0.key, $0.value) })),
            ("manifest_format", .int(1)),
            ("migration_policy", .text("explicit_only")),
            ("schema_version", .int(Int64(schemaVersion))),
            ("slots", .map(slots.map { ($0.key, $0.value) })),
            ("state_profile", .text("core.generic.v1")),
            ("type_id", .text(typeId)),
        ])
        let encoded = ArcaCborCodec.encodeMarkValue(manifestValue)
        return .rawCanonicalCbor(encoded)
    }

    // MARK: - (a) 100% 24-Definition Official Registry Coverage

    func testStandardRegistryCoversAll24OfficialDefinitions() throws {
        let definitions: [(typeId: String, schemaVersion: UInt32)]
        #if os(macOS)
        let registryURL = Self.repoRootURL()
            .appendingPathComponent("schemas", isDirectory: true)
            .appendingPathComponent("component-registry-official.json")
        let data = try Data(contentsOf: registryURL)
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let rawDefs = root["definitions"] as? [[String: Any]] else {
            XCTFail("Failed to parse schemas/component-registry-official.json")
            return
        }
        definitions = try rawDefs.map { entry in
            guard let tid = entry["type_id"] as? String,
                  let ver = entry["schema_version"] as? Int else {
                throw ArcaError.conformanceFailure("Malformed definition entry in official registry JSON")
            }
            return (typeId: tid, schemaVersion: UInt32(ver))
        }.sorted { $0.typeId < $1.typeId }
        #else
        definitions = Self.expectedOfficialDefinitions
        #endif

        XCTAssertEqual(definitions.count, 24, "Official registry must contain exactly 24 definitions")
        XCTAssertEqual(ArcaBlockRendererRegistry.officialTypeIds.count, 24)
        XCTAssertEqual(ArcaBlockRendererRegistry.officialTypeIds, definitions.map(\.typeId))

        let standard = ArcaBlockRendererRegistry.standard
        for def in definitions {
            XCTAssertTrue(
                standard.hasExplicitRenderer(typeId: def.typeId, schemaVersion: def.schemaVersion),
                "ArcaBlockRendererRegistry.standard is missing explicit renderer for \(def.typeId)@\(def.schemaVersion)"
            )
            XCTAssertTrue(
                standard.hasRenderer(typeId: def.typeId, schemaVersion: def.schemaVersion),
                "ArcaBlockRendererRegistry.standard must resolve \(def.typeId)@\(def.schemaVersion)"
            )
        }

        XCTAssertFalse(
            standard.hasExplicitRenderer(typeId: "vendor.unregistered", schemaVersion: 1),
            "Unregistered types must NOT claim an explicit renderer"
        )
    }

    // MARK: - (b) ArcaRichTextView Inline & Mark Segmentation

    @MainActor
    func testStoredRichTextLinksUsePasteSchemePolicy() {
        let text = "Reference"
        let linkRange = ArcaScalarRange(start: 0, end: UInt64(text.unicodeScalars.count))
        let underline = ArcaMarkRangeView(key: "core.underline", range: ArcaScalarRange(start: 0, end: 1), value: .bool(true))
        let cases: [(raw: String, allowed: Bool)] = [
            ("http://example.com", true),
            ("https://example.com/reference", true),
            ("mailto:reader@example.com", true),
            ("https:/reference", false),
            ("mailto:", false),
            ("/reference", false),
            ("arca-fixture:reference", false),
        ]
        for (raw, allowed) in cases {
            let expectedURL = allowed ? raw : nil
            let link = ArcaMarkRangeView(key: "core.link", range: linkRange, value: .map([("url", .text(raw))]))
            let marks = [underline, link]
            let segments = ArcaRichTextSegments.segment(visibleText: text, marks: marks, inlines: [])
            guard segments.count == 1, case .text(let attributed) = segments[0] else {
                XCTFail("Expected a single attributed text segment for \(raw)")
                continue
            }
            XCTAssertEqual(String(attributed.characters), text)
            XCTAssertEqual(attributed.runs.compactMap { $0.link }.first?.absoluteString, expectedURL, raw)
            XCTAssertEqual(attributed.runs.first?.underlineStyle, .single, raw)

            let native = ArcaRichTextAttributes.nsAttributedString(visibleText: text, marks: marks, inlines: [])
            XCTAssertEqual(native.string, text)
            let nativeLink = native.attribute(.link, at: 1, effectiveRange: nil) as? URL
            XCTAssertEqual(nativeLink?.absoluteString, expectedURL, raw)
            XCTAssertEqual(native.attribute(.underlineStyle, at: 0, effectiveRange: nil) as? Int, NSUnderlineStyle.single.rawValue, raw)
        }
    }

    @MainActor
    func testRichTextActivationValidatesBeforeSelectingAnOpener() throws {
        let allowed = try XCTUnwrap(URL(string: "https://example.com/reference"))
        let blocked = try XCTUnwrap(URL(string: "arca-fixture:reference"))
        let defaultView = ArcaRichTextView(visibleText: "Reference")
        let callbacks = CounterBox()
        let hostView = ArcaRichTextView(
            visibleText: "Reference",
            actions: ArcaBlockActions(onActivateLink: { url in
                XCTAssertEqual(url, allowed)
                callbacks.increment()
            })
        )
        var sentToSystem: [URL] = []
        for (view, url) in [(defaultView, blocked), (hostView, blocked), (hostView, allowed), (defaultView, allowed)] {
            _ = view.activateLink(url) { destination in
                sentToSystem.append(destination)
                return .handled
            }
        }
        XCTAssertEqual(sentToSystem, [allowed])
        XCTAssertEqual(callbacks.value, 1)
    }

    @MainActor
    func testRichTextSegmentationCoversAll14MarksAll4InlinesAndSurrogateEmojiOffsets() throws {
        // 1. Plain text segment
        let plainSegments = ArcaRichTextSegments.segment(
            visibleText: "Hello ArcaNine",
            marks: [],
            inlines: []
        )
        XCTAssertEqual(plainSegments.count, 1)
        if case .text(let attr) = plainSegments[0] {
            XCTAssertEqual(String(attr.characters), "Hello ArcaNine")
        } else {
            XCTFail("Expected .text segment")
        }

        // 2. All 14 marks on one rich sentence
        let markedText = "Bold Italic Under Strike Code Kbd Sub Sup High Color Bg Size Family Link"
        let totalScalars = UInt64(markedText.unicodeScalars.count)
        let all14Marks: [ArcaMarkRangeView] = [
            ArcaMarkRangeView(key: "core.bold", range: ArcaScalarRange(start: 0, end: 4), value: .bool(true)),
            ArcaMarkRangeView(key: "core.italic", range: ArcaScalarRange(start: 5, end: 11), value: .bool(true)),
            ArcaMarkRangeView(key: "core.underline", range: ArcaScalarRange(start: 12, end: 17), value: .bool(true)),
            ArcaMarkRangeView(key: "core.strikethrough", range: ArcaScalarRange(start: 18, end: 24), value: .bool(true)),
            ArcaMarkRangeView(key: "core.code", range: ArcaScalarRange(start: 25, end: 29), value: .bool(true)),
            ArcaMarkRangeView(key: "core.kbd", range: ArcaScalarRange(start: 30, end: 33), value: .bool(true)),
            ArcaMarkRangeView(key: "core.subscript", range: ArcaScalarRange(start: 34, end: 37), value: .bool(true)),
            ArcaMarkRangeView(key: "core.superscript", range: ArcaScalarRange(start: 38, end: 41), value: .bool(true)),
            ArcaMarkRangeView(key: "core.highlight", range: ArcaScalarRange(start: 42, end: 46), value: .bool(true)),
            ArcaMarkRangeView(key: "core.color", range: ArcaScalarRange(start: 47, end: 52), value: .text("#cc2200")),
            ArcaMarkRangeView(key: "core.background-color", range: ArcaScalarRange(start: 53, end: 55), value: .text("#ddeeff")),
            ArcaMarkRangeView(key: "core.font-size", range: ArcaScalarRange(start: 56, end: 60), value: .text("20px")),
            ArcaMarkRangeView(key: "core.font-family", range: ArcaScalarRange(start: 61, end: 67), value: .text("Georgia, serif")),
            ArcaMarkRangeView(key: "core.link", range: ArcaScalarRange(start: 68, end: totalScalars), value: .text("https://arcanine.dev")),
        ]
        let markedSegments = ArcaRichTextSegments.segment(
            visibleText: markedText,
            marks: all14Marks,
            inlines: []
        )
        XCTAssertEqual(markedSegments.count, 1)
        if case .text(let attr) = markedSegments[0] {
            XCTAssertEqual(String(attr.characters), markedText)
            let hasLink = attr.runs.contains { $0.link == URL(string: "https://arcanine.dev") }
            let hasUnderline = attr.runs.contains { $0.underlineStyle == .single }
            let hasStrike = attr.runs.contains { $0.strikethroughStyle == .single }
            let hasSubscript = attr.runs.contains { ($0.baselineOffset ?? 0) < 0 }
            let hasSuperscript = attr.runs.contains { ($0.baselineOffset ?? 0) > 0 }
            XCTAssertTrue(hasLink)
            XCTAssertTrue(hasUnderline)
            XCTAssertTrue(hasStrike)
            XCTAssertTrue(hasSubscript)
            XCTAssertTrue(hasSuperscript)
        } else {
            XCTFail("Expected attributed .text segment")
        }

        // 3. Surrogate-pair emoji (🚀 = 2 UTF-16, 1 scalar; 👨‍👩‍👧‍👦 = 11 UTF-16, 7 scalars) before all 4 U+FFFC inline atoms
        let prefix = "🚀👨‍👩‍👧‍👦 Hi "
        let prefixScalarCount = UInt64(prefix.unicodeScalars.count) // 1 + 7 + 4 = 12 scalars (17 UTF-16)
        let sep1 = " on "
        let sep2 = " math "
        let sep3 = " ref"
        let tail = " end"

        let mentionIdx = prefixScalarCount
        let dateIdx = mentionIdx + 1 + UInt64(sep1.unicodeScalars.count)
        let eqIdx = dateIdx + 1 + UInt64(sep2.unicodeScalars.count)
        let fnIdx = eqIdx + 1 + UInt64(sep3.unicodeScalars.count)

        let combined = "\(prefix)\u{FFFC}\(sep1)\u{FFFC}\(sep2)\u{FFFC}\(sep3)\u{FFFC}\(tail)"
        let inlines: [ArcaInlineView] = [
            ArcaInlineView(index: mentionIdx, kind: ArcaInlineKind.mention.rawValue, value: .map([("label", .text("Ada")), ("ref", .text("user:ada"))])),
            ArcaInlineView(index: dateIdx, kind: ArcaInlineKind.date.rawValue, value: .map([("value", .text("2026-11-30"))])),
            ArcaInlineView(index: eqIdx, kind: ArcaInlineKind.inlineEquation.rawValue, value: .map([("tex", .text("E=mc^2"))])),
            ArcaInlineView(index: fnIdx, kind: ArcaInlineKind.footnoteReference.rawValue, value: .map([("identifier", .text("note-alpha"))])),
        ]
        let footnoteIndex = ArcaFootnoteIndex(entries: [
            ArcaFootnoteEntry(componentId: ArcaId(repeating: 0x99), identifier: "note-alpha", ordinal: 1)
        ])
        let boldTailMark = ArcaMarkRangeView(
            key: "core.bold",
            range: ArcaScalarRange(start: fnIdx + 1, end: UInt64(combined.unicodeScalars.count)),
            value: .bool(true)
        )

        let segments = ArcaRichTextSegments.segment(
            visibleText: combined,
            marks: [boldTailMark],
            inlines: inlines,
            footnoteIndex: footnoteIndex
        )

        // Expected: text(prefix), mention, text(sep1), date, text(sep2), inlineEq, text(sep3), footnoteRef, text(tail)
        XCTAssertEqual(segments.count, 9)

        if case .text(let firstText) = segments[0] {
            XCTAssertEqual(String(firstText.characters), prefix)
        } else {
            XCTFail("Segment 0 must be prefix text with intact surrogate-pair emoji")
        }

        if case .inlineAtom(let atom, let label) = segments[1] {
            XCTAssertEqual(atom.kind, ArcaInlineKind.mention.rawValue)
            XCTAssertEqual(label, "@Ada")
        } else {
            XCTFail("Segment 1 must be core.mention")
        }

        if case .inlineAtom(let atom, let label) = segments[3] {
            XCTAssertEqual(atom.kind, ArcaInlineKind.date.rawValue)
            XCTAssertTrue(label.contains("2026-11-30"))
        } else {
            XCTFail("Segment 3 must be core.date")
        }

        if case .inlineAtom(let atom, let label) = segments[5] {
            XCTAssertEqual(atom.kind, ArcaInlineKind.inlineEquation.rawValue)
            XCTAssertEqual(label, "∑ E=mc^2")
        } else {
            XCTFail("Segment 5 must be core.inline-equation")
        }

        if case .inlineAtom(let atom, let label) = segments[7] {
            XCTAssertEqual(atom.kind, ArcaInlineKind.footnoteReference.rawValue)
            XCTAssertEqual(label, "[1]", "Footnote reference pill must resolve derived 1-based ordinal from ArcaFootnoteIndex")
        } else {
            XCTFail("Segment 7 must be core.footnote-reference")
        }

        if case .text(let lastText) = segments[8] {
            XCTAssertEqual(String(lastText.characters), tail)
            XCTAssertTrue(
                lastText.runs.contains { $0.inlinePresentationIntent?.contains(.stronglyEmphasized) == true },
                "Trailing mark range must remain aligned after surrogate-pair emoji and 4 inline atoms"
            )
        } else {
            XCTFail("Segment 8 must be bold trailing text")
        }

        // Host ArcaRichTextView live to verify non-zero layout on macOS 26 / iOS 26.
        let richView = ArcaRichTextView(
            visibleText: combined,
            marks: [boldTailMark],
            inlines: inlines,
            footnoteIndex: footnoteIndex
        )
        let size = Self.hostAndLayout(richView, width: 420, height: 160)
        XCTAssertGreaterThan(size.width, 0)
        XCTAssertGreaterThan(size.height, 0)
    }

    // MARK: - (c) Live Hosting of ALL 24 Official Blocks + Custom 131 Blocks + Unknown Fallback

    @MainActor
    func testAll24OfficialBlocksCustom131AndUnknownFallbackRenderLiveInEditableAndReadOnlyModes() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xA1),
            scopeId: ArcaId(repeating: 0xA2),
            actorId: ArcaId(repeating: 0xA3)
        )
        defer { Task { try? await doc.close() } }

        var lastRootId: ArcaId? = nil

        func attachToRoot(_ componentId: ArcaId) async throws {
            let beforeRef: ArcaBlockRef = lastRootId.map(ArcaBlockRef.component) ?? .start
            _ = try await doc.transactHostStep(
                .place(kind: .attach, componentId: componentId, target: .scopeRoot, before: beforeRef, after: .end)
            )
            lastRootId = componentId
        }

        func createBlock(
            typeId: String,
            schemaVersion: UInt32 = 1,
            fields: [(String, ArcaMarkValue)] = [],
            references: [(String, ArcaComponentReference)] = []
        ) async throws -> (componentId: ArcaId, textIds: [ArcaId]) {
            let def = try await doc.engine.resolveDefinition(typeId: typeId, schemaVersion: schemaVersion)
            let outcome = try await doc.transactHostStep(
                .createComponent(definition: def, initialFields: fields, references: references)
            )
            let compId = try XCTUnwrap(outcome.created.first(where: { $0.kind == .component })?.id)
            let texts = outcome.created.filter { $0.kind == .text }.map(\.id)
            return (compId, texts)
        }

        // 1. core.toc
        let toc = try await createBlock(typeId: "core.toc")
        try await attachToRoot(toc.componentId)

        // 2. core.heading H1..H6
        for level in 1...6 {
            let heading = try await createBlock(typeId: "core.heading", fields: [("level", .int(Int64(level)))])
            try await attachToRoot(heading.componentId)
            _ = try await doc.insertText(textId: heading.textIds[0], scalarIndex: 0, text: "Heading Level \(level)")
        }

        // 3. core.paragraph (plain + bulleted + numbered + task)
        let plainPara = try await createBlock(
            typeId: "core.paragraph",
            fields: [("text_align", .text("left")), ("line_height", .text("1.5"))]
        )
        try await attachToRoot(plainPara.componentId)
        _ = try await doc.insertText(textId: plainPara.textIds[0], scalarIndex: 0, text: "Plain paragraph with bold text.")
        _ = try await doc.transactHostStep(
            .setMark(
                textId: plainPara.textIds[0],
                startScalar: 21,
                endScalar: 25,
                key: "core.bold",
                value: .bool(true),
                boundary: .expanding
            )
        )

        let bulletPara = try await createBlock(
            typeId: "core.paragraph",
            fields: [("list_type", .text("bulleted")), ("indent", .int(0))]
        )
        try await attachToRoot(bulletPara.componentId)
        _ = try await doc.insertText(textId: bulletPara.textIds[0], scalarIndex: 0, text: "Bulleted item")

        let numberedPara = try await createBlock(
            typeId: "core.paragraph",
            fields: [("list_type", .text("numbered")), ("list_id", .text("num-1")), ("indent", .int(0))]
        )
        try await attachToRoot(numberedPara.componentId)
        _ = try await doc.insertText(textId: numberedPara.textIds[0], scalarIndex: 0, text: "Numbered item")

        let taskPara = try await createBlock(
            typeId: "core.paragraph",
            fields: [("list_type", .text("task")), ("checked", .bool(false))]
        )
        try await attachToRoot(taskPara.componentId)
        _ = try await doc.insertText(textId: taskPara.textIds[0], scalarIndex: 0, text: "Task checklist item")

        // 4. core.blockquote + nested paragraph
        let quote = try await createBlock(typeId: "core.blockquote")
        try await attachToRoot(quote.componentId)
        let quoteChild = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: quoteChild.componentId, target: .slot(parent: quote.componentId, slot: "content"), before: .start, after: .end)
        )
        _ = try await doc.insertText(textId: quoteChild.textIds[0], scalarIndex: 0, text: "Quoted collaborative prose.")

        // 5. core.callout + nested paragraph
        let callout = try await createBlock(
            typeId: "core.callout",
            fields: [("variant", .text("tip")), ("icon", .text("💡")), ("background_color", .text("#ecfdf5"))]
        )
        try await attachToRoot(callout.componentId)
        let calloutChild = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: calloutChild.componentId, target: .slot(parent: callout.componentId, slot: "content"), before: .start, after: .end)
        )
        _ = try await doc.insertText(textId: calloutChild.textIds[0], scalarIndex: 0, text: "Callout body text.")

        // 6. core.details + summary + content
        let details = try await createBlock(typeId: "core.details")
        try await attachToRoot(details.componentId)
        let detailsSummary = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: detailsSummary.componentId, target: .slot(parent: details.componentId, slot: "summary"), before: .start, after: .end)
        )
        _ = try await doc.insertText(textId: detailsSummary.textIds[0], scalarIndex: 0, text: "Toggle details summary")
        let detailsBody = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: detailsBody.componentId, target: .slot(parent: details.componentId, slot: "content"), before: .start, after: .end)
        )
        _ = try await doc.insertText(textId: detailsBody.textIds[0], scalarIndex: 0, text: "Hidden details content")

        // 7. core.code-block
        let codeBlock = try await createBlock(typeId: "core.code-block", fields: [("language", .text("swift"))])
        try await attachToRoot(codeBlock.componentId)
        _ = try await doc.insertText(textId: codeBlock.textIds[0], scalarIndex: 0, text: "let x = 42")

        // 8. core.equation
        let equation = try await createBlock(typeId: "core.equation")
        try await attachToRoot(equation.componentId)
        _ = try await doc.insertText(textId: equation.textIds[0], scalarIndex: 0, text: "\\int_0^1 x^2 \\, dx = \\frac{1}{3}")

        // 9. core.horizontal-rule
        let hr = try await createBlock(typeId: "core.horizontal-rule")
        try await attachToRoot(hr.componentId)

        // 10. core.footnote-definition
        let footnote = try await createBlock(typeId: "core.footnote-definition", fields: [("identifier", .text("fn1"))])
        try await attachToRoot(footnote.componentId)
        let fnBody = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: fnBody.componentId, target: .slot(parent: footnote.componentId, slot: "content"), before: .start, after: .end)
        )
        _ = try await doc.insertText(textId: fnBody.textIds[0], scalarIndex: 0, text: "Footnote explanation text.")

        // 11 & 12. core.column-group + core.column
        let colGroup = try await createBlock(typeId: "core.column-group")
        try await attachToRoot(colGroup.componentId)
        let colA = try await createBlock(typeId: "core.column", fields: [("width", .text("40%"))])
        let colB = try await createBlock(typeId: "core.column", fields: [("width", .text("60%"))])
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colA.componentId, target: .slot(parent: colGroup.componentId, slot: "columns"), before: .start, after: .end)
        )
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colB.componentId, target: .slot(parent: colGroup.componentId, slot: "columns"), before: .component(colA.componentId), after: .end)
        )
        let colWeights = ArcaColumnGroupBlockView.normalizedWeights(columnIds: [colA.componentId, colB.componentId], dataSource: doc)
        XCTAssertEqual(colWeights.count, 2)
        XCTAssertEqual(colWeights[0], 0.4, accuracy: 0.001)
        XCTAssertEqual(colWeights[1], 0.6, accuracy: 0.001)
        let colAChild = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colAChild.componentId, target: .slot(parent: colA.componentId, slot: "content"), before: .start, after: .end)
        )
        _ = try await doc.insertText(textId: colAChild.textIds[0], scalarIndex: 0, text: "Left column")
        let colBChild = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: colBChild.componentId, target: .slot(parent: colB.componentId, slot: "content"), before: .start, after: .end)
        )
        _ = try await doc.insertText(textId: colBChild.textIds[0], scalarIndex: 0, text: "Right column")

        // 13..17. core.image, core.video, core.audio, core.file, core.media-embed
        let img = try await createBlock(
            typeId: "core.image",
            fields: [("align", .text("center")), ("width", .text("360")), ("url", .text("https://example.com/photo.png"))]
        )
        try await attachToRoot(img.componentId)
        _ = try await doc.insertText(textId: img.textIds[0], scalarIndex: 0, text: "Image caption")

        let video = try await createBlock(
            typeId: "core.video",
            fields: [("align", .text("center")), ("width", .text("420")), ("url", .text("https://example.com/demo.mp4")), ("provider", .text("vimeo"))]
        )
        try await attachToRoot(video.componentId)
        _ = try await doc.insertText(textId: video.textIds[0], scalarIndex: 0, text: "Video caption")

        let audio = try await createBlock(
            typeId: "core.audio",
            fields: [("align", .text("left")), ("url", .text("https://example.com/podcast.mp3")), ("provider", .text("audio"))]
        )
        try await attachToRoot(audio.componentId)
        _ = try await doc.insertText(textId: audio.textIds[0], scalarIndex: 0, text: "Audio caption")

        let file = try await createBlock(
            typeId: "core.file",
            fields: [("name", .text("architecture.pdf")), ("align", .text("left")), ("url", .text("https://example.com/architecture.pdf"))]
        )
        try await attachToRoot(file.componentId)
        _ = try await doc.insertText(textId: file.textIds[0], scalarIndex: 0, text: "File caption")

        let embed = try await createBlock(
            typeId: "core.media-embed",
            fields: [("url", .text("https://example.com/embed/123")), ("provider", .text("youtube")), ("source_kind", .text("iframe"))]
        )
        try await attachToRoot(embed.componentId)
        _ = try await doc.insertText(textId: embed.textIds[0], scalarIndex: 0, text: "Embed caption")

        // 18. core.excalidraw with rectangle, ellipse, diamond, line, arrow, text, freedraw
        let excalidraw = try await createBlock(
            typeId: "core.excalidraw",
            fields: [("app_state", .map([("viewBackgroundColor", .text("#fafafa"))]))]
        )
        try await attachToRoot(excalidraw.componentId)
        let excalidrawElements: [(String, ArcaMarkValue)] = [
            ("el-rect", .map([
                ("backgroundColor", .text("#dbeafe")),
                ("height", .int(60)),
                ("id", .text("el-rect")),
                ("index", .text("a0")),
                ("strokeColor", .text("#1d4ed8")),
                ("type", .text("rectangle")),
                ("width", .int(110)),
                ("x", .int(10)),
                ("y", .int(10)),
            ])),
            ("el-ellipse", .map([
                ("backgroundColor", .text("#dcfce7")),
                ("height", .int(50)),
                ("id", .text("el-ellipse")),
                ("index", .text("a1")),
                ("strokeColor", .text("#15803d")),
                ("type", .text("ellipse")),
                ("width", .int(80)),
                ("x", .int(140)),
                ("y", .int(15)),
            ])),
            ("el-diamond", .map([
                ("backgroundColor", .text("#fef9c3")),
                ("height", .int(54)),
                ("id", .text("el-diamond")),
                ("index", .text("a2")),
                ("strokeColor", .text("#a16207")),
                ("type", .text("diamond")),
                ("width", .int(64)),
                ("x", .int(240)),
                ("y", .int(12)),
            ])),
            ("el-line", .map([
                ("height", .int(20)),
                ("id", .text("el-line")),
                ("index", .text("a3")),
                ("points", .array([.array([.int(0), .int(0)]), .array([.int(70), .int(18)])])),
                ("strokeColor", .text("#334155")),
                ("type", .text("line")),
                ("width", .int(70)),
                ("x", .int(20)),
                ("y", .int(95)),
            ])),
            ("el-arrow", .map([
                ("height", .int(24)),
                ("id", .text("el-arrow")),
                ("index", .text("a4")),
                ("points", .array([.array([.int(0), .int(0)]), .array([.int(80), .int(0)])])),
                ("strokeColor", .text("#dc2626")),
                ("type", .text("arrow")),
                ("width", .int(80)),
                ("x", .int(110)),
                ("y", .int(100)),
            ])),
            ("el-text", .map([
                ("fontSize", .int(16)),
                ("height", .int(24)),
                ("id", .text("el-text")),
                ("index", .text("a5")),
                ("strokeColor", .text("#0f172a")),
                ("text", .text("ArcaNine Canvas")),
                ("type", .text("text")),
                ("width", .int(130)),
                ("x", .int(200)),
                ("y", .int(92)),
            ])),
            ("el-freedraw", .map([
                ("height", .int(30)),
                ("id", .text("el-freedraw")),
                ("index", .text("a6")),
                ("points", .array([.array([.int(0), .int(0)]), .array([.int(15), .int(12)]), .array([.int(32), .int(4)]), .array([.int(48), .int(20)])])),
                ("strokeColor", .text("#7c3aed")),
                ("type", .text("freedraw")),
                ("width", .int(48)),
                ("x", .int(20)),
                ("y", .int(130)),
            ])),
        ]
        for (key, value) in excalidrawElements {
            try await doc.setBlockField(componentId: excalidraw.componentId, field: "elements", key: key, value: value)
        }

        // 19, 20, 21. core.table + core.table-column + core.table-row (header + col_span + row_span)
        let table = try await createBlock(typeId: "core.table", fields: [("margin_left", .text("8"))])
        try await attachToRoot(table.componentId)
        let tc1 = try await createBlock(typeId: "core.table-column", fields: [("width", .text("140"))])
        let tc2 = try await createBlock(typeId: "core.table-column", fields: [("width", .text("160"))])
        let tc3 = try await createBlock(typeId: "core.table-column", fields: [("width", .text("140"))])
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tc1.componentId, target: .slot(parent: table.componentId, slot: "columns"), before: .start, after: .end))
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tc2.componentId, target: .slot(parent: table.componentId, slot: "columns"), before: .component(tc1.componentId), after: .end))
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tc3.componentId, target: .slot(parent: table.componentId, slot: "columns"), before: .component(tc2.componentId), after: .end))

        let tr1 = try await createBlock(typeId: "core.table-row", fields: [("height", .text("36"))])
        let tr2 = try await createBlock(typeId: "core.table-row", fields: [("height", .text("36"))])
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tr1.componentId, target: .slot(parent: table.componentId, slot: "rows"), before: .start, after: .end))
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: tr2.componentId, target: .slot(parent: table.componentId, slot: "rows"), before: .component(tr1.componentId), after: .end))
        try await doc.setBlockField(
            componentId: tr1.componentId,
            field: "cell_attributes",
            key: tc1.componentId.hex,
            value: .map([("background", .text("#eef2ff")), ("col_span", .int(2)), ("header", .bool(true)), ("row_span", .int(2))])
        )
        try await doc.setBlockField(
            componentId: tr1.componentId,
            field: "cell_attributes",
            key: tc3.componentId.hex,
            value: .map([("header", .bool(true))])
        )
        let cellMergedPara = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: cellMergedPara.componentId, target: .slot(parent: tr1.componentId, slot: "cell:\(tc1.componentId.hex)"), before: .start, after: .end))
        _ = try await doc.insertText(textId: cellMergedPara.textIds[0], scalarIndex: 0, text: "2x2 Header")
        let cellR1C3Para = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: cellR1C3Para.componentId, target: .slot(parent: tr1.componentId, slot: "cell:\(tc3.componentId.hex)"), before: .start, after: .end))
        _ = try await doc.insertText(textId: cellR1C3Para.textIds[0], scalarIndex: 0, text: "Score")
        let cellR2C3Para = try await createBlock(typeId: "core.paragraph")
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: cellR2C3Para.componentId, target: .slot(parent: tr2.componentId, slot: "cell:\(tc3.componentId.hex)"), before: .start, after: .end))
        _ = try await doc.insertText(textId: cellR2C3Para.textIds[0], scalarIndex: 0, text: "98")

        // 22, 23, 24. core.dataset + core.table-view + core.chart-view
        let dsOutcome = try await doc.transact(commands: [
            .createDataset(fields: [
                ArcaDatasetFieldSpec(fieldId: "quarter", fieldType: .text),
                ArcaDatasetFieldSpec(fieldId: "users", fieldType: .int),
            ])
        ])
        let datasetId = try XCTUnwrap(dsOutcome.created.first(where: { $0.kind == .component })?.id)
        try await attachToRoot(datasetId)
        _ = try await doc.transact(commands: [
            .setDatasetCell(datasetId: datasetId, rowId: "q1", fieldId: "quarter", value: .text("Q1")),
            .setDatasetCell(datasetId: datasetId, rowId: "q1", fieldId: "users", value: .int(120)),
            .setDatasetCell(datasetId: datasetId, rowId: "q2", fieldId: "quarter", value: .text("Q2")),
            .setDatasetCell(datasetId: datasetId, rowId: "q2", fieldId: "users", value: .int(240)),
        ])
        let tvOutcome = try await doc.transact(commands: [.createTableView(datasetId: datasetId)])
        let tableViewId = try XCTUnwrap(tvOutcome.created.first(where: { $0.kind == .component })?.id)
        try await attachToRoot(tableViewId)
        let cvOutcome = try await doc.transact(commands: [
            .createChartView(datasetId: datasetId, labelField: "quarter", valueField: "users")
        ])
        let chartViewId = try XCTUnwrap(cvOutcome.created.first(where: { $0.kind == .component })?.id)
        try await attachToRoot(chartViewId)

        // Custom 131 definitions: irrumpe.gallery@1, irrumpe.mention-card@1, plus unregistered vendor.unknown-widget@1
        let galleryManifest = try Self.makeCustom131Manifest(
            typeId: "irrumpe.gallery",
            fields: [
                "title": .map([
                    ("immutable", .bool(false)),
                    ("kind", .text("profile_state")),
                    ("required", .bool(false)),
                    ("state_class", .text("replicated")),
                    ("value_schema", .map([("max_bytes", .int(128)), ("type", .text("text"))])),
                ])
            ]
        )
        let mentionCardManifest = try Self.makeCustom131Manifest(
            typeId: "irrumpe.mention-card",
            fields: [
                "handle": .map([
                    ("immutable", .bool(false)),
                    ("kind", .text("profile_state")),
                    ("required", .bool(false)),
                    ("state_class", .text("replicated")),
                    ("value_schema", .map([("max_bytes", .int(64)), ("type", .text("text"))])),
                ])
            ]
        )
        let unknownManifest = try Self.makeCustom131Manifest(typeId: "vendor.unknown-widget")
        _ = try await doc.transactHostStep(
            .appendRegistryDefinitions(definitions: [galleryManifest, mentionCardManifest, unknownManifest])
        )
        let galleryBlock = try await createBlock(typeId: "irrumpe.gallery", fields: [("title", .text("Launch Gallery"))])
        try await attachToRoot(galleryBlock.componentId)
        let mentionCardBlock = try await createBlock(typeId: "irrumpe.mention-card", fields: [("handle", .text("@francisco"))])
        try await attachToRoot(mentionCardBlock.componentId)
        let unknownBlock = try await createBlock(typeId: "vendor.unknown-widget")
        try await attachToRoot(unknownBlock.componentId)

        // Register custom 131 renderers on top of ArcaBlockRendererRegistry.standard
        let galleryRendered = CounterBox()
        let mentionCardRendered = CounterBox()
        let registry = ArcaBlockRendererRegistry.standard
            .registering(typeId: "irrumpe.gallery", schemaVersion: 1) { ctx in
                galleryRendered.increment()
                return Text("Gallery: \(ctx.block.stringField("title") ?? "")")
                    .padding(8)
            }
            .registering(typeId: "irrumpe.mention-card", schemaVersion: 1) { ctx in
                mentionCardRendered.increment()
                return Text("Card: \(ctx.block.stringField("handle") ?? "")")
                    .padding(8)
            }

        // Verify all 24 official types exist inside the document's live blocks!
        let presentOfficialTypes = Set(doc.blocks.values.map(\.typeId))
        for def in Self.expectedOfficialDefinitions {
            XCTAssertTrue(
                presentOfficialTypes.contains(def.typeId),
                "Document fixture must contain live block of type \(def.typeId)"
            )
        }

        // Expand details so its content slot renders as well
        let localState = ArcaBlockLocalState(detailsOpen: [details.componentId: true])

        // Host in read-only mode
        let readOnlyView = ArcaDocumentView(
            document: doc,
            registry: registry,
            theme: .default,
            isEditable: false,
            actions: .none,
            localState: localState
        )
        let readOnlySize = Self.hostAndLayout(readOnlyView, width: 640, height: 2400)
        XCTAssertGreaterThan(readOnlySize.width, 0)
        XCTAssertGreaterThan(readOnlySize.height, 0)

        // Host in editable mode
        let editableView = ArcaDocumentView(
            document: doc,
            registry: registry,
            theme: .default,
            isEditable: true,
            actions: .none,
            localState: localState
        )
        let editableSize = Self.hostAndLayout(editableView, width: 640, height: 2400)
        XCTAssertGreaterThan(editableSize.width, 0)
        XCTAssertGreaterThan(editableSize.height, 0)

        XCTAssertGreaterThanOrEqual(galleryRendered.value, 1, "Custom 131 irrumpe.gallery@1 renderer must be invoked")
        XCTAssertGreaterThanOrEqual(mentionCardRendered.value, 1, "Custom 131 irrumpe.mention-card@1 renderer must be invoked")

        let mainThreadTurns = await doc.engine.mainThreadTurnCount
        XCTAssertEqual(mainThreadTurns, 0, "Zero FFI turns may execute on Thread.isMainThread")
    }

    // MARK: - (d) ArcaThinDocumentStore (FFI-Free) Hosting

    @MainActor
    func testThinDocumentStoreHostsCleanlyWithoutFFI() {
        let thinStore = ArcaThinDocumentStore(
            documentId: ArcaId(repeating: 0xB1),
            scopeId: ArcaId(repeating: 0xB2)
        )
        let view = ArcaDocumentView(
            thinStore: thinStore,
            registry: .standard,
            theme: .default,
            isEditable: false
        )
        let size = Self.hostAndLayout(view, width: 420, height: 240)
        XCTAssertGreaterThan(size.width, 0)
        XCTAssertGreaterThanOrEqual(size.height, 0)
    }

    #if os(macOS)
    @MainActor
    func testThinDocumentStoreRendersPopulatedBlocksAndReactivelyUpdates() async throws {
        let docId = ArcaId(repeating: 0xB3)
        let scopeId = ArcaId(repeating: 0xB4)
        let server = try ArcaManagedRelayServer.start(documentId: docId, scopeId: scopeId)
        let thinStore = ArcaThinDocumentStore(documentId: docId, scopeId: scopeId)
        do {
            _ = try await thinStore.connect(url: server.url, preloadTree: true)

            // 1. Heading
            _ = try await thinStore.appendHeading(level: 1, text: "Thin Client Outline")

            // 2. Plain paragraph
            _ = try await thinStore.appendParagraph(text: "FFI-free thin store paragraph.")

            // 3. Numbered list item
            let paraDef = try thinStore.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
            let listOutcome = try await thinStore.executeStep(
                .createComponent(
                    definition: paraDef,
                    initialFields: [("list_type", .text("numbered")), ("list_style", .text("decimal"))],
                    references: []
                )
            )
            let listCompId = try XCTUnwrap(listOutcome.created.first(where: { $0.kind == .component })?.id)
            let listTextId = try XCTUnwrap(listOutcome.created.first(where: { $0.kind == .text })?.id)
            _ = try await thinStore.executeTransaction([
                .insertText(textId: listTextId, scalarIndex: 0, text: "First thin list item"),
                .place(
                    kind: .attach,
                    componentId: listCompId,
                    target: .scopeRoot,
                    before: thinStore.rootChildren.last.map(ArcaBlockRef.component) ?? .start,
                    after: .end
                ),
            ])

            // 4. Callout with nested paragraph
            let calloutDef = try thinStore.resolveDefinition(typeId: "core.callout", schemaVersion: 1)
            let calloutOutcome = try await thinStore.executeStep(
                .createComponent(definition: calloutDef, initialFields: [("variant", .text("info"))], references: [])
            )
            let calloutId = try XCTUnwrap(calloutOutcome.created.first(where: { $0.kind == .component })?.id)
            _ = try await thinStore.executeStep(
                .place(
                    kind: .attach,
                    componentId: calloutId,
                    target: .scopeRoot,
                    before: thinStore.rootChildren.last.map(ArcaBlockRef.component) ?? .start,
                    after: .end
                )
            )

            // 5. Details block
            let detailsDef = try thinStore.resolveDefinition(typeId: "core.details", schemaVersion: 1)
            let detailsOutcome = try await thinStore.executeStep(
                .createComponent(definition: detailsDef, initialFields: [], references: [])
            )
            let detailsId = try XCTUnwrap(detailsOutcome.created.first(where: { $0.kind == .component })?.id)
            _ = try await thinStore.executeStep(
                .place(
                    kind: .attach,
                    componentId: detailsId,
                    target: .scopeRoot,
                    before: thinStore.rootChildren.last.map(ArcaBlockRef.component) ?? .start,
                    after: .end
                )
            )

            // 6. Table with 1 column and 1 row
            let tableDef = try thinStore.resolveDefinition(typeId: "core.table", schemaVersion: 1)
            let colDef = try thinStore.resolveDefinition(typeId: "core.table-column", schemaVersion: 1)
            let rowDef = try thinStore.resolveDefinition(typeId: "core.table-row", schemaVersion: 1)
            let tableOutcome = try await thinStore.executeStep(.createComponent(definition: tableDef, initialFields: [], references: []))
            let tableId = try XCTUnwrap(tableOutcome.created.first(where: { $0.kind == .component })?.id)
            let colOutcome = try await thinStore.executeStep(.createComponent(definition: colDef, initialFields: [("width", .text("160"))], references: []))
            let colId = try XCTUnwrap(colOutcome.created.first(where: { $0.kind == .component })?.id)
            let rowOutcome = try await thinStore.executeStep(.createComponent(definition: rowDef, initialFields: [], references: []))
            let rowId = try XCTUnwrap(rowOutcome.created.first(where: { $0.kind == .component })?.id)
            _ = try await thinStore.executeTransaction([
                .place(
                    kind: .attach,
                    componentId: tableId,
                    target: .scopeRoot,
                    before: thinStore.rootChildren.last.map(ArcaBlockRef.component) ?? .start,
                    after: .end
                ),
                .place(kind: .attach, componentId: colId, target: .slot(parent: tableId, slot: "columns"), before: .start, after: .end),
                .place(kind: .attach, componentId: rowId, target: .slot(parent: tableId, slot: "rows"), before: .start, after: .end),
            ])

            XCTAssertEqual(thinStore.rootChildren.count, 6)
            let derivedStore = ArcaDocumentDerivedStore()
            let view = ArcaDocumentView(
                thinStore: thinStore,
                registry: .standard,
                theme: .default,
                isEditable: false,
                derivedStore: derivedStore
            )
            let sizeBefore = Self.hostAndLayout(view, width: 640, height: 1200)
            XCTAssertGreaterThan(sizeBefore.width, 0)
            XCTAssertGreaterThan(sizeBefore.height, 80)
            XCTAssertEqual(derivedStore.tocEntries.count, 1)
            XCTAssertEqual(derivedStore.tocEntries.first?.title, "Thin Client Outline")
            XCTAssertEqual(derivedStore.ordinalBox(for: listCompId).entry?.ordinal, 1)

            // Reactive update: append a second heading and re-layout -> derivedStore updates reactively!
            _ = try await thinStore.appendHeading(level: 2, text: "Reactive Second Section")
            XCTAssertEqual(thinStore.rootChildren.count, 7)
            let sizeAfter = Self.hostAndLayout(view, width: 640, height: 1200)
            XCTAssertGreaterThan(sizeAfter.height, sizeBefore.height)
            XCTAssertEqual(derivedStore.tocEntries.count, 2)
            XCTAssertEqual(derivedStore.tocEntries.last?.title, "Reactive Second Section")

            await thinStore.disconnect()
            server.stop()
        } catch {
            await thinStore.disconnect()
            server.stop()
            throw error
        }
    }
    #endif

    // MARK: - (e) Interactive Block Actions: Task Checkbox CRDT Commit vs Details Local-Only Toggle

    @MainActor
    func testTaskCheckboxCommitsCRDTFieldWhileDetailsToggleStaysLocalOnly() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xC1),
            scopeId: ArcaId(repeating: 0xC2),
            actorId: ArcaId(repeating: 0xC3)
        )
        defer { Task { try? await doc.close() } }

        let paraDef = try await doc.engine.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        let createTask = try await doc.transactHostStep(
            .createComponent(
                definition: paraDef,
                initialFields: [("list_type", .text("task")), ("checked", .bool(false))],
                references: []
            )
        )
        let taskId = try XCTUnwrap(createTask.created.first(where: { $0.kind == .component })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: taskId, target: .scopeRoot, before: .start, after: .end)
        )

        let detailsDef = try await doc.engine.resolveDefinition(typeId: "core.details", schemaVersion: 1)
        let createDetails = try await doc.transactHostStep(
            .createComponent(definition: detailsDef, initialFields: [], references: [])
        )
        let detailsId = try XCTUnwrap(createDetails.created.first(where: { $0.kind == .component })?.id)
        _ = try await doc.transactHostStep(
            .place(kind: .attach, componentId: detailsId, target: .scopeRoot, before: .component(taskId), after: .end)
        )
        _ = doc.drainOutboundChanges()

        // 1. Toggle task checkbox via interactive block action -> MUST commit SetField("checked", true)
        let hashBeforeTask = doc.stateHash
        try await ArcaBlockInteractiveActions.toggleTaskCheckbox(
            componentId: taskId,
            currentChecked: false,
            in: doc
        )
        XCTAssertEqual(doc.blockSnapshot(id: taskId)?.boolField("checked"), true)
        XCTAssertNotEqual(doc.stateHash, hashBeforeTask)
        XCTAssertGreaterThan(doc.pendingOutboundChangeCount, 0)
        _ = doc.drainOutboundChanges()

        // 2. Toggle core.details@1 -> MUST update ArcaBlockLocalState with 0 CRDT hash change & 0 outbound changes
        let hashBeforeDetails = doc.stateHash
        let localState = ArcaBlockLocalState()
        XCTAssertFalse(localState.isDetailsOpen(blockId: detailsId))
        localState.toggleDetailsOpen(for: detailsId)
        XCTAssertTrue(localState.isDetailsOpen(blockId: detailsId))
        XCTAssertEqual(doc.stateHash, hashBeforeDetails)
        XCTAssertEqual(doc.pendingOutboundChangeCount, 0)

        let mainThreadTurns = await doc.engine.mainThreadTurnCount
        XCTAssertEqual(mainThreadTurns, 0)
    }

    // MARK: - (f) Per-Block @Observable View Isolation

    @MainActor
    func testArcaBlockNodeViewIsolatesSiblingBlockObservation() async throws {
        let doc = try await ArcaObservableDocument.creatingRootText(
            documentId: ArcaId(repeating: 0xD1),
            scopeId: ArcaId(repeating: 0xD2),
            actorId: ArcaId(repeating: 0xD3)
        )
        defer { Task { try? await doc.close() } }

        let paraDef = try await doc.engine.resolveDefinition(typeId: "core.paragraph", schemaVersion: 1)
        let createA = try await doc.transactHostStep(.createComponent(definition: paraDef, initialFields: [], references: []))
        let blockAId = try XCTUnwrap(createA.created.first(where: { $0.kind == .component })?.id)
        let textAId = try XCTUnwrap(createA.created.first(where: { $0.kind == .text })?.id)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: blockAId, target: .scopeRoot, before: .start, after: .end))

        let createB = try await doc.transactHostStep(.createComponent(definition: paraDef, initialFields: [], references: []))
        let blockBId = try XCTUnwrap(createB.created.first(where: { $0.kind == .component })?.id)
        let textBId = try XCTUnwrap(createB.created.first(where: { $0.kind == .text })?.id)
        _ = try await doc.transactHostStep(.place(kind: .attach, componentId: blockBId, target: .scopeRoot, before: .component(blockAId), after: .end))

        _ = try await doc.insertText(textId: textAId, scalarIndex: 0, text: "Block A initial")
        _ = try await doc.insertText(textId: textBId, scalarIndex: 0, text: "Block B steady")

        let nodeB = ArcaBlockNodeView(
            blockId: blockBId,
            dataSource: doc,
            registry: .standard,
            theme: .default,
            derived: .empty,
            localState: ArcaBlockLocalState(),
            actions: .none,
            isEditable: false,
            focusedTextId: .constant(nil)
        )

        let blockBInvalidations = CounterBox()
        withObservationTracking {
            let snap = nodeB.observedBlockSnapshot()
            _ = snap?.fields
            if let tid = snap?.ownedTextId("text") {
                _ = nodeB.observedTextSnapshot(id: tid)?.visibleText
            }
        } onChange: {
            blockBInvalidations.increment()
        }

        // Mutate Block A text AND Block A field -> Block B observation must fire 0 invalidations!
        _ = try await doc.insertText(textId: textAId, scalarIndex: 15, text: " + edit")
        try await doc.setBlockField(componentId: blockAId, field: "text_align", value: .text("center"))

        XCTAssertEqual(blockBInvalidations.value, 0, "Mutating Block A must fire 0 @Observable invalidations on Block B's ArcaBlockNodeView")
        let mainThreadTurns = await doc.engine.mainThreadTurnCount
        XCTAssertEqual(mainThreadTurns, 0)
    }

    // MARK: - (g) All 49 Catalog-Parity-v1 Golden Families Live Hosting

    #if os(macOS)
    @MainActor
    func testCatalogParityV1GoldensAll49FamiliesRenderInArcaDocumentViewWithoutCrashOrMainThreadFFI() async throws {
        let goldenURL = Self.repoRootURL()
            .appendingPathComponent("tests", isDirectory: true)
            .appendingPathComponent("conformance", isDirectory: true)
            .appendingPathComponent("vectors", isDirectory: true)
            .appendingPathComponent("catalog-parity-v1-goldens.json")
        let data = try Data(contentsOf: goldenURL)
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let families = root["families"] as? [[String: Any]] else {
            XCTFail("Failed to parse tests/conformance/vectors/catalog-parity-v1-goldens.json")
            return
        }

        XCTAssertEqual(families.count, 51, "Expected exactly 51 golden families in catalog-parity-v1-goldens.json")

        var renderedCount = 0
        for (index, family) in families.enumerated() {
            let familyId = try XCTUnwrap(family["id"] as? String, "Missing family id at index \(index)")
            let snapHex = try XCTUnwrap(family["snapshot_blob_hex"] as? String, "Missing snapshot_blob_hex for family \(familyId)")
            let snapBytes = try Self.decodeHex(snapHex)

            var actorBytes = Data(repeating: 0x01, count: 16)
            actorBytes[15] = UInt8((index + 1) & 0xFF)
            let actorId = try ArcaId(data: actorBytes)

            let doc = try await ArcaObservableDocument.fromSnapshot(
                snapshotBytes: snapBytes,
                actorId: actorId,
                primaryTextId: .zero
            )

            // Expand any core.details blocks so their nested summary & content slots also lay out live.
            let detailsOpenMap = Dictionary(
                uniqueKeysWithValues: doc.blocks.values
                    .filter { $0.typeId == "core.details" }
                    .map { ($0.id, true) }
            )
            let localState = ArcaBlockLocalState(detailsOpen: detailsOpenMap)

            let documentView = ArcaDocumentView(
                document: doc,
                registry: .standard,
                theme: .default,
                isEditable: false,
                actions: .none,
                localState: localState
            )
            let size = Self.hostAndLayout(documentView, width: 680, height: 1200)
            XCTAssertGreaterThan(size.width, 0, "Family \(familyId) must lay out with non-zero width")
            XCTAssertGreaterThan(size.height, 0, "Family \(familyId) must lay out with non-zero height")

            let mainThreadTurns = await doc.engine.mainThreadTurnCount
            XCTAssertEqual(mainThreadTurns, 0, "Family \(familyId) must execute 0 FFI turns on Thread.isMainThread")

            try await doc.close()
            renderedCount += 1
        }

        XCTAssertEqual(renderedCount, 51, "All 51 catalog-parity-v1 golden families must be replayed and rendered")
    }
    #endif
}
