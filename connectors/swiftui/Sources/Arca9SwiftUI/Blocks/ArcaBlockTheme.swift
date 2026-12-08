import Foundation
import SwiftUI
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// Resolved visual styling for a `core.callout@1` block.
public struct ArcaCalloutPalette: Sendable {
    public let background: Color
    public let border: Color
    public let accent: Color
    public let defaultSystemIcon: String

    public init(
        background: Color,
        border: Color,
        accent: Color,
        defaultSystemIcon: String
    ) {
        self.background = background
        self.border = border
        self.accent = accent
        self.defaultSystemIcon = defaultSystemIcon
    }
}

/// Apple-native typography, spacing, surface, and palette configuration for `ArcaDocumentView`
/// and all 24 official catalog block renderers on macOS 26 and iOS 26.
public struct ArcaBlockTheme: Sendable {
    public let bodyFontSize: CGFloat
    public let codeFontSize: CGFloat
    public let captionFontSize: CGFloat
    public let headingFontSizes: [Int: CGFloat]

    public let blockSpacing: CGFloat
    public let slotSpacing: CGFloat
    public let indentStep: CGFloat
    public let listGutterWidth: CGFloat
    public let cornerRadius: CGFloat
    public let smallCornerRadius: CGFloat
    public let documentPadding: EdgeInsets

    public let surfaceFill: Color
    public let elevatedSurfaceFill: Color
    public let codeBackground: Color
    public let codeHeaderBackground: Color
    public let equationBackground: Color
    public let borderColor: Color
    public let blockquoteAccent: Color
    public let blockquoteBackground: Color
    public let tableHeaderBackground: Color
    public let tableBorderColor: Color
    public let chartPalette: [Color]

    public static let `default` = ArcaBlockTheme()

    public init(
        bodyFontSize: CGFloat? = nil,
        codeFontSize: CGFloat = 13,
        captionFontSize: CGFloat = 12,
        headingFontSizes: [Int: CGFloat] = [
            1: 28,
            2: 23,
            3: 19,
            4: 17,
            5: 15,
            6: 14,
        ],
        blockSpacing: CGFloat = 10,
        slotSpacing: CGFloat = 6,
        indentStep: CGFloat = 24,
        listGutterWidth: CGFloat = 26,
        cornerRadius: CGFloat = 10,
        smallCornerRadius: CGFloat = 6,
        documentPadding: EdgeInsets = EdgeInsets(top: 16, leading: 20, bottom: 24, trailing: 20),
        surfaceFill: Color = ArcaBlockTheme.defaultSurfaceFill,
        elevatedSurfaceFill: Color = ArcaBlockTheme.defaultElevatedSurfaceFill,
        codeBackground: Color = ArcaBlockTheme.defaultCodeBackground,
        codeHeaderBackground: Color = ArcaBlockTheme.defaultCodeHeaderBackground,
        equationBackground: Color = ArcaBlockTheme.defaultEquationBackground,
        borderColor: Color = Color.primary.opacity(0.12),
        blockquoteAccent: Color = Color.accentColor.opacity(0.65),
        blockquoteBackground: Color = Color.secondary.opacity(0.06),
        tableHeaderBackground: Color = Color.secondary.opacity(0.10),
        tableBorderColor: Color = Color.primary.opacity(0.15),
        chartPalette: [Color] = [
            .blue, .teal, .indigo, .orange, .purple, .green, .pink, .cyan,
        ]
    ) {
        #if canImport(AppKit)
        self.bodyFontSize = bodyFontSize ?? 14
        #else
        self.bodyFontSize = bodyFontSize ?? 15
        #endif
        self.codeFontSize = codeFontSize
        self.captionFontSize = captionFontSize
        self.headingFontSizes = headingFontSizes
        self.blockSpacing = blockSpacing
        self.slotSpacing = slotSpacing
        self.indentStep = indentStep
        self.listGutterWidth = listGutterWidth
        self.cornerRadius = cornerRadius
        self.smallCornerRadius = smallCornerRadius
        self.documentPadding = documentPadding
        self.surfaceFill = surfaceFill
        self.elevatedSurfaceFill = elevatedSurfaceFill
        self.codeBackground = codeBackground
        self.codeHeaderBackground = codeHeaderBackground
        self.equationBackground = equationBackground
        self.borderColor = borderColor
        self.blockquoteAccent = blockquoteAccent
        self.blockquoteBackground = blockquoteBackground
        self.tableHeaderBackground = tableHeaderBackground
        self.tableBorderColor = tableBorderColor
        self.chartPalette = chartPalette
    }

    public static var defaultSurfaceFill: Color {
        #if canImport(AppKit)
        Color(nsColor: .controlBackgroundColor)
        #elseif canImport(UIKit)
        Color(uiColor: .secondarySystemBackground)
        #endif
    }

    public static var defaultElevatedSurfaceFill: Color {
        #if canImport(AppKit)
        Color(nsColor: .textBackgroundColor)
        #elseif canImport(UIKit)
        Color(uiColor: .systemBackground)
        #endif
    }

    public static var defaultCodeBackground: Color {
        #if canImport(AppKit)
        Color(nsColor: .underPageBackgroundColor).opacity(0.85)
        #elseif canImport(UIKit)
        Color(uiColor: .secondarySystemGroupedBackground)
        #endif
    }

    public static var defaultCodeHeaderBackground: Color {
        Color.primary.opacity(0.05)
    }

    public static var defaultEquationBackground: Color {
        Color.secondary.opacity(0.07)
    }

    public var bodyFont: Font {
        .system(size: bodyFontSize)
    }

    public var codeFont: Font {
        .system(size: codeFontSize, design: .monospaced)
    }

    public var captionFont: Font {
        .system(size: captionFontSize)
    }

    public var bodyPlatformFont: ArcaPlatformFont {
        #if canImport(AppKit)
        NSFont.systemFont(ofSize: bodyFontSize, weight: .regular)
        #elseif canImport(UIKit)
        UIFont.systemFont(ofSize: bodyFontSize, weight: .regular)
        #endif
    }

    public var codePlatformFont: ArcaPlatformFont {
        #if canImport(AppKit)
        NSFont.monospacedSystemFont(ofSize: codeFontSize, weight: .regular)
        #elseif canImport(UIKit)
        UIFont.monospacedSystemFont(ofSize: codeFontSize, weight: .regular)
        #endif
    }

    public var captionPlatformFont: ArcaPlatformFont {
        #if canImport(AppKit)
        NSFont.systemFont(ofSize: captionFontSize, weight: .regular)
        #elseif canImport(UIKit)
        UIFont.systemFont(ofSize: captionFontSize, weight: .regular)
        #endif
    }

    public func headingFontSize(level: Int) -> CGFloat {
        let clamped = min(max(level, 1), 6)
        return headingFontSizes[clamped] ?? bodyFontSize
    }

    public func headingFont(level: Int) -> Font {
        let clamped = min(max(level, 1), 6)
        let size = headingFontSize(level: clamped)
        let weight: Font.Weight = clamped <= 2 ? .bold : .semibold
        return .system(size: size, weight: weight)
    }

    public func headingPlatformFont(level: Int) -> ArcaPlatformFont {
        let clamped = min(max(level, 1), 6)
        let size = headingFontSize(level: clamped)
        #if canImport(AppKit)
        let weight: NSFont.Weight = clamped <= 2 ? .bold : .semibold
        return NSFont.systemFont(ofSize: size, weight: weight)
        #elseif canImport(UIKit)
        let weight: UIFont.Weight = clamped <= 2 ? .bold : .semibold
        return UIFont.systemFont(ofSize: size, weight: weight)
        #endif
    }

    public func calloutPalette(variant: String?, backgroundColorCss: String?) -> ArcaCalloutPalette {
        let normalized = variant?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? "note"
        let baseAccent: Color
        let defaultIcon: String
        switch normalized {
        case "info":
            baseAccent = .blue
            defaultIcon = "info.circle.fill"
        case "warning", "caution":
            baseAccent = .orange
            defaultIcon = "exclamationmark.triangle.fill"
        case "tip", "success":
            baseAccent = .green
            defaultIcon = "lightbulb.fill"
        case "danger", "error", "alert":
            baseAccent = .red
            defaultIcon = "exclamationmark.octagon.fill"
        default:
            baseAccent = .indigo
            defaultIcon = "note.text"
        }

        let explicitBg = backgroundColorCss.flatMap { ArcaRichTextAttributes.adaptiveSurfaceColor(css: $0) }
        return ArcaCalloutPalette(
            background: explicitBg ?? baseAccent.opacity(0.10),
            border: baseAccent.opacity(0.32),
            accent: baseAccent,
            defaultSystemIcon: defaultIcon
        )
    }

    public func chartColor(at index: Int) -> Color {
        guard !chartPalette.isEmpty else { return .accentColor }
        return chartPalette[abs(index) % chartPalette.count]
    }
}
