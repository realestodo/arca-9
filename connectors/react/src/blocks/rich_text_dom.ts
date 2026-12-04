import { Cbor, type CborValue } from "@arca9/collab/client";

import { validateRemoteMediaUrl } from "./derivations";
import type { ArcaBlockCreateSpec, ArcaPendingMarkOp } from "./editor_commands";
import type { ArcaListKind } from "./types";

export interface ArcaDomPoint {
  readonly node: Node;
  readonly offset: number;
}

export interface ArcaEditorRect {
  readonly top: number;
  readonly left: number;
  readonly right: number;
  readonly bottom: number;
  readonly width: number;
  readonly height: number;
}

export interface ArcaDomUtf16Selection {
  readonly startUtf16: number;
  readonly endUtf16: number;
  readonly isCollapsed: boolean;
  readonly boundingRect: ArcaEditorRect | null;
}

export interface ArcaInlineTriggerMatch {
  readonly query: string;
  readonly triggerStartUtf16: number;
  readonly triggerEndUtf16: number;
}

export interface ArcaMarkdownShortcutMatch {
  readonly prefixLengthUtf16: number;
  readonly spec: ArcaBlockCreateSpec;
  readonly createTrailingParagraph?: boolean;
}

export interface ArcaParsedPasteBlock {
  readonly kind: "paragraph" | "heading" | "bulleted-list" | "numbered-list" | "blockquote" | "code-block";
  readonly headingLevel?: 1 | 2 | 3 | 4 | 5 | 6;
  readonly text: string;
  readonly marks: readonly ArcaPendingMarkOp[];
}

function isElementNode(node: Node): node is Element {
  return node.nodeType === 1;
}

function isTextNode(node: Node): node is Text {
  return node.nodeType === 3;
}

function isInlineAtomElement(el: Element): boolean {
  return el.hasAttribute("data-arca-inline-atom");
}

function isZeroWidthBreak(el: Element): boolean {
  return (
    el.tagName === "BR" &&
    (el.hasAttribute("data-arca-empty-sentinel") ||
      el.hasAttribute("data-arca-trailing-break"))
  );
}

function isHighSurrogate(code: number): boolean {
  return code >= 0xd800 && code <= 0xdbff;
}

function isLowSurrogate(code: number): boolean {
  return code >= 0xdc00 && code <= 0xdfff;
}

/** Measures the canonical UTF-16 length contributed by a DOM node inside `[data-arca-rich-editor]`. */
export function measureNodeUtf16Length(node: Node): number {
  if (isTextNode(node)) {
    return node.data.length;
  }
  if (isElementNode(node)) {
    if (isInlineAtomElement(node)) {
      return 1;
    }
    if (node.tagName === "BR") {
      return isZeroWidthBreak(node) ? 0 : 1;
    }
    let total = 0;
    for (let i = 0; i < node.childNodes.length; i += 1) {
      total += measureNodeUtf16Length(node.childNodes[i]!);
    }
    return total;
  }
  return 0;
}

/**
 * Extracts canonical visible text (mapping `[data-arca-inline-atom]` to `U+FFFC`
 * and ignoring empty/trailing `<br>` sentinels) from a `contenteditable` root.
 */
export function extractCanonicalTextFromDom(rootEl: Element): string {
  let out = "";
  const walk = (node: Node): void => {
    if (isTextNode(node)) {
      out += node.data;
      return;
    }
    if (isElementNode(node)) {
      if (isInlineAtomElement(node)) {
        out += "\uFFFC";
        return;
      }
      if (node.tagName === "BR") {
        if (!isZeroWidthBreak(node)) {
          out += "\n";
        }
        return;
      }
      const isBlockDiv =
        node !== rootEl &&
        (node.tagName === "DIV" || node.tagName === "P") &&
        out.length > 0 &&
        !out.endsWith("\n");
      if (isBlockDiv) {
        out += "\n";
      }
      for (let i = 0; i < node.childNodes.length; i += 1) {
        walk(node.childNodes[i]!);
      }
    }
  };
  for (let i = 0; i < rootEl.childNodes.length; i += 1) {
    walk(rootEl.childNodes[i]!);
  }
  return out;
}

/**
 * Maps a DOM `(node, offset)` boundary point inside `rootEl` to its canonical UTF-16
 * code-unit offset (counting inline `U+FFFC` atoms as 1 and ignoring sentinel `<br>`).
 * Returns `null` if `targetNode` is not inside `rootEl`.
 */
export function domPointToUtf16Offset(
  rootEl: Element,
  targetNode: Node,
  targetOffset: number,
): number | null {
  if (targetNode !== rootEl && !rootEl.contains(targetNode)) {
    return null;
  }

  let offset = 0;
  let found: number | null = null;

  const walk = (node: Node): boolean => {
    if (node === targetNode) {
      if (isTextNode(node)) {
        const clamped = Math.max(0, Math.min(targetOffset, node.data.length));
        found = offset + clamped;
        return true;
      }
      if (isElementNode(node)) {
        if (isInlineAtomElement(node)) {
          found = targetOffset <= 0 ? offset : offset + 1;
          return true;
        }
        const limit = Math.max(0, Math.min(targetOffset, node.childNodes.length));
        for (let i = 0; i < limit; i += 1) {
          offset += measureNodeUtf16Length(node.childNodes[i]!);
        }
        found = offset;
        return true;
      }
      found = offset;
      return true;
    }

    if (isTextNode(node)) {
      offset += node.data.length;
      return false;
    }

    if (isElementNode(node)) {
      if (isInlineAtomElement(node)) {
        if (node.contains(targetNode)) {
          found = targetOffset <= 0 ? offset : offset + 1;
          return true;
        }
        offset += 1;
        return false;
      }
      if (node.tagName === "BR") {
        offset += isZeroWidthBreak(node) ? 0 : 1;
        return false;
      }
      for (let i = 0; i < node.childNodes.length; i += 1) {
        if (walk(node.childNodes[i]!)) {
          return true;
        }
      }
    }
    return false;
  };

  walk(rootEl);
  return found;
}

/**
 * Maps a canonical UTF-16 offset into a valid DOM `(node, offset)` boundary point
 * inside `rootEl`, never splitting surrogate pairs and never placing the caret inside
 * a `contentEditable="false"` inline void atom.
 */
export function utf16OffsetToDomPoint(
  rootEl: Element,
  targetUtf16Offset: number,
): ArcaDomPoint {
  const target = Math.max(0, Math.trunc(targetUtf16Offset));
  let offset = 0;
  let lastTextNode: Text | null = null;
  let lastInlineAtom: Element | null = null;

  const walk = (node: Node): ArcaDomPoint | null => {
    if (isTextNode(node)) {
      const len = node.data.length;
      lastTextNode = node;
      lastInlineAtom = null;
      if (target <= offset + len) {
        let local = target - offset;
        if (
          local > 0 &&
          local < len &&
          isHighSurrogate(node.data.charCodeAt(local - 1)) &&
          isLowSurrogate(node.data.charCodeAt(local))
        ) {
          local -= 1;
        }
        return { node, offset: local };
      }
      offset += len;
      return null;
    }

    if (isElementNode(node)) {
      if (isInlineAtomElement(node)) {
        const parent = node.parentNode ?? rootEl;
        const childIndex = Array.prototype.indexOf.call(parent.childNodes, node);
        lastInlineAtom = node;
        lastTextNode = null;
        if (target === offset) {
          return { node: parent, offset: Math.max(0, childIndex) };
        }
        if (target === offset + 1) {
          return { node: parent, offset: Math.max(0, childIndex + 1) };
        }
        offset += 1;
        return null;
      }

      if (node.tagName === "BR") {
        const parent = node.parentNode ?? rootEl;
        const childIndex = Array.prototype.indexOf.call(parent.childNodes, node);
        if (node.hasAttribute("data-arca-empty-sentinel")) {
          if (target === 0) {
            return { node: parent, offset: Math.max(0, childIndex) };
          }
          return null;
        }
        if (!isZeroWidthBreak(node)) {
          if (target === offset) {
            return { node: parent, offset: Math.max(0, childIndex) };
          }
          offset += 1;
          if (target === offset) {
            return { node: parent, offset: Math.max(0, childIndex + 1) };
          }
        }
        return null;
      }

      for (let i = 0; i < node.childNodes.length; i += 1) {
        const found = walk(node.childNodes[i]!);
        if (found !== null) {
          return found;
        }
      }
    }

    return null;
  };

  const found = walk(rootEl);
  if (found !== null) {
    return found;
  }

  if (lastTextNode !== null) {
    const tn: Text = lastTextNode;
    return { node: tn, offset: tn.data.length };
  }

  if (lastInlineAtom !== null) {
    const atom: Element = lastInlineAtom;
    const parent = atom.parentNode ?? rootEl;
    const idx = Array.prototype.indexOf.call(parent.childNodes, atom);
    return { node: parent, offset: Math.max(0, idx + 1) };
  }

  return { node: rootEl, offset: 0 };
}

function toEditorRect(rect: DOMRect | null | undefined): ArcaEditorRect | null {
  if (!rect) {
    return null;
  }
  if (
    rect.top === 0 &&
    rect.left === 0 &&
    rect.width === 0 &&
    rect.height === 0
  ) {
    return null;
  }
  return Object.freeze({
    top: rect.top,
    left: rect.left,
    right: rect.right,
    bottom: rect.bottom,
    width: rect.width,
    height: rect.height,
  });
}

/** Reads the current browser `Selection` inside `rootEl` as canonical ordered UTF-16 offsets. */
export function readDomSelectionUtf16(
  rootEl: Element,
): ArcaDomUtf16Selection | null {
  if (typeof window === "undefined" || typeof window.getSelection !== "function") {
    return null;
  }
  const selection = window.getSelection();
  if (!selection || selection.rangeCount === 0) {
    return null;
  }
  const anchorNode = selection.anchorNode;
  const focusNode = selection.focusNode;
  if (!anchorNode || !focusNode) {
    return null;
  }
  const anchorOff = domPointToUtf16Offset(rootEl, anchorNode, selection.anchorOffset);
  const focusOff = domPointToUtf16Offset(rootEl, focusNode, selection.focusOffset);
  if (anchorOff === null || focusOff === null) {
    return null;
  }
  const startUtf16 = Math.min(anchorOff, focusOff);
  const endUtf16 = Math.max(anchorOff, focusOff);

  let boundingRect: ArcaEditorRect | null = null;
  try {
    const range = selection.getRangeAt(0);
    if (typeof range.getBoundingClientRect === "function") {
      boundingRect = toEditorRect(range.getBoundingClientRect());
    }
    if (boundingRect === null && typeof rootEl.getBoundingClientRect === "function") {
      boundingRect = toEditorRect(rootEl.getBoundingClientRect());
    }
  } catch {
    boundingRect = null;
  }

  return Object.freeze({
    startUtf16,
    endUtf16,
    isCollapsed: startUtf16 === endUtf16,
    boundingRect,
  });
}

/** Applies canonical `[startUtf16, endUtf16]` selection to the DOM inside `rootEl`. */
export function applyUtf16SelectionToDom(
  rootEl: Element,
  startUtf16: number,
  endUtf16: number,
): boolean {
  if (
    typeof window === "undefined" ||
    typeof document === "undefined" ||
    typeof window.getSelection !== "function"
  ) {
    return false;
  }
  const selection = window.getSelection();
  if (!selection) {
    return false;
  }
  const orderedStart = Math.min(startUtf16, endUtf16);
  const orderedEnd = Math.max(startUtf16, endUtf16);
  const startPoint = utf16OffsetToDomPoint(rootEl, orderedStart);
  const endPoint =
    orderedEnd === orderedStart
      ? startPoint
      : utf16OffsetToDomPoint(rootEl, orderedEnd);

  try {
    const range = document.createRange();
    range.setStart(startPoint.node, startPoint.offset);
    range.setEnd(endPoint.node, endPoint.offset);
    selection.removeAllRanges();
    selection.addRange(range);
    return true;
  } catch {
    return false;
  }
}

/**
 * Detects an active `/` slash or `@` mention trigger right before `caretUtf16`
 * when preceded by start-of-block or whitespace and containing no spaces/newlines.
 */
export function detectInlineTrigger(
  text: string,
  caretUtf16: number,
  triggerChar: "/" | "@",
): ArcaInlineTriggerMatch | null {
  const clampedCaret = Math.max(0, Math.min(text.length, caretUtf16));
  if (clampedCaret === 0) {
    return null;
  }
  let idx = clampedCaret - 1;
  while (idx >= 0) {
    const ch = text[idx]!;
    if (ch === triggerChar) {
      if (idx === 0 || /\s/.test(text[idx - 1]!)) {
        const query = text.slice(idx + 1, clampedCaret);
        if (!/[\s\uFFFC]/.test(query)) {
          return Object.freeze({
            query,
            triggerStartUtf16: idx,
            triggerEndUtf16: clampedCaret,
          });
        }
      }
      return null;
    }
    if (/[\s\uFFFC]/.test(ch)) {
      return null;
    }
    idx -= 1;
  }
  return null;
}

/**
 * Detects markdown autoformat block prefixes typed at the start of a plain paragraph
 * immediately before pressing Space (or `---` before Space/Enter).
 */
export function detectMarkdownBlockShortcut(
  text: string,
  caretUtf16: number,
): ArcaMarkdownShortcutMatch | null {
  const prefix = text.slice(0, Math.max(0, Math.min(text.length, caretUtf16)));
  if (prefix.length === 0) {
    return null;
  }
  const headingMatch = /^(#{1,6})$/.exec(prefix);
  if (headingMatch) {
    const level = headingMatch[1]!.length as 1 | 2 | 3 | 4 | 5 | 6;
    return {
      prefixLengthUtf16: prefix.length,
      spec: { kind: "heading", level },
    };
  }
  if (prefix === "-" || prefix === "*") {
    return {
      prefixLengthUtf16: prefix.length,
      spec: { kind: "bulleted-list" },
    };
  }
  if (prefix === "1.") {
    return {
      prefixLengthUtf16: prefix.length,
      spec: { kind: "numbered-list" },
    };
  }
  if (prefix === "[]" || prefix === "[ ]") {
    return {
      prefixLengthUtf16: prefix.length,
      spec: { kind: "task-list", checked: false },
    };
  }
  if (prefix === "[x]" || prefix === "[X]") {
    return {
      prefixLengthUtf16: prefix.length,
      spec: { kind: "task-list", checked: true },
    };
  }
  if (prefix === ">") {
    return {
      prefixLengthUtf16: prefix.length,
      spec: { kind: "blockquote" },
    };
  }
  if (prefix === "---") {
    return {
      prefixLengthUtf16: prefix.length,
      spec: { kind: "horizontal-rule" },
      createTrailingParagraph: true,
    };
  }
  return null;
}

interface ActivePasteMark {
  readonly key: string;
  readonly value: CborValue;
}

/**
 * Safely parses pasted HTML (`text/html`) using an inert `DOMParser` document into
 * canonical text + marks + block structures (rejecting unsafe `javascript:`/`data:` links).
 */
export function parseRichHtmlPaste(html: string): readonly ArcaParsedPasteBlock[] {
  if (typeof DOMParser === "undefined" || html.trim().length === 0) {
    return [];
  }
  const parser = new DOMParser();
  const doc = parser.parseFromString(html, "text/html");
  const body = doc.body;
  if (!body) {
    return [];
  }

  const blocks: ArcaParsedPasteBlock[] = [];

  const collectInline = (
    node: Node,
    activeMarks: readonly ActivePasteMark[],
    buf: { text: string; scalarLen: number; marks: ArcaPendingMarkOp[] },
  ): void => {
    if (isTextNode(node)) {
      const normalized = node.data.replace(/\r\n?/g, "\n");
      if (normalized.length === 0) {
        return;
      }
      const startScalar = buf.scalarLen;
      const addedScalars = Array.from(normalized).length;
      buf.text += normalized;
      buf.scalarLen += addedScalars;
      for (const mark of activeMarks) {
        buf.marks.push({
          key: mark.key,
          value: mark.value,
          startOffsetScalar: startScalar,
          endOffsetScalar: startScalar + addedScalars,
        });
      }
      return;
    }

    if (!isElementNode(node)) {
      return;
    }

    const tag = node.tagName.toUpperCase();
    if (tag === "SCRIPT" || tag === "STYLE" || tag === "META" || tag === "LINK") {
      return;
    }
    if (tag === "BR") {
      buf.text += "\n";
      buf.scalarLen += 1;
      return;
    }

    const nextMarks: ActivePasteMark[] = [...activeMarks];
    if (tag === "B" || tag === "STRONG") {
      nextMarks.push({ key: "core.bold", value: Cbor.bool(true) });
    } else if (tag === "I" || tag === "EM") {
      nextMarks.push({ key: "core.italic", value: Cbor.bool(true) });
    } else if (tag === "U") {
      nextMarks.push({ key: "core.underline", value: Cbor.bool(true) });
    } else if (tag === "S" || tag === "DEL" || tag === "STRIKE") {
      nextMarks.push({ key: "core.strikethrough", value: Cbor.bool(true) });
    } else if (tag === "CODE") {
      nextMarks.push({ key: "core.code", value: Cbor.bool(true) });
    } else if (tag === "KBD") {
      nextMarks.push({ key: "core.kbd", value: Cbor.bool(true) });
    } else if (tag === "SUP") {
      nextMarks.push({ key: "core.superscript", value: Cbor.bool(true) });
    } else if (tag === "SUB") {
      nextMarks.push({ key: "core.subscript", value: Cbor.bool(true) });
    } else if (tag === "MARK") {
      nextMarks.push({ key: "core.highlight", value: Cbor.bool(true) });
    } else if (tag === "A") {
      const href = node.getAttribute("href");
      const safeUrl = href ? validateRemoteMediaUrl(href) : null;
      if (safeUrl) {
        nextMarks.push({
          key: "core.link",
          value: Cbor.map([[Cbor.text("url"), Cbor.text(safeUrl)]]),
        });
      }
    }

    for (let i = 0; i < node.childNodes.length; i += 1) {
      collectInline(node.childNodes[i]!, nextMarks, buf);
    }
  };

  const pushInlineBuf = (
    kind: ArcaParsedPasteBlock["kind"],
    buf: { text: string; scalarLen: number; marks: ArcaPendingMarkOp[] },
    headingLevel?: 1 | 2 | 3 | 4 | 5 | 6,
  ): void => {
    if (buf.text.length === 0 && kind === "paragraph") {
      return;
    }
    blocks.push(
      Object.freeze({
        kind,
        ...(headingLevel !== undefined ? { headingLevel } : {}),
        text: buf.text,
        marks: Object.freeze(buf.marks),
      }),
    );
  };

  const visitBlockChildren = (
    parent: Element,
    listKind: ArcaListKind | null,
  ): void => {
    let inlineBuf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
    const flushInline = () => {
      if (inlineBuf.text.length > 0) {
        pushInlineBuf(
          listKind === "bulleted"
            ? "bulleted-list"
            : listKind === "numbered"
              ? "numbered-list"
              : "paragraph",
          inlineBuf,
        );
        inlineBuf = { text: "", scalarLen: 0, marks: [] };
      }
    };

    for (let i = 0; i < parent.childNodes.length; i += 1) {
      const child = parent.childNodes[i]!;
      if (!isElementNode(child)) {
        collectInline(child, [], inlineBuf);
        continue;
      }
      const tag = child.tagName.toUpperCase();
      if (tag === "SCRIPT" || tag === "STYLE" || tag === "META") {
        continue;
      }
      if (/^H([1-6])$/.test(tag)) {
        flushInline();
        const level = Number(tag[1]) as 1 | 2 | 3 | 4 | 5 | 6;
        const buf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
        collectInline(child, [], buf);
        pushInlineBuf("heading", buf, level);
      } else if (tag === "P" || tag === "DIV") {
        flushInline();
        const hasNestedBlocks = Array.from(child.children).some((el) =>
          /^(P|DIV|UL|OL|LI|BLOCKQUOTE|PRE|H[1-6])$/i.test(el.tagName),
        );
        if (hasNestedBlocks) {
          visitBlockChildren(child, listKind);
        } else {
          const buf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
          collectInline(child, [], buf);
          pushInlineBuf("paragraph", buf);
        }
      } else if (tag === "UL") {
        flushInline();
        visitBlockChildren(child, "bulleted");
      } else if (tag === "OL") {
        flushInline();
        visitBlockChildren(child, "numbered");
      } else if (tag === "LI") {
        flushInline();
        const buf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
        collectInline(child, [], buf);
        pushInlineBuf(
          listKind === "numbered" ? "numbered-list" : "bulleted-list",
          buf,
        );
      } else if (tag === "BLOCKQUOTE") {
        flushInline();
        const buf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
        collectInline(child, [], buf);
        pushInlineBuf("blockquote", buf);
      } else if (tag === "PRE") {
        flushInline();
        const plain = (child.textContent ?? "").replace(/\r\n?/g, "\n");
        blocks.push(
          Object.freeze({
            kind: "code-block",
            text: plain,
            marks: Object.freeze([]),
          }),
        );
      } else {
        collectInline(child, [], inlineBuf);
      }
    }
    flushInline();
  };

  visitBlockChildren(body, null);
  return Object.freeze(blocks);
}
