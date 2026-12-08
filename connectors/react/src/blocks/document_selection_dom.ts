import type { ArcaDocumentPoint } from "./document_selection";
import type { ArcaMountedEditorHandle } from "./editor_controller";
import { domPointToUtf16Offset, utf16OffsetToDomPoint } from "./rich_text_dom";

export const ARCA_EDITOR_SELECTOR = '[data-arca-rich-editor="true"]';

/** The rich editor host that contains `node`, only when it lives inside `container`. */
export function editorHostOf(container: HTMLElement, node: Node | null): HTMLElement | null {
  if (node === null) {
    return null;
  }
  const element: Element | null =
    node.nodeType === 1 ? (node as Element) : node.parentElement;
  if (element === null) {
    return null;
  }
  const host = element.closest(ARCA_EDITOR_SELECTOR);
  if (host === null || !container.contains(host)) {
    return null;
  }
  return host as HTMLElement;
}

/** Point of an editor host (`blockId`, `textId` come from its data attributes). */
export function pointOfHost(host: HTMLElement, utf16: number): ArcaDocumentPoint | null {
  const textId = host.getAttribute("data-arca-text-id");
  const blockId = host.getAttribute("data-arca-block-id");
  if (!textId || !blockId) {
    return null;
  }
  return Object.freeze({
    blockId: blockId.toLowerCase(),
    textId: textId.toLowerCase(),
    utf16: Math.max(0, Math.trunc(utf16)),
  });
}

export interface ArcaNativeEditorSelection {
  readonly host: HTMLElement;
  readonly anchor: ArcaDocumentPoint;
  readonly focus: ArcaDocumentPoint;
}

/** The browser selection when anchor and focus are inside ONE editor of `container`; otherwise `null`. */
export function readNativeEditorSelection(
  container: HTMLElement,
): ArcaNativeEditorSelection | null {
  if (typeof window === "undefined" || typeof window.getSelection !== "function") {
    return null;
  }
  const selection = window.getSelection();
  if (
    selection === null ||
    selection.rangeCount === 0 ||
    selection.anchorNode === null ||
    selection.focusNode === null
  ) {
    return null;
  }
  const host = editorHostOf(container, selection.anchorNode);
  const focusHost = editorHostOf(container, selection.focusNode);
  if (host === null || host !== focusHost) {
    return null;
  }
  const anchorOffset = domPointToUtf16Offset(host, selection.anchorNode, selection.anchorOffset);
  const focusOffset = domPointToUtf16Offset(host, selection.focusNode, selection.focusOffset);
  if (anchorOffset === null || focusOffset === null) {
    return null;
  }
  const anchor = pointOfHost(host, anchorOffset);
  const focus = pointOfHost(host, focusOffset);
  if (anchor === null || focus === null) {
    return null;
  }
  return Object.freeze({ host, anchor, focus });
}

interface ArcaCaretPositionLike {
  readonly offsetNode: Node;
  readonly offset: number;
}

interface ArcaDocumentWithCaretApis {
  caretPositionFromPoint?: (x: number, y: number) => ArcaCaretPositionLike | null;
  caretRangeFromPoint?: (x: number, y: number) => Range | null;
}

/** DOM point under client coordinates (`caretPositionFromPoint`, then `caretRangeFromPoint`). */
export function caretPointFromCoordinates(
  x: number,
  y: number,
): { readonly node: Node; readonly offset: number } | null {
  if (typeof document === "undefined") {
    return null;
  }
  const api = document as unknown as ArcaDocumentWithCaretApis;
  try {
    if (typeof api.caretPositionFromPoint === "function") {
      const position = api.caretPositionFromPoint(x, y);
      if (position !== null && position !== undefined) {
        return { node: position.offsetNode, offset: position.offset };
      }
    }
    if (typeof api.caretRangeFromPoint === "function") {
      const range = api.caretRangeFromPoint(x, y);
      if (range !== null && range !== undefined) {
        return { node: range.startContainer, offset: range.startOffset };
      }
    }
  } catch {
    return null;
  }
  return null;
}

/** UTF-16 offset inside `host` under client coordinates, or `null` when the point is not inside the host. */
export function utf16AtCoordinates(host: HTMLElement, x: number, y: number): number | null {
  const caret = caretPointFromCoordinates(x, y);
  if (caret === null) {
    return null;
  }
  if (caret.node !== host && !host.contains(caret.node)) {
    return null;
  }
  return domPointToUtf16Offset(host, caret.node, caret.offset);
}

export interface ArcaCaretBox {
  readonly x: number;
  readonly top: number;
  readonly bottom: number;
}

/** Client box of the character next to `utf16` (x is the caret x); `null` when the engine reports no layout. */
export function caretBoxAtOffset(
  host: HTMLElement,
  text: string,
  utf16: number,
): ArcaCaretBox | null {
  const probe = (from: number, to: number, side: "left" | "right"): ArcaCaretBox | null => {
    const a = utf16OffsetToDomPoint(host, from);
    const b = utf16OffsetToDomPoint(host, to);
    const range = document.createRange();
    range.setStart(a.node, a.offset);
    range.setEnd(b.node, b.offset);
    const rects = range.getClientRects();
    if (!rects || rects.length === 0) {
      return null;
    }
    const rect = side === "right" ? rects[rects.length - 1] : rects[0];
    if (!rect || (rect.height === 0 && rect.width === 0)) {
      return null;
    }
    return { x: side === "right" ? rect.right : rect.left, top: rect.top, bottom: rect.bottom };
  };
  try {
    if (utf16 > 0 && text[utf16 - 1] !== "\n") {
      const box = probe(utf16 - 1, utf16, "right");
      if (box !== null) {
        return box;
      }
    }
    if (utf16 < text.length) {
      const box = probe(utf16, utf16 + 1, "left");
      if (box !== null) {
        return box;
      }
    }
    if (utf16 > 0) {
      return probe(utf16 - 1, utf16, "right");
    }
  } catch {
    return null;
  }
  return null;
}

export interface ArcaResolvedEditorPoint {
  readonly handle: ArcaMountedEditorHandle;
  readonly utf16: number;
}

/**
 * Editor and offset under client coordinates. The pointer may be over the editor, over the gap between
 * blocks (nearest editor vertically wins) or outside every editor (`null` when outside the container band).
 */
export function resolveEditorPoint(
  container: HTMLElement,
  handles: readonly ArcaMountedEditorHandle[],
  getTextLength: (textId: string) => number,
  x: number,
  y: number,
): ArcaResolvedEditorPoint | null {
  if (typeof document === "undefined") {
    return null;
  }
  const hit = typeof document.elementFromPoint === "function" ? document.elementFromPoint(x, y) : null;
  let handle: ArcaMountedEditorHandle | null = null;
  if (hit !== null && container.contains(hit)) {
    const host = editorHostOf(container, hit);
    if (host !== null) {
      handle = handles.find((candidate) => candidate.getElement() === host) ?? null;
    }
  }
  if (handle === null) {
    const bounds = container.getBoundingClientRect();
    if (y < bounds.top || y > bounds.bottom) {
      return null;
    }
    let bestDistance = Number.POSITIVE_INFINITY;
    for (const candidate of handles) {
      const element = candidate.getElement();
      if (element === null) {
        continue;
      }
      const rect = element.getBoundingClientRect();
      if (rect.height === 0 && rect.width === 0) {
        continue;
      }
      const distance = y < rect.top ? rect.top - y : y > rect.bottom ? y - rect.bottom : 0;
      if (distance < bestDistance) {
        bestDistance = distance;
        handle = candidate;
      }
    }
    if (handle === null) {
      return null;
    }
  }
  const element = handle.getElement();
  if (element === null) {
    return null;
  }
  const length = getTextLength(handle.textId);
  const exact = utf16AtCoordinates(element, x, y);
  if (exact !== null) {
    return { handle, utf16: Math.max(0, Math.min(length, exact)) };
  }
  const rect = element.getBoundingClientRect();
  let utf16 = 0;
  if (y < rect.top) {
    utf16 = 0;
  } else if (y > rect.bottom) {
    utf16 = length;
  } else if (rect.width > 0) {
    utf16 = Math.round(length * Math.max(0, Math.min(1, (x - rect.left) / rect.width)));
  }
  return { handle, utf16 };
}

/** `true` when `target` is, or sits inside, a control that must keep the document selection alive when clicked. */
export function isInteractiveControl(target: EventTarget | null): boolean {
  const element = target as Element | null;
  if (element === null || typeof element.closest !== "function") {
    return false;
  }
  return (
    element.closest('button, input, select, textarea, a[href], [role="button"]') !== null
  );
}
