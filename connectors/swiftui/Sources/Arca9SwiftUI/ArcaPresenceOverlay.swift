import QuartzCore
#if canImport(AppKit)
import AppKit
typealias ArcaPresenceTextView = NSTextView
#else
import UIKit
typealias ArcaPresenceTextView = UITextView
#endif

/// TextKit supplies the actual wrapped, bidirectional layout. These layers never
/// enter text storage, capture clicks, modify the local selection or affect undo.
@MainActor
final class ArcaPresenceOverlay {
    weak var session: ArcaPresenceSession?
    private var textId: ArcaId?
    private var markers: [ArcaId: Marker] = [:]
    private var followed: (ArcaId, NSRange)?
    private var reduceMotion = false

    func detach() {
        if let textId { session?.clearSelection(for: textId) }
        session = nil
        textId = nil
        followed = nil
        clearMarkers()
    }

    private func clearMarkers() {
        for marker in markers.values { marker.remove() }
        markers.removeAll()
    }

    func bind(
        _ session: ArcaPresenceSession?, textId: ArcaId, to view: ArcaPresenceTextView,
        buffer: ArcaIncrementalTextBuffer, reduceMotion: Bool
    ) {
        if self.session !== session || self.textId != textId { detach() }
        self.session = session
        self.textId = textId
        self.reduceMotion = reduceMotion
        refresh(view, buffer: buffer)
    }

    func refresh(_ view: ArcaPresenceTextView, buffer: ArcaIncrementalTextBuffer) {
        guard let session, let textId else { return }
        var peers = session.participants.filter { $0.textId == textId }
        if let index = peers.firstIndex(where: { $0.id == session.following }) {
            peers.swapAt(0, index)
        }
        guard !peers.isEmpty else {
            followed = nil
            clearMarkers()
            return
        }
        #if canImport(AppKit)
        guard !view.hasMarkedText(), view.textStorage?.length == buffer.totalUtf16Count else {
            clearMarkers()
            return
        }
        view.wantsLayer = true
        guard let layer = view.layer else { return }
        let scale = view.window?.backingScaleFactor ?? 2
        #else
        guard view.markedTextRange == nil, view.textStorage.length == buffer.totalUtf16Count else {
            clearMarkers()
            return
        }
        let layer = view.layer
        let scale = view.traitCollection.displayScale
        #endif
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        var remaining = Set(markers.keys)
        var target: (ArcaId, NSRange)?
        var labels: [CGRect] = []
        for peer in peers {
            guard let range = peer.range, range.end <= buffer.totalScalarCount else {
                // Preserve animation state across an asynchronous anchor read, without
                // displaying the previous range under a different revision.
                markers[peer.id]?.hide()
                remaining.remove(peer.id)
                continue
            }
            let offsets = buffer.scalarRangeToUtf16Range(range)
            let span = NSRange(location: Int(offsets.start), length: Int(offsets.len))
            guard let (caret, rects) = geometry(in: view, span: span), caret.height > 0,
                  !caret.isNull, !caret.isInfinite else { continue }
            let marker = markers[peer.id] ?? Marker(layer: layer)
            markers[peer.id] = marker
            remaining.remove(peer.id)
            marker.draw(
                peer, caret: caret, rects: rects, scale: scale, bounds: view.bounds,
                animated: !reduceMotion, following: session.following == peer.id, labels: &labels
            )
            if session.following == peer.id { target = (peer.id, span) }
        }
        for id in remaining { markers.removeValue(forKey: id)?.remove() }
        let previous = followed
        followed = target
        if let (id, span) = target, id != previous?.0 || span != previous?.1 {
            view.scrollRangeToVisible(NSRange(location: NSMaxRange(span), length: 0))
        }
    }

    private func geometry(in view: ArcaPresenceTextView, span: NSRange) -> (CGRect, [CGRect])? {
        #if canImport(AppKit)
        guard let manager = view.layoutManager, let container = view.textContainer else { return nil }
        manager.ensureLayout(for: container)
        let origin = view.textContainerOrigin
        var rects: [CGRect] = []
        if span.length > 0 {
            let glyphs = manager.glyphRange(forCharacterRange: span, actualCharacterRange: nil)
            manager.enumerateEnclosingRects(
                forGlyphRange: glyphs, withinSelectedGlyphRange: NSRange(location: NSNotFound, length: 0),
                in: container
            ) { rect, _ in rects.append(rect.offsetBy(dx: origin.x, dy: origin.y)) }
        }
        let end = NSMaxRange(span)
        if let window = view.window {
            let screen = view.firstRect(forCharacterRange: NSRange(location: end, length: 0), actualRange: nil)
            if screen.height > 0 {
                return (view.convert(window.convertFromScreen(screen), from: nil), rects)
            }
        }
        let rect = manager.boundingRect(
            forGlyphRange: manager.glyphRange(forCharacterRange: NSRange(location: end, length: 0), actualCharacterRange: nil),
            in: container
        )
        return (rect.offsetBy(dx: origin.x, dy: origin.y), rects)
        #else
        guard let start = view.position(from: view.beginningOfDocument, offset: span.location),
              let end = view.position(from: start, offset: span.length),
              let selection = view.textRange(from: start, to: end) else { return nil }
        let rects = span.length > 0 ? view.selectionRects(for: selection).map(\.rect) : []
        return (view.caretRect(for: end), rects)
        #endif
    }

    @MainActor private final class Marker {
        let highlight = CAShapeLayer()
        let caret = CALayer()
        let label = CATextLayer()

        init(layer: CALayer) {
            for item in [highlight, caret, label] {
                item.zPosition = 1
                layer.addSublayer(item)
            }
            label.alignmentMode = .center
            label.truncationMode = .end
            label.cornerRadius = 4
            label.masksToBounds = true
        }

        func hide() {
            for item in [highlight, caret, label] { item.isHidden = true }
        }

        func remove() {
            for item in [highlight, caret, label] { item.removeFromSuperlayer() }
        }

        /// Give the followed peer priority. On a one-line block, try placing the
        /// next label beside the first. If no slot fits, retain only its caret.
        private static func labelFrame(
            caret: CGRect, width: CGFloat, height: CGFloat, bounds: CGRect, occupied: [CGRect]
        ) -> CGRect? {
            let preferred = caret.minY - height >= bounds.minY ? caret.minY - height : min(caret.maxY, bounds.maxY - height)
            let leading = caret.minX + (preferred < caret.maxY && preferred + height > caret.minY ? 3 : 0)
            let x = min(bounds.maxX - width, max(bounds.minX, leading))
            let candidates = [
                CGPoint(x: x, y: preferred),
                CGPoint(x: x, y: caret.maxY),
                CGPoint(x: max(bounds.minX, x - width - 3), y: preferred),
                CGPoint(x: min(bounds.maxX - width, x + width + 3), y: preferred),
                CGPoint(x: x, y: preferred - height - 3),
                CGPoint(x: x, y: preferred + height + 3)
            ]
            for point in candidates {
                let frame = CGRect(origin: point, size: CGSize(width: width, height: height))
                if bounds.contains(frame), !occupied.contains(where: { $0.intersects(frame) }) { return frame }
            }
            return nil
        }

        func draw(
            _ peer: ArcaParticipant, caret rect: CGRect, rects: [CGRect],
            scale: CGFloat, bounds: CGRect, animated: Bool, following: Bool, labels: inout [CGRect]
        ) {
            guard let color = ArcaRichTextAttributes.parseCssColor(peer.identity.color) else { return }
            caret.isHidden = false
            highlight.isHidden = false
            let path = CGMutablePath()
            path.addRects(rects)
            highlight.path = path
            highlight.fillColor = color.withAlphaComponent(peer.isIdle ? 0.10 : 0.22).cgColor
            caret.backgroundColor = color.cgColor
            caret.opacity = peer.isIdle ? 0.55 : 1
            let oldCaret = caret.frame
            let oldLabel = label.frame
            caret.frame = CGRect(x: rect.minX, y: rect.minY, width: 2, height: rect.height)
            let font = ArcaPlatformFont.systemFont(ofSize: 11, weight: .semibold)
            let name = ((peer.identity.kind == .agent ? "✦ " : "") + peer.identity.name) as NSString
            let size = name.size(withAttributes: [.font: font])
            let w = min(bounds.width, min(180, ceil(size.width) + 12))
            let h = ceil(size.height) + 2
            let position = Self.labelFrame(
                caret: rect, width: w, height: h, bounds: bounds, occupied: labels
            )
            label.isHidden = (!following && peer.isIdle) || position == nil
            if let position, !label.isHidden {
                label.frame = position
                labels.append(position.insetBy(dx: -2, dy: -1))
            }
            label.contentsScale = scale
            label.backgroundColor = color.cgColor
            label.opacity = following ? 1 : 0.95
            let rgb = UInt32(peer.identity.color.dropFirst(), radix: 16) ?? 0
            let luminance = ArcaRichTextAttributes.relativeLuminance(
                r: CGFloat((rgb >> 16) & 255) / 255,
                g: CGFloat((rgb >> 8) & 255) / 255, b: CGFloat(rgb & 255) / 255
            )
            label.string = NSAttributedString(string: name as String, attributes: [
                .font: font, .foregroundColor: luminance > 0.179 ? ArcaPlatformColor.black : .white
            ])
            if animated && oldCaret != caret.frame {
                for (item, old) in [(caret, oldCaret), (label, oldLabel)] {
                    let animation = CABasicAnimation(keyPath: old.isEmpty ? "opacity" : "position")
                    if old.isEmpty { animation.fromValue = 0 }
                    else { animation.fromValue = item.presentation()?.position ?? CGPoint(x: old.midX, y: old.midY) }
                    animation.duration = 0.14
                    animation.timingFunction = CAMediaTimingFunction(name: .easeOut)
                    item.add(animation, forKey: "presence")
                }
            }
        }
    }
}
