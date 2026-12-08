import {
  Cbor,
  type CborValue,
  type InlineView,
  type MarkRangeView,
} from "@arca9/collab/client";

import { utf16ToScalarIndex } from "./document_selection";
import {
  countUnicodeScalars,
  extractPlainTextForCopy,
  normalizeArcaMarkCborValue,
  normalizeArcaMarkKey,
  scalarIndexToUtf16Offset,
  textPolicyForBlockType,
  VALID_INLINE_KINDS,
  type ArcaBlockCreateSpec,
} from "./editor_commands";
import { parseRichHtmlPaste, type ArcaParsedPasteBlock, type ArcaPasteHtmlOptions } from "./rich_text_dom";
import {
  readBlockBoolField,
  readBlockIntField,
  readBlockStringField,
  type ArcaBlockNodeSnapshot,
  type ArcaBlockTextAlignment,
  type ArcaTextNodeSnapshot,
} from "./types";

/** Private clipboard type that round-trips blocks, marks and inline atoms between Arca-9 editors. */
export const ARCA_CLIPBOARD_MIME = "application/x-arca9-blocks+json";
export const ARCA_CLIPBOARD_VERSION = 1;

/** Block types the private clipboard payload carries with their own type; any other block is copied as text only. */
const CLIPBOARD_CARRIED_BLOCK_TYPES: ReadonlySet<string> = new Set([
  "core.paragraph",
  "core.heading",
  "core.code-block",
]);

/** True when a cut may remove a whole block of this type because the clipboard payload preserves it. */
export function isClipboardCarriedBlockType(typeId: string): boolean {
  return CLIPBOARD_CARRIED_BLOCK_TYPES.has(typeId);
}

const MAX_PAYLOAD_CHARS = 8_000_000;
const MAX_BLOCKS = 2000;
const MAX_TEXT_CHARS = 1_000_000;
const MAX_MARKS = 10_000;
const MAX_INLINES = 10_000;
const MAX_CBOR_DEPTH = 16;
const MAX_CBOR_ENTRIES = 1024;
const MAX_FIELDS = 16;

const TEXT_ALIGNMENTS: ReadonlySet<string> = new Set([
  "start",
  "left",
  "center",
  "right",
  "end",
  "justify",
]);

// ---------------------------------------------------------------------------
// Lossless JSON form of a CBOR value
// ---------------------------------------------------------------------------

export type ArcaClipboardCbor =
  | { readonly k: "null" }
  | { readonly k: "bool"; readonly v: boolean }
  | { readonly k: "uint" | "nint"; readonly v: string }
  | { readonly k: "text"; readonly v: string }
  | { readonly k: "bytes"; readonly v: string }
  | { readonly k: "array"; readonly v: readonly ArcaClipboardCbor[] }
  | {
      readonly k: "map";
      readonly v: ReadonlyArray<readonly [ArcaClipboardCbor, ArcaClipboardCbor]>;
    };

export function bytesToHex(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) {
    out += byte.toString(16).padStart(2, "0");
  }
  return out;
}

export function hexToBytes(hex: string): Uint8Array | null {
  if (hex.length % 2 !== 0 || !/^[0-9a-fA-F]*$/.test(hex)) {
    return null;
  }
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

export function cborToClipboardJson(value: CborValue): ArcaClipboardCbor {
  switch (value.kind) {
    case "null":
      return { k: "null" };
    case "bool":
      return { k: "bool", v: value.value };
    case "uint":
      return { k: "uint", v: value.value.toString() };
    case "nint":
      return { k: "nint", v: value.value.toString() };
    case "text":
      return { k: "text", v: value.value };
    case "bytes":
      return { k: "bytes", v: bytesToHex(value.value) };
    case "array":
      return { k: "array", v: value.value.map(cborToClipboardJson) };
    case "map":
      return {
        k: "map",
        v: value.value.map(
          ([key, entry]) =>
            [cborToClipboardJson(key), cborToClipboardJson(entry)] as const,
        ),
      };
  }
}

/** Decodes the JSON form; returns `null` for anything that is not a well-formed, bounded value. */
export function clipboardJsonToCbor(json: unknown, depth = 0): CborValue | null {
  if (depth > MAX_CBOR_DEPTH || typeof json !== "object" || json === null) {
    return null;
  }
  const node = json as { readonly k?: unknown; readonly v?: unknown };
  switch (node.k) {
    case "null":
      return Cbor.null();
    case "bool":
      return typeof node.v === "boolean" ? Cbor.bool(node.v) : null;
    case "uint":
    case "nint": {
      if (typeof node.v !== "string" || !/^-?[0-9]{1,20}$/.test(node.v)) {
        return null;
      }
      try {
        const big = BigInt(node.v);
        if (node.k === "uint" && big < 0n) {
          return null;
        }
        if (node.k === "nint" && big >= 0n) {
          return null;
        }
        return Cbor.int(big);
      } catch {
        return null;
      }
    }
    case "text":
      return typeof node.v === "string" ? Cbor.text(node.v) : null;
    case "bytes": {
      if (typeof node.v !== "string") {
        return null;
      }
      const bytes = hexToBytes(node.v);
      return bytes === null ? null : Cbor.bytes(bytes);
    }
    case "array": {
      if (!Array.isArray(node.v) || node.v.length > MAX_CBOR_ENTRIES) {
        return null;
      }
      const items: CborValue[] = [];
      for (const item of node.v) {
        const decoded = clipboardJsonToCbor(item, depth + 1);
        if (decoded === null) {
          return null;
        }
        items.push(decoded);
      }
      return Cbor.array(items);
    }
    case "map": {
      if (!Array.isArray(node.v) || node.v.length > MAX_CBOR_ENTRIES) {
        return null;
      }
      const entries: Array<readonly [CborValue, CborValue]> = [];
      for (const entry of node.v) {
        if (!Array.isArray(entry) || entry.length !== 2) {
          return null;
        }
        const key = clipboardJsonToCbor(entry[0], depth + 1);
        const value = clipboardJsonToCbor(entry[1], depth + 1);
        if (key === null || value === null) {
          return null;
        }
        entries.push([key, value]);
      }
      return Cbor.map(entries);
    }
    default:
      return null;
  }
}

// ---------------------------------------------------------------------------
// Payload model
// ---------------------------------------------------------------------------

/** Mark over `[start, end)` UTF-16 offsets of the block text. */
export interface ArcaClipboardMark {
  readonly key: string;
  readonly start: number;
  readonly end: number;
  readonly value: ArcaClipboardCbor;
}

/** Inline atom: `offset` is the UTF-16 offset of its U+FFFC character. */
export interface ArcaClipboardInline {
  readonly offset: number;
  readonly kind: string;
  readonly value: ArcaClipboardCbor;
}

export type ArcaClipboardFieldValue = string | number | boolean;

/** One copied fragment. Version 1 flattens containers: `slots` is always `{}` when written. */
export interface ArcaClipboardBlock {
  readonly type: string;
  readonly fields: Readonly<Record<string, ArcaClipboardFieldValue>>;
  readonly text: string;
  readonly marks: readonly ArcaClipboardMark[];
  readonly inlines: readonly ArcaClipboardInline[];
  readonly slots: Readonly<Record<string, readonly ArcaClipboardBlock[]>>;
}

export interface ArcaClipboardPayload {
  readonly version: 1;
  readonly blocks: readonly ArcaClipboardBlock[];
}

/** What a range edit puts in place of the removed range. `null` (no replacement) means delete only. */
export type ArcaDocumentRangeReplacement =
  | { readonly kind: "text"; readonly text: string }
  | { readonly kind: "blocks"; readonly blocks: readonly ArcaClipboardBlock[] };

export interface ArcaSerializableSlice {
  readonly block: ArcaBlockNodeSnapshot;
  readonly text: ArcaTextNodeSnapshot;
  readonly fromUtf16: number;
  readonly toUtf16: number;
}

export interface ArcaSerializedClipboard {
  readonly plain: string;
  readonly html: string;
  readonly json: string;
  readonly payload: ArcaClipboardPayload;
}

const EMPTY_SLOTS = Object.freeze({}) as Readonly<
  Record<string, readonly ArcaClipboardBlock[]>
>;

function clipboardTypeAndFields(block: ArcaBlockNodeSnapshot): {
  readonly type: string;
  readonly fields: Record<string, ArcaClipboardFieldValue>;
} {
  const fields: Record<string, ArcaClipboardFieldValue> = {};
  const align = readBlockStringField(block, "text_align");
  switch (block.typeId) {
    case "core.heading": {
      const level = readBlockIntField(block, "level");
      fields["level"] = Math.min(6, Math.max(1, level ?? 1));
      if (align !== null && TEXT_ALIGNMENTS.has(align)) {
        fields["text_align"] = align;
      }
      return { type: "core.heading", fields };
    }
    case "core.code-block": {
      const language = readBlockStringField(block, "language");
      if (language !== null && language.length > 0) {
        fields["language"] = language;
      }
      return { type: "core.code-block", fields };
    }
    case "core.paragraph": {
      const listType = readBlockStringField(block, "list_type");
      if (listType === "bulleted" || listType === "numbered" || listType === "task") {
        fields["list_type"] = listType;
        if (listType === "task") {
          fields["checked"] = readBlockBoolField(block, "checked") === true;
        }
      }
      const indent = readBlockIntField(block, "indent");
      if (indent !== null && indent > 0) {
        fields["indent"] = Math.min(8, indent);
      }
      if (align !== null && TEXT_ALIGNMENTS.has(align)) {
        fields["text_align"] = align;
      }
      return { type: "core.paragraph", fields };
    }
    default:
      return { type: "core.paragraph", fields };
  }
}

/** Builds the clipboard fragment of one text slice (UTF-16 `[fromUtf16, toUtf16)` of the block's text). */
export function clipboardBlockFromSlice(slice: ArcaSerializableSlice): ArcaClipboardBlock {
  const meta = clipboardTypeAndFields(slice.block);
  const policy = textPolicyForBlockType(slice.block.typeId);
  const visible = slice.text.visibleText;
  const from = Math.max(0, Math.min(visible.length, Math.trunc(slice.fromUtf16)));
  const to = Math.max(from, Math.min(visible.length, Math.trunc(slice.toUtf16)));
  const fromScalar = utf16ToScalarIndex(visible, from);
  const toScalar = utf16ToScalarIndex(visible, to);
  const scalars = Array.from(visible).slice(fromScalar, toScalar);
  const text = scalars.join("");
  const offsets: number[] = [0];
  for (const scalar of scalars) {
    offsets.push(offsets[offsets.length - 1]! + scalar.length);
  }
  const marks: ArcaClipboardMark[] = [];
  const inlines: ArcaClipboardInline[] = [];
  if (policy === "rich") {
    for (const mark of slice.text.marks) {
      if (mark.value.kind === "bool" && !mark.value.value) {
        continue;
      }
      const lo = Math.max(fromScalar, mark.start);
      const hi = Math.min(toScalar, mark.end);
      if (hi <= lo) {
        continue;
      }
      marks.push({
        key: mark.key,
        start: offsets[lo - fromScalar]!,
        end: offsets[hi - fromScalar]!,
        value: cborToClipboardJson(mark.value),
      });
    }
    for (const inline of slice.text.inlines) {
      if (inline.index < fromScalar || inline.index >= toScalar) {
        continue;
      }
      if (scalars[inline.index - fromScalar] !== "￼") {
        continue;
      }
      inlines.push({
        offset: offsets[inline.index - fromScalar]!,
        kind: inline.kind,
        value: cborToClipboardJson(inline.value),
      });
    }
  }
  return Object.freeze({
    type: meta.type,
    fields: Object.freeze(meta.fields),
    text,
    marks: Object.freeze(marks),
    inlines: Object.freeze(inlines),
    slots: EMPTY_SLOTS,
  });
}

/** Text snapshot (scalar marks and inline indices) of a clipboard fragment; feeds `buildRichTextCopySteps`. */
export function clipboardBlockToTextSnapshot(
  block: ArcaClipboardBlock,
  textId: string,
): ArcaTextNodeSnapshot {
  const marks: MarkRangeView[] = [];
  for (const mark of block.marks) {
    const value = clipboardJsonToCbor(mark.value);
    if (value === null) {
      continue;
    }
    const start = utf16ToScalarIndex(block.text, mark.start);
    const end = utf16ToScalarIndex(block.text, mark.end);
    if (end <= start) {
      continue;
    }
    marks.push({ key: normalizeArcaMarkKey(mark.key), start, end, value });
  }
  const inlines: InlineView[] = [];
  for (const inline of block.inlines) {
    const value = clipboardJsonToCbor(inline.value);
    if (value === null) {
      continue;
    }
    inlines.push({
      index: utf16ToScalarIndex(block.text, inline.offset),
      kind: inline.kind,
      value,
    });
  }
  inlines.sort((a, b) => a.index - b.index);
  return Object.freeze({
    id: textId,
    visibleText: block.text,
    marks: Object.freeze(marks),
    inlines: Object.freeze(inlines),
  });
}

/** Block creation spec of a fragment; unknown types become paragraphs. */
export function clipboardBlockSpec(block: ArcaClipboardBlock): ArcaBlockCreateSpec {
  const alignRaw = block.fields["text_align"];
  const textAlign =
    typeof alignRaw === "string" && TEXT_ALIGNMENTS.has(alignRaw)
      ? (alignRaw as ArcaBlockTextAlignment)
      : null;
  switch (block.type) {
    case "core.heading": {
      const raw = block.fields["level"];
      const level = typeof raw === "number" ? Math.min(6, Math.max(1, Math.trunc(raw))) : 2;
      return {
        kind: "heading",
        level: level as 1 | 2 | 3 | 4 | 5 | 6,
        ...(textAlign !== null ? { textAlign } : {}),
      };
    }
    case "core.code-block": {
      const language = block.fields["language"];
      return typeof language === "string" && language.length > 0
        ? { kind: "code-block", language }
        : { kind: "code-block" };
    }
    case "core.blockquote":
      return { kind: "blockquote" };
    default: {
      const listType = block.fields["list_type"];
      const kind =
        listType === "bulleted" || listType === "numbered" || listType === "task"
          ? listType
          : null;
      const indentRaw = block.fields["indent"];
      const indent =
        typeof indentRaw === "number" ? Math.min(8, Math.max(0, Math.trunc(indentRaw))) : 0;
      return {
        kind: "paragraph",
        ...(kind !== null ? { listType: kind } : {}),
        ...(kind === "task" ? { checked: block.fields["checked"] === true } : {}),
        ...(indent > 0 ? { indent } : {}),
        ...(textAlign !== null ? { textAlign } : {}),
      };
    }
  }
}

/** Plain text of a fragment: inline atoms become their label. */
export function clipboardBlockPlainText(block: ArcaClipboardBlock): string {
  if (block.inlines.length === 0) {
    return block.text;
  }
  const snapshot = clipboardBlockToTextSnapshot(block, "plain");
  return extractPlainTextForCopy(snapshot, 0, countUnicodeScalars(block.text));
}

// ---------------------------------------------------------------------------
// text/plain and text/html
// ---------------------------------------------------------------------------

const HTML_ESCAPES: Readonly<Record<string, string>> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
};

function escapeHtml(value: string): string {
  return value.replace(/[&<>"']/g, (ch) => HTML_ESCAPES[ch] ?? ch);
}

function plainLine(block: ArcaClipboardBlock): string {
  const text = clipboardBlockPlainText(block);
  if (block.type !== "core.paragraph") {
    return text;
  }
  const listType = block.fields["list_type"];
  const indentRaw = block.fields["indent"];
  const indent = typeof indentRaw === "number" ? Math.min(8, Math.max(0, Math.trunc(indentRaw))) : 0;
  const pad = "  ".repeat(indent);
  if (listType === "bulleted") {
    return `${pad}- ${text}`;
  }
  if (listType === "numbered") {
    return `${pad}1. ${text}`;
  }
  if (listType === "task") {
    return `${pad}- [${block.fields["checked"] === true ? "x" : " "}] ${text}`;
  }
  return text;
}

function inlineLabel(value: CborValue | null): string {
  if (value === null || value.kind !== "map") {
    return "";
  }
  for (const [key, entry] of value.value) {
    if (
      key.kind === "text" &&
      entry.kind === "text" &&
      (key.value === "label" ||
        key.value === "value" ||
        key.value === "tex" ||
        key.value === "identifier")
    ) {
      return entry.value;
    }
  }
  return "";
}

const SAFE_LINK_PROTOCOLS: ReadonlySet<string> = new Set(["http:", "https:", "mailto:", "tel:"]);

function safeLinkUrl(mark: ArcaClipboardMark): string | null {
  const value = clipboardJsonToCbor(mark.value);
  if (value === null) {
    return null;
  }
  let raw: string | null = null;
  if (value.kind === "text") {
    raw = value.value;
  } else if (value.kind === "map") {
    for (const [key, entry] of value.value) {
      if (
        key.kind === "text" &&
        (key.value === "url" || key.value === "href") &&
        entry.kind === "text"
      ) {
        raw = entry.value;
        break;
      }
    }
  }
  if (raw === null) {
    return null;
  }
  const trimmed = raw.trim();
  const match = /^([a-zA-Z][a-zA-Z0-9+.-]*:)/.exec(trimmed);
  if (match === null || !SAFE_LINK_PROTOCOLS.has(match[1]!.toLowerCase())) {
    return null;
  }
  return trimmed;
}

function wrapMarks(inner: string, active: readonly ArcaClipboardMark[]): string {
  const byKey = new Map<string, ArcaClipboardMark>();
  for (const mark of active) {
    byKey.set(normalizeArcaMarkKey(mark.key), mark);
  }
  let html = inner;
  const wrap = (tag: string, attributes = ""): void => {
    html = `<${tag}${attributes}>${html}</${tag}>`;
  };
  if (byKey.has("core.code")) wrap("code");
  if (byKey.has("core.kbd")) wrap("kbd");
  if (byKey.has("core.superscript")) wrap("sup");
  if (byKey.has("core.subscript")) wrap("sub");
  if (byKey.has("core.bold")) wrap("strong");
  if (byKey.has("core.italic")) wrap("em");
  if (byKey.has("core.underline")) wrap("u");
  if (byKey.has("core.strikethrough")) wrap("s");
  if (byKey.has("core.highlight")) wrap("mark");
  const link = byKey.get("core.link");
  if (link !== undefined) {
    const url = safeLinkUrl(link);
    if (url !== null) {
      wrap("a", ` href="${escapeHtml(url)}"`);
    }
  }
  return html;
}

function blockInnerHtml(block: ArcaClipboardBlock): string {
  const text = block.text;
  if (block.type === "core.code-block") {
    return escapeHtml(text);
  }
  const boundaries = new Set<number>([0, text.length]);
  for (const mark of block.marks) {
    boundaries.add(mark.start);
    boundaries.add(mark.end);
  }
  const atoms = new Map<number, ArcaClipboardInline>();
  for (const inline of block.inlines) {
    atoms.set(inline.offset, inline);
    boundaries.add(inline.offset);
    boundaries.add(inline.offset + 1);
  }
  const sorted = Array.from(boundaries)
    .filter((value) => value >= 0 && value <= text.length)
    .sort((a, b) => a - b);
  let html = "";
  for (let i = 0; i + 1 < sorted.length; i += 1) {
    const from = sorted[i]!;
    const to = sorted[i + 1]!;
    if (to <= from) {
      continue;
    }
    const atom = to - from === 1 ? atoms.get(from) : undefined;
    const inner =
      atom !== undefined
        ? escapeHtml(inlineLabel(clipboardJsonToCbor(atom.value)))
        : escapeHtml(text.slice(from, to)).replace(/\n/g, "<br>");
    const active = block.marks.filter((mark) => mark.start <= from && mark.end >= to);
    html += wrapMarks(inner, active);
  }
  return html;
}

function headingLevelOf(block: ArcaClipboardBlock): number {
  const raw = block.fields["level"];
  return typeof raw === "number" ? Math.min(6, Math.max(1, Math.trunc(raw))) : 2;
}

function blocksToHtml(blocks: readonly ArcaClipboardBlock[]): string {
  let html = "";
  const state: { open: "ul" | "ol" | null } = { open: null };
  const closeList = (): void => {
    if (state.open !== null) {
      html += `</${state.open}>`;
      state.open = null;
    }
  };
  for (const block of blocks) {
    const listType = block.type === "core.paragraph" ? block.fields["list_type"] : undefined;
    if (listType === "bulleted" || listType === "numbered" || listType === "task") {
      const wanted: "ul" | "ol" = listType === "numbered" ? "ol" : "ul";
      if (state.open !== wanted) {
        closeList();
        html += `<${wanted}>`;
        state.open = wanted;
      }
      html += `<li>${blockInnerHtml(block)}</li>`;
      continue;
    }
    closeList();
    if (block.type === "core.heading") {
      const level = headingLevelOf(block);
      html += `<h${level}>${blockInnerHtml(block)}</h${level}>`;
    } else if (block.type === "core.code-block") {
      html += `<pre><code>${blockInnerHtml(block)}</code></pre>`;
    } else if (block.type === "core.blockquote") {
      html += `<blockquote>${blockInnerHtml(block)}</blockquote>`;
    } else {
      html += `<p>${blockInnerHtml(block)}</p>`;
    }
  }
  closeList();
  return html;
}

/** Serializes covered text slices (document order) into the three clipboard representations. */
export function serializeDocumentRange(
  slices: readonly ArcaSerializableSlice[],
): ArcaSerializedClipboard {
  const blocks = slices.map(clipboardBlockFromSlice);
  const payload: ArcaClipboardPayload = Object.freeze({
    version: 1 as const,
    blocks: Object.freeze(blocks),
  });
  return Object.freeze({
    plain: blocks.map(plainLine).join("\n"),
    html: blocksToHtml(blocks),
    json: JSON.stringify(payload),
    payload,
  });
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

function parseBlock(raw: unknown): ArcaClipboardBlock | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return null;
  }
  const rec = raw as {
    readonly type?: unknown;
    readonly fields?: unknown;
    readonly text?: unknown;
    readonly marks?: unknown;
    readonly inlines?: unknown;
    readonly slots?: unknown;
  };
  if (typeof rec.type !== "string" || rec.type.length === 0 || rec.type.length > 64) {
    return null;
  }
  if (typeof rec.text !== "string" || rec.text.length > MAX_TEXT_CHARS) {
    return null;
  }
  const text = rec.text;

  const fields: Record<string, ArcaClipboardFieldValue> = {};
  if (rec.fields !== undefined) {
    if (typeof rec.fields !== "object" || rec.fields === null || Array.isArray(rec.fields)) {
      return null;
    }
    const entries = Object.entries(rec.fields as Record<string, unknown>);
    if (entries.length > MAX_FIELDS) {
      return null;
    }
    for (const [name, value] of entries) {
      const okString = typeof value === "string" && value.length <= 256;
      const okNumber = typeof value === "number" && Number.isFinite(value);
      const okBoolean = typeof value === "boolean";
      if (name.length > 64 || (!okString && !okNumber && !okBoolean)) {
        return null;
      }
      fields[name] = value as ArcaClipboardFieldValue;
    }
  }

  const marks: ArcaClipboardMark[] = [];
  if (rec.marks !== undefined) {
    if (!Array.isArray(rec.marks) || rec.marks.length > MAX_MARKS) {
      return null;
    }
    for (const item of rec.marks) {
      if (typeof item !== "object" || item === null) {
        return null;
      }
      const m = item as {
        readonly key?: unknown;
        readonly start?: unknown;
        readonly end?: unknown;
        readonly value?: unknown;
      };
      if (typeof m.key !== "string" || m.key.length === 0 || m.key.length > 64) {
        return null;
      }
      if (!Number.isInteger(m.start) || !Number.isInteger(m.end)) {
        return null;
      }
      const start = m.start as number;
      const end = m.end as number;
      if (start < 0 || end > text.length || end <= start) {
        return null;
      }
      if (clipboardJsonToCbor(m.value) === null) {
        return null;
      }
      marks.push({ key: m.key, start, end, value: m.value as ArcaClipboardCbor });
    }
  }

  const inlines: ArcaClipboardInline[] = [];
  if (rec.inlines !== undefined) {
    if (!Array.isArray(rec.inlines) || rec.inlines.length > MAX_INLINES) {
      return null;
    }
    for (const item of rec.inlines) {
      if (typeof item !== "object" || item === null) {
        return null;
      }
      const a = item as {
        readonly offset?: unknown;
        readonly kind?: unknown;
        readonly value?: unknown;
      };
      if (typeof a.kind !== "string" || a.kind.length === 0 || a.kind.length > 64) {
        return null;
      }
      if (!VALID_INLINE_KINDS.has(a.kind)) {
        return null;
      }
      if (!Number.isInteger(a.offset)) {
        return null;
      }
      const offset = a.offset as number;
      if (offset < 0 || offset >= text.length || text[offset] !== "￼") {
        return null;
      }
      if (clipboardJsonToCbor(a.value) === null) {
        return null;
      }
      inlines.push({ offset, kind: a.kind, value: a.value as ArcaClipboardCbor });
    }
  }

  if (
    rec.slots !== undefined &&
    (typeof rec.slots !== "object" || rec.slots === null || Array.isArray(rec.slots))
  ) {
    return null;
  }

  return Object.freeze({
    type: rec.type,
    fields: Object.freeze(fields),
    text,
    marks: Object.freeze(marks),
    inlines: Object.freeze(inlines),
    slots: EMPTY_SLOTS,
  });
}

/** Parses the private payload; `null` for anything malformed or out of bounds. Never throws. */
export function parseArcaClipboardPayload(raw: string): ArcaClipboardPayload | null {
  if (raw.length === 0 || raw.length > MAX_PAYLOAD_CHARS) {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) {
    return null;
  }
  const rec = parsed as { readonly version?: unknown; readonly blocks?: unknown };
  if (
    rec.version !== ARCA_CLIPBOARD_VERSION ||
    !Array.isArray(rec.blocks) ||
    rec.blocks.length === 0 ||
    rec.blocks.length > MAX_BLOCKS
  ) {
    return null;
  }
  const blocks: ArcaClipboardBlock[] = [];
  for (const item of rec.blocks) {
    const block = parseBlock(item);
    if (block === null) {
      return null;
    }
    blocks.push(block);
  }
  return Object.freeze({ version: 1 as const, blocks: Object.freeze(blocks) });
}

// ---------------------------------------------------------------------------
// Other sources of fragments
// ---------------------------------------------------------------------------

function plainParagraph(text: string): ArcaClipboardBlock {
  return Object.freeze({
    type: "core.paragraph",
    fields: Object.freeze({}) as Readonly<Record<string, ArcaClipboardFieldValue>>,
    text,
    marks: Object.freeze([]),
    inlines: Object.freeze([]),
    slots: EMPTY_SLOTS,
  });
}

/**
 * One paragraph per line. Blank lines that separate two non-blank lines are dropped; leading and
 * trailing blank lines are kept as empty paragraphs.
 */
export function clipboardBlocksFromPlainText(text: string): readonly ArcaClipboardBlock[] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  let first = -1;
  let last = -1;
  for (let i = 0; i < lines.length; i += 1) {
    if (lines[i]!.trim().length > 0) {
      if (first < 0) {
        first = i;
      }
      last = i;
    }
  }
  const kept: string[] = [];
  for (let i = 0; i < lines.length; i += 1) {
    const blank = lines[i]!.trim().length === 0;
    if (blank && first >= 0 && i > first && i < last) {
      continue;
    }
    kept.push(lines[i]!);
  }
  return Object.freeze(kept.map(plainParagraph));
}

/** Fragments of an HTML paste (`parseRichHtmlPaste` output; mark offsets are scalar offsets there). */
export function clipboardBlocksFromParsedPaste(
  parsed: readonly ArcaParsedPasteBlock[],
): readonly ArcaClipboardBlock[] {
  const out: ArcaClipboardBlock[] = [];
  for (const item of parsed) {
    let type = "core.paragraph";
    const fields: Record<string, ArcaClipboardFieldValue> = {};
    switch (item.kind) {
      case "heading":
        type = "core.heading";
        fields["level"] = item.headingLevel ?? 2;
        break;
      case "bulleted-list":
        fields["list_type"] = "bulleted";
        break;
      case "numbered-list":
        fields["list_type"] = "numbered";
        break;
      case "blockquote":
        type = "core.blockquote";
        break;
      case "code-block":
        type = "core.code-block";
        break;
      default:
        break;
    }
    const text = item.text;
    const marks: ArcaClipboardMark[] = [];
    if (type !== "core.code-block") {
      const scalarCount = countUnicodeScalars(text);
      for (const op of item.marks) {
        if (op.value === null) {
          continue;
        }
        const startScalar = Math.max(0, Math.min(scalarCount, op.startOffsetScalar ?? 0));
        const endScalar = Math.max(
          startScalar,
          Math.min(scalarCount, op.endOffsetScalar ?? scalarCount),
        );
        if (endScalar <= startScalar) {
          continue;
        }
        const key = normalizeArcaMarkKey(op.key);
        marks.push({
          key,
          start: scalarIndexToUtf16Offset(text, startScalar),
          end: scalarIndexToUtf16Offset(text, endScalar),
          value: cborToClipboardJson(normalizeArcaMarkCborValue(key, op.value)),
        });
      }
    }
    out.push(
      Object.freeze({
        type,
        fields: Object.freeze(fields),
        text,
        marks: Object.freeze(marks),
        inlines: Object.freeze([]),
        slots: EMPTY_SLOTS,
      }),
    );
  }
  return Object.freeze(out);
}

/**
 * Chooses what a paste inserts: private payload, then HTML, then plain text (several lines become
 * several paragraphs). `read` returns the clipboard string of a type, or an empty string.
 */
export function resolveClipboardReplacement(read: (mimeType: string) => string, options?: ArcaPasteHtmlOptions): ArcaDocumentRangeReplacement | null {
  const privateRaw = read(ARCA_CLIPBOARD_MIME);
  if (privateRaw.length > 0) {
    const payload = parseArcaClipboardPayload(privateRaw);
    if (payload !== null) {
      return { kind: "blocks", blocks: payload.blocks };
    }
  }
  const html = read("text/html");
  if (html.trim().length > 0) {
    const parsed = parseRichHtmlPaste(html, options);
    if (parsed.length > 0) {
      return { kind: "blocks", blocks: clipboardBlocksFromParsedPaste(parsed) };
    }
  }
  const plain = read("text/plain").replace(/\r\n?/g, "\n");
  if (plain.length === 0) {
    return null;
  }
  if (plain.includes("\n")) {
    const blocks = clipboardBlocksFromPlainText(plain);
    if (blocks.length > 1) {
      return { kind: "blocks", blocks };
    }
  }
  return { kind: "text", text: plain };
}
