import Arca9Client
import Foundation
import Observation
import SwiftUI

// MARK: - Block Styles (ADR-0023 Decision 4)

/// Canonical `text_align` values defined by ADR-0023 decision 4.
public enum ArcaBlockTextAlignment: String, Equatable, Hashable, Sendable, CaseIterable {
    case start
    case left
    case center
    case right
    case end
    case justify

    public var swiftUITextAlignment: TextAlignment {
        switch self {
        case .start, .left, .justify:
            return .leading
        case .center:
            return .center
        case .right, .end:
            return .trailing
        }
    }

    public var horizontalAlignment: HorizontalAlignment {
        switch self {
        case .start, .left, .justify:
            return .leading
        case .center:
            return .center
        case .right, .end:
            return .trailing
        }
    }

    public var frameAlignment: Alignment {
        switch self {
        case .start, .left, .justify:
            return .leading
        case .center:
            return .center
        case .right, .end:
            return .trailing
        }
    }
}

/// Canonical media box `align` values defined by ADR-0023 decision 1.
public enum ArcaMediaBoxAlignment: String, Equatable, Hashable, Sendable, CaseIterable {
    case left
    case center
    case right

    public var frameAlignment: Alignment {
        switch self {
        case .left:
            return .leading
        case .center:
            return .center
        case .right:
            return .trailing
        }
    }
}

/// Parsed presentation styles from a block's `profile_state` fields (`ADR-0023` decision 4).
public struct ArcaBlockStyle: Equatable, Hashable, Sendable {
    public let textAlign: ArcaBlockTextAlignment?
    public let lineHeight: Double?
    public let indent: Int
    public let textIndent: Int
    public let mediaAlign: ArcaMediaBoxAlignment?

    public init(
        textAlign: ArcaBlockTextAlignment? = nil,
        lineHeight: Double? = nil,
        indent: Int = 0,
        textIndent: Int = 0,
        mediaAlign: ArcaMediaBoxAlignment? = nil
    ) {
        self.textAlign = textAlign
        self.lineHeight = lineHeight
        self.indent = min(max(indent, 0), 16)
        self.textIndent = min(max(textIndent, -16), 16)
        self.mediaAlign = mediaAlign
    }

    public static func parse(fields: [String: ArcaFieldView]) -> ArcaBlockStyle {
        let textAlign: ArcaBlockTextAlignment?
        if case .value(.text(let rawAlign)) = fields["text_align"] {
            textAlign = ArcaBlockTextAlignment(rawValue: rawAlign)
        } else {
            textAlign = nil
        }

        let lineHeight: Double?
        if case .value(let rawLH) = fields["line_height"] {
            switch rawLH {
            case .text(let s):
                if let parsed = Double(s.trimmingCharacters(in: .whitespacesAndNewlines)),
                   parsed.isFinite, parsed > 0 {
                    lineHeight = parsed
                } else {
                    lineHeight = nil
                }
            case .int(let n) where n > 0:
                lineHeight = Double(n)
            default:
                lineHeight = nil
            }
        } else {
            lineHeight = nil
        }

        let indent: Int
        if case .value(.int(let rawIndent)) = fields["indent"] {
            indent = min(max(Int(rawIndent), 0), 16)
        } else {
            indent = 0
        }

        let textIndent: Int
        if case .value(.int(let rawTextIndent)) = fields["text_indent"] {
            textIndent = min(max(Int(rawTextIndent), -16), 16)
        } else {
            textIndent = 0
        }

        let mediaAlign: ArcaMediaBoxAlignment?
        if case .value(.text(let rawMediaAlign)) = fields["align"] {
            mediaAlign = ArcaMediaBoxAlignment(rawValue: rawMediaAlign)
        } else {
            mediaAlign = nil
        }

        return ArcaBlockStyle(
            textAlign: textAlign,
            lineHeight: lineHeight,
            indent: indent,
            textIndent: textIndent,
            mediaAlign: mediaAlign
        )
    }

    public static func parse(block: ArcaBlockNodeSnapshot) -> ArcaBlockStyle {
        parse(fields: block.fields)
    }
}

// MARK: - Flat-List Ordinals (ADR-0023 Decision 3, L1-L3)

/// Flat list item classification (`ADR-0023` decision 3).
public enum ArcaListKind: String, Equatable, Hashable, Sendable, CaseIterable {
    case bulleted
    case numbered
    case task
}

/// Per-level configuration parsed from a list item's `list_levels` array.
public struct ArcaListLevelConfig: Equatable, Hashable, Sendable {
    public let start: Int?
    public let restartAfter: Int?

    public init(start: Int? = nil, restartAfter: Int? = nil) {
        self.start = start
        self.restartAfter = restartAfter
    }
}

/// Derived flat-list projection entry for a single list-bearing block (`ADR-0023` L1-L3).
public struct ArcaListOrdinalEntry: Equatable, Hashable, Sendable {
    public let componentId: ArcaId
    public let kind: ArcaListKind
    public let indent: Int
    public let ordinal: Int?
    public let marker: String
    public let checked: Bool?
    public let listId: String?
    public let listStyle: String?

    public init(
        componentId: ArcaId,
        kind: ArcaListKind,
        indent: Int,
        ordinal: Int?,
        marker: String,
        checked: Bool?,
        listId: String?,
        listStyle: String? = nil
    ) {
        self.componentId = componentId
        self.kind = kind
        self.indent = indent
        self.ordinal = ordinal
        self.marker = marker
        self.checked = checked
        self.listId = listId
        self.listStyle = listStyle
    }
}

/// Pure ADR-0023 L1-L3 flat-list ordinal and marker derivation matching
/// `tools/oracle/catalog_replay.py::_derive_flat_list_ordinals`.
public enum ArcaFlatListOrdinals {
    private enum ListScope: Hashable {
        case named(String)
        case unnamed(ArcaPlacementTarget)
    }

    private struct CounterKey: Hashable {
        let scope: ListScope
        let indent: Int
    }

    public static func compute(
        rootIds: [ArcaId],
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?,
        slotChildrenLookup: (ArcaId, String) -> [ArcaId]
    ) -> [ArcaId: ArcaListOrdinalEntry] {
        var counters: [CounterKey: Int] = [:]
        var levelConfigs: [ListScope: [ArcaListLevelConfig]] = [:]
        var result: [ArcaId: ArcaListOrdinalEntry] = [:]
        var visited: Set<ArcaId> = []

        func walk(siblings: [ArcaId], containerTarget: ArcaPlacementTarget) {
            for cid in siblings {
                guard visited.insert(cid).inserted, let block = blockLookup(cid) else {
                    continue
                }

                // L1: no visible list_type => non-list item (does not reset counters).
                if let rawType = block.stringField("list_type"),
                   let kind = ArcaListKind(rawValue: rawType) {
                    let indent = min(max(Int(block.intField("indent") ?? 0), 0), 16)
                    let rawListId = block.stringField("list_id")
                    let normalizedListId = (rawListId?.isEmpty == false) ? rawListId : nil
                    let scope: ListScope = normalizedListId.map(ListScope.named) ?? .unnamed(containerTarget)

                    let listStart = block.intField("list_start").map(Int.init)
                    let listRestart = block.intField("list_restart").map(Int.init)
                    let listStyle = block.stringField("list_style")
                    let checkedRaw = block.boolField("checked")

                    if let rawLevels = block.fieldValue("list_levels"),
                       case .array(let levelItems) = rawLevels {
                        var parsedLevels: [ArcaListLevelConfig] = []
                        parsedLevels.reserveCapacity(levelItems.count)
                        for entry in levelItems {
                            if case .map(let pairs) = entry {
                                var startVal: Int?
                                var restartAfterVal: Int?
                                for (k, v) in pairs {
                                    if k == "start", case .int(let n) = v {
                                        startVal = Int(n)
                                    } else if k == "restart_after", case .int(let n) = v {
                                        restartAfterVal = Int(n)
                                    }
                                }
                                parsedLevels.append(
                                    ArcaListLevelConfig(start: startVal, restartAfter: restartAfterVal)
                                )
                            } else {
                                parsedLevels.append(ArcaListLevelConfig())
                            }
                        }
                        levelConfigs[scope] = parsedLevels
                    }

                    // L2: checked is ignored unless list_type == "task".
                    let effectiveChecked: Bool? = (kind == .task) ? checkedRaw : nil

                    // L3: honor list_levels restart_after for deeper levels in the same list scope.
                    let levelsForList = levelConfigs[scope] ?? []
                    for existingKey in Array(counters.keys) {
                        guard existingKey.scope == scope, existingKey.indent > indent else {
                            continue
                        }
                        if existingKey.indent < levelsForList.count,
                           let restartAfter = levelsForList[existingKey.indent].restartAfter,
                           indent <= restartAfter {
                            counters.removeValue(forKey: existingKey)
                        }
                    }

                    var ordinal: Int? = nil
                    if kind == .numbered {
                        let key = CounterKey(scope: scope, indent: indent)
                        let levelStart: Int
                        if indent < levelsForList.count, let cfgStart = levelsForList[indent].start {
                            levelStart = cfgStart
                        } else {
                            levelStart = 1
                        }
                        let computed: Int
                        if let restart = listRestart {
                            computed = restart
                        } else if let previous = counters[key] {
                            computed = previous + 1
                        } else if let explicitStart = listStart {
                            computed = explicitStart
                        } else {
                            computed = levelStart
                        }
                        counters[key] = computed
                        ordinal = computed
                    }

                    let marker = formatMarker(
                        kind: kind,
                        ordinal: ordinal,
                        indent: indent,
                        style: listStyle,
                        checked: effectiveChecked
                    )
                    result[cid] = ArcaListOrdinalEntry(
                        componentId: cid,
                        kind: kind,
                        indent: indent,
                        ordinal: ordinal,
                        marker: marker,
                        checked: effectiveChecked,
                        listId: normalizedListId,
                        listStyle: listStyle
                    )
                }

                // Recurse into child slots in deterministic document order.
                for slotName in orderedTraversalSlotNames(for: block, slotChildrenLookup: slotChildrenLookup) {
                    let children = slotChildrenLookup(cid, slotName)
                    if !children.isEmpty {
                        walk(siblings: children, containerTarget: .slot(parent: cid, slot: slotName))
                    }
                }
            }
        }

        walk(siblings: rootIds, containerTarget: .scopeRoot)
        return result
    }

    @MainActor
    public static func compute(from dataSource: any ArcaBlockDataSource) -> [ArcaId: ArcaListOrdinalEntry] {
        compute(
            rootIds: dataSource.rootChildren,
            blockLookup: { dataSource.blockSnapshot(id: $0) },
            slotChildrenLookup: { dataSource.slotChildren(parent: $0, slot: $1) }
        )
    }

    public static func formatMarker(
        kind: ArcaListKind,
        ordinal: Int?,
        indent: Int,
        style: String?,
        checked: Bool?
    ) -> String {
        switch kind {
        case .task:
            return (checked == true) ? "☑" : "☐"
        case .bulleted:
            switch style?.lowercased() {
            case "disc":
                return "•"
            case "circle":
                return "◦"
            case "square":
                return "▪"
            default:
                switch indent % 3 {
                case 0: return "•"
                case 1: return "◦"
                default: return "▪"
                }
            }
        case .numbered:
            let n = ordinal ?? 1
            switch (style ?? "decimal").lowercased() {
            case "lower-alpha", "lower-latin":
                return "\(formatAlpha(n, uppercase: false))."
            case "upper-alpha", "upper-latin":
                return "\(formatAlpha(n, uppercase: true))."
            case "lower-roman":
                return "\(formatRoman(n, uppercase: false))."
            case "upper-roman":
                return "\(formatRoman(n, uppercase: true))."
            default:
                return "\(n)."
            }
        }
    }

    private static func formatAlpha(_ n: Int, uppercase: Bool) -> String {
        guard n > 0 else { return "\(n)" }
        let base: UInt32 = uppercase ? 65 : 97
        var remaining = n
        var scalars: [UnicodeScalar] = []
        while remaining > 0 {
            let offset = (remaining - 1) % 26
            if let scalar = UnicodeScalar(base + UInt32(offset)) {
                scalars.append(scalar)
            }
            remaining = (remaining - 1) / 26
        }
        return String(String.UnicodeScalarView(scalars.reversed()))
    }

    private static func formatRoman(_ n: Int, uppercase: Bool) -> String {
        guard (1...3999).contains(n) else { return "\(n)" }
        let numerals: [(Int, String)] = [
            (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"),
            (100, "C"), (90, "XC"), (50, "L"), (40, "XL"),
            (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
        ]
        var remaining = n
        var out = ""
        for (value, symbol) in numerals {
            while remaining >= value {
                out += symbol
                remaining -= value
            }
        }
        return uppercase ? out : out.lowercased()
    }
}

// MARK: - Table of Contents (ADR-0023 Decision 1)

/// One derived heading entry for `core.toc@1`.
public struct ArcaTocEntry: Equatable, Hashable, Identifiable, Sendable {
    public let componentId: ArcaId
    public let level: Int
    public let title: String

    public var id: ArcaId { componentId }

    public init(componentId: ArcaId, level: Int, title: String) {
        self.componentId = componentId
        self.level = min(max(level, 1), 6)
        self.title = title
    }
}

/// Extracts heading outline entries in scope document order (recursing container slots).
public enum ArcaTableOfContents {
    public static func extract(
        rootIds: [ArcaId],
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?,
        textLookup: (ArcaId) -> ArcaTextNodeSnapshot?,
        slotChildrenLookup: (ArcaId, String) -> [ArcaId]
    ) -> [ArcaTocEntry] {
        var entries: [ArcaTocEntry] = []
        var visited: Set<ArcaId> = []

        func walk(_ ids: [ArcaId]) {
            for cid in ids {
                guard visited.insert(cid).inserted, let block = blockLookup(cid) else {
                    continue
                }
                if block.typeId == "core.heading" {
                    let level = Int(block.intField("level") ?? 1)
                    let title: String
                    if let textId = block.ownedTextId("text") {
                        title = textLookup(textId)?.visibleText ?? ""
                    } else {
                        title = ""
                    }
                    entries.append(ArcaTocEntry(componentId: cid, level: level, title: title))
                }
                for slotName in orderedTraversalSlotNames(for: block, slotChildrenLookup: slotChildrenLookup) {
                    let children = slotChildrenLookup(cid, slotName)
                    if !children.isEmpty {
                        walk(children)
                    }
                }
            }
        }

        walk(rootIds)
        return entries
    }

    @MainActor
    public static func extract(from dataSource: any ArcaBlockDataSource) -> [ArcaTocEntry] {
        extract(
            rootIds: dataSource.rootChildren,
            blockLookup: { dataSource.blockSnapshot(id: $0) },
            textLookup: { dataSource.textSnapshot(id: $0) },
            slotChildrenLookup: { dataSource.slotChildren(parent: $0, slot: $1) }
        )
    }
}

// MARK: - Footnote Index (ADR-0023 Decision 1)

/// One numbered `core.footnote-definition@1` block in document order.
public struct ArcaFootnoteEntry: Equatable, Hashable, Identifiable, Sendable {
    public let componentId: ArcaId
    public let identifier: String
    public let ordinal: Int

    public var id: ArcaId { componentId }

    public init(componentId: ArcaId, identifier: String, ordinal: Int) {
        self.componentId = componentId
        self.identifier = identifier
        self.ordinal = ordinal
    }
}

/// Derived 1-based footnote ordinal map keyed by `identifier`.
public struct ArcaFootnoteIndex: Equatable, Sendable {
    public let entries: [ArcaFootnoteEntry]
    private let byIdentifier: [String: ArcaFootnoteEntry]

    public init(entries: [ArcaFootnoteEntry] = []) {
        self.entries = entries
        var map: [String: ArcaFootnoteEntry] = [:]
        map.reserveCapacity(entries.count)
        for entry in entries where map[entry.identifier] == nil {
            map[entry.identifier] = entry
        }
        self.byIdentifier = map
    }

    public func ordinal(for identifier: String) -> Int? {
        byIdentifier[identifier]?.ordinal
    }

    public func componentId(for identifier: String) -> ArcaId? {
        byIdentifier[identifier]?.componentId
    }

    public static func extract(
        rootIds: [ArcaId],
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?,
        slotChildrenLookup: (ArcaId, String) -> [ArcaId]
    ) -> ArcaFootnoteIndex {
        var entries: [ArcaFootnoteEntry] = []
        var seenIdentifiers: Set<String> = []
        var visited: Set<ArcaId> = []

        func walk(_ ids: [ArcaId]) {
            for cid in ids {
                guard visited.insert(cid).inserted, let block = blockLookup(cid) else {
                    continue
                }
                if block.typeId == "core.footnote-definition",
                   let identifier = block.stringField("identifier"),
                   !identifier.isEmpty,
                   seenIdentifiers.insert(identifier).inserted {
                    entries.append(
                        ArcaFootnoteEntry(
                            componentId: cid,
                            identifier: identifier,
                            ordinal: entries.count + 1
                        )
                    )
                }
                for slotName in orderedTraversalSlotNames(for: block, slotChildrenLookup: slotChildrenLookup) {
                    let children = slotChildrenLookup(cid, slotName)
                    if !children.isEmpty {
                        walk(children)
                    }
                }
            }
        }

        walk(rootIds)
        return ArcaFootnoteIndex(entries: entries)
    }

    @MainActor
    public static func extract(from dataSource: any ArcaBlockDataSource) -> ArcaFootnoteIndex {
        extract(
            rootIds: dataSource.rootChildren,
            blockLookup: { dataSource.blockSnapshot(id: $0) },
            slotChildrenLookup: { dataSource.slotChildren(parent: $0, slot: $1) }
        )
    }
}

// MARK: - Document Table Layout (ADR-0023 Decision 2, M1-M3)

/// Column specification derived from a `core.table-column@1` child.
public struct ArcaTableColumnSpec: Equatable, Hashable, Identifiable, Sendable {
    public let columnId: ArcaId
    public let width: Double?

    public var id: ArcaId { columnId }

    public init(columnId: ArcaId, width: Double? = nil) {
        self.columnId = columnId
        self.width = width
    }
}

/// One non-covered cell placement in a `core.table@1` grid.
public struct ArcaTableCellLayout: Equatable, Identifiable, Sendable {
    public let rowId: ArcaId
    public let columnId: ArcaId
    public let slotName: String
    public let rowIndex: Int
    public let colIndex: Int
    public let rowSpan: Int
    public let colSpan: Int
    public let isHeader: Bool
    public let background: String?
    public let borders: [String: ArcaFieldView]

    public var id: String { "\(rowId.hex):\(columnId.hex)" }

    public init(
        rowId: ArcaId,
        columnId: ArcaId,
        slotName: String,
        rowIndex: Int,
        colIndex: Int,
        rowSpan: Int = 1,
        colSpan: Int = 1,
        isHeader: Bool = false,
        background: String? = nil,
        borders: [String: ArcaFieldView] = [:]
    ) {
        self.rowId = rowId
        self.columnId = columnId
        self.slotName = slotName
        self.rowIndex = rowIndex
        self.colIndex = colIndex
        self.rowSpan = max(1, rowSpan)
        self.colSpan = max(1, colSpan)
        self.isHeader = isHeader
        self.background = background
        self.borders = borders
    }
}

/// One row of a `core.table@1` layout containing only non-covered cells.
public struct ArcaTableRowLayout: Equatable, Identifiable, Sendable {
    public let rowId: ArcaId
    public let rowIndex: Int
    public let height: Double?
    public let cells: [ArcaTableCellLayout]

    public var id: ArcaId { rowId }

    public init(
        rowId: ArcaId,
        rowIndex: Int,
        height: Double? = nil,
        cells: [ArcaTableCellLayout]
    ) {
        self.rowId = rowId
        self.rowIndex = rowIndex
        self.height = height
        self.cells = cells
    }
}

/// Resolved grid geometry for a `core.table@1` block obeying ADR-0023 M1-M3 covered-cell masking.
public struct ArcaDocumentTableLayout: Equatable, Sendable {
    public struct GridPosition: Hashable, Sendable {
        public let row: Int
        public let col: Int

        public init(row: Int, col: Int) {
            self.row = row
            self.col = col
        }
    }

    public let tableId: ArcaId
    public let marginLeft: Double?
    public let columns: [ArcaTableColumnSpec]
    public let rows: [ArcaTableRowLayout]
    public let coveredPositions: Set<GridPosition>

    public init(
        tableId: ArcaId,
        marginLeft: Double? = nil,
        columns: [ArcaTableColumnSpec] = [],
        rows: [ArcaTableRowLayout] = [],
        coveredPositions: Set<GridPosition> = []
    ) {
        self.tableId = tableId
        self.marginLeft = marginLeft
        self.columns = columns
        self.rows = rows
        self.coveredPositions = coveredPositions
    }

    public func isCovered(rowIndex: Int, colIndex: Int) -> Bool {
        coveredPositions.contains(GridPosition(row: rowIndex, col: colIndex))
    }

    public static func build(
        tableId: ArcaId,
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?,
        slotChildrenLookup: (ArcaId, String) -> [ArcaId]
    ) -> ArcaDocumentTableLayout {
        let tableBlock = blockLookup(tableId)
        let marginLeft = tableBlock?.decimalField("margin_left")

        let columnIds = slotChildrenLookup(tableId, "columns")
        let rowIds = slotChildrenLookup(tableId, "rows")

        let columns: [ArcaTableColumnSpec] = columnIds.map { colId in
            let colBlock = blockLookup(colId)
            return ArcaTableColumnSpec(columnId: colId, width: colBlock?.decimalField("width"))
        }

        var covered: Set<GridPosition> = []
        var rows: [ArcaTableRowLayout] = []
        rows.reserveCapacity(rowIds.count)

        for (rowIndex, rowId) in rowIds.enumerated() {
            let rowBlock = blockLookup(rowId)
            let rowHeight = rowBlock?.decimalField("height")

            var cellAttrsByColHex: [String: ArcaMarkValue] = [:]
            if let rowBlock {
                for entry in rowBlock.mapField("cell_attributes") {
                    cellAttrsByColHex[entry.key] = entry.value
                }
            }

            var rowCells: [ArcaTableCellLayout] = []
            rowCells.reserveCapacity(columns.count)

            for (colIndex, colSpec) in columns.enumerated() {
                if covered.contains(GridPosition(row: rowIndex, col: colIndex)) {
                    continue
                }
                let colHex = colSpec.columnId.hex
                var isHeader = false
                var background: String? = nil
                var borders: [String: ArcaFieldView] = [:]
                var rawColSpan = 1
                var rawRowSpan = 1

                if let attrValue = cellAttrsByColHex[colHex], case .map(let pairs) = attrValue {
                    for (k, v) in pairs {
                        switch k {
                        case "header":
                            if case .bool(let flag) = v { isHeader = flag }
                        case "background":
                            if case .text(let bg) = v { background = bg }
                        case "col_span":
                            if case .int(let span) = v { rawColSpan = Int(span) }
                        case "row_span":
                            if case .int(let span) = v { rawRowSpan = Int(span) }
                        case "borders":
                            if case .map(let borderPairs) = v {
                                for (side, sideValue) in borderPairs {
                                    borders[side] = .value(sideValue)
                                }
                            }
                        default:
                            break
                        }
                    }
                }

                let maxColSpanByBounds = max(1, min(rawColSpan, max(1, columns.count - colIndex)))
                var clampedColSpan = 1
                if maxColSpanByBounds > 1 {
                    for c in (colIndex + 1)..<(colIndex + maxColSpanByBounds) {
                        if covered.contains(GridPosition(row: rowIndex, col: c)) {
                            break
                        }
                        clampedColSpan += 1
                    }
                }

                let maxRowSpanByBounds = max(1, min(rawRowSpan, max(1, rowIds.count - rowIndex)))
                var clampedRowSpan = 1
                if maxRowSpanByBounds > 1 {
                    rowSpanLoop: for r in (rowIndex + 1)..<(rowIndex + maxRowSpanByBounds) {
                        for c in colIndex..<(colIndex + clampedColSpan) {
                            if covered.contains(GridPosition(row: r, col: c)) {
                                break rowSpanLoop
                            }
                        }
                        clampedRowSpan += 1
                    }
                }

                if clampedColSpan > 1 || clampedRowSpan > 1 {
                    for r in rowIndex..<(rowIndex + clampedRowSpan) {
                        for c in colIndex..<(colIndex + clampedColSpan) {
                            if r != rowIndex || c != colIndex {
                                covered.insert(GridPosition(row: r, col: c))
                            }
                        }
                    }
                }

                rowCells.append(
                    ArcaTableCellLayout(
                        rowId: rowId,
                        columnId: colSpec.columnId,
                        slotName: "cell:\(colHex)",
                        rowIndex: rowIndex,
                        colIndex: colIndex,
                        rowSpan: clampedRowSpan,
                        colSpan: clampedColSpan,
                        isHeader: isHeader,
                        background: background,
                        borders: borders
                    )
                )
            }

            rows.append(
                ArcaTableRowLayout(
                    rowId: rowId,
                    rowIndex: rowIndex,
                    height: rowHeight,
                    cells: rowCells
                )
            )
        }

        return ArcaDocumentTableLayout(
            tableId: tableId,
            marginLeft: marginLeft,
            columns: columns,
            rows: rows,
            coveredPositions: covered
        )
    }

    @MainActor
    public static func build(
        tableId: ArcaId,
        from dataSource: any ArcaBlockDataSource
    ) -> ArcaDocumentTableLayout {
        build(
            tableId: tableId,
            blockLookup: { dataSource.blockSnapshot(id: $0) },
            slotChildrenLookup: { dataSource.slotChildren(parent: $0, slot: $1) }
        )
    }
}

// MARK: - Bundled Document Derived Context

/// All derived document-wide block projections computed once per render pass.
public struct ArcaDocumentDerivedContext: Equatable, Sendable {
    public let listOrdinals: [ArcaId: ArcaListOrdinalEntry]
    public let tocEntries: [ArcaTocEntry]
    public let footnoteIndex: ArcaFootnoteIndex

    public static let empty = ArcaDocumentDerivedContext()

    public init(
        listOrdinals: [ArcaId: ArcaListOrdinalEntry] = [:],
        tocEntries: [ArcaTocEntry] = [],
        footnoteIndex: ArcaFootnoteIndex = ArcaFootnoteIndex()
    ) {
        self.listOrdinals = listOrdinals
        self.tocEntries = tocEntries
        self.footnoteIndex = footnoteIndex
    }

    @MainActor
    public static func compute(from dataSource: any ArcaBlockDataSource) -> ArcaDocumentDerivedContext {
        ArcaDocumentDerivedContext(
            listOrdinals: ArcaFlatListOrdinals.compute(from: dataSource),
            tocEntries: ArcaTableOfContents.extract(from: dataSource),
            footnoteIndex: ArcaFootnoteIndex.extract(from: dataSource)
        )
    }

    @MainActor
    internal static func computeUntracked(from document: ArcaObservableDocument) -> ArcaDocumentDerivedContext {
        let roots = document.untrackedRootChildren
        let blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot? = { document.untrackedBlockSnapshot(id: $0) }
        let textLookup: (ArcaId) -> ArcaTextNodeSnapshot? = { document.untrackedTextSnapshot(id: $0) }
        let slotLookup: (ArcaId, String) -> [ArcaId] = { document.untrackedSlotChildren(parent: $0, slot: $1) }
        return ArcaDocumentDerivedContext(
            listOrdinals: ArcaFlatListOrdinals.compute(
                rootIds: roots,
                blockLookup: blockLookup,
                slotChildrenLookup: slotLookup
            ),
            tocEntries: ArcaTableOfContents.extract(
                rootIds: roots,
                blockLookup: blockLookup,
                textLookup: textLookup,
                slotChildrenLookup: slotLookup
            ),
            footnoteIndex: ArcaFootnoteIndex.extract(
                rootIds: roots,
                blockLookup: blockLookup,
                slotChildrenLookup: slotLookup
            )
        )
    }
}

/// Per-block `@Observable` wrapper for a single listable block's derived list ordinal entry.
///
/// Mutated strictly in place when a block's own `ArcaListOrdinalEntry` changes so sibling blocks
/// receive zero `@Observable` invalidations when unrelated blocks change.
@MainActor
@Observable
public final class ArcaListOrdinalBox {
    public var entry: ArcaListOrdinalEntry?

    public init(entry: ArcaListOrdinalEntry? = nil) {
        self.entry = entry
    }
}

/// Granular `@MainActor @Observable` store for document-wide derived block projections (`B1`).
///
/// - When bound to an embedded `ArcaObservableDocument`, subscribes via `addPatchObserver` and
///   recomputes strictly off untracked backing state when a relevant structural, component, or
///   heading-text patch arrives, mutating only the `ArcaListOrdinalBox` instances, `tocEntries`,
///   or `footnoteIndex` values that actually changed.
/// - `ArcaDocumentView.body` tracks only `dataSource.rootChildren` and passes this reference-typed
///   store into each `ArcaBlockNodeView` without computing a whole-document value struct in `body`.
@MainActor
@Observable
public final class ArcaDocumentDerivedStore {
    public private(set) var tocEntries: [ArcaTocEntry]
    public private(set) var footnoteIndex: ArcaFootnoteIndex

    @ObservationIgnored
    private var ordinalBoxes: [ArcaId: ArcaListOrdinalBox] = [:]

    @ObservationIgnored
    private var headingTextIds: Set<ArcaId> = []

    @ObservationIgnored
    private weak var boundDataSource: (any ArcaBlockDataSource)?

    @ObservationIgnored
    private var lastSyncedThinRevision: UInt64?

    @ObservationIgnored
    nonisolated(unsafe) private weak var observedDocument: ArcaObservableDocument?

    @ObservationIgnored
    nonisolated(unsafe) private var patchObserverId: UInt64?

    public init(initial: ArcaDocumentDerivedContext = .empty) {
        self.tocEntries = initial.tocEntries
        self.footnoteIndex = initial.footnoteIndex
        for (blockId, entry) in initial.listOrdinals {
            self.ordinalBoxes[blockId] = ArcaListOrdinalBox(entry: entry)
        }
    }

    public init(document: ArcaObservableDocument) {
        self.tocEntries = []
        self.footnoteIndex = ArcaFootnoteIndex()
        bindIfNeeded(to: document)
    }

    deinit {
        if let id = patchObserverId, let doc = observedDocument {
            Task { @MainActor in
                doc.removePatchObserver(id)
            }
        }
    }

    /// Returns the stable per-block observable ordinal box without tracking whole-store changes.
    public func ordinalBox(for blockId: ArcaId) -> ArcaListOrdinalBox {
        if let existing = ordinalBoxes[blockId] {
            return existing
        }
        let created = ArcaListOrdinalBox(entry: nil)
        ordinalBoxes[blockId] = created
        return created
    }

    /// Captures a point-in-time value snapshot of all derived projections.
    public func snapshot() -> ArcaDocumentDerivedContext {
        var ordinals: [ArcaId: ArcaListOrdinalEntry] = [:]
        ordinals.reserveCapacity(ordinalBoxes.count)
        for (id, box) in ordinalBoxes {
            if let entry = box.entry {
                ordinals[id] = entry
            }
        }
        return ArcaDocumentDerivedContext(
            listOrdinals: ordinals,
            tocEntries: tocEntries,
            footnoteIndex: footnoteIndex
        )
    }

    /// Binds to `document` via `addPatchObserver` using untracked reads so calling this from
    /// `ArcaDocumentView.body` registers zero `@Observable` dependencies on `document.blocks`,
    /// `document.texts`, or any child block/text projection.
    public func bindIfNeeded(to document: ArcaObservableDocument) {
        if observedDocument === document, patchObserverId != nil {
            return
        }
        detach()
        boundDataSource = document
        observedDocument = document
        recomputeUntracked(from: document)
        patchObserverId = document.addPatchObserver { [weak self, weak document] event in
            guard let self, let document else { return }
            if self.shouldRecompute(for: event) {
                self.recomputeUntracked(from: document)
            }
        }
    }

    /// Synchronizes derived projections from a non-embedded data source (`ArcaThinDocumentStore`
    /// or custom `ArcaBlockDataSource`).
    public func syncNonObservable(from dataSource: any ArcaBlockDataSource) {
        if let doc = dataSource.observableDocument {
            bindIfNeeded(to: doc)
            return
        }
        if observedDocument != nil {
            detach()
        }
        if let thinStore = dataSource as? ArcaThinDocumentStore {
            let currentRevision = thinStore.revision
            if boundDataSource === thinStore, lastSyncedThinRevision == currentRevision {
                return
            }
            boundDataSource = thinStore
            lastSyncedThinRevision = currentRevision
            applyDerivedContext(ArcaDocumentDerivedContext.compute(from: thinStore))
            return
        }
        boundDataSource = dataSource
        lastSyncedThinRevision = nil
        applyDerivedContext(ArcaDocumentDerivedContext.compute(from: dataSource))
    }

    /// Unregisters any active `ArcaObservableDocument` patch observer.
    public func detach() {
        if let id = patchObserverId, let doc = observedDocument {
            doc.removePatchObserver(id)
        }
        patchObserverId = nil
        observedDocument = nil
        lastSyncedThinRevision = nil
    }

    private static let derivationRelevantFields: Set<String> = [
        "list_type",
        "list_style",
        "list_id",
        "list_start",
        "list_restart",
        "list_levels",
        "indent",
        "checked",
        "level",
        "identifier",
    ]

    private func shouldRecompute(for event: ArcaEditorPatchEvent) -> Bool {
        if event.projectionResynchronized || event.patches.isEmpty {
            return true
        }
        for patch in event.patches {
            switch patch {
            case .componentInserted, .componentRemoved, .componentMoved, .unrecognized:
                return true
            case .componentChanged(_, let fieldPaths):
                if fieldPaths.isEmpty {
                    return true
                }
                for path in fieldPaths {
                    if Self.derivationRelevantFields.contains(path.field) {
                        return true
                    }
                }
            case .textInserted(let textId, _, _), .textDeleted(let textId, _):
                if headingTextIds.contains(textId) {
                    return true
                }
            case .inlineChanged, .marksChanged, .commentChanged, .derivedChanged, .registryChanged:
                continue
            }
        }
        return false
    }

    private func recomputeUntracked(from document: ArcaObservableDocument) {
        let next = ArcaDocumentDerivedContext.computeUntracked(from: document)
        var nextHeadingTexts: Set<ArcaId> = []
        nextHeadingTexts.reserveCapacity(next.tocEntries.count)
        for entry in next.tocEntries {
            if let snap = document.untrackedBlockSnapshot(id: entry.componentId),
               let textId = snap.ownedTextId("text") {
                nextHeadingTexts.insert(textId)
            }
        }
        headingTextIds = nextHeadingTexts
        applyDerivedContext(next)
    }

    private func applyDerivedContext(_ next: ArcaDocumentDerivedContext) {
        let allIds = Set(ordinalBoxes.keys).union(next.listOrdinals.keys)
        for blockId in allIds {
            let nextEntry = next.listOrdinals[blockId]
            if let box = ordinalBoxes[blockId] {
                if box.entry != nextEntry {
                    box.entry = nextEntry
                }
            } else if let nextEntry {
                ordinalBoxes[blockId] = ArcaListOrdinalBox(entry: nextEntry)
            }
        }
        if tocEntries != next.tocEntries {
            tocEntries = next.tocEntries
        }
        if footnoteIndex != next.footnoteIndex {
            footnoteIndex = next.footnoteIndex
        }
    }
}

// MARK: - Pure Dataset Derived-View Projection Deriver (ADR-0023 D1-D5 & V1-V2)

/// Pure-Swift derivation of `ArcaTableProjection` and `ArcaChartProjection` from loaded
/// `core.dataset@1`, `core.table-view@1`, and `core.chart-view@1` component snapshots.
/// Enables full derived-view rendering over FFI-free `ArcaThinDocumentStore`.
public enum ArcaDatasetProjectionDeriver {
    public static func tableProjection(
        viewId: ArcaId,
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?
    ) -> ArcaTableProjection? {
        guard let view = blockLookup(viewId),
              view.typeId == "core.table-view",
              view.lifecycle != .tombstoned,
              let sourceRef = view.referenceField("source"),
              let dataset = blockLookup(sourceRef.targetComponent),
              dataset.typeId == "core.dataset",
              dataset.lifecycle != .tombstoned else {
            return nil
        }

        let columns = parseDatasetColumns(from: dataset)
        guard !columns.isEmpty else { return nil }
        let rowsMap = parseDatasetCells(from: dataset)

        var projectedRows: [ArcaTableRow] = []
        for rowId in rowsMap.keys.sorted() {
            let rowCells = rowsMap[rowId] ?? [:]
            let cells: [ArcaTableCellEntry] = columns.map { col in
                guard let raw = rowCells[col.fieldId] else {
                    return ArcaTableCellEntry(fieldId: col.fieldId, value: nil)
                }
                let cellVal: ArcaDatasetCellValue?
                switch (col.fieldType, raw) {
                case (.text, .text(let s)):
                    cellVal = .text(s)
                case (.int, .int(let n)):
                    cellVal = .int(n)
                default:
                    cellVal = nil
                }
                return ArcaTableCellEntry(fieldId: col.fieldId, value: cellVal)
            }
            projectedRows.append(ArcaTableRow(rowId: rowId, cells: cells))
        }

        return ArcaTableProjection(
            componentId: viewId,
            datasetId: sourceRef.targetComponent,
            fields: columns,
            rows: projectedRows
        )
    }

    public static func chartProjection(
        viewId: ArcaId,
        blockLookup: (ArcaId) -> ArcaBlockNodeSnapshot?
    ) -> ArcaChartProjection? {
        guard let view = blockLookup(viewId),
              view.typeId == "core.chart-view",
              view.lifecycle != .tombstoned,
              let labelField = view.stringField("label_field"), !labelField.isEmpty,
              let valueField = view.stringField("value_field"), !valueField.isEmpty,
              let sourceRef = view.referenceField("source"),
              let dataset = blockLookup(sourceRef.targetComponent),
              dataset.typeId == "core.dataset",
              dataset.lifecycle != .tombstoned else {
            return nil
        }

        let columns = parseDatasetColumns(from: dataset)
        let typeByField = Dictionary(
            columns.map { ($0.fieldId, $0.fieldType) },
            uniquingKeysWith: { _, last in last }
        )
        // ADR-0023 rule V2: label_field must be "text" and value_field must be "int".
        guard typeByField[labelField] == .text, typeByField[valueField] == .int else {
            return nil
        }

        let rowsMap = parseDatasetCells(from: dataset)
        var points: [ArcaChartSeriesPoint] = []
        for rowId in rowsMap.keys.sorted() {
            guard let rowCells = rowsMap[rowId],
                  case .text(let label) = rowCells[labelField],
                  case .int(let value) = rowCells[valueField] else {
                continue
            }
            points.append(ArcaChartSeriesPoint(rowId: rowId, label: label, value: value))
        }

        return ArcaChartProjection(
            componentId: viewId,
            datasetId: sourceRef.targetComponent,
            labelFieldId: labelField,
            valueFieldId: valueField,
            points: points
        )
    }

    private static func parseDatasetColumns(from dataset: ArcaBlockNodeSnapshot) -> [ArcaDatasetFieldSpec] {
        guard let rawCols = dataset.fieldValue("columns"), case .array(let items) = rawCols else {
            return []
        }
        var result: [ArcaDatasetFieldSpec] = []
        result.reserveCapacity(items.count)
        for item in items {
            guard case .map(let pairs) = item else { continue }
            var fieldId: String?
            var fieldType: ArcaDatasetFieldType?
            for (k, v) in pairs {
                if k == "field_id", case .text(let s) = v {
                    fieldId = s
                } else if k == "type", case .text(let t) = v {
                    if t == "text" {
                        fieldType = .text
                    } else if t == "int" {
                        fieldType = .int
                    }
                }
            }
            if let fieldId, let fieldType {
                result.append(ArcaDatasetFieldSpec(fieldId: fieldId, fieldType: fieldType))
            }
        }
        return result
    }

    private static func parseDatasetCells(from dataset: ArcaBlockNodeSnapshot) -> [String: [String: ArcaMarkValue]] {
        var rows: [String: [String: ArcaMarkValue]] = [:]
        for entry in dataset.mapField("cells") {
            guard let keyBytes = decodeHexBytes(entry.key) else { continue }
            do {
                let decoded = try ArcaCborCodec.decodeRoot(keyBytes)
                guard case .array(let parts) = decoded,
                      parts.count == 2,
                      case .text(let rowId) = parts[0],
                      case .text(let fieldId) = parts[1] else {
                    continue
                }
                rows[rowId, default: [:]][fieldId] = entry.value
            } catch {
                continue
            }
        }
        return rows
    }

    internal static func decodeHexBytes(_ hex: String) -> Data? {
        let bytes = Array(hex.utf8)
        guard bytes.count.isMultiple(of: 2) else { return nil }
        var out = Data()
        out.reserveCapacity(bytes.count / 2)
        var index = 0
        while index < bytes.count {
            guard let hi = hexNibble(bytes[index]),
                  let lo = hexNibble(bytes[index + 1]) else {
                return nil
            }
            out.append((hi << 4) | lo)
            index += 2
        }
        return out
    }

    private static func hexNibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 0x30...0x39: return byte - 0x30 // '0'...'9'
        case 0x61...0x66: return byte - 0x61 + 10 // 'a'...'f'
        case 0x41...0x46: return byte - 0x41 + 10 // 'A'...'F'
        default: return nil
        }
    }
}

// MARK: - Internal Slot Traversal Ordering

internal func orderedTraversalSlotNames(
    for block: ArcaBlockNodeSnapshot,
    slotChildrenLookup: (ArcaId, String) -> [ArcaId]
) -> [String] {
    let available = block.sortedSlotNames
    guard !available.isEmpty else { return [] }
    switch block.typeId {
    case "core.details":
        var ordered: [String] = []
        if available.contains("summary") { ordered.append("summary") }
        if available.contains("content") { ordered.append("content") }
        for name in available where name != "summary" && name != "content" {
            ordered.append(name)
        }
        return ordered
    case "core.table":
        // Columns have no child blocks; traverse rows in document order.
        var ordered: [String] = []
        if available.contains("rows") { ordered.append("rows") }
        for name in available where name != "rows" {
            ordered.append(name)
        }
        return ordered
    default:
        _ = slotChildrenLookup
        return available
    }
}
