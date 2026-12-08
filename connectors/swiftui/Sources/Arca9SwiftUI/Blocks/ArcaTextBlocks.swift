import Arca9Client
import Foundation
import os
import SwiftUI
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// Shared interactive actions invoked by built-in block renderers.
public enum ArcaBlockInteractiveActions {
    private static let logger = Logger(subsystem: "dev.arca9.swiftui", category: "block-actions")

    /// Toggles the durable `checked` boolean field on a task-list block (`ADR-0023` L2).
    /// When `isEditable` is `false`, returns immediately without emitting CRDT mutations (`M6`).
    @MainActor
    public static func toggleTaskCheckbox(
        componentId: ArcaId,
        currentChecked: Bool,
        isEditable: Bool = true,
        in dataSource: any ArcaBlockDataSource
    ) async throws {
        guard isEditable else { return }
        try await dataSource.setBlockField(
            componentId: componentId,
            field: "checked",
            key: nil,
            value: .bool(!currentChecked)
        )
    }

    @MainActor
    internal static func triggerTaskCheckboxToggle(
        componentId: ArcaId,
        currentChecked: Bool,
        isEditable: Bool,
        in dataSource: any ArcaBlockDataSource
    ) {
        guard isEditable else { return }
        Task { @MainActor in
            do {
                try await toggleTaskCheckbox(
                    componentId: componentId,
                    currentChecked: currentChecked,
                    isEditable: isEditable,
                    in: dataSource
                )
            } catch {
                logger.error("Failed to toggle task checkbox for \(componentId.hex, privacy: .public): \(String(describing: error), privacy: .public)")
            }
        }
    }

    @MainActor
    internal static func copyToClipboard(_ text: String) {
        #if canImport(AppKit)
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
        #elseif canImport(UIKit)
        UIPasteboard.general.string = text
        #endif
    }
}

// MARK: - Shared Block Style & Flat-List Gutter Container

@MainActor
internal struct ArcaStyledListContainer<Content: View>: View {
    let context: ArcaBlockRenderContext
    let supportsListGutter: Bool
    @ViewBuilder let content: () -> Content

    init(
        context: ArcaBlockRenderContext,
        supportsListGutter: Bool = true,
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.context = context
        self.supportsListGutter = supportsListGutter
        self.content = content
    }

    var body: some View {
        let style = context.style
        let leadingIndent = CGFloat(style.indent) * context.theme.indentStep
            + CGFloat(max(0, style.textIndent)) * 12
        let listEntry = supportsListGutter ? context.listOrdinal : nil

        // Align by `.top` instead of `.firstTextBaseline` so AppKit/UIKit representables
        // (`ArcaNativeTextEditor`) never shift downward onto a second visual line (`D5`).
        HStack(alignment: .top, spacing: 8) {
            if let entry = listEntry {
                listGutter(for: entry)
            }
            content()
                .frame(maxWidth: .infinity, alignment: style.textAlign?.frameAlignment ?? .leading)
        }
        .padding(.leading, leadingIndent)
    }

    @ViewBuilder
    private func listGutter(for entry: ArcaListOrdinalEntry) -> some View {
        let firstLineHeight = max(20, ceil(context.theme.bodyFontSize * 1.42))
        switch entry.kind {
        case .task:
            let isChecked = entry.checked ?? false
            let icon = Image(systemName: isChecked ? "checkmark.square.fill" : "square")
                .font(.system(size: max(15, context.theme.bodyFontSize + 1), weight: .medium))
                .foregroundStyle(isChecked ? Color.accentColor : Color.secondary)
            if context.isEditable {
                Button {
                    ArcaBlockInteractiveActions.triggerTaskCheckboxToggle(
                        componentId: context.blockId,
                        currentChecked: isChecked,
                        isEditable: context.isEditable,
                        in: context.dataSource
                    )
                } label: {
                    icon
                }
                .buttonStyle(.plain)
                .frame(width: context.theme.listGutterWidth, height: firstLineHeight, alignment: .trailing)
                .accessibilityLabel(isChecked ? "Completed task" : "Incomplete task")
            } else {
                icon
                    .frame(width: context.theme.listGutterWidth, height: firstLineHeight, alignment: .trailing)
                    .accessibilityLabel(isChecked ? "Completed task (read-only)" : "Incomplete task (read-only)")
            }

        case .bulleted, .numbered:
            Text(entry.marker)
                .font(entry.kind == .numbered
                    ? context.theme.bodyFont.monospacedDigit()
                    : context.theme.bodyFont)
                .foregroundStyle(.secondary)
                .frame(minWidth: context.theme.listGutterWidth, minHeight: firstLineHeight, alignment: .trailing)
        }
    }
}

internal extension ArcaBlockStyle {
    func resolvedLineSpacing(forFontSize fontSize: CGFloat) -> CGFloat {
        guard let lineHeight, lineHeight > 1.0 else { return 2 }
        return max(0, CGFloat(lineHeight - 1.0) * fontSize * 0.55)
    }
}

// MARK: - 1. core.paragraph@1

@MainActor
internal struct ArcaParagraphBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let style = context.style
        let font = context.theme.bodyPlatformFont
        let isCompletedTask = context.listOrdinal?.kind == .task && context.listOrdinal?.checked == true

        ArcaStyledListContainer(context: context, supportsListGutter: true) {
            ArcaEditableOrStaticTextView(
                textId: context.block.ownedTextId("text"),
                context: context,
                font: font,
                placeholder: context.canEditInline ? "Type text…" : nil,
                minHeight: 20,
                textAlignment: style.textAlign?.swiftUITextAlignment ?? .leading,
                lineSpacing: style.resolvedLineSpacing(forFontSize: font.pointSize)
            )
            .opacity(isCompletedTask ? 0.65 : 1.0)
        }
    }
}

// MARK: - 2. core.heading@1

@MainActor
internal struct ArcaHeadingBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let level = min(max(Int(context.block.intField("level") ?? 1), 1), 6)
        let style = context.style
        let font = context.theme.headingPlatformFont(level: level)
        let topPadding: CGFloat = level <= 2 ? 8 : 4

        ArcaStyledListContainer(context: context, supportsListGutter: true) {
            ArcaEditableOrStaticTextView(
                textId: context.block.ownedTextId("text"),
                context: context,
                font: font,
                placeholder: context.canEditInline ? "Heading \(level)" : nil,
                minHeight: ceil(font.pointSize * 1.4),
                textAlignment: style.textAlign?.swiftUITextAlignment ?? .leading,
                lineSpacing: style.resolvedLineSpacing(forFontSize: font.pointSize)
            )
            .accessibilityAddTraits(.isHeader)
        }
        .padding(.top, topPadding)
    }
}

// MARK: - 3. core.code-block@1

@MainActor
internal struct ArcaCodeBlockView: View {
    let context: ArcaBlockRenderContext
    @State private var copiedRecently: Bool = false
    @State private var copyResetTask: Task<Void, Never>?

    var body: some View {
        let language = context.block.stringField("language")?.trimmingCharacters(in: .whitespacesAndNewlines)
        let badgeLabel = (language?.isEmpty == false ? language : nil) ?? "plain text"
        let codeTextId = context.block.ownedTextId("code")
        let codeFont = context.theme.codePlatformFont

        ArcaStyledListContainer(context: context, supportsListGutter: false) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 8) {
                    Text(badgeLabel)
                        .font(.caption.monospaced().weight(.medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(
                            Capsule(style: .continuous)
                                .fill(Color.secondary.opacity(0.12))
                        )
                    Spacer()
                    Button {
                        let rawCode = codeTextId.flatMap { context.dataSource.textSnapshot(id: $0)?.visibleText } ?? ""
                        ArcaBlockInteractiveActions.copyToClipboard(rawCode)
                        copiedRecently = true
                        copyResetTask?.cancel()
                        copyResetTask = Task { @MainActor in
                            do {
                                try await Task.sleep(nanoseconds: 1_500_000_000)
                            } catch {
                                return
                            }
                            guard !Task.isCancelled else { return }
                            copiedRecently = false
                        }
                    } label: {
                        Label(copiedRecently ? "Copied" : "Copy", systemImage: copiedRecently ? "checkmark" : "doc.on.doc")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(context.theme.codeHeaderBackground)

                Divider()
                    .opacity(0.6)

                ArcaEditableOrStaticTextView(
                    textId: codeTextId,
                    context: context,
                    font: codeFont,
                    placeholder: context.canEditInline ? "// Code…" : nil,
                    minHeight: 32,
                    textAlignment: .leading,
                    lineSpacing: 3
                )
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                    .fill(context.theme.codeBackground)
            )
            .overlay(
                RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                    .strokeBorder(context.theme.borderColor, lineWidth: 1)
            )
            .clipShape(RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous))
        }
        .onDisappear {
            copyResetTask?.cancel()
            copyResetTask = nil
        }
    }
}

// MARK: - 4. core.equation@1

@MainActor
internal struct ArcaEquationBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let texId = context.block.ownedTextId("tex")
        let mathFont = context.theme.codePlatformFont

        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("TeX")
                    .font(.caption2.monospaced().weight(.semibold))
                    .foregroundStyle(.purple)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(
                        Capsule(style: .continuous)
                            .fill(Color.purple.opacity(0.14))
                    )
                Spacer()
            }

            ArcaEditableOrStaticTextView(
                textId: texId,
                context: context,
                font: mathFont,
                placeholder: context.canEditInline ? "E = mc^2" : nil,
                minHeight: 32,
                textAlignment: .center,
                lineSpacing: 3
            )
            .frame(maxWidth: .infinity, alignment: .center)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .center)
        .background(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .fill(context.theme.equationBackground)
        )
        .overlay(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .strokeBorder(Color.purple.opacity(0.24), lineWidth: 1)
        )
    }
}

// MARK: - 5. core.horizontal-rule@1

@MainActor
internal struct ArcaHorizontalRuleBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        Divider()
            .overlay(context.theme.borderColor)
            .padding(.vertical, 10)
    }
}

// MARK: - 6. core.toc@1

@MainActor
internal struct ArcaTocBlockView: View {
    let context: ArcaBlockRenderContext

    /// Resolves the optional `color` CSS field on `core.toc@1` (`ADR-0023` Amd. 2, Item 17)
    /// into an adaptive foreground `Color`, returning `nil` when absent or invalid.
    internal static func resolvedAccentColor(for block: ArcaBlockNodeSnapshot) -> Color? {
        guard let rawColor = block.stringField("color") else { return nil }
        return ArcaRichTextAttributes.adaptiveForegroundColor(css: rawColor)
    }

    var body: some View {
        let entries = context.derivedStore.tocEntries
        let tocColor = Self.resolvedAccentColor(for: context.block)

        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "list.bullet.indent")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(tocColor ?? Color.secondary)
                Text("Table of Contents")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(tocColor ?? Color.secondary)
                    .textCase(.uppercase)
            }

            if entries.isEmpty {
                Text("Add headings to populate the outline.")
                    .font(context.theme.captionFont)
                    .foregroundStyle(.tertiary)
                    .padding(.vertical, 4)
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(entries) { entry in
                        Button {
                            context.actions.onSelectHeading?(entry.componentId)
                        } label: {
                            HStack(spacing: 6) {
                                Text("H\(entry.level)")
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.tertiary)
                                    .frame(width: 20, alignment: .leading)
                                Text(entry.title.isEmpty ? "Untitled Heading" : entry.title)
                                    .font(.system(
                                        size: max(12, context.theme.bodyFontSize - CGFloat(min(entry.level - 1, 3)) * 0.5),
                                        weight: entry.level == 1 ? .semibold : .regular
                                    ))
                                    .foregroundStyle(tocColor ?? Color.primary)
                                    .lineLimit(2)
                                    .multilineTextAlignment(.leading)
                                Spacer(minLength: 0)
                            }
                            .padding(.leading, CGFloat(max(0, entry.level - 1)) * 14)
                            .padding(.vertical, 2)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
        .padding(12)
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

// MARK: - 7. core.footnote-definition@1

@MainActor
internal struct ArcaFootnoteDefinitionBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let identifier = context.block.stringField("identifier") ?? ""
        let ordinal = context.derivedStore.footnoteIndex.ordinal(for: identifier)
        let badgeText = ordinal.map { "[\($0)]" } ?? "[\(identifier.isEmpty ? "fn" : identifier)]"

        HStack(alignment: .top, spacing: 10) {
            VStack(alignment: .trailing, spacing: 2) {
                Text(badgeText)
                    .font(.caption.monospaced().weight(.semibold))
                    .foregroundStyle(.orange)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(
                        RoundedRectangle(cornerRadius: 4, style: .continuous)
                            .fill(Color.orange.opacity(0.14))
                    )
                if !identifier.isEmpty && ordinal != nil {
                    Text(identifier)
                        .font(.caption2.monospaced())
                        .foregroundStyle(.tertiary)
                }
            }
            .frame(minWidth: 36, alignment: .trailing)

            VStack(alignment: .leading, spacing: context.theme.slotSpacing) {
                context.renderSlot("content", spacing: context.theme.slotSpacing)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 4)
        .padding(.horizontal, 8)
        .background(
            RoundedRectangle(cornerRadius: context.theme.smallCornerRadius, style: .continuous)
                .fill(Color.secondary.opacity(0.05))
        )
    }
}

// MARK: - Registration Helper

internal extension ArcaBlockRendererRegistry {
    mutating func registerOfficialTextBlocks() {
        register(typeId: "core.paragraph", schemaVersion: 1) { context in
            ArcaParagraphBlockView(context: context)
        }
        register(typeId: "core.heading", schemaVersion: 1) { context in
            ArcaHeadingBlockView(context: context)
        }
        register(typeId: "core.code-block", schemaVersion: 1) { context in
            ArcaCodeBlockView(context: context)
        }
        register(typeId: "core.equation", schemaVersion: 1) { context in
            ArcaEquationBlockView(context: context)
        }
        register(typeId: "core.horizontal-rule", schemaVersion: 1) { context in
            ArcaHorizontalRuleBlockView(context: context)
        }
        register(typeId: "core.toc", schemaVersion: 1) { context in
            ArcaTocBlockView(context: context)
        }
        register(typeId: "core.footnote-definition", schemaVersion: 1) { context in
            ArcaFootnoteDefinitionBlockView(context: context)
        }
    }
}
