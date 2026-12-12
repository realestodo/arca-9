import SwiftUI
#if canImport(AppKit)
import AppKit
private typealias ReaderDelegate = NSTextViewDelegate
typealias ReaderRepresentable = NSViewRepresentable
#else
import UIKit
private typealias ReaderDelegate = UITextViewDelegate
typealias ReaderRepresentable = UIViewRepresentable
#endif

/// Selectable read-only TextKit surface for thin and read-only block projections.
/// Reuses the native marks, inline attachments and geometry of the editing surface.
struct ArcaPresenceReader: ReaderRepresentable {
    let snapshot: ArcaTextNodeSnapshot
    let session: ArcaPresenceSession
    let font: ArcaPlatformFont
    let alignment: TextAlignment
    let spacing: CGFloat
    let footnotes: ArcaFootnoteIndex
    let actions: ArcaBlockActions
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.openURL) private var openURL

    init(
        snapshot: ArcaTextNodeSnapshot, session: ArcaPresenceSession, font: ArcaPlatformFont,
        alignment: TextAlignment, spacing: CGFloat, footnotes: ArcaFootnoteIndex, actions: ArcaBlockActions
    ) {
        self.snapshot = snapshot
        self.session = session
        self.font = font
        self.alignment = alignment
        self.spacing = spacing
        self.footnotes = footnotes
        self.actions = actions
    }

    @MainActor final class Reader: ArcaPresenceTextView, ReaderDelegate {
        let overlay = ArcaPresenceOverlay()
        var buffer = ArcaIncrementalTextBuffer()
        var content: ArcaPresenceReader?

        func update(_ value: ArcaPresenceReader) {
            let previous = content
            content = value
            let snapshot = value.snapshot
            if previous?.snapshot != snapshot || previous?.font != value.font || previous?.alignment != value.alignment
                || previous?.spacing != value.spacing || previous?.footnotes != value.footnotes
                || previous?.snapshot.visibleText.utf8.elementsEqual(snapshot.visibleText.utf8) != true {
                let attributed = NSMutableAttributedString(attributedString: ArcaRichTextAttributes.nsAttributedString(
                    visibleText: snapshot.visibleText, marks: snapshot.marks, inlines: snapshot.inlines,
                    baseFont: value.font, footnoteIndex: value.footnotes
                ))
                let style = NSMutableParagraphStyle()
                style.lineSpacing = value.spacing
                style.alignment = switch value.alignment {
                case .leading: .natural
                case .trailing: .right
                case .center: .center
                }
                attributed.addAttribute(.paragraphStyle, value: style, range: NSRange(location: 0, length: attributed.length))
                delegate = nil
                buffer = ArcaIncrementalTextBuffer(snapshot.visibleText)
                #if canImport(AppKit)
                textStorage?.setAttributedString(attributed)
                #else
                textStorage.setAttributedString(attributed)
                #endif
                delegate = self
                invalidateIntrinsicContentSize()
            }
            overlay.bind(value.session, textId: snapshot.id, to: self, buffer: buffer, reduceMotion: value.reduceMotion)
        }

        func share(_ span: NSRange) {
            guard let content, span.location != NSNotFound, NSMaxRange(span) <= buffer.totalUtf16Count else { return }
            let range = buffer.utf16RangeToScalarRange(
                ArcaUtf16Range(start: UInt64(span.location), len: UInt64(span.length))
            )
            content.session.setSelection(
                textId: content.snapshot.id, scalarRange: range, visibleText: content.snapshot.visibleText
            )
        }

        func activate(_ attachment: ArcaInlineAtomAttachment) {
            guard case .value(let value?) = attachment.value else { return }
            switch attachment.kind {
            case .mention:
                let ref = ArcaRichTextSegments.extractMapText(value, key: "ref") ?? attachment.displayLabel
                content?.actions.onActivateMention?(ref, ArcaRichTextSegments.extractMapText(value, key: "label"))
            case .footnoteReference:
                let identifier = ArcaRichTextSegments.extractMapText(value, key: "identifier") ?? attachment.displayLabel
                content?.actions.onActivateFootnote?(identifier)
            default: break
            }
        }

        func open(_ url: URL) {
            guard let safe = ArcaRichPasteParser.validatedSafeLinkURL(from: url.absoluteString) else { return }
            if let activate = content?.actions.onActivateLink { activate(safe) }
            else { content?.openURL(safe) }
        }

        #if canImport(AppKit)
        override func layout() {
            super.layout()
            overlay.refresh(self, buffer: buffer)
        }

        override func resignFirstResponder() -> Bool {
            let resigned = super.resignFirstResponder()
            if resigned, let content { content.session.clearSelection(for: content.snapshot.id) }
            return resigned
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            if window?.firstResponder === self { share(selectedRange()) }
        }

        func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
            if let url = link as? URL { open(url) }
            return true
        }

        func textView(_ textView: NSTextView, clickedOn cell: any NSTextAttachmentCellProtocol, in cellFrame: NSRect, at charIndex: Int) {
            if let atom = cell.attachment as? ArcaInlineAtomAttachment { activate(atom) }
        }
        #else
        override func layoutSubviews() {
            super.layoutSubviews()
            overlay.refresh(self, buffer: buffer)
        }

        override func resignFirstResponder() -> Bool {
            let resigned = super.resignFirstResponder()
            if resigned, let content { content.session.clearSelection(for: content.snapshot.id) }
            return resigned
        }

        func textViewDidChangeSelection(_ textView: UITextView) {
            if isFirstResponder { share(selectedRange) }
        }

        func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction) -> UIAction? {
            switch textItem.content {
            case .link(let url): return UIAction { [weak self] _ in self?.open(url) }
            case .textAttachment(let item):
                guard let atom = item as? ArcaInlineAtomAttachment else { return defaultAction }
                return UIAction { [weak self] _ in self?.activate(atom) }
            default: return defaultAction
            }
        }
        #endif
    }

    #if canImport(AppKit)
    func makeNSView(context: Context) -> Reader {
        let view = Reader(frame: .zero)
        view.isEditable = false
        view.isSelectable = true
        view.drawsBackground = false
        view.textContainer?.widthTracksTextView = true
        view.textContainer?.lineFragmentPadding = 0
        return view
    }

    func updateNSView(_ view: Reader, context: Context) { view.update(self) }
    static func dismantleNSView(_ view: Reader, coordinator: ()) { view.overlay.detach() }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView view: Reader, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0,
              let container = view.textContainer, let manager = view.layoutManager else { return nil }
        container.containerSize = CGSize(width: width, height: .greatestFiniteMagnitude)
        manager.ensureLayout(for: container)
        return CGSize(width: width, height: max(ceil(manager.usedRect(for: container).height), font.pointSize + 4))
    }
    #else
    func makeUIView(context: Context) -> Reader {
        let view = Reader()
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        return view
    }

    func updateUIView(_ view: Reader, context: Context) { view.update(self) }
    static func dismantleUIView(_ view: Reader, coordinator: ()) { view.overlay.detach() }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView view: Reader, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        return view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
    }
    #endif
}
