import Arca9Client
import Foundation
import SwiftUI
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// One ordered visual segment emitted by `ArcaRichTextSegments.segment(...)`.
public enum ArcaRichTextSegment: Equatable, Sendable {
    case text(AttributedString)
    case inlineAtom(ArcaInlineView, displayLabel: String)
}

/// Splits a rich text resource `(visibleText, marks, inlines)` on exact Unicode scalar
/// boundaries so surrogate-pair emoji never drift relative to `U+FFFC` inline void atoms
/// or mark ranges.
public enum ArcaRichTextSegments {
    public static func segment(
        visibleText: String,
        marks: [ArcaMarkRangeView],
        inlines: [ArcaInlineView],
        footnoteIndex: ArcaFootnoteIndex = ArcaFootnoteIndex(),
        baseFont: ArcaPlatformFont = ArcaRichTextAttributes.defaultFont
    ) -> [ArcaRichTextSegment] {
        guard !visibleText.isEmpty else { return [] }

        let scalars = Array(visibleText.unicodeScalars)
        let totalScalars = scalars.count

        // Collect valid inline atoms anchored on U+FFFC, ordered by scalar index.
        var validInlinesByIndex: [Int: ArcaInlineView] = [:]
        validInlinesByIndex.reserveCapacity(inlines.count)
        for inline in inlines {
            guard let idx = Int(exactly: inline.index),
                  idx >= 0,
                  idx < totalScalars,
                  scalars[idx].value == 0xFFFC else {
                continue
            }
            validInlinesByIndex[idx] = inline
        }
        let sortedInlineIndices = validInlinesByIndex.keys.sorted()

        if sortedInlineIndices.isEmpty {
            let attributed = ArcaRichTextAttributes.attributedString(
                visibleText: visibleText,
                marks: marks,
                inlines: [],
                baseFont: baseFont
            )
            return [.text(attributed)]
        }

        var segments: [ArcaRichTextSegment] = []
        segments.reserveCapacity(sortedInlineIndices.count * 2 + 1)

        var cursor = 0
        for inlineIdx in sortedInlineIndices {
            if inlineIdx > cursor {
                let slice = String(String.UnicodeScalarView(scalars[cursor..<inlineIdx]))
                let rebasedMarks = rebaseMarks(marks, sliceStart: cursor, sliceEnd: inlineIdx)
                let attributed = ArcaRichTextAttributes.attributedString(
                    visibleText: slice,
                    marks: rebasedMarks,
                    inlines: [],
                    baseFont: baseFont
                )
                segments.append(.text(attributed))
            }

            if let inline = validInlinesByIndex[inlineIdx] {
                let label = resolvedDisplayLabel(for: inline, footnoteIndex: footnoteIndex)
                segments.append(.inlineAtom(inline, displayLabel: label))
            }
            cursor = inlineIdx + 1
        }

        if cursor < totalScalars {
            let slice = String(String.UnicodeScalarView(scalars[cursor..<totalScalars]))
            let rebasedMarks = rebaseMarks(marks, sliceStart: cursor, sliceEnd: totalScalars)
            let attributed = ArcaRichTextAttributes.attributedString(
                visibleText: slice,
                marks: rebasedMarks,
                inlines: [],
                baseFont: baseFont
            )
            segments.append(.text(attributed))
        }

        return segments
    }

    private static func rebaseMarks(
        _ marks: [ArcaMarkRangeView],
        sliceStart: Int,
        sliceEnd: Int
    ) -> [ArcaMarkRangeView] {
        guard !marks.isEmpty, sliceEnd > sliceStart else { return [] }
        let startU64 = UInt64(sliceStart)
        let endU64 = UInt64(sliceEnd)
        var rebased: [ArcaMarkRangeView] = []
        rebased.reserveCapacity(marks.count)
        for mark in marks {
            let overlapStart = max(mark.range.start, startU64)
            let overlapEnd = min(mark.range.end, endU64)
            guard overlapEnd > overlapStart else { continue }
            rebased.append(
                ArcaMarkRangeView(
                    key: mark.key,
                    range: ArcaScalarRange(
                        start: overlapStart - startU64,
                        end: overlapEnd - startU64
                    ),
                    value: mark.value
                )
            )
        }
        return rebased
    }

    private static func resolvedDisplayLabel(
        for inline: ArcaInlineView,
        footnoteIndex: ArcaFootnoteIndex
    ) -> String {
        guard let kind = ArcaInlineKind(rawValue: inline.kind) else {
            return inline.kind
        }
        if kind == .footnoteReference,
           let identifier = extractMapText(inline.value, key: "identifier"),
           let ordinal = footnoteIndex.ordinal(for: identifier) {
            return "[\(ordinal)]"
        }
        return ArcaRichTextAttributes.displayLabel(for: kind, value: inline.value)
    }

    internal static func extractMapText(_ value: ArcaMarkValue, key: String) -> String? {
        guard case .map(let pairs) = value else { return nil }
        for (k, v) in pairs where k == key {
            if case .text(let s) = v {
                return s
            }
        }
        return nil
    }
}

/// Renders rich text carrying all 14 catalog marks and all 4 interactive `U+FFFC` inline
/// void atom pills (`core.mention`, `core.date`, `core.inline-equation`, `core.footnote-reference`).
@MainActor
public struct ArcaRichTextView: View {
    public let visibleText: String
    public let marks: [ArcaMarkRangeView]
    public let inlines: [ArcaInlineView]
    public let footnoteIndex: ArcaFootnoteIndex
    public let baseFont: ArcaPlatformFont
    public let textAlignment: TextAlignment
    public let lineSpacing: CGFloat
    public let placeholder: String?
    public let actions: ArcaBlockActions

    public init(
        visibleText: String,
        marks: [ArcaMarkRangeView] = [],
        inlines: [ArcaInlineView] = [],
        footnoteIndex: ArcaFootnoteIndex = ArcaFootnoteIndex(),
        baseFont: ArcaPlatformFont = ArcaRichTextAttributes.defaultFont,
        textAlignment: TextAlignment = .leading,
        lineSpacing: CGFloat = 2,
        placeholder: String? = nil,
        actions: ArcaBlockActions = .none
    ) {
        self.visibleText = visibleText
        self.marks = marks
        self.inlines = inlines
        self.footnoteIndex = footnoteIndex
        self.baseFont = baseFont
        self.textAlignment = textAlignment
        self.lineSpacing = lineSpacing
        self.placeholder = placeholder
        self.actions = actions
    }

    public var body: some View {
        let segments = ArcaRichTextSegments.segment(
            visibleText: visibleText,
            marks: marks,
            inlines: inlines,
            footnoteIndex: footnoteIndex,
            baseFont: baseFont
        )

        Group {
            if segments.isEmpty {
                if let placeholder, !placeholder.isEmpty {
                    Text(placeholder)
                        .font(swiftUIBaseFont)
                        .foregroundStyle(.tertiary)
                } else {
                    Text(" ")
                        .font(swiftUIBaseFont)
                        .opacity(0)
                        .accessibilityHidden(true)
                }
            } else if segments.count == 1, case .text(let attr) = segments[0] {
                Text(attr)
                    .font(swiftUIBaseFont)
                    .multilineTextAlignment(textAlignment)
                    .lineSpacing(lineSpacing)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                ArcaInlineFlowLayout(horizontalSpacing: 4, verticalSpacing: max(2, lineSpacing)) {
                    ForEach(Array(segments.enumerated()), id: \.offset) { _, segment in
                        switch segment {
                        case .text(let attr):
                            Text(attr)
                                .font(swiftUIBaseFont)
                                .multilineTextAlignment(textAlignment)
                                .lineSpacing(lineSpacing)
                                .fixedSize(horizontal: false, vertical: true)
                        case .inlineAtom(let atom, let label):
                            inlinePill(for: atom, label: label)
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: frameAlignment)
        .environment(
            \.openURL,
            OpenURLAction { activateLink($0) }
        )
    }

    func activateLink(
        _ url: URL,
        systemAction: (URL) -> OpenURLAction.Result = { .systemAction($0) }
    ) -> OpenURLAction.Result {
        guard let safeURL = ArcaRichPasteParser.validatedSafeLinkURL(from: url.absoluteString) else {
            return .discarded
        }
        if let onActivateLink = actions.onActivateLink {
            onActivateLink(safeURL)
            return .handled
        }
        return systemAction(safeURL)
    }

    private var swiftUIBaseFont: Font {
        Font(baseFont)
    }

    private var frameAlignment: Alignment {
        switch textAlignment {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    @ViewBuilder
    private func inlinePill(for atom: ArcaInlineView, label: String) -> some View {
        let kind = ArcaInlineKind(rawValue: atom.kind)
        switch kind {
        case .mention:
            let ref = ArcaRichTextSegments.extractMapText(atom.value, key: "ref") ?? label
            let rawLabel = ArcaRichTextSegments.extractMapText(atom.value, key: "label")
            Button {
                actions.onActivateMention?(ref, rawLabel)
            } label: {
                Text(label)
                    .font(.system(size: max(11, baseFont.pointSize * 0.88), weight: .medium))
                    .foregroundStyle(.blue)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(
                        RoundedRectangle(cornerRadius: 5, style: .continuous)
                            .fill(Color.blue.opacity(0.14))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 5, style: .continuous)
                            .strokeBorder(Color.blue.opacity(0.35), lineWidth: 0.75)
                    )
            }
            .buttonStyle(.plain)

        case .date:
            Text(label)
                .font(.system(size: max(11, baseFont.pointSize * 0.86), weight: .medium))
                .foregroundStyle(.teal)
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(Color.teal.opacity(0.14))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .strokeBorder(Color.teal.opacity(0.35), lineWidth: 0.75)
                )

        case .inlineEquation:
            Text(label)
                .font(.system(size: max(11, baseFont.pointSize * 0.88), weight: .medium, design: .monospaced))
                .foregroundStyle(.purple)
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .fill(Color.purple.opacity(0.13))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 5, style: .continuous)
                        .strokeBorder(Color.purple.opacity(0.35), lineWidth: 0.75)
                )

        case .footnoteReference:
            let identifier = ArcaRichTextSegments.extractMapText(atom.value, key: "identifier") ?? label
            Button {
                actions.onActivateFootnote?(identifier)
            } label: {
                Text(label)
                    .font(.system(size: max(10, baseFont.pointSize * 0.76), weight: .semibold))
                    .foregroundStyle(.orange)
                    .baselineOffset(baseFont.pointSize * 0.25)
                    .padding(.horizontal, 4)
                    .padding(.vertical, 1)
                    .background(
                        RoundedRectangle(cornerRadius: 4, style: .continuous)
                            .fill(Color.orange.opacity(0.14))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 4, style: .continuous)
                            .strokeBorder(Color.orange.opacity(0.38), lineWidth: 0.75)
                    )
            }
            .buttonStyle(.plain)

        case .none:
            Text(label)
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
                .padding(.horizontal, 5)
                .padding(.vertical, 2)
                .background(RoundedRectangle(cornerRadius: 4).fill(Color.secondary.opacity(0.14)))
        }
    }
}

/// Renders either an inline-embedded `ArcaNativeTextEditor` (when `context.isEditable` and backed
/// by local-first `ArcaObservableDocument`) or `ArcaRichTextView` (in read-only / thin-client mode),
/// preserving per-text `@Observable` isolation and clean intrinsic row sizing.
@MainActor
public struct ArcaEditableOrStaticTextView: View {
    @Environment(\.arcaPresenceSession) private var presence
    public let textId: ArcaId?
    public let context: ArcaBlockRenderContext
    public let font: ArcaPlatformFont
    public let placeholder: String?
    public let minHeight: CGFloat
    public let textAlignment: TextAlignment
    public let lineSpacing: CGFloat

    public init(
        textId: ArcaId?,
        context: ArcaBlockRenderContext,
        font: ArcaPlatformFont = ArcaRichTextAttributes.defaultFont,
        placeholder: String? = nil,
        minHeight: CGFloat = 26,
        textAlignment: TextAlignment = .leading,
        lineSpacing: CGFloat = 2
    ) {
        self.textId = textId
        self.context = context
        self.font = font
        self.placeholder = placeholder
        self.minHeight = minHeight
        self.textAlignment = textAlignment
        self.lineSpacing = lineSpacing
    }

    public var body: some View {
        let effectivePlaceholder = context.canEditInline ? placeholder : nil
        if let textId {
            if let presence, let store = context.dataSource as? ArcaThinDocumentStore,
               presence.documentId == store.documentId, presence.scopeId == store.scopeId,
               let snapshot = store.textSnapshot(id: textId) {
                ArcaPresenceReader(
                    snapshot: snapshot, session: presence, font: font,
                    alignment: textAlignment, spacing: lineSpacing,
                    footnotes: context.derivedStore.footnoteIndex, actions: context.actions
                )
            } else if let document = context.dataSource.observableDocument,
               let projection = document.untrackedTextProjection(id: textId) {
                ArcaObservedBlockTextField(
                    document: document,
                    textProjection: projection,
                    context: context,
                    font: font,
                    placeholder: effectivePlaceholder,
                    minHeight: minHeight,
                    textAlignment: textAlignment,
                    lineSpacing: lineSpacing
                )
            } else if let snapshot = context.dataSource.textSnapshot(id: textId) {
                let hasFootnoteRef = snapshot.inlines.contains {
                    $0.kind == ArcaInlineKind.footnoteReference.rawValue
                }
                ArcaRichTextView(
                    visibleText: snapshot.visibleText,
                    marks: snapshot.marks,
                    inlines: snapshot.inlines,
                    footnoteIndex: hasFootnoteRef ? context.derivedStore.footnoteIndex : ArcaFootnoteIndex(),
                    baseFont: font,
                    textAlignment: textAlignment,
                    lineSpacing: lineSpacing,
                    placeholder: effectivePlaceholder,
                    actions: context.actions
                )
            } else if let effectivePlaceholder, !effectivePlaceholder.isEmpty {
                Text(effectivePlaceholder)
                    .font(Font(font))
                    .foregroundStyle(.tertiary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        } else if let effectivePlaceholder, !effectivePlaceholder.isEmpty {
            Text(effectivePlaceholder)
                .font(Font(font))
                .foregroundStyle(.tertiary)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Per-text `@Observable`-isolated subview so edits to another block's `ArcaTextProjection`
/// never invalidate this text field.
///
/// In editable mode, delegates sizing and empty-state detection directly to `ArcaNativeTextEditor`
/// (`NSLayoutManager` / `UITextView.sizeThatFits`) without reading `textProjection.visibleText`
/// on every keystroke (`M5`).
@MainActor
private struct ArcaObservedBlockTextField: View {
    @Environment(\.arcaPresenceSession) private var presence
    let document: ArcaObservableDocument
    let textProjection: ArcaTextProjection
    let context: ArcaBlockRenderContext
    let font: ArcaPlatformFont
    let placeholder: String?
    let minHeight: CGFloat
    let textAlignment: TextAlignment
    let lineSpacing: CGFloat

    @State private var measuredHeight: CGFloat? = nil
    @State private var isTextEmpty: Bool? = nil

    private var frameAlignment: Alignment {
        switch textAlignment {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    var body: some View {
        if context.isEditable {
            let showPlaceholder = isTextEmpty ?? (textProjection.textBuffer.totalUtf16Count == 0)
            let resolvedMinHeight = max(minHeight, measuredHeight ?? minHeight)
            let hasFootnoteRef = textProjection.inlines.contains {
                $0.kind == ArcaInlineKind.footnoteReference.rawValue
            }
            let activeFootnoteIndex = hasFootnoteRef ? context.derivedStore.footnoteIndex : ArcaFootnoteIndex()
            ZStack(alignment: .topLeading) {
                ArcaNativeTextEditor(
                    document: document,
                    textId: textProjection.id,
                    blockId: context.blockId,
                    font: font,
                    isEditable: true,
                    isEmbeddedInBlock: true,
                    minHeight: minHeight,
                    textAlignment: textAlignment,
                    footnoteIndex: activeFootnoteIndex,
                    editorController: context.editorController,
                    blockActions: context.actions,
                    blockDataSource: context.dataSource,
                    onFocusChange: { isFocused in
                        if isFocused {
                            context.focusedTextId.wrappedValue = textProjection.id
                        } else if context.focusedTextId.wrappedValue == textProjection.id {
                            context.focusedTextId.wrappedValue = nil
                        }
                    },
                    onContentMetricsChange: { height, isEmpty in
                        if let current = measuredHeight {
                            if abs(current - height) >= 0.5 {
                                measuredHeight = height
                            }
                        } else {
                            measuredHeight = height
                        }
                        if isTextEmpty != isEmpty {
                            isTextEmpty = isEmpty
                        }
                    }
                )
                .frame(minHeight: resolvedMinHeight)

                if showPlaceholder, let placeholder, !placeholder.isEmpty {
                    Text(placeholder)
                        .font(Font(font))
                        .foregroundStyle(.tertiary)
                        .multilineTextAlignment(textAlignment)
                        .padding(.vertical, 1)
                        .frame(maxWidth: .infinity, alignment: frameAlignment)
                        .allowsHitTesting(false)
                }
            }
            .frame(maxWidth: .infinity, alignment: frameAlignment)
        } else if let presence, presence.documentId == document.documentId, presence.scopeId == document.scopeId {
            ArcaPresenceReader(
                snapshot: ArcaTextNodeSnapshot(projection: textProjection), session: presence, font: font,
                alignment: textAlignment, spacing: lineSpacing,
                footnotes: context.derivedStore.footnoteIndex, actions: context.actions
            )
        } else {
            let visible = textProjection.visibleText
            let inlines = textProjection.inlines
            let hasFootnoteRef = inlines.contains {
                $0.kind == ArcaInlineKind.footnoteReference.rawValue
            }
            ArcaRichTextView(
                visibleText: visible,
                marks: textProjection.marks,
                inlines: inlines,
                footnoteIndex: hasFootnoteRef ? context.derivedStore.footnoteIndex : ArcaFootnoteIndex(),
                baseFont: font,
                textAlignment: textAlignment,
                lineSpacing: lineSpacing,
                placeholder: placeholder,
                actions: context.actions
            )
        }
    }
}

/// Lightweight wrapping flow layout for mixing attributed text segments and interactive inline atom pills.
internal struct ArcaInlineFlowLayout: Layout {
    let horizontalSpacing: CGFloat
    let verticalSpacing: CGFloat

    init(horizontalSpacing: CGFloat = 4, verticalSpacing: CGFloat = 4) {
        self.horizontalSpacing = horizontalSpacing
        self.verticalSpacing = verticalSpacing
    }

    func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        let rows = computeRows(maxWidth: proposal.width, subviews: subviews)
        var totalHeight: CGFloat = 0
        var maxRowWidth: CGFloat = 0
        for (index, row) in rows.enumerated() {
            if index > 0 { totalHeight += verticalSpacing }
            totalHeight += row.height
            maxRowWidth = max(maxRowWidth, row.width)
        }
        let resolvedWidth: CGFloat
        if let proposedWidth = proposal.width, proposedWidth.isFinite {
            resolvedWidth = max(0, proposedWidth)
        } else {
            resolvedWidth = maxRowWidth
        }
        return CGSize(width: resolvedWidth, height: totalHeight)
    }

    func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        let rows = computeRows(maxWidth: bounds.width, subviews: subviews)
        var currentY = bounds.minY
        for (rowIndex, row) in rows.enumerated() {
            if rowIndex > 0 { currentY += verticalSpacing }
            var currentX = bounds.minX
            for item in row.items {
                let yOffset = (row.height - item.size.height) * 0.5
                subviews[item.index].place(
                    at: CGPoint(x: currentX, y: currentY + yOffset),
                    proposal: ProposedViewSize(item.size)
                )
                currentX += item.size.width + horizontalSpacing
            }
            currentY += row.height
        }
    }

    private struct RowItem {
        let index: Int
        let size: CGSize
    }

    private struct Row {
        var items: [RowItem] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func computeRows(maxWidth: CGFloat?, subviews: Subviews) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        let finiteLimit: CGFloat?
        if let maxWidth, maxWidth.isFinite {
            finiteLimit = max(0, maxWidth)
        } else {
            finiteLimit = nil
        }

        for index in subviews.indices {
            let natural = subviews[index].sizeThatFits(
                ProposedViewSize(width: finiteLimit, height: nil)
            )
            let safeNaturalW = natural.width.isFinite ? max(0, natural.width) : 0
            let safeNaturalH = natural.height.isFinite ? max(0, natural.height) : 0
            let itemWidth = finiteLimit.map { min(safeNaturalW, $0) } ?? safeNaturalW
            let itemSize = CGSize(width: itemWidth, height: safeNaturalH)
            let proposedWidth = current.items.isEmpty
                ? itemSize.width
                : current.width + horizontalSpacing + itemSize.width

            let exceedsLimit: Bool
            if let limit = finiteLimit {
                exceedsLimit = !current.items.isEmpty && (limit == 0 || proposedWidth > limit)
            } else {
                exceedsLimit = false
            }

            if exceedsLimit {
                rows.append(current)
                current = Row(items: [RowItem(index: index, size: itemSize)], width: itemSize.width, height: itemSize.height)
            } else {
                current.items.append(RowItem(index: index, size: itemSize))
                current.width = proposedWidth
                current.height = max(current.height, itemSize.height)
            }
        }
        if !current.items.isEmpty {
            rows.append(current)
        }
        return rows
    }
}
