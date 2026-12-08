import { Cbor, type CborValue } from "@arca9/collab/client";

import { validateArcaLinkUrl } from "./derivations";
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

/** Options of `detectInlineTrigger`. */
export interface ArcaInlineTriggerOptions {
  /**
   * Characters, besides the start of the text and whitespace, that may directly precede the
   * trigger character. Every UTF-16 code unit of the string counts as one boundary character
   * (supplementary-plane characters are not supported). Default: none.
   */
  readonly boundaryChars?: string;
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
  options?: ArcaInlineTriggerOptions,
): ArcaInlineTriggerMatch | null {
  const boundaryChars = options?.boundaryChars ?? "";
  const clampedCaret = Math.max(0, Math.min(text.length, caretUtf16));
  if (clampedCaret === 0) {
    return null;
  }
  let idx = clampedCaret - 1;
  while (idx >= 0) {
    const ch = text[idx]!;
    if (ch === triggerChar) {
      if (
        idx === 0 ||
        /\s/.test(text[idx - 1]!) ||
        (boundaryChars.length > 0 && boundaryChars.includes(text[idx - 1]!))
      ) {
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

/** Options of `parseRichHtmlPaste`. */
export interface ArcaPasteHtmlOptions {
  /** URL schemes accepted for pasted `<a href>` links. Defaults to `DEFAULT_ARCA_LINK_SCHEMES`. */
  readonly linkSchemes?: readonly string[];
}

/**
 * What an inline `style` attribute says about one text mark: `true` when it asserts the mark, `false`
 * when it explicitly negates it, `null` when it says nothing.
 */
export interface ArcaPasteStyleIntent {
  readonly bold: boolean | null;
  readonly italic: boolean | null;
  readonly underline: boolean | null;
  readonly strikethrough: boolean | null;
}

/** Inline wrapper tags that are traversed as containers when they hold block elements (Google Docs wraps its paragraphs in a `<b>`). */
const PASTE_INLINE_WRAPPER_TAGS: ReadonlySet<string> = new Set([
  "A",
  "B",
  "CODE",
  "DEL",
  "EM",
  "FONT",
  "I",
  "INS",
  "KBD",
  "MARK",
  "S",
  "SMALL",
  "SPAN",
  "STRIKE",
  "STRONG",
  "SUB",
  "SUP",
  "U",
]);

const PASTE_BLOCK_DESCENDANT_SELECTOR =
  "p, div, ul, ol, li, blockquote, pre, h1, h2, h3, h4, h5, h6";

function containsBlockDescendant(element: Element): boolean {
  return element.querySelector(PASTE_BLOCK_DESCENDANT_SELECTOR) !== null;
}

function parseInlineStyleDeclarations(
  style: string | null | undefined,
): ReadonlyMap<string, string> {
  const declarations = new Map<string, string>();
  if (style === null || style === undefined || style.length === 0) {
    return declarations;
  }
  for (const declaration of style.split(";")) {
    const colon = declaration.indexOf(":");
    if (colon <= 0) {
      continue;
    }
    const property = declaration.slice(0, colon).trim().toLowerCase();
    const value = declaration
      .slice(colon + 1)
      .replace(/!\s*important\s*$/i, "")
      .trim()
      .toLowerCase();
    if (property.length > 0 && value.length > 0) {
      declarations.set(property, value);
    }
  }
  return declarations;
}

function weightIntent(value: string | undefined): boolean | null {
  if (value === undefined) {
    return null;
  }
  if (value === "bold" || value === "bolder") {
    return true;
  }
  if (value === "normal" || value === "lighter") {
    return false;
  }
  if (!/^\d+(?:\.\d+)?$/.test(value)) {
    return null;
  }
  return Number(value) >= 600;
}

function fontStyleIntent(value: string | undefined): boolean | null {
  if (value === undefined) {
    return null;
  }
  if (value === "italic" || value.startsWith("oblique")) {
    return true;
  }
  return value === "normal" ? false : null;
}

function decorationIntent(
  value: string | undefined,
  token: "underline" | "line-through",
): boolean | null {
  if (value === undefined) {
    return null;
  }
  const tokens = value.split(/[\s,]+/);
  if (tokens.includes(token)) {
    return true;
  }
  return tokens.some(
    (entry) =>
      entry === "none" ||
      entry === "underline" ||
      entry === "line-through" ||
      entry === "overline",
  )
    ? false
    : null;
}

/**
 * Reads the bold, italic, underline and strikethrough intent of an inline `style` attribute:
 * `font-weight` (`bold`, `bolder` or a number of 600 or more is bold; `normal`, `lighter` or a number
 * below 600 negates), `font-style` (`italic` or `oblique...` asserts, `normal` negates) and
 * `text-decoration-line` (preferred) or `text-decoration` (tokens `underline`, `line-through`; a
 * declaration without the token negates it). Anything else is `null` (silent).
 */
export function readPasteStyleIntent(
  style: string | null | undefined,
): ArcaPasteStyleIntent {
  const declarations = parseInlineStyleDeclarations(style);
  const decoration =
    declarations.get("text-decoration-line") ?? declarations.get("text-decoration");
  return {
    bold: weightIntent(declarations.get("font-weight")),
    italic: fontStyleIntent(declarations.get("font-style")),
    underline: decorationIntent(decoration, "underline"),
    strikethrough: decorationIntent(decoration, "line-through"),
  };
}

/**
 * The marks one element contributes. `b`/`strong`, `i`/`em`, `u` and `s`/`del`/`strike` keep their mark
 * unless their own inline style explicitly negates it (`font-weight: normal` or below 600,
 * `font-style: normal`, a `text-decoration` without the token). A `span` contributes a mark only when its
 * inline style asserts it. No other element gets a mark from its style.
 */
function pasteMarksForElement(
  node: Element,
  tag: string,
  options: ArcaPasteHtmlOptions | undefined,
): ActivePasteMark[] {
  const marks: ActivePasteMark[] = [];
  const intent = readPasteStyleIntent(node.getAttribute("style"));
  const isSpan = tag === "SPAN";
  const addBold =
    tag === "B" || tag === "STRONG" ? intent.bold !== false : isSpan && intent.bold === true;
  const addItalic =
    tag === "I" || tag === "EM" ? intent.italic !== false : isSpan && intent.italic === true;
  const addUnderline =
    tag === "U" ? intent.underline !== false : isSpan && intent.underline === true;
  const addStrikethrough =
    tag === "S" || tag === "DEL" || tag === "STRIKE"
      ? intent.strikethrough !== false
      : isSpan && intent.strikethrough === true;
  if (addBold) {
    marks.push({ key: "core.bold", value: Cbor.bool(true) });
  }
  if (addItalic) {
    marks.push({ key: "core.italic", value: Cbor.bool(true) });
  }
  if (addUnderline) {
    marks.push({ key: "core.underline", value: Cbor.bool(true) });
  }
  if (addStrikethrough) {
    marks.push({ key: "core.strikethrough", value: Cbor.bool(true) });
  }
  if (tag === "CODE") {
    marks.push({ key: "core.code", value: Cbor.bool(true) });
  } else if (tag === "KBD") {
    marks.push({ key: "core.kbd", value: Cbor.bool(true) });
  } else if (tag === "SUP") {
    marks.push({ key: "core.superscript", value: Cbor.bool(true) });
  } else if (tag === "SUB") {
    marks.push({ key: "core.subscript", value: Cbor.bool(true) });
  } else if (tag === "MARK") {
    marks.push({ key: "core.highlight", value: Cbor.bool(true) });
  } else if (tag === "A") {
    const href = node.getAttribute("href");
    const safeUrl = href ? validateArcaLinkUrl(href, options?.linkSchemes) : null;
    if (safeUrl) {
      marks.push({
        key: "core.link",
        value: Cbor.map([[Cbor.text("url"), Cbor.text(safeUrl)]]),
      });
    }
  }
  return marks;
}

interface ActivePasteMark {
  readonly key: string;
  readonly value: CborValue;
}

/**
 * Safely parses pasted HTML (`text/html`) using an inert `DOMParser` document into
 * canonical text + marks + block structures (rejecting unsafe `javascript:`/`data:` links).
 */
export function parseRichHtmlPaste(
  html: string,
  options?: ArcaPasteHtmlOptions,
): readonly ArcaParsedPasteBlock[] {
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

    const nextMarks: ActivePasteMark[] = [
      ...activeMarks,
      ...pasteMarksForElement(node, tag, options),
    ];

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
    inherited: readonly ActivePasteMark[],
  ): void => {
    let inlineBuf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
    const flushInline = () => {
      if (inlineBuf.text.trim().length > 0) {
        pushInlineBuf(
          listKind === "bulleted"
            ? "bulleted-list"
            : listKind === "numbered"
              ? "numbered-list"
              : "paragraph",
          inlineBuf,
        );
      }
      inlineBuf = { text: "", scalarLen: 0, marks: [] };
    };

    for (let i = 0; i < parent.childNodes.length; i += 1) {
      const child = parent.childNodes[i]!;
      if (!isElementNode(child)) {
        collectInline(child, inherited, inlineBuf);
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
        collectInline(child, inherited, buf);
        pushInlineBuf("heading", buf, level);
      } else if (tag === "P" || tag === "DIV") {
        flushInline();
        const hasNestedBlocks = Array.from(child.children).some(
          (el) =>
            /^(P|DIV|UL|OL|LI|BLOCKQUOTE|PRE|H[1-6])$/i.test(el.tagName) ||
            (PASTE_INLINE_WRAPPER_TAGS.has(el.tagName.toUpperCase()) &&
              containsBlockDescendant(el)),
        );
        if (hasNestedBlocks) {
          visitBlockChildren(child, listKind, inherited);
        } else {
          const buf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
          collectInline(child, inherited, buf);
          pushInlineBuf("paragraph", buf);
        }
      } else if (tag === "UL") {
        flushInline();
        visitBlockChildren(child, "bulleted", inherited);
      } else if (tag === "OL") {
        flushInline();
        visitBlockChildren(child, "numbered", inherited);
      } else if (tag === "LI") {
        flushInline();
        const buf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
        collectInline(child, inherited, buf);
        pushInlineBuf(
          listKind === "numbered" ? "numbered-list" : "bulleted-list",
          buf,
        );
      } else if (tag === "BLOCKQUOTE") {
        flushInline();
        const buf = { text: "", scalarLen: 0, marks: [] as ArcaPendingMarkOp[] };
        collectInline(child, inherited, buf);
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
      } else if (PASTE_INLINE_WRAPPER_TAGS.has(tag) && containsBlockDescendant(child)) {
        flushInline();
        visitBlockChildren(child, listKind, [
          ...inherited,
          ...pasteMarksForElement(child, tag, options),
        ]);
      } else {
        collectInline(child, inherited, inlineBuf);
      }
    }
    flushInline();
  };

  visitBlockChildren(body, null, []);
  return Object.freeze(blocks);
}

/**
 * `true` when `node` is, or sits inside, an element carrying `data-arca-trigger-surface`.
 * Hosts put that attribute on their slash and mention menus so that moving focus into the menu
 * does not dismiss the open trigger.
 */
export function isNodeInsideTriggerSurface(node: Node | null): boolean {
  if (node === null) {
    return false;
  }
  const element = isElementNode(node) ? node : node.parentElement;
  return (
    element !== null &&
    typeof element.closest === "function" &&
    element.closest("[data-arca-trigger-surface]") !== null
  );
}
