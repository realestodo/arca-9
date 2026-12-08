import Arca9Client
import Foundation
import SwiftUI

// MARK: - 1, 2, 3. core.table@1, core.table-column@1, core.table-row@1 (ADR-0023 M1-M3)

private struct ArcaTableCellGridPlacement: Equatable, Sendable {
    let rowIndex: Int
    let colIndex: Int
    let rowSpan: Int
    let colSpan: Int
}

private struct ArcaTableCellPlacementKey: LayoutValueKey {
    static let defaultValue = ArcaTableCellGridPlacement(rowIndex: 0, colIndex: 0, rowSpan: 1, colSpan: 1)
}

/// Proportional document table grid layout supporting exact `col_span` and `row_span`
/// placements while skipping covered slots per ADR-0023 M1-M3.
internal struct ArcaDocumentTableGridLayout: Layout {
    let columnWidths: [CGFloat]
    let rowMinHeights: [CGFloat]

    /// Expands column widths proportionally to fill `availableWidth` when fewer columns would
    /// otherwise leave dead void inside a wider card (`D7`), while preserving minimum widths
    /// when horizontal scrolling is required.
    internal static func resolvedColumnWidths(
        baseWidths: [CGFloat],
        availableWidth: CGFloat?
    ) -> [CGFloat] {
        guard !baseWidths.isEmpty else { return [] }
        let safeBases = baseWidths.map { ($0.isFinite && $0 > 0) ? $0 : 120 }
        let baseSum = safeBases.reduce(0, +)
        guard let availableWidth,
              availableWidth.isFinite,
              availableWidth > baseSum + 1,
              baseSum > 0 else {
            return safeBases
        }
        let scale = availableWidth / baseSum
        var scaled = safeBases.map { floor($0 * scale) }
        let remainder = availableWidth - scaled.reduce(0, +)
        if !scaled.isEmpty, remainder > 0 {
            scaled[scaled.count - 1] += remainder
        }
        return scaled
    }

    func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        let metrics = computeMetrics(subviews: subviews)
        return CGSize(width: metrics.totalWidth, height: metrics.totalHeight)
    }

    func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        let metrics = computeMetrics(subviews: subviews)
        for subview in subviews {
            let placement = subview[ArcaTableCellPlacementKey.self]
            let x = bounds.minX + metrics.colX(placement.colIndex)
            let y = bounds.minY + metrics.rowY(placement.rowIndex)
            let w = metrics.spanWidth(startCol: placement.colIndex, colSpan: placement.colSpan)
            let h = metrics.spanHeight(startRow: placement.rowIndex, rowSpan: placement.rowSpan)
            subview.place(
                at: CGPoint(x: x, y: y),
                proposal: ProposedViewSize(width: w, height: h)
            )
        }
    }

    private struct Metrics {
        let colWidths: [CGFloat]
        let rowHeights: [CGFloat]
        let colOffsets: [CGFloat]
        let rowOffsets: [CGFloat]

        var totalWidth: CGFloat { colOffsets.last ?? 0 }
        var totalHeight: CGFloat { rowOffsets.last ?? 0 }

        func colX(_ col: Int) -> CGFloat {
            guard col >= 0, col < colOffsets.count else { return 0 }
            return colOffsets[col]
        }

        func rowY(_ row: Int) -> CGFloat {
            guard row >= 0, row < rowOffsets.count else { return 0 }
            return rowOffsets[row]
        }

        func spanWidth(startCol: Int, colSpan: Int) -> CGFloat {
            let endCol = min(startCol + max(1, colSpan), colWidths.count)
            guard startCol >= 0, startCol < endCol else { return 0 }
            return colWidths[startCol..<endCol].reduce(0, +)
        }

        func spanHeight(startRow: Int, rowSpan: Int) -> CGFloat {
            let endRow = min(startRow + max(1, rowSpan), rowHeights.count)
            guard startRow >= 0, startRow < endRow else { return 0 }
            return rowHeights[startRow..<endRow].reduce(0, +)
        }
    }

    private func computeMetrics(subviews: Subviews) -> Metrics {
        let widths = columnWidths
        var heights = rowMinHeights

        // Pass 1: measure single-row cells so base row heights settle first.
        for subview in subviews {
            let placement = subview[ArcaTableCellPlacementKey.self]
            guard placement.rowSpan == 1,
                  placement.rowIndex >= 0,
                  placement.rowIndex < heights.count else {
                continue
            }
            let cellWidth = spanSum(widths, start: placement.colIndex, length: placement.colSpan)
            let measured = subview.sizeThatFits(ProposedViewSize(width: cellWidth, height: nil))
            heights[placement.rowIndex] = max(heights[placement.rowIndex], measured.height)
        }

        // Pass 2: ensure multi-row spans have sufficient cumulative height.
        for subview in subviews {
            let placement = subview[ArcaTableCellPlacementKey.self]
            guard placement.rowSpan > 1,
                  placement.rowIndex >= 0,
                  placement.rowIndex < heights.count else {
                continue
            }
            let cellWidth = spanSum(widths, start: placement.colIndex, length: placement.colSpan)
            let measured = subview.sizeThatFits(ProposedViewSize(width: cellWidth, height: nil))
            let endRow = min(placement.rowIndex + placement.rowSpan, heights.count)
            let currentSum = heights[placement.rowIndex..<endRow].reduce(0, +)
            if measured.height > currentSum, endRow > placement.rowIndex {
                heights[endRow - 1] += (measured.height - currentSum)
            }
        }

        var colOffsets: [CGFloat] = [0]
        colOffsets.reserveCapacity(widths.count + 1)
        for w in widths { colOffsets.append((colOffsets.last ?? 0) + w) }

        var rowOffsets: [CGFloat] = [0]
        rowOffsets.reserveCapacity(heights.count + 1)
        for h in heights { rowOffsets.append((rowOffsets.last ?? 0) + h) }

        return Metrics(
            colWidths: widths,
            rowHeights: heights,
            colOffsets: colOffsets,
            rowOffsets: rowOffsets
        )
    }

    private func spanSum(_ values: [CGFloat], start: Int, length: Int) -> CGFloat {
        let end = min(start + max(1, length), values.count)
        guard start >= 0, start < end else { return 0 }
        return values[start..<end].reduce(0, +)
    }
}

@MainActor
internal struct ArcaDocumentTableBlockView: View {
    let context: ArcaBlockRenderContext
    @State private var containerWidth: CGFloat = 0

    var body: some View {
        let layout = ArcaDocumentTableLayout.build(tableId: context.blockId, from: context.dataSource)
        let leadingMargin = CGFloat(max(0, layout.marginLeft ?? 0))

        Group {
            if layout.columns.isEmpty || layout.rows.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: "tablecells")
                        .foregroundStyle(.secondary)
                    Text("Empty table")
                        .font(context.theme.captionFont)
                        .foregroundStyle(.secondary)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                        .fill(context.theme.surfaceFill)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                        .strokeBorder(context.theme.tableBorderColor, lineWidth: 1)
                )
            } else {
                let baseColWidths: [CGFloat] = layout.columns.map { col in
                    if let w = col.width, w > 0 {
                        return CGFloat(min(max(w, 60), 640))
                    }
                    return 148
                }
                let usableWidth = containerWidth > 0 ? max(0, containerWidth - leadingMargin) : nil
                let colWidths = ArcaDocumentTableGridLayout.resolvedColumnWidths(
                    baseWidths: baseColWidths,
                    availableWidth: usableWidth
                )
                let rowMinHeights: [CGFloat] = layout.rows.map { row in
                    if let h = row.height, h > 0 {
                        return CGFloat(min(max(h, 28), 480))
                    }
                    return 36
                }
                let allCells = layout.rows.flatMap(\.cells)

                ScrollView(.horizontal, showsIndicators: true) {
                    ArcaDocumentTableGridLayout(
                        columnWidths: colWidths,
                        rowMinHeights: rowMinHeights
                    ) {
                        ForEach(allCells) { cell in
                            tableCellView(cell)
                                .layoutValue(
                                    key: ArcaTableCellPlacementKey.self,
                                    value: ArcaTableCellGridPlacement(
                                        rowIndex: cell.rowIndex,
                                        colIndex: cell.colIndex,
                                        rowSpan: cell.rowSpan,
                                        colSpan: cell.colSpan
                                    )
                                )
                        }
                    }
                    .clipShape(RoundedRectangle(cornerRadius: context.theme.smallCornerRadius, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: context.theme.smallCornerRadius, style: .continuous)
                            .strokeBorder(context.theme.tableBorderColor, lineWidth: 1)
                    )
                }
            }
        }
        .padding(.leading, leadingMargin)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.width
        } action: { newWidth in
            if abs(containerWidth - newWidth) >= 1 {
                containerWidth = newWidth
            }
        }
    }

    @ViewBuilder
    private func tableCellView(_ cell: ArcaTableCellLayout) -> some View {
        let cellChildren = context.dataSource.slotChildren(parent: cell.rowId, slot: cell.slotName)
        let explicitBg = cell.background.flatMap { ArcaRichTextAttributes.adaptiveSurfaceColor(css: $0) }
        let bgFill = explicitBg ?? (cell.isHeader ? context.theme.tableHeaderBackground : context.theme.elevatedSurfaceFill)
        let borderColor = resolvedCellBorderColor(cell.borders) ?? context.theme.tableBorderColor

        VStack(alignment: .leading, spacing: 4) {
            if cellChildren.isEmpty {
                Text(" ")
                    .font(context.theme.bodyFont)
                    .opacity(0)
                    .accessibilityHidden(true)
            } else {
                ForEach(cellChildren, id: \.self) { childId in
                    context.renderBlock(id: childId)
                }
            }
        }
        .font(cell.isHeader ? context.theme.bodyFont.weight(.semibold) : context.theme.bodyFont)
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(bgFill)
        .overlay(
            Rectangle()
                .strokeBorder(borderColor, lineWidth: 0.75)
        )
    }

    private func resolvedCellBorderColor(_ borders: [String: ArcaFieldView]) -> Color? {
        for side in ["top", "right", "bottom", "left"] {
            guard case .value(.map(let pairs)) = borders[side] else { continue }
            for (k, v) in pairs where k == "color" {
                if case .text(let css) = v, let color = ArcaRichTextAttributes.parseSwiftUIColor(css) {
                    return color
                }
            }
        }
        return nil
    }
}

@MainActor
internal struct ArcaTableColumnStandaloneView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let widthText = context.block.decimalField("width").map { "\(Int($0.rounded())) pt" } ?? "auto"
        HStack(spacing: 6) {
            Image(systemName: "rectangle.split.3x1")
                .font(.caption)
                .foregroundStyle(.secondary)
            Text("Table Column (\(widthText))")
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(RoundedRectangle(cornerRadius: 6).fill(context.theme.surfaceFill))
    }
}

@MainActor
internal struct ArcaTableRowStandaloneView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let cellSlots = context.block.sortedSlotNames.filter { $0.hasPrefix("cell:") }
        HStack(alignment: .top, spacing: 8) {
            if cellSlots.isEmpty {
                Text("Table Row")
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
            } else {
                ForEach(cellSlots, id: \.self) { slotName in
                    context.renderSlot(slotName, spacing: 4)
                        .padding(6)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .overlay(
                            RoundedRectangle(cornerRadius: 4)
                                .strokeBorder(context.theme.tableBorderColor, lineWidth: 0.75)
                        )
                }
            }
        }
    }
}

// MARK: - 4. core.dataset@1

@MainActor
internal struct ArcaDatasetBlockView: View {
    let context: ArcaBlockRenderContext
    @State private var containerWidth: CGFloat = 0

    var body: some View {
        let parsed = Self.parseDataset(from: context.block)
        let baseWidths: [CGFloat] = [84] + Array(repeating: CGFloat(132), count: parsed.columns.count)
        let resolvedWidths = ArcaDocumentTableGridLayout.resolvedColumnWidths(
            baseWidths: baseWidths,
            availableWidth: containerWidth > 0 ? containerWidth : nil
        )
        let rowColWidth = resolvedWidths.first ?? 84

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "cylinder.split.1x2")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text("Dataset")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                Text("\(parsed.columns.count) cols · \(parsed.rows.count) rows")
                    .font(.caption2.monospaced())
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(context.theme.codeHeaderBackground)

            Divider().opacity(0.6)

            if parsed.columns.isEmpty {
                Text("No schema columns defined.")
                    .font(context.theme.captionFont)
                    .foregroundStyle(.tertiary)
                    .padding(12)
            } else {
                ScrollView(.horizontal, showsIndicators: true) {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(spacing: 0) {
                            datasetCell("Row", isHeader: true, width: rowColWidth, badge: nil)
                            ForEach(Array(parsed.columns.enumerated()), id: \.element.fieldId) { colIdx, col in
                                let colWidth = (colIdx + 1) < resolvedWidths.count ? resolvedWidths[colIdx + 1] : 132
                                datasetCell(
                                    col.fieldId,
                                    isHeader: true,
                                    width: colWidth,
                                    badge: col.fieldType == .int ? "Int" : "Text"
                                )
                            }
                        }
                        ForEach(parsed.rows, id: \.rowId) { row in
                            HStack(spacing: 0) {
                                datasetCell(row.rowId, isHeader: false, width: rowColWidth, badge: nil, isMonospaced: true)
                                ForEach(Array(parsed.columns.enumerated()), id: \.element.fieldId) { colIdx, col in
                                    let colWidth = (colIdx + 1) < resolvedWidths.count ? resolvedWidths[colIdx + 1] : 132
                                    let valText = Self.formatCellValue(row.cells[col.fieldId])
                                    datasetCell(
                                        valText,
                                        isHeader: false,
                                        width: colWidth,
                                        badge: nil,
                                        isMonospaced: col.fieldType == .int
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.width
        } action: { newWidth in
            if abs(containerWidth - newWidth) >= 1 {
                containerWidth = newWidth
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .strokeBorder(context.theme.tableBorderColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func datasetCell(
        _ text: String,
        isHeader: Bool,
        width: CGFloat,
        badge: String?,
        isMonospaced: Bool = false
    ) -> some View {
        HStack(spacing: 5) {
            Text(text)
                .font(isHeader
                    ? context.theme.captionFont.weight(.semibold)
                    : (isMonospaced ? context.theme.captionFont.monospacedDigit() : context.theme.captionFont))
                .foregroundStyle(isHeader ? .primary : .secondary)
                .lineLimit(1)
            if let badge {
                Text(badge)
                    .font(.system(size: 9, weight: .semibold, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)
                    .padding(.vertical, 1)
                    .background(Capsule().fill(Color.secondary.opacity(0.14)))
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .frame(width: width, alignment: .leading)
        .background(isHeader ? context.theme.tableHeaderBackground : context.theme.elevatedSurfaceFill)
        .overlay(Rectangle().strokeBorder(context.theme.tableBorderColor, lineWidth: 0.5))
    }

    private struct ParsedRow {
        let rowId: String
        let cells: [String: ArcaMarkValue]
    }

    private static func parseDataset(
        from block: ArcaBlockNodeSnapshot
    ) -> (columns: [ArcaDatasetFieldSpec], rows: [ParsedRow]) {
        var columns: [ArcaDatasetFieldSpec] = []
        if let rawCols = block.fieldValue("columns"), case .array(let items) = rawCols {
            for item in items {
                guard case .map(let pairs) = item else { continue }
                var fieldId: String?
                var fieldType: ArcaDatasetFieldType?
                for (k, v) in pairs {
                    if k == "field_id", case .text(let s) = v { fieldId = s }
                    if k == "type", case .text(let t) = v {
                        if t == "text" { fieldType = .text }
                        else if t == "int" { fieldType = .int }
                    }
                }
                if let fieldId, let fieldType {
                    columns.append(ArcaDatasetFieldSpec(fieldId: fieldId, fieldType: fieldType))
                }
            }
        }

        var rowsMap: [String: [String: ArcaMarkValue]] = [:]
        for entry in block.mapField("cells") {
            guard let bytes = ArcaDatasetProjectionDeriver.decodeHexBytes(entry.key) else { continue }
            do {
                let decoded = try ArcaCborCodec.decodeRoot(bytes)
                if case .array(let parts) = decoded,
                   parts.count == 2,
                   case .text(let rowId) = parts[0],
                   case .text(let fieldId) = parts[1] {
                    rowsMap[rowId, default: [:]][fieldId] = entry.value
                }
            } catch {
                continue
            }
        }

        let sortedRows = rowsMap.keys.sorted().map { rowId in
            ParsedRow(rowId: rowId, cells: rowsMap[rowId] ?? [:])
        }
        return (columns, sortedRows)
    }

    private static func formatCellValue(_ value: ArcaMarkValue?) -> String {
        guard let value else { return "—" }
        switch value {
        case .text(let s): return s
        case .int(let n): return "\(n)"
        case .bool(let b): return b ? "true" : "false"
        default: return "—"
        }
    }
}

// MARK: - 5. core.table-view@1 (Derived ArcaTableProjection)

@MainActor
internal struct ArcaTableViewBlockView: View {
    let context: ArcaBlockRenderContext
    @State private var containerWidth: CGFloat = 0

    var body: some View {
        let projection = context.dataSource.tableProjection(viewId: context.blockId)
        let fieldCount = projection?.fields.count ?? 0
        let resolvedWidths = ArcaDocumentTableGridLayout.resolvedColumnWidths(
            baseWidths: Array(repeating: CGFloat(140), count: fieldCount),
            availableWidth: containerWidth > 0 ? containerWidth : nil
        )

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "tablecells.badge.ellipsis")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text("Table View")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                if let projection {
                    Text("\(projection.rows.count) \(projection.rows.count == 1 ? "row" : "rows")")
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(context.theme.codeHeaderBackground)

            Divider().opacity(0.6)

            if let projection, !projection.fields.isEmpty {
                ScrollView(.horizontal, showsIndicators: true) {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(spacing: 0) {
                            ForEach(Array(projection.fields.enumerated()), id: \.element.fieldId) { colIdx, field in
                                let colWidth = colIdx < resolvedWidths.count ? resolvedWidths[colIdx] : 140
                                HStack(spacing: 5) {
                                    Text(field.fieldId)
                                        .font(context.theme.captionFont.weight(.semibold))
                                        .lineLimit(1)
                                    Text(field.fieldType == .int ? "Int" : "Text")
                                        .font(.system(size: 9, weight: .semibold, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 4)
                                        .padding(.vertical, 1)
                                        .background(Capsule().fill(Color.secondary.opacity(0.14)))
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 7)
                                .frame(width: colWidth, alignment: .leading)
                                .background(context.theme.tableHeaderBackground)
                                .overlay(Rectangle().strokeBorder(context.theme.tableBorderColor, lineWidth: 0.5))
                            }
                        }

                        if projection.rows.isEmpty {
                            Text("Dataset has no rows yet.")
                                .font(context.theme.captionFont)
                                .foregroundStyle(.tertiary)
                                .padding(12)
                        } else {
                            ForEach(projection.rows, id: \.rowId) { row in
                                HStack(spacing: 0) {
                                    ForEach(Array(projection.fields.enumerated()), id: \.element.fieldId) { colIdx, field in
                                        let colWidth = colIdx < resolvedWidths.count ? resolvedWidths[colIdx] : 140
                                        let label = Self.formatDatasetCell(row.cellValue(forField: field.fieldId))
                                        Text(label)
                                            .font(field.fieldType == .int
                                                ? context.theme.captionFont.monospacedDigit()
                                                : context.theme.captionFont)
                                            .foregroundStyle(.primary)
                                            .lineLimit(1)
                                            .padding(.horizontal, 10)
                                            .padding(.vertical, 7)
                                            .frame(width: colWidth, alignment: field.fieldType == .int ? .trailing : .leading)
                                            .background(context.theme.elevatedSurfaceFill)
                                            .overlay(Rectangle().strokeBorder(context.theme.tableBorderColor, lineWidth: 0.5))
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle")
                        .foregroundStyle(.secondary)
                    Text("Table projection unavailable (source dataset missing or empty).")
                        .font(context.theme.captionFont)
                        .foregroundStyle(.secondary)
                }
                .padding(12)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self) { proxy in
            proxy.size.width
        } action: { newWidth in
            if abs(containerWidth - newWidth) >= 1 {
                containerWidth = newWidth
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .strokeBorder(context.theme.tableBorderColor, lineWidth: 1)
        )
    }

    private static func formatDatasetCell(_ value: ArcaDatasetCellValue?) -> String {
        guard let value else { return "—" }
        switch value {
        case .text(let s): return s
        case .int(let n): return "\(n)"
        }
    }
}

// MARK: - 6. core.chart-view@1 (Derived ArcaChartProjection Native Bar Chart)

@MainActor
internal struct ArcaChartViewBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let projection = context.dataSource.chartProjection(viewId: context.blockId)
        let labelField = context.block.stringField("label_field") ?? "label"
        let valueField = context.block.stringField("value_field") ?? "value"

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "chart.bar.fill")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Color.accentColor)
                Text("Chart View")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                Text("\(projection?.labelFieldId ?? labelField) → \(projection?.valueFieldId ?? valueField)")
                    .font(.caption2.monospaced())
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(context.theme.codeHeaderBackground)

            Divider().opacity(0.6)

            if let projection, !projection.points.isEmpty {
                let metrics = Self.barMetrics(for: projection.points)
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(Array(zip(projection.points.indices, projection.points)), id: \.1.rowId) { index, point in
                        let metric = metrics[index]
                        let barColor: Color = metric.isNegative ? .red : context.theme.chartColor(at: index)

                        HStack(spacing: 10) {
                            Text(point.label)
                                .font(context.theme.captionFont.weight(.medium))
                                .foregroundStyle(.primary)
                                .frame(width: 86, alignment: .trailing)
                                .lineLimit(1)

                            GeometryReader { trackGeo in
                                let trackWidth = max(40, trackGeo.size.width)
                                ZStack(alignment: .leading) {
                                    RoundedRectangle(cornerRadius: 4, style: .continuous)
                                        .fill(Color.secondary.opacity(0.10))
                                        .frame(width: trackWidth, height: 18)

                                    if metric.isZero {
                                        Rectangle()
                                            .fill(Color.secondary.opacity(0.55))
                                            .frame(width: 2, height: 18)
                                    } else {
                                        RoundedRectangle(cornerRadius: 4, style: .continuous)
                                            .fill(barColor.gradient)
                                            .frame(width: max(4, trackWidth * metric.fraction), height: 18)
                                    }
                                }
                            }
                            .frame(maxWidth: .infinity)
                            .frame(height: 18)

                            HStack(spacing: 4) {
                                if metric.isNegative {
                                    Text("−")
                                        .font(.caption2.monospaced().weight(.bold))
                                        .foregroundStyle(.red)
                                        .padding(.horizontal, 4)
                                        .padding(.vertical, 1)
                                        .background(Capsule().fill(Color.red.opacity(0.14)))
                                        .accessibilityHidden(true)
                                }
                                Text(point.value.formatted())
                                    .font(context.theme.captionFont.monospacedDigit())
                                    .foregroundStyle(metric.isNegative ? Color.red : Color.secondary)
                            }
                            .frame(minWidth: 56, alignment: .trailing)
                        }
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(context.theme.elevatedSurfaceFill)
            } else {
                HStack(spacing: 8) {
                    Image(systemName: "chart.bar.xaxis")
                        .foregroundStyle(.secondary)
                    Text(projection == nil
                        ? "Chart projection unavailable (missing dataset or invalid label/value field types)."
                        : "Dataset has no chartable data points yet.")
                        .font(context.theme.captionFont)
                        .foregroundStyle(.secondary)
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(context.theme.elevatedSurfaceFill)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .strokeBorder(context.theme.borderColor, lineWidth: 1)
        )
    }

    internal struct BarMetric: Equatable, Sendable {
        let fraction: CGFloat
        let isNegative: Bool
        let isZero: Bool
    }

    /// Overflow-safe bar proportions using `Int64.magnitude` (`UInt64` -> `Double`) so
    /// `Int64.min` never traps and zero/negative points remain visually distinct (`B4`).
    internal static func barMetrics(for points: [ArcaChartSeriesPoint]) -> [BarMetric] {
        let maxMagnitudeU64: UInt64 = max(1, points.map(\.value.magnitude).max() ?? 1)
        let maxMagnitude = Double(maxMagnitudeU64)
        return points.map { point in
            let isZero = point.value == 0
            let isNegative = point.value < 0
            let rawFraction = isZero ? 0.0 : Double(point.value.magnitude) / maxMagnitude
            let clamped = rawFraction.isFinite ? min(1.0, max(0.0, rawFraction)) : 0.0
            return BarMetric(
                fraction: CGFloat(clamped),
                isNegative: isNegative,
                isZero: isZero
            )
        }
    }
}

// MARK: - Registration Helper

internal extension ArcaBlockRendererRegistry {
    mutating func registerOfficialTableAndDataBlocks() {
        register(typeId: "core.table", schemaVersion: 1) { context in
            ArcaDocumentTableBlockView(context: context)
        }
        register(typeId: "core.table-column", schemaVersion: 1) { context in
            ArcaTableColumnStandaloneView(context: context)
        }
        register(typeId: "core.table-row", schemaVersion: 1) { context in
            ArcaTableRowStandaloneView(context: context)
        }
        register(typeId: "core.dataset", schemaVersion: 1) { context in
            ArcaDatasetBlockView(context: context)
        }
        register(typeId: "core.table-view", schemaVersion: 1) { context in
            ArcaTableViewBlockView(context: context)
        }
        register(typeId: "core.chart-view", schemaVersion: 1) { context in
            ArcaChartViewBlockView(context: context)
        }
    }
}
