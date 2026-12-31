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
        if changed, window?.firstResponder === self { document.shareSelection(for: id, with: session) }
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

    public var textAlignment: TextAlignment = .leading {
        didSet {
            guard textAlignment != oldValue else { return }
            self.alignment = Self.nsTextAlignment(for: textAlignment)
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

    public override func layout() {
        super.layout()
        refreshPresence()
    }

    public override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted {
            onFocusChange?(true)
            publishSelectionStateAndTriggers()
        }
        return accepted
    }

    public override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned {
            if let id = effectiveTextId { presenceOverlay.session?.clearSelection(for: id) }
            onFocusChange?(false)
        }
        return resigned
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
                let len = self.textStorage?.length ?? 0
                let (offset, selectionLength, claimsKeyboard) = Self.focusRange(for: target, utf16Length: len)
                let range = NSRange(location: offset, length: selectionLength)
                if claimsKeyboard {
                    self.window?.makeFirstResponder(self)
                }
                self.setSelectedRange(range)
                if !claimsKeyboard {
                    self.scrollRangeToVisible(range)
                    if range.length > 0 {
                        self.showFindIndicator(for: range)
                    }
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
        if window?.firstResponder === self {
            publishSelectionStateAndTriggers(localActivity: !event.isRemote)
        }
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
        let nsAlign = Self.nsTextAlignment(for: textAlignment)
        self.alignment = nsAlign
        ArcaRichTextAttributes.applyAttributes(
            to: storage,
            visibleText: doc.visibleText(for: textId),
            marks: proj?.marks ?? [],
            inlines: proj?.inlines ?? [],
            baseFont: editorFont,
            baseForegroundColor: ArcaRichTextAttributes.defaultForegroundColor,
            textAlignment: textAlignment == .leading ? nil : nsAlign,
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

        let isBlockBoundSnapshot = isBlockBound
        let blockIdSnapshot = boundBlockId
        let dsSnapshot = resolvedDataSource

        enqueueInput("insertTextAtSelection", on: doc) { [weak self] document in
            if let targetUtf16 = explicitReplacement {
                try await document.updateSelection(textId: targetId, utf16Range: targetUtf16)
            }
            // Markdown block autoformat on Space evaluated against live queued document state
            if isBlockBoundSnapshot,
               let bid = blockIdSnapshot,
               let ds = dsSnapshot,
               plainText == " " {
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
            _ = try await document.insertTextAtSelection(textId: targetId, plainText)
            self?.publishSelectionStateAndTriggers()
        }
    }

    public override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if window?.firstResponder === self, handleKeyEvent(event) {
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    public override func keyDown(with event: NSEvent) {
        if handleKeyEvent(event) {
            return
        }
        super.keyDown(with: event)
    }

    public override func cancelOperation(_ sender: Any?) {
        if hasActiveTriggerOnSelf {
            dismissActiveTriggers()
            return
        }
        super.cancelOperation(sender)
    }

    /// Handles Plate/Notion formatting and block-manipulation keyboard shortcuts on macOS.
    /// Returns `true` if handled.
    @discardableResult
    public func handleKeyEvent(_ event: NSEvent) -> Bool {
        guard document != nil, !hasMarkedText() else { return false }
        let flags = event.modifierFlags.intersection([.command, .shift, .option, .control])
        let chars = (event.charactersIgnoringModifiers ?? "").lowercased()

        // Mark shortcuts: Cmd+B, Cmd+I, Cmd+U, Cmd+E / Cmd+`, Cmd+Shift+S / Cmd+Shift+X
        if flags == [.command] {
            switch chars {
            case "b":
                toggleFormattingMark("core.bold")
                return true
            case "i":
                toggleFormattingMark("core.italic")
                return true
            case "u":
                toggleFormattingMark("core.underline")
                return true
            case "e", "`":
                toggleFormattingMark("core.code")
                return true
            default:
                break
            }
        }
        if flags == [.command, .shift] && (chars == "s" || chars == "x") {
            toggleFormattingMark("core.strikethrough")
            return true
        }

        guard isBlockBound else { return false }

        let isReturnKey = event.keyCode == 36 || event.keyCode == 76 || chars == "\r" || chars == "\n"
        if isReturnKey {
            if flags == [.shift] {
                performBlockReturn(shiftPressed: true, commandPressed: false)
                return true
            }
            if flags == [.command] {
                performBlockReturn(shiftPressed: false, commandPressed: true)
                return true
            }
        }

        if flags == [.option] {
            if event.keyCode == 126 {
                performBlockMoveByDelta(-1)
                return true
            }
            if event.keyCode == 125 {
                performBlockMoveByDelta(1)
                return true
            }
        }

        if (event.keyCode == 53 || chars == "\u{1B}") && hasActiveTriggerOnSelf {
            dismissActiveTriggers()
            return true
        }

        return false
    }

    private var hasActiveTriggerOnSelf: Bool {
        guard let targetId = effectiveTextId else { return false }
        if let controller = editorController {
            return controller.slashTrigger?.textId == targetId || controller.mentionTrigger?.textId == targetId
        }
        return false
    }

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

    public func performBlockReturn(shiftPressed: Bool = false, commandPressed: Bool = false) {
        guard let doc = document else { return }
        guard isBlockBound, let bid = boundBlockId, let ds = resolvedDataSource else {
            insertText("\n", replacementRange: NSRange(location: NSNotFound, length: 0))
            return
        }
        if shiftPressed {
            insertText("\n", replacementRange: NSRange(location: NSNotFound, length: 0))
            return
        }
        let targetId = boundTextId ?? doc.primaryTextId
        let explicitSel = pendingViewSelectionIfDiverged(doc: doc, textId: targetId)
        enqueueInput("splitBlock", on: doc) { [weak self] document in
            if let sel = explicitSel {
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
                insertText("    ", replacementRange: NSRange(location: NSNotFound, length: 0))
            }
            return
        }
        let block = doc.untrackedBlockSnapshot(id: bid)
        if block?.typeId == "core.code-block" || block?.typeId == "core.equation" {
            if !isShift {
                insertText("\t", replacementRange: NSRange(location: NSNotFound, length: 0))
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

    public func dismissActiveTriggers() {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let caretUtf16 = clampRange(selectedRange(), maxLength: textStorage?.length ?? 0).location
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

    /// Executes the full Arca-9 paste pipeline (`onPasteFiles` -> `onPasteUrl` / auto-link -> rich HTML marks -> plain text).
    public func performPaste(plainText: String?, html: String?, fileURLs: [URL]) {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        let ds = resolvedDataSource ?? doc
        let actions = effectiveActions
        let explicitSel = pendingViewSelectionIfDiverged(doc: doc, textId: targetId)
        let blockType = boundBlockId.flatMap { doc.untrackedBlockSnapshot(id: $0)?.typeId } ?? "core.paragraph"
        let isRichPolicy = ArcaEditorCommands.textPolicy(forBlockType: blockType) == .rich

        // Fast path for plain-text-only paste when no URL/file/HTML hooks apply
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
        let pb = NSPasteboard.general
        let fileURLs = (pb.readObjects(
            forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]
        ) as? [URL]) ?? []
        let html = pb.string(forType: .html)
        let plain = pb.string(forType: .string)
        performPaste(plainText: plain, html: html, fileURLs: fileURLs)
    }

    public override func pasteAsPlainText(_ sender: Any?) {
        guard document != nil else {
            super.pasteAsPlainText(sender)
            return
        }
        if let pasted = NSPasteboard.general.string(forType: .string), !pasted.isEmpty {
            self.insertText(pasted, replacementRange: NSRange(location: NSNotFound, length: 0))
        }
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
        let clamped = clampRange(self.selectedRange(), maxLength: storage.length)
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
        enqueueInput("deleteForwardByGrapheme", on: doc) { [weak self] document in
            if let targetSel = explicitSel {
                try await document.updateSelection(textId: targetId, utf16Range: targetSel)
            }
            _ = try await document.deleteForwardByGrapheme(textId: targetId)
            self?.publishSelectionStateAndTriggers()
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
        let curSel = clampRange(selectedRange(), maxLength: textStorage?.length ?? 0)
        if isBlockBound && curSel.location == 0 && curSel.length == 0,
           let ds = resolvedDataSource,
           editorController?.focusAdjacentEditor(fromTextId: targetId, direction: -1, caretPosition: .end, in: ds) == true {
            return
        }
        enqueueInput("moveCaretBackwardByGrapheme", on: doc) { [weak self] document in
            try await document.moveCaretBackwardByGrapheme(textId: targetId)
            self?.syncTextViewSelectionFromDocument(document, textId: targetId)
            self?.publishSelectionStateAndTriggers()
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
        let len = textStorage?.length ?? 0
        let curSel = clampRange(selectedRange(), maxLength: len)
        if isBlockBound && curSel.location == len && curSel.length == 0,
           let ds = resolvedDataSource,
           editorController?.focusAdjacentEditor(fromTextId: targetId, direction: 1, caretPosition: .start, in: ds) == true {
            return
        }
        enqueueInput("moveCaretForwardByGrapheme", on: doc) { [weak self] document in
            try await document.moveCaretForwardByGrapheme(textId: targetId)
            self?.syncTextViewSelectionFromDocument(document, textId: targetId)
            self?.publishSelectionStateAndTriggers()
        }
    }

    public override func moveUp(_ sender: Any?) {
        if isBlockBound,
           let targetId = effectiveTextId,
           let ds = resolvedDataSource,
           isCaretOnFirstVisualLine(),
           editorController?.focusAdjacentEditor(fromTextId: targetId, direction: -1, caretPosition: .end, in: ds) == true {
            return
        }
        super.moveUp(sender)
    }

    public override func moveDown(_ sender: Any?) {
        if isBlockBound,
           let targetId = effectiveTextId,
           let ds = resolvedDataSource,
           isCaretOnLastVisualLine(),
           editorController?.focusAdjacentEditor(fromTextId: targetId, direction: 1, caretPosition: .start, in: ds) == true {
            return
        }
        super.moveDown(sender)
    }

    public override func insertNewline(_ sender: Any?) {
        if isBlockBound {
            performBlockReturn(shiftPressed: false, commandPressed: false)
        } else {
            insertText("\n", replacementRange: NSRange(location: NSNotFound, length: 0))
        }
    }

    public override func insertNewlineIgnoringFieldEditor(_ sender: Any?) {
        insertText("\n", replacementRange: NSRange(location: NSNotFound, length: 0))
    }

    public override func insertTab(_ sender: Any?) {
        if isBlockBound {
            performBlockTab(isShift: false)
        } else {
            insertText("    ", replacementRange: NSRange(location: NSNotFound, length: 0))
        }
    }

    public override func insertBacktab(_ sender: Any?) {
        if isBlockBound {
            performBlockTab(isShift: true)
        } else {
            super.insertBacktab(sender)
        }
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
        guard pendingEditCount == 0, let storage = textStorage else { return nil }
        let clamped = clampRange(selectedRange(), maxLength: storage.length)
        let viewSel = ArcaUtf16Range(start: UInt64(clamped.location), len: UInt64(clamped.length))
        return (viewSel != doc.selectionUtf16Range(for: textId)) ? viewSel : nil
    }

    private func currentSelectionAnchorRect() -> CGRect? {
        guard let lm = layoutManager, let tc = textContainer, window != nil else { return nil }
        let sel = clampRange(selectedRange(), maxLength: textStorage?.length ?? 0)
        let glyphRange = lm.glyphRange(forCharacterRange: sel, actualCharacterRange: nil)
        let rect = lm.boundingRect(forGlyphRange: glyphRange, in: tc)
        return rect.offsetBy(dx: textContainerOrigin.x, dy: textContainerOrigin.y)
    }

    private func isCaretOnFirstVisualLine() -> Bool {
        let sel = clampRange(selectedRange(), maxLength: textStorage?.length ?? 0)
        guard sel.length == 0 else { return false }
        if sel.location == 0 { return true }
        guard let lm = layoutManager, let tc = textContainer, let storage = textStorage, storage.length > 0 else {
            return true
        }
        lm.ensureLayout(for: tc)
        let firstRect = lm.lineFragmentRect(forGlyphAt: 0, effectiveRange: nil)
        let glyphIdx = min(lm.glyphIndexForCharacter(at: min(sel.location, storage.length - 1)), max(0, lm.numberOfGlyphs - 1))
        let curRect = lm.lineFragmentRect(forGlyphAt: glyphIdx, effectiveRange: nil)
        return abs(curRect.minY - firstRect.minY) < 1.0
    }

    private func isCaretOnLastVisualLine() -> Bool {
        let len = textStorage?.length ?? 0
        let sel = clampRange(selectedRange(), maxLength: len)
        guard sel.length == 0 else { return false }
        if sel.location >= len { return true }
        guard let lm = layoutManager, let tc = textContainer, lm.numberOfGlyphs > 0 else {
            return true
        }
        lm.ensureLayout(for: tc)
        let lastRect = lm.lineFragmentRect(forGlyphAt: lm.numberOfGlyphs - 1, effectiveRange: nil)
        let glyphIdx = min(lm.glyphIndexForCharacter(at: min(sel.location, max(0, len - 1))), lm.numberOfGlyphs - 1)
        let curRect = lm.lineFragmentRect(forGlyphAt: glyphIdx, effectiveRange: nil)
        return abs(curRect.minY - lastRect.minY) < 1.0
    }

    private func publishSelectionStateAndTriggers(localActivity: Bool = true) {
        guard let doc = document else { return }
        let targetId = boundTextId ?? doc.primaryTextId
        if localActivity, window?.firstResponder === self, let session = presenceOverlay.session {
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
    @Environment(\.arcaPresenceSession) private var presence
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    public var document: ArcaObservableDocument
    public var textId: ArcaId?
    public var blockId: ArcaId?
    public var font: NSFont?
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
        font: NSFont? = nil,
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

    @MainActor
    internal static func makeEmbeddedScrollView(
        document: ArcaObservableDocument,
        textId: ArcaId?,
        blockId: ArcaId?,
        font: NSFont?,
        isEditable: Bool,
        isEmbeddedInBlock: Bool,
        textAlignment: TextAlignment,
        footnoteIndex: ArcaFootnoteIndex,
        editorController: ArcaEditorController?,
        blockActions: ArcaBlockActions,
        blockDataSource: (any ArcaBlockDataSource)?,
        onFocusChange: (@MainActor (Bool) -> Void)?,
        onContentMetricsChange: (@MainActor (CGFloat, Bool) -> Void)?
    ) -> NSScrollView {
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
        textContainer.lineFragmentPadding = isEmbeddedInBlock ? 0 : 5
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
            ? NSSize(width: 0, height: 1)
            : NSSize(width: 12, height: 12)
        textView.drawsBackground = !isEmbeddedInBlock
        textView.backgroundColor = isEmbeddedInBlock ? .clear : .textBackgroundColor
        textView.insertionPointColor = .controlAccentColor
        textView.textAlignment = textAlignment
        textView.footnoteIndex = footnoteIndex
        if let font {
            textView.editorFont = font
        }
        textView.onFocusChange = onFocusChange
        textView.onContentMetricsChange = onContentMetricsChange

        scrollView.documentView = textView
        textView.attach(
            to: document,
            textId: textId,
            blockId: blockId,
            editorController: editorController,
            blockActions: blockActions,
            blockDataSource: blockDataSource
        )
        return scrollView
    }

    public func makeNSView(context: Context) -> NSScrollView {
        Self.makeEmbeddedScrollView(
            document: document,
            textId: textId,
            blockId: blockId,
            font: font,
            isEditable: isEditable,
            isEmbeddedInBlock: isEmbeddedInBlock,
            textAlignment: textAlignment,
            footnoteIndex: footnoteIndex,
            editorController: editorController,
            blockActions: blockActions,
            blockDataSource: blockDataSource,
            onFocusChange: onFocusChange,
            onContentMetricsChange: onContentMetricsChange
        )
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
        textView.textContainer?.lineFragmentPadding = isEmbeddedInBlock ? 0 : 5
        textView.textContainerInset = isEmbeddedInBlock
            ? NSSize(width: 0, height: 1)
            : NSSize(width: 12, height: 12)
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
        if textView.textAlignment != textAlignment {
            textView.textAlignment = textAlignment
        }
        if textView.footnoteIndex != footnoteIndex {
            textView.footnoteIndex = footnoteIndex
        }
        textView.bindPresence(presence, reduceMotion: reduceMotion)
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
