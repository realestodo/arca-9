import Foundation

/// Chunked incremental text buffer maintaining cached UTF-16 and Unicode scalar
/// counts per chunk so local insertions, deletions, index conversions, and
/// grapheme navigation execute without full-string copies (`specs/005-text-engine.md` §17).
public struct ArcaIncrementalTextBuffer: Equatable, Sendable {
    public struct Chunk: Equatable, Sendable {
        public var text: String
        public var utf16Count: Int
        public var scalarCount: Int

        public init(_ text: String) {
            self.text = text
            self.utf16Count = text.utf16.count
            self.scalarCount = text.unicodeScalars.count
        }
    }

    private static let targetChunkScalars = 512
    private static let maxChunkScalars = 1024

    public private(set) var chunks: [Chunk]
    public private(set) var totalUtf16Count: Int
    public private(set) var totalScalarCount: Int
    public private(set) var mutationCount: UInt64

    public init(_ initialText: String = "") {
        if initialText.isEmpty {
            self.chunks = []
            self.totalUtf16Count = 0
            self.totalScalarCount = 0
            self.mutationCount = 0
        } else {
            let built = Self.makeChunks(from: initialText)
            self.chunks = built
            var u16 = 0
            var sc = 0
            for c in built {
                u16 += c.utf16Count
                sc += c.scalarCount
            }
            self.totalUtf16Count = u16
            self.totalScalarCount = sc
            self.mutationCount = 0
        }
    }

    public var isEmpty: Bool {
        totalScalarCount == 0
    }

    /// Materializes the contiguous visible string on demand.
    /// Not called on the incremental edit or patch hot path.
    public var string: String {
        if chunks.isEmpty {
            return ""
        }
        if chunks.count == 1 {
            return chunks[0].text
        }
        var out = ""
        out.reserveCapacity(totalUtf16Count)
        for chunk in chunks {
            out.append(chunk.text)
        }
        return out
    }

    private static func makeChunks(from text: String) -> [Chunk] {
        guard !text.isEmpty else { return [] }
        let scalars = text.unicodeScalars
        var result: [Chunk] = []
        var currentStart = scalars.startIndex
        var countInChunk = 0
        var idx = scalars.startIndex
        while idx < scalars.endIndex {
            scalars.formIndex(after: &idx)
            countInChunk += 1
            if countInChunk >= targetChunkScalars {
                result.append(Chunk(String(scalars[currentStart..<idx])))
                currentStart = idx
                countInChunk = 0
            }
        }
        if currentStart < scalars.endIndex {
            result.append(Chunk(String(scalars[currentStart..<scalars.endIndex])))
        }
        return result
    }

    /// Applies incremental `TextInserted` and `TextDeleted` UTF-16 patches in place
    /// touching only the affected chunks (never copying the full document string).
    public mutating func applyPatches(
        _ patches: [ArcaPatch],
        targetTextId: ArcaId
    ) throws {
        for patch in patches {
            switch patch {
            case .textInserted(let textId, let range, let insertedText):
                guard textId == targetTextId else { continue }
                let insertedUtf16Count = insertedText.utf16.count
                guard range.len == UInt64(insertedUtf16Count) else {
                    throw ArcaError.conformanceFailure(
                        "TextInserted range.len \(range.len) != inserted UTF-16 length \(insertedUtf16Count)"
                    )
                }
                guard let startUtf16 = Int(exactly: range.start),
                      startUtf16 >= 0 && startUtf16 <= totalUtf16Count else {
                    throw ArcaError.conformanceFailure(
                        "TextInserted UTF-16 start \(range.start) out of bounds (len=\(totalUtf16Count))"
                    )
                }
                try insert(text: insertedText, atUtf16Offset: startUtf16)
                mutationCount &+= 1

            case .textDeleted(let textId, let range):
                guard textId == targetTextId else { continue }
                guard let startUtf16 = Int(exactly: range.start),
                      let lenUtf16 = Int(exactly: range.len),
                      startUtf16 >= 0 && lenUtf16 >= 0 && lenUtf16 <= totalUtf16Count - startUtf16 else {
                    throw ArcaError.conformanceFailure(
                        "TextDeleted UTF-16 range (start=\(range.start), len=\(range.len)) out of bounds (len=\(totalUtf16Count))"
                    )
                }
                if lenUtf16 > 0 {
                    try delete(utf16Range: startUtf16..<(startUtf16 + lenUtf16))
                    mutationCount &+= 1
                }

            default:
                continue
            }
        }
    }

    private mutating func insert(text insertedText: String, atUtf16Offset utf16Offset: Int) throws {
        guard !insertedText.isEmpty else { return }
        if chunks.isEmpty {
            let newChunks = Self.makeChunks(from: insertedText)
            chunks = newChunks
            totalUtf16Count = insertedText.utf16.count
            totalScalarCount = insertedText.unicodeScalars.count
            return
        }

        var remaining = utf16Offset
        var chunkIdx = 0
        while chunkIdx < chunks.count {
            let cLen = chunks[chunkIdx].utf16Count
            if remaining < cLen || chunkIdx == chunks.count - 1 {
                break
            }
            remaining -= cLen
            chunkIdx += 1
        }

        let oldChunk = chunks[chunkIdx]
        let (prefix, suffix) = try Self.splitStringAtUtf16(oldChunk.text, utf16Offset: remaining)
        let combined = prefix + insertedText + suffix
        let replacement: [Chunk]
        if combined.unicodeScalars.count > Self.maxChunkScalars {
            replacement = Self.makeChunks(from: combined)
        } else {
            replacement = [Chunk(combined)]
        }

        var deltaUtf16 = -oldChunk.utf16Count
        var deltaScalars = -oldChunk.scalarCount
        for c in replacement {
            deltaUtf16 += c.utf16Count
            deltaScalars += c.scalarCount
        }
        chunks.replaceSubrange(chunkIdx...chunkIdx, with: replacement)
        totalUtf16Count += deltaUtf16
        totalScalarCount += deltaScalars
    }

    private mutating func delete(utf16Range: Range<Int>) throws {
        guard !utf16Range.isEmpty else { return }
        var offset = 0
        var startChunkIdx = 0
        var startLocalUtf16 = 0
        var foundStart = false

        var endChunkIdx = chunks.count - 1
        var endLocalUtf16 = 0

        for i in 0..<chunks.count {
            let cLen = chunks[i].utf16Count
            let nextOffset = offset + cLen
            if !foundStart && utf16Range.lowerBound <= nextOffset {
                startChunkIdx = i
                startLocalUtf16 = utf16Range.lowerBound - offset
                foundStart = true
            }
            if foundStart && utf16Range.upperBound <= nextOffset {
                endChunkIdx = i
                endLocalUtf16 = utf16Range.upperBound - offset
                break
            }
            offset = nextOffset
        }

        let (prefix, _) = try Self.splitStringAtUtf16(chunks[startChunkIdx].text, utf16Offset: startLocalUtf16)
        let (_, suffix) = try Self.splitStringAtUtf16(chunks[endChunkIdx].text, utf16Offset: endLocalUtf16)
        let surviving = prefix + suffix

        var removedUtf16 = 0
        var removedScalars = 0
        for i in startChunkIdx...endChunkIdx {
            removedUtf16 += chunks[i].utf16Count
            removedScalars += chunks[i].scalarCount
        }

        let replacement: [Chunk]
        if surviving.isEmpty {
            replacement = []
        } else if surviving.unicodeScalars.count > Self.maxChunkScalars {
            replacement = Self.makeChunks(from: surviving)
        } else {
            replacement = [Chunk(surviving)]
        }

        var addedUtf16 = 0
        var addedScalars = 0
        for c in replacement {
            addedUtf16 += c.utf16Count
            addedScalars += c.scalarCount
        }

        chunks.replaceSubrange(startChunkIdx...endChunkIdx, with: replacement)
        totalUtf16Count += (addedUtf16 - removedUtf16)
        totalScalarCount += (addedScalars - removedScalars)
    }

    private static func splitStringAtUtf16(_ text: String, utf16Offset: Int) throws -> (String, String) {
        if utf16Offset == 0 {
            return ("", text)
        }
        let u16 = text.utf16
        let count = u16.count
        if utf16Offset == count {
            return (text, "")
        }
        guard utf16Offset > 0 && utf16Offset < count else {
            throw ArcaError.conformanceFailure("UTF-16 split offset \(utf16Offset) out of bounds (\(count))")
        }
        let u16Idx = u16.index(u16.startIndex, offsetBy: utf16Offset)
        if let scalarIdx = u16Idx.samePosition(in: text.unicodeScalars) {
            return (
                String(text.unicodeScalars[..<scalarIdx]),
                String(text.unicodeScalars[scalarIdx...])
            )
        }
        let codeUnits = Array(u16)
        return (
            String(decoding: codeUnits[..<utf16Offset], as: UTF16.self),
            String(decoding: codeUnits[utf16Offset...], as: UTF16.self)
        )
    }

    /// Extracts a substring over a Unicode scalar range by touching only intersecting chunks.
    public func substring(scalarRange: ArcaScalarRange) -> String {
        let start = max(0, min(Int(scalarRange.start), totalScalarCount))
        let end = max(start, min(Int(scalarRange.end), totalScalarCount))
        guard start < end else { return "" }

        var offset = 0
        var out = ""
        for chunk in chunks {
            let nextOffset = offset + chunk.scalarCount
            if end <= offset {
                break
            }
            if start < nextOffset {
                let localStart = max(0, start - offset)
                let localEnd = min(chunk.scalarCount, end - offset)
                let scalars = chunk.text.unicodeScalars
                let sIdx = scalars.index(scalars.startIndex, offsetBy: localStart)
                let eIdx = scalars.index(sIdx, offsetBy: localEnd - localStart)
                out.append(String(scalars[sIdx..<eIdx]))
            }
            offset = nextOffset
        }
        return out
    }

    /// Converts a UTF-16 code-unit offset to a Unicode scalar index in `O(chunks)`.
    public func utf16OffsetToScalarIndex(_ utf16Offset: Int) -> UInt64 {
        let clamped = max(0, min(utf16Offset, totalUtf16Count))
        if clamped == 0 { return 0 }
        if clamped == totalUtf16Count { return UInt64(totalScalarCount) }

        var u16Accum = 0
        var scalarAccum: UInt64 = 0
        for chunk in chunks {
            let nextU16 = u16Accum + chunk.utf16Count
            if clamped <= nextU16 {
                let localU16 = clamped - u16Accum
                return scalarAccum + ArcaTextInputBridge.utf16OffsetToScalarIndex(
                    in: chunk.text,
                    utf16Offset: localU16
                )
            }
            u16Accum = nextU16
            scalarAccum += UInt64(chunk.scalarCount)
        }
        return UInt64(totalScalarCount)
    }

    /// Converts a Unicode scalar index to a UTF-16 code-unit offset in `O(chunks)`.
    public func scalarIndexToUtf16Offset(_ scalarIndex: UInt64) -> Int {
        let clamped = max(0, min(Int(scalarIndex), totalScalarCount))
        if clamped == 0 { return 0 }
        if clamped == totalScalarCount { return totalUtf16Count }

        var scalarAccum = 0
        var u16Accum = 0
        for chunk in chunks {
            let nextScalar = scalarAccum + chunk.scalarCount
            if clamped <= nextScalar {
                let localScalar = UInt64(clamped - scalarAccum)
                return u16Accum + ArcaTextInputBridge.scalarIndexToUtf16Offset(
                    in: chunk.text,
                    scalarIndex: localScalar
                )
            }
            scalarAccum = nextScalar
            u16Accum += chunk.utf16Count
        }
        return totalUtf16Count
    }

    public func utf16RangeToScalarRange(_ utf16Range: ArcaUtf16Range) -> ArcaScalarRange {
        let start = utf16OffsetToScalarIndex(Int(utf16Range.start))
        let end = utf16OffsetToScalarIndex(Int(utf16Range.end))
        return ArcaScalarRange(start: start, end: max(start, end))
    }

    public func scalarRangeToUtf16Range(_ scalarRange: ArcaScalarRange) -> ArcaUtf16Range {
        let start = scalarIndexToUtf16Offset(scalarRange.start)
        let end = scalarIndexToUtf16Offset(scalarRange.end)
        let clampedEnd = max(start, end)
        return ArcaUtf16Range(start: UInt64(start), len: UInt64(clampedEnd - start))
    }

    private func localWindowAround(scalarIndex: UInt64) -> (windowText: String, windowBaseScalar: UInt64) {
        guard !chunks.isEmpty else { return ("", 0) }
        let clamped = max(0, min(Int(scalarIndex), totalScalarCount))
        var scalarAccum = 0
        var targetIdx = chunks.count - 1
        for (i, chunk) in chunks.enumerated() {
            let next = scalarAccum + chunk.scalarCount
            if clamped <= next {
                targetIdx = i
                break
            }
            scalarAccum = next
        }
        let lowIdx = max(0, targetIdx - 1)
        let highIdx = min(chunks.count - 1, targetIdx + 1)
        var baseScalar = 0
        for i in 0..<lowIdx {
            baseScalar += chunks[i].scalarCount
        }
        var windowText = ""
        for i in lowIdx...highIdx {
            windowText.append(chunks[i].text)
        }
        return (windowText, UInt64(baseScalar))
    }

    public func nearestGraphemeBoundaryScalarIndex(_ scalarIndex: UInt64) -> UInt64 {
        let (window, base) = localWindowAround(scalarIndex: scalarIndex)
        guard !window.isEmpty else { return 0 }
        let localIndex = scalarIndex >= base ? scalarIndex - base : 0
        return base + ArcaTextInputBridge.nearestGraphemeBoundaryScalarIndex(
            in: window,
            scalarIndex: localIndex
        )
    }

    public func previousGraphemeScalarIndex(from scalarIndex: UInt64) -> UInt64 {
        guard scalarIndex > 0 else { return 0 }
        let (window, base) = localWindowAround(scalarIndex: scalarIndex)
        guard !window.isEmpty else { return 0 }
        let localIndex = scalarIndex >= base ? scalarIndex - base : 0
        return base + ArcaTextInputBridge.previousGraphemeScalarIndex(
            in: window,
            from: localIndex
        )
    }

    public func nextGraphemeScalarIndex(from scalarIndex: UInt64) -> UInt64 {
        guard scalarIndex < UInt64(totalScalarCount) else { return UInt64(totalScalarCount) }
        let (window, base) = localWindowAround(scalarIndex: scalarIndex)
        guard !window.isEmpty else { return UInt64(totalScalarCount) }
        let localIndex = scalarIndex >= base ? scalarIndex - base : 0
        return base + ArcaTextInputBridge.nextGraphemeScalarIndex(
            in: window,
            from: localIndex
        )
    }
}

/// Platform text, UTF-16 / Unicode scalar index mapping, grapheme navigation,
/// selection anchor remapping, and IME composition bridge primitives for SwiftUI/AppKit.
public enum ArcaTextInputBridge {
    /// Applies incremental `TextInserted` and `TextDeleted` UTF-16 patches from a
    /// `CommitResult` or `ApplyResult` to a connector-maintained visible string.
    public static func applyConnectorTextPatches(
        current: String,
        targetTextId: ArcaId,
        patches: [ArcaPatch]
    ) throws -> String {
        var buffer = ArcaIncrementalTextBuffer(current)
        try buffer.applyPatches(patches, targetTextId: targetTextId)
        return buffer.string
    }

    /// Converts a UTF-16 code unit offset (as used by `NSTextView` / `NSRange`) to a
    /// Unicode scalar index (as used by `Command.insertText` / `deleteText`).
    /// If `utf16Offset` falls inside a surrogate pair, snaps down to the scalar's leading code unit.
    public static func utf16OffsetToScalarIndex(in text: String, utf16Offset: Int) -> UInt64 {
        let clampedOffset = max(0, min(utf16Offset, text.utf16.count))
        let utf16Idx = text.utf16.index(text.utf16.startIndex, offsetBy: clampedOffset)
        let scalarIdx = utf16Idx.samePosition(in: text.unicodeScalars) ?? {
            guard utf16Idx > text.utf16.startIndex else {
                return text.unicodeScalars.startIndex
            }
            let prevUtf16 = text.utf16.index(before: utf16Idx)
            return prevUtf16.samePosition(in: text.unicodeScalars) ?? text.unicodeScalars.startIndex
        }()
        return UInt64(text.unicodeScalars.distance(from: text.unicodeScalars.startIndex, to: scalarIdx))
    }

    /// Converts a Unicode scalar index to a UTF-16 code unit offset.
    public static func scalarIndexToUtf16Offset(in text: String, scalarIndex: UInt64) -> Int {
        let clampedScalar = max(0, min(Int(scalarIndex), text.unicodeScalars.count))
        let scalarIdx = text.unicodeScalars.index(
            text.unicodeScalars.startIndex,
            offsetBy: clampedScalar
        )
        return text.utf16.distance(from: text.utf16.startIndex, to: scalarIdx)
    }

    /// Converts an `ArcaUtf16Range` (`NSRange` equivalent) into an `ArcaScalarRange`.
    public static func utf16RangeToScalarRange(
        in text: String,
        utf16Range: ArcaUtf16Range
    ) -> ArcaScalarRange {
        let start = utf16OffsetToScalarIndex(in: text, utf16Offset: Int(utf16Range.start))
        let end = utf16OffsetToScalarIndex(in: text, utf16Offset: Int(utf16Range.end))
        return ArcaScalarRange(start: start, end: max(start, end))
    }

    /// Converts an `ArcaScalarRange` into an `ArcaUtf16Range` (`NSRange` equivalent).
    public static func scalarRangeToUtf16Range(
        in text: String,
        scalarRange: ArcaScalarRange
    ) -> ArcaUtf16Range {
        let start = scalarIndexToUtf16Offset(in: text, scalarIndex: scalarRange.start)
        let end = scalarIndexToUtf16Offset(in: text, scalarIndex: scalarRange.end)
        let clampedEnd = max(start, end)
        return ArcaUtf16Range(start: UInt64(start), len: UInt64(clampedEnd - start))
    }

    /// Snaps a Unicode scalar index to the nearest extended grapheme cluster boundary
    /// so user cursor placement never splits multi-scalar emoji or combining sequences.
    public static func nearestGraphemeBoundaryScalarIndex(
        in text: String,
        scalarIndex: UInt64
    ) -> UInt64 {
        let totalScalars = text.unicodeScalars.count
        let clamped = max(0, min(Int(scalarIndex), totalScalars))
        var currentScalarOffset = 0
        for character in text {
            let charScalarCount = character.unicodeScalars.count
            let nextScalarOffset = currentScalarOffset + charScalarCount
            if clamped <= currentScalarOffset {
                return UInt64(currentScalarOffset)
            }
            if clamped < nextScalarOffset {
                return UInt64(currentScalarOffset)
            }
            currentScalarOffset = nextScalarOffset
        }
        return UInt64(totalScalars)
    }

    /// Moves one extended grapheme cluster backward from `scalarIndex`.
    public static func previousGraphemeScalarIndex(
        in text: String,
        from scalarIndex: UInt64
    ) -> UInt64 {
        let totalScalars = text.unicodeScalars.count
        let clamped = max(0, min(Int(scalarIndex), totalScalars))
        guard clamped > 0 else { return 0 }
        var currentScalarOffset = 0
        for character in text {
            let nextScalarOffset = currentScalarOffset + character.unicodeScalars.count
            if nextScalarOffset >= clamped {
                return UInt64(currentScalarOffset)
            }
            currentScalarOffset = nextScalarOffset
        }
        return 0
    }

    /// Moves one extended grapheme cluster forward from `scalarIndex`.
    public static func nextGraphemeScalarIndex(
        in text: String,
        from scalarIndex: UInt64
    ) -> UInt64 {
        let totalScalars = text.unicodeScalars.count
        let clamped = max(0, min(Int(scalarIndex), totalScalars))
        guard clamped < totalScalars else { return UInt64(totalScalars) }
        var currentScalarOffset = 0
        for character in text {
            let nextScalarOffset = currentScalarOffset + character.unicodeScalars.count
            if currentScalarOffset <= clamped && clamped < nextScalarOffset {
                return UInt64(nextScalarOffset)
            }
            currentScalarOffset = nextScalarOffset
        }
        return UInt64(totalScalars)
    }
}

/// Pair of structural `text-anchor-v1` anchors tracking a user caret or selection
/// range across local and concurrent remote edits.
public struct ArcaSelectionAnchorPair: Equatable, Sendable {
    public let textId: ArcaId
    public let startAnchor: ArcaTextAnchor
    public let endAnchor: ArcaTextAnchor

    public init(textId: ArcaId, startAnchor: ArcaTextAnchor, endAnchor: ArcaTextAnchor) {
        self.textId = textId
        self.startAnchor = startAnchor
        self.endAnchor = endAnchor
    }

    /// Captures a selection anchor pair from the current document state.
    /// Carets (collapsed selections) use `afterConcurrent` so typing advances the caret;
    /// non-empty selections anchor the start with `afterConcurrent` and end with `beforeConcurrent`.
    public static func capture(
        in runtime: ArcaRuntimeHandle,
        textId: ArcaId,
        scalarRange: ArcaScalarRange
    ) throws -> ArcaSelectionAnchorPair {
        if scalarRange.start == scalarRange.end {
            let anchor = try runtime.anchorAt(
                textId: textId,
                scalarIndex: scalarRange.start,
                association: .afterConcurrent
            )
            return ArcaSelectionAnchorPair(textId: textId, startAnchor: anchor, endAnchor: anchor)
        } else {
            let start = try runtime.anchorAt(
                textId: textId,
                scalarIndex: scalarRange.start,
                association: .afterConcurrent
            )
            let end = try runtime.anchorAt(
                textId: textId,
                scalarIndex: scalarRange.end,
                association: .beforeConcurrent
            )
            return ArcaSelectionAnchorPair(textId: textId, startAnchor: start, endAnchor: end)
        }
    }

    /// Resolves the anchored selection against the current runtime state.
    public func resolve(in runtime: ArcaRuntimeHandle) throws -> ArcaScalarRange {
        let s = try runtime.resolveAnchor(startAnchor)
        let e = try runtime.resolveAnchor(endAnchor)
        return ArcaScalarRange(start: min(s, e), end: max(s, e))
    }
}

/// Tracks active platform IME marked-text composition (`setMarkedText` / `unmarkText`)
/// locally without emitting durable CRDT operations until composition commits.
public struct ArcaIMECompositionState: Equatable, Sendable {
    public private(set) var isComposing: Bool
    public private(set) var replacementScalarRange: ArcaScalarRange?
    public private(set) var markedText: String
    public private(set) var selectedRangeWithinMarkedUtf16: ArcaUtf16Range?

    public init() {
        self.isComposing = false
        self.replacementScalarRange = nil
        self.markedText = ""
        self.selectedRangeWithinMarkedUtf16 = nil
    }

    public mutating func setMarkedText(
        _ text: String,
        replacementScalarRange: ArcaScalarRange,
        selectedRangeWithinMarkedUtf16: ArcaUtf16Range? = nil
    ) {
        self.isComposing = true
        self.markedText = text
        self.replacementScalarRange = replacementScalarRange
        self.selectedRangeWithinMarkedUtf16 = selectedRangeWithinMarkedUtf16
    }

    public mutating func cancelComposition() {
        self.isComposing = false
        self.replacementScalarRange = nil
        self.markedText = ""
        self.selectedRangeWithinMarkedUtf16 = nil
    }

    /// Finishes IME composition and returns the atomic command batch (`deleteText` if
    /// replacing a non-empty range, followed by `insertText` if `committedText` is non-empty)
    /// to commit to the runtime.
    public mutating func commitComposition(
        textId: ArcaId,
        committedText: String? = nil,
        defaultInsertionScalarIndex: UInt64
    ) -> [ArcaCommandSpec] {
        let finalString = committedText ?? markedText
        let range = replacementScalarRange ?? ArcaScalarRange(
            start: defaultInsertionScalarIndex,
            end: defaultInsertionScalarIndex
        )
        cancelComposition()

        var commands: [ArcaCommandSpec] = []
        if range.end > range.start {
            commands.append(
                .deleteText(
                    textId: textId,
                    startScalar: range.start,
                    endScalar: range.end
                )
            )
        }
        if !finalString.isEmpty {
            commands.append(
                .insertText(
                    textId: textId,
                    scalarIndex: range.start,
                    text: finalString
                )
            )
        }
        return commands
    }
}
