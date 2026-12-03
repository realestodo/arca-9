import Arca9Client
import Foundation
import SwiftUI

// MARK: - Shared Media Metadata & Container Helpers

internal struct ArcaResolvedMediaInfo {
    let url: URL?
    let displayURLString: String?
    let provider: String?
    let sourceKind: String?
    let fileName: String?
    let mediaType: String?
    let byteLength: Int64?
    let width: CGFloat?
    let alignment: Alignment

    /// Restricts remote media URL strings strictly to `http` / `https` with a non-empty host,
    /// rejecting `file://`, `javascript:`, `data:`, and schemeless relative paths (`M2`).
    internal static func validatedRemoteMediaURL(from raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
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

    @MainActor
    static func resolve(from context: ArcaBlockRenderContext) -> ArcaResolvedMediaInfo {
        let block = context.block
        let directURLStr = block.stringField("url")?.trimmingCharacters(in: .whitespacesAndNewlines)
        let sourceURLStr = block.stringField("source_url")?.trimmingCharacters(in: .whitespacesAndNewlines)
        let provider = block.stringField("provider")?.trimmingCharacters(in: .whitespacesAndNewlines)
        let sourceKind = block.stringField("source_kind")?.trimmingCharacters(in: .whitespacesAndNewlines)
        let fileName = block.stringField("name")?.trimmingCharacters(in: .whitespacesAndNewlines)

        var blobSha256: Data?
        var blobByteLength: Int64?
        var blobMediaType: String?
        var blobExternalURL: String?

        if let blobValue = block.fieldValue("blob"), case .map(let pairs) = blobValue {
            for (k, v) in pairs {
                switch k {
                case "sha256":
                    if case .bytes(let data) = v { blobSha256 = data }
                case "byte_length":
                    if case .int(let n) = v { blobByteLength = n }
                case "media_type":
                    if case .text(let s) = v { blobMediaType = s }
                case "external_url":
                    if case .text(let s) = v { blobExternalURL = s }
                default:
                    break
                }
            }
        }

        let resolvedBlobURL: URL?
        if let sha = blobSha256, let mediaType = blobMediaType {
            resolvedBlobURL = context.actions.resolveBlobURL?(sha, mediaType)
        } else {
            resolvedBlobURL = nil
        }

        let remoteCandidates = [directURLStr, sourceURLStr, blobExternalURL].compactMap { $0 }
        let validatedRemoteURL = remoteCandidates.lazy
            .compactMap(Self.validatedRemoteMediaURL(from:))
            .first

        let resolvedURL = validatedRemoteURL ?? resolvedBlobURL

        let displayLabel: String?
        if let validatedRemoteURL {
            displayLabel = validatedRemoteURL.absoluteString
        } else if let resolvedBlobURL {
            displayLabel = resolvedBlobURL.absoluteString
        } else if let sha = blobSha256 {
            let shortHex = sha.prefix(6).map { String(format: "%02x", $0) }.joined()
            displayLabel = "blob:\(shortHex)…"
        } else {
            displayLabel = nil
        }

        let clampedWidth: CGFloat? = block.decimalField("width").flatMap { raw in
            guard raw.isFinite, raw > 0 else { return nil }
            return CGFloat(min(max(raw, 80), 960))
        }

        return ArcaResolvedMediaInfo(
            url: resolvedURL,
            displayURLString: displayLabel,
            provider: (provider?.isEmpty == false) ? provider : nil,
            sourceKind: (sourceKind?.isEmpty == false) ? sourceKind : nil,
            fileName: (fileName?.isEmpty == false) ? fileName : nil,
            mediaType: (blobMediaType?.isEmpty == false) ? blobMediaType : nil,
            byteLength: blobByteLength,
            width: clampedWidth,
            alignment: context.style.mediaAlign?.frameAlignment ?? .leading
        )
    }

    var formattedByteLength: String? {
        guard let byteLength, byteLength >= 0 else { return nil }
        return ByteCountFormatter.string(fromByteCount: byteLength, countStyle: .file)
    }
}

@MainActor
private struct ArcaMediaCaptionView: View {
    let captionTextId: ArcaId
    let context: ArcaBlockRenderContext

    var body: some View {
        if context.canEditInline {
            ArcaEditableOrStaticTextView(
                textId: captionTextId,
                context: context,
                font: context.theme.captionPlatformFont,
                placeholder: "Add a caption…",
                minHeight: 20,
                textAlignment: context.style.textAlign?.swiftUITextAlignment ?? .leading,
                lineSpacing: 1
            )
            .foregroundStyle(.secondary)
        } else if let document = context.dataSource.observableDocument,
                  let projection = document.untrackedTextProjection(id: captionTextId) {
            if !projection.visibleText.isEmpty {
                ArcaEditableOrStaticTextView(
                    textId: captionTextId,
                    context: context,
                    font: context.theme.captionPlatformFont,
                    placeholder: nil,
                    minHeight: 20,
                    textAlignment: context.style.textAlign?.swiftUITextAlignment ?? .leading,
                    lineSpacing: 1
                )
                .foregroundStyle(.secondary)
            }
        } else if let snapshot = context.dataSource.textSnapshot(id: captionTextId),
                  !snapshot.visibleText.isEmpty {
            ArcaEditableOrStaticTextView(
                textId: captionTextId,
                context: context,
                font: context.theme.captionPlatformFont,
                placeholder: nil,
                minHeight: 20,
                textAlignment: context.style.textAlign?.swiftUITextAlignment ?? .leading,
                lineSpacing: 1
            )
            .foregroundStyle(.secondary)
        }
    }
}

@MainActor
private struct ArcaMediaFrameContainer<Content: View>: View {
    let context: ArcaBlockRenderContext
    let info: ArcaResolvedMediaInfo
    @ViewBuilder let content: () -> Content

    var body: some View {
        let captionTextId = context.block.ownedTextId("caption")

        ArcaStyledListContainer(context: context, supportsListGutter: false) {
            VStack(alignment: .leading, spacing: 6) {
                VStack(alignment: .leading, spacing: 6) {
                    content()

                    if let captionTextId {
                        ArcaMediaCaptionView(captionTextId: captionTextId, context: context)
                    }
                }
                .frame(maxWidth: info.width ?? .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, alignment: info.alignment)
        }
    }
}

// MARK: - 1. core.image@1

@MainActor
internal struct ArcaImageBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let info = ArcaResolvedMediaInfo.resolve(from: context)

        ArcaMediaFrameContainer(context: context, info: info) {
            Group {
                if let url = info.url {
                    AsyncImage(url: url) { phase in
                        switch phase {
                        case .success(let image):
                            image
                                .resizable()
                                .scaledToFit()
                                .frame(maxWidth: .infinity)
                        case .empty, .failure:
                            imageFallbackCard(info: info)
                        @unknown default:
                            imageFallbackCard(info: info)
                        }
                    }
                } else {
                    imageFallbackCard(info: info)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                    .strokeBorder(context.theme.borderColor, lineWidth: 1)
            )
        }
    }

    private func imageFallbackCard(info: ArcaResolvedMediaInfo) -> some View {
        HStack(spacing: 12) {
            Image(systemName: "photo")
                .font(.system(size: 22, weight: .medium))
                .foregroundStyle(.secondary)
                .frame(width: 40, height: 40)
                .background(
                    RoundedRectangle(cornerRadius: context.theme.smallCornerRadius, style: .continuous)
                        .fill(Color.secondary.opacity(0.10))
                )

            VStack(alignment: .leading, spacing: 3) {
                Text(info.provider?.capitalized ?? "Image")
                    .font(context.theme.bodyFont.weight(.medium))
                    .foregroundStyle(.primary)
                if let label = info.displayURLString {
                    Text(label)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                } else {
                    Text("No image source set")
                        .font(context.theme.captionFont)
                        .foregroundStyle(.tertiary)
                }
            }

            Spacer(minLength: 8)

            if info.url != nil {
                Button("Open") {
                    context.actions.onOpenMedia?(context.blockId, info.url)
                }
                .font(.caption.weight(.medium))
                .buttonStyle(.bordered)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(context.theme.surfaceFill)
    }
}

// MARK: - 2..5. core.video@1, core.audio@1, core.file@1, core.media-embed@1

@MainActor
internal struct ArcaMediaCardBlockView: View {
    let context: ArcaBlockRenderContext
    let iconName: String
    let accentColor: Color
    let defaultTitle: String

    var body: some View {
        let info = ArcaResolvedMediaInfo.resolve(from: context)
        let title = info.fileName
            ?? info.provider?.capitalized
            ?? defaultTitle

        ArcaMediaFrameContainer(context: context, info: info) {
            HStack(spacing: 12) {
                Image(systemName: iconName)
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(accentColor)
                    .frame(width: 40, height: 40)
                    .background(
                        RoundedRectangle(cornerRadius: context.theme.smallCornerRadius, style: .continuous)
                            .fill(accentColor.opacity(0.14))
                    )

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(title)
                            .font(context.theme.bodyFont.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)

                        if let provider = info.provider, provider.caseInsensitiveCompare(title) != .orderedSame {
                            badge(provider)
                        }
                        if let sourceKind = info.sourceKind {
                            badge(sourceKind)
                        }
                        if let byteSize = info.formattedByteLength {
                            badge(byteSize)
                        } else if let mediaType = info.mediaType {
                            badge(mediaType)
                        }
                    }

                    if let label = info.displayURLString {
                        Text(label)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    } else {
                        Text("No source attached")
                            .font(context.theme.captionFont)
                            .foregroundStyle(.tertiary)
                    }
                }

                Spacer(minLength: 8)

                Button {
                    context.actions.onOpenMedia?(context.blockId, info.url)
                } label: {
                    Label("Open", systemImage: "arrow.up.right.square")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .disabled(info.url == nil && context.actions.onOpenMedia == nil)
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

    private func badge(_ text: String) -> some View {
        Text(text)
            .font(.caption2.monospaced())
            .foregroundStyle(.secondary)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(
                Capsule(style: .continuous)
                    .fill(Color.secondary.opacity(0.12))
            )
    }
}

// MARK: - 6. core.excalidraw@1 (Native SwiftUI Canvas)

internal struct ArcaExcalidrawElement: Sendable {
    let key: String
    let id: String
    let type: String
    let zOrderString: String?
    let zOrderInt: Int64?
    let x: Double
    let y: Double
    let width: Double
    let height: Double
    let strokeColorCss: String
    let backgroundColorCss: String?
    let strokeWidth: Double
    let text: String?
    let fontSize: Double
    let points: [(Double, Double)]

    private static let maxSafeCoordinate: Double = 1_000_000.0

    private static func clampCoordinate(_ value: Double) -> Double {
        guard value.isFinite else { return 0 }
        return min(max(value, -maxSafeCoordinate), maxSafeCoordinate)
    }

    var safeX: Double { Self.clampCoordinate(x) }
    var safeY: Double { Self.clampCoordinate(y) }
    var safeWidth: Double { Self.clampCoordinate(width) }
    var safeHeight: Double { Self.clampCoordinate(height) }

    var boundingRect: CGRect {
        let sx = safeX
        let sy = safeY
        if !points.isEmpty {
            let p0x = sx + Self.clampCoordinate(points[0].0)
            let p0y = sy + Self.clampCoordinate(points[0].1)
            var minX = p0x
            var maxX = p0x
            var minY = p0y
            var maxY = p0y
            for pt in points.dropFirst() {
                let px = sx + Self.clampCoordinate(pt.0)
                let py = sy + Self.clampCoordinate(pt.1)
                minX = min(minX, px)
                maxX = max(maxX, px)
                minY = min(minY, py)
                maxY = max(maxY, py)
            }
            return CGRect(x: minX, y: minY, width: max(1, maxX - minX), height: max(1, maxY - minY))
        }
        let x2 = sx + safeWidth
        let y2 = sy + safeHeight
        let minX = min(sx, x2)
        let maxX = max(sx, x2)
        let minY = min(sy, y2)
        let maxY = max(sy, y2)
        return CGRect(x: minX, y: minY, width: max(1, maxX - minX), height: max(1, maxY - minY))
    }

    static func parse(key: String, value: ArcaMarkValue) -> ArcaExcalidrawElement? {
        guard case .map(let pairs) = value else { return nil }
        var map: [String: ArcaMarkValue] = [:]
        map.reserveCapacity(pairs.count)
        for (k, v) in pairs {
            map[k] = v
        }
        if case .bool(true) = map["isDeleted"] {
            return nil
        }

        let id = stringValue(map["id"]) ?? key
        let type = (stringValue(map["type"]) ?? "rectangle").lowercased()
        let indexStr = stringValue(map["index"])
        let zInt: Int64?
        if case .int(let n) = map["zIndex"] {
            zInt = n
        } else {
            zInt = nil
        }

        let x = numericValue(map["x"]) ?? 0
        let y = numericValue(map["y"]) ?? 0
        let width = numericValue(map["width"]) ?? 80
        let height = numericValue(map["height"]) ?? 48
        let strokeColorCss = stringValue(map["strokeColor"]) ?? "#1e293b"
        let backgroundColorCss = stringValue(map["backgroundColor"])
        let strokeWidth = max(1, numericValue(map["strokeWidth"]) ?? 2)
        let text = stringValue(map["text"])
        let fontSize = max(10, numericValue(map["fontSize"]) ?? 14)

        var points: [(Double, Double)] = []
        if case .array(let rawPoints) = map["points"] {
            points.reserveCapacity(rawPoints.count)
            for rawPt in rawPoints {
                if case .array(let coords) = rawPt, coords.count >= 2,
                   let px = numericValue(coords[0]),
                   let py = numericValue(coords[1]) {
                    points.append((px, py))
                }
            }
        }

        return ArcaExcalidrawElement(
            key: key,
            id: id,
            type: type,
            zOrderString: indexStr,
            zOrderInt: zInt,
            x: x,
            y: y,
            width: width,
            height: height,
            strokeColorCss: strokeColorCss,
            backgroundColorCss: backgroundColorCss,
            strokeWidth: strokeWidth,
            text: text,
            fontSize: fontSize,
            points: points
        )
    }

    private static func stringValue(_ val: ArcaMarkValue?) -> String? {
        guard case .text(let s) = val else { return nil }
        return s
    }

    private static func numericValue(_ val: ArcaMarkValue?) -> Double? {
        guard let val else { return nil }
        switch val {
        case .int(let n):
            return Double(n)
        case .text(let s):
            if let parsed = Double(s.trimmingCharacters(in: .whitespacesAndNewlines)), parsed.isFinite {
                return parsed
            }
            return nil
        default:
            return nil
        }
    }
}

@MainActor
internal struct ArcaExcalidrawBlockView: View {
    let context: ArcaBlockRenderContext

    var body: some View {
        let elements = Self.sortedElements(from: context.block)
        let fileCount = context.block.mapField("files").count
        let canvasBackground = Self.resolvedBackgroundColor(from: context.block)
            ?? context.theme.elevatedSurfaceFill

        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "scribble.variable")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text("Excalidraw Canvas")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                Text("\(elements.count) \(elements.count == 1 ? "element" : "elements")")
                    .font(.caption2.monospaced())
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(Capsule().fill(Color.secondary.opacity(0.12)))
                if fileCount > 0 {
                    Text("\(fileCount) \(fileCount == 1 ? "file" : "files")")
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Capsule().fill(Color.secondary.opacity(0.12)))
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(context.theme.codeHeaderBackground)

            Divider()
                .opacity(0.6)

            if elements.isEmpty {
                VStack(spacing: 6) {
                    Image(systemName: "square.on.circle")
                        .font(.title3)
                        .foregroundStyle(.tertiary)
                    Text("Empty canvas")
                        .font(context.theme.captionFont)
                        .foregroundStyle(.tertiary)
                }
                .frame(maxWidth: .infinity)
                .frame(height: 120)
                .background(canvasBackground)
            } else {
                Canvas { graphics, size in
                    Self.draw(elements: elements, in: &graphics, size: size)
                }
                .frame(maxWidth: .infinity)
                .frame(height: 240)
                .background(canvasBackground)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: context.theme.cornerRadius, style: .continuous)
                .strokeBorder(context.theme.borderColor, lineWidth: 1)
        )
    }

    private static func resolvedBackgroundColor(from block: ArcaBlockNodeSnapshot) -> Color? {
        guard let appState = block.fieldValue("app_state"), case .map(let pairs) = appState else {
            return nil
        }
        for (k, v) in pairs where k == "viewBackgroundColor" {
            if case .text(let css) = v {
                return ArcaRichTextAttributes.parseSwiftUIColor(css)
            }
        }
        return nil
    }

    internal struct ViewportTransform: Equatable, Sendable {
        let scale: CGFloat
        let offsetX: CGFloat
        let offsetY: CGFloat

        var isFinite: Bool {
            scale.isFinite && scale > 0 && offsetX.isFinite && offsetY.isFinite
        }

        func mapPoint(_ px: Double, _ py: Double) -> CGPoint {
            let clampedX = px.isFinite ? min(max(px, -1_000_000), 1_000_000) : 0
            let clampedY = py.isFinite ? min(max(py, -1_000_000), 1_000_000) : 0
            let mx = CGFloat(clampedX) * scale + offsetX
            let my = CGFloat(clampedY) * scale + offsetY
            return CGPoint(
                x: mx.isFinite ? mx : offsetX,
                y: my.isFinite ? my : offsetY
            )
        }
    }

    /// Strict total weak order comparator (`B3`): non-`nil` `zOrderString` first ascending,
    /// then non-`nil` `zOrderInt` ascending, then `key` ascending.
    internal static func compareElements(
        _ lhs: ArcaExcalidrawElement,
        _ rhs: ArcaExcalidrawElement
    ) -> Bool {
        let lhsTuple = (
            lhs.zOrderString == nil ? 1 : 0,
            lhs.zOrderString ?? "",
            lhs.zOrderInt == nil ? 1 : 0,
            lhs.zOrderInt ?? 0,
            lhs.key
        )
        let rhsTuple = (
            rhs.zOrderString == nil ? 1 : 0,
            rhs.zOrderString ?? "",
            rhs.zOrderInt == nil ? 1 : 0,
            rhs.zOrderInt ?? 0,
            rhs.key
        )
        return lhsTuple < rhsTuple
    }

    internal static func sortedElements(from block: ArcaBlockNodeSnapshot) -> [ArcaExcalidrawElement] {
        let parsed = block.mapField("elements").compactMap { entry in
            ArcaExcalidrawElement.parse(key: entry.key, value: entry.value)
        }
        return parsed.sorted(by: compareElements)
    }

    internal static func computeViewportTransform(
        elements: [ArcaExcalidrawElement],
        size: CGSize
    ) -> ViewportTransform {
        let padding: CGFloat = 20
        guard !elements.isEmpty, size.width.isFinite, size.height.isFinite, size.width > 8, size.height > 8 else {
            return ViewportTransform(scale: 1.0, offsetX: padding, offsetY: padding)
        }

        var unionRect = elements[0].boundingRect
        for element in elements.dropFirst() {
            unionRect = unionRect.union(element.boundingRect)
        }

        guard unionRect.minX.isFinite,
              unionRect.minY.isFinite,
              unionRect.width.isFinite,
              unionRect.height.isFinite,
              unionRect.width >= 0,
              unionRect.height >= 0 else {
            return ViewportTransform(scale: 1.0, offsetX: padding, offsetY: padding)
        }

        let availableW = max(1, size.width - padding * 2)
        let availableH = max(1, size.height - padding * 2)
        let safeW = max(1, unionRect.width)
        let safeH = max(1, unionRect.height)
        let rawScale = min(min(availableW / safeW, availableH / safeH), 1.5)
        let scale: CGFloat = (rawScale.isFinite && rawScale > 0) ? rawScale : 1.0

        let drawnW = unionRect.width * scale
        let drawnH = unionRect.height * scale
        let rawOffsetX = (size.width - drawnW) * 0.5 - unionRect.minX * scale
        let rawOffsetY = (size.height - drawnH) * 0.5 - unionRect.minY * scale
        let offsetX: CGFloat = rawOffsetX.isFinite ? rawOffsetX : padding
        let offsetY: CGFloat = rawOffsetY.isFinite ? rawOffsetY : padding
        return ViewportTransform(scale: scale, offsetX: offsetX, offsetY: offsetY)
    }

    private static func draw(
        elements: [ArcaExcalidrawElement],
        in graphics: inout GraphicsContext,
        size: CGSize
    ) {
        guard !elements.isEmpty, size.width > 8, size.height > 8 else { return }

        let transform = computeViewportTransform(elements: elements, size: size)
        let scale = transform.scale

        for element in elements {
            let strokeColor = ArcaRichTextAttributes.parseSwiftUIColor(element.strokeColorCss) ?? .primary
            let fillColor: Color? = element.backgroundColorCss.flatMap { css in
                let trimmed = css.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                guard !trimmed.isEmpty, trimmed != "transparent" else { return nil }
                return ArcaRichTextAttributes.parseSwiftUIColor(trimmed)
            }
            let rawStrokeWidth = element.strokeWidth.isFinite ? min(max(element.strokeWidth, 1), 64) : 2
            let lineWidth = max(1, CGFloat(rawStrokeWidth) * min(scale, 1.25))
            let bounds = element.boundingRect
            let topLeft = transform.mapPoint(Double(bounds.minX), Double(bounds.minY))
            let rect = CGRect(
                x: topLeft.x,
                y: topLeft.y,
                width: max(2, bounds.width * scale),
                height: max(2, bounds.height * scale)
            )

            switch element.type {
            case "rectangle":
                let path = Path(roundedRect: rect, cornerRadius: min(6, min(rect.width, rect.height) * 0.15))
                if let fillColor { graphics.fill(path, with: .color(fillColor)) }
                graphics.stroke(path, with: .color(strokeColor), lineWidth: lineWidth)

            case "ellipse":
                let path = Path(ellipseIn: rect)
                if let fillColor { graphics.fill(path, with: .color(fillColor)) }
                graphics.stroke(path, with: .color(strokeColor), lineWidth: lineWidth)

            case "diamond":
                var path = Path()
                path.move(to: CGPoint(x: rect.midX, y: rect.minY))
                path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
                path.addLine(to: CGPoint(x: rect.midX, y: rect.maxY))
                path.addLine(to: CGPoint(x: rect.minX, y: rect.midY))
                path.closeSubpath()
                if let fillColor { graphics.fill(path, with: .color(fillColor)) }
                graphics.stroke(path, with: .color(strokeColor), lineWidth: lineWidth)

            case "line", "arrow", "freedraw":
                let mappedPoints: [CGPoint]
                if !element.points.isEmpty {
                    mappedPoints = element.points.map {
                        transform.mapPoint(element.safeX + $0.0, element.safeY + $0.1)
                    }
                } else {
                    mappedPoints = [
                        transform.mapPoint(element.safeX, element.safeY),
                        transform.mapPoint(element.safeX + element.safeWidth, element.safeY + element.safeHeight),
                    ]
                }
                guard let first = mappedPoints.first else { continue }
                var path = Path()
                path.move(to: first)
                for pt in mappedPoints.dropFirst() {
                    path.addLine(to: pt)
                }
                graphics.stroke(
                    path,
                    with: .color(strokeColor),
                    style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round)
                )

                if element.type == "arrow", mappedPoints.count >= 2 {
                    let tip = mappedPoints[mappedPoints.count - 1]
                    let prev = mappedPoints[mappedPoints.count - 2]
                    let angle = atan2(tip.y - prev.y, tip.x - prev.x)
                    let headLen: CGFloat = max(7, 10 * min(scale, 1.2))
                    let wingAngle: CGFloat = .pi / 6
                    var headPath = Path()
                    headPath.move(to: CGPoint(
                        x: tip.x - headLen * cos(angle - wingAngle),
                        y: tip.y - headLen * sin(angle - wingAngle)
                    ))
                    headPath.addLine(to: tip)
                    headPath.addLine(to: CGPoint(
                        x: tip.x - headLen * cos(angle + wingAngle),
                        y: tip.y - headLen * sin(angle + wingAngle)
                    ))
                    graphics.stroke(
                        headPath,
                        with: .color(strokeColor),
                        style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, lineJoin: .round)
                    )
                }

            case "text":
                let label = element.text ?? ""
                if !label.isEmpty {
                    let resolved = graphics.resolve(
                        Text(label)
                            .font(.system(size: max(10, CGFloat(element.fontSize) * scale), weight: .medium))
                            .foregroundStyle(strokeColor)
                    )
                    graphics.draw(resolved, at: CGPoint(x: rect.minX, y: rect.minY), anchor: .topLeading)
                }

            default:
                let path = Path(rect)
                if let fillColor { graphics.fill(path, with: .color(fillColor)) }
                graphics.stroke(path, with: .color(strokeColor), lineWidth: lineWidth)
            }
        }
    }
}

// MARK: - Registration Helper

internal extension ArcaBlockRendererRegistry {
    mutating func registerOfficialMediaAndCanvasBlocks() {
        register(typeId: "core.image", schemaVersion: 1) { context in
            ArcaImageBlockView(context: context)
        }
        register(typeId: "core.video", schemaVersion: 1) { context in
            ArcaMediaCardBlockView(
                context: context,
                iconName: "play.rectangle.fill",
                accentColor: .indigo,
                defaultTitle: "Video"
            )
        }
        register(typeId: "core.audio", schemaVersion: 1) { context in
            ArcaMediaCardBlockView(
                context: context,
                iconName: "waveform",
                accentColor: .teal,
                defaultTitle: "Audio"
            )
        }
        register(typeId: "core.file", schemaVersion: 1) { context in
            ArcaMediaCardBlockView(
                context: context,
                iconName: "doc.fill",
                accentColor: .blue,
                defaultTitle: "File Attachment"
            )
        }
        register(typeId: "core.media-embed", schemaVersion: 1) { context in
            ArcaMediaCardBlockView(
                context: context,
                iconName: "globe",
                accentColor: .orange,
                defaultTitle: "Embedded Media"
            )
        }
        register(typeId: "core.excalidraw", schemaVersion: 1) { context in
            ArcaExcalidrawBlockView(context: context)
        }
    }
}
