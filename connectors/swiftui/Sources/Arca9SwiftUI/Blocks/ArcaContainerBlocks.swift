import Arca9Client
import Foundation
import SwiftUI
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

// MARK: - 1. core.blockquote@1

@MainActor
internal struct ArcaBlockquoteBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        ArcaStyledListContainer(context: context, supportsListGutter: true) {
            HStack(alignment: .top, spacing: 12) {
                RoundedRectangle(cornerRadius: 2, style: .continuous)
                    .fill(context.theme.blockquoteAccent)
                    .frame(width: 3)

                VStack(alignment: context.style.textAlign?.horizontalAlignment ?? .leading, spacing: context.theme.slotSpacing) {
                    context.renderSlot("content", spacing: context.theme.slotSpacing)
                }
                .frame(maxWidth: .infinity, alignment: context.style.textAlign?.frameAlignment ?? .leading)
                .padding(.vertical, 6)
                .padding(.trailing, 10)
            }
            .padding(.leading, 4)
            .background(
                RoundedRectangle(cornerRadius: context.theme.smallCornerRadius, style: .continuous)
                    .fill(context.theme.blockquoteBackground)
            )
            .fixedSize(horizontal: false, vertical: true)
        }
    }
}

// MARK: - 2. core.callout@1

@MainActor
internal struct ArcaCalloutBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let variant = context.block.stringField("variant")
        let bgCss = context.block.stringField("background_color")
        let rawIcon = context.block.stringField("icon")?.trimmingCharacters(in: .whitespacesAndNewlines)
        let palette = context.theme.calloutPalette(variant: variant, backgroundColorCss: bgCss)

        HStack(alignment: .top, spacing: 10) {
            calloutIconView(rawIcon: rawIcon, fallbackSystemName: palette.defaultSystemIcon, accent: palette.accent)
                .padding(.top, 1)

            VStack(alignment: .leading, spacing: context.theme.slotSpacing) {
                context.renderSlot("content", spacing: context.theme.slotSpacing)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .fill(palette.background)
        )
        .overlay(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .strokeBorder(palette.border, lineWidth: 1)
        )
    }

    internal static func isValidSystemSymbol(_ name: String) -> Bool {
        guard !name.isEmpty,
              name.unicodeScalars.allSatisfy({ $0.isASCII }),
              name.contains(".") else {
            return false
        }
        #if canImport(AppKit)
        return NSImage(systemSymbolName: name, accessibilityDescription: nil) != nil
        #elseif canImport(UIKit)
        return UIImage(systemName: name) != nil
        #else
        return false
        #endif
    }

    @ViewBuilder
    private func calloutIconView(rawIcon: String?, fallbackSystemName: String, accent: Color) -> some View {
        if let rawIcon, !rawIcon.isEmpty {
            if Self.isValidSystemSymbol(rawIcon) {
                Image(systemName: rawIcon)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(accent)
                    .frame(width: 22, alignment: .center)
            } else {
                Text(rawIcon)
                    .font(.system(size: 17))
                    .frame(width: 22, alignment: .center)
            }
        } else {
            Image(systemName: fallbackSystemName)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(accent)
                .frame(width: 22, alignment: .center)
        }
    }
}

// MARK: - 3. core.details@1 (Local-Only Ephemeral Disclosure State)

@MainActor
internal struct ArcaDetailsBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let isOpen = context.localState.isDetailsOpen(blockId: context.blockId, defaultOpen: false)
        let summaryChildren = context.slotChildren("summary")

        ArcaStyledListContainer(context: context, supportsListGutter: false) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .top, spacing: 8) {
                    Button {
                        context.localState.toggleDetailsOpen(for: context.blockId, defaultOpen: false)
                    } label: {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .rotationEffect(.degrees(isOpen ? 90 : 0))
                            .frame(width: 20, height: 20)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(isOpen ? "Collapse details" : "Expand details")

                    if summaryChildren.isEmpty {
                        Button {
                            context.localState.toggleDetailsOpen(for: context.blockId, defaultOpen: false)
                        } label: {
                            Text("Details")
                                .font(context.theme.bodyFont.weight(.medium))
                                .foregroundStyle(.primary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .buttonStyle(.plain)
                    } else {
                        context.renderSlot("summary", spacing: 4)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)

                if isOpen {
                    Divider()
                        .opacity(0.6)
                    VStack(alignment: .leading, spacing: context.theme.slotSpacing) {
                        context.renderSlot("content", spacing: context.theme.slotSpacing)
                    }
                    .padding(.leading, 30)
                    .padding(.trailing, 12)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                    .fill(context.theme.surfaceFill)
            )
            .overlay(
                RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                    .strokeBorder(context.theme.borderColor, lineWidth: 1)
            )
        }
    }
}

// MARK: - 4 & 5. core.column-group@1 + core.column@1

@MainActor
internal struct ArcaColumnGroupBlockView: View {
    let context: ArcaBlockRenderContext
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif

    var body: some View {
        let columnIds = context.slotChildren("columns")
        let weights = Self.normalizedWeights(columnIds: columnIds, dataSource: context.dataSource)

        Group {
            if columnIds.isEmpty {
                EmptyView()
            } else if shouldStackVertically {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(columnIds, id: \.self) { colId in
                        context.renderBlock(id: colId)
                    }
                }
            } else {
                ArcaProportionalColumnsLayout(weights: weights, spacing: 14) {
                    ForEach(columnIds, id: \.self) { colId in
                        context.renderBlock(id: colId)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var shouldStackVertically: Bool {
        #if os(iOS)
        return horizontalSizeClass == .compact
        #else
        return false
        #endif
    }

    internal static func normalizedWeights(
        columnIds: [ArcaId],
        dataSource: any ArcaBlockDataSource
    ) -> [CGFloat] {
        guard !columnIds.isEmpty else { return [] }
        let rawWidths: [Double?] = columnIds.map { colId in
            guard let block = dataSource.blockSnapshot(id: colId),
                  let parsed = parseDecimalPercent(block: block),
                  parsed.isFinite, parsed > 0 else {
                return nil
            }
            return parsed
        }
        let specified = rawWidths.compactMap { $0 }
        guard let maxSpecified = specified.max(), maxSpecified.isFinite, maxSpecified > 0 else {
            return Array(repeating: 1.0 / CGFloat(columnIds.count), count: columnIds.count)
        }
        let unspecifiedCount = rawWidths.count - specified.count
        let scaledSpecified: [Double?] = rawWidths.map { $0.map { $0 / maxSpecified } }
        let fallbackScaled: Double
        if unspecifiedCount > 0 {
            let scaledSum = scaledSpecified.compactMap { $0 }.reduce(0, +)
            let rawSumEstimate = scaledSum * maxSpecified
            if maxSpecified <= 100.0, rawSumEstimate.isFinite, rawSumEstimate < 100.0 {
                let remaining = max(100.0 - rawSumEstimate, Double(unspecifiedCount) * 20.0)
                fallbackScaled = (remaining / Double(unspecifiedCount)) / maxSpecified
            } else {
                fallbackScaled = max(0.2, scaledSum / Double(max(1, specified.count)))
            }
        } else {
            fallbackScaled = 0
        }
        let filled = scaledSpecified.map { $0 ?? fallbackScaled }
        let total = filled.reduce(0, +)
        guard total.isFinite, total > 0 else {
            return Array(repeating: 1.0 / CGFloat(columnIds.count), count: columnIds.count)
        }
        return filled.map { CGFloat($0 / total) }
    }

    private static func parseDecimalPercent(block: ArcaBlockNodeSnapshot) -> Double? {
        if let rawText = block.stringField("width") {
            let trimmed = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
            let numericPart = trimmed.hasSuffix("%") ? String(trimmed.dropLast()) : trimmed
            if let parsed = Double(numericPart), parsed.isFinite, parsed > 0 {
                return parsed
            }
            return nil
        }
        if let numeric = block.decimalField("width"), numeric > 0 {
            return numeric
        }
        return nil
    }
}

@MainActor
internal struct ArcaColumnBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        VStack(alignment: .leading, spacing: context.theme.slotSpacing) {
            context.renderSlot("content", spacing: context.theme.slotSpacing)
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
    }
}

/// Custom proportional horizontal column layout that computes exact natural max column height
/// cleanly inside `ScrollView` / `LazyVStack` without `GeometryReader` collapse.
internal struct ArcaProportionalColumnsLayout: Layout {
    let weights: [CGFloat]
    let spacing: CGFloat

    init(weights: [CGFloat], spacing: CGFloat = 14) {
        self.weights = weights
        self.spacing = spacing
    }

    func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        guard !subviews.isEmpty else { return .zero }
        let totalSpacing = spacing * CGFloat(max(0, subviews.count - 1))
        let minTotalWidth = totalSpacing + CGFloat(subviews.count) * 40
        let proposedWidth: CGFloat
        if let w = proposal.width, w.isFinite, w > 0 {
            proposedWidth = w
        } else {
            proposedWidth = 600
        }
        let totalWidth = max(proposedWidth, minTotalWidth)
        let usableWidth = max(0, totalWidth - totalSpacing)
        let resolvedWeights = Self.normalizedLayoutWeights(weights, count: subviews.count)

        var maxHeight: CGFloat = 0
        for (index, subview) in subviews.enumerated() {
            let w = resolvedWeights[index] * usableWidth
            let measured = subview.sizeThatFits(ProposedViewSize(width: w, height: nil))
            if measured.height.isFinite {
                maxHeight = max(maxHeight, measured.height)
            }
        }
        return CGSize(width: totalWidth, height: maxHeight)
    }

    func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        guard !subviews.isEmpty, bounds.width.isFinite else { return }
        let totalSpacing = spacing * CGFloat(max(0, subviews.count - 1))
        let usableWidth = max(0, bounds.width - totalSpacing)
        let resolvedWeights = Self.normalizedLayoutWeights(weights, count: subviews.count)
        var currentX = bounds.minX

        for (index, subview) in subviews.enumerated() {
            let colWidth = resolvedWeights[index] * usableWidth
            let measured = subview.sizeThatFits(ProposedViewSize(width: colWidth, height: nil))
            let safeHeight = measured.height.isFinite ? measured.height : 0
            subview.place(
                at: CGPoint(x: currentX, y: bounds.minY),
                proposal: ProposedViewSize(width: colWidth, height: safeHeight)
            )
            currentX += colWidth + spacing
        }
    }

    /// Normalizes arbitrary column weights safely (`M7`): rejects non-finite / non-positive
    /// entries, scales by `maxWeight` before summing to avoid overflow on huge finite values
    /// (e.g. `1e308`), and guarantees positive finite fractions summing to `1.0`.
    internal static func normalizedLayoutWeights(_ raw: [CGFloat], count: Int) -> [CGFloat] {
        guard count > 0 else { return [] }
        let valid: [Double?] = (0..<count).map { index in
            guard index < raw.count else { return nil }
            let w = Double(raw[index])
            return (w.isFinite && w > 0) ? w : nil
        }
        let present = valid.compactMap { $0 }
        guard let maxWeight = present.max(), maxWeight.isFinite, maxWeight > 0 else {
            return Array(repeating: 1.0 / CGFloat(count), count: count)
        }
        let scaledPresent = valid.map { $0.map { $0 / maxWeight } }
        let averageScaled = scaledPresent.compactMap { $0 }.reduce(0, +) / Double(max(1, present.count))
        let filled = scaledPresent.map { $0 ?? averageScaled }
        let sum = filled.reduce(0, +)
        guard sum.isFinite, sum > 0 else {
            return Array(repeating: 1.0 / CGFloat(count), count: count)
        }
        return filled.map { CGFloat($0 / sum) }
    }
}

// MARK: - Registration Helper

internal extension ArcaBlockRendererRegistry {
    mutating func registerOfficialContainerBlocks() {
        register(typeId: "core.blockquote", schemaVersion: 1) { context in
            ArcaBlockquoteBlockView(context: context)
        }
        register(typeId: "core.callout", schemaVersion: 1) { context in
            ArcaCalloutBlockView(context: context)
        }
        register(typeId: "core.details", schemaVersion: 1) { context in
            ArcaDetailsBlockView(context: context)
        }
        register(typeId: "core.column-group", schemaVersion: 1) { context in
            ArcaColumnGroupBlockView(context: context)
        }
        register(typeId: "core.column", schemaVersion: 1) { context in
            ArcaColumnBlockView(context: context)
        }
    }
}
