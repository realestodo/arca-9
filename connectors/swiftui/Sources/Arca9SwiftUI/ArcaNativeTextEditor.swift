#if canImport(AppKit)
import AppKit
import os
import SwiftUI

/// AppKit `NSTextView` subclass bridged to `ArcaObservableDocument` (`specs/005-text-engine.md`,
/// `specs/006-transactions-commands-patches.md`, `specs/012-native-rendering-sdk.md`).
///
/// Key guarantees:
/// - **No full-string replacement on edits**: `NSTextStorage` is hydrated once on attachment and
///   thereafter updated strictly via incremental UTF-16 `TextInserted`, `TextDeleted`, and
///   `MarksChanged` patches from `ArcaObservableDocument`.
/// - **Native IME composition**: `setMarkedText(_:selectedRange:replacementRange:)` and
///   `unmarkText()` display uncommitted marked text locally in `NSTextStorage` without emitting
///   durable CRDT operations until composition commits as an atomic transaction.
/// - **Grapheme-aware navigation & deletion**: cursor movement and backward/forward deletion
///   respect extended grapheme cluster boundaries (`👨‍👩‍👧‍👦`, combining marks).
/// - **Selection remapping over `text-anchor-v1`**: selection ranges are anchored in the runtime
///   and automatically remap across concurrent remote edits.
@MainActor
public final class ArcaEditorTextView: NSTextView, NSTextViewDelegate {
    static let logger = Logger(subsystem: "dev.arca9.swiftui", category: "editor")
    public private(set) var document: ArcaObservableDocument?
    public private(set) var boundTextId: ArcaId?
    private var patchObserverId: UInt64?
    public private(set) var isApplyingRuntimePatches: Bool = false

    public var effectiveTextId: ArcaId? {
        boundTextId ?? document?.primaryTextId
    }

    public var onFocusChange: (@MainActor (Bool) -> Void)?

    /// Telemetry counters proving SPEC-005 §17 incremental rendering invariants.
    public private(set) var fullTextReplacementsCount: Int = 0
    /// Why the last full-text replacement after attach was needed.
    public private(set) var lastDivergenceReason: String?
    /// Input operations the document rejected; the input had no effect.
    public private(set) var inputFailureCount: Int = 0
    public private(set) var lastInputFailure: String?
    public private(set) var appliedPatchBatches: Int = 0
    public private(set) var appliedTextPatches: Int = 0

    /// Active uncommitted IME overlay tracking in `NSTextStorage`.
    private var activeMarkedOverlayUtf16Range: NSRange?
    private var preMarkedReplacementUtf16Range: NSRange?
    private var preMarkedUnderlyingText: String = ""
    private var activeCommentHighlightRanges: [NSRange] = []
    private var pendingEditCount: Int = 0
    private let dedicatedUndoManager = UndoManager()
    @MainActor private var lastReportedHeight: CGFloat?
    @MainActor private var lastReportedIsEmpty: Bool?
    public var isEmbeddedMode: Bool = false
    public var onContentMetricsChange: (@MainActor (CGFloat, Bool) -> Void)?

    nonisolated(unsafe) private weak var observerDocumentRef: ArcaObservableDocument?
    nonisolated(unsafe) private var observerTokenForDeinit: UInt64?

    public var editorFont: NSFont = ArcaRichTextAttributes.defaultFont {
        didSet {
            guard editorFont != oldValue else { return }
            refreshAttributesForFontChange()
        }
    }

    deinit {
        if let id = observerTokenForDeinit, let doc = observerDocumentRef {
            Task { @MainActor in
                doc.removePatchObserver(id)
            }
        }
    }

    public override var undoManager: UndoManager? {
        document?.activeUndoManager ?? dedicatedUndoManager
    }

    public override func setFrameSize(_ newSize: NSSize) {
        let oldWidth = frame.size.width
        super.setFrameSize(newSize)
        if isEmbeddedMode, abs(newSize.width - oldWidth) > 0.5 {
            notifyEmbeddedMetricsIfNeeded(deferToNextTurn: true)
        }
    }

    /// Computes actual wrapped layout height for embedded block editors using `NSLayoutManager`
    /// without relying on character-count heuristics (`M5`).
    public func measureEmbeddedLayoutHeight(forWidth width: CGFloat? = nil) -> CGFloat {
        guard let layoutManager = self.layoutManager,
              let textContainer = self.textContainer else {
            return ceil(editorFont.pointSize * 1.45) + textContainerInset.height * 2
        }
        let targetWidth = width ?? bounds.width
        if targetWidth.isFinite, targetWidth > 0 {
            let containerWidth = max(1, targetWidth - textContainerInset.width * 2)
            if abs(textContainer.containerSize.width - containerWidth) > 0.5 {
                textContainer.containerSize = NSSize(
                    width: containerWidth,
                    height: CGFloat.greatestFiniteMagnitude
                )
            }
        }
        layoutManager.ensureLayout(for: textContainer)
        let used = layoutManager.usedRect(for: textContainer)
        let minLineHeight = ceil(layoutManager.defaultLineHeight(for: editorFont))
        let contentHeight = max(used.height, minLineHeight)
        return ceil(contentHeight + textContainerInset.height * 2 + 2)
    }

    private func refreshAttributesForFontChange() {
        guard let doc = document, let storage = textStorage, patchObserverId != nil else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }
        storage.beginEditing()
        refreshRichTextAttributes(in: storage, document: doc, textId: targetId)
        refreshCommentHighlights(in: storage, document: doc, textId: targetId, alreadyRefreshedRichText: true)
        storage.endEditing()
        needsDisplay = true
        notifyEmbeddedMetricsIfNeeded(deferToNextTurn: true)
    }

    private func notifyEmbeddedMetricsIfNeeded(deferToNextTurn: Bool) {
        guard isEmbeddedMode || onContentMetricsChange != nil else { return }
        let isEmpty = (textStorage?.length ?? 0) == 0
        let height = measureEmbeddedLayoutHeight()
        invalidateIntrinsicContentSize()
        enclosingScrollView?.invalidateIntrinsicContentSize()

        let heightChanged = lastReportedHeight.map { abs($0 - height) >= 0.5 } ?? true
        let emptyChanged = lastReportedIsEmpty != isEmpty
        guard heightChanged || emptyChanged else { return }
        lastReportedHeight = height
        lastReportedIsEmpty = isEmpty
        guard let callback = onContentMetricsChange else { return }
        if deferToNextTurn {
            Task { @MainActor [weak self] in
                guard self != nil else { return }
                callback(height, isEmpty)
            }
        } else {
            callback(height, isEmpty)
        }
    }

    public override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted {
            onFocusChange?(true)
        }
        return accepted
    }

    public override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned {
            onFocusChange?(false)
        }
        return resigned
    }

    public func attach(to newDocument: ArcaObservableDocument, textId: ArcaId? = nil) {
        if document === newDocument, boundTextId == textId, patchObserverId != nil {
            return
        }
        detach()
        self.document = newDocument
        self.boundTextId = textId
        self.delegate = self
        _ = newDocument.activeUndoManager

        let targetId = textId ?? newDocument.primaryTextId

        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }

        let initialString = newDocument.visibleText(for: targetId)
        if let storage = textStorage {
            storage.beginEditing()
            storage.replaceCharacters(
                in: NSRange(location: 0, length: storage.length),
                with: initialString
            )
            refreshRichTextAttributes(in: storage, document: newDocument, textId: targetId)
            refreshCommentHighlights(in: storage, document: newDocument, textId: targetId, alreadyRefreshedRichText: true)
            storage.endEditing()
        } else {
            self.string = initialString
        }
        fullTextReplacementsCount += 1

        let selUtf16 = newDocument.selectionUtf16Range(for: targetId)
        let clampedSel = clampRange(
            NSRange(location: Int(selUtf16.start), length: Int(selUtf16.len)),
            maxLength: textStorage?.length ?? 0
        )
        setSelectedRange(clampedSel)

        let token = newDocument.addPatchObserver { [weak self] event in
            self?.applyPatchEvent(event)
        }
        patchObserverId = token
        observerDocumentRef = newDocument
        observerTokenForDeinit = token
        notifyEmbeddedMetricsIfNeeded(deferToNextTurn: true)
    }

    public func detach() {
        if let doc = document {
            let oldTextId = boundTextId ?? doc.primaryTextId
            if doc.imeState(for: oldTextId).isComposing {
                doc.cancelIMEComposition(textId: oldTextId)
            }
            if let id = patchObserverId {
                doc.removePatchObserver(id)
            }
        }
        patchObserverId = nil
        observerDocumentRef = nil
        observerTokenForDeinit = nil
        document = nil
        boundTextId = nil
        if delegate === self {
            delegate = nil
        }
        activeMarkedOverlayUtf16Range = nil
        preMarkedReplacementUtf16Range = nil
        preMarkedUnderlyingText = ""
        lastReportedHeight = nil
        lastReportedIsEmpty = nil
    }

    // MARK: - Incremental UTF-16 Patch Application

    public func applyPatchEvent(_ event: ArcaEditorPatchEvent) {
        guard let doc = document, let storage = textStorage else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let currentIME = doc.imeState(for: targetId)
        let wasComposing = currentIME.isComposing && activeMarkedOverlayUtf16Range != nil

        let hasRelevantPatch = event.patches.contains { patch in
            switch patch {
            case .textInserted(let tid, _, _),
                 .textDeleted(let tid, _),
                 .marksChanged(let tid, _),
                 .inlineChanged(let tid, _):
                return tid == targetId
            case .commentChanged(let commentId):
                if let view = doc.comments[commentId] {
                    return view.textId == targetId
                }
                return !activeCommentHighlightRanges.isEmpty
            default:
                return false
            }
        }
        let targetBuffer = doc.textBuffer(for: targetId)
        let hasLengthDivergence = !wasComposing && activeMarkedOverlayUtf16Range == nil
            && storage.length != targetBuffer.totalUtf16Count
        let isEmptyPrimaryPatch = event.patches.isEmpty && targetId == doc.primaryTextId
        if !event.projectionResynchronized && !hasRelevantPatch && !hasLengthDivergence && !isEmptyPrimaryPatch {
            return
        }

        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }

        let savedMarkedText = currentIME.markedText
        let savedMarkedSel = currentIME.selectedRangeWithinMarkedUtf16

        if wasComposing {
            removeMarkedOverlayFromStorage(storage)
        }

        storage.beginEditing()
        var divergence: String? = event.projectionResynchronized
            ? "the document resynchronized its projections"
            : nil
        var needsRichTextRefresh = event.projectionResynchronized
        var textModified = false
        patchLoop: for patch in event.patches where divergence == nil {
            switch patch {
            case .textInserted(let textId, let range, let insertedText):
                guard textId == targetId else { continue }
                guard let location = Self.utf16Range(range, fitting: storage, insertion: true) else {
                    divergence = "TextInserted \(range) outside editor storage of UTF-16 length \(storage.length)"
                    break patchLoop
                }
                storage.replaceCharacters(in: NSRange(location: location.location, length: 0), with: insertedText)
                applyBaseTypingAttributes(
                    in: NSRange(location: location.location, length: (insertedText as NSString).length)
                )
                appliedTextPatches += 1
                textModified = true

            case .textDeleted(let textId, let range):
                guard textId == targetId else { continue }
                guard let target = Self.utf16Range(range, fitting: storage, insertion: false) else {
                    divergence = "TextDeleted \(range) outside editor storage of UTF-16 length \(storage.length)"
                    break patchLoop
                }
                storage.replaceCharacters(in: target, with: "")
                appliedTextPatches += 1
                textModified = true

            case .marksChanged(let textId, let range):
                guard textId == targetId else { continue }
                guard Self.utf16Range(range, fitting: storage, insertion: false) != nil else {
                    divergence = "MarksChanged \(range) outside editor storage of UTF-16 length \(storage.length)"
                    break patchLoop
                }
                needsRichTextRefresh = true

            case .inlineChanged(let textId, let range):
                guard textId == targetId else { continue }
                guard Self.utf16Range(range, fitting: storage, insertion: false) != nil
                    || range.start <= UInt64(storage.length) else {
                    divergence = "InlineChanged \(range) outside editor storage of UTF-16 length \(storage.length)"
                    break patchLoop
                }
                needsRichTextRefresh = true

            default:
                break
            }
        }
        if divergence == nil, !wasComposing, activeMarkedOverlayUtf16Range == nil,
           storage.length != targetBuffer.totalUtf16Count {
            divergence = "editor storage UTF-16 length \(storage.length) differs from the document's \(targetBuffer.totalUtf16Count)"
        }
        if let divergence {
            replaceStorageAfterDivergence(storage, document: doc, textId: targetId, reason: divergence)
            needsRichTextRefresh = true
        }
        if !needsRichTextRefresh, textModified, let proj = doc.text(id: targetId),
           !proj.marks.isEmpty || !proj.inlines.isEmpty {
            needsRichTextRefresh = true
        }
        if needsRichTextRefresh {
            refreshRichTextAttributes(in: storage, document: doc, textId: targetId)
        }
        refreshCommentHighlights(in: storage, document: doc, textId: targetId, alreadyRefreshedRichText: needsRichTextRefresh)
        storage.endEditing()

        appliedPatchBatches += 1

        if wasComposing, let resolvedImeScalar = doc.imeState(for: targetId).replacementScalarRange {
            let remappedUtf16 = targetBuffer.scalarRangeToUtf16Range(resolvedImeScalar)
            let nsTarget = clampRange(
                NSRange(location: Int(remappedUtf16.start), length: Int(remappedUtf16.len)),
                maxLength: storage.length
            )
            installMarkedOverlayInStorage(
                storage,
                markedText: savedMarkedText,
                replacementUtf16Range: nsTarget,
                selectedWithinMarked: savedMarkedSel
            )
        } else {
            let resolvedUtf16 = event.resolvedSelectionUtf16Range(for: targetId)
                ?? (targetId == doc.primaryTextId ? event.resolvedSelectionUtf16Range : doc.selectionUtf16Range(for: targetId))
            let targetSel = clampRange(
                NSRange(
                    location: Int(resolvedUtf16.start),
                    length: Int(resolvedUtf16.len)
                ),
                maxLength: storage.length
            )
            if selectedRange() != targetSel {
                setSelectedRange(targetSel)
            }
        }
        needsDisplay = true
        notifyEmbeddedMetricsIfNeeded(deferToNextTurn: false)
    }

    /// Enqueues one ordered UI input operation onto `document` without blocking `@MainActor`
    /// or invoking native FFI on `Thread.isMainThread`. A failure is counted and logged instead
    /// of dropping the input silently.
    private func enqueueInput(
        _ operation: String,
        on doc: ArcaObservableDocument,
        _ body: @escaping @MainActor (ArcaObservableDocument) async throws -> Void
    ) {
        pendingEditCount += 1
        doc.enqueueUIEdit(
            label: operation,
            onError: { [weak self] error in
                guard let self else { return }
                self.inputFailureCount += 1
                self.lastInputFailure = "\(operation): \(error)"
                Self.logger.error(
                    "editor input failure #\(self.inputFailureCount): \(operation, privacy: .public): \(String(describing: error), privacy: .public)"
                )
            }
        ) { [weak self] document in
            defer {
                if let self, self.pendingEditCount > 0 {
                    self.pendingEditCount -= 1
                }
            }
            try await body(document)
        }
    }

    /// The `NSRange` of a patch range when it fits `storage`, or `nil` when it
    /// does not. Patch ranges are never clamped: a range that does not fit
    /// means the editor diverged from the document.
    static func utf16Range(_ range: ArcaUtf16Range, fitting storage: NSTextStorage, insertion: Bool) -> NSRange? {
        guard let location = Int(exactly: range.start),
              let length = Int(exactly: insertion ? 0 : range.len),
              location <= storage.length,
              length <= storage.length - location else {
            return nil
        }
        return NSRange(location: location, length: length)
    }

    /// Repairs a diverged editor with the document's text; every repair is
    /// counted and logged.
    private func replaceStorageAfterDivergence(
        _ storage: NSTextStorage,
        document doc: ArcaObservableDocument,
        textId: ArcaId,
        reason: String
    ) {
        storage.replaceCharacters(
            in: NSRange(location: 0, length: storage.length),
            with: doc.visibleText(for: textId)
        )
        fullTextReplacementsCount += 1
        lastDivergenceReason = reason
        Self.logger.error("editor full-text replacement #\(self.fullTextReplacementsCount): \(reason, privacy: .public)")
    }

    private func applyBaseTypingAttributes(in range: NSRange) {
        guard let storage = textStorage, range.length > 0,
              range.location >= 0, range.location + range.length <= storage.length else {
            return
        }
        storage.addAttributes(
            [
                .font: editorFont,
                .foregroundColor: ArcaRichTextAttributes.defaultForegroundColor,
            ],
            range: range
        )
    }

    private func refreshRichTextAttributes(
        in storage: NSTextStorage,
        document doc: ArcaObservableDocument,
        textId: ArcaId
    ) {
        let proj = doc.text(id: textId)
        ArcaRichTextAttributes.applyAttributes(
            to: storage,
            visibleText: doc.visibleText(for: textId),
            marks: proj?.marks ?? [],
            inlines: proj?.inlines ?? [],
            baseFont: editorFont,
            baseForegroundColor: ArcaRichTextAttributes.defaultForegroundColor
        )
    }

    private func refreshCommentHighlights(
        in storage: NSTextStorage,
        document: ArcaObservableDocument,
        textId: ArcaId,
        alreadyRefreshedRichText: Bool
    ) {
        let openCommentRanges: [ArcaScalarRange] = document.commentRanges.compactMap { commentId, scalarRange in
            guard let view = document.comments[commentId],
                  view.textId == textId,
                  view.status == .open else {
                return nil
            }
            return scalarRange
        }
        if openCommentRanges.isEmpty && activeCommentHighlightRanges.isEmpty {
            return
        }
        guard storage.length > 0 else {
            activeCommentHighlightRanges.removeAll(keepingCapacity: true)
            return
        }
        if !activeCommentHighlightRanges.isEmpty {
            activeCommentHighlightRanges.removeAll(keepingCapacity: true)
            if !alreadyRefreshedRichText {
                refreshRichTextAttributes(in: storage, document: document, textId: textId)
            }
        }
        let targetBuffer = document.textBuffer(for: textId)
        let highlightColor = NSColor.systemYellow.withAlphaComponent(0.28)
        for scalarRange in openCommentRanges {
            let utf16 = targetBuffer.scalarRangeToUtf16Range(scalarRange)
            let nsRange = clampRange(
                NSRange(location: Int(utf16.start), length: Int(utf16.len)),
                maxLength: storage.length
            )
            guard nsRange.length > 0 else { continue }
            var uncoloredSubranges: [NSRange] = []
            storage.enumerateAttribute(.backgroundColor, in: nsRange, options: []) { value, subrange, _ in
                if value == nil && subrange.length > 0 {
                    uncoloredSubranges.append(subrange)
                }
            }
            for subrange in uncoloredSubranges {
                storage.addAttribute(.backgroundColor, value: highlightColor, range: subrange)
                activeCommentHighlightRanges.append(subrange)
            }
        }
    }

    // MARK: - NSTextInputClient & Keyboard Input Overrides

    public override func hasMarkedText() -> Bool {
        guard let doc = document else { return activeMarkedOverlayUtf16Range != nil }
        let targetId = boundTextId ?? doc.primaryTextId
        return activeMarkedOverlayUtf16Range != nil || doc.imeState(for: targetId).isComposing
    }

    public override func markedRange() -> NSRange {
        activeMarkedOverlayUtf16Range ?? NSRange(location: NSNotFound, length: 0)
    }

    public override func setMarkedText(
        _ string: Any,
        selectedRange: NSRange,
        replacementRange: NSRange
    ) {
        guard let doc = document, let storage = textStorage else {
            super.setMarkedText(string, selectedRange: selectedRange, replacementRange: replacementRange)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        let targetBuffer = doc.textBuffer(for: targetId)
        let currentIME = doc.imeState(for: targetId)
        let markedString = Self.extractString(from: string)

        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }

        if activeMarkedOverlayUtf16Range != nil {
            removeMarkedOverlayFromStorage(storage)
        }

        let targetUtf16Range: NSRange
        if replacementRange.location != NSNotFound {
            targetUtf16Range = clampRange(replacementRange, maxLength: storage.length)
        } else if let existingScalar = currentIME.replacementScalarRange, currentIME.isComposing {
            let u16 = targetBuffer.scalarRangeToUtf16Range(existingScalar)
            targetUtf16Range = clampRange(
                NSRange(location: Int(u16.start), length: Int(u16.len)),
                maxLength: storage.length
            )
        } else {
            targetUtf16Range = clampRange(self.selectedRange(), maxLength: storage.length)
        }

        let scalarRange = targetBuffer.utf16RangeToScalarRange(
            ArcaUtf16Range(
                start: UInt64(max(0, targetUtf16Range.location)),
                len: UInt64(max(0, targetUtf16Range.length))
            )
        )
        let selectedWithin = ArcaUtf16Range(
            start: UInt64(max(0, selectedRange.location)),
            len: UInt64(max(0, selectedRange.length))
        )

        if markedString.isEmpty {
            doc.cancelIMEComposition(textId: targetId)
            setSelectedRange(NSRange(location: targetUtf16Range.location, length: 0))
            return
        }

        doc.setLocalIMEMarkedText(
            textId: targetId,
            markedText: markedString,
            replacementScalarRange: scalarRange,
            selectedRangeWithinMarkedUtf16: selectedWithin
        )
        enqueueInput("beginOrUpdateIMEComposition", on: doc) { document in
            try await document.beginOrUpdateIMEComposition(
                textId: targetId,
                markedText: markedString,
                replacementScalarRange: scalarRange,
                selectedRangeWithinMarkedUtf16: selectedWithin
            )
        }

        installMarkedOverlayInStorage(
            storage,
            markedText: markedString,
            replacementUtf16Range: targetUtf16Range,
            selectedWithinMarked: selectedWithin
        )
    }

    public override func unmarkText() {
        guard let doc = document, let storage = textStorage else {
            super.unmarkText()
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        guard doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil else {
            return
        }
        isApplyingRuntimePatches = true
        removeMarkedOverlayFromStorage(storage)
        isApplyingRuntimePatches = false

        enqueueInput("commitIMEComposition", on: doc) { document in
            _ = try await document.commitIMEComposition(textId: targetId, committedText: nil)
        }
    }

    public override func insertText(_ insertString: Any) {
        self.insertText(insertString, replacementRange: NSRange(location: NSNotFound, length: 0))
    }

    public override func insertText(_ string: Any, replacementRange: NSRange) {
        guard let doc = document, let storage = textStorage else {
            super.insertText(string, replacementRange: replacementRange)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        let plainText = Self.extractString(from: string)

        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(storage)
            isApplyingRuntimePatches = false
            enqueueInput("commitIMEComposition", on: doc) { document in
                _ = try await document.commitIMEComposition(textId: targetId, committedText: plainText)
            }
            return
        }

        let explicitReplacement: ArcaUtf16Range?
        if replacementRange.location != NSNotFound {
            let clamped = clampRange(replacementRange, maxLength: storage.length)
            explicitReplacement = ArcaUtf16Range(
                start: UInt64(clamped.location),
                len: UInt64(clamped.length)
            )
        } else if pendingEditCount == 0 {
            let clamped = clampRange(self.selectedRange(), maxLength: storage.length)
            let currentDocUtf16 = doc.selectionUtf16Range(for: targetId)
            let viewUtf16 = ArcaUtf16Range(
                start: UInt64(clamped.location),
                len: UInt64(clamped.length)
            )
            explicitReplacement = (viewUtf16 != currentDocUtf16) ? viewUtf16 : nil
        } else {
            explicitReplacement = nil
        }

        let docSelection = doc.selectionScalarRange(for: targetId)
        let hasReplacementLen = (explicitReplacement?.len ?? 0) > 0
            || (explicitReplacement == nil && docSelection.end > docSelection.start)
        guard !plainText.isEmpty || hasReplacementLen else {
            return
        }

        enqueueInput("insertTextAtSelection", on: doc) { document in
            if let targetUtf16 = explicitReplacement {
                try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
            }
            _ = try await document.insertTextAtSelection(textId: targetId, plainText)
        }
    }

    public override func paste(_ sender: Any?) {
        guard document != nil else {
            super.paste(sender)
            return
        }
        if let pasted = NSPasteboard.general.string(forType: .string), !pasted.isEmpty {
            self.insertText(pasted, replacementRange: NSRange(location: NSNotFound, length: 0))
        }
    }

    public override func pasteAsPlainText(_ sender: Any?) {
        paste(sender)
    }

    public override func cut(_ sender: Any?) {
        guard document != nil else {
            super.cut(sender)
            return
        }
        let sel = self.selectedRange()
        guard sel.location != NSNotFound, sel.length > 0 else { return }
        super.copy(sender)
        self.insertText("", replacementRange: sel)
    }

    public override func delete(_ sender: Any?) {
        guard document != nil else {
            super.delete(sender)
            return
        }
        let sel = self.selectedRange()
        guard sel.location != NSNotFound, sel.length > 0 else { return }
        self.insertText("", replacementRange: sel)
    }

    public override func shouldChangeText(
        in affectedCharRange: NSRange,
        replacementString: String?
    ) -> Bool {
        if isApplyingRuntimePatches || document == nil || hasMarkedText() {
            return super.shouldChangeText(in: affectedCharRange, replacementString: replacementString)
        }
        if let replacement = replacementString {
            self.insertText(replacement, replacementRange: affectedCharRange)
        }
        return false
    }

    public override func deleteBackward(_ sender: Any?) {
        guard let doc = document, let storage = textStorage else {
            super.deleteBackward(sender)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(storage)
            isApplyingRuntimePatches = false
            doc.cancelIMEComposition(textId: targetId)
            return
        }
        let explicitSel: ArcaUtf16Range?
        if pendingEditCount == 0 {
            let clamped = clampRange(self.selectedRange(), maxLength: storage.length)
            let viewSel = ArcaUtf16Range(start: UInt64(clamped.location), len: UInt64(clamped.length))
            explicitSel = (viewSel != doc.selectionUtf16Range(for: targetId)) ? viewSel : nil
        } else {
            explicitSel = nil
        }
        enqueueInput("deleteBackwardByGrapheme", on: doc) { document in
            if let targetSel = explicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: targetSel)
            }
            _ = try await document.deleteBackwardByGrapheme(textId: targetId)
        }
    }

    public override func deleteForward(_ sender: Any?) {
        guard let doc = document, let storage = textStorage else {
            super.deleteForward(sender)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(storage)
            isApplyingRuntimePatches = false
            doc.cancelIMEComposition(textId: targetId)
            return
        }
        let explicitSel: ArcaUtf16Range?
        if pendingEditCount == 0 {
            let clamped = clampRange(self.selectedRange(), maxLength: storage.length)
            let viewSel = ArcaUtf16Range(start: UInt64(clamped.location), len: UInt64(clamped.length))
            explicitSel = (viewSel != doc.selectionUtf16Range(for: targetId)) ? viewSel : nil
        } else {
            explicitSel = nil
        }
        enqueueInput("deleteForwardByGrapheme", on: doc) { document in
            if let targetSel = explicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: targetSel)
            }
            _ = try await document.deleteForwardByGrapheme(textId: targetId)
        }
    }

    public override func moveLeft(_ sender: Any?) {
        guard let doc = document else {
            super.moveLeft(sender)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        guard !doc.imeState(for: targetId).isComposing else {
            super.moveLeft(sender)
            return
        }
        enqueueInput("moveCaretBackwardByGrapheme", on: doc) { [weak self] document in
            try await document.moveCaretBackwardByGrapheme(textId: targetId)
            self?.syncTextViewSelectionFromDocument(document, textId: targetId)
        }
    }

    public override func moveRight(_ sender: Any?) {
        guard let doc = document else {
            super.moveRight(sender)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        guard !doc.imeState(for: targetId).isComposing else {
            super.moveRight(sender)
            return
        }
        enqueueInput("moveCaretForwardByGrapheme", on: doc) { [weak self] document in
            try await document.moveCaretForwardByGrapheme(textId: targetId)
            self?.syncTextViewSelectionFromDocument(document, textId: targetId)
        }
    }

    public override func insertNewline(_ sender: Any?) {
        insertText("\n", replacementRange: NSRange(location: NSNotFound, length: 0))
    }

    public override func insertTab(_ sender: Any?) {
        insertText("    ", replacementRange: NSRange(location: NSNotFound, length: 0))
    }

    // MARK: - NSTextViewDelegate

    public func textViewDidChangeSelection(_ notification: Notification) {
        guard !isApplyingRuntimePatches,
              let doc = document,
              activeMarkedOverlayUtf16Range == nil else {
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        guard !doc.imeState(for: targetId).isComposing else {
            return
        }
        let nsSel = selectedRange()
        guard nsSel.location != NSNotFound else { return }
        let utf16Sel = ArcaUtf16Range(
            start: UInt64(max(0, nsSel.location)),
            len: UInt64(max(0, nsSel.length))
        )
        enqueueInput("updateSelection", on: doc) { document in
            try await document.updateSelection(textId: targetId, utf16Range: utf16Sel)
        }
    }

    // MARK: - Helpers

    private func syncTextViewSelectionFromDocument(_ doc: ArcaObservableDocument, textId: ArcaId) {
        guard let storage = textStorage else { return }
        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }
        let utf16 = doc.selectionUtf16Range(for: textId)
        let target = clampRange(
            NSRange(location: Int(utf16.start), length: Int(utf16.len)),
            maxLength: storage.length
        )
        if selectedRange() != target {
            setSelectedRange(target)
        }
    }

    private func installMarkedOverlayInStorage(
        _ storage: NSTextStorage,
        markedText: String,
        replacementUtf16Range: NSRange,
        selectedWithinMarked: ArcaUtf16Range?
    ) {
        let clampedTarget = clampRange(replacementUtf16Range, maxLength: storage.length)
        let nsString = storage.string as NSString
        preMarkedUnderlyingText = nsString.substring(with: clampedTarget)
        preMarkedReplacementUtf16Range = clampedTarget

        storage.beginEditing()
        storage.replaceCharacters(in: clampedTarget, with: markedText)
        let overlayRange = NSRange(location: clampedTarget.location, length: markedText.utf16.count)
        applyBaseTypingAttributes(in: overlayRange)
        storage.addAttributes(
            [
                .underlineStyle: NSUnderlineStyle.single.rawValue,
                .underlineColor: NSColor.controlAccentColor,
            ],
            range: overlayRange
        )
        storage.endEditing()

        activeMarkedOverlayUtf16Range = overlayRange
        let selOffset = Int(selectedWithinMarked?.start ?? UInt64(overlayRange.length))
        let selLen = Int(selectedWithinMarked?.len ?? 0)
        let caretInDoc = clampRange(
            NSRange(location: overlayRange.location + selOffset, length: selLen),
            maxLength: storage.length
        )
        setSelectedRange(caretInDoc)
    }

    private func removeMarkedOverlayFromStorage(_ storage: NSTextStorage) {
        guard let overlayRange = activeMarkedOverlayUtf16Range else { return }
        let clampedOverlay = clampRange(overlayRange, maxLength: storage.length)
        storage.beginEditing()
        storage.replaceCharacters(in: clampedOverlay, with: preMarkedUnderlyingText)
        let restoredRange = NSRange(
            location: clampedOverlay.location,
            length: preMarkedUnderlyingText.utf16.count
        )
        applyBaseTypingAttributes(in: restoredRange)
        storage.removeAttribute(.underlineStyle, range: restoredRange)
        storage.removeAttribute(.underlineColor, range: restoredRange)
        storage.endEditing()

        activeMarkedOverlayUtf16Range = nil
        preMarkedReplacementUtf16Range = nil
        preMarkedUnderlyingText = ""
    }

    private func clampRange(_ range: NSRange, maxLength: Int) -> NSRange {
        guard range.location != NSNotFound else {
            return NSRange(location: maxLength, length: 0)
        }
        let loc = min(max(0, range.location), maxLength)
        let len = min(max(0, range.length), maxLength - loc)
        return NSRange(location: loc, length: len)
    }

    private static func extractString(from value: Any) -> String {
        if let str = value as? String {
            return str
        }
        if let attr = value as? NSAttributedString {
            return attr.string
        }
        return String(describing: value)
    }
}

/// Lightweight `NSScrollView` subclass for block-embedded editors that forwards trackpad/wheel
/// scrolling to the enclosing SwiftUI `ScrollView` (`M5`).
@MainActor
internal final class ArcaPassThroughScrollView: NSScrollView {
    internal var forwardsScrollWheel: Bool = false

    override func scrollWheel(with event: NSEvent) {
        if forwardsScrollWheel {
            nextResponder?.scrollWheel(with: event)
        } else {
            super.scrollWheel(with: event)
        }
    }
}

/// SwiftUI `NSViewRepresentable` embedding `ArcaEditorTextView` inside an `NSScrollView`.
public struct ArcaNativeTextEditor: NSViewRepresentable {
    public var document: ArcaObservableDocument
    public var textId: ArcaId?
    public var font: NSFont?
    public var isEditable: Bool
    public var isEmbeddedInBlock: Bool
    public var minHeight: CGFloat
    public var onFocusChange: (@MainActor (Bool) -> Void)?
    public var onContentMetricsChange: (@MainActor (CGFloat, Bool) -> Void)?

    public init(
        document: ArcaObservableDocument,
        textId: ArcaId? = nil,
        font: NSFont? = nil,
        isEditable: Bool = true,
        isEmbeddedInBlock: Bool = false,
        minHeight: CGFloat = 24,
        onFocusChange: (@MainActor (Bool) -> Void)? = nil,
        onContentMetricsChange: (@MainActor (CGFloat, Bool) -> Void)? = nil
    ) {
        self.document = document
        self.textId = textId
        self.font = font
        self.isEditable = isEditable
        self.isEmbeddedInBlock = isEmbeddedInBlock
        self.minHeight = minHeight
        self.onFocusChange = onFocusChange
        self.onContentMetricsChange = onContentMetricsChange
    }

    public func makeNSView(context: Context) -> NSScrollView {
        let scrollView = ArcaPassThroughScrollView()
        scrollView.forwardsScrollWheel = isEmbeddedInBlock
        scrollView.hasVerticalScroller = !isEmbeddedInBlock
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.borderType = .noBorder
        scrollView.drawsBackground = !isEmbeddedInBlock
        scrollView.backgroundColor = isEmbeddedInBlock ? .clear : .textBackgroundColor

        let contentSize = scrollView.contentSize
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        textStorage.addLayoutManager(layoutManager)
        let textContainer = NSTextContainer(
            containerSize: NSSize(width: contentSize.width, height: CGFloat.greatestFiniteMagnitude)
        )
        textContainer.widthTracksTextView = true
        layoutManager.addTextContainer(textContainer)

        let textView = ArcaEditorTextView(
            frame: NSRect(origin: .zero, size: contentSize),
            textContainer: textContainer
        )
        textView.minSize = NSSize(width: 0, height: contentSize.height)
        textView.maxSize = NSSize(
            width: CGFloat.greatestFiniteMagnitude,
            height: CGFloat.greatestFiniteMagnitude
        )
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.isRichText = true
        textView.isEditable = isEditable
        textView.isEmbeddedMode = isEmbeddedInBlock
        textView.importsGraphics = false
        textView.allowsUndo = false
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.textContainerInset = isEmbeddedInBlock
            ? NSSize(width: 4, height: 4)
            : NSSize(width: 12, height: 12)
        textView.drawsBackground = !isEmbeddedInBlock
        textView.backgroundColor = isEmbeddedInBlock ? .clear : .textBackgroundColor
        textView.insertionPointColor = .controlAccentColor
        if let font {
            textView.editorFont = font
        }
        textView.onFocusChange = onFocusChange
        textView.onContentMetricsChange = onContentMetricsChange

        scrollView.documentView = textView
        textView.attach(to: document, textId: textId)
        return scrollView
    }

    public func updateNSView(_ scrollView: NSScrollView, context: Context) {
        if let passThrough = scrollView as? ArcaPassThroughScrollView {
            passThrough.forwardsScrollWheel = isEmbeddedInBlock
        }
        scrollView.hasVerticalScroller = !isEmbeddedInBlock
        scrollView.drawsBackground = !isEmbeddedInBlock
        scrollView.backgroundColor = isEmbeddedInBlock ? .clear : .textBackgroundColor
        guard let textView = scrollView.documentView as? ArcaEditorTextView else {
            return
        }
        textView.isEditable = isEditable
        textView.isEmbeddedMode = isEmbeddedInBlock
        textView.drawsBackground = !isEmbeddedInBlock
        textView.backgroundColor = isEmbeddedInBlock ? .clear : .textBackgroundColor
        textView.textContainerInset = isEmbeddedInBlock
            ? NSSize(width: 4, height: 4)
            : NSSize(width: 12, height: 12)
        textView.onFocusChange = onFocusChange
        textView.onContentMetricsChange = onContentMetricsChange
        textView.attach(to: document, textId: textId)
        if let font, textView.editorFont != font {
            textView.editorFont = font
        }
    }

    public static func dismantleNSView(_ scrollView: NSScrollView, coordinator: ()) {
        if let textView = scrollView.documentView as? ArcaEditorTextView {
            textView.detach()
        }
    }

    public func sizeThatFits(
        _ proposal: ProposedViewSize,
        nsView scrollView: NSScrollView,
        context: Context
    ) -> CGSize? {
        guard isEmbeddedInBlock,
              let textView = scrollView.documentView as? ArcaEditorTextView else {
            return nil
        }
        let targetWidth: CGFloat
        if let proposedWidth = proposal.width, proposedWidth.isFinite, proposedWidth > 0 {
            targetWidth = proposedWidth
        } else if scrollView.bounds.width.isFinite, scrollView.bounds.width > 0 {
            targetWidth = scrollView.bounds.width
        } else {
            targetWidth = 400
        }
        let measured = textView.measureEmbeddedLayoutHeight(forWidth: targetWidth)
        return CGSize(width: targetWidth, height: max(minHeight, measured))
    }
}
#endif
