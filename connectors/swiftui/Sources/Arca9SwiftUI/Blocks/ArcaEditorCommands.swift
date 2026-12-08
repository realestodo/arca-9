import Arca9Client
import Foundation

/// Policy governing whether a component's primary owned text accepts marks and inline atoms.
public enum ArcaBlockTextPolicy: String, Equatable, Sendable {
    case rich
    case plain
}

/// Snapshot of active rich-text formatting marks at the current selection or collapsed caret.
public struct ArcaActiveMarksSnapshot: Equatable, Sendable {
    public var bold: Bool
    public var italic: Bool
    public var underline: Bool
    public var strikethrough: Bool
    public var code: Bool
    public var superscript: Bool
    public var `subscript`: Bool
    public var kbd: Bool
    public var highlight: Bool
    public var color: String?
    public var background: String?
    public var fontSize: String?
    public var fontFamily: String?
    public var linkUrl: String?

    public static let empty = ArcaActiveMarksSnapshot()

    public init(
        bold: Bool = false,
        italic: Bool = false,
        underline: Bool = false,
        strikethrough: Bool = false,
        code: Bool = false,
        superscript: Bool = false,
        `subscript`: Bool = false,
        kbd: Bool = false,
        highlight: Bool = false,
        color: String? = nil,
        background: String? = nil,
        fontSize: String? = nil,
        fontFamily: String? = nil,
        linkUrl: String? = nil
    ) {
        self.bold = bold
        self.italic = italic
        self.underline = underline
        self.strikethrough = strikethrough
        self.code = code
        self.superscript = superscript
        self.subscript = `subscript`
        self.kbd = kbd
        self.highlight = highlight
        self.color = color
        self.background = background
        self.fontSize = fontSize
        self.fontFamily = fontFamily
        self.linkUrl = linkUrl
    }

    public func isActive(_ key: String) -> Bool {
        switch ArcaEditorCommands.normalizeMarkKey(key) {
        case "core.bold": return bold
        case "core.italic": return italic
        case "core.underline": return underline
        case "core.strikethrough": return strikethrough
        case "core.code": return code
        case "core.superscript": return superscript
        case "core.subscript": return `subscript`
        case "core.kbd": return kbd
        case "core.highlight": return highlight
        case "core.color": return color != nil
        case "core.background-color": return background != nil
        case "core.font-size": return fontSize != nil
        case "core.font-family": return fontFamily != nil
        case "core.link": return linkUrl != nil
        default: return false
        }
    }
}

/// One mark mutation applied immediately after a text insertion (e.g. collapsed pending marks or rich HTML paste).
public struct ArcaPendingMarkOp: Equatable, Sendable {
    public let key: String
    /// `nil` clears the mark across the inserted range; a non-nil value sets it.
    public let value: ArcaMarkValue?
    public let boundaryMode: ArcaMarkBoundaryMode?
    /// Optional relative Unicode scalar offset within the inserted text (defaults to `0`).
    public let startOffsetScalar: UInt64?
    /// Optional relative Unicode scalar end within the inserted text (defaults to full inserted length).
    public let endOffsetScalar: UInt64?

    public init(
        key: String,
        value: ArcaMarkValue?,
        boundaryMode: ArcaMarkBoundaryMode? = nil,
        startOffsetScalar: UInt64? = nil,
        endOffsetScalar: UInt64? = nil
    ) {
        self.key = key
        self.value = value
        self.boundaryMode = boundaryMode
        self.startOffsetScalar = startOffsetScalar
        self.endOffsetScalar = endOffsetScalar
    }
}

/// Declarative specification for creating or converting any official or custom `131` block.
public enum ArcaBlockCreationSpec: Equatable, Sendable {
    case paragraph(
        text: String = "",
        listType: ArcaListKind? = nil,
        checked: Bool? = nil,
        indent: Int = 0,
        listId: String? = nil,
        listStyle: String? = nil,
        textAlign: ArcaBlockTextAlignment? = nil
    )
    case heading(
        level: Int,
        text: String = "",
        listType: ArcaListKind? = nil,
        indent: Int = 0,
        textAlign: ArcaBlockTextAlignment? = nil
    )
    case bulletedList(
        text: String = "",
        indent: Int = 0,
        listId: String? = nil,
        listStyle: String? = nil
    )
    case numberedList(
        text: String = "",
        indent: Int = 0,
        listId: String? = nil,
        listStyle: String? = nil
    )
    case taskList(
        checked: Bool = false,
        text: String = "",
        indent: Int = 0,
        listId: String? = nil,
        listStyle: String? = nil
    )
    case blockquote(text: String = "")
    case callout(
        icon: String? = nil,
        tone: String? = nil,
        backgroundColor: String? = nil,
        text: String = ""
    )
    case details(summary: String = "", content: String = "")
    case codeBlock(language: String? = nil, code: String = "")
    case horizontalRule
    case columnGroup(columnCount: Int = 2, widths: [String]? = nil)
    case table(rows: Int = 2, columns: Int = 3, hasHeaderRow: Bool = true)
    case image(
        url: String? = nil,
        sourceUrl: String? = nil,
        provider: String? = nil,
        align: ArcaMediaBoxAlignment? = nil,
        width: String? = nil,
        caption: String = "",
        blob: ArcaMarkValue? = nil
    )
    case video(
        url: String? = nil,
        sourceUrl: String? = nil,
        provider: String? = nil,
        align: ArcaMediaBoxAlignment? = nil,
        width: String? = nil,
        caption: String = "",
        blob: ArcaMarkValue? = nil
    )
    case audio(
        url: String? = nil,
        sourceUrl: String? = nil,
        provider: String? = nil,
        align: ArcaMediaBoxAlignment? = nil,
        caption: String = "",
        blob: ArcaMarkValue? = nil
    )
    case file(
        url: String? = nil,
        name: String? = nil,
        align: ArcaMediaBoxAlignment? = nil,
        width: String? = nil,
        caption: String = "",
        blob: ArcaMarkValue? = nil
    )
    case mediaEmbed(
        url: String? = nil,
        sourceUrl: String? = nil,
        provider: String? = nil,
        sourceKind: String? = nil,
        align: ArcaMediaBoxAlignment? = nil,
        width: String? = nil,
        caption: String = ""
    )
    case equation(tex: String = "")
    case toc
    case footnoteDefinition(identifier: String = "fn", text: String = "")
    case custom(
        typeId: String,
        schemaVersion: UInt32 = 1,
        definitionHash: ArcaStateHash? = nil,
        initialFields: [(String, ArcaMarkValue)] = [],
        references: [(String, ArcaComponentReference)] = [],
        initialText: String = ""
    )

    public static func == (lhs: ArcaBlockCreationSpec, rhs: ArcaBlockCreationSpec) -> Bool {
        switch (lhs, rhs) {
        case let (.paragraph(t1, lt1, c1, i1, lid1, ls1, ta1), .paragraph(t2, lt2, c2, i2, lid2, ls2, ta2)):
            return t1 == t2 && lt1 == lt2 && c1 == c2 && i1 == i2 && lid1 == lid2 && ls1 == ls2 && ta1 == ta2
        case let (.heading(l1, t1, lt1, i1, ta1), .heading(l2, t2, lt2, i2, ta2)):
            return l1 == l2 && t1 == t2 && lt1 == lt2 && i1 == i2 && ta1 == ta2
        case let (.bulletedList(t1, i1, lid1, ls1), .bulletedList(t2, i2, lid2, ls2)):
            return t1 == t2 && i1 == i2 && lid1 == lid2 && ls1 == ls2
        case let (.numberedList(t1, i1, lid1, ls1), .numberedList(t2, i2, lid2, ls2)):
            return t1 == t2 && i1 == i2 && lid1 == lid2 && ls1 == ls2
        case let (.taskList(c1, t1, i1, lid1, ls1), .taskList(c2, t2, i2, lid2, ls2)):
            return c1 == c2 && t1 == t2 && i1 == i2 && lid1 == lid2 && ls1 == ls2
        case let (.blockquote(t1), .blockquote(t2)):
            return t1 == t2
        case let (.callout(ic1, to1, bg1, t1), .callout(ic2, to2, bg2, t2)):
            return ic1 == ic2 && to1 == to2 && bg1 == bg2 && t1 == t2
        case let (.details(s1, c1), .details(s2, c2)):
            return s1 == s2 && c1 == c2
        case let (.codeBlock(l1, c1), .codeBlock(l2, c2)):
            return l1 == l2 && c1 == c2
        case (.horizontalRule, .horizontalRule), (.toc, .toc):
            return true
        case let (.columnGroup(c1, w1), .columnGroup(c2, w2)):
            return c1 == c2 && w1 == w2
        case let (.table(r1, c1, h1), .table(r2, c2, h2)):
            return r1 == r2 && c1 == c2 && h1 == h2
        case let (.image(u1, s1, p1, a1, w1, c1, b1), .image(u2, s2, p2, a2, w2, c2, b2)):
            return u1 == u2 && s1 == s2 && p1 == p2 && a1 == a2 && w1 == w2 && c1 == c2 && b1 == b2
        case let (.video(u1, s1, p1, a1, w1, c1, b1), .video(u2, s2, p2, a2, w2, c2, b2)):
            return u1 == u2 && s1 == s2 && p1 == p2 && a1 == a2 && w1 == w2 && c1 == c2 && b1 == b2
        case let (.audio(u1, s1, p1, a1, c1, b1), .audio(u2, s2, p2, a2, c2, b2)):
            return u1 == u2 && s1 == s2 && p1 == p2 && a1 == a2 && c1 == c2 && b1 == b2
        case let (.file(u1, n1, a1, w1, c1, b1), .file(u2, n2, a2, w2, c2, b2)):
            return u1 == u2 && n1 == n2 && a1 == a2 && w1 == w2 && c1 == c2 && b1 == b2
        case let (.mediaEmbed(u1, s1, p1, sk1, a1, w1, c1), .mediaEmbed(u2, s2, p2, sk2, a2, w2, c2)):
            return u1 == u2 && s1 == s2 && p1 == p2 && sk1 == sk2 && a1 == a2 && w1 == w2 && c1 == c2
        case let (.equation(t1), .equation(t2)):
            return t1 == t2
        case let (.footnoteDefinition(id1, t1), .footnoteDefinition(id2, t2)):
            return id1 == id2 && t1 == t2
        case let (.custom(tid1, sv1, h1, f1, r1, t1), .custom(tid2, sv2, h2, f2, r2, t2)):
            guard tid1 == tid2, sv1 == sv2, h1 == h2, t1 == t2, f1.count == f2.count, r1.count == r2.count else {
                return false
            }
            for (a, b) in zip(f1, f2) where a.0 != b.0 || a.1 != b.1 { return false }
            for (a, b) in zip(r1, r2) where a.0 != b.0 || a.1 != b.1 { return false }
            return true
        default:
            return false
        }
    }
}

/// Target specification for `convertBlock(blockId:to:)`.
public typealias ArcaBlockConversionTarget = ArcaBlockCreationSpec

/// Flexible placement specification for `createBlock(_:placement:)`.
public enum ArcaBlockPlacement: Equatable, Sendable {
    case endOfRoot
    case target(ArcaPlacementTarget, before: ArcaBlockRef, after: ArcaBlockRef)
    case targetIndex(ArcaPlacementTarget, index: Int?)
    case afterBlock(ArcaId)
    case beforeBlock(ArcaId)
}

public struct ArcaResolvedPlacement: Equatable, Sendable {
    public let target: ArcaPlacementTarget
    public let before: ArcaBlockRef
    public let after: ArcaBlockRef

    public init(target: ArcaPlacementTarget, before: ArcaBlockRef, after: ArcaBlockRef) {
        self.target = target
        self.before = before
        self.after = after
    }
}

public struct ArcaCreatedBlockResult: Equatable, Sendable {
    public let blockId: ArcaId
    public let textId: ArcaId?
    public let secondaryTextId: ArcaId?
    public let childBlockIds: [ArcaId]
    public let replaced: Bool

    public init(
        blockId: ArcaId,
        textId: ArcaId?,
        secondaryTextId: ArcaId? = nil,
        childBlockIds: [ArcaId] = [],
        replaced: Bool = true
    ) {
        self.blockId = blockId
        self.textId = textId
        self.secondaryTextId = secondaryTextId
        self.childBlockIds = childBlockIds
        self.replaced = replaced
    }
}

public enum ArcaSplitBlockAction: String, Equatable, Sendable {
    case split
    case newline
    case exitList = "exit-list"
    case outdent
    case paragraphAfterHeading = "paragraph-after-heading"
    case noop
}

public struct ArcaSplitBlockResult: Equatable, Sendable {
    public let newBlockId: ArcaId?
    public let newTextId: ArcaId?
    public let focusBlockId: ArcaId
    public let focusTextId: ArcaId?
    public let focusUtf16Offset: Int
    public let action: ArcaSplitBlockAction

    public init(
        newBlockId: ArcaId?,
        newTextId: ArcaId?,
        focusBlockId: ArcaId,
        focusTextId: ArcaId?,
        focusUtf16Offset: Int,
        action: ArcaSplitBlockAction
    ) {
        self.newBlockId = newBlockId
        self.newTextId = newTextId
        self.focusBlockId = focusBlockId
        self.focusTextId = focusTextId
        self.focusUtf16Offset = focusUtf16Offset
        self.action = action
    }
}

public enum ArcaMergeBlockAction: String, Equatable, Sendable {
    case merged
    case outdent
    case clearList = "clear-list"
    case convertHeading = "convert-heading"
    case noop
}

public struct ArcaMergeBlockResult: Equatable, Sendable {
    public let targetBlockId: ArcaId
    public let targetTextId: ArcaId?
    public let joinUtf16Offset: Int
    public let action: ArcaMergeBlockAction

    public init(
        targetBlockId: ArcaId,
        targetTextId: ArcaId?,
        joinUtf16Offset: Int,
        action: ArcaMergeBlockAction
    ) {
        self.targetBlockId = targetBlockId
        self.targetTextId = targetTextId
        self.joinUtf16Offset = joinUtf16Offset
        self.action = action
    }
}

public struct ArcaDeleteBlockResult: Equatable, Sendable {
    public let deleted: Bool
    public let focusBlockId: ArcaId?
    public let focusTextId: ArcaId?

    public init(deleted: Bool, focusBlockId: ArcaId?, focusTextId: ArcaId?) {
        self.deleted = deleted
        self.focusBlockId = focusBlockId
        self.focusTextId = focusTextId
    }
}

public struct ArcaTableRowResult: Equatable, Sendable {
    public let rowId: ArcaId
    public let cellBlockIds: [ArcaId]
    public let firstTextId: ArcaId?

    public init(rowId: ArcaId, cellBlockIds: [ArcaId], firstTextId: ArcaId?) {
        self.rowId = rowId
        self.cellBlockIds = cellBlockIds
        self.firstTextId = firstTextId
    }
}

public struct ArcaTableColumnResult: Equatable, Sendable {
    public let columnId: ArcaId
    public let cellBlockIds: [ArcaId]
    public let firstTextId: ArcaId?

    public init(columnId: ArcaId, cellBlockIds: [ArcaId], firstTextId: ArcaId?) {
        self.columnId = columnId
        self.cellBlockIds = cellBlockIds
        self.firstTextId = firstTextId
    }
}

public struct ArcaColumnResult: Equatable, Sendable {
    public let columnId: ArcaId
    public let contentBlockId: ArcaId
    public let textId: ArcaId?

    public init(columnId: ArcaId, contentBlockId: ArcaId, textId: ArcaId?) {
        self.columnId = columnId
        self.contentBlockId = contentBlockId
        self.textId = textId
    }
}

// MARK: - Canonical Editor Command Helpers

/// Pure-Swift canonical mark, rich-text copy, placement, and block specification helpers
/// matching the Arca-9 React `@arca9/react/blocks` semantic contract (`v0.1.0-alpha.3`).
public enum ArcaEditorCommands {
    /// All 14 canonical mark keys defined in ADR-0024 / `schemas/wire-protocol.cddl`.
    public static let officialMarkKeys: [String] = [
        "core.bold",
        "core.italic",
        "core.underline",
        "core.strikethrough",
        "core.code",
        "core.subscript",
        "core.superscript",
        "core.highlight",
        "core.kbd",
        "core.color",
        "core.background-color",
        "core.font-size",
        "core.font-family",
        "core.link",
    ]

    private static let fixedBoundaryMarkKeys: Set<String> = [
        "core.code",
        "core.kbd",
        "core.subscript",
        "core.superscript",
        "core.link",
    ]

    /// Normalizes short mark aliases (e.g. `"bold"`, `"link"`) to canonical `core.*` keys.
    public static func normalizeMarkKey(_ key: String) -> String {
        switch key {
        case "bold": return "core.bold"
        case "italic": return "core.italic"
        case "underline": return "core.underline"
        case "strikethrough": return "core.strikethrough"
        case "code": return "core.code"
        case "subscript": return "core.subscript"
        case "superscript": return "core.superscript"
        case "highlight": return "core.highlight"
        case "kbd": return "core.kbd"
        case "color": return "core.color"
        case "background", "background_color", "background-color": return "core.background-color"
        case "font_size", "font-size": return "core.font-size"
        case "font_family", "font-family": return "core.font-family"
        case "link": return "core.link"
        default: return key
        }
    }

    /// Returns canonical default `ArcaMarkBoundaryMode` for a mark key.
    public static func defaultMarkBoundaryMode(for key: String) -> ArcaMarkBoundaryMode {
        fixedBoundaryMarkKeys.contains(normalizeMarkKey(key)) ? .fixed : .expanding
    }

    /// Normalizes a mark value into its canonical CBOR representation for `key`.
    public static func normalizeMarkValue(key: String, value: ArcaMarkValue?) -> ArcaMarkValue {
        let canonicalKey = normalizeMarkKey(key)
        guard let value else {
            return .bool(true)
        }
        if canonicalKey == "core.link", case .text(let href) = value {
            return .map([("url", .text(href))])
        }
        return value
    }

    /// Returns `true` iff every Unicode scalar in `[startScalar, endScalar)` is covered
    /// by a truthy/active mark matching `key`.
    public static func isMarkActiveAcrossRange(
        _ marks: [ArcaMarkRangeView],
        startScalar: UInt64,
        endScalar: UInt64,
        key: String
    ) -> Bool {
        guard endScalar > startScalar else { return false }
        let normalized = normalizeMarkKey(key)
        var intervals: [(UInt64, UInt64)] = []
        intervals.reserveCapacity(marks.count)
        for mark in marks {
            guard normalizeMarkKey(mark.key) == normalized else { continue }
            if case .bool(false) = mark.value { continue }
            let lo = max(startScalar, mark.range.start)
            let hi = min(endScalar, mark.range.end)
            if hi > lo {
                intervals.append((lo, hi))
            }
        }
        guard !intervals.isEmpty else { return false }
        intervals.sort { $0.0 < $1.0 || ($0.0 == $1.0 && $0.1 < $1.1) }
        var coveredUntil = startScalar
        for (lo, hi) in intervals {
            if lo > coveredUntil { return false }
            if hi > coveredUntil { coveredUntil = hi }
            if coveredUntil >= endScalar { return true }
        }
        return coveredUntil >= endScalar
    }

    /// Computes active mark flags at a collapsed caret or non-empty selection, merging
    /// collapsed `typingMarks` and explicit `clearedTypingMarks` overrides.
    public static func activeMarks(
        in text: ArcaTextNodeSnapshot?,
        selectionScalar: ArcaScalarRange,
        typingMarks: [String: ArcaMarkValue] = [:],
        clearedTypingMarks: Set<String> = []
    ) -> ArcaActiveMarksSnapshot {
        let marks = text?.marks ?? []
        var activeValues: [String: ArcaMarkValue] = [:]

        if selectionScalar.end > selectionScalar.start {
            // Range selection: mark is active iff it covers the full selected range.
            var candidateKeys: Set<String> = []
            for mark in marks {
                if case .bool(false) = mark.value { continue }
                if mark.range.end > selectionScalar.start && mark.range.start < selectionScalar.end {
                    candidateKeys.insert(normalizeMarkKey(mark.key))
                }
            }
            for key in candidateKeys {
                if isMarkActiveAcrossRange(
                    marks,
                    startScalar: selectionScalar.start,
                    endScalar: selectionScalar.end,
                    key: key
                ) {
                    if let matching = marks.first(where: {
                        normalizeMarkKey($0.key) == key
                            && $0.range.end > selectionScalar.start
                            && $0.range.start < selectionScalar.end
                            && $0.value != .bool(false)
                    }) {
                        activeValues[key] = matching.value
                    }
                }
            }
        } else {
            // Collapsed caret: inspect marks active at caret (expanding marks ending at caret
            // or any mark strictly spanning across the caret) plus pending typing mark overrides.
            let caret = selectionScalar.start
            for mark in marks {
                if case .bool(false) = mark.value { continue }
                let key = normalizeMarkKey(mark.key)
                let spansCaret = mark.range.start < caret && caret < mark.range.end
                let expandsFromLeft = caret > 0
                    && mark.range.end == caret
                    && defaultMarkBoundaryMode(for: key) == .expanding
                if spansCaret || expandsFromLeft {
                    activeValues[key] = mark.value
                }
            }
            for clearedKey in clearedTypingMarks {
                activeValues.removeValue(forKey: normalizeMarkKey(clearedKey))
            }
            for (rawKey, val) in typingMarks {
                let key = normalizeMarkKey(rawKey)
                if case .bool(false) = val {
                    activeValues.removeValue(forKey: key)
                } else {
                    activeValues[key] = val
                }
            }
        }

        func boolFlag(_ key: String) -> Bool {
            guard let val = activeValues[key] else { return false }
            if case .bool(let flag) = val { return flag }
            return true
        }
        func textVal(_ key: String) -> String? {
            guard let val = activeValues[key] else { return nil }
            if case .text(let s) = val { return s }
            return nil
        }
        func linkHref() -> String? {
            guard let val = activeValues["core.link"] else { return nil }
            switch val {
            case .text(let url):
                return url
            case .map(let pairs):
                for (k, v) in pairs where k == "url" || k == "href" {
                    if case .text(let s) = v { return s }
                }
                return nil
            default:
                return nil
            }
        }

        return ArcaActiveMarksSnapshot(
            bold: boolFlag("core.bold"),
            italic: boolFlag("core.italic"),
            underline: boolFlag("core.underline"),
            strikethrough: boolFlag("core.strikethrough"),
            code: boolFlag("core.code"),
            superscript: boolFlag("core.superscript"),
            subscript: boolFlag("core.subscript"),
            kbd: boolFlag("core.kbd"),
            highlight: boolFlag("core.highlight"),
            color: textVal("core.color"),
            background: textVal("core.background-color"),
            fontSize: textVal("core.font-size"),
            fontFamily: textVal("core.font-family"),
            linkUrl: linkHref()
        )
    }

    public static func blockTypeId(for spec: ArcaBlockCreationSpec) -> String {
        switch spec {
        case .paragraph, .bulletedList, .numberedList, .taskList:
            return "core.paragraph"
        case .heading:
            return "core.heading"
        case .blockquote:
            return "core.blockquote"
        case .callout:
            return "core.callout"
        case .details:
            return "core.details"
        case .codeBlock:
            return "core.code-block"
        case .horizontalRule:
            return "core.horizontal-rule"
        case .columnGroup:
            return "core.column-group"
        case .table:
            return "core.table"
        case .image:
            return "core.image"
        case .video:
            return "core.video"
        case .audio:
            return "core.audio"
        case .file:
            return "core.file"
        case .mediaEmbed:
            return "core.media-embed"
        case .equation:
            return "core.equation"
        case .toc:
            return "core.toc"
        case .footnoteDefinition:
            return "core.footnote-definition"
        case .custom(let typeId, _, _, _, _, _):
            return typeId
        }
    }

    public static func textPolicy(forBlockType typeId: String) -> ArcaBlockTextPolicy {
        (typeId == "core.code-block" || typeId == "core.equation") ? .plain : .rich
    }

    public static func initialFields(for spec: ArcaBlockCreationSpec) -> [(String, ArcaMarkValue)] {
        var fields: [(String, ArcaMarkValue)] = []
        switch spec {
        case let .paragraph(_, listType, checked, indent, listId, listStyle, textAlign):
            if let listType {
                fields.append(("list_type", .text(listType.rawValue)))
            }
            if listType == .task {
                fields.append(("checked", .bool(checked ?? false)))
            } else if let checked {
                fields.append(("checked", .bool(checked)))
            }
            if indent > 0 {
                fields.append(("indent", .int(Int64(min(8, max(0, indent))))))
            }
            if let listId, !listId.isEmpty {
                fields.append(("list_id", .text(listId)))
            }
            if let listStyle, !listStyle.isEmpty {
                fields.append(("list_style", .text(listStyle)))
            }
            if let textAlign {
                fields.append(("text_align", .text(textAlign.rawValue)))
            }

        case let .bulletedList(_, indent, listId, listStyle):
            fields.append(("list_type", .text(ArcaListKind.bulleted.rawValue)))
            if indent > 0 {
                fields.append(("indent", .int(Int64(min(8, max(0, indent))))))
            }
            if let listId, !listId.isEmpty {
                fields.append(("list_id", .text(listId)))
            }
            if let listStyle, !listStyle.isEmpty {
                fields.append(("list_style", .text(listStyle)))
            }

        case let .numberedList(_, indent, listId, listStyle):
            fields.append(("list_type", .text(ArcaListKind.numbered.rawValue)))
            if indent > 0 {
                fields.append(("indent", .int(Int64(min(8, max(0, indent))))))
            }
            if let listId, !listId.isEmpty {
                fields.append(("list_id", .text(listId)))
            }
            if let listStyle, !listStyle.isEmpty {
                fields.append(("list_style", .text(listStyle)))
            }

        case let .taskList(checked, _, indent, listId, listStyle):
            fields.append(("list_type", .text(ArcaListKind.task.rawValue)))
            fields.append(("checked", .bool(checked)))
            if indent > 0 {
                fields.append(("indent", .int(Int64(min(8, max(0, indent))))))
            }
            if let listId, !listId.isEmpty {
                fields.append(("list_id", .text(listId)))
            }
            if let listStyle, !listStyle.isEmpty {
                fields.append(("list_style", .text(listStyle)))
            }

        case let .heading(level, _, listType, indent, textAlign):
            fields.append(("level", .int(Int64(min(6, max(1, level))))))
            if let listType {
                fields.append(("list_type", .text(listType.rawValue)))
            }
            if indent > 0 {
                fields.append(("indent", .int(Int64(min(8, max(0, indent))))))
            }
            if let textAlign {
                fields.append(("text_align", .text(textAlign.rawValue)))
            }

        case let .callout(icon, tone, backgroundColor, _):
            if let icon, !icon.isEmpty {
                fields.append(("icon", .text(icon)))
            }
            if let tone, !tone.isEmpty {
                fields.append(("variant", .text(tone)))
            }
            if let backgroundColor, !backgroundColor.isEmpty {
                fields.append(("background_color", .text(backgroundColor)))
            }

        case let .codeBlock(language, _):
            if let language, !language.isEmpty {
                fields.append(("language", .text(language)))
            }

        case let .image(url, sourceUrl, provider, align, width, _, blob):
            if let url, !url.isEmpty { fields.append(("url", .text(url))) }
            if let sourceUrl, !sourceUrl.isEmpty { fields.append(("source_url", .text(sourceUrl))) }
            if let provider, !provider.isEmpty { fields.append(("provider", .text(provider))) }
            if let align { fields.append(("align", .text(align.rawValue))) }
            if let width, !width.isEmpty { fields.append(("width", .text(width))) }
            if let blob { fields.append(("blob", blob)) }

        case let .video(url, sourceUrl, provider, align, width, _, blob):
            if let url, !url.isEmpty { fields.append(("url", .text(url))) }
            if let sourceUrl, !sourceUrl.isEmpty { fields.append(("source_url", .text(sourceUrl))) }
            if let provider, !provider.isEmpty { fields.append(("provider", .text(provider))) }
            if let align { fields.append(("align", .text(align.rawValue))) }
            if let width, !width.isEmpty { fields.append(("width", .text(width))) }
            if let blob { fields.append(("blob", blob)) }

        case let .audio(url, sourceUrl, provider, align, _, blob):
            if let url, !url.isEmpty { fields.append(("url", .text(url))) }
            if let sourceUrl, !sourceUrl.isEmpty { fields.append(("source_url", .text(sourceUrl))) }
            if let provider, !provider.isEmpty { fields.append(("provider", .text(provider))) }
            if let align { fields.append(("align", .text(align.rawValue))) }
            if let blob { fields.append(("blob", blob)) }

        case let .file(url, name, align, width, _, blob):
            if let url, !url.isEmpty { fields.append(("url", .text(url))) }
            if let name, !name.isEmpty { fields.append(("name", .text(name))) }
            if let align { fields.append(("align", .text(align.rawValue))) }
            if let width, !width.isEmpty { fields.append(("width", .text(width))) }
            if let blob { fields.append(("blob", blob)) }

        case let .mediaEmbed(url, sourceUrl, provider, sourceKind, align, width, _):
            let resolvedUrl = (url?.isEmpty == false ? url : nil)
                ?? (sourceUrl?.isEmpty == false ? sourceUrl : nil)
                ?? "https://arca9.dev"
            fields.append(("url", .text(resolvedUrl)))
            if let sourceUrl, !sourceUrl.isEmpty { fields.append(("source_url", .text(sourceUrl))) }
            if let provider, !provider.isEmpty { fields.append(("provider", .text(provider))) }
            if let sourceKind, !sourceKind.isEmpty { fields.append(("source_kind", .text(sourceKind))) }
            if let align { fields.append(("align", .text(align.rawValue))) }
            if let width, !width.isEmpty { fields.append(("width", .text(width))) }

        case let .footnoteDefinition(identifier, _):
            fields.append(("identifier", .text(identifier.isEmpty ? "fn" : identifier)))

        case let .custom(_, _, _, initialFields, _, _):
            fields.append(contentsOf: initialFields)

        case .blockquote, .details, .horizontalRule, .columnGroup, .table, .equation, .toc:
            break
        }
        return fields
    }

    public static func initialText(for spec: ArcaBlockCreationSpec) -> String {
        switch spec {
        case let .paragraph(text, _, _, _, _, _, _),
             let .heading(_, text, _, _, _),
             let .bulletedList(text, _, _, _),
             let .numberedList(text, _, _, _),
             let .taskList(_, text, _, _, _),
             let .blockquote(text),
             let .callout(_, _, _, text),
             let .footnoteDefinition(_, text):
            return text
        case let .details(summary, _):
            return summary
        case let .codeBlock(_, code):
            return code
        case let .equation(tex):
            return tex
        case let .image(_, _, _, _, _, caption, _),
             let .video(_, _, _, _, _, caption, _),
             let .audio(_, _, _, _, caption, _),
             let .file(_, _, _, _, caption, _),
             let .mediaEmbed(_, _, _, _, _, _, caption):
            return caption
        case let .custom(_, _, _, _, _, initialText):
            return initialText
        case .horizontalRule, .columnGroup, .table, .toc:
            return ""
        }
    }

    public static func resolveDefinition(
        keys: [ArcaRegistryKey],
        typeId: String,
        schemaVersion: UInt32 = 1,
        explicitHash: ArcaStateHash? = nil
    ) throws -> ArcaPinnedDefinitionKey {
        if let explicitHash {
            return ArcaPinnedDefinitionKey(
                typeId: typeId,
                schemaVersion: schemaVersion,
                definitionHash: explicitHash
            )
        }
        return try ArcaHostCommandCodec.resolveDefinition(
            keys: keys,
            typeId: typeId,
            schemaVersion: schemaVersion
        )
    }

    public static func inheritedSplitFields(from sourceBlock: ArcaBlockNodeSnapshot) -> [(String, ArcaMarkValue)] {
        var fields: [(String, ArcaMarkValue)] = []
        if let listType = sourceBlock.stringField("list_type"),
           listType == "bulleted" || listType == "numbered" || listType == "task" {
            fields.append(("list_type", .text(listType)))
            if listType == "task" {
                fields.append(("checked", .bool(false)))
            }
        }
        if let indent = sourceBlock.intField("indent"), indent > 0 {
            fields.append(("indent", .int(indent)))
        }
        if let listId = sourceBlock.stringField("list_id"), !listId.isEmpty {
            fields.append(("list_id", .text(listId)))
        }
        if let listStyle = sourceBlock.stringField("list_style"), !listStyle.isEmpty {
            fields.append(("list_style", .text(listStyle)))
        }
        if let textAlign = sourceBlock.stringField("text_align"), !textAlign.isEmpty {
            fields.append(("text_align", .text(textAlign)))
        }
        return fields
    }

    public static func extractPlainTextForCopy(
        from source: ArcaTextNodeSnapshot,
        sliceStartScalar: UInt64,
        sliceEndScalar: UInt64
    ) -> String {
        let scalars = Array(source.visibleText.unicodeScalars)
        let lo = max(0, min(scalars.count, Int(sliceStartScalar)))
        let hi = max(lo, min(scalars.count, Int(sliceEndScalar)))
        guard hi > lo else { return "" }

        var inlinesByIdx: [Int: ArcaInlineView] = [:]
        for inline in source.inlines {
            if let idx = Int(exactly: inline.index) {
                inlinesByIdx[idx] = inline
            }
        }
        var out = ""
        for i in lo..<hi {
            let scalar = scalars[i]
            if scalar.value == 0xFFFC {
                if let inline = inlinesByIdx[i], case .map(let pairs) = inline.value {
                    for (k, v) in pairs where k == "label" || k == "value" || k == "tex" || k == "identifier" {
                        if case .text(let s) = v {
                            out.append(s)
                            break
                        }
                    }
                }
                continue
            }
            out.unicodeScalars.append(scalar)
        }
        return out
    }

    /// Builds canonical host steps copying `[sliceStartScalar, sliceEndScalar)` from `source`
    /// into `destinationTextId` at `destinationBaseScalar`, preserving plain text runs,
    /// `U+FFFC` inline void atoms, and overlapping marks re-offset accurately.
    public static func buildRichTextCopySteps(
        from source: ArcaTextNodeSnapshot,
        sliceStartScalar: UInt64,
        sliceEndScalar: UInt64,
        destinationTextId: ArcaId,
        destinationBaseScalar: UInt64,
        policy: ArcaBlockTextPolicy = .rich
    ) -> [ArcaHostStepCommand] {
        let scalars = Array(source.visibleText.unicodeScalars)
        let lo = max(0, min(scalars.count, Int(sliceStartScalar)))
        let hi = max(lo, min(scalars.count, Int(sliceEndScalar)))
        guard hi > lo else { return [] }

        if policy == .plain {
            let plain = extractPlainTextForCopy(
                from: source,
                sliceStartScalar: UInt64(lo),
                sliceEndScalar: UInt64(hi)
            )
            guard !plain.isEmpty else { return [] }
            return [.insertText(textId: destinationTextId, scalarIndex: destinationBaseScalar, text: plain)]
        }

        var inlinesByIdx: [Int: (ArcaInlineKind, ArcaMarkValue)] = [:]
        for inline in source.inlines {
            guard let idx = Int(exactly: inline.index),
                  idx >= lo, idx < hi,
                  scalars[idx].value == 0xFFFC,
                  let canonicalKind = normalizeInlineKind(inline.kind) else {
                continue
            }
            inlinesByIdx[idx] = (canonicalKind, inline.value)
        }

        var steps: [ArcaHostStepCommand] = []
        var cursor = lo
        var destOffset: UInt64 = 0
        var destOffsets = Array(repeating: UInt64(0), count: (hi - lo) + 1)

        while cursor < hi {
            if let (kind, value) = inlinesByIdx[cursor] {
                destOffsets[cursor - lo] = destOffset
                steps.append(
                    .insertInline(
                        textId: destinationTextId,
                        scalarIndex: destinationBaseScalar + destOffset,
                        kind: kind,
                        value: value
                    )
                )
                destOffset += 1
                cursor += 1
                continue
            }

            let runDestStart = destOffset
            var runText = ""
            while cursor < hi && inlinesByIdx[cursor] == nil {
                destOffsets[cursor - lo] = destOffset
                let scalar = scalars[cursor]
                if scalar.value != 0xFFFC {
                    runText.unicodeScalars.append(scalar)
                    destOffset += 1
                }
                cursor += 1
            }
            if !runText.isEmpty {
                steps.append(
                    .insertText(
                        textId: destinationTextId,
                        scalarIndex: destinationBaseScalar + runDestStart,
                        text: runText
                    )
                )
            }
        }
        destOffsets[hi - lo] = destOffset

        let loU64 = UInt64(lo)
        let hiU64 = UInt64(hi)
        for mark in source.marks {
            if case .bool(false) = mark.value { continue }
            let mStart = max(loU64, mark.range.start)
            let mEnd = min(hiU64, mark.range.end)
            guard mEnd > mStart else { continue }
            let remappedStart = destOffsets[Int(mStart - loU64)]
            let remappedEnd = destOffsets[Int(mEnd - loU64)]
            guard remappedEnd > remappedStart else { continue }
            let canonicalKey = normalizeMarkKey(mark.key)
            steps.append(
                .setMark(
                    textId: destinationTextId,
                    startScalar: destinationBaseScalar + remappedStart,
                    endScalar: destinationBaseScalar + remappedEnd,
                    key: canonicalKey,
                    value: normalizeMarkValue(key: canonicalKey, value: mark.value),
                    boundary: defaultMarkBoundaryMode(for: canonicalKey)
                )
            )
        }

        return steps
    }

    public static func normalizeInlineKind(_ rawKind: String) -> ArcaInlineKind? {
        if let exact = ArcaInlineKind(rawValue: rawKind) {
            return exact
        }
        switch rawKind {
        case "mention": return .mention
        case "date": return .date
        case "inline_equation", "inline-equation": return .inlineEquation
        case "footnote_ref", "footnote-reference": return .footnoteReference
        default: return nil
        }
    }

    public static func resolvePlacement(
        _ placement: ArcaBlockPlacement,
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?,
        childrenLookup: (ArcaPlacementTarget) -> [ArcaId]
    ) throws -> ArcaResolvedPlacement {
        switch placement {
        case .endOfRoot:
            let siblings = childrenLookup(.scopeRoot)
            return ArcaResolvedPlacement(
                target: .scopeRoot,
                before: siblings.last.map(ArcaBlockRef.component) ?? .start,
                after: .end
            )

        case let .target(target, before, after):
            return ArcaResolvedPlacement(target: target, before: before, after: after)

        case let .afterBlock(refId):
            guard let refBlock = blockLookup(refId),
                  case .attached(let target, _) = refBlock.lifecycle else {
                throw ArcaError.invalidIdentifier("afterBlock \(refId.hex) is not an attached block")
            }
            let siblings = childrenLookup(target)
            let nextId: ArcaId?
            if let idx = siblings.firstIndex(of: refId), idx + 1 < siblings.count {
                nextId = siblings[idx + 1]
            } else {
                nextId = nil
            }
            return ArcaResolvedPlacement(
                target: target,
                before: .component(refId),
                after: nextId.map(ArcaBlockRef.component) ?? .end
            )

        case let .beforeBlock(refId):
            guard let refBlock = blockLookup(refId),
                  case .attached(let target, _) = refBlock.lifecycle else {
                throw ArcaError.invalidIdentifier("beforeBlock \(refId.hex) is not an attached block")
            }
            let siblings = childrenLookup(target)
            let prevId: ArcaId?
            if let idx = siblings.firstIndex(of: refId), idx > 0 {
                prevId = siblings[idx - 1]
            } else {
                prevId = nil
            }
            return ArcaResolvedPlacement(
                target: target,
                before: prevId.map(ArcaBlockRef.component) ?? .start,
                after: .component(refId)
            )

        case let .targetIndex(target, index):
            let siblings = childrenLookup(target)
            let idx = index.map { max(0, min(siblings.count, $0)) } ?? siblings.count
            let prevId = idx > 0 ? siblings[idx - 1] : nil
            let nextId = idx < siblings.count ? siblings[idx] : nil
            return ArcaResolvedPlacement(
                target: target,
                before: prevId.map(ArcaBlockRef.component) ?? .start,
                after: nextId.map(ArcaBlockRef.component) ?? .end
            )
        }
    }

    public static func computeMoveByDeltaNeighbors(
        siblings: [ArcaId],
        blockId: ArcaId,
        delta: Int
    ) -> (before: ArcaBlockRef, after: ArcaBlockRef)? {
        guard delta != 0, let curIdx = siblings.firstIndex(of: blockId) else {
            return nil
        }
        let nextIdx = curIdx + delta
        guard nextIdx >= 0, nextIdx < siblings.count else {
            return nil
        }
        let without = siblings.filter { $0 != blockId }
        let prevId = nextIdx > 0 ? without[nextIdx - 1] : nil
        let nextId = nextIdx < without.count ? without[nextIdx] : nil
        return (
            before: prevId.map(ArcaBlockRef.component) ?? .start,
            after: nextId.map(ArcaBlockRef.component) ?? .end
        )
    }

    public static func isTableRowHeader(
        rowBlock: ArcaBlockNodeSnapshot,
        columnIds: [ArcaId]
    ) -> Bool {
        isTableRowHeader(cellAttributes: rowBlock.tableCellAttributes, columnIds: columnIds)
    }

    static func isTableRowHeader(
        cellAttributes: [String: ArcaMarkValue],
        columnIds: [ArcaId]
    ) -> Bool {
        guard !columnIds.isEmpty else { return false }
        for colId in columnIds {
            guard let val = cellAttributes[colId.hex], case .map(let pairs) = val else {
                return false
            }
            let hasHeader = pairs.contains { k, v in
                if k == "header", case .bool(true) = v { return true }
                return false
            }
            if !hasHeader { return false }
        }
        return true
    }

    public static func withCellAttributeHeader(
        existing: ArcaMarkValue?,
        header: Bool
    ) -> ArcaMarkValue {
        var entries: [(String, ArcaMarkValue)] = []
        if case .map(let pairs) = existing {
            for (k, v) in pairs where k != "header" {
                entries.append((k, v))
            }
        }
        entries.append(("header", .bool(header)))
        entries.sort { $0.0 < $1.0 }
        return .map(entries)
    }

    public static func formatColumnWidthPercent(count: Int, explicit: String? = nil) -> String {
        if let explicit {
            let trimmed = explicit.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                return trimmed.hasSuffix("%") ? trimmed : "\(trimmed)%"
            }
        }
        let raw = String(format: "%.2f", 100.0 / Double(max(1, count)))
        var trimmed = raw
        while trimmed.contains(".") && (trimmed.hasSuffix("0") || trimmed.hasSuffix(".")) {
            trimmed.removeLast()
        }
        return "\(trimmed)%"
    }
}

// MARK: - Shared Markdown Autoformat Matcher (macOS + iOS)

public struct ArcaMarkdownShortcutMatch: Equatable, Sendable {
    public let prefixUtf16Length: Int
    public let spec: ArcaBlockCreationSpec
    public let createTrailingParagraph: Bool

    public init(
        prefixUtf16Length: Int,
        spec: ArcaBlockCreationSpec,
        createTrailingParagraph: Bool = false
    ) {
        self.prefixUtf16Length = prefixUtf16Length
        self.spec = spec
        self.createTrailingParagraph = createTrailingParagraph
    }
}

/// Pure-Swift Markdown block autoformat matcher shared across macOS AppKit and iOS UIKit.
public enum ArcaMarkdownShortcut {
    public static func match(
        textBeforeSpace: String,
        blockTypeId: String = "core.paragraph",
        hasListType: Bool = false
    ) -> ArcaMarkdownShortcutMatch? {
        guard blockTypeId == "core.paragraph", !hasListType, !textBeforeSpace.isEmpty else {
            return nil
        }
        let utf16Len = textBeforeSpace.utf16.count
        if textBeforeSpace.allSatisfy({ $0 == "#" }) && (1...6).contains(textBeforeSpace.count) {
            return ArcaMarkdownShortcutMatch(
                prefixUtf16Length: utf16Len,
                spec: .heading(level: textBeforeSpace.count)
            )
        }
        switch textBeforeSpace {
        case "-", "*":
            return ArcaMarkdownShortcutMatch(prefixUtf16Length: utf16Len, spec: .bulletedList())
        case "1.":
            return ArcaMarkdownShortcutMatch(prefixUtf16Length: utf16Len, spec: .numberedList())
        case "[]", "[ ]":
            return ArcaMarkdownShortcutMatch(prefixUtf16Length: utf16Len, spec: .taskList(checked: false))
        case "[x]", "[X]":
            return ArcaMarkdownShortcutMatch(prefixUtf16Length: utf16Len, spec: .taskList(checked: true))
        case ">":
            return ArcaMarkdownShortcutMatch(prefixUtf16Length: utf16Len, spec: .blockquote())
        case "---":
            return ArcaMarkdownShortcutMatch(
                prefixUtf16Length: utf16Len,
                spec: .horizontalRule,
                createTrailingParagraph: true
            )
        default:
            return nil
        }
    }
}

// MARK: - Shared `/` Slash & `@` Mention Trigger Detector (macOS + iOS)

public enum ArcaInlineTriggerKind: String, Equatable, Sendable {
    case slash = "/"
    case mention = "@"
}

public struct ArcaInlineTriggerMatch: Equatable, Sendable {
    public let kind: ArcaInlineTriggerKind
    public let query: String
    public let triggerStartUtf16: Int
    public let triggerEndUtf16: Int

    public init(
        kind: ArcaInlineTriggerKind,
        query: String,
        triggerStartUtf16: Int,
        triggerEndUtf16: Int
    ) {
        self.kind = kind
        self.query = query
        self.triggerStartUtf16 = triggerStartUtf16
        self.triggerEndUtf16 = triggerEndUtf16
    }
}

/// Pure-Swift `/` slash and `@` mention trigger detector shared across macOS AppKit and iOS UIKit.
/// Fires only at start-of-block or immediately after whitespace (never mid-email like `foo@bar`
/// or mid-URL like `https://`).
public enum ArcaInlineTriggerDetector {
    public static func detect(
        text: String,
        caretUtf16: Int,
        kind: ArcaInlineTriggerKind
    ) -> ArcaInlineTriggerMatch? {
        let codeUnits = Array(text.utf16)
        let clampedCaret = max(0, min(codeUnits.count, caretUtf16))
        guard clampedCaret > 0 else { return nil }

        let triggerUnit: UInt16 = kind == .slash ? 0x002F : 0x0040 // '/' or '@'
        var idx = clampedCaret - 1
        while idx >= 0 {
            let unit = codeUnits[idx]
            if unit == triggerUnit {
                let atValidBoundary: Bool
                if idx == 0 {
                    atValidBoundary = true
                } else {
                    atValidBoundary = isTriggerDelimiter(codeUnits[idx - 1])
                }
                guard atValidBoundary else { return nil }
                let queryUnits = Array(codeUnits[(idx + 1)..<clampedCaret])
                for qu in queryUnits where isTriggerDelimiter(qu) || qu == 0xFFFC {
                    return nil
                }
                let query = String(decoding: queryUnits, as: UTF16.self)
                return ArcaInlineTriggerMatch(
                    kind: kind,
                    query: query,
                    triggerStartUtf16: idx,
                    triggerEndUtf16: clampedCaret
                )
            }
            if isTriggerDelimiter(unit) || unit == 0xFFFC {
                return nil
            }
            if idx == 0 { break }
            idx -= 1
        }
        return nil
    }

    public static func detect(text: String, caretUtf16: Int) -> ArcaInlineTriggerMatch? {
        let slash = detect(text: text, caretUtf16: caretUtf16, kind: .slash)
        let mention = detect(text: text, caretUtf16: caretUtf16, kind: .mention)
        switch (slash, mention) {
        case (let s?, let m?):
            return s.triggerStartUtf16 >= m.triggerStartUtf16 ? s : m
        case (let s?, nil):
            return s
        case (nil, let m?):
            return m
        case (nil, nil):
            return nil
        }
    }

    private static func isTriggerDelimiter(_ unit: UInt16) -> Bool {
        unit == 0x0020 || unit == 0x0009 || unit == 0x000A || unit == 0x000D || unit == 0x00A0
    }
}

// MARK: - Shared Rich HTML & Safe URL Paste Parser (macOS + iOS)

public struct ArcaParsedRichPaste: Equatable, Sendable {
    public let text: String
    public let marks: [ArcaPendingMarkOp]

    public init(text: String, marks: [ArcaPendingMarkOp]) {
        self.text = text
        self.marks = marks
    }
}

/// Pure-Swift inert HTML mark parser and URL validator shared identically on macOS and iOS
/// without WebKit/AppKit `NSAttributedString(html:)` main-thread or remote-fetch side effects.
public enum ArcaRichPasteParser {
    /// Validates a rich-text link URL allowing only `http`, `https`, and `mailto` schemes.
    public static func validatedSafeLinkURL(from raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              let url = components.url else {
            return nil
        }
        if scheme == "http" || scheme == "https" {
            guard let host = components.host, !host.isEmpty else { return nil }
            return url
        }
        if scheme == "mailto" {
            guard !components.path.isEmpty else { return nil }
            return url
        }
        return nil
    }

    /// Validates a single plain-text paste string as an auto-linkable `http`/`https` URL.
    public static func autoLinkURL(from pastedText: String) -> URL? {
        let trimmed = pastedText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              !trimmed.contains(where: { $0.isWhitespace || $0.isNewline }),
              let components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              (scheme == "http" || scheme == "https"),
              let host = components.host,
              !host.isEmpty,
              let url = components.url else {
            return nil
        }
        return url
    }

    /// Parses pasted HTML into plain text plus exact Unicode-scalar-indexed `ArcaPendingMarkOp` spans.
    public static func parseHTML(_ html: String) -> ArcaParsedRichPaste {
        let trimmed = html.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return ArcaParsedRichPaste(text: "", marks: [])
        }

        struct TagFrame {
            let tag: String
            let markKey: String?
            let markValue: ArcaMarkValue?
            let suppressesContent: Bool
        }

        var stack: [TagFrame] = []
        var outText = ""
        var scalarLen: UInt64 = 0
        var marks: [ArcaPendingMarkOp] = []
        var suppressedDepth = 0

        let blockTags: Set<String> = [
            "p", "div", "li", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "tr"
        ]
        let ignoredSubtreeTags: Set<String> = ["script", "style", "head", "title", "noscript"]

        func appendTextRun(_ rawSegment: String) {
            guard suppressedDepth == 0, !rawSegment.isEmpty else { return }
            let decoded = decodeHTMLEntities(rawSegment)
                .replacingOccurrences(of: "\r\n", with: "\n")
                .replacingOccurrences(of: "\r", with: "\n")
            guard !decoded.isEmpty else { return }

            let startScalar = scalarLen
            let added = UInt64(decoded.unicodeScalars.count)
            outText.append(decoded)
            scalarLen += added

            // Deduplicate active marks in stack order
            var seenKeys: Set<String> = []
            for frame in stack.reversed() {
                guard let key = frame.markKey, let val = frame.markValue else { continue }
                guard seenKeys.insert(key).inserted else { continue }
                marks.append(
                    ArcaPendingMarkOp(
                        key: key,
                        value: val,
                        boundaryMode: ArcaEditorCommands.defaultMarkBoundaryMode(for: key),
                        startOffsetScalar: startScalar,
                        endOffsetScalar: startScalar + added
                    )
                )
            }
        }

        func appendNewlineIfNeeded() {
            guard suppressedDepth == 0, !outText.isEmpty, !outText.hasSuffix("\n") else { return }
            outText.append("\n")
            scalarLen += 1
        }

        let chars = Array(html)
        var i = 0
        let count = chars.count
        var textBuf = ""

        while i < count {
            if chars[i] == "<" {
                if !textBuf.isEmpty {
                    appendTextRun(textBuf)
                    textBuf.removeAll(keepingCapacity: true)
                }

                // HTML comment <!-- ... -->
                if i + 3 < count,
                   chars[i + 1] == "!",
                   chars[i + 2] == "-",
                   chars[i + 3] == "-" {
                    var j = i + 4
                    var closed = false
                    while j + 2 < count {
                        if chars[j] == "-" && chars[j + 1] == "-" && chars[j + 2] == ">" {
                            j += 3
                            closed = true
                            break
                        }
                        j += 1
                    }
                    i = closed ? j : count
                    continue
                }

                // Scan until closing '>' respecting attribute quotes
                var j = i + 1
                var quote: Character? = nil
                while j < count {
                    let ch = chars[j]
                    if let q = quote {
                        if ch == q { quote = nil }
                    } else if ch == "\"" || ch == "'" {
                        quote = ch
                    } else if ch == ">" {
                        break
                    }
                    j += 1
                }
                guard j < count else {
                    // Unterminated '<', treat as literal text
                    textBuf.append(contentsOf: chars[i..<count])
                    break
                }

                let rawTagContent = String(chars[(i + 1)..<j]).trimmingCharacters(in: .whitespacesAndNewlines)
                i = j + 1
                guard !rawTagContent.isEmpty else { continue }

                if rawTagContent.hasPrefix("!") || rawTagContent.hasPrefix("?") {
                    continue
                }

                let isClosing = rawTagContent.hasPrefix("/")
                let isSelfClosing = rawTagContent.hasSuffix("/")
                var body = rawTagContent
                if isClosing { body.removeFirst() }
                if isSelfClosing && !body.isEmpty { body.removeLast() }
                body = body.trimmingCharacters(in: .whitespacesAndNewlines)

                let tagNameEnd = body.firstIndex(where: { $0.isWhitespace }) ?? body.endIndex
                let tagName = String(body[..<tagNameEnd]).lowercased()
                let attrSubstring = tagNameEnd < body.endIndex ? String(body[tagNameEnd...]) : ""
                guard !tagName.isEmpty else { continue }

                if isClosing {
                    if let matchIdx = stack.lastIndex(where: { $0.tag == tagName }) {
                        let popped = stack[matchIdx...]
                        stack.removeSubrange(matchIdx...)
                        for frame in popped where frame.suppressesContent {
                            suppressedDepth = max(0, suppressedDepth - 1)
                        }
                    }
                    if blockTags.contains(tagName) {
                        appendNewlineIfNeeded()
                    }
                    continue
                }

                if tagName == "br" {
                    if suppressedDepth == 0 {
                        outText.append("\n")
                        scalarLen += 1
                    }
                    continue
                }
                if tagName == "meta" || tagName == "link" || tagName == "img" || tagName == "hr" || tagName == "input" {
                    continue
                }
                if blockTags.contains(tagName) {
                    appendNewlineIfNeeded()
                }
                if isSelfClosing {
                    continue
                }

                let suppresses = ignoredSubtreeTags.contains(tagName)
                if suppresses {
                    suppressedDepth += 1
                }

                let (markKey, markVal) = markForHTMLTag(tagName, attributes: attrSubstring)
                stack.append(TagFrame(tag: tagName, markKey: markKey, markValue: markVal, suppressesContent: suppresses))
            } else {
                textBuf.append(chars[i])
                i += 1
            }
        }

        if !textBuf.isEmpty {
            appendTextRun(textBuf)
        }

        // Trim single trailing newline appended by closing top-level block tags (e.g. `</p>`).
        while outText.hasSuffix("\n") {
            let trimmedScalars = UInt64(outText.unicodeScalars.count - 1)
            outText.removeLast()
            marks = marks.compactMap { op in
                let s = min(op.startOffsetScalar ?? 0, trimmedScalars)
                let e = min(op.endOffsetScalar ?? trimmedScalars, trimmedScalars)
                guard e > s else { return nil }
                return ArcaPendingMarkOp(
                    key: op.key,
                    value: op.value,
                    boundaryMode: op.boundaryMode,
                    startOffsetScalar: s,
                    endOffsetScalar: e
                )
            }
        }

        return ArcaParsedRichPaste(text: outText, marks: coalesceAdjacentMarks(marks))
    }

    private static func markForHTMLTag(_ tag: String, attributes: String) -> (String?, ArcaMarkValue?) {
        switch tag {
        case "b", "strong": return ("core.bold", .bool(true))
        case "i", "em": return ("core.italic", .bool(true))
        case "u": return ("core.underline", .bool(true))
        case "s", "del", "strike": return ("core.strikethrough", .bool(true))
        case "code": return ("core.code", .bool(true))
        case "kbd": return ("core.kbd", .bool(true))
        case "sup": return ("core.superscript", .bool(true))
        case "sub": return ("core.subscript", .bool(true))
        case "mark": return ("core.highlight", .bool(true))
        case "a":
            if let href = extractAttribute("href", from: attributes),
               let safeUrl = validatedSafeLinkURL(from: decodeHTMLEntities(href)) {
                return ("core.link", .map([("url", .text(safeUrl.absoluteString))]))
            }
            return (nil, nil)
        default:
            return (nil, nil)
        }
    }

    private static func extractAttribute(_ name: String, from attributes: String) -> String? {
        let lowerName = name.lowercased()
        let chars = Array(attributes)
        var i = 0
        let count = chars.count
        while i < count {
            while i < count && chars[i].isWhitespace { i += 1 }
            let keyStart = i
            while i < count && !chars[i].isWhitespace && chars[i] != "=" { i += 1 }
            let key = String(chars[keyStart..<i]).lowercased()
            while i < count && chars[i].isWhitespace { i += 1 }
            var value = ""
            if i < count && chars[i] == "=" {
                i += 1
                while i < count && chars[i].isWhitespace { i += 1 }
                if i < count && (chars[i] == "\"" || chars[i] == "'") {
                    let quote = chars[i]
                    i += 1
                    let valStart = i
                    while i < count && chars[i] != quote { i += 1 }
                    value = String(chars[valStart..<i])
                    if i < count { i += 1 }
                } else {
                    let valStart = i
                    while i < count && !chars[i].isWhitespace { i += 1 }
                    value = String(chars[valStart..<i])
                }
            }
            if key == lowerName {
                return value
            }
        }
        return nil
    }

    private static func decodeHTMLEntities(_ text: String) -> String {
        guard text.contains("&") else { return text }
        var out = ""
        out.reserveCapacity(text.count)
        let chars = Array(text)
        var i = 0
        let count = chars.count
        while i < count {
            if chars[i] == "&" {
                var j = i + 1
                while j < count && j - i <= 12 && chars[j] != ";" && chars[j] != "&" {
                    j += 1
                }
                if j < count && chars[j] == ";" {
                    let entity = String(chars[(i + 1)..<j])
                    if let decoded = decodeSingleEntity(entity) {
                        out.append(decoded)
                        i = j + 1
                        continue
                    }
                }
            }
            out.append(chars[i])
            i += 1
        }
        return out
    }

    private static func decodeSingleEntity(_ entity: String) -> String? {
        switch entity {
        case "amp": return "&"
        case "lt": return "<"
        case "gt": return ">"
        case "quot": return "\""
        case "apos": return "'"
        case "nbsp": return " "
        default:
            if entity.hasPrefix("#x") || entity.hasPrefix("#X") {
                if let code = UInt32(entity.dropFirst(2), radix: 16),
                   let scalar = UnicodeScalar(code) {
                    return String(scalar)
                }
            } else if entity.hasPrefix("#") {
                if let code = UInt32(entity.dropFirst(1), radix: 10),
                   let scalar = UnicodeScalar(code) {
                    return String(scalar)
                }
            }
            return nil
        }
    }

    private static func coalesceAdjacentMarks(_ marks: [ArcaPendingMarkOp]) -> [ArcaPendingMarkOp] {
        guard marks.count > 1 else { return marks }
        var result: [ArcaPendingMarkOp] = []
        result.reserveCapacity(marks.count)
        for op in marks {
            if let lastIdx = result.lastIndex(where: {
                $0.key == op.key && $0.value == op.value && $0.boundaryMode == op.boundaryMode
                    && $0.endOffsetScalar == op.startOffsetScalar
            }) {
                let prev = result[lastIdx]
                result[lastIdx] = ArcaPendingMarkOp(
                    key: prev.key,
                    value: prev.value,
                    boundaryMode: prev.boundaryMode,
                    startOffsetScalar: prev.startOffsetScalar,
                    endOffsetScalar: op.endOffsetScalar
                )
            } else {
                result.append(op)
            }
        }
        return result
    }
}
