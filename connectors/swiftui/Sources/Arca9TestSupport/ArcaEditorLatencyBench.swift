#if canImport(AppKit)
import AppKit
import Arca9Client
import Arca9SwiftUI
import Foundation

/// Structured report for the SPEC-005 §17 editor-path complexity and latency gate.
public struct ArcaEditorLatencyReport: Equatable, Sendable, Codable {
    public let documentUtf8Bytes: Int
    public let visibleScalars: Int
    public let utf16Units: Int
    public let tombstoneRatio: Double
    public let runCount: Int
    public let concurrencyShape: String
    public let warmUpIterations: Int
    public let measuredIterations: Int
    public let localInsertP50Ms: Double
    public let localInsertP99Ms: Double
    public let localInsertMaxMs: Double
    public let snapshotOpenMs: Double
    public let fullTextReplacementsAfterAttach: Int
    public let multiScalarRunLength: Int
    public let patchesForMultiScalarRun: Int
    public let gatesPassed: Bool
}

/// Measures SPEC-005 §17 gates on the real macOS `ArcaEditorTextView` + `ArcaObservableDocument`
/// + `ArcaIncrementalTextBuffer` + Native C ABI v1 editor path.
@MainActor
public enum ArcaEditorLatencyBench {
    public static func runSpec005Section17Canary(
        baseScalars: Int = 100_000,
        warmUpIterations: Int = 30,
        measuredIterations: Int = 200
    ) async throws -> ArcaEditorLatencyReport {
        let docId = ArcaId(repeating: 0x71)
        let scopeId = ArcaId(repeating: 0x72)
        let actorId = try ArcaId(repeatingNonZero: 0x01)

        // 1. Seed a 100k-scalar document and capture its canonical snapshot
        let seedRuntime = try ArcaRuntimeHandle(documentId: docId, scopeId: scopeId, actorId: actorId)
        defer { try? seedRuntime.close() }

        let pattern = "ArcaNine collaborative text runtime segment 0123456789. "
        let patternScalars = pattern.unicodeScalars.count
        var fullSeed = ""
        fullSeed.reserveCapacity(baseScalars + patternScalars)
        var currentScalars = 0
        while currentScalars < baseScalars {
            let remaining = baseScalars - currentScalars
            if remaining >= patternScalars {
                fullSeed.append(pattern)
                currentScalars += patternScalars
            } else {
                let endIdx = pattern.unicodeScalars.index(
                    pattern.unicodeScalars.startIndex,
                    offsetBy: remaining
                )
                fullSeed.append(String(pattern.unicodeScalars[..<endIdx]))
                currentScalars += remaining
            }
        }
        // A text exists only after a host command created it (ADR-0022 decision 2.3, RT1): the seed
        // creates the root text and reads its identity from the commit result.
        let textId = try ArcaConformanceRunner.createdRootTextId(
            try seedRuntime.createRootText().created
        )
        _ = try seedRuntime.insertText(textId: textId, scalarIndex: 0, text: fullSeed)
        let snapArtifact = try seedRuntime.snapshot()

        // 2. Measure opening `ArcaObservableDocument` + attaching `ArcaEditorTextView` from snapshot
        let openStart = DispatchTime.now().uptimeNanoseconds
        let doc = try await ArcaObservableDocument.fromSnapshot(
            snapshotBytes: snapArtifact.snapshotBlobBytes,
            actorId: actorId,
            primaryTextId: textId,
            documentId: docId,
            scopeId: scopeId
        )
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        textStorage.addLayoutManager(layoutManager)
        let textContainer = NSTextContainer(containerSize: NSSize(width: 800, height: 10_000))
        layoutManager.addTextContainer(textContainer)
        let editor = ArcaEditorTextView(
            frame: NSRect(x: 0, y: 0, width: 800, height: 600),
            textContainer: textContainer
        )
        editor.attach(to: doc)
        let openEnd = DispatchTime.now().uptimeNanoseconds
        let snapshotOpenMs = Double(openEnd - openStart) / 1_000_000.0

        let initialFullReplacements = editor.fullTextReplacementsCount

        // Place caret in the middle of the 100k-scalar document (at scalar 50,000)
        let midScalar = UInt64(baseScalars / 2)
        try await doc.updateSelection(scalarRange: ArcaScalarRange(start: midScalar, end: midScalar))

        // 3. Warm-up iterations on the real `ArcaEditorTextView.insertText` path
        for _ in 0..<warmUpIterations {
            editor.insertText("a", replacementRange: NSRange(location: NSNotFound, length: 0))
            await doc.flushPendingUIEdits()
        }

        // 4. Measured local insertion iterations on the real editor path
        var samplesMs: [Double] = []
        samplesMs.reserveCapacity(measuredIterations)
        for _ in 0..<measuredIterations {
            let t0 = DispatchTime.now().uptimeNanoseconds
            editor.insertText("x", replacementRange: NSRange(location: NSNotFound, length: 0))
            await doc.flushPendingUIEdits()
            let t1 = DispatchTime.now().uptimeNanoseconds
            samplesMs.append(Double(t1 - t0) / 1_000_000.0)
        }

        // 5. Verify multi-scalar run emits exactly 1 renderer patch (not 1 patch per scalar)
        let patchesBeforeRun = editor.appliedTextPatches
        let multiScalarString = "MultiScalarRun16"
        editor.insertText(multiScalarString, replacementRange: NSRange(location: NSNotFound, length: 0))
        await doc.flushPendingUIEdits()
        let patchesForMultiScalarRun = editor.appliedTextPatches - patchesBeforeRun

        let fullTextReplacementsAfterAttach = editor.fullTextReplacementsCount - initialFullReplacements

        let sorted = samplesMs.sorted()
        let p50Index = min(sorted.count - 1, sorted.count / 2)
        let p99Index = min(sorted.count - 1, Int(Double(sorted.count - 1) * 0.99))
        let p50Ms = sorted[p50Index]
        let p99Ms = sorted[p99Index]
        let maxMs = sorted.last ?? 0.0

        let finalVisibleScalars = doc.primaryTextBuffer.totalScalarCount
        let finalUtf16Units = doc.primaryTextBuffer.totalUtf16Count
        let finalUtf8Bytes = doc.primaryVisibleText.utf8.count
        let totalRuns = 1 + warmUpIterations + measuredIterations + 1

        let gatesPassed = p50Ms < 2.0
            && p99Ms < 8.0
            && fullTextReplacementsAfterAttach == 0
            && patchesForMultiScalarRun == 1

        return ArcaEditorLatencyReport(
            documentUtf8Bytes: finalUtf8Bytes,
            visibleScalars: finalVisibleScalars,
            utf16Units: finalUtf16Units,
            tombstoneRatio: 0.0,
            runCount: totalRuns,
            concurrencyShape: "single-local-editor-at-100k-scalars",
            warmUpIterations: warmUpIterations,
            measuredIterations: measuredIterations,
            localInsertP50Ms: p50Ms,
            localInsertP99Ms: p99Ms,
            localInsertMaxMs: maxMs,
            snapshotOpenMs: snapshotOpenMs,
            fullTextReplacementsAfterAttach: fullTextReplacementsAfterAttach,
            multiScalarRunLength: multiScalarString.unicodeScalars.count,
            patchesForMultiScalarRun: patchesForMultiScalarRun,
            gatesPassed: gatesPassed
        )
    }
}
#endif
