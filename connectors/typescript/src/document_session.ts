import { applyConnectorTextPatches } from "./conformance";
import {
  assertValidScalarIndex,
  bytesToLowerHex,
  hexToFixedBytes,
} from "./core_types";

export { bytesToLowerHex, hexToFixedBytes } from "./core_types";
import {
  ArcaRuntime,
  createArcaError,
  isArcaError,
  type AnchorAssociation,
  type ApplyResult,
  type ChartProjectionSnapshot,
  type CommandResult,
  type CommitResult,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type MarkBoundaryMode,
  type MarkValueInput,
  type MarkValueSpec,
  type Patch,
  type RuntimeCommandSpec,
  type RuntimeIds,
  type ScalarRange,
  type SnapshotArtifact,
  type TableProjectionSnapshot,
  type Utf16Range,
  type WasmRuntimeBindings,
} from "./runtime_core";
import type { CborValue } from "./cbor_codec";
import {
  dateValue,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  footnoteReferenceValue,
  inlineEquationValue,
  mentionValue,
  type CommentStatus,
  type InlineKind,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type RegistryKey,
} from "./host_command";
import type {
  CommentView,
  ComponentView,
  EffectiveRegistryEntryView,
  ReferenceResolutionView,
  TextView,
} from "./read_surface";
import {
  decodeSuccessorReapplyPlan,
  type ArcaDocumentSeal,
  type ArcaPredecessorLink,
  type ArcaSuccessorReapplyPlan,
} from "./reapply_plan";
import { computeChangeIdHex } from "./wire_frames";

export interface SeededSuccessorSessionResult {
  readonly predecessor: ArcaPredecessorLink;
  readonly seedActorIdHex: string;
  readonly seedChanges: readonly Uint8Array[];
  readonly session: ArcaDocumentSession;
}

export type SelectionAffinity = "backward" | "forward";

export interface SelectionAnchorPair {
  readonly textIdHex: string;
  readonly startAnchorBytes: Uint8Array;
  readonly endAnchorBytes: Uint8Array;
  readonly affinity: SelectionAffinity;
}

export interface TypingMarkSpec {
  readonly key: string;
  readonly value: MarkValueInput;
  readonly boundaryMode: MarkBoundaryMode;
}

export type PatchEventSource =
  | "local"
  | "remote"
  | "undo"
  | "redo"
  | "transaction"
  | "resync";

export interface ArcaPatchStreamEvent {
  readonly revision: number;
  readonly source: PatchEventSource;
  readonly changeIdHex: string | null;
  readonly stateHashHex: string;
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
}

export interface ArcaDocumentSessionSnapshot {
  readonly revision: number;
  readonly stateHashHex: string;
  readonly canUndoLocal: boolean;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly pendingOutboundCount: number;
}

export interface ReplaceFromSnapshotOptions {
  readonly expectedSnapshotStateHashHex?: string;
  readonly expectedTailStateHashHex?: string;
  readonly requireNonDestructive?: boolean;
}

const graphemeSegmenter =
  typeof Intl !== "undefined" && typeof Intl.Segmenter === "function"
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

function graphemeScalarBoundaries(text: string): number[] {
  const boundaries: number[] = [0];
  if (text.length === 0) {
    return boundaries;
  }
  if (graphemeSegmenter) {
    let scalarAcc = 0;
    for (const seg of graphemeSegmenter.segment(text)) {
      let segScalars = 0;
      for (const _cp of seg.segment) {
        segScalars += 1;
      }
      scalarAcc += segScalars;
      boundaries.push(scalarAcc);
    }
    return boundaries;
  }
  let scalarAcc = 0;
  for (const _cp of text) {
    scalarAcc += 1;
    boundaries.push(scalarAcc);
  }
  return boundaries;
}

/**
 * Platform text/input bridge primitives converting between JavaScript UTF-16
 * code-unit offsets, Unicode scalar indexes (`RText` coordinate space), and
 * extended grapheme cluster boundaries (`specs/005-text-engine.md`, `specs/012-native-rendering-sdk.md`).
 */
export const ArcaTextBridge = {
  /**
   * Returns the total number of Unicode scalar values in `text`.
   */
  scalarCount(text: string): number {
    let count = 0;
    for (const _cp of text) {
      count += 1;
    }
    return count;
  },

  /**
   * Converts a Unicode scalar index in `text` to a UTF-16 code-unit offset,
   * clamping `scalarIndex` to `[0, scalarCount(text)]`.
   */
  scalarIndexToUtf16Offset(text: string, scalarIndex: number): number {
    const target = Math.max(0, Math.trunc(scalarIndex));
    if (target === 0 || text.length === 0) {
      return 0;
    }
    let currentScalar = 0;
    let utf16Offset = 0;
    for (const cp of text) {
      if (currentScalar >= target) {
        break;
      }
      utf16Offset += cp.length;
      currentScalar += 1;
    }
    return utf16Offset;
  },

  /**
   * Converts a UTF-16 code-unit offset in `text` to a Unicode scalar index.
   * If `utf16Offset` falls on a trailing surrogate code unit, it clamps down
   * to the leading surrogate's scalar index.
   */
  utf16OffsetToScalarIndex(text: string, utf16Offset: number): number {
    const clampedUtf16 = Math.max(0, Math.min(text.length, Math.trunc(utf16Offset)));
    if (clampedUtf16 === 0) {
      return 0;
    }
    let currentScalar = 0;
    let currentUtf16 = 0;
    for (const cp of text) {
      const nextUtf16 = currentUtf16 + cp.length;
      if (nextUtf16 > clampedUtf16) {
        return currentScalar;
      }
      currentUtf16 = nextUtf16;
      currentScalar += 1;
      if (currentUtf16 === clampedUtf16) {
        return currentScalar;
      }
    }
    return currentScalar;
  },

  /**
   * Converts a Unicode `ScalarRange` in `text` to a `Utf16Range` (`{ start, len }`).
   */
  scalarRangeToUtf16Range(text: string, range: ScalarRange): Utf16Range {
    const start = ArcaTextBridge.scalarIndexToUtf16Offset(
      text,
      range.startScalar,
    );
    const end = ArcaTextBridge.scalarIndexToUtf16Offset(
      text,
      Math.max(range.startScalar, range.endScalar),
    );
    return Object.freeze({
      start,
      len: Math.max(0, end - start),
    });
  },

  /**
   * Converts a UTF-16 `[startUtf16, endUtf16]` selection in `text` to a `ScalarRange`.
   */
  utf16RangeToScalarRange(
    text: string,
    startUtf16: number,
    endUtf16: number,
  ): ScalarRange {
    const loUtf16 = Math.min(startUtf16, endUtf16);
    const hiUtf16 = Math.max(startUtf16, endUtf16);
    const startScalar = ArcaTextBridge.utf16OffsetToScalarIndex(text, loUtf16);
    const endScalar = ArcaTextBridge.utf16OffsetToScalarIndex(text, hiUtf16);
    return Object.freeze({
      startScalar,
      endScalar: Math.max(startScalar, endScalar),
    });
  },

  /**
   * Returns the previous extended grapheme cluster boundary scalar index before `fromScalarIndex`.
   */
  previousGraphemeScalarIndex(text: string, fromScalarIndex: number): number {
    const boundaries = graphemeScalarBoundaries(text);
    const target = Math.max(0, Math.trunc(fromScalarIndex));
    let previous = 0;
    for (const b of boundaries) {
      if (b >= target) {
        return previous;
      }
      previous = b;
    }
    return previous;
  },

  /**
   * Returns the next extended grapheme cluster boundary scalar index after `fromScalarIndex`.
   */
  nextGraphemeScalarIndex(text: string, fromScalarIndex: number): number {
    const boundaries = graphemeScalarBoundaries(text);
    const target = Math.max(0, Math.trunc(fromScalarIndex));
    for (const b of boundaries) {
      if (b > target) {
        return b;
      }
    }
    return boundaries[boundaries.length - 1] ?? 0;
  },

  /**
   * Clamps `scalarIndex` down to the nearest extended grapheme cluster boundary.
   */
  clampToGraphemeBoundaryScalarIndex(text: string, scalarIndex: number): number {
    const boundaries = graphemeScalarBoundaries(text);
    const target = Math.max(0, Math.trunc(scalarIndex));
    let chosen = 0;
    for (const b of boundaries) {
      if (b <= target) {
        chosen = b;
      } else {
        break;
      }
    }
    return chosen;
  },

  /**
   * Captures a selection range (`ScalarRange`) as a pair of `text-anchor-v1`
   * relative anchors on `runtime`.
   */
  captureSelectionAnchors(
    runtime: ArcaRuntime,
    textIdHex: string,
    range: ScalarRange,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    const normalizedTextId = textIdHex.toLowerCase();
    const rawStart = assertValidScalarIndex(
      range.startScalar,
      "range.startScalar",
    );
    const rawEnd = assertValidScalarIndex(range.endScalar, "range.endScalar");
    const startScalar = Math.min(rawStart, rawEnd);
    const endScalar = Math.max(rawStart, rawEnd);
    if (startScalar === endScalar) {
      const assoc: AnchorAssociation =
        affinity === "forward" ? "AfterConcurrent" : "BeforeConcurrent";
      const blob = runtime.anchorAt(normalizedTextId, startScalar, assoc);
      return Object.freeze({
        textIdHex: normalizedTextId,
        startAnchorBytes: blob,
        endAnchorBytes: new Uint8Array(blob),
        affinity,
      });
    }
    const startBlob = runtime.anchorAt(
      normalizedTextId,
      startScalar,
      "AfterConcurrent",
    );
    const endBlob = runtime.anchorAt(
      normalizedTextId,
      endScalar,
      "BeforeConcurrent",
    );
    return Object.freeze({
      textIdHex: normalizedTextId,
      startAnchorBytes: startBlob,
      endAnchorBytes: endBlob,
      affinity,
    });
  },

  /**
   * Resolves a `SelectionAnchorPair` against `runtime` into a normalized `ScalarRange`.
   */
  resolveSelectionAnchors(
    runtime: ArcaRuntime,
    anchors: SelectionAnchorPair,
  ): ScalarRange {
    const a = runtime.resolveAnchor(anchors.startAnchorBytes);
    const b = runtime.resolveAnchor(anchors.endAnchorBytes);
    return Object.freeze({
      startScalar: Math.min(a, b),
      endScalar: Math.max(a, b),
    });
  },
};

export interface IMECommitPayload {
  readonly replacementRangeScalar: ScalarRange;
  readonly committedText: string;
}

/**
 * Tracks uncommitted IME composition (preedit / marked text) purely on the
 * UI side so that intermediate `compositionstart` / `compositionupdate` events
 * never emit CRDT operations until `commitComposition()` is called (`specs/005-text-engine.md` §14).
 */
export class IMECompositionState {
  private active = false;
  private marked = "";
  private replacementRange: ScalarRange = { startScalar: 0, endScalar: 0 };
  private selectedInMarked: ScalarRange = { startScalar: 0, endScalar: 0 };

  get isComposing(): boolean {
    return this.active;
  }

  get markedText(): string {
    return this.marked;
  }

  get replacementRangeScalar(): ScalarRange {
    return this.replacementRange;
  }

  get selectedRangeInMarkedScalar(): ScalarRange {
    return this.selectedInMarked;
  }

  startComposition(
    replacementRangeScalar: ScalarRange,
    initialMarkedText = "",
  ): void {
    const lo = Math.max(
      0,
      Math.min(
        replacementRangeScalar.startScalar,
        replacementRangeScalar.endScalar,
      ),
    );
    const hi = Math.max(
      lo,
      replacementRangeScalar.startScalar,
      replacementRangeScalar.endScalar,
    );
    const markedScalars = ArcaTextBridge.scalarCount(initialMarkedText);
    this.active = true;
    this.replacementRange = Object.freeze({ startScalar: lo, endScalar: hi });
    this.marked = initialMarkedText;
    this.selectedInMarked = Object.freeze({
      startScalar: markedScalars,
      endScalar: markedScalars,
    });
  }

  updateComposition(
    markedText: string,
    selectedRangeInMarkedScalar?: ScalarRange,
  ): void {
    if (!this.active) {
      this.startComposition({ startScalar: 0, endScalar: 0 }, markedText);
    } else {
      this.marked = markedText;
    }
    const maxScalars = ArcaTextBridge.scalarCount(markedText);
    if (selectedRangeInMarkedScalar) {
      const s = Math.max(
        0,
        Math.min(maxScalars, selectedRangeInMarkedScalar.startScalar),
      );
      const e = Math.max(
        s,
        Math.min(maxScalars, selectedRangeInMarkedScalar.endScalar),
      );
      this.selectedInMarked = Object.freeze({ startScalar: s, endScalar: e });
    } else {
      this.selectedInMarked = Object.freeze({
        startScalar: maxScalars,
        endScalar: maxScalars,
      });
    }
  }

  cancelComposition(): void {
    this.active = false;
    this.marked = "";
    this.replacementRange = Object.freeze({ startScalar: 0, endScalar: 0 });
    this.selectedInMarked = Object.freeze({ startScalar: 0, endScalar: 0 });
  }

  commitComposition(finalText?: string): IMECommitPayload | null {
    if (!this.active && finalText === undefined) {
      return null;
    }
    const committedText = finalText ?? this.marked;
    const replacementRangeScalar = this.replacementRange;
    this.cancelComposition();
    return Object.freeze({
      replacementRangeScalar,
      committedText,
    });
  }

  /**
   * Renders a display preview string combining `committedText` with any active
   * uncommitted `markedText` at `replacementRangeScalar`.
   */
  previewText(committedText: string): string {
    if (!this.active) {
      return committedText;
    }
    const utf16Range = ArcaTextBridge.scalarRangeToUtf16Range(
      committedText,
      this.replacementRange,
    );
    return (
      committedText.slice(0, utf16Range.start) +
      this.marked +
      committedText.slice(utf16Range.start + utf16Range.len)
    );
  }
}

/**
 * High-level reactive document session over `ArcaRuntime`.
 *
 * Provides:
 * - Synchronous local command commits that never wait for network durability or relay ack
 * - Incremental UTF-16 patch-stream subscriptions (`subscribePatches`)
 * - Incremental UTF-16 text projection cache updated directly from `Patch[]`
 * - `text-anchor-v1` selection anchor capture/resolution and automatic selection remapping
 * - SPEC-005 §13.3 empty-selection typing attributes (`typingMarks`)
 * - Extended grapheme cluster navigation and deletion helpers
 * - Selective local insertion undo stack (`undoLastLocalChange`)
 * - Outbound canonical `Change` queue for `ArcaRelaySyncSession`
 */
export class ArcaDocumentSession {
  private readonly stateListeners = new Set<() => void>();
  private readonly patchListeners = new Set<
    (event: ArcaPatchStreamEvent) => void
  >();
  private readonly outboundListeners = new Set<
    (changeBytes: Uint8Array) => void
  >();
  private readonly textCache = new Map<string, string>();
  private readonly trackedSelections = new Map<string, SelectionAnchorPair>();
  private readonly activeTypingMarks = new Map<string, TypingMarkSpec>();
  private readonly localUndoStack: string[] = [];
  private readonly outboundQueue: Uint8Array[] = [];
  private revision = 0;
  private selectionRev = 0;
  private openTxCount = 0;
  private readonly liveOpenTxHandles = new Set<bigint>();
  private hadRemoteApplyWhileTxOpen = false;
  private lastStateHashHex: string;
  private currentSnapshot: ArcaDocumentSessionSnapshot;
  public ids: RuntimeIds;

  constructor(
    private runtime: ArcaRuntime,
    ids?: RuntimeIds,
  ) {
    const resolvedIds: RuntimeIds = Object.freeze({
      documentIdHex: runtime.documentIdHex,
      scopeIdHex: runtime.scopeIdHex,
      actorIdHex: runtime.actorIdHex,
    });
    if (ids !== undefined) {
      if (
        ids.documentIdHex.toLowerCase() !== resolvedIds.documentIdHex ||
        ids.scopeIdHex.toLowerCase() !== resolvedIds.scopeIdHex ||
        ids.actorIdHex.toLowerCase() !== resolvedIds.actorIdHex
      ) {
        throw createArcaError(
          "InvalidRange",
          "Explicit RuntimeIds do not match runtime documentId, scopeId, or actorId",
        );
      }
    }
    this.ids = resolvedIds;
    this.lastStateHashHex = runtime.isDisposed() ? "" : runtime.stateHashHex();
    this.currentSnapshot = this.buildSnapshot();
  }

  static create(
    ids: RuntimeIds,
    bindings?: WasmRuntimeBindings,
  ): ArcaDocumentSession {
    return new ArcaDocumentSession(ArcaRuntime.create(ids, bindings), ids);
  }

  static fromSnapshot(
    snapshotBytes: Uint8Array,
    actorIdHex: string,
    ids?: RuntimeIds,
    bindings?: WasmRuntimeBindings,
  ): ArcaDocumentSession {
    const runtime = ArcaRuntime.fromSnapshot(
      snapshotBytes,
      actorIdHex,
      bindings,
    );
    try {
      return new ArcaDocumentSession(runtime, ids);
    } catch (err) {
      runtime.free();
      throw err;
    }
  }

  subscribe = (listener: () => void): (() => void) => {
    this.stateListeners.add(listener);
    return () => {
      this.stateListeners.delete(listener);
    };
  };

  subscribePatches = (
    listener: (event: ArcaPatchStreamEvent) => void,
  ): (() => void) => {
    this.patchListeners.add(listener);
    return () => {
      this.patchListeners.delete(listener);
    };
  };

  subscribeOutboundChanges = (
    listener: (changeBytes: Uint8Array) => void,
  ): (() => void) => {
    this.outboundListeners.add(listener);
    return () => {
      this.outboundListeners.delete(listener);
    };
  };

  getSnapshot = (): ArcaDocumentSessionSnapshot => this.currentSnapshot;

  /**
   * Drains all queued local outbound canonical `Change` byte payloads for transmission
   * over `ArcaRelaySyncSession`.
   */
  drainOutboundChanges(): Uint8Array[] {
    if (this.outboundQueue.length === 0) {
      return [];
    }
    const drained = this.outboundQueue.splice(0, this.outboundQueue.length);
    this.currentSnapshot = this.buildSnapshot();
    this.notifyStateListeners();
    return drained;
  }

  /**
   * Re-prepends unacknowledged outbound change batches to the front of the
   * outbound queue so they are retried in causal order on the next connection.
   */
  requeueOutboundChanges(changes: readonly Uint8Array[]): void {
    if (changes.length === 0) {
      return;
    }
    this.outboundQueue.unshift(...changes.map((c) => new Uint8Array(c)));
    this.currentSnapshot = this.buildSnapshot();
    this.notifyStateListeners();
  }

  pendingOutboundChangeCount(): number {
    return this.outboundQueue.length;
  }

  canUndoLocal(): boolean {
    return this.localUndoStack.length > 0;
  }

  visibleText(textIdHex: string): string {
    const key = textIdHex.toLowerCase();
    const cached = this.textCache.get(key);
    if (cached !== undefined) {
      return cached;
    }
    const fresh = this.runtime.visibleText(key);
    this.textCache.set(key, fresh);
    return fresh;
  }

  stateHashHex(): string {
    if (this.runtime.isDisposed() || this.openTxCount > 0) {
      return this.runtime.stateHashHex();
    }
    return this.lastStateHashHex;
  }

  selectionRevision(): number {
    return this.selectionRev;
  }

  officialRegistrySha256Hex(): string {
    return this.runtime.officialRegistrySha256Hex();
  }

  snapshot(): SnapshotArtifact {
    return this.runtime.snapshot();
  }

  versionSummary(): {
    readonly actorMax: readonly {
      readonly actorIdHex: string;
      readonly sequence: number;
    }[];
    readonly headsHex: readonly string[];
  } {
    const meta = extractCanonicalStateMetadata(
      this.runtime.snapshot().canonicalStateBytes,
    );
    return Object.freeze({
      actorMax: meta.actorMax,
      headsHex: meta.headsHex,
    });
  }

  replaceFromSnapshot(
    snapshotBytes: Uint8Array,
    tailChanges: readonly Uint8Array[] = [],
    localChangesToReapply: readonly Uint8Array[] = [],
    options?: ReplaceFromSnapshotOptions,
  ): {
    readonly snapshotStateHashHex: string;
    readonly tailStateHashHex: string;
    readonly finalStateHashHex: string;
  } {
    const nextRuntime = this.runtime.restoreFromSnapshot(snapshotBytes);
    let snapshotStateHashHex = "";
    let tailStateHashHex = "";
    let finalStateHashHex = "";
    try {
      snapshotStateHashHex = nextRuntime.stateHashHex();
      if (options?.expectedSnapshotStateHashHex !== undefined) {
        const expectedSnap = options.expectedSnapshotStateHashHex.toLowerCase();
        if (snapshotStateHashHex !== expectedSnap) {
          throw Object.freeze({
            ...createArcaError(
              "StateHashDiverged",
              `SnapshotStart state_hash mismatch: local=${snapshotStateHashHex} server=${expectedSnap}`,
            ),
            localStateHashHex: snapshotStateHashHex,
            serverStateHashHex: expectedSnap,
          });
        }
      }
      if (tailChanges.length > 0) {
        nextRuntime.applyChanges(tailChanges);
      }
      tailStateHashHex = nextRuntime.stateHashHex();
      if (options?.expectedTailStateHashHex !== undefined) {
        const expectedTail = options.expectedTailStateHashHex.toLowerCase();
        if (tailStateHashHex !== expectedTail) {
          throw Object.freeze({
            ...createArcaError(
              "StateHashDiverged",
              `CatchUpBatch state_hash mismatch: local=${tailStateHashHex} server=${expectedTail}`,
            ),
            localStateHashHex: tailStateHashHex,
            serverStateHashHex: expectedTail,
          });
        }
      }
      const localApplyResults: ApplyResult[] = [];
      for (const change of localChangesToReapply) {
        localApplyResults.push(nextRuntime.applyChange(change));
      }
      finalStateHashHex = nextRuntime.stateHashHex();
      if (options?.requireNonDestructive === true) {
        const currentLocalHash = this.stateHashHex();
        for (const applyResult of localApplyResults) {
          if (applyResult.acceptedChanges === 0 || applyResult.pendingChanges > 0) {
            throw Object.freeze({
              ...createArcaError(
                "StateHashDiverged",
                "Snapshot catch-up could not cleanly accept local outbound changes",
              ),
              localStateHashHex: currentLocalHash,
              serverStateHashHex: tailStateHashHex,
            });
          }
        }
        const preCoverage = extractSnapshotCoverage(
          this.runtime.snapshot().snapshotBlobBytes,
        );
        if (preCoverage.actorClock.size > 0) {
          const localIds = new Set(
            localChangesToReapply.map((change) => computeChangeIdHex(change)),
          );
          const nextCoverage = extractSnapshotCoverage(
            nextRuntime.snapshot().snapshotBlobBytes,
          );
          for (const [clockKey, changeIdHex] of preCoverage.actorClock.entries()) {
            if (localIds.has(changeIdHex)) {
              continue;
            }
            if (
              nextCoverage.actorClock.get(clockKey) !== changeIdHex &&
              !nextCoverage.quarantinedHex.has(changeIdHex)
            ) {
              throw Object.freeze({
                ...createArcaError(
                  "StateHashDiverged",
                  `Snapshot catch-up is missing committed local clock entry ${clockKey} (${changeIdHex})`,
                ),
                localStateHashHex: currentLocalHash,
                serverStateHashHex: tailStateHashHex,
              });
            }
          }
        }
      }
    } catch (error) {
      nextRuntime.free();
      throw error;
    }

    const priorRanges = new Map<
      string,
      { readonly range: ScalarRange; readonly affinity: SelectionAffinity }
    >();
    for (const [textIdHex, pair] of this.trackedSelections.entries()) {
      let range: ScalarRange = { startScalar: 0, endScalar: 0 };
      try {
        range = ArcaTextBridge.resolveSelectionAnchors(this.runtime, pair);
      } catch {
        range = { startScalar: 0, endScalar: 0 };
      }
      priorRanges.set(textIdHex, { range, affinity: pair.affinity });
    }

    const oldRuntime = this.runtime;
    this.runtime = nextRuntime;
    oldRuntime.free();

    this.ids = Object.freeze({
      documentIdHex: nextRuntime.documentIdHex,
      scopeIdHex: nextRuntime.scopeIdHex,
      actorIdHex: nextRuntime.actorIdHex,
    });
    this.textCache.clear();
    this.localUndoStack.length = 0;

    for (const [textIdHex, pair] of [...this.trackedSelections.entries()]) {
      let textView: TextView;
      try {
        textView = nextRuntime.readText(textIdHex);
      } catch (err) {
        if (isArcaError(err) && err.code === "InvalidRange") {
          this.trackedSelections.delete(textIdHex);
          continue;
        }
        throw err;
      }
      try {
        this.resolveSelectionAnchors(pair);
      } catch {
        const prior = priorRanges.get(textIdHex) ?? {
          range: { startScalar: 0, endScalar: 0 },
          affinity: pair.affinity,
        };
        const maxScalars = ArcaTextBridge.scalarCount(textView.visible);
        const clampedStart = Math.max(
          0,
          Math.min(maxScalars, prior.range.startScalar),
        );
        const clampedEnd = Math.max(
          clampedStart,
          Math.min(maxScalars, prior.range.endScalar),
        );
        this.trackedSelections.set(
          textIdHex,
          ArcaTextBridge.captureSelectionAnchors(
            nextRuntime,
            textIdHex,
            { startScalar: clampedStart, endScalar: clampedEnd },
            prior.affinity,
          ),
        );
      }
    }

    if (localChangesToReapply.length > 0) {
      this.outboundQueue.unshift(
        ...localChangesToReapply.map((c) => new Uint8Array(c)),
      );
    }

    this.lastStateHashHex = finalStateHashHex;
    this.liveOpenTxHandles.clear();
    this.openTxCount = 0;
    this.hadRemoteApplyWhileTxOpen = false;
    this.selectionRev += 1;
    this.revision += 1;
    this.currentSnapshot = this.buildSnapshot();
    const event: ArcaPatchStreamEvent = Object.freeze({
      revision: this.revision,
      source: "resync",
      changeIdHex: null,
      stateHashHex: finalStateHashHex,
      patchFormatVersion: 1,
      patchesBytes: new Uint8Array([0x80]),
      patches: Object.freeze([]),
    });
    this.notifyPatchListeners(event);
    this.notifyStateListeners();

    return Object.freeze({
      snapshotStateHashHex,
      tailStateHashHex,
      finalStateHashHex,
    });
  }

  anchorAt(
    textIdHex: string,
    scalarIndex: number,
    association: AnchorAssociation,
  ): Uint8Array {
    return this.runtime.anchorAt(textIdHex, scalarIndex, association);
  }

  resolveAnchor(anchorBytes: Uint8Array): number {
    return this.runtime.resolveAnchor(anchorBytes);
  }

  captureSelectionAnchors(
    textIdHex: string,
    range: ScalarRange,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    return ArcaTextBridge.captureSelectionAnchors(
      this.runtime,
      textIdHex,
      range,
      affinity,
    );
  }

  resolveSelectionAnchors(anchors: SelectionAnchorPair): ScalarRange {
    return ArcaTextBridge.resolveSelectionAnchors(this.runtime, anchors);
  }

  captureSelectionAnchorsUtf16(
    textIdHex: string,
    startUtf16: number,
    endUtf16: number,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    const text = this.visibleText(textIdHex);
    const scalarRange = ArcaTextBridge.utf16RangeToScalarRange(
      text,
      startUtf16,
      endUtf16,
    );
    return this.captureSelectionAnchors(textIdHex, scalarRange, affinity);
  }

  resolveSelectionAnchorsUtf16(anchors: SelectionAnchorPair): Utf16Range {
    const text = this.visibleText(anchors.textIdHex);
    const scalarRange = this.resolveSelectionAnchors(anchors);
    return ArcaTextBridge.scalarRangeToUtf16Range(text, scalarRange);
  }

  /**
   * Registers a tracked selection for `textIdHex` in Unicode scalar coordinates.
   * Subsequent local or remote changes automatically remap the selection via `text-anchor-v1`.
   */
  setTrackedSelectionScalar(
    textIdHex: string,
    range: ScalarRange,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    assertValidScalarIndex(range.startScalar, "range.startScalar");
    assertValidScalarIndex(range.endScalar, "range.endScalar");
    const key = textIdHex.toLowerCase();
    const previous = this.trackedSelections.get(key);
    const previousRange = previous
      ? this.resolveSelectionAnchors(previous)
      : { startScalar: 0, endScalar: 0 };
    const pair = this.captureSelectionAnchors(key, range, affinity);
    const normalizedNewRange = this.resolveSelectionAnchors(pair);
    this.trackedSelections.set(key, pair);
    this.selectionRev += 1;
    // SPEC-005 §13.3: clear empty-selection typing attributes on explicit caret movement.
    if (
      previousRange.startScalar !== normalizedNewRange.startScalar ||
      previousRange.endScalar !== normalizedNewRange.endScalar
    ) {
      this.activeTypingMarks.clear();
    }
    return pair;
  }

  setTrackedSelectionUtf16(
    textIdHex: string,
    startUtf16: number,
    endUtf16: number,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    const key = textIdHex.toLowerCase();
    const text = this.visibleText(key);
    const scalarRange = ArcaTextBridge.utf16RangeToScalarRange(
      text,
      startUtf16,
      endUtf16,
    );
    return this.setTrackedSelectionScalar(key, scalarRange, affinity);
  }

  trackedSelectionScalar(textIdHex: string): ScalarRange {
    const pair = this.trackedSelections.get(textIdHex.toLowerCase());
    if (!pair) {
      return Object.freeze({ startScalar: 0, endScalar: 0 });
    }
    return this.resolveSelectionAnchors(pair);
  }

  trackedSelectionUtf16(textIdHex: string): Utf16Range {
    const pair = this.trackedSelections.get(textIdHex.toLowerCase());
    if (!pair) {
      return Object.freeze({ start: 0, len: 0 });
    }
    return this.resolveSelectionAnchorsUtf16(pair);
  }

  // SPEC-005 §13.3 Empty-selection typing attributes
  setTypingMark(
    key: string,
    value: MarkValueInput,
    boundaryMode: MarkBoundaryMode = "Expanding",
  ): void {
    this.activeTypingMarks.set(
      key,
      Object.freeze({ key, value, boundaryMode }),
    );
  }

  clearTypingMark(key: string): void {
    this.activeTypingMarks.delete(key);
  }

  clearAllTypingMarks(): void {
    this.activeTypingMarks.clear();
  }

  typingMarks(): readonly TypingMarkSpec[] {
    return Object.freeze([...this.activeTypingMarks.values()]);
  }

  insertText(
    textIdHex: string,
    scalarIndex: number,
    text: string,
  ): CommitResult {
    const result = this.runtime.insertText(textIdHex, scalarIndex, text);
    this.localUndoStack.push(result.changeIdHex);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /**
   * Inserts one inline atom of `kind` at the visible gap `scalarIndex` through the host command
   * `InsertInline` (ADR-0024 decision 1), and records the commit like any local command. The change
   * is undoable like an insertion. The patches are `TextInserted` then `InlineChanged`.
   */
  insertInline(
    textIdHex: string,
    scalarIndex: number,
    kind: InlineKind,
    value: CborValue,
  ): CommitResult {
    const result = this.runtime.insertInline(textIdHex, scalarIndex, kind, value);
    this.localUndoStack.push(result.changeIdHex);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** Inserts a mention (`ref`, and an optional `label`) at a visible gap. */
  insertMention(
    textIdHex: string,
    scalarIndex: number,
    ref: string,
    label?: string,
  ): CommitResult {
    return this.insertInline(textIdHex, scalarIndex, "core.mention", mentionValue(ref, label));
  }

  /** Inserts a date at a visible gap. */
  insertDate(textIdHex: string, scalarIndex: number, value: string): CommitResult {
    return this.insertInline(textIdHex, scalarIndex, "core.date", dateValue(value));
  }

  /** Inserts an inline equation (TeX source) at a visible gap. */
  insertInlineEquation(textIdHex: string, scalarIndex: number, tex: string): CommitResult {
    return this.insertInline(
      textIdHex,
      scalarIndex,
      "core.inline-equation",
      inlineEquationValue(tex),
    );
  }

  /** Inserts a footnote reference (the identifier of its footnote) at a visible gap. */
  insertFootnoteReference(
    textIdHex: string,
    scalarIndex: number,
    identifier: string,
  ): CommitResult {
    return this.insertInline(
      textIdHex,
      scalarIndex,
      "core.footnote-reference",
      footnoteReferenceValue(identifier),
    );
  }

  /**
   * Inserts `text` at `scalarIndex` and atomically applies any active SPEC-005 §13.3
   * `typingMarks` in a single transaction.
   */
  insertTextWithTypingMarks(
    textIdHex: string,
    scalarIndex: number,
    text: string,
  ): CommitResult {
    const validScalarIndex = assertValidScalarIndex(scalarIndex, "scalarIndex");
    const insertedScalars = ArcaTextBridge.scalarCount(text);
    const newCaret = assertValidScalarIndex(
      validScalarIndex + insertedScalars,
      "endScalar",
    );
    const marks = this.typingMarks();
    let result: CommitResult;
    if (marks.length === 0 || insertedScalars === 0) {
      result = this.runtime.insertText(textIdHex, validScalarIndex, text);
      if (insertedScalars > 0) {
        this.localUndoStack.push(result.changeIdHex);
      }
    } else {
      const commands: RuntimeCommandSpec[] = [
        {
          kind: "insertText",
          textIdHex,
          scalarIndex: validScalarIndex,
          text,
        },
        ...marks.map(
          (m): RuntimeCommandSpec => ({
            kind: "setMark",
            textIdHex,
            startScalar: validScalarIndex,
            endScalar: newCaret,
            key: m.key,
            value: m.value,
            boundaryMode: m.boundaryMode,
          }),
        ),
      ];
      result = this.runtime.transact(true, commands);
    }
    const normalizedTextId = textIdHex.toLowerCase();
    this.trackedSelections.set(
      normalizedTextId,
      this.captureSelectionAnchors(
        normalizedTextId,
        { startScalar: newCaret, endScalar: newCaret },
        "backward",
      ),
    );
    this.selectionRev += 1;
    this.recordLocalCommit(result, "local");
    return result;
  }

  /**
   * Replaces a UTF-16 range `[startUtf16, startUtf16 + deleteLenUtf16]` in `textIdHex`
   * with `insertText` in a single transaction, applying active `typingMarks` on insertion.
   */
  replaceUtf16Range(
    textIdHex: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertStr: string,
  ): CommitResult | null {
    const currentText = this.visibleText(textIdHex);
    const scalarRange = ArcaTextBridge.utf16RangeToScalarRange(
      currentText,
      startUtf16,
      startUtf16 + Math.max(0, deleteLenUtf16),
    );
    const deleteScalars = scalarRange.endScalar - scalarRange.startScalar;
    const insertScalars = ArcaTextBridge.scalarCount(insertStr);
    if (deleteScalars === 0 && insertScalars === 0) {
      return null;
    }

    const commands: RuntimeCommandSpec[] = [];
    if (deleteScalars > 0) {
      commands.push({
        kind: "deleteText",
        textIdHex,
        startScalar: scalarRange.startScalar,
        endScalar: scalarRange.endScalar,
      });
    }
    if (insertScalars > 0) {
      commands.push({
        kind: "insertText",
        textIdHex,
        scalarIndex: scalarRange.startScalar,
        text: insertStr,
      });
      for (const mark of this.activeTypingMarks.values()) {
        commands.push({
          kind: "setMark",
          textIdHex,
          startScalar: scalarRange.startScalar,
          endScalar: scalarRange.startScalar + insertScalars,
          key: mark.key,
          value: mark.value,
          boundaryMode: mark.boundaryMode,
        });
      }
    }

    const result =
      commands.length === 1 && commands[0]!.kind === "insertText"
        ? this.runtime.insertText(
            textIdHex,
            scalarRange.startScalar,
            insertStr,
          )
        : commands.length === 1 && commands[0]!.kind === "deleteText"
          ? this.runtime.deleteText(
              textIdHex,
              scalarRange.startScalar,
              scalarRange.endScalar,
            )
          : this.runtime.transact(true, commands);

    if (
      insertScalars > 0 &&
      deleteScalars === 0 &&
      this.activeTypingMarks.size === 0
    ) {
      this.localUndoStack.push(result.changeIdHex);
    }
    const newCaret = scalarRange.startScalar + insertScalars;
    const normalizedTextId = textIdHex.toLowerCase();
    this.trackedSelections.set(
      normalizedTextId,
      this.captureSelectionAnchors(
        normalizedTextId,
        { startScalar: newCaret, endScalar: newCaret },
        "backward",
      ),
    );
    this.selectionRev += 1;
    this.recordLocalCommit(result, "local");
    return result;
  }

  deleteText(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
  ): CommitResult {
    const result = this.runtime.deleteText(textIdHex, startScalar, endScalar);
    this.recordLocalCommit(result, "local");
    return result;
  }

  moveCaretLeftByGrapheme(textIdHex: string): ScalarRange {
    const current = this.trackedSelectionScalar(textIdHex);
    const text = this.visibleText(textIdHex);
    const nextPos =
      current.startScalar !== current.endScalar
        ? current.startScalar
        : ArcaTextBridge.previousGraphemeScalarIndex(text, current.startScalar);
    const range = Object.freeze({ startScalar: nextPos, endScalar: nextPos });
    this.setTrackedSelectionScalar(textIdHex, range, "backward");
    return range;
  }

  moveCaretRightByGrapheme(textIdHex: string): ScalarRange {
    const current = this.trackedSelectionScalar(textIdHex);
    const text = this.visibleText(textIdHex);
    const nextPos =
      current.startScalar !== current.endScalar
        ? current.endScalar
        : ArcaTextBridge.nextGraphemeScalarIndex(text, current.endScalar);
    const range = Object.freeze({ startScalar: nextPos, endScalar: nextPos });
    this.setTrackedSelectionScalar(textIdHex, range, "forward");
    return range;
  }

  deleteBackwardByGrapheme(textIdHex: string): CommitResult | null {
    const current = this.trackedSelectionScalar(textIdHex);
    const text = this.visibleText(textIdHex);
    let start = current.startScalar;
    const end = current.endScalar;
    if (start === end) {
      if (start === 0) {
        return null;
      }
      start = ArcaTextBridge.previousGraphemeScalarIndex(text, start);
    }
    const result = this.runtime.deleteText(textIdHex, start, end);
    const normalizedTextId = textIdHex.toLowerCase();
    this.trackedSelections.set(
      normalizedTextId,
      this.captureSelectionAnchors(
        normalizedTextId,
        { startScalar: start, endScalar: start },
        "backward",
      ),
    );
    this.selectionRev += 1;
    this.recordLocalCommit(result, "local");
    return result;
  }

  deleteForwardByGrapheme(textIdHex: string): CommitResult | null {
    const current = this.trackedSelectionScalar(textIdHex);
    const text = this.visibleText(textIdHex);
    const start = current.startScalar;
    let end = current.endScalar;
    if (start === end) {
      const next = ArcaTextBridge.nextGraphemeScalarIndex(text, start);
      if (next === start) {
        return null;
      }
      end = next;
    }
    const result = this.runtime.deleteText(textIdHex, start, end);
    const normalizedTextId = textIdHex.toLowerCase();
    this.trackedSelections.set(
      normalizedTextId,
      this.captureSelectionAnchors(
        normalizedTextId,
        { startScalar: start, endScalar: start },
        "backward",
      ),
    );
    this.selectionRev += 1;
    this.recordLocalCommit(result, "local");
    return result;
  }

  setMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: MarkValueInput,
    boundaryMode: MarkBoundaryMode,
  ): CommitResult {
    const result = this.runtime.setMark(
      textIdHex,
      startScalar,
      endScalar,
      key,
      value,
      boundaryMode,
    );
    this.recordLocalCommit(result, "local");
    return result;
  }

  clearMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode: MarkBoundaryMode,
  ): CommitResult {
    const result = this.runtime.clearMark(
      textIdHex,
      startScalar,
      endScalar,
      key,
      boundaryMode,
    );
    this.recordLocalCommit(result, "local");
    return result;
  }

  createTextComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): CommitResult {
    const result = this.runtime.createTextComment(
      textIdHex,
      startScalar,
      endScalar,
      body,
      createdBy,
      quotedContext,
    );
    this.recordLocalCommit(result, "local");
    return result;
  }

  /**
   * Creates one root text (ADR-0022 decision 2.3, RT1) as one host-command change. The result
   * lists the identity of the text in `created` as kind `rootText`: a text exists only after this
   * command, and a host never chooses a text identity.
   */
  createRootText(): CommitResult {
    const result = this.runtime.createRootText();
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** Appends a paragraph at `blockIndex` among the attached text blocks (one host-command change). */
  createParagraph(blockIndex: number): CommitResult {
    const result = this.runtime.createParagraph(blockIndex);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** Appends a heading of `level` (1 to 6) at `blockIndex`. */
  createHeading(level: number, blockIndex: number): CommitResult {
    const result = this.runtime.createHeading(level, blockIndex);
    this.recordLocalCommit(result, "local");
    return result;
  }

  createDataset(fields: readonly DatasetFieldSpec[]): CommitResult {
    const result = this.runtime.createDataset(fields);
    this.recordLocalCommit(result, "local");
    return result;
  }

  setDatasetCell(
    datasetIdHex: string,
    rowId: string,
    fieldId: string,
    value: DatasetCellValueSpec | string | number | bigint,
  ): CommitResult {
    const result = this.runtime.setDatasetCell(
      datasetIdHex,
      rowId,
      fieldId,
      value,
    );
    this.recordLocalCommit(result, "local");
    return result;
  }

  createTableView(datasetIdHex: string): CommitResult {
    const result = this.runtime.createTableView(datasetIdHex);
    this.recordLocalCommit(result, "local");
    return result;
  }

  createChartView(
    datasetIdHex: string,
    labelFieldId: string,
    valueFieldId: string,
  ): CommitResult {
    const result = this.runtime.createChartView(
      datasetIdHex,
      labelFieldId,
      valueFieldId,
    );
    this.recordLocalCommit(result, "local");
    return result;
  }

  /**
   * Creates a comment thread on a text range through the host command `CreateComment`. The runtime
   * derives the thread identity and reports it in `created`.
   */
  createComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): CommitResult {
    const result = this.runtime.createComment(
      textIdHex,
      startScalar,
      endScalar,
      body,
      createdBy,
      quotedContext,
    );
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** Appends one reply to a comment thread through the host command `AppendComment` (tag 17). */
  appendComment(commentIdHex: string, body: string, author: string): CommitResult {
    const result = this.runtime.appendComment(commentIdHex, body, author);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** Writes a comment thread's status through the host command `SetCommentStatus` (tag 18). */
  setCommentStatus(commentIdHex: string, status: CommentStatus): CommitResult {
    const result = this.runtime.setCommentStatus(commentIdHex, status);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** Resolves a comment thread through the host command `SetCommentStatus` (tag 18). */
  resolveComment(commentIdHex: string): CommitResult {
    const result = this.runtime.resolveComment(commentIdHex);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** Reopens a comment thread through the host command `SetCommentStatus` (tag 18). */
  reopenComment(commentIdHex: string): CommitResult {
    const result = this.runtime.reopenComment(commentIdHex);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /**
   * Runs one host command (canonical CBOR in the closed `host-command` grammar) as one change and
   * records the commit like any local command.
   */
  transactHostCommand(undoable: boolean, command: Uint8Array): CommitResult {
    const result = this.runtime.transactHostCommand(undoable, command);
    this.recordLocalCommit(result, "local");
    return result;
  }

  /** The keys of the effective registry (`registry-keys`), sorted by definition hash. */
  registryKeys(): readonly RegistryKey[] {
    return this.runtime.registryKeys();
  }

  readBytes(query: Uint8Array): Uint8Array { return this.runtime.readBytes(query); }

  /** The view of one component: its definition, lifecycle, fields, and slots. */
  readComponent(componentIdHex: string): ComponentView { return this.runtime.readComponent(componentIdHex); }

  /** The attached children of the scope root or of one slot, in order. */
  readChildren(target: PlacementTarget): readonly string[] { return this.runtime.readChildren(target); }

  /** Convenience helper returning the attached children of the scope root in order. */
  rootChildren(): readonly string[] { return this.runtime.rootChildren(); }

  /** The view of one text: visible text, mark ranges, and inline atoms, in Unicode scalar values. */
  readText(textIdHex: string): TextView { return this.runtime.readText(textIdHex); }

  /** The identities of every comment thread. */
  readCommentIds(): readonly string[] { return this.runtime.readCommentIds(); }

  /** The view of one comment thread: range, status, and messages in display order. */
  readComment(commentIdHex: string): CommentView { return this.runtime.readComment(commentIdHex); }

  /** The identities of the root texts. */
  readRootTexts(): readonly string[] { return this.runtime.readRootTexts(); }

  /** Resolves one declared reference field on `componentIdHex` (read query 7). */
  resolveReference(componentIdHex: string, field: string): ReferenceResolutionView {
    return this.runtime.resolveReference(componentIdHex, field);
  }

  /** Reads every definition in the effective registry sorted by definition hash (read query 8). */
  effectiveRegistry(): readonly EffectiveRegistryEntryView[] {
    return this.runtime.effectiveRegistry();
  }

  /** Resolves a definition key to the hash that a `CreateComponent` pins (rule R-c). */
  resolveDefinition(typeId: string, schemaVersion = 1): PinnedDefinitionKey {
    return this.runtime.resolveDefinition(typeId, schemaVersion);
  }

  /** The state profiles that the runtime executes (the accessor, never a copy of the set). */
  stateProfiles(): readonly string[] {
    return this.runtime.stateProfiles();
  }

  beginTransaction(undoable = true): bigint {
    const handle = this.runtime.beginTransaction(undoable);
    this.liveOpenTxHandles.add(handle);
    this.openTxCount = this.liveOpenTxHandles.size;
    return handle;
  }

  executeCommand(
    txHandle: number | bigint,
    command: RuntimeCommandSpec,
  ): CommandResult {
    return this.runtime.executeCommand(txHandle, command);
  }

  /**
   * Runs one host step command (canonical CBOR in the closed `host-command` grammar; tag-14
   * batches are refused) inside the open transaction `txHandle`. The result lists the identities
   * created by the step so subsequent steps of the same transaction may reference them before
   * `commitTransaction(txHandle)` emits a single canonical `ChangeBody`.
   */
  executeHostCommand(
    txHandle: number | bigint,
    command: Uint8Array,
  ): CommandResult {
    return this.runtime.executeHostCommand(txHandle, command);
  }

  commitTransaction(txHandle: number | bigint): CommitResult {
    const normalizedHandle = BigInt(txHandle);
    const hadQueuedRemote = this.hadRemoteApplyWhileTxOpen;
    try {
      const result = this.runtime.commitTransaction(txHandle);
      this.liveOpenTxHandles.delete(normalizedHandle);
      this.openTxCount = this.liveOpenTxHandles.size;
      if (this.openTxCount === 0) {
        this.hadRemoteApplyWhileTxOpen = false;
      }
      if (hadQueuedRemote) {
        this.textCache.clear();
      }
      this.recordLocalCommit(result, "transaction");
      return result;
    } catch (err) {
      const actualHash = this.runtime.isDisposed()
        ? ""
        : this.runtime.stateHashHex();
      if (
        (isArcaError(err) &&
          (err.code === "UnknownTransaction" ||
            err.code === "StaleTransaction" ||
            err.code === "PreconditionFailed")) ||
        actualHash !== this.lastStateHashHex
      ) {
        this.liveOpenTxHandles.delete(normalizedHandle);
        this.openTxCount = this.liveOpenTxHandles.size;
        if (this.openTxCount === 0) {
          this.hadRemoteApplyWhileTxOpen = false;
        }
      }
      this.syncAfterTransactionDrain(actualHash);
      throw err;
    }
  }

  abortTransaction(txHandle: number | bigint): void {
    const normalizedHandle = BigInt(txHandle);
    try {
      this.runtime.abortTransaction(txHandle);
      this.liveOpenTxHandles.delete(normalizedHandle);
      this.openTxCount = this.liveOpenTxHandles.size;
      if (this.openTxCount === 0) {
        this.hadRemoteApplyWhileTxOpen = false;
      }
    } finally {
      if (!this.runtime.isDisposed()) {
        this.syncAfterTransactionDrain(this.runtime.stateHashHex());
      }
    }
  }

  transact(
    undoable: boolean,
    commands: readonly RuntimeCommandSpec[],
  ): CommitResult {
    const result = this.runtime.transact(undoable, commands);
    if (
      undoable &&
      commands.length > 0 &&
      commands.every((c) => c.kind === "insertText")
    ) {
      this.localUndoStack.push(result.changeIdHex);
    }
    this.recordLocalCommit(result, "transaction");
    return result;
  }

  undoChange(targetChangeIdHex: string): CommitResult {
    const normalizedTarget = targetChangeIdHex.toLowerCase();
    const result = this.runtime.undoChange(normalizedTarget);
    const idx = this.localUndoStack.lastIndexOf(normalizedTarget);
    if (idx >= 0) {
      this.localUndoStack.splice(idx, 1);
    }
    this.recordLocalCommit(result, "undo");
    return result;
  }

  /** Whether the runtime session undo stack holds an entry (native-abi 1.2, RM7a). */
  canUndo(): boolean {
    return this.runtime.canUndo();
  }

  /** Whether the runtime session redo stack holds an entry (native-abi 1.2, RM7a). */
  canRedo(): boolean {
    return this.runtime.canRedo();
  }

  /** Ends the current runtime session undo entry (native-abi 1.2, RM7a). */
  closeUndoGroup(): void {
    this.runtime.closeUndoGroup();
  }

  /**
   * Undoes the newest runtime session undo entry (insertions, deletions, marks, components,
   * fields, and placement) as one local change, recorded and queued like every local commit, or
   * returns `null` when there is nothing to undo (native-abi 1.2, RM7a).
   */
  undoSession(): CommitResult | null {
    const result = this.runtime.undoSession();
    if (result === undefined) {
      return null;
    }
    this.localUndoStack.length = 0;
    this.recordLocalCommit(result, "undo");
    return result;
  }

  /**
   * Redoes the newest runtime session redo entry as one local change, or returns `null` when there
   * is nothing to redo (native-abi 1.2, RM7a).
   */
  redoSession(): CommitResult | null {
    const result = this.runtime.redoSession();
    if (result === undefined) {
      return null;
    }
    this.localUndoStack.length = 0;
    this.recordLocalCommit(result, "redo");
    return result;
  }

  /** Undoes the newest recorded insertion; a failed undo keeps its entry. */
  undoLastLocalChange(): CommitResult | null {
    const target = this.localUndoStack.at(-1);
    if (target === undefined) {
      return null;
    }
    const result = this.runtime.undoChange(target);
    this.localUndoStack.pop();
    this.recordLocalCommit(result, "undo");
    return result;
  }

  applyChange(canonicalChange: Uint8Array): ApplyResult {
    const prevHash = this.lastStateHashHex;
    if (this.openTxCount > 0) {
      this.hadRemoteApplyWhileTxOpen = true;
    }
    const result = this.runtime.applyChange(canonicalChange);
    return this.recordRemoteApplyResult(result, prevHash);
  }

  applyChanges(changesOrCbor: readonly Uint8Array[] | Uint8Array): ApplyResult {
    const prevHash = this.lastStateHashHex;
    if (this.openTxCount > 0) {
      this.hadRemoteApplyWhileTxOpen = true;
    }
    const result = this.runtime.applyChanges(changesOrCbor);
    return this.recordRemoteApplyResult(result, prevHash);
  }

  resolveCommentRange(commentIdHex: string): ScalarRange {
    return this.runtime.resolveCommentRange(commentIdHex);
  }

  textBlockOrder(): readonly string[] {
    return this.runtime.textBlockOrder();
  }

  tableProjection(viewIdHex: string): TableProjectionSnapshot {
    return this.runtime.tableProjection(viewIdHex);
  }

  chartProjection(viewIdHex: string): ChartProjectionSnapshot {
    return this.runtime.chartProjection(viewIdHex);
  }

  sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
  ): ArcaDocumentSeal {
    const seal = this.runtime.sealDocument(
      successorDocumentIdHex,
      successorScopeIdHex,
    );
    this.lastStateHashHex = this.runtime.stateHashHex();
    this.revision += 1;
    this.currentSnapshot = this.buildSnapshot();
    this.notifyStateListeners();
    return seal;
  }

  isSealed(): boolean {
    return this.runtime.isSealed();
  }

  sealInfo(): ArcaDocumentSeal | null {
    return this.runtime.sealInfo();
  }

  genesisPredecessorLink(): ArcaPredecessorLink | null {
    return this.runtime.genesisPredecessorLink();
  }

  seedSuccessor(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    localActorIdHex: string,
  ): SeededSuccessorSessionResult {
    const seeded = this.runtime.seedSuccessor(
      successorDocumentIdHex,
      successorScopeIdHex,
      localActorIdHex,
    );
    try {
      const session = new ArcaDocumentSession(seeded.runtime);
      return Object.freeze({
        predecessor: seeded.predecessor,
        seedActorIdHex: seeded.seedActorIdHex,
        seedChanges: seeded.seedChanges,
        session,
      });
    } catch (err) {
      seeded.runtime.free();
      throw err;
    }
  }

  planRefusedChangesReapplication(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    refusedChanges: readonly Uint8Array[],
  ): {
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  } {
    return this.runtime.planRefusedChangesReapplication(
      successorDocumentIdHex,
      successorScopeIdHex,
      refusedChanges,
    );
  }

  planRefusedCommandsReapplication(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    refusedCommands: readonly Uint8Array[],
  ): {
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  } {
    return this.runtime.planRefusedCommandsReapplication(
      successorDocumentIdHex,
      successorScopeIdHex,
      refusedCommands,
    );
  }

  applyReapplyPlan(
    planOrBytes: ArcaSuccessorReapplyPlan | Uint8Array,
    options?: {
      readonly undoable?: boolean;
      readonly undoGroup?: string | null;
    },
  ): readonly CommitResult[] {
    const undoable = options?.undoable ?? true;
    const decodedPlan =
      planOrBytes instanceof Uint8Array
        ? decodeSuccessorReapplyPlan(planOrBytes)
        : planOrBytes;
    const commits = this.runtime.applyReapplyPlan(planOrBytes, options);
    const isSingleInsertionOnly =
      commits.length === 1 &&
      decodedPlan.steps.length > 0 &&
      decodedPlan.steps.every(
        (step) =>
          (step.kind === "insertText" && step.content.length > 0) ||
          step.kind === "insertInline",
      );
    for (const commit of commits) {
      if (undoable && isSingleInsertionOnly) {
        this.localUndoStack.push(commit.changeIdHex);
      }
      this.recordLocalCommit(commit, "transaction");
    }
    return commits;
  }

  isDisposed(): boolean {
    return this.runtime.isDisposed();
  }

  free(): void {
    this.textCache.clear();
    this.trackedSelections.clear();
    this.activeTypingMarks.clear();
    this.outboundQueue.length = 0;
    this.liveOpenTxHandles.clear();
    this.openTxCount = 0;
    this.hadRemoteApplyWhileTxOpen = false;
    this.lastStateHashHex = "";
    this.runtime.free();
    this.currentSnapshot = this.buildSnapshot();
  }

  [Symbol.dispose](): void {
    this.free();
  }

  private syncAfterTransactionDrain(actualHash: string): void {
    if (actualHash !== "" && actualHash !== this.lastStateHashHex) {
      this.textCache.clear();
      this.lastStateHashHex = actualHash;
      this.revision += 1;
      this.currentSnapshot = this.buildSnapshot();
      this.notifyStateListeners();
    }
  }

  private recordRemoteApplyResult(
    result: ApplyResult,
    prevHash: string,
  ): ApplyResult {
    if (result.patches.length > 0) {
      this.applyPatchesToCache(result.patches);
    }
    if (
      result.acceptedChanges > 0 ||
      result.patches.length > 0 ||
      result.stateHashHex !== prevHash
    ) {
      this.lastStateHashHex = result.stateHashHex;
      this.revision += 1;
      this.currentSnapshot = this.buildSnapshot();
      if (result.acceptedChanges > 0 || result.patches.length > 0) {
        const event: ArcaPatchStreamEvent = Object.freeze({
          revision: this.revision,
          source: "remote",
          changeIdHex: null,
          stateHashHex: result.stateHashHex,
          patchFormatVersion: result.patchFormatVersion,
          patchesBytes: result.patchesBytes,
          patches: result.patches,
        });
        this.notifyPatchListeners(event);
      }
      this.notifyStateListeners();
    } else {
      this.lastStateHashHex = result.stateHashHex;
    }
    return result;
  }

  private recordLocalCommit(
    result: CommitResult,
    source: "local" | "undo" | "redo" | "transaction",
  ): void {
    const hadQueuedRemote = this.hadRemoteApplyWhileTxOpen;
    if (this.liveOpenTxHandles.size > 0) {
      this.liveOpenTxHandles.clear();
      this.openTxCount = 0;
    }
    this.hadRemoteApplyWhileTxOpen = false;
    if (hadQueuedRemote) {
      this.textCache.clear();
    } else {
      this.applyPatchesToCache(result.patches);
    }
    const outboundCopy = new Uint8Array(result.outboundChange);
    this.outboundQueue.push(outboundCopy);
    this.lastStateHashHex = result.stateHashHex;
    this.revision += 1;
    this.currentSnapshot = this.buildSnapshot();

    const event: ArcaPatchStreamEvent = Object.freeze({
      revision: this.revision,
      source,
      changeIdHex: result.changeIdHex,
      stateHashHex: result.stateHashHex,
      patchFormatVersion: result.patchFormatVersion,
      patchesBytes: result.patchesBytes,
      patches: result.patches,
    });
    this.notifyPatchListeners(event);
    this.notifyStateListeners();
    for (const listener of this.outboundListeners) {
      listener(outboundCopy);
    }
  }

  private applyPatchesToCache(patches: readonly Patch[]): void {
    for (const patch of patches) {
      if (
        (patch.kind === "TextInserted" || patch.kind === "TextDeleted") &&
        patch.textIdHex !== undefined
      ) {
        const existing = this.textCache.get(patch.textIdHex);
        if (existing !== undefined) {
          this.textCache.set(
            patch.textIdHex,
            applyConnectorTextPatches(existing, [patch]),
          );
        }
      }
    }
  }

  private buildSnapshot(): ArcaDocumentSessionSnapshot {
    const disposed = this.runtime.isDisposed();
    return Object.freeze({
      revision: this.revision,
      stateHashHex: disposed ? "" : this.lastStateHashHex,
      canUndoLocal: this.localUndoStack.length > 0,
      canUndo: disposed ? false : this.runtime.canUndo(),
      canRedo: disposed ? false : this.runtime.canRedo(),
      pendingOutboundCount: this.outboundQueue.length,
    });
  }

  private notifyPatchListeners(event: ArcaPatchStreamEvent): void {
    for (const listener of this.patchListeners) {
      listener(event);
    }
  }

  private notifyStateListeners(): void {
    for (const listener of this.stateListeners) {
      listener();
    }
  }
}
