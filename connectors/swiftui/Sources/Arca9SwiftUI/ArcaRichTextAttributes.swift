import Foundation
import SwiftUI
#if canImport(AppKit)
import AppKit
public typealias ArcaPlatformFont = NSFont
public typealias ArcaPlatformColor = NSColor
#elseif canImport(UIKit)
import UIKit
public typealias ArcaPlatformFont = UIFont
public typealias ArcaPlatformColor = UIColor
#endif

/// Recorded formatting span for visual rendering in native text editors (macOS & iOS).
public struct ArcaVisualMarkSpan: Equatable, Sendable {
    public var utf16Range: NSRange
    public var key: String
    public var value: ArcaMarkValue

    public init(utf16Range: NSRange, key: String, value: ArcaMarkValue) {
        self.utf16Range = utf16Range
        self.key = key
        self.value = value
    }
}

public extension NSAttributedString.Key {
    static let arcaInlineCode = NSAttributedString.Key("dev.arca9.mark.code")
    static let arcaKbd = NSAttributedString.Key("dev.arca9.mark.kbd")
    static let arcaHighlight = NSAttributedString.Key("dev.arca9.mark.highlight")
    static let arcaInlineAtomKind = NSAttributedString.Key("dev.arca9.inline.kind")
    static let arcaInlineAtomLabel = NSAttributedString.Key("dev.arca9.inline.label")
}

/// Inline void atom attachment mounted on a single `U+FFFC` scalar (1 UTF-16 code unit) so
/// `NSTextStorage` length and UTF-16 <-> scalar offsets remain 100% invariant (`SW5`, ADR-0024).
public final class ArcaInlineAtomAttachment: NSTextAttachment {
    public let kind: ArcaInlineKind
    public let displayLabel: String
    public let value: ArcaFieldView

    public init(
        kind: ArcaInlineKind,
        displayLabel: String,
        value: ArcaFieldView,
        baseFont: ArcaPlatformFont = ArcaRichTextAttributes.defaultFont
    ) {
        self.kind = kind
        self.displayLabel = displayLabel
        self.value = value
        super.init(data: nil, ofType: nil)
        let badge = Self.renderBadge(kind: kind, label: displayLabel, baseFont: baseFont)
        self.image = badge.image
        self.bounds = CGRect(x: 0, y: -3, width: badge.size.width, height: badge.size.height)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("ArcaInlineAtomAttachment does not support NSCoding")
    }

    private static func badgeColors(for kind: ArcaInlineKind) -> (fill: ArcaPlatformColor, stroke: ArcaPlatformColor, text: ArcaPlatformColor) {
        #if canImport(AppKit)
        switch kind {
        case .mention:
            return (
                NSColor.systemBlue.withAlphaComponent(0.16),
                NSColor.systemBlue.withAlphaComponent(0.45),
                NSColor.systemBlue
            )
        case .date:
            return (
                NSColor.systemTeal.withAlphaComponent(0.16),
                NSColor.systemTeal.withAlphaComponent(0.45),
                NSColor.systemTeal
            )
        case .inlineEquation:
            return (
                NSColor.systemPurple.withAlphaComponent(0.16),
                NSColor.systemPurple.withAlphaComponent(0.45),
                NSColor.systemPurple
            )
        case .footnoteReference:
            return (
                NSColor.systemOrange.withAlphaComponent(0.16),
                NSColor.systemOrange.withAlphaComponent(0.45),
                NSColor.systemOrange
            )
        }
        #elseif canImport(UIKit)
        switch kind {
        case .mention:
            return (
                UIColor.systemBlue.withAlphaComponent(0.16),
                UIColor.systemBlue.withAlphaComponent(0.45),
                UIColor.systemBlue
            )
        case .date:
            return (
                UIColor.systemTeal.withAlphaComponent(0.16),
                UIColor.systemTeal.withAlphaComponent(0.45),
                UIColor.systemTeal
            )
        case .inlineEquation:
            return (
                UIColor.systemPurple.withAlphaComponent(0.16),
                UIColor.systemPurple.withAlphaComponent(0.45),
                UIColor.systemPurple
            )
        case .footnoteReference:
            return (
                UIColor.systemOrange.withAlphaComponent(0.16),
                UIColor.systemOrange.withAlphaComponent(0.45),
                UIColor.systemOrange
            )
        }
        #endif
    }

    #if canImport(AppKit)
    private static func renderBadge(
        kind: ArcaInlineKind,
        label: String,
        baseFont: NSFont
    ) -> (image: NSImage, size: CGSize) {
        let fontSize = max(10, baseFont.pointSize * 0.88)
        let badgeFont: NSFont = (kind == .inlineEquation)
            ? NSFont.monospacedSystemFont(ofSize: fontSize, weight: .medium)
            : NSFont.systemFont(ofSize: fontSize, weight: .medium)
        let colors = badgeColors(for: kind)
        let textAttrs: [NSAttributedString.Key: Any] = [
            .font: badgeFont,
            .foregroundColor: colors.text,
        ]
        let nsLabel = label as NSString
        let textSize = nsLabel.size(withAttributes: textAttrs)
        let horizontalPad: CGFloat = 6
        let verticalPad: CGFloat = 2
        let size = CGSize(
            width: max(20, ceil(textSize.width) + horizontalPad * 2),
            height: max(16, ceil(textSize.height) + verticalPad * 2)
        )
        let image = NSImage(size: size, flipped: false) { rect in
            let insetRect = rect.insetBy(dx: 0.5, dy: 0.5)
            let path = NSBezierPath(roundedRect: insetRect, xRadius: 5, yRadius: 5)
            colors.fill.setFill()
            path.fill()
            colors.stroke.setStroke()
            path.lineWidth = 1
            path.stroke()
            let drawOrigin = CGPoint(
                x: (rect.width - textSize.width) * 0.5,
                y: (rect.height - textSize.height) * 0.5
            )
            nsLabel.draw(at: drawOrigin, withAttributes: textAttrs)
            return true
        }
        return (image, size)
    }
    #elseif canImport(UIKit)
    private static func renderBadge(
        kind: ArcaInlineKind,
        label: String,
        baseFont: UIFont
    ) -> (image: UIImage, size: CGSize) {
        let fontSize = max(10, baseFont.pointSize * 0.88)
        let badgeFont: UIFont = (kind == .inlineEquation)
            ? UIFont.monospacedSystemFont(ofSize: fontSize, weight: .medium)
            : UIFont.systemFont(ofSize: fontSize, weight: .medium)
        let colors = badgeColors(for: kind)
        let textAttrs: [NSAttributedString.Key: Any] = [
            .font: badgeFont,
            .foregroundColor: colors.text,
        ]
        let nsLabel = label as NSString
        let textSize = nsLabel.size(withAttributes: textAttrs)
        let horizontalPad: CGFloat = 6
        let verticalPad: CGFloat = 2
        let size = CGSize(
            width: max(20, ceil(textSize.width) + horizontalPad * 2),
            height: max(16, ceil(textSize.height) + verticalPad * 2)
        )
        let renderer = UIGraphicsImageRenderer(size: size)
        let image = renderer.image { _ in
            let rect = CGRect(origin: .zero, size: size)
            let insetRect = rect.insetBy(dx: 0.5, dy: 0.5)
            let path = UIBezierPath(roundedRect: insetRect, cornerRadius: 5)
            colors.fill.setFill()
            path.fill()
            colors.stroke.setStroke()
            path.lineWidth = 1
            path.stroke()
            let drawOrigin = CGPoint(
                x: (rect.width - textSize.width) * 0.5,
                y: (rect.height - textSize.height) * 0.5
            )
            nsLabel.draw(at: drawOrigin, withAttributes: textAttrs)
        }
        return (image, size)
    }
    #endif
}

/// Maps all 14 active catalog marks and all 4 inline void atom kinds (`ADR-0024`, `SW5`)
/// to AppKit/UIKit `NSAttributedString` attributes and SwiftUI `AttributedString` runs.
public enum ArcaRichTextAttributes {
    public static var defaultFont: ArcaPlatformFont {
        #if canImport(AppKit)
        NSFont.systemFont(ofSize: 14, weight: .regular)
        #elseif canImport(UIKit)
        UIFont.systemFont(ofSize: 15, weight: .regular)
        #endif
    }

    public static var defaultForegroundColor: ArcaPlatformColor {
        #if canImport(AppKit)
        NSColor.labelColor
        #elseif canImport(UIKit)
        UIColor.label
        #endif
    }

    public static var inlineCodeBackgroundColor: ArcaPlatformColor {
        #if canImport(AppKit)
        NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return isDark
                ? NSColor(srgbRed: 0.56, green: 0.60, blue: 0.68, alpha: 0.24)
                : NSColor(srgbRed: 0.50, green: 0.52, blue: 0.58, alpha: 0.16)
        }
        #elseif canImport(UIKit)
        UIColor { traits in
            traits.userInterfaceStyle == .dark
                ? UIColor(red: 0.56, green: 0.60, blue: 0.68, alpha: 0.24)
                : UIColor(red: 0.50, green: 0.52, blue: 0.58, alpha: 0.16)
        }
        #endif
    }

    public static var kbdBackgroundColor: ArcaPlatformColor {
        #if canImport(AppKit)
        NSColor(srgbRed: 0.25, green: 0.45, blue: 0.85, alpha: 0.22)
        #elseif canImport(UIKit)
        UIColor(red: 0.25, green: 0.45, blue: 0.85, alpha: 0.22)
        #endif
    }

    public static var highlightBackgroundColor: ArcaPlatformColor {
        #if canImport(AppKit)
        NSColor(srgbRed: 1.0, green: 0.88, blue: 0.20, alpha: 0.38)
        #elseif canImport(UIKit)
        UIColor(red: 1.0, green: 0.88, blue: 0.20, alpha: 0.38)
        #endif
    }

    public static var defaultLinkColor: ArcaPlatformColor {
        #if canImport(AppKit)
        NSColor.linkColor
        #elseif canImport(UIKit)
        UIColor.link
        #endif
    }

    // MARK: - Public Builders

    /// Converts active catalog mark ranges into UTF-16 visual mark spans for inspection or decoration.
    public static func visualMarkSpans(
        visibleText: String,
        marks: [ArcaMarkRangeView]
    ) -> [ArcaVisualMarkSpan] {
        guard !visibleText.isEmpty, !marks.isEmpty else { return [] }
        let totalScalars = UInt64(visibleText.unicodeScalars.count)
        let table = scalarToUtf16Table(for: visibleText)
        var spans: [ArcaVisualMarkSpan] = []
        spans.reserveCapacity(marks.count)
        for mark in marks {
            if case .bool(false) = mark.value { continue }
            let start = min(mark.range.start, totalScalars)
            let end = min(max(start, mark.range.end), totalScalars)
            guard end > start else { continue }
            let u16Start = table[Int(start)]
            let u16End = table[Int(end)]
            guard u16End > u16Start else { continue }
            spans.append(
                ArcaVisualMarkSpan(
                    utf16Range: NSRange(location: u16Start, length: u16End - u16Start),
                    key: mark.key,
                    value: mark.value
                )
            )
        }
        return spans
    }

    /// Builds a complete `NSAttributedString` for `visibleText`, `marks`, and `inlines`.
    public static func nsAttributedString(
        visibleText: String,
        marks: [ArcaMarkRangeView],
        inlines: [ArcaInlineView],
        baseFont: ArcaPlatformFont = defaultFont,
        baseForegroundColor: ArcaPlatformColor = defaultForegroundColor,
        textAlignment: NSTextAlignment? = nil,
        footnoteIndex: ArcaFootnoteIndex = ArcaFootnoteIndex()
    ) -> NSAttributedString {
        let mutable = NSMutableAttributedString(string: visibleText)
        applyAttributes(
            to: mutable,
            visibleText: visibleText,
            marks: marks,
            inlines: inlines,
            baseFont: baseFont,
            baseForegroundColor: baseForegroundColor,
            textAlignment: textAlignment,
            footnoteIndex: footnoteIndex
        )
        return mutable
    }

    /// Applies accurate attributes for all 14 catalog marks and all 4 inline atom attachments
    /// directly onto `storage`, replacing stale attributes so cleared marks are removed cleanly.
    public static func applyAttributes(
        to storage: NSMutableAttributedString,
        visibleText: String,
        marks: [ArcaMarkRangeView],
        inlines: [ArcaInlineView],
        baseFont: ArcaPlatformFont = defaultFont,
        baseForegroundColor: ArcaPlatformColor = defaultForegroundColor,
        textAlignment: NSTextAlignment? = nil,
        footnoteIndex: ArcaFootnoteIndex = ArcaFootnoteIndex()
    ) {
        let totalUtf16 = storage.length
        guard totalUtf16 > 0 else { return }

        let paragraphStyle: NSParagraphStyle?
        if let textAlignment {
            let style = NSMutableParagraphStyle()
            style.alignment = textAlignment
            paragraphStyle = style
        } else {
            paragraphStyle = nil
        }

        let activeMarks = marks.filter { mark in
            if case .bool(false) = mark.value { return false }
            return mark.range.end > mark.range.start
        }

        if activeMarks.isEmpty && inlines.isEmpty {
            var baseAttrs: [NSAttributedString.Key: Any] = [
                .font: baseFont,
                .foregroundColor: baseForegroundColor,
            ]
            if let paragraphStyle {
                baseAttrs[.paragraphStyle] = paragraphStyle
            }
            storage.setAttributes(
                baseAttrs,
                range: NSRange(location: 0, length: totalUtf16)
            )
            return
        }

        let scalars = Array(visibleText.unicodeScalars)
        let totalScalars = scalars.count
        let u16Table = scalarToUtf16Table(forScalars: scalars)
        guard u16Table.last == totalUtf16 else {
            var baseAttrs: [NSAttributedString.Key: Any] = [
                .font: baseFont,
                .foregroundColor: baseForegroundColor,
            ]
            if let paragraphStyle {
                baseAttrs[.paragraphStyle] = paragraphStyle
            }
            storage.setAttributes(
                baseAttrs,
                range: NSRange(location: 0, length: totalUtf16)
            )
            return
        }

        var boundaries: Set<Int> = [0, totalScalars]
        for mark in activeMarks {
            let s = min(Int(mark.range.start), totalScalars)
            let e = min(max(s, Int(mark.range.end)), totalScalars)
            if e > s {
                boundaries.insert(s)
                boundaries.insert(e)
            }
        }
        var inlineByScalar: [Int: ArcaInlineView] = [:]
        for inline in inlines {
            let idx = Int(inline.index)
            if idx >= 0, idx < totalScalars, scalars[idx].value == 0xFFFC {
                inlineByScalar[idx] = inline
                boundaries.insert(idx)
                boundaries.insert(idx + 1)
            }
        }

        let sortedBoundaries = boundaries.sorted()
        for i in 0..<(sortedBoundaries.count - 1) {
            let segStart = sortedBoundaries[i]
            let segEnd = sortedBoundaries[i + 1]
            guard segEnd > segStart else { continue }
            let u16Start = u16Table[segStart]
            let u16End = u16Table[segEnd]
            guard u16End > u16Start else { continue }

            var resolved = ResolvedMarkState()
            for mark in activeMarks {
                let ms = Int(mark.range.start)
                let me = Int(mark.range.end)
                if ms <= segStart && segEnd <= me {
                    resolved.apply(key: mark.key, value: mark.value)
                }
            }

            var attrs = buildNSAttributes(
                from: resolved,
                baseFont: baseFont,
                baseForegroundColor: baseForegroundColor
            )
            if let paragraphStyle {
                attrs[.paragraphStyle] = paragraphStyle
            }

            if segEnd - segStart == 1, let inline = inlineByScalar[segStart],
               let kind = ArcaInlineKind(rawValue: inline.kind) {
                let label: String
                if kind == .footnoteReference,
                   let identifier = mapStringValue(in: inline.value, key: "identifier"),
                   let ordinal = footnoteIndex.ordinal(for: identifier) {
                    label = "[\(ordinal)]"
                } else {
                    label = displayLabel(for: kind, value: inline.value)
                }
                let attachmentFont = (attrs[.font] as? ArcaPlatformFont) ?? baseFont
                let attachment = ArcaInlineAtomAttachment(
                    kind: kind,
                    displayLabel: label,
                    value: .value(inline.value),
                    baseFont: attachmentFont
                )
                attrs[.attachment] = attachment
                attrs[.arcaInlineAtomKind] = kind.rawValue
                attrs[.arcaInlineAtomLabel] = label
            }

            storage.setAttributes(attrs, range: NSRange(location: u16Start, length: u16End - u16Start))
        }
    }

    /// Builds a SwiftUI `AttributedString` carrying accurate formatting for all 14 catalog marks
    /// and inline atom annotations (`m4`).
    public static func attributedString(
        visibleText: String,
        marks: [ArcaMarkRangeView],
        inlines: [ArcaInlineView],
        baseFont: ArcaPlatformFont = defaultFont
    ) -> AttributedString {
        var result = AttributedString(visibleText)
        guard !visibleText.isEmpty else { return result }

        let activeMarks = marks.filter { mark in
            if case .bool(false) = mark.value { return false }
            return mark.range.end > mark.range.start
        }
        guard !activeMarks.isEmpty || !inlines.isEmpty else {
            return result
        }

        let scalars = Array(visibleText.unicodeScalars)
        let totalScalars = scalars.count
        let scalarIndices = buildAttributedScalarIndices(for: result, count: totalScalars)

        if !activeMarks.isEmpty {
            var boundaries: Set<Int> = [0, totalScalars]
            for mark in activeMarks {
                let s = min(Int(mark.range.start), totalScalars)
                let e = min(max(s, Int(mark.range.end)), totalScalars)
                if e > s {
                    boundaries.insert(s)
                    boundaries.insert(e)
                }
            }
            let sortedBoundaries = boundaries.sorted()

            for i in 0..<(sortedBoundaries.count - 1) {
                let segStart = sortedBoundaries[i]
                let segEnd = sortedBoundaries[i + 1]
                guard segEnd > segStart else { continue }

                var resolved = ResolvedMarkState()
                for mark in activeMarks {
                    let ms = Int(mark.range.start)
                    let me = Int(mark.range.end)
                    if ms <= segStart && segEnd <= me {
                        resolved.apply(key: mark.key, value: mark.value)
                    }
                }

                let attrStart = scalarIndices[segStart]
                let attrEnd = scalarIndices[segEnd]
                let range = attrStart..<attrEnd

                var container = AttributeContainer()
                let baseSize = baseFont.pointSize
                let requestedSize = resolved.fontSizeValue.flatMap { parseFontSize($0, baseSize: baseSize) } ?? baseSize
                let effectiveSize = (resolved.isSubscript || resolved.isSuperscript)
                    ? max(6, requestedSize * 0.78)
                    : requestedSize

                var swiftFont: Font
                if resolved.isCode || resolved.isKbd {
                    swiftFont = .system(size: effectiveSize, design: .monospaced)
                } else if let family = resolved.fontFamily, let resolvedFamily = firstUsableFontFamily(from: family) {
                    swiftFont = .custom(resolvedFamily, size: effectiveSize)
                } else {
                    swiftFont = .system(size: effectiveSize)
                }
                if resolved.isBold {
                    swiftFont = swiftFont.bold()
                }
                if resolved.isItalic {
                    swiftFont = swiftFont.italic()
                }
                container.font = swiftFont

                var intent: InlinePresentationIntent = []
                if resolved.isBold { intent.insert(.stronglyEmphasized) }
                if resolved.isItalic { intent.insert(.emphasized) }
                if resolved.isStrikethrough { intent.insert(.strikethrough) }
                if resolved.isCode { intent.insert(.code) }
                if !intent.isEmpty {
                    container.inlinePresentationIntent = intent
                }

                if resolved.isUnderline || resolved.linkURL != nil {
                    container.underlineStyle = .single
                }
                if resolved.isStrikethrough {
                    container.strikethroughStyle = .single
                }
                if resolved.isSubscript {
                    container.baselineOffset = -requestedSize * 0.22
                } else if resolved.isSuperscript {
                    container.baselineOffset = requestedSize * 0.35
                }
                if let linkURL = resolved.linkURL {
                    container.link = linkURL
                }
                if let fgCss = resolved.foregroundColorCss,
                   let color = (resolved.backgroundColorCss == nil ? adaptiveForegroundColor(css: fgCss) : parseSwiftUIColor(fgCss)) {
                    container.foregroundColor = color
                } else if resolved.linkURL != nil {
                    container.foregroundColor = .accentColor
                }
                if let bgCss = resolved.backgroundColorCss,
                   let bgColor = (resolved.foregroundColorCss == nil ? adaptiveHighlightBackgroundColor(css: bgCss) : parseSwiftUIColor(bgCss)) {
                    container.backgroundColor = bgColor
                } else if resolved.isHighlight {
                    container.backgroundColor = Color(red: 1.0, green: 0.88, blue: 0.20, opacity: 0.38)
                } else if resolved.isKbd {
                    container.backgroundColor = Color(red: 0.25, green: 0.45, blue: 0.85, opacity: 0.22)
                } else if resolved.isCode {
                    #if canImport(AppKit)
                    container.backgroundColor = Color(nsColor: inlineCodeBackgroundColor)
                    #elseif canImport(UIKit)
                    container.backgroundColor = Color(uiColor: inlineCodeBackgroundColor)
                    #endif
                }

                result[range].mergeAttributes(container, mergePolicy: .keepNew)
            }
        }

        // Annotate each U+FFFC inline atom scalar run without mutating visibleText length.
        for inline in inlines {
            let idx = Int(inline.index)
            guard idx >= 0 && idx < totalScalars && scalars[idx] == "\u{FFFC}" else {
                continue
            }
            let kind = ArcaInlineKind(rawValue: inline.kind)
            let label = kind.map { displayLabel(for: $0, value: inline.value) } ?? inline.kind
            var inlineContainer = AttributeContainer()
            inlineContainer.alternateDescription = label
            inlineContainer.foregroundColor = .accentColor
            inlineContainer.backgroundColor = Color.accentColor.opacity(0.14)
            let range = scalarIndices[idx]..<scalarIndices[idx + 1]
            result[range].mergeAttributes(inlineContainer, mergePolicy: .keepNew)
        }
        return result
    }

    // MARK: - Inline Label Extraction

    public static func displayLabel(for kind: ArcaInlineKind, value: ArcaMarkValue) -> String {
        switch kind {
        case .mention:
            let label = mapStringValue(in: value, key: "label")
            let ref = mapStringValue(in: value, key: "ref")
            let raw = (label?.isEmpty == false ? label : ref) ?? "mention"
            return raw.hasPrefix("@") ? raw : "@\(raw)"
        case .date:
            let dateText = mapStringValue(in: value, key: "value") ?? "date"
            return "📅 \(dateText)"
        case .inlineEquation:
            let tex = mapStringValue(in: value, key: "tex") ?? ""
            return tex.isEmpty ? "∑" : "∑ \(tex)"
        case .footnoteReference:
            let identifier = mapStringValue(in: value, key: "identifier") ?? "fn"
            return "[\(identifier)]"
        }
    }

    // MARK: - Parsing Helpers (CSS Colors, Font Size, Font Family, Link URL)

    public static func parseFontSize(_ value: ArcaMarkValue, baseSize: CGFloat = 14) -> CGFloat? {
        let rawPoints: CGFloat?
        switch value {
        case .int(let n):
            rawPoints = CGFloat(n)
        case .text(let raw):
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if trimmed.hasSuffix("px"), let num = Double(trimmed.dropLast(2).trimmingCharacters(in: .whitespaces)) {
                rawPoints = CGFloat(num)
            } else if trimmed.hasSuffix("pt"), let num = Double(trimmed.dropLast(2).trimmingCharacters(in: .whitespaces)) {
                rawPoints = CGFloat(num)
            } else if trimmed.hasSuffix("rem"), let num = Double(trimmed.dropLast(3).trimmingCharacters(in: .whitespaces)) {
                rawPoints = CGFloat(num) * baseSize
            } else if trimmed.hasSuffix("em"), let num = Double(trimmed.dropLast(2).trimmingCharacters(in: .whitespaces)) {
                rawPoints = CGFloat(num) * baseSize
            } else if trimmed.hasSuffix("%"), let num = Double(trimmed.dropLast(1).trimmingCharacters(in: .whitespaces)) {
                rawPoints = baseSize * CGFloat(num / 100.0)
            } else if let num = Double(trimmed) {
                rawPoints = CGFloat(num)
            } else {
                rawPoints = nil
            }
        default:
            rawPoints = nil
        }
        guard let pts = rawPoints, pts.isFinite, pts > 0 else { return nil }
        return min(max(pts, 6), 144)
    }

    public static func parseCssColor(_ raw: String) -> ArcaPlatformColor? {
        guard let rgba = parseCssColorComponents(raw) else { return nil }
        #if canImport(AppKit)
        return NSColor(srgbRed: rgba.r, green: rgba.g, blue: rgba.b, alpha: rgba.a)
        #elseif canImport(UIKit)
        return UIColor(red: rgba.r, green: rgba.g, blue: rgba.b, alpha: rgba.a)
        #endif
    }

    public static func parseSwiftUIColor(_ raw: String) -> Color? {
        guard let rgba = parseCssColorComponents(raw) else { return nil }
        return Color(red: rgba.r, green: rgba.g, blue: rgba.b, opacity: rgba.a)
    }

    // MARK: - Dark-Mode Contrast-Adaptive Color Helpers (D1, D2, D3, D11)

    /// WCAG 2.x relative luminance for sRGB channels in `0...1`.
    public static func relativeLuminance(r: CGFloat, g: CGFloat, b: CGFloat) -> Double {
        func linearize(_ channel: CGFloat) -> Double {
            let s = Double(min(max(channel, 0), 1))
            return s <= 0.03928 ? (s / 12.92) : pow((s + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
    }

    private static func rgbToHsb(r: CGFloat, g: CGFloat, b: CGFloat) -> (h: CGFloat, s: CGFloat, b: CGFloat) {
        let maxC = max(r, max(g, b))
        let minC = min(r, min(g, b))
        let delta = maxC - minC
        let brightness = maxC
        let saturation: CGFloat = maxC > 0.0001 ? (delta / maxC) : 0
        var hue: CGFloat = 0
        if delta > 0.0001 {
            if maxC == r {
                hue = ((g - b) / delta).truncatingRemainder(dividingBy: 6)
            } else if maxC == g {
                hue = ((b - r) / delta) + 2
            } else {
                hue = ((r - g) / delta) + 4
            }
            hue /= 6
            if hue < 0 { hue += 1 }
        }
        return (hue, saturation, brightness)
    }

    private static func hsbToRgb(h: CGFloat, s: CGFloat, b: CGFloat) -> (r: CGFloat, g: CGFloat, b: CGFloat) {
        let c = b * s
        let hh = (h.truncatingRemainder(dividingBy: 1) + 1).truncatingRemainder(dividingBy: 1) * 6
        let x = c * (1 - abs(hh.truncatingRemainder(dividingBy: 2) - 1))
        let m = b - c
        let (r1, g1, b1): (CGFloat, CGFloat, CGFloat)
        switch hh {
        case 0..<1: (r1, g1, b1) = (c, x, 0)
        case 1..<2: (r1, g1, b1) = (x, c, 0)
        case 2..<3: (r1, g1, b1) = (0, c, x)
        case 3..<4: (r1, g1, b1) = (0, x, c)
        case 4..<5: (r1, g1, b1) = (x, 0, c)
        default:    (r1, g1, b1) = (c, 0, x)
        }
        return (r1 + m, g1 + m, b1 + m)
    }

    private static func makeDynamicPlatformColor(
        light: (r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat),
        dark: (r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat)
    ) -> ArcaPlatformColor {
        #if canImport(AppKit)
        return NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            let c = isDark ? dark : light
            return NSColor(srgbRed: c.r, green: c.g, blue: c.b, alpha: c.a)
        }
        #elseif canImport(UIKit)
        return UIColor { traits in
            let isDark = traits.userInterfaceStyle == .dark
            let c = isDark ? dark : light
            return UIColor(red: c.r, green: c.g, blue: c.b, alpha: c.a)
        }
        #endif
    }

    private static func swiftUIColor(from platformColor: ArcaPlatformColor) -> Color {
        #if canImport(AppKit)
        return Color(nsColor: platformColor)
        #elseif canImport(UIKit)
        return Color(uiColor: platformColor)
        #endif
    }

    /// Adapts an explicit CSS surface background (callout, table cell) so Light Mode preserves
    /// the exact stored pastel hex while Dark Mode transforms high-luminance pastels (`L > 0.42`)
    /// into hue-faithful dark tinted surfaces guaranteeing `>= 6:1` WCAG contrast with white text.
    public static func adaptiveSurfacePlatformColor(css raw: String) -> ArcaPlatformColor? {
        guard let rgba = parseCssColorComponents(raw) else { return nil }
        guard rgba.a > 0.05 else {
            return makeDynamicPlatformColor(light: rgba, dark: rgba)
        }
        let lum = relativeLuminance(r: rgba.r, g: rgba.g, b: rgba.b)
        guard lum > 0.42 else {
            return makeDynamicPlatformColor(light: rgba, dark: rgba)
        }
        let hsb = rgbToHsb(r: rgba.r, g: rgba.g, b: rgba.b)
        let darkSat: CGFloat = hsb.s > 0.025 ? min(0.62, max(hsb.s * 2.2, 0.36)) : 0.06
        let darkBri: CGFloat = 0.25
        let adapted = hsbToRgb(h: hsb.h, s: darkSat, b: darkBri)
        return makeDynamicPlatformColor(
            light: rgba,
            dark: (adapted.r, adapted.g, adapted.b, max(rgba.a, 0.92))
        )
    }

    public static func adaptiveSurfaceColor(css raw: String) -> Color? {
        adaptiveSurfacePlatformColor(css: raw).map(swiftUIColor(from:))
    }

    /// Adapts inline `core.background-color` highlight fills (`Bg` mark) for Dark Mode contrast
    /// (`>= 5.5:1` with white label text) while keeping exact pastel fills in Light Mode.
    public static func adaptiveHighlightBackgroundPlatformColor(css raw: String) -> ArcaPlatformColor? {
        guard let rgba = parseCssColorComponents(raw) else { return nil }
        guard rgba.a > 0.05 else {
            return makeDynamicPlatformColor(light: rgba, dark: rgba)
        }
        let lum = relativeLuminance(r: rgba.r, g: rgba.g, b: rgba.b)
        guard lum > 0.42 else {
            return makeDynamicPlatformColor(light: rgba, dark: rgba)
        }
        let hsb = rgbToHsb(r: rgba.r, g: rgba.g, b: rgba.b)
        let darkSat: CGFloat = hsb.s > 0.025 ? min(0.70, max(hsb.s * 2.4, 0.45)) : 0.08
        let darkBri: CGFloat = 0.30
        let adapted = hsbToRgb(h: hsb.h, s: darkSat, b: darkBri)
        return makeDynamicPlatformColor(
            light: rgba,
            dark: (adapted.r, adapted.g, adapted.b, max(rgba.a, 0.90))
        )
    }

    public static func adaptiveHighlightBackgroundColor(css raw: String) -> Color? {
        adaptiveHighlightBackgroundPlatformColor(css: raw).map(swiftUIColor(from:))
    }

    /// Gently lifts very dark explicit `core.color` ink (`L < 0.22`, e.g. `#dc2626`) in Dark Mode
    /// so text remains WCAG AA (`>= 4.5:1`) legible on dark surfaces while keeping Light Mode exact.
    public static func adaptiveForegroundPlatformColor(css raw: String) -> ArcaPlatformColor? {
        guard let rgba = parseCssColorComponents(raw) else { return nil }
        let lum = relativeLuminance(r: rgba.r, g: rgba.g, b: rgba.b)
        guard lum < 0.22 else {
            return makeDynamicPlatformColor(light: rgba, dark: rgba)
        }
        let hsb = rgbToHsb(r: rgba.r, g: rgba.g, b: rgba.b)
        var darkSat: CGFloat = hsb.s > 0.05 ? min(hsb.s, 0.62) : 0.0
        var darkBri: CGFloat = max(hsb.b, 0.92)
        var adapted = hsbToRgb(h: hsb.h, s: darkSat, b: darkBri)
        // Guarantee luminance >= 0.26 (~5.0:1 on #1b1b1b) for deep blues/purples/reds
        while relativeLuminance(r: adapted.r, g: adapted.g, b: adapted.b) < 0.26 && darkSat > 0.12 {
            darkSat = max(0.12, darkSat - 0.12)
            darkBri = min(1.0, darkBri + 0.04)
            adapted = hsbToRgb(h: hsb.h, s: darkSat, b: darkBri)
        }
        return makeDynamicPlatformColor(
            light: rgba,
            dark: (adapted.r, adapted.g, adapted.b, rgba.a)
        )
    }

    public static func adaptiveForegroundColor(css raw: String) -> Color? {
        adaptiveForegroundPlatformColor(css: raw).map(swiftUIColor(from:))
    }

    /// Softens pure-white Excalidraw whiteboard glare in Dark Mode (`#FFFFFF` -> calm paper
    /// `#EBEEF2`) while preserving full stroke contrast for dark diagram elements (`D11`).
    public static func adaptiveCanvasColor(css raw: String) -> Color? {
        guard let rgba = parseCssColorComponents(raw) else { return nil }
        let lum = relativeLuminance(r: rgba.r, g: rgba.g, b: rgba.b)
        if lum > 0.90 {
            let platform = makeDynamicPlatformColor(
                light: rgba,
                dark: (0.91, 0.925, 0.945, rgba.a)
            )
            return swiftUIColor(from: platform)
        }
        return Color(red: rgba.r, green: rgba.g, blue: rgba.b, opacity: rgba.a)
    }

    private static func parseCssColorComponents(_ raw: String) -> (r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat)? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty else { return nil }

        if trimmed.hasPrefix("#") {
            let hex = String(trimmed.dropFirst())
            switch hex.count {
            case 3:
                guard let val = UInt32(hex, radix: 16) else { return nil }
                let r = CGFloat((val >> 8) & 0xF) / 15.0
                let g = CGFloat((val >> 4) & 0xF) / 15.0
                let b = CGFloat(val & 0xF) / 15.0
                return (r, g, b, 1.0)
            case 4:
                guard let val = UInt32(hex, radix: 16) else { return nil }
                let r = CGFloat((val >> 12) & 0xF) / 15.0
                let g = CGFloat((val >> 8) & 0xF) / 15.0
                let b = CGFloat((val >> 4) & 0xF) / 15.0
                let a = CGFloat(val & 0xF) / 15.0
                return (r, g, b, a)
            case 6:
                guard let val = UInt32(hex, radix: 16) else { return nil }
                let r = CGFloat((val >> 16) & 0xFF) / 255.0
                let g = CGFloat((val >> 8) & 0xFF) / 255.0
                let b = CGFloat(val & 0xFF) / 255.0
                return (r, g, b, 1.0)
            case 8:
                guard let val = UInt32(hex, radix: 16) else { return nil }
                let r = CGFloat((val >> 24) & 0xFF) / 255.0
                let g = CGFloat((val >> 16) & 0xFF) / 255.0
                let b = CGFloat((val >> 8) & 0xFF) / 255.0
                let a = CGFloat(val & 0xFF) / 255.0
                return (r, g, b, a)
            default:
                return nil
            }
        }

        if trimmed.hasSuffix(")") {
            let expectedParts: Int
            let innerStart: String.Index
            if trimmed.hasPrefix("rgb(") {
                expectedParts = 3
                innerStart = trimmed.index(trimmed.startIndex, offsetBy: 4)
            } else if trimmed.hasPrefix("rgba(") {
                expectedParts = 4
                innerStart = trimmed.index(trimmed.startIndex, offsetBy: 5)
            } else {
                expectedParts = 0
                innerStart = trimmed.startIndex
            }
            if expectedParts > 0 {
                let inner = trimmed[innerStart..<trimmed.index(before: trimmed.endIndex)]
                let parts = inner.split(separator: ",", omittingEmptySubsequences: false)
                    .map { $0.trimmingCharacters(in: .whitespaces) }
                guard parts.count == expectedParts,
                      let rVal = Double(parts[0]), rVal.isFinite,
                      let gVal = Double(parts[1]), gVal.isFinite,
                      let bVal = Double(parts[2]), bVal.isFinite else {
                    return nil
                }
                let aVal: Double
                if expectedParts == 4 {
                    guard let parsedAlpha = Double(parts[3]), parsedAlpha.isFinite else {
                        return nil
                    }
                    aVal = parsedAlpha
                } else {
                    aVal = 1.0
                }
                return (
                    min(max(CGFloat(rVal / 255.0), 0), 1),
                    min(max(CGFloat(gVal / 255.0), 0), 1),
                    min(max(CGFloat(bVal / 255.0), 0), 1),
                    min(max(CGFloat(aVal), 0), 1)
                )
            }
        }

        switch trimmed {
        case "black": return (0, 0, 0, 1)
        case "white": return (1, 1, 1, 1)
        case "red": return (1, 0, 0, 1)
        case "green": return (0, 0.502, 0, 1)
        case "lime": return (0, 1, 0, 1)
        case "blue": return (0, 0, 1, 1)
        case "yellow": return (1, 1, 0, 1)
        case "cyan", "aqua": return (0, 1, 1, 1)
        case "magenta", "fuchsia": return (1, 0, 1, 1)
        case "orange": return (1, 0.647, 0, 1)
        case "purple": return (0.502, 0, 0.502, 1)
        case "pink": return (1, 0.753, 0.796, 1)
        case "brown": return (0.647, 0.165, 0.165, 1)
        case "gray", "grey": return (0.502, 0.502, 0.502, 1)
        case "silver": return (0.753, 0.753, 0.753, 1)
        case "navy": return (0, 0, 0.502, 1)
        case "teal": return (0, 0.502, 0.502, 1)
        case "maroon": return (0.502, 0, 0, 1)
        case "olive": return (0.502, 0.502, 0, 1)
        case "transparent": return (0, 0, 0, 0)
        default: return nil
        }
    }

    // MARK: - Internal Resolution

    private struct ResolvedMarkState {
        var isBold: Bool = false
        var isItalic: Bool = false
        var isUnderline: Bool = false
        var isStrikethrough: Bool = false
        var isCode: Bool = false
        var isKbd: Bool = false
        var isSubscript: Bool = false
        var isSuperscript: Bool = false
        var isHighlight: Bool = false
        var foregroundColorCss: String?
        var backgroundColorCss: String?
        var fontSizeValue: ArcaMarkValue?
        var fontFamily: String?
        var linkURL: URL?

        mutating func apply(key: String, value: ArcaMarkValue) {
            switch key {
            case "core.bold":
                if case .bool(true) = value { isBold = true }
            case "core.italic":
                if case .bool(true) = value { isItalic = true }
            case "core.underline":
                if case .bool(true) = value { isUnderline = true }
            case "core.strikethrough":
                if case .bool(true) = value { isStrikethrough = true }
            case "core.code":
                if case .bool(true) = value { isCode = true }
            case "core.kbd":
                if case .bool(true) = value { isKbd = true }
            case "core.subscript":
                if case .bool(true) = value { isSubscript = true }
            case "core.superscript":
                if case .bool(true) = value { isSuperscript = true }
            case "core.highlight":
                if case .bool(true) = value { isHighlight = true }
            case "core.color":
                if case .text(let css) = value { foregroundColorCss = css }
            case "core.background-color":
                if case .text(let css) = value { backgroundColorCss = css }
            case "core.font-size":
                fontSizeValue = value
            case "core.font-family":
                if case .text(let family) = value { fontFamily = family }
            case "core.link":
                linkURL = ArcaRichTextAttributes.extractLinkURLString(from: value).flatMap {
                    ArcaRichPasteParser.validatedSafeLinkURL(from: $0)
                }
            default:
                break
            }
        }
    }

    private static func extractLinkURLString(from value: ArcaMarkValue) -> String? {
        switch value {
        case .text(let s):
            return s.isEmpty ? nil : s
        case .map:
            if let url = mapStringValue(in: value, key: "url"), !url.isEmpty {
                return url
            }
            if let href = mapStringValue(in: value, key: "href"), !href.isEmpty {
                return href
            }
            return nil
        default:
            return nil
        }
    }

    private static func mapStringValue(in value: ArcaMarkValue, key: String) -> String? {
        guard case .map(let entries) = value else { return nil }
        for (k, v) in entries where k == key {
            if case .text(let s) = v {
                return s
            }
        }
        return nil
    }

    private static func buildNSAttributes(
        from state: ResolvedMarkState,
        baseFont: ArcaPlatformFont,
        baseForegroundColor: ArcaPlatformColor
    ) -> [NSAttributedString.Key: Any] {
        let baseSize = baseFont.pointSize
        let requestedSize = state.fontSizeValue.flatMap { parseFontSize($0, baseSize: baseSize) } ?? baseSize
        let effectiveSize = (state.isSubscript || state.isSuperscript)
            ? max(6, requestedSize * 0.78)
            : requestedSize

        let resolvedFont = resolvePlatformFont(
            baseFont: baseFont,
            size: effectiveSize,
            familyCss: state.fontFamily,
            isMonospaced: state.isCode || state.isKbd,
            isBold: state.isBold,
            isItalic: state.isItalic
        )

        var attrs: [NSAttributedString.Key: Any] = [
            .font: resolvedFont,
            .foregroundColor: baseForegroundColor,
        ]

        if state.isUnderline || state.linkURL != nil {
            attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
        }
        if state.isStrikethrough {
            attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
        }
        if state.isSubscript {
            attrs[.baselineOffset] = Double(-requestedSize * 0.22)
        } else if state.isSuperscript {
            attrs[.baselineOffset] = Double(requestedSize * 0.35)
        }
        if state.isCode {
            attrs[.arcaInlineCode] = true
        }
        if state.isKbd {
            attrs[.arcaKbd] = true
        }
        if state.isHighlight {
            attrs[.arcaHighlight] = true
        }

        if let linkURL = state.linkURL {
            attrs[.link] = linkURL
            attrs[.foregroundColor] = defaultLinkColor
        }
        if let fgCss = state.foregroundColorCss,
           let fg = (state.backgroundColorCss == nil ? adaptiveForegroundPlatformColor(css: fgCss) : parseCssColor(fgCss)) {
            attrs[.foregroundColor] = fg
        }

        // Background precedence: explicit core.background-color > core.highlight > core.kbd > core.code
        if let bgCss = state.backgroundColorCss,
           let bg = (state.foregroundColorCss == nil ? adaptiveHighlightBackgroundPlatformColor(css: bgCss) : parseCssColor(bgCss)) {
            attrs[.backgroundColor] = bg
        } else if state.isHighlight {
            attrs[.backgroundColor] = highlightBackgroundColor
        } else if state.isKbd {
            attrs[.backgroundColor] = kbdBackgroundColor
        } else if state.isCode {
            attrs[.backgroundColor] = inlineCodeBackgroundColor
        }

        return attrs
    }

    private static func parseFontFamilyCandidates(_ familyCss: String) -> [String] {
        familyCss
            .split(separator: ",")
            .map {
                $0.trimmingCharacters(in: CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: "\"'")))
            }
            .filter { !$0.isEmpty }
    }

    private static func firstUsableFontFamily(from familyCss: String) -> String? {
        for raw in parseFontFamilyCandidates(familyCss) {
            let lower = raw.lowercased()
            let candidate: String
            switch lower {
            case "serif": candidate = "Georgia"
            case "monospace": candidate = "Menlo"
            case "sans-serif", "system-ui": return nil
            default: candidate = raw
            }
            #if canImport(AppKit)
            if let font = NSFont(name: candidate, size: 14) {
                return font.familyName ?? candidate
            }
            let desc = NSFontDescriptor(fontAttributes: [.family: candidate])
            if let font = NSFont(descriptor: desc, size: 14),
               font.familyName?.localizedCaseInsensitiveCompare(candidate) == .orderedSame {
                return font.familyName
            }
            #elseif canImport(UIKit)
            if UIFont.familyNames.contains(where: { $0.localizedCaseInsensitiveCompare(candidate) == .orderedSame }) {
                return UIFont.familyNames.first(where: { $0.localizedCaseInsensitiveCompare(candidate) == .orderedSame })
            }
            if let font = UIFont(name: candidate, size: 14) {
                return font.familyName
            }
            #endif
        }
        return nil
    }

    private static func resolvePlatformFont(
        baseFont: ArcaPlatformFont,
        size: CGFloat,
        familyCss: String?,
        isMonospaced: Bool,
        isBold: Bool,
        isItalic: Bool
    ) -> ArcaPlatformFont {
        #if canImport(AppKit)
        var font: NSFont
        if isMonospaced {
            font = NSFont.monospacedSystemFont(ofSize: size, weight: isBold ? .bold : .regular)
        } else if let familyCss, let usableFamily = firstUsableFontFamily(from: familyCss) {
            let desc = NSFontDescriptor(fontAttributes: [.family: usableFamily])
            font = NSFont(descriptor: desc, size: size) ?? NSFont.systemFont(ofSize: size)
        } else {
            font = NSFont(descriptor: baseFont.fontDescriptor, size: size)
                ?? NSFont.systemFont(ofSize: size, weight: .regular)
        }

        var traits = font.fontDescriptor.symbolicTraits
        if isBold { traits.insert(.bold) }
        if isItalic { traits.insert(.italic) }

        if isBold {
            let converted = NSFontManager.shared.convert(font, toHaveTrait: .boldFontMask)
            if converted.fontDescriptor.symbolicTraits.contains(.bold) {
                font = converted
            } else {
                let desc = font.fontDescriptor.withSymbolicTraits(traits)
                if let f = NSFont(descriptor: desc, size: size) {
                    font = f
                }
            }
        }
        if isItalic {
            let converted = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask)
            if converted.fontDescriptor.symbolicTraits.contains(.italic) {
                font = converted
            } else {
                let desc = font.fontDescriptor.withSymbolicTraits(traits)
                if let f = NSFont(descriptor: desc, size: size),
                   f.fontDescriptor.symbolicTraits.contains(.italic) {
                    font = f
                } else if isMonospaced, let menlo = NSFont(name: isBold ? "Menlo-BoldItalic" : "Menlo-Italic", size: size) {
                    font = menlo
                }
            }
        }
        return font
        #elseif canImport(UIKit)
        var font: UIFont
        if isMonospaced {
            font = UIFont.monospacedSystemFont(ofSize: size, weight: isBold ? .bold : .regular)
        } else if let familyCss, let usableFamily = firstUsableFontFamily(from: familyCss) {
            let desc = UIFontDescriptor(fontAttributes: [.family: usableFamily])
            font = UIFont(descriptor: desc, size: size)
        } else {
            font = baseFont.withSize(size)
        }

        var traits = font.fontDescriptor.symbolicTraits
        if isBold { traits.insert(.traitBold) }
        if isItalic { traits.insert(.traitItalic) }
        if isBold || isItalic {
            if let desc = font.fontDescriptor.withSymbolicTraits(traits) {
                font = UIFont(descriptor: desc, size: size)
            } else if isMonospaced, isItalic, let menlo = UIFont(name: isBold ? "Menlo-BoldItalic" : "Menlo-Italic", size: size) {
                font = menlo
            }
        }
        return font
        #endif
    }

    private static func scalarToUtf16Table(for text: String) -> [Int] {
        scalarToUtf16Table(forScalars: Array(text.unicodeScalars))
    }

    private static func scalarToUtf16Table(forScalars scalars: [UnicodeScalar]) -> [Int] {
        var table: [Int] = []
        table.reserveCapacity(scalars.count + 1)
        var u16 = 0
        table.append(0)
        for scalar in scalars {
            u16 += scalar.utf16.count
            table.append(u16)
        }
        return table
    }

    private static func buildAttributedScalarIndices(
        for attributed: AttributedString,
        count: Int
    ) -> [AttributedString.Index] {
        var indices: [AttributedString.Index] = []
        indices.reserveCapacity(count + 1)
        var current = attributed.unicodeScalars.startIndex
        indices.append(current)
        while current < attributed.unicodeScalars.endIndex {
            current = attributed.unicodeScalars.index(after: current)
            indices.append(current)
        }
        return indices
    }
}
