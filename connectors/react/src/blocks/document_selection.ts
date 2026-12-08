import type {
  CborValue,
  MarkBoundaryMode,
  PlacementTarget,
} from "@arca9/collab/client";

import { textPolicyForBlockType } from "./editor_commands";
import type { ArcaEditorRect } from "./rich_text_dom";
import {
  normalizeArcaHexId,
  type ArcaBlockNodeSnapshot,
  type ArcaTextNodeSnapshot,
} from "./types";

// ---------------------------------------------------------------------------
// Model types
// ---------------------------------------------------------------------------

/** One caret position inside a mounted text editor of an `ArcaDocumentView` (UTF-16 code unit offset). */
export interface ArcaDocumentPoint {
  readonly blockId: string;
  readonly textId: string;
  readonly utf16: number;
}

/** A selection whose anchor and focus are in two DIFFERENT mounted text editors of one view. */
export interface ArcaDocumentSelection {
  readonly anchor: ArcaDocumentPoint;
  readonly focus: ArcaDocumentPoint;
}

/** A text strictly between the two end points of a range, in document (DOM) order. */
export interface ArcaDocumentRangeText {
  readonly blockId: string;
  readonly textId: string;
}

/** Ordered range consumed by data source commands. `start` precedes `end` in document order. */
export interface ArcaDocumentRange {
  readonly start: ArcaDocumentPoint;
  readonly end: ArcaDocumentPoint;
  readonly between: readonly ArcaDocumentRangeText[];
}

/** Published state of the document selection (`controller.getDocumentSelection()`). */
export interface ArcaDocumentSelectionState extends ArcaDocumentSelection {
  readonly start: ArcaDocumentPoint;
  readonly end: ArcaDocumentPoint;
  /** Block ids of the covered editors in document order (first and last included, no duplicates). */
  readonly blockIds: readonly string[];
  /** Always `false`: a document selection exists only while anchor and focus are in different editors. */
  readonly isCollapsed: boolean;
  readonly range: ArcaDocumentRange;
  /** Client rectangles of the selected text; filled only for hosts that listen through `onDocumentSelectionChange` in engines without the Custom Highlight API. */
  readonly rects: readonly ArcaEditorRect[];
}

/** One mounted text editor in document order. */
export interface ArcaOrderedEditorRef {
  readonly blockId: string;
  readonly textId: string;
}

/** Read access to the block tree. `ArcaBlockDataSource` satisfies it structurally. */
export interface ArcaDocumentTreeReader {
  getRootChildren(): readonly string[];
  getBlock(blockId: string): ArcaBlockNodeSnapshot | null;
  getSlotChildren(parentId: string, slot: string): readonly string[];
  getText(textId: string): ArcaTextNodeSnapshot | null;
}

const EMPTY_RECTS: readonly ArcaEditorRect[] = Object.freeze([]);
const EMPTY_STRINGS: readonly string[] = Object.freeze([]);

// ---------------------------------------------------------------------------
// Points, ordering, range
// ---------------------------------------------------------------------------

export function normalizeDocumentPoint(point: ArcaDocumentPoint): ArcaDocumentPoint {
  const utf16 = Number.isFinite(point.utf16) ? Math.max(0, Math.trunc(point.utf16)) : 0;
  return Object.freeze({
    blockId: normalizeArcaHexId(point.blockId),
    textId: normalizeArcaHexId(point.textId),
    utf16,
  });
}

function samePoint(a: ArcaDocumentPoint, b: ArcaDocumentPoint): boolean {
  return a.blockId === b.blockId && a.textId === b.textId && a.utf16 === b.utf16;
}

/** Converts a UTF-16 offset into a Unicode scalar index without splitting a surrogate pair (clamped to the text). */
export function utf16ToScalarIndex(text: string, utf16Offset: number): number {
  const target = Math.max(0, Math.min(Math.trunc(utf16Offset), text.length));
  let pos = 0;
  let scalars = 0;
  while (pos < target) {
    const cp = text.codePointAt(pos)!;
    const step = cp > 0xffff ? 2 : 1;
    if (pos + step > target) {
      break;
    }
    pos += step;
    scalars += 1;
  }
  return scalars;
}

export interface ArcaOrderedDocumentSelection {
  readonly start: ArcaDocumentPoint;
  readonly end: ArcaDocumentPoint;
  readonly startIndex: number;
  readonly endIndex: number;
  /** `true` when the anchor precedes the focus in document order. */
  readonly forward: boolean;
}

/**
 * Orders a selection against the document-ordered list of mounted editors. Returns `null` when an end point
 * is not a mounted editor or when both end points are in the same editor (that is not a document selection).
 */
export function orderDocumentSelection(
  selection: ArcaDocumentSelection,
  ordered: readonly ArcaOrderedEditorRef[],
): ArcaOrderedDocumentSelection | null {
  const anchor = normalizeDocumentPoint(selection.anchor);
  const focus = normalizeDocumentPoint(selection.focus);
  let anchorIndex = -1;
  let focusIndex = -1;
  for (let i = 0; i < ordered.length; i += 1) {
    const textId = normalizeArcaHexId(ordered[i]!.textId);
    if (textId === anchor.textId) {
      anchorIndex = i;
    }
    if (textId === focus.textId) {
      focusIndex = i;
    }
  }
  if (anchorIndex < 0 || focusIndex < 0 || anchorIndex === focusIndex) {
    return null;
  }
  const forward = anchorIndex < focusIndex;
  return Object.freeze({
    start: forward ? anchor : focus,
    end: forward ? focus : anchor,
    startIndex: Math.min(anchorIndex, focusIndex),
    endIndex: Math.max(anchorIndex, focusIndex),
    forward,
  });
}

/** Builds the ordered range (with the texts strictly between the end points) of a document selection. */
export function buildDocumentRange(
  selection: ArcaDocumentSelection,
  ordered: readonly ArcaOrderedEditorRef[],
): ArcaDocumentRange | null {
  const order = orderDocumentSelection(selection, ordered);
  if (order === null) {
    return null;
  }
  const between: ArcaDocumentRangeText[] = [];
  for (let i = order.startIndex + 1; i < order.endIndex; i += 1) {
    const ref = ordered[i]!;
    between.push(
      Object.freeze({
        blockId: normalizeArcaHexId(ref.blockId),
        textId: normalizeArcaHexId(ref.textId),
      }),
    );
  }
  return Object.freeze({
    start: order.start,
    end: order.end,
    between: Object.freeze(between),
  });
}

/** Range inside ONE editor (`start.utf16 <= end.utf16` after ordering). Used for single-editor cut and paste. */
export function buildSingleEditorRange(
  point: ArcaDocumentPoint,
  startUtf16: number,
  endUtf16: number,
): ArcaDocumentRange {
  const base = normalizeDocumentPoint(point);
  const low = Math.max(0, Math.trunc(Math.min(startUtf16, endUtf16)));
  const high = Math.max(0, Math.trunc(Math.max(startUtf16, endUtf16)));
  return Object.freeze({
    start: Object.freeze({ blockId: base.blockId, textId: base.textId, utf16: low }),
    end: Object.freeze({ blockId: base.blockId, textId: base.textId, utf16: high }),
    between: Object.freeze([]),
  });
}

/** Block ids of the editors covered by `range`, in order, without duplicates. */
export function documentRangeBlockIds(range: ArcaDocumentRange): readonly string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  const push = (id: string): void => {
    const normalized = normalizeArcaHexId(id);
    if (!seen.has(normalized)) {
      seen.add(normalized);
      out.push(normalized);
    }
  };
  push(range.start.blockId);
  for (const item of range.between) {
    push(item.blockId);
  }
  push(range.end.blockId);
  return Object.freeze(out);
}

/** Derived state published by the controller; `null` when the selection is not a valid document selection. */
export function createDocumentSelectionState(
  selection: ArcaDocumentSelection,
  ordered: readonly ArcaOrderedEditorRef[],
): ArcaDocumentSelectionState | null {
  const range = buildDocumentRange(selection, ordered);
  if (range === null) {
    return null;
  }
  return Object.freeze({
    anchor: normalizeDocumentPoint(selection.anchor),
    focus: normalizeDocumentPoint(selection.focus),
    start: range.start,
    end: range.end,
    blockIds: documentRangeBlockIds(range),
    isCollapsed: false,
    range,
    rects: EMPTY_RECTS,
  });
}

export function sameDocumentSelectionState(
  a: ArcaDocumentSelectionState | null,
  b: ArcaDocumentSelectionState | null,
): boolean {
  if (a === b) {
    return true;
  }
  if (a === null || b === null) {
    return false;
  }
  if (!samePoint(a.anchor, b.anchor) || !samePoint(a.focus, b.focus)) {
    return false;
  }
  if (a.blockIds.length !== b.blockIds.length) {
    return false;
  }
  for (let i = 0; i < a.blockIds.length; i += 1) {
    if (a.blockIds[i] !== b.blockIds[i]) {
      return false;
    }
  }
  return true;
}

// ---------------------------------------------------------------------------
// Boundaries (grapheme and word) and keyboard classification
// ---------------------------------------------------------------------------

const GRAPHEME_SEGMENTER: Intl.Segmenter | null =
  typeof Intl !== "undefined" && typeof Intl.Segmenter === "function"
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

function codePointBefore(text: string, offset: number): number {
  if (offset <= 0) {
    return 0;
  }
  const low = text.charCodeAt(offset - 1);
  if (offset >= 2 && low >= 0xdc00 && low <= 0xdfff) {
    const high = text.charCodeAt(offset - 2);
    if (high >= 0xd800 && high <= 0xdbff) {
      return offset - 2;
    }
  }
  return offset - 1;
}

function codePointAfter(text: string, offset: number): number {
  if (offset >= text.length) {
    return text.length;
  }
  const high = text.charCodeAt(offset);
  if (offset + 1 < text.length && high >= 0xd800 && high <= 0xdbff) {
    const low = text.charCodeAt(offset + 1);
    if (low >= 0xdc00 && low <= 0xdfff) {
      return offset + 2;
    }
  }
  return offset + 1;
}

/** Start of the extended grapheme cluster that ends at (or contains) `utf16`; `0` at the start. */
export function previousGraphemeBoundary(text: string, utf16: number): number {
  const target = Math.max(0, Math.min(text.length, Math.trunc(utf16)));
  if (target === 0) {
    return 0;
  }
  if (GRAPHEME_SEGMENTER === null) {
    return codePointBefore(text, target);
  }
  let previous = 0;
  for (const part of GRAPHEME_SEGMENTER.segment(text)) {
    if (part.index >= target) {
      break;
    }
    previous = part.index;
  }
  return previous;
}

/** End of the extended grapheme cluster that starts at (or contains) `utf16`; `text.length` at the end. */
export function nextGraphemeBoundary(text: string, utf16: number): number {
  const target = Math.max(0, Math.min(text.length, Math.trunc(utf16)));
  if (target >= text.length) {
    return text.length;
  }
  if (GRAPHEME_SEGMENTER === null) {
    return codePointAfter(text, target);
  }
  for (const part of GRAPHEME_SEGMENTER.segment(text)) {
    const end = part.index + part.segment.length;
    if (end > target) {
      return end;
    }
  }
  return text.length;
}

export function previousWordBoundary(text: string, utf16: number): number {
  let idx = Math.max(0, Math.min(text.length, Math.trunc(utf16)));
  while (idx > 0 && /\s/.test(text[idx - 1]!)) {
    idx -= 1;
  }
  while (idx > 0 && !/\s/.test(text[idx - 1]!)) {
    idx -= 1;
  }
  return idx;
}

export function nextWordBoundary(text: string, utf16: number): number {
  let idx = Math.max(0, Math.min(text.length, Math.trunc(utf16)));
  while (idx < text.length && /\s/.test(text[idx]!)) {
    idx += 1;
  }
  while (idx < text.length && !/\s/.test(text[idx]!)) {
    idx += 1;
  }
  return idx;
}

export type ArcaSelectionMoveKind = "char" | "word" | "line" | "vertical" | "doc";

export interface ArcaSelectionKeyInput {
  readonly key: string;
  readonly metaKey?: boolean;
  readonly ctrlKey?: boolean;
  readonly altKey?: boolean;
}

/** Kind of focus movement a Shift+navigation key asks for; `null` when the key is not a navigation key or is unsupported. */
export function selectionMoveKind(input: ArcaSelectionKeyInput): ArcaSelectionMoveKind | null {
  const meta = input.metaKey === true;
  const ctrl = input.ctrlKey === true;
  const alt = input.altKey === true;
  switch (input.key) {
    case "ArrowLeft":
    case "ArrowRight":
      if (meta) {
        return "line";
      }
      if (alt || ctrl) {
        return "word";
      }
      return "char";
    case "ArrowUp":
    case "ArrowDown":
      if (meta) {
        return "doc";
      }
      if (alt || ctrl) {
        return null;
      }
      return "vertical";
    case "Home":
    case "End":
      return meta || ctrl ? "doc" : "line";
    default:
      return null;
  }
}

export type ArcaSelectionCollapseDirection = "start" | "end";

/** Where a navigation key WITHOUT Shift collapses an existing document selection; `null` for any other key. */
export function selectionCollapseDirection(key: string): ArcaSelectionCollapseDirection | null {
  switch (key) {
    case "ArrowLeft":
    case "ArrowUp":
    case "Home":
    case "PageUp":
      return "start";
    case "ArrowRight":
    case "ArrowDown":
    case "End":
    case "PageDown":
      return "end";
    default:
      return null;
  }
}

/** Structural test for the typed refusal of the G2 command guard (`code === "CommandRefused"`). */
export function isCommandRefusedError(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    (error as { readonly code?: unknown }).code === "CommandRefused"
  );
}

// ---------------------------------------------------------------------------
// Structural plan of a range edit
// ---------------------------------------------------------------------------

interface ArcaChainLink {
  readonly target: PlacementTarget;
  readonly childId: string;
}

function targetKey(target: PlacementTarget): string {
  return target.kind === "scopeRoot"
    ? "root"
    : `${normalizeArcaHexId(target.parentIdHex)}\u0000${target.slot}`;
}

function childrenOfTarget(tree: ArcaDocumentTreeReader, target: PlacementTarget): readonly string[] {
  return target.kind === "scopeRoot"
    ? tree.getRootChildren()
    : tree.getSlotChildren(target.parentIdHex, target.slot);
}

/** Slots whose children are free-flowing blocks that a range edit may remove: the scope root and slots named `content`. */
export function isFlowPlacementTarget(target: PlacementTarget): boolean {
  return target.kind === "scopeRoot" || target.slot === "content";
}

/** Whether a pasted multi-block replacement can add sibling blocks next to a block in `target`. */
export function acceptsPastedSiblings(target: PlacementTarget): boolean {
  return target.kind === "scopeRoot" || target.slot === "content" || target.slot.startsWith("cell:");
}

/** Chain from the scope root down to `blockId`: `[{target, childId}]` with the block itself last; `null` when detached. */
function buildAncestorChain(
  tree: ArcaDocumentTreeReader,
  blockId: string,
): readonly ArcaChainLink[] | null {
  const reversed: ArcaChainLink[] = [];
  let current = normalizeArcaHexId(blockId);
  for (let depth = 0; depth < 128; depth += 1) {
    const block = tree.getBlock(current);
    if (block === null) {
      return null;
    }
    const lifecycle = block.lifecycle;
    if (lifecycle.state !== "attached") {
      return null;
    }
    reversed.push({ target: lifecycle.target, childId: current });
    if (lifecycle.target.kind === "scopeRoot") {
      return reversed.reverse();
    }
    current = normalizeArcaHexId(lifecycle.target.parentIdHex);
  }
  return null;
}

const MERGEABLE_BLOCK_TYPES: ReadonlySet<string> = new Set(["core.paragraph", "core.heading"]);

function isMergeableBlockPair(a: ArcaBlockNodeSnapshot, b: ArcaBlockNodeSnapshot): boolean {
  if (a.typeId === "core.code-block" && b.typeId === "core.code-block") {
    return true;
  }
  return MERGEABLE_BLOCK_TYPES.has(a.typeId) && MERGEABLE_BLOCK_TYPES.has(b.typeId);
}

export interface ArcaDocumentRangePlan {
  readonly start: ArcaDocumentPoint;
  readonly end: ArcaDocumentPoint;
  /** Both end points are in the same text (single-editor range). */
  readonly sameText: boolean;
  /** Whole-covered sibling subtrees that may be tombstoned (the guard is asked `delete` for each). */
  readonly tombstoneCandidates: readonly string[];
  /** Texts strictly between the end points that are not inside a tombstone candidate: cleared whole (the guard is asked `editText`). */
  readonly clearTexts: readonly ArcaDocumentRangeText[];
  /** The end block is a mergeable sibling of the start block in the same slot: its remainder joins the start side and it is tombstoned. */
  readonly mergeEligible: boolean;
}

/**
 * Computes what a range edit would remove, clear and merge, from the block tree. Containers on the chain of
 * the start block or of the end block are never tombstone candidates; only whole subtrees that sit between the
 * two chains in a flow slot are.
 */
export function planDocumentRangeEdit(
  range: ArcaDocumentRange,
  tree: ArcaDocumentTreeReader,
): ArcaDocumentRangePlan | null {
  let start = normalizeDocumentPoint(range.start);
  let end = normalizeDocumentPoint(range.end);

  if (start.textId === end.textId) {
    if (start.utf16 > end.utf16) {
      const swap = start;
      start = end;
      end = swap;
    }
    if (tree.getBlock(start.blockId) === null || tree.getText(start.textId) === null) {
      return null;
    }
    return Object.freeze({
      start,
      end,
      sameText: true,
      tombstoneCandidates: EMPTY_STRINGS,
      clearTexts: Object.freeze([]),
      mergeEligible: false,
    });
  }

  const startBlock = tree.getBlock(start.blockId);
  const endBlock = tree.getBlock(end.blockId);
  if (
    startBlock === null ||
    endBlock === null ||
    tree.getText(start.textId) === null ||
    tree.getText(end.textId) === null
  ) {
    return null;
  }
  const chainS = buildAncestorChain(tree, start.blockId);
  const chainE = buildAncestorChain(tree, end.blockId);
  if (chainS === null || chainE === null) {
    return null;
  }

  const candidates: string[] = [];
  let mergeEligible = false;
  const minLen = Math.min(chainS.length, chainE.length);
  let divergence = 0;
  while (
    divergence < minLen &&
    targetKey(chainS[divergence]!.target) === targetKey(chainE[divergence]!.target) &&
    chainS[divergence]!.childId === chainE[divergence]!.childId
  ) {
    divergence += 1;
  }

  if (divergence < minLen) {
    const pushSegment = (
      target: PlacementTarget,
      afterChild: string | null,
      beforeChild: string | null,
    ): void => {
      if (!isFlowPlacementTarget(target)) {
        return;
      }
      const siblings = childrenOfTarget(tree, target).map(normalizeArcaHexId);
      const low = afterChild === null ? -1 : siblings.indexOf(afterChild);
      const high = beforeChild === null ? siblings.length : siblings.indexOf(beforeChild);
      if ((afterChild !== null && low < 0) || (beforeChild !== null && high < 0)) {
        return;
      }
      for (let i = low + 1; i < high; i += 1) {
        candidates.push(siblings[i]!);
      }
    };
    const linkS = chainS[divergence]!;
    const linkE = chainE[divergence]!;
    if (targetKey(linkS.target) === targetKey(linkE.target)) {
      pushSegment(linkS.target, linkS.childId, linkE.childId);
    } else {
      pushSegment(linkS.target, linkS.childId, null);
      pushSegment(linkE.target, null, linkE.childId);
    }
    for (let i = divergence + 1; i < chainS.length; i += 1) {
      pushSegment(chainS[i]!.target, chainS[i]!.childId, null);
    }
    for (let i = divergence + 1; i < chainE.length; i += 1) {
      pushSegment(chainE[i]!.target, null, chainE[i]!.childId);
    }
    mergeEligible =
      targetKey(chainS[chainS.length - 1]!.target) ===
        targetKey(chainE[chainE.length - 1]!.target) &&
      start.blockId !== end.blockId &&
      isMergeableBlockPair(startBlock, endBlock);
  }

  const tombstoneCandidates = Array.from(new Set(candidates));
  const candidateSet = new Set(tombstoneCandidates);
  const clearTexts: ArcaDocumentRangeText[] = [];
  for (const item of range.between) {
    const blockId = normalizeArcaHexId(item.blockId);
    const chain = buildAncestorChain(tree, blockId);
    if (chain === null) {
      continue;
    }
    if (chain.some((link) => candidateSet.has(link.childId))) {
      continue;
    }
    clearTexts.push(Object.freeze({ blockId, textId: normalizeArcaHexId(item.textId) }));
  }

  return Object.freeze({
    start,
    end,
    sameText: false,
    tombstoneCandidates: Object.freeze(tombstoneCandidates),
    clearTexts: Object.freeze(clearTexts),
    mergeEligible,
  });
}

// ---------------------------------------------------------------------------
// Guard intents and decisions
// ---------------------------------------------------------------------------

export interface ArcaDocumentRangeIntentSpec {
  readonly kind: "delete" | "editText";
  readonly blockId: string;
}

/** The intents a range edit would raise, in a stable order, without duplicates. */
export function listDocumentRangeIntents(
  plan: ArcaDocumentRangePlan,
): readonly ArcaDocumentRangeIntentSpec[] {
  const out: ArcaDocumentRangeIntentSpec[] = [];
  const seen = new Set<string>();
  const push = (kind: "delete" | "editText", blockId: string): void => {
    const key = `${kind}:${blockId}`;
    if (seen.has(key)) {
      return;
    }
    seen.add(key);
    out.push(Object.freeze({ kind, blockId }));
  };
  push("editText", plan.start.blockId);
  if (!plan.sameText) {
    push("editText", plan.end.blockId);
  }
  for (const item of plan.clearTexts) {
    push("editText", item.blockId);
  }
  for (const id of plan.tombstoneCandidates) {
    push("delete", id);
  }
  if (plan.mergeEligible) {
    push("delete", plan.end.blockId);
  }
  return Object.freeze(out);
}

/** What the guard refused (normalized lowercase block ids). */
export interface ArcaDocumentRangeDecisions {
  readonly refusedDeletes?: ReadonlySet<string>;
  readonly refusedEdits?: ReadonlySet<string>;
}

export interface ArcaDocumentRangeEffects {
  readonly editStart: boolean;
  readonly editEnd: boolean;
  readonly tombstones: readonly string[];
  readonly clearTexts: readonly ArcaDocumentRangeText[];
  readonly merge: boolean;
}

/** Applies the guard decisions to a plan. A refused subtree is kept whole, a refused edge keeps its text. */
export function resolveDocumentRangeEffects(
  plan: ArcaDocumentRangePlan,
  decisions: ArcaDocumentRangeDecisions | null | undefined,
): ArcaDocumentRangeEffects {
  const refusedDeletes = decisions?.refusedDeletes;
  const refusedEdits = decisions?.refusedEdits;
  const deleteRefused = (id: string): boolean =>
    refusedDeletes?.has(normalizeArcaHexId(id)) === true;
  const editRefused = (id: string): boolean =>
    refusedEdits?.has(normalizeArcaHexId(id)) === true;
  const editStart = !editRefused(plan.start.blockId);
  const editEnd = plan.sameText ? editStart : !editRefused(plan.end.blockId);
  return Object.freeze({
    editStart,
    editEnd,
    tombstones: Object.freeze(plan.tombstoneCandidates.filter((id) => !deleteRefused(id))),
    clearTexts: Object.freeze(plan.clearTexts.filter((item) => !editRefused(item.blockId))),
    // A whole block that stays between the two ends keeps them apart: nothing is merged across it.
    merge:
      plan.mergeEligible &&
      editStart &&
      editEnd &&
      !deleteRefused(plan.end.blockId) &&
      plan.tombstoneCandidates.every((id) => !deleteRefused(id)),
  });
}

// ---------------------------------------------------------------------------
// Text slices (marks, serialization, painting)
// ---------------------------------------------------------------------------

export interface ArcaDocumentTextSlice {
  readonly blockId: string;
  readonly textId: string;
  readonly fromUtf16: number;
  readonly toUtf16: number;
}

/** The text slices a range covers, in document order (empty slices are kept). Texts that no longer exist are skipped. */
export function documentRangeTextSlices(
  range: ArcaDocumentRange,
  getText: (textId: string) => ArcaTextNodeSnapshot | null,
): readonly ArcaDocumentTextSlice[] {
  const clamp = (length: number, value: number): number =>
    Math.max(0, Math.min(length, Math.trunc(value)));
  const start = normalizeDocumentPoint(range.start);
  const end = normalizeDocumentPoint(range.end);
  const startText = getText(start.textId);
  const endText = getText(end.textId);
  if (startText === null || endText === null) {
    return Object.freeze([]);
  }
  if (start.textId === end.textId) {
    const length = startText.visibleText.length;
    const a = clamp(length, start.utf16);
    const b = clamp(length, end.utf16);
    return Object.freeze([
      Object.freeze({
        blockId: start.blockId,
        textId: start.textId,
        fromUtf16: Math.min(a, b),
        toUtf16: Math.max(a, b),
      }),
    ]);
  }
  const out: ArcaDocumentTextSlice[] = [];
  out.push(
    Object.freeze({
      blockId: start.blockId,
      textId: start.textId,
      fromUtf16: clamp(startText.visibleText.length, start.utf16),
      toUtf16: startText.visibleText.length,
    }),
  );
  for (const item of range.between) {
    const text = getText(item.textId);
    if (text === null) {
      continue;
    }
    out.push(
      Object.freeze({
        blockId: normalizeArcaHexId(item.blockId),
        textId: normalizeArcaHexId(item.textId),
        fromUtf16: 0,
        toUtf16: text.visibleText.length,
      }),
    );
  }
  out.push(
    Object.freeze({
      blockId: end.blockId,
      textId: end.textId,
      fromUtf16: 0,
      toUtf16: clamp(endText.visibleText.length, end.utf16),
    }),
  );
  return Object.freeze(out);
}

export interface ArcaMarkableSlice {
  readonly blockId: string;
  readonly textId: string;
  readonly startScalar: number;
  readonly endScalar: number;
  readonly text: ArcaTextNodeSnapshot;
}

/** Slices a mark command applies to: rich-policy texts, non-empty, not refused. Scalar offsets. */
export function markableTextSlices(
  range: ArcaDocumentRange,
  tree: ArcaDocumentTreeReader,
  decisions: ArcaDocumentRangeDecisions | null | undefined,
): readonly ArcaMarkableSlice[] {
  const refusedEdits = decisions?.refusedEdits;
  const out: ArcaMarkableSlice[] = [];
  for (const slice of documentRangeTextSlices(range, (id) => tree.getText(id))) {
    if (refusedEdits?.has(normalizeArcaHexId(slice.blockId)) === true) {
      continue;
    }
    const block = tree.getBlock(slice.blockId);
    const text = tree.getText(slice.textId);
    if (block === null || text === null || textPolicyForBlockType(block.typeId) !== "rich") {
      continue;
    }
    const startScalar = utf16ToScalarIndex(text.visibleText, slice.fromUtf16);
    const endScalar = utf16ToScalarIndex(text.visibleText, slice.toUtf16);
    if (endScalar <= startScalar) {
      continue;
    }
    out.push(
      Object.freeze({
        blockId: slice.blockId,
        textId: slice.textId,
        startScalar,
        endScalar,
        text,
      }),
    );
  }
  return Object.freeze(out);
}

/** Request of `ArcaBlockDataSource.applyDocumentRangeMark`. */
export interface ArcaDocumentRangeMarkRequest {
  readonly key: string;
  readonly value?: CborValue | boolean | string;
  readonly boundaryMode?: MarkBoundaryMode;
  /** `toggle` clears only when EVERY covered range already carries the mark. */
  readonly mode: "set" | "clear" | "toggle";
}
