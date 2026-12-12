import type { ArcaPresenceSelection } from "@arca9/collab/client";

import { caretBoxAtOffset } from "./document_selection_dom";
import { scalarIndexToUtf16Offset } from "./editor_commands";
import { extractCanonicalTextFromDom, utf16OffsetToDomPoint } from "./rich_text_dom";

export interface PresenceBox {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface PresenceGeometry {
  readonly caret: PresenceBox;
  readonly rects: readonly PresenceBox[];
}

/** Use a detached Range, never the browser's Selection or a marker inside contenteditable. */
export function measurePresence(
  host: HTMLElement,
  selection: ArcaPresenceSelection,
  layer: HTMLElement,
): PresenceGeometry | null {
  const root = layer.getBoundingClientRect();
  if (!root.width || !root.height || !host.getClientRects().length || host.dataset.arcaComposing === "true") {
    return null;
  }
  // Use the actual rendered text, including one U+FFFC per atom. A remote read
  // can arrive before the local editor has rendered the corresponding change.
  const text = extractCanonicalTextFromDom(host);
  const start = scalarIndexToUtf16Offset(text, selection.startScalar);
  const end = scalarIndexToUtf16Offset(text, selection.endScalar);
  if (end === text.length && selection.endScalar > Array.from(text).length) return null;
  const a = utf16OffsetToDomPoint(host, start);
  const b = utf16OffsetToDomPoint(host, end);
  const range = host.ownerDocument.createRange();
  range.setStart(a.node, a.offset);
  range.setEnd(b.node, b.offset);
  const scaleX = layer.offsetWidth / root.width;
  const scaleY = layer.offsetHeight / root.height;
  const rects: PresenceBox[] = [];
  if (start !== end) {
    for (const rect of Array.from(range.getClientRects())) {
      if (!rect.width || !rect.height) continue;
      // Some engines report both a fully selected mark and its text.
      const x = (rect.left - root.left) * scaleX;
      const y = (rect.top - root.top) * scaleY;
      const prev = rects.at(-1);
      if (prev && x === prev.x && y === prev.y && rect.width * scaleX === prev.width) continue;
      rects.push({ x, y, width: rect.width * scaleX, height: rect.height * scaleY });
    }
  }

  range.collapse(false);
  const sentinel = end === text.length && (!end || text.endsWith("\n"))
    ? host.querySelector("br[data-arca-empty-sentinel], br[data-arca-trailing-break]")
    : null;
  const rect = sentinel?.getBoundingClientRect() ?? range.getClientRects()[0];
  const box = rect?.height
    ? { x: rect.left, top: rect.top, bottom: rect.bottom }
    : caretBoxAtOffset(host, text, end);
  if (!box && text.length) return null;
  const bounds = host.getBoundingClientRect();
  const height = box ? box.bottom - box.top : bounds.height;
  if (height <= 0) return null;
  return {
    caret: {
      x: ((box?.x ?? bounds.left) - root.left) * scaleX,
      y: ((box?.top ?? bounds.top) - root.top) * scaleY,
      width: 2,
      height: height * scaleY,
    },
    rects,
  };
}

/** Prefer an attached flag above the caret. Try the other side, then another row. */
export function placePresenceLabel(
  caret: PresenceBox,
  width: number,
  height: number,
  layerWidth: number,
  layerHeight: number,
  occupied: readonly PresenceBox[],
  scrollTop = 0,
): PresenceBox | null {
  const x = Math.max(0, Math.min(caret.x, layerWidth - width));
  const left = Math.max(0, Math.min(caret.x - width + caret.width, layerWidth - width));
  const available = (start: number, y: number) =>
    start >= 0 && start + width <= layerWidth &&
    y >= scrollTop && y + height <= scrollTop + layerHeight &&
    occupied.every(other =>
      start + width + 3 <= other.x || start >= other.x + other.width + 3 ||
      y + height + 3 <= other.y || y >= other.y + other.height + 3
    );
  for (const above of [true, false]) {
    for (let row = 0; row <= occupied.length; row += 1) {
      const y = above
        ? caret.y - (row + 1) * height - row * 3
        : caret.y + caret.height + row * (height + 3);
      for (const start of [x, left]) {
        if (available(start, y)) return { x: start, y, width, height };
      }
    }
  }
  // A one-line editor may have less padding than the flag's height on both sides.
  const y = Math.max(scrollTop, Math.min(
    caret.y + (caret.height - height) / 2, scrollTop + layerHeight - height,
  ));
  for (const start of [caret.x + caret.width + 3, caret.x - width - 3]) {
    if (available(start, y)) return { x: start, y, width, height };
  }
  return null;
}
