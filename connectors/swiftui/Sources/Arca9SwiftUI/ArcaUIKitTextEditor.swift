#if canImport(UIKit) && !os(macOS)
import os
import SwiftUI
import UIKit

/// UIKit `UITextView` subclass bridged to `ArcaObservableDocument` (`SW3`, `SW5`, `SW6`,
/// `specs/005-text-engine.md`, `specs/006-transactions-commands-patches.md`,
/// `specs/012-native-rendering-sdk.md`).
///
/// Key guarantees:
/// - **Incremental UTF-16 patching**: `NSTextStorage` hydrates once on attachment and updates
///   strictly via incremental `TextInserted`, `TextDeleted`, `MarksChanged`, and `InlineChanged`
///   patches without full-string replacement unless divergence is explicitly counted.
/// - **Real 14-mark & 4-inline (`U+FFFC`) rendering**: delegates to `ArcaRichTextAttributes` so
///   `ArcaInlineAtomAttachment` mounts on the exact 1-UTF-16-unit `U+FFFC` scalar.
/// - **IME `markedTextRange` protection**: uncommitted marked text never emits durable CRDT ops
///   until composition commits atomically.
/// - **Off-main-thread engine isolation**: synchronous UIKit input callbacks enqueue onto
///   `ArcaObservableDocument.enqueueUIEdit` and never call native C ABI directly.
@MainActor
public final class ArcaUIKitEditorTextView: UITextView, UITextViewDelegate {
    static let logger = Logger(subsystem: "dev.arca9.swiftui", category: "uikit-editor")

    public private(set) var document: ArcaObservableDocument?
    public private(set) var boundTextId: ArcaId?
    private var patchObserverId: UInt64?
    public private(set) var isApplyingRuntimePatches: Bool = false

    public var effectiveTextId: ArcaId? {
        boundTextId ?? document?.primaryTextId
    }

    public var onFocusChange: (@MainActor (Bool) -> Void)?

    public private(set) var fullTextReplacementsCount: Int = 0
    public private(set) var lastDivergenceReason: String?
    public private(set) var inputFailureCount: Int = 0
    public private(set) var lastInputFailure: String?
    public private(set) var appliedPatchBatches: Int = 0
    public private(set) var appliedTextPatches: Int = 0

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

    public var editorFont: UIFont = ArcaRichTextAttributes.defaultFont {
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

    public override func layoutSubviews() {
        let prevWidth = lastLayoutWidth
        super.layoutSubviews()
        if isEmbeddedMode, abs(bounds.width - prevWidth) > 0.5 {
            lastLayoutWidth = bounds.width
            notifyEmbeddedMetricsIfNeeded(deferToNextTurn: true)
        }
    }

    private var lastLayoutWidth: CGFloat = 0

    /// Computes actual wrapped layout height for embedded block editors using UIKit's
    /// `sizeThatFits` without relying on character-count heuristics (`M5`).
    public func measureEmbeddedLayoutHeight(forWidth width: CGFloat? = nil) -> CGFloat {
        let targetWidth = (width ?? bounds.width)
        let resolvedWidth = (targetWidth.isFinite && targetWidth > 0) ? targetWidth : 360
        let fitted = sizeThatFits(CGSize(width: resolvedWidth, height: CGFloat.greatestFiniteMagnitude))
        let minLineHeight = ceil(editorFont.lineHeight + textContainerInset.top + textContainerInset.bottom + 2)
        let measured = fitted.height.isFinite ? ceil(fitted.height) : minLineHeight
        return max(minLineHeight, measured)
    }

    private func refreshAttributesForFontChange() {
        guard let doc = document, patchObserverId != nil else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }
        textStorage.beginEditing()
        refreshRichTextAttributes(in: textStorage, document: doc, textId: targetId)
        refreshCommentHighlights(in: textStorage, document: doc, textId: targetId, alreadyRefreshedRichText: true)
        textStorage.endEditing()
        setNeedsDisplay()
        notifyEmbeddedMetricsIfNeeded(deferToNextTurn: true)
    }

    private func notifyEmbeddedMetricsIfNeeded(deferToNextTurn: Bool) {
        guard isEmbeddedMode || onContentMetricsChange != nil else { return }
        let isEmpty = textStorage.length == 0
        let height = measureEmbeddedLayoutHeight()
        invalidateIntrinsicContentSize()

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

    public var hasActiveMarkedText: Bool {
        let docComposing: Bool
        if let doc = document {
            let targetId = boundTextId ?? doc.primaryTextId
            docComposing = doc.imeState(for: targetId).isComposing
        } else {
            docComposing = false
        }
        return activeMarkedOverlayUtf16Range != nil
            || markedTextRange != nil
            || docComposing
    }

    public var activeMarkedRange: NSRange {
        if let overlay = activeMarkedOverlayUtf16Range {
            return overlay
        }
        if let range = markedTextRange {
            let start = offset(from: beginningOfDocument, to: range.start)
            let length = offset(from: range.start, to: range.end)
            return NSRange(location: max(0, start), length: max(0, length))
        }
        return NSRange(location: NSNotFound, length: 0)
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
        textStorage.beginEditing()
        textStorage.replaceCharacters(
            in: NSRange(location: 0, length: textStorage.length),
            with: initialString
        )
        refreshRichTextAttributes(in: textStorage, document: newDocument, textId: targetId)
        refreshCommentHighlights(in: textStorage, document: newDocument, textId: targetId, alreadyRefreshedRichText: true)
        textStorage.endEditing()
        fullTextReplacementsCount += 1

        let selUtf16 = newDocument.selectionUtf16Range(for: targetId)
        selectedRange = clampRange(
            NSRange(location: Int(selUtf16.start), length: Int(selUtf16.len)),
            maxLength: textStorage.length
        )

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
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let currentIME = doc.imeState(for: targetId)
        let wasComposingOverlay = currentIME.isComposing && activeMarkedOverlayUtf16Range != nil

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
        let hasLengthDivergence = !wasComposingOverlay && activeMarkedOverlayUtf16Range == nil && markedTextRange == nil
            && textStorage.length != targetBuffer.totalUtf16Count
        let isEmptyPrimaryPatch = event.patches.isEmpty && targetId == doc.primaryTextId
        if !event.projectionResynchronized && !hasRelevantPatch && !hasLengthDivergence && !isEmptyPrimaryPatch {
            return
        }

        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }

        let savedMarkedText = currentIME.markedText
        let savedMarkedSel = currentIME.selectedRangeWithinMarkedUtf16

        if wasComposingOverlay {
            removeMarkedOverlayFromStorage(textStorage)
        }

        textStorage.beginEditing()
        var divergence: String? = event.projectionResynchronized
            ? "the document resynchronized its projections"
            : nil
        var needsRichTextRefresh = event.projectionResynchronized
        var textModified = false

        patchLoop: for patch in event.patches where divergence == nil {
            switch patch {
            case .textInserted(let textId, let range, let insertedText):
                guard textId == targetId else { continue }
                guard let location = Self.utf16Range(range, fitting: textStorage, insertion: true) else {
                    divergence = "TextInserted \(range) outside editor storage of UTF-16 length \(textStorage.length)"
                    break patchLoop
                }
                textStorage.replaceCharacters(in: NSRange(location: location.location, length: 0), with: insertedText)
                applyBaseTypingAttributes(
                    in: NSRange(location: location.location, length: (insertedText as NSString).length)
                )
                appliedTextPatches += 1
                textModified = true

            case .textDeleted(let textId, let range):
                guard textId == targetId else { continue }
                guard let target = Self.utf16Range(range, fitting: textStorage, insertion: false) else {
                    divergence = "TextDeleted \(range) outside editor storage of UTF-16 length \(textStorage.length)"
                    break patchLoop
                }
                textStorage.replaceCharacters(in: target, with: "")
                appliedTextPatches += 1
                textModified = true

            case .marksChanged(let textId, let range):
                guard textId == targetId else { continue }
                guard Self.utf16Range(range, fitting: textStorage, insertion: false) != nil else {
                    divergence = "MarksChanged \(range) outside editor storage of UTF-16 length \(textStorage.length)"
                    break patchLoop
                }
                needsRichTextRefresh = true

            case .inlineChanged(let textId, let range):
                guard textId == targetId else { continue }
                guard Self.utf16Range(range, fitting: textStorage, insertion: false) != nil
                    || range.start <= UInt64(textStorage.length) else {
                    divergence = "InlineChanged \(range) outside editor storage of UTF-16 length \(textStorage.length)"
                    break patchLoop
                }
                needsRichTextRefresh = true

            default:
                break
            }
        }

        if divergence == nil, !wasComposingOverlay, activeMarkedOverlayUtf16Range == nil, markedTextRange == nil,
           textStorage.length != targetBuffer.totalUtf16Count {
            divergence = "editor storage UTF-16 length \(textStorage.length) differs from the document's \(targetBuffer.totalUtf16Count)"
        }
        if let divergence {
            replaceStorageAfterDivergence(textStorage, document: doc, textId: targetId, reason: divergence)
            needsRichTextRefresh = true
        }
        if !needsRichTextRefresh, textModified, let proj = doc.text(id: targetId),
           !proj.marks.isEmpty || !proj.inlines.isEmpty {
            needsRichTextRefresh = true
        }
        if needsRichTextRefresh {
            refreshRichTextAttributes(in: textStorage, document: doc, textId: targetId)
        }
        refreshCommentHighlights(in: textStorage, document: doc, textId: targetId, alreadyRefreshedRichText: needsRichTextRefresh)
        textStorage.endEditing()

        appliedPatchBatches += 1

        if wasComposingOverlay, let resolvedImeScalar = doc.imeState(for: targetId).replacementScalarRange {
            let remappedUtf16 = targetBuffer.scalarRangeToUtf16Range(resolvedImeScalar)
            let nsTarget = clampRange(
                NSRange(location: Int(remappedUtf16.start), length: Int(remappedUtf16.len)),
                maxLength: textStorage.length
            )
            installMarkedOverlayInStorage(
                textStorage,
                markedText: savedMarkedText,
                replacementUtf16Range: nsTarget,
                selectedWithinMarked: savedMarkedSel
            )
        } else if markedTextRange == nil {
            let resolvedUtf16 = event.resolvedSelectionUtf16Range(for: targetId)
                ?? (targetId == doc.primaryTextId ? event.resolvedSelectionUtf16Range : doc.selectionUtf16Range(for: targetId))
            let targetSel = clampRange(
                NSRange(
                    location: Int(resolvedUtf16.start),
                    length: Int(resolvedUtf16.len)
                ),
                maxLength: textStorage.length
            )
            if selectedRange != targetSel {
                selectedRange = targetSel
            }
        }
        notifyEmbeddedMetricsIfNeeded(deferToNextTurn: false)
    }

    // MARK: - UITextInput & Keyboard Input Overrides

    public override func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
        guard let doc = document else {
            super.setMarkedText(markedText, selectedRange: selectedRange)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        let targetBuffer = doc.textBuffer(for: targetId)
        let currentIME = doc.imeState(for: targetId)
        let markedString = markedText ?? ""

        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }

        if activeMarkedOverlayUtf16Range != nil {
            removeMarkedOverlayFromStorage(textStorage)
        }

        let targetUtf16Range: NSRange
        if let existingScalar = currentIME.replacementScalarRange, currentIME.isComposing {
            let u16 = targetBuffer.scalarRangeToUtf16Range(existingScalar)
            targetUtf16Range = clampRange(
                NSRange(location: Int(u16.start), length: Int(u16.len)),
                maxLength: textStorage.length
            )
        } else {
            targetUtf16Range = clampRange(self.selectedRange, maxLength: textStorage.length)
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
            self.selectedRange = NSRange(location: targetUtf16Range.location, length: 0)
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
            textStorage,
            markedText: markedString,
            replacementUtf16Range: targetUtf16Range,
            selectedWithinMarked: selectedWithin
        )
    }

    public override func unmarkText() {
        guard let doc = document else {
            super.unmarkText()
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(textStorage)
            if markedTextRange != nil {
                super.unmarkText()
            }
            isApplyingRuntimePatches = false

            enqueueInput("commitIMEComposition", on: doc) { document in
                _ = try await document.commitIMEComposition(textId: targetId, committedText: nil)
            }
            return
        }
        if let nativeMarked = markedTextRange {
            let committedText = self.text(in: nativeMarked) ?? ""
            let start = offset(from: beginningOfDocument, to: nativeMarked.start)
            let length = offset(from: nativeMarked.start, to: nativeMarked.end)
            let nativeRange = clampRange(NSRange(location: max(0, start), length: max(0, length)), maxLength: textStorage.length)
            isApplyingRuntimePatches = true
            super.unmarkText()
            if nativeRange.length > 0 {
                textStorage.beginEditing()
                textStorage.replaceCharacters(in: nativeRange, with: "")
                textStorage.endEditing()
            }
            isApplyingRuntimePatches = false
            if !committedText.isEmpty {
                let targetUtf16 = ArcaUtf16Range(start: UInt64(nativeRange.location), len: 0)
                enqueueInput("commitNativeMarkedText", on: doc) { document in
                    try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
                    _ = try await document.insertTextAtSelection(textId: targetId, committedText)
                }
            }
        }
    }

    public override func insertText(_ text: String) {
        guard let doc = document else {
            super.insertText(text)
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(textStorage)
            isApplyingRuntimePatches = false
            enqueueInput("commitIMEComposition", on: doc) { document in
                _ = try await document.commitIMEComposition(textId: targetId, committedText: text)
            }
            return
        }

        let explicitReplacement: ArcaUtf16Range?
        if pendingEditCount == 0 {
            let clamped = clampRange(self.selectedRange, maxLength: textStorage.length)
            let viewUtf16 = ArcaUtf16Range(
                start: UInt64(clamped.location),
                len: UInt64(clamped.length)
            )
            explicitReplacement = (viewUtf16 != doc.selectionUtf16Range(for: targetId)) ? viewUtf16 : nil
        } else {
            explicitReplacement = nil
        }

        let docSelection = doc.selectionScalarRange(for: targetId)
        let hasReplacementLen = (explicitReplacement?.len ?? 0) > 0
            || (explicitReplacement == nil && docSelection.end > docSelection.start)
        guard !text.isEmpty || hasReplacementLen else {
            return
        }

        enqueueInput("insertTextAtSelection", on: doc) { document in
            if let targetUtf16 = explicitReplacement {
                try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
            }
            _ = try await document.insertTextAtSelection(textId: targetId, text)
        }
    }

    public override func deleteBackward() {
        guard let doc = document else {
            super.deleteBackward()
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(textStorage)
            isApplyingRuntimePatches = false
            doc.cancelIMEComposition(textId: targetId)
            return
        }
        let explicitSel: ArcaUtf16Range?
        if pendingEditCount == 0 {
            let clamped = clampRange(self.selectedRange, maxLength: textStorage.length)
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

    // MARK: - UITextViewDelegate

    public func textViewDidBeginEditing(_ textView: UITextView) {
        onFocusChange?(true)
    }

    public func textViewDidEndEditing(_ textView: UITextView) {
        onFocusChange?(false)
    }

    public func textView(
        _ textView: UITextView,
        shouldChangeTextIn range: NSRange,
        replacementText text: String
    ) -> Bool {
        if isApplyingRuntimePatches || document == nil {
            return true
        }
        guard let doc = document else { return true }
        let targetId = boundTextId ?? doc.primaryTextId

        // Handle active IME composition cleanly: never let UIKit mutate storage directly on final commit.
        if let nativeMarked = markedTextRange {
            let start = offset(from: beginningOfDocument, to: nativeMarked.start)
            let length = offset(from: nativeMarked.start, to: nativeMarked.end)
            let markedNSRange = clampRange(NSRange(location: max(0, start), length: max(0, length)), maxLength: textStorage.length)
            isApplyingRuntimePatches = true
            super.unmarkText()
            if activeMarkedOverlayUtf16Range != nil {
                removeMarkedOverlayFromStorage(textStorage)
            } else if markedNSRange.length > 0 {
                textStorage.beginEditing()
                textStorage.replaceCharacters(in: markedNSRange, with: "")
                textStorage.endEditing()
            }
            isApplyingRuntimePatches = false
            if doc.imeState(for: targetId).isComposing {
                enqueueInput("commitIMEComposition", on: doc) { document in
                    _ = try await document.commitIMEComposition(textId: targetId, committedText: text)
                }
            } else if !text.isEmpty {
                let targetUtf16 = ArcaUtf16Range(start: UInt64(markedNSRange.location), len: 0)
                enqueueInput("commitNativeIME", on: doc) { document in
                    try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
                    _ = try await document.insertTextAtSelection(textId: targetId, text)
                }
            }
            return false
        }
        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(textStorage)
            isApplyingRuntimePatches = false
            enqueueInput("commitIMEComposition", on: doc) { document in
                _ = try await document.commitIMEComposition(textId: targetId, committedText: text)
            }
            return false
        }

        let clamped = clampRange(range, maxLength: textStorage.length)
        if text.isEmpty && clamped.length == 0 {
            return false
        }

        let explicitSelection: ArcaUtf16Range?
        if pendingEditCount == 0 {
            let targetUtf16 = ArcaUtf16Range(
                start: UInt64(clamped.location),
                len: UInt64(clamped.length)
            )
            explicitSelection = (targetUtf16 != doc.selectionUtf16Range(for: targetId)) ? targetUtf16 : nil
        } else {
            explicitSelection = nil
        }

        if text.isEmpty && clamped.length > 0 {
            enqueueInput("deleteRange", on: doc) { document in
                if let targetUtf16 = explicitSelection {
                    try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
                }
                _ = try await document.deleteBackwardByGrapheme(textId: targetId)
            }
        } else {
            enqueueInput("insertTextAtSelection", on: doc) { document in
                if let targetUtf16 = explicitSelection {
                    try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
                }
                _ = try await document.insertTextAtSelection(textId: targetId, text)
            }
        }
        return false
    }

    public func textViewDidChange(_ textView: UITextView) {
        guard !isApplyingRuntimePatches, let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        if let marked = markedTextRange {
            let markedString = self.text(in: marked) ?? ""
            let start = offset(from: beginningOfDocument, to: marked.start)
            let scalarStart = doc.textBuffer(for: targetId).utf16OffsetToScalarIndex(max(0, start))
            let replacement = ArcaScalarRange(start: scalarStart, end: scalarStart)
            enqueueInput("beginOrUpdateIMEComposition", on: doc) { document in
                try await document.beginOrUpdateIMEComposition(
                    textId: targetId,
                    markedText: markedString,
                    replacementScalarRange: replacement,
                    selectedRangeWithinMarkedUtf16: ArcaUtf16Range(start: UInt64(markedString.utf16.count), len: 0)
                )
            }
        }
    }

    public func textViewDidChangeSelection(_ textView: UITextView) {
        guard !isApplyingRuntimePatches,
              let doc = document,
              activeMarkedOverlayUtf16Range == nil,
              markedTextRange == nil else {
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        guard !doc.imeState(for: targetId).isComposing else {
            return
        }
        let nsSel = selectedRange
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
                    "uikit editor input failure #\(self.inputFailureCount): \(operation, privacy: .public): \(String(describing: error), privacy: .public)"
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

    static func utf16Range(_ range: ArcaUtf16Range, fitting storage: NSTextStorage, insertion: Bool) -> NSRange? {
        guard let location = Int(exactly: range.start),
              let length = Int(exactly: insertion ? 0 : range.len),
              location <= storage.length,
              length <= storage.length - location else {
            return nil
        }
        return NSRange(location: location, length: length)
    }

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
        Self.logger.error("uikit editor full-text replacement #\(self.fullTextReplacementsCount): \(reason, privacy: .public)")
    }

    private func applyBaseTypingAttributes(in range: NSRange) {
        guard range.length > 0, range.location >= 0, range.location + range.length <= textStorage.length else {
            return
        }
        textStorage.addAttributes(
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
        let highlightColor = UIColor.systemYellow.withAlphaComponent(0.28)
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
                .underlineColor: UIColor.tintColor,
            ],
            range: overlayRange
        )
        storage.endEditing()

        activeMarkedOverlayUtf16Range = overlayRange
        let selOffset = Int(selectedWithinMarked?.start ?? UInt64(overlayRange.length))
        let selLen = Int(selectedWithinMarked?.len ?? 0)
        selectedRange = clampRange(
            NSRange(location: overlayRange.location + selOffset, length: selLen),
            maxLength: storage.length
        )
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
}

/// SwiftUI `UIViewRepresentable` embedding `ArcaUIKitEditorTextView` on iOS 26 (`SW3`).
@MainActor
public struct ArcaNativeTextEditor: UIViewRepresentable {
    public var document: ArcaObservableDocument
    public var textId: ArcaId?
    public var font: UIFont?
    public var isEditable: Bool
    public var isEmbeddedInBlock: Bool
    public var minHeight: CGFloat
    public var onFocusChange: (@MainActor (Bool) -> Void)?
    public var onContentMetricsChange: (@MainActor (CGFloat, Bool) -> Void)?

    public init(
        document: ArcaObservableDocument,
        textId: ArcaId? = nil,
        font: UIFont? = nil,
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

    public func makeUIView(context: Context) -> ArcaUIKitEditorTextView {
        let textView = ArcaUIKitEditorTextView()
        textView.backgroundColor = isEmbeddedInBlock ? .clear : .systemBackground
        textView.isScrollEnabled = !isEmbeddedInBlock
        textView.isEmbeddedMode = isEmbeddedInBlock
        textView.autocorrectionType = .no
        textView.autocapitalizationType = .none
        textView.smartQuotesType = .no
        textView.smartDashesType = .no
        textView.smartInsertDeleteType = .no
        textView.isEditable = isEditable
        textView.textContainerInset = isEmbeddedInBlock
            ? UIEdgeInsets(top: 4, left: 4, bottom: 4, right: 4)
            : UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
        if let font {
            textView.editorFont = font
        }
        textView.onFocusChange = onFocusChange
        textView.onContentMetricsChange = onContentMetricsChange
        textView.attach(to: document, textId: textId)
        return textView
    }

    public func updateUIView(_ textView: ArcaUIKitEditorTextView, context: Context) {
        textView.isEditable = isEditable
        textView.isScrollEnabled = !isEmbeddedInBlock
        textView.isEmbeddedMode = isEmbeddedInBlock
        textView.backgroundColor = isEmbeddedInBlock ? .clear : .systemBackground
        textView.textContainerInset = isEmbeddedInBlock
            ? UIEdgeInsets(top: 4, left: 4, bottom: 4, right: 4)
            : UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
        textView.onFocusChange = onFocusChange
        textView.onContentMetricsChange = onContentMetricsChange
        textView.attach(to: document, textId: textId)
        if let font, textView.editorFont != font {
            textView.editorFont = font
        }
    }

    public static func dismantleUIView(_ textView: ArcaUIKitEditorTextView, coordinator: ()) {
        textView.detach()
    }

    public func sizeThatFits(
        _ proposal: ProposedViewSize,
        uiView textView: ArcaUIKitEditorTextView,
        context: Context
    ) -> CGSize? {
        guard isEmbeddedInBlock else { return nil }
        let targetWidth: CGFloat
        if let proposedWidth = proposal.width, proposedWidth.isFinite, proposedWidth > 0 {
            targetWidth = proposedWidth
        } else if textView.bounds.width.isFinite, textView.bounds.width > 0 {
            targetWidth = textView.bounds.width
        } else {
            targetWidth = 360
        }
        let measured = textView.measureEmbeddedLayoutHeight(forWidth: targetWidth)
        return CGSize(width: targetWidth, height: max(minHeight, measured))
    }
}
#endif
