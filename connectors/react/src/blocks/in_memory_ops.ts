import {
  Cbor,
  type CborValue,
  type InlineKind,
  type InlineView,
  type MarkRangeView,
} from "@arca9/collab/client";

import {
  countUnicodeScalars,
  normalizeArcaMarkCborValue,
  normalizeArcaMarkKey,
} from "./editor_commands";
import type { ArcaTextNodeSnapshot } from "./types";

/** Applies a mark range `[startScalar, endScalar)` to an immutable `MarkRangeView[]` in memory. */
export function applyInMemorySetMark(
  marks: readonly MarkRangeView[],
  startScalar: number,
  endScalar: number,
  key: string,
  value: CborValue | boolean | string,
): readonly MarkRangeView[] {
  if (endScalar <= startScalar) {
    return marks;
  }
  const canonicalKey = normalizeArcaMarkKey(key);
  const cborVal = normalizeArcaMarkCborValue(canonicalKey, value);
  const next: MarkRangeView[] = [];

  for (const mark of marks) {
    if (normalizeArcaMarkKey(mark.key) !== canonicalKey) {
      next.push(mark);
      continue;
    }
    // Split existing range of same key around [startScalar, endScalar)
    if (mark.end <= startScalar || mark.start >= endScalar) {
      next.push(mark);
      continue;
    }
    if (mark.start < startScalar) {
      next.push(
        Object.freeze({
          key: mark.key,
          start: mark.start,
          end: startScalar,
          value: mark.value,
        }),
      );
    }
    if (mark.end > endScalar) {
      next.push(
        Object.freeze({
          key: mark.key,
          start: endScalar,
          end: mark.end,
          value: mark.value,
        }),
      );
    }
  }

  next.push(
    Object.freeze({
      key: canonicalKey,
      start: startScalar,
      end: endScalar,
      value: cborVal,
    }),
  );
  next.sort((a, b) => a.start - b.start || a.end - b.end || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  return Object.freeze(next);
}

/** Clears a mark key across `[startScalar, endScalar)` in memory. */
export function applyInMemoryClearMark(
  marks: readonly MarkRangeView[],
  startScalar: number,
  endScalar: number,
  key: string,
): readonly MarkRangeView[] {
  if (endScalar <= startScalar) {
    return marks;
  }
  const canonicalKey = normalizeArcaMarkKey(key);
  const next: MarkRangeView[] = [];
  for (const mark of marks) {
    if (normalizeArcaMarkKey(mark.key) !== canonicalKey) {
      next.push(mark);
      continue;
    }
    if (mark.end <= startScalar || mark.start >= endScalar) {
      next.push(mark);
      continue;
    }
    if (mark.start < startScalar) {
      next.push(
        Object.freeze({
          key: mark.key,
          start: mark.start,
          end: startScalar,
          value: mark.value,
        }),
      );
    }
    if (mark.end > endScalar) {
      next.push(
        Object.freeze({
          key: mark.key,
          start: endScalar,
          end: mark.end,
          value: mark.value,
        }),
      );
    }
  }
  return Object.freeze(next);
}

/**
 * Updates `visibleText`, `marks`, and `inlines` when replacing scalar range
 * `[startScalar, endScalar)` with `insertedText` (and optional inline atom at `startScalar`).
 */
export function spliceInMemoryText(
  existing: ArcaTextNodeSnapshot,
  startScalar: number,
  endScalar: number,
  insertedText: string,
  insertedInline?: { readonly kind: InlineKind; readonly value: CborValue },
): ArcaTextNodeSnapshot {
  const scalars = Array.from(existing.visibleText);
  const lo = Math.max(0, Math.min(scalars.length, startScalar));
  const hi = Math.max(lo, Math.min(scalars.length, endScalar));
  const deleteCount = hi - lo;
  const insertScalars = insertedInline
    ? ["\uFFFC"]
    : Array.from(insertedText);
  const insertCount = insertScalars.length;
  const delta = insertCount - deleteCount;

  const nextVisible = [
    ...scalars.slice(0, lo),
    ...insertScalars,
    ...scalars.slice(hi),
  ].join("");

  const nextMarks: MarkRangeView[] = [];
  for (const mark of existing.marks) {
    let mStart = mark.start;
    let mEnd = mark.end;
    if (mEnd <= lo) {
      // Strictly before deletion/insertion; if mark is expanding and ends at lo & pure insert, expand
      if (mEnd === lo && deleteCount === 0 && insertCount > 0 && !insertedInline) {
        const k = normalizeArcaMarkKey(mark.key);
        if (
          k !== "core.link" &&
          k !== "core.code" &&
          k !== "core.kbd" &&
          k !== "core.subscript" &&
          k !== "core.superscript"
        ) {
          mEnd += insertCount;
        }
      }
    } else if (mStart >= hi) {
      mStart += delta;
      mEnd += delta;
    } else {
      // Overlapping [lo, hi)
      const beforeOverlap = mStart < lo ? lo - mStart : 0;
      const afterOverlap = mEnd > hi ? mEnd - hi : 0;
      if (beforeOverlap > 0 && afterOverlap > 0) {
        mEnd = mEnd + delta;
      } else if (beforeOverlap > 0) {
        mEnd = lo + (deleteCount === 0 ? insertCount : 0);
      } else if (afterOverlap > 0) {
        mStart = lo + insertCount;
        mEnd = mEnd + delta;
      } else {
        // Fully contained inside deleted range
        continue;
      }
    }
    if (mEnd > mStart) {
      nextMarks.push(
        Object.freeze({
          key: mark.key,
          start: mStart,
          end: mEnd,
          value: mark.value,
        }),
      );
    }
  }

  const nextInlines: InlineView[] = [];
  for (const inline of existing.inlines) {
    if (inline.index >= lo && inline.index < hi) {
      continue;
    }
    const nextIdx = inline.index >= hi ? inline.index + delta : inline.index;
    nextInlines.push(
      Object.freeze({
        index: nextIdx,
        kind: inline.kind,
        value: inline.value,
      }),
    );
  }
  if (insertedInline) {
    nextInlines.push(
      Object.freeze({
        index: lo,
        kind: insertedInline.kind,
        value: insertedInline.value,
      }),
    );
  }
  nextInlines.sort((a, b) => a.index - b.index);

  return Object.freeze({
    id: existing.id,
    visibleText: nextVisible,
    marks: Object.freeze(nextMarks),
    inlines: Object.freeze(nextInlines),
  });
}

/** Extracts a re-offset slice `[sliceStartScalar, sliceEndScalar)` from `source` for in-memory copy/split/merge. */
export function sliceInMemoryTextSnapshot(
  source: ArcaTextNodeSnapshot,
  sliceStartScalar: number,
  sliceEndScalar: number,
  destId: string,
  destBaseScalar = 0,
  plainOnly = false,
): ArcaTextNodeSnapshot {
  const scalars = Array.from(source.visibleText);
  const lo = Math.max(0, Math.min(scalars.length, sliceStartScalar));
  const hi = Math.max(lo, Math.min(scalars.length, sliceEndScalar));

  if (plainOnly) {
    const plain = scalars
      .slice(lo, hi)
      .filter((ch) => ch !== "\uFFFC")
      .join("");
    return Object.freeze({
      id: destId,
      visibleText: plain,
      marks: Object.freeze([]),
      inlines: Object.freeze([]),
    });
  }

  const sliceVisible = scalars.slice(lo, hi).join("");
  const sliceMarks: MarkRangeView[] = [];
  for (const mark of source.marks) {
    const mStart = Math.max(lo, mark.start);
    const mEnd = Math.min(hi, mark.end);
    if (mEnd > mStart) {
      sliceMarks.push(
        Object.freeze({
          key: mark.key,
          start: destBaseScalar + (mStart - lo),
          end: destBaseScalar + (mEnd - lo),
          value: mark.value,
        }),
      );
    }
  }
  const sliceInlines: InlineView[] = [];
  for (const inline of source.inlines) {
    if (inline.index >= lo && inline.index < hi) {
      sliceInlines.push(
        Object.freeze({
          index: destBaseScalar + (inline.index - lo),
          kind: inline.kind,
          value: inline.value,
        }),
      );
    }
  }
  return Object.freeze({
    id: destId,
    visibleText: sliceVisible,
    marks: Object.freeze(sliceMarks),
    inlines: Object.freeze(sliceInlines),
  });
}

/** Appends `tail` (with its marks & inline atoms shifted by `base`'s scalar length) onto `base`. */
export function concatInMemoryTextSnapshots(
  base: ArcaTextNodeSnapshot,
  tail: ArcaTextNodeSnapshot,
  plainOnly = false,
): ArcaTextNodeSnapshot {
  const baseScalars = countUnicodeScalars(base.visibleText);
  const shifted = sliceInMemoryTextSnapshot(
    tail,
    0,
    countUnicodeScalars(tail.visibleText),
    base.id,
    baseScalars,
    plainOnly,
  );
  return Object.freeze({
    id: base.id,
    visibleText: base.visibleText + shifted.visibleText,
    marks: Object.freeze([...base.marks, ...shifted.marks]),
    inlines: Object.freeze([...base.inlines, ...shifted.inlines]),
  });
}

/** Creates an empty CBOR map `FieldView` or value `FieldView` helper for in-memory block creation. */
export function makeInMemoryHeaderAttr(): CborValue {
  return Cbor.map([[Cbor.text("header"), Cbor.bool(true)]]);
}
