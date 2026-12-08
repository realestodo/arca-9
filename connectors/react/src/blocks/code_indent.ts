/** Indent unit used by plain-policy (code) blocks for Tab and Shift+Tab: two spaces. */
export const ARCA_CODE_INDENT_UNIT = "  ";

/** One text replacement plus the selection to restore after it. All offsets are UTF-16. */
export interface ArcaCodeIndentEdit {
  readonly startUtf16: number;
  readonly deleteLenUtf16: number;
  readonly insertedText: string;
  readonly selectionStartUtf16: number;
  readonly selectionEndUtf16: number;
}

interface IndentLineEdit {
  readonly at: number;
  /** Positive: `delta` characters inserted at `at`. Negative: `-delta` leading spaces removed at `at`. */
  readonly delta: number;
}

function clampToText(text: string, value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.max(0, Math.min(text.length, Math.trunc(value)));
}

function lineStartOf(text: string, offset: number): number {
  if (offset <= 0) {
    return 0;
  }
  const newline = text.lastIndexOf("\n", offset - 1);
  return newline < 0 ? 0 : newline + 1;
}

function mapBoundary(boundary: number, edits: readonly IndentLineEdit[]): number {
  let shift = 0;
  for (const edit of edits) {
    if (boundary <= edit.at) {
      break;
    }
    if (edit.delta < 0 && boundary < edit.at - edit.delta) {
      return edit.at + shift;
    }
    shift += edit.delta;
  }
  return boundary + shift;
}

/**
 * Computes the edit for Tab (`outdent === false`) or Shift+Tab (`outdent === true`) in a code block.
 *
 * - Tab with a collapsed caret inserts one `unit` at the caret.
 * - Tab with a selection indents every touched line (a line is touched when the selection covers
 *   at least one character of it, or the caret is on it); the selected text is never replaced.
 *   Empty lines are skipped. A selection that ends right after a line break does not touch the
 *   next line.
 * - Shift+Tab removes up to `unit.length` leading spaces from every touched line (or the caret's
 *   line) and never inserts. Returns `null` when no line has anything to remove.
 *
 * One touched line yields a minimal edit at that line's start; several lines yield one
 * replacement of the whole touched region, so the change is one undo step.
 */
export function computeCodeIndentEdit(
  text: string,
  selectionStartUtf16: number,
  selectionEndUtf16: number,
  outdent: boolean,
  unit: string = ARCA_CODE_INDENT_UNIT,
): ArcaCodeIndentEdit | null {
  const a = clampToText(text, Math.min(selectionStartUtf16, selectionEndUtf16));
  const b = clampToText(text, Math.max(selectionStartUtf16, selectionEndUtf16));

  if (!outdent && a === b) {
    return Object.freeze({
      startUtf16: a,
      deleteLenUtf16: 0,
      insertedText: unit,
      selectionStartUtf16: a + unit.length,
      selectionEndUtf16: a + unit.length,
    });
  }

  const firstLineStart = lineStartOf(text, a);
  const lineStarts: number[] = [firstLineStart];
  const probe = b > a && text.charCodeAt(b - 1) === 10 ? b - 1 : b;
  for (let i = firstLineStart; i < probe; i += 1) {
    if (text.charCodeAt(i) === 10) {
      lineStarts.push(i + 1);
    }
  }

  const edits: IndentLineEdit[] = [];
  for (const at of lineStarts) {
    if (outdent) {
      let removable = 0;
      while (removable < unit.length && text.charCodeAt(at + removable) === 32) {
        removable += 1;
      }
      if (removable > 0) {
        edits.push({ at, delta: -removable });
      }
    } else if (at < text.length && text.charCodeAt(at) !== 10) {
      edits.push({ at, delta: unit.length });
    }
  }
  if (edits.length === 0) {
    return null;
  }

  const selectionStartUtf16Next = mapBoundary(a, edits);
  const selectionEndUtf16Next = mapBoundary(b, edits);

  if (edits.length === 1) {
    const only = edits[0]!;
    return Object.freeze({
      startUtf16: only.at,
      deleteLenUtf16: only.delta < 0 ? -only.delta : 0,
      insertedText: only.delta > 0 ? unit : "",
      selectionStartUtf16: selectionStartUtf16Next,
      selectionEndUtf16: selectionEndUtf16Next,
    });
  }

  const regionStart = edits[0]!.at;
  const lastEdit = edits[edits.length - 1]!;
  const newlineAfter = text.indexOf("\n", lastEdit.at);
  const regionEnd = newlineAfter < 0 ? text.length : newlineAfter;
  let rebuilt = "";
  let cursor = regionStart;
  for (const edit of edits) {
    rebuilt += text.slice(cursor, edit.at);
    if (edit.delta > 0) {
      rebuilt += unit;
      cursor = edit.at;
    } else {
      cursor = edit.at - edit.delta;
    }
  }
  rebuilt += text.slice(cursor, regionEnd);
  return Object.freeze({
    startUtf16: regionStart,
    deleteLenUtf16: regionEnd - regionStart,
    insertedText: rebuilt,
    selectionStartUtf16: selectionStartUtf16Next,
    selectionEndUtf16: selectionEndUtf16Next,
  });
}
