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

    private let presenceOverlay = ArcaPresenceOverlay()

    func bindPresence(_ session: ArcaPresenceSession?, reduceMotion: Bool) {
        guard let document, let id = effectiveTextId, let session,
              document.documentId == session.documentId, document.scopeId == session.scopeId else {
            presenceOverlay.detach()
            return
        }
        let changed = presenceOverlay.session !== session
        presenceOverlay.bind(
            session, textId: id, to: self, buffer: document.textBuffer(for: id), reduceMotion: reduceMotion
        )
        if changed, isFirstResponder { document.shareSelection(for: id, with: session) }
    }

    private func refreshPresence() {
        if presenceOverlay.session != nil, let document, let id = effectiveTextId {
            presenceOverlay.refresh(self, buffer: document.textBuffer(for: id))
        }
    }

    public private(set) var document: ArcaObservableDocument?
    public private(set) var boundTextId: ArcaId?
    public private(set) var boundBlockId: ArcaId?
    public weak var editorController: ArcaEditorController?
    public var blockActions: ArcaBlockActions = .none
    public weak var blockDataSource: (any ArcaBlockDataSource)?
    nonisolated(unsafe) private var controllerUnregister: (@MainActor @Sendable () -> Void)?
    private var suppressedTriggerOffset: Int?
    private var patchObserverId: UInt64?
    public private(set) var isApplyingRuntimePatches: Bool = false

    public var effectiveTextId: ArcaId? {
        boundTextId ?? document?.primaryTextId
    }

    private var isBlockBound: Bool {
        boundBlockId != nil
    }

    private var resolvedDataSource: (any ArcaBlockDataSource)? {
        blockDataSource ?? editorController?.activeDataSource ?? document
    }

    private var effectiveActions: ArcaBlockActions {
        let ctrl = editorController?.actions
        return ArcaBlockActions(
            onSelectHeading: blockActions.onSelectHeading ?? ctrl?.onSelectHeading,
            onActivateLink: blockActions.onActivateLink ?? ctrl?.onActivateLink,
            onActivateMention: blockActions.onActivateMention ?? ctrl?.onActivateMention,
            onActivateFootnote: blockActions.onActivateFootnote ?? ctrl?.onActivateFootnote,
            onOpenMedia: blockActions.onOpenMedia ?? ctrl?.onOpenMedia,
            resolveBlobURL: blockActions.resolveBlobURL ?? ctrl?.resolveBlobURL,
            onSelectionChange: blockActions.onSelectionChange ?? ctrl?.onSelectionChange,
            onSlashTrigger: blockActions.onSlashTrigger ?? ctrl?.onSlashTrigger,
            onMentionTrigger: blockActions.onMentionTrigger ?? ctrl?.onMentionTrigger,
            onPasteFiles: blockActions.onPasteFiles ?? ctrl?.onPasteFiles,
            onPasteUrl: blockActions.onPasteUrl ?? ctrl?.onPasteUrl,
            onBeforeBlockDelete: blockActions.onBeforeBlockDelete ?? ctrl?.onBeforeBlockDelete,
            resolveAssetURL: blockActions.resolveAssetURL ?? ctrl?.resolveAssetURL,
            mediaUrlPolicy: blockActions.mediaUrlPolicy ?? ctrl?.mediaUrlPolicy
        )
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

    public var blockTextAlignment: TextAlignment = .leading {
        didSet {
            guard blockTextAlignment != oldValue else { return }
            self.textAlignment = Self.nsTextAlignment(for: blockTextAlignment)
            refreshAttributesForFontChange()
        }
    }

    public var footnoteIndex: ArcaFootnoteIndex = ArcaFootnoteIndex() {
        didSet {
            guard footnoteIndex != oldValue else { return }
            refreshAttributesForFontChange()
        }
    }

    internal static func nsTextAlignment(for alignment: TextAlignment) -> NSTextAlignment {
        switch alignment {
        case .leading: return .natural
        case .center: return .center
        case .trailing: return .right
        }
    }

    deinit {
        if let unregister = controllerUnregister {
            Task { @MainActor in
                unregister()
            }
        }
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
        refreshPresence()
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

    public func attach(
        to newDocument: ArcaObservableDocument,
        textId: ArcaId? = nil,
        blockId: ArcaId? = nil,
        editorController: ArcaEditorController? = nil,
        blockActions: ArcaBlockActions = .none,
        blockDataSource: (any ArcaBlockDataSource)? = nil
    ) {
        if document === newDocument, boundTextId == textId, patchObserverId != nil {
            let needsReregister = (self.boundBlockId != blockId) || (self.editorController !== editorController)
            self.boundBlockId = blockId
            self.blockActions = blockActions
            self.blockDataSource = blockDataSource
            if needsReregister {
                controllerUnregister?()
                controllerUnregister = nil
                self.editorController = editorController
                registerWithControllerIfNeeded(textId: textId ?? newDocument.primaryTextId)
            }
            return
        }
        detach()
        self.document = newDocument
        self.boundTextId = textId
        self.boundBlockId = blockId
        self.editorController = editorController
        self.blockActions = blockActions
        self.blockDataSource = blockDataSource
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
        registerWithControllerIfNeeded(textId: targetId)
        notifyEmbeddedMetricsIfNeeded(deferToNextTurn: true)
    }

    public func detach() {
        presenceOverlay.detach()
        controllerUnregister?()
        controllerUnregister = nil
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
        boundBlockId = nil
        editorController = nil
        blockDataSource = nil
        suppressedTriggerOffset = nil
        if delegate === self {
            delegate = nil
        }
        activeMarkedOverlayUtf16Range = nil
        preMarkedReplacementUtf16Range = nil
        preMarkedUnderlyingText = ""
        lastReportedHeight = nil
        lastReportedIsEmpty = nil
    }

    /// Caret targets take keyboard focus. A find selection does not, so the find field keeps the keyboard.
    private static func focusRange(
        for target: ArcaCaretTarget,
        utf16Length: Int
    ) -> (offset: Int, length: Int, claimsKeyboard: Bool) {
        switch target {
        case .start:
            return (0, 0, true)
        case .end:
            return (utf16Length, 0, true)
        case .offset(let requested):
            return (max(0, min(utf16Length, requested)), 0, true)
        case .selection(let location, let requestedLength):
            let offset = max(0, min(utf16Length, location))
            let length = max(0, min(max(0, requestedLength), utf16Length - offset))
            return (offset, length, false)
        }
    }

    private func registerWithControllerIfNeeded(textId: ArcaId) {
        guard let controller = editorController else { return }
        let handle = ArcaMountedEditorHandle(
            blockId: boundBlockId,
            textId: textId,
            focusAt: { [weak self] target in
                guard let self else { return false }
                let len = self.textStorage.length
                let (offset, selectionLength, claimsKeyboard) = Self.focusRange(for: target, utf16Length: len)
                let range = NSRange(location: offset, length: selectionLength)
                if claimsKeyboard {
                    _ = self.becomeFirstResponder()
                }
                self.selectedRange = range
                if !claimsKeyboard {
                    self.scrollRangeToVisible(range)
                }
                if let doc = self.document {
                    let utf16Sel = ArcaUtf16Range(start: UInt64(offset), len: UInt64(selectionLength))
                    self.enqueueInput("focusSelect", on: doc) { [weak self] document in
                        try await document.updateSelection(textId: textId, utf16Range: utf16Sel)
                        self?.publishSelectionStateAndTriggers()
                    }
                }
                return true
            },
            toggleMark: { [weak self] key, value, boundary in
                guard let self, let doc = self.document else { return false }
                let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
                let normalizedVal = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
                let resolvedBoundary = boundary ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                _ = try await doc.toggleMarkAtSelection(
                    textId: textId,
                    key: canonicalKey,
                    value: normalizedVal,
                    boundary: resolvedBoundary
                )
                self.publishSelectionStateAndTriggers()
                return doc.activeMarksSnapshot(for: textId).isActive(canonicalKey)
            },
            setMark: { [weak self] key, value, boundary in
                guard let self, let doc = self.document else { return }
                let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
                let normalizedVal = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
                let resolvedBoundary = boundary ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                _ = try await doc.setMarkAtSelection(
                    textId: textId,
                    key: canonicalKey,
                    value: normalizedVal,
                    boundary: resolvedBoundary
                )
                self.publishSelectionStateAndTriggers()
            },
            clearMark: { [weak self] key, boundary in
                guard let self, let doc = self.document else { return }
                let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
                let resolvedBoundary = boundary ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
                _ = try await doc.clearMarkAtSelection(
                    textId: textId,
                    key: canonicalKey,
                    boundary: resolvedBoundary
                )
                self.publishSelectionStateAndTriggers()
            },
            dismissTriggers: { [weak self] in
                self?.dismissActiveTriggers()
            }
        )
        controllerUnregister = controller.registerEditor(handle)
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
        if isFirstResponder {
            publishSelectionStateAndTriggers(localActivity: !event.isRemote)
        }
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

    // MARK: - Hardware Keyboard Shortcuts (iOS / iPadOS 26)

    private var hasActiveTriggerOnSelf: Bool {
        guard let targetId = effectiveTextId else { return false }
        if let controller = editorController {
            return controller.slashTrigger?.textId == targetId || controller.mentionTrigger?.textId == targetId
        }
        return false
    }

    public override var keyCommands: [UIKeyCommand]? {
        var commands = super.keyCommands ?? []
        let markCmds: [(String, UIKeyModifierFlags, Selector, String)] = [
            ("b", .command, #selector(arcaHandleToggleBold), "Bold"),
            ("i", .command, #selector(arcaHandleToggleItalic), "Italic"),
            ("u", .command, #selector(arcaHandleToggleUnderline), "Underline"),
            ("e", .command, #selector(arcaHandleToggleCode), "Code"),
            ("`", .command, #selector(arcaHandleToggleCode), "Inline Code"),
            ("s", [.command, .shift], #selector(arcaHandleToggleStrikethrough), "Strikethrough"),
            ("x", [.command, .shift], #selector(arcaHandleToggleStrikethrough), "Strikethrough"),
        ]
        for (input, flags, action, title) in markCmds {
            let cmd = UIKeyCommand(input: input, modifierFlags: flags, action: action)
            cmd.discoverabilityTitle = title
            cmd.wantsPriorityOverSystemBehavior = true
            commands.append(cmd)
        }
        if isBlockBound {
            var blockCmds: [(String, UIKeyModifierFlags, Selector)] = [
                ("\r", .shift, #selector(arcaHandleSoftNewline)),
                ("\r", .command, #selector(arcaHandleForceExitBlock)),
                ("\t", [], #selector(arcaHandleIndentBlock)),
                ("\t", .shift, #selector(arcaHandleOutdentBlock)),
                (UIKeyCommand.inputUpArrow, .alternate, #selector(arcaHandleMoveBlockUp)),
                (UIKeyCommand.inputDownArrow, .alternate, #selector(arcaHandleMoveBlockDown)),
            ]
            if hasActiveTriggerOnSelf {
                blockCmds.append((UIKeyCommand.inputEscape, [], #selector(arcaHandleDismissTriggers)))
            }
            for (input, flags, action) in blockCmds {
                let cmd = UIKeyCommand(input: input, modifierFlags: flags, action: action)
                cmd.wantsPriorityOverSystemBehavior = true
                commands.append(cmd)
            }
        }
        return commands
    }

    public override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(arcaHandleDismissTriggers) {
            return isBlockBound && hasActiveTriggerOnSelf
        }
        return super.canPerformAction(action, withSender: sender)
    }

    public override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if isBlockBound, document != nil, markedTextRange == nil, activeMarkedOverlayUtf16Range == nil {
            for press in presses {
                if let key = press.key,
                   handleHardwareArrowKey(key.keyCode, modifierFlags: key.modifierFlags) {
                    return
                }
            }
        }
        super.pressesBegan(presses, with: event)
    }

    /// Evaluates an unmodified hardware arrow key at block boundaries and transfers focus
    /// across adjacent editable blocks via `ArcaEditorController`. Returns `true` if handled.
    @discardableResult
    public func handleHardwareArrowKey(
        _ keyCode: UIKeyboardHIDUsage,
        modifierFlags: UIKeyModifierFlags = []
    ) -> Bool {
        guard isBlockBound,
              document != nil,
              markedTextRange == nil,
              activeMarkedOverlayUtf16Range == nil else {
            return false
        }
        let relevantMods = modifierFlags.intersection([.command, .shift, .alternate, .control])
        guard relevantMods.isEmpty else { return false }

        let sel = clampRange(selectedRange, maxLength: textStorage.length)
        guard sel.length == 0 else { return false }

        switch keyCode {
        case .keyboardLeftArrow:
            if sel.location == 0 {
                return performCrossBlockNavigation(direction: -1, caret: .end)
            }
        case .keyboardRightArrow:
            if sel.location >= textStorage.length {
                return performCrossBlockNavigation(direction: 1, caret: .start)
            }
        case .keyboardUpArrow:
            if isCaretOnFirstVisualLine(offset: sel.location) {
                return performCrossBlockNavigation(direction: -1, caret: .end)
            }
        case .keyboardDownArrow:
            if isCaretOnLastVisualLine(offset: sel.location) {
                return performCrossBlockNavigation(direction: 1, caret: .start)
            }
        default:
            break
        }
        return false
    }

    private func isCaretOnFirstVisualLine(offset: Int) -> Bool {
        let total = textStorage.length
        guard total > 0 else { return true }
        if offset == 0 { return true }
        if window != nil,
           let curPos = position(from: beginningOfDocument, offset: min(offset, total)) {
            let curRect = caretRect(for: curPos)
            let startRect = caretRect(for: beginningOfDocument)
            if curRect.minY.isFinite && startRect.minY.isFinite && !curRect.isNull && !startRect.isNull && curRect.height > 0 {
                return abs(curRect.minY - startRect.minY) < 2.0
            }
        }
        let prefix = (textStorage.string as NSString).substring(to: min(offset, total))
        return !prefix.contains("\n")
    }

    private func isCaretOnLastVisualLine(offset: Int) -> Bool {
        let total = textStorage.length
        guard total > 0 else { return true }
        if offset >= total { return true }
        if window != nil,
           let curPos = position(from: beginningOfDocument, offset: min(offset, total)) {
            let curRect = caretRect(for: curPos)
            let endRect = caretRect(for: endOfDocument)
            if curRect.minY.isFinite && endRect.minY.isFinite && !curRect.isNull && !endRect.isNull && curRect.height > 0 {
                return abs(curRect.minY - endRect.minY) < 2.0
            }
        }
        let suffix = (textStorage.string as NSString).substring(from: min(offset, total))
        return !suffix.contains("\n")
    }

    @objc private func arcaHandleToggleBold() { toggleFormattingMark("core.bold") }
    @objc private func arcaHandleToggleItalic() { toggleFormattingMark("core.italic") }
    @objc private func arcaHandleToggleUnderline() { toggleFormattingMark("core.underline") }
    @objc private func arcaHandleToggleCode() { toggleFormattingMark("core.code") }
    @objc private func arcaHandleToggleStrikethrough() { toggleFormattingMark("core.strikethrough") }
    @objc private func arcaHandleSoftNewline() { performBlockReturn(shiftPressed: true, commandPressed: false) }
    @objc private func arcaHandleForceExitBlock() { performBlockReturn(shiftPressed: false, commandPressed: true) }
    @objc private func arcaHandleIndentBlock() { performBlockTab(isShift: false) }
    @objc private func arcaHandleOutdentBlock() { performBlockTab(isShift: true) }
    @objc private func arcaHandleMoveBlockUp() { performBlockMoveByDelta(-1) }
    @objc private func arcaHandleMoveBlockDown() { performBlockMoveByDelta(1) }
    @objc internal func arcaHandleDismissTriggers() { dismissActiveTriggers() }

    public func toggleFormattingMark(
        _ key: String,
        value: ArcaMarkValue? = nil,
        boundary: ArcaMarkBoundaryMode? = nil
    ) {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let canonicalKey = ArcaEditorCommands.normalizeMarkKey(key)
        let normalizedVal = ArcaEditorCommands.normalizeMarkValue(key: canonicalKey, value: value)
        let resolvedBoundary = boundary ?? ArcaEditorCommands.defaultMarkBoundaryMode(for: canonicalKey)
        let explicitSel = pendingViewSelectionIfDiverged(doc: doc, textId: targetId)

        enqueueInput("toggleMark.\(canonicalKey)", on: doc) { [weak self] document in
            if let sel = explicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: sel)
            }
            _ = try await document.toggleMarkAtSelection(
                textId: targetId,
                key: canonicalKey,
                value: normalizedVal,
                boundary: resolvedBoundary
            )
            self?.publishSelectionStateAndTriggers()
        }
    }

    public func performBlockReturn(
        shiftPressed: Bool = false,
        commandPressed: Bool = false,
        explicitSelection: ArcaUtf16Range? = nil
    ) {
        guard let doc = document else { return }
        guard isBlockBound, let bid = boundBlockId, let ds = resolvedDataSource else {
            insertPlainTextIgnoringBlockShortcuts("\n")
            return
        }
        if shiftPressed {
            insertPlainTextIgnoringBlockShortcuts("\n")
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        let resolvedExplicitSel = explicitSelection ?? pendingViewSelectionIfDiverged(doc: doc, textId: targetId)
        enqueueInput("splitBlock", on: doc) { [weak self] document in
            if let sel = resolvedExplicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: sel)
            }
            var curSel = document.selectionUtf16Range(for: targetId)
            if curSel.len > 0 {
                _ = try await document.deleteBackwardByGrapheme(textId: targetId)
                curSel = document.selectionUtf16Range(for: targetId)
            }
            let res = try await ds.splitBlock(
                blockId: bid,
                splitUtf16Offset: Int(curSel.start),
                forceParagraphExit: commandPressed
            )
            self?.dismissActiveTriggers()
            if res.action == .newline {
                if let focusTextId = res.focusTextId {
                    let sel = ArcaUtf16Range(start: UInt64(res.focusUtf16Offset), len: 0)
                    try await document.updateSelection(textId: focusTextId, utf16Range: sel)
                }
                self?.publishSelectionStateAndTriggers()
            } else if let focusTextId = res.focusTextId {
                self?.editorController?.focusText(textId: focusTextId, utf16Offset: res.focusUtf16Offset)
            } else {
                self?.editorController?.focusBlock(blockId: res.focusBlockId, utf16Offset: res.focusUtf16Offset)
            }
        }
    }

    public func performBlockTab(isShift: Bool = false) {
        guard let doc = document else { return }
        guard isBlockBound, let bid = boundBlockId, let ds = resolvedDataSource else {
            if !isShift {
                insertPlainTextIgnoringBlockShortcuts("    ")
            }
            return
        }
        let block = doc.untrackedBlockSnapshot(id: bid)
        if block?.typeId == "core.code-block" || block?.typeId == "core.equation" {
            if !isShift {
                insertPlainTextIgnoringBlockShortcuts("\t")
            }
            return
        }
        let delta = isShift ? -1 : 1
        enqueueInput("indentBlock", on: doc) { _ in
            _ = try await ds.indentBlock(blockId: bid, delta: delta)
        }
    }

    public func performBlockMoveByDelta(_ delta: Int) {
        guard let doc = document, isBlockBound, let bid = boundBlockId, let ds = resolvedDataSource else {
            return
        }
        enqueueInput("moveBlockByDelta", on: doc) { _ in
            _ = try await ds.moveBlockByDelta(blockId: bid, delta: delta)
        }
    }

    private func performMergeWithPreviousInsideQueue(
        document: ArcaObservableDocument,
        blockId: ArcaId,
        dataSource: any ArcaBlockDataSource,
        actions: ArcaBlockActions
    ) async throws {
        if ArcaBlockEditorBehavior.wouldMergeTombstoneBlock(blockId: blockId, in: dataSource),
           let guardFn = actions.onBeforeBlockDelete,
           !guardFn(blockId) {
            return
        }
        let res = try await dataSource.mergeWithPreviousBlock(blockId: blockId)
        guard res.action != .noop else { return }
        dismissActiveTriggers()
        if let targetTextId = res.targetTextId {
            let targetUtf16 = ArcaUtf16Range(start: UInt64(res.joinUtf16Offset), len: 0)
            try await document.updateSelection(textId: targetTextId, utf16Range: targetUtf16)
            editorController?.focusText(textId: targetTextId, utf16Offset: res.joinUtf16Offset)
        } else {
            editorController?.focusBlock(blockId: res.targetBlockId, utf16Offset: res.joinUtf16Offset)
        }
    }

    public func performBlockBackspaceAtStart() {
        guard let doc = document, isBlockBound, let bid = boundBlockId, let ds = resolvedDataSource else {
            return
        }
        let actions = effectiveActions
        enqueueInput("mergeWithPreviousBlock", on: doc) { [weak self] document in
            try await self?.performMergeWithPreviousInsideQueue(
                document: document,
                blockId: bid,
                dataSource: ds,
                actions: actions
            )
        }
    }

    @discardableResult
    public func performCrossBlockNavigation(direction: Int, caret: ArcaCaretTarget) -> Bool {
        guard isBlockBound, let targetId = effectiveTextId, let ds = resolvedDataSource else {
            return false
        }
        return editorController?.focusAdjacentEditor(
            fromTextId: targetId,
            direction: direction,
            caretPosition: caret,
            in: ds
        ) ?? false
    }

    public func dismissActiveTriggers() {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let caretUtf16 = clampRange(selectedRange, maxLength: textStorage.length).location
        if let match = ArcaInlineTriggerDetector.detect(text: doc.visibleText(for: targetId), caretUtf16: caretUtf16) {
            suppressedTriggerOffset = match.triggerStartUtf16
        }
        if let controller = editorController {
            if controller.slashTrigger?.textId == targetId {
                controller.updateSlashTrigger(nil)
            }
            if controller.mentionTrigger?.textId == targetId {
                controller.updateMentionTrigger(nil)
            }
        } else {
            let actions = effectiveActions
            actions.onSlashTrigger?(nil)
            actions.onMentionTrigger?(nil)
        }
    }

    public func performPaste(plainText: String?, html: String?, fileURLs: [URL]) {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let ds = resolvedDataSource ?? doc
        let actions = effectiveActions
        let explicitSel = pendingViewSelectionIfDiverged(doc: doc, textId: targetId)
        let blockType = boundBlockId.flatMap { doc.untrackedBlockSnapshot(id: $0)?.typeId } ?? "core.paragraph"
        let isRichPolicy = ArcaEditorCommands.textPolicy(forBlockType: blockType) == .rich

        let hasPlain = plainText.map { !$0.isEmpty } ?? false
        let hasHtml = html.map { !$0.isEmpty } ?? false
        let hasFiles = !fileURLs.isEmpty
        guard hasPlain || hasHtml || hasFiles else { return }

        enqueueInput("paste", on: doc) { [weak self] document in
            if let targetSel = explicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: targetSel)
            }
            let selUtf16 = document.selectionUtf16Range(for: targetId)
            let selScalar = document.selectionScalarRange(for: targetId)
            let location = ArcaBlockPasteLocation(
                blockId: self?.boundBlockId,
                textId: targetId,
                utf16Range: selUtf16,
                scalarRange: selScalar
            )

            if !fileURLs.isEmpty, let onPasteFiles = actions.onPasteFiles {
                if await onPasteFiles(fileURLs, location) {
                    return
                }
            }

            if let plain = plainText, let pastedUrl = ArcaRichPasteParser.autoLinkURL(from: plain) {
                if let onPasteUrl = actions.onPasteUrl, await onPasteUrl(pastedUrl, location) {
                    return
                }
                if isRichPolicy && selScalar.end > selScalar.start {
                    try await ds.setTextMark(
                        textId: targetId,
                        startScalar: selScalar.start,
                        endScalar: selScalar.end,
                        key: "core.link",
                        value: .map([("url", .text(pastedUrl.absoluteString))]),
                        boundaryMode: .fixed
                    )
                    self?.publishSelectionStateAndTriggers()
                    return
                }
            }

            let parsedHTML: ArcaParsedRichPaste? = (html?.isEmpty == false)
                ? ArcaRichPasteParser.parseHTML(html!)
                : nil

            if isRichPolicy, let parsed = parsedHTML, !parsed.text.isEmpty && !parsed.marks.isEmpty {
                let insertedScalars = UInt64(parsed.text.unicodeScalars.count)
                try await ds.replaceTextUtf16Range(
                    textId: targetId,
                    startUtf16: Int(selUtf16.start),
                    lengthUtf16: Int(selUtf16.len),
                    insertedText: parsed.text,
                    marks: parsed.marks
                )
                let nextCaret = selScalar.start + insertedScalars
                try await document.updateSelection(
                    textId: targetId,
                    scalarRange: ArcaScalarRange(start: nextCaret, end: nextCaret)
                )
                self?.syncTextViewSelectionFromDocument(document, textId: targetId)
                self?.publishSelectionStateAndTriggers()
                return
            }

            if let plain = plainText, !plain.isEmpty {
                _ = try await document.insertTextAtSelection(textId: targetId, plain)
                self?.publishSelectionStateAndTriggers()
            } else if let parsed = parsedHTML, !parsed.text.isEmpty {
                _ = try await document.insertTextAtSelection(textId: targetId, parsed.text)
                self?.publishSelectionStateAndTriggers()
            }
        }
    }

    public override func paste(_ sender: Any?) {
        guard document != nil else {
            super.paste(sender)
            return
        }
        let pb = UIPasteboard.general
        let fileURLs = (pb.urls ?? []).filter(\.isFileURL)
        let html: String?
        if let rawData = pb.data(forPasteboardType: "public.html"),
           let decoded = String(data: rawData, encoding: .utf8) {
            html = decoded
        } else if let str = pb.value(forPasteboardType: "public.html") as? String {
            html = str
        } else {
            html = nil
        }
        let plain = pb.string
        performPaste(plainText: plain, html: html, fileURLs: fileURLs)
    }

    private func insertPlainTextIgnoringBlockShortcuts(_ text: String) {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let explicitSel = pendingViewSelectionIfDiverged(doc: doc, textId: targetId)
        enqueueInput("insertTextAtSelection", on: doc) { [weak self] document in
            if let sel = explicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: sel)
            }
            _ = try await document.insertTextAtSelection(textId: targetId, text)
            self?.publishSelectionStateAndTriggers()
        }
    }

    private func enqueueInsertOrMarkdownSpace(
        text: String,
        explicitReplacement: ArcaUtf16Range?,
        on doc: ArcaObservableDocument,
        targetId: ArcaId
    ) {
        let isBlockBoundSnapshot = isBlockBound
        let blockIdSnapshot = boundBlockId
        let dsSnapshot = resolvedDataSource
        enqueueInput("insertTextAtSelection", on: doc) { [weak self] document in
            if let targetUtf16 = explicitReplacement {
                try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
            }
            if isBlockBoundSnapshot,
               let bid = blockIdSnapshot,
               let ds = dsSnapshot,
               text == " " {
                let curUtf16 = document.selectionUtf16Range(for: targetId)
                if curUtf16.len == 0 {
                    let visible = document.visibleText(for: targetId)
                    let clampedCaret = max(0, min(visible.utf16.count, Int(curUtf16.start)))
                    if clampedCaret > 0, let block = document.untrackedBlockSnapshot(id: bid) {
                        let prefix = (visible as NSString).substring(to: clampedCaret)
                        if let match = ArcaMarkdownShortcut.match(
                            textBeforeSpace: prefix,
                            blockTypeId: block.typeId,
                            hasListType: block.stringField("list_type") != nil
                        ) {
                            let created = try await ds.applyMarkdownShortcut(blockId: bid, match: match)
                            self?.dismissActiveTriggers()
                            if let focusTextId = created.textId {
                                self?.editorController?.focusText(textId: focusTextId, utf16Offset: 0)
                            } else {
                                self?.editorController?.focusBlock(blockId: created.blockId, utf16Offset: 0)
                            }
                            return
                        }
                    }
                }
            }
            _ = try await document.insertTextAtSelection(textId: targetId, text)
            self?.publishSelectionStateAndTriggers()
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
            enqueueInput("commitIMEComposition", on: doc) { [weak self] document in
                _ = try await document.commitIMEComposition(textId: targetId, committedText: text)
                self?.publishSelectionStateAndTriggers()
            }
            return
        }

        if isBlockBound && text == "\n" {
            performBlockReturn(shiftPressed: false, commandPressed: false)
            return
        }
        if isBlockBound && text == "\t" {
            performBlockTab(isShift: false)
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

        enqueueInsertOrMarkdownSpace(
            text: text,
            explicitReplacement: explicitReplacement,
            on: doc,
            targetId: targetId
        )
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
        let clamped = clampRange(self.selectedRange, maxLength: textStorage.length)
        let explicitSel: ArcaUtf16Range?
        if pendingEditCount == 0 {
            let viewSel = ArcaUtf16Range(start: UInt64(clamped.location), len: UInt64(clamped.length))
            explicitSel = (viewSel != doc.selectionUtf16Range(for: targetId)) ? viewSel : nil
        } else {
            explicitSel = nil
        }
        let isBlockBoundSnapshot = isBlockBound
        let blockIdSnapshot = boundBlockId
        let dsSnapshot = resolvedDataSource
        let actionsSnapshot = effectiveActions
        enqueueInput("deleteBackwardByGrapheme", on: doc) { [weak self] document in
            if let targetSel = explicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: targetSel)
            }
            let curSel = document.selectionUtf16Range(for: targetId)
            if isBlockBoundSnapshot,
               let bid = blockIdSnapshot,
               let ds = dsSnapshot,
               curSel.start == 0 && curSel.len == 0 {
                try await self?.performMergeWithPreviousInsideQueue(
                    document: document,
                    blockId: bid,
                    dataSource: ds,
                    actions: actionsSnapshot
                )
                return
            }
            _ = try await document.deleteBackwardByGrapheme(textId: targetId)
            self?.publishSelectionStateAndTriggers()
        }
    }

    // MARK: - UITextViewDelegate

    public func textViewDidBeginEditing(_ textView: UITextView) {
        onFocusChange?(true)
        publishSelectionStateAndTriggers()
    }

    public func textViewDidEndEditing(_ textView: UITextView) {
        if let id = effectiveTextId { presenceOverlay.session?.clearSelection(for: id) }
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
                enqueueInput("commitIMEComposition", on: doc) { [weak self] document in
                    _ = try await document.commitIMEComposition(textId: targetId, committedText: text)
                    self?.publishSelectionStateAndTriggers()
                }
            } else if !text.isEmpty {
                let targetUtf16 = ArcaUtf16Range(start: UInt64(markedNSRange.location), len: 0)
                enqueueInput("commitNativeIME", on: doc) { [weak self] document in
                    try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
                    _ = try await document.insertTextAtSelection(textId: targetId, text)
                    self?.publishSelectionStateAndTriggers()
                }
            }
            return false
        }
        if doc.imeState(for: targetId).isComposing || activeMarkedOverlayUtf16Range != nil {
            isApplyingRuntimePatches = true
            removeMarkedOverlayFromStorage(textStorage)
            isApplyingRuntimePatches = false
            enqueueInput("commitIMEComposition", on: doc) { [weak self] document in
                _ = try await document.commitIMEComposition(textId: targetId, committedText: text)
                self?.publishSelectionStateAndTriggers()
            }
            return false
        }

        let clamped = clampRange(range, maxLength: textStorage.length)
        if text.isEmpty && clamped.length == 0 {
            if isBlockBound && (pendingEditCount > 0 || clamped.location == 0) {
                deleteBackward()
            }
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

        if isBlockBound && text == "\n" {
            performBlockReturn(
                shiftPressed: false,
                commandPressed: false,
                explicitSelection: explicitSelection
            )
            return false
        }
        if isBlockBound && text == "\t" && clamped.length == 0 {
            performBlockTab(isShift: false)
            return false
        }

        if text.isEmpty && clamped.length > 0 {
            enqueueInput("deleteRange", on: doc) { [weak self] document in
                if let targetUtf16 = explicitSelection {
                    try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
                }
                _ = try await document.deleteBackwardByGrapheme(textId: targetId)
                self?.publishSelectionStateAndTriggers()
            }
        } else {
            enqueueInsertOrMarkdownSpace(
                text: text,
                explicitReplacement: explicitSelection,
                on: doc,
                targetId: targetId
            )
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
        enqueueInput("updateSelection", on: doc) { [weak self] document in
            try await document.updateSelection(textId: targetId, utf16Range: utf16Sel)
            self?.publishSelectionStateAndTriggers()
        }
    }

    // MARK: - Helpers

    private func pendingViewSelectionIfDiverged(
        doc: ArcaObservableDocument,
        textId: ArcaId
    ) -> ArcaUtf16Range? {
        guard pendingEditCount == 0 else { return nil }
        let clamped = clampRange(selectedRange, maxLength: textStorage.length)
        let viewSel = ArcaUtf16Range(start: UInt64(clamped.location), len: UInt64(clamped.length))
        return (viewSel != doc.selectionUtf16Range(for: textId)) ? viewSel : nil
    }

    private func syncTextViewSelectionFromDocument(_ doc: ArcaObservableDocument, textId: ArcaId) {
        isApplyingRuntimePatches = true
        defer { isApplyingRuntimePatches = false }
        let utf16 = doc.selectionUtf16Range(for: textId)
        let target = clampRange(
            NSRange(location: Int(utf16.start), length: Int(utf16.len)),
            maxLength: textStorage.length
        )
        if selectedRange != target {
            selectedRange = target
        }
    }

    private func currentSelectionAnchorRect() -> CGRect? {
        guard window != nil, let textRange = selectedTextRange else { return nil }
        let rect = firstRect(for: textRange)
        return rect.isNull || rect.isInfinite ? nil : rect
    }

    private func publishSelectionStateAndTriggers(localActivity: Bool = true) {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        if localActivity, isFirstResponder, let session = presenceOverlay.session {
            doc.shareSelection(for: targetId, with: session)
        }
        let actions = effectiveActions
        let hasListeners = editorController != nil
            || actions.onSelectionChange != nil
            || actions.onSlashTrigger != nil
            || actions.onMentionTrigger != nil
        guard hasListeners else { return }

        let utf16Sel = doc.selectionUtf16Range(for: targetId)
        let scalarSel = doc.selectionScalarRange(for: targetId)
        let activeMarks = doc.activeMarksSnapshot(for: targetId)
        let anchorRect = currentSelectionAnchorRect()
        let state = ArcaEditorSelectionState(
            blockId: boundBlockId,
            textId: targetId,
            utf16Range: utf16Sel,
            scalarRange: scalarSel,
            isCollapsed: scalarSel.start == scalarSel.end,
            activeMarks: activeMarks,
            activeLinkHref: activeMarks.linkUrl,
            anchorRect: anchorRect
        )
        if let controller = editorController {
            controller.updateSelection(state)
        } else {
            actions.onSelectionChange?(state)
        }

        if isBlockBound, let ds = resolvedDataSource {
            ArcaBlockEditorBehavior.evaluateTriggers(
                document: doc,
                dataSource: ds,
                blockId: boundBlockId,
                textId: targetId,
                caretUtf16: Int(utf16Sel.start),
                isCollapsed: scalarSel.start == scalarSel.end,
                anchorRect: anchorRect,
                suppressedTriggerOffset: suppressedTriggerOffset,
                onSuppress: { [weak self] offset in
                    self?.suppressedTriggerOffset = offset
                },
                controller: editorController,
                actions: actions
            )
        }
    }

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
        let nsAlign = Self.nsTextAlignment(for: blockTextAlignment)
        self.textAlignment = nsAlign
        ArcaRichTextAttributes.applyAttributes(
            to: storage,
            visibleText: doc.visibleText(for: textId),
            marks: proj?.marks ?? [],
            inlines: proj?.inlines ?? [],
            baseFont: editorFont,
            baseForegroundColor: ArcaRichTextAttributes.defaultForegroundColor,
            textAlignment: blockTextAlignment == .leading ? nil : nsAlign,
            footnoteIndex: footnoteIndex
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
    @Environment(\.arcaPresenceSession) private var presence
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    public var document: ArcaObservableDocument
    public var textId: ArcaId?
    public var blockId: ArcaId?
    public var font: UIFont?
    public var isEditable: Bool
    public var isEmbeddedInBlock: Bool
    public var minHeight: CGFloat
    public var textAlignment: TextAlignment
    public var footnoteIndex: ArcaFootnoteIndex
    public var editorController: ArcaEditorController?
    public var blockActions: ArcaBlockActions
    public var blockDataSource: (any ArcaBlockDataSource)?
    public var onFocusChange: (@MainActor (Bool) -> Void)?
    public var onContentMetricsChange: (@MainActor (CGFloat, Bool) -> Void)?

    public init(
        document: ArcaObservableDocument,
        textId: ArcaId? = nil,
        blockId: ArcaId? = nil,
        font: UIFont? = nil,
        isEditable: Bool = true,
        isEmbeddedInBlock: Bool = false,
        minHeight: CGFloat = 24,
        textAlignment: TextAlignment = .leading,
        footnoteIndex: ArcaFootnoteIndex = ArcaFootnoteIndex(),
        editorController: ArcaEditorController? = nil,
        blockActions: ArcaBlockActions = .none,
        blockDataSource: (any ArcaBlockDataSource)? = nil,
        onFocusChange: (@MainActor (Bool) -> Void)? = nil,
        onContentMetricsChange: (@MainActor (CGFloat, Bool) -> Void)? = nil
    ) {
        self.document = document
        self.textId = textId
        self.blockId = blockId
        self.font = font
        self.isEditable = isEditable
        self.isEmbeddedInBlock = isEmbeddedInBlock
        self.minHeight = minHeight
        self.textAlignment = textAlignment
        self.footnoteIndex = footnoteIndex
        self.editorController = editorController
        self.blockActions = blockActions
        self.blockDataSource = blockDataSource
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
        textView.textContainer.lineFragmentPadding = isEmbeddedInBlock ? 0 : 5
        textView.textContainerInset = isEmbeddedInBlock
            ? UIEdgeInsets(top: 1, left: 0, bottom: 1, right: 0)
            : UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
        textView.blockTextAlignment = textAlignment
        textView.footnoteIndex = footnoteIndex
        if let font {
            textView.editorFont = font
        }
        textView.onFocusChange = onFocusChange
        textView.onContentMetricsChange = onContentMetricsChange
        textView.attach(
            to: document,
            textId: textId,
            blockId: blockId,
            editorController: editorController,
            blockActions: blockActions,
            blockDataSource: blockDataSource
        )
        return textView
    }

    public func updateUIView(_ textView: ArcaUIKitEditorTextView, context: Context) {
        textView.isEditable = isEditable
        textView.isScrollEnabled = !isEmbeddedInBlock
        textView.isEmbeddedMode = isEmbeddedInBlock
        textView.backgroundColor = isEmbeddedInBlock ? .clear : .systemBackground
        textView.textContainer.lineFragmentPadding = isEmbeddedInBlock ? 0 : 5
        textView.textContainerInset = isEmbeddedInBlock
            ? UIEdgeInsets(top: 1, left: 0, bottom: 1, right: 0)
            : UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
        textView.onFocusChange = onFocusChange
        textView.onContentMetricsChange = onContentMetricsChange
        textView.attach(
            to: document,
            textId: textId,
            blockId: blockId,
            editorController: editorController,
            blockActions: blockActions,
            blockDataSource: blockDataSource
        )
        if textView.blockTextAlignment != textAlignment {
            textView.blockTextAlignment = textAlignment
        }
        if textView.footnoteIndex != footnoteIndex {
            textView.footnoteIndex = footnoteIndex
        }
        textView.bindPresence(presence, reduceMotion: reduceMotion)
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
